//! Renders sqlview's screens offscreen, in light and dark, to
//! `target/screens/<screen>-<theme>.png`.
//!
//! It drives the real views with GPUI's real Metal renderer, without showing a
//! window, so it needs no screen-recording permission. Run it with:
//!
//! ```sh
//! cargo test --release -p sqlview --test screens
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt;
use gpui_kit::*;
use sqlview::screens::main_window::MainWindow;
use sqlview_driver::{Flow, Session, SqliteConfig};
use sqlview_store::Store;

const WINDOW_SIZE: Size<Pixels> = size(px(1080.), px(720.));

const SAMPLE_DATABASE: &str = "
    CREATE TABLE customers (
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT, country TEXT, joined DATE
    );
    CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        customer_id INTEGER NOT NULL REFERENCES customers(id),
        total NUMERIC, status TEXT CHECK (status IN ('pending', 'paid', 'shipped')),
        placed_at DATETIME
    );
    CREATE VIEW recent_orders AS SELECT * FROM orders WHERE placed_at > '2026-06-01';
    CREATE INDEX orders_by_customer ON orders (customer_id);
    CREATE INDEX orders_by_status ON orders (status, placed_at);
    CREATE TRIGGER orders_stamp AFTER INSERT ON orders BEGIN SELECT 1; END;
    CREATE TABLE events (id INTEGER PRIMARY KEY, kind TEXT);
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 2500)
    INSERT INTO events SELECT i * 2, 'kind ' || (i % 7) FROM n;
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 60)
    INSERT INTO customers
    SELECT i, 'Customer ' || i, 'customer' || i || '@example.com',
           CASE i % 4 WHEN 0 THEN 'India' WHEN 1 THEN 'Germany' WHEN 2 THEN 'Brazil' ELSE NULL END,
           date('2024-01-01', '+' || (i * 9) || ' days')
    FROM n;
";

/// The dev Postgres from `dev/compose.yaml`, if it's running.
const DEV_POSTGRES_URL: &str = "postgres://sqlview:sqlview@localhost:54329/shop?sslmode=disable";

