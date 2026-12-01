//! The foreign keys joins follow: those the schema declares, and those a
//! column's name makes plain where none is declared. Everything that reads
//! a relation's keys reads them here: joins, and the hints that rank a key
//! column (`UPDATE t SET |` puts keys last).
//!
//! Many databases, SQLite ones especially, declare no keys at all. There,
//! `customer_id`, `customerId` and `CustomerId` name the table `customer`
//! or `customers` and its key. A key is guessed only between two tables,
//! when exactly one table is named so and its primary key is one column, and
//! only for a column that has no key already: none declared, and for a view,
//! none its definition reads. A guess is worth less than a declared key, so
//! joins built on one rank behind all of those (`Reason::GuessedKey`).
//!
//! Two tables can also share a reference column that's neither one's own
//! key (`tenant_id`). That's no key, but it's a condition people write: it
//! ranks behind every key, and never makes a join clause on its own
//! (`Basis::SharedName`).

use std::borrow::Cow;

use super::Completer;
use super::preferences::Family;
use crate::schema::{ForeignKey, Relation, RelationKind};

/// What a join between two tables rests on, most trusted first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Basis {
    /// A foreign key the schema declares.
    DeclaredKey,
    /// A key guessed from a column named for a table.
    GuessedKey,
    /// A reference column both tables have: `a.tenant_id = b.tenant_id`.
    SharedName,
}

/// A foreign key joins can follow.
pub(super) struct Key<'k> {
    pub(super) foreign: Cow<'k, ForeignKey>,
    /// Declared, or guessed from a column's name.
    pub(super) basis: Basis,
}

impl<'k> Key<'k> {
    fn declared(foreign: &'k ForeignKey) -> Self {
        Key {
            foreign: Cow::Borrowed(foreign),
            basis: Basis::DeclaredKey,
        }
    }

    /// Its column, when it's made of one.
    pub(super) fn single_column(&self) -> Option<&str> {
        match self.foreign.columns.as_slice() {
            [column] => Some(column),
            _ => None,
        }
    }

    /// Whether it points at the same table as `other`.
    pub(super) fn shares_target(&self, other: &Key) -> bool {
        let (mine, theirs) = (&self.foreign, &other.foreign);
        mine.referenced_namespace
            .eq_ignore_ascii_case(&theirs.referenced_namespace)
            && mine
                .referenced_relation
                .eq_ignore_ascii_case(&theirs.referenced_relation)
    }
}

/// The keys `relation` declares. A CTE, subquery or view carries these on
/// from the tables it reads, renamed; guesses aren't carried, but made again
/// from its own columns' names.
pub(super) fn declared_keys(relation: &Relation) -> &[ForeignKey] {
    &relation.foreign_keys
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

    /// The key `owner`'s `column` names, when the column has no key already
    /// and exactly one other relation is named for it: a table with a
    /// one-column primary key.
    fn guessed_key(&self, owner: &Relation, column: &str) -> Option<Key<'static>> {
        let stem = key_stem(column)?;
        if self.has_a_key(owner, column) {
            return None;
        }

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
            basis: Basis::GuessedKey,
        })
    }

    /// Whether `owner`'s `column` has a key already: one `owner` declares,
    /// or for a view, one its definition reads (a table's primary key, or a
    /// column a declared key uses). So a view standing for a table is that
    /// table, and never guesses its way back to it.
    fn has_a_key(&self, owner: &Relation, column: &str) -> bool {
        if uses(&owner.foreign_keys, column) {
            return true;
        }
        self.view_relation(owner).is_some_and(|(_, read)| {
            let in_primary_key = read
                .primary_key
                .iter()
                .any(|key| key.eq_ignore_ascii_case(column));
            in_primary_key || uses(&read.foreign_keys, column)
        })
    }
}

/// Whether one of `keys` uses `column`.
fn uses(keys: &[ForeignKey], column: &str) -> bool {
    keys.iter()
        .flat_map(|key| &key.columns)
        .any(|keyed| keyed.eq_ignore_ascii_case(column))
}

/// The reference columns both `first` and `second` have, by name: named
/// for a table (`tenant_id`), of compatible types, and neither table's own
/// one-column primary key. Never `id` or `name`, which say nothing of a link.
pub(super) fn shared_references(first: &Relation, second: &Relation) -> Vec<String> {
    first
        .columns
        .iter()
        .filter(|column| key_stem(&column.name).is_some() && !is_own_key(first, &column.name))
        .filter(|column| {
            second.columns.iter().any(|other| {
                other.name.eq_ignore_ascii_case(&column.name)
                    && !is_own_key(second, &other.name)
                    && compatible(&column.type_name, &other.type_name)
            })
        })
        .map(|column| column.name.clone())
        .collect()
}

/// Whether `column` alone is `relation`'s primary key.
fn is_own_key(relation: &Relation, column: &str) -> bool {
    matches!(relation.primary_key.as_slice(), [key] if key.eq_ignore_ascii_case(column))
}

/// Whether values of the two types can be equal: the same type, or the same
/// family of them. A type that isn't known (a CTE's column) could be either.
fn compatible(first: &str, second: &str) -> bool {
    first.is_empty()
        || second.is_empty()
        || first.eq_ignore_ascii_case(second)
        || Family::of(first).is_some_and(|family| Family::of(second) == Some(family))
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
