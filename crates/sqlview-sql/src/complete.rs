//! Completion: what to suggest at the cursor, from the scope and the schema.
//!
//! The suggestions that make this worth having:
//! - after `alias.`, exactly that table's columns;
//! - in a select list, every visible column, qualified where a name is ambiguous;
//! - after `JOIN`, whole `table alias ON …` clauses built from foreign keys;
//! - after `ON`, the foreign-key conditions between the newest table and the others.

use std::collections::HashMap;
use std::ops::Range;

use crate::schema::{ForeignKey, Relation, RelationKind, Schema};
use crate::scope::{Context, Cte, Scope, Source, SourceRelation, analyze};
use crate::{Dialect, is_keyword, statement_at};

/// One suggestion in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// What the menu shows.
    pub label: String,
    /// What replaces the word being typed.
    pub insert: String,
    pub kind: SuggestionKind,
    /// A short note shown beside the label: a column's type, a table's schema.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuggestionKind {
    /// A whole join clause or condition from a foreign key. Listed first.
    Join,
    Column,
    /// A table alias, or a table's name used as its own qualifier.
    Alias,
    Table,
    View,
    Schema,
    Function,
    Keyword,
}

/// The suggestions for a cursor position, and the text they replace.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Completions {
    /// The byte range in the full text that a chosen suggestion replaces.
    pub replace: Range<usize>,
    /// Best first.
    pub suggestions: Vec<Suggestion>,
}

const MAX_SUGGESTIONS: usize = 200;

/// Suggestions for the cursor at byte `cursor` of `text`.
pub fn complete(text: &str, cursor: usize, schema: &Schema, dialect: Dialect) -> Completions {
    let cursor = cursor.min(text.len());
    let tokens = crate::tokenize(text, dialect);
    if crate::scope::inside_text_or_comment(text, &tokens, cursor) {
        return Completions {
            replace: cursor..cursor,
            suggestions: Vec::new(),
        };
    }
    // A quoted name still being typed (`ua."dis|`) has no closing quote yet,
    // so it swallows the rest of the query. Read the query as if the quote
    // closed where the name ends.
    if let Some(name_end) = open_quote_ends(text, &tokens, cursor) {
        let closed = format!("{}\"{}", &text[..name_end], &text[name_end..]);
        let mut completions = complete_in(&closed, cursor, schema, dialect);
        completions.replace.end = completions.replace.end.min(name_end);
        return completions;
    }
    complete_in(text, cursor, schema, dialect)
}

/// Where a quoted name that the cursor is in, and that was never closed, ends.
fn open_quote_ends(text: &str, tokens: &[crate::Token], cursor: usize) -> Option<usize> {
    let token = tokens.iter().find(|token| {
        token.kind == crate::TokenKind::QuotedIdentifier
            && token.range.start < cursor
            && cursor <= token.range.end
    })?;
    if crate::scope::is_closed(&text[token.range.clone()]) {
        return None;
    }
    let name_end = cursor
        + text[cursor..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
    Some(name_end)
}

fn complete_in(text: &str, cursor: usize, schema: &Schema, dialect: Dialect) -> Completions {
    let statement = statement_around(text, cursor, dialect);
    let scope = analyze(&text[statement.clone()], cursor - statement.start, dialect);
    let completer = Completer {
        schema,
        dialect,
        scope: &scope,
        statement: &text[statement.clone()],
    };
    let mut suggestions = completer.candidates();
    rank(&mut suggestions, &scope.prefix);
    suggestions.truncate(MAX_SUGGESTIONS);
    Completions {
        // Accepting mid-word replaces the whole word, not just the part before the cursor.
        replace: statement.start + scope.prefix_start
            ..statement.start + scope.word_end.max(cursor - statement.start),
        suggestions,
    }
}

/// The statement the cursor is in, extended to the cursor if it's typing past
/// the statement's last token. Empty, at the cursor, when a `;` lies between.
fn statement_around(text: &str, cursor: usize, dialect: Dialect) -> Range<usize> {
    match statement_at(text, cursor, dialect) {
        // The cursor is above the first statement (in a leading comment, say).
        Some(statement) if statement.start > cursor => cursor..cursor,
        Some(statement) if statement.end >= cursor => statement,
        Some(statement) if !text[statement.end..cursor].contains(';') => statement.start..cursor,
        _ => cursor..cursor,
    }
}

struct Completer<'a> {
    schema: &'a Schema,
    dialect: Dialect,
    scope: &'a Scope,
    /// The statement's text, to see what's already written.
    statement: &'a str,
}

/// A column a source provides: its name and type.
struct ColumnOf<'a> {
    name: &'a str,
    type_name: &'a str,
}

