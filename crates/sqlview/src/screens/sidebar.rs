//! The sidebar: the saved connections, each expandable, once open, to its
//! tables and views (and those to their columns), then its functions,
//! indexes, triggers and sequences, in groups. A filter narrows it by name.
//!
//! It's its own view so it only re-renders when a connection or its own
//! state changes, not on every keystroke or every batch of rows.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, Namespace, ObjectKind, Relation, RelationKind, Schema};

use crate::database::connection::{Connection, State};

pub struct Sidebar {
    /// Narrows the tree to names containing its text, in any case.
    filter: Entity<InputState>,
    /// The groups not in their default state, as "connection key|namespace|
    /// group". Tables and Views start open, the others closed; a group in
    /// this set is the other way round.
    toggled_groups: HashSet<String>,
    connections: Vec<Entity<Connection>>,
    /// The connections showing their tables, by key.
    expanded_connections: HashSet<String>,
    /// Relations showing their columns, as (connection key, namespace,
    /// relation), so they stay open when the schema reloads.
    expanded_relations: HashSet<(String, String, String)>,
    /// The connections with tabs open, by key: those can't be removed.
    with_tabs: HashSet<String>,
    /// The workspace folder, and the `.sql` files in it.
    workspace: Option<(PathBuf, crate::files::workspace::Files)>,
    _observing: Vec<Subscription>,
}

/// The user clicked a connection: open it.
pub struct OpenConnection(pub Entity<Connection>);

/// The user picked a file in the workspace.
pub struct OpenFile(pub PathBuf);

/// The user closed the workspace.
pub struct CloseWorkspace;

/// The user chose to remove a saved connection.
pub struct RemoveConnection(pub Entity<Connection>);

/// The user asked to see how something was defined: its `CREATE` statement.
pub struct ShowDefinition {
    pub connection: Entity<Connection>,
    pub sql: String,
}

/// The user picked a relation: the indexes of its namespace and of the
/// relation within it, in the connection's schema.
pub struct OpenRelation {
    pub connection: Entity<Connection>,
    pub namespace: usize,
    pub relation: usize,
}

impl EventEmitter<OpenConnection> for Sidebar {}
impl EventEmitter<OpenRelation> for Sidebar {}
impl EventEmitter<RemoveConnection> for Sidebar {}
impl EventEmitter<ShowDefinition> for Sidebar {}
impl EventEmitter<OpenFile> for Sidebar {}
impl EventEmitter<CloseWorkspace> for Sidebar {}

