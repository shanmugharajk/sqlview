//! What's in scope at the cursor: the tables a statement can refer to there,
//! under which names, and what kind of thing the cursor is about to type.
//!
//! This works on tokens, not a full parse, so it copes with the half-written
//! SQL an editor holds. Parentheses decide visibility: a table named in a
//! subquery's `FROM` is visible only inside that subquery, while the outer
//! query's tables are visible everywhere inside it.

use std::ops::Range;

use crate::tokens::{TokenList, Tokens};
use crate::{Dialect, Token, TokenKind, tokenize};

/// What the cursor sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Tables, views, CTEs and subqueries visible at the cursor, in the order
    /// they appear in the statement.
    pub sources: Vec<Source>,
    /// CTEs defined by the statement's `WITH` clause, usable as table names.
    pub ctes: Vec<Cte>,
    /// Every table reference in the statement, visible or not, for expanding
    /// `*` in CTEs and subqueries.
    pub all_sources: Vec<Source>,
    /// Whether the statement writes its keywords in lowercase, so suggestions can match.
    pub lowercase_keywords: bool,
    /// Whether the `WITH` is `WITH RECURSIVE`, so a CTE can name itself.
    pub recursive: bool,
    /// The names the cursor's own query outputs (its select list), which
    /// `ORDER BY` can use: `count(*) AS headcount` → `headcount`.
    pub output_names: Vec<String>,
    pub context: Context,
    /// The parenthesis group the cursor is in (the whole statement at the top level).
    pub cursor_group: Range<usize>,
    /// The word being typed, which suggestions replace.
    pub prefix: String,
    /// Where the word being typed starts, in bytes from the statement's start.
    pub prefix_start: usize,
    /// Where the word being typed ends, after the cursor: the rest of the
    /// word, and a quoted name's closing quote.
    pub word_end: usize,
}

/// One table-like thing the query reads from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The alias, if it has one.
    pub alias: Option<String>,
    pub relation: SourceRelation,
    /// Where it's named in the statement, in bytes.
    pub position: usize,
    /// The parenthesis group whose `FROM` names it.
    pub group: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRelation {
    /// A table, view or CTE, by name. The namespace is given only when the SQL qualified it.
    Named {
        namespace: Option<String>,
        name: String,
    },
    /// A table or table function whose alias renames its columns
    /// (`generate_series(1, 3) AS g (n)`): only the names it gives are known.
    Renamed {
        namespace: Option<String>,
        name: String,
        columns: Vec<String>,
    },
    /// A subquery in `FROM`, with the columns its select list produces.
    Derived {
        columns: Vec<String>,
        /// The subquery's inside, to expand `*` from the tables it reads.
        body: Range<usize>,
        /// `LATERAL (…)`: it can see the tables before it.
        lateral: bool,
        /// For each column, the column of the body's tables it plainly reads, if any.
        origins: Vec<Option<String>>,
    },
}

impl SourceRelation {
    /// The same relation, its columns named `columns` by an alias's column list.
    fn renamed(self, columns: Vec<String>) -> SourceRelation {
        match self {
            SourceRelation::Named { namespace, name }
            | SourceRelation::Renamed {
                namespace, name, ..
            } => SourceRelation::Renamed {
                namespace,
                name,
                columns,
            },
            SourceRelation::Derived {
                body,
                lateral,
                origins,
                ..
            } => SourceRelation::Derived {
                columns,
                body,
                lateral,
                origins,
            },
        }
    }
}

impl Source {
    /// The name SQL uses for this source: its alias, or else the table's own name.
    pub fn reference_name(&self) -> Option<&str> {
        match (&self.alias, &self.relation) {
            (Some(alias), _) => Some(alias),
            (None, SourceRelation::Named { name, .. }) => Some(name),
            (None, SourceRelation::Renamed { .. } | SourceRelation::Derived { .. }) => None,
        }
    }
}

/// A common table expression from the `WITH` clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cte {
    pub name: String,
    /// Its columns: the explicit column list, or what its select list produces.
    /// `*` and `alias.*` entries stand for columns that need the schema to expand.
    pub columns: Vec<String>,
    /// The CTE's body, to expand `*` from the tables it reads.
    pub body: Range<usize>,
    /// For each column, the column of the body's tables it plainly reads, if
    /// any (`Device AS d` → `Device`), so it keeps that column's allowed values.
    pub origins: Vec<Option<String>>,
}

/// What kind of thing the cursor is about to type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Context {
    /// The start of a statement: a keyword.
    Statement,
    /// A table, after `FROM`, `UPDATE`, `INTO`, or a comma in a `FROM` list.
    Table,
    /// A table after `JOIN`, where a whole join clause is also worth offering.
    JoinedTable,
    /// Right after a table name: an alias, or the next clause's keyword.
    AfterTable,
    /// A new join condition, right after `ON` (or `AND` within one).
    JoinCondition,
    /// Inside `JOIN … USING (`: the columns both sides of the join have.
    SharedColumns,
    /// Anything that takes a column: the select list, `WHERE`, `ORDER BY`, …
    Column,
    /// After `qualifier.`: the columns of that alias or table, or the
    /// tables of that schema.
    Member { qualifier: String },
    /// Inside a string or a comment: nothing to suggest.
    Nothing,
}

