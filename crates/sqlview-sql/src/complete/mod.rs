//! Completion: what to suggest at the cursor, from the scope and the schema.
//!
//! The suggestions that make this worth having:
//! - after `alias.`, exactly that table's columns;
//! - in a select list, every visible column, qualified where a name is ambiguous;
//! - after `JOIN`, whole `table alias ON …` clauses built from foreign keys;
//! - after `ON`, the foreign-key conditions between the newest table and the others.
//!
//! # How a keystroke flows
//!
//! Take `SELECT * FROM sales.orders o JOIN |`. Each step names the function
//! to open.
//!
//! 1. [`complete`] handles the places that aren't plain SQL first: inside a
//!    string (`values::inside_string`), inside a function's SQL body
//!    (`routine::sql_body_around`, which completes the body as a script of
//!    its own), inside a comment, and a quoted name not yet closed.
//! 2. `complete_in` finds the statement around the cursor
//!    (`Statement::around`, which also steps into a trigger's body) and its
//!    scope (`Statement::analyze`, see [`crate::scope`]): here the source
//!    `sales.orders o`, the place `Tables` (from [`crate::clause::Place`],
//!    the one answer to "which clause is the cursor in") and the context
//!    `JoinedTable`.
//! 3. `Completer::new` reads what the whole menu depends on once: the column a value is compared with
//!    (`values::compared_column`), and the subqueries, CTEs and views seen
//!    as tables (`derived_relations`).
//! 4. `Completer::candidates` gathers: the grammar (`next::expected`) says
//!    which words may come next; where it has no opinion, as after `JOIN`,
//!    `by_context` maps the scope's context to generators, here
//!    `join_clauses` and `tables_linked_first`.
//! 5. `matching::rank` drops what doesn't match the word typed and orders
//!    the rest, asking `Completer::preferences` what the context prefers.
//!
//! # Gathering, reading, ordering
//!
//! `Completer` is one type whose methods do one of three things:
//!
//! - *gather* suggestions: `tables`, `columns`, `members`, `join_clauses`,
//!   `quoted_values`, `functions`, `keywords`, … each returning a list;
//! - *read what's written*: `qualifier_token`, `compared_with_member`,
//!   `enclosing_function`, `joined_sources`, `target_source`, and in
//!   `sources.rs` what a name in `FROM` stands for. Everything reads the
//!   statement through its tokens (`crate::tokens::Tokens`), never its raw
//!   text, so a keyword inside a string, a comment or a quoted name is never
//!   taken for the statement's own;
//! - *decide order*: the `*_first` and `order_*` functions reorder one
//!   generator's list; `preferences.rs` and `matching.rs` order the whole
//!   menu. `matching.rs` explains how these layers combine.
//!
//! # Changing a ranking rule
//!
//! Find the rule from a corpus case that shows it (`tests/completion/`),
//! run the case you have in mind through the probe (`tests/corpus.rs` says
//! how), change the rule, and run the corpus: the pass count must not drop.
//! A rule that is a judgement call gets a line in
//! `docs/discussions/completion-rulings.md`, and its comment says why in
//! the terms of the person typing.
//!
//! # Positions
//!
//! Only [`complete`] and `complete_in` hold byte offsets in the whole text
//! (`cursor`, [`Completions::replace`]). Everything past them works in one
//! statement: a byte offset there (`scope.prefix_start`, `Source::position`,
//! a group's range) counts from the statement's start, and
//! `Statement::offset_of` and `Statement::in_text` cross between the two.
//! A token index (`index`, `last`, `open`) counts the statement's meaningful
//! tokens; `Tokens::last_before` finds the token before an offset.
//!
//! # Where things live
//!
//! `Completer`'s methods live with what they suggest:
//!
//! - `statement.rs`: the statement around the cursor, lexed on its own.
//! - `next/`: the grammar: which keywords can come next (`mod.rs` for
//!   queries, `ddl.rs` for `CREATE`, `ALTER` and `DROP`, `other_statements.rs`
//!   for `PRAGMA`, transactions and the like).
//! - `tables.rs`: tables, views, CTEs and schemas.
//! - `columns.rs`: columns, of everything in scope or of one alias (`members`).
//! - `sources.rs`: what a name in `FROM` stands for and which columns it
//!   provides; subqueries, CTEs and views seen as tables, with their keys.
//! - `joins.rs`: join clauses, `ON` conditions, and the other end of a
//!   foreign key while typing a column (`key_partners`).
//! - `values.rs`: the values an enum or `CHECK` allows, and which column a
//!   value is compared with.
//! - `functions.rs`: functions and type names.
//! - `keyword_suggestions.rs`: keywords, in the case being typed.
//! - `identifiers.rs`: writing a name bare or quoted; schema and window names.
//! - `catalog.rs`: tables beyond the schema: created by the script, or built in.
//! - `trigger.rs`: `NEW` and `OLD` inside a trigger.
//! - `matching.rs`: matching what's typed, and the final order of the menu.
//! - `preferences.rs`: what the context prefers among equal matches, and
//!   whether aggregates are allowed here.
//! - `routine.rs`: the SQL inside a function's dollar-quoted body.

