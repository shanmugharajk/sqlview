# Architecture

*How the code is put together, and why. New here? The [documentation map](../README.md) has a reading order and a glossary of the words used below.*

sqlview is a Cargo workspace. The app crate is the only one that knows about GPUI; everything else is plain Rust that can be tested without a window.

```
crates/
  sqlview/            the macOS app: windows, views, actions, themes (GPUI + gpui-component)
  sqlview-driver/     the driver abstraction: sessions, execution events, values, schema
  sqlview-sqlite/     the SQLite driver (rusqlite, bundled SQLite)
  sqlview-postgres/   the Postgres driver (tokio-postgres, TLS through macOS Security.framework)
  sqlview-sql/        SQL language tools: lexer, statement splitting and classification, completion, formatting
  sqlview-store/      what we remember between launches: connections, tabs, history, schema cache
xtask/                developer tasks: `cargo xtask icon`, `bundle`, `run`, `bench-db`, `release`
assets/brand/         the icon and palette
scripts/              budget checks
docs/                 the user guide, this file, the roadmap, research, the decision log and experiments
```

Dependencies point one way: `sqlview` → `sqlview-{sqlite,postgres}` → `sqlview-driver` → `sqlview-sql`. The UI holds a `Box<dyn Session>` and never names SQLite or Postgres; one small module (`database/drivers.rs`) picks the driver for a connection and is the only app code that names one.

## Finding your way

Each crate is laid out so a reader can guess where a thing lives, and every module opens with a `//!` saying what it holds.

**The app (`crates/sqlview/src`)** is grouped by role; `lib.rs` lists the groups:

| Folder | Holds |
|---|---|
| `shell/` | Startup pieces: actions and key bindings, assets, menus, themes, timing traces |
| `screens/` | What's on screen: the main window (split into tabs, connections, files, hot exit, render), the two kinds of tab (`query_tab`, `table_tab`) and the `results_pane` they share (run, editing, row panel, render), the sidebar (its rows as data in `tree`, drawn by `render`), the home and Postgres screens, the history panel |
| `results/` | A run's rows, the grid (`results_table`: the results held, staging edits, sorting, drawing cells), staged grid edits and their commit, the query that pages a table, export |
| `editor/` | Completion and highlighting for the SQL editor |
| `database/` | Saved connections, the session worker thread, driver choice, the Keychain, the on-disk history and schema cache |
| `files/` | `.sql` files and workspace folders |

A good first thread to follow is a run: `screens/query_tab/mod.rs` (`run_query`) → `screens/results_pane/run.rs`, whose top lists the stages a request passes through (`request` → `start` → `execute`) → `database/session_worker.rs` (`Worker`) → the driver's `execute.rs` → back through `apply` and `finish`.

Two things to know before reading the grid. A row number from the grid (a click, the selection, the row panel) is always the grid's row: `ResultsTable` turns it into the result's row, which differs once a header click sorts a query's rows, and into the staged edits' row, so callers never convert. And a query tab's text is saved two ways: to the store for hot exit (`Document::text_in_store`, `hot_exit.rs`) and to its `.sql` file on ⌘S (`Document::file`, `files.rs`).

**The drivers** share one layout, so learning one teaches the other: `lib.rs` is the `Session` impl, delegating to `connect.rs`, `execute.rs` (the script loop and each statement), `types.rs` (type families and cells), `schema.rs` and `cancel.rs`. Postgres adds `transaction.rs`, `url.rs` and `pgpass.rs`. Row batching they share lives in `sqlview-driver/src/streaming.rs`.

**Completion** (`sqlview-sql/src/complete/`) starts at `complete::complete`. Read [how completion works](completion.md) first: the vocabulary, one keystroke end to end, how the menu is ordered, and how to change a rule safely. The top of `complete/mod.rs` then maps each file to its part.

## The driver abstraction

Everything a dialect knows lives behind the `Session` trait and its data types in `sqlview-driver`:

