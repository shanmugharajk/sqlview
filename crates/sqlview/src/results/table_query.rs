//! The SQL that shows a table in a tab of its own, a page at a time, with
//! the filter and the order the user chose.
//!
//! This is SQL sqlview writes, so unlike the user's own it may carry a
//! `LIMIT`: opening a table of a hundred million rows reads one page.

use sqlview_driver::{Dialect, Relation, RelationKind};

/// How many rows a page shows.
pub const PAGE_ROWS: usize = 1000;

/// A table or view shown in a tab, and how its rows are found again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownTable {
    pub namespace: String,
    pub name: String,
    /// The columns that identify a row. Empty when rows can't be edited.
    pub key: Vec<String>,
    /// Whether the key is SQLite's rowid, which is then selected before
    /// the table's own columns.
    pub key_is_rowid: bool,
}

/// The column a table is ordered by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

/// Why a table's rows can't be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnly {
    /// Only tables are edited, not views.
    NotATable,
    /// The connection was opened read-only.
    Connection,
    /// Nothing identifies a row: no primary key, and no rowid.
    NoKey,
}

impl ShownTable {
    /// `relation` of `namespace`, with the key its rows are edited by: the
    /// primary key, or else SQLite's rowid. With no key it still shows,
    /// read-only, and the second value says why.
    pub fn of(
        namespace: &str,
        relation: &Relation,
        dialect: Dialect,
        connection_is_read_only: bool,
    ) -> (ShownTable, Option<ReadOnly>) {
        let read_only = |why| {
            let table = ShownTable {
                namespace: namespace.to_string(),
                name: relation.name.clone(),
                key: Vec::new(),
                key_is_rowid: false,
            };
            (table, Some(why))
        };
        if relation.kind != RelationKind::Table {
            return read_only(ReadOnly::NotATable);
        }
        if connection_is_read_only {
            return read_only(ReadOnly::Connection);
        }
        let (key, key_is_rowid) = if !relation.primary_key.is_empty() {
            (relation.primary_key.clone(), false)
        } else if let Some(rowid) = free_rowid_name(relation, dialect) {
            (vec![rowid.to_string()], true)
        } else {
            return read_only(ReadOnly::NoKey);
        };
        let table = ShownTable {
            namespace: namespace.to_string(),
            name: relation.name.clone(),
            key,
            key_is_rowid,
        };
        (table, None)
    }

    pub fn is_editable(&self) -> bool {
        !self.key.is_empty()
    }

    /// The query for page `page` (from 0) of the table's rows that pass
    /// `filter`, a condition as it would follow `WHERE`.
    pub fn page_sql(
        &self,
        filter: &str,
        sort: Option<&Sort>,
        page: usize,
        dialect: Dialect,
    ) -> String {
        let name = dialect.qualified_name(&self.namespace, &self.name);
        let columns = match self.key.first() {
            Some(rowid) if self.key_is_rowid => format!("{rowid}, *"),
            _ => "*".to_string(),
        };
        let mut sql = format!("SELECT {columns} FROM {name}");

        let filter = filter.trim().trim_end_matches(';').trim_end();
        if !filter.is_empty() {
            // On lines of its own, so a `--` comment in it ends with its line.
            sql.push_str(&format!("\nWHERE (\n{filter}\n)"));
        }

        let order = self.order(sort, dialect);
        if !order.is_empty() {
            sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
        }

        sql.push_str(&format!("\nLIMIT {PAGE_ROWS}"));
        if page > 0 {
            sql.push_str(&format!(" OFFSET {}", page * PAGE_ROWS));
        }
        sql
    }

    /// The chosen column, then the key, so rows keep one order from page
    /// to page whatever the database would do unasked.
    fn order(&self, sort: Option<&Sort>, dialect: Dialect) -> Vec<String> {
        let mut order = Vec::new();
        if let Some(sort) = sort {
            let direction = if sort.descending { " DESC" } else { "" };
            order.push(format!(
                "{}{direction}",
                dialect.quote_identifier(&sort.column)
            ));
        }
        let sorted_column = sort.map(|sort| sort.column.as_str());
        for column in &self.key {
            if Some(column.as_str()) == sorted_column {
                continue;
            }
            if self.key_is_rowid {
                order.push(column.clone());
            } else {
                order.push(dialect.quote_identifier(column));
            }
        }
        order
    }
}

