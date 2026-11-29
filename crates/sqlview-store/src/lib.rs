//! What sqlview keeps between launches, under one folder: the saved
//! connections, the open tabs (so quitting never loses work), the history of
//! queries run, and the schemas last loaded.
//!
//! - [`Store`] holds the folder and a lock on it, so two copies of sqlview
//!   never write the same files. Opening it only creates the folder and takes
//!   the lock, so it's cheap enough for the startup path.
//! - `connections` keeps the saved connections in `connections.json`.
//! - [`tabs`] saves each tab's text in its own file, and the list of tabs in
//!   a manifest ([`Store::load_tabs`] reads it).
//! - [`history`] and [`schema_cache`] are SQLite databases, each in a file of
//!   its own, opened after the first frame.
//!
//! Every file is written whole to a temporary name, flushed and renamed into
//! place ([`write_atomically`]), so a crash leaves the old version or the new
//! one, never half of each.

mod atomic;
mod connections;
pub mod history;
mod save_order;
pub mod schema_cache;
pub mod tabs;

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub use atomic::write_atomically;
pub use connections::SavedConnection;

use crate::save_order::SaveOrder;

/// The folder sqlview keeps its files in, locked for this process.
pub struct Store {
    folder: PathBuf,
    /// Held open for as long as the store lives: the lock goes with it.
    _lock: File,
    /// Keeps tab saves in order, so an older one finishing late is dropped
    /// instead of undoing a newer one.
    tab_saves: SaveOrder,
    /// Likewise for the list of saved connections.
    connection_saves: SaveOrder,
    /// Set when `connections.json` exists but couldn't be read: it's never
    /// written over this session.
    keep_connections_file: AtomicBool,
    /// Set when the manifest couldn't be read: the tab texts on disk may then
    /// be all that's left of the tabs, so none are deleted until next launch.
    keep_every_tab_text: AtomicBool,
}

#[derive(Debug)]
pub enum OpenError {
    /// Another copy of sqlview has the folder.
    AlreadyRunning,
    Io(io::Error),
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        OpenError::Io(error)
    }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::AlreadyRunning => write!(f, "sqlview is already running"),
            OpenError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl Store {
    /// `~/Library/Application Support/sqlview`, where sqlview keeps its files.
    pub fn default_folder() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library/Application Support/sqlview"))
    }

    /// Opens `folder`, creating it if needed, and locks it for this process.
    pub fn open(folder: &Path) -> Result<Store, OpenError> {
        fs::create_dir_all(folder.join(tabs::FOLDER))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(OpenError::AlreadyRunning),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        Ok(Store {
            folder: folder.to_path_buf(),
            _lock: lock,
            tab_saves: SaveOrder::default(),
            connection_saves: SaveOrder::default(),
            keep_connections_file: AtomicBool::new(false),
            keep_every_tab_text: AtomicBool::new(false),
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where the history database lives.
    pub fn history_path(&self) -> PathBuf {
        self.folder.join("history.db")
    }

    /// Where the schema cache lives: a database of its own, so opening it and
    /// the history at the same moment never contend for one file.
    pub fn schema_cache_path(&self) -> PathBuf {
        self.folder.join("schema-cache.db")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_process_has_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        let first = Store::open(folder.path()).unwrap();
        assert!(matches!(
            Store::open(folder.path()),
            Err(OpenError::AlreadyRunning)
        ));
        drop(first);
        assert!(
            Store::open(folder.path()).is_ok(),
            "the lock goes with the store"
        );
    }
}
