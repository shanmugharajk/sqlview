//! sqlview: a fast, native macOS client for SQLite and Postgres.

pub mod actions;
pub mod database_view;
pub mod drivers;
pub mod main_window;
pub mod result_set;
pub mod results_table;
pub mod session_worker;
pub mod sql_highlighter;
pub mod startup_trace;
pub mod theme;
pub mod welcome;

use gpui_kit::App;

/// Starts sqlview and runs until the user quits.
pub fn run() {
    startup_trace::start();
    let app = gpui_kit::application();
    startup_trace::mark("platform ready");

    app.run(|cx| {
        startup_trace::mark("app launched");
        init(cx);
        theme::follow_system_appearance(cx);
        startup_trace::mark("components ready");

        main_window::open(cx);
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
