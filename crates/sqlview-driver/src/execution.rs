//! What a session reports while it runs SQL.

use std::ops::Range;

use sqlview_sql::StatementKind;

use crate::RowBatch;

/// A column of a result set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The type as the database names it (`integer`, `timestamptz`, …).
    /// Empty when the database doesn't say, as for SQLite expressions.
    pub type_name: String,
    pub kind: TypeKind,
}

/// A coarse type family, enough for the grid to align and format values
/// without knowing the dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Numeric,
    Text,
    Temporal,
    Boolean,
    Binary,
    Json,
    Array,
    /// Unknown, mixed (SQLite) or something else.
    Other,
}

/// One thing that happened while running SQL, in order.
///
/// A script produces, for each statement: `ResultStarted` and `Rows` if it
/// returns rows, then `StatementDone`. `Notice` can arrive at any point.
#[derive(Debug, Clone)]
pub enum ExecutionEvent {
    ResultStarted {
        /// Where the statement sits in the submitted SQL.
        statement: Range<usize>,
        columns: Vec<Column>,
    },
    Rows(RowBatch),
    StatementDone {
        statement: Range<usize>,
        summary: StatementSummary,
    },
    Notice(String),
}

/// How a statement finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSummary {
    /// What kind of statement it was, so the UI knows whether to reload the schema.
    pub kind: StatementKind,
    /// Rows inserted, updated or deleted, when the statement changed data.
    pub rows_affected: Option<u64>,
    /// Whether the result was cut off because the caller asked to stop.
    pub stopped_early: bool,
}

/// The caller's answer to a batch of rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Keep sending rows.
    Continue,
    /// Stop reading this result and close it; the session moves on.
    Stop,
}
