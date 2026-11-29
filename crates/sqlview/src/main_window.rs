//! The main window: the saved connections on the left, and a strip of tabs,
//! VS Code style, each a SQL file attached to one of them.
//!
//! Nothing connects on its own. Clicking a connection opens it; a tab opens
//! its session on its first run. The welcome screen shows only while there
//! are no saved connections.
//!
//! Tabs survive quitting ("hot exit"): each tab's text is saved half a second
//! after typing stops, and everything is saved on quit or when the window
//! closes. They come back as text, without connecting.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, SqliteConfig};
use sqlview_store::tabs::{Manifest, Saved, SavedTab, TabsSnapshot, next_untitled_number};
use sqlview_store::{SavedConnection, Store};

use crate::actions::{
    CloseTab, ConnectToPostgres, NewTab, NextTab, OpenFolder, OpenSqliteFile, PreviousTab,
    ReopenClosedTab, SaveFile, SaveFileAs,
};
use crate::connection::{Connection, KeychainChoice, Password};
use crate::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::query_tab::{Edited, QueryTab};
use crate::sidebar::{
    CloseWorkspace, OpenConnection, OpenFile, OpenRelation, RemoveConnection, ShowDefinition,
    Sidebar,
};
use crate::tab_files::{self, fingerprint};
use crate::welcome::Welcome;
use crate::{theme, trace};

/// Where the macOS traffic lights sit, matching our title bar height.
const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(14.));
const TAB_STRIP_HEIGHT: Pixels = px(40.);
/// Room on the left of the tab strip for the traffic lights.
const TRAFFIC_LIGHTS_WIDTH: Pixels = px(78.);
const SIDEBAR_WIDTH: Pixels = px(240.);
/// How long after the last keystroke a tab is saved.
const SAVE_AFTER: Duration = Duration::from_millis(500);
/// How many closed tabs ⌘⇧T can bring back.
const CLOSED_TABS_KEPT: usize = 20;

pub struct MainWindow {
    /// The saved connections, in the order they were added.
    connections: Vec<Entity<Connection>>,
    sidebar: Entity<Sidebar>,
    tabs: Vec<Tab>,
    /// The index of the tab showing, when there are tabs.
    active: usize,
    /// The ⌘N form, while it's showing in place of the tabs.
    postgres_form: Option<(Entity<PostgresConnect>, Subscription)>,
    welcome: Entity<Welcome>,
    /// Holds keyboard focus when no field does (the welcome screen), so
    /// shortcuts like ⌘O and ⌘N always have somewhere to go.
    focus_handle: FocusHandle,
    /// Where tabs and connections are saved; `None` when they aren't (in
    /// tests, or when another copy of sqlview has the store).
    store: Option<Arc<Store>>,
    /// The id the next new tab gets.
    next_id: u64,
    /// The save waiting for typing to stop. Replacing it cancels it.
    pending_save: Option<Task<()>>,
    /// How many saves were started, to number the next one.
    saves_started: u64,
    /// Tabs closed this session, the latest last, for ⌘⇧T to bring back.
    closed: Vec<ClosedTab>,
    /// The workspace folder, whose `.sql` files the sidebar lists.
    workspace: Option<PathBuf>,
    /// How many times the workspace was scanned, so a late scan is ignored.
    workspace_scans: u64,
}

/// One tab: Untitled-N, a SQL file attached to a connection.
struct Tab {
    /// Names the tab's saved text.
    id: u64,
    untitled: u32,
    query: Entity<QueryTab>,
    /// A fingerprint of the text as last written to disk. Set only once a
    /// write succeeds, so a save that was cancelled or failed is tried again.
    saved_text: Option<u64>,
    /// The `.sql` file it's saved to (⌘S), if any.
    file: Option<TabFile>,
    /// Whether it changed since it was last saved to its file.
    dirty: bool,
    /// Whether a save to its file is under way.
    saving: bool,
}

/// The `.sql` file a tab is saved to.
#[derive(Clone)]
struct TabFile {
    /// Its canonical path.
    path: PathBuf,
    /// A fingerprint of what sqlview last read from or wrote to the file;
    /// `None` when that's not known.
    contents: Option<u64>,
}

