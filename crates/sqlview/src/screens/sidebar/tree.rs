//! The sidebar as a flat list of rows: what's listed, in order, given what
//! the user has opened and the filter. Plain data, so it's built without a
//! window and drawn a screenful at a time however large the schema.

use std::collections::HashSet;

use sqlview_driver::{Namespace, ObjectKind, RelationKind, Schema};

/// One line of the sidebar. Rows name what they show by its place in the
/// connection list and the schema, which the view looks up to draw them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// "FILES", the workspace folder's name, and a button to close it.
    FilesHeading,
    /// A `.sql` file of the workspace, by its index among them.
    File(usize),
    /// Says that the workspace has more files than are listed.
    FilesCutShort,
    /// "CONNECTIONS", and the button that adds one.
    ConnectionsHeading,
    Connection(usize),
    /// Under an open connection that has no schema to show: connecting, or why not.
    Note {
        connection: usize,
    },
    Schema {
        place: Place,
        open: bool,
    },
    Group {
        place: Place,
        group: Group,
        /// How many of its members pass the filter.
        count: usize,
        open: bool,
    },
    Relation {
        place: Place,
        relation: usize,
        /// Whether its columns show under it.
        open: bool,
    },
    Column {
        place: Place,
        relation: usize,
        column: usize,
    },
    /// A function (by its index among the namespace's functions) or an
    /// index, trigger or sequence (by its index among its objects).
    Member {
        place: Place,
        group: Group,
        member: usize,
    },
}

/// Where in the tree a row sits: its connection, its namespace, and how far
/// it's indented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub connection: usize,
    pub namespace: usize,
    pub depth: usize,
}

/// The kinds of thing a namespace holds, each listed under its own heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Tables,
    Views,
    Functions,
    Indexes,
    Triggers,
    Sequences,
}

impl Group {
    const ALL: [Group; 6] = [
        Group::Tables,
        Group::Views,
        Group::Functions,
        Group::Indexes,
        Group::Triggers,
        Group::Sequences,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Tables => "Tables",
            Group::Views => "Views",
            Group::Functions => "Functions",
            Group::Indexes => "Indexes",
            Group::Triggers => "Triggers",
            Group::Sequences => "Sequences",
        }
    }

    /// Tables and views are what people come for: those start open.
    fn opens_by_default(self) -> bool {
        matches!(self, Group::Tables | Group::Views)
    }

    /// The indexes, in the namespace's own lists, of the group's members
    /// that pass `filter`.
    fn members(self, namespace: &Namespace, filter: &str) -> Vec<usize> {
        let relations = |kinds: &[RelationKind]| {
            matching_indices(&namespace.relations, |relation| {
                kinds.contains(&relation.kind) && passes(&relation.name, filter)
            })
        };
        let objects = |kind| {
            matching_indices(&namespace.objects, |object| {
                object.kind == kind && passes(&object.name, filter)
            })
        };

        match self {
            Group::Tables => relations(&[RelationKind::Table]),
            Group::Views => relations(&[RelationKind::View, RelationKind::MaterializedView]),
            Group::Functions => matching_indices(&namespace.functions, |function| {
                passes(&function.name, filter)
            }),
            Group::Indexes => objects(ObjectKind::Index),
            Group::Triggers => objects(ObjectKind::Trigger),
            Group::Sequences => objects(ObjectKind::Sequence),
        }
    }
}

fn matching_indices<T>(items: &[T], matches: impl Fn(&T) -> bool) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| matches(item).then_some(index))
        .collect()
}

/// What the user has opened and closed. It's kept by name, not by position,
/// so it survives a schema reloading and connections coming and going.
#[derive(Debug, Default)]
pub struct Opened {
    /// The connections showing their schema, by key.
    connections: HashSet<String>,
    /// Schemas and groups that aren't in their default state.
    toggled: HashSet<String>,
    /// The relations showing their columns.
    relations: HashSet<(String, String, String)>,
}

impl Opened {
    pub fn connection_is_open(&self, key: &str) -> bool {
        self.connections.contains(key)
    }

    pub fn open_connection(&mut self, key: &str) {
        self.connections.insert(key.to_string());
    }

    /// Opens a closed connection or closes an open one; returns whether it's
    /// open now.
    pub fn toggle_connection(&mut self, key: &str) -> bool {
        if self.connections.remove(key) {
            return false;
        }
        self.connections.insert(key.to_string());
        true
    }

    pub fn toggle_schema(&mut self, connection: &str, namespace: &str) {
        self.toggle(format!("{connection}|{namespace}"));
    }

    pub fn toggle_group(&mut self, connection: &str, namespace: &str, group: Group) {
        self.toggle(format!("{connection}|{namespace}|{}", group.label()));
    }

    pub fn toggle_relation(&mut self, connection: &str, namespace: &str, relation: &str) {
        let key = (
            connection.to_string(),
            namespace.to_string(),
            relation.to_string(),
        );
        if !self.relations.remove(&key) {
            self.relations.insert(key);
        }
    }

