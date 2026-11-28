# Priorities after the first hands-on look

*Date: 2026-11-27*

## Question

The owner tried the app for the first time, mid-M2. What did they see, and what changes in the plan?

## What they saw

- **Icons were missing in the real app,** and the Dock showed a generic "exec" icon. The app couldn't be quit once its window was closed.
- **No completion yet.** Completion that understands joins is the feature that sells sqlview, so it can't wait until after tabs and schema browsing.
- **It looked like a beginner's app.** Run needs the green icon people know from IDEs. The dark theme should be sleek, and the type crisp.

## Decisions

- **The bugs are fixed straight away.**
  - The app now registers gpui-component's icons. The offscreen screenshots had registered them, which hid the bug.
  - A macOS menu bar (Quit ⌘Q, File › Open, Connect) is installed just after the first frame, so it costs launch nothing.
  - Closing the only window quits.
  - `cargo xtask run` opens the real `.app` bundle, with its icon, instead of a bare binary.
- **Completion comes next,** before tabs, schema browsing and workspaces.
- **A dedicated design pass follows completion,** instead of waiting for the final polish milestone. It covers the themes, type, toolbar, layout, and side-by-side checks against well-designed apps.

## Learned

Offscreen screenshots aren't the real app. They now go through the same setup code as the app (`sqlview::init`), but asset registration happened outside it. A hands-on look catches what tests don't.
