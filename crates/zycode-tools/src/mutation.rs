//! One writer per file at a time (`coding_tools/mutation_queue.py`): `write` and `edit` calls
//! on the same path run one after the other, in the order they asked.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use tokio::sync::Mutex as AsyncMutex;

static LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn key(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Run `f` while no other mutation of `path` runs.
pub async fn with_file_lock<T, F>(path: &Path, f: F) -> T
where
    F: std::future::Future<Output = T>,
{
    let lock = {
        let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(key(path)).or_default().clone()
    };
    let _guard = lock.lock().await;
    f.await
}
