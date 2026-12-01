//! The statement completion works in: the one around the cursor, lexed on
//! its own. Scripts often leave out the `;` between statements, so a blank
//! line before a word that can't continue the last one also ends it.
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
        match trigger::read(statement.tokens.all(), statement.offset_of(cursor)) {
            Some((trigger, Some(body))) => Statement {
                trigger: Some(trigger),
                ..Self::lex(text, statement.in_text(body), dialect)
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
        analyze_lexed(
            tokens.text(),
            &self.lexed,
            tokens,
            self.offset_of(cursor),
            dialect,
        )
    }

    /// Byte `offset` of the whole text, as an offset in the statement.
    pub(super) fn offset_of(&self, offset: usize) -> usize {
        offset - self.range.start
    }

    /// A byte range of the statement, as a range of the whole text.
    pub(super) fn in_text(&self, range: Range<usize>) -> Range<usize> {
        self.range.start + range.start..self.range.start + range.end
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
    "ALTER", "ATTACH", "COPY", "CREATE", "DELETE", "DETACH", "DROP", "EXPLAIN", "GRANT", "INSERT",
    "MERGE", "PRAGMA", "REVOKE", "TRUNCATE", "UPDATE", "VACUUM",
];

/// Words that start a query, which continues an earlier statement only
/// where that one still waits for a query.
const STARTS_A_QUERY: &[&str] = &["SELECT", "WITH"];

/// Words a statement can't end on: what follows them is still part of it.
const AWAITS_MORE: &[&str] = &[
    "ALL",
    "ANALYZE",
    "AS",
    "DISTINCT",
    "EXCEPT",
    "EXPLAIN",
    "INTERSECT",
    "PLAN",
    "UNION",
    "VERBOSE",
];

/// The verbs a `WITH` clause's statement can have.
const VERBS: &[&str] = &["SELECT", "VALUES", "INSERT", "UPDATE", "DELETE", "MERGE"];

/// Scripts often leave out the `;` between statements and separate them by
/// a blank line instead. For completion, a blank line followed by a word
/// that can't continue the statement before (`UPDATE`, or a second
/// `SELECT`) ends it. Only real blank lines count, not one inside a string
/// or a comment.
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
    let mut so_far = SoFar::default();
    let mut after_blank_line = false;
    for token in in_statement {
        if token.kind == TokenKind::Whitespace {
            after_blank_line |= text[token.range.clone()].matches('\n').count() >= 2;
            continue;
        }
        // A comment above a statement belongs to it: the blank line still counts.
        if token.is_trivia() {
            continue;
        }
        let word = &text[token.range.clone()];
        let boundary = token.range.start;
        if after_blank_line && so_far.ends_before(token, word) {
            if boundary > cursor {
                end = boundary;
                break;
            }
            start = boundary;
            so_far = SoFar::default();
        }
        after_blank_line = false;
        so_far.read(token, word);
    }
    start..end
}

/// What a statement holds up to some token, to tell whether the next word
/// can still be part of it.
#[derive(Default)]
struct SoFar<'a> {
    first_word: Option<&'a str>,
    last_word: Option<&'a str>,
    /// How many parentheses are open.
    depth: usize,
    /// Whether it has its verb (outside parentheses).
    has_verb: bool,
    /// Whether it has a query (outside parentheses): a `SELECT` or `VALUES`.
    has_query: bool,
    /// Whether a trigger's or function's `BEGIN … END` body has begun.
    in_body: bool,
}

impl<'a> SoFar<'a> {
    fn read(&mut self, token: &Token, word: &'a str) {
        match token.kind {
            TokenKind::OpenParen => self.depth += 1,
            TokenKind::CloseParen => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        let is = |keywords: &[&str]| is_any(token, word, keywords);
        if self.depth == 0 {
            self.has_verb |= is(VERBS);
            self.has_query |= is(&["SELECT", "VALUES"]);
            self.in_body |= is(&["BEGIN"]) && self.first_is(&["CREATE"]);
        }
        self.first_word.get_or_insert(word);
        self.last_word = Some(word);
    }

    fn first_is(&self, keywords: &[&str]) -> bool {
        self.first_word.is_some_and(|first| {
            keywords
                .iter()
                .any(|keyword| keyword.eq_ignore_ascii_case(first))
        })
    }

    /// Whether the statement is over before `word`, which follows a blank line.
    fn ends_before(&self, token: &Token, word: &str) -> bool {
        let unfinished = self.depth > 0
            || self.in_body
            || self.first_word.is_none()
            || self.last_word.is_some_and(|last| {
                AWAITS_MORE
                    .iter()
                    .any(|keyword| keyword.eq_ignore_ascii_case(last))
            })
            // CTEs still waiting for their statement.
            || (self.first_is(&["WITH"]) && !self.has_verb);
        if unfinished {
            return false;
        }
        // `INSERT INTO t (a, b)` still waits for its query.
        let awaits_query = self.first_is(&["INSERT", "REPLACE"]) && !self.has_query;
        is_any(token, word, STARTS_ON_ITS_OWN)
            || (is_any(token, word, STARTS_A_QUERY) && !awaits_query)
    }
}

/// Whether `token`, whose text is `word`, is one of `keywords`.
fn is_any(token: &Token, word: &str, keywords: &[&str]) -> bool {
    token.kind == TokenKind::Word
        && keywords
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(word))
}
