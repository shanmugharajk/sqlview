//! Cancelling a running statement, from any thread.
//!
//! SQLite's interrupt stops whatever statement is running on the connection,
//! and does nothing when none is.

use rusqlite::{Connection, InterruptHandle};
use sqlview_driver::CancelHandle;

/// A handle that interrupts `connection`'s running statement.
pub fn handle(connection: &Connection) -> Box<dyn CancelHandle> {
    Box::new(SqliteCancelHandle(connection.get_interrupt_handle()))
}

struct SqliteCancelHandle(InterruptHandle);

impl CancelHandle for SqliteCancelHandle {
    fn cancel(&self) {
        self.0.interrupt();
    }
}
