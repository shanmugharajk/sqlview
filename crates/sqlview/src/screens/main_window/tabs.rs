//! The strip of tabs: adding, closing, reopening and switching between
//! them. Each tab is a [`QueryTab`] on one of the saved connections.

use gpui_kit::*;
use sqlview_store::tabs::next_untitled_number;

use crate::database::connection::Connection;
use crate::files::tab_files::fingerprint;
use crate::screens::query_tab::{Edited, QueryTab};
use crate::screens::sidebar::{OpenRelation, ShowDefinition};
use crate::shell::actions::{CloseTab, NewTab, NextTab, PreviousTab, ReopenClosedTab};

use super::{CLOSED_TABS_KEPT, ClosedTab, MainWindow, Tab};

impl MainWindow {
    /// A query tab on `connection` whose edits get saved.
    pub(super) fn new_query(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<QueryTab> {
        let query = cx.new(|cx| QueryTab::new(connection, window, cx));
        cx.subscribe(&query, |this, query, _: &Edited, cx| {
            // A tab saved to a file now has changes the file doesn't.
            let edited = this.tabs.iter_mut().find(|tab| tab.query == query);
            if let Some(tab) = edited
                && tab.file.is_some()
                && !tab.dirty
            {
                tab.dirty = true;
                cx.notify();
            }
            this.save_soon(cx);
        })
        .detach();
        query
    }

    /// Adds a new, empty tab on `connection` after the one showing, and shows it.
    pub(super) fn add_tab(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let query = self.new_query(connection, window, cx);
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        let id = self.next_id;
        self.next_id += 1;
        let index = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.tabs.insert(
            index,
            Tab {
                id,
                untitled,
                query,
                // A new tab is empty, which is how a tab with no file reads.
                saved_text: Some(fingerprint("")),
                file: None,
                dirty: false,
                saving: false,
            },
        );
        self.activate(index, window, cx);
        index
    }

    /// The connection of the tab showing, or else the first one saved.
    pub(super) fn current_connection(&self, cx: &App) -> Option<Entity<Connection>> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.query.read(cx).connection().clone())
            .or_else(|| self.connections.first().cloned())
    }

    /// The first tab on `connection`.
    pub(super) fn tab_on(&self, connection: &Entity<Connection>, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.query.read(cx).connection() == connection)
    }

    /// Opens a new tab on the connection holding a definition, to read it
    /// or adapt it.
    pub(super) fn show_definition(
        &mut self,
        shown: &ShowDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_tab(shown.connection.clone(), window, cx);
        if let Some(tab) = self.tabs.get(self.active) {
            let sql = shown.sql.trim_end().to_string();
            tab.query
                .update(cx, |query, cx| query.restore_text(&sql, 0, window, cx));
        }
    }

    /// The user picked a table in the sidebar: show its rows in a tab on its
    /// connection, the one showing if it's on it.
    pub(super) fn open_relation(
        &mut self,
        open: &OpenRelation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let showing_it = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.query.read(cx).connection() == &open.connection);
        if !showing_it {
            match self.tab_on(&open.connection, cx) {
                Some(index) => self.activate(index, window, cx),
                None => {
                    self.add_tab(open.connection.clone(), window, cx);
                }
            }
        }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.query.update(cx, |query, cx| {
                query.open_relation(open.namespace, open.relation, cx);
                // Keep the cursor in the editor, ready to type.
                query.focus_editor(window, cx);
            });
        }
    }

    /// ⌘T: a new tab beside this one, on the same connection.
    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(connection) = self.current_connection(cx) {
            self.add_tab(connection, window, cx);
        }
    }

    /// ⌘W: closes the tab showing.
    pub(super) fn close_active_tab(
        &mut self,
        _: &CloseTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.is_empty() {
            self.close_tab(self.active, window, cx);
        }
    }

    pub(super) fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A click can arrive for a tab an earlier click already closed.
        if index >= self.tabs.len() {
            return;
        }
        // Closing would lose the grid's staged edits: they come first.
        if self.tabs[index].query.read(cx).has_staged_edits(cx) {
            self.activate(index, window, cx);
            self.tell(
                "Commit (⌘S) or discard the staged changes before closing.".into(),
                cx,
            );
            return;
        }
        let tab = self.tabs.remove(index);
        let query = tab.query.read(cx);
        let connection = query.connection().read(cx);
        if self.closed.len() == CLOSED_TABS_KEPT {
            self.closed.remove(0);
        }
        self.closed.push(ClosedTab {
            index,
            connection: connection.saved().clone(),
            password: connection.password_for_a_tab(),
            text: query.text(cx),
            cursor: query.cursor(cx),
            file: tab.file.clone(),
        });
        if self.tabs.is_empty() {
            self.active = 0;
            window.focus(&self.focus_handle, cx);
            self.show_connections(cx);
            self.save_soon(cx);
            cx.notify();
            return;
        }
        // Stay on the same tab if it was another one that closed.
        let active = if index < self.active || self.active >= self.tabs.len() {
            self.active - 1
        } else {
            self.active
        };
        self.activate(active, window, cx);
    }

    /// ⌘⇧T: brings back the tab closed last, with its text, where it was.
    pub(super) fn reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self.closed.pop() else {
            return;
        };
        // Its connection may have been removed since: put it back.
        let known = self.connections.len();
        let connection = self.connection_for(&closed.connection, closed.password, cx);
        if self.connections.len() != known {
            self.save_connections(cx);
        }
        let query = self.new_query(connection, window, cx);
        query.update(cx, |query, cx| {
            query.restore_text(&closed.text, closed.cursor, window, cx)
        });
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        let index = closed.index.min(self.tabs.len());
        let id = self.next_id;
        self.next_id += 1;
        // Its text isn't in the store any more: the next save writes it.
        let dirty = closed
            .file
            .as_ref()
            .is_some_and(|file| file.contents != Some(fingerprint(&closed.text)));
        self.tabs.insert(
            index,
            Tab {
                id,
                untitled,
                query,
                saved_text: None,
                file: closed.file,
                dirty,
                saving: false,
            },
        );
        self.activate(index, window, cx);
    }

    pub(super) fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len(), window, cx);
        }
    }

    pub(super) fn previous_tab(
        &mut self,
        _: &PreviousTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.tabs.len();
        if count > 0 {
            self.activate((self.active + count - 1) % count, window, cx);
        }
    }

    /// Shows tab `index` with the cursor in its editor.
    pub(super) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.postgres_form = None;
        // Tabs may have come or gone: the sidebar shows which connections have some.
        self.show_connections(cx);
        if let Some(tab) = self.tabs.get(index) {
            tab.query
                .update(cx, |query, cx| query.focus_editor(window, cx));
        }
        self.save_soon(cx);
        cx.notify();
    }
}
