//! Mapping SQLite's declared column types to the grid's type families.

use sqlview_driver::TypeKind;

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
