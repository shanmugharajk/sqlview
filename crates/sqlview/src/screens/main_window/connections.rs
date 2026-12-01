//! The saved connections: finding or adding one, saving the list,
//! removing one, opening a database, and the ⌘N form for Postgres.

use std::cell::Cell;

use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;
use sqlview_driver::ConnectionConfig;
use sqlview_store::SavedConnection;

use crate::database::connection::{Connection, KeychainChoice, Password};
use crate::screens::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::shell::actions::ConnectToPostgres;

use super::{MainWindow, PostgresForm};

impl MainWindow {
    /// The saved connection matching `saved`, added to the list (and saved)
    /// if it's new. One already listed is returned as it is.
    pub(super) fn connection_for(
        &mut self,
        saved: &SavedConnection,
        password: Password,
        cx: &mut Context<Self>,
    ) -> Entity<Connection> {
        if let Some(known) = self.connections.read(cx).find(&saved.key(), cx) {
            return known;
        }
        let connection = cx.new(|cx| {
            let mut connection = Connection::new(saved.clone(), password);
            connection.load_cached_schema(cx);
            connection
        });
        self.connections
            .update(cx, |list, cx| list.add(connection.clone(), cx));
        // Redrawn: the home screen lists the new connection.
        cx.notify();
        connection
    }

    /// Tells the sidebar which connections have tabs: those can't be removed.
    pub(super) fn show_connections_with_tabs(&mut self, cx: &mut Context<Self>) {
        let with_tabs = self
            .tabs
            .iter()
            .map(|tab| tab.connection(cx).read(cx).saved().key())
            .collect();
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_with_tabs(with_tabs, cx));
    }

    /// The connections as saved, in order.
    pub(super) fn saved_connections(&self, cx: &App) -> Vec<SavedConnection> {
        self.connections
            .read(cx)
            .all()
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

    /// Disconnects `connection` and every tab's session on it. The tabs
    /// stay, and connect again on their next run.
    pub(super) fn disconnect(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            if &tab.connection(cx) == connection {
                tab.disconnect(cx);
            }
        }
        connection.update(cx, |connection, cx| connection.close(cx));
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
        self.connections
            .update(cx, |list, cx| list.remove(connection, cx));
        self.save_connections(cx);
        cx.notify();
    }

    /// Saves the connection (or finds it saved), opens it, and shows a query
    /// tab on it: its first, or a new one.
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
        let known = self.connections.read(cx).find(&saved.key(), cx);
        let connection = match known {
            Some(known) => {
                known.update(cx, |known, cx| known.reconfigure(saved, password, cx));
                known
            }
            None => self.connection_for(&saved, password, cx),
        };
        self.save_connections(cx);
        connection.update(cx, |connection, cx| connection.open(cx));
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.expand(&connection, cx));
        self.show_query_tab_on(connection, window, cx);
    }

    /// Asks for a name for `connection` in a small dialog, and saves it. An
    /// empty name goes back to the one its database gives it.
    pub(super) fn rename_connection(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (given, usual) = {
            let connection = connection.read(cx);
            let given = connection.given_name().unwrap_or_default().to_string();
            (given, connection.config().display_name())
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(usual)
                .default_value(given)
        });
        let main = cx.entity().downgrade();
        // The field takes the cursor once, when the dialog first draws.
        let focus_the_field = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if focus_the_field.replace(false) {
                name.update(cx, |name, cx| name.focus(window, cx));
            }
            let (main, connection, typed) = (main.clone(), connection.clone(), name.clone());
            dialog
                .title("Rename Connection")
                .w(px(380.))
                .child(Input::new(&name))
                .button_props(DialogButtonProps::default().ok_text("Rename"))
                .on_ok(move |_, _, cx| {
                    let name = typed.read(cx).value().to_string();
                    let _ = main.update(cx, |main, cx| {
                        main.connections
                            .update(cx, |list, cx| list.rename(&connection, &name, cx));
                        main.save_connections(cx);
                        cx.notify();
                    });
                    true
                })
        });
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
        self.show_form(form, None, window, cx);
    }

    /// Shows the form filled in with a saved Postgres connection, to change it.
    pub(super) fn edit_connection(
        &mut self,
        connection: Entity<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ConnectionConfig::Postgres(saved) = connection.read(cx).config().clone() else {
            return;
        };
        let form = cx.new(|cx| PostgresConnect::editing(&saved, window, cx));
        self.show_form(form, Some(connection), window, cx);
    }

    fn show_form(
        &mut self,
        view: Entity<PostgresConnect>,
        editing: Option<Entity<Connection>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let listening = cx.subscribe_in(&view, window, Self::on_form_event);
        self.postgres_form = Some(PostgresForm {
            view,
            editing,
            _listening: listening,
        });
        cx.notify();
    }

    fn on_form_event(
        &mut self,
        _: &Entity<PostgresConnect>,
        event: &ConnectEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ConnectEvent::Connect {
            config,
            password,
            remember_password,
        } = event
        else {
            self.leave_postgres_form(window, cx);
            return;
        };
        let password = Password {
            typed: password.clone(),
            keychain: match (remember_password, password) {
                (true, Some(_)) => KeychainChoice::Remember,
                // Nothing typed while editing: the saved password stays.
                (true, None) => KeychainChoice::Untouched,
                (false, _) => KeychainChoice::Forget,
            },
        };
        let config = ConnectionConfig::Postgres(config.clone());
        let edited = self.postgres_form.take().and_then(|form| form.editing);
        match edited {
            Some(connection) => self.save_edited(connection, config, password, window, cx),
            None => self.open_database(config, password, window, cx),
        }
    }

    /// Gives `connection` the settings the form came back with, and opens it
    /// again with them. Its tabs stay on it.
    fn save_edited(
        &mut self,
        connection: Entity<Connection>,
        config: ConnectionConfig,
        password: Password,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = SavedConnection::from(&config);
        let taken = self.connections.read(cx).find(&saved.key(), cx);
        if taken.is_some_and(|other| other != connection) {
            self.tell(
                "Another saved connection already has those settings.".into(),
                cx,
            );
            return;
        }
        self.disconnect(&connection, cx);
        connection.update(cx, |connection, cx| {
            connection.reconfigure(saved, password, cx);
            connection.open(cx);
        });
        self.save_connections(cx);
        self.leave_postgres_form(window, cx);
    }

    /// Cancel on the Postgres form: back to the tab that was showing.
    pub(super) fn leave_postgres_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.postgres_form = None;
        match self.tabs.get(self.active) {
            Some(tab) => tab.focus(window, cx),
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }
}
