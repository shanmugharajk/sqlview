//! How to reach a database: what a saved connection holds, minus any password.

use std::path::PathBuf;

use sqlview_sql::Dialect;

/// Everything needed to open a session. Passwords are never part of it; they
/// come from the Keychain when connecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionConfig {
    Sqlite(SqliteConfig),
    Postgres(PostgresConfig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteConfig {
    /// The database file.
    pub path: PathBuf,
    /// Open without write access. Writes then fail with a clear error.
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresConfig {
    /// A host name, an IP address, or a directory holding a Unix socket.
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub ssl_mode: SslMode,
    /// A CA certificate (PEM) to trust, for servers with a private CA.
    pub root_certificate: Option<PathBuf>,
    /// Give up connecting after this many seconds.
    pub connect_timeout_seconds: u64,
    /// Open every transaction read-only, so nothing can be changed by accident.
    pub read_only: bool,
}

impl PostgresConfig {
    /// The defaults `psql` uses: localhost, port 5432, TLS if the server offers it.
    pub fn new(user: impl Into<String>, database: impl Into<String>) -> Self {
        Self {
            host: "localhost".into(),
            port: 5432,
            user: user.into(),
            database: database.into(),
            ssl_mode: SslMode::Prefer,
            root_certificate: None,
            connect_timeout_seconds: 10,
            read_only: false,
        }
    }
}

/// How to use TLS, with the same meanings as libpq's `sslmode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SslMode {
    /// Never use TLS.
    Disable,
    /// Use TLS if the server offers it, without checking its certificate.
    #[default]
    Prefer,
    /// Always use TLS, without checking the server's certificate.
    Require,
    /// Always use TLS, and check the certificate was signed by a trusted CA.
    VerifyCa,
    /// Like `VerifyCa`, and also check the certificate matches the host name.
    VerifyFull,
}

impl ConnectionConfig {
    /// The dialect sessions for this connection speak, known before connecting.
    pub fn dialect(&self) -> Dialect {
        match self {
            ConnectionConfig::Sqlite(_) => Dialect::Sqlite,
            ConnectionConfig::Postgres(_) => Dialect::Postgres,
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
            ConnectionConfig::Postgres(config) => format!("{} on {}", config.database, config.host),
        }
    }
}
