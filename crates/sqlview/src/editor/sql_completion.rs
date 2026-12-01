//! Feeds sqlview's completion engine into the editor's completion menu.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::base::input::{CompletionProvider, Rope, RopeExt};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};
use sqlview_sql::Dialect;
use sqlview_sql::complete::{Knowledge, SuggestionKind, complete};

/// Keywords after which a space opens the menu, because a table or
/// condition comes next.
const OPENS_ON_SPACE: &[&str] = &[
    "FROM",
    "JOIN",
    "ON",
    "INTO",
    "UPDATE",
    "WHERE",
    "AND",
    // The first word of a pair, where the next word is all but certain.
    "GROUP",
    "ORDER",
    "PARTITION",
    "LEFT",
    "RIGHT",
    "INNER",
    "CROSS",
    "FULL",
    "IS",
    "NULLS",
    "CONFLICT",
    "OVER",
    "UNION",
];

pub struct SqlCompletionProvider {
    dialect: Cell<Dialect>,
    knowledge: RefCell<Knowledge>,
}

impl SqlCompletionProvider {
    pub fn new(dialect: Dialect) -> Rc<Self> {
        Rc::new(Self {
            dialect: Cell::new(dialect),
            knowledge: RefCell::new(Knowledge::default()),
        })
    }

    /// Suggestions are for this dialect from now on: the tab moved to
    /// another connection.
    pub fn set_dialect(&self, dialect: Dialect) {
        self.dialect.set(dialect);
    }

    /// Suggestions use what's known of the database from now on: its schema,
    /// and the names its queries use.
    pub fn set_knowledge(&self, knowledge: Knowledge) {
        *self.knowledge.borrow_mut() = knowledge;
    }
}

/// Whether typing a space at `offset` should open the menu: only right after
/// a keyword that a table or condition follows. A space anywhere else would
/// pop the menu up mid-sentence.
/// The parts of a menu `item`'s label that what was typed (`query`) matched,
/// for highlighting: the prefix (`cus` in `customers`), a word's start (`ord`
/// in `sales.orders`), or each letter of a looser match (`ordln` in
/// `order_lines`, `pm` in `project_members`). Byte ranges, in order.
pub fn matched_ranges(query: &str, item: &CompletionItem) -> Vec<std::ops::Range<usize>> {
    let label = &item.label;
    let query = query.trim_start_matches('"').to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let lower = label.to_lowercase();
    // Lowercasing can change byte lengths; only highlight when it doesn't.
    if lower.len() != label.len() {
        return Vec::new();
    }
    if lower.starts_with(&query) {
        return std::iter::once(0..query.len()).collect();
    }
    let word_start = lower.match_indices(&query).map(|(at, _)| at).find(|&at| {
        lower[..at]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_alphanumeric())
    });
    if let Some(at) = word_start {
        return std::iter::once(at..at + query.len()).collect();
    }
    // Letter by letter, in order.
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut wanted = query.chars().peekable();
    for (at, c) in lower.char_indices() {
        if wanted.peek() == Some(&c) {
            wanted.next();
            match ranges.last_mut() {
                Some(last) if last.end == at => last.end = at + c.len_utf8(),
                _ => ranges.push(at..at + c.len_utf8()),
            }
        }
    }
    if wanted.peek().is_some() {
        return Vec::new();
    }
    ranges
}

fn space_opens_menu(text: &str, offset: usize) -> bool {
    let before = text.get(..offset).unwrap_or_default().trim_end();
    let word_len: usize = before
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum();
    let word = &before[before.len() - word_len..];
    OPENS_ON_SPACE
        .iter()
        .any(|keyword| keyword.eq_ignore_ascii_case(word))
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let typed_a_character = trigger.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER;
        let known = self.knowledge.borrow().clone();
        let items = menu_items(text, offset, typed_a_character, &known, self.dialect.get());
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    /// Asks for suggestions on a word character, a `.`, or a space. Whether a
    /// space shows anything is decided in `completions`, which sees the text;
    /// the editor is mid-update here and can't be read.
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        match new_text {
            // `'` opens the values a column allows: `status = '`.
            "." | " " | "'" => true,
            _ => !new_text.is_empty() && new_text.chars().all(|c| c.is_alphanumeric() || c == '_'),
        }
    }
}