/// SQLite's rowid goes by three names; a table can use one or two of them
/// for columns of its own. The first it leaves free, if the dialect has one.
fn free_rowid_name(relation: &Relation, dialect: Dialect) -> Option<&'static str> {
    if dialect != Dialect::Sqlite {
        return None;
    }
    ["rowid", "_rowid_", "oid"].into_iter().find(|name| {
        !relation
            .columns
            .iter()
            .any(|column| column.name.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use sqlview_driver::ColumnInfo;

    use super::*;

    fn relation(columns: &[&str], primary_key: &[&str]) -> Relation {
        Relation {
            name: "orders".into(),
            kind: RelationKind::Table,
            columns: columns
                .iter()
                .map(|name| ColumnInfo {
                    name: name.to_string(),
                    type_name: "text".into(),
                    nullable: true,
                    values: Vec::new(),
                })
                .collect(),
            primary_key: primary_key.iter().map(|name| name.to_string()).collect(),
            foreign_keys: Vec::new(),
            definition: None,
        }
    }

    #[test]
    fn pages_a_table_in_key_order() {
        let (table, read_only) = ShownTable::of(
            "sales",
            &relation(&["id", "status"], &["id"]),
            Dialect::Postgres,
            false,
        );
        assert_eq!(read_only, None);
        assert_eq!(
            table.page_sql("", None, 0, Dialect::Postgres),
            "SELECT * FROM \"sales\".\"orders\"\nORDER BY \"id\"\nLIMIT 1000"
        );
        assert_eq!(
            table.page_sql("", None, 2, Dialect::Postgres),
            "SELECT * FROM \"sales\".\"orders\"\nORDER BY \"id\"\nLIMIT 1000 OFFSET 2000"
        );
    }

    #[test]
    fn filters_and_sorts_with_the_key_as_tie_break() {
        let (table, _) = ShownTable::of(
            "public",
            &relation(&["id", "status"], &["id"]),
            Dialect::Postgres,
            false,
        );
        let sort = Sort {
            column: "status".into(),
            descending: true,
        };
        assert_eq!(
            table.page_sql(" status <> 'paid'; ", Some(&sort), 0, Dialect::Postgres),
            "SELECT * FROM \"orders\"\nWHERE (\nstatus <> 'paid'\n)\nORDER BY \"status\" DESC, \"id\"\nLIMIT 1000"
        );
    }

    #[test]
    fn sqlite_tables_without_a_key_use_a_free_rowid_name() {
        let (table, read_only) = ShownTable::of(
            "main",
            &relation(&["rowid", "note"], &[]),
            Dialect::Sqlite,
            false,
        );
        assert_eq!(read_only, None);
        assert_eq!(table.key, ["_rowid_"]);
        assert_eq!(
            table.page_sql("", None, 0, Dialect::Sqlite),
            "SELECT _rowid_, * FROM \"orders\"\nORDER BY _rowid_\nLIMIT 1000"
        );
    }

    #[test]
    fn says_why_a_table_is_read_only() {
        let keyless = relation(&["note"], &[]);
        let (table, read_only) = ShownTable::of("public", &keyless, Dialect::Postgres, false);
        assert_eq!(read_only, Some(ReadOnly::NoKey));
        assert!(!table.is_editable());
        assert_eq!(
            table.page_sql("", None, 0, Dialect::Postgres),
            "SELECT * FROM \"orders\"\nLIMIT 1000"
        );

        let keyed = relation(&["id"], &["id"]);
        let (_, read_only) = ShownTable::of("public", &keyed, Dialect::Postgres, true);
        assert_eq!(read_only, Some(ReadOnly::Connection));

        let view = Relation {
            kind: RelationKind::View,
            ..keyed
        };
        let (_, read_only) = ShownTable::of("public", &view, Dialect::Postgres, false);
        assert_eq!(read_only, Some(ReadOnly::NotATable));
    }
}
