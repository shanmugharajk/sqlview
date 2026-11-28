//! The open tabs, kept so that quitting never loses work ("hot exit").
//!
//! A small manifest lists the tabs in order, with each one's connection and
//! cursor. Each tab's text is in its own file, `tabs/<id>.sql`, so saving one
//! tab never rewrites the others.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{SavedConnection, Store, write_atomically};

/// The folder, inside the store, that holds the manifest and the tab texts.
pub(crate) const FOLDER: &str = "tabs";
const MANIFEST: &str = "manifest.json";

/// The open tabs, in order, and which one was showing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub tabs: Vec<SavedTab>,
    /// The index of the tab that was showing.
    #[serde(default)]
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Names the tab's text file. Never reused while the tab is open.
    pub id: u64,
    /// The N in "Untitled-N".
    pub untitled: u32,
    /// The database the tab was connected to, if any.
    #[serde(default)]
    pub connection: Option<SavedConnection>,
    /// Where the cursor was, as a byte offset into the text.
    #[serde(default)]
    pub cursor: usize,
}

impl Manifest {
    /// An id no tab in the manifest has.
    pub fn unused_id(&self) -> u64 {
        self.tabs.iter().map(|tab| tab.id + 1).max().unwrap_or(1)
    }
}

/// The lowest Untitled number not in use, as VS Code picks them: closing
/// Untitled-1 makes 1 free again.
pub fn next_untitled_number(in_use: impl IntoIterator<Item = u32>) -> u32 {
    let mut in_use: Vec<u32> = in_use.into_iter().collect();
    in_use.sort_unstable();
    let mut next = 1;
    for number in in_use {
        if number == next {
            next += 1;
        } else if number > next {
            break;
        }
    }
    next
}

impl Store {
    /// The tabs open when sqlview last quit. A missing manifest is a first
    /// launch; one that can't be read is set aside (never deleted) and
    /// sqlview starts with no tabs.
    pub fn load_tabs(&self) -> Manifest {
        let path = self.manifest_path();
        let Ok(text) = fs::read(&path) else {
            return Manifest::default();
        };
        match serde_json::from_slice(&text) {
            Ok(manifest) => manifest,
            Err(_) => {
                let _ = fs::rename(&path, path.with_extension("json.unreadable"));
                Manifest::default()
            }
        }
    }

    /// Saves the list of tabs, then removes the text files of tabs no longer
    /// in it.
    pub fn save_tabs(&self, manifest: &Manifest) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?;
        write_atomically(&self.manifest_path(), &json)?;
        self.remove_closed_tab_texts(manifest)
    }

    /// A tab's text, or an empty one if it was never saved.
    pub fn load_tab_text(&self, id: u64) -> String {
        fs::read_to_string(self.tab_text_path(id)).unwrap_or_default()
    }

    pub fn save_tab_text(&self, id: u64, text: &str) -> io::Result<()> {
        write_atomically(&self.tab_text_path(id), text.as_bytes())
    }

    fn remove_closed_tab_texts(&self, manifest: &Manifest) -> io::Result<()> {
        for entry in fs::read_dir(self.folder.join(FOLDER))? {
            let path = entry?.path();
            let is_closed_tab = path.extension().is_some_and(|extension| extension == "sql")
                && path
                    .file_stem()
                    .and_then(|stem| stem.to_str()?.parse::<u64>().ok())
                    .is_some_and(|id| !manifest.tabs.iter().any(|tab| tab.id == id));
            if is_closed_tab {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    fn manifest_path(&self) -> PathBuf {
        self.folder.join(FOLDER).join(MANIFEST)
    }

    fn tab_text_path(&self, id: u64) -> PathBuf {
        self.folder.join(FOLDER).join(format!("{id}.sql"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, untitled: u32) -> SavedTab {
        SavedTab {
            id,
            untitled,
            connection: Some(SavedConnection::Sqlite {
                path: "shop.db".into(),
                read_only: false,
            }),
            cursor: 3,
        }
    }

    #[test]
    fn tabs_come_back_as_they_were_left() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        assert_eq!(
            store.load_tabs(),
            Manifest::default(),
            "a first launch has no tabs"
        );
        let manifest = Manifest {
            tabs: vec![tab(1, 1), tab(2, 2)],
            active: 1,
        };
        store.save_tab_text(1, "SELECT 1;").unwrap();
        store.save_tabs(&manifest).unwrap();
        drop(store);

        let store = Store::open(folder.path()).unwrap();
        assert_eq!(store.load_tabs(), manifest);
        assert_eq!(store.load_tab_text(1), "SELECT 1;");
        assert_eq!(store.load_tab_text(2), "", "a tab never typed in is empty");
    }

    #[test]
    fn closing_a_tab_removes_its_text() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        store.save_tab_text(1, "kept").unwrap();
        store.save_tab_text(2, "closed").unwrap();
        store
            .save_tabs(&Manifest {
                tabs: vec![tab(1, 1)],
                active: 0,
            })
            .unwrap();
        assert_eq!(store.load_tab_text(1), "kept");
        assert!(!store.tab_text_path(2).exists());
    }

    #[test]
    fn an_unreadable_manifest_is_set_aside() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        fs::write(store.manifest_path(), "{ not json").unwrap();
        assert_eq!(store.load_tabs(), Manifest::default());
        assert!(
            store
                .manifest_path()
                .with_extension("json.unreadable")
                .exists()
        );
    }

    #[test]
    fn untitled_numbers_fill_the_lowest_gap() {
        assert_eq!(next_untitled_number([]), 1);
        assert_eq!(next_untitled_number([1, 2]), 3);
        assert_eq!(next_untitled_number([2, 3]), 1);
        assert_eq!(next_untitled_number([3, 1]), 2);
    }

    #[test]
    fn new_ids_are_never_in_use() {
        let manifest = Manifest {
            tabs: vec![tab(4, 1), tab(2, 2)],
            active: 0,
        };
        assert_eq!(manifest.unused_id(), 5);
    }
}
