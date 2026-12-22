//! Where the cursor is in its statement: the statement's verb, and the
//! clause around the cursor.
//!
//! The scope ([`crate::scope`], what kind of thing comes next) and the
//! grammar (`complete::next`, which words may come next) both read one
//! [`Place`], made once per keystroke, so they never disagree about it.
//!
//! The clause is found by reading back from the cursor, at its own depth,
//! to the nearest keyword that opens one: `WHERE`, `GROUP BY`, a `FROM` that
//! names tables. Words inside an expression (`AND`, `CASE … WHEN`) open no
//! clause, and neither do keywords that only look like one: the `FROM` of
//! `IS DISTINCT FROM` or `extract(year FROM …)`, the `UPDATE` of
//! `ON CONFLICT DO UPDATE` or `FOR UPDATE`.

use crate::TokenKind;
use crate::tokens::Tokens;

/// Where the cursor is in its statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Place {
    /// The statement's own verb, past `EXPLAIN` and a `WITH` clause: a token
    /// index, past the end while the cursor is still in the `WITH` clause.
    pub(crate) verb: usize,
    /// The clause the cursor is in, and the token index of its keyword.
    clause: Option<(Clause, usize)>,
}

/// What a clause holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Clause {
    /// A select list: `SELECT`, `SELECT DISTINCT`.
    Select,
    /// Tables: `FROM`, `JOIN`, `UPDATE`, `INTO`, `DELETE … USING`,
    /// `TRUNCATE`, `REFERENCES`, `CREATE INDEX … ON`, …
    Tables,
    /// A join's condition: `ON`.
    On,
    /// A join's shared columns: `USING (…)`.
    Using,
    Where,
    GroupBy,
    Having,
    OrderBy,
    /// A window's `PARTITION BY`.
    PartitionBy,
    /// An `UPDATE`'s or upsert's assignments: `SET`.
    Set,
    /// The rows of `VALUES`.
    Values,
    Returning,
    /// A row count: `LIMIT`, `OFFSET`.
    Count,
    /// The named windows of `WINDOW`.
    Window,
    /// Another clause: an upsert's `ON CONFLICT`, a call's own `FROM`
    /// (`extract(year FROM …)`), SQLite's `INDEXED BY`.
    Other,
}

impl Place {
    /// Where byte `offset` (the start of the word being typed) is in the
    /// statement whose tokens are `statement`.
    pub(crate) fn at(statement: Tokens, offset: usize) -> Place {
        let end = statement.ending_by(offset);
        let verb = statement.before(offset).main_verb();
        let clause = statement
            .same_level_before(end)
            .find_map(|index| opened_at(statement, index, verb).map(|clause| (clause, index)));
        Place { verb, clause }
    }

    /// The clause the cursor is in, if a keyword opened one.
    pub(crate) fn clause(&self) -> Option<Clause> {
        self.clause.map(|(clause, _)| clause)
    }

    /// The token index of the keyword that opened the cursor's clause.
    pub(crate) fn keyword(&self) -> Option<usize> {
        self.clause.map(|(_, keyword)| keyword)
    }

    /// Whether the cursor is in a clause of `kind`.
    pub(crate) fn is(&self, kind: Clause) -> bool {
        self.clause() == Some(kind)
    }
}

/// Single-word clauses after table introductions have been ruled out.
const SIMPLE_CLAUSES: &[(&str, Clause)] = &[
    ("SELECT", Clause::Select),
    ("WHERE", Clause::Where),
    ("HAVING", Clause::Having),
    ("SET", Clause::Set),
    ("VALUES", Clause::Values),
    ("RETURNING", Clause::Returning),
    ("LIMIT", Clause::Count),
    ("OFFSET", Clause::Count),
    ("WINDOW", Clause::Window),
    ("USING", Clause::Using),
];

/// A table takes priority over other uses of `FROM`, `ON` and `USING`.
fn opened_at(tokens: Tokens, index: usize, verb: usize) -> Option<Clause> {
    let word = tokens.word(index)?;
    let is = |keyword: &str| word.eq_ignore_ascii_case(keyword);

    if introduces_table(tokens, index, verb) {
        return Some(Clause::Tables);
    }
    if is("BY") {
        return Some(clause_ending_in_by(tokens, index));
    }
    if is("DISTINCT") && tokens.preceded_by(index, "SELECT") {
        return Some(Clause::Select);
    }
    if is("WHEN") && !in_case(tokens, index) {
        return Some(Clause::Where);
    }
    if is("ON") && tokens.is(index + 1, "CONFLICT") {
        return Some(Clause::Other);
    }
    if is("ON") && !tokens.preceded_by(index, "DISTINCT") {
        return Some(Clause::On);
    }
    if is("FROM") && !is_distinct_from(tokens, index) {
        return Some(Clause::Other);
    }

    SIMPLE_CLAUSES
        .iter()
        .find_map(|&(keyword, clause)| is(keyword).then_some(clause))
}

