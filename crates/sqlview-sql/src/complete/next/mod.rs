//! What can come next: the keywords SQL's grammar expects at the cursor.
//!
//! Scope analysis says *what kind of thing* goes at the cursor (a table, a
//! column). This says *which words* the grammar allows there, from the
//! tokens just before it:
//!
//! - the second word of a pair: `GROUP |` → `BY`, `LEFT |` → `JOIN`, `IS |` → `NULL`;
//! - what follows a finished clause: `FROM employees e |` → `WHERE`, `JOIN`;
//!   `ORDER BY due_on |` → `ASC`, `DESC`; `LIMIT 5 |` → `OFFSET`;
//! - the parts of `CASE`, window specs and `INSERT … ON CONFLICT`;
//! - places where something new is being named (`WITH |`, `CREATE TABLE |`),
//!   where the best menu is none at all.

mod other_statements;

pub(super) use other_statements::PRAGMAS;

use crate::tokens::Tokens;
use crate::{Dialect, TokenKind, is_keyword};

/// What the grammar expects at the cursor, when it knows better than the
/// scope's context alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Next {
    /// Something new is being named: suggest nothing.
    Nothing,
    /// Only these keywords.
    Only(&'static [&'static str]),
    /// These keywords first, then what the context offers.
    First(&'static [&'static str]),
    /// Columns of the statement's target table not listed yet: `INSERT INTO t (|`, `SET |`.
    TargetColumns { listed: Vec<String> },
    /// A type name: `CAST(x AS |`, `x::|`.
    Types,
    /// A window named in the statement's `WINDOW` clause: `OVER |`.
    Windows,
    /// A value in a `VALUES` row: `DEFAULT`, `NULL` or a function, not a column.
    Values,
    /// These words exactly as written (pragmas and their values: `journal_mode`, `WAL`).
    Literal(&'static [&'static str]),
    /// A table, in `namespace` when given; views too when `views`.
    Tables {
        views: bool,
        namespace: Option<String>,
    },
    /// A view.
    Views,
    /// An attached database, for `DETACH`.
    Databases,
}

/// The clause a column is being written in, which changes how columns rank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Clause {
    Select,
    /// `WHERE` or a join's `ON`: conditions on rows.
    Where,
    Having,
    GroupBy,
    OrderBy,
    Other,
}