/// Works out the scope at byte `cursor` of `statement`.
pub fn analyze(statement: &str, cursor: usize, dialect: Dialect) -> Scope {
    let lexed = tokenize(statement, dialect);
    let tokens = TokenList::from_lexed(statement, &lexed);
    analyze_lexed(statement, &lexed, tokens.all(), cursor, dialect)
}

/// [`analyze`], for a statement already lexed: `lexed` as [`tokenize`] made
/// it, and `tokens` its meaningful ones.
pub(crate) fn analyze_lexed(
    statement: &str,
    lexed: &[Token],
    tokens: Tokens,
    cursor: usize,
    dialect: Dialect,
) -> Scope {
    let cursor = statement.floor_char_boundary(cursor);
    let reader = Reader::new(tokens, dialect);

    let (prefix, prefix_start, word_end) = word_being_typed(statement, lexed, cursor);
    let ctes = reader.ctes();
    let all_sources = reader.sources();
    let cursor_group = reader.group_containing(prefix_start);
    let set_operations = reader.set_operations();
    let sources: Vec<Source> = visible_sources(&all_sources, &ctes, &cursor_group, statement.len())
        .into_iter()
        // `A UNION B`: each side is its own query, blind to the other's tables.
        .filter(|source| {
            let (from, to) = if source.position < prefix_start {
                (source.position, prefix_start)
            } else {
                (prefix_start, source.position)
            };
            !set_operations
                .iter()
                .any(|(group, at)| *group == source.group && from < *at && *at < to)
        })
        .collect();
    let output_names = reader.output_names(&cursor_group);
    let recursive = reader.is_recursive();
    let context = if inside_text_or_comment(statement, lexed, cursor)
        || ends_a_number(tokens, cursor)
        || (!prefix.is_empty() && ends_a_number(tokens, prefix_start))
    {
        Context::Nothing
    } else {
        reader.context_at(prefix_start)
    };
    let lowercase_keywords = (0..tokens.len())
        .map(|index| tokens.text_of(index))
        .find(|word| crate::is_keyword(word, dialect))
        .is_some_and(|keyword| !keyword.chars().any(|c| c.is_ascii_uppercase()));
    Scope {
        sources,
        ctes,
        all_sources,
        lowercase_keywords,
        recursive,
        output_names,
        context,
        cursor_group,
        prefix,
        prefix_start,
        word_end,
    }
}

/// The sources the cursor can see: those whose query encloses the cursor.
/// A CTE body or a subquery in FROM is its own query, so from inside one the
/// outer query's tables aren't visible.
fn visible_sources(
    all_sources: &[Source],
    ctes: &[Cte],
    cursor_group: &Range<usize>,
    statement_len: usize,
) -> Vec<Source> {
    let encloses = |outer: &Range<usize>, inner: &Range<usize>| {
        outer.start <= inner.start && inner.end <= outer.end
    };
    let subquery_bodies = all_sources
        .iter()
        // A lateral subquery sees the tables before it, so it's no boundary.
        .filter_map(|source| match &source.relation {
            SourceRelation::Derived {
                body,
                lateral: false,
                ..
            } => Some(body.clone()),
            _ => None,
        });
    let boundary = ctes
        .iter()
        .map(|cte| cte.body.clone())
        .chain(subquery_bodies)
        .filter(|body| encloses(body, cursor_group))
        .min_by_key(|body| body.len())
        .unwrap_or(0..statement_len);
    all_sources
        .iter()
        .filter(|source| {
            encloses(&source.group, cursor_group) && encloses(&boundary, &source.group)
        })
        .cloned()
        .collect()
}

/// Keywords that end a `FROM` list. Joins don't: `FROM a JOIN b ON …, c` is still one list.
const ENDS_FROM_LIST: &[&str] = &[
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "WINDOW",
    "RETURNING",
    "SET",
    "VALUES",
    "FETCH",
    "FOR",
    "SELECT",
];

/// Keywords that start the next clause after a table, so they're never its alias.
const CLAUSE_KEYWORDS: &[&str] = &[
    // Words that follow a table in other statements, never its alias:
    // `DEFAULT VALUES`, `INDEXED BY`, `TRUNCATE t CASCADE`, `COPY t TO`.
    "DEFAULT",
    "INDEXED",
    "NOT",
    "CASCADE",
    "RESTRICT",
    "TO",
    "ADD",
    "RENAME",
    "DROP",
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "WINDOW",
    "RETURNING",
    "SET",
    "VALUES",
    "ON",
    "USING",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "FULL",
    "CROSS",
    "NATURAL",
    "LATERAL",
    "SELECT",
    "FETCH",
    "FOR",
];

/// Reads a statement's tokens for what's in scope.
struct Reader<'a> {
    text: &'a str,
    tokens: Tokens<'a>,
    /// For each token, the byte range of the innermost parenthesis group around it.
    groups: Vec<Range<usize>>,
    dialect: Dialect,
}

impl<'a> Reader<'a> {
    fn new(tokens: Tokens<'a>, dialect: Dialect) -> Self {
        Self {
            text: tokens.text(),
            tokens,
            groups: parenthesis_groups(tokens),
            dialect,
        }
    }