/// The menu for the cursor at `offset` of `text`: all the work done on a
/// keystroke, from reading the editor's text to the items the menu shows.
/// Empty when nothing should open (see [`space_opens_menu`]).
pub fn menu_items(
    text: &Rope,
    offset: usize,
    typed_a_character: bool,
    known: &Knowledge,
    dialect: Dialect,
) -> Vec<CompletionItem> {
    let text_string = text.to_string();
    let typed_a_space = typed_a_character
        && text_string
            .get(..offset.min(text_string.len()))
            .is_some_and(|before| before.ends_with(char::is_whitespace));
    let completions = complete(&text_string, offset, known, dialect);
    // A menu open after a space takes Enter, so a space opens it only
    // where the next word is all but certain: after the words above, or
    // where the best suggestion is a column's allowed value or a key's
    // partner (`status = |`, `t.assignee_id = |`).
    let sure_of_the_next_word = completions
        .suggestions
        .first()
        .is_some_and(|best| matches!(best.kind, SuggestionKind::Value | SuggestionKind::Join));
    if typed_a_space && !space_opens_menu(&text_string, offset) && !sure_of_the_next_word {
        return Vec::new();
    }
    // The menu highlights as many leading characters as the filter text is long.
    let typed = text_string
        .get(completions.replace.clone())
        .unwrap_or_default()
        .to_string();
    let start = text.offset_to_position(completions.replace.start);
    let end = text.offset_to_position(completions.replace.end);
    completions
        .suggestions
        .into_iter()
        .enumerate()
        .map(|(rank, suggestion)| CompletionItem {
            kind: Some(item_kind(suggestion.kind)),
            detail: (!suggestion.detail.is_empty()).then_some(suggestion.detail),
            // Keep our ranking: the menu sorts by this text.
            sort_text: Some(format!("{rank:04}")),
            filter_text: Some(typed.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                lsp_types::Range::new(start, end),
                suggestion.insert,
            ))),
            label: suggestion.label,
            ..CompletionItem::default()
        })
        .collect()
}

fn item_kind(kind: SuggestionKind) -> CompletionItemKind {
    match kind {
        SuggestionKind::Value => CompletionItemKind::ENUM_MEMBER,
        SuggestionKind::Expected => CompletionItemKind::KEYWORD,
        SuggestionKind::Join => CompletionItemKind::SNIPPET,
        SuggestionKind::Column => CompletionItemKind::FIELD,
        SuggestionKind::Alias => CompletionItemKind::VARIABLE,
        SuggestionKind::Table => CompletionItemKind::STRUCT,
        SuggestionKind::View => CompletionItemKind::INTERFACE,
        SuggestionKind::Schema => CompletionItemKind::MODULE,
        SuggestionKind::Function => CompletionItemKind::FUNCTION,
        SuggestionKind::Keyword => CompletionItemKind::KEYWORD,
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::CompletionItem;

    use super::{matched_ranges, space_opens_menu};

    #[test]
    // A list holding one range is exactly what's expected here.
    #[allow(clippy::single_range_in_vec_init)]
    fn the_menu_highlights_the_letters_that_matched() {
        let item = |label: &str| CompletionItem {
            label: label.into(),
            ..CompletionItem::default()
        };
        assert_eq!(matched_ranges("cus", &item("customers")), [0..3]);
        assert_eq!(matched_ranges("ord", &item("sales.orders")), [6..9]);
        assert_eq!(
            matched_ranges("ordln", &item("order_lines")),
            [0..3, 6..7, 8..9]
        );
        assert_eq!(matched_ranges("\"Us", &item("UserAccounts")), [0..2]);
        assert!(matched_ranges("zz", &item("customers")).is_empty());
    }

    #[test]
    fn a_space_opens_the_menu_only_after_certain_keywords() {
        assert!(space_opens_menu("SELECT * FROM ", 14));
        assert!(space_opens_menu("select * from a join ", 21));
        assert!(!space_opens_menu("SELECT a ", 9));
        assert!(
            !space_opens_menu("SELECT * FROM reform ", 21),
            "a word merely ending in 'from'"
        );
    }
}
