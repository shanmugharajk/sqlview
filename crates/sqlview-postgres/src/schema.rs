//! Reading a Postgres database's structure from its catalog.
//!
//! Three queries cover everything: relations with their columns, primary
//! keys, and foreign keys. System schemas and objects owned by extensions are
//! left out; the session's own temporary schema is kept.

use std::collections::BTreeMap;

use sqlview_driver::{ColumnInfo, ForeignKey, Namespace, Relation, RelationKind, Schema};
use tokio_postgres::Client;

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

pub async fn load(client: &Client) -> Result<Schema, tokio_postgres::Error> {
    let relations_query = format!(
        "SELECT n.nspname, c.relname, c.relkind::text,
                CASE WHEN c.relkind IN ('v', 'm') THEN pg_get_viewdef(c.oid, true) END,
                a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
         WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND {VISIBLE_NAMESPACE} AND {NOT_FROM_AN_EXTENSION}
         ORDER BY n.nspname, c.relname, a.attnum"
    );
    let keys_query = format!(
        "SELECT n.nspname, c.relname, a.attname
         FROM pg_constraint k
         JOIN pg_class c ON c.oid = k.conrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         CROSS JOIN LATERAL unnest(k.conkey) WITH ORDINALITY AS key(attnum, position)
         JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = key.attnum
         WHERE k.contype = 'p' AND {VISIBLE_NAMESPACE}
         ORDER BY n.nspname, c.relname, key.position"
    );
    let foreign_keys_query = format!(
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
    );

    // All three go out together, in one round trip.
    let (relation_rows, key_rows, foreign_key_rows) = futures_util::try_join!(
        client.query(&relations_query, &[]),
        client.query(&keys_query, &[]),
        client.query(&foreign_keys_query, &[]),
    )?;

    // Namespace name → relation name → relation, kept in name order.
    let mut namespaces: BTreeMap<String, BTreeMap<String, Relation>> = BTreeMap::new();
    for row in &relation_rows {
        let namespace: String = row.get(0);
        let name: String = row.get(1);
        let kind: String = row.get(2);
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
                definition: row.get(3),
            });
        if let Some(column) = row.get::<_, Option<String>>(4) {
            relation.columns.push(ColumnInfo {
                name: column,
                type_name: row.get(5),
                nullable: row.get(6),
            });
        }
    }

    for row in &key_rows {
        if let Some(relation) = relation_mut(&mut namespaces, row.get(0), row.get(1)) {
            relation.primary_key.push(row.get(2));
        }
    }

    let mut last_constraint = None;
    for row in &foreign_key_rows {
        let constraint: i64 = row.get(0);
        let Some(relation) = relation_mut(&mut namespaces, row.get(1), row.get(2)) else {
            continue;
        };
        if last_constraint != Some(constraint) {
            relation.foreign_keys.push(ForeignKey {
                columns: Vec::new(),
                referenced_namespace: row.get(4),
                referenced_relation: row.get(5),
                referenced_columns: Vec::new(),
            });
            last_constraint = Some(constraint);
        }
        let key = relation.foreign_keys.last_mut().expect("pushed above");
        key.columns.push(row.get(3));
        key.referenced_columns.push(row.get(6));
    }

    Ok(Schema {
        namespaces: namespaces
            .into_iter()
            .map(|(name, relations)| Namespace {
                name,
                relations: relations.into_values().collect(),
            })
            .collect(),
    })
}

fn relation_mut<'a>(
    namespaces: &'a mut BTreeMap<String, BTreeMap<String, Relation>>,
    namespace: String,
    name: String,
) -> Option<&'a mut Relation> {
    namespaces.get_mut(&namespace)?.get_mut(&name)
}
