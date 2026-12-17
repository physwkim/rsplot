//! Process-wide memos of pure drawing functions: a plot redraws the same texts
//! and widget frames every frame, and rasterising them costs more than a frame
//! allows.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, OnceLock};

/// Entries one memo keeps before it starts over.
const CAPACITY: usize = 4096;

pub(crate) type Memo<K, V> = OnceLock<Mutex<HashMap<K, V>>>;

/// `compute`'s value for `key`, computed once per `key` while kept.
pub(crate) fn memo<K: Hash + Eq, V: Clone>(
    cache: &'static Memo<K, V>,
    key: K,
    compute: impl FnOnce() -> V,
) -> V {
    let cache = cache.get_or_init(Default::default);
    if let Some(value) = cache.lock().unwrap().get(&key) {
        return value.clone();
    }
    let value = compute();
    let mut cache = cache.lock().unwrap();
    if cache.len() >= CAPACITY {
        cache.clear();
    }
    cache.insert(key, value.clone());
    value
}
