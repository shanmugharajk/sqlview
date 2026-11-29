//! What a result set's columns are, as the grid sees them.

/// A column of a result set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The type as the database names it (`integer`, `timestamptz`, …).
    /// Empty when the database doesn't say, as for SQLite expressions.
    pub type_name: String,
    pub kind: TypeKind,
}

/// A coarse type family, enough for the grid to align and format values
/// without knowing the dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Numeric,
    Text,
    Temporal,
    Boolean,
    Binary,
    Json,
    Array,
    /// Unknown, mixed (SQLite) or something else.
    Other,
}
