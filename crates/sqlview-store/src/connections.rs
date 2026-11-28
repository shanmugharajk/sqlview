//! The saved connections, as the sidebar lists them, in `connections.json`.
//! Never a password: those stay in the Keychain.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crate::{SavedConnection, Store, write_atomically};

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
        let mut newest = self
            .newest_connections_written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if number < *newest || self.keep_connections_file.load(Ordering::Relaxed) {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(connections).map_err(io::Error::other)?;
        write_atomically(&self.connections_path(), &json)?;
        *newest = number;
        Ok(())
    }

    fn connections_path(&self) -> PathBuf {
        self.folder.join("connections.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqlite(path: &str) -> SavedConnection {
        SavedConnection::Sqlite {
            path: path.into(),
            read_only: false,
        }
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
