//! Optional startup timing.
//!
//! Run with `SQLVIEW_TRACE=startup` to print how long each startup phase took,
//! measured from the start of `main()`. The app quits as soon as its first
//! frame reaches the screen, which is what `scripts/check-budgets.sh` measures.

use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::Window;

static MAIN_STARTED: OnceLock<Instant> = OnceLock::new();
static ENABLED: OnceLock<bool> = OnceLock::new();

/// Records the moment `main()` started. Call it first thing in `main()`.
pub fn start() {
    MAIN_STARTED.get_or_init(Instant::now);
    ENABLED.get_or_init(|| std::env::var("SQLVIEW_TRACE").is_ok_and(|value| value == "startup"));
}

/// Prints how long after `main()` the given phase finished.
pub fn mark(phase: &str) {
    if !is_enabled() {
        return;
    }
    let Some(main_started) = MAIN_STARTED.get() else {
        return;
    };
    let elapsed_ms = main_started.elapsed().as_secs_f64() * 1000.0;
    eprintln!("startup {elapsed_ms:>8.2} ms  {phase}");
}

/// When tracing, marks the first frame on screen and quits.
///
/// GPUI draws a new window once before `open_window` returns, and runs
/// next-frame callbacks on the following display refresh, when that first
/// frame is presented.
pub fn quit_after_first_frame(window: &Window) {
    if !is_enabled() {
        return;
    }
    window.on_next_frame(|_, cx| {
        mark("first frame");
        cx.quit();
    });
}

fn is_enabled() -> bool {
    ENABLED.get().copied().unwrap_or(false)
}
