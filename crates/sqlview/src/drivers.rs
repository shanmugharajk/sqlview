//! The one place that knows which driver serves which kind of connection.

use sqlview_driver::{ConnectionConfig, DriverError, Session};

/// Opens a session for `config` with the matching driver. Blocks, so call it
/// from a session's worker thread.
pub fn open_session(config: &ConnectionConfig) -> Result<Box<dyn Session>, DriverError> {
    match config {
        ConnectionConfig::Sqlite(sqlite) => Ok(Box::new(sqlview_sqlite::open(sqlite)?)),
    }
}
