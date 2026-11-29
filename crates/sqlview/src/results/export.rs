//! Writing a result to a file: CSV for spreadsheets, JSON for programs.
//!
//! Rows are written one at a time through a buffer, so a million-row result
//! never needs a second copy in memory. The file appears only once it's
//! complete: it's written next to its final name, then renamed into place.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use sqlview_driver::Cell;

use crate::results::result_set::{Snapshot, copy_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
        }
    }
}

/// Writes `snapshot` to `path` in `format`. Returns how many rows were written.
pub fn export(snapshot: &Snapshot, format: Format, path: &Path) -> io::Result<usize> {
    let partial = path.with_extension(format!("{}.partial", format.extension()));
    let written = write_file(snapshot, format, &partial).and_then(|rows| {
        std::fs::rename(&partial, path)?;
        Ok(rows)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

fn write_file(snapshot: &Snapshot, format: Format, path: &Path) -> io::Result<usize> {
    let mut out = BufWriter::new(File::create(path)?);
    let rows = match format {
        Format::Csv => write_csv(snapshot, &mut out)?,
        Format::Json => write_json(snapshot, &mut out)?,
    };
    out.into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()?;
    Ok(rows)
}

/// RFC 4180 CSV: a header row of column names, then one line per row. NULL is
/// an empty field, as spreadsheets expect.
pub fn write_csv(snapshot: &Snapshot, out: &mut impl Write) -> io::Result<usize> {
    let header: Vec<String> = snapshot
        .columns
        .iter()
        .map(|column| csv_field(&column.name))
        .collect();
    writeln!(out, "{}", header.join(","))?;
    let mut rows = 0;
    for row in snapshot.rows() {
        let fields: Vec<String> = row
            .into_iter()
            .map(|cell| csv_field(&copy_text(cell)))
            .collect();
        writeln!(out, "{}", fields.join(","))?;
        rows += 1;
    }
    Ok(rows)
}

/// A field, quoted when it holds a comma, a quote or a line break.
fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

/// A JSON array with one object per row, keyed by column name (a repeated
/// name gets a suffix: `id`, `id_2`). Numbers and booleans keep their type;
/// NULL is `null`; bytes are hex text.
pub fn write_json(snapshot: &Snapshot, out: &mut impl Write) -> io::Result<usize> {
    let names: Vec<String> =
        unique_keys(snapshot.columns.iter().map(|column| column.name.as_str()))
            .iter()
            .map(|name| json_string(name))
            .collect();
    write!(out, "[")?;
    let mut rows = 0;
    for row in snapshot.rows() {
        if rows > 0 {
            write!(out, ",")?;
        }
        write!(out, "\n  {{")?;
        for (index, cell) in row.into_iter().enumerate() {
            if index > 0 {
                write!(out, ", ")?;
            }
            write!(out, "{}: {}", names[index], json_value(cell))?;
        }
        write!(out, "}}")?;
        rows += 1;
    }
    writeln!(out, "{}]", if rows > 0 { "\n" } else { "" })?;
    Ok(rows)
}

fn json_value(cell: Cell<'_>) -> String {
    match cell {
        Cell::Null => "null".to_string(),
        Cell::Bool(value) => value.to_string(),
        Cell::Int(value) => value.to_string(),
        Cell::Float(value) if value.is_finite() => value.to_string(),
        // A decimal keeps every digit, when it reads as a JSON number.
        Cell::Decimal(text) if is_json_number(text) => text.to_string(),
        other => json_string(&copy_text(other)),
    }
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes")
}

/// Column names made unique as JSON keys: a repeat gets `_2`, `_3`, …
fn unique_keys<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for name in names {
        let mut key = name.to_string();
        let mut suffix = 2;
        while keys.contains(&key) {
            key = format!("{name}_{suffix}");
            suffix += 1;
        }
        keys.push(key);
    }
    keys
}

/// Whether `text` is a number exactly as JSON writes one: `-12.50`, `3e8`,
/// but not `01`, `.5`, `1.` or `+1`.
fn is_json_number(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let whole_ok = digits(whole) && (whole == "0" || !whole.starts_with('0'));
    let fraction_ok = fraction.is_none_or(digits);
    let exponent_ok = exponent
        .is_none_or(|exponent| digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)));
    whole_ok && fraction_ok && exponent_ok
}

#[cfg(test)]
mod tests {
    use sqlview_driver::{Column, RowBatch, TypeKind};

    use super::*;
    use crate::results::result_set::ResultSet;

    fn sample() -> Snapshot {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: String::new(),
            kind: TypeKind::Other,
        };
        let mut result = ResultSet::new(vec![column("id"), column("note"), column("total")]);
        let mut batch = RowBatch::new(3);
        batch.push_row().int(1).text("plain").decimal("12.50");
        batch.push_row().int(2).text("a, \"quoted\"\nline").null();
        result.append(batch);
        result.snapshot()
    }

    #[test]
    fn writes_csv_that_spreadsheets_read() {
        let mut out = Vec::new();
        assert_eq!(write_csv(&sample(), &mut out).unwrap(), 2);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "id,note,total\n1,plain,12.50\n2,\"a, \"\"quoted\"\"\nline\",\n"
        );
    }

    #[test]
    fn writes_json_with_types_kept() {
        let mut out = Vec::new();
        write_json(&sample(), &mut out).unwrap();
        let text = String::from_utf8(out.clone()).unwrap();
        assert!(
            text.contains("\"total\": 12.50"),
            "a decimal keeps every digit: {text}"
        );
        let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed[0]["id"], 1);
        assert_eq!(parsed[1]["note"], "a, \"quoted\"\nline");
        assert!(parsed[1]["total"].is_null());
    }

    #[test]
    fn json_numbers_are_exactly_json() {
        for good in ["0", "-12.50", "3e8", "1.5E-3", "10"] {
            assert!(is_json_number(good), "{good}");
        }
        for bad in ["01", ".5", "-.5", "1.", "+1", "1e", "NaN", "", "-"] {
            assert!(!is_json_number(bad), "{bad}");
        }
    }

    #[test]
    fn repeated_column_names_get_their_own_keys() {
        assert_eq!(
            unique_keys(["id", "id", "name", "id"].into_iter()),
            ["id", "id_2", "name", "id_3"]
        );
    }

    #[test]
    fn a_failed_export_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-folder").join("out.csv");
        assert!(export(&sample(), Format::Csv, &path).is_err());
        assert!(!dir.path().join("missing-folder").exists());
    }

    #[test]
    fn the_file_appears_only_when_complete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        assert_eq!(export(&sample(), Format::Csv, &path).unwrap(), 2);
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["out.csv"], "no partial file left behind");
    }
}