- **`ConnectionConfig`** says how to connect: a SQLite path, or a Postgres host, port (or Unix socket), user, database, `sslmode`, CA certificate, connect timeout and read-only flag. It never holds a password; the app reads that from the Keychain at connect time.
- **`Session`** is one live database session. It executes SQL, reports whether a transaction is open, loads the schema, and hands out a `CancelHandle`.
- **`Dialect`** (from `sqlview-sql`) covers what the language tools need: how to quote and qualify names, which words are keywords, how to split a script. Statement splitting belongs to the dialect because only it knows about `$tag$` bodies in Postgres or `;` inside SQLite trigger bodies.

The traits are synchronous. Each session runs on its own worker thread (below), so blocking there is fine, and each driver can use its library's natural API.

### Execution is a stream of events

Real SQL doesn't return "a result". A script can return several result sets, command tags ("UPDATE 3"), notices and an error with a position. So executing SQL pushes events to a sink:

```
ResultStarted { columns }   rows are coming for one statement
Rows(batch)                 a batch of rows
StatementDone { summary }   its kind, rows changed, whether it was cut short
Notice(message)             a server notice, such as RAISE NOTICE
```

The caller answers each event with `Continue` or `Stop`. `Stop` on a batch closes that result; `Stop` on `StatementDone` ends the script there. A failing statement ends the script with an error that carries the database's message and, where it gave one, the error's byte position in the submitted SQL.

### Values

Rows travel in compact `RowBatch`es (see [what a million rows cost](../experiments/what-a-million-rows-cost.md)). A cell is null, bool, integer, float, **exact decimal (kept as text, never a float)**, text, bytes, or "other": the server's own text for types we don't interpret (dates, JSON, arrays, ranges, extension types). Each column carries a type family (numeric, text, temporal, boolean, binary, JSON, array, other), so the grid can align and format without knowing the dialect. SQLite values are typed per cell, since a SQLite column can hold mixed types.

Postgres values arrive as text through the simple query protocol, which is exactly how Postgres prints them, for every type. Each statement is also prepared in the same round trip, which gives its columns' exact types ([type spike results](../experiments/every-postgres-type.md)).

## Sessions and threads

**One session per tab, opened lazily** when the tab first runs something. A tab's session state (open transaction, `search_path`, temp tables, `SET ROLE`) belongs to that tab, as it does in psql.

Each session lives on its own worker thread. The app talks to it through a `SessionHandle`, which sends a request over a channel and returns a future that GPUI awaits on the main thread:

- **The UI thread never touches a database.** A slow server cannot freeze a frame.
- **Requests to one session run in order.**
- **Cancel goes around the queue.** A `CancelHandle` calls `sqlite3_interrupt`, or sends a Postgres cancel request, which opens its own network connection, so it runs on a background thread. Every cancel is tied to a request id, so it can never hit the next query by mistake. Connecting can be cancelled too.

**Schema loading uses one shared introspection session per database**, which closes itself when idle, so browsing the schema never waits behind a long query. Some things only the tab's own session can see: temp tables, uncommitted DDL, its `search_path`, and for SQLite, `:memory:` and attached databases. For those, introspection runs on the tab's session.

**Reconnecting:** when a session's connection drops (the laptop slept, the server restarted), the tab says so and reconnects on the next run, never silently mid-transaction.

**Postgres:** `tokio-postgres` runs inside the worker thread on a small single-threaded Tokio runtime. That gives us connect timeouts, cancellation, notices and streaming without buffering. The runtime is created on the first Postgres connection, so SQLite users and startup never pay for it. Transactions are followed from the statements that open and close them, since tokio-postgres doesn't report the server's transaction status.

**Cancelling** marks the request as cancelled and interrupts the running statement. The mark catches a cancel that lands between two statements, where there's nothing to interrupt: the script stops at the next statement. Closing a tab cancels whatever it was running.

## Results

Rows arrive in batches and the grid shows the first batch the moment it lands. Results are held in compact column-oriented blocks, not one allocation per cell.

