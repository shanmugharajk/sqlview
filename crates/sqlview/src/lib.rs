//! sqlview: a fast, native macOS client for SQLite and Postgres.

pub mod actions;
pub mod assets;
pub mod commit;
pub mod connection;
pub mod drivers;
pub mod export;
pub mod format;
pub mod grid_edits;
pub mod history_panel;
pub mod keychain;
pub mod main_window;
pub mod menus;
pub mod postgres_connect;
pub mod query_history;
pub mod query_tab;
pub mod result_set;
pub mod results_table;
pub mod schema_cache;
pub mod session_worker;
pub mod sidebar;
pub mod sql_completion;
pub mod sql_highlighter;
pub mod tab_files;
pub mod theme;
pub mod trace;
pub mod welcome;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::App;
use sqlview_store::Store;
use sqlview_store::tabs::Manifest;

/// Starts sqlview and runs until the user quits.
///
/// `sqlview path/to/file.db` opens that SQLite file straight away, and
/// `sqlview postgres://…` connects to that server.
pub fn run() {
    trace::start();
    let to_open = std::env::args().nth(1);
    let store = open_store();
    trace::mark("store open");
    let app = gpui_kit::application().with_assets(assets::Assets);
    trace::mark("platform ready");

    app.run(|cx| {
        trace::mark("app launched");
        init(cx);
        theme::follow_system_appearance(cx);
        menus::quit_when_the_window_closes(cx);
        trace::mark("components ready");

        main_window::open(to_open, store, cx);
        cx.activate(true);
    });
}

/// The store and the tabs saved in it, from `$SQLVIEW_HOME` if set (tests and
/// measurements use a folder of their own) or else Application Support.
/// `None` when there's nowhere to save, or another copy of sqlview has the
/// store: tabs then aren't kept this time.
fn open_store() -> Option<(Arc<Store>, Manifest)> {
    let folder = std::env::var_os("SQLVIEW_HOME")
        .map(PathBuf::from)
        .or_else(Store::default_folder)?;
    match Store::open(&folder) {
        Ok(store) => {
            let manifest = store.load_tabs();
            Some((Arc::new(store), manifest))
        }
        Err(error) => {
            eprintln!("sqlview won't keep its tabs this time: {error}");
            None
        }
    }
}

/// Sets up themes, components and key bindings. Call it once, before opening
/// any window.
pub fn init(cx: &mut App) {
    // Our themes go in before gpui-component initializes, so it never scans
    // the installed fonts.
    theme::install(cx);
    gpui_kit::init(cx);
    actions::bind_keys(cx);
}
