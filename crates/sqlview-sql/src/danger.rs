//! Which statements destroy data, to confirm before they run.
//!
//! Dropping something, emptying a table, a `DELETE` or `UPDATE` without a
//! `WHERE`, and dropping a column all destroy data that a rollback may not
//! bring back (DDL commits on its own in many setups). A keyword counts only
//! where a statement can start: at the very start, after `;`, inside
//! parentheses (a data-changing CTE), right after a CTE's body, or after
//! `EXPLAIN ANALYZE` (which runs the statement). So `ON DELETE CASCADE`,
//! `FOR UPDATE` and `DO UPDATE` never count, and neither does a quoted name
//! like `"where"`.
//!
//! Not detected: statements inside a `DO $$ … $$` block or a function body,
//! and `MERGE … THEN DELETE`.

use crate::{Dialect, Token, TokenKind, tokenize};

/// What `sql` would destroy, one line per statement that would: "deletes
/// every row of orders". Empty when it destroys nothing.
///
/// ```
/// use sqlview_sql::{Dialect, dangers};
/// assert_eq!(dangers("DELETE FROM orders", Dialect::Postgres), ["deletes every row of orders"]);
/// assert!(dangers("DELETE FROM orders WHERE id = 1", Dialect::Postgres).is_empty());
/// ```
pub fn dangers(sql: &str, dialect: Dialect) -> Vec<String> {
    let reader = Reader::new(sql, dialect);
    (0..reader.tokens.len())
        .filter(|&index| reader.starts_statement(index))
        .flat_map(|index| reader.danger_at(index))
        .collect()
}

/// The meaningful tokens of some SQL, each with its parenthesis depth.
struct Reader<'a> {
    sql: &'a str,
    tokens: Vec<Token>,
    /// How many parentheses are open just before each token.
    depth: Vec<usize>,
}

/// Words that name the kind of thing a `DROP` drops.
const OBJECT_KINDS: &[&str] = &[
    "TABLE",
    "VIEW",
    "MATERIALIZED",
    "INDEX",
    "SCHEMA",
    "DATABASE",
    "SEQUENCE",
    "FUNCTION",
    "PROCEDURE",
    "TYPE",
    "TRIGGER",
    "FOREIGN",
    "EXTENSION",
    "DOMAIN",
    "ROLE",
    "USER",
];

/// Words between a keyword and the name it acts on.
const BEFORE_NAME: &[&str] = &["IF", "EXISTS", "ONLY", "TABLE", "FROM", "CONCURRENTLY"];

/// What may follow `ALTER … DROP` without dropping a column.
const DROPS_NO_DATA: &[&str] = &[
    "NOT",
    "DEFAULT",
    "CONSTRAINT",
    "IDENTITY",
    "EXPRESSION",
    "STATISTICS",
];

impl<'a> Reader<'a> {
    fn new(sql: &'a str, dialect: Dialect) -> Self {
        let tokens: Vec<Token> = tokenize(sql, dialect)
            .into_iter()
            .filter(|token| !token.is_trivia())
            .collect();
        let mut open = 0usize;
        let depth = tokens
            .iter()
            .map(|token| {
                let before = open;
                match token.kind {
                    TokenKind::OpenParen => open += 1,
                    TokenKind::CloseParen => open = open.saturating_sub(1),
                    _ => {}
                }
                before
            })
            .collect();
        Reader { sql, tokens, depth }
    }

    /// Whether token `index` is the unquoted keyword `keyword`.
    fn is(&self, index: usize, keyword: &str) -> bool {
        self.tokens.get(index).is_some_and(|token| {
            token.kind == TokenKind::Word
                && self.sql[token.range.clone()].eq_ignore_ascii_case(keyword)
        })
    }

    fn is_any(&self, index: usize, keywords: &[&str]) -> bool {
        keywords.iter().any(|keyword| self.is(index, keyword))
    }

    fn kind(&self, index: usize) -> Option<TokenKind> {
        self.tokens.get(index).map(|token| token.kind)
    }

    /// Whether a destructive keyword at `index` begins a statement of its own.
    fn starts_statement(&self, index: usize) -> bool {
        if !self.is_any(index, &["DROP", "TRUNCATE", "DELETE", "UPDATE", "ALTER"]) {
            return false;
        }
        let Some(before) = index.checked_sub(1) else {
            return true;
        };
        match self.kind(before) {
            Some(TokenKind::Semicolon | TokenKind::OpenParen) => true,
            // After a CTE's body, unless it's `EXPLAIN (…)` without ANALYZE.
            Some(TokenKind::CloseParen) => self.explain_options_run_it(before).unwrap_or(true),
            _ => self.after_explain_analyze(before),
        }
    }