fn main() {
    // Never touch the real Keychain from tests.
    // SAFETY: set before any other thread starts.
    unsafe { std::env::set_var("SQLVIEW_KEYCHAIN", "off") };
    let output_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screens");
    std::fs::create_dir_all(&output_dir).expect("create target/screens");
    let database_dir = tempfile::tempdir().expect("temp dir");
    let database = create_sample_database(database_dir.path());

    for (mode, theme_name) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        let mut screen = Screen::open(mode);
        screen.save(&output_dir.join(format!("welcome-{theme_name}.png")));

        // Opening a database gives it a query tab; a table opens in a tab of its own.
        screen.open_database(&database);
        screen.click("relation:0:main.customers");
        screen.click("expand:0:main.orders");
        screen.save(&output_dir.join(format!("table-{theme_name}.png")));

        // The row panel shows a row whole; typing in a field stages an edit.
        screen.show_row(2);
        screen.click_id(("row-field", 3usize));
        screen.press("cmd-a");
        let moved_to = format!("Chile {theme_name}");
        screen.type_text(&moved_to);
        screen.save(&output_dir.join(format!("row-panel-{theme_name}.png")));
        screen.click("close-row-panel");

        // Edit the table in its grid: rename a customer, add one, review, commit.
        let customers_before: usize = query_one(&database, "SELECT count(*) FROM customers")
            .parse()
            .unwrap();
        let renamed = format!("Ada {theme_name}");
        screen.double_click_cell(0, 1);
        screen.press("cmd-a");
        screen.type_text(&renamed);
        screen.press("enter");
        // A new row starts with its first column past the key ready to type in.
        screen.click("add-row");
        screen.type_text("New customer");
        screen.press("enter");
        screen.save(&output_dir.join(format!("grid-edits-{theme_name}.png")));
        screen.click("review-edits");
        screen.save(&output_dir.join(format!("grid-review-{theme_name}.png")));
        screen.click("commit-edits");
        screen.settle_for(Duration::from_millis(400));
        screen.save(&output_dir.join(format!("grid-committed-{theme_name}.png")));
        assert_eq!(
            query_one(&database, "SELECT name FROM customers WHERE id = 1"),
            renamed
        );
        assert_eq!(
            query_one(&database, "SELECT count(*) FROM customers"),
            (customers_before + 1).to_string()
        );
        assert_eq!(
            query_one(&database, "SELECT country FROM customers WHERE id = 3"),
            moved_to
        );
        // A filter narrows the table; it's a condition as it would follow WHERE.
        screen.click("table-filter");
        screen.type_text("country = 'India'");
        screen.press("enter");
        screen.save(&output_dir.join(format!("table-filter-{theme_name}.png")));
        // Counting is asked for; a first page that isn't full is counted already.
        screen.save(&output_dir.join(format!("table-counted-{theme_name}.png")));
        // A table larger than a page: the third page is sought by key, and
        // Count asks the database how many rows there are.
        screen.click("relation:0:main.events");
        screen.click("next-page");
        screen.click("next-page");
        screen.click("count-rows");
        screen.save(&output_dir.join(format!("table-pages-{theme_name}.png")));
        screen.click("previous-page");
        screen.press("cmd-w");
        // The indexes, in a group that opens; one's definition in a new tab.
        screen.click("expand:0:main.orders");
        screen.click("group:0:main:Indexes");
        screen.save(&output_dir.join(format!("schema-objects-{theme_name}.png")));
        screen.click("member:0:main:Indexes:1");
        screen.save(&output_dir.join(format!("definition-{theme_name}.png")));
        screen.press("cmd-w");
        screen.click("group:0:main:Indexes");
        screen.click("expand:0:main.orders");
        // Back to the query tab, leaving the table's tab open beside it.
        screen.press("ctrl-shift-tab");

        // Real keystrokes: type into the editor, then ⌘↩.
        screen.type_text("SELECT country, count(*) AS customers\nFROM customers\nGROUP BY country\nORDER BY customers DESC;\n\nSELECT nme FROM customers;");
        screen.press("cmd-enter");
        screen.save(&output_dir.join(format!("query-error-{theme_name}.png")));
        screen.press("cmd-up");
        screen.press("cmd-enter");
        screen.save(&output_dir.join(format!("query-{theme_name}.png")));

        // Several statements selected together return several result sets.
        screen.press("cmd-a");
        screen.type_text(
            "SELECT name FROM customers LIMIT 3;\nSELECT count(*) AS orders FROM orders;",
        );
        screen.press("cmd-a");
        screen.press("cmd-enter");
        screen.save(&output_dir.join(format!("results-{theme_name}.png")));

        // An open transaction shows in the toolbar until it's finished.
        screen.press("cmd-a");
        screen.type_text("BEGIN;");
        screen.press("cmd-enter");
        screen.save(&output_dir.join(format!("transaction-{theme_name}.png")));
        screen.press("cmd-a");
        screen.type_text("ROLLBACK;");
        screen.press("cmd-enter");

        // Destroying data waits for a second ⌘↩ or a click on Run.
        screen.press("cmd-a");
        screen.type_text("DELETE FROM orders;");
        screen.press("cmd-enter");
        screen.save(&output_dir.join(format!("confirm-{theme_name}.png")));
        screen.click("cancel-run");

        // Completion: a join from the foreign key, then an alias's columns.
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o JOIN ");
        screen.save(&output_dir.join(format!("complete-join-{theme_name}.png")));
        screen.press("escape");
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o WHERE o.");
        screen.save(&output_dir.join(format!("complete-columns-{theme_name}.png")));
        screen.press("escape");
        // The values a CHECK allows, as soon as the quote opens.
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o WHERE o.status = '");
        screen.save(&output_dir.join(format!("complete-values-{theme_name}.png")));
        screen.press("escape");
        // The second word of a pair, and values already quoted after `=`.
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o LEFT ");
        screen.save(&output_dir.join(format!("complete-next-{theme_name}.png")));
        screen.press("escape");
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o WHERE o.status = ");
        screen.save(&output_dir.join(format!("complete-quoted-values-{theme_name}.png")));
        screen.press("escape");

        // A click on a header's arrow sorts the rows the grid holds. (It
        // takes the cursor out of the editor; the new tab below takes it back.)
        screen.press("cmd-a");
        screen.type_text("SELECT name, country FROM customers;");
        screen.press("cmd-enter");
        screen.click_id(("icon-sort", 1usize));
        screen.click_id(("icon-sort", 1usize));
        screen.save(&output_dir.join(format!("query-sorted-{theme_name}.png")));

        // ⌘T opens a second tab on the same database; ⌘W closes it.
        screen.press("cmd-t");
        screen.settle_for(Duration::from_millis(300));
        screen.type_text("SELECT count(*) FROM customers;");
        screen.save(&output_dir.join(format!("tabs-{theme_name}.png")));
        // ⌘W then ⌘⇧T brings the tab back, text and all.
        screen.press("cmd-w");
        screen.press("cmd-shift-t");
        screen.settle_for(Duration::from_millis(300));
        screen.save(&output_dir.join(format!("reopened-{theme_name}.png")));
        screen.press("cmd-w");
        // A .sql file opens in a tab of its own; typing marks it changed, ⌘S saves it.
        let script = database_dir.path().join(format!("report-{theme_name}.sql"));
        std::fs::write(&script, "SELECT count(*) FROM orders;\n").unwrap();
        screen.open_database(&script);
        screen.press("cmd-down");
        screen.type_text("SELECT 1;");
        screen.save(&output_dir.join(format!("sql-file-{theme_name}.png")));
        screen.press("cmd-s");
        screen.settle();
        assert_eq!(
            std::fs::read_to_string(&script).unwrap(),
            "SELECT count(*) FROM orders;\nSELECT 1;"
        );
        // Tab takes the highlighted suggestion; with no menu open it indents.
        screen.press("enter");
        screen.type_text("SELECT * FROM orders o WHERE o.");
        screen.press("tab");
        screen.press("enter");
        screen.press("tab");
        screen.type_text("AND 1");
        screen.press("cmd-s");
        screen.settle();
        let saved = std::fs::read_to_string(&script).unwrap();
        let (_, typed) = saved.split_once("SELECT 1;\n").unwrap();
        assert_eq!(typed, "SELECT * FROM orders o WHERE o.id\n  AND 1");
        screen.press("cmd-w");
        // A folder opens as the workspace: its .sql files, ready to open.
        screen.open_database(database_dir.path());
        screen.save(&output_dir.join(format!("workspace-{theme_name}.png")));
        // Right-clicking a connection: a new query, disconnect, refresh, remove.
        screen.right_click(("connection", 0usize));
        screen.save(&output_dir.join(format!("connection-menu-{theme_name}.png")));
        screen.press("escape");
        // A second database sits beside the first; a tab says which it runs on,
        // and its connection menu moves it to another.
        let second = create_sample_database(&database_dir.path().join(format!("b-{theme_name}")));
        screen.open_database(&second);
        screen.type_text("SELECT count(*) FROM customers;");
        screen.click("tab-connection");
        screen.save(&output_dir.join(format!("connections-{theme_name}.png")));
        screen.press("escape");

        // Hot exit: what was typed comes back in a new window, on its database.
        let store_dir = database_dir.path().join(format!("store-{theme_name}"));
        let store = Arc::new(Store::open(&store_dir).expect("open the store"));
        let mut screen = Screen::open_with_store(mode, Some(store.clone()));
        screen.open_database(&database);
        screen.type_text("SELECT name FROM customers");
        screen.settle_for(Duration::from_millis(800));
        // Closing the window right after typing, before the timed save, saves too.
        screen.type_text(";");
        screen.close();
        let saved = store.load_tabs();
        assert_eq!(saved.tabs.len(), 1);
        assert!(
            saved.tabs[0].connection.is_some(),
            "the tab's database is saved"
        );
        assert_eq!(store.load_connections().len(), 1, "and the connection");
        assert_eq!(
            store.load_tab_text(saved.tabs[0].id),
            "SELECT name FROM customers;"
        );
        // It comes back as text, with its connection listed and not connected.
        let mut screen = Screen::open_with_store(mode, Some(store));
        screen.save(&output_dir.join(format!("restored-{theme_name}.png")));
        // With no tab open, the home screen lists the saved connections.
        screen.press("cmd-w");
        screen.save(&output_dir.join(format!("home-{theme_name}.png")));
        screen.press("cmd-shift-t");
        // Completion works before connecting, from the schema cached last time.
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM orders o WHERE o.");
        screen.save(&output_dir.join(format!("complete-from-cache-{theme_name}.png")));
        screen.press("escape");
        screen.press("cmd-a");
        screen.type_text("SELECT name FROM customers;");

        // Every query run goes in the history; ⌘Y shows it.
        screen.press("cmd-enter");
        screen.press("cmd-a");
        screen.type_text("SELECT * FROM ordrs;");
        screen.press("cmd-enter");
        screen.press("cmd-a");
        screen.type_text("SELECT status, count(*) FROM orders GROUP BY status;");
        screen.press("cmd-enter");
        screen.press("cmd-enter");
        screen.press("cmd-y");
        screen.save(&output_dir.join(format!("history-{theme_name}.png")));

        let mut screen = Screen::open(mode);
        screen.press("cmd-n");
        screen.save(&output_dir.join(format!("connect-{theme_name}.png")));
        if dev_postgres_is_running() {
            screen.type_text(DEV_POSTGRES_URL);
            screen.click("test");
            screen.settle_for(Duration::from_millis(500));
            screen.save(&output_dir.join(format!("connect-tested-{theme_name}.png")));
            screen.click("connect");
            screen.settle_for(Duration::from_millis(500));
            screen.click("relation:0:sales.orders");
            screen.settle_for(Duration::from_millis(300));
            screen.save(&output_dir.join(format!("postgres-{theme_name}.png")));
            // An enum's values, straight from the server's catalog.
            screen.press("cmd-a");
            screen.type_text("SELECT * FROM sales.orders o WHERE o.status = '");
            screen.settle_for(Duration::from_millis(200));
            screen.save(&output_dir.join(format!("postgres-values-{theme_name}.png")));
            screen.press("escape");
        } else {
            println!("skipping the Postgres screens: no dev Postgres on localhost:54329");
        }
    }
    println!("wrote screenshots to {}", output_dir.display());
}

