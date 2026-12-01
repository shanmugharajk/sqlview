//! The SQL that shows a table in a tab of its own, a page at a time, with
//! the filter and the order the user chose, and where in the table each
//! page starts.
//!
//! This is SQL sqlview writes, so unlike the user's own it may carry a
//! `LIMIT`: opening a table of a hundred million rows reads one page.

use sqlview_driver::{Dialect, Relation, RelationKind};
use sqlview_sql::row_edits::Value;

/// How many rows a page shows.
pub const PAGE_ROWS: usize = 1000;

/// A table or view shown in a tab, and how its rows are found again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownTable {
    pub namespace: String,
    pub name: String,
    /// The columns that identify a row: the primary key, or else SQLite's
    /// rowid. Empty when nothing does.
    pub key: Vec<String>,
    /// Whether the key is SQLite's rowid, which is then selected before
    /// the table's own columns.
    pub key_is_rowid: bool,
    /// Why its rows can't be edited, when they can't.
    pub read_only: Option<ReadOnly>,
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

/// Where the page showing starts.
///
/// While the rows are in key order, each page is found by the key of the
/// row before it (`WHERE key > …`), which the database answers from the
/// key's index however deep the page is. In any other order, or with no
/// key, the page is found by counting rows (`OFFSET`), which slows the
/// further in it goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Position {
    /// The page, from 0.
    page: usize,
    /// The key of the last row of each page before this one, as far as
    /// they're known: with all of them, the page can be sought by key.
    keys_before: Vec<Vec<Value>>,
}

impl Position {
    pub fn is_first(&self) -> bool {
        self.page == 0
    }

    /// How many rows come before the page.
    pub fn rows_before(&self) -> usize {
        self.page * PAGE_ROWS
    }

    /// Moves to the next page, which starts after `last_key`: the key of
    /// the last row showing, when the rows have one.
    pub fn forward(&mut self, last_key: Option<Vec<Value>>) {
        if let Some(key) = last_key
            && self.keys_before.len() == self.page
        {
            self.keys_before.push(key);
        }
        self.page += 1;
    }

    /// Moves to the page before, if there is one.
    pub fn back(&mut self) {
        self.keys_before.truncate(self.page.saturating_sub(1));
        self.page = self.page.saturating_sub(1);
    }

    /// The key the page starts after, when every page before it left one.
    fn key_before(&self) -> Option<&[Value]> {
        if self.page == 0 || self.keys_before.len() != self.page {
            return None;
        }
        self.keys_before.last().map(Vec::as_slice)
    }
}

impl ShownTable {
    /// `relation` of `namespace`, with the key that finds its rows again
    /// and, when they can't be edited, why.
    pub fn of(
        namespace: &str,
        relation: &Relation,
        dialect: Dialect,
        connection_is_read_only: bool,
    ) -> ShownTable {
        let is_table = relation.kind == RelationKind::Table;
        let (key, key_is_rowid) = match free_rowid_name(relation, dialect) {
            _ if !is_table => (Vec::new(), false),
            _ if !relation.primary_key.is_empty() => (relation.primary_key.clone(), false),
            Some(rowid) => (vec![rowid.to_string()], true),
            None => (Vec::new(), false),
        };
        let read_only = if !is_table {
            Some(ReadOnly::NotATable)
        } else if connection_is_read_only {
            Some(ReadOnly::Connection)
        } else if key.is_empty() {
            Some(ReadOnly::NoKey)
        } else {
            None
        };
        ShownTable {
            namespace: namespace.to_string(),
            name: relation.name.clone(),
            key,
            key_is_rowid,
            read_only,
        }
    }

    pub fn is_editable(&self) -> bool {
        self.read_only.is_none()
    }

