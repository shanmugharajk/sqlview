//! The main window: a strip of tabs, VS Code style, each showing the welcome
//! screen, the Postgres form or an open database.
//!
//! Tabs survive quitting ("hot exit"): each tab's text is saved half a second
//! after typing stops, and everything is saved on quit. Tabs from the last
//! session come back unopened, and connect only once they're shown.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ConnectionConfig, SqliteConfig};
use sqlview_store::tabs::{Manifest, Saved, SavedTab, Snapshot, next_untitled_number};
use sqlview_store::{SavedConnection, Store};

use crate::actions::{
    CloseTab, ConnectToPostgres, NewTab, NextTab, OpenSqliteFile, PreviousTab, ReopenClosedTab,
};
use crate::database_view::{DatabaseView, Edited, KeychainChoice, Password};
use crate::postgres_connect::{ConnectEvent, PostgresConnect};
use crate::welcome::Welcome;
use crate::{theme, trace};

/// Where the macOS traffic lights sit, matching our title bar height.
const TRAFFIC_LIGHTS: Point<Pixels> = point(px(14.), px(14.));
const TAB_STRIP_HEIGHT: Pixels = px(40.);
/// Room on the left of the tab strip for the traffic lights.
const TRAFFIC_LIGHTS_WIDTH: Pixels = px(78.);
/// How long after the last keystroke a tab is saved.
const SAVE_AFTER: Duration = Duration::from_millis(500);

pub struct MainWindow {
    tabs: Vec<Tab>,
    /// The index of the tab showing.
    active: usize,
    /// Holds keyboard focus when no field does (the welcome screen), so
    /// shortcuts like ⌘O and ⌘N always have somewhere to go.
    focus_handle: FocusHandle,
    /// Where tabs are saved; `None` when they aren't (in tests, or when
    /// another copy of sqlview has the store).
    store: Option<Arc<Store>>,
    /// The id the next new tab gets.
    next_id: u64,
    /// The save waiting for typing to stop. Replacing it cancels it.
    pending_save: Option<Task<()>>,
    /// How many save snapshots were taken, to number the next one.
    snapshots_taken: u64,
    /// Tabs closed this session, the latest last, for ⌘⇧T to bring back.
    closed: Vec<ClosedTab>,
}

/// A closed tab's database, text and place, enough to open it again.
struct ClosedTab {
    index: usize,
    config: ConnectionConfig,
    password: Password,
    text: String,
    cursor: usize,
}

/// How many closed tabs ⌘⇧T can bring back.
const CLOSED_TABS_KEPT: usize = 20;

/// One tab: Untitled-N, and what it shows.
struct Tab {
    /// Names the tab's saved text.
    id: u64,
    untitled: u32,
    screen: Screen,
    /// A fingerprint of the text as last written to disk; `None` if it never
    /// was. Set only once a write succeeds, so a save that was cancelled or
    /// failed is simply tried again.
    saved_text: Option<u64>,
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
    /// A tab from the last session, opened only once it's shown: until then
    /// it costs no connection and no memory.
    Unopened(SavedTab),
}

impl Screen {
    /// The database the screen shows, or goes back to.
    fn database(&self) -> Option<&Entity<DatabaseView>> {
        match self {
            Screen::Database(database) => Some(database),
            Screen::ConnectPostgres { previous, .. } => previous.as_ref(),
            Screen::Welcome(_) | Screen::Unopened(_) => None,
        }
    }
}

