//! Matching what's typed, and the final order of the menu.
//!
//! Why one suggestion comes before another is decided in three layers, each
//! only breaking the ties the one before it leaves:
//!
//! 1. **How well it matches what's typed** ([`rank`], here): a prefix beats
//!    a word's prefix, which beats initials, then letters in order, then a
//!    typo. Suggestions that don't match at all are dropped.
//! 2. **What the context prefers** ([`super::preferences`]): among equal
//!    matches, a value of the expected type, aggregates in `HAVING`, and so on;
//!    then the kind of suggestion, and for tables the shorter name ([`rank`]).
//! 3. **The order each generator made them in**: the sort here is stable, so
//!    when matching and preferences tie, the generator's own order stands.
//!    Generators put what fits the clause first: the column being compared
//!    with (`compared_column_first` in `columns.rs`), the selected columns
//!    in `GROUP BY` (`order_for_clause`), a table's columns in their
//!    declared order, the join to the awaited alias first (`joins.rs`).
//!    A generator that reorders in several passes (the `*_first` and
//!    `order_*` functions) sorts stably each time, so its last pass decides
//!    and the earlier ones only break that pass's ties.
//!
//! The judgement calls behind these orders, and why each was made, are in
//! `docs/discussions/completion-rulings.md`.

use super::{Suggestion, SuggestionKind};

/// Orders suggestions best first, dropping those that don't match what's typed.
///
/// A suggestion matches when what's typed is a prefix of it (best), a prefix
/// of one of its words, its initials (`pm` → `project_members`), its letters
/// in order (`ordln` → `order_lines`), or it with one slip of the fingers
/// (`emploeyes` → `employees`). Quotes don't count.
/// Among equal matches, what the context `prefers` comes first, then the kind
/// that fits better, then, for tables, the shorter name (`iss` → `issues`
/// before `issue_events`); otherwise the natural order stays: a table's
/// columns in the table's order.
pub(super) fn rank(
    suggestions: &mut Vec<Suggestion>,
    typed: &str,
    prefers: impl Fn(&Suggestion) -> bool,
) {
    let mut scored: Vec<(u8, Suggestion)> = suggestions
        .drain(..)
        .filter_map(|suggestion| Some((match_quality(&suggestion, typed)?, suggestion)))
        .collect();
    let is_table = |suggestion: &Suggestion| {
        matches!(
            suggestion.kind,
            SuggestionKind::Table | SuggestionKind::View
        )
    };
    scored.sort_by_key(|(score, suggestion)| {
        // `issues` before `issue_events`: fewer words is the likelier table.
        let shortness = if is_table(suggestion) && !typed.is_empty() {
            suggestion.label.split('_').count()
        } else {
            0
        };
        (*score, !prefers(suggestion), suggestion.kind, shortness)
    });
    scored.dedup_by(|(_, a), (_, b)| a.insert == b.insert);
    suggestions.extend(scored.into_iter().map(|(_, suggestion)| suggestion));
}

/// Lower is better; `None` means no match.
pub(super) fn match_quality(suggestion: &Suggestion, typed: &str) -> Option<u8> {
    let typed = typed.to_lowercase().replace('"', "");
    if typed.is_empty() {
        return Some(0);
    }
    // A qualified column matches on its column part too: `sta` finds
    // `o.status`; and a join clause on its table, whatever its schema: `ref`
    // finds `sales.refunds r ON …`.
    let label = suggestion.label.to_lowercase().replace('"', "");
    let candidates = [
        label.as_str(),
        label.rsplit('.').next().unwrap_or_default(),
        after_first_qualifier(&label),
    ];
    let first_word = suggestion.label.split(' ').next().unwrap_or_default();
    if typed.len() >= 2 && initials(first_word) == typed {
        return Some(2);
    }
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
            } else if typed.chars().count() >= 5
                && candidate.chars().count().abs_diff(typed.chars().count()) <= 1
                && one_slip_from(&typed, candidate)
            {
                // The whole name with one slip: `isues` → `issues`.
                Some(3)
            } else if typed.chars().count() >= 3 && is_subsequence(&typed, candidate) {
                // Letters in order, like `ordln` for `order_lines`. Too loose for one
                // or two letters. Better when they hit the starts of its words, or
                // sit close together (`usr` → `users`, not `usage_records`).
                if hits_word_starts(&typed, first_word) || is_tight(&typed, candidate) {
                    Some(3)
                } else {
                    Some(4)
                }
            } else if typed.chars().count() >= 5 && one_slip_from(&typed, candidate) {
                Some(5)
            } else {
                None
            }
        })
        .min()
}

/// `label` from the name its first word qualifies: `sales.refunds r ON …` →
/// `refunds r ON …`. All of it when the first word has no qualifier.
fn after_first_qualifier(label: &str) -> &str {
    let first_word = label.split(' ').next().unwrap_or_default();
    match first_word.rfind('.') {
        Some(dot) => &label[dot + 1..],
        None => label,
    }
}

/// Whether the typed letters, found in order from the start of `candidate`,
/// span little more than they number.
fn is_tight(typed: &str, candidate: &str) -> bool {
    let mut position = 0;
    let mut chars = candidate.char_indices();
    for wanted in typed.chars() {
        match chars.find(|(_, found)| *found == wanted) {
            Some((at, _)) => position = at,
            None => return false,
        }
    }
    candidate.starts_with(typed.chars().next().unwrap_or_default()) && position < typed.len() + 2
}

/// Whether the letters typed, in order, take in the first letter of each of
/// the name's words but the first: `plt` → `PlaylistTrack` (`T`), not `Playlist`.
fn hits_word_starts(typed: &str, name: &str) -> bool {
    let starts = initials(name);
    starts.len() > 1 && is_subsequence(&starts[1..], typed)
}

pub(super) fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut haystack = haystack.chars();
    needle
        .chars()
        .all(|wanted| haystack.any(|found| found == wanted))
}

/// The first letter of each word of a name, in lowercase: `order_lines` → `ol`,
/// `UserAccounts` → `ua`. A word starts the name, follows a separator, or is
/// a capital after a small letter.
pub(super) fn initials(name: &str) -> String {
    let mut initials = String::new();
    let mut previous: Option<char> = None;
    for c in name.chars() {
        let starts_word = match previous {
            None => true,
            Some(before) => {
                !before.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase())
            }
        };
        if starts_word && c.is_ascii_alphanumeric() {
            initials.push(c.to_ascii_lowercase());
        }
        previous = Some(c);
    }
    initials
}

/// Whether `typed` is the start of `candidate` but for one slip: a letter
/// swapped with its neighbour, missing, extra, or wrong.
fn one_slip_from(typed: &str, candidate: &str) -> bool {
    let typed: Vec<char> = typed.chars().collect();
    let candidate: Vec<char> = candidate.chars().collect();
    // Compare against the candidate's start, allowing for one letter more or less.
    [typed.len() - 1, typed.len(), typed.len() + 1]
        .into_iter()
        .filter(|&length| length <= candidate.len())
        .any(|length| edit_distance_at_most_one(&typed, &candidate[..length]))
}

/// Damerau–Levenshtein distance ≤ 1, without building the whole table.
fn edit_distance_at_most_one(a: &[char], b: &[char]) -> bool {
    let first_difference = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[first_difference..], &b[first_difference..]);
    match (a.len(), b.len()) {
        (0, 0) => true,
        (x, y) if x == y => {
            a[1..] == b[1..] || (x >= 2 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..])
        }
        (x, y) if x == y + 1 => a[1..] == *b,
        (x, y) if y == x + 1 => *a == b[1..],
        _ => false,
    }
}
