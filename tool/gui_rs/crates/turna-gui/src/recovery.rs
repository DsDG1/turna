//! Periodic background autosave & crash-recovery draft snapshots.
//!
//! Instead of relying on `catch_unwind` to keep a potentially corrupted egui frame loop alive,
//! dirty working copies are periodically snapshotted off-thread into `<data_root>/recovery/<hash>/`.
//! A clean manual save clears the slot; if the process terminates unexpectedly, the next open
//! detects the recovery draft and offers one-click restoration.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{Context, RichText};
use serde::{Deserialize, Serialize};
use turna_course_core::{load_course, write_files_to_dir_fast, CourseBundle, CourseStore};

use crate::theme::palette;
use crate::ui_kit::{danger_button, primary_button};

/// Minimum interval between automatic background recovery snapshots while editing.
pub const AUTOSAVE_INTERVAL_SECS: u64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryMeta {
    pub course_dir: String,
    pub saved_at: String,
    pub revision: u64,
}

#[derive(Debug, Clone)]
pub struct PendingRecoveryPrompt {
    pub recovery_dir: PathBuf,
    pub meta: RecoveryMeta,
}

pub enum RecoveryAction {
    Restore(PendingRecoveryPrompt),
    Discard,
}

/// Snapshot guard handed to background autosave workers so a slow autosave that finishes
/// after a manual save / course switch cannot resurrect a stale recovery draft.
#[derive(Clone)]
pub struct RecoveryGuard {
    generation: Arc<AtomicU64>,
    lock: Arc<Mutex<()>>,
    expected: u64,
}

impl RecoveryGuard {
    pub fn expected_generation(&self) -> u64 {
        self.expected
    }
}

pub struct RecoveryManager {
    recovery_root: PathBuf,
    last_autosaved_revision: Option<u64>,
    last_autosave_at: Option<Instant>,
    in_flight_revision: Option<u64>,
    generation: Arc<AtomicU64>,
    slot_lock: Arc<Mutex<()>>,
    pub autosave_in_flight: bool,
    pub pending_prompt: Option<PendingRecoveryPrompt>,
}

