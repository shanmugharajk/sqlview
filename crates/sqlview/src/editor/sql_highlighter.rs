//! Syntax highlighting for the SQL editor, from our own lexer.
//!
//! A SQL grammar for tree-sitter would add megabytes to the app. Our lexer is
//! exact for the dialects we support and fast enough to re-lex the whole text
//! on every edit: about 0.3 ms for a 2,400-line script and 1.8 ms for 12,000
//! lines (`cargo run --release -p sqlview-sql --example lex_speed`).
//!
//! Each edit works out every token's style once; painting then only looks
//! them up.

use std::ops::Range;

use gpui_kit::base::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use sqlview_sql::{Dialect, Token, TokenKind, is_keyword, tokenize};

pub struct SqlHighlighter {
    dialect: Dialect,
    /// The styled stretches of text, in order. Text between them is plain.
    spans: Vec<StyledSpan>,
}

struct StyledSpan {
    range: Range<usize>,
    /// The theme's name for the style: `keyword`, `string`, …
    style: &'static str,
}

impl SqlHighlighter {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            spans: Vec::new(),
        }
    }
}

/// The theme's style name for `tokens[index]`, or `None` for plain text.
fn style_name(
    text: &str,
    tokens: &[Token],
    index: usize,
    dialect: Dialect,
) -> Option<&'static str> {
    let token = &tokens[index];
    match token.kind {
        TokenKind::LineComment | TokenKind::BlockComment => Some("comment"),
        TokenKind::String => Some("string"),
        TokenKind::Number => Some("number"),
        TokenKind::Parameter => Some("variable.special"),
        TokenKind::Operator => Some("operator"),
        TokenKind::QuotedIdentifier => Some("property"),
        TokenKind::Word if is_keyword(&text[token.range.clone()], dialect) => Some("keyword"),
        TokenKind::Word if is_followed_by_paren(tokens, index) => Some("function"),
        _ => None,
    }
}

fn is_followed_by_paren(tokens: &[Token], index: usize) -> bool {
    tokens[index + 1..]
        .iter()
        .find(|token| !token.is_trivia())
        .is_some_and(|token| token.kind == TokenKind::OpenParen)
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
        let text = text.to_string();
        let tokens = tokenize(&text, self.dialect);
        self.spans = (0..tokens.len())
            .filter_map(|index| {
                let style = style_name(&text, &tokens, index, self.dialect)?;
                Some(StyledSpan {
                    range: tokens[index].range.clone(),
                    style,
                })
            })
            .collect();
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut runs = Vec::new();
        let mut covered_up_to = range.start;
        let first = self
            .spans
            .partition_point(|span| span.range.end <= range.start);

        for span in &self.spans[first..] {
            if span.range.start >= range.end {
                break;
            }
            let start = span.range.start.max(range.start);
            let end = span.range.end.min(range.end);
            if covered_up_to < start {
                runs.push((covered_up_to..start, HighlightStyle::default()));
            }
            runs.push((start..end, resolver.style(span.style).unwrap_or_default()));
            covered_up_to = end;
        }
        if covered_up_to < range.end {
            runs.push((covered_up_to..range.end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
