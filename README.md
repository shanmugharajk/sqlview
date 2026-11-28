<p align="center">
  <img src="assets/brand/icon-512.png" width="128" alt="sqlview icon">
</p>

<h1 align="center">sqlview</h1>

<p align="center">A fast, native macOS client for SQLite and Postgres.</p>

---

sqlview aims to be quick to open, light on memory, and still have the features you reach for every day: completion that understands joins, formatting on a hotkey, workspaces and saved queries, row editing with a clear commit step, and full Postgres schema browsing.

Built in Rust with [GPUI](https://www.gpui.rs). Early development.

## Build

```sh
cargo xtask run                    # build and open sqlview.app
cargo xtask run path/to/file.db    # …straight into a SQLite file
cargo xtask run postgres://user@host/db
```

Requires recent stable Rust and Xcode on macOS.

## License

[MIT](LICENSE).
