//! How SQLite's types map to the grid's type families, and its values to cells.

use rusqlite::types::ValueRef;
use sqlview_driver::{RowBuilder, TypeKind};

/// The type family for a declared column type, following SQLite's own
/// affinity rules (<https://sqlite.org/datatype3.html#determination_of_column_affinity>)
/// plus the common names for dates, booleans and JSON.
pub fn type_kind(declared_type: &str) -> TypeKind {
    let declared = declared_type.to_ascii_uppercase();
    let has = |part: &str| declared.contains(part);

    if declared.is_empty() {
        TypeKind::Other
    } else if has("BOOL") {
        TypeKind::Boolean
    } else if has("DATE") || has("TIME") {
        TypeKind::Temporal
    } else if has("JSON") {
        TypeKind::Json
    } else if has("INT") {
        TypeKind::Numeric
    } else if has("CHAR") || has("CLOB") || has("TEXT") {
        TypeKind::Text
    } else if has("BLOB") {
        TypeKind::Binary
    } else {
        // REAL, FLOAT, DOUBLE, NUMERIC, DECIMAL and anything else have numeric affinity.
        TypeKind::Numeric
    }
}

/// Adds one value as a cell. SQLite types each value on its own, so a cell
/// follows its value, not its column's declared type.
pub fn push_cell(cells: &mut RowBuilder<'_>, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => cells.null(),
        ValueRef::Integer(value) => cells.int(value),
        ValueRef::Real(value) => cells.float(value),
        ValueRef::Text(bytes) => cells.text(&String::from_utf8_lossy(bytes)),
        ValueRef::Blob(bytes) => cells.bytes(bytes),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_sqlite_affinity() {
        assert_eq!(type_kind("INTEGER"), TypeKind::Numeric);
        assert_eq!(type_kind("varchar(20)"), TypeKind::Text);
        assert_eq!(type_kind("BLOB"), TypeKind::Binary);
        assert_eq!(type_kind("DOUBLE PRECISION"), TypeKind::Numeric);
        assert_eq!(type_kind("DATETIME"), TypeKind::Temporal);
        assert_eq!(type_kind("boolean"), TypeKind::Boolean);
        assert_eq!(type_kind(""), TypeKind::Other);
    }
}
