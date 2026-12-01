//! Drawing the sidebar: the filter, then the rows `tree` listed, of which
//! only those on screen are built.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, RelationKind, Schema};

use crate::database::connection::State;
use crate::shell::actions::{ConnectToPostgres, OpenSqliteFile};
use crate::shell::assets::icon;

use super::tree::{self, Group, Listed, ListedFiles, Place, Row};
use super::{Sidebar, SidebarEvent, listed_schema, relation_definition};

/// Every row is this tall: the list draws only the rows on screen, and
/// finds them by arithmetic.
const ROW_HEIGHT: Pixels = px(26.);
/// How far each level of the tree is indented.
const INDENT: f32 = 14.;

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rows = self.list_rows(cx);
        let shows_tables = self.rows.iter().any(|row| matches!(row, Row::Group { .. }));
        if shows_tables {
            crate::shell::trace::tables_rendered(window);
        }
        let rows = uniform_list(
            "sidebar-rows",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .map(|index| this.render_row(index, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .px(px(8.))
        .pb(px(12.));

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
                    .pb(px(6.))
                    // A soft fill, no border: the brightest line in the
                    // sidebar shouldn't be a field you rarely use.
                    .child(
                        div()
                            .rounded(theme.radius)
                            .bg(theme.muted.opacity(0.6))
                            .child(Input::new(&self.filter).small().appearance(false)),
                    ),
            )
            .child(rows)
    }
}

