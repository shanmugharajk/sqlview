//! Which names a person uses, learned from the statements they run.
//!
//! Completion ranks a familiar name ahead of an unfamiliar one when nothing
//! about the cursor's position tells them apart.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hasher};

use crate::Dialect;
use crate::tokens::TokenList;

/// How many of the statements run used each name. Empty until taught.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    /// By each name's [`key`].
    counts: HashMap<u64, u32>,
}

impl Usage {
    /// Learns from one statement that ran: each distinct name it holds counts
    /// once, in any case, quoted or not. Keywords aren't names.
    pub fn learn(&mut self, sql: &str, dialect: Dialect) {
        let list = TokenList::new(sql, dialect);
        let tokens = list.all();

        let mut seen = HashSet::new();
        for index in 0..tokens.len() {
            let is_keyword = tokens
                .word(index)
                .is_some_and(|word| crate::is_keyword(word, dialect));
            let Some(name) = tokens.name(index).filter(|_| !is_keyword) else {
                continue;
            };
            let name = key(&name);
            if seen.insert(name) {
                *self.counts.entry(name).or_default() += 1;
            }
        }
    }

    /// How many statements used `name`, in any case.
    pub fn of(&self, name: &str) -> u32 {
        self.counts.get(&key(name)).copied().unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

/// A name's key, the same whatever its case. A hash, so looking up a name
/// on a keystroke never allocates a lowercase copy of it.
fn key(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        hasher.write_u32(u32::from(c));
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_name_once_per_statement_in_any_case() {
        let mut usage = Usage::default();
        usage.learn(
            "SELECT o.status FROM orders o WHERE o.status = 'paid'",
            Dialect::Postgres,
        );
        usage.learn(r#"SELECT "Status" FROM Orders"#, Dialect::Postgres);

        assert_eq!(usage.of("status"), 2);
        assert_eq!(usage.of("ORDERS"), 2);
        assert_eq!(usage.of("o"), 1);
    }

    #[test]
    fn keywords_and_values_are_not_names() {
        let mut usage = Usage::default();
        usage.learn("SELECT 'customers' FROM orders", Dialect::Postgres);

        assert_eq!(usage.of("select"), 0);
        assert_eq!(usage.of("customers"), 0);
        assert!(!usage.is_empty());
    }
}
