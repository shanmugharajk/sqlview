# M1 code review

*Date: 2026-11-27*

## Question

M1 (SQLite end to end) was finished. An independent reviewer, a separate model given only the code, read all of it, looking for correctness bugs, UI-thread costs and design risks for Postgres. What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| A selection left over from the previous result could index past the new rows and crash on ⌘C. | The selection is cleared whenever results change, and reading a row or column that doesn't exist returns NULL instead of panicking. |
| An error's line and column were computed against the editor's current text, which could have changed since the run started, and could slice inside a character. | A run keeps the SQL it submitted and where it started; positions are worked out from those. |
| A failed connection or schema load left the sidebar on "Connecting…". A text file opened as a database "connected" and then failed on the first query. One broken view hid every table. | Failures show in the sidebar. SQLite reads the file header when opening. A view that can't list its columns is shown without them. |
| A cancel that landed between two statements of a script did nothing. Closing a tab left its query running. | A cancel now marks the request, and the script stops at the next statement. Dropping a session cancels its running request. A worker that dies ends its run with an error instead of "Running…" forever. |
| `a=?1` lexed `=?` as one operator. A column named `begin` or `end` inside a trigger could merge statements. | Operators stop where a parameter starts. Trigger bodies open at their first `BEGIN` and close at an `END` that ends the statement. |
| The sidebar was rebuilt, cloning every table's schema, on every frame. The schema reloaded after every query. | The sidebar is its own view and redraws only when its data changes. Its click handlers keep indexes, not copies. The schema reloads only after DDL or a rollback. |
| The highlighter re-checked keywords against a ~200-word list for every token on every paint. | Keywords are found by binary search, without allocating, and each token's style is worked out once per edit. Measured: 0.3 ms to re-lex a 2,400-line script. |
| The memory cap applied per result, so a script of many big queries could exceed it many times over. | The cap applies to the whole run. |
| SQLite's default database name `main` was hard-coded in the UI. | Dialects say how to qualify a name outside their default namespace. |
| Copying a column allocated a string per row. | Copies are written into one string. |

## Decisions

- Out-of-range grid reads return NULL rather than `Option`. The grid can't show "nothing", and a stale index should never crash.
- Rows are capped per run (256 MB) rather than through a bounded channel. The cap is what bounds memory, and it keeps the worker simple.

## Open questions

- Lexing re-runs on the whole text each edit. That's fine up to about 10,000 lines (under 2 ms); incremental lexing is an M8 candidate.
