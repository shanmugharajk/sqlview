//! A live database session.

use crate::{Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, Schema};

/// One open database session.
///
/// Methods block, so a session lives on its own worker thread, never on the
/// UI thread. Requests run one at a time, in order.
pub trait Session: Send {
    fn dialect(&self) -> Dialect;

    /// Runs every statement in `sql` in order, reporting each event to
    /// `on_event`. Stops at the first failing statement.
    ///
    /// `on_event` answers [`Flow::Stop`] to a batch of rows to cut that result
    /// short; the statement is closed and the session moves on. Answering
    /// `Stop` to `StatementDone` ends the whole script there, as cancelled.
    fn execute(
        &mut self,
        sql: &str,
        on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    ) -> Result<(), ExecutionError>;

    /// Whether a transaction is open, so commits and the UI can respect it.
    fn in_transaction(&self) -> bool;

    /// Whether the connection is still usable. A network connection can drop
    /// (the laptop slept, the server restarted); a file never does.
    fn is_connected(&self) -> bool {
        true
    }

    fn load_schema(&mut self) -> Result<Schema, DriverError>;

    /// A handle that cancels whatever this session is running, from any thread.
    fn cancel_handle(&self) -> Box<dyn CancelHandle>;
}

/// Cancels a session's running statement. Cheap to call when nothing is running.
pub trait CancelHandle: Send + Sync {
    fn cancel(&self);
}