impl<'a> Completer<'a> {
    fn candidates(&self) -> Vec<Suggestion> {
        match &self.scope.context {
            Context::Nothing => Vec::new(),
            Context::Statement => self.keywords(STATEMENT_KEYWORDS),
            Context::Table => self.tables(),
            Context::JoinedTable => [self.join_clauses(), self.tables()].concat(),
            // Right after a table people often type an alias; offer the next
            // clause only once two letters make the intent clear.
            Context::AfterTable if self.scope.prefix.chars().count() < 2 => Vec::new(),
            Context::AfterTable => self.keywords(AFTER_TABLE_KEYWORDS),
            Context::JoinCondition => [self.join_conditions(), self.columns()].concat(),
            Context::SharedColumns => self.shared_columns(),
            Context::Column => [
                self.columns(),
                self.source_names(),
                self.functions(),
                self.keywords(EXPRESSION_KEYWORDS),
            ]
            .concat(),
            Context::Member { qualifier } => self.members(qualifier),
        }
    }

    // --- Tables ---------------------------------------------------------

    fn tables(&self) -> Vec<Suggestion> {
        let default = self.dialect.default_namespace();
        let mut suggestions: Vec<Suggestion> = self
            .scope
            .ctes
            .iter()
            .map(|cte| Suggestion {
                label: cte.name.clone(),
                insert: self.identifier(&cte.name),
                kind: SuggestionKind::Table,
                detail: "CTE".into(),
            })
            .collect();
        suggestions.extend(self.schema.relations().map(|(namespace, relation)| {
            let insert = if namespace == default {
                self.identifier(&relation.name)
            } else {
                format!(
                    "{}.{}",
                    self.identifier(namespace),
                    self.identifier(&relation.name)
                )
            };
            Suggestion {
                label: relation.name.clone(),
                insert,
                kind: relation_kind(relation),
                detail: namespace.to_string(),
            }
        }));
        suggestions.extend(
            self.schema
                .namespaces
                .iter()
                .filter(|namespace| namespace.name != default)
                .map(|namespace| Suggestion {
                    label: namespace.name.clone(),
                    insert: self.identifier(&namespace.name),
                    kind: SuggestionKind::Schema,
                    detail: "schema".into(),
                }),
        );
        suggestions
    }

    /// After `JOIN`: `table alias ON alias.x = other.y` for every table with a
    /// foreign key to or from a table already in the query.
    fn join_clauses(&self) -> Vec<Suggestion> {
        let mut suggestions = Vec::new();
        let taken: Vec<String> = self
            .settled_sources()
            .filter_map(|source| source.reference_name().map(str::to_lowercase))
            .collect();
        for source in self.settled_sources() {
            let (Some(reference), Some((namespace, relation))) =
                (source.reference_name(), self.resolve_named(source))
            else {
                continue;
            };
            for (candidate_namespace, candidate) in self.schema.relations() {
                for link in links_between(candidate_namespace, candidate, namespace, relation) {
                    let alias = unique_alias(&candidate.name, &taken, self.dialect);
                    let condition = link.condition(&alias, reference, |name| self.identifier(name));
                    let table = if candidate_namespace == self.dialect.default_namespace() {
                        self.identifier(&candidate.name)
                    } else {
                        format!(
                            "{}.{}",
                            self.identifier(candidate_namespace),
                            self.identifier(&candidate.name)
                        )
                    };
                    let clause = format!("{table} {alias} ON {condition}");
                    suggestions.push(Suggestion {
                        label: clause.clone(),
                        insert: clause,
                        kind: SuggestionKind::Join,
                        detail: "FK".into(),
                    });
                }
            }
        }
        suggestions
    }

    /// After `ON`: the foreign-key conditions between the table just joined
    /// and each table before it.
    fn join_conditions(&self) -> Vec<Suggestion> {
        // The table just joined is the last one named before the cursor, in
        // the cursor's own query (a subquery has its own joins).
        let joined: Vec<&Source> = self
            .settled_sources()
            .filter(|source| source.group == self.scope.cursor_group)
            .collect();
        let Some((newest, earlier)) = joined.split_last() else {
            return Vec::new();
        };
        let (Some(newest_name), Some((newest_namespace, newest_relation))) =
            (newest.reference_name(), self.resolve_named(newest))
        else {
            return Vec::new();
        };
        let mut suggestions = Vec::new();
        for source in earlier {
            let (Some(name), Some((namespace, relation))) =
                (source.reference_name(), self.resolve_named(source))
            else {
                continue;
            };
            for link in links_between(newest_namespace, newest_relation, namespace, relation) {
                let condition = link.condition(newest_name, name, |name| self.identifier(name));
                if already_written(self.statement, &condition) {
                    continue;
                }
                suggestions.push(Suggestion {
                    label: condition.clone(),
                    insert: condition,
                    kind: SuggestionKind::Join,
                    detail: "FK".into(),
                });
            }
        }
        suggestions
    }

    /// Inside `JOIN … USING (`: the columns the table just joined shares with
    /// a table before it, in the joined table's order.
    fn shared_columns(&self) -> Vec<Suggestion> {
        let settled: Vec<&Source> = self.settled_sources().collect();
        let Some((newest, earlier)) = settled.split_last() else {
            return Vec::new();
        };
        let earlier_names: Vec<String> = earlier
            .iter()
            .filter(|source| source.group == newest.group)
            .flat_map(|source| self.columns_of(source))
            .map(|column| column.name.to_lowercase())
            .collect();
        self.columns_of(newest)
            .into_iter()
            .filter(|column| earlier_names.contains(&column.name.to_lowercase()))
            .map(|column| Suggestion {
                label: column.name.to_string(),
                insert: self.identifier(column.name),
                kind: SuggestionKind::Column,
                detail: column.type_name.to_lowercase(),
            })
            .collect()
    }

