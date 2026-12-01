//! The macOS menu bar: every command with its shortcut, where people look
//! for them.

use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, ShowCompletions, Undo};
use gpui_kit::{App, Menu, MenuItem, OsAction};

use crate::shell::actions::{
    CancelQuery, CloseTab, ConnectToPostgres, FormatSql, NewTab, NextTab, OpenFolder,
    OpenSqliteFile, PreviousTab, Quit, Refresh, ReopenClosedTab, RunAll, RunQuery, SaveFile,
    SaveFileAs, ShowHistory, ToggleSidebar,
};

pub fn install(cx: &mut App) {
    cx.set_menus([
        Menu::new("sqlview").items([MenuItem::action("Quit sqlview", Quit)]),
        Menu::new("File").items([
            MenuItem::action("New Query Tab", NewTab),
            MenuItem::action("Open…", OpenSqliteFile),
            MenuItem::action("Open Folder…", OpenFolder),
            MenuItem::action("New Postgres Connection…", ConnectToPostgres),
            MenuItem::separator(),
            MenuItem::action("Save", SaveFile),
            MenuItem::action("Save As…", SaveFileAs),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Show Suggestions", ShowCompletions),
        ]),
        Menu::new("Query").items([
            MenuItem::action("Run Statement", RunQuery),
            MenuItem::action("Run Script", RunAll),
            MenuItem::action("Stop", CancelQuery),
            MenuItem::separator(),
            MenuItem::action("Format", FormatSql),
            MenuItem::action("History", ShowHistory),
            MenuItem::separator(),
            MenuItem::action("Reload Table", Refresh),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PreviousTab),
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
