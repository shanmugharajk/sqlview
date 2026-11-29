//! sqlview's SQLite driver, built on rusqlite with SQLite compiled in.
//!
//! Laid out like the Postgres driver: `connect` opens a session, `execute`
//! runs a script and streams its results, `types` turns SQLite's values into
//! cells, `schema` reads the catalog, and `cancel` interrupts a running
//! statement.

mod cancel;
mod connect;
mod execute;
mod schema;
mod types;

use rusqlite::Connection;
use sqlview_driver::{
    CancelHandle, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, Schema, Session,
};

pub use connect::open;

/// A session on one SQLite database file.
pub struct SqliteSession {
    connection: Connection,
}

impl Session for SqliteSession {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }

    fn execute(
        &mut self,
        sql: &str,
        on_event: &mut dyn FnMut(ExecutionEvent) -> Flow,
    ) -> Result<(), ExecutionError> {
        execute::run_script(&self.connection, sql, on_event)
    }

    fn in_transaction(&self) -> bool {
        !self.connection.is_autocommit()
    }

    fn load_schema(&mut self) -> Result<Schema, DriverError> {
        schema::load(&self.connection)
    }

    fn cancel_handle(&self) -> Box<dyn CancelHandle> {
        cancel::handle(&self.connection)
    }
}
