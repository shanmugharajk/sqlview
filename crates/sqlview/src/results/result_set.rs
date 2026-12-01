//! A query's rows as they arrive, and how cells read on screen.

use std::sync::Arc;

use sqlview_driver::{Cell, Column, RowBatch};

/// One result set: its columns and every row received so far.
#[derive(Default)]
pub struct ResultSet {
    pub columns: Vec<Column>,
    /// Shared, so an export can read them on another thread without copying rows.
    batches: Vec<Arc<RowBatch>>,
    /// The global row index of each batch's first row, for lookups.
    batch_starts: Vec<usize>,
    row_count: usize,
    byte_size: usize,
}

impl ResultSet {
    pub fn new(columns: Vec<Column>) -> Self {
        Self {
            columns,
            ..Self::default()
        }
    }

    pub fn append(&mut self, batch: RowBatch) {
        self.batch_starts.push(self.row_count);
        self.row_count += batch.row_count();
        self.byte_size += batch.byte_size();
        self.batches.push(Arc::new(batch));
    }

    /// The rows so far, to read on another thread (an export): cheap, as the
    /// batches are shared rather than copied.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            columns: self.columns.clone(),
            batches: self.batches.clone(),
        }
    }

    pub fn row_count(&self) -> usize {
        self.row_count
    }

    pub fn byte_size(&self) -> usize {
        self.byte_size
    }

    /// The cell at a global row index. A row or column that doesn't exist
    /// reads as NULL, so a stale index from the UI can never crash the app.
    pub fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        if row >= self.row_count || column >= self.columns.len() {
            return Cell::Null;
        }
        let batch_index = self.batch_starts.partition_point(|&start| start <= row) - 1;
        let row_in_batch = row - self.batch_starts[batch_index];
        self.batches[batch_index].cell(row_in_batch, column)
    }
}

/// A result's rows at one moment, readable from any thread.
pub struct Snapshot {
    pub columns: Vec<Column>,
    batches: Vec<Arc<RowBatch>>,
}

impl Snapshot {
    /// Every cell of `column`, from the first row to the last.
    pub fn column(&self, column: usize) -> Vec<Cell<'_>> {
        let cells = self.batches.iter().flat_map(|batch| {
            let rows = 0..batch.row_count();
            rows.map(move |row| batch.cell(row, column))
        });
        cells.collect()
    }

    /// Every row, in order, as its cells.
    pub fn rows(&self) -> impl Iterator<Item = Vec<Cell<'_>>> + '_ {
        let width = self.columns.len();
        self.batches.iter().flat_map(move |batch| {
            (0..batch.row_count())
                .map(move |row| (0..width).map(|column| batch.cell(row, column)).collect())
        })
    }
}

/// A cell's full value as text, for copying. NULL copies as an empty string,
/// which is what spreadsheets and most tools expect.
pub fn copy_text(cell: Cell<'_>) -> String {
    match cell {
        Cell::Null => String::new(),
        Cell::Bool(value) => value.to_string(),
        Cell::Int(value) => value.to_string(),
        Cell::Float(value) => display_float(value),
        Cell::Decimal(text) | Cell::Text(text) | Cell::Other(text) => text.to_string(),
        Cell::Bytes(bytes) => hex(bytes),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    text
}

/// How long a cell's text may be in the grid before it's cut off.
const MAX_DISPLAY_CHARS: usize = 300;
/// How many bytes of a binary value the grid shows as hex.
const MAX_DISPLAY_BYTES: usize = 32;

/// The text a grid cell shows. Long values are cut short and keep to one line.
pub fn display_text(cell: Cell<'_>) -> String {
    match cell {
        Cell::Null => "NULL".to_string(),
        Cell::Bool(value) => value.to_string(),
        Cell::Int(value) => value.to_string(),
        Cell::Float(value) => display_float(value),
        Cell::Decimal(text) | Cell::Text(text) | Cell::Other(text) => one_line_prefix(text),
        Cell::Bytes(bytes) => display_bytes(bytes),
    }
}

/// Floats always read as floats (`2.0`, not `2`), using exponents only where
/// plain digits would be unreadable.
fn display_float(value: f64) -> String {
    let magnitude = value.abs();
    if value.fract() == 0.0 && magnitude < 1e16 {
        format!("{value:.1}")
    } else if magnitude != 0.0 && !(1e-5..1e16).contains(&magnitude) {
        format!("{value:e}")
    } else {
        value.to_string()
    }
}

fn one_line_prefix(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or_default();
    let mut shown: String = first_line.chars().take(MAX_DISPLAY_CHARS).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    shown
}

fn display_bytes(bytes: &[u8]) -> String {
    let hex = hex(&bytes[..bytes.len().min(MAX_DISPLAY_BYTES)]);
    let ellipsis = if bytes.len() > MAX_DISPLAY_BYTES {
        "…"
    } else {
        ""
    };
    format!("x'{hex}{ellipsis}'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlview_driver::TypeKind;

    #[test]
    fn rows_are_found_across_batches() {
        let mut result = ResultSet::new(vec![Column {
            name: "n".into(),
            type_name: String::new(),
            kind: TypeKind::Numeric,
        }]);
        for start in [0, 3] {
            let mut batch = RowBatch::new(1);
            for n in start..start + 3 {
                batch.push_row().int(n);
            }
            result.append(batch);
        }
        assert_eq!(result.row_count(), 6);
        assert_eq!(result.cell(0, 0), Cell::Int(0));
        assert_eq!(result.cell(2, 0), Cell::Int(2));
        assert_eq!(result.cell(3, 0), Cell::Int(3));
        assert_eq!(result.cell(5, 0), Cell::Int(5));
        assert_eq!(result.cell(6, 0), Cell::Null, "past the last row");
        assert_eq!(ResultSet::default().cell(0, 0), Cell::Null);
    }

    #[test]
    fn copies_keep_the_full_value() {
        let long = "x".repeat(1000) + "\nsecond line";
        assert_eq!(copy_text(Cell::Text(&long)), long);
        assert_eq!(copy_text(Cell::Null), "");
        assert_eq!(copy_text(Cell::Bytes(&[0, 255, 16])), "00ff10");
    }

    #[test]
    fn cells_read_clearly() {
        assert_eq!(display_text(Cell::Float(2.0)), "2.0");
        assert_eq!(display_text(Cell::Float(0.1)), "0.1");
        assert_eq!(display_text(Cell::Float(1e300)), "1e300");
        assert_eq!(display_text(Cell::Null), "NULL");
        assert_eq!(display_text(Cell::Text("first\nsecond")), "first…");
        assert_eq!(display_text(Cell::Bytes(&[0, 255])), "x'00ff'");
        assert_eq!(display_text(Cell::Decimal("10.50")), "10.50");
    }
}
