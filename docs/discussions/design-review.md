# Design review

*Date: 2026-11-28*

## Question

After the first hands-on look, sqlview read as "a hello-world-level app with no polish", and the dark theme as not crisp. An independent reviewer (a separate model, given only screenshots of every screen in both themes and the theme file) compared it with Mac apps known for their polish. What made it look unpolished, and what did we change?

## Findings

Nothing was broken, but nothing was designed:

- **Two text colours for everything.** Names, columns, data and code were all the same near-white, which also makes light-on-dark text bloom. That's much of the "not crisp" feeling.
- **Flat, neutral surfaces.** Grey-black backgrounds unrelated to the brand's ink, borders and row lines so close to the background they read as banding, no elevation.
- **The brand was absent.** Only its blue was used. The mark, teal and violet appeared nowhere, and the welcome screen's identity was the word "sqlview".
- **The grid looked like terminal output.** Monospace in every cell, an empty strip of click targets at its left, an italic NULL.
- **The main action looked like a decoration.** Run was a bare 12-point triangle.

## Changes

| Finding | Change |
|---|---|
| Two text colours | Four levels: titles and selection, body and data, secondary labels, tertiary (types, line numbers, NULL). Body text dropped to a softer `#C5C9D6` in dark. |
| Flat neutral surfaces | Five surfaces tinted toward the brand's ink (`#0B0D17` to `#232840`), hairlines as translucent white so they hold on every surface, no zebra striping. |
| Brand absent | The mark on the welcome screen. Teal for run, success and primary keys; violet for foreign keys. |
| Grid as terminal output | Cells in the system font at 12 points with tabular digits; monospace kept for JSON, binary and arrays. NULL upright, small and quiet. A 28-point header. The empty strip removed. |
| Run as decoration | A labelled Run button; the connection is a pill with a live dot (amber when read-only). |
| Badges meant nothing | PK teal, FK violet, so colour carries the meaning; types in a small muted monospace. |
| Welcome clutter | The empty "Recent" section and the dashed drop box became one quiet line. |

Every budget still passes, with startup about 10 ms over an empty AppKit window. The mark is a 12 KB PNG decoded once.

## Still open

From the same review, in rough order of impact:

- The error state: an inline block with a jump to the line, and a wavy underline in the editor.
- The completion menu: kind icons, matched letters highlighted, elevation.
- The sidebar: a filter field, indent guides, schemas as collapsible parents instead of `SALES · TABLES` headings.
- Result tabs, the status line (timings as the readable part), the connect screen as a sheet.
- A gradient line under the toolbar while a query runs.