    /// The sources before the cursor, leaving out the table name being typed
    /// right now (which scope analysis also reads as a source).
    fn settled_sources(&self) -> impl Iterator<Item = &'a Source> {
        let typing_at = self.scope.prefix_start;
        let scope: &'a Scope = self.scope;
        scope
            .sources
            .iter()
            .filter(move |source| source.position < typing_at)
    }

    // --- Columns --------------------------------------------------------

    /// Every visible column. A name more than one table has is offered
    /// qualified, once per table, so the choice is never ambiguous.
    fn columns(&self) -> Vec<Suggestion> {
        let per_source: Vec<(Option<&str>, Vec<ColumnOf>)> = self
            .scope
            .sources
            .iter()
            .map(|source| (source.reference_name(), self.columns_of(source)))
            .collect();
        let mut times_seen: HashMap<String, usize> = HashMap::new();
        for (_, columns) in &per_source {
            for column in columns {
                *times_seen.entry(column.name.to_lowercase()).or_default() += 1;
            }
        }
        let mut suggestions = Vec::new();
        for (reference, columns) in &per_source {
            for column in columns {
                let ambiguous = times_seen[&column.name.to_lowercase()] > 1;
                let (label, insert) = match reference {
                    Some(reference) if ambiguous => (
                        format!("{reference}.{}", column.name),
                        format!(
                            "{}.{}",
                            self.identifier(reference),
                            self.identifier(column.name)
                        ),
                    ),
                    _ => (column.name.to_string(), self.identifier(column.name)),
                };
                suggestions.push(Suggestion {
                    label,
                    insert,
                    kind: SuggestionKind::Column,
                    detail: column.type_name.to_lowercase(),
                });
            }
        }
        suggestions
    }

    /// Aliases and table names, to start typing `alias.`.
    fn source_names(&self) -> Vec<Suggestion> {
        self.scope
            .sources
            .iter()
            .filter_map(|source| {
                let name = source.reference_name()?;
                Some(Suggestion {
                    label: name.to_string(),
                    insert: self.identifier(name),
                    kind: SuggestionKind::Alias,
                    detail: match &source.relation {
                        SourceRelation::Named { name: table, .. } if source.alias.is_some() => {
                            table.clone()
                        }
                        _ => String::new(),
                    },
                })
            })
            .collect()
    }

    /// After `qualifier.`: that alias's or table's columns, or that schema's tables.
    fn members(&self, qualifier: &str) -> Vec<Suggestion> {
        let source = self.scope.sources.iter().find(|source| {
            source
                .reference_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
        });
        let columns = source
            .map(|source| self.columns_of(source))
            .unwrap_or_default();
        if !columns.is_empty() {
            return columns
                .into_iter()
                .map(|column| Suggestion {
                    label: column.name.to_string(),
                    insert: self.identifier(column.name),
                    kind: SuggestionKind::Column,
                    detail: column.type_name.to_lowercase(),
                })
                .collect();
        }
        let in_namespace: Vec<Suggestion> = self
            .schema
            .relations()
            .filter(|(namespace, _)| namespace.eq_ignore_ascii_case(qualifier))
            .map(|(_, relation)| Suggestion {
                label: relation.name.clone(),
                insert: self.identifier(&relation.name),
                kind: relation_kind(relation),
                detail: qualifier.to_string(),
            })
            .collect();
        if !in_namespace.is_empty() {
            return in_namespace;
        }
        // A table used by its full name without being in FROM yet: `orders.`.
        self.find_relation(None, qualifier)
            .map(|(_, relation)| {
                relation
                    .columns
                    .iter()
                    .map(|column| Suggestion {
                        label: column.name.clone(),
                        insert: self.identifier(&column.name),
                        kind: SuggestionKind::Column,
                        detail: column.type_name.to_lowercase(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The columns a source provides, expanding `*` in CTEs and subqueries
    /// where the schema can tell what it stands for.
    fn columns_of(&self, source: &'a Source) -> Vec<ColumnOf<'a>> {
        self.columns_of_within(source, 0)
    }

    /// `columns_of`, `depth` CTEs or subqueries deep: a recursive CTE could
    /// otherwise expand itself forever.
    fn columns_of_within(&self, source: &'a Source, depth: usize) -> Vec<ColumnOf<'a>> {
        match &source.relation {
            SourceRelation::Derived { columns, body } => self.named_columns(columns, body, depth),
            SourceRelation::Named { namespace, name } => {
                if namespace.is_none()
                    && let Some(cte) = self.cte(name)
                {
                    return self.named_columns(&cte.columns, &cte.body, depth);
                }
                self.find_relation(namespace.as_deref(), name)
                    .map(|(_, relation)| {
                        relation
                            .columns
                            .iter()
                            .map(|column| ColumnOf {
                                name: &column.name,
                                type_name: &column.type_name,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
        }
    }

    /// Columns a CTE or subquery's select list names. `*` expands to every
    /// column of the tables its body reads, and `t.*` to those of `t`.
    fn named_columns(
        &self,
        names: &'a [String],
        body: &Range<usize>,
        depth: usize,
    ) -> Vec<ColumnOf<'a>> {
        const MAX_DEPTH: usize = 4;
        let body_sources: Vec<&'a Source> = self
            .scope
            .all_sources
            .iter()
            .filter(|source| source.group == *body)
            .collect();
        let mut columns = Vec::new();
        for name in names {
            if depth >= MAX_DEPTH && name.ends_with('*') {
                continue;
            }
            if name == "*" {
                for source in &body_sources {
                    columns.extend(self.columns_of_within(source, depth + 1));
                }
            } else if let Some(qualifier) = name.strip_suffix(".*") {
                let named = body_sources.iter().find(|source| {
                    source
                        .reference_name()
                        .is_some_and(|reference| reference.eq_ignore_ascii_case(qualifier))
                });
                match named {
                    Some(source) => columns.extend(self.columns_of_within(source, depth + 1)),
                    None => {
                        if let Some((_, relation)) = self.find_relation(None, qualifier) {
                            columns.extend(relation.columns.iter().map(|column| ColumnOf {
                                name: &column.name,
                                type_name: &column.type_name,
                            }));
                        }
                    }
                }
            } else {
                columns.push(ColumnOf {
                    name,
                    type_name: "",
                });
            }
        }
        columns
    }

    fn cte(&self, name: &str) -> Option<&'a Cte> {
        self.scope
            .ctes
            .iter()
            .find(|cte| cte.name.eq_ignore_ascii_case(name))
    }

    /// The schema relation a named source refers to, if it isn't a CTE.
    fn resolve_named(&self, source: &Source) -> Option<(&'a str, &'a Relation)> {
        match &source.relation {
            SourceRelation::Named { namespace, name }
                if namespace.is_some() || self.cte(name).is_none() =>
            {
                self.find_relation(namespace.as_deref(), name)
            }
            _ => None,
        }
    }

    /// A relation by name: in the given namespace, or else in the default
    /// namespace, or else the only one with that name anywhere.
    fn find_relation(
        &self,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<(&'a str, &'a Relation)> {
        let schema: &'a Schema = self.schema;
        let mut in_default = None;
        let mut anywhere = Vec::new();
        for (relation_namespace, relation) in schema.relations() {
            if !relation.name.eq_ignore_ascii_case(name) {
                continue;
            }
            match namespace {
                Some(wanted) if relation_namespace.eq_ignore_ascii_case(wanted) => {
                    return Some((relation_namespace, relation));
                }
                Some(_) => {}
                None if relation_namespace == self.dialect.default_namespace() => {
                    in_default = Some((relation_namespace, relation));
                }
                None => anywhere.push((relation_namespace, relation)),
            }
        }
        in_default.or_else(|| (anywhere.len() == 1).then(|| anywhere[0]))
    }

    // --- Words ----------------------------------------------------------

    fn keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
        let lowercase = self.typing_lowercase();
        keywords
            .iter()
            .map(|keyword| {
                let text = if lowercase {
                    keyword.to_lowercase()
                } else {
                    keyword.to_string()
                };
                Suggestion {
                    label: text.clone(),
                    insert: text,
                    kind: SuggestionKind::Keyword,
                    detail: String::new(),
                }
            })
            .collect()
    }

    fn functions(&self) -> Vec<Suggestion> {
        let dialect_only = match self.dialect {
            Dialect::Sqlite => SQLITE_FUNCTIONS,
            Dialect::Postgres => POSTGRES_FUNCTIONS,
        };
        let lowercase = !self.scope.prefix.chars().any(char::is_uppercase);
        COMMON_FUNCTIONS
            .iter()
            .chain(dialect_only)
            .map(|function| {
                let name = if lowercase {
                    function.to_string()
                } else {
                    function.to_uppercase()
                };
                Suggestion {
                    label: format!("{name}()"),
                    insert: format!("{name}("),
                    kind: SuggestionKind::Function,
                    detail: String::new(),
                }
            })
            .collect()
    }

    /// Keywords follow the case the user types: `sel` suggests `select`.
    /// Keywords follow the case being typed, or else the case the statement already uses.
    fn typing_lowercase(&self) -> bool {
        let prefix = &self.scope.prefix;
        if prefix.is_empty() {
            self.scope.lowercase_keywords
        } else {
            !prefix.chars().any(char::is_uppercase)
        }
    }

    /// `name` as it must be written: bare when SQL reads it back the same,
    /// quoted otherwise. Reserved words and spaces always need quotes;
    /// capitals do in Postgres, which folds unquoted names to lowercase.
    fn identifier(&self, name: &str) -> String {
        let folds_case = self.dialect == Dialect::Postgres;
        let allowed = |c: char| {
            c == '_'
                || c.is_ascii_digit()
                || c.is_ascii_lowercase()
                || (!folds_case && c.is_ascii_uppercase())
        };
        let plain = name
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && name.chars().all(allowed)
            && !RESERVED_WORDS
                .iter()
                .any(|reserved| reserved.eq_ignore_ascii_case(name));
        if plain {
            name.to_string()
        } else {
            self.dialect.quote_identifier(name)
        }
    }
}

fn relation_kind(relation: &Relation) -> SuggestionKind {
    match relation.kind {
        RelationKind::Table => SuggestionKind::Table,
        RelationKind::View | RelationKind::MaterializedView => SuggestionKind::View,
    }
}

/// How two tables join along one foreign key: pairs of (column in the first
/// table, column in the second).
struct Link {
    pairs: Vec<(String, String)>,
}

impl Link {
    /// `first.a = second.b AND …`, using each table's name in the query,
    /// with every name written by `quote` as SQL needs it.
    fn condition(&self, first: &str, second: &str, quote: impl Fn(&str) -> String) -> String {
        let (first, second) = (quote(first), quote(second));
        self.pairs
            .iter()
            .map(|(left, right)| format!("{first}.{} = {second}.{}", quote(left), quote(right)))
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

/// Every foreign key between `first` and `second`, in either direction, as
/// column pairs (first's column, second's column).
fn links_between(
    first_namespace: &str,
    first: &Relation,
    second_namespace: &str,
    second: &Relation,
) -> Vec<Link> {
    let mut links = Vec::new();
    let points_at = |key: &ForeignKey, namespace: &str, relation: &Relation| {
        key.referenced_namespace.eq_ignore_ascii_case(namespace)
            && key.referenced_relation.eq_ignore_ascii_case(&relation.name)
    };
    // `first` references `second`.
    for key in first
        .foreign_keys
        .iter()
        .filter(|key| points_at(key, second_namespace, second))
    {
        let targets = referenced_columns(key, second);
        links.push(Link {
            pairs: key.columns.iter().cloned().zip(targets).collect(),
        });
    }
    // `second` references `first`.
    for key in second
        .foreign_keys
        .iter()
        .filter(|key| points_at(key, first_namespace, first))
    {
        let targets = referenced_columns(key, first);
        links.push(Link {
            pairs: targets
                .into_iter()
                .zip(key.columns.iter().cloned())
                .collect(),
        });
    }
    links
}

/// The columns a foreign key points at: as declared, or else the target's primary key.
fn referenced_columns(key: &ForeignKey, target: &Relation) -> Vec<String> {
    if key.referenced_columns.is_empty() {
        target.primary_key.clone()
    } else {
        key.referenced_columns.clone()
    }
}

/// Whether every `a = b` of `condition` is already in `statement`, either
/// way round, ignoring spacing, case and quotes.
fn already_written(statement: &str, condition: &str) -> bool {
    let plain = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_whitespace() && *c != '"')
            .flat_map(char::to_lowercase)
            .collect()
    };
    let written = plain(statement);
    condition.split(" AND ").all(|pair| {
        let Some((left, right)) = pair.split_once(" = ") else {
            return false;
        };
        written.contains(&plain(&format!("{left}={right}")))
            || written.contains(&plain(&format!("{right}={left}")))
    })
}

/// A short alias for a table: the first letters of its words
/// (`order_lines` → `ol`, `UserAccounts` → `ua`), made unique against the
/// aliases already taken and never a keyword (`order_refunds` → `or2`, not `or`).
fn unique_alias(table: &str, taken: &[String], dialect: Dialect) -> String {
    let mut initials = String::new();
    let mut previous: Option<char> = None;
    for c in table.chars() {
        // A word starts the name, follows a separator, or is a capital after a small letter.
        let starts_word = match previous {
            None => true,
            Some(before) => {
                !before.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase())
            }
        };
        if starts_word && c.is_ascii_alphanumeric() {
            initials.push(c.to_ascii_lowercase());
        }
        previous = Some(c);
    }
    let base = match initials.chars().next() {
        Some(first) if first.is_ascii_alphabetic() => initials,
        _ => "t".to_string(),
    };
    if !taken.contains(&base) && !is_keyword(&base, dialect) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}{n}"))
        .find(|candidate| !taken.contains(candidate))
        .expect("some number is free")
}

/// Orders suggestions best first, dropping those that don't match what's typed.
///
/// A suggestion matches when what's typed is a prefix of it (best), a prefix
/// of one of its words, or appears in it in order (`ordln` → `order_lines`).
/// Ties go to the kind that fits the context better, and otherwise keep their
/// natural order: a table's columns stay in the table's order.
fn rank(suggestions: &mut Vec<Suggestion>, typed: &str) {
    let mut scored: Vec<(u8, Suggestion)> = suggestions
        .drain(..)
        .filter_map(|suggestion| Some((match_quality(&suggestion, typed)?, suggestion)))
        .collect();
    scored.sort_by_key(|(score, suggestion)| (*score, suggestion.kind));
    scored.dedup_by(|(_, a), (_, b)| a.insert == b.insert);
    suggestions.extend(scored.into_iter().map(|(_, suggestion)| suggestion));
}

/// Lower is better; `None` means no match.
fn match_quality(suggestion: &Suggestion, typed: &str) -> Option<u8> {
    if typed.is_empty() {
        return Some(0);
    }
    let typed = typed.to_lowercase();
    // A qualified column matches on its column part too: `sta` finds `o.status`.
    let label = suggestion.label.to_lowercase();
    let candidates = [label.as_str(), label.rsplit('.').next().unwrap_or_default()];
    candidates
        .iter()
        .filter_map(|candidate| {
            if *candidate == typed {
                Some(0)
            } else if candidate.starts_with(&typed) {
                Some(1)
            } else if candidate
                .split(['_', '.', ' '])
                .any(|word| word.starts_with(&typed))
            {
                Some(2)
            } else if typed.chars().count() >= 3 && is_subsequence(&typed, candidate) {
                // Letters in order, like `ordln` for `order_lines`. Too loose for one or two letters.
                Some(3)
            } else {
                None
            }
        })
        .min()
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut haystack = haystack.chars();
    needle
        .chars()
        .all(|wanted| haystack.any(|found| found == wanted))
}

/// Words that can't be used as a bare name in either dialect.
const RESERVED_WORDS: &[&str] = &[
    "ALL",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "BETWEEN",
    "BOTH",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "FALSE",
    "FETCH",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GRANT",
    "GROUP",
    "HAVING",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LEADING",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PRIMARY",
    "REFERENCES",
    "RIGHT",
    "SELECT",
    "SET",
    "TABLE",
    "THEN",
    "TO",
    "TRAILING",
    "TRUE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USER",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
    "WITH",
];

const STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "ALTER TABLE",
    "DROP TABLE",
    "EXPLAIN",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
];

const AFTER_TABLE_KEYWORDS: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "ON",
    "AS",
    "GROUP BY",
    "ORDER BY",
    "LIMIT",
    "SET",
    "VALUES",
    "USING",
];

const EXPRESSION_KEYWORDS: &[&str] = &[
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS NULL",
    "IS NOT NULL",
    "LIKE",
    "BETWEEN",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "AS",
    "DISTINCT",
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "UNION",
    "ASC",
    "DESC",
    "EXISTS",
    "NULL",
    "TRUE",
    "FALSE",
    "SET",
    "VALUES",
    "USING",
];

const COMMON_FUNCTIONS: &[&str] = &[
    "count", "sum", "avg", "min", "max", "coalesce", "nullif", "lower", "upper", "length", "trim",
    "replace", "substr", "round", "abs", "cast",
];

const SQLITE_FUNCTIONS: &[&str] = &[
    "date",
    "datetime",
    "strftime",
    "julianday",
    "ifnull",
    "group_concat",
    "instr",
    "printf",
    "json_extract",
    "typeof",
];

const POSTGRES_FUNCTIONS: &[&str] = &[
    "now",
    "date_trunc",
    "extract",
    "to_char",
    "string_agg",
    "array_agg",
    "jsonb_build_object",
    "json_agg",
    "generate_series",
    "greatest",
    "least",
    "concat",
    "split_part",
    "age",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ColumnInfo, Namespace};

    fn relation(
        name: &str,
        columns: &[&str],
        primary_key: &[&str],
        foreign_keys: Vec<ForeignKey>,
    ) -> Relation {
        Relation {
            name: name.into(),
            kind: RelationKind::Table,
            columns: columns
                .iter()
                .map(|column| ColumnInfo {
                    name: column.to_string(),
                    type_name: "integer".into(),
                    nullable: true,
                })
                .collect(),
            primary_key: primary_key
                .iter()
                .map(|column| column.to_string())
                .collect(),
            foreign_keys,
            definition: None,
        }
    }

    fn key(columns: &[&str], namespace: &str, table: &str, referenced: &[&str]) -> ForeignKey {
        ForeignKey {
            columns: columns.iter().map(|column| column.to_string()).collect(),
            referenced_namespace: namespace.into(),
            referenced_relation: table.into(),
            referenced_columns: referenced.iter().map(|column| column.to_string()).collect(),
        }
    }

    /// A small shop: customers ← orders ← order_lines ← line_notes (composite key).
    fn shop() -> Schema {
        Schema {
            namespaces: vec![
                Namespace {
                    name: "public".into(),
                    relations: vec![relation(
                        "customers",
                        &["id", "name", "created_at"],
                        &["id"],
                        vec![],
                    )],
                },
                Namespace {
                    name: "sales".into(),
                    relations: vec![
                        relation(
                            "orders",
                            &["id", "customer_id", "status", "created_at"],
                            &["id"],
                            vec![key(&["customer_id"], "public", "customers", &["id"])],
                        ),
                        relation(
                            "order_lines",
                            &["order_id", "line_no", "quantity"],
                            &["order_id", "line_no"],
                            vec![key(&["order_id"], "sales", "orders", &[])],
                        ),
                        relation(
                            "line_notes",
                            &["order_id", "line_no", "note"],
                            &[],
                            vec![key(
                                &["order_id", "line_no"],
                                "sales",
                                "order_lines",
                                &["order_id", "line_no"],
                            )],
                        ),
                    ],
                },
            ],
        }
    }

    /// The labels suggested at the `|`.
    fn labels(sql: &str) -> Vec<String> {
        let cursor = sql.find('|').expect("a | marks the cursor");
        let text = sql.replacen('|', "", 1);
        complete(&text, cursor, &shop(), Dialect::Postgres)
            .suggestions
            .into_iter()
            .map(|suggestion| suggestion.label)
            .collect()
    }

    #[test]
    fn an_alias_lists_exactly_its_tables_columns() {
        assert_eq!(
            labels("SELECT o.| FROM sales.orders o JOIN customers c ON true"),
            ["id", "customer_id", "status", "created_at"],
            "in the table's own order"
        );
        assert_eq!(
            labels("SELECT c.na| FROM sales.orders o, customers c"),
            ["name"]
        );
    }

    #[test]
    fn shared_column_names_are_offered_qualified() {
        let suggestions =
            labels("SELECT | FROM sales.orders o JOIN customers c ON c.id = o.customer_id");
        assert!(suggestions.contains(&"o.id".to_string()));
        assert!(suggestions.contains(&"c.id".to_string()));
        assert!(
            suggestions.contains(&"status".to_string()),
            "unique names stay short"
        );
        assert!(!suggestions.contains(&"id".to_string()));
    }

    #[test]
    fn after_join_offers_whole_clauses_from_foreign_keys_both_ways() {
        let suggestions = labels("SELECT * FROM sales.orders o JOIN |");
        assert_eq!(
            suggestions[0], "customers c ON c.id = o.customer_id",
            "{suggestions:?}"
        );
        assert!(
            suggestions.contains(&"sales.order_lines ol ON ol.order_id = o.id".to_string()),
            "{suggestions:?}"
        );
    }

    #[test]
    fn after_on_offers_the_foreign_key_condition_first() {
        let suggestions = labels("SELECT * FROM customers c JOIN sales.orders o ON |");
        assert_eq!(suggestions[0], "o.customer_id = c.id");
    }

    #[test]
    fn composite_foreign_keys_join_on_every_column() {
        let suggestions = labels("SELECT * FROM sales.order_lines l JOIN sales.line_notes n ON |");
        assert_eq!(
            suggestions[0],
            "n.order_id = l.order_id AND n.line_no = l.line_no"
        );
    }

    #[test]
    fn on_joins_the_table_at_the_cursor_not_the_last_one() {
        let suggestions = labels(
            "SELECT * FROM customers c JOIN sales.orders o ON | JOIN sales.order_lines l ON l.order_id = o.id",
        );
        assert_eq!(suggestions[0], "o.customer_id = c.id");
        let in_subquery =
            labels("SELECT (SELECT 1 FROM customers c JOIN sales.orders o ON |) FROM x");
        assert_eq!(in_subquery[0], "o.customer_id = c.id");
    }

    #[test]
    fn the_table_being_typed_is_not_a_taken_alias() {
        let suggestions = labels("SELECT * FROM sales.orders o JOIN c|");
        assert_eq!(
            suggestions[0], "customers c ON c.id = o.customer_id",
            "{suggestions:?}"
        );
    }

    #[test]
    fn aliases_are_never_keywords() {
        assert_eq!(unique_alias("order_refunds", &[], Dialect::Postgres), "or2");
        assert_eq!(
            unique_alias("account_settings", &[], Dialect::Postgres),
            "as2"
        );
        assert_eq!(unique_alias("2fa_codes", &[], Dialect::Postgres), "t");
        assert_eq!(unique_alias("UserAccounts", &[], Dialect::Postgres), "ua");
        assert_eq!(unique_alias("HTTPLog", &[], Dialect::Postgres), "h");
    }

    #[test]
    fn names_are_quoted_only_when_sql_needs_it() {
        let schema = Schema::default();
        let scope = analyze("", 0, Dialect::Postgres);
        let postgres = Completer {
            schema: &schema,
            dialect: Dialect::Postgres,
            scope: &scope,
            statement: "",
        };
        let sqlite = Completer {
            schema: &schema,
            dialect: Dialect::Sqlite,
            scope: &scope,
            statement: "",
        };
        assert_eq!(postgres.identifier("type"), "type", "not reserved");
        assert_eq!(postgres.identifier("order"), "\"order\"");
        assert_eq!(
            postgres.identifier("UserAccounts"),
            "\"UserAccounts\"",
            "Postgres folds case"
        );
        assert_eq!(sqlite.identifier("TrackId"), "TrackId", "SQLite doesn't");
        assert_eq!(sqlite.identifier("my table"), "\"my table\"");
    }

    #[test]
    fn accepting_mid_word_replaces_the_whole_word() {
        let text = "SELECT cuomer_id FROM sales.orders";
        let completions = complete(text, "SELECT cu".len(), &shop(), Dialect::Postgres);
        assert_eq!(
            completions.replace,
            "SELECT ".len().."SELECT cuomer_id".len()
        );
    }

    #[test]
    fn star_expands_in_ctes_and_subqueries() {
        let cte = labels("WITH recent AS (SELECT * FROM sales.orders) SELECT r.| FROM recent r");
        assert_eq!(cte, ["id", "customer_id", "status", "created_at"]);
        let qualified =
            labels("WITH recent AS (SELECT o.* FROM sales.orders o) SELECT r.| FROM recent r");
        assert_eq!(qualified, ["id", "customer_id", "status", "created_at"]);
        let derived = labels("SELECT d.| FROM (SELECT * FROM customers) d");
        assert_eq!(derived, ["id", "name", "created_at"]);
        let chained =
            labels("WITH a AS (SELECT * FROM customers), b AS (SELECT * FROM a) SELECT b.| FROM b");
        assert_eq!(chained, ["id", "name", "created_at"]);
    }

    #[test]
    fn inner_queries_dont_see_outer_tables() {
        let suggestions =
            labels("WITH b AS (SELECT | FROM sales.orders) SELECT 1 FROM customers c");
        assert!(suggestions.contains(&"status".to_string()));
        assert!(
            !suggestions.contains(&"name".to_string()),
            "{suggestions:?}"
        );
    }

    #[test]
    fn stays_quiet_where_a_menu_would_get_in_the_way() {
        assert!(
            labels("SELECT * FROM customers LIMIT 1|").is_empty(),
            "after a number"
        );
        assert!(
            labels("SELECT count(*) AS to|").is_empty(),
            "naming an alias"
        );
        assert!(
            labels("SELECT * FROM customers o|").is_empty(),
            "typing an alias"
        );
        assert!(
            labels(r#"SELECT * FROM "Us|"#).is_empty(),
            "inside an open quote"
        );
    }

    #[test]
    fn offers_the_next_clause() {
        assert!(
            labels("SELECT * FROM customers c JOIN sales.orders o ON o.customer_id = c.id jo|")
                .contains(&"join".to_string())
        );
        assert_eq!(
            labels("SELECT * FROM customers WHERE id IN (sel|")[0],
            "select"
        );
        assert!(labels("UPDATE sales.orders o se|").contains(&"set".to_string()));
    }

    #[test]
    fn keywords_never_become_tables() {
        let sql = "SELECT * FROM customers c WHERE c.id IS DISTINCT FROM c.id AND ";
        let aliases: Vec<String> = complete(sql, sql.len(), &shop(), Dialect::Postgres)
            .suggestions
            .into_iter()
            .filter(|suggestion| suggestion.kind == SuggestionKind::Alias)
            .map(|suggestion| suggestion.label)
            .collect();
        assert_eq!(aliases, ["c"], "only the real alias");
    }

    #[test]
    fn delete_using_and_lateral_name_tables() {
        assert!(
            labels("DELETE FROM sales.orders o USING customers c WHERE c.|")
                .contains(&"name".to_string())
        );
        assert_eq!(
            labels("SELECT * FROM customers c, LATERAL (SELECT 1 AS n) l WHERE l.|"),
            ["n"]
        );
    }

    #[test]
    fn keyword_case_follows_the_statement() {
        assert!(labels("select * from customers where |").contains(&"and".to_string()));
    }

    #[test]
    fn join_aliases_never_clash() {
        let suggestions = labels("SELECT * FROM sales.orders c JOIN |");
        assert!(
            suggestions[0].starts_with("customers c2 ON c2.id = c.customer_id"),
            "{suggestions:?}"
        );
    }

    #[test]
    fn tables_from_other_schemas_are_qualified() {
        let cursor = "SELECT * FROM ord".len();
        let completions = complete("SELECT * FROM ord", cursor, &shop(), Dialect::Postgres);
        let first = &completions.suggestions[0];
        assert_eq!(first.label, "orders");
        assert_eq!(first.insert, "sales.orders");
        assert_eq!(completions.replace, "SELECT * FROM ".len()..cursor);
    }

    #[test]
    fn a_schema_lists_its_tables() {
        assert_eq!(
            labels("SELECT * FROM sales.|"),
            ["orders", "order_lines", "line_notes"]
        );
    }

    #[test]
    fn cte_columns_are_known() {
        let suggestions = labels(
            "WITH recent AS (SELECT o.id, o.status AS state FROM sales.orders o) SELECT r.| FROM recent r",
        );
        assert_eq!(suggestions, ["id", "state"]);
        let expanded = labels(
            "WITH everything AS (SELECT customers.* FROM customers) SELECT e.| FROM everything e",
        );
        assert_eq!(expanded, ["id", "name", "created_at"]);
    }

    #[test]
    fn fuzzy_typing_finds_tables() {
        assert_eq!(labels("SELECT * FROM ordln|")[0], "order_lines");
    }

    #[test]
    fn keywords_follow_the_case_being_typed() {
        assert_eq!(labels("sel|")[0], "select");
        assert_eq!(labels("SEL|")[0], "SELECT");
    }

    #[test]
    fn nothing_inside_a_comment_after_a_statement() {
        assert!(labels("SELECT 1;\n-- comm|ent").is_empty());
    }

    #[test]
    fn nothing_inside_strings() {
        assert!(labels("SELECT * FROM customers WHERE name = 'ab|'").is_empty());
    }

    #[test]
    fn a_cursor_above_the_first_statement_is_safe() {
        assert!(
            labels("-- my no|te\nSELECT 1").is_empty(),
            "nothing inside a comment"
        );
        assert_eq!(
            labels("  |  SELECT 1")[0],
            "SELECT",
            "a statement can start here"
        );
    }

    #[test]
    fn a_new_statement_starts_after_a_semicolon() {
        assert_eq!(labels("SELECT 1;\nsel|")[0], "select");
    }
}
