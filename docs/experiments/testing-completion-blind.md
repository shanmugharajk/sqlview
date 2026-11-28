# Testing completion against reviewers who never saw the code

*Date: 2026-11-28*

## Why

Completion is the feature sqlview is built around. Any completion looks smart in a demo, because the demo was picked to look good. We wanted a number that would mean something: of the places a demanding user actually types, how often does sqlview offer the right thing first, and how often does it stay quiet when it should?

The usual way to test completion is for the people who wrote it to write tests for it. Those tests pass, and they share the authors' blind spots. So we did it differently.

## What we did

We wrote a plain-text format for completion cases, one case per cursor position:

```text
table sales.orders: id int pk, customer_id int -> public.customers(id), status text in(pending|paid)

== Joins
SELECT * FROM sales.orders o JOIN |
first: customers c ON c.id = o.customer_id
```

`|` is the cursor. The checks say what a good client should do: `first:` for the top suggestion, `top:`, `has:`, `not:`, `exactly:`, or `none` where a menu would only get in the way. A case the engine can't handle yet is marked `gap:` with a reason, so the run stays green and the gap stays visible. `cargo test -p sqlview-sql --test corpus -- --nocapture` prints a scorecard.

Then we asked independent reviewers, separate models given only the format and the schema, to write cases **without reading the implementation**. Their instructions were to write what a power user expects from a flagship client, never to soften an expectation to match what sqlview does, and to list the cases they thought were judgement calls. There were three rounds:

| Corpus | Written by | Cases |
|---|---|---|
| `postgres.cases` | us | 103 |
| `independent.cases` | a blind reviewer, Postgres | 327 |
| `sqlite.cases` | a second blind reviewer, SQLite, on a different schema | 337 |
| `ranking.cases` | a third blind reviewer: when many suggestions are right, is the best one first? | 220 |

The second round was the important one. A reviewer who never saw the first round, writing for the other dialect on a fresh schema, tests whether the first score came from understanding SQL or from fitting one test set.

## What we found

| | First run | Now |
|---|---|---|
| Blind Postgres corpus | 206 / 327 (63%) | 327 / 327 |
| Blind SQLite corpus | 199 / 337 (59%) | 336 / 337 |
| Blind ranking corpus | 145 / 220 (66%) | 218 / 220 |

The first-run numbers are the honest baseline. Each one is the share of cases the engine got right before seeing that corpus. A good result on the Postgres round didn't carry over: SQLite started at 59%. Trigger bodies, `PRAGMA`, `INSERT OR REPLACE` and SQLite's built-in tables simply weren't there.

The three cases still open are deliberate refusals. One is a table with no declared keys, in an attached database, whose columns happen to share names with keys elsewhere: guessing joins from column names would also produce confident wrong joins, so we don't. The other two are ties with nothing in the query to break them (`or` matches `organization_id` and `order_index` equally).

Speed held while all of this went in. A typical query completes in about 0.08 ms, a 2,400-line script in about 1 ms and a 12,000-line script in about 6 ms (`cargo run --release -p sqlview-sql --example lex_speed`).

## What the reviewers taught us

The failures fell into a handful of shapes, and most were things we would not have tested for ourselves:

- **Which query you're in.** A subquery's `JOIN` offered joins for the outer query's tables. The anchor of a recursive CTE leaked its unaliased table into the recursive part, so the top suggestion referenced a name that wasn't in scope. Every query, every side of a `UNION` and every trigger body statement now has its own scope.
- **What comes next.** After a finished clause the menu was empty or offered columns where only keywords fit (`ORDER BY due_on |`, `GROUP |`, `IS |`, `LIMIT 5 |`). A small grammar of what can follow what now runs before the scope's guess.
- **Joins the way people write them.** The newest table's keys first, in the order they're declared. A second copy of a table joined along the key not used yet. Self-joins with the new copy as the referenced side. Composite keys finished half-way. Subqueries, CTEs and views join like the tables they read, including a recursive CTE joining itself.
- **Values, not just names.** The values an enum or a `CHECK (col IN …)` allows, offered after `=`, `==`, `IS`, in `IN` lists (minus those already listed), after `CASE col WHEN`, at the right position in a `VALUES` row, and through a subquery that renames the column.
- **What an expert reaches for first.** The third round was about order, not presence: `now()` against a timestamp, `true` against a boolean, text columns inside `lower(`, aggregates first in `HAVING` and gone from `WHERE`, a sort key or timestamp after `ORDER BY`, the table having the columns you've already written, an alias you've already used deciding which table to join, `id IN (SELECT |` leading with the key that points back.
- **Staying quiet.** No menu after a number, while naming something new (`WITH |`, `CREATE TABLE |`, `AS |`), or inside a string that isn't a value list. A menu that opens takes the Enter key, so a wrong menu is worse than none.

## What we learned

- **Blind tests find what you didn't think of.** Our own corpus passed at 100% before either blind round. Each round found more than a hundred cases we had never considered.
- **A gap list is worth more than a pass rate.** Marking known gaps in the corpus, instead of deleting the cases, kept the score honest and made every fix measurable. When a gap starts passing, the run fails until its `gap:` line is removed.
- **Some expectations are product decisions, not bugs.** The reviewers flagged about twenty of their own cases as judgement calls. Each ruling is recorded in [completion rulings](../discussions/completion-rulings.md), next to the case it affects.

## What's left

- Measuring keystroke-to-menu time in the running app, not just in the engine.
- Scripts full of `CREATE` statements cost one extra pass over the text per keystroke (about 2.5 ms at 12,000 lines). It belongs in the optimization pass.
