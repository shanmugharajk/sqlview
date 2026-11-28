# Milestones

Each milestone ends with something you can run and try. Budgets ([architecture](../design/architecture.md#budgets-and-how-theyre-measured)) are checked at every milestone, not only at the end. A dedicated optimization pass comes last.

Status: ✅ done · 🚧 in progress · ⬜ not started

## M0 · Foundation 🚧

The skeleton everything else hangs on.

- ✅ Brand: app icon and palette
- ✅ Startup floor measured ([experiment](../experiments/how-fast-can-a-mac-window-open.md))
- ✅ Architecture proposed
- ✅ Research written up in `docs/discovery/`, decisions in `docs/discussions/foundation-decisions.md`
- ⬜ Workspace crates in place, with `sqlview-driver` defining the traits
- ⬜ App shell: one window, light and dark themes that follow the system, fonts named explicitly
- ⬜ Welcome screen: open a SQLite file, connect to Postgres, recent connections and workspaces, a drag-and-drop hint
- ⬜ Startup trace (`SQLVIEW_TRACE=startup`) and `scripts/check-budgets.sh`: startup vs the AppKit floor, bundle size, idle memory
- ⬜ `cargo xtask bundle` builds `sqlview.app` with the icon

## M1 · SQLite end to end ⬜

- SQLite driver: open a file, run SQL, stream results, load schema, cancel
- Connection worker thread and `ConnectionHandle`; "Connecting…" state; never blocks a frame
- Query tab: editor with lexer highlighting, Run (⌘↩) runs the statement under the cursor or the selection
- Results grid: virtualized, streaming, memory-capped; row count and timings
- Sidebar: tables and views with columns
- Drag a `.db` file onto the window to open it

## M2 · Postgres ⬜

- Postgres driver: TLS through Security.framework, password in the Keychain, cancel requests
- Connection dialog: fields or a pasted URL, with a test button
- Local Postgres for development: Docker Compose with a sample schema

## M3 · Tabs that never lose work ⬜

- Untitled-N tabs, VS Code style; hot exit restores text, cursor and connection
- Toolbar: green Run and Format icons; hover shows the action and its hotkey
- Format on a hotkey (⇧⌥F), dialect-aware

## M4 · Schema browser ⬜

- Postgres: schemas, tables, views, materialized views, triggers, functions, indexes, sequences, each with its definition
- SQLite: tables, views, indexes, triggers, with their definitions
- Schema cache on disk, so a reopened tab is usable before it reconnects

## M5 · Completion that understands joins ⬜

- Tables, aliases, CTEs and subqueries in scope; columns per alias
- `JOIN … ON` suggestions from foreign keys, in both directions
- Dialect keywords and functions

## M6 · Workspaces ⬜

- Create a workspace; save queries in it as `.sql` files
- Welcome screen lists recent workspaces and connections

## M7 · Row editing ⬜

- Edit cells, add and delete rows in the grid, with clear pending-change state
- Commit or discard; review the generated SQL before committing
- Rows are identified by primary key; refuse or warn when a row can't be identified

## M8 · Optimization and polish ⬜

- Startup, memory and size pass against the budgets, with experiment write-ups for each claim
- Visual polish pass in both themes
- README states plainly how sqlview was built: by AI agents, verified against a published list of tests that agents and a human ran by hand. Anything beyond that list is use at your own risk.
