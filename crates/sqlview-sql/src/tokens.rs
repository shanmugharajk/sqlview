//! A text's meaningful tokens, with how its parentheses pair up.
//!
//! Completion reads one statement in many ways on every keystroke: the scope,
//! the grammar's next word, the column a value is compared with. They all
//! read the same tokens, so the statement is lexed once, its parentheses
//! paired once, and every reader looks things up here instead of walking
//! the tokens again.
//!
//! Two kinds of `usize` meet here. A token *index* (`index`, `last`, `open`)
//! counts meaningful tokens; a byte *offset* (`offset`, `at`) is a position
//! in the text the tokens are of. [`Tokens::ending_by`], [`Tokens::last_before`]
//! and [`Tokens::starting_before`] turn an offset into an index.

use std::ops::Range;

use crate::{Dialect, Token, TokenKind, tokenize};

/// The meaningful tokens of a text (no whitespace or comments), each with
/// its parenthesis depth and, for a parenthesis, its partner.
pub(crate) struct TokenList<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    /// How many parentheses are open just before each token.
    depth: Vec<usize>,
    /// For a `(`, the index of its `)`; for a `)`, the index of its `(`.
    matching: Vec<Option<usize>>,
}

impl<'a> TokenList<'a> {
    pub(crate) fn new(text: &'a str, dialect: Dialect) -> Self {
        Self::from_lexed(text, &tokenize(text, dialect))
    }

    /// From `text`'s tokens, as [`tokenize`] made them.
    pub(crate) fn from_lexed(text: &'a str, lexed: &[Token]) -> Self {
        let tokens: Vec<Token> = lexed
            .iter()
            .filter(|token| !token.is_trivia())
            .cloned()
            .collect();
        let mut depth = Vec::with_capacity(tokens.len());
        let mut matching = vec![None; tokens.len()];
        let mut open: Vec<usize> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            depth.push(open.len());
            match token.kind {
                TokenKind::OpenParen => open.push(index),
                TokenKind::CloseParen => {
                    if let Some(opener) = open.pop() {
                        matching[opener] = Some(index);
                        matching[index] = Some(opener);
                    }
                }
                _ => {}
            }
        }
        TokenList {
            text,
            tokens,
            depth,
            matching,
        }
    }

    /// All of the tokens.
    pub(crate) fn all(&self) -> Tokens<'_> {
        Tokens {
            text: self.text,
            tokens: &self.tokens,
            depth: &self.depth,
            matching: &self.matching,
        }
    }
}

/// A run of meaningful tokens from the start of a [`TokenList`]: all of them,
/// or those before some offset. Indexes past the end read as nothing.
#[derive(Clone, Copy)]
pub(crate) struct Tokens<'t> {
    text: &'t str,
    tokens: &'t [Token],
    depth: &'t [usize],
    matching: &'t [Option<usize>],
}

impl<'t> Tokens<'t> {
    pub(crate) fn len(&self) -> usize {
        self.tokens.len()
    }

