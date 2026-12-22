//! A saved connection: closed until the user opens it; once open, its schema.
//!
//! The connection's own session only reads the schema, for the sidebar and
//! for completion. Each tab runs its queries on a session of its own.
//! Completion also knows which names the queries run here use: learned from
//! the history once the tables have loaded, and from each run after.

use std::sync::Arc;

use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, DriverError, PostgresConfig, Schema};
use sqlview_sql::complete::Knowledge;
use sqlview_sql::usage::Usage;
use sqlview_store::SavedConnection;

use crate::database::query_history;

use crate::database::session_worker::SessionHandle;

/// A Postgres password the user typed, and what to do with the Keychain.
#[derive(Default, Clone)]
pub struct Password {
    pub typed: Option<String>,
    pub keychain: KeychainChoice,
}

/// What happens to the Keychain once connecting succeeds.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum KeychainChoice {
    /// Save the typed password.
    Remember,
    /// Remove any saved password: the user chose not to keep one.
    Forget,
    /// Leave it alone, as for a password given on the command line.
    #[default]
    Untouched,
}

/// The connection learned which names its queries use. Nothing on screen
/// shows that, so it's said to completion alone, not to everything that
/// draws the connection.
pub struct UsageLearned;

impl EventEmitter<UsageLearned> for Connection {}

/// Where the connection's own session, the one that reads its schema, is.
#[derive(Clone, PartialEq, Eq)]
pub enum State {
    Closed,
    Connecting,
    Open,
    /// It couldn't connect, for this reason.
    Failed(String),
}

pub struct Connection {
    saved: SavedConnection,
    config: ConnectionConfig,
    /// The password typed this session, if any, for the tabs' sessions too.
    password: Password,
    state: State,
    schema: Option<Arc<Schema>>,
    /// The schema as last loaded, from the cache on disk, for completion
    /// while the connection is closed.
    cached_schema: Option<Arc<Schema>>,
    /// Which names the queries run successfully here use, for completion.
    usage: Arc<Usage>,
    /// Learning the usage again from the history; `None` when not.
    relearning: Option<Task<()>>,
    /// The statements run while relearning, which the history read may not
    /// have held yet.
    ran_while_relearning: Vec<String>,
    /// Reads the schema; `None` while closed.
    session: Option<SessionHandle>,
    /// Whether another saved connection has the same name, so this one's
    /// says where it is.
    shares_its_name: bool,
}

/// The saved connections, in the order they were added. The window owns
/// the list; the sidebar and each tab's connection menu read it.
#[derive(Default)]
pub struct ConnectionList {
    connections: Vec<Entity<Connection>>,
}

impl ConnectionList {
    pub fn all(&self) -> &[Entity<Connection>] {
        &self.connections
    }

    pub fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    /// The connection saved under `key`, if one is.
    pub fn find(&self, key: &str, cx: &App) -> Option<Entity<Connection>> {
        self.connections
            .iter()
            .find(|connection| connection.read(cx).saved().key() == key)
            .cloned()
    }

    pub fn add(&mut self, connection: Entity<Connection>, cx: &mut Context<Self>) {
        self.connections.push(connection);
        self.tell_same_names_apart(cx);
        cx.notify();
    }

    /// Names `connection` (an empty name goes back to its database's).
    pub fn rename(&mut self, connection: &Entity<Connection>, name: &str, cx: &mut Context<Self>) {
        connection.update(cx, |connection, cx| connection.rename(name, cx));
        self.tell_same_names_apart(cx);
        cx.notify();
    }

    pub fn remove(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        self.connections.retain(|known| known != connection);
        self.tell_same_names_apart(cx);
        cx.notify();
    }

    /// Connections that share a name (a `shop.db` in each of two folders)
    /// are named with where they are, wherever they're shown.
    fn tell_same_names_apart(&self, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .connections
            .iter()
            .map(|connection| connection.read(cx).plain_name())
            .collect();
        for (connection, name) in self.connections.iter().zip(&names) {
            let shared = names.iter().filter(|other| *other == name).count() > 1;
            connection.update(cx, |connection, cx| {
                if connection.shares_its_name != shared {
                    connection.shares_its_name = shared;
                    cx.notify();
                }
            });
        }
    }
}

impl Connection {
    pub fn new(saved: SavedConnection, password: Password) -> Self {
        Self {
            config: ConnectionConfig::from(&saved),
            saved,
            password,
            state: State::Closed,
            schema: None,
            cached_schema: None,
            usage: Arc::default(),
            relearning: None,
            ran_while_relearning: Vec::new(),
            session: None,
            shares_its_name: false,
        }
    }

