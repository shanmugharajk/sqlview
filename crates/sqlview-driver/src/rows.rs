//! Rows as they come back from a query, stored compactly.
//!
//! A result can hold millions of cells, so a batch doesn't keep one heap
//! value per cell. Every cell takes one tag byte and one 8-byte slot. Text and
//! bytes go into a single shared buffer, and their slot records where.

/// What a cell holds, in the form the grid needs.
///
/// Borrowed from its [`RowBatch`]. Exact decimals are kept as their text, so
/// `0.1` stays `0.1`. Types the driver doesn't decode arrive as `Other`, in the
/// database's own text form.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cell<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Decimal(&'a str),
    Text(&'a str),
    Bytes(&'a [u8]),
    Other(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Null,
    Bool,
    Int,
    Float,
    Decimal,
    Text,
    Bytes,
    Other,
}

/// A batch of rows with a fixed number of columns.
#[derive(Debug, Clone, Default)]
pub struct RowBatch {
    column_count: usize,
    tags: Vec<Tag>,
    /// Per cell: the value itself for bool, int and float; for text and bytes,
    /// the start offset in `buffer` (high 32 bits) and the length (low 32 bits).
    slots: Vec<u64>,
    buffer: Vec<u8>,
}

impl RowBatch {
    pub fn new(column_count: usize) -> Self {
        Self {
            column_count,
            ..Self::default()
        }
    }

    /// An empty batch with room for `rows` rows, so filling it doesn't over-allocate.
    pub fn with_capacity(column_count: usize, rows: usize) -> Self {
        Self {
            column_count,
            tags: Vec::with_capacity(column_count * rows),
            slots: Vec::with_capacity(column_count * rows),
            buffer: Vec::new(),
        }
    }

    /// Releases spare capacity. Call it once a batch is complete, before keeping it.
    pub fn shrink_to_fit(&mut self) {
        self.tags.shrink_to_fit();
        self.slots.shrink_to_fit();
        self.buffer.shrink_to_fit();
    }

    pub fn column_count(&self) -> usize {
        self.column_count
    }

    pub fn row_count(&self) -> usize {
        self.tags.len().checked_div(self.column_count).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// Roughly how much memory the batch uses, for result size caps.
    pub fn byte_size(&self) -> usize {
        self.tags.len() * (size_of::<Tag>() + size_of::<u64>()) + self.buffer.len()
    }

    /// Starts a new row. Push exactly `column_count` cells into the builder.
    pub fn push_row(&mut self) -> RowBuilder<'_> {
        RowBuilder {
            batch: self,
            cells_pushed: 0,
        }
    }

    /// The cell at `row` and `column`.
    ///
    /// # Panics
    ///
    /// If `row` or `column` is out of range.
    pub fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        assert!(column < self.column_count, "column {column} out of range");
        let index = row * self.column_count + column;
        let slot = self.slots[index];
        match self.tags[index] {
            Tag::Null => Cell::Null,
            Tag::Bool => Cell::Bool(slot != 0),
            Tag::Int => Cell::Int(slot as i64),
            Tag::Float => Cell::Float(f64::from_bits(slot)),
            Tag::Decimal => Cell::Decimal(self.text_at(slot)),
            Tag::Text => Cell::Text(self.text_at(slot)),
            Tag::Bytes => Cell::Bytes(self.bytes_at(slot)),
            Tag::Other => Cell::Other(self.text_at(slot)),
        }
    }

    fn bytes_at(&self, slot: u64) -> &[u8] {
        let start = (slot >> 32) as usize;
        let len = (slot & u64::from(u32::MAX)) as usize;
        &self.buffer[start..start + len]
    }

    fn text_at(&self, slot: u64) -> &str {
        std::str::from_utf8(self.bytes_at(slot)).expect("text cells hold UTF-8")
    }

    fn push(&mut self, tag: Tag, slot: u64) {
        self.tags.push(tag);
        self.slots.push(slot);
    }

    fn push_buffered(&mut self, tag: Tag, bytes: &[u8]) {
        let start = u32::try_from(self.buffer.len()).expect("a batch holds under 4 GB");
        let len = u32::try_from(bytes.len()).expect("a value is under 4 GB");
        self.buffer.extend_from_slice(bytes);
        self.push(tag, (u64::from(start) << 32) | u64::from(len));
    }
}

/// Adds the cells of one row to a [`RowBatch`], left to right.
pub struct RowBuilder<'a> {
    batch: &'a mut RowBatch,
    cells_pushed: usize,
}