    /// The text the tokens are of.
    pub(crate) fn text(&self) -> &'t str {
        self.text
    }

    #[inline]
    pub(crate) fn get(&self, index: usize) -> Option<&'t Token> {
        self.tokens.get(index)
    }

    #[inline]
    pub(crate) fn kind(&self, index: usize) -> Option<TokenKind> {
        self.get(index).map(|token| token.kind)
    }

    /// The token's text as written, or `""` past the end.
    #[inline]
    pub(crate) fn text_of(&self, index: usize) -> &'t str {
        self.get(index)
            .map_or("", |token| &self.text[token.range.clone()])
    }

    /// The token's text when it's a word (a keyword or a bare name).
    #[inline]
    pub(crate) fn word(&self, index: usize) -> Option<&'t str> {
        let token = self.get(index)?;
        (token.kind == TokenKind::Word).then(|| &self.text[token.range.clone()])
    }

    /// Whether the token is the word `keyword`, in any case.
    #[inline]
    pub(crate) fn is(&self, index: usize, keyword: &str) -> bool {
        self.word(index)
            .is_some_and(|word| word.eq_ignore_ascii_case(keyword))
    }

    #[inline]
    pub(crate) fn is_any(&self, index: usize, keywords: &[&str]) -> bool {
        self.word(index).is_some_and(|word| {
            keywords
                .iter()
                .any(|keyword| keyword.eq_ignore_ascii_case(word))
        })
    }

    /// Whether the token just before `index` is the word `keyword`.
    pub(crate) fn preceded_by(&self, index: usize, keyword: &str) -> bool {
        index > 0 && self.is(index - 1, keyword)
    }

    /// Whether the token is a name: a word or a quoted identifier.
    pub(crate) fn is_name(&self, index: usize) -> bool {
        matches!(
            self.kind(index),
            Some(TokenKind::Word | TokenKind::QuotedIdentifier)
        )
    }

    /// A name as SQL means it: a word as written, a quoted name without its quotes.
    pub(crate) fn name(&self, index: usize) -> Option<String> {
        match self.kind(index)? {
            TokenKind::Word => Some(self.text_of(index).to_string()),
            TokenKind::QuotedIdentifier => Some(crate::quoting::unquote(self.text_of(index))),
            _ => None,
        }
    }

    /// The names among the tokens `indexes`, in order.
    pub(crate) fn names_in(&self, indexes: Range<usize>) -> Vec<String> {
        indexes.filter_map(|index| self.name(index)).collect()
    }

    /// Whether the token is the name `name`, bare or quoted, in any case.
    pub(crate) fn is_named(&self, index: usize, name: &str) -> bool {
        match self.kind(index) {
            Some(TokenKind::Word) => self.text_of(index).eq_ignore_ascii_case(name),
            Some(TokenKind::QuotedIdentifier) => {
                crate::quoting::unquote(self.text_of(index)).eq_ignore_ascii_case(name)
            }
            _ => false,
        }
    }

    /// Whether any token is the word `keyword`.
    pub(crate) fn mentions(&self, keyword: &str) -> bool {
        (0..self.len()).any(|index| self.is(index, keyword))
    }

    /// Whether `qualifier.column` is written at token `index`.
    pub(crate) fn is_column_of(&self, index: usize, qualifier: &str, column: &str) -> bool {
        self.is_named(index, qualifier)
            && self.kind(index + 1) == Some(TokenKind::Dot)
            && self.is_named(index + 2, column)
    }

    /// Whether `qualifier.column` is written anywhere.
    pub(crate) fn names_column(&self, qualifier: &str, column: &str) -> bool {
        (0..self.len()).any(|index| self.is_column_of(index, qualifier, column))
    }

    /// Whether `a = b` is written, either way round, each a `(qualifier, column)`.
    pub(crate) fn equates(&self, a: (&str, &str), b: (&str, &str)) -> bool {
        let sides_at = |equals: usize, left: (&str, &str), right: (&str, &str)| {
            equals >= 3
                && self.is_column_of(equals - 3, left.0, left.1)
                && self.is_column_of(equals + 1, right.0, right.1)
        };
        (0..self.len())
            .filter(|&index| self.text_of(index) == "=")
            .any(|equals| sides_at(equals, a, b) || sides_at(equals, b, a))
    }

    /// The column a `[qualifier.]name` written at token `start` names, unless
    /// it's a call: `o.status DESC` → `status`.
    pub(crate) fn column_named_at(&self, start: usize) -> Option<String> {
        let name = if self.kind(start + 1) == Some(TokenKind::Dot) {
            start + 2
        } else {
            start
        };
        let is_call = self.kind(name + 1) == Some(TokenKind::OpenParen);
        if is_call || !self.is_name(start) {
            return None;
        }
        self.name(name)
    }

    /// The items of the list that starts after token `keyword`, up to the
    /// end: the token index each item starts at, split by the commas at the
    /// keyword's own depth.
    pub(crate) fn list_items_after(&self, keyword: usize) -> Vec<usize> {
        let depth = self.depth(keyword);
        let commas = (keyword + 1..self.len()).filter(|&index| {
            self.kind(index) == Some(TokenKind::Comma) && self.depth(index) == depth
        });
        std::iter::once(keyword + 1)
            .chain(commas.map(|comma| comma + 1))
            .filter(|&start| start < self.len())
            .collect()
    }

    /// How many parentheses are open just before the token (0 past the end).
    pub(crate) fn depth(&self, index: usize) -> usize {
        self.depth.get(index).copied().unwrap_or(0)
    }

    /// The parenthesis pairing with the one at `index`, if it's among these tokens.
    pub(crate) fn matching(&self, index: usize) -> Option<usize> {
        self.matching
            .get(index)
            .copied()
            .flatten()
            .filter(|&partner| partner < self.len())
    }

    /// The innermost `(` before token `end` that isn't closed before it.
    pub(crate) fn enclosing_open(&self, end: usize) -> Option<usize> {
        let mut index = end.min(self.len());
        while index > 0 {
            index -= 1;
            match self.kind(index) {
                // A closed group: skip to its `(`. A stray `)` closes everything before it.
                Some(TokenKind::CloseParen) => index = self.matching(index)?,
                Some(TokenKind::OpenParen) => return Some(index),
                _ => {}
            }
        }
        None
    }

    /// The tokens before `end` at its own nesting, nearest first: parenthesized
    /// groups are skipped whole, and the walk stops at the `(` that encloses
    /// `end` (or a stray `)`, which closes everything before it).
    pub(crate) fn same_level_before(&self, end: usize) -> impl Iterator<Item = usize> + 't {
        let tokens = *self;
        let mut next = end.min(self.len());
        std::iter::from_fn(move || {
            loop {
                let index = next.checked_sub(1)?;
                next = index;
                match tokens.kind(index)? {
                    TokenKind::CloseParen => match tokens.matching(index) {
                        Some(open) => next = open,
                        None => next = 0,
                    },
                    TokenKind::OpenParen => next = 0,
                    _ => return Some(index),
                }
            }
        })
    }

    /// The innermost `(` still open after the last token.
    pub(crate) fn open_at_end(&self) -> Option<usize> {
        self.enclosing_open(self.len())
    }

    /// How many tokens end at or before byte `offset`.
    pub(crate) fn ending_by(&self, offset: usize) -> usize {
        self.tokens
            .partition_point(|token| token.range.end <= offset)
    }

    /// The index of the last token that ends by byte `offset`: the one just
    /// before a word that starts there.
    pub(crate) fn last_before(&self, offset: usize) -> Option<usize> {
        self.ending_by(offset).checked_sub(1)
    }

    /// How many tokens start before byte `offset`.
    pub(crate) fn starting_before(&self, offset: usize) -> usize {
        self.tokens
            .partition_point(|token| token.range.start < offset)
    }

    /// The index of the token that starts at byte `offset`, if one does.
    pub(crate) fn starting_at(&self, offset: usize) -> Option<usize> {
        let index = self.starting_before(offset);
        self.get(index)
            .is_some_and(|token| token.range.start == offset)
            .then_some(index)
    }

    /// The indexes of the tokens inside the byte range `range`.
    pub(crate) fn within(&self, range: Range<usize>) -> Range<usize> {
        self.starting_before(range.start)..self.ending_by(range.end)
    }

    /// The tokens that end at or before byte `offset`.
    pub(crate) fn before(&self, offset: usize) -> Tokens<'t> {
        let len = self.ending_by(offset);
        Tokens {
            text: self.text,
            tokens: &self.tokens[..len],
            depth: &self.depth[..len],
            matching: &self.matching[..len],
        }
    }

    /// Where the statement itself starts, after a leading `EXPLAIN`, its
    /// `(options)` and `ANALYZE`, `VERBOSE` or `QUERY PLAN`.
    pub(crate) fn after_explain(&self) -> usize {
        if !self.is(0, "EXPLAIN") {
            return 0;
        }
        let mut index = 1;
        if self.kind(index) == Some(TokenKind::OpenParen) {
            index = self.matching(index).map_or(self.len(), |close| close + 1);
        }
        while self.is_any(index, &["ANALYZE", "VERBOSE", "QUERY", "PLAN"]) {
            index += 1;
        }
        index
    }

    /// Where the statement's own verb is, past a leading `EXPLAIN` and the
    /// CTEs of a `WITH`: the `UPDATE` of `WITH paid AS (…) UPDATE …`. Past
    /// the end while the CTEs are still being written.
    pub(crate) fn main_verb(&self) -> usize {
        const VERBS: &[&str] = &[
            "SELECT", "INSERT", "UPDATE", "DELETE", "VALUES", "MERGE", "REPLACE", "TABLE",
        ];
        let start = self.after_explain();
        if !self.is(start, "WITH") {
            return start;
        }
        (start + 1..self.len())
            .find(|&index| self.depth(index) == 0 && self.is_any(index, VERBS))
            .unwrap_or(self.len())
    }

    /// Whether the statement's own verb is one of `verbs`.
    pub(crate) fn statement_is_any(&self, verbs: &[&str]) -> bool {
        self.is_any(self.main_verb(), verbs)
    }
}

