//! In-process LRU(128) response cache keyed by SHA-256 of `(model, messages, response_format)`.
//!
//! Mirrors `retired-python-gui/src/backend/ai_cache.py`. Never stores or hashes API keys.

use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lru::LruCache;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use turna_course_core::write_json_atomic;

use crate::config::ChatMessage;

#[derive(Debug, Clone, Copy, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub len: usize,
    pub disk_writes: u64,
    pub disk_errors: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct DiskCacheEntry {
    value: String,
}

pub struct ResponseCache {
    inner: Mutex<CacheInner>,
    disk_dir: Option<PathBuf>,
}

struct CacheInner {
    lru: LruCache<String, String>,
    hits: u64,
    misses: u64,
    disk_writes: u64,
    disk_errors: u64,
}

impl Default for ResponseCache {
    fn default() -> Self {
        Self::new(128)
    }
}

fn is_safe_sha256_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

impl ResponseCache {
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).expect("non-zero cache capacity");
        Self {
            inner: Mutex::new(CacheInner {
                lru: LruCache::new(cap),
                hits: 0,
                misses: 0,
                disk_writes: 0,
                disk_errors: 0,
            }),
            disk_dir: None,
        }
    }

    /// Create an LRU(128) cache backed by an atomic on-disk `<sha256>.json` mirror
    /// (mirrors `backend/ai_cache.py`). Never stores API keys or pre-image prompts.
    pub fn with_disk_dir(dir: PathBuf) -> Self {
        Self::new_with_disk_dir(128, dir)
    }

    /// Create a custom-capacity LRU cache backed by an atomic on-disk mirror.
    pub fn new_with_disk_dir(capacity: usize, dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&dir);
        let mut cache = Self::new(capacity);
        cache.disk_dir = Some(dir);
        cache
    }

    pub fn disk_dir(&self) -> Option<&Path> {
        self.disk_dir.as_deref()
    }

    pub fn cache_key(
        model: &str,
        messages: &[ChatMessage],
        response_format: Option<&Value>,
    ) -> String {
        struct Sha256Writer(Sha256);
        impl std::io::Write for Sha256Writer {
            #[inline]
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.update(buf);
                Ok(buf.len())
            }
            #[inline]
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut writer = Sha256Writer(Sha256::new());
        writer.0.update(model.as_bytes());
        writer.0.update(b"|");
        let _ = serde_json::to_writer(&mut writer, messages);
        writer.0.update(b"|");
        if let Some(rf) = response_format {
            let _ = serde_json::to_writer(&mut writer, rf);
        }
        let digest = writer.0.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }

    pub fn get(&self, key: &str) -> Option<String> {
        {
            let mut guard = self.inner.lock().ok()?;
            if let Some(val) = guard.lru.get(key).cloned() {
                guard.hits += 1;
                return Some(val);
            }
        }
        if let Some(val) = self.load_from_disk(key) {
            if let Ok(mut guard) = self.inner.lock() {
                guard.lru.put(key.to_string(), val.clone());
                guard.hits += 1;
            }
            return Some(val);
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.misses += 1;
        }
        None
    }

    /// Fetch a cached value and verify it with `validator`. If validation fails, evict the entry
    /// (both from memory and disk mirror) and count it as a miss so corrupted/stale responses
    /// are never replayed.
    pub fn get_validated<F>(&self, key: &str, validator: F) -> Option<String>
    where
        F: FnOnce(&str) -> bool,
    {
        let mem_hit = {
            let mut guard = self.inner.lock().ok()?;
            guard.lru.get(key).cloned()
        };
        if let Some(val) = mem_hit {
            if validator(&val) {
                if let Ok(mut guard) = self.inner.lock() {
                    guard.hits += 1;
                }
                return Some(val);
            }
            if let Ok(mut guard) = self.inner.lock() {
                guard.lru.pop(key);
                guard.misses += 1;
            }
            self.remove_disk_entry(key);
            return None;
        }

        if let Some(val) = self.load_from_disk(key) {
            if validator(&val) {
                if let Ok(mut guard) = self.inner.lock() {
                    guard.lru.put(key.to_string(), val.clone());
                    guard.hits += 1;
                }
                return Some(val);
            }
            self.remove_disk_entry(key);
        }

        if let Ok(mut guard) = self.inner.lock() {
            guard.misses += 1;
        }
        None
    }

    pub fn put(&self, key: String, value: String) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.lru.put(key.clone(), value.clone());
        }
        self.save_to_disk(&key, &value);
    }

    pub fn stats(&self) -> CacheStats {
        self.inner
            .lock()
            .map(|g| CacheStats {
                hits: g.hits,
                misses: g.misses,
                len: g.lru.len(),
                disk_writes: g.disk_writes,
                disk_errors: g.disk_errors,
            })
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.lru.clear();
        }
    }

    /// Remove every `*.json` cache file from `disk_dir`. No-op when memory-only.
    pub fn clear_disk(&self) {
        let Some(ref dir) = self.disk_dir else {
            return;
        };
        let Ok(rd) = fs::read_dir(dir) else {
            if let Ok(mut g) = self.inner.lock() {
                g.disk_errors += 1;
            }
            return;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json")
                && fs::remove_file(&p).is_err()
            {
                if let Ok(mut g) = self.inner.lock() {
                    g.disk_errors += 1;
                }
            }
        }
    }

    fn disk_path(&self, key: &str) -> Option<PathBuf> {
        let dir = self.disk_dir.as_ref()?;
        if !is_safe_sha256_key(key) {
            return None;
        }
        Some(dir.join(format!("{key}.json")))
    }

    fn save_to_disk(&self, key: &str, value: &str) {
        let Some(path) = self.disk_path(key) else {
            return;
        };
        let entry = DiskCacheEntry {
            value: value.to_string(),
        };
        match write_json_atomic(&path, &entry) {
            Ok(()) => {
                if let Ok(mut g) = self.inner.lock() {
                    g.disk_writes += 1;
                }
            }
            Err(_) => {
                if let Ok(mut g) = self.inner.lock() {
                    g.disk_errors += 1;
                }
            }
        }
    }

    fn load_from_disk(&self, key: &str) -> Option<String> {
        let path = self.disk_path(key)?;
        if !path.is_file() {
            return None;
        }
        match fs::read_to_string(&path) {
            Ok(raw) => {
                if let Ok(entry) = serde_json::from_str::<DiskCacheEntry>(&raw) {
                    return Some(entry.value);
                }
                if let Ok(mut g) = self.inner.lock() {
                    g.disk_errors += 1;
                }
                None
            }
            Err(_) => {
                if let Ok(mut g) = self.inner.lock() {
                    g.disk_errors += 1;
                }
                None
            }
        }
    }

    fn remove_disk_entry(&self, key: &str) {
        if let Some(path) = self.disk_path(key) {
            let _ = fs::remove_file(path);
        }
    }
}
