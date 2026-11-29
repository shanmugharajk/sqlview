//! Keeping saves of one file in order.
//!
//! Saves can come from a background thread (after a change) and from the UI
//! thread (on quit) at once. Each save carries a number, higher for newer
//! ones; saves run one at a time, and one numbered lower than a save already
//! written is dropped, so a late save never undoes a newer one.

use std::sync::{Mutex, MutexGuard};

/// The number of the newest save written, for one kind of file.
#[derive(Default)]
pub(crate) struct SaveOrder(Mutex<u64>);

impl SaveOrder {
    /// Waits for any save under way, then gives save `number` its turn, or
    /// `None` when a newer save was already written. The turn holds off every
    /// other save until it's dropped.
    pub fn turn(&self, number: u64) -> Option<SaveTurn<'_>> {
        let newest = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (number >= *newest).then_some(SaveTurn { newest, number })
    }
}

/// One save's turn to write.
pub(crate) struct SaveTurn<'a> {
    newest: MutexGuard<'a, u64>,
    number: u64,
}

impl SaveTurn<'_> {
    /// Records this save as the newest written.
    pub fn mark_written(&mut self) {
        *self.newest = self.number;
    }
}
