//! Joins from foreign keys: whole `JOIN` clauses, `ON` conditions and `USING` lists.
//! The keys are declared, or guessed from column names (`keys.rs`).

use super::keys::{Basis, Key, shared_references};
use super::sources::innermost_group;
use super::{Completer, Names, Reason, Score, Suggestion, SuggestionKind};
use crate::schema::{ForeignKey, Relation};
use crate::scope::{Scope, Source};
use crate::{Dialect, TokenKind, is_keyword};

impl<'a> Completer<'a> {
    /// After `JOIN`: `table alias ON alias.x = other.y` for every table with a
    /// foreign key to or from a table already in the query.
    ///
    /// They're gathered in the order people join in: from the table joined
    /// last back to the first; for each, the tables its own keys point at
    /// (in the order they're declared), then the tables pointing at it. A
    /// join that's already written isn't offered again; one along a key the
    /// query already uses is tagged `SecondaryJoin`, one to an alias the
    /// query awaits `AwaitedAlias`.
    pub(super) fn join_clauses(&self) -> Vec<Suggestion> {
        let joined = self.joined_sources();
        let aliases = Aliases {
            taken: joined
                .iter()
                .filter_map(|source| source.reference_name().map(str::to_lowercase))
                .collect(),
            awaited: self.awaited_aliases(),
        };
        let mut clauses = Vec::new();
        for source in joined.iter().rev() {
            let Some(table) = self.joined_table(source) else {
                continue;
            };
            self.cte_join_clauses(&table, &aliases, &mut clauses);
            self.table_join_clauses(&table, &aliases, &joined, &mut clauses);
        }
        clauses
    }

    /// A source as a table to join to: its name in the query and its relation.
    fn joined_table<'s>(&'s self, source: &'s Source) -> Option<JoinedTable<'s>> {
        let (namespace, relation) = self.joinable_table(source)?;
        Some(JoinedTable {
            reference: source.reference_name()?,
            namespace,
            relation,
        })
    }

    /// The clauses joining a visible CTE to `table`: CTEs join like the
    /// tables they stand for. Inside a recursive CTE's own body, joining to
    /// itself is the point: those lead.
    fn cte_join_clauses(
        &self,
        table: &JoinedTable,
        aliases: &Aliases,
        clauses: &mut Vec<Suggestion>,
    ) {
        for cte in self.visible_ctes() {
            let (cte_namespace, cte_relation) = self.cte_relation(cte);
            let inside_it = cte.body.start <= self.scope.prefix_start
                && self.scope.prefix_start <= cte.body.end;
            let links = self.links_between(
                table.namespace,
                table.relation,
                &cte_namespace,
                &cte_relation,
            );
            for link in links
                .into_iter()
                .filter(Link::makes_a_clause)
                .map(Link::reversed)
            {
                let written = self.identifier(&cte.name);
                let mut clause = self.join_clause(&written, &cte.name, &link, table, aliases);
                if inside_it && self.scope.recursive {
                    clause.tag(Reason::JoinsItself);
                } else {
                    clause.tag(Reason::SecondaryJoin);
                }
                clauses.push(clause);
            }
        }
    }

    /// The clauses joining a schema table to `table`, but for those already
    /// written between the query's `joined` tables.
    fn table_join_clauses(
        &self,
        table: &JoinedTable,
        aliases: &Aliases,
        joined: &[&Source],
        clauses: &mut Vec<Suggestion>,
    ) {
        for (candidate_namespace, candidate, link) in
            self.links_from(table.namespace, table.relation)
        {
            let already_joined = joined.iter().any(|other| {
                self.joins_along(other, (candidate_namespace, candidate), &link, table)
            });
            if already_joined {
                continue;
            }
            let written = self.table_name(candidate_namespace, &candidate.name);
            let mut clause = self.join_clause(&written, &candidate.name, &link, table, aliases);
            if self.mentions_all(table.reference, link.second_columns()) {
                clause.tag(Reason::SecondaryJoin);
            }
            clauses.push(clause);
        }
    }

