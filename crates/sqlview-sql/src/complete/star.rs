//! Writing out what a select list's `*` stands for: right after `SELECT *`,
//! `SELECT o.*` or `RETURNING *`, the one suggestion is the columns it
//! selects, in its place. It never opens by itself: `*` isn't a character
//! that opens the menu, so it's there only when asked for.

use std::ops::Range;

use super::sources::innermost_group;
use super::{Completer, Names, Score, Suggestion, SuggestionKind};
use crate::TokenKind;
use crate::clause::Clause;
use crate::scope::Source;

/// A select list's `*` the cursor is right after.
pub(super) struct Star {
    /// The star with its qualifier, in bytes from the statement's start.
    pub(super) range: Range<usize>,
    /// `o` in `o.*`.
    pub(super) qualifier: Option<String>,
}

impl<'a> Completer<'a> {
    /// The select list's `*` the cursor is right after, when it stands for
    /// columns that can be written out. What's wanted and what's replaced
    /// both ask this: with nothing to write, the cursor is any other.
    pub(super) fn star_at_cursor(&self) -> Option<Star> {
        let star = self.star_before_cursor()?;
        let written = self.star_written(star.qualifier.as_deref());
        (!written.is_empty()).then_some(star)
    }

    /// The select list's `*` the cursor is right after, if it is: `SELECT *|`,
    /// `SELECT o.*|`, `RETURNING *|`; not the `*` of `a *|` or `count(*|`.
    fn star_before_cursor(&self) -> Option<Star> {
        let place = self.scope.place;
        let in_a_select_list = place.is(Clause::Select) || place.is(Clause::Returning);
        if !in_a_select_list || !self.scope.prefix.is_empty() {
            return None;
        }

        let tokens = self.tokens;
        let star = tokens.last_before(self.scope.prefix_start)?;
        let range = tokens.get(star)?.range.clone();
        let right_after = range.end == self.scope.prefix_start;
        let in_the_list_itself = tokens.depth(star) == tokens.depth(place.keyword()?);
        if tokens.text_of(star) != "*" || !right_after || !in_the_list_itself {
            return None;
        }

        let before = star.checked_sub(1)?;
        if tokens.kind(before) == Some(TokenKind::Dot) {
            let qualifier = before.checked_sub(1)?;
            return Some(Star {
                range: tokens.get(qualifier)?.range.start..range.end,
                qualifier: Some(tokens.name(qualifier)?),
            });
        }
        let starts_an_item = tokens.kind(before) == Some(TokenKind::Comma)
            || tokens.is_any(before, &["SELECT", "DISTINCT", "ALL", "RETURNING"]);
        starts_an_item.then_some(Star {
            range,
            qualifier: None,
        })
    }

    /// The columns `*` stands for, written out in its place, as one suggestion.
    pub(super) fn star_columns(&self, qualifier: Option<&str>) -> Vec<Suggestion> {
        let written = self.star_written(qualifier);
        if written.is_empty() {
            return Vec::new();
        }

        let list = written.join(", ");
        vec![Suggestion {
            label: list.clone(),
            insert: list,
            kind: SuggestionKind::Column,
            detail: format!("{} columns", written.len()),
            names: Names::Nothing,
            score: Score::default(),
        }]
    }

    /// The columns `*` stands for, as written: those of the source named
    /// `qualifier`, qualified; or else those of every table of the cursor's
    /// own query, qualified when there's more than one. Nothing when there's
    /// no table yet, or one has columns that can't be known.
    fn star_written(&self, qualifier: Option<&str>) -> Vec<String> {
        let sources = match qualifier {
            Some(qualifier) => self.sources_named(qualifier),
            None => self.own_sources(),
        };
        let qualified = qualifier.is_some() || sources.len() > 1;

        let mut written = Vec::new();
        for source in sources {
            let columns = self.columns_of(source);
            let reference = source.reference_name().filter(|_| qualified);
            if columns.is_empty() || (qualified && reference.is_none()) {
                return Vec::new();
            }
            for column in columns {
                let name = self.identifier(column.name);
                written.push(match reference {
                    Some(reference) => format!("{}.{name}", self.identifier(reference)),
                    None => name,
                });
            }
        }
        written
    }

    /// The tables of the cursor's own query, not of one around it.
    fn own_sources(&self) -> Vec<&'a Source> {
        let own_group = innermost_group(&self.scope.sources);
        self.scope
            .sources
            .iter()
            .filter(|source| Some(&source.group) == own_group.as_ref())
            .collect()
    }

    /// The source the query calls `qualifier`, if one has that name.
    fn sources_named(&self, qualifier: &str) -> Vec<&'a Source> {
        self.scope
            .sources
            .iter()
            .filter(|source| {
                source
                    .reference_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
            })
            .take(1)
            .collect()
    }
}
