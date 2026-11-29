//! The macOS menu bar.

use gpui_kit::{App, Menu, MenuItem};

use crate::shell::actions::{
    CloseTab, ConnectToPostgres, NewTab, OpenFolder, OpenSqliteFile, Quit, ReopenClosedTab,
    SaveFile, SaveFileAs,
};

pub fn install(cx: &mut App) {
    cx.set_menus([
        Menu::new("sqlview").items([MenuItem::action("Quit sqlview", Quit)]),
        Menu::new("File").items([
            MenuItem::action("New Tab", NewTab),
            MenuItem::action("Open…", OpenSqliteFile),
            MenuItem::action("Open Folder…", OpenFolder),
            MenuItem::action("Connect to Postgres…", ConnectToPostgres),
            MenuItem::separator(),
            MenuItem::action("Save", SaveFile),
            MenuItem::action("Save As…", SaveFileAs),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
        ]),
    ]);
}

/// sqlview is a single-window app for now: closing the window quits it.
pub fn quit_when_the_window_closes(cx: &mut App) {
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}
