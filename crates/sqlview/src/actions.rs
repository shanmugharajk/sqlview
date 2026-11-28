//! App-wide actions and their default key bindings.

use gpui_kit::{App, KeyBinding, actions};

actions!(
    sqlview,
    [
        /// Choose a SQLite database file to open.
        OpenSqliteFile,
        /// Open the dialog for a new Postgres connection.
        ConnectToPostgres,
        /// Quit sqlview.
        Quit,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-o", OpenSqliteFile, None),
        KeyBinding::new("cmd-n", ConnectToPostgres, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
