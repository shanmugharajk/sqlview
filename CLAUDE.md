# sqlview

Native macOS client for SQLite and Postgres. Rust + GPUI (gpui-component). The current plan, requirements and progress are in `docs/goals/`.

## Non-negotiables

- Performance and low memory are the product. Treat every millisecond on the startup path and every MB of resident memory as a feature regression. Measure, don't assume; `scripts/check-budgets.sh` enforces the budgets.
- Budgets: app ≤ 50 MB; `main()` → first frame ~20 ms; connecting never blocks the first frame; ≤ 30 ms from connection-ready to usable.
- No dialect details outside the driver crates. The UI speaks only the driver abstraction.

## Code

- Written for humans: obvious names, small functions, no clever tricks. Idiomatic Rust.

## Workflow

- One logical, testable task per commit. One-line conventional commit messages naming that task (`feat: add postgres connection dialog`).
- After substantive research, decisions or direction changes, write `docs/discussions/YYYY-MM-DD-<topic>.md` (question, findings, decisions, open questions, sources) and commit it.
