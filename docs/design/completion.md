# How completion works

*For someone about to read or change `crates/sqlview-sql/src/complete`. It covers what the code can't say for itself: the vocabulary, the path one keystroke takes, and how the suggestions get their order.*

## The words used around it

| Word | Meaning |
|---|---|
| **Case** | One line of SQL with `|` where the cursor is, and what the menu should offer there. |
| **Corpus** | All the cases: text files in `crates/sqlview-sql/tests/completion/`. A test runs every one on every change. It is the specification of the engine. |
| **Pinned** | A behaviour a case checks. Change it by accident and the test fails. |
| **Gap** | A case known to fail and left that way on purpose, marked `gap:` with the reason. It's reported, and doesn't fail the run. |
| **Ruling** | A recorded decision where reasonable people could disagree (should a generated `id` come first or last in `INSERT INTO t (`?), with why. They're in [completion rulings](../discussions/completion-rulings.md). |
| **Probe** | A tool that prints what the menu offers at any cursor, and why in that order. See [trying a cursor](#trying-a-cursor). |

A case, as it's written in the corpus:

```text
SELECT * FROM sales.orders o JOIN |
wants: join_clauses, linked_tables
first: customers c ON c.id = o.customer_id
```

`wants:` checks what kinds of thing the menu is made of; `first:` checks what leads it. The other checks (`top:`, `has:`, `not:`, `exactly:`, `none`) are described at the top of `tests/corpus.rs`.

## One keystroke

Completion never parses the whole statement into a tree: the SQL in an editor is half-written most of the time. It reads the tokens around the cursor and answers three questions in turn.

```mermaid
flowchart TD
    A["The editor's text and the cursor"] --> B["<b>Statement</b><br/>which statement is the cursor in?<br/><code>Statement::around</code>"]
    B --> C["<b>Scope</b><br/>which tables, aliases and CTEs are visible,<br/>and where in the statement is the cursor?<br/><code>Statement::analyze</code> → <code>Scope</code>, <code>Place</code>"]
    C --> D["<b>Wanted</b><br/>what kinds of thing belong here?<br/><code>Completer::wanted</code> → <code>[Want]</code>"]
    D --> E["<b>Gather</b><br/>one generator per kind, each tagging<br/>its suggestions with reasons<br/><code>Completer::gather</code>"]
    E --> F["<b>Rank</b><br/>drop what doesn't match the word typed,<br/>sort the rest by one key<br/><code>matching::rank</code>"]
    F --> G["The menu"]
```

Each box is one question with one answer, and each answer is plain data the next step reads:

| Step | Question | Answer, for `SELECT * FROM sales.orders o JOIN |` | Where |
|---|---|---|---|
| Statement | Which statement? | The whole line (a script is split at `;` and at blank lines the next word can't continue) | `complete/statement.rs` |
| Scope | What's visible? | One source: `sales.orders`, known as `o` | `scope.rs` |
| Place | Where is the cursor? | In a clause that names tables, opened by `JOIN` | `clause.rs` |
| Wanted | What belongs here? | `join_clauses, linked_tables` | `complete/wanted.rs` |
| Gather | Which suggestions? | `customers c ON c.id = o.customer_id` from the foreign key, then the tables | `complete/joins.rs`, `tables.rs` |
| Rank | In what order? | The join clause first: a join from a declared key outranks a bare table | `complete/matching.rs` |

## Where the cursor is

Two things decide what's wanted, and both read the same `Place`, so they can't disagree about it:

- **The grammar** (`complete/next/`) knows which *words* may come next: `BY` after `GROUP`, `AND` or `ORDER BY` after a finished condition, a type after a new column's name.
- **The scope's context** knows which *kind of name* belongs: a table after `FROM`, a column in a `WHERE`, an alias's columns after `o.`.

The grammar speaks first. Where it has no opinion, the context decides.

| The cursor | Wanted | Why |
|---|---|---|
| `SELECT * FROM |` | `tables` | A clause that names tables |
| `… FROM sales.orders o JOIN |` | `join_clauses, linked_tables` | A joined table: whole clauses from keys, then tables |
| `… JOIN customers c ON |` | `join_conditions, columns` | A join's condition |
| `SELECT o.id, o.|` | `members(o)` | After `alias.`, only that alias's columns |
| `SELECT o.*|` | `star_columns(o)` | Right after a select list's `*`: the columns it stands for, written out in its place |
| `UPDATE sales.orders SET status = |` | `expected(DEFAULT), values, partners, columns, aliases, functions, expression_starts` | A value is expected: the column's allowed values first |
| `… WHERE o.total > 5 |` | `expected(AND, OR, GROUP BY, ORDER BY, LIMIT, UNION)` | A finished condition: only what can follow one |
| `… LIMIT |` | nothing | A number goes there |

`Want` in `complete/wanted.rs` lists every kind, each with a line saying what it is.

A chosen suggestion replaces the word being typed, except after a select list's `*` with columns to write, where it replaces the star and its qualifier. `Completer::replaced` decides which, reading the same `star_at_cursor` that `wanted` does; with nothing to write (no `FROM` yet, or a table whose columns aren't known) it says there's no star, and the cursor is like any other there. `*` doesn't open the menu: it's there only when asked for (Control-Space or Option-Escape, or Edit › Show Suggestions), so typing `SELECT *` and Return never writes a column list.

## How the menu is ordered

Every suggestion carries a score, and the whole menu is sorted by one key built from it, compared field by field. Nothing else reorders it.

| # | Field | Meaning |
|---|---|---|
| 1 | Match | How well it matches the word typed: a prefix beats a word's start, which beats scattered letters. |
| 2 | Context reasons | The place prefers it: its type fits the value wanted, it's an aggregate in `HAVING`. |
| 3 | Kind | An allowed value, then a keyword the grammar expects, a join from a key, a column, an alias, a table, a function, other keywords. |
| 4 | Its own order | A generator's order where it has one: a linked table's place among the joins. |
| 5 | Fit reasons | What its generator knows: already selected, the primary key, a key that rarely changes. |
| 6 | Used | How many of the statements you ran used the name: more first. |
| 7 | Words | For tables while a name is typed: fewer words first. |
| 8 | Gather order | Otherwise, the order it was gathered in: columns in table order. |

**Used** is the one field that doesn't come from the statement. `complete` is handed a `Knowledge`: the schema, and a `Usage` (`sqlview-sql/src/usage.rs`) that counts, for each name, how many of the statements run successfully on the connection held it. The app learns it from the latest 500 successful runs once a connection's tables have loaded, adds each run as it succeeds, and learns it again when the history is cleared or an entry forgotten. It counts for tables, views, columns and functions, never for keywords, values or join clauses. It says something about names in general, not about the cursor, so everything the position says outranks it: a value the column allows, a join from a key, a column already selected. A list written in the table's order (`INSERT INTO t (|`, `ON CONFLICT (|`, an index's columns) keeps it; the columns `SET |` assigns are ranked by use like any others (`Want::ranks_by_use`). With nothing learned, the menu is what it would be without it.