impl Sidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            filter,
            toggled_groups: HashSet::new(),
            connections: Vec::new(),
            expanded_connections: HashSet::new(),
            expanded_relations: HashSet::new(),
            with_tabs: HashSet::new(),
            workspace: None,
            _observing: Vec::new(),
        }
    }

    /// Shows the workspace's files, or none.
    pub fn set_workspace(
        &mut self,
        workspace: Option<(PathBuf, crate::files::workspace::Files)>,
        cx: &mut Context<Self>,
    ) {
        self.workspace = workspace;
        cx.notify();
    }

    /// The workspace's files that pass the filter, under a heading with the
    /// folder's name.
    fn render_files(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((folder, files)) = &self.workspace else {
            return Vec::new();
        };
        let filter = self.filter_text(cx);
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let folder_name = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // FILES, then the folder's own name as it's written, and a close
        // button centred on the same line.
        let label = muted.opacity(0.8);
        let heading = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .pt(px(10.))
            .pb(px(2.))
            .text_size(px(11.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(label)
                    .child("FILES"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(label)
                    .child(folder_name),
            )
            .child(
                Button::new("close-workspace")
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .tooltip("Close Folder")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CloseWorkspace))),
            )
            .into_any_element();
        let mut elements = vec![heading];
        for (index, path) in files.paths.iter().enumerate() {
            let shown = path
                .strip_prefix(folder)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            if !passes(&shown, &filter) {
                continue;
            }
            let opened = path.clone();
            elements.push(
                div()
                    .id(("file", index))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .mx(px(8.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(theme.radius)
                    .text_sm()
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenFile(opened.clone()))))
                    .child(Icon::new(IconName::File).xsmall().text_color(muted))
                    .child(div().min_w_0().truncate().child(shown))
                    .into_any_element(),
            );
        }
        if files.cut_short {
            elements.push(
                note(
                    format!("Only the first {} files are listed.", files.paths.len()),
                    muted,
                )
                .into_any_element(),
            );
        }
        elements
    }

    /// Whether a group is open: its default, unless the user toggled it.
    fn is_open(&self, group_key: &str, open_by_default: bool) -> bool {
        open_by_default != self.toggled_groups.contains(group_key)
    }

    /// The filter's text, lowercased; empty when there's none.
    fn filter_text(&self, cx: &App) -> String {
        self.filter.read(cx).value().trim().to_lowercase()
    }

    pub fn set_connections(
        &mut self,
        connections: Vec<Entity<Connection>>,
        with_tabs: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self._observing = connections
            .iter()
            .map(|connection| cx.observe(connection, |_, _, cx| cx.notify()))
            .collect();
        self.with_tabs = with_tabs;
        self.connections = connections;
        cx.notify();
    }

    /// Shows `connection`'s tables (once it's open).
    pub fn expand(&mut self, connection: &Entity<Connection>, cx: &mut Context<Self>) {
        self.expanded_connections
            .insert(connection.read(cx).saved().key());
        cx.notify();
    }

    fn click_connection(&mut self, connection: Entity<Connection>, cx: &mut Context<Self>) {
        let key = connection.read(cx).saved().key();
        if self.expanded_connections.remove(&key) {
            cx.notify();
            return;
        }
        self.expanded_connections.insert(key);
        cx.emit(OpenConnection(connection));
        cx.notify();
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shows_tables = self.connections.iter().any(|connection| {
            let connection = connection.read(cx);
            connection.schema().is_some()
                && self
                    .expanded_connections
                    .contains(&connection.saved().key())
        });
        if shows_tables {
            crate::shell::trace::tables_rendered(window);
        }
        let mut rows = self.render_files(cx);
        rows.push(section_heading("Connections".to_string(), cx).into_any_element());
        for index in 0..self.connections.len() {
            rows.extend(self.render_connection(index, cx));
        }
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                div()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(2.))
                    // A soft fill, no border: the brightest line in the
                    // sidebar shouldn't be a field you rarely use.
                    .child(
                        div()
                            .rounded(theme.radius)
                            .bg(theme.muted.opacity(0.6))
                            .child(Input::new(&self.filter).small().appearance(false)),
                    ),
            )
            .child(
                div()
                    .id("sidebar-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(12.))
                    .children(rows),
            )
    }
}