**Result lifecycle:** *streaming* → *complete*, or *streaming* → *capped* → *closed*. Each run has a memory cap counted in bytes, across all its results, because one wide row can be large. When it's reached, sqlview stops reading, closes the statement (Postgres also gets a cancel, so the server stops sending) and says so. This cap is what bounds memory; the channel to the UI needs no limit of its own. Nothing stays paused holding a cursor, a snapshot or a lock, so the session is immediately free for the next query or a row-edit commit. Fetching more re-runs with a bigger cap; exporting streams the full result straight to disk.

Large values (long text, big `bytea`) are stored in full up to a per-value limit, displayed truncated, and fetched in full on demand.

We never rewrite the user's SQL: no appended `LIMIT`.

**A table's tab is the exception that isn't one:** the query that shows a table is ours, so it reads a page of 1,000 rows, ordered by the key so pages don't shuffle and sought by the key of the row before it (`OFFSET` only where the order isn't the key's), with the user's filter as its `WHERE` and the clicked column as its order (`results/table_query.rs`). Opening a table costs a page however large the table is ([first-use audit](../discussions/first-use-audit.md)).

## Row editing

Row editing works in a **table's tab**, where every column's origin is known. Editing arbitrary query results comes later, once column-origin metadata is in place.

- A row is identified by its primary key, or by `rowid` for SQLite rowid tables. Without one, the view is read-only and says why.
- Edits are staged: changed cells are tinted, new and deleted rows are marked, and the generated SQL can be reviewed before committing. A cell is edited in place, or in the row panel, a form of the whole row beside the grid whose fields hold values of any length; both stage into the same set.
- **Commit** runs every change in one transaction. If the user's session already has a transaction open, the changes go inside a `SAVEPOINT` and the user's transaction stays theirs to commit. Each `UPDATE` and `DELETE` matches the primary key **and the original values of the edited cells**, so it also catches someone else's change since the rows were read. Every statement must affect exactly one row, or everything rolls back and the row is named. Postgres commits set a `lock_timeout`, so a commit can't hang on a lock.

## SQL language tools

`sqlview-sql` works on a forgiving lexer, not a full parser, because the text in an editor is half-written most of the time.

