//! Syntax highlighting for the SQL editor, from our own lexer.
//!
//! A SQL grammar for tree-sitter would add megabytes to the app. Our lexer is
//! exact for the dialects we support and re-lexes a large script in well under
//! a millisecond, so we simply re-lex on every edit.

use std::ops::Range;

use gpui_kit::base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use sqlview_sql::{Dialect, Token, TokenKind, is_keyword, tokenize};

pub struct SqlHighlighter {
    dialect: Dialect,
    text: String,
    tokens: Vec<Token>,
}

impl SqlHighlighter {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            text: String::new(),
            tokens: Vec::new(),
        }
    }

    /// The theme's style name for a token, or `None` for plain text.
    fn style_name(&self, index: usize) -> Option<&'static str> {
        let token = &self.tokens[index];
        match token.kind {
            TokenKind::LineComment | TokenKind::BlockComment => Some("comment"),
            TokenKind::String => Some("string"),
            TokenKind::Number => Some("number"),
            TokenKind::Parameter => Some("variable.special"),
            TokenKind::Operator => Some("operator"),
            TokenKind::QuotedIdentifier => Some("property"),
            TokenKind::Word if is_keyword(&self.text[token.range.clone()], self.dialect) => {
                Some("keyword")
            }
            TokenKind::Word if self.is_followed_by_paren(index) => Some("function"),
            _ => None,
        }
    }

    fn is_followed_by_paren(&self, index: usize) -> bool {
        self.tokens[index + 1..]
            .iter()
            .find(|token| !token.is_trivia())
            .is_some_and(|token| token.kind == TokenKind::OpenParen)
    }
}

impl InputHighlighter for SqlHighlighter {
    fn language(&self) -> SharedString {
        "sql".into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.text = text.to_string();
        self.tokens = tokenize(&self.text, self.dialect);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut runs = Vec::new();
        let mut covered_up_to = range.start;
        let first = self
            .tokens
            .partition_point(|token| token.range.end <= range.start);

        for (index, token) in self.tokens.iter().enumerate().skip(first) {
            if token.range.start >= range.end {
                break;
            }
            let start = token.range.start.max(range.start);
            let end = token.range.end.min(range.end);
            let style = self
                .style_name(index)
                .and_then(|name| resolver.style(name))
                .unwrap_or_default();
            runs.push((start..end, style));
            covered_up_to = end;
        }
        // Text the lexer hasn't seen yet (between an edit and its update) stays plain.
        if covered_up_to < range.end {
            runs.push((covered_up_to..range.end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
