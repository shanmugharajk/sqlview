//! Matching what's typed, and the final order of the menu.
//!
//! Every suggestion carries a [`Score`]: the [`Reason`]s it was tagged with
//! where it was gathered (a key's partner, a column already selected), and
//! for some, an order of their own, how often the name was used, or a number
//! of words. [`rank`] drops what doesn't match what's typed and sorts the
//! rest by one key, [`SortKey`], compared field by field:
//!
//! 1. how well it matches what's typed ([`match_quality`]);
//! 2. what the context prefers ([`Tier::Context`] reasons): a value of the
//!    expected type, an aggregate in `HAVING`;
//! 3. its kind ([`kind_order`]): an allowed value, then an expected keyword,
//!    a join, a column, …;
//! 4. the order its generator declares, where it has one: a linked table's
//!    place among the joins;
//! 5. what its generator knows of it ([`Tier::Fit`] reasons): already
//!    selected, a sort key, a key's sibling;
//! 6. how many of the statements the person ran used the name: evidence
//!    about names in general, so behind everything the position says;
//! 7. for a table being typed, fewer words (`issues` before `issue_events`);
//! 8. the order it was gathered in.
//!
//! So "why does A beat B" is answered by comparing their sort keys; the
//! probe prints them (`PROBE_WHY=1`, see `tests/corpus.rs`). The judgement
//! calls behind the reasons are in `docs/discussions/completion-rulings.md`.

use std::cmp::Reverse;
use std::fmt;

use super::{Suggestion, SuggestionKind};

/// Why a suggestion ranks where it does, beyond how well it matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reason {
    // What the context prefers: these outrank a suggestion's kind, and weigh the same.
    /// Of the type the value wants: a timestamp after `expires_at <`, `true`
    /// after `is_active =`, text inside `lower(`, `now()` for a timestamp.
    FitsType,
    /// An aggregate, in `HAVING`, which filters on them.
    Aggregate,
    /// `INTERVAL`, after `timestamp -` or `+`.
    Interval,
    /// A table having the most of the columns the query already names.
    HasWrittenColumns,
    /// A CTE defined right here, likelier than a table of a similar name.
    CteHere,

    // What the generator knows: these break ties among one kind, most telling first.
    /// Along a reference column two tables share (`tenant_id`), not a key:
    /// usually an extra filter, rarely the join, so behind every key.
    SharedName,
    /// Along a key guessed from a column's name: behind every declared key,
    /// since a confident wrong join costs more than a missing one.
    GuessedKey,
    /// A join to an alias the query uses but hasn't defined: you've said which table.
    AwaitedAlias,
    /// A join condition along the key the join's alias names (`assignee`, `inviter`).
    AliasNamesKey,
    /// A recursive CTE joining itself, inside its own body: the point of it.
    JoinsItself,
    /// Another key to a table one key already joins (`reporter_id` once
    /// `assignee_id` is used): likelier than the used one again.
    OtherKeyToSameTable,
    /// Along a key the query already uses, or to a CTE: less likely than a fresh join.
    SecondaryJoin,
    /// A select list's own name (`headcount`) as a query's first sort key.
    OutputName,
    /// `x.reporter_id = x.|`: another key of the row to the same table.
    SiblingKey,
    /// `x.reporter_id = x.|`: the column compared, never wanted against itself.
    ComparedItself,
    /// Already in this `GROUP BY`: not wanted twice.
    AlreadyGrouped,
    /// Selected, in `GROUP BY`: what it needs.
    SelectedForGrouping,
    /// Already selected, in a select list: rarely wanted twice.
    AlreadySelected,
    /// Already in this `ORDER BY`.
    AlreadySorted,
    /// A query's first sort key: an explicit sort key (`position`, `order_index`).
    SortKeyName,
    /// A query's first sort key: a timestamp, next likeliest.
    Timestamp,
    /// The primary key: what `REFERENCES t (` and `WHERE x.` usually want.
    PrimaryKey,
    /// `WHERE x.`: a column with allowed values (a status), often filtered on.
    HasAllowedValues,
    /// `coalesce(t.assignee_id, |`: another key to the same table, a usual fallback.
    FallbackKey,
    /// `x IN (SELECT |`: the inner key pointing back at the outer one.
    BackReference,
    /// Named like the column compared or assigned: `TrackId = NEW.|`.
    LikeNamed,
    /// `DO UPDATE SET |`: in the conflict key, which rarely changes.
    ConflictKey,
    /// `ON CONFLICT (|`, `DO UPDATE SET |`: one of the columns just inserted.
    Inserted,
    /// `INSERT INTO t (|`: a generated integer key, almost never written.
    GeneratedKey,
    /// `UPDATE t SET |`: a key, which rarely changes.
    KeyColumn,
    /// A table outside the search path, behind those of the same name on it.
    OffSearchPath,
}

