//! Ordering suggestions best first.

use super::Suggestion;

/// Orders suggestions best first, dropping those that don't match what's typed.
///
/// A suggestion matches when what's typed is a prefix of it (best), a prefix
/// of one of its words, its initials (`pm` → `project_members`), its letters
/// in order (`ordln` → `order_lines`), or it with one slip of the fingers
/// (`emploeyes` → `employees`). Quotes don't count.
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
    let typed = typed.to_lowercase().replace('"', "");
    if typed.is_empty() {
        return Some(0);
    }
    // A qualified column matches on its column part too: `sta` finds `o.status`.
    let label = suggestion.label.to_lowercase().replace('"', "");
    let candidates = [label.as_str(), label.rsplit('.').next().unwrap_or_default()];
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
            } else if typed.chars().count() >= 3 && is_subsequence(&typed, candidate) {
                // Letters in order, like `ordln` for `order_lines`. Too loose for one
                // or two letters. Better when they hit the starts of its words.
                if hits_word_starts(&typed, first_word) {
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