impl Tab {
    /// The file's name, or Untitled-N.
    fn title(&self) -> String {
        match &self.file {
            Some(file) => file
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            None => format!("Untitled-{}", self.untitled),
        }
    }
}

/// A closed tab's connection, text and place, enough to bring it back. It
/// keeps the connection as saved, not the live one, so a closed tab never
/// keeps a removed connection connected.
struct ClosedTab {
    index: usize,
    connection: SavedConnection,
    password: Password,
    text: String,
    cursor: usize,
    file: Option<TabFile>,
}

impl MainWindow {
    /// A window with no connections and no tabs, that saves nothing.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::restore(None, Manifest::default(), window, cx)
    }

    /// A window with the connections saved in `store` and the tabs in
    /// `manifest`, each as text: nothing connects.
    pub fn restore(
        store: Option<Arc<Store>>,
        manifest: Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        finish_setup_after_first_frame(window);
        let sidebar = cx.new(|cx| Sidebar::new(window, cx));
        cx.subscribe_in(
            &sidebar,
            window,
            |this, _, OpenConnection(connection), window, cx| {
                this.open_connection(connection.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(
            &sidebar,
            window,
            |this, _, open: &OpenRelation, window, cx| this.open_relation(open, window, cx),
        )
        .detach();
        cx.subscribe_in(
            &sidebar,
            window,
            |this, _, shown: &ShowDefinition, window, cx| this.show_definition(shown, window, cx),
        )
        .detach();
        cx.subscribe_in(&sidebar, window, |this, _, OpenFile(path), window, cx| {
            this.open_sql_file(path.clone(), window, cx)
        })
        .detach();
        cx.subscribe(&sidebar, |this, _, _: &CloseWorkspace, cx| {
            this.workspace = None;
            this.list_workspace_files(cx);
            this.save_soon(cx);
        })
        .detach();
        cx.subscribe_in(
            &sidebar,
            window,
            |this, _, RemoveConnection(connection), _, cx| this.remove_connection(connection, cx),
        )
        .detach();
        let next_id = match &store {
            Some(store) => store.unused_tab_id(&manifest),
            None => 1,
        };
        let mut main = Self {
            connections: Vec::new(),
            sidebar,
            tabs: Vec::new(),
            active: 0,
            postgres_form: None,
            welcome: cx.new(|_| Welcome),
            focus_handle,
            store,
            next_id,
            pending_save: None,
            saves_started: 0,
            closed: Vec::new(),
            workspace: None,
            workspace_scans: 0,
        };
        let saved_connections = main
            .store
            .as_ref()
            .map(|store| store.load_connections())
            .unwrap_or_default();
        for saved in saved_connections {
            main.connection_for(&saved, Password::default(), cx);
        }
        for saved in manifest.tabs {
            main.restore_tab(saved, window, cx);
        }
        // Shown, not saved: nothing changed, and a list that couldn't be read
        // must not be written over.
        main.show_connections(cx);
        main.workspace = manifest.workspace;
        main.list_workspace_files(cx);
        main.refresh_from_files(window, cx);
        if let Some(store) = &main.store {
            crate::query_history::open(store.history_path(), cx);
            // Once the schema cache is open, the connections with tabs can
            // complete from the schema they had last time.
            let cache_open = crate::schema_cache::open(store.schema_cache_path(), cx);
            cx.spawn(async move |this, cx| {
                cache_open.await;
                let _ = this.update(cx, |this, cx| {
                    let with_tabs: Vec<Entity<Connection>> = this
                        .tabs
                        .iter()
                        .map(|tab| tab.query.read(cx).connection().clone())
                        .collect();
                    for connection in with_tabs {
                        connection.update(cx, |connection, cx| connection.load_cached_schema(cx));
                    }
                });
            })
            .detach();
            // Quitting saves everything; so does closing the window, which
            // releases this view before the app gets to quit.
            cx.on_app_quit(|this, cx| {
                this.save_now(cx);
                async {}
            })
            .detach();
            cx.on_release(|this, cx| this.save_now(cx)).detach();
        }
        if !main.tabs.is_empty() {
            main.activate(manifest.active.min(main.tabs.len() - 1), window, cx);
        }
        main
    }

    /// The tab showing, if any.
    pub fn active_tab(&self) -> Option<Entity<QueryTab>> {
        self.tabs.get(self.active).map(|tab| tab.query.clone())
    }

    /// Brings back a tab from the last session, as text, on its connection.
    fn restore_tab(&mut self, saved: SavedTab, window: &mut Window, cx: &mut Context<Self>) {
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
        });
        self.tabs.push(Tab {
            id: saved.id,
            untitled: saved.untitled,
            query,
            saved_text: Some(fingerprint(&text)),
            file,
            dirty: saved.dirty,
            saving: false,
        });
    }

    /// After a restart, brings each clean tab saved to a file up to date with
    /// what the file holds now (another program may have changed it), and
    /// learns what the files hold. Runs off the UI thread; a tab with unsaved
    /// changes keeps them, and its next save will notice a changed file.
    fn refresh_from_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<(u64, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|tab| Some((tab.id, tab.file.as_ref()?.path.clone())))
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
                    let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                        continue;
                    };
                    let Some(file) = tab.file.as_mut() else {
                        continue;
                    };
                    if tab.dirty {
                        // Keep what it last saw: a changed file stops the next save.
                        file.contents = file.contents.or(Some(fingerprint(&on_disk)));
                        continue;
                    }
                    file.contents = Some(fingerprint(&on_disk));
                    if fingerprint(&tab.query.read(cx).text(cx)) != fingerprint(&on_disk) {
                        tab.saved_text = None;
                        tab.query.update(cx, |query, cx| {
                            let cursor = query.cursor(cx);
                            query.restore_text(&on_disk, cursor, window, cx)
                        });
                    }
                }
                this.save_soon(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The saved connection matching `saved`, added to the list (and saved)
    /// if it's new. One already listed is returned as it is.
    fn connection_for(
        &mut self,
        saved: &SavedConnection,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Entity<Connection> {
        if let Some(known) = self.find_connection(saved, cx) {
            return known;
        }
        let connection = cx.new(|cx| {
            let mut connection = Connection::new(saved.clone(), password);
            connection.load_cached_schema(cx);
            connection
        });
        self.connections.push(connection.clone());
        connection
    }

    fn find_connection(&self, saved: &SavedConnection, cx: &App) -> Option<Entity<Connection>> {
        let key = saved.key();
        self.connections
            .iter()
            .find(|connection| connection.read(cx).saved().key() == key)
            .cloned()
    }

    /// Shows the connections in the sidebar, with which ones have tabs.
    fn show_connections(&mut self, cx: &mut Context<Self>) {
        let connections = self.connections.clone();
        let with_tabs = self
            .tabs
            .iter()
            .map(|tab| tab.query.read(cx).connection().read(cx).saved().key())
            .collect();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_connections(connections, with_tabs, cx)
        });
    }

    /// The connections as saved, in order.
    fn saved_connections(&self, cx: &App) -> Vec<SavedConnection> {
        self.connections
            .iter()
            .map(|connection| connection.read(cx).saved().clone())
            .collect()
    }

    /// Saves the list of connections after a change, in the background.
    fn save_connections(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.saves_started += 1;
        let number = self.saves_started;
        let saved = self.saved_connections(cx);
        cx.background_spawn(async move {
            if let Err(error) = store.save_connections(number, &saved) {
                eprintln!("sqlview couldn't save its connections: {error}");
            }
        })
        .detach();
    }

    /// A query tab on `connection` whose edits get saved.
    fn new_query(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<QueryTab> {
        let query = cx.new(|cx| QueryTab::new(connection, window, cx));
        cx.subscribe(&query, |this, query, _: &Edited, cx| {
            // A tab saved to a file now has changes the file doesn't.
            let edited = this.tabs.iter_mut().find(|tab| tab.query == query);
            if let Some(tab) = edited
                && tab.file.is_some()
                && !tab.dirty
            {
                tab.dirty = true;
                cx.notify();
            }
            this.save_soon(cx);
        })
        .detach();
        query
    }

    /// Adds a new, empty tab on `connection` after the one showing, and shows it.
    fn add_tab(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let query = self.new_query(connection, window, cx);
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        let id = self.next_id;
        self.next_id += 1;
        let index = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.tabs.insert(
            index,
            Tab {
                id,
                untitled,
                query,
                // A new tab is empty, which is how a tab with no file reads.
                saved_text: Some(fingerprint("")),
                file: None,
                dirty: false,
                saving: false,
            },
        );
        self.activate(index, window, cx);
        index
    }

    /// The connection of the tab showing, or else the first one saved.
    fn current_connection(&self, cx: &App) -> Option<Entity<Connection>> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.query.read(cx).connection().clone())
            .or_else(|| self.connections.first().cloned())
    }

    /// The first tab on `connection`.
    fn tab_on(&self, connection: &Entity<Connection>, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.query.read(cx).connection() == connection)
    }

    /// The user clicked a connection: open it, and give it a tab if it has none.
    fn open_connection(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        connection.update(cx, |connection, cx| connection.open(cx));
        if self.tab_on(&connection, cx).is_none() {
            self.add_tab(connection, window, cx);
        }
    }

    /// Removes a saved connection, and forgets its saved password. Only one
    /// with no tabs open can be removed (the sidebar's menu says so), so no
    /// SQL is ever lost to it.
    fn remove_connection(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        if self.tab_on(connection, cx).is_some() {
            return;
        }
        if let ConnectionConfig::Postgres(postgres) = connection.read(cx).config().clone() {
            std::thread::spawn(move || crate::keychain::forget_password(&postgres));
        }
        self.connections.retain(|known| known != connection);
        self.show_connections(cx);
        self.save_connections(cx);
        cx.notify();
    }

    /// Opens a new tab on the connection holding a definition, to read it
    /// or adapt it.
    fn show_definition(
        &mut self,
        shown: &ShowDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_tab(shown.connection.clone(), window, cx);
        if let Some(tab) = self.tabs.get(self.active) {
            let sql = shown.sql.trim_end().to_string();
            tab.query
                .update(cx, |query, cx| query.restore_text(&sql, 0, window, cx));
        }
    }

    /// The user picked a table in the sidebar: show its rows in a tab on its
    /// connection, the one showing if it's on it.
    fn open_relation(&mut self, open: &OpenRelation, window: &mut Window, cx: &mut Context<Self>) {
        let showing_it = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.query.read(cx).connection() == &open.connection);
        if !showing_it {
            match self.tab_on(&open.connection, cx) {
                Some(index) => self.activate(index, window, cx),
                None => {
                    self.add_tab(open.connection.clone(), window, cx);
                }
            }
        }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.query.update(cx, |query, cx| {
                query.open_relation(open.namespace, open.relation, cx);
                // Keep the cursor in the editor, ready to type.
                query.focus_editor(window, cx);
            });
        }
    }

    /// ⌘T: a new tab beside this one, on the same connection.
    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(connection) = self.current_connection(cx) {
            self.add_tab(connection, window, cx);
        }
    }

    /// ⌘W: closes the tab showing.
    fn close_active_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.close_tab(self.active, window, cx);
        }
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A click can arrive for a tab an earlier click already closed.
        if index >= self.tabs.len() {
            return;
        }
        // Closing would lose the grid's staged edits: they come first.
        if self.tabs[index].query.read(cx).has_staged_edits(cx) {
            self.activate(index, window, cx);
            self.tell(
                "Commit (⌘S) or discard the staged changes before closing.".into(),
                cx,
            );
            return;
        }
        let tab = self.tabs.remove(index);
        let query = tab.query.read(cx);
        let connection = query.connection().read(cx);
        if self.closed.len() == CLOSED_TABS_KEPT {
            self.closed.remove(0);
        }
        self.closed.push(ClosedTab {
            index,
            connection: connection.saved().clone(),
            password: connection.password_for_a_tab(),
            text: query.text(cx),
            cursor: query.cursor(cx),
            file: tab.file.clone(),
        });
        if self.tabs.is_empty() {
            self.active = 0;
            window.focus(&self.focus_handle, cx);
            self.show_connections(cx);
            self.save_soon(cx);
            cx.notify();
            return;
        }
        // Stay on the same tab if it was another one that closed.
        let active = if index < self.active || self.active >= self.tabs.len() {
            self.active - 1
        } else {
            self.active
        };
        self.activate(active, window, cx);
    }

    /// ⌘⇧T: brings back the tab closed last, with its text, where it was.
    fn reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self.closed.pop() else {
            return;
        };
        // Its connection may have been removed since: put it back.
        let known = self.connections.len();
        let connection = self.connection_for(&closed.connection, closed.password, cx);
        if self.connections.len() != known {
            self.save_connections(cx);
        }
        let query = self.new_query(connection, window, cx);
        query.update(cx, |query, cx| {
            query.restore_text(&closed.text, closed.cursor, window, cx)
        });
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        let index = closed.index.min(self.tabs.len());
        let id = self.next_id;
        self.next_id += 1;
        // Its text isn't in the store any more: the next save writes it.
        let dirty = closed
            .file
            .as_ref()
            .is_some_and(|file| file.contents != Some(fingerprint(&closed.text)));
        self.tabs.insert(
            index,
            Tab {
                id,
                untitled,
                query,
                saved_text: None,
                file: closed.file,
                dirty,
                saving: false,
            },
        );
        self.activate(index, window, cx);
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len(), window, cx);
        }
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        if count > 0 {
            self.activate((self.active + count - 1) % count, window, cx);
        }
    }

    /// Shows tab `index` with the cursor in its editor.
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.postgres_form = None;
        // Tabs may have come or gone: the sidebar shows which connections have some.
        self.show_connections(cx);
        if let Some(tab) = self.tabs.get(index) {
            tab.query
                .update(cx, |query, cx| query.focus_editor(window, cx));
        }
        self.save_soon(cx);
        cx.notify();
    }

    /// ⌘O: asks for a SQLite file, then opens it.
    fn open_sqlite_file(
        &mut self,
        _: &OpenSqliteFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.open_path(path, window, cx));
            }
        })
        .detach();
    }

    fn open_dropped_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = paths.paths().first() {
            self.open_path(path.clone(), window, cx);
        }
    }

    /// Opens a folder as the workspace, a `.sql` file in a tab, or else a
    /// SQLite database.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The full path, so a restored tab and its history find the file
        // whatever folder sqlview starts in next time.
        let path = tab_files::canonical(&path);
        if path.is_dir() {
            self.workspace = Some(path);
            self.list_workspace_files(cx);
            self.save_soon(cx);
            return;
        }
        if tab_files::is_sql_file(&path) {
            self.open_sql_file(path, window, cx);
            return;
        }
        let config = ConnectionConfig::Sqlite(SqliteConfig {
            path,
            read_only: false,
        });
        self.open_database(config, Password::default(), window, cx);
    }

    /// Opens a `.sql` file in a tab on the connection showing (or the first
    /// one), or shows its tab if it's open already. The file is read off the
    /// UI thread.
    fn open_sql_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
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
    fn tab_with_file(&self, path: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.file.as_ref().is_some_and(|file| file.path == path))
    }

    /// Shows a message in the status line of the tab showing.
    fn tell(&self, message: String, cx: &mut Context<Self>) {
        match self.tabs.get(self.active) {
            Some(tab) => tab
                .query
                .update(cx, |query, cx| query.show_note(message, cx)),
            None => eprintln!("{message}"),
        }
    }

    /// ⌘⇧O: picks a folder of `.sql` files to work in.
    fn open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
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
    fn list_workspace_files(&mut self, cx: &mut Context<Self>) {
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
                .background_spawn(async move { crate::workspace::sql_files(&scanned) })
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
    fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        match tab.file.as_ref().map(|file| file.path.clone()) {
            Some(path) => self.write_file(tab.id, path, cx),
            None => self.save_file_as(&SaveFileAs, window, cx),
        }
    }

    /// ⌘⇧S: saves the tab showing to a file the user picks.
    fn save_file_as(&mut self, _: &SaveFileAs, _: &mut Window, cx: &mut Context<Self>) {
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
    fn write_file(&mut self, id: u64, path: PathBuf, cx: &mut Context<Self>) {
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

    /// Opens a Postgres URL, or else treats `target` as a SQLite file path.
    fn open_target(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        if target.starts_with("postgres://") || target.starts_with("postgresql://") {
            match sqlview_postgres::parse_url(target) {
                Ok((config, password)) => {
                    let password = Password {
                        typed: password,
                        keychain: KeychainChoice::Untouched,
                    };
                    self.open_database(ConnectionConfig::Postgres(config), password, window, cx);
                }
                Err(error) => eprintln!("{error}"),
            }
        } else {
            self.open_path(PathBuf::from(target), window, cx);
        }
    }

    /// Opens `target` once the window has settled, for the connect trace.
    fn open_target_after_settling(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(trace::SETTLE_BEFORE_CONNECTING)
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.open_target(&target, window, cx));
        })
        .detach();
    }

    /// ⌘N: shows the form for a new Postgres connection.
    fn show_postgres_form(
        &mut self,
        _: &ConnectToPostgres,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.postgres_form.is_some() {
            return;
        }
        let form = cx.new(|cx| PostgresConnect::new(window, cx));
        let subscription =
            cx.subscribe_in(&form, window, |this, _, event, window, cx| match event {
                ConnectEvent::Connect {
                    config,
                    password,
                    remember_password,
                } => {
                    let password = Password {
                        typed: password.clone(),
                        keychain: if *remember_password {
                            KeychainChoice::Remember
                        } else {
                            KeychainChoice::Forget
                        },
                    };
                    this.open_database(
                        ConnectionConfig::Postgres(config.clone()),
                        password,
                        window,
                        cx,
                    );
                }
                ConnectEvent::Cancel => this.leave_postgres_form(window, cx),
            });
        self.postgres_form = Some((form, subscription));
        cx.notify();
    }

    /// Cancel on the Postgres form: back to the tab that was showing.
    fn leave_postgres_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.postgres_form = None;
        match self.tabs.get(self.active) {
            Some(tab) => tab
                .query
                .update(cx, |query, cx| query.focus_editor(window, cx)),
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    /// Saves the connection (or finds it saved), opens it, and shows a tab on
    /// it: its first tab, or a new one.
    fn open_database(
        &mut self,
        config: ConnectionConfig,
        password: Password,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.postgres_form = None;
        // What the user just entered wins over what was saved for it.
        let saved = SavedConnection::from(&config);
        let connection = match self.find_connection(&saved, cx) {
            Some(known) => {
                known.update(cx, |known, cx| known.reconfigure(saved, password, cx));
                known
            }
            None => {
                let connection = self.connection_for(&saved, password, cx);
                self.show_connections(cx);
                connection
            }
        };
        self.save_connections(cx);
        connection.update(cx, |connection, cx| connection.open(cx));
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.expand(&connection, cx));
        match self.tab_on(&connection, cx) {
            Some(index) => self.activate(index, window, cx),
            None => {
                self.add_tab(connection, window, cx);
            }
        }
    }

    /// Saves once typing has stopped for a moment, on a background thread.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.pending_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(snapshot) = this.update(cx, |this, cx| this.take_snapshot(cx)) else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    let saved = store.save_tabs(&snapshot);
                    (saved, snapshot)
                })
                .await;
            let _ = this.update(cx, |this, _| this.note_saved(saved));
        }));
    }

    /// Saves everything now: sqlview is quitting, or the window closing.
    fn save_now(&mut self, cx: &App) {
        self.pending_save = None;
        if let Some(store) = self.store.clone() {
            let snapshot = self.take_snapshot(cx);
            let saved = store.save_tabs(&snapshot);
            self.note_saved((saved, snapshot));
            // A connection removed a moment ago stays removed.
            self.saves_started += 1;
            let connections = self.saved_connections(cx);
            if let Err(error) = store.save_connections(self.saves_started, &connections) {
                eprintln!("sqlview couldn't save its connections: {error}");
            }
        }
    }

    /// What a save writes now: the list of tabs, and each text that differs
    /// from what was last written.
    fn take_snapshot(&mut self, cx: &App) -> TabsSnapshot {
        self.saves_started += 1;
        let mut texts = Vec::new();
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let query = tab.query.read(cx);
                let text = query.text(cx);
                let saved = SavedTab {
                    id: tab.id,
                    untitled: tab.untitled,
                    connection: Some(query.connection().read(cx).saved().clone()),
                    cursor: query.cursor(cx),
                    file: tab.file.as_ref().map(|file| file.path.clone()),
                    file_contents: tab.file.as_ref().and_then(|file| file.contents),
                    dirty: tab.dirty,
                };
                if tab.saved_text != Some(fingerprint(&text)) {
                    texts.push((tab.id, text));
                }
                saved
            })
            .collect();
        TabsSnapshot {
            number: self.saves_started,
            manifest: Manifest {
                tabs,
                active: self.active,
                workspace: self.workspace.clone(),
            },
            texts,
        }
    }

    /// Records which texts are now on disk. A failed save is reported, never
    /// fatal: those texts still differ, so the next save writes them again.
    fn note_saved(&mut self, (saved, snapshot): (std::io::Result<Saved>, TabsSnapshot)) {
        match saved {
            Ok(Saved::Written) => {
                for (id, text) in &snapshot.texts {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == *id) {
                        tab.saved_text = Some(fingerprint(text));
                    }
                }
            }
            // A newer snapshot was written instead; it had these texts or newer.
            Ok(Saved::Stale) => {}
            Err(error) => eprintln!("sqlview couldn't save its tabs: {error}"),
        }
    }
}

