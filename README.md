<p align="center">
  <img src="assets/brand/icon-512.png" width="128" alt="sqlview icon">
</p>

<h1 align="center">sqlview</h1>

<p align="center">A fast, native macOS client for SQLite and Postgres.</p>

---

sqlview aims to be quick to open, light on memory, and still have the features you reach for every day:

- **Completion that understands your SQL:** joins along foreign keys, the values a column allows, CTEs and subqueries, before you've even connected.
- **Saved connections** in a sidebar, each opening to its schemas, tables, views, functions, indexes, triggers and sequences, and their definitions. A tab moves between connections from its toolbar.
- **A tab per table:** a page at a time however large the table, a filter, a click to sort.
- **Tabs that never lose work:** query tabs come back after a restart, and save as plain `.sql` files in a workspace folder.
- **Row editing** with a clear commit step: edit a cell in place or the whole row as a form, review the SQL, then commit it all or none.
- Formatting on a hotkey, query history, CSV and JSON export, and a confirmation before SQL that destroys data.

Built in Rust with [GPUI](https://www.gpui.rs). Early development.

**[Using sqlview](docs/guide/using-sqlview.md)** walks through everything above, with every keyboard shortcut. The rest of the documentation, for people reading or changing the code, starts at [docs/](docs/README.md).

## How it was built

sqlview was written by AI agents. What has been checked, and how, is listed in [How sqlview is verified](docs/design/verification.md): automated tests, offscreen runs of the real app, and an independent review of every milestone. Nobody has yet used it by hand end to end. **Anything beyond that list is use at your own risk**, so keep backups of databases you edit with it.

## Build

```sh
cargo xtask run                    # build and open sqlview.app
cargo xtask run path/to/file.db    # …straight into a SQLite file
cargo xtask run postgres://user@host/db
```

Requires recent stable Rust and Xcode on macOS.

## License

[MIT](LICENSE).