    /// For `EXPLAIN (options)` ending at `close`, whether the options include
    /// ANALYZE; `None` if the parentheses aren't EXPLAIN's.
    fn explain_options_run_it(&self, close: usize) -> Option<bool> {
        let open = (0..close).rev().find(|&index| {
            self.depth[index] == self.depth[close] - 1
                && self.kind(index) == Some(TokenKind::OpenParen)
        })?;
        let explain = open
            .checked_sub(1)
            .filter(|&index| self.is(index, "EXPLAIN"))?;
        Some((explain..close).any(|index| self.is_any(index, &["ANALYZE", "ANALYSE"])))
    }

    /// Whether the words ending at `last` are `EXPLAIN ANALYZE [VERBOSE]`.
    fn after_explain_analyze(&self, last: usize) -> bool {
        let options = ["ANALYZE", "ANALYSE", "VERBOSE"];
        let mut index = last;
        let mut analyzes = false;
        while self.is_any(index, &options) {
            analyzes |= self.is_any(index, &["ANALYZE", "ANALYSE"]);
            let Some(previous) = index.checked_sub(1) else {
                return false;
            };
            index = previous;
        }
        analyzes && self.is(index, "EXPLAIN")
    }

    /// Where the statement starting at `start` ends: at the `)` or `;` that
    /// closes its level, or the end.
    fn end_of_statement(&self, start: usize) -> usize {
        let level = self.depth[start];
        (start + 1..self.tokens.len())
            .find(|&index| {
                self.depth[index] == level
                    && matches!(
                        self.kind(index),
                        Some(TokenKind::CloseParen | TokenKind::Semicolon)
                    )
            })
            .unwrap_or(self.tokens.len())
    }