    fn toggle(&mut self, key: String) {
        if !self.toggled.remove(&key) {
            self.toggled.insert(key);
        }
    }

    fn schema_is_open(&self, connection: &str, namespace: &str, by_default: bool) -> bool {
        by_default != self.toggled.contains(&format!("{connection}|{namespace}"))
    }

    fn group_is_open(&self, connection: &str, namespace: &str, group: Group) -> bool {
        let key = format!("{connection}|{namespace}|{}", group.label());
        group.opens_by_default() != self.toggled.contains(&key)
    }

    fn relation_is_open(&self, connection: &str, namespace: &str, relation: &str) -> bool {
        // Looked up without allocating a key per relation per frame.
        self.relations
            .iter()
            .any(|(c, n, r)| c == connection && n == namespace && r == relation)
    }
}

/// A connection as the tree needs it.
pub struct Listed<'a> {
    pub key: String,
    /// The schema to display, or `None` to show a status message.
    pub schema: Option<&'a Schema>,
    /// The namespace unqualified names resolve to: it starts open.
    pub default_namespace: &'a str,
}

/// The workspace's files as the tree needs them.
pub struct ListedFiles<'a> {
    /// Each file's name as shown, in order.
    pub names: &'a [String],
    pub cut_short: bool,
}

/// With more schemas than this, only the default one starts open.
const SCHEMAS_ALL_OPEN: usize = 4;

/// Every row of the sidebar, top to bottom. `filter` is lowercase; rows
/// whose name doesn't contain it are left out, and while it's set every
/// schema and group shows its matches whatever was opened or closed.
pub fn rows(
    files: Option<&ListedFiles>,
    connections: &[Listed],
    opened: &Opened,
    filter: &str,
) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(files) = files {
        rows.push(Row::FilesHeading);
        let passing = files.names.iter().enumerate();
        rows.extend(
            passing
                .filter(|(_, name)| passes(name, filter))
                .map(|(index, _)| Row::File(index)),
        );
        if files.cut_short {
            rows.push(Row::FilesCutShort);
        }
    }

    rows.push(Row::ConnectionsHeading);
    for (index, connection) in connections.iter().enumerate() {
        rows.push(Row::Connection(index));
        if !opened.connection_is_open(&connection.key) {
            continue;
        }
        match connection.schema {
            Some(schema) => add_schema(&mut rows, index, connection, schema, opened, filter),
            None => rows.push(Row::Note { connection: index }),
        }
    }
    rows
}

fn add_schema(
    rows: &mut Vec<Row>,
    index: usize,
    connection: &Listed,
    schema: &Schema,
    opened: &Opened,
    filter: &str,
) {
    // One namespace (a SQLite file, a one-schema database) needs no level
    // of its own: its groups sit right under the connection.
    let named = schema.namespaces.len() > 1;
    let all_open = schema.namespaces.len() <= SCHEMAS_ALL_OPEN;
    for (namespace_index, namespace) in schema.namespaces.iter().enumerate() {
        let place = Place {
            connection: index,
            namespace: namespace_index,
            depth: 1,
        };
        let by_default = all_open || namespace.name == connection.default_namespace;
        let open = !named
            || !filter.is_empty()
            || opened.schema_is_open(&connection.key, &namespace.name, by_default);
        if !open {
            rows.push(Row::Schema { place, open });
            continue;
        }

        let groups = group_rows(place, named, &connection.key, namespace, opened, filter);
        if named {
            // Hide schemas with no matches while filtering.
            if !filter.is_empty() && groups.is_empty() {
                continue;
            }
            rows.push(Row::Schema { place, open });
        }
        rows.extend(groups);
    }
}

/// A namespace's groups that have members, each followed by them when open.
fn group_rows(
    schema_place: Place,
    under_a_schema_row: bool,
    connection: &str,
    namespace: &Namespace,
    opened: &Opened,
    filter: &str,
) -> Vec<Row> {
    let place = Place {
        depth: schema_place.depth + usize::from(under_a_schema_row),
        ..schema_place
    };
    let inside = Place {
        depth: place.depth + 1,
        ..place
    };
    let mut rows = Vec::new();
    for group in Group::ALL {
        let members = group.members(namespace, filter);
        if members.is_empty() {
            continue;
        }
        let open = !filter.is_empty() || opened.group_is_open(connection, &namespace.name, group);
        rows.push(Row::Group {
            place,
            group,
            count: members.len(),
            open,
        });
        if !open {
            continue;
        }
        for member in members {
            if !matches!(group, Group::Tables | Group::Views) {
                rows.push(Row::Member {
                    place: inside,
                    group,
                    member,
                });
                continue;
            }
            let relation = &namespace.relations[member];
            let open = opened.relation_is_open(connection, &namespace.name, &relation.name);
            rows.push(Row::Relation {
                place: inside,
                relation: member,
                open,
            });
            if open {
                let columns = 0..relation.columns.len();
                rows.extend(columns.map(|column| Row::Column {
                    place: inside,
                    relation: member,
                    column,
                }));
            }
        }
    }
    rows
}

