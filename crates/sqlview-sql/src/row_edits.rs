//! The SQL that commits edits made in a table's grid.
//!
//! Each change becomes one statement that must affect exactly one row. An
//! `UPDATE` or `DELETE` finds its row by primary key (or SQLite's `rowid`)
//! and, for an update, by the original values of the cells it changes too,
//! so a row someone else changed since it was read isn't overwritten: the
//! statement affects no rows, and the whole commit rolls back.
//!
//! Values are written as quoted literals. Both SQLite and Postgres turn
//! `'42'` into the column's own type, so typed text works for numbers, dates,
//! booleans and JSON alike.

use crate::Dialect;

/// A cell's value, as the grid holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Text(String),
}

impl Value {
    fn literal(&self) -> String {
        match self {
            Value::Null => "NULL".to_string(),
            Value::Text(text) => format!("'{}'", text.replace('\'', "''")),
        }
    }
}

/// One cell changed: from what it was to what it's to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellChange {
    pub column: String,
    pub original: Value,
    pub new: Value,
}

/// A change to one row.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// The statement that makes `change` to `table`.
pub fn statement(table: &Table, change: &Change, dialect: Dialect) -> String {
    let target = dialect.qualified_name(table.namespace, table.name);
    let column = |name: &str| dialect.quote_identifier(name);
    match change {
        Change::Update { key, cells } => {
            let assignments: Vec<String> = cells
                .iter()
                .map(|cell| format!("{} = {}", column(&cell.column), cell.new.literal()))
                .collect();
            let originals = cells
                .iter()
                .map(|cell| (cell.column.as_str(), &cell.original));
            let conditions = where_clause(key, originals, dialect);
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
            let literals: Vec<String> = values.iter().map(|(_, value)| value.literal()).collect();
            format!(
                "INSERT INTO {target} ({}) VALUES ({})",
                columns.join(", "),
                literals.join(", ")
            )
        }
        Change::Delete { key } => {
            let conditions = where_clause(key, std::iter::empty(), dialect);
            format!("DELETE FROM {target} WHERE {conditions}")
        }
    }
}

/// `key = value AND …`, then each original value, matched so that NULL
/// matches NULL.
fn where_clause<'a>(
    key: &[(String, Value)],
    originals: impl Iterator<Item = (&'a str, &'a Value)>,
    dialect: Dialect,
) -> String {
    let same_as = match dialect {
        Dialect::Postgres => "IS NOT DISTINCT FROM",
        Dialect::Sqlite => "IS",
    };
    let key_conditions = key
        .iter()
        .map(|(name, value)| format!("{} = {}", dialect.quote_identifier(name), value.literal()));
    let original_conditions = originals
        .filter(|(name, _)| !key.iter().any(|(key_name, _)| key_name == name))
        .map(|(name, value)| {
            format!(
                "{} {same_as} {}",
                dialect.quote_identifier(name),
                value.literal()
            )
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

/// Wraps a commit in a transaction of its own or, when the user's session
/// already has one open, in a savepoint inside it, so their transaction stays
/// theirs to commit. On Postgres a transaction of our own also sets a lock
/// timeout, so a commit can't hang on someone else's lock.
pub fn wrapping(in_transaction: bool, dialect: Dialect) -> Wrapping {
    if in_transaction {
        return Wrapping {
            begin: vec![format!("SAVEPOINT {SAVEPOINT}")],
            finish: vec![format!("RELEASE SAVEPOINT {SAVEPOINT}")],
            undo: vec![
                format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"),
                format!("RELEASE SAVEPOINT {SAVEPOINT}"),
            ],
        };
    }
    let mut begin = vec!["BEGIN".to_string()];
    if dialect == Dialect::Postgres {
        begin.push("SET LOCAL lock_timeout = '5s'".to_string());
    }
    Wrapping {
        begin,
        finish: vec!["COMMIT".to_string()],
        undo: vec!["ROLLBACK".to_string()],
    }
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

    #[test]
    fn an_update_matches_the_key_and_the_original_values() {
        let change = Change::Update {
            key: vec![("id".into(), text("7"))],
            cells: vec![
                CellChange {
                    column: "status".into(),
                    original: text("paid"),
                    new: text("it's shipped"),
                },
                CellChange {
                    column: "note".into(),
                    original: Value::Null,
                    new: Value::Null,
                },
            ],
        };
        assert_eq!(
            statement(&ORDERS, &change, Dialect::Postgres),
            r#"UPDATE "orders" SET "status" = 'it''s shipped', "note" = NULL WHERE "id" = '7' AND "status" IS NOT DISTINCT FROM 'paid' AND "note" IS NOT DISTINCT FROM NULL"#
        );
    }

    #[test]
    fn sqlite_matches_null_with_is() {
        let change = Change::Update {
            key: vec![("rowid".into(), text("3"))],
            cells: vec![CellChange {
                column: "note".into(),
                original: Value::Null,
                new: text("x"),
            }],
        };
        let table = Table {
            namespace: "main",
            name: "notes",
        };
        assert!(
            statement(&table, &change, Dialect::Sqlite)
                .ends_with(r#"WHERE "rowid" = '3' AND "note" IS NULL"#)
        );
    }

    #[test]
    fn a_changed_key_is_matched_once() {
        let change = Change::Update {
            key: vec![("id".into(), text("7"))],
            cells: vec![CellChange {
                column: "id".into(),
                original: text("7"),
                new: text("8"),
            }],
        };
        assert!(statement(&ORDERS, &change, Dialect::Postgres).ends_with(r#"WHERE "id" = '7'"#));
    }

    #[test]
    fn inserts_and_deletes() {
        let insert = Change::Insert {
            values: vec![("status".into(), text("new")), ("note".into(), Value::Null)],
        };
        assert_eq!(
            statement(&ORDERS, &insert, Dialect::Postgres),
            r#"INSERT INTO "orders" ("status", "note") VALUES ('new', NULL)"#
        );
        let empty = Change::Insert { values: Vec::new() };
        assert_eq!(
            statement(&ORDERS, &empty, Dialect::Postgres),
            r#"INSERT INTO "orders" DEFAULT VALUES"#
        );
        let delete = Change::Delete {
            key: vec![("id".into(), text("7")), ("line".into(), text("2"))],
        };
        assert_eq!(
            statement(&ORDERS, &delete, Dialect::Postgres),
            r#"DELETE FROM "orders" WHERE "id" = '7' AND "line" = '2'"#
        );
    }

    #[test]
    fn wraps_in_a_savepoint_inside_the_users_transaction() {
        let own = wrapping(false, Dialect::Postgres);
        assert_eq!(own.begin, ["BEGIN", "SET LOCAL lock_timeout = '5s'"]);
        assert_eq!(own.undo, ["ROLLBACK"]);
        let inside = wrapping(true, Dialect::Sqlite);
        assert_eq!(inside.begin, ["SAVEPOINT sqlview_edits"]);
        assert_eq!(
            inside.undo,
            [
                "ROLLBACK TO SAVEPOINT sqlview_edits",
                "RELEASE SAVEPOINT sqlview_edits"
            ]
        );
    }
}