    /// Whether `other`, a table of the query, is `candidate` joined to
    /// `table` along `link` already: its condition is written.
    fn joins_along(
        &self,
        other: &Source,
        candidate: (&str, &Relation),
        link: &Link,
        table: &JoinedTable,
    ) -> bool {
        let (candidate_namespace, candidate) = candidate;
        let Some(other_name) = other.reference_name() else {
            return false;
        };
        let is_candidate = self
            .joinable_table(other)
            .is_some_and(|(namespace, relation)| {
                namespace == candidate_namespace && relation.name == candidate.name
            });
        if !is_candidate {
            return false;
        }

        link.pairs.iter().all(|(left, right)| {
            self.tokens
                .equates((other_name, left), (table.reference, right))
        })
    }

    /// `written alias ON alias.x = table.y`, with an alias made from `name`
    /// that none of the taken ones is. An alias the query already uses but
    /// hasn't defined says which table is coming: `SELECT c.body FROM issues
    /// i JOIN |` → `comments c`, tagged `AwaitedAlias`.
    fn join_clause(
        &self,
        written: &str,
        name: &str,
        link: &Link,
        table: &JoinedTable,
        aliases: &Aliases,
    ) -> Suggestion {
        let alias = unique_alias(name, &aliases.taken, self.dialect);
        let condition = link.condition(&alias, table.reference, |name| self.identifier(name));
        let clause = format!("{written} {alias} {} {condition}", self.keyword_case("ON"));
        let mut suggestion = join_suggestion(clause, link);
        let awaited = aliases
            .awaited
            .iter()
            .any(|awaited| awaited.eq_ignore_ascii_case(&alias));
        if awaited {
            suggestion.tag(Reason::AwaitedAlias);
        }
        suggestion
    }

