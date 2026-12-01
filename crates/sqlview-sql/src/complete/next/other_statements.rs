//! What comes next in the statements that are neither queries nor
//! definitions: `PRAGMA`, `EXPLAIN`, transactions, attaching databases, and
//! SQLite's `INSERT OR …`.

use super::{Before, Next};
use crate::{Dialect, TokenKind};

const CONFLICT_ACTIONS: &[&str] = &["REPLACE", "IGNORE", "ABORT", "FAIL", "ROLLBACK"];

/// The pragmas worth offering, and the values the common ones take.
pub(in crate::complete) const PRAGMAS: &[&str] = &[
    "foreign_keys",
    "journal_mode",
    "synchronous",
    "table_info",
    "table_xinfo",
    "index_list",
    "index_info",
    "foreign_key_list",
    "foreign_key_check",
    "integrity_check",
    "quick_check",
    "user_version",
    "busy_timeout",
    "cache_size",
    "page_size",
    "page_count",
    "wal_checkpoint",
    "optimize",
    "database_list",
    "compile_options",
    "temp_store",
    "mmap_size",
    "auto_vacuum",
    "encoding",
    "recursive_triggers",
    "case_sensitive_like",
    "application_id",
];
const TABLE_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "index_list",
    "foreign_key_list",
    "foreign_key_check",
];

fn pragma_values(pragma: &str) -> Option<&'static [&'static str]> {
    let values: &[&str] = match pragma.to_ascii_lowercase().as_str() {
        "foreign_keys" | "recursive_triggers" | "case_sensitive_like" => &["ON", "OFF"],
        "journal_mode" => &["WAL", "DELETE", "TRUNCATE", "PERSIST", "MEMORY", "OFF"],
        "synchronous" => &["NORMAL", "FULL", "EXTRA", "OFF"],
        "temp_store" => &["DEFAULT", "FILE", "MEMORY"],
        "auto_vacuum" => &["NONE", "FULL", "INCREMENTAL"],
        _ => return None,
    };
    Some(values)
}

impl Before<'_> {
    /// The grammar of the statement's own kind, when it isn't a query.
    /// `typed` is the word being typed.
    pub(super) fn statement_words(&self, last: usize, typed: &str) -> Option<Next> {
        let first = self.tokens.word(0)?.to_ascii_uppercase();
        match first.as_str() {
            "PRAGMA" => self.pragma(last),
            "CREATE" => self.create(last, typed),
            "DROP" => self.drop(last),
            "ALTER" => self.alter(last, typed),
            "EXPLAIN" => self.explain(last),
            "INSERT" | "REPLACE" | "UPDATE" => self.conflict_clause(last, &first),
            "ATTACH" => match last {
                0 => Some(Next::Only(&["DATABASE"])),
                _ if self.tokens.kind(last) == Some(TokenKind::String) => Some(Next::Only(&["AS"])),
                _ => None,
            },
            "DETACH" if last == 0 || (last == 1 && self.tokens.is(1, "DATABASE")) => {
                Some(Next::Databases)
            }
            "REINDEX" | "VACUUM" | "ANALYZE" if last == 0 && self.dialect == Dialect::Sqlite => {
                (first == "REINDEX").then_some(Next::Tables {
                    views: false,
                    namespace: None,
                })
            }
            "BEGIN" if last == 0 => Some(match self.dialect {
                Dialect::Sqlite => {
                    Next::Only(&["DEFERRED", "IMMEDIATE", "EXCLUSIVE", "TRANSACTION"])
                }
                Dialect::Postgres => Next::Only(&["TRANSACTION", "ISOLATION LEVEL", "READ ONLY"]),
            }),
            "SAVEPOINT" | "RELEASE" | "ROLLBACK" if last == 0 && first != "ROLLBACK" => {
                Some(Next::Nothing)
            }
            _ => None,
        }
    }

    fn pragma(&self, last: usize) -> Option<Next> {
        let named = |index: usize| self.tokens.word(index).map(str::to_string);
        // `PRAGMA |` or `PRAGMA schema.|`
        if last == 0 || (last == 2 && self.tokens.kind(2) == Some(TokenKind::Dot)) {
            return Some(Next::Literal(PRAGMAS));
        }
        let pragma = if self.tokens.kind(2) == Some(TokenKind::Dot) {
            named(3)
        } else {
            named(1)
        }?;
        if self.tokens.text_of(last) == "=" {
            return pragma_values(&pragma).map(Next::Literal);
        }
        let lists_tables = TABLE_PRAGMAS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&pragma));
        (self.tokens.kind(last) == Some(TokenKind::OpenParen) && lists_tables).then_some(
            Next::Tables {
                views: true,
                namespace: None,
            },
        )
    }

    fn explain(&self, last: usize) -> Option<Next> {
        const EXPLAINABLE: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "WITH"];
        let next = match (
            self.dialect,
            self.tokens.word(last)?.to_ascii_uppercase().as_str(),
        ) {
            (Dialect::Sqlite, "EXPLAIN") => {
                Next::Only(&["QUERY PLAN", "SELECT", "INSERT", "UPDATE", "DELETE", "WITH"])
            }
            (Dialect::Sqlite, "QUERY") => Next::Only(&["PLAN"]),
            (Dialect::Sqlite, "PLAN") => Next::Only(EXPLAINABLE),
            (Dialect::Postgres, "EXPLAIN") => Next::Only(&[
                "ANALYZE", "VERBOSE", "SELECT", "INSERT", "UPDATE", "DELETE", "WITH",
            ]),
            (Dialect::Postgres, "ANALYZE" | "VERBOSE") if last <= 2 => Next::Only(EXPLAINABLE),
            _ => return None,
        };
        Some(next)
    }

    /// SQLite's `INSERT OR REPLACE`, `UPDATE OR IGNORE`, `REPLACE INTO`.
    fn conflict_clause(&self, last: usize, first: &str) -> Option<Next> {
        let sqlite = self.dialect == Dialect::Sqlite;
        match (first, last) {
            ("INSERT", 0) if sqlite => Some(Next::Only(&["INTO", "OR"])),
            ("INSERT", 0) => Some(Next::Only(&["INTO"])),
            ("REPLACE", 0) => Some(Next::Only(&["INTO"])),
            ("INSERT" | "UPDATE", 1) if self.tokens.is(1, "OR") => {
                Some(Next::Only(CONFLICT_ACTIONS))
            }
            ("INSERT", 2) if self.tokens.is(1, "OR") => Some(Next::Only(&["INTO"])),
            ("UPDATE", 2) if self.tokens.is(1, "OR") => Some(Next::Tables {
                views: false,
                namespace: None,
            }),
            _ => None,
        }
    }
}
