//! The sidebar: the workspace's files, then the saved connections, each
//! opening to its schemas, their tables and views (and those to their
//! columns), functions, indexes, triggers and sequences. A filter narrows
//! it by name.
//!
//! `tree` works out which rows show; this file holds what's opened and what
//! a click does; `render` draws the rows, only those on screen.
//!
//! It's its own view so it only re-renders when a connection or its own
//! state changes, not on every keystroke or every batch of rows.

mod render;
mod tree;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use sqlview_driver::{Namespace, Relation, RelationKind, Schema};

use crate::database::connection::{Connection, ConnectionList, State};
use crate::files::workspace::Files;
use tree::{Group, Opened, Place, Row};

pub struct Sidebar {
    /// Narrows the tree to names containing its text, in any case.
    filter: Entity<InputState>,
    connections: Vec<Entity<Connection>>,
    /// What the user has opened and closed.
    opened: Opened,
    /// The connections with tabs open, by key: those can't be removed.
    with_tabs: HashSet<String>,
    workspace: Option<Workspace>,
    /// The rows showing, as last worked out; the list draws from them.
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    _following: Vec<Subscription>,
}

/// The workspace folder, and its `.sql` files as listed.
struct Workspace {
    folder: PathBuf,
    files: Files,
    /// Each file's path within the folder, as shown.
    names: Vec<String>,
}

/// What the user asked for in the sidebar, for the window to do.
pub enum SidebarEvent {
    /// A new query tab on the connection.
    NewQuery(Entity<Connection>),
    /// Close the connection, and every tab's session on it.
    Disconnect(Entity<Connection>),
    /// Give the connection a name of the user's own.
    RenameConnection(Entity<Connection>),
    /// Change a saved Postgres connection's settings.
    EditConnection(Entity<Connection>),
    /// Forget the saved connection; only one with no tabs open offers it.
    RemoveConnection(Entity<Connection>),
    /// A table or view was picked: show its rows.
    OpenRelation {
        connection: Entity<Connection>,
        namespace: String,
        relation: String,
    },
    /// Show SQL in a new query tab: a definition, or a query to start from.
    ShowSql {
        connection: Entity<Connection>,
        sql: String,
    },
    /// A file of the workspace was picked.
    OpenFile(PathBuf),
    /// Stop working in the workspace folder.
    CloseWorkspace,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(list: Entity<ConnectionList>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&list, |this, list, cx| {
            let connections = list.read(cx).all().to_vec();
            this.follow(connections, cx);
        })
        .detach();
        Self {
            filter,
            connections: Vec::new(),
            opened: Opened::default(),
            with_tabs: HashSet::new(),
            workspace: None,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            _following: Vec::new(),
        }
    }

    /// Lists `connections`, redrawing when one of them changes.
    fn follow(&mut self, connections: Vec<Entity<Connection>>, cx: &mut Context<Self>) {
        self._following = connections
            .iter()
            .map(|connection| cx.observe(connection, |_, _, cx| cx.notify()))
            .collect();
        self.connections = connections;
        cx.notify();
    }

    /// Which connections have tabs open, by key: those can't be removed.
    pub fn set_with_tabs(&mut self, with_tabs: HashSet<String>, cx: &mut Context<Self>) {
        if with_tabs != self.with_tabs {
            self.with_tabs = with_tabs;
            cx.notify();
        }
    }

    /// Shows the workspace's files, or none.
    pub fn set_workspace(&mut self, workspace: Option<(PathBuf, Files)>, cx: &mut Context<Self>) {
        self.workspace = workspace.map(|(folder, files)| {
            let shown = |path: &PathBuf| {
                let within = path.strip_prefix(&folder).unwrap_or(path);
                within.to_string_lossy().into_owned()
            };
            Workspace {
                names: files.paths.iter().map(shown).collect(),
                folder,
                files,
            }
        });
        cx.notify();
    }

    /// Shows `connection`'s schema (once it's open).
    pub fn expand(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        self.opened
            .open_connection(&connection.read(cx).saved().key());
        cx.notify();
    }

    /// The filter's text, lowercased; empty when there's none.
    fn filter_text(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }

    /// A click on a connection opens it, connecting it, or folds it away.
    /// Folding never disconnects: that's in its menu.
    fn click_connection(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get(index).cloned() else {
            return;
        };
        let key = connection.read(cx).saved().key();
        if self.opened.toggle_connection(&key) {
            connection.update(cx, |connection, cx| connection.open(cx));
        }
        cx.notify();
    }

    fn toggle_schema(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some((key, schema)) = self.schema_at(place, cx) else {
            return;
        };
        if let Some(namespace) = schema.namespaces.get(place.namespace) {
            self.opened.toggle_schema(&key, &namespace.name);
            cx.notify();
        }
    }

    fn toggle_group(&mut self, place: Place, group: Group, cx: &mut Context<Self>) {
        // While filtering every group shows its matches; a click then would
        // flip it out of sight, to surprise once the filter clears.
        if !self.filter_text(cx).is_empty() {
            return;
        }
        let Some((key, schema)) = self.schema_at(place, cx) else {
            return;
        };
        if let Some(namespace) = schema.namespaces.get(place.namespace) {
            self.opened.toggle_group(&key, &namespace.name, group);
            cx.notify();
        }
    }

    fn toggle_relation(&mut self, place: Place, relation: usize, cx: &mut Context<Self>) {
        let Some((key, schema)) = self.schema_at(place, cx) else {
            return;
        };
        if let Some((namespace, relation)) = relation_at(&schema, place, relation) {
            self.opened
                .toggle_relation(&key, &namespace.name, &relation.name);
            cx.notify();
        }
    }

    fn open_relation(&mut self, place: Place, relation: usize, cx: &mut Context<Self>) {
        let Some((_, schema)) = self.schema_at(place, cx) else {
            return;
        };
        let Some(connection) = self.connections.get(place.connection) else {
            return;
        };
        if let Some((namespace, relation)) = relation_at(&schema, place, relation) {
            cx.emit(SidebarEvent::OpenRelation {
                connection: connection.clone(),
                namespace: namespace.name.clone(),
                relation: relation.name.clone(),
            });
        }
    }

    /// The key and the schema of the connection `place` is in.
    fn schema_at(&self, place: Place, cx: &App) -> Option<(String, Arc<Schema>)> {
        let connection = self.connections.get(place.connection)?.read(cx);
        Some((connection.saved().key(), connection.schema()?.clone()))
    }
}