    /// Qualifiers the statement uses (`c.body`) that no table in it defines.
    fn awaited_aliases(&self) -> Vec<String> {
        let defined: Vec<&str> = self
            .scope
            .all_sources
            .iter()
            .filter_map(|source| source.reference_name())
            .collect();
        let tokens = self.tokens;
        let mut awaited: Vec<String> = Vec::new();
        let qualifiers = (1..tokens.len())
            .filter(|&dot| tokens.kind(dot) == Some(TokenKind::Dot))
            .filter_map(|dot| tokens.word(dot - 1));
        for qualifier in qualifiers {
            let is_schema = self
                .schema
                .namespaces
                .iter()
                .any(|namespace| namespace.name.eq_ignore_ascii_case(qualifier));
            if !is_schema
                && !defined
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(qualifier))
                && !awaited.iter().any(|seen| seen == qualifier)
            {
                awaited.push(qualifier.to_string());
            }
        }
        awaited
    }

    /// The tables `relation` joins to along a foreign key, as (namespace,
    /// table, link from that table to `relation`): first those its own keys
    /// point at, in declaration order, then those whose keys point at it.
    /// Links along declared keys come before guessed ones. Never a shared
    /// column: that makes a condition, not a join of its own.
    pub(super) fn links_from(
        &self,
        namespace: &str,
        relation: &'a Relation,
    ) -> Vec<(&'a str, &'a Relation, Link)> {
        let mut links = Vec::new();
        for key in self.keys_of(relation) {
            let foreign = &key.foreign;
            let Some((target_namespace, target)) =
                self.schema
                    .relations()
                    .find(|(candidate_namespace, candidate)| {
                        candidate_namespace.eq_ignore_ascii_case(&foreign.referenced_namespace)
                            && candidate
                                .name
                                .eq_ignore_ascii_case(&foreign.referenced_relation)
                    })
            else {
                continue;
            };
            let pairs = referenced_columns(foreign, target)
                .into_iter()
                .zip(foreign.columns.iter().cloned())
                .collect();
            links.push((target_namespace, target, Link::along(&key, pairs)));
        }
        for (candidate_namespace, candidate) in self.schema.relations() {
            for key in self.keys_to(candidate, namespace, relation) {
                let pairs = key
                    .foreign
                    .columns
                    .iter()
                    .cloned()
                    .zip(referenced_columns(&key.foreign, relation))
                    .collect();
                links.push((candidate_namespace, candidate, Link::along(&key, pairs)));
            }
        }
        links.sort_by_key(|(_, _, link)| link.basis);
        links
    }

    /// Every foreign key between `first` and `second`, in either direction,
    /// as column pairs (first's column, second's column), then the reference
    /// columns they share that no key pairs already.
    pub(super) fn links_between(
        &self,
        first_namespace: &str,
        first: &Relation,
        second_namespace: &str,
        second: &Relation,
    ) -> Vec<Link> {
        let mut links = Vec::new();
        // `first` references `second`.
        for key in self.keys_to(first, second_namespace, second) {
            let targets = referenced_columns(&key.foreign, second);
            let pairs = key.foreign.columns.iter().cloned().zip(targets).collect();
            links.push(Link::along(&key, pairs));
        }
        // `second` references `first`.
        for key in self.keys_to(second, first_namespace, first) {
            let targets = referenced_columns(&key.foreign, first);
            let pairs = targets
                .into_iter()
                .zip(key.foreign.columns.iter().cloned())
                .collect();
            links.push(Link::along(&key, pairs));
        }
        // A table shares every column with itself: its copies don't join on one.
        let same_table = first_namespace.eq_ignore_ascii_case(second_namespace)
            && first.name.eq_ignore_ascii_case(&second.name);
        if same_table {
            return links;
        }
        for column in shared_references(first, second) {
            let keyed = links.iter().any(|link| link.pairs_alike(&column));
            if !keyed {
                links.push(Link {
                    pairs: vec![(column.clone(), column)],
                    basis: Basis::SharedName,
                });
            }
        }
        links
    }

    /// After `ON`: the foreign-key conditions between the table just joined
    /// and each table before it, nearest first. For a table joined to itself,
    /// the new copy is the one referenced (`m.id = e.manager_id`). Keys the
    /// query already uses are tagged `SecondaryJoin`.
    pub(super) fn join_conditions(&self) -> Vec<Suggestion> {
        let joined = self.joined_sources();
        let Some((newest, earlier)) = joined.split_last() else {
            return Vec::new();
        };
        let Some(newest) = self.joined_table(newest) else {
            return Vec::new();
        };
        let mut conditions = Vec::new();
        for source in earlier.iter().rev() {
            if let Some(other) = self.joined_table(source) {
                self.conditions_between(&newest, &other, &mut conditions);
            }
        }
        conditions
    }

    /// The conditions joining the `newest` table to an `other` one before it:
    /// the other's keys to it first, then its own keys to the other.
    ///
    /// A table with several keys to the newest one, one of them used already
    /// (`t.assignee_id`), most likely joins along another (`t.reporter_id`).
    /// A condition along the key the newest table's alias names leads.
    fn conditions_between(
        &self,
        newest: &JoinedTable,
        other: &JoinedTable,
        conditions: &mut Vec<Suggestion>,
    ) {
        let keys_to_newest = self.keys_to(other.relation, newest.namespace, newest.relation);
        let a_key_is_used = keys_to_newest.iter().any(|key| {
            self.mentions_all(
                other.reference,
                key.foreign.columns.iter().map(String::as_str),
            )
        });
        let links = self.links_between(
            other.namespace,
            other.relation,
            newest.namespace,
            newest.relation,
        );
        for link in links.into_iter().map(Link::reversed) {
            let Some(remaining) = self.unwritten_part(&link, newest.reference, other.reference)
            else {
                continue;
            };
            let other_side_used = self.mentions_all(other.reference, link.second_columns())
                || self.mentions_all(newest.reference, link.first_columns());
            let sibling_key = a_key_is_used
                && keys_to_newest.len() > 1
                && keys_to_newest.iter().any(|key| {
                    key.foreign
                        .columns
                        .iter()
                        .map(String::as_str)
                        .eq(link.second_columns())
                });
            let condition = remaining.condition(newest.reference, other.reference, |name| {
                self.identifier(name)
            });
            let mut suggestion = join_suggestion(condition, &link);
            if other_side_used {
                suggestion.tag(Reason::SecondaryJoin);
            } else if sibling_key {
                suggestion.tag(Reason::OtherKeyToSameTable);
            }
            if remaining.named_by(newest.reference, other.reference) {
                suggestion.tag(Reason::AliasNamesKey);
            }
            conditions.push(suggestion);
        }
    }

    /// `link` between `first` and `second`, but for the pairs of a
    /// composite key already written. `None` when all of them are.
    fn unwritten_part(&self, link: &Link, first: &str, second: &str) -> Option<Link> {
        let pairs: Vec<(String, String)> = link
            .pairs
            .iter()
            .filter(|(left, right)| !self.tokens.equates((first, left), (second, right)))
            .cloned()
            .collect();
        (!pairs.is_empty()).then_some(Link {
            pairs,
            basis: link.basis,
        })
    }

    /// Right after `t.fk_column =`: the column the key points at, in the
    /// tables of the query (`e.id`), or the columns pointing at it. Found from
    /// the key, whatever a declared one's column is called.
    pub(super) fn key_partners(&self) -> Vec<Suggestion> {
        let Some(compared) = &self.compared else {
            return Vec::new();
        };
        let owner = self
            .scope
            .sources
            .iter()
            .find(|source| match &compared.qualifier {
                Some(qualifier) => source
                    .reference_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(qualifier)),
                None => self
                    .columns_of(source)
                    .iter()
                    .any(|column| column.name.eq_ignore_ascii_case(&compared.name)),
            });
        let Some((owner_namespace, owner_relation)) =
            owner.and_then(|owner| self.joinable_table(owner))
        else {
            return Vec::new();
        };
        let mut partners = Vec::new();
        for source in &self.scope.sources {
            if owner.is_some_and(|owner| std::ptr::eq(owner, source)) {
                continue;
            }
            let (Some(reference), Some((namespace, relation))) =
                (source.reference_name(), self.joinable_table(source))
            else {
                continue;
            };
            for link in self.links_between(owner_namespace, owner_relation, namespace, relation) {
                for (mine, theirs) in &link.pairs {
                    if mine.eq_ignore_ascii_case(&compared.name) {
                        let label = format!("{reference}.{theirs}");
                        let insert =
                            format!("{}.{}", self.identifier(reference), self.identifier(theirs));
                        partners.push(link_suggestion(label, insert, &link));
                    }
                }
            }
        }
        partners
    }

    /// The columns of `member` a foreign key links to the rest of a join
    /// condition: after `ON d.id = e.|`, `department_id`; after `ON pay.|`,
    /// the keys between `pay` and the other tables. Empty outside a condition.
    pub(super) fn linking_columns(&self, member: &Source) -> Vec<String> {
        let Some((member_namespace, member_relation)) = self.joinable_table(member) else {
            return Vec::new();
        };
        let others: Vec<&Source> = self
            .scope
            .sources
            .iter()
            .filter(|source| !std::ptr::eq(*source, member))
            .collect();
        let mut linking = Vec::new();
        if let Some(compared) = self.compared_with_member() {
            for other in &others {
                let names_it = compared.qualifier.as_ref().is_none_or(|qualifier| {
                    other
                        .reference_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(qualifier))
                });
                let Some((namespace, relation)) = self.joinable_table(other).filter(|_| names_it)
                else {
                    continue;
                };
                for link in
                    self.links_between(member_namespace, member_relation, namespace, relation)
                {
                    for (mine, theirs) in link.pairs {
                        if theirs.eq_ignore_ascii_case(&compared.name) {
                            linking.push(mine);
                        }
                    }
                }
            }
            return linking;
        }
        if !self.word_before_qualifier_is(&["ON", "AND"]) {
            return linking;
        }
        for other in others {
            if let Some((namespace, relation)) = self.joinable_table(other) {
                for link in
                    self.links_between(member_namespace, member_relation, namespace, relation)
                {
                    linking.extend(link.pairs.into_iter().map(|(mine, _)| mine));
                }
            }
        }
        linking
    }

    /// Whether the cursor is typing the table of a join: `JOIN billing.|`.
    pub(super) fn typing_after_join(&self) -> bool {
        self.word_before_qualifier_is(&["JOIN"])
    }

    /// Join clauses for the tables of `namespace`, written without it, for
    /// after `JOIN namespace.`.
    pub(super) fn join_clauses_in(&self, namespace: &str) -> Vec<Suggestion> {
        // Tables in the default namespace are written bare already.
        if namespace.eq_ignore_ascii_case(self.dialect.default_namespace()) {
            return self
                .join_clauses()
                .into_iter()
                .filter(|suggestion| {
                    let table = suggestion.label.split(' ').next().unwrap_or_default();
                    !table.contains('.')
                })
                .collect();
        }
        let prefix = format!("{}.", self.identifier(namespace));
        self.join_clauses()
            .into_iter()
            .filter_map(|suggestion| {
                let label = suggestion.label.strip_prefix(&prefix)?.to_string();
                Some(Suggestion {
                    insert: label.clone(),
                    label,
                    ..suggestion
                })
            })
            .collect()
    }

    /// The tables of the query the cursor is in (not of an enclosing one),
    /// before the cursor, in the order they're named.
    pub(super) fn joined_sources(&self) -> Vec<&'a Source> {
        let settled: Vec<&'a Source> = self.settled_sources().collect();
        let Some(own_group) = innermost_group(settled.iter().copied()) else {
            return Vec::new();
        };
        settled
            .into_iter()
            .filter(|source| source.group == own_group)
            .collect()
    }

    /// Whether the statement already uses every `name.column` of `columns`.
    fn mentions_all<'c>(&self, name: &str, mut columns: impl Iterator<Item = &'c str>) -> bool {
        columns.all(|column| self.tokens.names_column(name, column))
    }

    /// A table as written in a query: qualified unless it's in the default namespace.
    pub(super) fn table_name(&self, namespace: &str, name: &str) -> String {
        if namespace == self.dialect.default_namespace() {
            self.identifier(name)
        } else {
            format!("{}.{}", self.identifier(namespace), self.identifier(name))
        }
    }

    /// Inside `JOIN … USING (`: the columns the table just joined shares with
    /// a table before it, in the joined table's order.
    pub(super) fn shared_columns(&self) -> Vec<Suggestion> {
        let settled: Vec<&Source> = self.settled_sources().collect();
        let Some((newest, earlier)) = settled.split_last() else {
            return Vec::new();
        };
        let earlier_names: Vec<String> = earlier
            .iter()
            .filter(|source| source.group == newest.group)
            .flat_map(|source| self.columns_of(source))
            .map(|column| column.name.to_lowercase())
            .collect();
        // Those already in the list aren't offered again.
        let before = self.before();
        let listed = before
            .open_at_end()
            .map(|open| before.names_in(open + 1..before.len()))
            .unwrap_or_default();
        self.columns_of(newest)
            .into_iter()
            .filter(|column| earlier_names.contains(&column.name.to_lowercase()))
            .filter(|column| {
                !listed
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(column.name))
            })
            .map(|column| self.column_suggestion(None, &column))
            .collect()
    }

    /// The sources before the cursor, leaving out the table name being typed
    /// right now (which scope analysis also reads as a source).
    pub(super) fn settled_sources(&self) -> impl Iterator<Item = &'a Source> {
        let typing_at = self.scope.prefix_start;
        let scope: &'a Scope = self.scope;
        scope
            .sources
            .iter()
            .filter(move |source| source.position < typing_at)
    }
}

