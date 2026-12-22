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
    B --> C["<b>Scope</b><br/>which tables, aliases and CTEs are visible,<br/>and where in the statement is the cursor?<br/><code>scope::analyze_lexed</code> → <code>Scope</code>, <code>Place</code>"]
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

### What a chosen suggestion replaces

| The cursor | Replaced | Example |
|---|---|---|
| In or after a word | The word being typed | `SELECT o.sta|` → `status` replaces `sta` |
| Right after a select list's `*`, with columns to write | The star and its qualifier | `SELECT o.*|` → `o.id, o.status` replaces `o.*` |
| Right after a `*` with nothing to write (no `FROM` yet, or a table whose columns aren't known) | Nothing: the cursor is like any other | `SELECT *|` offers `FROM` |

`Completer::replaced` decides which, and reads the same `star_at_cursor` that `wanted` does, so the two can't disagree.

Typing `*` never opens the menu. The star's columns are offered only when the menu is asked for (Control-Space, Option-Escape, or **Edit › Show Suggestions**), so `SELECT *` followed by Return always stays a star.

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

### Reasons

A **reason** is a named fact about a suggestion that raises or lowers it. There are 31. Each has a line in `Reason` (`complete/matching.rs`) saying why it matters to the person typing, and one table, `Reason::rule`, gives each its weight. Some of them:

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

### Names you use

**Used** (field 6) is the one field that doesn't come from the statement. `complete` is handed a `Knowledge`: the schema, and a `Usage` (`sqlview-sql/src/usage.rs`) that counts, for each name, how many successfully run statements held it.

| Question | Answer |
|---|---|
| Where does the count come from? | The latest 500 successful runs in the connection's history, read in the background once its tables have loaded. Each new successful run is added as it finishes. |
| When is it forgotten? | When the history is cleared, or an entry removed, it's learned again from what's left. |
| Which suggestions does it rank? | Tables, views, columns and functions. Never keywords, values or join clauses. |
| What outranks it? | Everything the position says: an allowed value, a join from a key, a column already selected. Usage says something about names in general, not about this cursor. |
| Where is it ignored? | In a list written in the table's order (`INSERT INTO t (|`, `ON CONFLICT (|`, an index's columns), because an insert's values follow that order. The columns `SET |` assigns are picked one at a time, so they are ranked by use. `Want::ranks_by_use` decides. |

With nothing learned, the menu is exactly what it would be without usage.

## What a join rests on

Join clauses, `ON` conditions and the other end of a key (`o.customer_id = |`) are all built from links between two tables. A link says what it rests on (`keys::Basis`), and the menu shows it:

| Basis | Comes from | Note in the menu | Offered as | Order |
|---|---|---|---|---|
| Declared key | A foreign key in the schema | `FK` | A whole `JOIN` clause, an `ON` condition, a key's partner | First |
| Guessed key | A column named for a table and its key: `customer_id`, `customerId`, `CustomerID` → `customers.id` | `by name` | The same three | Behind every declared key |
| Shared name | A reference column both tables have: `a.tenant_id = b.tenant_id` | `same name` | An `ON` condition and a key's partner only | Last |

Everything that reads a table's keys reads them through `complete/keys.rs`. So the hints that rank a key column (`UPDATE t SET |` puts keys last, `x IN (SELECT |` leads with the key pointing back) follow guessed keys exactly as joins do.

### When a key is guessed

Many databases, SQLite ones especially, declare no foreign keys, and without a guess they would get no join help at all. A confident wrong join is worse than a missing one, so a guess needs all of these:

1. The column's name reads as a reference: a table's name and its key (`customer_id`), never `id`, `name` or `created_at`.
2. Exactly one other relation is named for it (`customer` or `customers`). Two candidates mean no guess.
3. That relation is a table whose primary key is one column.
4. The column has no key already.

Views, CTEs and subqueries carry on the declared keys of the tables they read, renamed as they rename the columns. For their remaining columns, a guess is made again from the column's own name. A view's column that its definition already gives a key is never guessed from: a view standing for a table joins as that table, and a guess would join it to itself.

### When a shared column is offered

1. Both tables have a column of the same name, and the name reads as a reference (rule 1 above).
2. It is neither table's own one-column primary key.
3. The two columns' types can be equal.
4. The tables are two different tables, not two copies of one.
5. No key already pairs the column.

It is never a whole `JOIN` clause. It's usually an extra filter beside the real join, and joining two tenant-scoped tables on it alone multiplies rows.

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
- It guesses keys narrowly, by the rules in [when a key is guessed](#when-a-key-is-guessed). Where two tables could be meant, it offers no join.
- A CTE's column renamed from a key column (`customer_id AS buyer`) carries a declared key on, but not a guessed one: the new name no longer says which table it points at.
- Its built-in function list is short and curated, not read from the database: each entry's arguments are checked against the real database, Postgres's by hand against its catalog and SQLite's by a test. The database's own functions come from the schema, with their signatures.
- It never asks the database anything: it works from the schema already loaded (or cached from last time), which is why it's fast and why a table created a moment ago in another tab isn't known until the schema reloads.
- It learns which names you use from what you run, not from what you pick in the menu, and nothing else about you: the same statement, schema and history give the same menu.