    fn is_clause_keyword(&self, index: usize) -> bool {
        self.tokens.is_any(index, CLAUSE_KEYWORDS)
    }

    /// The index of the `)` matching the `(` at `open`, or the last token
    /// when it's never closed. Anything but a `(` at `open` matches itself.
    fn matching_paren(&self, open: usize) -> usize {
        if self.tokens.kind(open) != Some(TokenKind::OpenParen) {
            return open;
        }
        self.tokens
            .matching(open)
            .unwrap_or(self.tokens.len().saturating_sub(1))
    }

    /// Every `UNION`, `INTERSECT` and `EXCEPT`: the group it joins queries in, and where.
    fn set_operations(&self) -> Vec<(Range<usize>, usize)> {
        (0..self.tokens.len())
            .filter(|&index| self.tokens.is_any(index, &["UNION", "INTERSECT", "EXCEPT"]))
            .map(|index| (self.groups[index].clone(), self.tokens[index].range.start))
            .collect()
    }

    /// Whether the statement's `WITH` is `WITH RECURSIVE`.
    fn is_recursive(&self) -> bool {
        let index = self.tokens.after_explain();
        self.tokens.is(index, "WITH") && self.tokens.is(index + 1, "RECURSIVE")
    }

    /// The select list's output names of the query whose group is `group`.
    fn output_names(&self, group: &Range<usize>) -> Vec<String> {
        let Some(start) = (0..self.tokens.len()).find(|&index| self.groups[index] == *group) else {
            return Vec::new();
        };
        let end = (start..self.tokens.len())
            .rev()
            .find(|&index| self.groups[index] == *group)
            .map_or(start, |last| last + 1);
        self.select_list_items(start, end)
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| !name.ends_with('*'))
            .collect()
    }

    /// The parenthesis group around byte `offset`.
    fn group_containing(&self, offset: usize) -> Range<usize> {
        let index = self.tokens.starting_before(offset);
        match self.tokens.enclosing_open(index) {
            Some(open) => self.inside_parens(open, self.matching_paren(open)),
            None => 0..self.text.len(),
        }
    }

    /// The CTEs of a leading `WITH` clause.
    fn ctes(&self) -> Vec<Cte> {
        let mut ctes = Vec::new();
        // `EXPLAIN [ANALYZE] [VERBOSE] WITH …` too.
        let mut index = self.tokens.after_explain();
        if !self.tokens.is(index, "WITH") {
            return ctes;
        }
        index += 1;
        if self.tokens.is(index, "RECURSIVE") {
            index += 1;
        }
        while let Some(name) = self.tokens.name(index) {
            index += 1;
            let mut explicit_columns = None;
            if self.tokens.kind(index) == Some(TokenKind::OpenParen) {
                let close = self.matching_paren(index);
                explicit_columns = Some(self.tokens.names_in(index + 1..close));
                index = close + 1;
            }
            if !self.tokens.is(index, "AS") {
                break;
            }
            index += 1;
            while self.tokens.is(index, "NOT") || self.tokens.is(index, "MATERIALIZED") {
                index += 1;
            }
            if self.tokens.kind(index) != Some(TokenKind::OpenParen) {
                break;
            }
            let close = self.matching_paren(index);
            let items = self.select_list_items(index + 1, close);
            let origins = items.iter().map(|(_, origin)| origin.clone()).collect();
            let columns = explicit_columns
                .unwrap_or_else(|| items.into_iter().map(|(name, _)| name).collect());
            let body = self.inside_parens(index, close);
            ctes.push(Cte {
                name,
                columns,
                body,
                origins,
            });
            index = close + 1;
            if self.tokens.kind(index) != Some(TokenKind::Comma) {
                break;
            }
            index += 1;
        }
        ctes
    }

    /// The items of the `SELECT` (or `RETURNING`) between token indexes
    /// `start..end`: each one's output name, with the column it plainly reads, if any.
    ///
    /// Each item's name is its alias (`expr AS name` or `expr name`), or the
    /// last part of a column reference (`t.id` → `id`). `*` and `t.*` are kept
    /// as written, for the caller to expand.
    fn select_list_items(&self, start: usize, end: usize) -> Vec<(String, Option<String>)> {
        // The query's own select list, or what a data change returns.
        let group = self.groups.get(start).cloned();
        let at_top = |index: usize| self.groups.get(index).cloned() == group;
        let Some(select) = (start..end)
            .find(|&index| at_top(index) && self.tokens.is(index, "SELECT"))
            .or_else(|| {
                (start..end).find(|&index| at_top(index) && self.tokens.is(index, "RETURNING"))
            })
        else {
            return Vec::new();
        };
        let mut names = Vec::new();
        let mut item: Vec<usize> = Vec::new();
        let level = self.tokens.depth(select);
        for index in select + 1..=end {
            let at_end = index == end;
            let ends_item = at_end
                || (self.tokens.depth(index) == level
                    && (self.tokens.kind(index) == Some(TokenKind::Comma)
                        || self.tokens.is(index, "FROM")));
            if ends_item {
                if let Some(name) = self.item_name(&item) {
                    names.push((name, self.item_origin(&item)));
                }
                item.clear();
                if at_end || self.tokens.is(index, "FROM") {
                    break;
                }
                continue;
            }
            item.push(index);
        }
        names
    }

    /// The column a select-list item reads, when it's just a column reference,
    /// aliased or not: `t.Device AS d` → `Device`.
    fn item_origin(&self, item: &[usize]) -> Option<String> {
        let names = |index: &usize| {
            matches!(
                self.tokens.kind(*index),
                Some(TokenKind::Word | TokenKind::QuotedIdentifier)
            )
        };
        let expression = match item.iter().position(|&index| self.tokens.is(index, "AS")) {
            Some(as_at) => &item[..as_at],
            None if item.len() >= 2
                && names(&item[item.len() - 1])
                && names(&item[item.len() - 2]) =>
            {
                &item[..item.len() - 1]
            }
            None => item,
        };
        match expression {
            [name] if names(name) => self.tokens.name(*name),
            [qualifier, dot, name]
                if names(qualifier)
                    && self.tokens.kind(*dot) == Some(TokenKind::Dot)
                    && names(name) =>
            {
                self.tokens.name(*name)
            }
            _ => None,
        }
    }

    /// The output name of one select-list item, given its token indexes.
    fn item_name(&self, item: &[usize]) -> Option<String> {
        let (&last, rest) = item.split_last()?;
        let text = &self.text[self.tokens[last].range.clone()];
        if self.tokens.kind(last) == Some(TokenKind::Operator) && text == "*" {
            // `*`, or `alias.*`.
            return Some(match rest {
                [.., qualifier, dot] if self.tokens.kind(*dot) == Some(TokenKind::Dot) => {
                    format!("{}.*", self.tokens.name(*qualifier)?)
                }
                _ => "*".to_string(),
            });
        }
        if self.tokens.kind(last) == Some(TokenKind::CloseParen) && rest.len() >= 2 {
            // An unaliased call is named after its function in Postgres
            // (`count(*)` → `count`); SQLite names it as written.
            if self.dialect == Dialect::Sqlite {
                let first = self.tokens[*rest.first()?].range.start;
                return Some(self.text[first..self.tokens[last].range.end].to_string());
            }
            let open = (0..rest.len()).rev().find(|&position| {
                self.tokens.kind(rest[position]) == Some(TokenKind::OpenParen)
                    && self.matching_paren(rest[position]) == last
            })?;
            return open
                .checked_sub(1)
                .and_then(|position| self.tokens.word(rest[position]))
                .map(str::to_lowercase);
        }
        let name = self.tokens.name(last)?;
        // An unaliased expression like `a + b` has no useful name.
        let is_plain_reference = rest.is_empty()
            || self.tokens.kind(*rest.last()?) == Some(TokenKind::Dot)
            || self.tokens.is(*rest.last()?, "AS")
            || self.tokens.kind(*rest.last()?) == Some(TokenKind::CloseParen)
            || matches!(
                self.tokens.kind(*rest.last()?),
                Some(
                    TokenKind::Word
                        | TokenKind::QuotedIdentifier
                        | TokenKind::Number
                        | TokenKind::String
                )
            );
        is_plain_reference.then_some(name)
    }

    /// Every table reference in the statement, with the parenthesis group it
    /// belongs to.
    fn sources(&self) -> Vec<Source> {
        let mut sources = Vec::new();
        // The group whose `FROM` list we're in, so commas there start a new table.
        let mut from_list_group: Option<Range<usize>> = None;
        for index in 0..self.tokens.len() {
            let group = &self.groups[index];
            let starts_reference = if self.introduces_table(index) {
                if self.tokens.is(index, "FROM") {
                    from_list_group = Some(group.clone());
                }
                true
            } else if self.tokens.kind(index) == Some(TokenKind::Comma) {
                from_list_group.as_ref() == Some(group)
            } else {
                if from_list_group.as_ref() == Some(group)
                    && self.tokens.is_any(index, ENDS_FROM_LIST)
                {
                    from_list_group = None;
                }
                false
            };
            if starts_reference && let Some(mut source) = self.source_at(index + 1) {
                source.group = group.clone();
                sources.push(source);
            }
        }
        sources
    }

    /// Whether the keyword at `index` is followed by a table: `FROM`, `JOIN`,
    /// `UPDATE`, `INTO`, or `USING` in a `DELETE`. Not `IS DISTINCT FROM`,
    /// `ON CONFLICT DO UPDATE` or `FOR UPDATE`, which only look like it.
    fn introduces_table(&self, index: usize) -> bool {
        let previous_is = |keyword| self.tokens.preceded_by(index, keyword);
        if self.tokens.is(index, "FROM") {
            // `IS [NOT] DISTINCT FROM`, but not `SELECT DISTINCT FROM t`.
            let is_distinct_from = previous_is("DISTINCT")
                && index >= 2
                && self.tokens.is_any(index - 2, &["IS", "NOT"]);
            // Nor the `FROM` of `extract(year FROM …)`, `substring(… FROM …)`, …
            let in_a_call = self.opener_of(index).is_some_and(|opener| {
                self.tokens.is_any(
                    opener,
                    &["EXTRACT", "SUBSTRING", "TRIM", "OVERLAY", "POSITION"],
                )
            });
            !is_distinct_from && !in_a_call
        } else if self.tokens.is(index, "UPDATE") {
            // Not `DO UPDATE`, `FOR UPDATE`, or a trigger's event (`AFTER UPDATE OF …`).
            !previous_is("DO")
                && !previous_is("FOR")
                && !previous_is("BEFORE")
                && !previous_is("AFTER")
                && !previous_is("OF")
                && !self.tokens.is(index + 1, "OF")
                && !self.tokens.is(index + 1, "ON")
        } else if self.tokens.is(index, "USING") {
            self.tokens.is(0, "DELETE") && self.tokens.kind(index + 1) != Some(TokenKind::OpenParen)
        } else if self.tokens.is(index, "ON") {
            self.names_indexed_table(index) || self.names_granted_table(index)
        } else if self.tokens.is(index, "TABLE") {
            previous_is("ALTER") || previous_is("LOCK")
        } else if self.tokens.is_any(index, MAINTENANCE) {
            // `VACUUM [FULL] [ANALYZE] t`: the last of the leading words.
            self.tokens.is_any(0, &["VACUUM", "ANALYZE"])
                && !self.tokens.is_any(index + 1, MAINTENANCE)
        } else {
            self.tokens
                .is_any(index, &["JOIN", "INTO", "TRUNCATE", "REFERENCES", "COPY"])
        }
    }

    /// The word just before the `(` whose group holds token `index`, if any.
    fn opener_of(&self, index: usize) -> Option<usize> {
        self.tokens.enclosing_open(index)?.checked_sub(1)
    }

    /// Whether the `ON` at `index` names what a `GRANT` or `REVOKE` is about.
    fn names_granted_table(&self, index: usize) -> bool {
        self.tokens.is_any(0, &["GRANT", "REVOKE"])
            && !(0..index).any(|before| self.tokens.is(before, "ON"))
    }

    /// Whether the `ON` at `index` names the table of a `CREATE INDEX` or
    /// `CREATE TRIGGER`: the statement's first `ON`, not one in a trigger's body.
    fn names_indexed_table(&self, index: usize) -> bool {
        self.tokens.is(0, "CREATE")
            && (0..index).any(|before| self.tokens.is_any(before, &["INDEX", "TRIGGER"]))
            && !(0..index).any(|before| self.tokens.is(before, "ON"))
    }

    /// The byte range between the `(` at `open` and the `)` at `close`.
    fn inside_parens(&self, open: usize, close: usize) -> Range<usize> {
        let start = self.tokens[open].range.end;
        let end = match self.tokens.get(close) {
            Some(token) if token.kind == TokenKind::CloseParen && close > open => token.range.start,
            _ => self.text.len(),
        };
        start..end
    }

    /// The table reference starting at token `index`, if there is one.
    fn source_at(&self, index: usize) -> Option<Source> {
        let (index, lateral) = self.past_reference_prefix(index);
        let position = self.tokens.get(index)?.range.start;
        let (relation, after) = if self.tokens.kind(index) == Some(TokenKind::OpenParen) {
            self.subquery_at(index, lateral)
        } else {
            self.named_relation_at(index)?
        };
        let alias_index = if self.tokens.is(after, "AS") {
            after + 1
        } else {
            after
        };
        let alias = self.alias_at(alias_index);
        // Columns renamed with the alias: `AS x (num, letter)`.
        let relation = match alias {
            Some(_) if self.tokens.kind(alias_index + 1) == Some(TokenKind::OpenParen) => {
                let close = self.matching_paren(alias_index + 1);
                relation.renamed(self.tokens.names_in(alias_index + 2..close))
            }
            _ => relation,
        };
        Some(Source {
            alias,
            relation,
            position,
            group: 0..0,
        })
    }

    /// Where a table reference at `index` really starts, past `LATERAL`,
    /// `ONLY`, `TABLE` and SQLite's `UPDATE OR IGNORE`; and whether it's `LATERAL`.
    fn past_reference_prefix(&self, mut index: usize) -> (usize, bool) {
        let mut lateral = false;
        while self.tokens.is_any(index, &["LATERAL", "ONLY", "TABLE"]) {
            lateral |= self.tokens.is(index, "LATERAL");
            index += 1;
        }
        if self.tokens.is(index, "OR")
            && self.tokens.is_any(
                index + 1,
                &["REPLACE", "IGNORE", "ABORT", "FAIL", "ROLLBACK"],
            )
        {
            index += 2;
        }
        (index, lateral)
    }

    /// The subquery whose `(` is token `open`, and the index after its `)`.
    fn subquery_at(&self, open: usize, lateral: bool) -> (SourceRelation, usize) {
        let close = self.matching_paren(open);
        let (columns, origins) = self.select_list_items(open + 1, close).into_iter().unzip();
        let relation = SourceRelation::Derived {
            columns,
            body: self.inside_parens(open, close),
            lateral,
            origins,
        };
        (relation, close + 1)
    }

    /// The `[schema.]name` at token `index`, or a table function's call
    /// (`generate_series(1, 10)`), and the index after it. `None` when a
    /// clause keyword is where the table should be: it isn't written yet.
    fn named_relation_at(&self, index: usize) -> Option<(SourceRelation, usize)> {
        if self.is_clause_keyword(index) {
            return None;
        }
        let mut parts = vec![self.tokens.name(index)?];
        let mut next = index + 1;
        while self.tokens.kind(next) == Some(TokenKind::Dot) {
            match self.tokens.name(next + 1) {
                Some(part) => parts.push(part),
                None => break,
            }
            next += 2;
        }
        let name = parts.pop()?;
        let namespace = parts.pop();
        if self.tokens.kind(next) == Some(TokenKind::OpenParen) {
            next = self.matching_paren(next) + 1;
        }
        Some((SourceRelation::Named { namespace, name }, next))
    }

    /// The alias at token `index`, if one is there: a name, but not the
    /// keyword of the next clause.
    fn alias_at(&self, index: usize) -> Option<String> {
        match self.tokens.kind(index)? {
            TokenKind::QuotedIdentifier => self.tokens.name(index),
            TokenKind::Word if !self.is_clause_keyword(index) => self.tokens.name(index),
            _ => None,
        }
    }

    /// What the cursor at byte `offset` (the start of the word being typed) is about to type.
    fn context_at(&self, offset: usize) -> Context {
        let before = self.tokens.ending_by(offset);
        let Some(previous) = before.checked_sub(1) else {
            return Context::Statement;
        };

        if self.tokens.kind(previous) == Some(TokenKind::Dot) {
            return match previous
                .checked_sub(1)
                .and_then(|index| self.tokens.name(index))
            {
                Some(qualifier) => Context::Member { qualifier },
                None => Context::Nothing,
            };
        }
        if self.tokens.is(previous, "JOIN") {
            return Context::JoinedTable;
        }
        if self.introduces_table(previous) || self.tokens.is(previous, "TABLE") {
            return Context::Table;
        }
        if self.tokens.is(previous, "ON")
            || (self.tokens.is(previous, "AND") && self.in_join_condition(previous))
        {
            return Context::JoinCondition;
        }

        self.clause_context(previous)
    }

    /// What the clause the cursor is in takes, looking back through its
    /// parenthesis group from token `previous`, the last before the cursor.
    fn clause_context(&self, previous: usize) -> Context {
        let mut since_clause = 0usize;
        for index in self.tokens.same_level_before(previous + 1) {
            if self.introduces_table(index) {
                // `FROM a, |` wants a table; `FROM orders o |` wants a keyword.
                return if self.tokens.kind(previous) == Some(TokenKind::Comma) {
                    Context::Table
                } else {
                    Context::AfterTable
                };
            }
            if self.tokens.is_any(index, TAKE_COLUMNS) {
                return Context::Column;
            }
            since_clause += 1;
        }
        if let Some(open) = self.tokens.enclosing_open(previous + 1) {
            return if self.tokens.preceded_by(open, "USING") {
                Context::SharedColumns
            } else {
                Context::Column
            };
        }
        if since_clause == 0 {
            Context::Statement
        } else {
            Context::Column
        }
    }

    /// Whether the token at `index` is part of a join's `ON` condition: the
    /// nearest clause keyword before it, at the same nesting, is `ON`.
    fn in_join_condition(&self, index: usize) -> bool {
        self.tokens
            .same_level_before(index)
            .find(|&previous| {
                self.tokens.is_any(
                    previous,
                    &["ON", "WHERE", "SELECT", "JOIN", "FROM", "HAVING", "SET"],
                )
            })
            .is_some_and(|clause| self.tokens.is(clause, "ON"))
    }
}

