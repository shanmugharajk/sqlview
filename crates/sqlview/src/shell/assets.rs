//! The icons sqlview draws, bundled into the app.
//!
//! Our own icons come first; everything else falls back to the icon set that
//! ships with gpui-component.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// Declares each of our icons once: its path for `Icon::default().path(…)`,
/// and its bytes, built into the app.
macro_rules! own_icons {
    ($($name:ident => $file:literal,)*) => {
        /// Icon paths, for `Icon::default().path(…)`.
        pub mod icon {
            $(pub const $name: &str = concat!("icons/sqlview/", $file, ".svg");)*
        }

        const OWN_ICONS: &[(&str, &[u8])] = &[
            $((icon::$name, include_bytes!(concat!("../../assets/icons/", $file, ".svg"))),)*
        ];
    };
}

own_icons! {
    PLAY => "play",
    STOP => "stop",
    RUN_ALL => "run-all",
    FORMAT => "format",
    HISTORY => "history",
    NEW_QUERY => "new-query",
    FILTER => "filter",
    ROW => "row",
    DATABASE => "database",
    TABLE => "table",
    VIEW => "view",
    FUNCTION => "function",
    INDEX => "index",
    TRIGGER => "trigger",
    SEQUENCE => "sequence",
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match OWN_ICONS.iter().find(|(own, _)| *own == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(
            OWN_ICONS
                .iter()
                .filter(|(own, _)| own.starts_with(path))
                .map(|(own, _)| SharedString::from(*own)),
        );
        Ok(paths)
    }
}
