//! Tabs saved to `.sql` files (⌘S, ⌘⇧S, opening one), and the workspace
//! folder whose files the sidebar lists. Files are read and written off
//! the UI thread, and never written over if another program changed them.

use std::path::{Path, PathBuf};

use gpui_kit::*;

use crate::files::tab_files::{self, fingerprint};
use crate::shell::actions::{OpenFolder, SaveFile, SaveFileAs};

use super::{MainWindow, TabFile};

impl MainWindow {
    /// Opens a `.sql` file in a tab on the connection showing (or the first
    /// one), or shows its tab if it's open already. The file is read off the
    /// UI thread.
    pub(super) fn open_sql_file(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = tab_files::canonical(&path);
        if let Some(index) = self.tab_with_file(&path) {
            self.activate(index, window, cx);
            return;
        }
        let Some(connection) = self.current_connection(cx) else {
            eprintln!("Add a connection before opening SQL files: their tabs run on one.");
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let reading = path.clone();
            let read = cx
                .background_spawn(async move { tab_files::read(&reading) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(text) if this.tab_with_file(&path).is_none() => {
                    let index = this.add_tab(connection, window, cx);
                    let tab = &mut this.tabs[index];
                    tab.file = Some(TabFile {
                        contents: Some(fingerprint(&text)),
                        path,
                    });
                    tab.saved_text = None;
                    tab.query
                        .update(cx, |query, cx| query.restore_text(&text, 0, window, cx));
                    this.save_soon(cx);
                }
                Ok(_) => {}
                Err(error) => this.tell(error, cx),
            });
        })
        .detach();
    }

    /// The tab saved to the file at `path` (a canonical path), if one is.
    pub(super) fn tab_with_file(&self, path: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.file.as_ref().is_some_and(|file| file.path == path))
    }

    /// ⌘⇧O: picks a folder of `.sql` files to work in.
    pub(super) fn open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.workspace = paths
                    .into_iter()
                    .next()
                    .map(|path| tab_files::canonical(&path));
                this.list_workspace_files(cx);
                this.save_soon(cx);
            });
        })
        .detach();
    }

    /// Lists the workspace's `.sql` files in the sidebar, reading the folder
    /// off the UI thread.
    pub(super) fn list_workspace_files(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.workspace.clone() else {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.set_workspace(None, cx));
            return;
        };
        self.workspace_scans += 1;
        let scan = self.workspace_scans;
        cx.spawn(async move |this, cx| {
            let scanned = folder.clone();
            let files = cx
                .background_spawn(async move { crate::files::workspace::sql_files(&scanned) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Only the newest scan of the folder still open counts.
                if scan == this.workspace_scans && this.workspace.as_ref() == Some(&folder) {
                    this.sidebar.update(cx, |sidebar, cx| {
                        sidebar.set_workspace(Some((folder, files)), cx)
                    });
                }
            });
        })
        .detach();
    }

    /// ⌘S: saves the tab showing to its file, asking for one the first time.
    pub(super) fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        match tab.file.as_ref().map(|file| file.path.clone()) {
            Some(path) => self.write_file(tab.id, path, cx),
            None => self.save_file_as(&SaveFileAs, window, cx),
        }
    }

    /// ⌘⇧S: saves the tab showing to a file the user picks.
    pub(super) fn save_file_as(&mut self, _: &SaveFileAs, _: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let id = tab.id;
        let folder = match (&tab.file, &self.workspace) {
            (Some(file), _) => file.path.parent().map(PathBuf::from).unwrap_or_default(),
            (None, Some(workspace)) => workspace.clone(),
            (None, None) => std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Documents"))
                .unwrap_or_default(),
        };
        let name = format!("{}.sql", tab.title().trim_end_matches(".sql"));
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.write_file(id, path, cx));
        })
        .detach();
    }

    /// Writes tab `id`'s text to `path`, off the UI thread; once written, the
    /// tab is saved to that file. A file changed by another program since
    /// this tab read it isn't written over, nor is one another tab has open.
    pub(super) fn write_file(&mut self, id: u64, path: PathBuf, cx: &mut Context<Self>) {
        let path = tab_files::canonical(&path);
        if self
            .tab_with_file(&path)
            .is_some_and(|index| self.tabs[index].id != id)
        {
            self.tell(
                "That file is open in another tab, so it wasn't saved.".into(),
                cx,
            );
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        // One save at a time, so two can't land out of order.
        if tab.saving {
            return;
        }
        tab.saving = true;
        let text = tab.query.read(cx).text(cx);
        // Saving over its own file: it must still hold what this tab last saw.
        // Over another file, the save panel has already asked.
        let last_seen = tab
            .file
            .as_ref()
            .filter(|file| file.path == path)
            .and_then(|file| file.contents);
        let new_to_the_workspace = self
            .workspace
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder))
            && tab.file.as_ref().is_none_or(|file| file.path != path);
        cx.spawn(async move |this, cx| {
            let contents = fingerprint(&text);
            let target = path.clone();
            let written = cx
                .background_spawn(async move { tab_files::write(&target, &text, last_seen) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                tab.saving = false;
                match written {
                    Ok(()) => {
                        tab.file = Some(TabFile {
                            path,
                            contents: Some(contents),
                        });
                        // Typing during the save leaves changes still to save.
                        tab.dirty = fingerprint(&tab.query.read(cx).text(cx)) != contents;
                        if new_to_the_workspace {
                            this.list_workspace_files(cx);
                        }
                        this.save_soon(cx);
                        cx.notify();
                    }
                    Err(error) => this.tell(error, cx),
                }
            });
        })
        .detach();
    }
}