    /// The query for the page at `position` of the table's rows that pass
    /// `filter`, a condition as it would follow `WHERE`.
    pub fn page_sql(
        &self,
        filter: &str,
        sort: Option<&Sort>,
        position: &Position,
        dialect: Dialect,
    ) -> String {
        let columns = match self.key.first() {
            Some(rowid) if self.key_is_rowid => format!("{rowid}, *"),
            _ => "*".to_string(),
        };
        let mut sql = format!("SELECT {columns} FROM {}", self.qualified_name(dialect));

        // Only in the key's own order does "after this key" mean "the next page".
        let key_before = match sort {
            None => position.key_before(),
            Some(_) => None,
        };
        let conditions: Vec<String> = [
            filter_condition(filter),
            key_before.map(|key| self.after_key(key, dialect)),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !conditions.is_empty() {
            sql.push_str(&format!("\nWHERE {}", conditions.join("\nAND ")));
        }

        let order = self.order(sort, dialect);
        if !order.is_empty() {
            sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
        }

        sql.push_str(&format!("\nLIMIT {PAGE_ROWS}"));
        if key_before.is_none() && !position.is_first() {
            sql.push_str(&format!(" OFFSET {}", position.rows_before()));
        }
        sql
    }

    /// The query that counts the table's rows that pass `filter`.
    pub fn count_sql(&self, filter: &str, dialect: Dialect) -> String {
        let mut sql = format!("SELECT count(*) FROM {}", self.qualified_name(dialect));
        if let Some(condition) = filter_condition(filter) {
            sql.push_str(&format!("\nWHERE {condition}"));
        }
        sql
    }

    fn qualified_name(&self, dialect: Dialect) -> String {
        dialect.qualified_name(&self.namespace, &self.name)
    }

    /// A key column as SQL names it. The rowid is a keyword, never quoted:
    /// quoted, SQLite would look for a column of that name.
    fn key_column(&self, column: &str, dialect: Dialect) -> String {
        if self.key_is_rowid {
            column.to_string()
        } else {
            dialect.quote_identifier(column)
        }
    }

    /// The condition that keeps the rows after the one with `key`, in the
    /// key's order: `("a", "b") > (1, 'x')`.
    fn after_key(&self, key: &[Value], dialect: Dialect) -> String {
        let columns: Vec<String> = self
            .key
            .iter()
            .map(|column| self.key_column(column, dialect))
            .collect();
        let values: Vec<String> = key.iter().map(|value| value.literal(dialect)).collect();
        format!("({}) > ({})", columns.join(", "), values.join(", "))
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
        let rest_of_key = self
            .key
            .iter()
            .filter(|column| Some(column.as_str()) != sorted_column);
        order.extend(rest_of_key.map(|column| self.key_column(column, dialect)));
        order
    }
}

/// The user's filter as one condition, or `None` when there's none. It
/// sits on lines of its own, so a `--` comment in it ends with its line.
fn filter_condition(filter: &str) -> Option<String> {
    let filter = filter.trim().trim_end_matches(';').trim_end();
    (!filter.is_empty()).then(|| format!("(\n{filter}\n)"))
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

    fn keyed(namespace: &str) -> ShownTable {
        let relation = relation(&["id", "status"], &["id"]);
        ShownTable::of(namespace, &relation, Dialect::Postgres, false)
    }

    /// The position after paging forward once per key in `last_keys`.
    fn paged(last_keys: &[Option<i64>]) -> Position {
        let mut position = Position::default();
        for key in last_keys {
            position.forward(key.map(|id| vec![Value::Integer(id)]));
        }
        position
    }

    #[test]
    fn the_first_page_is_in_key_order() {
        let table = keyed("sales");
        assert!(table.is_editable());
        assert_eq!(
            table.page_sql("", None, &Position::default(), Dialect::Postgres),
            "SELECT * FROM \"sales\".\"orders\"\nORDER BY \"id\"\nLIMIT 1000"
        );
    }

    #[test]
    fn later_pages_are_sought_by_the_key_before_them() {
        let table = keyed("public");
        assert_eq!(
            table.page_sql(
                "",
                None,
                &paged(&[Some(1000), Some(2000)]),
                Dialect::Postgres
            ),
            "SELECT * FROM \"orders\"\nWHERE (\"id\") > (2000)\nORDER BY \"id\"\nLIMIT 1000"
        );

        let mut position = paged(&[Some(1000), Some(2000)]);
        position.back();
        assert_eq!(
            table.page_sql("total > 5", None, &position, Dialect::Postgres),
            "SELECT * FROM \"orders\"\nWHERE (\ntotal > 5\n)\nAND (\"id\") > (1000)\nORDER BY \"id\"\nLIMIT 1000"
        );
        position.back();
        assert!(position.is_first());
    }

    #[test]
    fn pages_in_another_order_are_counted_to() {
        let table = keyed("public");
        let sort = Sort {
            column: "status".into(),
            descending: true,
        };
        assert_eq!(
            table.page_sql(
                " status <> 'paid'; ",
                Some(&sort),
                &paged(&[Some(1000)]),
                Dialect::Postgres
            ),
            "SELECT * FROM \"orders\"\nWHERE (\nstatus <> 'paid'\n)\nORDER BY \"status\" DESC, \"id\"\nLIMIT 1000 OFFSET 1000"
        );
    }

    #[test]
    fn a_page_whose_key_is_unknown_is_counted_to() {
        let table = keyed("public");
        assert_eq!(
            table.page_sql(
                "",
                None,
                &paged(&[Some(1000), None, Some(3000)]),
                Dialect::Postgres
            ),
            "SELECT * FROM \"orders\"\nORDER BY \"id\"\nLIMIT 1000 OFFSET 3000"
        );
    }

    #[test]
    fn sqlite_tables_without_a_key_use_a_free_rowid_name() {
        let relation = relation(&["rowid", "note"], &[]);
        let table = ShownTable::of("main", &relation, Dialect::Sqlite, false);
        assert!(table.is_editable());
        assert_eq!(table.key, ["_rowid_"]);
        assert_eq!(
            table.page_sql("", None, &paged(&[Some(40)]), Dialect::Sqlite),
            "SELECT _rowid_, * FROM \"orders\"\nWHERE (_rowid_) > (40)\nORDER BY _rowid_\nLIMIT 1000"
        );
    }

    #[test]
    fn says_why_a_table_is_read_only() {
        let keyless = relation(&["note"], &[]);
        let table = ShownTable::of("public", &keyless, Dialect::Postgres, false);
        assert_eq!(table.read_only, Some(ReadOnly::NoKey));
        assert_eq!(
            table.page_sql("", None, &paged(&[None]), Dialect::Postgres),
            "SELECT * FROM \"orders\"\nLIMIT 1000 OFFSET 1000"
        );

        // A read-only connection still pages by the key; it just can't edit.
        let keyed = relation(&["id"], &["id"]);
        let table = ShownTable::of("public", &keyed, Dialect::Postgres, true);
        assert_eq!(table.read_only, Some(ReadOnly::Connection));
        assert_eq!(table.key, ["id"]);

        let view = Relation {
            kind: RelationKind::View,
            ..keyed
        };
        let table = ShownTable::of("public", &view, Dialect::Postgres, false);
        assert_eq!(table.read_only, Some(ReadOnly::NotATable));
        assert!(table.key.is_empty());
    }

    #[test]
    fn counts_the_rows_that_pass_the_filter() {
        let table = keyed("sales");
        assert_eq!(
            table.count_sql("", Dialect::Postgres),
            "SELECT count(*) FROM \"sales\".\"orders\""
        );
        assert_eq!(
            table.count_sql("status = 'paid'", Dialect::Postgres),
            "SELECT count(*) FROM \"sales\".\"orders\"\nWHERE (\nstatus = 'paid'\n)"
        );
    }
}
