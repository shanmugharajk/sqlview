//! Reading a Postgres database's structure from its catalog.
//!
//! Six queries cover everything: relations with their columns (and an enum
//! column's values), primary keys, foreign keys, check constraints,
//! functions, and indexes, triggers and sequences. They go to the server as one batch through the simple query
//! protocol, so loading the schema costs a single round trip.
//! System schemas and objects owned by extensions are left out; the session's
//! own temporary schema is kept.

use std::collections::BTreeMap;

use sqlview_driver::{
    ColumnInfo, Dialect, DriverError, ForeignKey, Function, Namespace, ObjectKind, Relation,
    RelationKind, Schema, SchemaObject,
};
use sqlview_sql::checks::fill_allowed_values;
use tokio_postgres::{Client, SimpleQueryMessage, SimpleQueryRow};

/// Schemas shown: everything but the system's own, plus this session's temp schema.
const VISIBLE_NAMESPACE: &str = "
    n.nspname NOT IN ('pg_catalog', 'information_schema')
    AND n.nspname NOT LIKE 'pg\\_toast%'
    AND (n.nspname NOT LIKE 'pg\\_temp\\_%' OR n.oid = pg_my_temp_schema())";

/// Relations created by an extension (`CREATE EXTENSION postgis` adds dozens).
const NOT_FROM_AN_EXTENSION: &str = "
    NOT EXISTS (
        SELECT 1 FROM pg_depend d
        WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e'
    )";

/// Relations by namespace name, then relation name, each kept in name order.
type RelationsByNamespace = BTreeMap<String, BTreeMap<String, Relation>>;

/// Loads the whole schema in one round trip: runs every catalog query as one
/// batch, then builds the schema from each query's rows.
pub async fn load(client: &Client) -> Result<Schema, DriverError> {
    let [
        relation_rows,
        key_rows,
        foreign_key_rows,
        check_rows,
        function_rows,
        object_rows,
    ] = run_catalog_queries(client).await?;

    let mut relations = read_relations(&relation_rows);
    apply_primary_keys(&mut relations, &key_rows);
    apply_foreign_keys(&mut relations, &foreign_key_rows);
    apply_checks(&mut relations, &check_rows);
    let functions = read_by_namespace(&function_rows, read_function);
    let objects = read_by_namespace(&object_rows, read_object);
    Ok(assemble(relations, functions, objects))
}

/// Sends the six catalog queries as one batch, and returns each one's rows.
async fn run_catalog_queries(client: &Client) -> Result<[Vec<SimpleQueryRow>; 6], DriverError> {
    let batch = [
        relations_query(),
        primary_keys_query(),
        foreign_keys_query(),
        checks_query(),
        functions_query(),
        objects_query(),
    ]
    .join(";\n");
    let messages = client
        .simple_query(&batch)
        .await
        .map_err(|error| DriverError::new(format!("Couldn't read the schema: {error}")))?;
    let mut results = rows_per_statement(messages);
    results.truncate(6);
    <[_; 6]>::try_from(results)
        .map_err(|_| DriverError::new("The server answered the schema queries unexpectedly."))
}

/// Every relation with its columns (and an enum column's values), one row per column.
fn relations_query() -> String {
    format!(
        "SELECT n.nspname, c.relname, c.relkind::text,
                CASE WHEN c.relkind IN ('v', 'm') THEN pg_get_viewdef(c.oid, true) END,
                a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull,
                (SELECT string_agg(e.enumlabel, E'\\x1f' ORDER BY e.enumsortorder)
                 FROM pg_enum e WHERE e.enumtypid = a.atttypid)
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
         WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND {VISIBLE_NAMESPACE} AND {NOT_FROM_AN_EXTENSION}
         ORDER BY n.nspname, c.relname, a.attnum"
    )
}

/// Each primary key's columns, in key order.
fn primary_keys_query() -> String {
    format!(
        "SELECT n.nspname, c.relname, a.attname
         FROM pg_constraint k
         JOIN pg_class c ON c.oid = k.conrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         CROSS JOIN LATERAL unnest(k.conkey) WITH ORDINALITY AS key(attnum, position)
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = key.attnum
         WHERE k.contype = 'p' AND {VISIBLE_NAMESPACE}
         ORDER BY n.nspname, c.relname, key.position"
    )
}

