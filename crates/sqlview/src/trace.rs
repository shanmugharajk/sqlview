//! Optional timing traces, read by `scripts/check-budgets.sh`.
//!
//! - `SQLVIEW_TRACE=startup` prints how long each startup phase took, measured
//!   from the start of `main()`, and quits once the first frame is on screen.
//! - `SQLVIEW_TRACE=connect` prints how long it took from the session
//!   reporting "connected" to the first frame showing its tables, then quits.
//!   The app opens the connection half a second after launch, once its window
//!   has settled, so this measures connecting in a running app, as when the
//!   user presses Connect, and not the app's launch.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::Window;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Startup,
    Connect,
}

static MAIN_STARTED: OnceLock<Instant> = OnceLock::new();
static MODE: OnceLock<Mode> = OnceLock::new();
/// When the session reported "connected", while we wait for the tables to show.
static CONNECTED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// How long the connect trace waits after launch before connecting.
pub const SETTLE_BEFORE_CONNECTING: std::time::Duration = std::time::Duration::from_millis(500);

/// Records the moment `main()` started. Call it first thing in `main()`.
pub fn start() {
    MAIN_STARTED.get_or_init(Instant::now);
    MODE.get_or_init(|| match std::env::var("SQLVIEW_TRACE").as_deref() {
        Ok("startup") => Mode::Startup,
        Ok("connect") => Mode::Connect,
        _ => Mode::Off,
    });
}

fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Off)
}

/// Prints how long after `main()` a startup phase finished.
pub fn mark(phase: &str) {
    if mode() != Mode::Startup {
        return;
    }
    if let Some(main_started) = MAIN_STARTED.get() {
        let elapsed_ms = main_started.elapsed().as_secs_f64() * 1000.0;
        eprintln!("startup {elapsed_ms:>8.2} ms  {phase}");
    }
}

/// When tracing startup, marks the first frame on screen and quits.
///
/// GPUI draws a new window once before `open_window` returns, and runs
/// next-frame callbacks on the following display refresh, when that first
/// frame is presented.
pub fn quit_after_first_frame(window: &Window) {
    if mode() != Mode::Startup {
        return;
    }
    window.on_next_frame(|_, cx| {
        mark("first frame");
        cx.quit();
    });
}

/// Whether we're tracing a connection, and so should connect only once the window has settled.
pub fn is_tracing_connect() -> bool {
    mode() == Mode::Connect
}

/// The session reported "connected".
pub fn connected() {
    if mode() == Mode::Connect {
        *CONNECTED_AT.lock().expect("trace lock") = Some(Instant::now());
    }
}

/// The schema arrived from the session.
pub fn schema_loaded() {
    if mode() != Mode::Connect {
        return;
    }
    if let Some(connected_at) = *CONNECTED_AT.lock().expect("trace lock") {
        let elapsed_ms = connected_at.elapsed().as_secs_f64() * 1000.0;
        eprintln!("connect {elapsed_ms:>8.2} ms  schema loaded");
    }
}

/// The tables are about to be drawn. When tracing connections, marks the next
/// frame as "usable" and quits.
pub fn tables_rendered(window: &Window) {
    if mode() != Mode::Connect {
        return;
    }
    let Some(connected_at) = CONNECTED_AT.lock().expect("trace lock").take() else {
        return;
    };
    window.on_next_frame(move |_, cx| {
        let elapsed_ms = connected_at.elapsed().as_secs_f64() * 1000.0;
        eprintln!("connect {elapsed_ms:>8.2} ms  usable");
        cx.quit();
    });
}