impl RecoveryManager {
    pub fn new(data_root: &Path) -> Self {
        Self {
            recovery_root: data_root.join("recovery"),
            last_autosaved_revision: None,
            last_autosave_at: None,
            in_flight_revision: None,
            generation: Arc::new(AtomicU64::new(0)),
            slot_lock: Arc::new(Mutex::new(())),
            autosave_in_flight: false,
            pending_prompt: None,
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub fn snapshot_guard(&self) -> RecoveryGuard {
        RecoveryGuard {
            generation: Arc::clone(&self.generation),
            lock: Arc::clone(&self.slot_lock),
            expected: self.generation.load(Ordering::SeqCst),
        }
    }

    pub fn slot_dir_for(&self, course_dir: &Path) -> PathBuf {
        let canonical = course_dir
            .canonicalize()
            .unwrap_or_else(|_| course_dir.to_path_buf());
        let key = canonical.to_string_lossy().to_lowercase();
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        // Combine with deterministic FNV-1a so directory names remain stable across Rust versions.
        let mut fnv: u64 = 0xcbf29ce484222325;
        for b in key.as_bytes() {
            fnv ^= u64::from(*b);
            fnv = fnv.wrapping_mul(0x100000001b3);
        }
        let _ = h.finish();
        self.recovery_root.join(format!("{fnv:016x}"))
    }

    /// Write an atomic recovery snapshot for `course_dir` into `slot_dir`.
    /// Write a recovery snapshot, aborting if the slot was invalidated by a manual save or
    /// course switch while the snapshot was being prepared.
    pub fn write_recovery_snapshot_guarded(
        slot_dir: &Path,
        course_dir: &Path,
        bundle: &CourseBundle,
        revision: u64,
        guard: &RecoveryGuard,
    ) -> Result<RecoveryMeta, String> {
        Self::write_recovery_snapshot_impl(slot_dir, course_dir, bundle, revision, Some(guard))
    }

    fn write_recovery_snapshot_impl(
        slot_dir: &Path,
        course_dir: &Path,
        bundle: &CourseBundle,
        revision: u64,
        guard: Option<&RecoveryGuard>,
    ) -> Result<RecoveryMeta, String> {
        let parent = slot_dir
            .parent()
            .ok_or_else(|| "invalid recovery slot path".to_string())?;
        std::fs::create_dir_all(parent).map_err(|e| format!("create recovery root: {e}"))?;

        let ts_tag = chrono::Local::now().format("%Y%m%d%H%M%S%6f").to_string();
        let slot_name = slot_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("slot");
        let staging = parent.join(format!(".tmp-{slot_name}-{ts_tag}"));
        let course_out = staging.join("course");
        std::fs::create_dir_all(&course_out).map_err(|e| format!("create staging dir: {e}"))?;

        if let Err(e) = write_files_to_dir_fast(bundle, &course_out) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("write recovery bundle: {e}"));
        }

        let meta = RecoveryMeta {
            course_dir: course_dir.display().to_string(),
            saved_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            revision,
        };
        let meta_json = match serde_json::to_string_pretty(&meta) {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(format!("serialize recovery meta: {e}"));
            }
        };
        if let Err(e) = std::fs::write(staging.join("meta.json"), meta_json) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("write recovery meta: {e}"));
        }

        // Serialize the generation check + slot swap against clear_for_course/check_for_course
        // so an invalidated worker can neither install nor delete a newer slot.
        let _lock_guard = guard.map(|g| {
            g.lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        });
        if guard.is_some_and(|g| g.generation.load(Ordering::SeqCst) != g.expected) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err("恢复快照已失效（课程已保存或切换），已放弃写入".to_string());
        }

        let prev_slot = if slot_dir.exists() {
            let old = parent.join(format!(".old-{slot_name}-{ts_tag}"));
            let _ = std::fs::rename(slot_dir, &old);
            Some(old)
        } else {
            None
        };
        if let Err(e) = std::fs::rename(&staging, slot_dir) {
            if let Some(old) = prev_slot {
                let _ = std::fs::rename(&old, slot_dir);
            }
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("swap recovery slot: {e}"));
        }
        if let Some(old) = prev_slot {
            let _ = std::fs::remove_dir_all(&old);
        }
        Ok(meta)
    }

    /// Inspect whether a valid recovery draft exists for `course_dir`.
    pub fn check_for_course(&mut self, course_dir: &Path) {
        let _lock_guard = self
            .slot_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.pending_prompt = None;
        self.last_autosaved_revision = None;
        self.last_autosave_at = None;
        self.in_flight_revision = None;
        self.autosave_in_flight = false;

        let slot_dir = self.slot_dir_for(course_dir);
        let meta_path = slot_dir.join("meta.json");
        let index_path = slot_dir.join("course").join("index.json");
        if !meta_path.is_file() || !index_path.is_file() {
            return;
        }
        let Ok(raw) = std::fs::read_to_string(&meta_path) else {
            return;
        };
        let Ok(meta) = serde_json::from_str::<RecoveryMeta>(&raw) else {
            return;
        };
        self.pending_prompt = Some(PendingRecoveryPrompt {
            recovery_dir: slot_dir,
            meta,
        });
    }

    pub fn load_recovery_bundle(prompt: &PendingRecoveryPrompt) -> Result<CourseBundle, String> {
        load_course(&prompt.recovery_dir.join("course"))
            .map_err(|e| format!("读取恢复草稿失败: {e}"))
    }

    pub fn clear_for_course(&mut self, course_dir: &Path) {
        let _lock_guard = self
            .slot_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.generation.fetch_add(1, Ordering::SeqCst);
        let slot_dir = self.slot_dir_for(course_dir);
        if slot_dir.exists() {
            let _ = std::fs::remove_dir_all(&slot_dir);
        }
        if self
            .pending_prompt
            .as_ref()
            .is_some_and(|p| p.recovery_dir == slot_dir)
        {
            self.pending_prompt = None;
        }
        self.last_autosaved_revision = None;
        self.last_autosave_at = None;
        self.in_flight_revision = None;
        self.autosave_in_flight = false;
    }

    pub fn discard_prompt(&mut self) {
        if let Some(prompt) = self.pending_prompt.take() {
            if prompt.recovery_dir.exists() {
                let _ = std::fs::remove_dir_all(&prompt.recovery_dir);
            }
        }
    }

    pub fn should_trigger_autosave(&self, store: &CourseStore, now: Instant) -> bool {
        if !store.is_loaded() || !store.is_dirty() || self.autosave_in_flight {
            return false;
        }
        if self.pending_prompt.is_some() {
            // Do not overwrite an unacknowledged crash-recovery draft before the user decides.
            return false;
        }
        if self.last_autosaved_revision == Some(store.revision()) {
            return false;
        }
        match self.last_autosave_at {
            None => true,
            Some(last) => now.duration_since(last).as_secs() >= AUTOSAVE_INTERVAL_SECS,
        }
    }

    pub fn mark_autosave_started(&mut self, now: Instant, revision: u64) {
        self.autosave_in_flight = true;
        self.in_flight_revision = Some(revision);
        self.last_autosave_at = Some(now);
    }

    pub fn mark_autosave_finished(&mut self, revision: u64, ok: bool) {
        let is_current_inflight = self.in_flight_revision.is_none_or(|rev| rev == revision);
        if is_current_inflight {
            self.autosave_in_flight = false;
            self.in_flight_revision = None;
            if ok {
                self.last_autosaved_revision = Some(revision);
            }
        }
    }

    pub fn show_recovery_modal(&mut self, ctx: &Context) -> Option<RecoveryAction> {
        let prompt = self.pending_prompt.clone()?;
        let p = palette(ctx);
        let mut action = None;
        egui::Window::new("检测到未保存的恢复草稿")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .max_width(440.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("上次会话退出前有尚未正式保存的自动备份草稿，是否立即恢复？")
                        .size(13.0)
                        .color(p.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("课程目录：{}", prompt.meta.course_dir))
                        .size(11.5)
                        .color(p.text_secondary),
                );
                ui.label(
                    RichText::new(format!(
                        "草稿时间：{}（修订 #{}）",
                        prompt.meta.saved_at, prompt.meta.revision
                    ))
                    .size(11.5)
                    .color(p.text_muted),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("提示：恢复后会载入编辑器内存并标记为未保存，确认无误后再按 Ctrl+S 写回课程目录。")
                        .size(11.0)
                        .color(p.text_muted),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, None, "恢复草稿").clicked() {
                        action = Some(RecoveryAction::Restore(prompt.clone()));
                    }
                    if danger_button(ui, None, "丢弃草稿").clicked() {
                        action = Some(RecoveryAction::Discard);
                    }
                });
            });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use turna_course_core::{init_new_course, NewCourseConfig};

    #[test]
    fn recovery_snapshot_write_detect_load_and_clear() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = tmp.path().join("course");
        let data_root = tmp.path().join("appdata");
        let _ = init_new_course(&course_dir, &NewCourseConfig::default()).expect("init course");

        let mut store = CourseStore::new();
        store.load(&course_dir).expect("load");
        let sid = store.bundle.sections[0].id.clone();
        let uid = store.bundle.sections[0].units[0].id.clone();
        let lid = store.bundle.sections[0].units[0].lessons[0].id.clone();
        store.rename_lesson(&sid, &uid, &lid, "Unsaved Crash Draft Title".to_string());
        assert!(store.is_dirty());

        let mgr = RecoveryManager::new(&data_root);
        let slot = mgr.slot_dir_for(&course_dir);
        let guard = mgr.snapshot_guard();
        let meta = RecoveryManager::write_recovery_snapshot_guarded(
            &slot,
            &course_dir,
            &store.bundle,
            store.revision(),
            &guard,
        )
        .expect("write recovery");
        assert_eq!(meta.revision, store.revision());

        // Simulate restart: new RecoveryManager detects draft and restores identical bundle.
        let mut mgr2 = RecoveryManager::new(&data_root);
        mgr2.check_for_course(&course_dir);
        let prompt = mgr2
            .pending_prompt
            .clone()
            .expect("recovery prompt detected");
        let restored = RecoveryManager::load_recovery_bundle(&prompt).expect("load recovery");
        assert_eq!(restored, store.bundle);

        mgr2.clear_for_course(&course_dir);
        assert!(mgr2.pending_prompt.is_none());
        assert!(!slot.exists());
    }

    #[test]
    fn recovery_guard_rejects_stale_autosave_and_tracks_inflight_revision() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let course_dir = tmp.path().join("course");
        let data_root = tmp.path().join("appdata");
        let _ = init_new_course(&course_dir, &NewCourseConfig::default()).expect("init course");
        let mut store = CourseStore::new();
        store.load(&course_dir).expect("load");

        let mut mgr = RecoveryManager::new(&data_root);
        let stale_guard = mgr.snapshot_guard();
        let slot = mgr.slot_dir_for(&course_dir);
        mgr.clear_for_course(&course_dir);
        let res = RecoveryManager::write_recovery_snapshot_guarded(
            &slot,
            &course_dir,
            &store.bundle,
            store.revision(),
            &stale_guard,
        );
        assert!(res.is_err(), "invalidated guard must abort snapshot write");
        assert!(
            !slot.exists(),
            "stale autosave must not resurrect a cleared slot"
        );

        let fresh_guard = mgr.snapshot_guard();
        RecoveryManager::write_recovery_snapshot_guarded(
            &slot,
            &course_dir,
            &store.bundle,
            store.revision(),
            &fresh_guard,
        )
        .expect("fresh guard should write");
        assert!(slot.exists());

        mgr.mark_autosave_started(std::time::Instant::now(), 7);
        mgr.mark_autosave_finished(8, true);
        assert!(
            mgr.autosave_in_flight,
            "mismatched revision must not clear current in-flight flag"
        );
        mgr.mark_autosave_finished(7, true);
        assert!(!mgr.autosave_in_flight);
        assert_eq!(mgr.last_autosaved_revision, Some(7));
    }
}
