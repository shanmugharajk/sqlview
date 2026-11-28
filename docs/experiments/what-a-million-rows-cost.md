# What a million rows cost

*Date: 2026-11-27*

A query that returns a lot of rows is where speed and memory matter most. We wanted to know what sqlview pays to hold a big result in memory, and to make that number small on purpose rather than by luck.

## The test

We generated a benchmark database (`cargo xtask bench-db`) with 100,000 users and **1,000,000 orders**. Each order has five columns: an id, a user id, a decimal total, a status word and a timestamp.

Then we ran `SELECT * FROM orders` the way the app does. A real session, on its own worker thread, streamed every row into the same result structure the grid reads from. We measured three things:

- how long until the **first rows** arrive, which is what you feel;
- how long until **all** rows have arrived;
- how much the app's **memory** (its physical footprint, Activity Monitor's "Memory" column) grew.

## What we found

| | |
|---|---|
| First rows on screen after | **0.7 ms** |
| All 1,000,000 rows loaded after | **180 ms** |
| Memory for the whole result | **80.5 MB** |

The first rows arrive in under a millisecond because rows stream in batches of about a thousand. The grid draws the first batch while the rest is still loading, and since the grid only draws the rows you can see, scrolling through a million rows costs the same as scrolling through a hundred.

## Why it's small

A table of values is easy to store wastefully. The obvious approach keeps every cell as its own little object. In Rust that's a 32-byte value, plus a separate memory allocation for every piece of text. For five million cells, that's well over 160 MB before counting the text itself.

sqlview stores each batch of rows compactly instead:

- every cell gets **one byte** saying what kind of value it is, and **one 8-byte slot**;
- numbers live directly in their slot;
- all the text in a batch goes into **one shared buffer**, and a text cell's slot just records where its text starts and how long it is.

So a cell costs 9 bytes plus its text, and a batch of a thousand rows is three allocations, not thousands.

One more detail saved about 3 MB. A batch used to grow as rows were added, and growing a list in memory usually doubles its capacity, leaving space unused at the end. Now each batch reserves exactly the space it needs up front, and trims any slack when it's done.

## The budget

The budget script (`scripts/check-budgets.sh`) now runs this test every time, and fails if a million rows cost more than **96 MB**.

## What we learned

- **The first-rows time is the number people feel.** 180 ms for everything is fine. 0.7 ms to the first rows makes the app feel instant.
- **Layout beats cleverness.** We didn't compress anything. Choosing a compact layout for the cells cut the memory by about half compared with the obvious one.
- **Measure through the real path.** The test uses the same worker thread, the same channel and the same result structure as the app, so the number is the one users get.

## Where we can still improve

- **Store each column by its type.** A column of integers doesn't need a type byte per cell, and short strings could live inside their slot. That could take another 15–25% off, at the cost of more complex code.
- **Spill to disk past the memory cap.** Today a result stops loading at 256 MB and says so. Very large results could page to a temporary file instead.
- **Measure Postgres too,** once the Postgres driver exists, since its values arrive in a different form.
