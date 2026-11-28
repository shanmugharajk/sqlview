//! SQL language tools for sqlview.
//!
//! Everything here works on half-written SQL, because that's what an editor
//! holds most of the time. Nothing panics on malformed input; an unterminated
//! string simply runs to the end of the text.

mod dialect;
mod keywords;
mod lexer;

pub use dialect::Dialect;
pub use keywords::is_keyword;
pub use lexer::{Token, TokenKind, tokenize};
