//! The main window and what it shows: the welcome screen, or an open database.

use std::path::PathBuf;

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, SqliteConfig};

use crate::actions::OpenSqliteFile;
use crate::database_view::DatabaseView;
use crate::welcome::Welcome;
use crate::{startup_trace, theme};

/// Where the macOS traffic lights sit, matching our title bar height.
const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(14.));

pub struct MainWindow {
    screen: Screen,
}

enum Screen {
    Welcome(Entity<Welcome>),
    Database(Entity<DatabaseView>),
}

impl MainWindow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            screen: Screen::Welcome(cx.new(|_| Welcome)),
        }
    }

    /// ⌘O: asks for a SQLite file, then opens it.
    fn open_sqlite_file(
        &mut self,
        _: &OpenSqliteFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.open_sqlite(path, window, cx));
            }
        })
        .detach();
    }

    fn open_dropped_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = paths.paths().first() {
            self.open_sqlite(path.clone(), window, cx);
        }
    }

    pub fn open_sqlite(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let config = ConnectionConfig::Sqlite(SqliteConfig {
            path,
            read_only: false,
        });
        self.screen = Screen::Database(cx.new(|cx| DatabaseView::new(config, window, cx)));
        cx.notify();
    }
}

/// Opens the main window, showing `file_to_open` if given, or the welcome screen.
pub fn open(file_to_open: Option<PathBuf>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1080.), px(720.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("sqlview".into()),
            appears_transparent: true,
            traffic_light_position: Some(TRAFFIC_LIGHTS),
        }),
        window_min_size: Some(size(px(640.), px(420.))),
        ..Default::default()
    };

    let opened = gpui_kit::open_window(options, cx, |window, cx| {
        theme::observe_appearance_changes(window);
        startup_trace::quit_after_first_frame(window);
        cx.new(|cx| {
            let mut main = MainWindow::new(cx);
            if let Some(path) = file_to_open {
                main.open_sqlite(path, window, cx);
            }
            main
        })
    });
    if let Err(error) = opened {
        eprintln!("sqlview could not open its window: {error:#}");
        cx.quit();
        return;
    }
    startup_trace::mark("window open");
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let drop_highlight = theme.drop_target;
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_action(cx.listener(Self::open_sqlite_file))
            .on_drop(cx.listener(Self::open_dropped_paths))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_highlight))
            .map(|root| match &self.screen {
                Screen::Welcome(welcome) => root.child(welcome.clone()),
                Screen::Database(database) => root.child(database.clone()),
            })
    }
}
