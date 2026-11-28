# Architecture

sqlview is a Cargo workspace. The app crate is the only one that knows about GPUI; everything else is plain Rust that can be tested without a window.

```
crates/
  sqlview/            the macOS app: windows, views, actions, themes (GPUI + gpui-component)
  sqlview-driver/     the driver abstraction: connections, queries, values, schema, row edits
  sqlview-sqlite/     the SQLite driver (rusqlite, bundled SQLite)
  sqlview-postgres/   the Postgres driver (postgres crate, TLS through macOS Security.framework)
  sqlview-sql/        SQL language tools: lexer, highlighting, scope analysis, completion, formatting
  sqlview-store/      what we remember between launches: workspaces, saved queries, open tabs, recents
xtask/                developer tasks (`cargo xtask icon`, `cargo xtask bundle`)
assets/brand/         the icon and palette
scripts/              budget checks
docs/                 this file, the roadmap, the decision log and notes
```

Dependencies point one way: `sqlview` → `sqlview-{sqlite,postgres,sql,store}` → `sqlview-driver`. The UI receives a `Box<dyn Driver>` and never names SQLite or Postgres.

## The driver abstraction

Everything a dialect knows lives behind three traits in `sqlview-driver`:

- **`Driver`** opens a `Connection` from a `ConnectionConfig` (a SQLite path, or Postgres host, port, user and database). It also describes the dialect: its name, how to quote an identifier, its keywords and functions, and what it can do (schemas, materialized views, sequences, and so on).
- **`Connection`** runs SQL and returns a `QueryResult`: columns, then rows arriving in batches. It loads a `Schema` snapshot. It applies a `RowEditBatch`. It hands out a `CancelHandle` that works from any thread.
- **`Schema`** is plain data: namespaces, then tables, views, materialized views, functions, triggers, indexes and sequences, each with columns, keys and foreign keys. Its definitions are fetched on demand as source text.

Values cross the boundary as a small `Value` enum (null, integer, float, text, bytes, and so on) plus the column's declared type name. The grid formats them; it never interprets dialect types.

The traits are synchronous and blocking. That keeps each driver simple and lets it use its library's natural API, with no async runtime in the driver code.

## The connection model: one thread per connection

Each open connection lives on its own worker thread. The app talks to it through a `ConnectionHandle`, which sends a request over a channel and gets back a future that GPUI awaits on the main thread. So:

- **The UI thread never touches a database.** A slow server cannot freeze a frame.
- **Requests to one connection run in order.** This matches how a database session behaves anyway: a transaction, `SET search_path`, temp tables.
- **Cancel goes around the queue.** `CancelHandle` calls `sqlite3_interrupt` or sends a Postgres cancel request directly, so Esc works even while a query is running.
- **Schema loading uses a second connection,** so introspection never waits behind a long query.

Connecting starts after the first frame. The tab shows "Connecting…" right away, and the editor, saved queries and completion work while it connects (see the schema cache below).

## Results

Rows stream in batches. The grid shows the first batch the moment it arrives, while the rest keeps loading on the worker. Results are held in compact column-oriented blocks, not as one allocation per cell. Each result has a memory cap; past it, loading pauses and the status bar offers "load more". Long text and blobs are kept in full but displayed truncated.

## SQL language tools

`sqlview-sql` works on a forgiving lexer, not a full parser, because the text in an editor is half-written most of the time.

- **Highlighting** comes from the lexer. We skip a tree-sitter SQL grammar: one of them was ~13 MB of parse tables, more than a quarter of our size budget.
- **Completion** builds the scope around the cursor: the tables, aliases, CTEs and subqueries in the current statement. It suggests columns per alias and `JOIN … ON` conditions from foreign keys, using the schema snapshot.
- **Formatting** runs behind our own `format(sql, dialect)` function. It starts on the `sqlformat` crate (MIT/Apache-2.0); if that falls short on dialect details, we replace it without touching callers.

The dialect comes from the driver's description, so this crate never depends on a driver.

## Persistence

`sqlview-store` keeps everything under `~/Library/Application Support/sqlview/`:

- **Open tabs (hot exit).** Every tab, including Untitled ones, is saved a moment after you stop typing, and on quit. On launch they come back with their text, cursor and connection. Nothing ever forces a save.
- **Workspaces.** A workspace is a named set of connections and saved queries. Saved queries are plain `.sql` files in the workspace's folder, so they work with git and any editor. The workspace's own settings sit next to them in a small JSON file.
- **Recents** feed the welcome screen.
- **Schema cache.** The last schema snapshot for each connection is saved, so completion works the instant a tab reopens, before the connection is even back.

Passwords never touch these files. They live in the macOS Keychain.

Writes are atomic (write a temp file, then rename), so a crash never leaves a half-written file.

## Startup

The rule: **nothing runs before the first frame unless it's needed to draw it.** Before the first frame we read one small file (the open tabs) and build the window. After it we connect, load schema caches, warm fonts, and so on.

Known costs to keep off the startup path:

- gpui-component checks every installed font unless the theme names its fonts explicitly. We always name them.
- We don't load syntax-highlighting grammars.
- Keychain access happens only when connecting, on the worker thread.

## Budgets and how they're measured

| Budget | Target | Measured by |
|---|---|---|
| App size | ≤ 50 MB | Size of the release `.app` bundle on disk |
| Startup | First frame ≤ 20 ms after an empty AppKit window's | `main()` → first frame presented, median of 10 runs. The app and a minimal AppKit + Metal window run back to back, so the platform's own launch cost cancels out. Background: [how fast can a Mac window open](../experiments/2026-11-27-how-fast-can-a-mac-window-open.md). |
| Connection ready → usable | ≤ 30 ms | From the driver reporting "connected" to the tab's schema, completion and Run button being live, traced in-process against a SQLite file |
| Idle memory | measured in the first milestone, then fixed as a budget | Physical footprint (`footprint`) with the welcome screen open |

`scripts/check-budgets.sh` builds the release app, runs each measurement and fails if one is over.