mod catalog;
mod columns;
mod functions;
mod identifiers;
mod joins;
mod keyword_suggestions;
mod matching;
mod next;
mod preferences;
mod routine;
mod sources;
mod statement;
mod tables;
#[cfg(test)]
mod tests;
mod trigger;
mod values;

use std::ops::Range;

use crate::clause::Clause;
use crate::schema::{Relation, Schema};
use crate::scope::{Context, Scope};
use crate::tokens::Tokens;
use crate::{Dialect, Token, TokenKind};
use keyword_suggestions::{AFTER_TABLE_KEYWORDS, STARTING_KEYWORDS};
use matching::rank;
use next::Next;
use statement::Statement;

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
    /// What it names, for ordering suggestions without reading their labels.
    names: Names,
}

/// What a suggestion names, when ordering it needs to know. Where in the
/// suggestion to find the name is recorded as it's made, so nothing has to
/// be read back out of the text, and nothing more is allocated.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Names {
    /// A column, its own name the label's end from byte `name_at` on:
    /// `o.status` names `status`.
    Column {
        name_at: usize,
    },
    /// A table or view, in the namespace its detail shows.
    Table,
    /// A CTE of the statement.
    Cte,
    Nothing,
}

impl Suggestion {
    /// The column it names, if it names one.
    fn column(&self) -> Option<&str> {
        match self.names {
            Names::Column { name_at } => self.label.get(name_at..),
            _ => None,
        }
    }

    /// The namespace of the table or view it names, if it names one.
    fn namespace(&self) -> Option<&str> {
        (self.names == Names::Table).then_some(self.detail.as_str())
    }

    fn is_cte(&self) -> bool {
        self.names == Names::Cte
    }
}

/// What a suggestion is. Declared in menu order: among equally good
/// matches, an earlier kind comes first (`matching::rank`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SuggestionKind {
    /// One of the values a column allows (an enum's, or a `CHECK`'s): only
    /// those can go there, so they lead.
    Value,
    /// A keyword the grammar expects right here: `BY` after `GROUP`.
    Expected,
    /// A whole join clause or condition from a foreign key.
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

impl Completions {
    /// The same completions, for a text that starts `offset` bytes into a larger one.
    fn moved_by(mut self, offset: usize) -> Completions {
        self.replace = self.replace.start + offset..self.replace.end + offset;
        self
    }
}

const MAX_SUGGESTIONS: usize = 200;

/// Suggestions for the cursor at byte `cursor` of `text`.
pub fn complete(text: &str, cursor: usize, schema: &Schema, dialect: Dialect) -> Completions {
    // A cursor from a UTF-16 slip could land inside a character: step back to its start.
    let cursor = text.floor_char_boundary(cursor);
    let lexed = crate::tokenize(text, dialect);
    if let Some(completions) = values::inside_string(text, &lexed, cursor, schema, dialect) {
        return completions;
    }
    // A function's body written in SQL is a script of its own.
    if let Some(body) = routine::sql_body_around(text, &lexed, cursor) {
        let completions = complete(&text[body.clone()], cursor - body.start, schema, dialect);
        return completions.moved_by(body.start);
    }
    if crate::quoting::inside_text_or_comment(text, &lexed, cursor) {
        return Completions {
            replace: cursor..cursor,
            suggestions: Vec::new(),
        };
    }
    // A quoted name still being typed (`ua."dis|`) has no closing quote yet,
    // so it swallows the rest of the query. Read the query as if the quote
    // closed where the name ends.
    if let Some(name_end) = open_quote_ends(text, &lexed, cursor) {
        let closed = format!("{}\"{}", &text[..name_end], &text[name_end..]);
        let lexed = crate::tokenize(&closed, dialect);
        let mut completions = complete_in(&closed, &lexed, cursor, schema, dialect);
        completions.replace.end = completions.replace.end.min(name_end);
        return completions;
    }
    complete_in(text, &lexed, cursor, schema, dialect)
}

