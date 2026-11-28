# Foundation decisions

*Date: 2026-11-27*

## Question

Our research into what people need from a database client, the [GPUI startup research](../discovery/gpui-startup.md) and our own [startup measurement](../experiments/how-fast-can-a-mac-window-open.md) are done. What do they change in the [architecture](../design/architecture.md) and the [milestones](../roadmap/milestones.md)?

## Findings that shaped the decisions

- **Time to first frame deserves a budget of its own.** Work done before the first frame is felt on every launch, so we measure it from day one.
- **An empty AppKit window takes ~140 ms on this Mac; bare GPUI takes ~155 ms.** An absolute 20 ms from `main()` is below the platform floor.
- **gpui-component's theme setup lists every installed font (~190 ms)** unless the UI and mono fonts are named explicitly. It's by far the biggest avoidable startup cost.
- **gpui-kit forces GPUI's runtime-compiled shaders.** That's ~1 ms when Metal's shader cache is warm, but ~195 ms on the first launch after an install or update.
- **Completing JOIN … ON from foreign keys** saves the most typing, and it needs the catalog's real keys.
- **Row editing needs a safe way to find the row.** Matching on every column when a table has no primary key can hit more than one row, and an `UPDATE` must never go out without a `WHERE`.
- **Postgres definitions are best taken from the server,** not rebuilt by hand, which gets details wrong, such as function overloads looked up by name only.
- **Staged edits make row editing feel safe:** ⌘S commits, and the generated SQL is visible first.

## Decisions

1. **Startup budget:** our first frame appears ≤ 20 ms after an empty AppKit window's, measured back to back on the same machine. It's stricter than measuring against bare GPUI, because GPUI's own overhead counts against us.
2. **Name both fonts explicitly**, so gpui-component never scans the installed fonts.
3. **Stay on `gpui-kit` for now**, the dependency gpui-component's maintainers recommend. Its runtime-shader cost on first launch after an update is real, and it goes on the optimization list: depending on GPUI directly with a precompiled shader library needs Xcode's separately installed Metal toolchain at build time.
4. **Completion is built on our own tolerant lexer and scope builder,** not regex and not a full parser, because editor text is half-written most of the time. Foreign-key joins come from the catalog, keyed by oid, with composite keys supported.
5. **Formatting starts on the `sqlformat` crate** behind our own `format(sql, dialect)` function. We'll judge its Postgres handling in M3 and replace it if it falls short.
6. **Postgres introspection is lazy.** One name-level catalog query per schema; columns and definitions on demand, then cached. Definitions always come from the server's own `pg_get_*def` functions, keyed by oid. Objects owned by extensions are hidden by default.
7. **Row editing rules:**
   - A row is identified by its primary key, or by `rowid` for SQLite rowid tables. Otherwise the result is read-only, with the reason shown.
   - Edits are staged: changed cells are tinted, ⌘S commits, and the generated SQL can be reviewed before committing.
   - The commit runs in one transaction. Every statement must affect exactly one row, or the whole commit rolls back and names the row.
8. **We never rewrite the user's SQL** (no appended `LIMIT`). Large results stream from a cursor instead.
9. **Hot exit saves while you type,** after a short pause, not only on quit, so a crash never loses work.

## Open questions

- Postgres tables without a primary key: stay read-only, or offer an explicit, warned edit mode based on `ctid`? Read-only for v1.
- Which monospace font: an embedded one (consistent everywhere, adds a few hundred KB) or a system font that skips the scan? To be measured in the app shell.

## Sources

- [GPUI startup](../discovery/gpui-startup.md)
- [How fast can a Mac window open?](../experiments/how-fast-can-a-mac-window-open.md)
