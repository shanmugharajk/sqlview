//! The two ways a session reports failure: the session itself broke
//! ([`DriverError`]), or running SQL stopped ([`ExecutionError`]).

use std::fmt;

/// A problem with the session itself: it couldn't connect, or the connection broke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverError {
    pub message: String,
}

impl DriverError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DriverError {}

/// Why running SQL stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionError {
    /// The database rejected a statement.
    Statement {
        message: String,
        /// Byte offset in the submitted SQL where the database located the problem,
        /// if it said. Drivers convert the database's own counting (Postgres
        /// counts characters from 1) into this.
        position: Option<usize>,
    },
    /// The user cancelled.
    Cancelled,
    /// The session broke while running.
    Session(DriverError),
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecutionError::Statement { message, .. } => f.write_str(message),
            ExecutionError::Cancelled => f.write_str("Cancelled"),
            ExecutionError::Session(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ExecutionError {}

impl From<DriverError> for ExecutionError {
    fn from(error: DriverError) -> Self {
        ExecutionError::Session(error)
    }
}