/// The namespace at `place` and its relation `relation`.
fn relation_at(schema: &Schema, place: Place, relation: usize) -> Option<(&Namespace, &Relation)> {
    let namespace = schema.namespaces.get(place.namespace)?;
    Some((namespace, namespace.relations.get(relation)?))
}

/// A connection's schema as the tree lists it: none while it's connecting
/// or after it failed, when a note says so instead.
fn listed_schema(connection: &Connection) -> Option<&Arc<Schema>> {
    match connection.state() {
        State::Failed(_) => None,
        _ => connection.schema(),
    }
}

/// A table's or view's `CREATE` statement. Postgres gives a view's query
/// alone, so it's wrapped in `CREATE VIEW`.
fn relation_definition(
    connection: &Connection,
    namespace: &str,
    relation: &Relation,
) -> Option<String> {
    let definition = relation.definition.as_ref()?;
    if definition.trim_start().to_uppercase().starts_with("CREATE") {
        return Some(definition.clone());
    }
    let dialect = connection.config().dialect();
    let name = dialect.qualified_name(namespace, &relation.name);
    let kind = if relation.kind == RelationKind::MaterializedView {
        "MATERIALIZED VIEW"
    } else {
        "VIEW"
    };
    Some(format!(
        "CREATE {kind} {name} AS\n{}",
        definition.trim_start()
    ))
}
