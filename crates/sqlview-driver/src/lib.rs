//! The database driver abstraction.
//!
//! The UI only ever talks to these types. Everything specific to SQLite or
//! Postgres lives in a driver crate that implements [`Session`].

mod config;
mod error;
mod execution;
mod result;
mod rows;
mod session;
pub mod streaming;

pub use config::{ConnectionConfig, PostgresConfig, SqliteConfig, SslMode};
pub use error::{DriverError, ExecutionError};
pub use execution::{ExecutionEvent, Flow, StatementSummary};
pub use result::{Column, TypeKind};
pub use rows::{Cell, RowBatch, RowBuilder};
pub use session::{CancelHandle, Session};
pub use sqlview_sql::schema::{
    ColumnInfo, ForeignKey, Function, Namespace, ObjectKind, Relation, RelationKind, Schema,
    SchemaObject,
};
pub use sqlview_sql::{Dialect, StatementKind};