/// Keywords whose clause takes columns, read back from the cursor.
const TAKE_COLUMNS: &[&str] = &[
    "ON",
    "SELECT",
    "WHERE",
    "AND",
    "OR",
    "BY",
    "HAVING",
    "SET",
    "WHEN",
    "THEN",
    "ELSE",
    "USING",
    "RETURNING",
    "NOT",
];

/// For each token, the byte range of the innermost parenthesis group around it.
/// The whole statement is the outermost group.
fn parenthesis_groups(tokens: Tokens) -> Vec<Range<usize>> {
    let statement_end = tokens.text().len();
    let mut groups = Vec::with_capacity(tokens.len());
    // The groups open at each token, innermost last.
    let mut open: Vec<Range<usize>> = Vec::new();
    open.push(0..statement_end);
    for index in 0..tokens.len() {
        let closes_a_group =
            tokens.kind(index) == Some(TokenKind::CloseParen) && tokens.matching(index).is_some();
        if closes_a_group {
            open.pop();
        }
        groups.push(open.last().expect("the statement is always open").clone());
        if tokens.kind(index) == Some(TokenKind::OpenParen) {
            let end = tokens
                .matching(index)
                .map_or(statement_end, |close| tokens[close].range.start);
            open.push(tokens[index].range.end..end);
        }
    }
    groups
}

