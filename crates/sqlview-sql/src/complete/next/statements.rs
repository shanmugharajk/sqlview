//! What comes next in statements other than queries: DDL, `PRAGMA`,
//! triggers' headers, transactions, and SQLite's `INSERT OR …`.

use super::{Before, Next};
use crate::Dialect;

const SQLITE_CREATE: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE INDEX",
    "TRIGGER",
    "VIRTUAL TABLE",
    "TEMP TABLE",
    "TEMP VIEW",
];
const POSTGRES_CREATE: &[&str] = &[
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE INDEX",
    "MATERIALIZED VIEW",
    "FUNCTION",
    "OR REPLACE",
    "SCHEMA",
    "SEQUENCE",
    "TRIGGER",
    "TYPE",
    "EXTENSION",
    "TEMPORARY TABLE",
];
const CONFLICT_ACTIONS: &[&str] = &["REPLACE", "IGNORE", "ABORT", "FAIL", "ROLLBACK"];
const COLUMN_CONSTRAINTS: &[&str] = &[
    "PRIMARY KEY",
    "NOT NULL",
    "UNIQUE",
    "DEFAULT",
    "REFERENCES",
    "CHECK",
    "COLLATE",
    "GENERATED ALWAYS AS",
];
const REFERENTIAL_ACTIONS: &[&str] = &[
    "CASCADE",
    "SET NULL",
    "SET DEFAULT",
    "RESTRICT",
    "NO ACTION",
];
const TRIGGER_EVENTS: &[&str] = &["INSERT", "UPDATE", "DELETE", "UPDATE OF"];
const ALTER_TABLE_ACTIONS: &[&str] = &["ADD COLUMN", "RENAME TO", "RENAME COLUMN", "DROP COLUMN"];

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
    pub(super) fn statement_words(&self, last: usize, typed: &str) -> Option<Next> {
        let first = self.tokens.word(0)?.to_ascii_uppercase();
        match first.as_str() {
            "PRAGMA" => self.pragma(last),
            "CREATE" => self.create(last, typed),
            "DROP" => self.drop(last),
            "ALTER" => self.alter(last),
            "EXPLAIN" => self.explain(last),
            "INSERT" | "REPLACE" | "UPDATE" => self.conflict_clause(last, &first),
            "ATTACH" => match last {
                0 => Some(Next::Only(&["DATABASE"])),
                _ if self.tokens.kind(last) == Some(crate::TokenKind::String) => {
                    Some(Next::Only(&["AS"]))
                }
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
        if last == 0 || (last == 2 && self.tokens.kind(2) == Some(crate::TokenKind::Dot)) {
            return Some(Next::Literal(PRAGMAS));
        }
        let pragma = if self.tokens.kind(2) == Some(crate::TokenKind::Dot) {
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
        (self.tokens.kind(last) == Some(crate::TokenKind::OpenParen) && lists_tables).then_some(
            Next::Tables {
                views: true,
                namespace: None,
            },
        )
    }

    fn explain(&self, last: usize) -> Option<Next> {
        const STATEMENTS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "WITH"];
        let next = match (
            self.dialect,
            self.tokens.word(last)?.to_ascii_uppercase().as_str(),
        ) {
            (Dialect::Sqlite, "EXPLAIN") => {
                Next::Only(&["QUERY PLAN", "SELECT", "INSERT", "UPDATE", "DELETE", "WITH"])
            }
            (Dialect::Sqlite, "QUERY") => Next::Only(&["PLAN"]),
            (Dialect::Sqlite, "PLAN") => Next::Only(STATEMENTS),
            (Dialect::Postgres, "EXPLAIN") => Next::Only(&[
                "ANALYZE", "VERBOSE", "SELECT", "INSERT", "UPDATE", "DELETE", "WITH",
            ]),
            (Dialect::Postgres, "ANALYZE" | "VERBOSE") if last <= 2 => Next::Only(STATEMENTS),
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

    fn drop(&self, last: usize) -> Option<Next> {
        let what = self.tokens.word(1).map(str::to_ascii_uppercase);
        let next = match (
            last,
            what.as_deref(),
            self.tokens
                .word(last)
                .map(str::to_ascii_uppercase)
                .as_deref(),
        ) {
            (0, _, _) => Next::Only(&["TABLE", "VIEW", "INDEX", "TRIGGER"]),
            (_, _, Some("IF")) => Next::Only(&["EXISTS"]),
            (_, Some("TABLE"), Some("TABLE" | "EXISTS")) => Next::Tables {
                views: false,
                namespace: None,
            },
            (_, Some("VIEW"), Some("VIEW" | "EXISTS")) => Next::Views,
            (_, Some("INDEX" | "TRIGGER"), Some("INDEX" | "TRIGGER" | "EXISTS")) => Next::Nothing,
            _ => return None,
        };
        Some(next)
    }

    fn alter(&self, last: usize) -> Option<Next> {
        if !self.tokens.is(1, "TABLE") {
            return None;
        }
        let word = self.tokens.word(last).map(str::to_ascii_uppercase);
        // `ALTER TABLE [schema.]name |`
        let table_end = if self.tokens.kind(3) == Some(crate::TokenKind::Dot) {
            4
        } else {
            2
        };
        let next = match word.as_deref() {
            _ if last == table_end => Next::Only(ALTER_TABLE_ACTIONS),
            Some("ADD") => Next::Only(&["COLUMN"]),
            Some("RENAME") => Next::Only(&["TO", "COLUMN"]),
            Some("DROP") => Next::Only(&["COLUMN"]),
            _ => return None,
        };
        Some(next)
    }

    fn create(&self, last: usize, typed: &str) -> Option<Next> {
        if last == 0 {
            return Some(Next::Only(match self.dialect {
                Dialect::Sqlite => SQLITE_CREATE,
                Dialect::Postgres => POSTGRES_CREATE,
            }));
        }
        let word = self.tokens.word(last).map(str::to_ascii_uppercase);
        if matches!(word.as_deref(), Some("TEMP" | "TEMPORARY")) && last == 1 {
            return Some(Next::Only(&["TABLE", "VIEW", "TRIGGER"]));
        }
        if word.as_deref() == Some("IF") {
            return Some(Next::Only(&["NOT EXISTS"]));
        }
        let kind_at = (1..=last.min(4)).find(|&index| {
            self.tokens.is_any(
                index,
                &[
                    "TABLE", "VIEW", "INDEX", "TRIGGER", "SEQUENCE", "SCHEMA", "FUNCTION", "TYPE",
                ],
            )
        })?;
        let kind = self.tokens.word(kind_at)?.to_ascii_uppercase();
        // Right after the kind (or `IF NOT EXISTS`): naming the new object.
        if last == kind_at
            || (word.as_deref() == Some("EXISTS") && self.tokens.preceded_by(last, "NOT"))
        {
            return Some(Next::Nothing);
        }
        match kind.as_str() {
            "TABLE" => self.create_table(last, kind_at, typed),
            "INDEX" => self.create_index(last, kind_at),
            "TRIGGER" => self.create_trigger(last, kind_at),
            "VIEW" if self.name_ends_at(kind_at, last) => Some(Next::Only(&["AS"])),
            _ => None,
        }
    }

    /// Whether `last` ends the (possibly `schema.`) name right after `kind_at`
    /// or after `IF NOT EXISTS`.
    fn name_ends_at(&self, kind_at: usize, last: usize) -> bool {
        let mut start = kind_at + 1;
        if self.tokens.is(start, "IF") {
            start += 3;
        }
        let end = if self.tokens.kind(start + 1) == Some(crate::TokenKind::Dot) {
            start + 2
        } else {
            start
        };
        last == end
    }

    /// Whether tokens `start..=last` are one `[schema.]name`.
    fn names_one_table(&self, start: usize, last: usize) -> bool {
        last == start
            || (last == start + 2 && self.tokens.kind(start + 1) == Some(crate::TokenKind::Dot))
    }

    fn create_table(&self, last: usize, kind_at: usize, _typed: &str) -> Option<Next> {
        if self.tokens.preceded_by(kind_at, "VIRTUAL")
            || self.tokens.is(kind_at.saturating_sub(1), "VIRTUAL")
        {
            return self
                .tokens
                .is(last, "USING")
                .then_some(Next::Literal(&["fts5", "fts4", "rtree", "geopoly"]));
        }
        let word = self.tokens.word(last).map(str::to_ascii_uppercase);
        match (self.tokens.depth(last), word.as_deref()) {
            (_, Some("KEY")) if self.tokens.preceded_by(last, "PRIMARY") => {
                return Some(Next::Only(&["AUTOINCREMENT", "ASC", "DESC", "NOT NULL"]));
            }
            (_, Some("REFERENCES")) => {
                return Some(Next::Tables {
                    views: false,
                    namespace: None,
                });
            }
            (_, Some("DELETE" | "UPDATE")) if self.tokens.preceded_by(last, "ON") => {
                return Some(Next::Only(REFERENTIAL_ACTIONS));
            }
            (_, Some("ON")) if self.mentions("REFERENCES") => {
                return Some(Next::Only(&["DELETE", "UPDATE"]));
            }
            _ => {}
        }
        let open = self.tokens.open_at_end();
        match open {
            // The column list: naming a column, then its type, then constraints.
            Some(open) if self.tokens.depth(open) == 0 => {
                if last == open || self.tokens.kind(last) == Some(crate::TokenKind::Comma) {
                    return Some(Next::Nothing);
                }
                let starts_item =
                    last == open + 1 || self.tokens.kind(last - 1) == Some(crate::TokenKind::Comma);
                if starts_item && self.tokens.kind(last) == Some(crate::TokenKind::Word) {
                    return Some(Next::Types);
                }
                Some(Next::Only(COLUMN_CONSTRAINTS))
            }
            Some(_) => None,
            // After the column list closes.
            None if self.tokens.kind(last) == Some(crate::TokenKind::CloseParen)
                && self.dialect == Dialect::Sqlite =>
            {
                Some(Next::Only(&["WITHOUT ROWID", "STRICT"]))
            }
            None => None,
        }
    }

    fn create_index(&self, last: usize, kind_at: usize) -> Option<Next> {
        let on = (kind_at..=last).find(|&index| self.tokens.is(index, "ON"));
        let Some(on) = on else {
            // After the index's name.
            return Some(Next::Only(&["ON"]));
        };
        if last == on {
            // An index in another schema can only be on a table there.
            let namespace = (self.tokens.kind(kind_at + 2) == Some(crate::TokenKind::Dot))
                .then(|| self.tokens.word(kind_at + 1).map(str::to_string))
                .flatten();
            return Some(Next::Tables {
                views: false,
                namespace,
            });
        }
        match self.tokens.open_at_end() {
            Some(open)
                if last == open || self.tokens.kind(last) == Some(crate::TokenKind::Comma) =>
            {
                Some(Next::TargetColumns {
                    listed: self.tokens.names_in(open + 1..last + 1),
                })
            }
            Some(_) if self.tokens.kind(last) == Some(crate::TokenKind::Word) => {
                Some(Next::Only(&["COLLATE", "ASC", "DESC"]))
            }
            None if self.tokens.kind(last) == Some(crate::TokenKind::CloseParen) => {
                Some(Next::Only(&["WHERE"]))
            }
            _ => None,
        }
    }

    fn create_trigger(&self, last: usize, kind_at: usize) -> Option<Next> {
        if self.mentions("BEGIN") {
            return None; // The body: its own statements decide.
        }
        let word = self.tokens.word(last).map(str::to_ascii_uppercase);
        if self.name_ends_at(kind_at, last) {
            return Some(Next::Only(&["BEFORE", "AFTER", "INSTEAD OF"]));
        }
        let on = (kind_at..=last).find(|&index| self.tokens.is(index, "ON"));
        let next = match (word.as_deref(), on) {
            (Some("BEFORE" | "AFTER"), None) => Next::Only(TRIGGER_EVENTS),
            (Some("OF"), None) if self.tokens.preceded_by(last, "INSTEAD") => {
                Next::Only(TRIGGER_EVENTS)
            }
            (Some("OF"), None) => Next::TargetColumns { listed: Vec::new() },
            (Some("INSERT" | "UPDATE" | "DELETE"), None) => Next::Only(&["ON"]),
            (_, None)
                if self.tokens.kind(last) == Some(crate::TokenKind::Word)
                    && self.mentions("OF") =>
            {
                Next::Only(&["ON"])
            }
            (Some("ON"), Some(_)) => Next::Tables {
                views: true,
                namespace: None,
            },
            (Some("ROW"), Some(_)) => Next::Only(&["BEGIN", "WHEN"]),
            (_, Some(on)) if self.names_one_table(on + 1, last) => {
                Next::Only(&["BEGIN", "FOR EACH ROW", "WHEN"])
            }
            (_, Some(_)) if self.mentions("WHEN") && self.ends_operand(last) => {
                Next::Only(&["BEGIN", "AND", "OR"])
            }
            _ => return None,
        };
        Some(next)
    }
}
