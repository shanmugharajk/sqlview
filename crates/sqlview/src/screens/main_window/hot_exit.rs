//! Hot exit: the open query tabs are saved to the store as you type, and
//! come back as text on the next launch, without connecting. A table's tab
//! isn't kept (it's one click to open again), nor an empty Untitled one.
//!
//! A save runs half a second after typing stops, on a background thread,
//! and writes only the texts that changed. Saves are numbered, so a late
//! one never undoes a newer one. Quitting or closing the window saves now.

use std::path::PathBuf;

use gpui_kit::*;
use sqlview_store::tabs::{Manifest, Saved, SavedTab, TabsSnapshot};

use crate::database::connection::Password;
use crate::files::tab_files::{self, fingerprint};

use super::{Document, MainWindow, SAVE_AFTER, Tab, TabFile, TabView};

impl MainWindow {
    /// Brings back a tab from the last session, as text, on its connection.
    pub(super) fn restore_tab(
        &mut self,
        saved: SavedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A tab with no connection (from before connections were saved) has
        // nothing to run on.
        let Some(saved_connection) = &saved.connection else {
            return;
        };
        let connection = self.connection_for(saved_connection, Password::default(), cx);
        let text = self
            .store
            .as_ref()
            .map(|store| store.load_tab_text(saved.id))
            .unwrap_or_default();
        let query = self.new_query(connection, window, cx);
        query.update(cx, |query, cx| {
            query.restore_text(&text, saved.cursor, window, cx)
        });
        // No file is read here, before the first frame: what the file holds
        // now is checked in the background (`refresh_from_files`).
        let file = saved.file.map(|path| TabFile {
            path,
            contents: saved.file_contents,
            dirty: saved.dirty,
        });
        self.tabs.push(Tab {
            id: saved.id,
            view: TabView::Query(Document {
                untitled: saved.untitled,
                query,
                text_in_store: Some(fingerprint(&text)),
                file,
                writing_file: false,
            }),
        });
    }

    /// After a restart, brings each clean tab saved to a file up to date with
    /// what the file holds now (another program may have changed it), and
    /// learns what the files hold. Runs off the UI thread; a tab with unsaved
    /// changes keeps them, and its next save will notice a changed file.
    pub(super) fn refresh_from_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<(u64, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|tab| Some((tab.id, tab.document()?.file.as_ref()?.path.clone())))
            .collect();
        if files.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    files
                        .into_iter()
                        .filter_map(|(id, path)| Some((id, tab_files::read(&path).ok()?)))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (id, on_disk) in read {
                    let Some(document) = this.document_mut(id) else {
                        continue;
                    };
                    let Some(file) = document.file.as_mut() else {
                        continue;
                    };
                    if file.dirty {
                        // Keep what it last saw: a changed file stops the next save.
                        file.contents = file.contents.or(Some(fingerprint(&on_disk)));
                        continue;
                    }
                    file.contents = Some(fingerprint(&on_disk));
                    if fingerprint(&document.query.read(cx).text(cx)) != fingerprint(&on_disk) {
                        document.text_in_store = None;
                        document.query.update(cx, |query, cx| {
                            let cursor = query.cursor(cx);
                            query.restore_text(&on_disk, cursor, window, cx)
                        });
                    }
                }
                this.save_tabs_soon(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves once typing has stopped for a moment, on a background thread.
    pub(super) fn save_tabs_soon(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.pending_tabs_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(snapshot) = this.update(cx, |this, cx| this.snapshot_tabs(cx)) else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    let saved = store.save_tabs(&snapshot);
                    (saved, snapshot)
                })
                .await;
            let _ = this.update(cx, |this, _| this.note_tabs_saved(saved));
        }));
    }

    /// Saves everything now: sqlview is quitting, or the window closing.
    pub(super) fn save_everything_now(&mut self, cx: &App) {
        self.pending_tabs_save = None;
        if let Some(store) = self.store.clone() {
            let snapshot = self.snapshot_tabs(cx);
            let saved = store.save_tabs(&snapshot);
            self.note_tabs_saved((saved, snapshot));
            // A connection removed a moment ago stays removed.
            self.connection_saves_started += 1;
            let connections = self.saved_connections(cx);
            if let Err(error) = store.save_connections(self.connection_saves_started, &connections)
            {
                eprintln!("sqlview couldn't save its connections: {error}");
            }
        }
    }

    /// What a save writes now: the query tabs worth keeping, and each text
    /// that differs from what was last written.
    pub(super) fn snapshot_tabs(&mut self, cx: &App) -> TabsSnapshot {
        self.tab_saves_started += 1;
        let mut texts = Vec::new();
        let mut tabs = Vec::new();
        let mut active = 0;
        for (index, tab) in self.tabs.iter().enumerate() {
            // The tab showing shows next time, or else the kept one after it.
            if index <= self.active {
                active = tabs.len();
            }
            let Some(document) = tab.document() else {
                continue;
            };
            let query = document.query.read(cx);
            let text = query.text(cx);
            // An empty tab nobody typed in is noise next time.
            if document.file.is_none() && text.is_empty() {
                continue;
            }
            tabs.push(SavedTab {
                id: tab.id,
                untitled: document.untitled,
                connection: Some(query.connection().read(cx).saved().clone()),
                cursor: query.cursor(cx),
                file: document.file.as_ref().map(|file| file.path.clone()),
                file_contents: document.file.as_ref().and_then(|file| file.contents),
                dirty: document.is_dirty(),
            });
            if document.text_in_store != Some(fingerprint(&text)) {
                texts.push((tab.id, text));
            }
        }
        TabsSnapshot {
            number: self.tab_saves_started,
            manifest: Manifest {
                active: active.min(tabs.len().saturating_sub(1)),
                tabs,
                workspace: self.workspace.clone(),
            },
            texts,
        }
    }

    /// The query tab `id`'s document, if that tab is still open.
    pub(super) fn document_mut(&mut self, id: u64) -> Option<&mut Document> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .and_then(Tab::document_mut)
    }

    /// Records which texts are now on disk. A failed save is reported, never
    /// fatal: those texts still differ, so the next save writes them again.
    pub(super) fn note_tabs_saved(
        &mut self,
        (saved, snapshot): (std::io::Result<Saved>, TabsSnapshot),
    ) {
        match saved {
            Ok(Saved::Written) => {
                for (id, text) in &snapshot.texts {
                    if let Some(document) = self.document_mut(*id) {
                        document.text_in_store = Some(fingerprint(text));
                    }
                }
            }
            // A newer snapshot was written instead; it had these texts or newer.
            Ok(Saved::Stale) => {}
            Err(error) => eprintln!("sqlview couldn't save its tabs: {error}"),
        }
    }
}