/// Opens the main window with the connections and tabs saved in `store`.
/// `to_open`, a SQLite file path or a Postgres URL, is opened straight away.
pub fn open(to_open: Option<String>, store: Option<(Arc<Store>, Manifest)>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1080.), px(720.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("sqlview".into()),
            appears_transparent: true,
            traffic_light_position: Some(TRAFFIC_LIGHTS),
        }),
        window_min_size: Some(size(px(640.), px(420.))),
        ..Default::default()
    };

    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        theme::observe_appearance_changes(window);
        trace::quit_after_first_frame(window);
        cx.new(|cx| {
            let (store, manifest) = store.unzip();
            let mut main = MainWindow::restore(store, manifest.unwrap_or_default(), window, cx);
            if let Some(target) = to_open {
                if trace::is_tracing_connect() {
                    main.open_target_after_settling(target, window, cx);
                } else {
                    main.open_target(&target, window, cx);
                }
            }
            main
        })
    });
    if let Err(error) = opened {
        eprintln!("sqlview could not open its window: {error:#}");
        cx.quit();
        return;
    }
    trace::mark("window open");
}

/// Work nobody needs before the window appears, done right after its first
/// frame: the menu bar, and the fonts the database screen uses but the welcome
/// screen doesn't (loading a font costs a few milliseconds).
fn finish_setup_after_first_frame(window: &Window) {
    window.on_next_frame(|window, cx| {
        crate::menus::install(cx);
        let theme = cx.theme();
        let fonts = [
            font(theme.mono_font_family.clone()),
            font(theme.font_family.clone()).bold(),
        ];
        for font in fonts {
            window.text_system().resolve_font(&font);
        }
    });
}

