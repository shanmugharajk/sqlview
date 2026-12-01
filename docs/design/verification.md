# How sqlview is verified

sqlview was written by AI agents. This page lists what has been checked, and how, so you can judge what to trust. Anything not on it is use at your own risk.

## Checked automatically, on every change

`cargo test --workspace` (218 tests) and `cargo clippy --workspace --all-targets` must pass before a change is committed.

| Area | How it's checked |
|---|---|
| **Completion** | A corpus of 1,439 cases, much of it written blind (by agents that hadn't seen the code) and the rest from probing long, nested SQL, in `crates/sqlview-sql/tests/completion/`; 1,437 pass, and the two that don't are recorded as declined. A fuzz test types awkward text (multibyte characters, unclosed quotes and brackets) at every case's cursor and checks completion never crashes. |
| **SQLite and Postgres drivers** | Tests against real databases: types, cancelling, results cut off by size, transactions, a lost connection, the schema each one loads. The Postgres tests run against a local development server and are skipped without one. |
| **Row editing** | The SQL a commit runs is tested statement by statement; the commit itself runs against real SQLite and Postgres databases, including a stale row (everything rolls back), a commit inside the user's own transaction, typed keys in untyped SQLite columns, JSON columns, and backslashes with `standard_conforming_strings` off. |
| **Destructive-statement detection** | Tests of what counts as destroying data and what doesn't, including CTEs, `EXPLAIN ANALYZE`, quoted names and SQL that only looks dangerous. |
| **Hot exit, files and the store** | Racing saves, a corrupt manifest, closing the window right after typing, a file changed by another program, symlinks, read-only files. |
| **The app's screens** | `crates/sqlview/tests/screens.rs` drives the real app offscreen (keystrokes, clicks, right-clicks) through 36 screens in both themes: opening a database, a table's tab and its filter, running queries, completion, the confirmation, history, tabs, a second connection, the home screen, hot exit, workspaces, `.sql` files, editing in the grid and in the row panel, and committing. Each flow asserts what it can (the database's contents after a commit, a file's contents after a save), and the screenshots are looked at. |
| **Speed and memory** | `scripts/check-budgets.sh` measures startup, app size, idle memory and CPU, connecting, a million-row result and a completion keystroke against the [budgets](architecture.md#budgets-and-how-theyre-measured). |

Every milestone also got an independent review by a separate model, which read the code and probed it against real files and databases; its findings and the fixes are in `docs/discussions/m*-code-review.md`.

## Not yet checked by a person

No one has yet used sqlview by hand end to end. In particular, nothing here has been tried on:

- Large real-world Postgres databases, or Postgres versions other than the development server's.
- macOS versions other than the one it's built on, displays other than the built-in one, or accessibility tools.
- Keychain prompts, the save and open panels, and dragging files in, which the offscreen tests can't drive.

## Known gaps

- Startup sits at its 20 ms budget's edge, up to 2 ms over it in most runs, and 10–19 ms over when a saved tab is restored ([measuring startup in pairs](../experiments/measuring-startup-in-pairs.md)). Connecting to SQLite is at its budget's edge too, over it in some runs ([a symbol that cost a frame](../experiments/a-symbol-that-cost-a-frame.md)).
- In the suggestions menu only Return accepts a suggestion; Tab doesn't.
- Suggestions that learn from use, asking for the menu with Control-Space or Option-Escape, and writing out a `*` are covered by the completion corpus and unit tests, but the keys themselves haven't been pressed in the running app.
- Temporary tables and attached databases made in a tab don't appear in its tree or completion.
- Binary values can't be edited. Multi-line values are edited in the row panel, not in the grid's cells.
- A table sorted by a column other than its key pages with `OFFSET`, which slows far into a very large table.
