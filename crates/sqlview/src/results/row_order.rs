//! Sorting a result's rows by one of its columns, for a click on a header.
//!
//! The rows themselves never move: sorting works out the order to show
//! them in, off the UI thread, and the grid reads each row through it.

use std::cmp::Ordering;

use sqlview_driver::Cell;

use crate::results::result_set::Snapshot;

/// The order a result's rows are shown in.
pub struct RowOrder {
    /// The column they're sorted by.
    pub column: usize,
    pub descending: bool,
    /// For each row of the grid, the result's row that shows there.
    pub rows: Vec<u32>,
}

impl RowOrder {
    /// `snapshot`'s rows sorted by `column`. Rows that compare equal keep
    /// the order they arrived in, either way up.
    pub fn sorting(snapshot: &Snapshot, column: usize, descending: bool) -> RowOrder {
        let cells = snapshot.column(column);
        let mut rows: Vec<u32> = (0..cells.len() as u32).collect();
        rows.sort_by(|&a, &b| {
            let ordering = compare(cells[a as usize], cells[b as usize]);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
        RowOrder {
            column,
            descending,
            rows,
        }
    }
}

/// How two cells of a column order: NULLs first, then by value. Numbers
/// compare as numbers whatever they arrived as (an integer, a float, an
/// exact decimal); everything else as its text.
fn compare(a: Cell<'_>, b: Cell<'_>) -> Ordering {
    match (number(a), number(b)) {
        (Some(a), Some(b)) => a.total_cmp(&b),
        _ => rank(a).cmp(&rank(b)).then_with(|| within_rank(a, b)),
    }
}

/// A cell's value as a number, if it is one.
fn number(cell: Cell<'_>) -> Option<f64> {
    match cell {
        Cell::Int(value) => Some(value as f64),
        Cell::Float(value) => Some(value),
        Cell::Decimal(text) => text.parse().ok(),
        _ => None,
    }
}

/// Where a kind of value sorts among the others in a column of mixed
/// kinds, as a SQLite column can be.
fn rank(cell: Cell<'_>) -> u8 {
    match cell {
        Cell::Null => 0,
        Cell::Bool(_) => 1,
        Cell::Int(_) | Cell::Float(_) | Cell::Decimal(_) => 2,
        Cell::Text(_) | Cell::Other(_) => 3,
        Cell::Bytes(_) => 4,
    }
}

fn within_rank(a: Cell<'_>, b: Cell<'_>) -> Ordering {
    match (a, b) {
        (Cell::Bool(a), Cell::Bool(b)) => a.cmp(&b),
        (Cell::Bytes(a), Cell::Bytes(b)) => a.cmp(b),
        (
            Cell::Text(a) | Cell::Other(a) | Cell::Decimal(a),
            Cell::Text(b) | Cell::Other(b) | Cell::Decimal(b),
        ) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::*;
    use crate::results::result_set::ResultSet;

    fn snapshot(fill: impl FnOnce(&mut RowBatch)) -> Snapshot {
        let column = Column {
            name: "value".into(),
            type_name: String::new(),
            kind: TypeKind::Other,
        };
        let mut result = ResultSet::new(vec![column]);
        let mut batch = RowBatch::new(1);
        fill(&mut batch);
        result.append(batch);
        result.snapshot()
    }

    #[test]
    fn numbers_sort_by_value_and_nulls_come_first() {
        let rows = snapshot(|batch| {
            batch.push_row().int(10);
            batch.push_row().null();
            batch.push_row().int(9);
            batch.push_row().float(9.5);
        });
        assert_eq!(RowOrder::sorting(&rows, 0, false).rows, [1, 2, 3, 0]);
        assert_eq!(RowOrder::sorting(&rows, 0, true).rows, [0, 3, 2, 1]);
    }

    #[test]
    fn text_sorts_as_text_and_equal_rows_keep_their_order() {
        let rows = snapshot(|batch| {
            batch.push_row().text("pear");
            batch.push_row().text("apple");
            batch.push_row().text("pear");
            batch.push_row().int(7);
        });
        // A number sorts before text in a column that mixes them.
        assert_eq!(RowOrder::sorting(&rows, 0, false).rows, [3, 1, 0, 2]);
    }
}
