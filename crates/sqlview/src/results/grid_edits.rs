//! Edits staged in a table's grid, before they're committed: changed cells,
//! deleted rows and new rows. The grid shows them; a commit turns them into
//! SQL ([`sqlview_sql::row_edits`]).

use std::collections::{BTreeMap, BTreeSet};

use sqlview_driver::Cell;
use sqlview_sql::row_edits::{CellChange, Change, Value};

use crate::results::result_set::{ResultSet, copy_text};

/// The table a grid shows, and how its rows are found again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTarget {
    pub namespace: String,
    pub table: String,
    /// The result's columns that make up the row's key, by index.
    pub key: Vec<usize>,
}

/// What's staged. Rows past the result's own are new rows.
#[derive(Debug, Clone)]
pub struct GridEdits {
    pub target: EditTarget,
    /// New values of existing rows' cells, by (row, column).
    changed: BTreeMap<(usize, usize), Value>,
    deleted: BTreeSet<usize>,
    /// New rows: a value per column, or `None` for the column's default.
    inserted: Vec<Vec<Option<Value>>>,
}

/// How a cell looks with the edits applied.
#[derive(Debug, PartialEq)]
pub enum Shown {
    /// As the database has it.
    Original,
    /// Changed to this value.
    Changed(Value),
    /// In a new row: this value, or `None` for the column's default.
    New(Option<Value>),
}

/// A cell's value as an edit holds it, typed as the database gave it.
pub fn value_of(cell: Cell<'_>) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Int(value) => Value::Integer(value),
        Cell::Float(_) | Cell::Decimal(_) => Value::Number(copy_text(cell)),
        Cell::Bool(value) => Value::Boolean(value),
        Cell::Bytes(bytes) => Value::Bytes(bytes.to_vec()),
        Cell::Text(_) | Cell::Other(_) => Value::Text(copy_text(cell)),
    }
}

/// A value as the grid writes it; `None` for NULL.
pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Integer(value) => Some(value.to_string()),
        Value::Number(text) | Value::Text(text) => Some(text.clone()),
        Value::Boolean(value) => Some(value.to_string()),
        Value::Bytes(bytes) => Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect()),
    }
}

/// What the user typed over `original`, typed like it where it fits: `5`
/// over an integer stays an integer, so a SQLite column with no declared
/// type keeps holding numbers.
pub fn typed_value(text: &str, original: &Value) -> Value {
    match original {
        Value::Integer(_) => text.trim().parse().map(Value::Integer).ok(),
        Value::Number(_) if text.trim().parse::<f64>().is_ok() => {
            Some(Value::Number(text.trim().into()))
        }
        Value::Boolean(_) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "t" | "1" => Some(Value::Boolean(true)),
            "false" | "f" | "0" => Some(Value::Boolean(false)),
            _ => None,
        },
        _ => None,
    }
    .unwrap_or_else(|| Value::Text(text.to_string()))
}

/// Postgres types with no equality operator, compared as text instead.
fn has_no_equality(type_name: &str) -> bool {
    matches!(
        type_name.to_ascii_lowercase().as_str(),
        "json" | "xml" | "point" | "line" | "lseg" | "box" | "path" | "polygon" | "circle"
    )
}

impl GridEdits {
    pub fn new(target: EditTarget) -> Self {
        Self {
            target,
            changed: BTreeMap::new(),
            deleted: BTreeSet::new(),
            inserted: Vec::new(),
        }
    }

