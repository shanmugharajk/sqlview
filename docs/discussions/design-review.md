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

## Second pass

*2026-11-28, after M7.*

An independent reviewer went through all 29 screens in both themes again, now with saved connections, tabs as files, workspaces, the schema browser and grid editing. Fixed:

- **The dark completion menu showed no selected row:** menus fill it with the theme's accent, which in the dark theme was the popover's own background. The accent is now a step lighter.
- **Tabs:** the connection's name only shows when tabs are on different connections; the unsaved dot sits in the close button's place, as editors do; the empty title strip on the welcome screen has no line under it.
- **One status dot:** the toolbar's dot shows the connection's state, the same as the sidebar's.
- **The results area** no longer repeats "Done in 19 ms" from the status line; it shows what changed, or the hint.
- **The grid's edit bar** uses one button style (bordered, with Commit filled), sentence case, and hides "Add row" while reviewing the SQL. The whole-grid focus ring, which read as a stray blue line, is off.
- **Smaller:** the Files heading is aligned and keeps the folder's own name; the error card's icon sits on its title's line and its corners match the other controls; Export CSV and Export JSON are spaced apart; the destructive confirmation says "Run anyway".

Then: every sidebar group has the same header (chevron, label, count), with Tables and Views open to begin with, and the Filter field is a soft fill with no border.

Still open from this pass: the SQL review in colour, and the context menu's placement (gpui-component's).