impl Sidebar {
    /// A connection's row, and its tables under it when it's expanded.
    fn render_connection(&self, index: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let connection = self.connections[index].clone();
        let (name, kind, state, key) = {
            let connection = connection.read(cx);
            let kind = match connection.config() {
                ConnectionConfig::Sqlite(_) => "SQLite",
                ConnectionConfig::Postgres(_) => "Postgres",
            };
            let state = connection.state().clone();
            (connection.name(), kind, state, connection.saved().key())
        };
        let expanded = self.expanded_connections.contains(&key);
        let clicked = connection.clone();
        let removed = connection.clone();
        let sidebar = cx.entity().downgrade();
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let dot = match state {
            State::Open => Some(theme.success),
            State::Connecting => Some(theme.warning),
            State::Failed(_) => Some(theme.danger),
            State::Closed => None,
        };
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let row = div()
            .id(("connection", index))
            .flex()
            .items_center()
            .gap(px(6.))
            .pr(px(8.))
            .py(px(5.))
            .rounded(theme.radius)
            .text_sm()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| this.click_connection(clicked.clone(), cx)))
            .test_support()
            .child(Icon::new(chevron).xsmall().text_color(muted))
            .child(
                Icon::default()
                    .path(crate::shell::assets::icon::DATABASE)
                    .small()
                    .text_color(theme.primary),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name),
            )
            .child(div().flex_none().text_xs().text_color(muted).child(kind))
            .children(dot.map(|dot| div().flex_none().size(px(6.)).rounded_full().bg(dot)));
        // Right-click to remove it, once it has no tabs open.
        let has_tabs = self.with_tabs.contains(&key);
        let row = row.context_menu(move |menu, _, _| {
            if has_tabs {
                // Removing it would take its tabs' SQL with it.
                return menu.item(
                    PopupMenuItem::new("Remove Connection (close its tabs first)").disabled(true),
                );
            }
            let (sidebar, removed) = (sidebar.clone(), removed.clone());
            menu.item(
                PopupMenuItem::new("Remove Connection").on_click(move |_, _, cx| {
                    let _ = sidebar.update(cx, |_, cx| cx.emit(RemoveConnection(removed.clone())));
                }),
            )
        });
        let mut elements = vec![row.into_any_element()];
        if expanded {
            elements.extend(self.render_contents(&connection, index, &key, cx));
        }
        elements
    }

    fn render_contents(
        &self,
        connection: &Entity<Connection>,
        connection_index: usize,
        connection_key: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (state, schema) = {
            let connection = connection.read(cx);
            (connection.state().clone(), connection.schema().cloned())
        };
        let schema: Arc<Schema> = match (state, schema) {
            (State::Failed(message), _) => {
                return vec![note(message, cx.theme().danger).into_any_element()];
            }
            (_, Some(schema)) => schema,
            (_, None) => {
                return vec![
                    note("Connecting…".into(), cx.theme().muted_foreground).into_any_element(),
                ];
            }
        };

        let filter = self.filter_text(cx);
        let mut elements = Vec::new();
        for (namespace_index, namespace) in schema.namespaces.iter().enumerate() {
            let place = NamespacePlace {
                connection,
                connection_index,
                connection_key,
                namespace,
                namespace_index,
                named: schema.namespaces.len() > 1,
                filter: &filter,
            };
            elements.extend(self.render_namespace(&place, cx));
        }
        elements
    }

    /// A namespace's groups: its tables and views, open to begin with, then
    /// its functions, indexes, triggers and sequences, which open on a click
    /// (or when filtering).
    fn render_namespace(&self, place: &NamespacePlace, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        for (label, kinds) in [
            ("Tables", &[RelationKind::Table][..]),
            (
                "Views",
                &[RelationKind::View, RelationKind::MaterializedView][..],
            ),
        ] {
            let relations: Vec<(usize, &Relation)> = place
                .namespace
                .relations
                .iter()
                .enumerate()
                .filter(|(_, relation)| {
                    kinds.contains(&relation.kind) && passes(&relation.name, place.filter)
                })
                .collect();
            elements.extend(self.render_group(
                place,
                label,
                relations.len(),
                true,
                cx,
                |this, _, cx| {
                    relations
                        .into_iter()
                        .map(|(index, relation)| {
                            this.render_relation(place, index, relation, cx)
                                .into_any_element()
                        })
                        .collect()
                },
            ));
        }
        for group in [
            Group::Functions,
            Group::Indexes,
            Group::Triggers,
            Group::Sequences,
        ] {
            let count = group_count(place.namespace, group, place.filter);
            elements.extend(self.render_group(
                place,
                group.label(),
                count,
                false,
                cx,
                |this, id, cx| {
                    group_members(place.namespace, group, place.filter)
                        .into_iter()
                        .enumerate()
                        .map(|(index, member)| {
                            this.render_member(
                                format!("{id}:{index}"),
                                member,
                                place.connection,
                                cx,
                            )
                        })
                        .collect()
                },
            ));
        }
        elements
    }

    /// A group's heading and, while it's open, its rows; nothing when it has
    /// no members. `rows` gets the group's element id, and runs only for an
    /// open group: a closed group of thousands of functions costs a count.
    fn render_group(
        &self,
        place: &NamespacePlace,
        label: &str,
        count: usize,
        open_by_default: bool,
        cx: &mut Context<Self>,
        rows: impl FnOnce(&Self, &str, &mut Context<Self>) -> Vec<AnyElement>,
    ) -> Vec<AnyElement> {
        if count == 0 {
            return Vec::new();
        }
        // Remembered by the connection's key; named on screen by its place,
        // so ids stay short and predictable.
        let group_key = format!("{}|{}|{label}", place.connection_key, place.namespace.name);
        let id = format!(
            "{}:{:?}:{label}",
            place.connection_index, place.namespace.name
        );
        let open = !place.filter.is_empty() || self.is_open(&group_key, open_by_default);
        let heading = if place.named {
            format!("{} · {label}", place.namespace.name)
        } else {
            label.to_string()
        };
        let mut elements =
            vec![self.render_group_heading(&group_key, &id, heading, count, open, cx)];
        if open {
            elements.extend(rows(self, &id, cx));
        }
        elements
    }

    /// A table or view, and its columns when it's expanded.
    fn render_relation(
        &self,
        place: &NamespacePlace,
        relation_index: usize,
        relation: &Relation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (connection, connection_index) = (place.connection, place.connection_index);
        let (namespace_name, namespace) = (place.namespace.name.as_str(), place.namespace_index);
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        // Debug formatting quotes both names, so no two relations share an id.
        let id = format!("{connection_index}:{namespace_name:?}.{:?}", relation.name);
        let key = (
            place.connection_key.to_string(),
            namespace_name.to_string(),
            relation.name.clone(),
        );
        let expanded = self.expanded_relations.contains(&key);
        let opened = connection.clone();
        let names = (namespace_name.to_string(), relation.name.clone());
        let sidebar = cx.entity().downgrade();
        let shown = connection.clone();
        let icon = if relation.kind == RelationKind::Table {
            crate::shell::assets::icon::TABLE
        } else {
            crate::shell::assets::icon::VIEW
        };
        let chevron = if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };

        let row = div()
            .id(SharedString::from(format!("relation:{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenRelation {
                    connection: opened.clone(),
                    namespace,
                    relation: relation_index,
                });
            }))
            .test_support()
            .child(
                div()
                    .id(SharedString::from(format!("expand:{id}")))
                    .p(px(2.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if !this.expanded_relations.remove(&key) {
                            this.expanded_relations.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .test_support()
                    .child(Icon::new(chevron).xsmall().text_color(muted)),
            )
            .child(Icon::default().path(icon).xsmall().text_color(muted))
            .child(div().truncate().child(relation.name.clone()));

        // Right-click for its definition, when the database keeps one. It's
        // worked out when the menu opens, not on every render.
        let row = row.context_menu(move |menu, _, cx| {
            let Some(sql) = relation_definition(&shown, &names.0, &names.1, cx) else {
                return menu;
            };
            let (sidebar, shown) = (sidebar.clone(), shown.clone());
            menu.item(
                PopupMenuItem::new("Show Definition").on_click(move |_, _, cx| {
                    let event = ShowDefinition {
                        connection: shown.clone(),
                        sql: sql.clone(),
                    };
                    let _ = sidebar.update(cx, |_, cx| cx.emit(event));
                }),
            )
        });
        div().flex().flex_col().child(row).when(expanded, |list| {
            list.children(relation.columns.iter().map(|column| {
                let is_key = relation.primary_key.contains(&column.name);
                let is_reference = relation
                    .foreign_keys
                    .iter()
                    .any(|key| key.columns.contains(&column.name));
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(58.))
                    .pr(px(8.))
                    .py(px(2.))
                    .text_xs()
                    .child(div().truncate().child(column.name.clone()))
                    .when(is_key, |line| line.child(key_badge("PK", cx)))
                    .when(is_reference, |line| line.child(key_badge("FK", cx)))
                    .child(
                        div()
                            .ml_auto()
                            .flex_none()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.))
                            .text_color(muted.opacity(0.75))
                            .child(column.type_name.to_lowercase()),
                    )
            }))
        })
    }
}

