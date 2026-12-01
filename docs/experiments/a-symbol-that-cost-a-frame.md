# A symbol that cost a frame

*Date: 2026-12-01*

## Why

After the [first-use audit](../discussions/first-use-audit.md) reshaped the tabs and the sidebar, the budget check reported "SQLite ready → usable" at 37 ms, against a budget of 30 and 27 before. Nothing in the new code looked expensive: the sidebar's rows take microseconds to build.

## What we did

1. **Ran the old and the new app back to back**, fifteen times each, alternating, so the machine's mood hit both alike. Old: 26 ms median. New: 35 ms. The difference was real.
2. **Ruled out the suspects one build at a time**: the draggable split between sidebar and tabs, the new menus in the toolbar, icons drawn for the first time. None moved the number.
3. **Marked the frame's phases.** A temporary trace printed the time at each view's render, at the first and last element's prepaint and paint, and when the draw returned. The same marks went into the old code, built in a folder of its own.

## What we found

The frame that first shows a database's tables is also the first frame of its query tab, and it is a long one in both versions: about 20 ms. Its phases:

| Phase | Before | After the audit |
|---|---|---|
| Layout | 2–3 ms | 6–25 ms |
| Prepaint | 9–15 ms | 8–11 ms |

Layout had grown by about 8 ms, and the time went right after the results pane rendered. The pane's empty state had a new message: "Run a query with ⌘↩ to see its rows here." The interface font has no ⌘ or ↩. Measuring that line sent the text system looking for a font that does, once, on the first frame of every launch that opens a tab.

Putting the message in plain words brought the median back to 29 ms. The editor's placeholder carried the same two symbols; in words too, the new app measured 27.7 ms against the old one's 27.4, alternating.

A frame at 20 ms sits on the edge of a display refresh, so a few milliseconds more made many runs wait for the next one. That is why 8 ms of work showed up as 9 ms in the median and far more in the worst runs.

## What we learned

- **A character outside the interface font is not free.** Text that shows on a first frame stays within the font: words, not ⌘ ↩ ⇧ ⌥. Shortcut hints in tooltips and menus are drawn later, by the system or on hover, and cost nothing here.
- **Compare builds back to back.** On the day, the unchanged old build read anywhere from 26 to 32 ms from one batch to the next. Only alternating runs told a regression from the weather.
- **Mark the phases before guessing.** Three plausible suspects were wrong; the phase marks pointed at the line within minutes.

## What's left

- The first frame of a query tab is still about 20 ms, most of it the editor's first prepaint. Halving it would take the connect budget well clear of a refresh boundary.
- The home screen's ⌘O and ⌘N were tested the same way and cost nothing measurable at startup.
