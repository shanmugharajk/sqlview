//! The history of queries run, shared by every tab. The database opens on a
//! background thread, so never in the way of the first frame, and every read
//! and write runs off the UI thread.

use std::sync::{Arc, Mutex};

use gpui_kit::{App, AppContext, Global, Task};
use sqlview_sql::Dialect;
use sqlview_sql::usage::Usage;
use sqlview_store::history::{Entry, History, Run};

/// How many queries the history panel lists.
const LISTED: usize = 200;

/// How many of the latest successful runs completion learns names from.
const LEARNED_FROM: usize = 500;

#[derive(Clone)]
struct QueryHistory(Arc<Mutex<History>>);

impl Global for QueryHistory {}

/// Opens the history database at `path` in the background. Until it's open,
/// runs aren't recorded and the history reads as empty.
pub fn open(path: std::path::PathBuf, cx: &mut App) {
    let opening = cx.background_spawn(async move { History::open(&path) });
    cx.spawn(async move |cx| match opening.await {
        Ok(history) => cx.update(|cx| cx.set_global(QueryHistory(Arc::new(Mutex::new(history))))),
        Err(error) => eprintln!("sqlview won't keep a query history this time: {error}"),
    })
    .detach();
}

/// Records a run on the connection with key `connection`.
pub fn record(connection: String, run: Run, cx: &App) {
    let Some(QueryHistory(history)) = cx.try_global::<QueryHistory>().cloned() else {
        return;
    };
    cx.background_spawn(async move {
        let recorded = history
            .lock()
            .map_err(|_| "poisoned".to_string())
            .and_then(|history| {
                history
                    .record(&connection, &run)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = recorded {
            eprintln!("sqlview couldn't record a query in its history: {error}");
        }
    })
    .detach();
}

/// The queries run on `connection` that contain `filter`, latest first.
pub fn entries(connection: String, filter: String, cx: &App) -> Task<Vec<Entry>> {
    let Some(QueryHistory(history)) = cx.try_global::<QueryHistory>().cloned() else {
        return Task::ready(Vec::new());
    };
    cx.background_spawn(async move {
        let Ok(history) = history.lock() else {
            return Vec::new();
        };
        history
            .entries(&connection, &filter, LISTED)
            .unwrap_or_default()
    })
}

/// Which names the queries run successfully on `connection` use, learned
/// off the UI thread. Empty while there's no history.
pub fn usage(connection: String, dialect: Dialect, cx: &App) -> Task<Usage> {
    let Some(QueryHistory(history)) = cx.try_global::<QueryHistory>().cloned() else {
        return Task::ready(Usage::default());
    };
    cx.background_spawn(async move {
        let statements = match history.lock() {
            Ok(history) => history
                .succeeded(&connection, LEARNED_FROM)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };

        let mut usage = Usage::default();
        for sql in &statements {
            usage.learn(sql, dialect);
        }
        usage
    })
}

/// Forgets every run of `sql` on `connection`.
pub fn forget(connection: String, sql: String, cx: &App) -> Task<()> {
    change(cx, move |history| history.forget(&connection, &sql))
}

/// Forgets everything run on `connection`.
pub fn clear(connection: String, cx: &App) -> Task<()> {
    change(cx, move |history| history.clear(&connection))
}

/// Runs `change` on the history off the UI thread; done when the task is.
fn change<E: std::fmt::Display>(
    cx: &App,
    change: impl FnOnce(&History) -> Result<(), E> + Send + 'static,
) -> Task<()> {
    let Some(QueryHistory(history)) = cx.try_global::<QueryHistory>().cloned() else {
        return Task::ready(());
    };
    cx.background_spawn(async move {
        let changed = history
            .lock()
            .map_err(|_| "poisoned".to_string())
            .and_then(|history| change(&history).map_err(|error| error.to_string()));
        if let Err(error) = changed {
            eprintln!("sqlview couldn't change its query history: {error}");
        }
    })
}
