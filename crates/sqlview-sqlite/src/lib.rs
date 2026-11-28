//! sqlview's SQLite driver, built on rusqlite with SQLite compiled in.

mod execute;
mod schema;
mod types;

use std::time::Duration;

use rusqlite::{Connection, InterruptHandle, OpenFlags};
use sqlview_driver::{
    CancelHandle, Dialect, DriverError, ExecutionError, ExecutionEvent, Flow, Schema, Session,
    SqliteConfig,
};

/// How long a statement waits for another process's lock before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// A session on one SQLite database file.
pub struct SqliteSession {
    connection: Connection,
}

/// Opens the database file `config` names. The file must already exist.
pub fn open(config: &SqliteConfig) -> Result<SqliteSession, DriverError> {
    let access = if config.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let flags = access | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(&config.path, flags).map_err(|error| {
        DriverError::new(format!("Couldn't open {}: {error}", config.path.display()))
    })?;
    connection
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(|error| DriverError::new(error.to_string()))?;
    // SQLite reads the file lazily; read its header now, so a file that isn't
    // a database fails here instead of on the first query.
    connection
        .query_row("PRAGMA schema_version", [], |_| Ok(()))
        .map_err(|error| {
            DriverError::new(format!("Couldn't open {}: {error}", config.path.display()))
        })?;
    Ok(SqliteSession { connection })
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
        schema::load(&self.connection).map_err(|error| DriverError::new(error.to_string()))
    }

    fn cancel_handle(&self) -> Box<dyn CancelHandle> {
        Box::new(SqliteCancelHandle(self.connection.get_interrupt_handle()))
    }
}

struct SqliteCancelHandle(InterruptHandle);

impl CancelHandle for SqliteCancelHandle {
    fn cancel(&self) {
        self.0.interrupt();
    }
}