/// A table's or view's `CREATE` statement. Postgres gives a view's query
/// alone, so it's wrapped in `CREATE VIEW`.
fn relation_definition(
    connection: &Entity<Connection>,
    namespace: &str,
    name: &str,
    cx: &App,
) -> Option<String> {
    let schema = connection.read(cx).schema()?;
    let relation = schema.relation(namespace, name)?;
    let definition = relation.definition.as_ref()?;
    if definition.trim_start().to_uppercase().starts_with("CREATE") {
        return Some(definition.clone());
    }
    let dialect = connection.read(cx).config().dialect();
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

/// One namespace of an expanded connection, and what its rows need to know:
/// keys to remember what's open, places for element ids, and the filter.
struct NamespacePlace<'a> {
    connection: &'a Entity<Connection>,
    connection_index: usize,
    connection_key: &'a str,
    namespace: &'a Namespace,
    namespace_index: usize,
    /// Whether headings name the namespace, as they do when there are several.
    named: bool,
    /// The filter's text, lowercased.
    filter: &'a str,
}

/// The groups under each schema, after its tables and views.
#[derive(Clone, Copy)]
enum Group {
    Functions,
    Indexes,
    Triggers,
    Sequences,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Group::Functions => "Functions",
            Group::Indexes => "Indexes",
            Group::Triggers => "Triggers",
            Group::Sequences => "Sequences",
        }
    }

    /// The kind of schema object the group lists; `None` for functions.
    fn object_kind(self) -> Option<ObjectKind> {
        match self {
            Group::Functions => None,
            Group::Indexes => Some(ObjectKind::Index),
            Group::Triggers => Some(ObjectKind::Trigger),
            Group::Sequences => Some(ObjectKind::Sequence),
        }
    }
}

