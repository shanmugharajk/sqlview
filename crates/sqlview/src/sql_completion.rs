//! Feeds sqlview's completion engine into the editor's completion menu.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::base::input::{CompletionProvider, Rope, RopeExt};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, TextEdit,
};
use sqlview_sql::Dialect;
use sqlview_sql::complete::{SuggestionKind, complete};
use sqlview_sql::schema::Schema;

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
    dialect: Dialect,
    schema: RefCell<Arc<Schema>>,
}

impl SqlCompletionProvider {
    pub fn new(dialect: Dialect) -> Rc<Self> {
        Rc::new(Self {
            dialect,
            schema: RefCell::new(Arc::default()),
        })
    }

    /// Suggestions use this schema from now on.
    pub fn set_schema(&self, schema: Arc<Schema>) {
        *self.schema.borrow_mut() = schema;
    }
}

/// Whether typing a space at `offset` should open the menu: only right after
/// a keyword that a table or condition follows. A space anywhere else would
/// pop the menu up mid-sentence.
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
        let text_string = text.to_string();
        let typed_a_space = trigger.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER
            && text_string[..offset.min(text_string.len())].ends_with(char::is_whitespace);
        let schema = self.schema.borrow().clone();
        let completions = complete(&text_string, offset, &schema, self.dialect);
        // A menu open after a space takes Enter, so a space opens it only
        // where the next word is all but certain: after the words above, or
        // where the best suggestion is a column's allowed value or a key's
        // partner (`status = |`, `t.assignee_id = |`).
        let sure_of_the_next_word = completions
            .suggestions
            .first()
            .is_some_and(|best| matches!(best.kind, SuggestionKind::Value | SuggestionKind::Join));
        if typed_a_space && !space_opens_menu(&text_string, offset) && !sure_of_the_next_word {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        // The menu highlights as many leading characters as the filter text is long.
        let typed = text_string
            .get(completions.replace.clone())
            .unwrap_or_default()
            .to_string();
        let start = text.offset_to_position(completions.replace.start);
        let end = text.offset_to_position(completions.replace.end);
        let items = completions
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
            .collect();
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
    use super::space_opens_menu;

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
