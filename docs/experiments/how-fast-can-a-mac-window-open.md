# How fast can a Mac window open?

*Date: 2026-11-27*

We want sqlview to open about as fast as a Mac app can. Before promising a number, we needed to know what the number is made of. How much of opening a window is our code, how much is GPUI (the UI framework we build on), and how much is macOS itself?

## What we measured

One number: the time from the moment our program starts running (`main()`) to the moment the first frame is actually on screen.

We built tiny programs and timed each one five times on the same MacBook Pro (M1 Pro class, macOS 27):

1. **An empty AppKit window.** A few dozen lines of Swift that open a standard Mac window and paint it one color with Metal, the GPU API. Nothing else. This is the fastest any Mac app with a GPU-drawn window can reasonably be, so we call it **the floor**.
2. **A bare GPUI window.** The same idea in GPUI: one window with one line of text.

## What we found

| | `main()` → first frame |
|---|---|
| Empty AppKit window (the floor) | **~140 ms** |
| Bare GPUI window | **~155 ms** |

The surprise is how much of that is macOS. Just getting the application object ready takes about 40 ms. Waiting for macOS to say "you've finished launching" takes about 40 ms more. Creating the window takes about 25 ms. Then the first frame needs another ~20 ms to reach the screen. None of that is code we write.

**GPUI costs only about 15 ms over the floor.** That's good news: the framework is not the problem.

A profile of the GPUI version showed where those extra milliseconds go. About 15 ms is macOS setting up window tabbing (the "merge all windows" feature), which GPUI asks about while creating the window. About 9 ms is a keyboard-layout lookup that could happen after the first frame. Both look avoidable.

The profile also showed that only about two thirds of the startup time is the main thread actually working. The rest is waiting on the system.

## What this means for our budget

The brief says our own code should take about 20 ms, and that macOS's launch time doesn't count. These measurements let us make that precise:

> **Startup budget:** sqlview's first frame appears no more than **20 ms after the empty AppKit window's**, measured back to back on the same machine.

That's strict: GPUI's own ~15 ms already uses most of it. It's honest, because it doesn't blame macOS for anything we could fix. And it's measurable: a script runs both programs and compares them, so the comparison holds on any machine.

## What we learned

- **Measure the floor before setting a target.** Without the AppKit baseline, "GPUI takes 155 ms" sounds like a framework problem. With it, almost all of that is the platform.
- **Wall time isn't CPU time.** A third of startup is waiting, so making our code faster won't remove it. Doing less before the first frame will.
- **Widget-library setup is where earlier attempts lost time.** gpui-component checks every installed font when it starts, which costs about 190 ms. We have to set it up so that check never runs.

## Where we can still improve

These are candidates for the dedicated optimization pass, not things we're doing now:

- Turn off automatic window tabbing (sqlview has its own tabs), saving ~15 ms inside GPUI.
- Move the keyboard-layout lookup after the first frame (~9 ms).
- Measure a real `.app` launch from the Dock or Finder, not only from a terminal. macOS takes a different path there.
- Check whether parts of the floor itself can be overlapped, for example creating the GPU device while macOS finishes launching.

## Update: the first real screen

*2026-11-27, later the same day.*

The first sqlview window (the welcome screen, with gpui-component) now runs through `scripts/check-budgets.sh`. Two things changed how we measure:

- **Both apps run from an app bundle.** Launching a binary from inside a `.app` costs about 30 ms more than launching the bare binary, because macOS does extra work for apps. Comparing a bundled sqlview against an unbundled floor would have blamed us for that, so the floor is bundled too.
- **20 runs each, alternating,** so both see the same machine conditions, reported as a median with the spread.

Result: **sqlview's first frame lands 12.7 ms after the empty window's** (median 168 ms against 155 ms), inside the 20 ms budget. Naming the fonts in our themes took gpui-component's setup from about 190 ms to about 1 ms.
