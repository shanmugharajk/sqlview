//! The open tabs, kept so that quitting never loses work ("hot exit").
//!
//! A small manifest lists the tabs in order, with each one's connection and
//! cursor. Each tab's text is in its own file, `tabs/<id>.sql`, so saving one
//! tab never rewrites the others.
//!
//! Saves can come from a background thread (after typing stops) and from the
//! UI thread (on quit) at once. Each save is a numbered [`Snapshot`]; they're
//! written one at a time, and one older than a snapshot already written is
//! dropped.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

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
    /// The workspace folder that was open, if any.
    #[serde(default)]
    pub workspace: Option<PathBuf>,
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
    /// The `.sql` file the tab was saved to, if any. Its text in the store
    /// may be newer than the file: unsaved changes survive quitting too.
    #[serde(default)]
    pub file: Option<PathBuf>,
    /// A fingerprint of what sqlview last read from or wrote to the file,
    /// to notice it was changed by another program meanwhile.
    #[serde(default)]
    pub file_contents: Option<u64>,
    /// Whether the tab had changes its file doesn't.
    #[serde(default)]
    pub dirty: bool,
}

/// What one save writes.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Numbers snapshots in the order they were taken; higher is newer.
    pub number: u64,
    pub manifest: Manifest,
    /// The texts that changed since they were last saved, by tab id.
    pub texts: Vec<(u64, String)>,
}

/// What became of a save.
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Written,
    /// A newer snapshot was already written, so this one wasn't.
    Stale,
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
    /// launch. One that can't be read is set aside (never deleted), sqlview
    /// starts with no tabs, and no tab text is deleted this session.
    pub fn load_tabs(&self) -> Manifest {
        let path = self.manifest_path();
        let Ok(text) = fs::read(&path) else {
            return Manifest::default();
        };
        match serde_json::from_slice(&text) {
            Ok(manifest) => manifest,
            Err(_) => {
                self.keep_every_tab_text.store(true, Ordering::Relaxed);
                let _ = fs::rename(&path, path.with_extension("json.unreadable"));
                Manifest::default()
            }
        }
    }

    /// Writes a snapshot: its texts, then the manifest, then removes the text
    /// files of tabs no longer in it. Skipped if a newer one was written.
    pub fn save_tabs(&self, snapshot: &Snapshot) -> io::Result<Saved> {
        let mut newest = self
            .newest_tabs_written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if snapshot.number < *newest {
            return Ok(Saved::Stale);
        }
        for (id, text) in &snapshot.texts {
            write_atomically(&self.tab_text_path(*id), text.as_bytes())?;
        }
        let json = serde_json::to_vec_pretty(&snapshot.manifest).map_err(io::Error::other)?;
        write_atomically(&self.manifest_path(), &json)?;
        *newest = snapshot.number;
        if !self.keep_every_tab_text.load(Ordering::Relaxed) {
            self.remove_closed_tab_texts(&snapshot.manifest)?;
        }
        Ok(Saved::Written)
    }

    /// A tab's text, or an empty one if it was never saved.
    pub fn load_tab_text(&self, id: u64) -> String {
        fs::read_to_string(self.tab_text_path(id)).unwrap_or_default()
    }

    /// An id for a new tab: not in `manifest`, and with no text file left
    /// over from a tab that was never listed (after a crash, say).
    pub fn unused_tab_id(&self, manifest: &Manifest) -> u64 {
        let listed = manifest.tabs.iter().map(|tab| tab.id);
        let on_disk = self.tab_text_ids().unwrap_or_default();
        listed.chain(on_disk).map(|id| id + 1).max().unwrap_or(1)
    }

    fn remove_closed_tab_texts(&self, manifest: &Manifest) -> io::Result<()> {
        for id in self.tab_text_ids()? {
            if !manifest.tabs.iter().any(|tab| tab.id == id) {
                fs::remove_file(self.tab_text_path(id))?;
            }
        }
        Ok(())
    }

    /// The ids of the tab text files on disk.
    fn tab_text_ids(&self) -> io::Result<Vec<u64>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(self.folder.join(FOLDER))? {
            let path = entry?.path();
            let id = path
                .extension()
                .filter(|extension| *extension == "sql")
                .and_then(|_| path.file_stem()?.to_str()?.parse::<u64>().ok());
            ids.extend(id);
        }
        Ok(ids)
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
            file: None,
            file_contents: None,
            dirty: false,
        }
    }

    fn snapshot(number: u64, tabs: Vec<SavedTab>, texts: &[(u64, &str)]) -> Snapshot {
        Snapshot {
            number,
            manifest: Manifest {
                tabs,
                active: 0,
                workspace: None,
            },
            texts: texts
                .iter()
                .map(|(id, text)| (*id, text.to_string()))
                .collect(),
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
        let saved = snapshot(1, vec![tab(1, 1), tab(2, 2)], &[(1, "SELECT 1;")]);
        assert_eq!(store.save_tabs(&saved).unwrap(), Saved::Written);
        drop(store);

        let store = Store::open(folder.path()).unwrap();
        assert_eq!(store.load_tabs(), saved.manifest);
        assert_eq!(store.load_tab_text(1), "SELECT 1;");
        assert_eq!(store.load_tab_text(2), "", "a tab never typed in is empty");
    }

    #[test]
    fn closing_a_tab_removes_its_text() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        store
            .save_tabs(&snapshot(
                1,
                vec![tab(1, 1), tab(2, 2)],
                &[(1, "kept"), (2, "closed")],
            ))
            .unwrap();
        store.save_tabs(&snapshot(2, vec![tab(1, 1)], &[])).unwrap();
        assert_eq!(store.load_tab_text(1), "kept");
        assert!(!store.tab_text_path(2).exists());
    }

    #[test]
    fn an_older_snapshot_never_undoes_a_newer_one() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let newer = snapshot(2, vec![tab(1, 1), tab(2, 2)], &[(2, "new tab")]);
        store.save_tabs(&newer).unwrap();
        let older = snapshot(1, vec![tab(1, 1)], &[]);
        assert_eq!(store.save_tabs(&older).unwrap(), Saved::Stale);
        assert_eq!(store.load_tabs(), newer.manifest);
        assert_eq!(store.load_tab_text(2), "new tab");
    }

    #[test]
    fn an_unreadable_manifest_is_set_aside_and_no_text_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        store
            .save_tabs(&snapshot(
                1,
                vec![tab(1, 1), tab(2, 2)],
                &[(1, "one"), (2, "two")],
            ))
            .unwrap();
        fs::write(store.manifest_path(), "{ not json").unwrap();
        drop(store);

        let store = Store::open(folder.path()).unwrap();
        let manifest = store.load_tabs();
        assert_eq!(manifest, Manifest::default());
        assert!(
            store
                .manifest_path()
                .with_extension("json.unreadable")
                .exists()
        );
        let id = store.unused_tab_id(&manifest);
        assert_eq!(id, 3, "new tabs don't take over the old texts");
        store
            .save_tabs(&snapshot(1, vec![tab(id, 1)], &[]))
            .unwrap();
        assert_eq!(store.load_tab_text(1), "one");
        assert_eq!(store.load_tab_text(2), "two");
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
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path()).unwrap();
        let manifest = Manifest {
            tabs: vec![tab(4, 1), tab(2, 2)],
            active: 0,
            workspace: None,
        };
        assert_eq!(store.unused_tab_id(&manifest), 5);
    }
}
