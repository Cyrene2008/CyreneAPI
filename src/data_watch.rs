use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::{modules::quote::load_catalog, place::load_index, state::AppState};

fn is_named(path: &Path, name: &str) -> bool {
    path.file_name().and_then(|value| value.to_str()) == Some(name)
}

fn reload_quotes(state: &Arc<AppState>, data_dir: &Path) {
    // 编辑器常常先写临时文件再改名；稍等一下再读，避开半截文件。
    std::thread::sleep(Duration::from_millis(150));
    let path = data_dir.join("quotes.jsonc");
    match load_catalog(&path) {
        Ok(Some(catalog)) => {
            let categories = catalog.len();
            let total: usize = catalog.values().map(Vec::len).sum();
            *state.quotes.write().unwrap_or_else(|error| error.into_inner()) = catalog;
            tracing::info!(categories, total, "语录数据已热重载");
        }
        Ok(None) => tracing::warn!("data/quotes.jsonc 不存在，保留现有语录"),
        Err(error) => tracing::error!(%error, "data/quotes.jsonc 热重载失败，保留现有语录"),
    }
}

fn reload_places(state: &Arc<AppState>, data_dir: &Path) {
    std::thread::sleep(Duration::from_millis(150));
    let path = data_dir.join("places.jsonc");
    match load_index(&path) {
        Ok(entries) => {
            let count = entries.len();
            state.places.reload(entries);
            tracing::info!(count, "地名索引已热重载");
        }
        Err(error) => tracing::error!(%error, "data/places.jsonc 热重载失败，保留现有索引"),
    }
}

/// 监听 `data/`：`quotes.jsonc` 与 `places.jsonc` 改动后原地重载。
/// 返回值必须由调用方持有；watcher 被丢弃时监听就停止了。
pub fn spawn(state: Arc<AppState>, data_dir: PathBuf) -> notify::Result<RecommendedWatcher> {
    let watch_dir = data_dir.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        // 只处理写入/改名/删除；忽略 Access，避免「读文件→触发事件→再读」的循环。
        if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
            return;
        }
        let quotes = event.paths.iter().any(|path| is_named(path, "quotes.jsonc"));
        let places = event.paths.iter().any(|path| is_named(path, "places.jsonc"));
        if quotes { reload_quotes(&state, &watch_dir); }
        if places { reload_places(&state, &watch_dir); }
    })?;
    watcher.watch(&data_dir, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}
