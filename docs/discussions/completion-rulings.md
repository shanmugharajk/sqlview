# Completion rulings

*Date: 2026-11-28*

## Question

Three blind reviewers wrote 884 completion cases ([how](../experiments/testing-completion-blind.md)). Some of their expectations were judgement calls, and some contradicted each other. Which behaviour does sqlview choose, and why?

## Decisions

| Situation | Ruling | Why |
|---|---|---|
| `ins|`, `del|`, `rep|` | `insert into`, `delete from`, `replace into` | The next word is certain; one accept writes both. |
| Keyword case | The case being typed, or else the case the statement already uses (`WITH rec|` → `recursive`). | Matches what you're writing; no shouting into lowercase SQL. |
| Functions | Labelled with parentheses: `count()`, with their arguments beside them (`date_trunc()` shows `(unit, timestamp [, time_zone])`). One that takes none is written whole (`now()`); the others up to their `(`. | Tells a function from a column at a glance. The editor inserts plain text with no placeholders to tab through, so argument names written into the query would only have to be deleted. Built-in signatures are listed only where they're certain for that database: checked against Postgres's catalog, and SQLite's by a test against the bundled SQLite. |
| Columns in a subquery | Its own columns bare. Outer columns appear, qualified, only when the subquery is correlated: after `EXISTS` or `LATERAL`, or already naming an outer alias. | SQL resolves an unqualified name to the innermost query; an uncorrelated `IN (SELECT …)` rarely wants the outer table. |
| `GROUP BY |` | The selected, non-aggregated columns first. | They're what `GROUP BY` needs. (Changed an earlier case of ours that expected schema order.) |
| `ON CONFLICT (key) DO UPDATE SET |` | The key's columns last. | They rarely change. |
| `x IN (SELECT |` | The column named like `x` first. | It's almost always the one being matched. |
| After `t.a = NEW.|` | The column named like `a` first, but not in `SET a = NEW.|` | A comparison usually matches like names; an assignment doesn't. |
| Values already in an `IN` list | Not offered again. | They can't be wanted twice. |
| SQLite's unaliased expression columns | Named as written (`count(*)`); Postgres names them after the function (`count`). | That's what each database calls them. |
| `rowid` | Offered once its name is being typed, not in every list. | Rarely wanted, and it would crowd every alias's columns. |
| Right after a bare table, nothing typed | No menu. | You're about to type an alias, and a menu would take Enter. |
| A space opens the menu | Only after words whose next word is all but certain (`FROM`, `JOIN`, `GROUP`, `LEFT`, `IS`, …) or where the best suggestion is an allowed value or a key's partner. | An open menu takes Enter; a newline must stay a newline. |
| Inside a quoted name (`"Us|`) | Complete it. (Reverses our first review's ruling.) | Completing `"UserAccounts"` is what a good client does. |
| A select list's menu | Columns first, but functions and names too; tests say `first:`, not `exactly:`. | You may want `count(` there as much as a column. |
| Joins where no key is declared | Guessed from a column named for one table and its key (`customer_id`, `CustomerId` → `customers.id`): only between two tables, only when exactly one relation has that name and its key is one column, never for a column a declared key uses. Behind every join along a declared key, and labelled `by name`. (Was: not offered.) | Many SQLite databases declare no keys and got no join help at all. A confident wrong join is worse than none, so the rule is narrow: two tables that could be meant (`user`, `users`) or a two-column key mean no guess. |
| A view's column named for a table (`customer_id`) | Guessed from like a table's, unless the view's definition already gives the column a key (it reads a table's primary key or a column a declared key uses). (Was: views were never guessed from.) | A view without keys of its own is as keyless as a SQLite table. A view standing for a table joins as that table; guessing from its key column would join it to itself. |
| Two tables sharing a reference column (`a.tenant_id = b.tenant_id`) | Offered as an `ON` condition and as the partner after `a.tenant_id = `, behind every declared and guessed key, labelled `same name`. Only for a name read as a reference (`tenant_id`, `AccountId`, never `id`, `name` or `created_at`), neither table's own one-column key, types that can be equal, and two different tables. Never a whole `JOIN` clause. (Was: not offered.) | It's a condition people write beside the join, but rarely the join: two tenant-scoped tables joined on it alone multiply rows. |
| Right after a select list's `*` (`SELECT *|`, `SELECT o.*|`, `RETURNING *|`), when asked | One suggestion: the columns it stands for, replacing the star. Qualified when the star was, or when the query has more than one table; bare otherwise. Through CTEs and subqueries. With nothing to write (no `FROM` yet, or a table whose columns can't be known), the menu any other cursor there gets (`FROM`), replacing nothing. | Writing out a `*` is a common edit by hand. It never opens by itself: `*` then Return must stay a star. |
| `INSERT INTO t (|` | A generated integer key last. | It's almost never written by hand. (Overturned earlier cases that expected `id` first.) |
| `UPDATE t SET |` | Data columns first, keys last. | Keys rarely change. |
| `a.x = |` where a key is declared on `x` | The key's other end first, whatever `x` is called. (Was: only for columns named `…_id`.) | The declared key says more than the name. Added after the [first-use audit](first-use-audit.md). |
| "Already selected" (demoted in a select list) | Only what the cursor's own query selects, each side of a set operation separately; after `alias.`, only what was selected bare or from that alias. | `SELECT o.id, c.|` hasn't selected `c.id`; a union's second side hasn't selected anything yet. |
| Typing a name inside SQLite's `[…]` or backticks | Complete it as a name only, as inside double quotes. | It's a quoted name however it's quoted. |
| A `MERGE`'s `WHEN MATCHED AND |` | An ordinary condition: columns, names, functions. | It filters rows; it isn't the join's `ON`. |
| Right after `VALUES`, or after a row of values | No menu. | Only `(` or the next clause can come. |
| A second window's name in `WINDOW` | `AS`, as after the first. | The same thing is being written again. |
| `LIMIT |`, `OFFSET |` | No menu. | A number goes there; no column or function does. |
| `ESCAPE` | Only after a `LIKE` or `ILIKE` pattern. | It means nothing after any other comparison. |
| A blank line between two statements with no `;` | Ends the first only where the next word can't continue it (a second `SELECT`, not `UNION` or a CTE's own statement). | People separate statements with blank lines; a trigger body or a `WITH` must not be cut in two. |
| `ON CONFLICT (|`, `DO UPDATE SET |` | The inserted columns first; in `SET`, the conflict key last. | The conflict target is one of the columns just inserted. |
| `SET name = EXCLUDED.|` | `name` first. | An upsert copies like to like, unlike a trigger's `NEW`. |
| A value of a known type | Columns of that type first; `now()` for timestamps (first when assigning), `true` for booleans, text inside `lower(`, non-key numbers inside `sum(`. | What an expert reaches for. Not when the compared column is a key (its partner leads) or lists its values (they lead). |
| Aggregates | First in `HAVING`; not offered in `WHERE`, `ON` or `GROUP BY`. | Not allowed there. |
| `ORDER BY |` (a query's first sort key) | An explicit sort key (`order_index`, `position`), then timestamps. | Not inside a window, a call or after a comma, where schema order stays. |
| `WHERE x.|` | The primary key, then columns with allowed values (`status`). | Filters are often on a status. |
| A query's first table | The tables having the most of the columns already written lead. | `SELECT email, last_login_at FROM |` means `users`. |
| An alias used before its table | The join that defines it leads (`SELECT c.body FROM issues i JOIN |` → `comments c`). | You've already said which table you want. |
| A join's alias | Picks between two keys to the same table (`users assignee ON` → `assignee_id`; `inviter` → `invited_by`). | The alias names the role. |
| Table-name ties | Fewer words first (`issues` before `issue_events`), the search path first, a CTE defined right there first. | The likelier table. |
| Two columns matching equally with nothing to choose between them (`or` → `organization_id`, `order_index`) | Schema order. | No signal; guessing would be arbitrary. |
| A view in the corpus | Given the definition a real database would have. | Joins through a view follow its definition; the corpus format needed a way to say it. |
| Names you've run queries with | First among otherwise equal tables, views, columns and functions, behind everything the position says (an allowed value, a join from a key, a column already selected). Ahead of fewer words. | It's evidence about names in general, not about the cursor. Learned only from runs that succeeded: a failed one may misspell a name. Clearing the history forgets it. |
| The changed table's column list written in its order (`INSERT INTO t (|`, `ON CONFLICT (|`, an index's columns) | The table's own order, whatever is used most. | An insert's values are written in that order; the list is one table's, already named. |
| The columns `UPDATE t SET |` and `DO UPDATE SET |` assign | Ranked by use, behind their reasons (keys last, inserted columns first). (Was: the table's order.) | Assignments are picked one at a time, in no set order: the column you usually change is the likely one. |

## Open questions

- Ranking uses column types, names and the names you run queries with, not data. What you pick from the menu would be a further signal.