impl MainWindow {
    /// The title bar: the traffic lights, then one tab per Untitled-N, then +.
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> Div {
        // Worked out once per frame, not once per tab.
        let first_connection = self
            .tabs
            .first()
            .map(|tab| tab.query.read(cx).connection().clone());
        let one_connection = self
            .tabs
            .iter()
            .all(|tab| Some(tab.query.read(cx).connection()) == first_connection.as_ref());
        let tabs: Vec<Stateful<Div>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(index, tab, one_connection, cx))
            .collect();
        let has_connections = !self.connections.is_empty();
        let theme = cx.theme();
        div()
            .h(TAB_STRIP_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(TRAFFIC_LIGHTS_WIDTH)
            .pr(px(10.))
            .bg(theme.sidebar)
            // An empty strip (the welcome screen) needs no line under it.
            .when(has_connections, |strip| {
                strip.border_b_1().border_color(theme.border)
            })
            .window_control_area(WindowControlArea::Drag)
            .children(tabs)
            .when(has_connections, |strip| {
                strip.child(
                    Button::new("new-tab")
                        .icon(IconName::Plus)
                        .ghost()
                        .xsmall()
                        .tooltip_with_action("New Tab", &NewTab, None)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx)),
                        ),
                )
            })
    }

    fn render_tab(
        &self,
        index: usize,
        tab: &Tab,
        one_connection: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_active = index == self.active && self.postgres_form.is_none();
        // The connection's name only says something when tabs are on different ones.
        let connection_name =
            (!one_connection).then(|| tab.query.read(cx).connection().read(cx).name());
        let theme = cx.theme();
        // The close button shows on the tab showing and on hover. A tab with
        // unsaved changes shows a dot in its place instead, as editors do.
        let close = Button::new(("close-tab", index))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tab(index, window, cx)
            }));
        let slot = div()
            .flex_none()
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center();
        let close_slot = if tab.dirty {
            slot.child(
                div()
                    .group_hover("tab", |style| style.invisible())
                    .size(px(7.))
                    .rounded_full()
                    .bg(theme.foreground.opacity(0.6)),
            )
            .child(
                div()
                    .absolute()
                    .invisible()
                    .group_hover("tab", |style| style.visible())
                    .child(close),
            )
        } else {
            slot.child(
                div()
                    .when(!is_active, |button| {
                        button
                            .invisible()
                            .group_hover("tab", |style| style.visible())
                    })
                    .child(close),
            )
        };
        div()
            .id(("tab", index))
            .group("tab")
            .h(px(28.))
            .min_w(px(0.))
            .max_w(px(220.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .when(is_active, |tab| {
                tab.bg(theme.background).text_color(theme.foreground)
            })
            .when(!is_active, |tab| {
                tab.text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.background.opacity(0.5)))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .child(div().flex_none().child(tab.title()))
            .children(connection_name.map(|name| {
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(name)
            }))
            .child(close_slot)
    }

    /// What shows beside the sidebar: the tab showing, or a hint.
    fn render_tab_area(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(tab) = self.tabs.get(self.active) {
            return tab.query.clone().into_any_element();
        }
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child("Pick a connection on the left to open a tab on it.")
            .into_any_element()
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_strip = self.render_tab_strip(cx);
        let content: AnyElement = if let Some((form, _)) = &self.postgres_form {
            form.clone().into_any_element()
        } else if self.connections.is_empty() {
            self.welcome.clone().into_any_element()
        } else {
            let tab_area = self.render_tab_area(cx);
            div()
                .size_full()
                .flex()
                .child(
                    div().w(SIDEBAR_WIDTH).flex_none().h_full().child(
                        self.sidebar
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
                .child(div().flex_1().min_w_0().h_full().child(tab_area))
                .into_any_element()
        };
        let holds_focus = self.tabs.is_empty() && self.postgres_form.is_none();
        let theme = cx.theme();
        let drop_highlight = theme.drop_target;
        div()
            // Only screens with no field of their own hold focus at the root;
            // elsewhere a click must never pull focus off the editor.
            .when(holds_focus, |root| root.track_focus(&self.focus_handle))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::open_sqlite_file))
            .on_action(cx.listener(Self::show_postgres_form))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::save_file_as))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_drop(cx.listener(Self::open_dropped_paths))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_highlight))
            .child(tab_strip)
            .child(div().flex_1().min_h_0().child(content))
    }
}