fn clause_ending_in_by(tokens: Tokens, index: usize) -> Clause {
    if tokens.preceded_by(index, "GROUP") {
        Clause::GroupBy
    } else if tokens.preceded_by(index, "ORDER") {
        Clause::OrderBy
    } else if tokens.preceded_by(index, "PARTITION") {
        Clause::PartitionBy
    } else {
        Clause::Other
    }
}

/// Whether the keyword at `index` is followed by a table: `FROM`, `JOIN`,
/// `UPDATE`, `INTO`, or `USING` in a `DELETE` or `MERGE`, in a statement
/// whose verb is at `verb`. Not `IS DISTINCT FROM`, `ON CONFLICT DO UPDATE`
/// or `FOR UPDATE`, which only look like it.
pub(crate) fn introduces_table(tokens: Tokens, index: usize, verb: usize) -> bool {
    let follows = |keywords: &[&str]| index > 0 && tokens.is_any(index - 1, keywords);
    if tokens.is(index, "FROM") {
        // Nor the `FROM` of `extract(year FROM …)`, `substring(… FROM …)`, …
        let in_a_call = tokens
            .enclosing_open(index)
            .and_then(|open| open.checked_sub(1))
            .is_some_and(|opener| {
                tokens.is_any(
                    opener,
                    &["EXTRACT", "SUBSTRING", "TRIM", "OVERLAY", "POSITION"],
                )
            });
        !is_distinct_from(tokens, index) && !in_a_call
    } else if tokens.is(index, "UPDATE") {
        // Not `DO UPDATE`, `FOR UPDATE`, a `MERGE`'s `THEN UPDATE`, or a
        // trigger's event (`AFTER UPDATE OF …`).
        !follows(&["DO", "THEN", "FOR", "BEFORE", "AFTER", "OF"])
            && !tokens.is_any(index + 1, &["OF", "ON"])
    } else if tokens.is(index, "USING") {
        // Not a join's `USING (shared columns)`.
        let lists_columns = tokens.kind(index + 1) == Some(TokenKind::OpenParen)
            && !tokens.is_any(index + 2, &["SELECT", "WITH", "VALUES"]);
        tokens.is_any(verb, &["DELETE", "MERGE"]) && !lists_columns
    } else if tokens.is(index, "ON") {
        names_indexed_table(tokens, index) || names_granted_table(tokens, index)
    } else if tokens.is(index, "TABLE") {
        follows(&["ALTER", "LOCK"])
    } else if tokens.is_any(index, MAINTENANCE) {
        // `VACUUM [FULL] [ANALYZE] t`: the last of the leading words.
        tokens.is_any(0, &["VACUUM", "ANALYZE"]) && !tokens.is_any(index + 1, MAINTENANCE)
    } else {
        tokens.is_any(index, &["JOIN", "INTO", "TRUNCATE", "REFERENCES", "COPY"])
    }
}

/// Whether the `FROM` at `index` is that of `IS [NOT] DISTINCT FROM`, not
/// of `SELECT DISTINCT FROM t`.
fn is_distinct_from(tokens: Tokens, index: usize) -> bool {
    tokens.preceded_by(index, "DISTINCT") && index >= 2 && tokens.is_any(index - 2, &["IS", "NOT"])
}

/// Whether the `WHEN` at `index` is one of a `CASE … END`, not a trigger's
/// or a `MERGE`'s condition.
fn in_case(tokens: Tokens, index: usize) -> bool {
    let mut ends = 0usize;
    for earlier in tokens.same_level_before(index) {
        if tokens.is(earlier, "END") {
            ends += 1;
        } else if tokens.is(earlier, "CASE") {
            if ends == 0 {
                return true;
            }
            ends -= 1;
        }
    }
    false
}

/// Whether the `ON` at `index` names what a `GRANT` or `REVOKE` is about.
fn names_granted_table(tokens: Tokens, index: usize) -> bool {
    tokens.is_any(0, &["GRANT", "REVOKE"]) && !(0..index).any(|before| tokens.is(before, "ON"))
}

/// Whether the `ON` at `index` names the table of a `CREATE INDEX` or
/// `CREATE TRIGGER`: the statement's first `ON`, not one in a trigger's body.
fn names_indexed_table(tokens: Tokens, index: usize) -> bool {
    tokens.is(0, "CREATE")
        && (0..index).any(|before| tokens.is_any(before, &["INDEX", "TRIGGER"]))
        && !(0..index).any(|before| tokens.is(before, "ON"))
}

/// The words that can lead a `VACUUM` or `ANALYZE` before its table.
pub(crate) const MAINTENANCE: &[&str] = &["VACUUM", "ANALYZE", "FULL", "FREEZE", "VERBOSE"];
