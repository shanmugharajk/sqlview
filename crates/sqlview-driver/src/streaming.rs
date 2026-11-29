//! What every driver does the same way while streaming a statement's
//! results: collecting rows into batches, and reporting the statement done.

use std::ops::Range;

use crate::{ExecutionError, ExecutionEvent, Flow, RowBatch, RowBuilder, StatementSummary};

/// Rows go to the caller in batches of at most this many…
pub const MAX_ROWS_PER_BATCH: usize = 1024;
/// …or about this many bytes, whichever comes first, so a few huge values
/// don't pile up before the grid sees them.
pub const MAX_BATCH_BYTES: usize = 1024 * 1024;

/// Collects one result's rows into batches of the right size.
///
/// Push rows until [`is_full`](Self::is_full), then [`take`](Self::take) the
/// batch and send it; at the end, [`finish`](Self::finish) gives the rest.
pub struct BatchCollector {
    column_count: usize,
    batch: RowBatch,
}

impl BatchCollector {
    pub fn new(column_count: usize) -> Self {
        Self {
            column_count,
            batch: RowBatch::with_capacity(column_count, MAX_ROWS_PER_BATCH),
        }
    }

    /// Starts a new row in the current batch.
    pub fn push_row(&mut self) -> RowBuilder<'_> {
        self.batch.push_row()
    }

    /// Whether the batch should go to the caller now.
    pub fn is_full(&self) -> bool {
        self.batch.row_count() >= MAX_ROWS_PER_BATCH || self.batch.byte_size() >= MAX_BATCH_BYTES
    }

    /// The batch so far, trimmed to size, leaving a fresh one to fill.
    pub fn take(&mut self) -> RowBatch {
        let fresh = RowBatch::with_capacity(self.column_count, MAX_ROWS_PER_BATCH);
        let mut full = std::mem::replace(&mut self.batch, fresh);
        full.shrink_to_fit();
        full
    }

    /// The last batch, trimmed to size, if it has any rows.
    pub fn finish(mut self) -> Option<RowBatch> {
        if self.batch.is_empty() {
            return None;
        }
        self.batch.shrink_to_fit();
        Some(self.batch)
    }
}

/// Reports `statement` done. The caller answering [`Flow::Stop`] ends the
/// script there, as cancelled.
pub fn finish_statement(
    statement: Range<usize>,
    summary: StatementSummary,
    on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
) -> Result<(), ExecutionError> {
    match on_event(ExecutionEvent::StatementDone { statement, summary }) {
        Flow::Continue => Ok(()),
        Flow::Stop => Err(ExecutionError::Cancelled),
    }
}
