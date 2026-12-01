//! The saved connections, as the sidebar lists them, in `connections.json`:
//! each with everything needed to open it again, never a password (those
//! stay in the Keychain).

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use sqlview_driver::{ConnectionConfig, PostgresConfig, SqliteConfig, SslMode};

use crate::{Store, write_atomically};

/// A connection as it's saved to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedConnection {
    Sqlite {
        path: PathBuf,
        #[serde(default)]
        read_only: bool,
        /// The name the user gave it, if they did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Postgres {
        host: String,
        port: u16,
        user: String,
        database: String,
        #[serde(default)]
        ssl_mode: SavedSslMode,
        #[serde(default)]
        root_certificate: Option<PathBuf>,
        #[serde(default = "default_timeout")]
        connect_timeout_seconds: u64,
        #[serde(default)]
        read_only: bool,
        /// The name the user gave it, if they did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
}

fn default_timeout() -> u64 {
    10
}

/// `SslMode`, as saved: the names libpq's `sslmode` uses.
///
/// A copy of the driver's type rather than the type itself, so the file
/// format belongs to the store: the driver crate stays free of serde, and
/// changing its type can never make a saved `connections.json` unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SavedSslMode {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl SavedConnection {
    /// What identifies the database, whatever the options: history is kept
    /// per key, so opening the same database read-only shares its history.
    pub fn key(&self) -> String {
        match self {
            SavedConnection::Sqlite { path, .. } => format!("sqlite:{}", path.display()),
            SavedConnection::Postgres {
                host,
                port,
                user,
                database,
                ..
            } => format!("postgres://{user}@{host}:{port}/{database}"),
        }
    }
}

impl SavedConnection {
    /// The name the user gave the connection, if they did.
    pub fn name(&self) -> Option<&str> {
        match self {
            SavedConnection::Sqlite { name, .. } | SavedConnection::Postgres { name, .. } => {
                name.as_deref()
            }
        }
    }

    /// Names the connection, or with `None` goes back to the name it gets
    /// from its database.
    pub fn set_name(&mut self, new_name: Option<String>) {
        match self {
            SavedConnection::Sqlite { name, .. } | SavedConnection::Postgres { name, .. } => {
                *name = new_name
            }
        }
    }
}

impl From<&ConnectionConfig> for SavedConnection {
    fn from(config: &ConnectionConfig) -> Self {
        match config {
            ConnectionConfig::Sqlite(config) => SavedConnection::Sqlite {
                path: config.path.clone(),
                read_only: config.read_only,
                name: None,
            },
            ConnectionConfig::Postgres(config) => SavedConnection::Postgres {
                host: config.host.clone(),
                port: config.port,
                user: config.user.clone(),
                database: config.database.clone(),
                ssl_mode: config.ssl_mode.into(),
                root_certificate: config.root_certificate.clone(),
                connect_timeout_seconds: config.connect_timeout_seconds,
                read_only: config.read_only,
                name: None,
            },
        }
    }
}

impl From<&SavedConnection> for ConnectionConfig {
    fn from(saved: &SavedConnection) -> Self {
        match saved.clone() {
            SavedConnection::Sqlite {
                path, read_only, ..
            } => ConnectionConfig::Sqlite(SqliteConfig { path, read_only }),
            SavedConnection::Postgres {
                host,
                port,
                user,
                database,
                ssl_mode,
                root_certificate,
                connect_timeout_seconds,
                read_only,
                ..
            } => ConnectionConfig::Postgres(PostgresConfig {
                host,
                port,
                user,
                database,
                ssl_mode: ssl_mode.into(),
                root_certificate,
                connect_timeout_seconds,
                read_only,
            }),
        }
    }
}

impl From<SslMode> for SavedSslMode {
    fn from(mode: SslMode) -> Self {
        match mode {
            SslMode::Disable => SavedSslMode::Disable,
            SslMode::Prefer => SavedSslMode::Prefer,
            SslMode::Require => SavedSslMode::Require,
            SslMode::VerifyCa => SavedSslMode::VerifyCa,
            SslMode::VerifyFull => SavedSslMode::VerifyFull,
        }
    }
}