- **Highlighting** comes from the lexer. We skip tree-sitter SQL grammars; one was ~13 MB of parse tables.
- **Statement kinds** (query, data change, schema change, transaction) come from leading keywords, including past `WITH`. The UI uses them to reload the sidebar only after DDL.
- **Completion** answers, at every keystroke, "what can come next here?" It is described in full in [how completion works](completion.md); in short:
  - **Where the cursor is.** It builds the scope around the cursor: the tables, aliases, CTEs and subqueries of the current statement, each query in its own scope. A small grammar (`complete/next`) says which words can come next.
  - **What it suggests.** Names from the schema (tables, columns, the database's own functions), whole joins along foreign keys, the values an enum or `CHECK` allows, tables the script itself creates, and SQLite's catalog.
  - **Joins without declared keys.** Where a database declares no foreign keys, a key is guessed from a column named for a table (`customer_id`), and the menu marks it as a guess. Subqueries, CTEs and views carry the keys of the tables they read, so they join like tables.
  - **What it learns.** Among equally good suggestions, names the connection's successful queries use come first. They're learned from the history on a background thread once the tables have loaded, and forgotten with it.
  - **Why it's fast.** The schema loads in one round trip and is cached, so completion never asks the database anything and works on tables you haven't opened.
  - **How it's checked.** A corpus of cases, much of it written blind, runs on every change (`tests/completion/`).
- **Formatting** runs behind our own `format(sql, dialect)` function. It starts on the `sqlformat` crate; if that falls short on Postgres specifics, we replace it without touching callers.

## Persistence

`sqlview-store` keeps everything under `~/Library/Application Support/sqlview/`:

- **Saved connections** (`connections.json`): every SQLite file opened and Postgres connection made, listed in the sidebar. A connection connects only when you click it, or when a tab on it runs a query ([connections and tabs](../discussions/connections-and-tabs.md)).
- **Open tabs (hot exit).** A small manifest lists the open tabs, each with the connection it's attached to, and each tab's text lives in its own file, so saving one tab never rewrites the others. A tab is saved half a second after you stop typing, and on quit or when the window closes. Tabs come back as Untitled-N with their text and cursor, without connecting. Only query tabs with something in them are kept: an empty Untitled tab and a table's tab are not. Saves are numbered snapshots written one at a time, so a late save never undoes a newer one. Writes go to a temp file of their own, are flushed to disk, then renamed into place.
- **Workspaces.** A workspace is a folder with your saved queries as plain `.sql` files (they work with git and any editor). Connections are saved once, globally, not per workspace.
- **History and the schema cache** each live in a SQLite database of their own, opened on a background thread at launch. The schema cache is keyed by connection and invalidated after DDL, so a reopened tab completes instantly, before it has even connected.
- **One instance at a time:** a lock file stops two copies of sqlview from writing the same files.

Passwords live in the macOS Keychain. Keychain prompts are tied to the app's code signature, so they only stop repeating once releases are signed with a stable identity (see the roadmap).

## Startup

The rule: **nothing runs before the first frame unless it's needed to draw it.** Before the first frame we read the tab manifest and build the window. After it we open the store, connect, load schema caches and so on.

Known costs we keep off the startup path:

- gpui-component scans every installed font unless the theme names its fonts. Our themes always name them, which took its setup from about 190 ms to about 1 ms.
- No syntax grammars to load.
- Keychain access only when connecting, on the worker thread.
- gpui-kit compiles GPUI's shaders at runtime. That's about 1 ms with a warm cache but about 200 ms on the first launch after an install or update. It's on the optimization list.

## Budgets and how they're measured

`scripts/check-budgets.sh` builds the shipping app, runs every measurement and fails if one is over. Each run is a fresh process, measured with a warm cache.

| Budget | Target | How it's measured | Latest |
|---|---|---|---|
| Startup | ≤ 20 ms over an empty AppKit window | `main()` → first frame on screen. Each round launches sqlview and a minimal AppKit + Metal app ([`scripts/startup-floor.swift`](../../scripts/startup-floor.swift)) back to back as app bundles, in alternating order; the budget is the median of the per-round differences, so machine load cancels out ([measuring startup in pairs](../experiments/measuring-startup-in-pairs.md)). Background: [how fast can a Mac window open](../experiments/how-fast-can-a-mac-window-open.md). | **20–22 ms over: at the budget's edge, over it in most runs** (restoring a tab: 30–39 ms, over budget) |
| App size | ≤ 50 MB | The shipping `.app` bundle on disk | 22.0 MB |
| Idle memory | ≤ 60 MB (provisional) | Physical footprint with the welcome screen open, median of 3 launches | 57 MB |
| Idle CPU | ≤ 0.05 s per 10 s | CPU time while the window sits idle, with the pointer outside it (hover redraws are real work), median of 3 launches: one launch swings with whatever else the machine is doing | 0.00 s |
| A large result | ≤ 96 MB | Footprint growth after loading all 1M rows × 5 columns of the benchmark database's `orders` through a real session ([experiment](../experiments/what-a-million-rows-cost.md)) | 80.5 MB |
| Connection ready → usable | ≤ 30 ms | `SQLVIEW_TRACE=connect`: from the session reporting "connected" to the first frame showing its tables, median of 10. The app connects half a second after launch, so this measures connecting in a running app, not launching it. | SQLite 25–30 ms, Postgres 21–29 ms (local; not measured again in the latest run); level with the build before the first-use audit when the two are run alternately ([a symbol that cost a frame](../experiments/a-symbol-that-cost-a-frame.md)) |
| A completion keystroke | ≤ 5 ms | The editor's whole keystroke path (copying its text, completing, building the menu) on a 2,400-line script and a 300-table schema, the slowest of four common spots, median of 50 ([`examples/keystroke_latency.rs`](../../crates/sqlview/examples/keystroke_latency.rs)) | 0.53 ms |

*Latest: 2026-12-01, on an Apple Silicon laptop, on a day when the same build read several milliseconds apart from one batch to the next. Every launch gets an empty store of its own (`SQLVIEW_HOME`), so saved tabs never skew a measurement.*
