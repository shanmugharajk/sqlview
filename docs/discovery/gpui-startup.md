# GPUI startup: what GPUI and gpui-component add, and what Zed defers

*Date: 2026-11-27*

## Question

Our budget is ~20 ms of our own startup work on top of the macOS floor. On this machine an empty AppKit + Metal window takes ~140 ms from `main()` to first frame, and a bare GPUI window takes ~155 ms. What do GPUI (`gpui-pre` 0.3.14, re-exported by `gpui-kit` 0.11.0) and gpui-component add on top of that floor? Which levers remove it, and what does Zed defer until after its first window?

## Findings

### Phase timings for a bare GPUI window (measured)

The test app was a minimal `gpui-pre` 0.3.14 app: one window, 30 text rows, release build with thin LTO. It ran 12 times with load average 5–6. Timestamps are taken from the start of `main()`.

| Phase | Ends at | Phase cost |
|---|---|---|
| `MacPlatform::new` (`current_platform`) | ~36 ms | ~36 ms |
| `App::new_app` (`with_platform`) | ~54 ms | ~17 ms |
| `NSApp run` → `applicationDidFinishLaunching` | ~68 ms | ~15 ms |
| `cx.open_window` returns (renderer, NSWindow, first layout and draw) | ~140 ms | ~70 ms |
| Next frame presented | ~155 ms | ~15 ms |

- Most of this is the floor that an empty AppKit + Metal app pays as well. GPUI's own extra cost is about 15 ms. The items below account for it.
- `Application::new_inaccessible` (AccessKit off) made no measurable difference: 152–159 ms vs 153–164 ms. Zed uses it by default ([zed main.rs:95-101][zed-main]).

### Micro-benchmarks of individual costs (measured)

Each benchmark ran 5–6 times, each in a fresh process.

