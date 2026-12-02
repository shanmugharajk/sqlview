# Milestones

Each milestone ends with something you can run and try. Order follows what matters most to people using sqlview: after the first hands-on look, completion moved up (it's the feature that sells sqlview), followed by a dedicated design pass ([why](../discussions/priorities-after-first-look.md)). Budgets ([architecture](../design/architecture.md#budgets-and-how-theyre-measured)) are checked at every milestone, not only at the end, and every milestone ends with an independent code review.

Status: ✅ done · 🚧 in progress · ⬜ not started

## M0 · Foundation ✅

- ✅ Brand: app icon and palette
- ✅ Startup floor measured ([experiment](../experiments/how-fast-can-a-mac-window-open.md))
- ✅ Research in `docs/discovery/`, decisions in [foundation decisions](../discussions/foundation-decisions.md)
- ✅ Architecture, revised after an independent review ([review](../discussions/architecture-review.md))
- ✅ App shell: one window, light and dark themes that follow the system, fonts named so nothing scans the font list
- ✅ Welcome screen: open a SQLite file, connect to Postgres, a place for recents, a drag-and-drop hint
- ✅ Startup trace (`SQLVIEW_TRACE=startup`) and `scripts/check-budgets.sh`: startup against the AppKit floor, app size, idle memory and CPU
- ✅ `cargo xtask bundle` builds `sqlview.app` with the icon
- ✅ Offscreen screenshots of every screen in both themes (`cargo test -p sqlview --test screens`)

## M1 · SQLite end to end ✅

- ✅ `sqlview-driver`: the traits, execution events, values and schema types
- ✅ SQLite driver: open a file, run SQL, stream results, load schema, cancel
- ✅ Session worker thread and `SessionHandle`; a "Connecting…" state that never blocks a frame
- ✅ Query editor with lexer highlighting; ⌘↩ runs the statement under the cursor or the selection
- ✅ Results: virtualized grid, byte-capped, with row count and timings; several result sets; errors shown with their line and column
- ✅ Copy a cell, a row or a column
- ✅ Sidebar: tables and views with their columns and keys; clicking one shows its rows
- ✅ Open with ⌘O, by dropping a file on the window, or `sqlview file.db`
- ✅ Memory budget for a 1M-row result ([experiment](../experiments/what-a-million-rows-cost.md))
- ✅ Independent code review of M1, and fixes ([review](../discussions/m1-code-review.md))

## M2 · Postgres ✅

- ✅ Type spike: every built-in type shows as Postgres prints it ([experiment](../experiments/every-postgres-type.md))
- ✅ Postgres driver on tokio-postgres: TLS through Security.framework, every `sslmode`, a CA certificate, cancel, notices, read-only sessions
- ✅ Passwords from the Keychain, or `~/.pgpass`
- ✅ Connection screen: fields or a pasted URL, with a Test button; `sqlview postgres://…` from the terminal
- ✅ Reconnect after a dropped connection, saying so when a transaction was lost
- ✅ Local Postgres for development: Docker Compose with a sample schema (`dev/`)
- ✅ The connection-ready → usable budget, for SQLite and Postgres
- ✅ Independent code review of M2, and fixes ([review](../discussions/m2-code-review.md))

## Completion that understands joins (was M5) ✅

- ✅ Tables, aliases, CTEs and subqueries in scope; columns per alias, in table order
- ✅ `JOIN …` suggests whole `table alias ON …` clauses from foreign keys, both directions; `ON` suggests the conditions; composite keys
- ✅ Shared column names are offered qualified; fuzzy matching (`ordln` → `order_lines`); keywords follow your case
- ✅ Nothing inside strings or comments
- ✅ Measured: 0.08 ms per keystroke on a typical script, 0.5 ms on 2,400 lines (`cargo run --release -p sqlview-sql --example lex_speed`)
- ✅ Independent review of completion, and fixes ([review](../discussions/completion-review.md))

## Completion, the flagship 🚧

The feature sqlview has to win on, measured by blind reviewers ([how](../experiments/testing-completion-blind.md), [rulings](../discussions/completion-rulings.md)).

- ✅ A published case corpus with a scorecard (`cargo test -p sqlview-sql --test corpus -- --nocapture`); known gaps stay in it, marked
- ✅ Two blind rounds on coverage: Postgres 206 → 327 of 327, SQLite 199 → 336 of 337
- ✅ What comes next: keywords after a finished clause, `CASE`, windows, `INSERT … ON CONFLICT`, DDL, `PRAGMA`, triggers
- ✅ Each query in its own scope: subqueries, CTE bodies, both sides of a `UNION`, trigger body statements
- ✅ Joins the way people write them, through subqueries, CTEs (recursive too) and views
- ✅ Values an enum or `CHECK` allows, in every comparison and `VALUES` row
- ✅ The database's own functions with their signatures; tables a script creates; SQLite's catalog
- ✅ A third blind round on ranking quality: 145 → 218 of 220
- ✅ A completion keystroke measured end to end, with a budget: 0.72 ms on a 2,400-line script (≤ 5 ms)
- ✅ Independent code review: crashes, stalls and misreadings fixed ([review](../discussions/completion-code-review.md))
- ✅ One shared token reader across the engine, each text lexed once per keystroke (refactor, no behaviour change; a keystroke 0.65 → 0.40 ms)
- ✅ Names you run queries with rank first among equals, learned from the connection's history in the background and forgotten with it
- ✅ Joins on databases that declare no foreign keys, from keys guessed by column name (`customer_id` → `customers`), always behind declared ones
- ✅ A select list's `*` written out as its columns, on Control-Space (Edit › Show Suggestions)
- ✅ Built-in functions show their arguments, as the database's own do; one that takes none is written whole (`now()`)
- ✅ A reference column two tables share (`tenant_id`) offered as a join condition, behind every key; views, CTEs and subqueries guessed from like tables; key hints (`SET`'s keys last) follow guessed keys too
- ✅ The columns `SET` assigns ranked by use; Option-Escape asks for suggestions as Control-Space does; Tab accepts the highlighted suggestion as Return does; SQLite's built-in signatures checked against the bundled SQLite

## Design pass ✅

- ✅ A sleek dark theme and an equally good light one: surfaces tinted toward the brand's ink, a four-level text hierarchy, hairlines that hold on every surface
- ✅ Crisp type: whole-number sizes, the grid in the system font with tabular digits
- ✅ Toolbar: a labelled Run button in the brand's teal, Format with its hotkey on hover, the connection as a pill with a live dot
- ✅ A resizable split between editor and results; denser grid rows; one surface for editor and gutter
- ✅ Icons that read as a database tool; PK and FK badges in the brand's teal and violet
- ✅ Errors as an inline message with where they happened; timings as the readable part of the status line; the mark on the welcome screen
- ✅ Checked against the apps people call sleek by an independent reviewer ([review](../discussions/design-review.md)). The sidebar's filter and schema tree move to M4, the rest of the polish to M8.

## M3 · Tabs that never lose work ✅

- ✅ `sqlview-store`: tab manifest, per-tab files, the history database, one copy of sqlview at a time
- ✅ Untitled-N tabs, VS Code style (⌘T, ⌘W, ⌃Tab); hot exit restores text, cursor and connection, and a restored tab connects only once it's shown
- ✅ Query history per connection: ⌘Y lists each query once, latest first, with how it went; filter it, click to put it back in the editor
- ✅ Format on ⇧⌥F, dialect-aware
- ✅ A transaction indicator when the tab's session has a transaction open
- ✅ Confirm destructive statements (`DROP`, `TRUNCATE`, `DELETE` or `UPDATE` without `WHERE`) before they run: Run, or ⌘↩ again
- ✅ Export a result to CSV or JSON, streamed to disk in the background; the file appears only when complete
- ✅ Independent review, and its fixes ([m3-code-review](../discussions/m3-code-review.md)); ⌘⇧T reopens closed tabs
- Startup when restoring a tab was ~25 ms over the empty window, because every restored tab connected: resolved by M4's model, where tabs are files and connecting waits for the user ([connections and tabs](../discussions/connections-and-tabs.md))

## M4 · Connections and schema browser ✅

Tabs are files, connections live in a tree ([connections and tabs](../discussions/connections-and-tabs.md)).

- ✅ Saved connections in the store; every SQLite file opened and Postgres connection made is saved
- ✅ The left sidebar lists saved connections; clicking one connects it and expands its schema
- ✅ Tabs are files attached to a connection; a restored tab is text, with no connection
- ✅ Running in a tab whose connection isn't open: SQLite opens silently, Postgres asks ("Connect and run?")
- ✅ One session per tab, opened on its first run
- ✅ The welcome screen only when there are no saved connections
- ✅ Remove a saved connection (context menu); its tabs close, and ⌘⇧T brings them back with it
- ✅ Startup restoring tabs costs ~2 ms more than from an empty store (40 interleaved runs), as text with nothing connecting. Drawing the tab a frame later was tried and rejected: the tab appeared ~75 ms later
- ✅ Postgres: schemas, tables, views, materialized views, triggers, functions, indexes, sequences, each with its definition from the server's `pg_get_*def` functions, still in one round trip
- ✅ SQLite: tables, views, indexes, triggers, with their definitions; a click (or Show Definition on a table) opens one in a tab
- ✅ Filter the tree by name; extension-owned objects are left out
- ✅ Independent review, and its fixes ([m4-code-review](../discussions/m4-code-review.md))
- ✅ Schema cache on disk, so a reopened tab completes before it connects

## M6 · Workspaces ✅

A workspace is a folder of `.sql` files; connections stay global ([connections and tabs](../discussions/connections-and-tabs.md#workspaces)).

- ✅ Save a tab as a `.sql` file (⌘S, ⌘⇧S), with a dot while it has unsaved changes, which still survive quitting; ⌘O or a drop opens `.sql` files in tabs
- ✅ Open a folder as the workspace (⌘⇧O, or `sqlview <folder>`): its `.sql` files in the sidebar, remembered across restarts, Save As defaults into it
- ✅ The welcome screen's job (getting back to recent work) is done by the sidebar, which always lists the saved connections, and by the restored workspace and tabs
- ✅ Independent review, and its fixes ([m6-code-review](../discussions/m6-code-review.md))

## M7 · Row editing ✅

- ✅ Edit cells, add and delete rows in the table data view (a table opened from the sidebar), with clear pending-change state: changed cells amber, new rows green, deleted rows struck through; a table with no key stays read-only and says why
- ✅ ⌘S in the grid commits, after the generated SQL can be reviewed; Discard throws the changes away; the table reloads after a commit
- ✅ Commit rules from the [architecture](../design/architecture.md#row-editing): primary key or `rowid`, original values in the `WHERE`, one row per statement, savepoints inside the user's transaction (tested against real SQLite and Postgres databases)
- ✅ Independent review, and its fixes ([m7-code-review](../discussions/m7-code-review.md)): typed values, the right cell, nothing staged by accident or dropped silently

## M8 · Optimization and polish ✅

- ✅ Make the startup check steady: it's judged on per-round differences now, and two runs agree within 1 ms ([measuring startup in pairs](../experiments/measuring-startup-in-pairs.md))
- Startup is ~5 ms over budget, accepted for now (2026-11-28): the cost is in GPUI's own startup, not ours. Revisit after the product is in daily use, starting with a discussion with GPUI's maintainers rather than a fork ([measuring startup in pairs](../experiments/measuring-startup-in-pairs.md))
- Startup, memory and size pass against the budgets, with an experiment write-up for each claim. Findings so far: window tabbing isn't a cost (GPUI already turns it off); the keyboard-layout lookup is in GPUI's core; precompiled shaders (~200 ms off the first launch after an update) are switched off by gpui-kit, which enables runtime shader compilation unconditionally. All three need GPUI or gpui-kit changed, upstream or in a fork
- ✅ Visual polish in both themes: a second independent review of every screen, fixed but for two small open notes ([design review](../discussions/design-review.md#second-pass))
- ✅ README states plainly how sqlview was built: by AI agents, verified against a published list ([verification](../design/verification.md)). Anything beyond that list is use at your own risk. Checking it by hand is for a person, and the list says it hasn't happened yet
- ✅ Independent review, and its fixes ([m8-code-review](../discussions/m8-code-review.md))

## Beta readiness ✅

Used as a newcomer would, and reshaped where that hurt ([first-use audit](../discussions/first-use-audit.md)).

- ✅ A table opens in a tab of its own: a page at a time, a `WHERE` filter, a click on a column to sort, edits in place
- ✅ One results pane under both kinds of tab: the session, the run, the grid and its edits
- ✅ The row panel: a row as a form beside the grid, for long and multi-line values, staging edits with the grid's
- ✅ A sidebar drawn a screenful at a time, with a row per schema, a + to add a connection, and a menu on each: new query, disconnect, refresh, edit, remove
- ✅ A tab's connection is a menu; clicking a connection no longer makes a tab
- ✅ A home screen whenever no tab is open, listing the saved connections
- ✅ History entries can be removed, and the history cleared
- ✅ Run the whole script (⌘⇧↩); Commit and Rollback buttons while a transaction is open
- ✅ A full menu bar (Edit, Query, View), a sidebar that resizes and hides (⌘B), a tab strip that scrolls, notices for window-level messages
- ✅ A regression the reshaping brought (8 ms on a new tab's first frame) found and removed ([a symbol that cost a frame](../experiments/a-symbol-that-cost-a-frame.md))
- ✅ Tables page by key, count rows on request; query results sort by a click; connections can be named
- ✅ The completion engine rebuilt on three ideas it grew up without: every rule reads tokens, one model of where the cursor is, one sort key made of named reasons ([how completion works](../design/completion.md))
- ✅ Completion on complex SQL: definitions, `MERGE`, `COPY`, settings and grants, function bodies, statements behind `WITH` and `EXPLAIN`, blank-line-separated statements; the corpus grew from 995 to 1,373 cases

## M9 · Release 🚧

- 🚧 Developer ID signing and notarization, which also stops repeated Keychain prompts: `cargo xtask release` signs, builds the DMG and notarizes ([releasing](../design/releasing.md)); waiting on a Developer ID certificate
- ✅ CI: formatting, clippy and tests on every push (`.github/workflows/ci.yml`); the screenshot test and the budget checks stay local, needing a GPU and a quiet machine
- Release builds published on GitHub: attach the notarized DMG to a release, once the repository is pushed

## Later

- Temporary tables and attached databases made in a tab, in its tree and completion ([M4 review](../discussions/m4-code-review.md))

Deliberately out of v1, so they don't creep in: SSH tunnels, editing arbitrary query results, editing Postgres tables without a primary key (`ctid`), CTE column inference and nested subquery scopes in completion, a command palette.
