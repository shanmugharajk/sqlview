//! sqlview's light and dark themes, kept in step with the system appearance.

use std::rc::Rc;

use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeMode, ThemeSet};
use gpui_kit::{App, Window, WindowAppearance};

const THEMES_JSON: &str = include_str!("themes.json");

/// Installs our light and dark themes as the global theme.
///
/// Call this before `gpui_kit::init`. Our themes name their fonts explicitly,
/// and gpui-component only scans every installed font (about 190 ms) when a
/// theme leaves them at the defaults.
pub fn install(cx: &mut App) {
    let theme_set: ThemeSet =
        serde_json::from_str(THEMES_JSON).expect("the bundled themes.json is valid");
    let mut theme = Theme::default();
    theme.light_theme = Rc::new(find_theme(&theme_set, ThemeMode::Light));
    theme.dark_theme = Rc::new(find_theme(&theme_set, ThemeMode::Dark));
    cx.set_global(theme);
}

/// Switches to the light or dark theme to match the system appearance.
pub fn follow_system_appearance(cx: &mut App) {
    Theme::change(mode_for(cx.window_appearance()), None, cx);
}

/// Keeps the window's theme in step when the user switches appearance.
pub fn observe_appearance_changes(window: &Window) {
    window
        .observe_window_appearance(|window, cx| {
            Theme::change(mode_for(window.appearance()), Some(window), cx);
        })
        .detach();
}

fn mode_for(appearance: WindowAppearance) -> ThemeMode {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
    }
}

fn find_theme(theme_set: &ThemeSet, mode: ThemeMode) -> ThemeConfig {
    theme_set
        .themes
        .iter()
        .find(|theme| theme.mode == mode)
        .cloned()
        .unwrap_or_else(|| panic!("themes.json has a {mode:?} theme"))
}
