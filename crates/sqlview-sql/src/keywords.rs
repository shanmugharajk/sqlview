//! Reserved words and common keywords, used for highlighting and completion.

use crate::Dialect;

// Each list is sorted, so lookups are a binary search.

/// Keywords both dialects share.
const COMMON: &[&str] = &[
    "ABORT",
    "ACTION",
    "ADD",
    "AFTER",
    "ALL",
    "ALTER",
    "ALWAYS",
    "ANALYZE",
    "AND",
    "AS",
    "ASC",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "EACH",
    "ELSE",
    "END",
    "ESCAPE",
    "EXCEPT",
    "EXCLUDE",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FILTER",
    "FIRST",
    "FOLLOWING",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GENERATED",
    "GROUP",
    "GROUPS",
    "HAVING",
    "IF",
    "IMMEDIATE",
    "IN",
    "INDEX",
    "INITIALLY",
    "INNER",
    "INSERT",
    "INSTEAD",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LAST",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATERIALIZED",
    "NATURAL",
    "NO",
    "NOT",
    "NOTHING",
    "NULL",
    "NULLS",
    "OF",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OTHERS",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRECEDING",
    "PRIMARY",
    "RANGE",
    "RECURSIVE",
    "REFERENCES",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURNING",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SELECT",
    "SET",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TIES",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "UNBOUNDED",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "WITHOUT",
];

const SQLITE_ONLY: &[&str] = &[
    "ATTACH",
    "AUTOINCREMENT",
    "DATABASE",
    "DETACH",
    "EXCLUSIVE",
    "FAIL",
    "GLOB",
    "IGNORE",
    "INDEXED",
    "ISNULL",
    "MATCH",
    "NOTNULL",
    "PLAN",
    "PRAGMA",
    "QUERY",
    "RAISE",
    "REGEXP",
    "REINDEX",
    "ROWID",
    "STRICT",
    "VIRTUAL",
];

const POSTGRES_ONLY: &[&str] = &[
    "ANY",
    "ARRAY",
    "ASYMMETRIC",
    "AUTHORIZATION",
    "BOTH",
    "CALL",
    "CONCURRENTLY",
    "COPY",
    "CURRENT_ROLE",
    "CURRENT_SCHEMA",
    "CURRENT_USER",
    "CURSOR",
    "DECLARE",
    "DOMAIN",
    "EXTENSION",
    "FETCH",
    "FUNCTION",
    "GRANT",
    "ILIKE",
    "LANGUAGE",
    "LATERAL",
    "LEADING",
    "LISTEN",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "LOCK",
    "NOTIFY",
    "ONLY",
    "OWNER",
    "PROCEDURE",
    "REFRESH",
    "RETURNS",
    "REVOKE",
    "ROLE",
    "SCHEMA",
    "SEQUENCE",
    "SESSION_USER",
    "SHOW",
    "SIMILAR",
    "SOME",
    "SYMMETRIC",
    "TABLESAMPLE",
    "TRAILING",
    "TRUNCATE",
    "TYPE",
    "USER",
    "VARIADIC",
    "VERBOSE",
];

/// The longest keyword is shorter than this, so longer words are never keywords.
const MAX_KEYWORD_LEN: usize = 24;

/// Whether `word` is a keyword in `dialect`, ignoring case.
pub fn is_keyword(word: &str, dialect: Dialect) -> bool {
    if word.len() > MAX_KEYWORD_LEN {
        return false;
    }
    let mut buffer = [0u8; MAX_KEYWORD_LEN];
    let upper = &mut buffer[..word.len()];
    upper.copy_from_slice(word.as_bytes());
    upper.make_ascii_uppercase();
    let Ok(upper) = std::str::from_utf8(upper) else {
        return false;
    };
    let dialect_only = match dialect {
        Dialect::Sqlite => SQLITE_ONLY,
        Dialect::Postgres => POSTGRES_ONLY,
    };
    COMMON.binary_search(&upper).is_ok() || dialect_only.binary_search(&upper).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_sorted_and_short_enough() {
        for list in [COMMON, SQLITE_ONLY, POSTGRES_ONLY] {
            assert!(
                list.is_sorted(),
                "keyword lists must stay sorted for binary search"
            );
            assert!(list.iter().all(|word| word.len() <= MAX_KEYWORD_LEN));
        }
    }

    #[test]
    fn keywords_ignore_case_and_respect_the_dialect() {
        assert!(is_keyword("select", Dialect::Sqlite));
        assert!(is_keyword("Pragma", Dialect::Sqlite));
        assert!(!is_keyword("pragma", Dialect::Postgres));
        assert!(is_keyword("ilike", Dialect::Postgres));
        assert!(!is_keyword("users", Dialect::Postgres));
    }
}
