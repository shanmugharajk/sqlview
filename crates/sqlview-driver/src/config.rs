use std::path::PathBuf;

use sqlview_sql::Dialect;

/// Everything needed to open a session. Passwords are never part of it; they
/// come from the Keychain when connecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionConfig {
    Sqlite(SqliteConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteConfig {
    /// The database file.
    pub path: PathBuf,
    /// Open without write access. Writes then fail with a clear error.
    pub read_only: bool,
}

impl ConnectionConfig {
    /// The dialect sessions for this connection speak, known before connecting.
    pub fn dialect(&self) -> Dialect {
        match self {
            ConnectionConfig::Sqlite(_) => Dialect::Sqlite,
        }
    }

    /// A short name for the connection, for tabs and titles.
    pub fn display_name(&self) -> String {
        match self {
            ConnectionConfig::Sqlite(config) => config
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| config.path.display().to_string()),
        }
    }
}
