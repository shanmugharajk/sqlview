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
        Self::with_capacity(column_count, 0)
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
            row_end: self.tags.len() + self.column_count,
            batch: self,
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
}

/// Adds the cells of one row to a [`RowBatch`], left to right.
pub struct RowBuilder<'a> {
    batch: &'a mut RowBatch,
    row_end: usize,
}

impl RowBuilder<'_> {
    pub fn null(&mut self) -> &mut Self {
        self.push(Tag::Null, 0)
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.push(Tag::Bool, u64::from(value))
    }

    pub fn int(&mut self, value: i64) -> &mut Self {
        self.push(Tag::Int, value as u64)
    }

    pub fn float(&mut self, value: f64) -> &mut Self {
        self.push(Tag::Float, value.to_bits())
    }

    pub fn decimal(&mut self, value: &str) -> &mut Self {
        self.push_buffered(Tag::Decimal, value.as_bytes())
    }

    pub fn text(&mut self, value: &str) -> &mut Self {
        self.push_buffered(Tag::Text, value.as_bytes())
    }

    pub fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.push_buffered(Tag::Bytes, value)
    }

    pub fn other(&mut self, value: &str) -> &mut Self {
        self.push_buffered(Tag::Other, value.as_bytes())
    }

    fn batch_for_next_cell(&mut self) -> &mut RowBatch {
        assert!(
            self.batch.tags.len() < self.row_end,
            "row has more cells than the batch has columns"
        );
        self.batch
    }

    fn push(&mut self, tag: Tag, slot: u64) -> &mut Self {
        self.batch_for_next_cell().push(tag, slot);
        self
    }

    fn push_buffered(&mut self, tag: Tag, bytes: &[u8]) -> &mut Self {
        let batch = self.batch_for_next_cell();
        let start = u32::try_from(batch.buffer.len()).expect("a batch holds under 4 GB");
        let len = u32::try_from(bytes.len()).expect("a value is under 4 GB");
        batch.buffer.extend_from_slice(bytes);
        batch.push(tag, (u64::from(start) << 32) | u64::from(len));
        self
    }
}

impl Drop for RowBuilder<'_> {
    fn drop(&mut self) {
        // A short row would shift every later row; pad it rather than corrupt the batch.
        if !std::thread::panicking() {
            debug_assert_eq!(
                self.batch.tags.len(),
                self.row_end,
                "row has fewer cells than the batch has columns"
            );
        }
        while self.batch.tags.len() < self.row_end {
            self.null();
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
    #[should_panic(expected = "row has more cells")]
    fn rejects_a_cell_past_the_end_of_a_row() {
        let mut batch = RowBatch::new(1);
        batch.push_row().int(1).text("extra");
    }

    #[test]
    fn an_interrupted_row_keeps_the_next_row_aligned() {
        let mut batch = RowBatch::new(2);
        batch.push_row().int(1).int(2);
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut row = batch.push_row();
            row.int(3);
            panic!("interrupted");
        }));
        assert!(interrupted.is_err());
        batch.push_row().int(5).int(6);
        assert_eq!(batch.cell(1, 1), Cell::Null);
        assert_eq!(batch.cell(2, 0), Cell::Int(5));
    }

    #[test]
    fn byte_size_counts_cells_and_text() {
        let mut batch = RowBatch::new(1);
        batch.push_row().text("abcd");
        assert_eq!(batch.byte_size(), 1 + 8 + 4);
    }
}
