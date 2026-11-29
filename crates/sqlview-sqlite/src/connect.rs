//! Opening a database file.

use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use sqlview_driver::{DriverError, SqliteConfig};

use crate::SqliteSession;

/// How long a statement waits for another process's lock before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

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