| Work | Warm | Cold |
|---|---|---|
| `MTLCopyAllDevices` (GPUI's device pick) | 7–9 ms | — |
| `MTLCreateSystemDefaultDevice` (in a CLI process) | ~22 ms | — |
| Headless `MetalRenderer`: device, library and 9 pipeline states, built with `runtime_shaders` | 11–12 ms | **214 ms** |
| `newLibraryWithSource` on GPUI's stitched shaders | 0.8 ms | **190–200 ms** (shader cache miss) |
| `all_font_names()`: enumerates every family (what gpui-component's probe calls) | **181–208 ms** | — |
| First `font_id(".SystemUIFont")`: CoreText first touch plus loading every face of SF | ~7.5 ms | — |
| First `font_id("Menlo")` | ~3.6 ms | — |
| A second family, after the first | ~0.65 ms | — |

How the cold numbers were produced:
- The 214 ms renderer figure is the first run after the build.
- The 190–200 ms compile figure was forced by appending a unique comment to the shader source.
- Metal's compiled-shader cache lives under `$(getconf DARWIN_USER_CACHE_DIR)/com.apple.metal` and is shared, not per app.

### Metal device, shaders and pipelines

- **Precompiled vs runtime.** By default GPUI compiles `shaders.metal` to a `.metallib` at build time with `xcrun metal`/`metallib` ([gpui-pre-apple build.rs:23-26, 128-215][apple-build]) and loads it with `newLibraryWithData` ([metal_renderer.rs:271-276][apple-renderer]). The `runtime_shaders` feature instead compiles the MSL source when each renderer is created, using `newLibraryWithSource` ([metal_renderer.rs:265-270][apple-renderer]).
- **gpui-kit forces runtime shaders.** The gpui-component workspace pins `gpui_platform` with `features = ["font-kit", "wayland", "runtime_shaders"]` ([gpui-component Cargo.toml:70, 76][gc-cargo]), and `gpui-kit` 0.11.0 ships that as a normal dependency. `gpui-kit` 0.9.1, used in the previous experiment, did the same. Cargo features are additive, so while `gpui-kit` is in the dependency graph we cannot turn this off. `gpui-component` and `gpui-base` on their own do not depend on `gpui_platform` at all, so they do not force the feature.
- **Zed does not use runtime shaders in release.** Its app crate enables `screen-capture`, `font-kit`, `wayland` and `x11` only ([zed crates/zed/Cargo.toml:124-129][zed-cargo]).
- **Why the default is likely off for gpui-kit (inferred).** On Xcode 26 the Metal Toolchain is a separate download (`xcodebuild -downloadComponent MetalToolchain`) [apple-toolchain]. Without it, the precompiled build fails with "missing Metal Toolchain", and it did on this machine.
- **Pipeline states.** Window creation builds 9 render pipeline states synchronously ([metal_renderer.rs:288-369][apple-renderer], [build_pipeline_state at :1413][apple-renderer]). The `.metallib` path skips only source → AIR. AIR → GPU code is still compiled on a cache miss. `MTLBinaryArchive` is Apple's tool for removing that cold cost [wwdc20][wwdc22]. GPUI does not use it.
- **When the renderer is built.** `MacWindow::open` creates the renderer as its first step, before the `NSWindow` exists ([gpui-pre-macos window.rs:1064][mac-window]). It then orders the window front ([:1370-1375][mac-window]). `App::open_window` draws once before returning ([gpui app.rs:1665-1670][gpui-app]), and the present waits for the display link.

### Text system and fonts

- **Creating the text system is cheap.** `AppleTextSystem::new` creates an empty font-kit `SystemSource` and `MemSource` and does no enumeration ([gpui-pre-apple text_system.rs:84-95][apple-text]). It is built in `MacPlatform::new` ([platform.rs:224][mac-platform]).
- **Each family lookup is a targeted query.** font-kit's `select_family_by_name` matches a single `NSFontFamilyAttribute` descriptor ([zed-font-kit core_text.rs:69-80][fontkit]). GPUI's `load_family` then loads every face in that family ([text_system.rs:284-301][apple-text]). That is the ~7.5 ms first-touch cost for SF.
- **`all_font_names()` is the expensive call.** It matches descriptors for every installed family ([text_system.rs:108-139][apple-text]). gpui-component calls it once per process in `installed_font_names` ([0.11.0 theme/mono_font.rs:69-72][gc-mono]). Two probes reach it:
  - The mono probe runs when `mono_font_family == "Menlo"`, the macOS default ([mono_font.rs:39-45][gc-mono]; default in [gpui-base theme_tokens.rs:229-237][gb-tokens]).
  - The UI probe runs when `font_family == ".SystemUIFont"` ([system_font.rs:32-49][gc-system]).
- **The probes run during `gpui_component::init`, before any window.** `theme::init` calls `Theme::change(Light)` ([upstream theme/mod.rs:36-42][gc-theme]). On upstream main the UI probe now runs in `cx.defer` while the mono probe stays synchronous ([theme/mod.rs:350-362][gc-theme]); in 0.11.0 both are synchronous.
- **Fallback list.** GPUI's text system keeps a fallback stack of `.ZedMono`, `.ZedSans`, Helvetica, Segoe UI, Noto and others ([gpui text_system.rs:261-270][gpui-text]). It is consulted only after a lookup fails ([:607-623][gpui-text]), so it costs nothing as long as the named families exist.
- **SVG text trap.** The SVG renderer runs `fontdb::load_system_fonts()` lazily, the first time an SVG containing text is resolved ([gpui svg_renderer.rs:140-165][gpui-svg]). Icon SVGs without `<text>` never trigger it.
- **What the previous experiment confirmed.** Naming explicit families (`.AppleSystemUIFont`, plus a placeholder mono swapped after the theme is applied) took `gpui_kit::init` from ~200 ms to ~1 ms. Warming CoreText on a background thread did not help (from the earlier spike results).

### Platform and App construction

- `MacPlatform::new` (~36 ms) does the following ([platform.rs:219-260][mac-platform]):
  - creates the dispatcher and text system;
  - reads the keyboard layout via `TISCopyCurrentKeyboardLayoutInputSource` ([keyboard.rs:53-78][mac-keyboard]);
  - builds the key-equivalents table;
  - opens the general and find pasteboards.
- `App::new_app` queries the keyboard layout and power mode again ([app.rs:1002-1030][gpui-app]).
- We have not attributed these phases with a profiler, so we don't yet know how much is AppKit first-touch, which the empty AppKit app also pays.
- `did_finish_launching` sets the activation policy, adds two observers and calls our callback ([platform.rs:1360-1396][mac-platform]).

### What Zed does before its first window, and what it defers

Zed's window comes from `restore_or_create_workspace`, an async task spawned in `app.run`. Everything ahead of it runs synchronously. Zed does much more before that point than we will (about 100 `init`s), but its pattern is the one we follow: start IO early off the main thread, block only on what the first frame needs, and lazy-load the rest. In the order main.rs runs it:

- **Before `app.run`:**
  - opens the app database;
  - spawns `system_id`, `installation_id` and `Session::new` on the background executor ([main.rs:356-397][zed-main]);
  - spawns crash-handler init ([:401-432][zed-main]);
  - checks for a single instance ([:383][zed-main]);
  - turns settings and keymap files into watcher channels instead of reading them inline ([:448-][zed-main]);
  - builds the rayon pool.
- **Themes:**
  - registers the bundled themes ([:681][zed-main]);
  - eagerly loads only the active theme and icon theme, from extensions if needed ([:682][zed-main]; [zed.rs:2789][zed-rs]);
  - loads user themes in the background and watches them ([:861-862][zed-main]; [:2369, :2421][zed-main]).
- **Fonts:** reads embedded `.ttf`s in parallel on scoped background tasks, then makes one blocking `add_fonts` call ([:738, :2300-2322][zed-main]). Font prewarming exists only on Linux ([:2324-][zed-main]).
- **Late in `app.run`:**
  - polls the crash handler once without blocking, finishing it later if it isn't ready ([:870-884][zed-main]);
  - calls `initialize_workspace` and `cx.activate` ([:887-889][zed-main]);
  - spawns authentication after the window path has started ([:891-895][zed-main]);
  - restores or creates the workspace asynchronously ([:950, :1915][zed-main]).

## Recommendations

Ranked by expected savings on top of the floor:

1. **Never let gpui-component enumerate fonts. Saves 130–200 ms on every launch.**
   - Name an explicit UI family other than `.SystemUIFont`. `.AppleSystemUIFont` is what GPUI maps it to.
   - Name a mono family other than `Menlo`: a placeholder, or a bundled font.
   - Upstream fix: probe the two candidates with `select_family_by_name` or descriptor matching instead of `all_font_names`. That costs about 1–4 ms instead of ~185 ms ([mono_font.rs:69-72][gc-mono]).
2. **Drop the `gpui-kit` facade. Depend on `gpui-pre`, `gpui-pre-platform` (features `font-kit` only) and `gpui-component`, pinned to the same snapshot.**
   - This takes `runtime_shaders` out of the build. It saves ~1 ms warm and ~190 ms on cold launches: after install or update, after a shader cache eviction, or after a shader change.
   - Cost: builds need the Metal Toolchain component. Document it and check for it in `scripts/`.
3. **Overlap font loading with window creation. Expected 5–11 ms, unmeasured end to end.**
   - Resolve the UI and mono `font_id`s on the background executor at the top of `run`, while the main thread builds the renderer and `NSWindow`.
   - First family loads cost 7.5 ms and 3.6 ms in isolation.
   - Load only the faces we use: GPUI loads the whole family, so a bundled single-weight mono is cheaper than a system family with 8–10 faces.
4. **Warm the Metal device on a background thread at the top of `main()`. ~5 ms.** The previous experiment measured this. `MTLCopyAllDevices` alone costs 7–9 ms. In today's noisy runs the gain was within noise, so re-measure.
5. **Follow Zed's structure in our own code.**
   - Before the first frame: only theme and window.
   - Spawn the connection list read and SQLite or Postgres connect on the background executor.
   - Load user themes, keymaps, saved queries and history after the first frame.
   - Spawn update checks after the window, like Zed's `authenticate`.
6. **Keep SVG assets free of `<text>`.** Otherwise the first such icon triggers `fontdb::load_system_fonts()`, an unmeasured system-wide font scan ([svg_renderer.rs:140-145][gpui-svg]).
7. **For cold launches only: an `MTLBinaryArchive` for GPUI's 9 pipelines, upstream.** This only pays off once item 2 is done; there is no warm-launch gain.
8. **Measure "our time" separately from the floor.** Use in-process marks at our `run` callback, after `open_window` returns, and in `on_next_frame`, as in the harness used here. Gate the budget on the delta against a baseline, because absolute `main()` → frame time cannot reach 20 ms with AppKit and Metal. *(Resolved: the budget is measured against an empty AppKit window; see [foundation decisions](../discussions/foundation-decisions.md).)*

## Open questions

- Where do `MacPlatform::new`'s 36 ms and `open_window`'s 70 ms actually go? Needs a Time Profiler (`xctrace`) trace of the bare GPUI app next to the empty AppKit + Metal app, so we know which parts GPUI could defer. Candidates: pasteboards created eagerly, TIS keyboard queries made twice, and NSWindow/CAMetalLayer setup ordering.
- Is the cold-launch shader compile (~200 ms) still paid with a precompiled `.metallib`? The AIR → GPU step still runs on a miss. This needs the Metal Toolchain installed to measure.
- Can `AppleTextSystem` font loads safely run off the main thread while the window opens? CoreText is thread-safe, but GPUI's `RwLock` contention and ordering with the first layout are untested.
- Should the budget be redefined as "≤ 20 ms over the bare-GPUI floor"? The current wording, "`main()` → first frame ~20 ms, excluding macOS launch time", is ambiguous given the ~140 ms floor. CLAUDE.md should state which one we mean.
- Will gpui-component accept an upstream change to the font probe, and to make `runtime_shaders` opt-in in `gpui-kit`?

## Sources

- [zed-main]: https://github.com/zed-industries/zed/blob/11e4141daab052916566e2f617f128b15b5b7d1c/crates/zed/src/main.rs
- [zed-rs]: https://github.com/zed-industries/zed/blob/11e4141daab052916566e2f617f128b15b5b7d1c/crates/zed/src/zed.rs
- [zed-cargo]: https://github.com/zed-industries/zed/blob/11e4141daab052916566e2f617f128b15b5b7d1c/crates/zed/Cargo.toml
- [gc-cargo]: https://github.com/longbridge/gpui-component/blob/70dadc389d6b2da2b05a4da5d0de96ca24959a73/Cargo.toml
- [gc-theme]: https://github.com/longbridge/gpui-component/blob/70dadc389d6b2da2b05a4da5d0de96ca24959a73/crates/component/src/theme/mod.rs
- [gc-mono]: https://docs.rs/crate/gpui-component/0.11.0/source/src/theme/mono_font.rs (same lines upstream in `crates/component/src/theme/mono_font.rs`)
- [gc-system]: https://docs.rs/crate/gpui-component/0.11.0/source/src/theme/system_font.rs
- [gb-tokens]: https://docs.rs/crate/gpui-base/0.11.0/source/src/theme_tokens.rs
- [apple-build]: https://docs.rs/crate/gpui-pre-apple/0.3.14/source/build.rs
- [apple-renderer]: https://docs.rs/crate/gpui-pre-apple/0.3.14/source/src/metal_renderer.rs
- [apple-text]: https://docs.rs/crate/gpui-pre-apple/0.3.14/source/src/text_system.rs
- [mac-platform]: https://docs.rs/crate/gpui-pre-macos/0.3.14/source/src/platform.rs
- [mac-window]: https://docs.rs/crate/gpui-pre-macos/0.3.14/source/src/window.rs
- [mac-keyboard]: https://docs.rs/crate/gpui-pre-macos/0.3.14/source/src/keyboard.rs
- [gpui-app]: https://docs.rs/crate/gpui-pre/0.3.14/source/src/app.rs
- [gpui-text]: https://docs.rs/crate/gpui-pre/0.3.14/source/src/text_system.rs
- [gpui-svg]: https://docs.rs/crate/gpui-pre/0.3.14/source/src/svg_renderer.rs
- [fontkit]: https://docs.rs/crate/zed-font-kit/0.14.1-zed/source/src/sources/core_text.rs
- [apple-toolchain]: https://developer.apple.com/forums/thread/787221 and https://developer.apple.com/documentation/xcode/downloading-and-installing-additional-xcode-components
- [wwdc20]: https://developer.apple.com/videos/play/wwdc2020/10615/ (Metal binary archives)
- [wwdc22]: https://developer.apple.com/videos/play/wwdc2022/10102/ (offline pipeline compilation)
- Prior measurements from an earlier, unpublished prototype on the same machine.
- Measurements in this note: throwaway Rust harnesses (a headless `MetalRenderer` and `AppleTextSystem` micro-benchmark, and a minimal `gpui-pre` app with phase timestamps), run on this machine 2026-11-27. They were throwaway; the measurement that matters is now repeatable with `scripts/check-budgets.sh`.