impl MainWindow {
    /// A window with one welcome tab, that saves nothing.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::restore(None, Manifest::default(), window, cx)
    }

    /// A window with the tabs in `manifest`, saving them to `store`.
    pub fn restore(
        store: Option<Arc<Store>>,
        manifest: Manifest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        finish_setup_after_first_frame(window);
        let next_id = match &store {
            Some(store) => store.unused_tab_id(&manifest),
            None => 1,
        };
        let tabs = manifest
            .tabs
            .into_iter()
            .map(|saved| Tab {
                id: saved.id,
                untitled: saved.untitled,
                screen: Screen::Unopened(saved),
                saved_text: None,
            })
            .collect();
        let mut main = Self {
            tabs,
            active: 0,
            focus_handle,
            store,
            next_id,
            pending_save: None,
            snapshots_taken: 0,
            closed: Vec::new(),
        };
        if main.tabs.is_empty() {
            let tab = main.welcome_tab(cx);
            main.tabs.push(tab);
        }
        if let Some(store) = &main.store {
            let history = store.history_path();
            crate::query_history::open(history, cx);
            // Quitting saves everything; so does closing the window, which
            // releases this view before the app gets to quit.
            cx.on_app_quit(|this, cx| {
                this.save_now(cx);
                async {}
            })
            .detach();
            cx.on_release(|this, cx| this.save_now(cx)).detach();
        }
        let active = manifest.active.min(main.tabs.len() - 1);
        main.activate(active, window, cx);
        main
    }

    fn welcome_tab(&mut self, cx: &mut Context<Self>) -> Tab {
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        self.tab(untitled, Screen::Welcome(cx.new(|_| Welcome)))
    }

    fn tab(&mut self, untitled: u32, screen: Screen) -> Tab {
        let id = self.next_id;
        self.next_id += 1;
        Tab {
            id,
            untitled,
            screen,
            // A new tab is empty, which is how a tab with no file reads.
            saved_text: Some(fingerprint("")),
        }
    }

    /// A database view whose edits get saved.
    fn new_database(
        &mut self,
        config: ConnectionConfig,
        password: Password,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DatabaseView> {
        let database = cx.new(|cx| DatabaseView::new(config, password, window, cx));
        cx.subscribe(&database, |this, _, _: &Edited, cx| this.save_soon(cx))
            .detach();
        database
    }

    fn screen(&self) -> &Screen {
        &self.tabs[self.active].screen
    }

    fn set_screen(&mut self, screen: Screen) {
        self.tabs[self.active].screen = screen;
    }

    /// ⌘T: a new tab beside this one, on the same database if there is one.
    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        let reopen = match self.screen() {
            Screen::Database(database) => Some(database.read(cx).reopen()),
            _ => None,
        };
        let tab = match reopen {
            Some((config, password)) => {
                let database = self.new_database(config, password, window, cx);
                let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
                self.tab(untitled, Screen::Database(database))
            }
            None => self.welcome_tab(cx),
        };
        self.tabs.insert(self.active + 1, tab);
        self.activate(self.active + 1, window, cx);
    }

    /// ⌘W: closes the tab showing. The last tab gives way to a fresh welcome screen.
    fn close_active_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab(self.active, window, cx);
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(closed) = self.closed_tab(index, cx) {
            if self.closed.len() == CLOSED_TABS_KEPT {
                self.closed.remove(0);
            }
            self.closed.push(closed);
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            let tab = self.welcome_tab(cx);
            self.tabs.push(tab);
            self.activate(0, window, cx);
            return;
        }
        // Stay on the same tab if it was another one that closed.
        let active = if index < self.active || self.active >= self.tabs.len() {
            self.active - 1
        } else {
            self.active
        };
        self.activate(active, window, cx);
    }

    /// What it takes to bring tab `index` back, if it has a database.
    fn closed_tab(&self, index: usize, cx: &App) -> Option<ClosedTab> {
        let tab = &self.tabs[index];
        let (config, password, text, cursor) = match &tab.screen {
            Screen::Unopened(saved) => {
                let text = self.store.as_ref()?.load_tab_text(saved.id);
                let config = ConnectionConfig::from(saved.connection.as_ref()?);
                (config, Password::default(), text, saved.cursor)
            }
            screen => {
                let database = screen.database()?.read(cx);
                let (config, password) = database.reopen();
                (config, password, database.text(cx), database.cursor(cx))
            }
        };
        Some(ClosedTab {
            index,
            config,
            password,
            text,
            cursor,
        })
    }

    /// ⌘⇧T: brings back the tab closed last, with its text, where it was.
    fn reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(closed) = self.closed.pop() else {
            return;
        };
        let database = self.new_database(closed.config, closed.password, window, cx);
        database.update(cx, |database, cx| {
            database.restore_text(&closed.text, closed.cursor, window, cx)
        });
        let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
        let mut tab = self.tab(untitled, Screen::Database(database));
        // Its text isn't on disk any more: the next save writes it.
        tab.saved_text = None;
        let index = closed.index.min(self.tabs.len());
        self.tabs.insert(index, tab);
        self.activate(index, window, cx);
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.activate((self.active + 1) % self.tabs.len(), window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        self.activate((self.active + count - 1) % count, window, cx);
    }

    /// Shows tab `index` and puts the cursor where its typing goes.
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = index;
        self.open_if_unopened(window, cx);
        match self.screen() {
            Screen::Database(database) => {
                database.update(cx, |database, cx| database.focus_editor(window, cx))
            }
            Screen::Welcome(_) => window.focus(&self.focus_handle, cx),
            Screen::ConnectPostgres { .. } | Screen::Unopened(_) => {}
        }
        self.save_soon(cx);
        cx.notify();
    }

    /// Opens the tab showing, if it's from the last session: connects, and
    /// puts back its text and cursor.
    fn open_if_unopened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Unopened(saved) = self.screen() else {
            return;
        };
        let saved = saved.clone();
        let screen = match &saved.connection {
            Some(connection) => {
                let text = self
                    .store
                    .as_ref()
                    .map(|store| store.load_tab_text(saved.id))
                    .unwrap_or_default();
                // A Postgres password comes from the Keychain, if it was saved.
                let database =
                    self.new_database(connection.into(), Password::default(), window, cx);
                database.update(cx, |database, cx| {
                    database.restore_text(&text, saved.cursor, window, cx)
                });
                self.tabs[self.active].saved_text = Some(fingerprint(&text));
                Screen::Database(database)
            }
            None => Screen::Welcome(cx.new(|_| Welcome)),
        };
        self.set_screen(screen);
    }

    /// Makes sure a welcome tab is showing, adding one at the end if needed.
    fn show_a_welcome_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.screen(), Screen::Welcome(_)) {
            let tab = self.welcome_tab(cx);
            self.tabs.push(tab);
            self.activate(self.tabs.len() - 1, window, cx);
        }
    }

    /// Saves once typing has stopped for a moment, on a background thread.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.pending_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let Ok(snapshot) = this.update(cx, |this, cx| this.take_snapshot(cx)) else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    let saved = store.save_tabs(&snapshot);
                    (saved, snapshot)
                })
                .await;
            let _ = this.update(cx, |this, _| this.note_saved(saved));
        }));
    }

    /// Saves everything now: sqlview is quitting, or the window closing.
    fn save_now(&mut self, cx: &App) {
        self.pending_save = None;
        if let Some(store) = self.store.clone() {
            let snapshot = self.take_snapshot(cx);
            let saved = store.save_tabs(&snapshot);
            self.note_saved((saved, snapshot));
        }
    }

    /// What a save writes now: the list of tabs, and each text that differs
    /// from what was last written.
    fn take_snapshot(&mut self, cx: &App) -> Snapshot {
        self.snapshots_taken += 1;
        let mut texts = Vec::new();
        let mut saved_tabs = Vec::with_capacity(self.tabs.len());
        for tab in &self.tabs {
            if let Screen::Unopened(saved) = &tab.screen {
                saved_tabs.push(saved.clone());
                continue;
            }
            let database = tab.screen.database().map(|database| database.read(cx));
            if let Some(database) = database {
                let text = database.text(cx);
                if tab.saved_text != Some(fingerprint(&text)) {
                    texts.push((tab.id, text));
                }
            }
            saved_tabs.push(SavedTab {
                id: tab.id,
                untitled: tab.untitled,
                connection: database.map(|database| SavedConnection::from(database.config())),
                cursor: database.map_or(0, |database| database.cursor(cx)),
            });
        }
        Snapshot {
            number: self.snapshots_taken,
            manifest: Manifest {
                tabs: saved_tabs,
                active: self.active,
            },
            texts,
        }
    }

    /// Records which texts are now on disk. A failed save is reported, never
    /// fatal: those texts still differ, so the next save writes them again.
    fn note_saved(&mut self, (saved, snapshot): (std::io::Result<Saved>, Snapshot)) {
        match saved {
            Ok(Saved::Written) => {
                for (id, text) in &snapshot.texts {
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == *id) {
                        tab.saved_text = Some(fingerprint(text));
                    }
                }
            }
            // A newer snapshot was written instead; it had these texts or newer.
            Ok(Saved::Stale) => {}
            Err(error) => eprintln!("sqlview couldn't save its tabs: {error}"),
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
        // The full path, so a restored tab and its history find the file
        // whatever folder sqlview starts in next time.
        let path = std::fs::canonicalize(&path).unwrap_or(path);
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
        // Showing the form again keeps the database it goes back to.
        let previous = self.screen().database().cloned();
        self.set_screen(Screen::ConnectPostgres {
            form,
            previous,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Cancel on the Postgres form: back to the database that was open, or the welcome screen.
    fn leave_postgres_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = match self.screen() {
            Screen::ConnectPostgres { previous, .. } => previous.clone(),
            _ => None,
        };
        match previous {
            Some(database) => {
                self.set_screen(Screen::Database(database));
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
        // A tab already on a database keeps it, and its text: the new one
        // opens in a tab of its own.
        let in_new_tab = self.screen().database().is_some();
        if let Screen::ConnectPostgres {
            previous: Some(previous),
            ..
        } = self.screen()
        {
            self.set_screen(Screen::Database(previous.clone()));
        }
        let database = self.new_database(config, password, window, cx);
        if in_new_tab {
            let untitled = next_untitled_number(self.tabs.iter().map(|tab| tab.untitled));
            let tab = self.tab(untitled, Screen::Database(database));
            self.tabs.insert(self.active + 1, tab);
            self.activate(self.active + 1, window, cx);
        } else {
            self.set_screen(Screen::Database(database));
            self.save_soon(cx);
            cx.notify();
        }
    }

    fn show_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_screen(Screen::Welcome(cx.new(|_| Welcome)));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }
}

/// Opens the main window with the tabs saved in `store`. `to_open`, a SQLite
/// file path or a Postgres URL, is opened straight away in a tab of its own.
pub fn open(to_open: Option<String>, store: Option<(Arc<Store>, Manifest)>, cx: &mut App) {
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
            let (store, manifest) = store.unzip();
            let mut main = MainWindow::restore(store, manifest.unwrap_or_default(), window, cx);
            if let Some(target) = to_open {
                main.show_a_welcome_tab(window, cx);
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

/// A fingerprint of a tab's text, to tell whether it changed since it was saved.
fn fingerprint(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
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

impl MainWindow {
    /// The title bar: the traffic lights, then one tab per Untitled-N, then +.
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> Div {
        let tabs: Vec<Stateful<Div>> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.render_tab(index, tab, cx))
            .collect();
        let theme = cx.theme();
        div()
            .h(TAB_STRIP_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(TRAFFIC_LIGHTS_WIDTH)
            .pr(px(10.))
            .bg(theme.sidebar)
            .border_b_1()
            .border_color(theme.border)
            .window_control_area(WindowControlArea::Drag)
            .children(tabs)
            .child(
                Button::new("new-tab")
                    .icon(IconName::Plus)
                    .ghost()
                    .xsmall()
                    .tooltip_with_action("New Tab", &NewTab, None)
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx))),
            )
    }

    fn render_tab(&self, index: usize, tab: &Tab, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let is_active = index == self.active;
        let database_name = match &tab.screen {
            Screen::Unopened(saved) => saved
                .connection
                .as_ref()
                .map(|connection| ConnectionConfig::from(connection).display_name()),
            screen => screen.database().map(|database| database.read(cx).name()),
        };
        div()
            .id(("tab", index))
            .group("tab")
            .h(px(28.))
            .min_w(px(0.))
            .max_w(px(220.))
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(10.))
            .pr(px(4.))
            .rounded(theme.radius)
            .text_sm()
            .when(is_active, |tab| {
                tab.bg(theme.background).text_color(theme.foreground)
            })
            .when(!is_active, |tab| {
                tab.text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.background.opacity(0.5)))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.activate(index, window, cx)))
            .child(
                div()
                    .flex_none()
                    .child(format!("Untitled-{}", tab.untitled)),
            )
            .children(database_name.map(|name| {
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(name)
            }))
            .child(
                // The close button shows on the tab showing, and on hover.
                div()
                    .flex_none()
                    .when(!is_active, |close| {
                        close
                            .invisible()
                            .group_hover("tab", |style| style.visible())
                    })
                    .child(
                        Button::new(("close-tab", index))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, window, cx)
                            })),
                    ),
            )
    }
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_strip = self.render_tab_strip(cx);
        let theme = cx.theme();
        let drop_highlight = theme.drop_target;
        let on_welcome = matches!(self.screen(), Screen::Welcome(_));
        div()
            // Only the welcome screen, which has no field of its own, holds focus
            // at the root; elsewhere a click must never pull focus off the editor.
            .when(on_welcome, |root| root.track_focus(&self.focus_handle))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::open_sqlite_file))
            .on_action(cx.listener(Self::show_postgres_form))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_active_tab))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_drop(cx.listener(Self::open_dropped_paths))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_highlight))
            .child(tab_strip)
            .child(div().flex_1().min_h_0().map(|content| match self.screen() {
                Screen::Welcome(welcome) => content.child(welcome.clone()),
                Screen::ConnectPostgres { form, .. } => content.child(form.clone()),
                Screen::Database(database) => content.child(database.clone()),
                Screen::Unopened(_) => content,
            }))
    }
}