    /// Reads the schema cached the last time the connection was open.
    pub fn load_cached_schema(&mut self, cx: &mut Context<Self>) {
        let loading = crate::database::schema_cache::load(self.saved.key(), cx);
        cx.spawn(async move |this, cx| {
            if let Some(schema) = loading.await {
                let _ = this.update(cx, |this, cx| {
                    this.cached_schema = Some(Arc::new(schema));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// What completion knows of the database: the live schema, or else the
    /// cached one, and the names the queries run here use.
    pub fn completion_knowledge(&self) -> Knowledge {
        let schema = self.schema.as_ref().or(self.cached_schema.as_ref());
        Knowledge {
            schema: schema.cloned().unwrap_or_default(),
            usage: self.usage.clone(),
        }
    }

    /// Learns again, in the background, which names the queries run
    /// successfully here use: after connecting, and when the history is
    /// cleared or an entry forgotten, so completion forgets with it.
    /// A newer relearn replaces one still running.
    pub fn learn_usage(&mut self, cx: &mut Context<Self>) {
        let dialect = self.config.dialect();
        let learning = query_history::usage(self.saved.key(), dialect, cx);
        self.ran_while_relearning.clear();
        self.relearning = Some(cx.spawn(async move |this, cx| {
            let mut usage = learning.await;
            let _ = this.update(cx, |this, cx| {
                // A run recorded meanwhile could be counted twice, but never lost.
                for sql in this.ran_while_relearning.drain(..) {
                    usage.learn(&sql, dialect);
                }
                this.usage = Arc::new(usage);
                this.relearning = None;
                cx.emit(UsageLearned);
            });
        }));
    }

    /// Learns the names a statement that just ran successfully uses.
    pub fn learn_from(&mut self, sql: &str, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.usage).learn(sql, self.config.dialect());
        if self.relearning.is_some() {
            self.ran_while_relearning.push(sql.to_string());
        }
        cx.emit(UsageLearned);
    }

    pub fn saved(&self) -> &SavedConnection {
        &self.saved
    }

    pub fn config(&self) -> &ConnectionConfig {
        &self.config
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn schema(&self) -> Option<&Arc<Schema>> {
        self.schema.as_ref()
    }

    /// The name the user gave it, or else the one its database gives it:
    /// "shop.db", "shop on localhost".
    fn plain_name(&self) -> String {
        match self.saved.name() {
            Some(given) => given.to_string(),
            None => self.config.display_name(),
        }
    }

    /// The name the user gave it, if they did.
    pub fn given_name(&self) -> Option<&str> {
        self.saved.name()
    }

    /// Names the connection; an empty name goes back to its database's.
    pub fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        self.saved
            .set_name((!name.is_empty()).then(|| name.to_string()));
        cx.notify();
    }

    /// Its name, with the folder or the user and port when another
    /// connection has the same one.
    pub fn name(&self) -> String {
        let name = self.plain_name();
        if !self.shares_its_name {
            return name;
        }
        let place = match &self.config {
            ConnectionConfig::Sqlite(sqlite) => sqlite
                .path
                .parent()
                .and_then(|folder| folder.file_name())
                .map(|folder| folder.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ConnectionConfig::Postgres(postgres) => {
                format!("{}, port {}", postgres.user, postgres.port)
            }
        };
        format!("{name} ({place})")
    }

    pub(crate) fn product_name(&self) -> &'static str {
        match self.config {
            ConnectionConfig::Sqlite(_) => "SQLite",
            ConnectionConfig::Postgres(_) => "Postgres",
        }
    }

    /// "SQLite · shop.db", for a tab's toolbar.
    pub fn description(&self) -> String {
        format!("{} · {}", self.product_name(), self.name())
    }

    /// Where the database is: a file's folder, or `user@host:port`.
    pub fn location(&self) -> String {
        match &self.config {
            ConnectionConfig::Sqlite(sqlite) => {
                let folder = sqlite.path.parent().unwrap_or(&sqlite.path);
                abbreviate_home(&folder.to_string_lossy())
            }
            ConnectionConfig::Postgres(postgres) => {
                format!("{}@{}:{}", postgres.user, postgres.host, postgres.port)
            }
        }
    }

    pub fn read_only(&self) -> bool {
        match &self.config {
            ConnectionConfig::Sqlite(sqlite) => sqlite.read_only,
            ConnectionConfig::Postgres(postgres) => postgres.read_only,
        }
    }

    /// Whether a tab may open this connection without asking: a local
    /// SQLite file costs nothing and needs no credentials.
    pub fn opens_without_asking(&self) -> bool {
        matches!(self.config, ConnectionConfig::Sqlite(_))
    }

    /// The password for a tab's session: the one typed this session, or else
    /// the Keychain's. The Keychain is only ever updated by the connection.
    pub fn password_for_a_tab(&self) -> Password {
        Password {
            typed: self.password.typed.clone(),
            keychain: KeychainChoice::Untouched,
        }
    }

    /// Takes what the user just entered for this connection (⌘N, ⌘O or a
    /// URL): its options, and a password if one was typed. If the options
    /// changed, or the last connect failed, it's closed, to reconnect with
    /// them.
    pub fn reconfigure(
        &mut self,
        mut saved: SavedConnection,
        password: Password,
        cx: &mut Context<Self>,
    ) {
        // What was entered says how to connect, not what it's called.
        saved.set_name(self.saved.name().map(str::to_string));
        let options_changed = saved != self.saved;
        if password.typed.is_some() || password.keychain != KeychainChoice::Untouched {
            self.password = password;
        }
        self.config = ConnectionConfig::from(&saved);
        self.saved = saved;
        if options_changed || matches!(self.state, State::Failed(_)) {
            self.state = State::Closed;
            self.session = None;
        }
        cx.notify();
    }

    /// Connects, if it isn't open or connecting, and loads the schema.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Open | State::Connecting) {
            return;
        }
        self.state = State::Connecting;
        let (session, connected) =
            SessionHandle::connect(self.config.clone(), self.password.typed.clone());
        let keychain_update = match &self.config {
            ConnectionConfig::Postgres(postgres)
                if self.password.keychain != KeychainChoice::Untouched =>
            {
                Some((
                    postgres.clone(),
                    self.password.typed.clone(),
                    self.password.keychain,
                ))
            }
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let outcome = connected
                .recv_async()
                .await
                .unwrap_or_else(|_| Err(DriverError::new("The database session stopped.")));
            if outcome.is_ok()
                && let Some((postgres, typed, choice)) = keychain_update
            {
                update_keychain(postgres, typed, choice);
            }
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(_) => {
                        crate::shell::trace::connected();
                        // Only the first connect touches the Keychain.
                        this.password.keychain = KeychainChoice::Untouched;
                        this.state = State::Open;
                    }
                    Err(error) => {
                        this.state = State::Failed(error.message);
                        this.session = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.session = Some(session);
        // Queued now, so the worker loads the schema the moment it has connected.
        self.reload_schema(cx);
        cx.notify();
    }

    /// Disconnects. The schema it had stays for completion, as the cached
    /// one does after a restart.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        self.state = State::Closed;
        if let Some(schema) = self.schema.take() {
            self.cached_schema = Some(schema);
        }
        cx.notify();
    }

    /// Reads the schema again, after DDL.
    pub fn reload_schema(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &self.session else {
            return;
        };
        let reply = session.load_schema();
        cx.spawn(async move |this, cx| {
            let loaded = reply
                .recv_async()
                .await
                .unwrap_or_else(|_| Err(DriverError::new("The database session stopped.")));
            let _ = this.update(cx, |this, cx| {
                match loaded {
                    Ok(schema) => {
                        crate::shell::trace::schema_loaded();
                        let first_since_connecting = this.schema.is_none();
                        let schema = Arc::new(schema);
                        crate::database::schema_cache::save(this.saved.key(), schema.clone(), cx);
                        this.schema = Some(schema);
                        // The live schema replaces the cached one; don't keep both.
                        this.cached_schema = None;
                        // Learned once the tables are loaded, never in the way of showing them.
                        if first_since_connecting {
                            this.learn_usage(cx);
                        }
                    }
                    // Only an open connection's error is about reading the
                    // tables; otherwise connecting failed, and says so itself.
                    Err(error) if this.state == State::Open => {
                        this.state =
                            State::Failed(format!("Couldn't read the tables: {}", error.message));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// `path` with the user's home folder written as `~`.
fn abbreviate_home(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Saves (or forgets) the password, off the UI thread: macOS may ask the
/// user for permission first.
fn update_keychain(config: PostgresConfig, typed: Option<String>, choice: KeychainChoice) {
    std::thread::spawn(move || match (choice, typed) {
        (KeychainChoice::Remember, Some(password)) => {
            if let Err(message) = crate::database::keychain::save_password(&config, &password) {
                eprintln!("{message}");
            }
        }
        (KeychainChoice::Forget, _) => crate::database::keychain::forget_password(&config),
        _ => {}
    });
}