/// What a CTE's body, `WITH name AS (|`, starts with.
const CTE_BODY_STATEMENTS: &[&str] = &[
    "SELECT",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "VALUES",
    "WITH",
];
const AFTER_FROM: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "CROSS JOIN",
    "NATURAL JOIN",
    "GROUP BY",
    "ORDER BY",
    "LIMIT",
    "UNION",
    "FOR UPDATE",
    "INDEXED BY",
    "NOT INDEXED",
];
const AFTER_JOINED_TABLE: &[&str] = &["ON", "USING"];
const AFTER_BARE_JOINED_TABLE: &[&str] = &["ON", "USING", "AS", "WHERE", "JOIN", "LEFT JOIN"];
/// What can follow an operand in a condition: the next condition, or an operator.
const CONDITION_GOES_ON: [&str; 13] = [
    "AND",
    "OR",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "NOT IN",
    "LIKE",
    "ILIKE",
    "GLOB",
    "REGEXP",
    "BETWEEN",
    "NOT",
    "ESCAPE",
];
/// After an operand in a query's `WHERE`: the condition goes on, or the next clause.
const AFTER_CONDITION: [&str; 17] = joined(
    CONDITION_GOES_ON,
    ["GROUP BY", "ORDER BY", "LIMIT", "UNION"],
);
/// After an operand in an `UPDATE`'s or `DELETE`'s `WHERE`.
const AFTER_CONDITION_CHANGING: [&str; 14] = joined(CONDITION_GOES_ON, ["RETURNING"]);
const AFTER_JOIN_CONDITION: &[&str] = &[
    "AND",
    "OR",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "WHERE",
    "GROUP BY",
    "ORDER BY",
    "LIMIT",
];
const AFTER_HAVING: &[&str] = &["AND", "OR", "ORDER BY", "LIMIT"];
const AFTER_SELECT_ITEM: &[&str] = &["FROM", "AS"];
const AFTER_CALL: &[&str] = &["FROM", "AS", "OVER", "FILTER"];
/// After a whole predicate (`status = 'open' |`): no operators, the next condition or clause.
const AFTER_PREDICATE: &[&str] = &[
    "AND", "OR", "GROUP BY", "ORDER BY", "LIMIT", "UNION", "ESCAPE",
];
const AFTER_PREDICATE_CHANGING: &[&str] = &["AND", "OR", "RETURNING", "ESCAPE"];
const AFTER_ORDER_ITEM: &[&str] = &[
    "ASC",
    "DESC",
    "NULLS FIRST",
    "NULLS LAST",
    "COLLATE",
    "LIMIT",
    "OFFSET",
];
const AFTER_DIRECTION: &[&str] = &["NULLS FIRST", "NULLS LAST", "LIMIT", "OFFSET"];
const AFTER_GROUP_ITEM: &[&str] = &["HAVING", "ORDER BY", "LIMIT"];
const AFTER_LIMIT: &[&str] = &["OFFSET", "FOR UPDATE"];
const AFTER_OFFSET: &[&str] = &["LIMIT", "FETCH", "FOR UPDATE"];
const AFTER_SET_ITEM: &[&str] = &["WHERE", "FROM", "RETURNING"];
const AFTER_UPDATE_TABLE: &[&str] = &["SET"];
const AFTER_DELETE_TABLE: &[&str] = &["WHERE", "USING", "RETURNING"];
const AFTER_INSERT_TABLE: &[&str] = &["VALUES", "SELECT", "DEFAULT VALUES"];
const AFTER_VALUES: &[&str] = &["ON CONFLICT", "RETURNING"];
const AFTER_UPSERT_SET_ITEM: &[&str] = &["WHERE", "RETURNING"];
const AFTER_CONFLICT: &[&str] = &["DO NOTHING", "DO UPDATE SET", "ON CONSTRAINT"];
const AFTER_PARTITION_ITEM: &[&str] = &["ORDER BY", "ROWS", "RANGE"];
const AFTER_WINDOW_ORDER_ITEM: &[&str] = &["ROWS", "RANGE", "GROUPS", "ASC", "DESC"];
const FRAME_START: &[&str] = &["BETWEEN", "UNBOUNDED PRECEDING", "CURRENT ROW"];

