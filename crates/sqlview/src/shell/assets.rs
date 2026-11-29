//! The icons sqlview draws, bundled into the app.
//!
//! Our own icons come first; everything else falls back to the icon set that
//! ships with gpui-component.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

/// Icon paths, for `Icon::default().path(…)`.
pub mod icon {
    pub const PLAY: &str = "icons/sqlview/play.svg";
    pub const STOP: &str = "icons/sqlview/stop.svg";
    pub const FORMAT: &str = "icons/sqlview/format.svg";
    pub const TABLE: &str = "icons/sqlview/table.svg";
    pub const VIEW: &str = "icons/sqlview/view.svg";
    pub const DATABASE: &str = "icons/sqlview/database.svg";
    pub const HISTORY: &str = "icons/sqlview/history.svg";
}

const OWN_ICONS: &[(&str, &[u8])] = &[
    (icon::PLAY, include_bytes!("../../assets/icons/play.svg")),
    (icon::STOP, include_bytes!("../../assets/icons/stop.svg")),
    (
        icon::FORMAT,
        include_bytes!("../../assets/icons/format.svg"),
    ),
    (icon::TABLE, include_bytes!("../../assets/icons/table.svg")),
    (icon::VIEW, include_bytes!("../../assets/icons/view.svg")),
    (
        icon::DATABASE,
        include_bytes!("../../assets/icons/database.svg"),
    ),
    (
        icon::HISTORY,
        include_bytes!("../../assets/icons/history.svg"),
    ),
];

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
