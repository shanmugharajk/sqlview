# Architecture review

*Date: 2026-11-27*

## Question

Before the driver traits are written, an independent reviewer (a separate model, given only the docs) checked the architecture, the milestones and the decisions behind them. What did it find, and what changed?

## Findings and what we did

| Finding | Change |
|---|---|
| A paused result holds a cursor, a snapshot or a lock, which conflicts with running the next query or a commit on the same session. | Results are never paused. Past the memory cap the statement is closed and the UI says so. |
| "A query returns one result" doesn't fit real SQL: scripts, command tags, notices, error positions. | Execution is a stream of events with back-pressure. Statement splitting belongs to the dialect. |
| A row-edit commit could commit the user's own open transaction, or hang on its locks. | Commits use a savepoint inside an open transaction, set a lock timeout, and match original values to catch concurrent changes. |
| Type mapping was underspecified, and numeric as float is a correctness bug. | Exact decimals stay text. Unknown types fall back to the server's text form. A type spike opens M2. |
| Session topology was ambiguous. | One session per tab, opened lazily, plus one shared introspection session per database that closes when idle. |
| The sync `postgres` crate hides its own runtime and gives less control. | tokio-postgres on a single-threaded runtime inside the worker, created on first use. |
| Persistence was undecided between JSON files and SQLite. | A manifest plus one file per tab, flushed before rename. History and the schema cache go in SQLite, opened after the first frame. A lock file guards against two instances. |
| The startup budget might be infeasible in M0. | The M0 shell measured 12.7 ms over the floor, within the 20 ms budget. |
| Memory, the headline claim, had no number. | Idle budget 60 MB (measured 51 MB); a large-result budget is set in M1. |
| Missing from the milestones: history, read-only mode, destructive-statement confirmation, a transaction indicator, error positions, copy and export, signing and release. | Added. SSH and the other deferrals are listed explicitly under "Later". |
| Row editing assumed a table data view no milestone had. | The table data view is in M1; row editing in M7 builds on it. |
| ⌘S meant both "commit edits" and "save query". | It depends on focus: the editor saves, the grid commits. |
| Docs described planned code in the present tense, and the README overclaimed. | The architecture marks what's planned. The README states goals, not results. |

## Decisions

- Format is ⇧⌥F, the shortcut developers already know from VS Code.
- The "built by AI agents" README statement stays in M8, by the owner's choice: the README gets written once the product and its tests exist.

## Open questions

- Postgres type decoding: binary decoders for common types with a text fallback, or text format throughout? Settled by the M2 spike.
