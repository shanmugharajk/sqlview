//! Keywords and other fixed words, written in the case being typed, and the
//! lists of keywords offered at the start of a statement, after a table, and
//! where an expression begins.

use super::{Completer, Names, Score, Suggestion, SuggestionKind};
use crate::Dialect;

impl Completer<'_> {
    pub(super) fn keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
        keywords
            .iter()
            .map(|keyword| self.keyword(keyword, SuggestionKind::Keyword))
            .collect()
    }

    /// Keywords the grammar expects here, in the case being typed, ahead of
    /// anything else.
    pub(super) fn expected_keywords(&self, keywords: &[&str]) -> Vec<Suggestion> {
        keywords
            .iter()
            .filter(|keyword| match self.dialect {
                Dialect::Postgres => !SQLITE_ONLY_KEYWORDS.contains(keyword),
                Dialect::Sqlite => !POSTGRES_ONLY_KEYWORDS.contains(keyword),
            })
            .map(|keyword| self.keyword(keyword, SuggestionKind::Expected))
            .collect()
    }

    /// `keyword` as a suggestion of `kind`, in the case being typed.
    fn keyword(&self, keyword: &str, kind: SuggestionKind) -> Suggestion {
        let text = if self.typing_lowercase() {
            keyword.to_lowercase()
        } else {
            keyword.to_string()
        };
        Suggestion {
            label: text.clone(),
            insert: text,
            kind,
            detail: String::new(),
            names: Names::Nothing,
            score: Score::default(),
        }
    }

    /// Words offered exactly as written: pragmas and their values.
    pub(super) fn literal_words(&self, words: &[&str]) -> Vec<Suggestion> {
        words
            .iter()
            .map(|word| Suggestion {
                label: word.to_string(),
                insert: word.to_string(),
                kind: SuggestionKind::Expected,
                detail: String::new(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect()
    }

    /// The statements that can start here, in this dialect.
    pub(super) fn statement_keywords(&self) -> &'static [&'static str] {
        match self.dialect {
            Dialect::Sqlite => SQLITE_STATEMENT_KEYWORDS,
            Dialect::Postgres => POSTGRES_STATEMENT_KEYWORDS,
        }
    }

    /// A keyword written inside a longer suggestion, in the statement's own case.
    pub(super) fn keyword_case(&self, keyword: &str) -> String {
        if self.scope.lowercase_keywords {
            keyword.to_lowercase()
        } else {
            keyword.to_string()
        }
    }

    /// Keywords follow the case being typed (`sel` suggests `select`), or
    /// else the case the statement already uses.
    pub(super) fn typing_lowercase(&self) -> bool {
        let prefix = &self.scope.prefix;
        if prefix.is_empty() {
            self.scope.lowercase_keywords
        } else {
            !prefix.chars().any(char::is_uppercase)
        }
    }
}

const SQLITE_STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "REPLACE INTO",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "CREATE TRIGGER",
    "ALTER TABLE",
    "DROP TABLE",
    "EXPLAIN",
    "EXPLAIN QUERY PLAN",
    "PRAGMA",
    "VACUUM",
    "ANALYZE",
    "ATTACH",
    "DETACH",
    "REINDEX",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
];

const POSTGRES_STATEMENT_KEYWORDS: &[&str] = &[
    "SELECT",
    "WITH",
    "INSERT INTO",
    "UPDATE",
    "DELETE FROM",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE VIEW",
    "CREATE MATERIALIZED VIEW",
    "CREATE FUNCTION",
    "ALTER TABLE",
    "DROP TABLE",
    "TRUNCATE",
    "EXPLAIN",
    "EXPLAIN ANALYZE",
    "COPY",
    "VACUUM",
    "ANALYZE",
    "GRANT",
    "REVOKE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "MERGE INTO",
    "SET",
    "SHOW",
    "COMMENT ON",
    "REFRESH MATERIALIZED VIEW",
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

/// Keywords that can begin an expression. Operators like `AND` or `IN` only
/// follow one, and the grammar offers those there.
pub(super) const STARTING_KEYWORDS: &[&str] = &[
    "NOT", "EXISTS", "CASE", "NULL", "TRUE", "FALSE", "DISTINCT", "SELECT", "INTERVAL",
];

/// Keywords only Postgres has.
const POSTGRES_ONLY_KEYWORDS: &[&str] = &[
    "ILIKE",
    "NOT ILIKE",
    "FOR UPDATE",
    "DISTINCT FROM",
    "NOT DISTINCT FROM",
    "ON CONSTRAINT",
    "WITHIN GROUP",
];

/// Keywords only SQLite has.
const SQLITE_ONLY_KEYWORDS: &[&str] = &["GLOB", "REGEXP", "INDEXED BY", "NOT INDEXED"];
