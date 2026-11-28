//! Keywords, functions, and writing names the way SQL needs them.

use super::{Completer, Suggestion, SuggestionKind};
use crate::Dialect;

impl Completer<'_> {
    pub(super) fn keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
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

    /// A keyword written inside a longer suggestion, in the statement's own case.
    pub(super) fn keyword_case(&self, keyword: &str) -> String {
        if self.scope.lowercase_keywords {
            keyword.to_lowercase()
        } else {
            keyword.to_string()
        }
    }

    pub(super) fn functions(&self) -> Vec<Suggestion> {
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
    pub(super) fn typing_lowercase(&self) -> bool {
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
    pub(super) fn identifier(&self, name: &str) -> String {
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

/// Words that can't be used as a bare name in either dialect.
pub(super) const RESERVED_WORDS: &[&str] = &[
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

pub(super) const STATEMENT_KEYWORDS: &[&str] = &[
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

pub(super) const AFTER_TABLE_KEYWORDS: &[&str] = &[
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

pub(super) const EXPRESSION_KEYWORDS: &[&str] = &[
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

pub(super) const COMMON_FUNCTIONS: &[&str] = &[
    "count", "sum", "avg", "min", "max", "coalesce", "nullif", "lower", "upper", "length", "trim",
    "replace", "substr", "round", "abs", "cast",
];

pub(super) const SQLITE_FUNCTIONS: &[&str] = &[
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

pub(super) const POSTGRES_FUNCTIONS: &[&str] = &[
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