/// A table already in the query, as joins see it.
struct JoinedTable<'s> {
    /// Its name in the query: its alias, or else its own name.
    reference: &'s str,
    namespace: &'s str,
    relation: &'s Relation,
}

/// The aliases a new join clause's alias must not take, and those the query awaits.
struct Aliases {
    taken: Vec<String>,
    awaited: Vec<String>,
}

/// A whole join clause or condition along `link`.
fn join_suggestion(text: String, link: &Link) -> Suggestion {
    link_suggestion(text.clone(), text, link)
}

/// Something joining along `link`: a clause, a condition, a key's partner.
/// Its detail says what the link rests on.
fn link_suggestion(label: String, insert: String, link: &Link) -> Suggestion {
    let detail = match link.basis {
        Basis::DeclaredKey => "FK",
        Basis::GuessedKey => "by name",
        Basis::SharedName => "same name",
    };
    let mut suggestion = Suggestion {
        label,
        insert,
        kind: SuggestionKind::Join,
        detail: detail.into(),
        names: Names::Nothing,
        score: Score::default(),
    };
    match link.basis {
        Basis::DeclaredKey => {}
        Basis::GuessedKey => suggestion.tag(Reason::GuessedKey),
        Basis::SharedName => suggestion.tag(Reason::SharedName),
    }
    suggestion
}

