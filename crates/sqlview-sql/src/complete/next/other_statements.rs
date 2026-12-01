//! What comes next in the statements that are neither queries nor
//! definitions: `PRAGMA`, `EXPLAIN`, transactions, attaching databases,
//! SQLite's `INSERT OR …`, and Postgres's `MERGE`, `COPY`, settings, grants
//! and comments.

use super::{Before, Next};
use crate::{Dialect, TokenKind};

const CONFLICT_ACTIONS: &[&str] = &["REPLACE", "IGNORE", "ABORT", "FAIL", "ROLLBACK"];
const EXPLAINABLE: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "WITH"];
const EXPLAIN_OPTIONS: &[&str] = &[
    "ANALYZE", "VERBOSE", "COSTS", "BUFFERS", "FORMAT", "SETTINGS", "WAL", "TIMING", "SUMMARY",
];
/// The parts of a `MERGE` that say what to do with a row.
const MERGE_WHEN: &[&str] = &["WHEN MATCHED THEN", "WHEN NOT MATCHED THEN"];
const AFTER_MERGE_CONDITION: &[&str] = &["AND", "OR", "WHEN MATCHED THEN", "WHEN NOT MATCHED THEN"];
const COPY_OPTIONS: &[&str] = &[
    "FORMAT",
    "HEADER",
    "DELIMITER",
    "NULL",
    "QUOTE",
    "ESCAPE",
    "ENCODING",
];
/// The settings worth offering after `SET` and `SHOW`.
const SETTINGS: &[&str] = &[
    "search_path",
    "statement_timeout",
    "lock_timeout",
    "idle_in_transaction_session_timeout",
    "work_mem",
    "maintenance_work_mem",
    "timezone",
    "datestyle",
    "client_encoding",
    "client_min_messages",
    "application_name",
    "role",
    "session_replication_role",
    "transaction_isolation",
    "enable_seqscan",
    "jit",
];
const PRIVILEGES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
    "USAGE",
    "EXECUTE",
    "ALL PRIVILEGES",
];
/// What a privilege can be on, besides a table named right away.
const GRANTED_ON: &[&str] = &[
    "SCHEMA",
    "ALL TABLES IN SCHEMA",
    "TABLE",
    "SEQUENCE",
    "FUNCTION",
    "DATABASE",
];
const COMMENTED: &[&str] = &[
    "TABLE", "COLUMN", "VIEW", "SCHEMA", "FUNCTION", "INDEX", "TYPE",
];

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
    /// The grammar of the statement's own kind, by its first word, when it
    /// isn't a plain query; for `INSERT` and `UPDATE`, SQLite's `OR …`.
    /// `typed` is the word being typed.
    pub(super) fn statement_grammar(&self, last: usize, typed: &str) -> Option<Next> {
        let first = self.tokens.word(0)?.to_ascii_uppercase();
        let postgres = self.is_postgres();
        match first.as_str() {
            "MERGE" if postgres => self.merge(last),
            "COPY" if postgres => self.copy(last),
            "SET" | "RESET" | "SHOW" if postgres => Some(self.setting(last, &first)),
            "GRANT" | "REVOKE" if postgres => self.grant(last, &first),
            "COMMENT" if postgres => Some(self.comment(last)),
            "TRUNCATE" if postgres => self.truncate(last),
            "REFRESH" if postgres => Some(self.refresh(last)),
            "ROLLBACK" if last == 0 => Some(Next::Only(&["TO SAVEPOINT"])),
            "ROLLBACK" | "COMMIT" | "END" => Some(Next::Nothing),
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
            "SAVEPOINT" | "RELEASE" => Some(Next::Nothing),
            _ => None,
        }
    }

    /// Postgres's `MERGE INTO target USING source ON … WHEN [NOT] MATCHED THEN …`.
    /// The tables and conditions are read like a query's.
    fn merge(&self, last: usize) -> Option<Next> {
        if last == 0 {
            return Some(Next::Only(&["INTO"]));
        }
        if let Some(open) = self.tokens.open_at_end() {
            return self.in_merge_parentheses(open, last);
        }
        let follows = |keyword| self.tokens.preceded_by(last, keyword);
        let next = match self.upper(last).as_deref() {
            Some("WHEN") => Next::Only(&["MATCHED", "NOT MATCHED"]),
            Some("NOT") if follows("WHEN") => Next::Only(&["MATCHED"]),
            Some("MATCHED") => Next::Only(&["THEN", "AND"]),
            Some("THEN") if self.merges_unmatched_rows() => Next::Only(&["INSERT", "DO NOTHING"]),
            Some("THEN") => Next::Only(&["UPDATE SET", "DELETE", "DO NOTHING"]),
            Some("UPDATE") if follows("THEN") => Next::Only(&["SET"]),
            Some("INSERT") if follows("THEN") => Next::Only(&["VALUES", "DEFAULT VALUES"]),
            Some("DO") => Next::Only(&["NOTHING"]),
            Some("DELETE" | "NOTHING") => Next::Only(MERGE_WHEN),
            _ => return self.after_merge_part(last),
        };
        Some(next)
    }

    /// In a `MERGE`'s parentheses opened at `open`: the columns `INSERT (`
    /// lists are the target's; anything else, the context completes.
    fn in_merge_parentheses(&self, open: usize, last: usize) -> Option<Next> {
        if !self.tokens.preceded_by(open, "INSERT") {
            return None;
        }
        let starts_entry = last == open || self.tokens.kind(last) == Some(TokenKind::Comma);
        Some(if starts_entry {
            Next::TargetColumns {
                listed: self.tokens.names_in(open + 1..last + 1),
            }
        } else {
            Next::Nothing
        })
    }

    /// Whether the `WHEN` the end is in is a `WHEN NOT MATCHED`.
    fn merges_unmatched_rows(&self) -> bool {
        (0..self.tokens.len())
            .rev()
            .find(|&index| self.tokens.is(index, "WHEN"))
            .is_some_and(|when| self.tokens.is(when + 1, "NOT"))
    }

    /// After a finished part of a `MERGE`: a condition, an assignment, the
    /// inserted columns or values.
    fn after_merge_part(&self, last: usize) -> Option<Next> {
        if let Some(open) = self.tokens.matching(last) {
            if self.tokens.preceded_by(open, "INSERT") {
                return Some(Next::Only(&["VALUES"]));
            }
            if self.tokens.preceded_by(open, "VALUES") {
                return Some(Next::Only(MERGE_WHEN));
            }
        }
        if !self.ends_operand(last) {
            return None;
        }
        let part = self
            .tokens
            .same_level_before(self.tokens.len())
            .find(|&index| {
                self.tokens
                    .is_any(index, &["ON", "WHEN", "SET", "USING", "INTO"])
            })?;
        match self.upper(part)?.as_str() {
            "ON" => Some(Next::Only(AFTER_MERGE_CONDITION)),
            "WHEN" => Some(Next::Only(&["THEN", "AND", "OR"])),
            "SET" => Some(Next::Only(MERGE_WHEN)),
            _ => None,
        }
    }

    /// `COPY table [(columns)] FROM|TO … [WITH (options)]`.
    fn copy(&self, last: usize) -> Option<Next> {
        let table_end = if self.tokens.kind(2) == Some(TokenKind::Dot) {
            3
        } else {
            1
        };
        if last < table_end || self.tokens.kind(1) == Some(TokenKind::OpenParen) {
            return None; // The table, or a query to copy: the context completes it.
        }
        let starts_entry =
            |open: usize| last == open || self.tokens.kind(last) == Some(TokenKind::Comma);
        let columns_close = self.tokens.matching(table_end + 1);
        let next = match (self.tokens.open_at_end(), self.upper(last).as_deref()) {
            (Some(open), _) if open == table_end + 1 && starts_entry(open) => Next::TargetColumns {
                listed: self.tokens.names_in(open + 1..last + 1),
            },
            (Some(_), Some("FORMAT")) => Next::Literal(&["csv", "text", "binary"]),
            (Some(open), _) if self.tokens.preceded_by(open, "WITH") && starts_entry(open) => {
                Next::Only(COPY_OPTIONS)
            }
            (None, _) if last == table_end || Some(last) == columns_close => {
                Next::Only(&["FROM", "TO"])
            }
            (None, Some("FROM")) => Next::Only(&["STDIN"]),
            (None, Some("TO")) => Next::Only(&["STDOUT"]),
            (None, Some("STDIN" | "STDOUT")) => Next::Only(&["WITH"]),
            (None, _) if self.tokens.kind(last) == Some(TokenKind::String) => Next::Only(&["WITH"]),
            _ => Next::Nothing,
        };
        Some(next)
    }

    /// `SET [LOCAL] name TO value`, `SHOW name`, `RESET name`.
    fn setting(&self, last: usize, statement: &str) -> Next {
        let name_at = if self.tokens.is_any(1, &["LOCAL", "SESSION"]) {
            2
        } else {
            1
        };
        if last < name_at {
            return Next::Literal(SETTINGS);
        }
        if statement != "SET" {
            return Next::Nothing;
        }
        if last == name_at {
            return Next::Only(&["TO"]);
        }
        if self.tokens.is(name_at, "search_path") {
            let names_schema =
                self.tokens.is(last, "TO") || matches!(self.tokens.text_of(last), "=" | ",");
            return if names_schema {
                Next::Schemas
            } else {
                Next::Nothing
            };
        }
        if last == name_at + 1 {
            Next::Only(&["DEFAULT"])
        } else {
            Next::Nothing
        }
    }

    /// `GRANT privileges ON object TO role`, `REVOKE privileges ON object FROM role`.
    fn grant(&self, last: usize, statement: &str) -> Option<Next> {
        let on = (1..=last).find(|&index| self.tokens.is(index, "ON"));
        let Some(on) = on else {
            let lists_privilege = last == 0 || self.tokens.kind(last) == Some(TokenKind::Comma);
            return Some(if lists_privilege {
                Next::Only(PRIVILEGES)
            } else if self.tokens.is(last, "ALL") {
                Next::Only(&["PRIVILEGES", "ON"])
            } else {
                Next::Only(&["ON"])
            });
        };
        let next = match self.upper(last).as_deref() {
            // A table right away (the context names them), or another kind of object.
            Some("ON") => Next::Also(GRANTED_ON),
            Some("TABLE") => return None,
            Some("SCHEMA") => Next::Schemas,
            Some("ALL") => Next::Only(&["TABLES IN SCHEMA", "SEQUENCES IN SCHEMA"]),
            // A role, which only the server knows.
            Some("TO" | "FROM") => Next::Nothing,
            _ if last > on && self.tokens.is_name(last) && !self.names_grantee(on) => {
                if statement == "GRANT" {
                    Next::Only(&["TO"])
                } else {
                    Next::Only(&["FROM"])
                }
            }
            _ => Next::Nothing,
        };
        Some(next)
    }

    /// Whether a `GRANT … ON … TO` or `REVOKE … ON … FROM` has reached its role.
    fn names_grantee(&self, on: usize) -> bool {
        (on..self.tokens.len()).any(|index| self.tokens.is_any(index, &["TO", "FROM"]))
    }

    /// `COMMENT ON kind name IS 'text'`.
    fn comment(&self, last: usize) -> Next {
        match (last, self.upper(last).as_deref()) {
            (0, _) => Next::Only(&["ON"]),
            (1, _) => Next::Only(COMMENTED),
            (2, Some("TABLE")) => Self::a_table(),
            (2, Some("VIEW")) => Next::Views,
            (2, Some("SCHEMA")) => Next::Schemas,
            // `COMMENT ON COLUMN table.column`
            (2, Some("COLUMN")) => Next::Tables {
                views: true,
                namespace: None,
            },
            (_, Some("IS")) => Next::Nothing,
            _ if last > 2 && self.tokens.is_name(last) && !self.mentions("IS") => {
                Next::Only(&["IS"])
            }
            _ => Next::Nothing,
        }
    }

    /// `TRUNCATE [TABLE] name, … [RESTART IDENTITY] [CASCADE]`.
    fn truncate(&self, last: usize) -> Option<Next> {
        let names_table =
            last > 0 && self.tokens.is_name(last) && !self.tokens.is_any(last, &["TABLE", "ONLY"]);
        if self.tokens.is(last, "RESTART") {
            Some(Next::Only(&["IDENTITY"]))
        } else if self
            .tokens
            .is_any(last, &["IDENTITY", "CASCADE", "RESTRICT"])
        {
            Some(Next::Only(&["CASCADE"]))
        } else if names_table {
            Some(Next::Only(&["RESTART IDENTITY", "CASCADE"]))
        } else {
            None
        }
    }

    /// `REFRESH MATERIALIZED VIEW [CONCURRENTLY] name`.
    fn refresh(&self, last: usize) -> Next {
        match self.upper(last).as_deref() {
            Some("REFRESH") => Next::Only(&["MATERIALIZED VIEW"]),
            Some("MATERIALIZED") => Next::Only(&["VIEW"]),
            Some("VIEW" | "CONCURRENTLY") => Next::Views,
            _ => Next::Nothing,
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
        if let Some(next) = self.explain_options(last) {
            return Some(next);
        }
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

    /// Postgres's `EXPLAIN (ANALYZE, FORMAT JSON) …`: its options, then the statement.
    fn explain_options(&self, last: usize) -> Option<Next> {
        if !self.is_postgres() || self.tokens.kind(1) != Some(TokenKind::OpenParen) {
            return None;
        }
        match self.tokens.matching(1) {
            Some(close) if close == last => Some(Next::Only(EXPLAINABLE)),
            Some(_) => None,
            None if last == 1 || self.tokens.kind(last) == Some(TokenKind::Comma) => {
                Some(Next::Only(EXPLAIN_OPTIONS))
            }
            None if self.tokens.is(last, "FORMAT") => {
                Some(Next::Only(&["TEXT", "JSON", "YAML", "XML"]))
            }
            None => Some(Next::Nothing),
        }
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
