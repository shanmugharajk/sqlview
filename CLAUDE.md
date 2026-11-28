# sqlview

A native macOS client for SQLite and Postgres, written in Rust with GPUI and gpui-component.

- Plan and milestone status: [docs/roadmap.md](docs/roadmap.md)
- Architecture: [docs/architecture.md](docs/architecture.md)
- Decision log: [docs/discussions/](docs/discussions/)

## Principles

- **Speed and memory are the product.** Every millisecond on the startup path and every megabyte of resident memory counts. Measure, don't assume, and don't wave a cost away as platform overhead.
- **Budgets:** app bundle ≤ 50 MB. `main()` → first frame ≈ 20 ms. Connecting never blocks the first frame. Connection ready → usable ≤ 30 ms. How each is measured is in the architecture doc; `scripts/check-budgets.sh` checks them.
- **Dialects stay in the drivers.** The UI talks only to the driver abstraction, never to SQLite or Postgres specifics.

## Code

- Write for the human reader: names and structure carry the logic, functions stay small, no clever tricks.
- Idiomatic Rust. `cargo clippy --workspace --all-targets` and `cargo test --workspace` stay clean.

## Workflow

- One logical, testable task per commit, with a one-line conventional commit message that names it (`feat: add postgres connection dialog`).
- After substantive research, a decision or a change of direction, write `docs/discussions/YYYY-MM-DD-<topic>.md` (question, findings, decisions, open questions, sources) and commit it.
- Experiments and the claims we make (speed, memory, size) get a short write-up in `docs/notes/`, written like a blog post anyone can follow: why we tried it, what we did, what we found, what we learned and what's left. Only what matters, never a raw log.
- The repository is public. Docs never include absolute local paths or machine-specific details.