fn dev_postgres_is_running() -> bool {
    std::net::TcpStream::connect_timeout(
        &"127.0.0.1:54329".parse().unwrap(),
        Duration::from_millis(300),
    )
    .is_ok()
}

fn create_sample_database(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create the database's folder");
    let path = dir.join("shop.db");
    std::fs::File::create(&path).expect("create sample database");
    let mut session = sqlview_sqlite::open(&SqliteConfig {
        path: path.clone(),
        read_only: false,
    })
    .expect("open sample database");
    session
        .execute(SAMPLE_DATABASE, &mut |_| Flow::Continue)
        .expect("fill sample database");
    path
}

/// The first value of `sql`'s first row, as text, read straight from the file.
fn query_one(database: &Path, sql: &str) -> String {
    let config = SqliteConfig {
        path: database.to_path_buf(),
        read_only: true,
    };
    let mut session = sqlview_sqlite::open(&config).expect("open the sample database");
    let mut value = None;
    session
        .execute(sql, &mut |event| {
            if let sqlview_driver::ExecutionEvent::Rows(batch) = event
                && value.is_none()
            {
                value = Some(sqlview::results::result_set::copy_text(batch.cell(0, 0)));
            }
            Flow::Continue
        })
        .expect("query the sample database");
    value.unwrap_or_default()
}