/// The token the cursor is in or right after, by its index. Tokens cover the
/// text end to end, so it's found by bisection, not by reading a long script.
fn token_around(lexed: &[Token], cursor: usize) -> Option<usize> {
    let index = lexed.partition_point(|token| token.range.end < cursor);
    lexed
        .get(index)
        .is_some_and(|token| token.range.start < cursor)
        .then_some(index)
}

/// Where a quoted name that the cursor is in, and that was never closed, ends.
fn open_quote_ends(text: &str, lexed: &[Token], cursor: usize) -> Option<usize> {
    let at = token_around(lexed, cursor)
        .filter(|&index| lexed[index].kind == TokenKind::QuotedIdentifier)?;
    let name_end = cursor
        + text[cursor..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
    let token = &lexed[at];
    let never_closed = !crate::quoting::is_closed(&text[token.range.clone()]);
    (never_closed || closed_by_a_later_name(text, &lexed[at..], name_end)).then_some(name_end)
}

/// Whether the quoted name `quoted` starts with only looks closed: typed
/// before other quoted names (`ua."dis| FROM "UserAccounts" ua`), it ends at
/// the next one's opening quote, and the statement's last quote is left open.
/// `name_end` is where the word at the cursor ends.
fn closed_by_a_later_name(text: &str, quoted: &[Token], name_end: usize) -> bool {
    let (Some(first), Some(last)) = (quoted.first(), quoted.last()) else {
        return false;
    };
    let runs_past_the_word = name_end + 1 < first.range.end;
    let last_quote_is_open = quoted.len() > 1
        && last.kind == TokenKind::QuotedIdentifier
        && !crate::quoting::is_closed(&text[last.range.clone()]);
    runs_past_the_word && last_quote_is_open
}

/// Completions in `text`, which `lexed` holds the tokens of.
fn complete_in(
    text: &str,
    lexed: &[Token],
    cursor: usize,
    schema: &Schema,
    dialect: Dialect,
) -> Completions {
    let statement = Statement::around(text, lexed, cursor, dialect);
    let extra = extra_relations(text, lexed, statement.range.start, dialect);
    let scope = statement.analyze(cursor, dialect);
    let completer = Completer::new(
        schema,
        dialect,
        &scope,
        statement.tokens.all(),
        &extra,
        statement.trigger.clone(),
    );

    let mut suggestions = completer.candidates();
    if completer.typing_quoted_name() {
        suggestions.retain(|suggestion| {
            !matches!(
                suggestion.kind,
                SuggestionKind::Keyword | SuggestionKind::Expected | SuggestionKind::Function
            )
        });
    }

    let preferences = completer.preferences();
    rank(&mut suggestions, &scope.prefix, |suggestion| {
        preferences.prefer(suggestion)
    });
    suggestions.truncate(MAX_SUGGESTIONS);

    // Accepting mid-word replaces the whole word, not just the part before the cursor.
    let word = scope.prefix_start..scope.word_end.max(statement.offset_of(cursor));
    Completions {
        replace: statement.in_text(word),
        suggestions,
    }
}

/// Tables the schema doesn't have but the statement at byte `statement_start`
/// can use: those the script creates before it, and the database's built-in ones.
fn extra_relations(
    text: &str,
    lexed: &[Token],
    statement_start: usize,
    dialect: Dialect,
) -> Vec<(String, Relation)> {
    let before = lexed.partition_point(|token| token.range.end <= statement_start);
    let mut extra = catalog::created_by(&text[..statement_start], &lexed[..before], dialect);
    extra.extend(catalog::built_in(dialect).iter().cloned());
    extra
}

struct Completer<'a> {
    schema: &'a Schema,
    dialect: Dialect,
    scope: &'a Scope,
    /// The statement's meaningful tokens: everything reads what's written through them.
    tokens: Tokens<'a>,
    /// The column the word being typed is compared with or assigned to, if
    /// any: `status` in `WHERE o.status = |` and in `SET status = |`.
    compared: Option<values::ColumnRef>,
    /// The subqueries, CTEs and views in `FROM`, seen as tables: their
    /// columns, and the foreign keys those columns carry from the tables
    /// they come from.
    derived: Vec<sources::DerivedTable>,
    /// Tables the schema doesn't have: created earlier in the script, or
    /// built into the database. By namespace.
    extra: &'a [(String, Relation)],
    /// The trigger being written, when the statement is a `CREATE TRIGGER`.
    trigger: Option<trigger::Trigger>,
}

