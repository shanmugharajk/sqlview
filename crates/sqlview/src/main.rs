//! sqlview: a fast, native macOS client for SQLite and Postgres.

mod actions;
mod main_window;
mod startup_trace;
mod theme;
mod welcome;

fn main() {
    startup_trace::start();
    let app = gpui_kit::application();
    startup_trace::mark("platform ready");

    app.run(|cx| {
        startup_trace::mark("app launched");
        // Our themes go in before gpui-component initializes, so it never
        // scans the installed fonts.
        theme::install(cx);
        gpui_kit::init(cx);
        theme::follow_system_appearance(cx);
        actions::bind_keys(cx);
        startup_trace::mark("components ready");

        main_window::open(cx);
        cx.activate(true);
    });
}
