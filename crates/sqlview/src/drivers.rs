//! The one place that knows which driver serves which kind of connection.

use sqlview_driver::{ConnectionConfig, DriverError, PostgresConfig, Session};

use crate::keychain;

/// Opens a session for `config` with the matching driver. A Postgres password
/// comes from `password` when given, else from the Keychain, else from
/// `~/.pgpass`. Blocks, so call it from a session's worker thread.
pub fn open_session(
    config: &ConnectionConfig,
    password: Option<&str>,
) -> Result<Box<dyn Session>, DriverError> {
    match config {
        ConnectionConfig::Sqlite(sqlite) => Ok(Box::new(sqlview_sqlite::open(sqlite)?)),
        ConnectionConfig::Postgres(postgres) => {
            let password = postgres_password(postgres, password);
            Ok(Box::new(sqlview_postgres::open(
                postgres,
                password.as_deref(),
            )?))
        }
    }
}

/// The password to connect with: the one typed, else the Keychain's, else
/// `~/.pgpass`'s. Blocks while macOS asks for Keychain access.
pub fn postgres_password(config: &PostgresConfig, typed: Option<&str>) -> Option<String> {
    match typed {
        Some(password) => Some(password.to_string()),
        None => keychain::password_for(config)
            .or_else(|| sqlview_postgres::password_from_pgpass(config)),
    }
}