/// The words of `first`, then those of `second`: one keyword list built from
/// shared parts.
const fn joined<const A: usize, const B: usize, const N: usize>(
    first: [&'static str; A],
    second: [&'static str; B],
) -> [&'static str; N] {
    assert!(A + B == N, "the joined list holds both parts");
    let mut words = [""; N];
    let mut index = 0;
    while index < N {
        words[index] = if index < A {
            first[index]
        } else {
            second[index - A]
        };
        index += 1;
    }
    words
}

/// The tokens before the cursor that mean something, and how to read them.
struct Before<'a> {
    tokens: Tokens<'a>,
    /// The statement's own verb, past `EXPLAIN` and a `WITH` clause.
    verb: usize,
    dialect: Dialect,
}

/// What the grammar expects at byte `at` of `statement`, where `typed` is
/// the word being typed. `None` when the scope's context should decide.
pub(super) fn expected(
    statement: Tokens,
    at: usize,
    typed: &str,
    dialect: Dialect,
) -> Option<Next> {
    Before::new(statement, at, dialect).expected(typed)
}

/// The clause the cursor is writing in, at the cursor's parenthesis depth.
pub(super) fn clause(statement: Tokens, at: usize, dialect: Dialect) -> Clause {
    let before = Before::new(statement, at, dialect);
    let is = |index: usize, keyword: &str| before.tokens.is(index, keyword);
    let follows = |index: usize, keyword: &str| before.tokens.preceded_by(index, keyword);
    match before.clause() {
        Some(index) if is(index, "SELECT") || is(index, "DISTINCT") => Clause::Select,
        Some(index) if is(index, "BY") && follows(index, "GROUP") => Clause::GroupBy,
        Some(index) if is(index, "BY") && follows(index, "ORDER") => Clause::OrderBy,
        Some(index) if is(index, "WHERE") || is(index, "ON") => Clause::Where,
        Some(index) if is(index, "HAVING") => Clause::Having,
        _ => Clause::Other,
    }
}

impl<'a> Before<'a> {
    /// The statement's tokens that end by byte `at`.
    fn new(statement: Tokens<'a>, at: usize, dialect: Dialect) -> Self {
        let tokens = statement.before(at);
        Before {
            tokens,
            verb: tokens.main_verb(),
            dialect,
        }
    }

    fn statement_is(&self, keyword: &str) -> bool {
        self.tokens.is(self.verb, keyword)
    }

    fn expected(&self, typed: &str) -> Option<Next> {
        let Some(last) = self.tokens.len().checked_sub(1) else {
            return None; // The statement's first word: the context offers statements.
        };
        self.statement_words(last)
            .or_else(|| self.after_word(last, typed))
            .or_else(|| self.naming(last))
            .or_else(|| self.in_parentheses(last))
            .or_else(|| self.in_case(last))
            .or_else(|| self.after_operand(last, typed))
    }

    /// The word just before the cursor asks for a particular next word.
    fn after_word(&self, last: usize, typed: &str) -> Option<Next> {
        let word = self.tokens.word(last)?.to_ascii_uppercase();
        self.second_word(&word, last)
            .or_else(|| self.in_window_frame(&word, last))
            .or_else(|| self.in_statement_part(&word, last, typed))
    }

    /// The second word of a pair: `GROUP |` → `BY`, `IS |` → `NULL`.
    fn second_word(&self, word: &str, last: usize) -> Option<Next> {
        let next = match word {
            "LEFT" | "RIGHT" | "FULL" => Next::Only(&["JOIN", "OUTER JOIN"]),
            "INNER" | "CROSS" | "NATURAL" | "OUTER" => Next::Only(&["JOIN"]),
            "GROUP" | "ORDER" | "PARTITION" => Next::Only(&["BY"]),
            "IS" => Next::Only(&[
                "NULL",
                "NOT NULL",
                "TRUE",
                "FALSE",
                "DISTINCT FROM",
                "NOT DISTINCT FROM",
            ]),
            "NOT" if self.tokens.preceded_by(last, "IS") => {
                Next::Only(&["NULL", "TRUE", "FALSE", "DISTINCT FROM"])
            }
            "NOT" if self.tokens.preceded_by(last, "AS") => Next::Only(&["MATERIALIZED"]),
            "NOT" => Next::First(&["EXISTS", "IN", "LIKE", "ILIKE", "GLOB", "BETWEEN", "NULL"]),
            "NULLS" => Next::Only(&["FIRST", "LAST"]),
            "UNION" | "INTERSECT" | "EXCEPT" => Next::Only(&["ALL", "SELECT", "DISTINCT"]),
            "ALL" if self.tokens.preceded_by(last, "UNION") => Next::Only(&["SELECT"]),
            "COLLATE" => match self.dialect {
                Dialect::Sqlite => Next::Only(&["NOCASE", "BINARY", "RTRIM"]),
                Dialect::Postgres => Next::Only(&["C", "POSIX"]),
            },
            "ASC" | "DESC" => Next::Only(AFTER_DIRECTION),
            _ => return None,
        };
        Some(next)
    }

    /// A window's frame: `ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW`.
    fn in_window_frame(&self, word: &str, last: usize) -> Option<Next> {
        let next = match word {
            "ROWS" | "RANGE" | "GROUPS" => Next::Only(FRAME_START),
            "BETWEEN"
                if self
                    .tokens
                    .is_any(last.checked_sub(1)?, &["ROWS", "RANGE", "GROUPS"]) =>
            {
                Next::Only(&["UNBOUNDED PRECEDING", "CURRENT ROW"])
            }
            "UNBOUNDED" => Next::Only(&["PRECEDING", "FOLLOWING"]),
            "CURRENT" => Next::Only(&["ROW"]),
            "ROW" | "PRECEDING" | "FOLLOWING" if self.in_window() => {
                Next::Only(&["AND", "EXCLUDE"])
            }
            "AND" if self.in_window() && self.mentions("BETWEEN") => {
                Next::Only(&["CURRENT ROW", "UNBOUNDED FOLLOWING"])
            }
            "EXCLUDE" => Next::Only(&["CURRENT ROW", "GROUP", "TIES", "NO OTHERS"]),
            "OVER" => Next::Windows,
            _ => return None,
        };
        Some(next)
    }

    /// A word that starts a part of the statement: `DELETE |` → `FROM`,
    /// `ON CONFLICT |`, `SET |`, and `AS` in its several places.
    fn in_statement_part(&self, word: &str, last: usize, typed: &str) -> Option<Next> {
        let next = match word {
            "DELETE" if self.tokens.len() == 1 => Next::Only(&["FROM"]),
            // `WITH |` names a CTE; only `RECURSIVE` is worth offering, once typing starts.
            "WITH" if !typed.is_empty() => Next::Only(&["RECURSIVE"]),
            "WITH" | "RECURSIVE" => Next::Nothing,
            "AS" if self.in_with_clause() && self.tokens.depth(last) == 0 => {
                Next::Only(&["MATERIALIZED", "NOT MATERIALIZED"])
            }
            "FOR" if self.dialect == Dialect::Postgres && !self.statement_is("CREATE") => {
                Next::Only(&["UPDATE", "SHARE", "NO KEY UPDATE", "KEY SHARE"])
            }
            "DO" if self.mentions("CONFLICT") => Next::Only(&["NOTHING", "UPDATE SET"]),
            "ON" if self.statement_is("INSERT") && !self.mentions("JOIN") => {
                Next::Only(&["CONFLICT"])
            }
            "CONFLICT" => Next::Only(AFTER_CONFLICT),
            "SET" if self.statement_is("UPDATE") || self.mentions("CONFLICT") => {
                Next::TargetColumns { listed: Vec::new() }
            }
            "COLUMN" if self.statement_is("ALTER") && !self.tokens.preceded_by(last, "ADD") => {
                Next::TargetColumns { listed: Vec::new() }
            }
            "AS" if self.in_cast() => Next::Types,
            "AS" if self.statement_is("CREATE") => Next::Only(&["SELECT", "WITH", "VALUES"]),
            // Naming an alias.
            "AS" => Next::Nothing,
            _ => return None,
        };
        Some(next)
    }

    /// Positions where the user names something new.
    fn naming(&self, last: usize) -> Option<Next> {
        let creating = self.statement_is("CREATE")
            && self.tokens.is_any(
                last,
                &[
                    "TABLE", "VIEW", "INDEX", "SCHEMA", "FUNCTION", "SEQUENCE", "TYPE", "TRIGGER",
                ],
            );
        let renaming = self.tokens.is(last, "TO") && self.mentions("RENAME");
        let adding_column = self.statement_is("ALTER") && self.tokens.is(last, "ADD");
        // `WITH a AS (…), |`: the next CTE's name.
        let next_cte = self.tokens.kind(last) == Some(TokenKind::Comma)
            && self.tokens.depth(last) == 0
            && self.in_with_clause();
        (creating || renaming || adding_column || next_cte).then_some(Next::Nothing)
    }

    /// Right inside `(` or after a `,` in a list: what the parentheses hold.
    fn in_parentheses(&self, last: usize) -> Option<Next> {
        let open = self.tokens.open_at_end()?;
        let at_item_start = last == open || self.tokens.kind(last) == Some(TokenKind::Comma);
        if !at_item_start {
            return None;
        }
        let opener = open.checked_sub(1);
        let opener_is = |keyword| opener.is_some_and(|index| self.tokens.is(index, keyword));
        if opener_is("OVER") && last == open {
            return Some(Next::Only(&["PARTITION BY", "ORDER BY"]));
        }
        // `WINDOW w AS (`
        let names_window = opener_is("AS")
            && open >= 3
            && (self.tokens.is(open - 3, "WINDOW")
                || self.tokens.kind(open - 3) == Some(TokenKind::Comma));
        if names_window && last == open {
            return Some(Next::Only(&["PARTITION BY", "ORDER BY"]));
        }
        if opener_is("RAISE") {
            return Some(Next::Only(&["IGNORE", "ABORT", "FAIL", "ROLLBACK"]));
        }
        if opener_is("FILTER") {
            return Some(Next::Only(&["WHERE"]));
        }
        if opener_is("AS") && self.in_with_clause() {
            return Some(Next::Only(CTE_BODY_STATEMENTS));
        }
        if opener_is("VALUES") || self.continues_values(open) {
            return Some(Next::Values);
        }
        if opener_is("CONFLICT") || self.is_insert_column_list(open) {
            return Some(Next::TargetColumns {
                listed: self.tokens.names_in(open + 1..last + 1),
            });
        }
        // `AS g (|`, `WITH a (|`: naming columns.
        let names_columns = opener.is_some_and(|index| {
            self.tokens.kind(index) == Some(TokenKind::Word)
                && !is_keyword(self.tokens.text_of(index), self.dialect)
                && index > 0
                && (self.tokens.is(index - 1, "AS")
                    || self.tokens.is(index - 1, "WITH")
                    || self.tokens.kind(index - 1) == Some(TokenKind::Comma)
                        && self.in_with_clause())
        });
        names_columns.then_some(Next::Nothing)
    }

    /// Inside `CASE … END`: `WHEN`, `THEN`, `ELSE` and `END` in their places.
    fn in_case(&self, last: usize) -> Option<Next> {
        if self.tokens.is(last, "CASE") {
            return Some(Next::First(&["WHEN"]));
        }
        if !self.ends_operand(last) {
            return None;
        }
        let part = self.open_case_part(last)?;
        let next = match part {
            "WHEN" => Next::Only(&["THEN", "AND", "OR"]),
            "THEN" => Next::Only(&["WHEN", "ELSE", "END"]),
            _ => Next::Only(&["END"]),
        };
        Some(next)
    }

    /// After a finished operand or table: what the clause it ends allows next.
    fn after_operand(&self, last: usize, typed: &str) -> Option<Next> {
        if self.tokens.kind(last) == Some(TokenKind::Operator) && self.tokens.text_of(last) == "::"
        {
            return Some(Next::Types);
        }
        let clause = self.clause()?;
        let keyword = self.tokens.word(clause)?.to_ascii_uppercase();
        if let Some(next) = self.after_table(clause, &keyword, last, typed) {
            return Some(next);
        }
        if self.tokens.text_of(last) == "=" && keyword == "SET" {
            return Some(Next::First(&["DEFAULT"]));
        }
        if self.tokens.kind(last) == Some(TokenKind::Comma)
            && keyword == "SET"
            && self.statement_is("UPDATE")
        {
            return Some(Next::TargetColumns {
                listed: self.assigned_columns(clause),
            });
        }
        if !self.ends_operand(last) {
            return None;
        }
        let changing = self.statement_is("UPDATE") || self.statement_is("DELETE");
        let in_window = self
            .tokens
            .open_at_end()
            .is_some_and(|open| open > 0 && self.tokens.is(open - 1, "OVER"));
        let next = match keyword.as_str() {
            "SELECT" | "DISTINCT" if self.ends_call(last) => AFTER_CALL,
            "SELECT" | "DISTINCT" => AFTER_SELECT_ITEM,
            "WHERE" | "AND" | "OR" if changing && self.completes_predicate(last) => {
                AFTER_PREDICATE_CHANGING
            }
            "WHERE" | "AND" | "OR" if changing => &AFTER_CONDITION_CHANGING,
            "WHERE" if self.completes_predicate(last) => AFTER_PREDICATE,
            "WHERE" => &AFTER_CONDITION,
            "ON" => AFTER_JOIN_CONDITION,
            "HAVING" => AFTER_HAVING,
            "BY" if self.tokens.preceded_by(clause, "PARTITION") => AFTER_PARTITION_ITEM,
            "BY" if self.tokens.preceded_by(clause, "ORDER") && in_window => {
                AFTER_WINDOW_ORDER_ITEM
            }
            "BY" if self.tokens.preceded_by(clause, "ORDER") => AFTER_ORDER_ITEM,
            "BY" if self.tokens.preceded_by(clause, "GROUP") => AFTER_GROUP_ITEM,
            "LIMIT" => AFTER_LIMIT,
            "OFFSET" => AFTER_OFFSET,
            "SET" if self.statement_is("UPDATE") => AFTER_SET_ITEM,
            "SET" => AFTER_UPSERT_SET_ITEM,
            "VALUES" => AFTER_VALUES,
            _ => return None,
        };
        Some(Next::Only(next))
    }

    /// After a table in `FROM`, `JOIN`, `UPDATE`, `DELETE FROM` or `INSERT INTO`.
    fn after_table(&self, clause: usize, keyword: &str, last: usize, typed: &str) -> Option<Next> {
        if !matches!(keyword, "FROM" | "JOIN" | "UPDATE" | "INTO" | "USING") || clause == last {
            return None;
        }
        // The table reference since the clause keyword (or the last comma in a FROM list).
        let start = (clause + 1..=last)
            .rev()
            .find(|&index| {
                self.tokens.kind(index) == Some(TokenKind::Comma)
                    && self.tokens.depth(index) == self.tokens.depth(clause)
            })
            .map_or(clause + 1, |comma| comma + 1);
        if start > last {
            return None; // Right after a comma: a table comes next.
        }
        let has_alias = self.reference_has_alias(start, last)?;
        let next = match keyword {
            "UPDATE" => AFTER_UPDATE_TABLE,
            "FROM" if self.statement_is("DELETE") => AFTER_DELETE_TABLE,
            "USING" if self.statement_is("DELETE") => &["WHERE", "RETURNING"],
            "INTO" => AFTER_INSERT_TABLE,
            // Right after a bare table, people type its alias: stay out of the
            // way until two letters show they mean a keyword.
            "FROM" | "JOIN" if !has_alias && typed.chars().count() < 2 => {
                return Some(Next::Nothing);
            }
            "JOIN" if !has_alias => AFTER_BARE_JOINED_TABLE,
            "JOIN" => AFTER_JOINED_TABLE,
            _ => AFTER_FROM,
        };
        Some(Next::Only(next))
    }

    /// Whether tokens `start..=last` are one table reference: `[schema.]name`,
    /// a subquery or a call, then optionally `[AS] alias`. `Some(has_alias)`
    /// when they are, `None` when they're something else.
    fn reference_has_alias(&self, start: usize, last: usize) -> Option<bool> {
        let mut index = start;
        while self.tokens.is_any(index, &["LATERAL", "ONLY"]) {
            index += 1;
        }
        if self.tokens.kind(index) == Some(TokenKind::OpenParen) {
            index = self.tokens.matching(index)? + 1;
        } else {
            if !matches!(
                self.tokens.kind(index),
                Some(TokenKind::Word | TokenKind::QuotedIdentifier)
            ) {
                return None;
            }
            index += 1;
            while self.tokens.kind(index) == Some(TokenKind::Dot) {
                index += 2;
            }
            if self.tokens.kind(index) == Some(TokenKind::OpenParen) {
                index = self.tokens.matching(index)? + 1;
            }
        }
        if index > last + 1 {
            return None;
        }
        if index == last + 1 {
            return Some(false);
        }
        if self.tokens.is(index, "AS") {
            index += 1;
        }
        let alias = matches!(
            self.tokens.kind(index),
            Some(TokenKind::Word | TokenKind::QuotedIdentifier)
        ) && !is_keyword(self.tokens.text_of(index), self.dialect);
        if alias && self.tokens.kind(index + 1) == Some(TokenKind::OpenParen) {
            // `AS x (a, b)`
            let close = self.tokens.matching(index + 1)?;
            return (close == last).then_some(true);
        }
        (alias && index == last).then_some(true)
    }

    // --- Reading the tokens ----------------------------------------------

    /// The clause keyword governing the end, at the end's depth: the nearest
    /// `SELECT`, `FROM`, `WHERE`, `BY`, … before it, not inside parentheses.
    fn clause(&self) -> Option<usize> {
        const CLAUSES: &[&str] = &[
            "SELECT",
            "DISTINCT",
            "FROM",
            "JOIN",
            "WHERE",
            "HAVING",
            "ON",
            "USING",
            "SET",
            "VALUES",
            "INTO",
            "UPDATE",
            "RETURNING",
            "LIMIT",
            "OFFSET",
            "BY",
            "WINDOW",
        ];
        self.tokens
            .same_level_before(self.tokens.len())
            .filter(|&index| self.tokens.is_any(index, CLAUSES))
            // `SELECT DISTINCT` is the select list; `IS DISTINCT FROM` isn't a clause.
            .find(|&index| {
                let distinct_alone =
                    self.tokens.is(index, "DISTINCT") && !self.tokens.preceded_by(index, "SELECT");
                let is_distinct_from = self.tokens.is(index, "FROM")
                    && self.tokens.preceded_by(index, "DISTINCT")
                    && index >= 2
                    && self.tokens.is_any(index - 2, &["IS", "NOT"]);
                !distinct_alone && !is_distinct_from
            })
    }

    /// Whether token `index` finishes an operand: a name, a literal, `)`,
    /// `*` in a select list, or a keyword that is a value.
    fn ends_operand(&self, index: usize) -> bool {
        match self.tokens.kind(index) {
            Some(
                TokenKind::Number
                | TokenKind::String
                | TokenKind::QuotedIdentifier
                | TokenKind::CloseParen
                | TokenKind::Parameter,
            ) => true,
            Some(TokenKind::Word) => {
                let word = self.tokens.text_of(index);
                !is_keyword(word, self.dialect)
                    || [
                        "NULL",
                        "TRUE",
                        "FALSE",
                        "END",
                        "CURRENT_DATE",
                        "CURRENT_TIMESTAMP",
                    ]
                    .iter()
                    .any(|value| value.eq_ignore_ascii_case(word))
            }
            Some(TokenKind::Operator) => {
                self.tokens.text_of(index) == "*"
                    && index > 0
                    && (self.tokens.is(index - 1, "SELECT")
                        || matches!(
                            self.tokens.kind(index - 1),
                            Some(TokenKind::Comma | TokenKind::Dot)
                        ))
            }
            _ => false,
        }
    }

    /// Whether the operand ending at `last` is the right side of a comparison,
    /// so the predicate is whole: `status = 'open'`, `paid_at IS NULL`.
    fn completes_predicate(&self, last: usize) -> bool {
        let mut start = last;
        if self.tokens.kind(last) == Some(TokenKind::CloseParen) {
            start = self.tokens.matching(last).unwrap_or(0);
            if start > 0 && self.tokens.kind(start - 1) == Some(TokenKind::Word) {
                start -= 1;
            }
        }
        while start >= 2 && self.tokens.kind(start - 1) == Some(TokenKind::Dot) {
            start -= 2;
        }
        let Some(before) = start.checked_sub(1) else {
            return false;
        };
        let comparison = self.tokens.kind(before) == Some(TokenKind::Operator)
            && matches!(
                self.tokens.text_of(before),
                "=" | "==" | "<>" | "!=" | "<" | ">" | "<=" | ">="
            );
        comparison
            || self
                .tokens
                .is_any(before, &["IS", "LIKE", "ILIKE", "GLOB", "NOT"])
            || self.tokens.is(last, "NULL")
    }

    /// Whether token `index` closes a function call: `count(*)`.
    fn ends_call(&self, index: usize) -> bool {
        if self.tokens.kind(index) != Some(TokenKind::CloseParen) {
            return false;
        }
        self.tokens
            .matching(index)
            .is_some_and(|open| open > 0 && self.tokens.kind(open - 1) == Some(TokenKind::Word))
    }

    /// The part of the innermost unfinished `CASE` the end is in: `WHEN`,
    /// `THEN` or `ELSE`.
    fn open_case_part(&self, last: usize) -> Option<&'static str> {
        let mut ends = 0usize;
        let mut part = None;
        for index in (0..=last).rev() {
            if self.tokens.depth(index) != self.tokens.depth(last) {
                continue;
            }
            if self.tokens.is(index, "END") {
                ends += 1;
            } else if self.tokens.is(index, "CASE") {
                if ends == 0 {
                    return part;
                }
                ends -= 1;
            } else if ends == 0 && part.is_none() {
                part = ["WHEN", "THEN", "ELSE"]
                    .into_iter()
                    .find(|keyword| self.tokens.is(index, keyword));
            }
        }
        None
    }

    /// Whether the statement uses `keyword` anywhere before the cursor.
    fn mentions(&self, keyword: &str) -> bool {
        (0..self.tokens.len()).any(|index| self.tokens.is(index, keyword))
    }

    /// Whether the end is in a `WITH` clause, before its main statement.
    fn in_with_clause(&self) -> bool {
        let index = self.tokens.after_explain();
        if !self.tokens.is(index, "WITH") {
            return false;
        }
        // The main statement starts at a depth-0 SELECT, INSERT, … after the CTEs.
        !(index + 1..self.tokens.len()).any(|later| {
            self.tokens.depth(later) == 0
                && self
                    .tokens
                    .is_any(later, &["SELECT", "INSERT", "UPDATE", "DELETE", "VALUES"])
        })
    }

    /// Whether the end is inside a window's parentheses: `OVER (…` or `WINDOW w AS (…`.
    fn in_window(&self) -> bool {
        self.tokens.open_at_end().is_some_and(|open| {
            open > 0
                && (self.tokens.is(open - 1, "OVER")
                    || (self.tokens.is(open - 1, "AS") && self.mentions("WINDOW")))
        })
    }

    /// Whether the end is inside `CAST(… AS`.
    fn in_cast(&self) -> bool {
        self.tokens
            .open_at_end()
            .is_some_and(|open| open > 0 && self.tokens.is(open - 1, "CAST"))
    }

    /// Whether the `(` at `open` is another row of a `VALUES` list: `VALUES (…), (|`.
    fn continues_values(&self, open: usize) -> bool {
        let mut index = open;
        while index > 0 && self.tokens.kind(index - 1) == Some(TokenKind::Comma) {
            // The row before the comma: the `(` of the `)` there.
            let row_close = index.saturating_sub(2);
            let Some(row_open) = self
                .tokens
                .matching(row_close)
                .filter(|_| self.tokens.kind(row_close) == Some(TokenKind::CloseParen))
            else {
                return false;
            };
            index = row_open;
        }
        index > 0 && self.tokens.is(index - 1, "VALUES") && index != open
    }

    /// Whether the `(` at `open` starts `INSERT INTO table (`'s column list.
    fn is_insert_column_list(&self, open: usize) -> bool {
        let mut index = open;
        // Step back over `name` or `schema.name`.
        while index > 0
            && matches!(
                self.tokens.kind(index - 1),
                Some(TokenKind::Word | TokenKind::QuotedIdentifier | TokenKind::Dot)
            )
        {
            index -= 1;
            if self.tokens.is(index, "INTO") {
                return index + 1 < open;
            }
        }
        false
    }

    /// The columns already assigned in the `SET` list that starts at `set`.
    fn assigned_columns(&self, set: usize) -> Vec<String> {
        (set + 1..self.tokens.len())
            .filter(|&index| {
                self.tokens.depth(index) == self.tokens.depth(set)
                    && self.tokens.text_of(index + 1) == "="
            })
            .filter_map(|index| self.tokens.name(index))
            .collect()
    }
}