/// The word being typed at the cursor: the part before the cursor, where the
/// word starts, and where it ends. Inside a quoted name (`"Us|`) the word is
/// the text after the quote, and it spans the quotes, so a suggestion
/// replaces them too. Empty when the cursor follows a space or punctuation.
fn word_being_typed(text: &str, tokens: &[Token], cursor: usize) -> (String, usize, usize) {
    let token = tokens
        .iter()
        .find(|token| token.range.start < cursor && cursor <= token.range.end);
    let word_end = |from: usize| {
        from + text[from..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>()
    };
    match token {
        Some(token) if token.kind == TokenKind::Word => {
            let start = token.range.start;
            (text[start..cursor].to_string(), start, word_end(cursor))
        }
        Some(token) if token.kind == TokenKind::QuotedIdentifier => {
            let start = token.range.start;
            let closed = is_closed(&text[token.range.clone()]);
            if closed && cursor == token.range.end {
                return (String::new(), cursor, cursor); // Just past the closing quote.
            }
            let typed = text[start + 1..cursor].replace("\"\"", "\"");
            let end = if closed {
                token.range.end
            } else {
                word_end(cursor)
            };
            (typed, start, end)
        }
        _ => (String::new(), cursor, cursor),
    }
}

/// Whether the cursor sits right after a number or a parameter (`$1`),
/// where nothing should pop up.
fn ends_a_number(tokens: Tokens, cursor: usize) -> bool {
    (0..tokens.len())
        .filter_map(|index| tokens.get(index))
        .any(|token| {
            matches!(token.kind, TokenKind::Number | TokenKind::Parameter)
                && token.range.end == cursor
        })
}

/// The words that can lead a `VACUUM` or `ANALYZE` before its table.
const MAINTENANCE: &[&str] = &["VACUUM", "ANALYZE", "FULL", "FREEZE", "VERBOSE"];

/// Whether the cursor sits inside a string, a quoted name or a comment. The
/// end of a line comment, or of a quote that was never closed, still counts.
pub(crate) fn inside_text_or_comment(text: &str, tokens: &[Token], cursor: usize) -> bool {
    tokens.iter().any(|token| {
        // A quoted name isn't here: completion works inside one, like a word.
        let quoted = matches!(
            token.kind,
            TokenKind::String | TokenKind::LineComment | TokenKind::BlockComment
        );
        let open_at_end =
            token.kind == TokenKind::LineComment || !is_closed(&text[token.range.clone()]);
        quoted
            && token.range.start < cursor
            && (cursor < token.range.end || (open_at_end && cursor == token.range.end))
    })
}

/// Whether a quoted token (`'…'`, `"…"`, `[…]`, `` `…` ``, `$tag$…$tag$`, `/*…*/`) is closed.
pub(crate) fn is_closed(token: &str) -> bool {
    if let Some(rest) = token.strip_prefix("/*") {
        return rest.ends_with("*/");
    }
    if let Some(after_dollar) = token.strip_prefix('$') {
        // `$tag$` opens it; the same `$tag$` must end it, after the opener.
        let tag_len = after_dollar.find('$').map_or(token.len(), |end| end + 2);
        let tag = &token[..tag_len.min(token.len())];
        return token.len() >= tag_len * 2 && token.ends_with(tag);
    }
    // Postgres's `E'…'` escapes with backslashes; otherwise a quote is
    // escaped by doubling it (`'it''s'`).
    let (body, backslash_escapes) = match token.strip_prefix(['E', 'e']) {
        Some(rest) if rest.starts_with('\'') => (rest, true),
        _ => (token, false),
    };
    let mut chars = body.chars();
    let (opening, closing) = match chars.next() {
        Some('[') => ('[', ']'),
        Some(quote) => (quote, quote),
        None => return true,
    };
    let mut closed = false;
    let mut escaped = false;
    for c in chars {
        if closed {
            // A doubled quote reopened what looked closed: `'it''`.
            if c == closing && closing == opening {
                closed = false;
                continue;
            }
            return false;
        }
        if escaped {
            escaped = false;
        } else if backslash_escapes && c == '\\' {
            escaped = true;
        } else if c == closing {
            closed = true;
        }
    }
    closed
}

/// `"Weird ""name"""` → `Weird "name"`, and likewise for `` ` `` and `[ ]`.
/// A name still being typed (`"Wei`) has no closing quote to take off.
pub(crate) fn unquote(text: &str) -> String {
    let after_opening = text.get(1..).unwrap_or_default();
    let inner = if is_closed(text) {
        after_opening
            .get(..after_opening.len().saturating_sub(1))
            .unwrap_or_default()
    } else {
        after_opening
    };
    match text.chars().next() {
        Some('"') => inner.replace("\"\"", "\""),
        Some('`') => inner.replace("``", "`"),
        _ => inner.to_string(),
    }
}

/// The text of a closed `'…'` string literal, with `''` back to `'`.
/// `None` for anything else, including a string still being typed.
pub(crate) fn string_value(text: &str) -> Option<String> {
    let inner = text.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("''", "'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_a_quote_is_closed() {
        assert!(is_closed("'abc'"));
        assert!(is_closed("'it''s'"));
        assert!(!is_closed("'it''"), "a doubled quote doesn't close");
        assert!(!is_closed("'abc"));
        assert!(
            is_closed("E'a\\'b'"),
            "a backslash-escaped quote doesn't close it early"
        );
        assert!(!is_closed("E'a\\'"));
        assert!(is_closed("[name]"));
        assert!(!is_closed("[name"));
        assert!(is_closed("\"a\"\"b\""));
    }

    /// Analyzes `sql` at the `|` marker.
    fn at(sql: &str) -> Scope {
        let cursor = sql.find('|').expect("a | marks the cursor");
        let text = sql.replacen('|', "", 1);
        analyze(&text, cursor, Dialect::Postgres)
    }

    fn names(scope: &Scope) -> Vec<String> {
        scope
            .sources
            .iter()
            .map(|source| match (&source.relation, &source.alias) {
                (SourceRelation::Named { namespace, name }, alias) => {
                    let qualified = match namespace {
                        Some(namespace) => format!("{namespace}.{name}"),
                        None => name.clone(),
                    };
                    match alias {
                        Some(alias) => format!("{qualified} {alias}"),
                        None => qualified,
                    }
                }
                (
                    SourceRelation::Renamed { columns, .. }
                    | SourceRelation::Derived { columns, .. },
                    alias,
                ) => {
                    format!(
                        "({}) {}",
                        columns.join(","),
                        alias.clone().unwrap_or_default()
                    )
                }
            })
            .collect()
    }

    #[test]
    fn finds_tables_and_aliases_in_from_and_joins() {
        let scope = at(
            "SELECT | FROM sales.orders o JOIN customers AS c ON c.id = o.customer_id, products",
        );
        assert_eq!(names(&scope), ["sales.orders o", "customers c", "products"]);
        assert_eq!(scope.context, Context::Column);
    }

    #[test]
    fn quoted_names_lose_their_quotes() {
        let scope = at(r#"SELECT | FROM "Order Items" "oi""#);
        assert_eq!(names(&scope), ["Order Items oi"]);
    }

    #[test]
    fn subquery_tables_stay_inside_the_subquery() {
        let outside = at("SELECT | FROM a WHERE id IN (SELECT a_id FROM b)");
        assert_eq!(names(&outside), ["a"]);
        let inside = at("SELECT * FROM a WHERE id IN (SELECT | FROM b)");
        assert_eq!(
            names(&inside),
            ["a", "b"],
            "outer tables are visible inside"
        );
    }

    #[test]
    fn derived_tables_expose_their_columns() {
        let scope =
            at("SELECT | FROM (SELECT id, total * 2 AS doubled, o.status FROM orders o) recent");
        assert_eq!(names(&scope), ["(id,doubled,status) recent"]);
    }

    #[test]
    fn ctes_expose_their_columns() {
        let scope = at(
            "WITH big (n) AS (SELECT 1), spenders AS (SELECT c.id, c.*, sum(t) total FROM c) SELECT | FROM spenders",
        );
        assert_eq!(scope.ctes[0].columns, ["n"]);
        assert_eq!(scope.ctes[1].name, "spenders");
        assert_eq!(scope.ctes[1].columns, ["id", "c.*", "total"]);
    }

    #[test]
    fn knows_what_comes_next() {
        assert_eq!(at("|").context, Context::Statement);
        assert_eq!(at("SEL|").context, Context::Statement);
        assert_eq!(at("SELECT * FROM |").context, Context::Table);
        assert_eq!(at("SELECT * FROM a, |").context, Context::Table);
        assert_eq!(at("SELECT * FROM a JOIN |").context, Context::JoinedTable);
        assert_eq!(at("SELECT * FROM a x |").context, Context::AfterTable);
        assert_eq!(
            at("SELECT * FROM a JOIN b ON |").context,
            Context::JoinCondition
        );
        assert_eq!(
            at("SELECT * FROM a JOIN b ON a.x = b.x AND |").context,
            Context::JoinCondition
        );
        assert_eq!(
            at("SELECT * FROM a JOIN b ON a.x = |").context,
            Context::Column
        );
        assert_eq!(at("SELECT * FROM a WHERE |").context, Context::Column);
        assert_eq!(at("SELECT * FROM a ORDER BY |").context, Context::Column);
        assert_eq!(at("SELECT count(|) FROM a").context, Context::Column);
        assert_eq!(at("UPDATE |").context, Context::Table);
        assert_eq!(at("UPDATE a SET |").context, Context::Column);
    }

    #[test]
    fn member_access_names_its_qualifier() {
        let scope = at("SELECT o.cu| FROM orders o");
        assert_eq!(
            scope.context,
            Context::Member {
                qualifier: "o".into()
            }
        );
        assert_eq!(scope.prefix, "cu");
        assert_eq!(
            at("SELECT * FROM sales.|").context,
            Context::Member {
                qualifier: "sales".into()
            }
        );
    }

    #[test]
    fn nothing_inside_strings_or_comments() {
        assert_eq!(at("SELECT 'abc|' FROM a").context, Context::Nothing);
        assert_eq!(at("SELECT 1 -- note|").context, Context::Nothing);
        assert_eq!(
            at("SELECT 'abc'|").context,
            Context::Column,
            "just after the closing quote"
        );
    }

    #[test]
    fn never_panics_on_any_cursor_position() {
        let samples = [
            "WITH a AS (SELECT * FROM b) SELECT a. FROM a JOIN (SELECT",
            "SELECT ((( FROM , , JOIN ON . ) ) ) 'unterminated",
            "UPDATE \"x\" SET y = (SELECT z.",
            "",
        ];
        for sample in samples {
            for cursor in 0..=sample.len() {
                if sample.is_char_boundary(cursor) {
                    analyze(sample, cursor, Dialect::Postgres);
                    analyze(sample, cursor, Dialect::Sqlite);
                }
            }
        }
    }
}