impl From<SavedSslMode> for SslMode {
    fn from(mode: SavedSslMode) -> Self {
        match mode {
            SavedSslMode::Disable => SslMode::Disable,
            SavedSslMode::Prefer => SslMode::Prefer,
            SavedSslMode::Require => SslMode::Require,
            SavedSslMode::VerifyCa => SslMode::VerifyCa,
            SavedSslMode::VerifyFull => SslMode::VerifyFull,
        }
    }
}

impl Store {
    /// The saved connections, in the order they were added. A file that
    /// can't be parsed is set aside and the list starts empty. One that
    /// can't be read at all is left alone, and not written this session.
    pub fn load_connections(&self) -> Vec<SavedConnection> {
        let path = self.connections_path();
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    self.keep_connections_file.store(true, Ordering::Relaxed);
                }
                return Vec::new();
            }
        };
        serde_json::from_slice(&text).unwrap_or_else(|_| {
            let _ = fs::rename(&path, path.with_extension("json.unreadable"));
            Vec::new()
        })
    }

    /// Saves the list. Saves `number`ed lower than one already written are
    /// dropped, so a late one never undoes a newer change.
    pub fn save_connections(&self, number: u64, connections: &[SavedConnection]) -> io::Result<()> {
        let Some(mut turn) = self.connection_saves.turn(number) else {
            return Ok(());
        };
        if self.keep_connections_file.load(Ordering::Relaxed) {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(connections).map_err(io::Error::other)?;
        write_atomically(&self.connections_path(), &json)?;
        turn.mark_written();
        Ok(())
    }

    fn connections_path(&self) -> PathBuf {
        self.folder.join("connections.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_survives_saving() {
        let mut postgres = PostgresConfig::new("app", "shop");
        postgres.ssl_mode = SslMode::VerifyFull;
        postgres.read_only = true;
        for config in [
            ConnectionConfig::Postgres(postgres),
            ConnectionConfig::Sqlite(SqliteConfig {
                path: "shop.db".into(),
                read_only: false,
            }),
        ] {
            let saved = SavedConnection::from(&config);
            let json = serde_json::to_string(&saved).unwrap();
            let read: SavedConnection = serde_json::from_str(&json).unwrap();
            assert_eq!(ConnectionConfig::from(&read), config);
        }
    }

    #[test]
    fn the_key_ignores_options() {
        let open = |read_only| SavedConnection::Sqlite {
            path: "shop.db".into(),
            read_only,
            name: None,
        };
        assert_eq!(open(true).key(), open(false).key());
    }

    fn sqlite(path: &str) -> SavedConnection {
        SavedConnection::Sqlite {
            path: path.into(),
            read_only: false,
            name: None,
        }
    }

    #[test]
    fn a_given_name_is_saved_and_an_unnamed_file_reads_as_before() {
        let mut named = sqlite("/a.db");
        named.set_name(Some("Staging".into()));
        let json = serde_json::to_string(&named).unwrap();
        let read: SavedConnection = serde_json::from_str(&json).unwrap();
        assert_eq!(read.name(), Some("Staging"));
        assert_eq!(
            read.key(),
            sqlite("/a.db").key(),
            "a name isn't part of the key"
        );

        let unnamed = serde_json::to_string(&sqlite("/a.db")).unwrap();
        assert!(!unnamed.contains("name"), "nothing new in an unnamed entry");
    }

    #[test]
    fn connections_come_back_in_order() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        assert!(store.load_connections().is_empty());
        let saved = [sqlite("/a.db"), sqlite("/b.db")];
        store.save_connections(1, &saved).unwrap();
        store.save_connections(0, &[]).unwrap();
        assert_eq!(store.load_connections(), saved, "an older save is dropped");
    }

    #[test]
    fn an_unreadable_list_is_set_aside() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        fs::write(store.connections_path(), "[ oops").unwrap();
        assert!(store.load_connections().is_empty());
        assert!(folder.path().join("connections.json.unreadable").exists());
    }
}
