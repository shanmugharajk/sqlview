//! A query tab: a SQL file attached to a saved connection, with its results.
//!
//! The tab never connects on its own. Its session opens on its first run:
//! straight away for SQLite or a connection already open, after asking for a
//! closed Postgres connection. The session, the run and the grid belong to
//! its [`ResultsPane`]; this file holds the editor and what ⌘↩ runs, and
//! `render` draws the toolbar around them.

mod render;

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::input::{EditorState, Enter, InputEvent, InputHighlighter};
use gpui_kit::*;
use sqlview_driver::Dialect;
use sqlview_sql::statement_at;

use crate::database::connection::{Connection, ConnectionList, State, UsageLearned};
use crate::editor::sql_completion::SqlCompletionProvider;
use crate::editor::sql_highlighter::SqlHighlighter;
use crate::screens::format::line_and_column;
use crate::screens::history_panel::{HistoryPanel, Picked};
use crate::screens::results_pane::{Origin, Request, ResultsPane};
use crate::shell::actions::{
    AcceptSuggestion, CancelQuery, FormatSql, RunAll, RunQuery, ShowHistory,
};

const TOOLBAR_HEIGHT: Pixels = px(40.);

/// The editor's plain Return, which takes the highlighted suggestion.
const RETURN: Enter = Enter {
    secondary: false,
    shift: false,
};

/// What the window wants to know about a tab.
pub enum QueryTabEvent {
    /// The editor's text changed: the tab has something to save.
    Edited,
    /// The tab moved to another connection.
    ConnectionChanged,
}

impl EventEmitter<QueryTabEvent> for QueryTab {}

pub struct QueryTab {
    /// The saved connection the tab runs on.
    connection: Entity<Connection>,
    /// Every saved connection, for the menu that moves the tab to another.
    connections: Entity<ConnectionList>,
    dialect: Dialect,
    editor: Entity<EditorState>,
    /// Suggests from the connection's schema; shared with the editor.
    completion: Rc<SqlCompletionProvider>,
    /// The tab's session, its run and the grid under the editor.
    pane: Entity<ResultsPane>,
    /// The connection's state as the toolbar last drew it.
    shown_state: State,
    _following_connection: [Subscription; 2],
}

