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

/// What a statement would destroy that a rollback may not bring back, in a
/// few words, or `None` when it's harmless: dropping something, emptying a
/// table, or a `DELETE` or `UPDATE` without a `WHERE`.
///
/// ```
/// use sqlview_sql::{Dialect, destructive};
/// assert_eq!(destructive("DELETE FROM orders", Dialect::Postgres).as_deref(), Some("deletes every row of orders"));
/// assert_eq!(destructive("DELETE FROM orders WHERE id = 1", Dialect::Postgres), None);
/// ```
pub fn destructive(sql: &str, dialect: Dialect) -> Option<String> {
    // The statement's words outside parentheses (a subquery's WHERE doesn't count).
    let tokens = tokenize(sql, dialect);
    let mut depth = 0usize;
    let words: Vec<String> = tokens
        .iter()
        .filter_map(|token| {
            match token.kind {
                TokenKind::OpenParen => depth += 1,
                TokenKind::CloseParen => depth = depth.saturating_sub(1),
                TokenKind::Word | TokenKind::QuotedIdentifier if depth == 0 => {
                    return Some(crate::scope::unquote_if_quoted(
                        &sql[token.range.clone()],
                        token.kind,
                    ));
                }
                _ => {}
            }
            None
        })
        .collect();
    let upper = |index: usize| words.get(index).map(|word| word.to_ascii_uppercase());
    let is = |index: usize, keyword: &str| upper(index).as_deref() == Some(keyword);
    // Skip a `WITH`'s CTE names and `AS`es to the statement itself.
    let start = if is(0, "WITH") {
        (1..words.len()).find(|&index| {
            matches!(
                upper(index).as_deref(),
                Some("DELETE" | "UPDATE" | "SELECT" | "INSERT")
            )
        })?
    } else {
        0
    };
    let has_where = (start..words.len()).any(|index| is(index, "WHERE"));
    // The name after `index`, past `IF EXISTS`, `ONLY` and `TABLE`.
    let name_after = |mut index: usize| {
        while matches!(
            upper(index).as_deref(),
            Some("IF" | "EXISTS" | "ONLY" | "TABLE" | "FROM")
        ) {
            index += 1;
        }
        words.get(index).cloned().unwrap_or_default()
    };
    match upper(start).as_deref()? {
        "DROP" => {
            let what = words.get(start + 1)?.to_ascii_lowercase();
            Some(format!("drops the {what} {}", name_after(start + 2)))
        }
        "TRUNCATE" => Some(format!("empties {}", name_after(start + 1))),
        "DELETE" if !has_where => Some(format!("deletes every row of {}", name_after(start + 1))),
        "UPDATE" if !has_where => Some(format!("changes every row of {}", name_after(start + 1))),
        "ALTER" if (start..words.len()).any(|index| is(index, "DROP")) => {
            Some(format!("drops part of {}", name_after(start + 1)))
        }
        _ => None,
    }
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
    fn knows_what_a_statement_would_destroy() {
        let says = |sql: &str| destructive(sql, Dialect::Postgres);
        assert_eq!(
            says("DROP TABLE IF EXISTS orders").as_deref(),
            Some("drops the table orders")
        );
        assert_eq!(
            says("TRUNCATE TABLE ONLY orders").as_deref(),
            Some("empties orders")
        );
        assert_eq!(
            says("DELETE FROM orders").as_deref(),
            Some("deletes every row of orders")
        );
        assert_eq!(
            says("UPDATE orders SET status = 'x'").as_deref(),
            Some("changes every row of orders")
        );
        assert_eq!(
            says("WITH old AS (SELECT id FROM orders WHERE true) DELETE FROM orders").as_deref(),
            Some("deletes every row of orders"),
            "a WHERE inside the CTE doesn't count"
        );
        assert_eq!(
            says("UPDATE orders SET total = (SELECT 1 WHERE true)").as_deref(),
            Some("changes every row of orders"),
            "nor one in a subquery"
        );
        assert_eq!(
            says("ALTER TABLE orders DROP COLUMN note").as_deref(),
            Some("drops part of orders")
        );
        assert_eq!(says("DELETE FROM orders WHERE id = 1"), None);
        assert_eq!(says("SELECT * FROM orders"), None);
        assert_eq!(says("ALTER TABLE orders ADD COLUMN note text"), None);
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
