//! How Postgres types map to the grid's type families and cell kinds.
//!
//! Values arrive in Postgres's own text form, which is already exactly how
//! Postgres prints them. We only turn the types the grid treats specially
//! (numbers, booleans, bytes) into typed cells; everything else is shown
//! as the server wrote it.

use sqlview_driver::{RowBuilder, TypeKind};
use tokio_postgres::types::{Kind, Type};

/// How to store one column's text values as cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Int,
    Float,
    /// Exact numbers (`numeric`, `money`) stay text, so no digit is lost.
    Decimal,
    Bool,
    Bytes,
    Text,
    /// Dates, JSON, arrays, ranges, extension types: shown as the server wrote them.
    Other,
}

/// The grid's type family and the cell kind for a column of type `ty`.
pub fn classify(ty: &Type) -> (TypeKind, CellKind) {
    if matches!(ty.kind(), Kind::Array(_)) {
        return (TypeKind::Array, CellKind::Other);
    }
    match *ty {
        Type::INT2 | Type::INT4 | Type::INT8 | Type::OID => (TypeKind::Numeric, CellKind::Int),
        Type::FLOAT4 | Type::FLOAT8 => (TypeKind::Numeric, CellKind::Float),
        Type::NUMERIC | Type::MONEY => (TypeKind::Numeric, CellKind::Decimal),
        Type::BOOL => (TypeKind::Boolean, CellKind::Bool),
        Type::BYTEA => (TypeKind::Binary, CellKind::Bytes),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::CHAR | Type::UUID => {
            (TypeKind::Text, CellKind::Text)
        }
        Type::DATE
        | Type::TIME
        | Type::TIMETZ
        | Type::TIMESTAMP
        | Type::TIMESTAMPTZ
        | Type::INTERVAL => (TypeKind::Temporal, CellKind::Other),
        Type::JSON | Type::JSONB => (TypeKind::Json, CellKind::Other),
        _ => (TypeKind::Other, CellKind::Other),
    }
}

/// Adds one value, given in Postgres's text form, as the right kind of cell.
/// A value that doesn't parse as its type is kept as text rather than lost.
pub fn push_cell(cells: &mut RowBuilder<'_>, kind: CellKind, text: Option<&str>) {
    let Some(text) = text else {
        cells.null();
        return;
    };
    match kind {
        CellKind::Int => match text.parse() {
            Ok(value) => cells.int(value),
            Err(_) => cells.other(text),
        },
        CellKind::Float => match parse_float(text) {
            Some(value) => cells.float(value),
            None => cells.other(text),
        },
        CellKind::Decimal => cells.decimal(text),
        CellKind::Bool => cells.bool(text == "t"),
        CellKind::Bytes => match decode_hex_bytea(text) {
            Some(bytes) => cells.bytes(&bytes),
            None => cells.other(text),
        },
        CellKind::Text => cells.text(text),
        CellKind::Other => cells.other(text),
    };
}

/// Postgres writes infinities as `Infinity` and `-Infinity`.
fn parse_float(text: &str) -> Option<f64> {
    match text {
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        _ => text.parse().ok(),
    }
}

/// `bytea` in the default hex output format: `\x` followed by hex digits.
fn decode_hex_bytea(text: &str) -> Option<Vec<u8>> {
    let hex = text.strip_prefix("\\x")?;
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_hex_bytea() {
        assert_eq!(
            decode_hex_bytea("\\xdeadbeef"),
            Some(vec![0xde, 0xad, 0xbe, 0xef])
        );
        assert_eq!(decode_hex_bytea("\\x"), Some(vec![]));
        assert_eq!(decode_hex_bytea("\\xabc"), None);
        assert_eq!(decode_hex_bytea("escape format"), None);
    }

    #[test]
    fn floats_include_infinities() {
        assert_eq!(parse_float("Infinity"), Some(f64::INFINITY));
        assert_eq!(parse_float("0.1"), Some(0.1));
        assert!(parse_float("NaN").unwrap().is_nan());
    }
}
