//! App-wide actions and their default key bindings.

use gpui_kit::base::input::ShowCompletions;
use gpui_kit::{App, KeyBinding, actions};

actions!(
    sqlview,
    [
        /// Choose a file to open: a `.sql` file in a tab, or a SQLite database.
        OpenSqliteFile,
        /// Open the dialog for a new Postgres connection.
        ConnectToPostgres,
        /// Run the selection, or the statement under the cursor.
        RunQuery,
        /// Run the whole script.
        RunAll,
        /// Read the table showing again.
        Refresh,
        /// Stop the running query.
        CancelQuery,
        /// Format the selection, or the whole script.
        FormatSql,
        /// Show the queries run on this database, or hide them.
        ShowHistory,
        /// Take the highlighted suggestion; with no menu open, indent.
        AcceptSuggestion,
        /// Copy the selected cell, row or column of the results.
        CopySelection,
        /// Show the row under the context menu or the selection as a form
        /// beside the grid, or put the form away.
        ShowRow,
        /// Copy the row under the context menu, tab-separated.
        CopyRow,
        /// Mark the row under the context menu to be deleted (or undo that).
        DeleteRow,
        /// Set the cell under the context menu to NULL.
        SetNull,
        /// Add a new row to the table's grid.
        AddRow,
        /// Commit the grid's staged edits.
        CommitEdits,
        /// Throw the grid's staged edits away.
        DiscardEdits,
        /// Stop editing a cell, keeping what it had.
        CancelCellEdit,
        /// Leave the current form without doing anything.
        Cancel,
        /// Open a new tab, on the same database as the one showing.
        NewTab,
        /// Close the tab showing.
        CloseTab,
        /// Bring back the tab closed last.
        ReopenClosedTab,
        /// Choose a folder of `.sql` files to work in.
        OpenFolder,
        /// Save the tab showing to its `.sql` file, asking for one the first time.
        SaveFile,
        /// Save the tab showing to a `.sql` file of the user's choosing.
        SaveFileAs,
        /// Show the sidebar, or hide it.
        ToggleSidebar,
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
        KeyBinding::new("cmd-s", SaveFile, None),
        KeyBinding::new("cmd-shift-o", OpenFolder, None),
        KeyBinding::new("cmd-shift-s", SaveFileAs, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-enter", RunQuery, Some("QueryTab")),
        // The editor binds ⌘↩ itself; ours is registered later, so it wins in the editor too.
        KeyBinding::new("cmd-enter", RunQuery, Some("QueryTab > Input")),
        KeyBinding::new("cmd-shift-enter", RunAll, Some("QueryTab")),
        KeyBinding::new("cmd-shift-enter", RunAll, Some("QueryTab > Input")),
        KeyBinding::new("cmd-r", Refresh, Some("TableTab")),
        KeyBinding::new("cmd-.", CancelQuery, Some("QueryTab")),
        KeyBinding::new("shift-alt-f", FormatSql, Some("QueryTab")),
        KeyBinding::new("cmd-y", ShowHistory, Some("QueryTab")),
        // The editor has no key of its own for asking for suggestions.
        KeyBinding::new("ctrl-space", ShowCompletions, Some("QueryTab > Input")),
        // Control-Space switches input source for some: Option-Escape asks too.
        KeyBinding::new("alt-escape", ShowCompletions, Some("QueryTab > Input")),
        // The editor takes a suggestion with Return alone: Tab takes it too.
        KeyBinding::new("tab", AcceptSuggestion, Some("QueryTab > Input")),
        KeyBinding::new("cmd-c", CopySelection, Some("ResultsPane > DataTable")),
        KeyBinding::new("space", ShowRow, Some("ResultsPane > DataTable")),
        // In a table's grid, ⌘S commits its edits (in the editor it saves the file).
        KeyBinding::new("cmd-s", CommitEdits, Some("TableTab")),
        KeyBinding::new("cmd-s", CommitEdits, Some("CellEditor")),
        KeyBinding::new("escape", CancelCellEdit, Some("CellEditor")),
        KeyBinding::new("escape", Cancel, Some("PostgresConnect")),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