/// Which part of the sort key a reason counts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tier {
    /// Ahead of the suggestion's kind.
    Context,
    /// Among suggestions of one kind.
    Fit,
}

impl Reason {
    /// The part of the sort key it counts in, how much it weighs there (a
    /// higher weight outranks all lower ones together), and whether it
    /// raises the suggestion or lowers it. Reasons sharing a weight never
    /// meet on one suggestion.
    const fn rule(self) -> (Tier, u32, bool) {
        use Reason::*;
        let (raises, lowers) = (true, false);
        match self {
            FitsType | Aggregate | Interval | HasWrittenColumns | CteHere => {
                (Tier::Context, 0, raises)
            }
            SharedName => (Tier::Fit, 24, lowers),
            GuessedKey => (Tier::Fit, 23, lowers),
            AwaitedAlias => (Tier::Fit, 22, raises),
            AliasNamesKey => (Tier::Fit, 21, raises),
            JoinsItself => (Tier::Fit, 20, raises),
            OtherKeyToSameTable => (Tier::Fit, 19, raises),
            SecondaryJoin => (Tier::Fit, 18, lowers),
            OutputName => (Tier::Fit, 17, raises),
            SiblingKey => (Tier::Fit, 16, raises),
            ComparedItself => (Tier::Fit, 15, lowers),
            AlreadyGrouped => (Tier::Fit, 14, lowers),
            SelectedForGrouping => (Tier::Fit, 13, raises),
            AlreadySelected => (Tier::Fit, 12, lowers),
            AlreadySorted => (Tier::Fit, 11, lowers),
            SortKeyName => (Tier::Fit, 10, raises),
            Timestamp => (Tier::Fit, 9, raises),
            PrimaryKey => (Tier::Fit, 8, raises),
            HasAllowedValues => (Tier::Fit, 7, raises),
            FallbackKey => (Tier::Fit, 6, raises),
            BackReference => (Tier::Fit, 5, raises),
            LikeNamed => (Tier::Fit, 4, raises),
            ConflictKey => (Tier::Fit, 3, lowers),
            Inserted => (Tier::Fit, 2, raises),
            GeneratedKey | KeyColumn => (Tier::Fit, 1, lowers),
            OffSearchPath => (Tier::Fit, 0, lowers),
        }
    }

    const ALL: [Reason; 31] = {
        use Reason::*;
        [
            FitsType,
            Aggregate,
            Interval,
            HasWrittenColumns,
            CteHere,
            SharedName,
            GuessedKey,
            AwaitedAlias,
            AliasNamesKey,
            JoinsItself,
            OtherKeyToSameTable,
            SecondaryJoin,
            OutputName,
            SiblingKey,
            ComparedItself,
            AlreadyGrouped,
            SelectedForGrouping,
            AlreadySelected,
            AlreadySorted,
            SortKeyName,
            Timestamp,
            PrimaryKey,
            HasAllowedValues,
            FallbackKey,
            BackReference,
            LikeNamed,
            ConflictKey,
            Inserted,
            GeneratedKey,
            KeyColumn,
            OffSearchPath,
        ]
    };
}

/// What ranks a suggestion beyond how well it matches, tagged where it's gathered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Score {
    /// One bit per [`Reason`] it has.
    reasons: u32,
    /// For a table while its name is typed: how many words the name has.
    words: u8,
    /// The order its generator declares, where gather order isn't it: a
    /// linked table's place among the joins. Lower first.
    order: u16,
    /// How many of the statements the person ran used its name. More first.
    used: u32,
    /// How well it matched what's typed, recorded by [`rank`] for the probe.
    matched: u8,
}

impl Score {
    pub(super) fn add(&mut self, reason: Reason) {
        self.reasons |= 1 << reason as u32;
    }