A **reason** is a named fact about a suggestion that raises or lowers it. There are 31, each with a line in `Reason` (`complete/matching.rs`) saying why it matters to the person typing, and one table, `Reason::rule`, giving each its weight. Some of them, and the ruling each carries out:

| Reason | Raises or lowers | Example |
|---|---|---|
| `AlreadySelected` | lowers | `SELECT o.id, o.|` lists `id` last: it's rarely wanted twice. |
| `SelectedForGrouping` | raises | `GROUP BY |` leads with the selected columns: they're what it needs. |
| `GeneratedKey` | lowers | `INSERT INTO t (|` puts a generated `id` last: it's almost never written. |
| `KeyColumn` | lowers | `UPDATE t SET |` puts keys last: they rarely change. |
| `LikeNamed` | raises | `TrackId = NEW.|` leads with `TrackId`. |
| `SecondaryJoin` | lowers | A join along a key the query already uses comes after a fresh one. |
| `OffSearchPath` | lowers | A table outside the default schema comes after one in it. |
| `GuessedKey` | lowers | A join along a key guessed from a column's name comes after every join along a declared key. |
| `SharedName` | lowers | `c.tenant_id = o.tenant_id`, a column two tables share, comes after every condition along a key. |

**Keys guessed from names.** Many databases, SQLite ones especially, declare no foreign keys. Everything that reads a relation's keys reads them through `complete/keys.rs`: joins, and the hints that rank a key column (`UPDATE t SET |` puts keys last, `x IN (SELECT |` leads with the key pointing back). It hands out the declared ones and, for a table's column named for another table and its key (`customer_id`, `customerId`, `CustomerID` → `customers.id`), a guessed one, so join clauses, `ON` conditions, a key's partner and those hints all come from the same code. A key is guessed only between two tables, when exactly one relation is named for the column, its primary key is one column, and the column has no key already: none declared, and for a view, none its definition reads. A view's, CTE's or subquery's other columns are guessed from like a table's: it carries on the declared keys of the tables it reads, and a guess is made again from its own column's name. Its detail in the menu says `by name` instead of `FK`. It's worked out only when a join is being written, for the tables the join involves.