impl QueryTab {
    /// A tab on `connection`, which it doesn't open.
    pub fn new(
        connection: Entity<Connection>,
        connections: Entity<ConnectionList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialect = connection.read(cx).config().dialect();
        let completion = SqlCompletionProvider::new(dialect);
        let editor_completion = completion.clone();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                // In words: the symbols ⌘ and ↩ aren't in the editor's font, and
                // finding a fallback for them slowed a new tab's first frame.
                .placeholder("Write SQL here. Command-Return runs the statement under the cursor.");
            editor.lsp_mut().completion_provider = Some(editor_completion);
            editor
                .lsp_mut()
                .set_completion_highlighter(Rc::new(crate::editor::sql_completion::matched_ranges));
            editor
        });
        highlight_as(&editor, dialect, cx);
        cx.subscribe(&editor, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(QueryTabEvent::Edited);
            }
        })
        .detach();
        // The cursor waits in the editor, ready to type.
        editor.update(cx, |editor, cx| editor.focus(window, cx));

        let pane = cx.new(|cx| ResultsPane::new(connection.clone(), window, cx));
        // The toolbar shows the run's state: Run or Stop, an open transaction.
        cx.observe(&pane, |_, _, cx| cx.notify()).detach();

        completion.set_knowledge(connection.read(cx).completion_knowledge());
        let shown_state = connection.read(cx).state().clone();
        let following = Self::follow(&connection, cx);
        Self {
            connection,
            connections,
            dialect,
            editor,
            completion,
            pane,
            shown_state,
            _following_connection: following,
        }
    }

    /// Follows `connection`: its state and schema as they change, and the
    /// names its queries use as they're learned.
    fn follow(connection: &Entity<Connection>, cx: &mut Context<Self>) -> [Subscription; 2] {
        [
            cx.observe(connection, Self::follow_connection),
            cx.subscribe(connection, Self::follow_usage),
        ]
    }

    /// Completion follows the connection's schema as it loads and reloads.
    /// Nothing on screen changes with it, so the tab doesn't redraw: the
    /// frame that shows a connection's tables stays cheap.
    fn follow_connection(&mut self, connection: Entity<Connection>, cx: &mut Context<Self>) {
        let connection = connection.read(cx);
        self.completion
            .set_knowledge(connection.completion_knowledge());
        // The toolbar's dot shows the connection's state: redraw when that
        // changes, not when a schema arrives.
        if *connection.state() != self.shown_state {
            self.shown_state = connection.state().clone();
            cx.notify();
        }
    }

    /// Completion follows the names the connection's queries use.
    fn follow_usage(
        &mut self,
        connection: Entity<Connection>,
        _: &UsageLearned,
        cx: &mut Context<Self>,
    ) {
        self.completion
            .set_knowledge(connection.read(cx).completion_knowledge());
    }

    pub fn connection(&self) -> &Entity<Connection> {
        &self.connection
    }

    /// Moves the tab to another connection: its SQL stays, its session
    /// closes, and it completes and highlights for the new database.
    pub fn set_connection(&mut self, connection: Entity<Connection>, cx: &mut Context<Self>) {
        if connection == self.connection {
            return;
        }
        self.dialect = connection.read(cx).config().dialect();
        self.completion.set_dialect(self.dialect);
        self.completion
            .set_knowledge(connection.read(cx).completion_knowledge());
        highlight_as(&self.editor, self.dialect, cx);
        self.shown_state = connection.read(cx).state().clone();
        self._following_connection = Self::follow(&connection, cx);
        self.pane
            .update(cx, |pane, cx| pane.set_connection(connection.clone(), cx));
        self.connection = connection;
        cx.emit(QueryTabEvent::ConnectionChanged);
        cx.notify();
    }

    /// Closes the tab's session, as when its connection is disconnected.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.disconnect(cx));
    }

    /// The editor's text.
    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// The cursor, as a byte offset into the text.
    pub fn cursor(&self, cx: &App) -> usize {
        self.editor.read(cx).cursor()
    }

    /// Puts back text and a cursor saved in an earlier session.
    pub fn restore_text(
        &mut self,
        text: &str,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.set_value(text.to_string(), window, cx);
            let cursor = text.floor_char_boundary(cursor.min(text.len()));
            editor.set_selected_range(cursor..cursor, cx);
        });
    }

    /// Shows `note` in the status line until the next run.
    pub fn show_note(&mut self, note: String, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, cx| pane.show_note(note, cx));
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut App) {
        self.editor
            .update(cx, |editor, cx| editor.focus(window, cx));
    }

    /// ⌘↩: runs the selection, or the statement under the cursor.
    fn run_query(&mut self, _: &RunQuery, _: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let text = editor.value();
        let selection = editor.selected_range();
        let range = if selection.is_empty() {
            statement_at(&text, editor.cursor(), self.dialect)
        } else {
            Some(selection)
        };
        if let Some(range) = range {
            self.run_range(range, cx);
        }
    }

    /// ⌘⇧↩: runs the whole script.
    fn run_all(&mut self, _: &RunAll, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.editor.read(cx).value().len();
        self.run_range(0..end, cx);
    }

    /// Runs the editor's text in `range`, if there's any SQL in it.
    fn run_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let Some(sql) = text.get(range.clone()) else {
            return;
        };
        if sql.trim().is_empty() {
            return;
        }
        let (line, column) = line_and_column(&text, range.start);
        let request = Request {
            sql: sql.to_string(),
            origin: Origin::Editor { line, column },
        };
        self.pane.update(cx, |pane, cx| pane.request(request, cx));
    }

    /// Runs `sql` a toolbar button stands for: `COMMIT`, `ROLLBACK`.
    fn run_command(&mut self, sql: &str, cx: &mut Context<Self>) {
        let request = Request {
            sql: sql.to_string(),
            origin: Origin::Command,
        };
        self.pane.update(cx, |pane, cx| pane.request(request, cx));
    }

    fn cancel_query(&mut self, _: &CancelQuery, _: &mut Window, cx: &mut Context<Self>) {
        self.pane.read(cx).cancel();
    }

    /// ⇧⌥F: formats the selection, or the whole script. Undo brings it back.
    fn format_sql(&mut self, _: &FormatSql, window: &mut Window, cx: &mut Context<Self>) {
        let dialect = self.dialect;
        self.editor.update(cx, |editor, cx| {
            let selection = editor.selected_range();
            if selection.is_empty() {
                let formatted = sqlview_sql::format::format(&editor.value(), dialect);
                editor.replace_all(formatted, window, cx);
            } else {
                let selected = editor.value()[selection].to_string();
                editor.replace(sqlview_sql::format::format(&selected, dialect), window, cx);
            }
        });
    }

    /// Tab: takes the highlighted suggestion as Return does. With no menu
    /// open the key carries on to the editor, which indents.
    fn accept_suggestion(
        &mut self,
        _: &AcceptSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let accepted = self.editor.update(cx, |editor, cx| {
            let menu_is_open = editor.completion_menu_state().open;
            menu_is_open && editor.route_overlay_action(Box::new(RETURN), window, cx)
        });

        // The menu passes every key on once it has acted: this one ends here.
        if accepted {
            cx.stop_propagation();
        } else {
            cx.propagate();
        }
    }

    /// ⌘Y: opens the history in place of the results, or closes it.
    fn toggle_history(&mut self, _: &ShowHistory, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane.read(cx).has_cover() {
            self.pane.update(cx, |pane, cx| pane.remove_cover(cx));
            self.focus_editor(window, cx);
            return;
        }
        let connection = self.connection.clone();
        let panel = cx.new(|cx| HistoryPanel::new(connection, window, cx));
        let subscription = cx.subscribe_in(&panel, window, |this, _, Picked(sql), window, cx| {
            this.put_in_editor(sql, window, cx);
        });
        self.pane.update(cx, |pane, cx| {
            pane.set_cover(panel.into(), subscription, cx)
        });
    }

    /// Adds `sql` at the end of the editor, as its own paragraph, with the
    /// cursor on it ready for ⌘↩; closes the history.
    fn put_in_editor(&mut self, sql: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().to_string();
            let separator = match text.trim_end_matches([' ', '\t']) {
                "" => "",
                kept if kept.ends_with("\n\n") => "",
                kept if kept.ends_with('\n') => "\n",
                _ => "\n\n",
            };
            let end = text.len();
            editor.set_selected_range(end..end, cx);
            editor.insert(format!("{separator}{sql}"), window, cx);
            editor.focus(window, cx);
        });
        cx.emit(QueryTabEvent::Edited);
        self.pane.update(cx, |pane, cx| pane.remove_cover(cx));
    }
}

/// Highlights `editor`'s text as `dialect` reads it.
fn highlight_as(editor: &Entity<EditorState>, dialect: Dialect, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        editor.set_highlighter_factory(
            Rc::new(move |_| {
                Some(Box::new(SqlHighlighter::new(dialect)) as Box<dyn InputHighlighter>)
            }),
            cx,
        );
    });
}
