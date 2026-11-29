//! sqlview: a fast, native macOS client for SQLite and Postgres.
//!
//! The app is grouped by what each part does:
//!
//! - [`shell`]: the app around its windows: actions, icons, menus, themes, traces.
//! - [`screens`]: what's on screen: the main window, tabs, sidebar and forms.
//! - [`results`]: a query's rows: held, shown, edited and exported.
//! - [`editor`]: the SQL editor's completion and highlighting.
//! - [`database`]: sessions on worker threads, drivers, passwords, history, schema cache.
//! - [`files`]: the `.sql` files tabs are saved to, and the workspace folder.

pub mod database;
pub mod editor;
pub mod files;
pub mod results;
pub mod screens;
pub mod shell;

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
    shell::trace::start();
    let to_open = std::env::args().nth(1);
    let store = open_store();
    shell::trace::mark("store open");
    let app = gpui_kit::application().with_assets(shell::assets::Assets);
    shell::trace::mark("platform ready");

    app.run(|cx| {
        shell::trace::mark("app launched");
        init(cx);
        shell::theme::follow_system_appearance(cx);
        shell::menus::quit_when_the_window_closes(cx);
        shell::trace::mark("components ready");

        screens::main_window::open(to_open, store, cx);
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
    shell::theme::install(cx);
    gpui_kit::init(cx);
    shell::actions::bind_keys(cx);
}
