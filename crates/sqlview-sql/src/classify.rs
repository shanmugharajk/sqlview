//! What kind of statement a piece of SQL is, from its leading keywords.

use crate::{Dialect, TokenKind, tokenize};

/// The broad kind of a statement, for deciding what the UI does after it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    /// Reads rows: `SELECT`, `VALUES`, `SHOW`, `EXPLAIN`, `WITH … SELECT`.
    Query,
    /// Changes rows: `INSERT`, `UPDATE`, `DELETE`, `MERGE`, `REPLACE`, including after `WITH`.
    DataChange,
    /// Changes the database's structure: `CREATE`, `ALTER`, `DROP`, `ATTACH`, …
    SchemaChange,
    /// Opens or ends a transaction: `BEGIN`, `COMMIT`, `ROLLBACK`, …
    Transaction,
    Other,
}

impl StatementKind {
    /// What kind of statement `sql` is. `sql` should hold one statement.
    pub fn of(sql: &str, dialect: Dialect) -> Self {
        let tokens = tokenize(sql, dialect);
        let mut depth = 0usize;
        let mut words = tokens.iter().filter_map(|token| {
            match token.kind {
                TokenKind::OpenParen => depth += 1,
                TokenKind::CloseParen => depth = depth.saturating_sub(1),
                TokenKind::Word if depth == 0 => return Some(&sql[token.range.clone()]),
                _ => {}
            }
            None
        });
        let Some(first) = words.next() else {
            return StatementKind::Other;
        };
        if first.eq_ignore_ascii_case("WITH") {
            // `WITH … AS (…)` is followed, outside the parentheses, by the real statement.
            return words
                .map(kind_of_keyword)
                .find(|kind| matches!(kind, StatementKind::Query | StatementKind::DataChange))
                .unwrap_or(StatementKind::Query);
        }
        kind_of_keyword(first)
    }
}

/// Whether `sql` (one or more statements) ends a transaction or rolls part
/// of one back, which can undo schema changes: `COMMIT`, `END`, `ROLLBACK`
/// (with or without `TO SAVEPOINT`), `ABORT`.
pub fn ends_a_transaction(sql: &str, dialect: Dialect) -> bool {
    crate::split_statements(sql, dialect)
        .into_iter()
        .any(|range| {
            let statement = &sql[range];
            let first_word = tokenize(statement, dialect)
                .into_iter()
                .find(|token| !token.is_trivia())
                .filter(|token| token.kind == TokenKind::Word)
                .map(|token| statement[token.range].to_ascii_uppercase());
            matches!(
                first_word.as_deref(),
                Some("COMMIT" | "END" | "ROLLBACK" | "ABORT")
            )
        })
}

fn kind_of_keyword(word: &str) -> StatementKind {
    let is_any = |keywords: &[&str]| {
        keywords
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(word))
    };
    if is_any(&["SELECT", "VALUES", "TABLE", "SHOW", "EXPLAIN", "PRAGMA"]) {
        StatementKind::Query
    } else if is_any(&["INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE", "UPSERT"]) {
        StatementKind::DataChange
    } else if is_any(&[
        "CREATE", "ALTER", "DROP", "ATTACH", "DETACH", "COMMENT", "RENAME",
    ]) {
        StatementKind::SchemaChange
    } else if is_any(&[
        "BEGIN",
        "START",
        "COMMIT",
        "END",
        "ROLLBACK",
        "ABORT",
        "SAVEPOINT",
        "RELEASE",
    ]) {
        StatementKind::Transaction
    } else {
        StatementKind::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_statements_end_a_transaction() {
        let ends = |sql| ends_a_transaction(sql, Dialect::Postgres);
        assert!(ends("COMMIT"));
        assert!(ends("UPDATE t SET a = 1; rollback to savepoint s"));
        assert!(!ends("BEGIN"));
        assert!(!ends("SAVEPOINT s; RELEASE s"));
        assert!(!ends("SELECT 'COMMIT'"));
    }

    fn kind(sql: &str) -> StatementKind {
        StatementKind::of(sql, Dialect::Postgres)
    }

    #[test]
    fn classifies_by_leading_keyword() {
        assert_eq!(kind("select 1"), StatementKind::Query);
        assert_eq!(
            kind("  -- note\nUPDATE t SET x = 1"),
            StatementKind::DataChange
        );
        assert_eq!(kind("CREATE INDEX i ON t (x)"), StatementKind::SchemaChange);
        assert_eq!(kind("rollback"), StatementKind::Transaction);
        assert_eq!(kind("VACUUM"), StatementKind::Other);
        assert_eq!(kind(""), StatementKind::Other);
    }

    #[test]
    fn looks_past_with_clauses() {
        assert_eq!(
            kind("WITH old AS (SELECT id FROM t) DELETE FROM t USING old WHERE t.id = old.id"),
            StatementKind::DataChange
        );
        assert_eq!(
            kind("WITH a AS (DELETE FROM t RETURNING *) SELECT * FROM a"),
            StatementKind::Query
        );
        assert_eq!(
            kind("WITH RECURSIVE n(i) AS (SELECT 1) SELECT i FROM n"),
            StatementKind::Query
        );
    }
}