impl std::ops::Index<usize> for Tokens<'_> {
    type Output = Token;

    fn index(&self, index: usize) -> &Token {
        &self.tokens[index]
    }
}

#[cfg(test)]
mod tests {
    use super::TokenList;
    use crate::Dialect;

    #[test]
    fn pairs_parentheses_and_knows_their_depth() {
        let list = TokenList::new("f(a, (b)) )", Dialect::Postgres);
        let tokens = list.all();
        assert_eq!(tokens.matching(1), Some(7));
        assert_eq!(tokens.matching(7), Some(1));
        assert_eq!(tokens.matching(4), Some(6));
        assert_eq!(tokens.matching(8), None, "a stray `)` pairs with nothing");
        assert_eq!(tokens.depth(5), 2);
        assert_eq!(tokens.depth(8), 0);
    }

    #[test]
    fn finds_the_parenthesis_still_open() {
        let list = TokenList::new("f(a, (b), c", Dialect::Postgres);
        let tokens = list.all();
        assert_eq!(tokens.open_at_end(), Some(1));
        assert_eq!(tokens.enclosing_open(6), Some(4));
        let before = tokens.before(7);
        assert_eq!(before.len(), 6);
        assert_eq!(before.matching(4), None, "its `)` comes after the offset");
    }
}
