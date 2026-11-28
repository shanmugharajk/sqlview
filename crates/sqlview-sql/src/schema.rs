//! A snapshot of a database's structure, as plain data.
//!
//! Drivers fill it in from their catalogs; completion and the UI read it.
//! It's cached on disk too, so it serializes.

use serde::{Deserialize, Serialize};

/// Everything a session could see when it loaded the schema.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schema {
    pub namespaces: Vec<Namespace>,
}

/// A Postgres schema, or a SQLite database (`main`, `temp` or an attached one).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Namespace {
    pub name: String,
    pub relations: Vec<Relation>,
    /// Functions you can call in SQL, overloads included.
    pub functions: Vec<Function>,
    /// Indexes, triggers and sequences, for the schema browser.
    #[serde(default)]
    pub objects: Vec<SchemaObject>,
}

/// Something in a namespace besides a relation or a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaObject {
    pub name: String,
    pub kind: ObjectKind,
    /// The table it belongs to, for an index or a trigger.
    pub table: Option<String>,
    /// Its `CREATE` statement, when the database gives one.
    pub definition: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectKind {
    Index,
    Trigger,
    Sequence,
}

/// A function defined in the database (not one built in).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Function {
    pub name: String,
    /// The arguments as SQL would declare them: `order_id bigint, with_tax boolean`.
    pub arguments: String,
    /// What it returns: `numeric`, `SETOF orders`, `TABLE(id integer)`.
    pub result: String,
    /// Its `CREATE FUNCTION` statement, when the database gives one.
    #[serde(default)]
    pub definition: Option<String>,
}

/// A table or view: anything you can select from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relation {
    pub name: String,
    pub kind: RelationKind,
    pub columns: Vec<ColumnInfo>,
    /// The primary key's columns, in key order. Empty when there's none.
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<ForeignKey>,
    /// The `CREATE` statement, when the database keeps one.
    pub definition: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelationKind {
    Table,
    View,
    MaterializedView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    /// The only values the column can hold, when its type is an enum or a
    /// `CHECK (column IN (…))` lists them. Empty otherwise.
    pub values: Vec<String>,
}

/// Columns of one relation that reference columns of another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKey {
    pub columns: Vec<String>,
    pub referenced_namespace: String,
    pub referenced_relation: String,
    /// Same length as `columns`. Empty when the key implicitly references the
    /// other table's primary key.
    pub referenced_columns: Vec<String>,
}

impl Schema {
    /// The relation `name` in `namespace`, ignoring case, as SQL does for unquoted names.
    pub fn relation(&self, namespace: &str, name: &str) -> Option<&Relation> {
        self.namespaces
            .iter()
            .filter(|candidate| candidate.name.eq_ignore_ascii_case(namespace))
            .flat_map(|namespace| &namespace.relations)
            .find(|relation| relation.name.eq_ignore_ascii_case(name))
    }

    /// Every relation, with the name of its namespace.
    pub fn relations(&self) -> impl Iterator<Item = (&str, &Relation)> {
        self.namespaces.iter().flat_map(|namespace| {
            namespace
                .relations
                .iter()
                .map(move |relation| (namespace.name.as_str(), relation))
        })
    }
}
