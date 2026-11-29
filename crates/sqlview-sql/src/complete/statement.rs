//! The statement completion works in: the one around the cursor, lexed on
//! its own. Scripts often leave out the `;` between statements, so a blank
//! line before a statement that can't continue the last one also ends it.
//! Inside a trigger, it's the body statement around the cursor.

use std::ops::Range;

use super::trigger;
use crate::scope::{Scope, analyze_lexed};
use crate::tokens::TokenList;
use crate::{Dialect, Token, TokenKind};

/// The statement to complete in, lexed once: the one around the cursor, or
/// inside a trigger's body, the body statement around it.
pub(super) struct Statement<'a> {
    /// Its byte range in the whole text.
    pub(super) range: Range<usize>,
    /// Its tokens, as [`crate::tokenize`] made them.
    lexed: Vec<Token>,
    /// Its meaningful tokens.
    pub(super) tokens: TokenList<'a>,
    /// The trigger it's in, header or body.
    pub(super) trigger: Option<trigger::Trigger>,
}

impl<'a> Statement<'a> {
    /// The statement around `cursor` in `text`, which `lexed` holds the tokens of.
    pub(super) fn around(text: &'a str, lexed: &[Token], cursor: usize, dialect: Dialect) -> Self {
        let statement = Self::lex(text, statement_around(text, lexed, cursor), dialect);
        let start = statement.range.start;
        match trigger::read(statement.tokens.all(), cursor - start) {
            Some((trigger, Some(body))) => Statement {
                trigger: Some(trigger),
                ..Self::lex(text, start + body.start..start + body.end, dialect)
            },
            Some((trigger, None)) => Statement {
                trigger: Some(trigger),
                ..statement
            },
            None => statement,
        }
    }

    fn lex(text: &'a str, range: Range<usize>, dialect: Dialect) -> Self {
        let statement = &text[range.clone()];
        let lexed = crate::tokenize(statement, dialect);
        let tokens = TokenList::from_lexed(statement, &lexed);
        Statement {
            range,
            lexed,
            tokens,
            trigger: None,
        }
    }

    /// The scope at byte `cursor` of the whole text.
    pub(super) fn analyze(&self, cursor: usize, dialect: Dialect) -> Scope {
        let tokens = self.tokens.all();
        let at = cursor - self.range.start;
        analyze_lexed(tokens.text(), &self.lexed, tokens, at, dialect)
    }
}

/// The statement the cursor is in, extended to the cursor if it's typing past
/// the statement's last token. Empty, at the cursor, when a `;` lies between.
fn statement_around(text: &str, lexed: &[Token], cursor: usize) -> Range<usize> {
    // A real `;`, not one inside a comment or a string.
    let semicolon_between = |range: Range<usize>| {
        lexed.iter().any(|token| {
            token.kind == TokenKind::Semicolon
                && range.start <= token.range.start
                && token.range.end <= range.end
        })
    };
    let statement = match crate::statements::statement_at_lexed(text, lexed, cursor) {
        // The cursor is above the first statement (in a leading comment, say).
        Some(statement) if statement.start > cursor => cursor..cursor,
        Some(statement) if statement.end >= cursor => statement,
        Some(statement) if !semicolon_between(statement.end..cursor) => statement.start..cursor,
        _ => cursor..cursor,
    };
    within_paragraph(text, lexed, statement, cursor)
}

/// Statements that can't continue an earlier one, so starting a paragraph
/// with one begins a new statement even without a `;` before it.
const STARTS_ON_ITS_OWN: &[&str] = &[
    "ALTER", "CREATE", "DELETE", "DROP", "INSERT", "TRUNCATE", "UPDATE",
];

/// Scripts often leave out the `;` between statements and separate them by
/// a blank line instead. For completion, a blank line followed by a
/// statement that can't continue the one before (`UPDATE`, `DELETE`, …) ends it.
/// Only real blank lines count, not one inside a string or a comment.
fn within_paragraph(
    text: &str,
    lexed: &[Token],
    statement: Range<usize>,
    cursor: usize,
) -> Range<usize> {
    let mut start = statement.start;
    let mut end = statement.end;
    let in_statement = lexed
        .iter()
        .filter(|token| statement.start <= token.range.start && token.range.end <= statement.end);
    let mut previous: Option<&Token> = None;
    for token in in_statement {
        let after_blank_line = previous.is_some_and(|previous| {
            previous.kind == TokenKind::Whitespace
                && text[previous.range.clone()].matches('\n').count() >= 2
        });
        let starts_statement = token.kind == TokenKind::Word
            && STARTS_ON_ITS_OWN
                .iter()
                .any(|keyword| keyword.eq_ignore_ascii_case(&text[token.range.clone()]));
        previous = Some(token);
        if !after_blank_line || !starts_statement {
            continue;
        }
        let boundary = token.range.start;
        if boundary <= cursor {
            start = boundary;
        } else {
            end = boundary;
            break;
        }
    }
    start..end
}
