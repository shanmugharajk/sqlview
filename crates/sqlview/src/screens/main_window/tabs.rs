//! The strip of tabs: adding, closing, reopening and switching between
//! them. A tab is a [`QueryTab`] on one of the saved connections, or a
//! [`TableTab`] showing one of its tables.

use gpui_kit::*;
use sqlview_store::tabs::next_untitled_number;

use crate::database::connection::Connection;
use crate::files::tab_files::fingerprint;
use crate::screens::query_tab::{QueryTab, QueryTabEvent};
use crate::screens::table_tab::TableTab;
use crate::shell::actions::{CloseTab, NewTab, NextTab, PreviousTab, ReopenClosedTab};

use super::{CLOSED_TABS_KEPT, ClosedTab, Document, MainWindow, Tab, TabFile, TabView};

impl MainWindow {
    /// A query tab on `connection` whose edits get saved.
    pub(super) fn new_query(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<QueryTab> {
        let connections = self.connections.clone();
        let query = cx.new(|cx| QueryTab::new(connection, connections, window, cx));
        cx.subscribe(&query, Self::on_query_tab_event).detach();
        query
    }

    fn on_query_tab_event(
        &mut self,
        query: Entity<QueryTab>,
        event: &QueryTabEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            QueryTabEvent::Edited => {
                // A tab saved to a file now has changes the file doesn't.
                let edited = self
                    .tabs
                    .iter_mut()
                    .filter_map(Tab::document_mut)
                    .find(|document| document.query == query);
                if let Some(document) = edited
                    && document.file.is_some()
                    && !document.dirty
                {
                    document.dirty = true;
                    cx.notify();
                }
            }
            // The sidebar shows which connections have tabs.
            QueryTabEvent::ConnectionChanged => self.show_connections_with_tabs(cx),
        }
        self.save_soon(cx);
    }

    /// Adds `view` as a tab after the one showing, and shows it.
    fn insert_tab(&mut self, view: TabView, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let index = if self.tabs.is_empty() {
            0
        } else {
            self.active + 1
        };
        self.insert_tab_at(index, view, window, cx);
        index
    }

    fn insert_tab_at(
        &mut self,
        index: usize,
        view: TabView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.insert(index, Tab { id, view });
        self.activate(index, window, cx);
    }

    /// A query tab's document for `query`, as Untitled-N with `file` unset
    /// or saved to it. `saved_text` is what the store holds for it, if known.
    fn document(
        &self,
        query: Entity<QueryTab>,
        file: Option<TabFile>,
        saved_text: Option<u64>,
        dirty: bool,
    ) -> Document {
        let taken = self
            .tabs
            .iter()
            .filter_map(Tab::document)
            .map(|document| document.untitled);
        Document {
            untitled: next_untitled_number(taken),
            query,
            saved_text,
            file,
            dirty,
            saving: false,
        }
    }

    /// Adds a new, empty query tab on `connection` after the one showing,
    /// and shows it.
    pub(super) fn add_tab(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let query = self.new_query(connection, window, cx);
        // A new tab is empty, which is how a tab with no file reads.
        let document = self.document(query, None, Some(fingerprint("")), false);
        self.insert_tab(TabView::Query(document), window, cx)
    }

    /// The connection of the tab showing, or else the first one saved.
    pub(super) fn current_connection(&self, cx: &App) -> Option<Entity<Connection>> {
        self.tabs
            .get(self.active)
            .map(|tab| tab.connection(cx))
            .or_else(|| self.connections.read(cx).all().first().cloned())
    }