**Shared columns.** Two different tables that both have a reference column of one name (`tenant_id`, `AccountId`: a name `keys.rs` reads as naming a table), neither's own one-column primary key, with types that can be equal, get it as an `ON` condition and as the partner after `o.tenant_id = `, behind every key, with the detail `same name`. It's never a whole `JOIN` clause: it's usually an extra filter, and joining on it alone multiplies rows. A link says what it rests on (`keys::Basis`): a declared key, a guessed one, or a shared name.

## Trying a cursor

Write a file with a schema and a few cursors (the format is the corpus's, checks optional), outside the repository:

```text
dialect postgres
table public.customers: id int pk, name text
table sales.orders: id int pk, customer_id int -> public.customers(id), status text in(pending|paid|shipped)

== try
SELECT o.id, o.| FROM sales.orders o
```

```sh
PROBE=/path/to/try.cases PROBE_WHY=1 \
  cargo test -q -p sqlview-sql --test corpus probe -- --nocapture
```

It prints what's wanted, then each suggestion with its sort key in words:

```text
SELECT o.id, o.| FROM sales.orders o
    wants: members(o)
    customer_id        match 0 · Column
    status             match 0 · Column
    id                 match 0 · Column · AlreadySelected
```

`id` is last, and the line says why. A name used before shows how often (`used 12`); a case's `ran:` lines say what was run before it.

## Changing a rule safely

1. **Probe** the cursor you have in mind, with `PROBE_WHY=1`. Is the wrong thing *wanted* (the place was misread: look at `clause.rs`, `scope.rs`, `next/`, `wanted.rs`), or is the right thing wanted and *ordered* badly (look at the reasons on the two suggestions, then `Reason::rule`)?
2. **Write the case** in the matching file under `tests/completion/`, saying what a person typing there wants.
3. **Change the rule.** A new ordering judgement is a new `Reason`, tagged where the suggestion is gathered, with its weight in `Reason::rule`.
4. **Run the corpus**: `cargo test -p sqlview-sql --test corpus -- --nocapture`. The count must not drop, and no existing case may be edited to make it pass. If an old case and your new one can't both hold, that's a ruling to make, not a test to fix.
5. **Record a judgement call** as one line in [completion rulings](../discussions/completion-rulings.md).
6. **Check the speed**: `cargo run --release -p sqlview-sql --example lex_speed`. A keystroke on its 2,400-line script stays under a millisecond.

## What it doesn't do

- It reads tokens, not a syntax tree, so it knows a query's shape only as far as its rules do. Deeply unusual SQL can be read as something simpler.
- It never writes a function's arguments into the query: the editor inserts plain text, with nothing to tab through, so the arguments are shown beside the function instead.
- It guesses a key only from a column named for a table (`customer_id`); two tables sharing a reference column (`tenant_id = tenant_id`) get it only as a condition, never as a join clause, since that's rarely the join meant. A view's column that its definition already gives a key (a table's primary key, or a column a declared key uses) is never guessed from: the view joins as that table instead. A CTE's column renamed from a key column (`customer_id AS buyer`) carries a declared key on, but not a guessed one.
- It never asks the database anything: it works from the schema already loaded (or cached from last time), which is why it's fast and why a table created a moment ago in another tab isn't known until the schema reloads.
- It learns which names you use from what you run, not from what you pick in the menu, and nothing else about you: the same statement, schema and history give the same menu.
