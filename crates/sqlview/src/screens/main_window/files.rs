//! Tabs saved to `.sql` files (⌘S, ⌘⇧S, opening one), and the workspace
//! folder whose files the sidebar lists. Files are read and written off
//! the UI thread, and never written over if another program changed them.

use std::path::{Path, PathBuf};

use gpui_kit::*;

use crate::files::tab_files::{self, fingerprint};
use crate::shell::actions::{OpenFolder, SaveFile, SaveFileAs};

use super::{Document, MainWindow, TabFile};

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
            self.tell(
                "Add a connection before opening SQL files: their tabs run on one.".into(),
                cx,
            );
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
                    if let Some(document) = this.tabs[index].document_mut() {
                        document.file = Some(TabFile {
                            contents: Some(fingerprint(&text)),
                            path,
                            dirty: false,
                        });
                        document.text_in_store = None;
                        document
                            .query
                            .update(cx, |query, cx| query.restore_text(&text, 0, window, cx));
                    }
                    this.save_tabs_soon(cx);
                }
                Ok(_) => {}
                Err(error) => this.tell(error, cx),
            });
        })
        .detach();
    }

    /// The tab saved to the file at `path` (a canonical path), if one is.
    pub(super) fn tab_with_file(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.document()
                .and_then(|document| document.file.as_ref())
                .is_some_and(|file| file.path == path)
        })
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
                this.save_tabs_soon(cx);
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

    /// The query tab showing and its document, if a query tab is showing.
    fn active_document(&self) -> Option<(u64, &Document)> {
        let tab = self.tabs.get(self.active)?;
        Some((tab.id, tab.document()?))
    }

    /// ⌘S: saves the tab showing to its file, asking for one the first time.
    pub(super) fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, document)) = self.active_document() else {
            return;
        };
        match document.file.as_ref().map(|file| file.path.clone()) {
            Some(path) => self.write_file(id, path, cx),
            None => self.save_file_as(&SaveFileAs, window, cx),
        }
    }

    /// ⌘⇧S: saves the tab showing to a file the user picks.
    pub(super) fn save_file_as(&mut self, _: &SaveFileAs, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, document)) = self.active_document() else {
            return;
        };
        let folder = match (&document.file, &self.workspace) {
            (Some(file), _) => file.path.parent().map(PathBuf::from).unwrap_or_default(),
            (None, Some(workspace)) => workspace.clone(),
            (None, None) => std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join("Documents"))
                .unwrap_or_default(),
        };
        let name = format!("{}.sql", document.title().trim_end_matches(".sql"));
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
        let in_the_workspace = self
            .workspace
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder));
        let Some(document) = self.document_mut(id) else {
            return;
        };
        // One save at a time, so two can't land out of order.
        if document.writing_file {
            return;
        }
        document.writing_file = true;
        let text = document.query.read(cx).text(cx);
        // Saving over its own file: it must still hold what this tab last saw.
        // Over another file, the save panel has already asked.
        let last_seen = document
            .file
            .as_ref()
            .filter(|file| file.path == path)
            .and_then(|file| file.contents);
        let new_to_the_workspace =
            in_the_workspace && document.file.as_ref().is_none_or(|file| file.path != path);
        cx.spawn(async move |this, cx| {
            let contents = fingerprint(&text);
            let target = path.clone();
            let written = cx
                .background_spawn(async move { tab_files::write(&target, &text, last_seen) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(document) = this.document_mut(id) else {
                    return;
                };
                document.writing_file = false;
                match written {
                    Ok(()) => {
                        // Typing during the save leaves changes still to save.
                        let dirty = fingerprint(&document.query.read(cx).text(cx)) != contents;
                        document.file = Some(TabFile {
                            path,
                            contents: Some(contents),
                            dirty,
                        });
                        if new_to_the_workspace {
                            this.list_workspace_files(cx);
                        }
                        this.save_tabs_soon(cx);
                        cx.notify();
                    }
                    Err(error) => this.tell(error, cx),
                }
            });
        })
        .detach();
    }
}