impl<'a> Completer<'a> {
    /// A completer for the statement `tokens` are of, at the cursor `scope` is for.
    fn new(
        schema: &'a Schema,
        dialect: Dialect,
        scope: &'a Scope,
        tokens: Tokens<'a>,
        extra: &'a [(String, Relation)],
        trigger: Option<trigger::Trigger>,
    ) -> Self {
        let mut completer = Completer {
            schema,
            dialect,
            scope,
            tokens,
            compared: values::compared_column(tokens, scope.prefix_start),
            derived: Vec::new(),
            extra,
            trigger,
        };
        // Derived tables are read through the completer itself, so they come last.
        completer.derived = completer.derived_relations();
        completer
    }
}

/// Choosing what to gather: each place in a statement, and what it offers.
impl Completer<'_> {
    /// Everything that may go at the cursor, unranked. The grammar speaks
    /// first; where it has no opinion, the scope's context decides.
    fn candidates(&self) -> Vec<Suggestion> {
        if self.naming_a_pragma() {
            return self.literal_words(next::PRAGMAS);
        }
        // Inside a string or comment, or after `alias.`, the scope knows best.
        if matches!(
            self.scope.context,
            Context::Nothing | Context::Member { .. }
        ) {
            return self.by_context();
        }
        let expected = next::expected(
            self.tokens,
            self.scope.place,
            self.scope.prefix_start,
            &self.scope.prefix,
            self.dialect,
        );
        match expected {
            Some(next) => self.by_grammar(next),
            None => self.by_context(),
        }
    }

    /// `PRAGMA schema.|`: a pragma's name, not one of the schema's tables.
    fn naming_a_pragma(&self) -> bool {
        self.tokens.is(0, "PRAGMA") && matches!(self.scope.context, Context::Member { .. })
    }

    /// What the grammar's expectation offers.
    fn by_grammar(&self, next: Next) -> Vec<Suggestion> {
        match next {
            Next::Nothing => Vec::new(),
            Next::Only(keywords) => self.expected_keywords(keywords),
            Next::First(keywords) => [self.expected_keywords(keywords), self.by_context()].concat(),
            Next::Also(keywords) => [self.by_context(), self.keywords(keywords)].concat(),
            Next::Sources => self.source_names(),
            Next::TargetColumns { listed } => self.target_columns(&listed),
            Next::Types => self.types(),
            Next::Windows => self.windows(),
            Next::Literal(words) => self.literal_words(words),
            Next::Tables { views, namespace } => self.tables_where(views, namespace.as_deref()),
            Next::Views => self
                .tables()
                .into_iter()
                .filter(|suggestion| suggestion.kind == SuggestionKind::View)
                .collect(),
            Next::Databases => self.databases(),
            Next::Schemas => self.schemas(),
            Next::ReferencedColumns => self.referenced_table_columns(),
            Next::Expression => [
                self.keywords(&["NULL", "TRUE", "FALSE", "CURRENT_TIMESTAMP", "CURRENT_DATE"]),
                self.functions(),
            ]
            .concat(),
            Next::Values => [
                self.quoted_values(),
                self.expected_keywords(&["DEFAULT", "NULL"]),
                self.functions(),
            ]
            .concat(),
        }
    }

    /// What the scope's context offers. Where an arm gathers several kinds,
    /// it lists them in the order they lead when ranking leaves them tied.
    fn by_context(&self) -> Vec<Suggestion> {
        match &self.scope.context {
            Context::Nothing => Vec::new(),
            // A statement in a trigger's body: the changes a trigger can make, or its end.
            Context::Statement if self.trigger.is_some() => self.keywords(&[
                "END",
                "INSERT INTO",
                "UPDATE",
                "DELETE FROM",
                "SELECT",
                "REPLACE INTO",
            ]),
            Context::Statement => self.keywords(self.statement_keywords()),
            Context::Table => self.tables(),
            // Retyping the table of a join that already has its alias or `ON`:
            // just the table.
            Context::JoinedTable
                if self.join_already_written() || self.joins_without_condition() =>
            {
                self.tables_linked_first()
            }
            Context::JoinedTable => [self.join_clauses(), self.tables_linked_first()].concat(),
            // Right after a table people often type an alias; offer the next
            // clause only once two letters make the intent clear.
            Context::AfterTable if self.scope.prefix.chars().count() < 2 => Vec::new(),
            Context::AfterTable => self.keywords(AFTER_TABLE_KEYWORDS),
            Context::Keyword => Vec::new(),
            Context::JoinCondition => [self.join_conditions(), self.columns()].concat(),
            Context::SharedColumns => self.shared_columns(),
            // A value the compared column allows, then its key's other end,
            // then any column, an alias to qualify one, a function, a keyword.
            Context::Column => {
                let partners = self.key_partners();
                let columns = self.columns_besides(&partners);
                [
                    self.quoted_values(),
                    partners,
                    columns,
                    self.source_names(),
                    self.functions_allowed_here(),
                    self.keywords(STARTING_KEYWORDS),
                ]
                .concat()
            }
            Context::Member { qualifier } => self.members(qualifier),
        }
    }
}

