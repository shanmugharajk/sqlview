//! The SQL that commits edits made in a table's grid.
//!
//! Each change becomes one statement that must affect exactly one row. An
//! `UPDATE` or `DELETE` finds its row by primary key (or SQLite's `rowid`)
//! and, for an update, by the original values of the cells it changes too,
//! so a row someone else changed since it was read isn't overwritten: the
//! statement affects no rows, and the whole commit rolls back.
//!
//! Values keep their type: a number is written as a number, bytes as bytes,
//! text as text. In a SQLite column with no declared type, `1` and `'1'` are
//! different values, so writing everything as text could find (or change)
//! the wrong row. Text typed into a typed column is still turned into the
//! column's type by the database.

use crate::Dialect;

/// A cell's value, typed as the database gave it (or as typed by the user).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    /// An integer, as its digits.
    Integer(i64),
    /// A real or decimal number, as written: `12.50`, `1e-7`.
    Number(String),
    Boolean(bool),
    Bytes(Vec<u8>),
    Text(String),
}

impl Value {
    /// The value as SQL reads it: a number bare, text quoted, bytes as hex.
    pub fn literal(&self, dialect: Dialect) -> String {
        match self {
            Value::Null => "NULL".to_string(),
            Value::Integer(value) => value.to_string(),
            Value::Number(text) if is_plain_number(text) => text.clone(),
            Value::Number(text) | Value::Text(text) => string_literal(text, dialect),
            Value::Boolean(value) => match dialect {
                Dialect::Postgres => value.to_string(),
                Dialect::Sqlite => u8::from(*value).to_string(),
            },
            Value::Bytes(bytes) => {
                let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                match dialect {
                    Dialect::Sqlite => format!("x'{hex}'"),
                    // No backslashes, so it reads the same whatever the server's
                    // `standard_conforming_strings`.
                    Dialect::Postgres => format!("decode('{hex}', 'hex')"),
                }
            }
        }
    }
}

/// A quoted string. Postgres with `standard_conforming_strings` off reads a
/// backslash in `'…'` as an escape, so text with one is written as `E'…'`,
/// which means the same in either setting.
fn string_literal(text: &str, dialect: Dialect) -> String {
    let quoted = text.replace('\'', "''");
    if dialect == Dialect::Postgres && text.contains('\\') {
        format!("E'{}'", quoted.replace('\\', "\\\\"))
    } else {
        format!("'{quoted}'")
    }
}

/// Whether `text` can be written as a bare number: digits, an optional sign,
/// point and exponent. Anything else (`NaN`, `Infinity`) is quoted.
fn is_plain_number(text: &str) -> bool {
    !text.is_empty()
        && text.parse::<f64>().is_ok_and(f64::is_finite)
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
}

/// One cell changed: from what it was to what it's to be.
#[derive(Debug, Clone, PartialEq)]
pub struct CellChange {
    pub column: String,
    pub original: Value,
    pub new: Value,
    /// Compare the original as text: for Postgres types with no equality
    /// operator (`json`, `xml`, the geometric types).
    pub compare_as_text: bool,
}

/// A change to one row.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Cells changed in the row with this key (column and value per key column).
    Update {
        key: Vec<(String, Value)>,
        cells: Vec<CellChange>,
    },
    /// A new row with these values; columns left out take their defaults.
    Insert { values: Vec<(String, Value)> },
    /// The row with this key is to go.
    Delete { key: Vec<(String, Value)> },
}

/// The table the changes are to.
pub struct Table<'a> {
    pub namespace: &'a str,
    pub name: &'a str,
}

/// The statement that makes `change` to `table`. The table is always named
/// with its schema, so a temporary table or the search path can't send the
/// change elsewhere.
pub fn statement(table: &Table, change: &Change, dialect: Dialect) -> String {
    let target = format!(
        "{}.{}",
        dialect.quote_identifier(table.namespace),
        dialect.quote_identifier(table.name)
    );
    let column = |name: &str| dialect.quote_identifier(name);
    match change {
        Change::Update { key, cells } => {
            let assignments: Vec<String> = cells
                .iter()
                .map(|cell| format!("{} = {}", column(&cell.column), cell.new.literal(dialect)))
                .collect();
            let conditions = where_clause(key, cells, dialect);
            format!(
                "UPDATE {target} SET {} WHERE {conditions}",
                assignments.join(", ")
            )
        }
        Change::Insert { values } if values.is_empty() => {
            format!("INSERT INTO {target} DEFAULT VALUES")
        }
        Change::Insert { values } => {
            let columns: Vec<String> = values.iter().map(|(name, _)| column(name)).collect();
            let literals: Vec<String> = values
                .iter()
                .map(|(_, value)| value.literal(dialect))
                .collect();
            format!(
                "INSERT INTO {target} ({}) VALUES ({})",
                columns.join(", "),
                literals.join(", ")
            )
        }
        Change::Delete { key } => {
            let conditions = where_clause(key, &[], dialect);
            format!("DELETE FROM {target} WHERE {conditions}")
        }
    }
}