impl RowBuilder<'_> {
    pub fn null(&mut self) -> &mut Self {
        self.record(|batch| batch.push(Tag::Null, 0))
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.record(|batch| batch.push(Tag::Bool, u64::from(value)))
    }

    pub fn int(&mut self, value: i64) -> &mut Self {
        self.record(|batch| batch.push(Tag::Int, value as u64))
    }

    pub fn float(&mut self, value: f64) -> &mut Self {
        self.record(|batch| batch.push(Tag::Float, value.to_bits()))
    }

    pub fn decimal(&mut self, value: &str) -> &mut Self {
        self.record(|batch| batch.push_buffered(Tag::Decimal, value.as_bytes()))
    }

    pub fn text(&mut self, value: &str) -> &mut Self {
        self.record(|batch| batch.push_buffered(Tag::Text, value.as_bytes()))
    }

    pub fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.record(|batch| batch.push_buffered(Tag::Bytes, value))
    }

    pub fn other(&mut self, value: &str) -> &mut Self {
        self.record(|batch| batch.push_buffered(Tag::Other, value.as_bytes()))
    }

    fn record(&mut self, push: impl FnOnce(&mut RowBatch)) -> &mut Self {
        assert!(
            self.cells_pushed < self.batch.column_count,
            "row has more cells than the batch has columns"
        );
        push(self.batch);
        self.cells_pushed += 1;
        self
    }
}

impl Drop for RowBuilder<'_> {
    fn drop(&mut self) {
        // A short row would shift every later row; pad it rather than corrupt the batch.
        if !std::thread::panicking() {
            debug_assert_eq!(
                self.cells_pushed, self.batch.column_count,
                "row has fewer cells than the batch has columns"
            );
        }
        for _ in self.cells_pushed..self.batch.column_count {
            self.batch.push(Tag::Null, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_kind_of_cell() {
        let mut batch = RowBatch::new(4);
        batch.push_row().int(-7).float(1.5).text("héllo").null();
        batch
            .push_row()
            .bool(true)
            .decimal("0.10")
            .bytes(&[0, 255])
            .other("[1,2)");

        assert_eq!(batch.row_count(), 2);
        assert_eq!(batch.cell(0, 0), Cell::Int(-7));
        assert_eq!(batch.cell(0, 1), Cell::Float(1.5));
        assert_eq!(batch.cell(0, 2), Cell::Text("héllo"));
        assert_eq!(batch.cell(0, 3), Cell::Null);
        assert_eq!(batch.cell(1, 0), Cell::Bool(true));
        assert_eq!(batch.cell(1, 1), Cell::Decimal("0.10"));
        assert_eq!(batch.cell(1, 2), Cell::Bytes(&[0, 255]));
        assert_eq!(batch.cell(1, 3), Cell::Other("[1,2)"));
    }

    #[test]
    fn extreme_integers_survive() {
        let mut batch = RowBatch::new(2);
        batch.push_row().int(i64::MIN).int(i64::MAX);
        assert_eq!(batch.cell(0, 0), Cell::Int(i64::MIN));
        assert_eq!(batch.cell(0, 1), Cell::Int(i64::MAX));
    }

    #[test]
    fn byte_size_counts_cells_and_text() {
        let mut batch = RowBatch::new(1);
        batch.push_row().text("abcd");
        assert_eq!(batch.byte_size(), 1 + 8 + 4);
    }
}