    /// How many changes are staged: cells changed, rows deleted, rows added.
    pub fn count(&self) -> usize {
        self.changed.len() + self.deleted.len() + self.inserted.len()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// Rows in the grid: the result's, then the new ones.
    pub fn rows(&self, result: &ResultSet) -> usize {
        result.row_count() + self.inserted.len()
    }

    /// Sets a cell. Setting an existing cell back to what the database has
    /// unstages it.
    pub fn set(&mut self, result: &ResultSet, row: usize, column: usize, value: Value) {
        let existing = result.row_count();
        if row >= existing {
            if let Some(new_row) = self.inserted.get_mut(row - existing)
                && let Some(cell) = new_row.get_mut(column)
            {
                *cell = Some(value);
            }
            return;
        }
        if value == value_of(result.cell(row, column)) {
            self.changed.remove(&(row, column));
        } else {
            self.changed.insert((row, column), value);
        }
    }

    /// Leaves a new row's cell to its column's default again.
    pub fn leave_to_default(&mut self, result: &ResultSet, row: usize, column: usize) {
        let new_row = row
            .checked_sub(result.row_count())
            .and_then(|index| self.inserted.get_mut(index));
        if let Some(cell) = new_row.and_then(|new_row| new_row.get_mut(column)) {
            *cell = None;
        }
    }

    /// Adds an empty new row (every column its default). Returns its row.
    pub fn add_row(&mut self, result: &ResultSet) -> usize {
        self.inserted.push(vec![None; result.columns.len()]);
        self.rows(result) - 1
    }

    /// Marks an existing row to be deleted, or drops a new one; a second
    /// delete of an existing row undoes the first.
    pub fn delete_row(&mut self, result: &ResultSet, row: usize) {
        let existing = result.row_count();
        if row >= existing {
            if row - existing < self.inserted.len() {
                self.inserted.remove(row - existing);
            }
        } else if !self.deleted.remove(&row) {
            self.deleted.insert(row);
        }
    }

    pub fn is_deleted(&self, row: usize) -> bool {
        self.deleted.contains(&row)
    }

    pub fn is_new(&self, result: &ResultSet, row: usize) -> bool {
        row >= result.row_count()
    }

    pub fn shown(&self, result: &ResultSet, row: usize, column: usize) -> Shown {
        let existing = result.row_count();
        if row >= existing {
            let value = self
                .inserted
                .get(row - existing)
                .and_then(|new_row| new_row.get(column))
                .cloned()
                .flatten();
            return Shown::New(value);
        }
        match self.changed.get(&(row, column)) {
            Some(value) => Shown::Changed(value.clone()),
            None => Shown::Original,
        }
    }

    /// The changes, in grid order: updates and deletes of existing rows,
    /// then inserts. A deleted row's cell changes are dropped.
    pub fn changes(&self, result: &ResultSet) -> Vec<Change> {
        let names: Vec<&str> = result
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        let key_of = |row: usize| -> Vec<(String, Value)> {
            self.target
                .key
                .iter()
                .map(|&column| {
                    (
                        names[column].to_string(),
                        value_of(result.cell(row, column)),
                    )
                })
                .collect()
        };
        let mut changes = Vec::new();
        let mut rows: BTreeMap<usize, Vec<CellChange>> = BTreeMap::new();
        for (&(row, column), value) in &self.changed {
            rows.entry(row).or_default().push(CellChange {
                column: names[column].to_string(),
                original: value_of(result.cell(row, column)),
                new: value.clone(),
                compare_as_text: has_no_equality(&result.columns[column].type_name),
            });
        }
        for row in 0..result.row_count() {
            if self.deleted.contains(&row) {
                changes.push(Change::Delete { key: key_of(row) });
            } else if let Some(cells) = rows.remove(&row) {
                changes.push(Change::Update {
                    key: key_of(row),
                    cells,
                });
            }
        }
        for new_row in &self.inserted {
            let values = new_row
                .iter()
                .enumerate()
                .filter_map(|(column, value)| Some((names[column].to_string(), value.clone()?)))
                .collect();
            changes.push(Change::Insert { values });
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::*;

    fn result() -> ResultSet {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: String::new(),
            kind: TypeKind::Other,
        };
        let mut result = ResultSet::new(vec![column("id"), column("note")]);
        let mut batch = RowBatch::new(2);
        batch.push_row().int(1).text("one");
        batch.push_row().int(2).null();
        result.append(batch);
        result
    }

    fn edits() -> GridEdits {
        GridEdits::new(EditTarget {
            namespace: "main".into(),
            table: "notes".into(),
            key: vec![0],
        })
    }

    fn text(value: &str) -> Value {
        Value::Text(value.into())
    }

    #[test]
    fn stages_changes_and_unstages_a_cell_set_back() {
        let result = result();
        let mut edits = edits();
        edits.set(&result, 0, 1, text("uno"));
        edits.set(&result, 1, 1, text("dos"));
        assert_eq!(edits.count(), 2);
        edits.set(&result, 0, 1, text("one"));
        assert_eq!(edits.count(), 1, "back to what the database has");
        assert_eq!(edits.shown(&result, 1, 1), Shown::Changed(text("dos")));
        assert_eq!(
            edits.changes(&result),
            [Change::Update {
                key: vec![("id".into(), Value::Integer(2))],
                cells: vec![CellChange {
                    column: "note".into(),
                    original: Value::Null,
                    new: text("dos"),
                    compare_as_text: false,
                }],
            }]
        );
    }

    #[test]
    fn typed_text_keeps_the_original_type_where_it_fits() {
        assert_eq!(typed_value(" 5 ", &Value::Integer(1)), Value::Integer(5));
        assert_eq!(typed_value("five", &Value::Integer(1)), text("five"));
        assert_eq!(
            typed_value("f", &Value::Boolean(true)),
            Value::Boolean(false)
        );
        assert_eq!(typed_value("7", &Value::Text("x".into())), text("7"));
    }

    #[test]
    fn deletes_and_new_rows() {
        let result = result();
        let mut edits = edits();
        edits.set(&result, 0, 1, text("changed, then deleted"));
        edits.delete_row(&result, 0);
        let new_row = edits.add_row(&result);
        assert_eq!(new_row, 2);
        edits.set(&result, new_row, 1, text("three"));
        assert_eq!(edits.shown(&result, new_row, 0), Shown::New(None));
        assert_eq!(
            edits.changes(&result),
            [
                Change::Delete {
                    key: vec![("id".into(), Value::Integer(1))]
                },
                Change::Insert {
                    values: vec![("note".into(), text("three"))]
                },
            ]
        );
        edits.delete_row(&result, new_row);
        edits.delete_row(&result, 0);
        assert!(
            edits
                .changes(&result)
                .iter()
                .all(|change| matches!(change, Change::Update { .. }))
        );
    }
}