/// Reading what's written before the cursor.
impl<'a> Completer<'a> {
    /// The clause the word being typed is in.
    fn clause(&self) -> Option<Clause> {
        self.scope.place.clause()
    }

    /// The statement's tokens before the word being typed.
    fn before(&self) -> Tokens<'a> {
        self.tokens.before(self.scope.prefix_start)
    }

    /// Whether the word being typed is a quoted name (`"or|`): a name, never
    /// a keyword or a function.
    fn typing_quoted_name(&self) -> bool {
        self.tokens
            .starting_at(self.scope.prefix_start)
            .is_some_and(|index| self.tokens.kind(index) == Some(TokenKind::QuotedIdentifier))
    }

    /// The function whose parentheses the cursor is directly in: `lower(|`.
    fn enclosing_function(&self) -> Option<&'a str> {
        let before = self.before();
        let open = before.open_at_end()?;
        before.word(open.checked_sub(1)?)
    }

    /// Whether a word starting at byte `start` is a query's first sort key:
    /// right after its `ORDER BY`, not a window's or a call's.
    fn starts_sort_keys(&self, start: usize) -> bool {
        let place = self.scope.place;
        let follows_order_by =
            place.is(Clause::OrderBy) && place.keyword() == self.tokens.last_before(start);
        follows_order_by && self.enclosing_function().is_none()
    }

    /// Whether a value at the cursor is assigned to a column, not compared
    /// with one: `SET a = |`, not `SET a = CASE WHEN b = |`.
    fn in_assignment(&self) -> bool {
        let place = self.scope.place;
        let Some(set) = place.keyword().filter(|_| place.is(Clause::Set)) else {
            return false;
        };
        let before = self.before();
        !before
            .same_level_before(before.len())
            .take_while(|&index| index > set)
            .any(|index| before.is_any(index, &["WHEN", "AND", "OR"]))
    }

    /// In `qualifier.|`, the qualifier's token index.
    fn qualifier_token(&self) -> Option<usize> {
        let dot = self.tokens.last_before(self.scope.prefix_start)?;
        (self.tokens.kind(dot) == Some(TokenKind::Dot))
            .then(|| dot.checked_sub(1))
            .flatten()
    }

    /// Where `qualifier.` starts, in bytes from the statement's start, so
    /// what's before it can be read: `WHERE x.id = y.|` compares with `x.id`.
    /// Where the word starts when there's no qualifier.
    fn qualifier_start(&self) -> usize {
        self.qualifier_token()
            .map_or(self.scope.prefix_start, |qualifier| {
                self.tokens[qualifier].range.start
            })
    }

    /// The index of the token just before `qualifier.`.
    fn token_before_qualifier(&self) -> Option<usize> {
        self.qualifier_token()?.checked_sub(1)
    }

    /// Whether the word just before `qualifier.` is one of `keywords`: the
    /// `JOIN` of `JOIN billing.|`.
    fn word_before_qualifier_is(&self, keywords: &[&str]) -> bool {
        self.token_before_qualifier()
            .is_some_and(|index| self.tokens.is_any(index, keywords))
    }

    /// The column compared with `qualifier.|`: the `TrackId` of `TrackId = NEW.|`.
    fn compared_with_member(&self) -> Option<values::ColumnRef> {
        values::compared_column(self.tokens, self.qualifier_start())
    }
}

/// A column a source provides: its name and type.
struct ColumnOf<'a> {
    name: &'a str,
    type_name: &'a str,
    /// The only values it can hold, when the schema lists them.
    values: &'a [String],
}

impl<'a> ColumnOf<'a> {
    /// The `rowid` every SQLite table has without declaring it.
    const ROWID: ColumnOf<'static> = ColumnOf {
        name: "rowid",
        type_name: "integer",
        values: &[],
    };

    /// A schema relation's columns.
    fn all_of(relation: &'a Relation) -> Vec<ColumnOf<'a>> {
        relation
            .columns
            .iter()
            .map(|column| ColumnOf {
                name: &column.name,
                type_name: &column.type_name,
                values: &column.values,
            })
            .collect()
    }
}