/// Whether an alias points at a key column: the column starts with the whole
/// alias (`a`, `assignee`), or they share a stem of four letters or more
/// (`inviter`, `invited_by`).
fn names_a_key(alias: &str, column: &str) -> bool {
    let shared = alias
        .chars()
        .zip(column.chars())
        .take_while(|(a, b)| a == b)
        .count();
    shared == alias.len() || shared >= 4
}

/// How two tables join along one foreign key, or one column they share:
/// pairs of (column in the first table, column in the second).
pub(super) struct Link {
    pairs: Vec<(String, String)>,
    basis: Basis,
}

impl Link {
    /// The link `pairs` make along `key`.
    fn along(key: &Key, pairs: Vec<(String, String)>) -> Link {
        Link {
            pairs,
            basis: key.basis,
        }
    }

    /// Whether a whole join clause can rest on it: a shared column is an
    /// extra condition, rarely the join itself.
    fn makes_a_clause(&self) -> bool {
        self.basis != Basis::SharedName
    }

    /// Whether it pairs `column` with the column of the same name.
    fn pairs_alike(&self, column: &str) -> bool {
        self.pairs.iter().any(|(first, second)| {
            first.eq_ignore_ascii_case(column) && second.eq_ignore_ascii_case(column)
        })
    }

    /// The same link, from the second table's side.
    fn reversed(self) -> Link {
        Link {
            pairs: self
                .pairs
                .into_iter()
                .map(|(first, second)| (second, first))
                .collect(),
            basis: self.basis,
        }
    }

