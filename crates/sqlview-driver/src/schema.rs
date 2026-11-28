//! A snapshot of a database's structure, as plain data.

/// Everything a session could see when it loaded the schema.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    pub namespaces: Vec<Namespace>,
}

/// A Postgres schema, or a SQLite database (`main`, `temp` or an attached one).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Namespace {
    pub name: String,
    pub relations: Vec<Relation>,
}

/// A table or view: anything you can select from.
#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationKind {
    Table,
    View,
    MaterializedView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
}

/// Columns of one relation that reference columns of another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub columns: Vec<String>,
    pub referenced_namespace: String,
    pub referenced_relation: String,
    /// Same length as `columns`. Empty when the key implicitly references the
    /// other table's primary key.
    pub referenced_columns: Vec<String>,
}
