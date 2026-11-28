//! App-wide actions and their default key bindings.

use gpui_kit::{App, KeyBinding, actions};

actions!(
    sqlview,
    [
        /// Choose a SQLite database file to open.
        OpenSqliteFile,
        /// Open the dialog for a new Postgres connection.
        ConnectToPostgres,
        /// Run the selection, or the statement under the cursor.
        RunQuery,
        /// Stop the running query.
        CancelQuery,
        /// Format the selection, or the whole script.
        FormatSql,
        /// Show the queries run on this database, or hide them.
        ShowHistory,
        /// Copy the selected cell, row or column of the results.
        CopySelection,
        /// Copy the row under the context menu, tab-separated.
        CopyRow,
        /// Leave the current form without doing anything.
        Cancel,
        /// Open a new tab, on the same database as the one showing.
        NewTab,
        /// Close the tab showing.
        CloseTab,
        /// Bring back the tab closed last.
        ReopenClosedTab,
        /// Show the tab to the right.
        NextTab,
        /// Show the tab to the left.
        PreviousTab,
        /// Quit sqlview.
        Quit,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-o", OpenSqliteFile, None),
        KeyBinding::new("cmd-n", ConnectToPostgres, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-shift-t", ReopenClosedTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-enter", RunQuery, Some("DatabaseView")),
        // The editor binds ⌘↩ itself; ours is registered later, so it wins in the editor too.
        KeyBinding::new("cmd-enter", RunQuery, Some("DatabaseView > Input")),
        KeyBinding::new("cmd-.", CancelQuery, Some("DatabaseView")),
        KeyBinding::new("shift-alt-f", FormatSql, Some("DatabaseView")),
        KeyBinding::new("cmd-y", ShowHistory, Some("DatabaseView")),
        KeyBinding::new("cmd-c", CopySelection, Some("DatabaseView > DataTable")),
        KeyBinding::new("escape", Cancel, Some("PostgresConnect")),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
