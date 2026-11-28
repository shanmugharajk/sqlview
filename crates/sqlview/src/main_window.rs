//! The main window and what it shows: the welcome screen, or an open database.

use std::path::PathBuf;

use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, SqliteConfig};

use crate::actions::{ConnectToPostgres, OpenSqliteFile};
use crate::database_view::{DatabaseView, KeychainChoice, Password};
use crate::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::welcome::Welcome;
use crate::{theme, trace};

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
        /// The database that was open, to go back to on Cancel.
        previous: Option<Entity<DatabaseView>>,
        /// Keeps us listening to the form while it's showing.
        _subscription: Subscription,
    },
    Database(Entity<DatabaseView>),
}

impl MainWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        finish_setup_after_first_frame(window);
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
        self.open_database(config, Default::default(), window, cx);
    }

    /// Opens a Postgres URL, or else treats `target` as a SQLite file path.
    fn open_target(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        if target.starts_with("postgres://") || target.starts_with("postgresql://") {
            match sqlview_postgres::parse_url(target) {
                Ok((config, password)) => {
                    let password = Password {
                        typed: password,
                        keychain: KeychainChoice::Untouched,
                    };
                    self.open_database(ConnectionConfig::Postgres(config), password, window, cx);
                }
                Err(error) => eprintln!("{error}"),
            }
        } else {
            self.open_sqlite(PathBuf::from(target), window, cx);
        }
    }

    /// Opens `target` once the window has settled, for the connect trace.
    fn open_target_after_settling(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(trace::SETTLE_BEFORE_CONNECTING)
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.open_target(&target, window, cx));
        })
        .detach();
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
                ConnectEvent::Connect {
                    config,
                    password,
                    remember_password,
                } => {
                    let password = Password {
                        typed: password.clone(),
                        keychain: if *remember_password {
                            KeychainChoice::Remember
                        } else {
                            KeychainChoice::Forget
                        },
                    };
                    this.open_database(
                        ConnectionConfig::Postgres(config.clone()),
                        password,
                        window,
                        cx,
                    );
                }
                ConnectEvent::Cancel => this.leave_postgres_form(window, cx),
            });
        let previous = match &self.screen {
            Screen::Database(database) => Some(database.clone()),
            _ => None,
        };
        self.screen = Screen::ConnectPostgres {
            form,
            previous,
            _subscription: subscription,
        };
        cx.notify();
    }

    /// Cancel on the Postgres form: back to the database that was open, or the welcome screen.
    fn leave_postgres_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = match &self.screen {
            Screen::ConnectPostgres { previous, .. } => previous.clone(),
            _ => None,
        };
        match previous {
            Some(database) => {
                self.screen = Screen::Database(database);
                cx.notify();
            }
            None => self.show_welcome(window, cx),
        }
    }

    fn open_database(
        &mut self,
        config: ConnectionConfig,
        password: Password,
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

/// Opens the main window. `to_open`, a SQLite file path or a Postgres URL, is
/// opened straight away; otherwise the welcome screen shows.
pub fn open(to_open: Option<String>, cx: &mut App) {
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
        trace::quit_after_first_frame(window);
        cx.new(|cx| {
            let mut main = MainWindow::new(window, cx);
            if let Some(target) = to_open {
                if trace::is_tracing_connect() {
                    main.open_target_after_settling(target, window, cx);
                } else {
                    main.open_target(&target, window, cx);
                }
            }
            main
        })
    });
    if let Err(error) = opened {
        eprintln!("sqlview could not open its window: {error:#}");
        cx.quit();
        return;
    }
    trace::mark("window open");
}

/// Work nobody needs before the window appears, done right after its first
/// frame: the menu bar, and the fonts the database screen uses but the welcome
/// screen doesn't (loading a font costs a few milliseconds).
fn finish_setup_after_first_frame(window: &Window) {
    window.on_next_frame(|window, cx| {
        crate::menus::install(cx);
        let theme = cx.theme();
        let fonts = [
            font(theme.mono_font_family.clone()),
            font(theme.font_family.clone()).bold(),
        ];
        for font in fonts {
            window.text_system().resolve_font(&font);
        }
    });
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let drop_highlight = theme.drop_target;
        let on_welcome = matches!(self.screen, Screen::Welcome(_));
        div()
            // Only the welcome screen, which has no field of its own, holds focus
            // at the root; elsewhere a click must never pull focus off the editor.
            .when(on_welcome, |root| root.track_focus(&self.focus_handle))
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
