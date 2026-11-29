//! Reading a SQLite database's structure from its own catalog.

use rusqlite::{Connection, params};
use sqlview_driver::{
    ColumnInfo, Dialect, DriverError, ForeignKey, Namespace, ObjectKind, Relation, RelationKind,
    Schema, SchemaObject,
};
use sqlview_sql::checks::fill_allowed_values;

/// Loads every table, view, index and trigger in every attached database (`main`, `temp`, and
/// any `ATTACH`ed ones). Empty databases, usually `temp`, are left out.
pub fn load(connection: &Connection) -> Result<Schema, DriverError> {
    read_catalog(connection).map_err(|error| DriverError::new(error.to_string()))
}

fn read_catalog(connection: &Connection) -> rusqlite::Result<Schema> {
    let mut namespaces = Vec::new();
    for database in database_names(connection)? {
        let relations = load_relations(connection, &database)?;
        if !relations.is_empty() || database == "main" {
            namespaces.push(Namespace {
                functions: Vec::new(),
                objects: load_objects(connection, &database)?,
                name: database,
                relations,
            });
        }
    }
    Ok(Schema { namespaces })
}

fn database_names(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut statement = connection.prepare("SELECT name FROM pragma_database_list ORDER BY seq")?;
    statement.query_map([], |row| row.get(0))?.collect()
}

fn load_relations(connection: &Connection, database: &str) -> rusqlite::Result<Vec<Relation>> {
    // The database name can't be a bound parameter in a FROM clause, so quote it.
    let query = format!(
        "SELECT type, name, sql FROM {}.sqlite_schema \
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
         ORDER BY name",
        Dialect::Sqlite.quote_identifier(database)
    );
    let mut statement = connection.prepare(&query)?;
    let entries: Vec<(String, String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;

    entries
        .into_iter()
        .map(|(kind, name, definition)| {
            // A view over a dropped table can't list its columns; show it without them.
            let (mut columns, primary_key) =
                load_columns(connection, database, &name).unwrap_or_default();
            if let Some(sql) = &definition {
                fill_allowed_values(&mut columns, sql, Dialect::Sqlite);
            }
            Ok(Relation {
                kind: if kind == "view" {
                    RelationKind::View
                } else {
                    RelationKind::Table
                },
                foreign_keys: load_foreign_keys(connection, database, &name).unwrap_or_default(),
                name,
                columns,
                primary_key,
                definition,
            })
        })
        .collect::<rusqlite::Result<_>>()
}

/// The database's indexes and triggers, with the SQL that made them.
/// Indexes SQLite makes itself (for a `UNIQUE` or a primary key) are left out.
fn load_objects(connection: &Connection, database: &str) -> rusqlite::Result<Vec<SchemaObject>> {
    let query = format!(
        "SELECT type, name, tbl_name, sql FROM {}.sqlite_schema \
         WHERE type IN ('index', 'trigger') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
         ORDER BY type, name",
        Dialect::Sqlite.quote_identifier(database)
    );
    let mut statement = connection.prepare(&query)?;
    let objects = statement.query_map([], |row| {
        let kind: String = row.get(0)?;
        Ok(SchemaObject {
            kind: if kind == "index" {
                ObjectKind::Index
            } else {
                ObjectKind::Trigger
            },
            name: row.get(1)?,
            table: row.get(2)?,
            definition: row.get(3)?,
        })
    })?;
    objects.collect()
}

/// The relation's columns, and its primary key columns in key order.
fn load_columns(
    connection: &Connection,
    database: &str,
    relation: &str,
) -> rusqlite::Result<(Vec<ColumnInfo>, Vec<String>)> {
    let mut statement = connection.prepare(
        "SELECT name, type, \"notnull\", pk FROM pragma_table_xinfo(?1, ?2) \
         WHERE hidden IN (0, 2, 3) ORDER BY cid",
    )?;
    let mut columns = Vec::new();
    let mut key_columns: Vec<(i64, String)> = Vec::new();
    let mut rows = statement.query(params![relation, database])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let key_position: i64 = row.get(3)?;
        if key_position > 0 {
            key_columns.push((key_position, name.clone()));
        }
        columns.push(ColumnInfo {
            name,
            type_name: row.get(1)?,
            nullable: row.get::<_, i64>(2)? == 0,
            values: Vec::new(),
        });
    }
    key_columns.sort();
    let primary_key = key_columns.into_iter().map(|(_, name)| name).collect();
    Ok((columns, primary_key))
}

fn load_foreign_keys(
    connection: &Connection,
    database: &str,
    relation: &str,
) -> rusqlite::Result<Vec<ForeignKey>> {
    let mut statement = connection.prepare(
        "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
    )?;
    let mut keys: Vec<(i64, ForeignKey)> = Vec::new();
    let mut rows = statement.query(params![relation, database])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let referenced_column: Option<String> = row.get(3)?;
        if keys.last().is_none_or(|(last_id, _)| *last_id != id) {
            keys.push((
                id,
                ForeignKey {
                    columns: Vec::new(),
                    referenced_namespace: database.to_string(),
                    referenced_relation: row.get(1)?,
                    referenced_columns: Vec::new(),
                },
            ));
        }
        let (_, key) = keys.last_mut().expect("pushed above");
        key.columns.push(row.get(2)?);
        // A NULL target means the key references the other table's primary key.
        key.referenced_columns.extend(referenced_column);
    }
    Ok(keys.into_iter().map(|(_, key)| key).collect())
}