/// Whether `name` passes the filter (lowercase; empty passes everything).
fn passes(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

#[cfg(test)]
mod tests {
    use sqlview_driver::{ColumnInfo, Relation, SchemaObject};

    use super::*;

    fn relation(name: &str, kind: RelationKind) -> Relation {
        Relation {
            name: name.into(),
            kind,
            columns: vec![ColumnInfo {
                name: "id".into(),
                type_name: "int".into(),
                nullable: false,
                values: Vec::new(),
            }],
            primary_key: Vec::new(),
            foreign_keys: Vec::new(),
            definition: None,
        }
    }

    fn namespace(name: &str, tables: &[&str]) -> Namespace {
        Namespace {
            name: name.into(),
            relations: tables
                .iter()
                .map(|table| relation(table, RelationKind::Table))
                .collect(),
            functions: Vec::new(),
            objects: vec![SchemaObject {
                name: format!("{name}_index"),
                kind: ObjectKind::Index,
                table: None,
                definition: None,
            }],
        }
    }

    /// The rows as short words, to read a tree at a glance.
    fn outline(schema: &Schema, opened: &Opened, filter: &str) -> Vec<String> {
        let listed = [Listed {
            key: "shop".into(),
            schema: Some(schema),
            default_namespace: "public",
        }];
        rows(None, &listed, opened, filter)
            .into_iter()
            .map(|row| match row {
                Row::ConnectionsHeading => "connections".to_string(),
                Row::Connection(_) => "shop".to_string(),
                Row::Schema { place, open } => {
                    let name = &schema.namespaces[place.namespace].name;
                    format!("{name}{}", if open { "" } else { " (closed)" })
                }
                Row::Group {
                    group, count, open, ..
                } => {
                    let state = if open { "" } else { " (closed)" };
                    format!("  {} {count}{state}", group.label())
                }
                Row::Relation {
                    place, relation, ..
                } => {
                    let name = &schema.namespaces[place.namespace].relations[relation].name;
                    format!("    {name}")
                }
                Row::Column { .. } => "      column".to_string(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn opened() -> Opened {
        let mut opened = Opened::default();
        opened.open_connection("shop");
        opened
    }

    #[test]
    fn one_namespace_lists_its_groups_under_the_connection() {
        let schema = Schema {
            namespaces: vec![namespace("main", &["customers", "orders"])],
        };
        assert_eq!(
            outline(&schema, &opened(), ""),
            [
                "connections",
                "shop",
                "  Tables 2",
                "    customers",
                "    orders",
                "  Indexes 1 (closed)",
            ]
        );
        let closed = outline(&schema, &Opened::default(), "");
        assert_eq!(closed, ["connections", "shop"]);
    }

    #[test]
    fn several_namespaces_each_get_a_row_that_opens_and_closes() {
        let schema = Schema {
            namespaces: vec![
                namespace("public", &["customers"]),
                namespace("sales", &["orders"]),
            ],
        };
        let mut opened = opened();
        opened.toggle_schema("shop", "sales");
        opened.toggle_relation("shop", "public", "customers");
        assert_eq!(
            outline(&schema, &opened, ""),
            [
                "connections",
                "shop",
                "public",
                "  Tables 1",
                "    customers",
                "      column",
                "  Indexes 1 (closed)",
                "sales (closed)",
            ]
        );
    }

    #[test]
    fn with_many_namespaces_only_the_default_one_starts_open() {
        let names = ["audit", "billing", "public", "sales", "staging"];
        let schema = Schema {
            namespaces: names.iter().map(|name| namespace(name, &["t"])).collect(),
        };
        let open: Vec<String> = outline(&schema, &opened(), "")
            .into_iter()
            .filter(|line| names.contains(&line.as_str()))
            .collect();
        assert_eq!(open, ["public"]);
    }

    #[test]
    fn filtered_groups_keep_the_original_indexes() {
        let mut schema = namespace("shop", &["orders", "sales"]);
        schema
            .relations
            .push(relation("SalesToday", RelationKind::View));
        schema
            .relations
            .push(relation("SalesTotals", RelationKind::MaterializedView));

        assert_eq!(Group::Tables.members(&schema, "sales"), [1]);
        assert_eq!(Group::Views.members(&schema, "sales"), [2, 3]);
        assert!(Group::Indexes.members(&schema, "sales").is_empty());
    }

    #[test]
    fn a_filter_shows_matches_wherever_they_are() {
        let schema = Schema {
            namespaces: vec![
                namespace("public", &["customers"]),
                namespace("sales", &["orders"]),
            ],
        };
        let mut opened = opened();
        opened.toggle_schema("shop", "sales");
        opened.toggle_group("shop", "sales", Group::Tables);
        assert_eq!(
            outline(&schema, &opened, "ord"),
            ["connections", "shop", "sales", "  Tables 1", "    orders"]
        );
    }
}
