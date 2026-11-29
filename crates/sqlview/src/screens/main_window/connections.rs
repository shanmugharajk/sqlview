//! The saved connections: finding or adding one, saving the list,
//! removing one, opening a database, and the ⌘N form for Postgres.

use gpui_kit::*;
use sqlview_driver::ConnectionConfig;
use sqlview_store::SavedConnection;

use crate::database::connection::{Connection, KeychainChoice, Password};
use crate::screens::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::shell::actions::ConnectToPostgres;

use super::MainWindow;

impl MainWindow {
    /// The saved connection matching `saved`, added to the list (and saved)
    /// if it's new. One already listed is returned as it is.
    pub(super) fn connection_for(
        &mut self,
        saved: &SavedConnection,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Entity<Connection> {
        if let Some(known) = self.find_connection(saved, cx) {
            return known;
        }
        let connection = cx.new(|cx| {
            let mut connection = Connection::new(saved.clone(), password);
            connection.load_cached_schema(cx);
            connection
        });
        self.connections.push(connection.clone());
        connection
    }

    pub(super) fn find_connection(
        &self,
        saved: &SavedConnection,
        cx: &App,
    ) -> Option<Entity<Connection>> {
        let key = saved.key();
        self.connections
            .iter()
            .find(|connection| connection.read(cx).saved().key() == key)
            .cloned()
    }

    /// Shows the connections in the sidebar, with which ones have tabs.
    pub(super) fn show_connections(&mut self, cx: &mut Context<Self>) {
        let connections = self.connections.clone();
        let with_tabs = self
            .tabs
            .iter()
            .map(|tab| tab.query.read(cx).connection().read(cx).saved().key())
            .collect();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_connections(connections, with_tabs, cx)
        });
    }

    /// The connections as saved, in order.
    pub(super) fn saved_connections(&self, cx: &App) -> Vec<SavedConnection> {
        self.connections
            .iter()
            .map(|connection| connection.read(cx).saved().clone())
            .collect()
    }

    /// Saves the list of connections after a change, in the background.
    pub(super) fn save_connections(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.connection_saves_started += 1;
        let number = self.connection_saves_started;
        let saved = self.saved_connections(cx);
        cx.background_spawn(async move {
            if let Err(error) = store.save_connections(number, &saved) {
                eprintln!("sqlview couldn't save its connections: {error}");
            }
        })
        .detach();
    }

    /// The user clicked a connection: open it, and give it a tab if it has none.
    pub(super) fn open_connection(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        connection.update(cx, |connection, cx| connection.open(cx));
        if self.tab_on(&connection, cx).is_none() {
            self.add_tab(connection, window, cx);
        }
    }

    /// Removes a saved connection, and forgets its saved password. Only one
    /// with no tabs open can be removed (the sidebar's menu says so), so no
    /// SQL is ever lost to it.
    pub(super) fn remove_connection(
        &mut self,
        connection: &Entity<Connection>,
        cx: &mut Context<Self>,
    ) {
        if self.tab_on(connection, cx).is_some() {
            return;
        }
        if let ConnectionConfig::Postgres(postgres) = connection.read(cx).config().clone() {
            std::thread::spawn(move || crate::database::keychain::forget_password(&postgres));
        }
        self.connections.retain(|known| known != connection);
        self.show_connections(cx);
        self.save_connections(cx);
        cx.notify();
    }

    /// Saves the connection (or finds it saved), opens it, and shows a tab on
    /// it: its first tab, or a new one.
    pub(super) fn open_database(
        &mut self,
        config: ConnectionConfig,
        password: Password,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.postgres_form = None;
        // What the user just entered wins over what was saved for it.
        let saved = SavedConnection::from(&config);
        let connection = match self.find_connection(&saved, cx) {
            Some(known) => {
                known.update(cx, |known, cx| known.reconfigure(saved, password, cx));
                known
            }
            None => {
                let connection = self.connection_for(&saved, password, cx);
                self.show_connections(cx);
                connection
            }
        };
        self.save_connections(cx);
        connection.update(cx, |connection, cx| connection.open(cx));
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.expand(&connection, cx));
        match self.tab_on(&connection, cx) {
            Some(index) => self.activate(index, window, cx),
            None => {
                self.add_tab(connection, window, cx);
            }
        }
    }

    /// ⌘N: shows the form for a new Postgres connection.
    pub(super) fn show_postgres_form(
        &mut self,
        _: &ConnectToPostgres,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.postgres_form.is_some() {
            return;
        }
        let form = cx.new(|cx| PostgresConnect::new(window, cx));
        let subscription =
            cx.subscribe_in(&form, window, |this, _, event, window, cx| match event {
                ConnectEvent::Connect {
                    config,
                    password,
                    remember_password,
                } => {
                    let password = Password {
                        typed: password.clone(),
                        keychain: if *remember_password {
                            KeychainChoice::Remember
                        } else {
                            KeychainChoice::Forget
                        },
                    };
                    this.open_database(
                        ConnectionConfig::Postgres(config.clone()),
                        password,
                        window,
                        cx,
                    );
                }
                ConnectEvent::Cancel => this.leave_postgres_form(window, cx),
            });
        self.postgres_form = Some((form, subscription));
        cx.notify();
    }

    /// Cancel on the Postgres form: back to the tab that was showing.
    pub(super) fn leave_postgres_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.postgres_form = None;
        match self.tabs.get(self.active) {
            Some(tab) => tab
                .query
                .update(cx, |query, cx| query.focus_editor(window, cx)),
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }
}