    /// The indexes of `keyword` in the statement starting at `start`, at its
    /// own level (not in a subquery).
    fn at_statement_level(
        &self,
        start: usize,
        keyword: &'static str,
    ) -> impl Iterator<Item = usize> + '_ {
        let level = self.depth[start];
        (start..self.end_of_statement(start))
            .filter(move |&index| self.depth[index] == level && self.is(index, keyword))
    }

    /// What the statement starting at `start` destroys, if anything.
    fn danger_at(&self, start: usize) -> Vec<String> {
        let has_where = self.at_statement_level(start, "WHERE").next().is_some();
        if self.is(start, "DROP") {
            vec![self.describe_drop(start)]
        } else if self.is(start, "TRUNCATE") {
            vec![format!(
                "empties {}",
                self.names_after(start + 1).0.join(", ")
            )]
        } else if self.is(start, "DELETE") && !has_where {
            vec![format!(
                "deletes every row of {}",
                self.name_after(start + 1)
            )]
        } else if self.is(start, "UPDATE") && !has_where {
            vec![format!(
                "changes every row of {}",
                self.name_after(start + 1)
            )]
        } else if self.is(start, "ALTER") {
            self.dropped_columns(start)
        } else {
            Vec::new()
        }
    }

    /// "drops the table orders", "drops the materialized view a, b".
    fn describe_drop(&self, start: usize) -> String {
        let mut index = start + 1;
        let mut kinds = Vec::new();
        while self.is_any(index, OBJECT_KINDS) {
            kinds.push(self.text(index).to_ascii_lowercase());
            index += 1;
        }
        let names = self.names_after(index).0.join(", ");
        if kinds.is_empty() {
            format!("drops {names}")
        } else {
            format!("drops the {} {names}", kinds.join(" "))
        }
    }

    /// "drops column note of orders", once per column an `ALTER` drops.
    fn dropped_columns(&self, start: usize) -> Vec<String> {
        let mut table_at = start + 1;
        while self.is_any(table_at, OBJECT_KINDS) {
            table_at += 1;
        }
        let table = self.name_after(table_at);
        self.at_statement_level(start, "DROP")
            .filter(|&drop| !self.is_any(drop + 1, DROPS_NO_DATA))
            .map(|drop| {
                let column_at = if self.is(drop + 1, "COLUMN") {
                    drop + 2
                } else {
                    drop + 1
                };
                format!("drops column {} of {table}", self.name_after(column_at))
            })
            .collect()
    }

    /// The name at `index`, past `IF EXISTS`, `ONLY`, `OR REPLACE` and the like.
    fn name_after(&self, index: usize) -> String {
        self.names_after(index)
            .0
            .into_iter()
            .next()
            .unwrap_or_else(|| "a table".to_string())
    }

    /// The comma-separated names starting at `index`, as written
    /// (`public.orders`), and the index after them.
    fn names_after(&self, mut index: usize) -> (Vec<String>, usize) {
        loop {
            if self.is(index, "OR") {
                // SQLite's `UPDATE OR REPLACE`: skip the conflict clause.
                index += 2;
            } else if self.is_any(index, BEFORE_NAME) {
                index += 1;
            } else {
                break;
            }
        }
        let mut names = Vec::new();
        while let Some(end) = self.qualified_name_end(index) {
            let range = self.tokens[index].range.start..self.tokens[end].range.end;
            names.push(self.sql[range].to_string());
            index = end + 1;
            if self.kind(index) != Some(TokenKind::Comma) {
                break;
            }
            index += 1;
        }
        (names, index)
    }

    /// The last token of a name like `a.b.c` starting at `index`.
    fn qualified_name_end(&self, index: usize) -> Option<usize> {
        let is_name = |at: usize| {
            matches!(
                self.kind(at),
                Some(TokenKind::Word | TokenKind::QuotedIdentifier)
            )
        };
        if !is_name(index) {
            return None;
        }
        let mut end = index;
        while self.kind(end + 1) == Some(TokenKind::Dot) && is_name(end + 2) {
            end += 2;
        }
        Some(end)
    }

    fn text(&self, index: usize) -> &str {
        &self.sql[self.tokens[index].range.clone()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(sql: &str) -> Vec<String> {
        dangers(sql, Dialect::Postgres)
    }

    #[test]
    fn names_what_is_destroyed() {
        assert_eq!(
            says("DROP TABLE IF EXISTS orders"),
            ["drops the table orders"]
        );
        assert_eq!(
            says("DROP TABLE a, public.b"),
            ["drops the table a, public.b"]
        );
        assert_eq!(
            says("DROP INDEX CONCURRENTLY orders_by_date"),
            ["drops the index orders_by_date"]
        );
        assert_eq!(
            says("drop materialized view stats"),
            ["drops the materialized view stats"]
        );
        assert_eq!(
            says("TRUNCATE TABLE ONLY orders, items"),
            ["empties orders, items"]
        );
        assert_eq!(
            says("DELETE FROM public.orders"),
            ["deletes every row of public.orders"]
        );
        assert_eq!(
            says("UPDATE orders SET status = 'x'"),
            ["changes every row of orders"]
        );
        assert_eq!(
            dangers("UPDATE OR REPLACE orders SET n = 1", Dialect::Sqlite),
            ["changes every row of orders"]
        );
        assert_eq!(
            says("ALTER TABLE orders DROP COLUMN note"),
            ["drops column note of orders"]
        );
        assert_eq!(
            says("ALTER TABLE orders DROP note, DROP IF EXISTS x"),
            ["drops column note of orders", "drops column x of orders"]
        );
    }

    #[test]
    fn finds_statements_wherever_they_can_start() {
        assert_eq!(
            says("WITH d AS (DELETE FROM orders RETURNING *) SELECT * FROM d"),
            ["deletes every row of orders"]
        );
        assert_eq!(
            says("WITH old AS (SELECT id FROM orders WHERE true) DELETE FROM orders"),
            ["deletes every row of orders"],
            "a WHERE inside the CTE doesn't count"
        );
        assert_eq!(
            says("UPDATE orders SET total = (SELECT 1 WHERE true)"),
            ["changes every row of orders"],
            "nor one in a subquery"
        );
        assert_eq!(
            says("EXPLAIN ANALYZE DELETE FROM orders"),
            ["deletes every row of orders"]
        );
        assert_eq!(
            says("EXPLAIN (ANALYZE, BUFFERS) DELETE FROM orders"),
            ["deletes every row of orders"]
        );
        assert_eq!(
            says("SELECT 1; DROP TABLE orders"),
            ["drops the table orders"]
        );
    }

    #[test]
    fn quoted_names_are_never_keywords() {
        assert_eq!(
            says(r#"UPDATE orders SET "where" = 1"#),
            ["changes every row of orders"]
        );
        assert_eq!(
            says(r#"DELETE FROM "where""#),
            [r#"deletes every row of "where""#]
        );
        assert_eq!(
            dangers("DELETE FROM [where]", Dialect::Sqlite),
            ["deletes every row of [where]"]
        );
        assert!(says(r#"WITH "delete" AS (SELECT 1) SELECT * FROM "delete""#).is_empty());
        assert!(says(r#"ALTER TABLE orders ADD COLUMN "drop" int"#).is_empty());
    }

    #[test]
    fn leaves_harmless_statements_alone() {
        for sql in [
            "DELETE FROM orders WHERE id = 1",
            "UPDATE orders SET n = 1 WHERE CURRENT OF c",
            "SELECT * FROM orders FOR UPDATE",
            "CREATE TABLE t (a int REFERENCES b ON DELETE CASCADE ON UPDATE SET NULL)",
            "INSERT INTO t VALUES (1) ON CONFLICT (a) DO UPDATE SET a = 2",
            "EXPLAIN DELETE FROM orders",
            "EXPLAIN (COSTS OFF) DELETE FROM orders",
            "ALTER TABLE orders ALTER COLUMN note DROP NOT NULL",
            "ALTER TABLE orders ALTER COLUMN note DROP DEFAULT",
            "ALTER TABLE orders DROP CONSTRAINT orders_pkey",
            "ALTER TABLE orders ADD COLUMN note text",
            "SELECT 'DROP TABLE orders'",
            "-- DROP TABLE orders",
        ] {
            assert!(says(sql).is_empty(), "{sql} is harmless");
        }
    }
}
