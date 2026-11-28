# Completion review

*Date: 2026-11-28*

## Question

Completion is sqlview's headline feature. An independent reviewer threw about 70 real-world queries at it, and loaded it with very large scripts and schemas. What broke, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **Two crashes:** a cursor above the first statement (in a leading comment), and a space typed after a multi-byte character such as `€` or `→`. | Neither can happen any more; both have regression tests. |
| `ON` joined the wrong table when the cursor wasn't at the end of the query, or was inside a subquery. | The table just joined is the last one before the cursor, in the cursor's own query. |
| The table name being typed counted as a taken alias (`customers c2`). | It's left out. |
| Generated aliases could be keywords (`order_refunds or`, `account_settings as`). | Aliases are never keywords. |
| Join conditions weren't quoted (`UserAccounts.userId` fails in Postgres). | Names are quoted wherever SQL needs it. |
| `SELECT *` and `t.*` in CTEs and subqueries gave no columns. | `*` expands over the tables each body reads, recursively through earlier CTEs, with a depth limit for recursive CTEs. |
| The menu opened where it got in the way, and Enter accepted its first item: after a number, while naming an alias, inside an open quote, in a comment after `;`. | Completion stays quiet in all of those places. Keywords after a table wait for two letters. Fuzzy matches need three. |
| Missing clauses: `JOIN` after an `ON` condition, `SET` after `UPDATE t`, `SELECT` after `(`. | Offered. |
| A CTE body or subquery saw the outer query's tables. | Each is its own query. |
| Keywords read as tables: `IS DISTINCT FROM`, `ON CONFLICT DO UPDATE`, `FOR UPDATE`, `JOIN | WHERE`. | Recognised. |
| `LATERAL`, `ONLY`, table functions like `generate_series(1, 10) g`, and `DELETE … USING`. | All name their tables properly. |
| Accepting mid-word left the rest of the word behind (`customer_idomer_id`). | The whole word is replaced. |
| Over-quoting: `type` became `"type"`; SQLite's mixed-case names were all quoted. | Only reserved words are quoted, plus capitals in Postgres, which folds unquoted names. |
| Keyword case ignored the statement's own style after a space. | Keywords follow the case the statement already uses. |

## Measured

The reviewer found no practical performance problem: a typical query takes about 0.1 ms, and a 922 KB script against 5,000 tables about 11 ms. The only quadratic path is thousands of unclosed parentheses, which is pathological input.

## Known gaps

- `JOIN … USING (|` should offer only the columns both sides share.
- Completion inside a quoted identifier (`ua."us|`).
- Columns inside `INSERT INTO t (|`, and `VALUES` right after it.
- Tables after `CREATE INDEX … ON |`.
- `AND |` inside a join re-offers the condition already written.
- The menu highlights the first letters of a fuzzy match, not the letters that matched.