/// The key's columns, then each changed cell's original value, matched so
/// that NULL matches NULL.
fn where_clause(key: &[(String, Value)], cells: &[CellChange], dialect: Dialect) -> String {
    let same_as = match dialect {
        Dialect::Postgres => "IS NOT DISTINCT FROM",
        Dialect::Sqlite => "IS",
    };
    // `=` lets the database use the key's index; only a NULL needs `IS`.
    let key_conditions = key.iter().map(|(name, value)| {
        let name = dialect.quote_identifier(name);
        match value {
            Value::Null => format!("{name} IS NULL"),
            value => format!("{name} = {}", value.literal(dialect)),
        }
    });
    let original_conditions = cells
        .iter()
        .filter(|cell| !key.iter().any(|(name, _)| *name == cell.column))
        .map(|cell| {
            let name = dialect.quote_identifier(&cell.column);
            if cell.compare_as_text && dialect == Dialect::Postgres {
                let text = match &cell.original {
                    Value::Null => "NULL".to_string(),
                    Value::Text(text) | Value::Number(text) => string_literal(text, dialect),
                    other => other.literal(dialect),
                };
                format!("{name}::text {same_as} {text}")
            } else {
                format!("{name} {same_as} {}", cell.original.literal(dialect))
            }
        });
    key_conditions
        .chain(original_conditions)
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// How a commit is wrapped: what runs before the changes, after them all
/// succeed, and instead when one fails.
#[derive(Debug, PartialEq, Eq)]
pub struct Wrapping {
    pub begin: Vec<String>,
    pub finish: Vec<String>,
    pub undo: Vec<String>,
}

/// The savepoint used inside a transaction the user has open.
const SAVEPOINT: &str = "sqlview_edits";
/// How long a Postgres commit waits for someone else's lock.
const LOCK_TIMEOUT: &str = "SET LOCAL lock_timeout = '5s'";

/// Wraps a commit in a transaction of its own or, when the user's session
/// already has one open, in a savepoint inside it, so their transaction stays
/// theirs to commit. On Postgres a lock timeout is set either way, so a
/// commit can't hang on someone else's lock; inside the user's transaction
/// the commit puts their own timeout back afterwards ([`restore_lock_timeout`]).
pub fn wrapping(in_transaction: bool, dialect: Dialect) -> Wrapping {
    let postgres = dialect == Dialect::Postgres;
    if in_transaction {
        let mut begin = vec![format!("SAVEPOINT {SAVEPOINT}")];
        if postgres {
            begin.push(LOCK_TIMEOUT.to_string());
        }
        return Wrapping {
            begin,
            finish: vec![format!("RELEASE SAVEPOINT {SAVEPOINT}")],
            // Rolling back to the savepoint also undoes the lock timeout.
            undo: vec![
                format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"),
                format!("RELEASE SAVEPOINT {SAVEPOINT}"),
            ],
        };
    }
    let mut begin = vec!["BEGIN".to_string()];
    if postgres {
        begin.push(LOCK_TIMEOUT.to_string());
    }
    Wrapping {
        begin,
        finish: vec!["COMMIT".to_string()],
        undo: vec!["ROLLBACK".to_string()],
    }
}

/// Puts the user's own lock timeout back, after a commit inside their
/// transaction: `previous` is what `SHOW lock_timeout` said before.
pub fn restore_lock_timeout(previous: &str) -> String {
    format!(
        "SET LOCAL lock_timeout = {}",
        string_literal(previous, Dialect::Postgres)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Value {
        Value::Text(value.to_string())
    }

    const ORDERS: Table = Table {
        namespace: "public",
        name: "orders",
    };

    fn change_to(column: &str, original: Value, new: Value) -> CellChange {
        CellChange {
            column: column.into(),
            original,
            new,
            compare_as_text: false,
        }
    }

    #[test]
    fn an_update_matches_the_key_and_the_original_values() {
        let change = Change::Update {
            key: vec![("id".into(), Value::Integer(7))],
            cells: vec![
                change_to("status", text("paid"), text("it's shipped")),
                change_to("note", Value::Null, Value::Null),
            ],
        };
        assert_eq!(
            statement(&ORDERS, &change, Dialect::Postgres),
            r#"UPDATE "public"."orders" SET "status" = 'it''s shipped', "note" = NULL WHERE "id" = 7 AND "status" IS NOT DISTINCT FROM 'paid' AND "note" IS NOT DISTINCT FROM NULL"#
        );
    }

    #[test]
    fn values_keep_their_type() {
        let table = Table {
            namespace: "main",
            name: "t",
        };
        let change = Change::Delete {
            key: vec![("k".into(), Value::Integer(1))],
        };
        assert!(
            statement(&table, &change, Dialect::Sqlite).ends_with(r#"WHERE "k" = 1"#),
            "the integer 1, not the text '1'"
        );
        let insert = Change::Insert {
            values: vec![
                ("price".into(), Value::Number("12.50".into())),
                ("ok".into(), Value::Boolean(true)),
                ("data".into(), Value::Bytes(vec![0xde, 0xad])),
            ],
        };
        assert!(
            statement(&table, &insert, Dialect::Sqlite).ends_with("VALUES (12.50, 1, x'dead')")
        );
        assert!(
            statement(&ORDERS, &insert, Dialect::Postgres)
                .ends_with("VALUES (12.50, true, decode('dead', 'hex'))")
        );
    }

    #[test]
    fn backslashes_mean_the_same_whatever_the_server_setting() {
        let insert = Change::Insert {
            values: vec![("path".into(), text(r"C:\temp\"))],
        };
        assert!(
            statement(&ORDERS, &insert, Dialect::Postgres).ends_with(r"VALUES (E'C:\\temp\\')")
        );
        assert!(statement(&ORDERS, &insert, Dialect::Sqlite).ends_with(r"VALUES ('C:\temp\')"));
    }

    #[test]
    fn a_null_key_and_a_json_original() {
        let change = Change::Update {
            key: vec![("k".into(), Value::Null)],
            cells: vec![CellChange {
                column: "doc".into(),
                original: text(r#"{"a": 1}"#),
                new: text(r#"{"a": 2}"#),
                compare_as_text: true,
            }],
        };
        assert!(
            statement(&ORDERS, &change, Dialect::Postgres)
                .ends_with(r#"WHERE "k" IS NULL AND "doc"::text IS NOT DISTINCT FROM '{"a": 1}'"#)
        );
    }

    #[test]
    fn a_changed_key_is_matched_once() {
        let change = Change::Update {
            key: vec![("id".into(), Value::Integer(7))],
            cells: vec![change_to("id", Value::Integer(7), Value::Integer(8))],
        };
        assert!(statement(&ORDERS, &change, Dialect::Postgres).ends_with(r#"WHERE "id" = 7"#));
    }

    #[test]
    fn inserts_and_deletes() {
        let empty = Change::Insert { values: Vec::new() };
        assert_eq!(
            statement(&ORDERS, &empty, Dialect::Postgres),
            r#"INSERT INTO "public"."orders" DEFAULT VALUES"#
        );
        let delete = Change::Delete {
            key: vec![
                ("id".into(), Value::Integer(7)),
                ("line".into(), Value::Integer(2)),
            ],
        };
        assert_eq!(
            statement(&ORDERS, &delete, Dialect::Postgres),
            r#"DELETE FROM "public"."orders" WHERE "id" = 7 AND "line" = 2"#
        );
    }

    #[test]
    fn sets_a_lock_timeout_inside_the_users_transaction_too() {
        let own = wrapping(false, Dialect::Postgres);
        assert_eq!(own.begin, ["BEGIN", "SET LOCAL lock_timeout = '5s'"]);
        assert_eq!(own.undo, ["ROLLBACK"]);
        let inside = wrapping(true, Dialect::Postgres);
        assert_eq!(
            inside.begin,
            ["SAVEPOINT sqlview_edits", "SET LOCAL lock_timeout = '5s'"]
        );
        assert_eq!(
            inside.undo,
            [
                "ROLLBACK TO SAVEPOINT sqlview_edits",
                "RELEASE SAVEPOINT sqlview_edits"
            ]
        );
        assert_eq!(
            wrapping(true, Dialect::Sqlite).begin,
            ["SAVEPOINT sqlview_edits"]
        );
        assert_eq!(restore_lock_timeout("0"), "SET LOCAL lock_timeout = '0'");
    }
}
