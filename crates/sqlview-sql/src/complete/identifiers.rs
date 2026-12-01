//! Names: writing one the way SQL needs it (bare, or quoted), and the
//! suggestions that are plain names, neither tables nor columns: schemas or
//! attached databases, and the windows a statement names.

use super::{Completer, Names, Score, Suggestion, SuggestionKind};
use crate::Dialect;

impl Completer<'_> {
    /// `name` as it must be written: bare when SQL reads it back the same,
    /// quoted otherwise. Reserved words and spaces always need quotes;
    /// capitals do in Postgres, which folds unquoted ASCII letters to
    /// lowercase. Letters beyond ASCII (`événements`) are read back as written.
    pub(super) fn identifier(&self, name: &str) -> String {
        let folds_case = self.dialect == Dialect::Postgres;
        let beyond_ascii = |c: char| !c.is_ascii() && c.is_alphanumeric();
        let allowed = |c: char| {
            c == '_'
                || c.is_ascii_digit()
                || c.is_ascii_lowercase()
                || (!folds_case && c.is_ascii_uppercase())
                || beyond_ascii(c)
        };
        let plain = name
            .chars()
            .next()
            .is_some_and(|c| allowed(c) && !c.is_ascii_digit())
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

    /// Every schema, for `SET SCHEMA |` and `DROP SCHEMA |`.
    pub(super) fn schemas(&self) -> Vec<Suggestion> {
        self.schema
            .namespaces
            .iter()
            .map(|namespace| Suggestion {
                label: namespace.name.clone(),
                insert: self.identifier(&namespace.name),
                kind: SuggestionKind::Schema,
                detail: String::new(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect()
    }

    /// The attached databases (SQLite) or schemas other than the default.
    pub(super) fn databases(&self) -> Vec<Suggestion> {
        let default = self.dialect.default_namespace();
        self.schema
            .namespaces
            .iter()
            .filter(|namespace| namespace.name != default && namespace.name != "temp")
            .map(|namespace| Suggestion {
                label: namespace.name.clone(),
                insert: self.identifier(&namespace.name),
                kind: SuggestionKind::Schema,
                detail: String::new(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect()
    }

    /// The windows the statement names in its `WINDOW` clause, for `OVER |`.
    pub(super) fn windows(&self) -> Vec<Suggestion> {
        // `WINDOW w1 AS (…), w2 AS (…)`: each name right before `AS (`, after the `WINDOW`.
        let tokens = self.tokens;
        let Some(window) = (0..tokens.len()).find(|&index| tokens.is(index, "WINDOW")) else {
            return Vec::new();
        };
        (window + 1..tokens.len().saturating_sub(2))
            .filter_map(|index| {
                tokens.word(index).filter(|_| {
                    tokens.is(index + 1, "AS")
                        && tokens.kind(index + 2) == Some(crate::TokenKind::OpenParen)
                })
            })
            .map(|name| Suggestion {
                label: name.to_string(),
                insert: self.identifier(name),
                kind: SuggestionKind::Alias,
                detail: "window".into(),
                names: Names::Nothing,
                score: Score::default(),
            })
            .collect()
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
