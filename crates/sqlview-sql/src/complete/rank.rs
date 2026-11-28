//! Ordering suggestions best first.

use super::Suggestion;

/// Orders suggestions best first, dropping those that don't match what's typed.
///
/// A suggestion matches when what's typed is a prefix of it (best), a prefix
/// of one of its words, or appears in it in order (`ordln` → `order_lines`).
/// Ties go to the kind that fits the context better, and otherwise keep their
/// natural order: a table's columns stay in the table's order.
pub(super) fn rank(suggestions: &mut Vec<Suggestion>, typed: &str) {
    let mut scored: Vec<(u8, Suggestion)> = suggestions
        .drain(..)
        .filter_map(|suggestion| Some((match_quality(&suggestion, typed)?, suggestion)))
        .collect();
    scored.sort_by_key(|(score, suggestion)| (*score, suggestion.kind));
    scored.dedup_by(|(_, a), (_, b)| a.insert == b.insert);
    suggestions.extend(scored.into_iter().map(|(_, suggestion)| suggestion));
}

/// Lower is better; `None` means no match.
pub(super) fn match_quality(suggestion: &Suggestion, typed: &str) -> Option<u8> {
    if typed.is_empty() {
        return Some(0);
    }
    let typed = typed.to_lowercase();
    // A qualified column matches on its column part too: `sta` finds `o.status`.
    let label = suggestion.label.to_lowercase();
    let candidates = [label.as_str(), label.rsplit('.').next().unwrap_or_default()];
    candidates
        .iter()
        .filter_map(|candidate| {
            if *candidate == typed {
                Some(0)
            } else if candidate.starts_with(&typed) {
                Some(1)
            } else if candidate
                .split(['_', '.', ' '])
                .any(|word| word.starts_with(&typed))
            {
                Some(2)
            } else if typed.chars().count() >= 3 && is_subsequence(&typed, candidate) {
                // Letters in order, like `ordln` for `order_lines`. Too loose for one or two letters.
                Some(3)
            } else {
                None
            }
        })
        .min()
}

pub(super) fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut haystack = haystack.chars();
    needle
        .chars()
        .all(|wanted| haystack.any(|found| found == wanted))
}