/// Each foreign key's column pairs, one row per pair, grouped by constraint.
fn foreign_keys_query() -> String {
    format!(
        "SELECT k.oid::bigint, n.nspname, c.relname, a.attname, rn.nspname, rc.relname, ra.attname
         FROM pg_constraint k
         JOIN pg_class c ON c.oid = k.conrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         JOIN pg_class rc ON rc.oid = k.confrelid
         JOIN pg_namespace rn ON rn.oid = rc.relnamespace
         CROSS JOIN LATERAL unnest(k.conkey, k.confkey) WITH ORDINALITY AS key(attnum, ref_attnum, position)
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = key.attnum
         JOIN pg_attribute ra ON ra.attrelid = rc.oid AND ra.attnum = key.ref_attnum
         WHERE k.contype = 'f' AND {VISIBLE_NAMESPACE}
         ORDER BY k.oid, key.position"
    )
}

/// Every check constraint's definition.
fn checks_query() -> String {
    format!(
        "SELECT n.nspname, c.relname, pg_get_constraintdef(k.oid)
         FROM pg_constraint k
         JOIN pg_class c ON c.oid = k.conrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE k.contype = 'c' AND {VISIBLE_NAMESPACE}"
    )
}

/// Functions you'd call in a query: not procedures, not trigger functions,
/// not those an extension brought.
fn functions_query() -> String {
    format!(
        "SELECT n.nspname, p.proname,
                pg_get_function_identity_arguments(p.oid), pg_get_function_result(p.oid),
                CASE WHEN p.prokind <> 'a' THEN pg_get_functiondef(p.oid) END
         FROM pg_proc p
         JOIN pg_namespace n ON n.oid = p.pronamespace
         WHERE p.prokind IN ('f', 'a', 'w') AND p.prorettype <> 'trigger'::regtype
           AND {VISIBLE_NAMESPACE}
           AND NOT EXISTS (
               SELECT 1 FROM pg_depend d
               WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e'
           )
         ORDER BY n.nspname, p.proname"
    )
}

/// Indexes and triggers by the table they belong to, then sequences.
///
/// Left out, as SQLite leaves out its own: indexes a constraint made (primary
/// keys, UNIQUE), the copies a partition gets of its parent's indexes and
/// triggers, and the sequences behind identity columns.
fn objects_query() -> String {
    format!(
        "SELECT n.nspname, 'index', ic.relname, c.relname, pg_get_indexdef(i.indexrelid)
         FROM pg_index i
         JOIN pg_class ic ON ic.oid = i.indexrelid
         JOIN pg_class c ON c.oid = i.indrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE {VISIBLE_NAMESPACE} AND {NOT_FROM_AN_EXTENSION} AND NOT c.relispartition
           AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid)
         UNION ALL
         SELECT n.nspname, 'trigger', t.tgname, c.relname, pg_get_triggerdef(t.oid, true)
         FROM pg_trigger t
         JOIN pg_class c ON c.oid = t.tgrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE NOT t.tgisinternal AND {VISIBLE_NAMESPACE} AND {NOT_FROM_AN_EXTENSION}
           AND NOT c.relispartition
         UNION ALL
         SELECT n.nspname, 'sequence', c.relname, NULL, NULL
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE c.relkind = 'S' AND {VISIBLE_NAMESPACE} AND {NOT_FROM_AN_EXTENSION}
           AND NOT EXISTS (
               SELECT 1 FROM pg_depend d
               WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'i'
           )
         ORDER BY 1, 2, 3"
    )
}

/// The relations and their columns, from [`relations_query`]'s rows.
fn read_relations(rows: &[SimpleQueryRow]) -> RelationsByNamespace {
    let mut namespaces = RelationsByNamespace::new();
    for row in rows {
        let namespace = text(row, 0);
        let name = text(row, 1);
        let kind = text(row, 2);
        let relation = namespaces
            .entry(namespace)
            .or_default()
            .entry(name.clone())
            .or_insert_with(|| Relation {
                name,
                kind: match kind.as_str() {
                    "v" => RelationKind::View,
                    "m" => RelationKind::MaterializedView,
                    _ => RelationKind::Table,
                },
                columns: Vec::new(),
                primary_key: Vec::new(),
                foreign_keys: Vec::new(),
                definition: row.get(3).map(str::to_string),
            });
        if let Some(column) = row.get(4) {
            relation.columns.push(ColumnInfo {
                name: column.to_string(),
                type_name: text(row, 5),
                nullable: row.get(6) == Some("t"),
                values: row
                    .get(7)
                    .map(|values| values.split('\u{1f}').map(str::to_string).collect())
                    .unwrap_or_default(),
            });
        }
    }
    namespaces
}

