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
//!
//! The window's work is split by subject:
//!
//! - `tabs`: adding, closing, reopening and switching tabs.
//! - `connections`: the saved connections, opening a database, the ⌘N form.
//! - `files`: tabs saved to `.sql` files, and the workspace folder.
//! - `hot_exit`: saving the open tabs as you type, and bringing them back.
//! - `render`: drawing it all.
//!
//! This file holds the window's state, how it's built, and the ways in: the
//! command line, ⌘O and dropping a file.

mod connections;
mod files;
mod hot_exit;
mod render;
mod tabs;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, SqliteConfig};
use sqlview_store::tabs::Manifest;
use sqlview_store::{SavedConnection, Store};

use crate::database::connection::{Connection, KeychainChoice, Password};
use crate::files::tab_files;
use crate::screens::postgres_connect::PostgresConnect;
use crate::screens::query_tab::QueryTab;
use crate::screens::sidebar::{
    CloseWorkspace, OpenConnection, OpenFile, OpenRelation, RemoveConnection, ShowDefinition,
    Sidebar,
};
use crate::screens::welcome::Welcome;
use crate::shell::actions::OpenSqliteFile;
use crate::{database::drivers, shell::theme, shell::trace};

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
    /// How many tab saves were started, to number the next one: the store
    /// drops a save numbered lower than one it has written.
    tab_saves_started: u64,
    /// Likewise for saves of the list of connections.
    connection_saves_started: u64,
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
        Self::subscribe_to_sidebar(&sidebar, window, cx);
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
            tab_saves_started: 0,
            connection_saves_started: 0,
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
        if main.store.is_some() {
            main.open_history_and_schema_cache(cx);
            main.save_on_quit(cx);
        }
        if !main.tabs.is_empty() {
            main.activate(manifest.active.min(main.tabs.len() - 1), window, cx);
        }
        main
    }

    /// Opens the query history and the schema cache, off the UI thread. Once
    /// the cache is open, the connections with tabs can complete from the
    /// schema they had last time.
    fn open_history_and_schema_cache(&self, cx: &mut Context<Self>) {
        let Some(store) = &self.store else {
            return;
        };
        crate::database::query_history::open(store.history_path(), cx);
        let cache_open = crate::database::schema_cache::open(store.schema_cache_path(), cx);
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
    }

    /// Quitting saves everything; so does closing the window, which releases
    /// this view before the app gets to quit.
    fn save_on_quit(&self, cx: &mut Context<Self>) {
        cx.on_app_quit(|this, cx| {
            this.save_now(cx);
            async {}
        })
        .detach();
        cx.on_release(|this, cx| this.save_now(cx)).detach();
    }

    /// What the sidebar asks of the window: open a connection, a table, a
    /// definition or a file, close the workspace, remove a connection.
    fn subscribe_to_sidebar(
        sidebar: &Entity<Sidebar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            sidebar,
            window,
            |this, _, OpenConnection(connection), window, cx| {
                this.open_connection(connection.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(
            sidebar,
            window,
            |this, _, open: &OpenRelation, window, cx| this.open_relation(open, window, cx),
        )
        .detach();
        cx.subscribe_in(
            sidebar,
            window,
            |this, _, shown: &ShowDefinition, window, cx| this.show_definition(shown, window, cx),
        )
        .detach();
        cx.subscribe_in(sidebar, window, |this, _, OpenFile(path), window, cx| {
            this.open_sql_file(path.clone(), window, cx)
        })
        .detach();
        cx.subscribe(sidebar, |this, _, _: &CloseWorkspace, cx| {
            this.workspace = None;
            this.list_workspace_files(cx);
            this.save_soon(cx);
        })
        .detach();
        cx.subscribe_in(
            sidebar,
            window,
            |this, _, RemoveConnection(connection), _, cx| this.remove_connection(connection, cx),
        )
        .detach();
    }

    /// The tab showing, if any.
    pub fn active_tab(&self) -> Option<Entity<QueryTab>> {
        self.tabs.get(self.active).map(|tab| tab.query.clone())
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

    /// Shows a message in the status line of the tab showing.
    fn tell(&self, message: String, cx: &mut Context<Self>) {
        match self.tabs.get(self.active) {
            Some(tab) => tab
                .query
                .update(cx, |query, cx| query.show_note(message, cx)),
            None => eprintln!("{message}"),
        }
    }

    /// Opens a Postgres URL, or else treats `target` as a SQLite file path.
    fn open_target(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        if drivers::is_postgres_url(target) {
            match drivers::parse_postgres_url(target) {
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
        crate::shell::menus::install(cx);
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
