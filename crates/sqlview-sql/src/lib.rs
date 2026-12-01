//! SQL language tools for sqlview.
//!
//! Everything here works on half-written SQL, because that's what an editor
//! holds most of the time. Nothing panics on malformed input; an unterminated
//! string simply runs to the end of the text.

pub mod checks;
mod classify;
mod clause;
pub mod complete;
mod danger;
mod dialect;
pub mod format;
mod keywords;
mod lexer;
mod quoting;
pub mod row_edits;
pub mod schema;
pub mod scope;
mod statements;
mod tokens;
pub mod usage;

pub use classify::{StatementKind, ends_a_transaction};
pub use danger::dangers;
pub use dialect::Dialect;
pub use keywords::is_keyword;
pub use lexer::{Token, TokenKind, tokenize};
pub use statements::{split_statements, statement_at};