fn apply_primary_keys(relations: &mut RelationsByNamespace, rows: &[SimpleQueryRow]) {
    for row in rows {
        if let Some(relation) = relation_mut(relations, row.get(0), row.get(1)) {
            relation.primary_key.push(text(row, 2));
        }
    }
}

/// Adds each foreign key to its table. A key's column pairs arrive on
/// consecutive rows, so a new constraint id starts a new key.
fn apply_foreign_keys(relations: &mut RelationsByNamespace, rows: &[SimpleQueryRow]) {
    let mut last_constraint = None;
    for row in rows {
        let constraint = row.get(0);
        let Some(relation) = relation_mut(relations, row.get(1), row.get(2)) else {
            continue;
        };
        if last_constraint != Some(constraint) {
            relation.foreign_keys.push(ForeignKey {
                columns: Vec::new(),
                referenced_namespace: text(row, 4),
                referenced_relation: text(row, 5),
                referenced_columns: Vec::new(),
            });
            last_constraint = Some(constraint);
        }
        let key = relation.foreign_keys.last_mut().expect("pushed above");
        key.columns.push(text(row, 3));
        key.referenced_columns.push(text(row, 6));
    }
}

/// Fills in the values a `CHECK (column IN (…))` allows.
fn apply_checks(relations: &mut RelationsByNamespace, rows: &[SimpleQueryRow]) {
    for row in rows {
        if let Some(relation) = relation_mut(relations, row.get(0), row.get(1)) {
            fill_allowed_values(&mut relation.columns, &text(row, 2), Dialect::Postgres);
        }
    }
}

/// Rows whose first column is the namespace, each read by `read`, by namespace.
fn read_by_namespace<T>(
    rows: &[SimpleQueryRow],
    read: impl Fn(&SimpleQueryRow) -> T,
) -> BTreeMap<String, Vec<T>> {
    let mut by_namespace: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for row in rows {
        by_namespace
            .entry(text(row, 0))
            .or_default()
            .push(read(row));
    }
    by_namespace
}

fn read_function(row: &SimpleQueryRow) -> Function {
    Function {
        name: text(row, 1),
        arguments: text(row, 2),
        result: text(row, 3),
        definition: row.get(4).map(str::to_string),
    }
}

fn read_object(row: &SimpleQueryRow) -> SchemaObject {
    let kind = match row.get(1) {
        Some("index") => ObjectKind::Index,
        Some("trigger") => ObjectKind::Trigger,
        _ => ObjectKind::Sequence,
    };
    SchemaObject {
        name: text(row, 2),
        kind,
        table: row.get(3).map(str::to_string),
        definition: row.get(4).map(str::to_string),
    }
}

/// Puts the relations, functions and other objects together, one namespace each.
fn assemble(
    mut relations: RelationsByNamespace,
    mut functions: BTreeMap<String, Vec<Function>>,
    mut objects: BTreeMap<String, Vec<SchemaObject>>,
) -> Schema {
    // A schema can hold only functions, or only sequences and the like.
    for namespace in functions.keys().chain(objects.keys()) {
        relations.entry(namespace.clone()).or_default();
    }
    Schema {
        namespaces: relations
            .into_iter()
            .map(|(name, relations)| Namespace {
                functions: functions.remove(&name).unwrap_or_default(),
                objects: objects.remove(&name).unwrap_or_default(),
                name,
                relations: relations.into_values().collect(),
            })
            .collect(),
    }
}

fn relation_mut<'a>(
    namespaces: &'a mut RelationsByNamespace,
    namespace: Option<&str>,
    name: Option<&str>,
) -> Option<&'a mut Relation> {
    namespaces.get_mut(namespace?)?.get_mut(name?)
}

/// A column's text; catalog columns we read are never NULL except where noted.
fn text(row: &SimpleQueryRow, index: usize) -> String {
    row.get(index).unwrap_or_default().to_string()
}

/// Splits a batch's messages into one list of rows per statement.
fn rows_per_statement(messages: Vec<SimpleQueryMessage>) -> Vec<Vec<SimpleQueryRow>> {
    let mut results = vec![Vec::new()];
    for message in messages {
        match message {
            SimpleQueryMessage::Row(row) => results.last_mut().expect("never empty").push(row),
            SimpleQueryMessage::CommandComplete(_) => results.push(Vec::new()),
            _ => {}
        }
    }
    results.pop(); // The empty list after the last statement.
    results
}
