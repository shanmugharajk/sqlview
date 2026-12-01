//! The foreign keys joins follow: those the schema declares, and those a
//! column's name makes plain where none is declared.
//!
//! Many databases, SQLite ones especially, declare no keys at all. There,
//! `customer_id`, `customerId` and `CustomerId` name the table `customer`
//! or `customers` and its key. A key is guessed only between two tables,
//! when exactly one table is named so and its primary key is one column, and
//! only for a column no declared key uses. A view joins through the tables
//! its definition reads instead. A guess is worth less than a declared key,
//! so joins built on one rank behind all of those (`Reason::GuessedKey`).

use std::borrow::Cow;

use super::Completer;
use crate::schema::{ForeignKey, Relation, RelationKind};

/// A foreign key joins can follow.
pub(super) struct Key<'k> {
    pub(super) foreign: Cow<'k, ForeignKey>,
    /// Guessed from a column's name, not declared.
    pub(super) guessed: bool,
}

impl<'k> Key<'k> {
    fn declared(foreign: &'k ForeignKey) -> Self {
        Key {
            foreign: Cow::Borrowed(foreign),
            guessed: false,
        }
    }
}

impl Completer<'_> {
    /// Every key of `owner`: those it declares, then those its columns' names give.
    pub(super) fn keys_of<'r>(&self, owner: &'r Relation) -> Vec<Key<'r>> {
        let declared = owner.foreign_keys.iter().map(Key::declared);
        let guessed = owner
            .columns
            .iter()
            .filter_map(|column| self.guessed_key(owner, &column.name));
        declared.chain(guessed).collect()
    }

    /// The keys of `owner` that point at `target`, in `namespace`.
    pub(super) fn keys_to<'r>(
        &self,
        owner: &'r Relation,
        namespace: &str,
        target: &Relation,
    ) -> Vec<Key<'r>> {
        let declared = owner
            .foreign_keys
            .iter()
            .filter(|key| points_at(key, namespace, target))
            .map(Key::declared);
        // Only a column named for the target can point at it; that's quick to
        // check, so it's checked before looking through the schema.
        let guessed = owner
            .columns
            .iter()
            .filter(|column| key_stem(&column.name).is_some_and(|stem| names(stem, &target.name)))
            .filter_map(|column| self.guessed_key(owner, &column.name))
            .filter(|key| points_at(&key.foreign, namespace, target));
        declared.chain(guessed).collect()
    }

    /// The key the table `owner`'s `column` names, when no declared key uses
    /// the column and exactly one other relation is named for it: a table
    /// with a one-column primary key.
    fn guessed_key(&self, owner: &Relation, column: &str) -> Option<Key<'static>> {
        let declared = owner
            .foreign_keys
            .iter()
            .flat_map(|key| &key.columns)
            .any(|declared| declared.eq_ignore_ascii_case(column));
        if declared || owner.kind != RelationKind::Table {
            return None;
        }

        let stem = key_stem(column)?;
        let mut named = self.schema.relations().filter(|(_, candidate)| {
            names(stem, &candidate.name) && !candidate.name.eq_ignore_ascii_case(&owner.name)
        });
        let (namespace, target) = named.next()?;
        if named.next().is_some() {
            return None;
        }
        let [primary_key] = target.primary_key.as_slice() else {
            return None;
        };
        if target.kind != RelationKind::Table {
            return None;
        }

        Some(Key {
            foreign: Cow::Owned(ForeignKey {
                columns: vec![column.to_string()],
                referenced_namespace: namespace.to_string(),
                referenced_relation: target.name.clone(),
                referenced_columns: vec![primary_key.clone()],
            }),
            guessed: true,
        })
    }
}

/// Whether foreign `key` points at `relation` in `namespace`.
fn points_at(key: &ForeignKey, namespace: &str, relation: &Relation) -> bool {
    key.referenced_namespace.eq_ignore_ascii_case(namespace)
        && key.referenced_relation.eq_ignore_ascii_case(&relation.name)
}

/// The table a key column's name points at: `customer_id`, `customerId`,
/// `CustomerID` → `customer`. `None` for a name that isn't one, like `paid`.
fn key_stem(column: &str) -> Option<&str> {
    let split = column.len().checked_sub(2)?;
    let (stem, suffix) = column.split_at_checked(split)?;
    let after_separator = stem
        .strip_suffix('_')
        .filter(|_| suffix.eq_ignore_ascii_case("id"));
    let after_lowercase = (matches!(suffix, "Id" | "ID")
        && stem.ends_with(|c: char| c.is_lowercase() || c.is_ascii_digit()))
    .then_some(stem);
    after_separator
        .or(after_lowercase)
        .filter(|stem| !stem.is_empty())
}

/// Whether `table` is named for `stem`, singular or plural, in any case and
/// with or without underscores: `customer` → `customers`, `order_line` →
/// `OrderLines`, `category` → `categories`.
fn names(stem: &str, table: &str) -> bool {
    let as_named = after_words(table, stem).is_some_and(|ending| {
        ["", "s", "es"]
            .iter()
            .any(|plural| ending.eq_ignore_ascii_case(plural))
    });
    let y_made_ies = stem
        .strip_suffix(['y', 'Y'])
        .and_then(|base| after_words(table, base))
        .is_some_and(|ending| ending.eq_ignore_ascii_case("ies"));
    as_named || y_made_ies
}

/// What's left of `name` after the words of `start`, read in any case and
/// with or without underscores: `Order_Lines` after `orderline` → `s`.
/// Checked a letter at a time, so a keystroke doesn't allocate for it.
fn after_words<'n>(name: &'n str, start: &str) -> Option<&'n str> {
    let mut rest = name;
    for wanted in start.chars().filter(|c| *c != '_') {
        rest = rest.trim_start_matches('_');
        let next = rest.chars().next()?;
        if !next.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
        rest = &rest[next.len_utf8()..];
    }
    Some(rest.trim_start_matches('_'))
}

#[cfg(test)]
mod tests {
    use super::{key_stem, names};

    #[test]
    fn a_key_column_names_its_table() {
        assert_eq!(key_stem("customer_id"), Some("customer"));
        assert_eq!(key_stem("customerId"), Some("customer"));
        assert_eq!(key_stem("CustomerId"), Some("Customer"));
        assert_eq!(key_stem("CustomerID"), Some("Customer"));
        assert_eq!(key_stem("ORDER_ID"), Some("ORDER"));
        assert_eq!(key_stem("id"), None);
        assert_eq!(key_stem("_id"), None);
        assert_eq!(key_stem("paid"), None);
        assert_eq!(key_stem("void"), None);
    }

    #[test]
    fn a_table_is_named_for_a_stem_singular_or_plural() {
        assert!(names("customer", "customers"));
        assert!(names("Customer", "Customer"));
        assert!(names("order_line", "OrderLines"));
        assert!(names("category", "categories"));
        assert!(names("box", "boxes"));
        assert!(!names("customer", "customer_notes"));
        assert!(!names("order", "orders_archive"));
    }
}
