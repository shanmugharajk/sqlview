//! The schemas cached on disk, shared by every connection. The cache opens on
//! a background thread, and every read and write runs off the UI thread.

use std::sync::{Arc, Mutex};

use gpui_kit::{App, AppContext, AsyncApp, Global, Task};
use sqlview_driver::Schema;
use sqlview_store::schema_cache::SchemaCache;

#[derive(Clone)]
struct Cache(Arc<Mutex<SchemaCache>>);

impl Global for Cache {}

/// Opens the cache at `path` in the background. The task ends once it's
/// open (or failed to); until then nothing is cached or read.
pub fn open(path: std::path::PathBuf, cx: &mut App) -> Task<()> {
    let opening = cx.background_spawn(async move { SchemaCache::open(&path) });
    cx.spawn(async move |cx: &mut AsyncApp| match opening.await {
        Ok(cache) => cx.update(|cx| cx.set_global(Cache(Arc::new(Mutex::new(cache))))),
        Err(error) => eprintln!("sqlview won't cache schemas this time: {error}"),
    })
}

/// The schema cached for the connection with key `connection`.
pub fn load(connection: String, cx: &App) -> Task<Option<Schema>> {
    let Some(Cache(cache)) = cx.try_global::<Cache>().cloned() else {
        return Task::ready(None);
    };
    cx.background_spawn(async move { cache.lock().ok()?.load(&connection) })
}

/// Caches `schema` for the connection with key `connection`.
pub fn save(connection: String, schema: Arc<Schema>, cx: &App) {
    let Some(Cache(cache)) = cx.try_global::<Cache>().cloned() else {
        return;
    };
    cx.background_spawn(async move {
        let saved = match cache.lock() {
            Ok(cache) => cache
                .save(&connection, &schema)
                .map_err(|error| error.to_string()),
            Err(_) => Err("poisoned".to_string()),
        };
        if let Err(error) = saved {
            eprintln!("sqlview couldn't cache a schema: {error}");
        }
    })
    .detach();
}