/// Whether `name` passes the filter (lowercased; empty passes everything).
fn passes(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

/// How many of the group's members pass the filter.
fn group_count(namespace: &Namespace, group: Group, filter: &str) -> usize {
    match group.object_kind() {
        None => namespace
            .functions
            .iter()
            .filter(|function| passes(&function.name, filter))
            .count(),
        Some(kind) => namespace
            .objects
            .iter()
            .filter(|object| object.kind == kind && passes(&object.name, filter))
            .count(),
    }
}

/// The group's members that pass the filter, as rows to show.
fn group_members(namespace: &Namespace, group: Group, filter: &str) -> Vec<Member> {
    match group.object_kind() {
        None => namespace
            .functions
            .iter()
            .filter(|function| passes(&function.name, filter))
            .map(|function| Member {
                name: function.name.clone(),
                detail: Some(format!("({})", function.arguments)),
                definition: function.definition.clone(),
            })
            .collect(),
        Some(kind) => namespace
            .objects
            .iter()
            .filter(|object| object.kind == kind && passes(&object.name, filter))
            .map(|object| Member {
                name: object.name.clone(),
                detail: object.table.clone(),
                definition: object.definition.clone(),
            })
            .collect(),
    }
}

/// A function, index, trigger or sequence, as a group lists it.
struct Member {
    name: String,
    /// Shown muted after the name: a function's arguments, an index's table.
    detail: Option<String>,
    definition: Option<String>,
}

impl Sidebar {
    /// A group's heading, which opens or closes it: "INDEXES  12".
    fn render_group_heading(
        &self,
        group: &str,
        id: &str,
        label: String,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggled = group.to_string();
        div()
            .id(SharedString::from(format!("group:{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(6.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(3.))
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                // While filtering every group shows its matches; a click then
                // would flip it out of sight, to surprise once the filter clears.
                if !this.filter_text(cx).is_empty() {
                    return;
                }
                if !this.toggled_groups.remove(&toggled) {
                    this.toggled_groups.insert(toggled.clone());
                }
                cx.notify();
            }))
            .test_support()
            .child(Icon::new(chevron).xsmall().text_color(muted))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted.opacity(0.8))
                    .child(label.to_uppercase()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(muted.opacity(0.6))
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    /// One member of a group; clicking it shows its definition.
    fn render_member(
        &self,
        id: String,
        member: Member,
        connection: &Entity<Connection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (hover, muted) = (theme.list_hover, theme.muted_foreground);
        let shown = connection.clone();
        let definition = member.definition.clone();
        div()
            .id(SharedString::from(format!("member:{id}")))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(34.))
            .pr(px(8.))
            .py(px(3.))
            .rounded(theme.radius)
            .text_sm()
            .when(definition.is_some(), |row| {
                row.cursor_pointer().hover(move |style| style.bg(hover))
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(sql) = definition.clone() {
                    cx.emit(ShowDefinition {
                        connection: shown.clone(),
                        sql,
                    });
                }
            }))
            .test_support()
            .child(
                div()
                    .flex_none()
                    .max_w(px(150.))
                    .truncate()
                    .child(member.name),
            )
            .children(member.detail.map(|detail| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted.opacity(0.75))
                    .child(detail)
            }))
            .into_any_element()
    }
}

/// A small tag next to a key column: teal for a primary key, violet for a
/// foreign key, the brand's two outer colours.
fn key_badge(label: &'static str, cx: &App) -> impl IntoElement {
    let dark = cx.theme().mode.is_dark();
    let color = match (label, dark) {
        ("PK", true) => rgb(0x4FE3C1),
        ("PK", false) => rgb(0x0E9F85),
        (_, true) => rgb(0xB39DFF),
        (_, false) => rgb(0x6B46D9),
    };
    let color: Hsla = color.into();
    div()
        .flex_none()
        .h(px(14.))
        .px(px(4.))
        .flex()
        .items_center()
        .rounded(px(3.))
        .bg(color.opacity(0.13))
        .text_color(color)
        .text_size(px(9.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn section_heading(text: String, cx: &App) -> impl IntoElement {
    div()
        .px(px(8.))
        .pt(px(12.))
        .pb(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground.opacity(0.8))
        .child(text.to_uppercase())
}

fn note(text: String, color: Hsla) -> impl IntoElement {
    div()
        .pl(px(32.))
        .pr(px(8.))
        .py(px(4.))
        .text_sm()
        .text_color(color)
        .child(text)
}
