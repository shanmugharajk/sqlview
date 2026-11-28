//! The screen for connecting to Postgres: paste a URL or fill in the fields,
//! test the connection, then connect.

use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme;
use gpui_kit::component::{Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sqlview_driver::{ExecutionEvent, Flow, PostgresConfig, Session, SslMode};

use crate::actions::Cancel;
use crate::format::format_duration;

const FORM_WIDTH: Pixels = px(520.);
const TITLE_BAR_HEIGHT: Pixels = px(40.);

/// Each TLS choice, its label, and what it actually checks.
const SSL_MODES: [(SslMode, &str, &str); 5] = [
    (SslMode::Disable, "Off", "Never encrypt"),
    (
        SslMode::Prefer,
        "Prefer",
        "Encrypt when the server offers it; the server isn't verified",
    ),
    (
        SslMode::Require,
        "Require",
        "Always encrypt; the server isn't verified",
    ),
    (
        SslMode::VerifyCa,
        "Verify CA",
        "Always encrypt, and check a trusted CA signed the server's certificate",
    ),
    (
        SslMode::VerifyFull,
        "Verify full",
        "Like Verify CA, and check the certificate matches the host name",
    ),
];

pub struct PostgresConnect {
    url: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    database: Entity<InputState>,
    ssl_mode: SslMode,
    read_only: bool,
    /// Save the typed password in the Keychain once the connection works.
    remember_password: bool,
    /// The URL we last wrote into the URL field ourselves (with its password
    /// removed), so that change isn't read back as the user's.
    rewritten_url: Option<String>,
    test: TestState,
    _subscriptions: Vec<Subscription>,
}

enum TestState {
    NotRun,
    Running,
    Succeeded(String),
    Failed(String),
}

/// What the user decided.
pub enum ConnectEvent {
    Connect {
        config: PostgresConfig,
        password: Option<String>,
        remember_password: bool,
    },
    Cancel,
}

impl EventEmitter<ConnectEvent> for PostgresConnect {}

impl PostgresConnect {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let user_name = std::env::var("USER").unwrap_or_default();
        let url = field("postgres://user:password@host:5432/database", window, cx);
        let host = field("localhost", window, cx);
        let port = field("5432", window, cx);
        let user = field(&user_name, window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Empty: use the Keychain or ~/.pgpass")
                .masked(true)
        });
        let database = field(&user_name, window, cx);

        let fill_from_pasted_url = cx.subscribe_in(&url, window, |this, url, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let text = url.read(cx).value().to_string();
                if this.rewritten_url.as_deref() != Some(text.as_str()) {
                    this.fill_from_url(&text, window, cx);
                }
            }
        });
        let mut subscriptions = vec![fill_from_pasted_url];
        // Any edit makes an earlier test result stale.
        for field in [&url, &host, &port, &user, &password, &database] {
            subscriptions.push(cx.subscribe(field, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.forget_test_result(cx);
                }
            }));
        }
        url.update(cx, |url, cx| url.focus(window, cx));

        Self {
            url,
            host,
            port,
            user,
            password,
            database,
            ssl_mode: SslMode::Prefer,
            read_only: false,
            remember_password: true,
            rewritten_url: None,
            test: TestState::NotRun,
            _subscriptions: subscriptions,
        }
    }

    /// Fills the fields from a pasted connection URL, once it parses.
    ///
    /// The password field always takes the URL's password, or is cleared, so
    /// a password typed for one server never goes to another. The password
    /// is then removed from the visible URL. TLS changes only if the URL says.
    fn fill_from_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Ok((config, password)) = sqlview_postgres::parse_url(url) else {
            return;
        };
        let set = |field: &Entity<InputState>,
                   value: String,
                   window: &mut Window,
                   cx: &mut Context<Self>| {
            field.update(cx, |field, cx| field.set_value(value, window, cx));
        };
        set(&self.host, config.host, window, cx);
        set(&self.port, config.port.to_string(), window, cx);
        set(&self.user, config.user, window, cx);
        set(&self.database, config.database, window, cx);
        set(
            &self.password,
            password.clone().unwrap_or_default(),
            window,
            cx,
        );
        if url.contains("sslmode=") {
            self.ssl_mode = config.ssl_mode;
        }
        if let Some(password) = password {
            let without_password = url.replacen(&format!(":{password}@"), "@", 1);
            self.rewritten_url = Some(without_password.clone());
            set(&self.url, without_password, window, cx);
        }
        cx.notify();
    }

    fn forget_test_result(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.test, TestState::NotRun | TestState::Running) {
            self.test = TestState::NotRun;
            cx.notify();
        }
    }

    /// The settings as entered, with `psql`'s defaults for empty fields.
    fn config(&self, cx: &App) -> Result<PostgresConfig, String> {
        let value = |field: &Entity<InputState>| field.read(cx).value().trim().to_string();
        let or_default =
            |text: String, default: String| if text.is_empty() { default } else { text };
        let user_name = std::env::var("USER").unwrap_or_default();

        let user = or_default(value(&self.user), user_name);
        let database = or_default(value(&self.database), user.clone());
        let mut config = PostgresConfig::new(user, database);
        config.host = or_default(value(&self.host), "localhost".into());
        let port = value(&self.port);
        if !port.is_empty() {
            config.port = port
                .parse()
                .map_err(|_| format!("\"{port}\" isn't a port number."))?;
        }
        config.ssl_mode = self.ssl_mode;
        config.read_only = self.read_only;
        Ok(config)
    }

    fn password(&self, cx: &App) -> Option<String> {
        let password = self.password.read(cx).value().to_string();
        (!password.is_empty()).then_some(password)
    }

    /// Connects on a background thread, asks the server its version, and says how it went.
    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let config = match self.config(cx) {
            Ok(config) => config,
            Err(message) => {
                self.test = TestState::Failed(message);
                cx.notify();
                return;
            }
        };
        let password = self.password(cx);
        let (reply, outcome) = flume::bounded(1);
        std::thread::spawn(move || {
            let _ = reply.send(try_connection(&config, password.as_deref()));
        });
        self.test = TestState::Running;
        cx.spawn(async move |this, cx| {
            let result = outcome
                .recv_async()
                .await
                .unwrap_or_else(|_| Err("The test stopped unexpectedly.".into()));
            let _ = this.update(cx, |this, cx| {
                this.test = match result {
                    Ok(summary) => TestState::Succeeded(summary),
                    Err(message) => TestState::Failed(message),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        match self.config(cx) {
            Ok(config) => cx.emit(ConnectEvent::Connect {
                config,
                password: self.password(cx),
                remember_password: self.remember_password,
            }),
            Err(message) => {
                self.test = TestState::Failed(message);
                cx.notify();
            }
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ConnectEvent::Cancel);
    }
}

/// Opens a session exactly as Connect would, asks for the server's version,
/// and closes it again.
fn try_connection(config: &PostgresConfig, password: Option<&str>) -> Result<String, String> {
    let started = Instant::now();
    let password = crate::drivers::postgres_password(config, password);
    let mut session =
        sqlview_postgres::open(config, password.as_deref()).map_err(|error| error.message)?;
    let mut version = String::new();
    session
        .execute("SHOW server_version", &mut |event| {
            if let ExecutionEvent::Rows(batch) = event {
                version = crate::result_set::copy_text(batch.cell(0, 0));
            }
            Flow::Continue
        })
        .map_err(|error| error.to_string())?;
    Ok(format!(
        "Connected to Postgres {version} in {}",
        format_duration(started.elapsed())
    ))
}

impl Render for PostgresConnect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let testing = matches!(self.test, TestState::Running);
        div()
            .key_context("PostgresConnect")
            .on_action(cx.listener(Self::cancel))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(TITLE_BAR_HEIGHT)
                    .flex_none()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div().flex_1().flex().justify_center().pt(px(48.)).child(
                    div()
                        .w(FORM_WIDTH)
                        .flex()
                        .flex_col()
                        .gap(px(20.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(22.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Connect to Postgres"),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child("Paste a connection URL, or fill in the details."),
                                ),
                        )
                        .child(labeled("Connection URL", Input::new(&self.url), cx))
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .child(div().flex_1().child(labeled(
                                    "Host",
                                    Input::new(&self.host),
                                    cx,
                                )))
                                .child(div().w(px(96.)).child(labeled(
                                    "Port",
                                    Input::new(&self.port),
                                    cx,
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .child(div().flex_1().child(labeled(
                                    "User",
                                    Input::new(&self.user),
                                    cx,
                                )))
                                .child(div().flex_1().child(labeled(
                                    "Password",
                                    Input::new(&self.password),
                                    cx,
                                ))),
                        )
                        .child(labeled("Database", Input::new(&self.database), cx))
                        .child({
                            let ssl_modes = self.render_ssl_modes(cx);
                            labeled("TLS", ssl_modes, cx)
                        })
                        .child(
                            Checkbox::new("remember-password")
                                .checked(self.remember_password)
                                .label("Remember the password in the Keychain")
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.remember_password = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Checkbox::new("read-only")
                                .checked(self.read_only)
                                .label("Read-only: nothing can be changed by accident")
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.read_only = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(self.render_test_result(cx))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(Button::new("cancel").label("Cancel").ghost().on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(ConnectEvent::Cancel)),
                                ))
                                .child(
                                    Button::new("test")
                                        .label(if testing { "Testing…" } else { "Test" })
                                        .outline()
                                        .disabled(testing)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.test_connection(cx)),
                                        ),
                                )
                                .child(
                                    Button::new("connect")
                                        .label("Connect")
                                        .primary()
                                        .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                                ),
                        ),
                ),
            )
    }
}

impl PostgresConnect {
    /// The TLS choices as one segmented control: the choice stands out, the rest stay quiet.
    fn render_ssl_modes(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let segments = div()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(theme.radius)
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .children(SSL_MODES.iter().map(|(mode, label, meaning)| {
                let mode = *mode;
                let chosen = self.ssl_mode == mode;
                Button::new(SharedString::from(format!("ssl-{label}")))
                    .label(*label)
                    .tooltip(*meaning)
                    .small()
                    .ghost()
                    .when(!chosen, |button| button.text_color(theme.muted_foreground))
                    .selected(chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ssl_mode = mode;
                        cx.notify();
                    }))
            }));
        // A row, so the control is as wide as its choices, not the form.
        div().flex().child(segments).into_any_element()
    }

    fn render_test_result(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (text, color) = match &self.test {
            TestState::NotRun | TestState::Running => (String::new(), theme.muted_foreground),
            TestState::Succeeded(summary) => (summary.clone(), theme.success),
            TestState::Failed(message) => (message.clone(), theme.danger),
        };
        div().min_h(px(20.)).text_sm().text_color(color).child(text)
    }
}

/// A form field with its label above it.
fn labeled(label: &'static str, field: impl IntoElement, cx: &App) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(field)
}
