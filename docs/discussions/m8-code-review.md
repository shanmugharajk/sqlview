# M8 code review

*Date: 2026-11-28*

## Question

M8 changed how startup is measured, moved the schema cache to its own database and polished the interface across the board. An independent reviewer read it and probed the budget script's edge cases. What did it find, and what did we change?

## Findings and fixes

| Finding | Fix |
|---|---|
| **A launch that drew no frame passed the startup budget.** An empty measurement became "minus the window's time", and the budget check read an empty value as within. | Every measurement must be a number, or the script stops and says which round failed; the budget check treats anything else as over. |
| **The median of an even count was its lower middle value**, slightly in our favour. | It's the mean of the two middle values. |
| **A statement that returned nothing looked like nothing ran**, after the polish replaced "Done" with the idle hint. | It says "Done · nothing returned"; what changed, when something did, as before. |
| **The toolbar's dot stayed green when the tab's own session failed** to connect, because it now follows the connection. | A tab whose session failed shows red. The dot also starts from the connection's real state, so a new tab doesn't redraw for nothing. |
| **The tab strip compared every tab with every other on each frame.** | Whether all tabs share one connection is worked out once per frame. |
| **Clicking a group header while filtering flipped it invisibly**, so Tables came back collapsed once the filter cleared. | Headers ignore clicks while a filter has every group open. |
| **The old schema cache stayed in the history database**, and neither database waited when another copy of sqlview held it. | The old table is dropped; both databases wait up to two seconds for the file. |
| **Add row worked from its shortcut while the SQL review was showing**, editing a row out of sight. | It's ignored then. |

## Decisions

- **Startup stays about 5 ms over its budget, for now.** The cost is GPUI's own startup, not ours. It's revisited once the product is in daily use, starting with a discussion with GPUI's maintainers ([measuring startup in pairs](../experiments/measuring-startup-in-pairs.md)).