/// An offscreen sqlview window.
struct Screen {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    /// Weak, so closing the window releases the view as it does in the app.
    main: WeakEntity<MainWindow>,
}

impl Screen {
    fn open(mode: ThemeMode) -> Self {
        Self::open_with_store(mode, None)
    }

    /// A window that keeps its tabs in `store`, starting with those saved there.
    fn open_with_store(mode: ThemeMode, store: Option<Arc<Store>>) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(sqlview::shell::assets::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        // Sessions run on real worker threads; let the executor wait for them.
        cx.allow_parking();
        cx.update(|cx| {
            sqlview::init(cx);
            Theme::change(mode, None, cx);
        });
        let (window, main) = cx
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
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| {
                        let manifest = store
                            .as_ref()
                            .map(|store| store.load_tabs())
                            .unwrap_or_default();
                        MainWindow::restore(store, manifest, window, cx)
                    })
                })
            })
            .expect("open an offscreen window");
        let main = main.downgrade();
        let mut screen = Self { cx, window, main };
        screen.settle();
        screen
    }

    fn open_database(&mut self, path: &Path) {
        let main = self.main.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                main.update(cx, |main, cx| {
                    main.open_path(path.to_path_buf(), window, cx)
                })
                .expect("the window is open");
            })
            .expect("open the database");
        self.settle();
    }

    fn click(&mut self, id: &'static str) {
        self.cx
            .update_window(self.window, |_, window, cx| window.click(id, cx))
            .expect("click");
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.cx
            .update_window(self.window, |_, window, cx| window.input(text, cx))
            .expect("type");
        self.settle();
    }

    fn press(&mut self, keystroke: &str) {
        self.cx
            .update_window(self.window, |_, window, cx| window.press(keystroke, cx))
            .expect("press");
        self.settle();
    }

    /// Lets background work (the session's worker thread) finish and the UI catch up.
    fn settle(&mut self) {
        self.settle_for(Duration::from_millis(200));
    }

    fn settle_for(&mut self, duration: Duration) {
        let rounds = duration.as_millis() / 5;
        for _ in 0..rounds {
            // Timers run on the test's own clock: move it along with real time.
            self.cx.advance_clock(Duration::from_millis(5));
            self.cx.run_until_parked();
            self.cx
                .update_window(self.window, |_, window, cx| window.render_frame(cx))
                .expect("render");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Double-clicks a grid cell. The grid's cells have no test ids, so this
    /// calls what the double-click does.
    fn double_click_cell(&mut self, row: usize, column: usize) {
        let main = self.main.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                let tab = main
                    .update(cx, |main, _| main.active_table_tab())
                    .expect("the window is open")
                    .expect("a table's tab is showing");
                tab.update(cx, |tab, cx| tab.begin_cell_edit(row, column, window, cx));
            })
            .expect("double-click");
        self.settle();
    }

    /// Shows a grid row in the row panel. The grid's cells have no test ids,
    /// so this calls what Space on the row does.
    fn show_row(&mut self, row: usize) {
        let main = self.main.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                let tab = main
                    .update(cx, |main, _| main.active_table_tab())
                    .expect("the window is open")
                    .expect("a table's tab is showing");
                tab.update(cx, |tab, cx| tab.show_row(row, window, cx));
            })
            .expect("show the row");
        self.settle();
    }

    fn click_id(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.cx
            .update_window(self.window, |_, window, cx| window.click(id, cx))
            .expect("click");
        self.settle();
    }

    fn right_click(&mut self, id: impl Into<ElementId>) {
        let id = id.into();
        self.cx
            .update_window(self.window, |_, window, cx| window.right_click(id, cx))
            .expect("right-click");
        self.settle();
    }

    /// Closes the window, as its red button does.
    fn close(&mut self) {
        self.cx
            .update_window(self.window, |_, window, _| window.remove_window())
            .expect("close");
        self.cx.run_until_parked();
    }

    fn save(&mut self, path: &Path) {
        self.cx
            .capture_screenshot(self.window)
            .expect("Metal offscreen rendering")
            .save(path)
            .expect("write screenshot");
    }
}
