# Measuring startup in pairs

*Date: 2026-11-28*

## Why

Our startup budget is relative: sqlview's first frame may come at most 20 ms after an empty AppKit window's ([how fast can a Mac window open](how-fast-can-a-mac-window-open.md)). The budget script launched both twenty times, alternately, took the median of each, and subtracted.

Over one day, the same build read **4, 6.8, 9.9, 11, 13.3, 17.5 and 24.2 ms** over the window from one run of the script to the next. A check that swings by 20 ms can't tell a 2 ms regression from a busy minute, and it can make a real cost look small on a lucky run. We needed to know which.

## What we did

Machine load (Spotlight, a compile, the other launches in the same script) changes from minute to minute, and it slows every launch in that minute alike. So instead of comparing two medians taken over the whole run, we compare within each round:

1. Each round launches the empty window, sqlview from an empty store, and sqlview restoring a tab, back to back. The order alternates between rounds, so neither side is always the one measured on a warmer machine.
2. For each round we take sqlview's first frame **minus** the window's first frame from the same round.
3. The budget is judged on the median of those differences, and the script prints their spread (p10 to p90) too.

## What we found

Two full runs of the script back to back, 20 rounds each:

| | Run 1 | Run 2 |
|---|---|---|
| sqlview over the window, median of rounds | 25.6 ms | 24.6 ms |
| p10 to p90 | 13.9 to 35.9 ms | 19.3 to 34.3 ms |
| Restoring a tab, over the window | 33.6 ms | 39.5 ms |

The two runs now agree within a millisecond. And they agree on an uncomfortable number: about **25 ms**, not the 4 to 13 ms the old method usually showed. Nothing had got slower. Traced phase by phase, sqlview's own startup was unchanged from earlier in the day: opening the store 0.2 ms, building the window 55 ms, its first frame 15 ms. The old method's low readings were lucky: comparing two separately noisy medians sometimes landed the window's median high and sqlview's low.

Restoring a tab still reads more noisily (33.6 vs 39.5 ms): it draws a full working screen (editor, sidebar, the code font), and how long that takes depends more on what the machine is doing.

## What we learned

- **Pair what you compare.** Two medians from the same noisy run aren't a comparison; differences within a round are.
- **A steadier check can deliver bad news.** It showed startup is over budget by about 5 ms and always was. That's the number to work against now, not one we can explain away as platform overhead.
- **Look at where the time goes before guessing.** Most of it is GPUI starting up (about 73 ms until the platform is ready, about 35 more until the app launches), then building the window.

## Where the 25 ms goes

Trace marks around sqlview's own window setup (building the sidebar, tabs and welcome screen) put it at **0.14 ms**. Everything else in building the window is GPUI and AppKit: about 47 ms creating the native window and its Metal renderer before our code runs, about 12 ms of GPUI's first layout after it, then 15 to 20 ms until the first frame is on screen. The empty-window floor does the native part too, so the 25 ms difference is what GPUI does on top. An earlier profile ([how fast can a Mac window open](how-fast-can-a-mac-window-open.md)) found two candidates there: about 15 ms of macOS answering GPUI's window-tabbing question, and about 9 ms of a keyboard-layout lookup that could wait until after the first frame.

## Trying to win it back

We profiled five launches (Time Profiler, main thread, symbols from the release build) to see what GPUI does that the empty window doesn't. Per launch:

| Where | Time | The empty window pays it too? |
|---|---|---|
| Creating the `NSWindow` (title bar, its buttons, full-screen behaviour) | ~25 ms | Yes: it uses the same window style |
| Reading the keyboard layout, twice | ~7 ms | No |
| Finding the GPU | ~4 ms | Yes |
| Drawing the first glyphs | ~3 ms | No (it draws no text) |

Two corrections to what we believed:

- **The ~15 ms we'd put down to window tabbing isn't that.** GPUI already turns tabbing off; the expensive part of creating the window is macOS working out its title bar and full-screen behaviour, and the empty window pays the same.
- **The keyboard layout is read while GPUI itself starts up**, once building the platform and once building the app, before any of our code runs. Making it wait until after the first frame needs changes in GPUI's core crate, not just its macOS one.

So the gap is GPUI's own startup, spread thin, and the biggest named piece (~7 ms) would take a patched copy of GPUI's core. That would bring us to about 18 ms, just inside the budget, for the cost of maintaining a fork of a large, fast-moving crate. We stopped there: that trade is a decision to make deliberately, not a side effect of an experiment.

## What's left

- Bring startup back under 20 ms. Our own code is a fraction of a millisecond; the clearest win (~7 ms, reading the keyboard layout after the first frame) needs a patched copy of GPUI's core crate. Proposing the change upstream to GPUI would win it without a fork.
- Restoring a tab is about 10 ms more than starting empty, and noisier; drawing the editor and its font is the place to look.
