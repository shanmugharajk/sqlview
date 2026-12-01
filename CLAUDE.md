# sqlview

A native macOS client for SQLite and Postgres, written in Rust with GPUI and gpui-component.

## Docs

`docs/` has one level of category folders, and `docs/README.md` maps them for a newcomer. Every file goes in exactly one, named after its topic (`row-editing.md`, no date prefix). Docs that record a point in time put `*Date: YYYY-MM-DD*` right under the title.

| Folder | Holds |
|---|---|
| `docs/guide/` | How to use sqlview, for the people using it. Changes with every user-visible feature |
| `docs/roadmap/` | Milestones and their status (`milestones.md`) |
| `docs/design/` | How sqlview is built (`architecture.md`) and how it should look and behave |
| `docs/discovery/` | Research into the platform and libraries we build on |
| `docs/discussions/` | The decision log: question, findings, decisions, open questions, sources |
| `docs/experiments/` | Spikes and measurements behind our claims (speed, memory, size), written like a blog post anyone can follow: why, what we did, what we found, what we learned, what's left |

## Principles

- **Speed and memory are the product.** Every millisecond on the startup path and every megabyte of resident memory counts. Measure, don't assume, and don't wave a cost away as platform overhead.
- **Budgets:** app bundle ≤ 50 MB. First frame ≤ 20 ms after an empty AppKit window's. Connecting never blocks the first frame. Connection ready → usable ≤ 30 ms. A completion keystroke ≤ 5 ms. How each is measured is in `docs/design/architecture.md`; `scripts/check-budgets.sh` checks them.
- **Text drawn on a tab's or a window's first frame stays within the interface font:** words, not ⌘ ↩ ⇧. A fallback-font lookup cost a frame once ([why](docs/experiments/a-symbol-that-cost-a-frame.md)).
- **Dialects stay in the drivers.** The UI talks only to the driver abstraction, never to SQLite or Postgres specifics.

## Code

- Write for the human reader: names and structure carry the logic, functions stay small, no clever tricks.
- Idiomatic Rust. `cargo fmt`, `cargo clippy --workspace --all-targets` and `cargo test --workspace` stay clean.

## Workflow

- One logical, testable task per commit, with a one-line conventional commit message that names it (`feat: add postgres connection dialog`).
- After research, a decision, a change of direction or an experiment, write it up in the matching `docs/` folder and commit it. Only what matters, never a raw log.
- The repository is public. Docs never include absolute local paths or machine-specific details.
