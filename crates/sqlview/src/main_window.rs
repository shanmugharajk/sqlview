//! The main window and what it shows: the welcome screen, or an open database.

use std::path::PathBuf;

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, PostgresConfig, SqliteConfig};

use crate::actions::{ConnectToPostgres, OpenSqliteFile};
use crate::database_view::DatabaseView;
use crate::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::welcome::Welcome;
use crate::{keychain, startup_trace, theme};

/// Where the macOS traffic lights sit, matching our title bar height.
const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(14.));

pub struct MainWindow {
    screen: Screen,
    /// Holds keyboard focus when no field does (the welcome screen), so
    /// shortcuts like ⌘O and ⌘N always have somewhere to go.
    focus_handle: FocusHandle,
}

enum Screen {
    Welcome(Entity<Welcome>),
    ConnectPostgres {
        form: Entity<PostgresConnect>,
        /// Keeps us listening to the form while it's showing.
        _subscription: Subscription,
    },
    Database(Entity<DatabaseView>),
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self {
            screen: Screen::Welcome(cx.new(|_| Welcome)),
            focus_handle,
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
        self.open_database(config, None, window, cx);
    }

    /// ⌘N: shows the form for a new Postgres connection.
    fn show_postgres_form(
        &mut self,
        _: &ConnectToPostgres,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| PostgresConnect::new(window, cx));
        let subscription =
            cx.subscribe_in(&form, window, |this, _, event, window, cx| match event {
                ConnectEvent::Connect { config, password } => {
                    this.connect_postgres(config.clone(), password.clone(), window, cx);
                }
                ConnectEvent::Cancel => this.show_welcome(window, cx),
            });
        self.screen = Screen::ConnectPostgres {
            form,
            _subscription: subscription,
        };
        cx.notify();
    }

    fn connect_postgres(
        &mut self,
        config: PostgresConfig,
        password: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(password) = password.clone() {
            // Saving can wait on a macOS permission prompt; keep it off the UI thread.
            let config = config.clone();
            std::thread::spawn(move || {
                if let Err(message) = keychain::save_password(&config, &password) {
                    eprintln!("{message}");
                }
            });
        }
        self.open_database(ConnectionConfig::Postgres(config), password, window, cx);
    }

    fn open_database(
        &mut self,
        config: ConnectionConfig,
        password: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.screen =
            Screen::Database(cx.new(|cx| DatabaseView::new(config, password, window, cx)));
        cx.notify();
    }

    fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Welcome(cx.new(|_| Welcome));
        window.focus(&self.focus_handle, cx);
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
            let mut main = MainWindow::new(window, cx);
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
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .on_action(cx.listener(Self::open_sqlite_file))
            .on_action(cx.listener(Self::show_postgres_form))
            .on_drop(cx.listener(Self::open_dropped_paths))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_highlight))
            .map(|root| match &self.screen {
                Screen::Welcome(welcome) => root.child(welcome.clone()),
                Screen::ConnectPostgres { form, .. } => root.child(form.clone()),
                Screen::Database(database) => root.child(database.clone()),
            })
    }
}
