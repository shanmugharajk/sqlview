# Readability review

*Date: 2026-11-29*

## Question

Can a reader pick any thread (a keystroke, a run, a save, a connect) and follow it from function to function to where the work happens and back, without getting lost? The review looked at how the code is arranged, not at bugs: file size, one job per file, naming, entry points and docs.

## Findings

Within a function the code already read well: every module opened with a `//!`, comments said why, and few functions ran past 60 lines. A run, a hot-exit save and connecting could all be traced without searching. What got in the way was one level up:

- **Files with several jobs.** The main window (1,426 lines) held layout, tabs, hot exit, `.sql` files, workspaces and connections. The query tab (1,361) mixed running with drawing. Completion's `columns.rs` (1,269) both suggested columns and worked out what a name refers to.
- **Names that collide.** `rank.rs` and `ranking.rs`, three different things called "statement", lists of the same name with different contents in `words.rs` and `keywords.rs`, the store's `connection.rs` and `connections.rs`, and two `Snapshot`s.
- **Two drivers laid out differently.** The script loop, opening and cell conversion sat in different files in each, so learning one didn't teach the other. Row batching was written twice.
- **No map.** Completion's methods were spread over seven files with nothing saying which file held what. The app crate had 27 modules in one folder.
- **Long functions.** The Postgres schema loader (234 lines), the session worker's loop (100), and the sidebar's group rendering, which drew its headings in two copies.
- **Docs out of step with the code.** `drivers.rs` said it was the only place that named a driver while two other modules called one, and `architecture.md` still called the store "planned".

## Decisions

- One job per file, and files named so a reader can guess where something lives. The big files became folders (`screens/main_window/`, `screens/query_tab/`), and completion's name resolution moved to `complete/sources.rs`.
- The app crate is grouped by role: `shell`, `screens`, `results`, `editor`, `database`, `files`. `architecture.md` has a "Finding your way" section.
- Both drivers use the same files (`connect`, `execute`, `types`, `schema`, `cancel`), and shared batching lives in `sqlview-driver`'s `streaming.rs`.
- Where a flow crosses several files, the module doc maps it. `complete/mod.rs` traces one keystroke, and `main_window/mod.rs` lists its parts.
- Every change kept behaviour: the tests, the offscreen screen renders and the Postgres integration tests against the dev server all came out the same. The one exception was intended: `danger.rs` now reads tokens through the shared token list, which also fixed a debug-build overflow on a stray `)`.

## Open questions

- `scope.rs` is still about 1,000 lines. It hangs together, but could become `scope/{ctes, sources, context}.rs` if it grows.
- `xtask`'s `build_release` (about 70 lines) could split into sign, DMG and notarize steps if it grows.
