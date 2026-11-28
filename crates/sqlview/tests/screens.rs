//! Renders sqlview's screens offscreen, in light and dark, to
//! `target/screens/<screen>-<theme>.png`.
//!
//! It uses GPUI's real Metal renderer without showing a window, so it needs no
//! screen-recording permission. Run it with:
//!
//! ```sh
//! cargo test --release -p sqlview --test screens
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::Assets;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt;
use gpui_kit::*;
use sqlview::main_window::MainWindow;

const WINDOW_SIZE: Size<Pixels> = size(px(1080.), px(720.));

fn main() {
    let output_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screens");
    std::fs::create_dir_all(&output_dir).expect("create target/screens");

    for (mode, name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        let path = output_dir.join(format!("welcome-{name}.png"));
        render_main_window(mode)
            .save(&path)
            .expect("write screenshot");
        println!("wrote {}", path.display());
    }
}

fn render_main_window(mode: ThemeMode) -> image::RgbaImage {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        sqlview::init(cx);
        Theme::change(mode, None, cx);
    });
    let (window, _) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: WINDOW_SIZE,
                })),
                focus: false,
                show: false,
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| cx.new(MainWindow::new))
        })
        .expect("open an offscreen window");
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .expect("render the window");
    cx.capture_screenshot(window)
        .expect("Metal offscreen rendering")
}
