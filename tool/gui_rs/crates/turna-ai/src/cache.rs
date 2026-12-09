//! In-process LRU(128) response cache keyed by SHA-256 of `(model, messages, response_format)`.
//!
//! Mirrors `tool/gui/src/backend/ai_cache.py`. Never stores or hashes API keys.

use std::num::NonZeroUsize;
use std::sync::Mutex;

use lru::LruCache;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::ChatMessage;

#[derive(Debug, Clone, Copy, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub len: usize,
}

pub struct ResponseCache {
    inner: Mutex<CacheInner>,
}

struct CacheInner {
    lru: LruCache<String, String>,
    hits: u64,
    misses: u64,
}

impl Default for ResponseCache {
    fn default() -> Self {
        Self::new(128)
    }
}

impl ResponseCache {
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).expect("non-zero cache capacity");
        Self {
            inner: Mutex::new(CacheInner {
                lru: LruCache::new(cap),
                hits: 0,
                misses: 0,
            }),
        }
    }

    pub fn cache_key(
        model: &str,
        messages: &[ChatMessage],
        response_format: Option<&Value>,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(model.as_bytes());
        hasher.update(b"|");
        if let Ok(s) = serde_json::to_string(messages) {
            hasher.update(s.as_bytes());
        }
        hasher.update(b"|");
        if let Some(rf) = response_format {
            if let Ok(s) = serde_json::to_string(rf) {
                hasher.update(s.as_bytes());
            }
        }
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }

    pub fn get(&self, key: &str) -> Option<String> {
        let mut guard = self.inner.lock().ok()?;
        if let Some(val) = guard.lru.get(key).cloned() {
            guard.hits += 1;
            Some(val)
        } else {
            guard.misses += 1;
            None
        }
    }

    /// Fetch a cached value and verify it with `validator`. If validation fails, evict the entry
    /// and count it as a miss so corrupted/stale responses are never replayed.
    pub fn get_validated<F>(&self, key: &str, validator: F) -> Option<String>
    where
        F: FnOnce(&str) -> bool,
    {
        let mut guard = self.inner.lock().ok()?;
        if let Some(val) = guard.lru.get(key).cloned() {
            if validator(&val) {
                guard.hits += 1;
                return Some(val);
            }
            guard.lru.pop(key);
        }
        guard.misses += 1;
        None
    }

    pub fn put(&self, key: String, value: String) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.lru.put(key, value);
        }
    }

    pub fn stats(&self) -> CacheStats {
        self.inner
            .lock()
            .map(|g| CacheStats {
                hits: g.hits,
                misses: g.misses,
                len: g.lru.len(),
            })
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.lru.clear();
        }
    }
}
