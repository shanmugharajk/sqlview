//! sqlview: a fast, native macOS client for SQLite and Postgres.

pub mod actions;
pub mod database_view;
pub mod drivers;
pub mod format;
pub mod keychain;
pub mod main_window;
pub mod menus;
pub mod postgres_connect;
pub mod result_set;
pub mod results_table;
pub mod session_worker;
pub mod sidebar;
pub mod sql_completion;
pub mod sql_highlighter;
pub mod theme;
pub mod trace;
pub mod welcome;

use gpui_kit::App;

/// Starts sqlview and runs until the user quits.
///
/// `sqlview path/to/file.db` opens that SQLite file straight away, and
/// `sqlview postgres://…` connects to that server.
pub fn run() {
    trace::start();
    let to_open = std::env::args().nth(1);
    // The icons gpui-component draws (chevrons, play, folders) come from here.
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    trace::mark("platform ready");

    app.run(|cx| {
        trace::mark("app launched");
        init(cx);
        theme::follow_system_appearance(cx);
        menus::quit_when_the_window_closes(cx);
        trace::mark("components ready");

        main_window::open(to_open, cx);
        cx.activate(true);
    });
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
