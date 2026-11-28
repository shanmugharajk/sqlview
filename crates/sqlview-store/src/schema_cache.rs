//! Each connection's schema as last loaded, so a tab completes before its
//! connection is open. Kept in a SQLite database of its own (not the
//! history's: both open at launch, and two first opens of one file race to
//! set its journal mode); read and written off the UI thread.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use sqlview_driver::Schema;

pub struct SchemaCache {
    database: Connection,
}

impl SchemaCache {
    pub fn open(path: &Path) -> rusqlite::Result<SchemaCache> {
        let database = Connection::open(path)?;
        // Another copy of sqlview may hold the file for a moment.
        database.busy_timeout(std::time::Duration::from_secs(2))?;
        database.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS schema_cache (
                 connection TEXT PRIMARY KEY,
                 schema TEXT NOT NULL
             );",
        )?;
        Ok(SchemaCache { database })
    }

    /// The schema last saved for the connection with key `connection`.
    pub fn load(&self, connection: &str) -> Option<Schema> {
        let json: String = self
            .database
            .query_row(
                "SELECT schema FROM schema_cache WHERE connection = ?1",
                params![connection],
                |row| row.get(0),
            )
            .optional()
            .ok()??;
        serde_json::from_str(&json).ok()
    }

    pub fn save(&self, connection: &str, schema: &Schema) -> rusqlite::Result<()> {
        let json = serde_json::to_string(schema).expect("a schema always serializes");
        self.database.execute(
            "INSERT INTO schema_cache (connection, schema) VALUES (?1, ?2)
             ON CONFLICT (connection) DO UPDATE SET schema = excluded.schema",
            params![connection, json],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use sqlview_driver::{Namespace, Relation, RelationKind};

    use super::*;

    #[test]
    fn a_schema_comes_back_as_saved() {
        let folder = tempfile::tempdir().unwrap();
        let cache = SchemaCache::open(&folder.path().join("schema-cache.db")).unwrap();
        assert_eq!(cache.load("shop"), None);
        let mut schema = Schema::default();
        schema.namespaces.push(Namespace {
            name: "main".into(),
            relations: vec![Relation {
                name: "orders".into(),
                kind: RelationKind::Table,
                columns: Vec::new(),
                primary_key: vec!["id".into()],
                foreign_keys: Vec::new(),
                definition: None,
            }],
            functions: Vec::new(),
            objects: Vec::new(),
        });
        cache.save("shop", &schema).unwrap();
        cache.save("shop", &schema).unwrap();
        assert_eq!(cache.load("shop"), Some(schema));
    }
}