    fn has(&self, reason: Reason) -> bool {
        self.reasons & (1 << reason as u32) != 0
    }

    pub(super) fn set_words(&mut self, words: usize) {
        self.words = u8::try_from(words).unwrap_or(u8::MAX);
    }

    pub(super) fn set_order(&mut self, order: usize) {
        self.order = u16::try_from(order).unwrap_or(u16::MAX);
    }

    pub(super) fn set_used(&mut self, used: u32) {
        self.used = used;
    }

    fn reasons(&self) -> impl Iterator<Item = Reason> + '_ {
        Reason::ALL.into_iter().filter(|reason| self.has(*reason))
    }

    /// How much its reasons in `tier` weigh together: higher is better.
    fn weight(&self, tier: Tier) -> i64 {
        let (mut raised, mut lowered) = (0i64, 0i64);
        for (reason_tier, weight, raises) in self.reasons().map(Reason::rule) {
            if reason_tier == tier && raises {
                raised |= 1 << weight;
            } else if reason_tier == tier {
                lowered |= 1 << weight;
            }
        }
        raised - lowered
    }
}

/// The key a suggestion is sorted by, field by field: the module's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SortKey {
    quality: u8,
    context: Reverse<i64>,
    kind: u8,
    order: u16,
    fit: Reverse<i64>,
    used: Reverse<u32>,
    words: u8,
}

impl SortKey {
    fn of(suggestion: &Suggestion) -> SortKey {
        let score = &suggestion.score;
        SortKey {
            quality: score.matched,
            context: Reverse(score.weight(Tier::Context)),
            kind: kind_order(suggestion.kind),
            order: score.order,
            fit: Reverse(score.weight(Tier::Fit)),
            used: Reverse(score.used),
            words: score.words,
        }
    }
}

/// Among equally preferred suggestions, which kind leads: an allowed value
/// (only those can go there), a keyword the grammar expects, a join from a
/// key, then names, functions and other keywords.
pub(super) fn kind_order(kind: SuggestionKind) -> u8 {
    match kind {
        SuggestionKind::Value => 0,
        SuggestionKind::Expected => 1,
        SuggestionKind::Join => 2,
        SuggestionKind::Column => 3,
        SuggestionKind::Alias => 4,
        SuggestionKind::Table => 5,
        SuggestionKind::View => 6,
        SuggestionKind::Schema => 7,
        SuggestionKind::Function => 8,
        SuggestionKind::Keyword => 9,
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// A suggestion's sort key in words, for the probe: `match 1 · Column ·
/// AlreadySelected · used 12`.
pub(super) fn explain(suggestion: &Suggestion) -> String {
    let score = &suggestion.score;
    let mut parts = vec![format!("match {}", score.matched)];
    let named = |tier: Tier| {
        score
            .reasons()
            .filter(move |reason| reason.rule().0 == tier)
            .map(|reason| reason.to_string())
    };
    parts.extend(named(Tier::Context));
    parts.push(format!("{:?}", suggestion.kind));
    if score.order > 0 {
        parts.push(format!("order {}", score.order));
    }
    parts.extend(named(Tier::Fit));
    if score.used > 0 {
        parts.push(format!("used {}", score.used));
    }
    if score.words > 0 {
        parts.push(format!("{} words", score.words));
    }
    parts.join(" · ")
}

/// Orders suggestions best first by their [`SortKey`], dropping those that
/// don't match what's typed. Ties keep the order they were gathered in.
///
/// A suggestion matches when what's typed is a prefix of it (best), a prefix
/// of one of its words, its initials (`pm` → `project_members`), its letters
/// in order (`ordln` → `order_lines`), or it with one slip of the fingers
/// (`emploeyes` → `employees`). Quotes don't count.
pub(super) fn rank(suggestions: &mut Vec<Suggestion>, typed: &str) {
    let mut keyed: Vec<(SortKey, Suggestion)> = suggestions
        .drain(..)
        .filter_map(|suggestion| {
            let mut suggestion = suggestion;
            suggestion.score.matched = match_quality(&suggestion, typed)?;
            Some((SortKey::of(&suggestion), suggestion))
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.dedup_by(|(_, a), (_, b)| a.insert == b.insert);
    suggestions.extend(keyed.into_iter().map(|(_, suggestion)| suggestion));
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