    /// The first tab on `connection`.
    pub(super) fn tab_on(&self, connection: &Entity<Connection>, cx: &App) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| &tab.connection(cx) == connection)
    }

    /// The first query tab on `connection`.
    fn query_tab_on(&self, connection: &Entity<Connection>, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.document()
                .is_some_and(|document| document.query.read(cx).connection() == connection)
        })
    }

    /// Shows a query tab on `connection`: its first, or a new one.
    pub(super) fn show_query_tab_on(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.query_tab_on(&connection, cx) {
            Some(index) => self.activate(index, window, cx),
            None => {
                self.add_tab(connection, window, cx);
            }
        }
    }

    /// A new query tab on `connection`, which is opened: asking for a tab on
    /// it is asking to work on it.
    pub(super) fn new_query_on(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        connection.update(cx, |connection, cx| connection.open(cx));
        self.add_tab(connection, window, cx);
    }

    /// Opens a new query tab on `connection` holding `sql`: a definition to
    /// read or adapt.
    pub(super) fn show_sql(
        &mut self,
        connection: Entity<Connection>,
        sql: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.add_tab(connection, window, cx);
        if let Some(document) = self.tabs[index].document() {
            let sql = sql.trim_end().to_string();
            document
                .query
                .update(cx, |query, cx| query.restore_text(&sql, 0, window, cx));
        }
    }

    /// The user picked a table in the sidebar: show its rows in a tab of
    /// their own, the one already showing them if there is one.
    pub(super) fn open_relation(
        &mut self,
        connection: &Entity<Connection>,
        namespace: &str,
        relation: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let showing_it = self.tabs.iter().position(|tab| match &tab.view {
            TabView::Table(table) => {
                let table = table.read(cx);
                table.connection() == connection && table.shows(namespace, relation)
            }
            TabView::Query(_) => false,
        });
        if let Some(index) = showing_it {
            self.activate(index, window, cx);
            return;
        }
        let Some(schema) = connection.read(cx).schema().cloned() else {
            return;
        };
        let Some(relation) = schema.relation(namespace, relation) else {
            return;
        };
        let table = cx.new(|cx| TableTab::new(connection.clone(), namespace, relation, window, cx));
        self.insert_tab(TabView::Table(table), window, cx);
    }

    /// ⌘T: a new query tab beside this one, on the same connection.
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
        if self.tabs[index].has_staged_edits(cx) {
            self.activate(index, window, cx);
            self.tabs[index].show_note(
                "Commit (⌘S) or discard the staged changes before closing.".into(),
                cx,
            );
            return;
        }
        let tab = self.tabs.remove(index);
        if let Some(document) = tab.document() {
            self.remember_closed(index, document, cx);
        }
        if self.tabs.is_empty() {
            self.active = 0;
            window.focus(&self.focus_handle, cx);
            self.show_connections_with_tabs(cx);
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

    /// Keeps a closed query tab for ⌘⇧T, forgetting the oldest beyond a few.
    fn remember_closed(&mut self, index: usize, document: &Document, cx: &App) {
        let query = document.query.read(cx);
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
            file: document.file.clone(),
        });
    }

    /// ⌘⇧T: brings back the query tab closed last, with its text, where it was.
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
        let known = self.connections.read(cx).all().len();
        let connection = self.connection_for(&closed.connection, closed.password, cx);
        if self.connections.read(cx).all().len() != known {
            self.save_connections(cx);
        }
        let query = self.new_query(connection, window, cx);
        query.update(cx, |query, cx| {
            query.restore_text(&closed.text, closed.cursor, window, cx)
        });
        let dirty = closed
            .file
            .as_ref()
            .is_some_and(|file| file.contents != Some(fingerprint(&closed.text)));
        // Its text isn't in the store any more: the next save writes it.
        let document = self.document(query, closed.file, None, dirty);
        let index = closed.index.min(self.tabs.len());
        self.insert_tab_at(index, TabView::Query(document), window, cx);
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

    /// Shows tab `index` with the cursor where it's worked in.
    pub(super) fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.postgres_form = None;
        // Tabs may have come or gone: the sidebar shows which connections have some.
        self.show_connections_with_tabs(cx);
        if let Some(tab) = self.tabs.get(index) {
            tab.focus(window, cx);
        }
        self.save_soon(cx);
        cx.notify();
    }
}