impl Sidebar {
    /// The rows to show now, from the connections as they are.
    fn list_rows(&self, cx: &App) -> Vec<Row> {
        let filter = self.filter_text(cx);
        let connections: Vec<(String, Option<Arc<Schema>>, &'static str)> = self
            .connections
            .iter()
            .map(|connection| {
                let connection = connection.read(cx);
                (
                    connection.saved().key(),
                    listed_schema(connection).cloned(),
                    connection.config().dialect().default_namespace(),
                )
            })
            .collect();
        let listed: Vec<Listed> = connections
            .iter()
            .map(|(key, schema, default_namespace)| Listed {
                key,
                schema: schema.as_deref(),
                default_namespace,
            })
            .collect();
        let files = self.workspace.as_ref().map(|workspace| ListedFiles {
            names: &workspace.names,
            cut_short: workspace.files.cut_short,
        });
        tree::rows(files.as_ref(), &listed, &self.opened, &filter)
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else {
            return div().h(ROW_HEIGHT).into_any_element();
        };
        match row {
            Row::FilesHeading => self.render_files_heading(cx),
            Row::File(file) => self.render_file(file, cx),
            Row::FilesCutShort => self.render_files_cut_short(cx),
            Row::ConnectionsHeading => self.render_connections_heading(cx),
            Row::Connection(connection) => self.render_connection(connection, cx),
            Row::Note { connection } => self.render_note(connection, cx),
            Row::Schema { place, open } => self.render_schema(place, open, cx),
            Row::Group {
                place,
                group,
                count,
                open,
            } => self.render_group(place, group, count, open, cx),
            Row::Relation {
                place,
                relation,
                open,
            } => self.render_relation(place, relation, open, cx),
            Row::Column {
                place,
                relation,
                column,
            } => self.render_column(place, relation, column, cx),
            Row::Member {
                place,
                group,
                member,
            } => self.render_member(place, group, member, cx),
        }
        .unwrap_or_else(|| div().h(ROW_HEIGHT).into_any_element())
    }

    /// FILES, then the folder's own name as it's written, and a close button.
    fn render_files_heading(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let folder = &self.workspace.as_ref()?.folder;
        let folder_name = folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let label = cx.theme().muted_foreground.opacity(0.8);
        let heading = heading_row()
            .child(heading_label("FILES", label))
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
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::CloseWorkspace))),
            );
        Some(heading.into_any_element())
    }

    fn render_file(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let workspace = self.workspace.as_ref()?;
        let name = workspace.names.get(index)?.clone();
        let opened = workspace.files.paths.get(index)?.clone();
        let muted = cx.theme().muted_foreground;
        let row = clickable_row(("file", index), 0, cx)
            .on_click(
                cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::OpenFile(opened.clone()))),
            )
            .test_support()
            .child(Icon::new(IconName::File).xsmall().text_color(muted))
            .child(div().min_w_0().truncate().child(name));
        Some(row.into_any_element())
    }

    fn render_files_cut_short(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let listed = self.workspace.as_ref()?.files.paths.len();
        let note = plain_row(0)
            .text_color(cx.theme().muted_foreground)
            .child(format!("Only the first {listed} files are listed."));
        Some(note.into_any_element())
    }

    /// CONNECTIONS, and a + that adds one.
    fn render_connections_heading(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = cx.theme().muted_foreground.opacity(0.8);
        let add = Button::new("add-connection")
            .icon(IconName::Plus)
            .ghost()
            .xsmall()
            .tooltip("Add a connection")
            .dropdown_menu_with_anchor(Anchor::TopRight, |menu, _, _| {
                menu.menu("Open SQLite File…", Box::new(OpenSqliteFile))
                    .menu("New Postgres Connection…", Box::new(ConnectToPostgres))
            });
        let heading = heading_row()
            .child(heading_label("CONNECTIONS", label))
            .child(div().flex_1())
            .child(add);
        Some(heading.into_any_element())
    }

    /// A connection: its name, what it is, a dot for how it is, and on
    /// hover a + for a new query tab on it.
    fn render_connection(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let connection = self.connections.get(index)?.clone();
        let (name, kind, state, key) = {
            let connection = connection.read(cx);
            let kind = match connection.config() {
                ConnectionConfig::Sqlite(_) => "SQLite",
                ConnectionConfig::Postgres(_) => "Postgres",
            };
            let state = connection.state().clone();
            (connection.name(), kind, state, connection.saved().key())
        };
        let open = self.opened.connection_is_open(&key);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let dot = match state {
            State::Open => Some(theme.success),
            State::Connecting => Some(theme.warning),
            State::Failed(_) => Some(theme.danger),
            State::Closed => None,
        };
        let queried = connection.clone();
        let new_query = div()
            .flex_none()
            .invisible()
            .group_hover("sidebar-row", |style| style.visible())
            .child(
                Button::new(("new-query", index))
                    .icon(Icon::default().path(icon::NEW_QUERY))
                    .ghost()
                    .xsmall()
                    .tooltip("New query")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(SidebarEvent::NewQuery(queried.clone()));
                    })),
            );
        let row = clickable_row(("connection", index), 0, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.click_connection(index, cx)))
            .test_support()
            .child(chevron(open, muted))
            .child(
                Icon::default()
                    .path(icon::DATABASE)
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
            .child(new_query)
            .child(div().flex_none().text_xs().text_color(muted).child(kind))
            .children(dot.map(|dot| div().flex_none().size(px(6.)).rounded_full().bg(dot)));

        let is_open = matches!(state, State::Open | State::Connecting);
        // A SQLite connection is its file: there's nothing to edit.
        let can_edit = kind == "Postgres";
        let has_tabs = self.with_tabs.contains(&key);
        let sidebar = cx.entity().downgrade();
        let row = row.context_menu(move |menu, _, _| {
            // Each item tells the sidebar what was asked of this connection.
            let ask = |label: &'static str, event: fn(Entity<_>) -> SidebarEvent| {
                let (sidebar, connection) = (sidebar.clone(), connection.clone());
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = sidebar.update(cx, |_, cx| cx.emit(event(connection.clone())));
                })
            };
            let reconnect = {
                let connection = connection.clone();
                PopupMenuItem::new("Connect").on_click(move |_, _, cx| {
                    connection.update(cx, |connection, cx| connection.open(cx));
                })
            };
            let refresh = {
                let connection = connection.clone();
                PopupMenuItem::new("Refresh")
                    .disabled(!is_open)
                    .on_click(move |_, _, cx| {
                        connection.update(cx, |connection, cx| connection.reload_schema(cx));
                    })
            };
            let remove = if has_tabs {
                // Removing it would take its tabs' SQL with it.
                PopupMenuItem::new("Remove Connection (close its tabs first)").disabled(true)
            } else {
                ask("Remove Connection", SidebarEvent::RemoveConnection)
            };
            menu.item(ask("New Query", SidebarEvent::NewQuery))
                .separator()
                .item(if is_open {
                    ask("Disconnect", SidebarEvent::Disconnect)
                } else {
                    reconnect
                })
                .item(refresh)
                .separator()
                .item(ask("Rename…", SidebarEvent::RenameConnection))
                .when(can_edit, |menu| {
                    menu.item(ask("Edit Connection…", SidebarEvent::EditConnection))
                })
                .item(remove)
        });
        Some(row.into_any_element())
    }

    /// Under an open connection with no schema to show: that it's
    /// connecting, that it was disconnected, or why it couldn't connect. A
    /// click on either of the last two connects.
    fn render_note(&self, index: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let connection = self.connections.get(index)?.clone();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (text, color, hint) = match connection.read(cx).state() {
            State::Failed(message) => (message.clone(), theme.danger, Some("click to try again")),
            State::Closed => ("Not connected".to_string(), muted, Some("click to connect")),
            _ => ("Connecting…".to_string(), muted, None),
        };
        let full_text = SharedString::from(text.clone());
        let note = plain_row(1)
            .id(("note", index))
            .text_color(color)
            .child(div().min_w_0().truncate().child(text))
            .when_some(hint, |note, hint| {
                note.cursor_pointer()
                    .tooltip(move |window, cx| {
                        Tooltip::new(format!("{full_text} · {hint}")).build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        connection.update(cx, |connection, cx| connection.open(cx));
                    })
            });
        Some(note.into_any_element())
    }

    fn render_schema(
        &self,
        place: Place,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, schema) = self.schema_at(place, cx)?;
        let name = schema.namespaces.get(place.namespace)?.name.clone();
        let muted = cx.theme().muted_foreground;
        let id = SharedString::from(format!("schema:{}:{name}", place.connection));
        let row = clickable_row(id, place.depth, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_schema(place, cx)))
            .test_support()
            .child(chevron(open, muted))
            .child(Icon::new(IconName::Folder).xsmall().text_color(muted))
            .child(div().min_w_0().truncate().child(name));
        Some(row.into_any_element())
    }

    /// A group's heading, which opens or closes it: "INDEXES  12".
    fn render_group(
        &self,
        place: Place,
        group: Group,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, schema) = self.schema_at(place, cx)?;
        let namespace = &schema.namespaces.get(place.namespace)?.name;
        let muted = cx.theme().muted_foreground;
        let id = SharedString::from(format!(
            "group:{}:{namespace}:{}",
            place.connection,
            group.label()
        ));
        let row = clickable_row(id, place.depth, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(place, group, cx)))
            .test_support()
            .child(chevron(open, muted))
            .child(heading_label(group.label(), muted.opacity(0.8)))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(muted.opacity(0.6))
                    .child(count.to_string()),
            );
        Some(row.into_any_element())
    }

    /// A table or view. A click shows its rows; the chevron, its columns.
    fn render_relation(
        &self,
        place: Place,
        relation_index: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, schema) = self.schema_at(place, cx)?;
        let (namespace, relation) = super::relation_at(&schema, place, relation_index)?;
        let connection = self.connections.get(place.connection)?.clone();
        let muted = cx.theme().muted_foreground;
        let relation_icon = if relation.kind == RelationKind::Table {
            icon::TABLE
        } else {
            icon::VIEW
        };
        let named = format!("{}:{}.{}", place.connection, namespace.name, relation.name);
        let columns = div()
            .id(SharedString::from(format!("expand:{named}")))
            .p(px(2.))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_relation(place, relation_index, cx);
            }))
            .test_support()
            .child(chevron(open, muted));
        let row = clickable_row(
            SharedString::from(format!("relation:{named}")),
            place.depth,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.open_relation(place, relation_index, cx)))
        .test_support()
        .child(columns)
        .child(
            Icon::default()
                .path(relation_icon)
                .xsmall()
                .text_color(muted),
        )
        .child(div().min_w_0().truncate().child(relation.name.clone()));

        // Worked out when the menu opens, not on every render.
        let sidebar = cx.entity().downgrade();
        let row = row.context_menu(move |menu, _, cx| {
            let Some((namespace, relation)) = super::relation_at(&schema, place, relation_index)
            else {
                return menu;
            };
            let reader = connection.read(cx);
            let name = reader
                .config()
                .dialect()
                .qualified_name(&namespace.name, &relation.name);
            let show = |label: &'static str, sql: String| {
                let (sidebar, connection) = (sidebar.clone(), connection.clone());
                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let event = SidebarEvent::ShowSql {
                        connection: connection.clone(),
                        sql: sql.clone(),
                    };
                    let _ = sidebar.update(cx, |_, cx| cx.emit(event));
                })
            };
            let query = show(
                "Query in New Tab",
                format!("SELECT *\nFROM {name}\nLIMIT 100;"),
            );
            let definition = relation_definition(reader, &namespace.name, relation)
                .map(|sql| show("Show Definition", sql));
            let copied = relation.name.clone();
            let copy_name = PopupMenuItem::new("Copy Name").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
            let menu = menu.item(query);
            let menu = match definition {
                Some(definition) => menu.item(definition),
                None => menu,
            };
            menu.separator().item(copy_name)
        });
        Some(row.into_any_element())
    }

    fn render_column(
        &self,
        place: Place,
        relation: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, schema) = self.schema_at(place, cx)?;
        let (_, relation) = super::relation_at(&schema, place, relation)?;
        let column = relation.columns.get(column)?;
        let is_key = relation.primary_key.contains(&column.name);
        let is_reference = relation
            .foreign_keys
            .iter()
            .any(|key| key.columns.contains(&column.name));
        let theme = cx.theme();
        // Past the relation's own chevron and icon, under its name.
        let line = plain_row(place.depth + 2)
            .text_xs()
            .child(div().min_w_0().truncate().child(column.name.clone()))
            .when(is_key, |line| line.child(key_badge("PK", cx)))
            .when(is_reference, |line| line.child(key_badge("FK", cx)))
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground.opacity(0.75))
                    .child(column.type_name.to_lowercase()),
            );
        Some(line.into_any_element())
    }

    /// A function, index, trigger or sequence; clicking it shows its definition.
    fn render_member(
        &self,
        place: Place,
        group: Group,
        member: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, schema) = self.schema_at(place, cx)?;
        let namespace = schema.namespaces.get(place.namespace)?;
        let connection = self.connections.get(place.connection)?.clone();
        // Shown muted after the name: a function's arguments, an index's table.
        let (name, detail, definition) = if group == Group::Functions {
            let function = namespace.functions.get(member)?;
            let arguments = Some(format!("({})", function.arguments));
            (&function.name, arguments, &function.definition)
        } else {
            let object = namespace.objects.get(member)?;
            (&object.name, object.table.clone(), &object.definition)
        };
        let glyph = match group {
            Group::Functions => icon::FUNCTION,
            Group::Triggers => icon::TRIGGER,
            Group::Sequences => icon::SEQUENCE,
            _ => icon::INDEX,
        };
        let muted = cx.theme().muted_foreground;
        let id = SharedString::from(format!(
            "member:{}:{}:{}:{member}",
            place.connection,
            namespace.name,
            group.label()
        ));
        let sql = definition.clone();
        let has_definition = sql.is_some();
        let row = plain_row(place.depth)
            .id(id)
            .rounded(cx.theme().radius)
            .when(has_definition, |row| {
                let hover = cx.theme().list_hover;
                row.cursor_pointer().hover(move |style| style.bg(hover))
            })
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(sql) = sql.clone() {
                    cx.emit(SidebarEvent::ShowSql {
                        connection: connection.clone(),
                        sql,
                    });
                }
            }))
            .test_support()
            // In line with a table's icon: a table has a chevron before it.
            .child(div().w(px(16.)).flex_none())
            .child(Icon::default().path(glyph).xsmall().text_color(muted))
            .child(
                div()
                    .flex_none()
                    .max_w(px(150.))
                    .truncate()
                    .child(name.clone()),
            )
            .children(detail.map(|detail| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted.opacity(0.75))
                    .child(detail)
            }));
        Some(row.into_any_element())
    }
}

/// A row of the list, indented `depth` levels.
fn plain_row(depth: usize) -> Div {
    div()
        .h(ROW_HEIGHT)
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .pl(px(4. + depth as f32 * INDENT))
        .pr(px(8.))
        .text_sm()
}

/// A row that does something when clicked. (`test_support` goes on after
/// its `on_click`, so the offscreen tests can click it.)
fn clickable_row(id: impl Into<ElementId>, depth: usize, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.list_hover;
    plain_row(depth)
        .id(id)
        .group("sidebar-row")
        .rounded(theme.radius)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
}

/// The row of a section's heading: FILES, CONNECTIONS.
fn heading_row() -> Div {
    plain_row(0).pl(px(8.)).pr(px(4.)).text_size(px(11.))
}

fn heading_label(text: &'static str, color: Hsla) -> Div {
    div()
        .flex_none()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(text.to_uppercase())
}

fn chevron(open: bool, color: Hsla) -> Icon {
    let glyph = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    Icon::new(glyph).xsmall().text_color(color)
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