    fn first_columns(&self) -> impl Iterator<Item = &str> {
        self.pairs.iter().map(|(first, _)| first.as_str())
    }

    fn second_columns(&self) -> impl Iterator<Item = &str> {
        self.pairs.iter().map(|(_, second)| second.as_str())
    }

    /// Whether the alias `first` names one of the key's columns, in its
    /// condition with `second`: `JOIN users assignee ON |` → `assignee_id`,
    /// `JOIN users a ON |` → `assignee_id` too, `inviter` → `invited_by`.
    /// The alias names the role the joined table plays.
    fn named_by(&self, first: &str, second: &str) -> bool {
        let alias = first.to_ascii_lowercase();
        let columns = self
            .pairs
            .iter()
            .flat_map(|(left, right)| [left.as_str(), right.as_str()]);
        std::iter::once(second)
            .chain(columns)
            .filter(|part| *part != "id" && !part.eq_ignore_ascii_case(&alias))
            .any(|part| names_a_key(&alias, &part.to_ascii_lowercase()))
    }

    /// `first.a = second.b AND …`, using each table's name in the query,
    /// with every name written by `quote` as SQL needs it.
    pub(super) fn condition(
        &self,
        first: &str,
        second: &str,
        quote: impl Fn(&str) -> String,
    ) -> String {
        let (first, second) = (quote(first), quote(second));
        self.pairs
            .iter()
            .map(|(left, right)| format!("{first}.{} = {second}.{}", quote(left), quote(right)))
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

/// The columns a foreign key points at: as declared, or else the target's primary key.
pub(super) fn referenced_columns(key: &ForeignKey, target: &Relation) -> Vec<String> {
    if key.referenced_columns.is_empty() {
        target.primary_key.clone()
    } else {
        key.referenced_columns.clone()
    }
}

/// A short alias for a table: the first letters of its words
/// (`order_lines` → `ol`, `UserAccounts` → `ua`), made unique against the
/// aliases already taken and never a keyword (`order_refunds` → `or2`, not `or`).
pub(super) fn unique_alias(table: &str, taken: &[String], dialect: Dialect) -> String {
    let initials = super::matching::initials(table);
    let base = match initials.chars().next() {
        Some(first) if first.is_ascii_alphabetic() => initials,
        _ => "t".to_string(),
    };
    if !taken.contains(&base) && !is_keyword(&base, dialect) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}{n}"))
        .find(|candidate| !taken.contains(candidate))
        .expect("some number is free")
}
