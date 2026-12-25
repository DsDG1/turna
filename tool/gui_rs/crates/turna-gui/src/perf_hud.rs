//! Live `--perf-hud` frame profiler overlay and slow-frame logger.
//!
//! Bridges the gap between headless `ctx.run` benchmarks and real windowed rendering by tracking
//! per-frame `render_frame` CPU time, `eframe` total CPU usage (including tessellation & paint
//! prep), frame-to-frame wall interval, and live GPU texture atlas allocations.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use egui::{Color32, Context, CornerRadius, FontId, Pos2, Rect, RichText, Stroke, Vec2};

const MAX_SAMPLES: usize = 120;
const SLOW_FRAME_THRESHOLD_MS: f32 = 16.7;
const SLOW_LOG_COOLDOWN_SECS: u64 = 2;

#[derive(Debug, Clone, Default)]
pub struct PerfHudStats {
    pub fps: f32,
    pub avg_update_ms: f32,
    pub p95_update_ms: f32,
    pub max_update_ms: f32,
    pub avg_eframe_cpu_ms: f32,
    pub tex_count: usize,
    pub tex_kb: f32,
    pub slow_frame_count: u64,
    pub total_frames: u64,
}

pub struct PerfHud {
    pub enabled: bool,
    samples_update_ms: VecDeque<f32>,
    samples_eframe_cpu_ms: VecDeque<f32>,
    samples_frame_dt_ms: VecDeque<f32>,
    last_frame_at: Option<Instant>,
    last_slow_log_at: Option<Instant>,
    slow_frame_count: u64,
    total_frames: u64,
    last_tex_count: usize,
    last_tex_bytes: usize,
    log_path: Option<PathBuf>,
}

impl PerfHud {
    pub fn new(enabled: bool, log_path: Option<PathBuf>) -> Self {
        Self {
            enabled,
            samples_update_ms: VecDeque::with_capacity(MAX_SAMPLES),
            samples_eframe_cpu_ms: VecDeque::with_capacity(MAX_SAMPLES),
            samples_frame_dt_ms: VecDeque::with_capacity(MAX_SAMPLES),
            last_frame_at: None,
            last_slow_log_at: None,
            slow_frame_count: 0,
            total_frames: 0,
            last_tex_count: 0,
            last_tex_bytes: 0,
            log_path,
        }
    }

    pub fn record_frame(
        &mut self,
        update_ms: f32,
        eframe_cpu_ms: Option<f32>,
        tex_count: usize,
        tex_bytes: usize,
    ) {
        if !self.enabled {
            return;
        }
        let now = Instant::now();
        let dt_ms = self
            .last_frame_at
            .map(|prev| now.duration_since(prev).as_secs_f32() * 1000.0)
            .unwrap_or(16.67);
        self.last_frame_at = Some(now);
        self.total_frames = self.total_frames.saturating_add(1);
        self.last_tex_count = tex_count;
        self.last_tex_bytes = tex_bytes;

        push_ring(&mut self.samples_update_ms, update_ms);
        push_ring(&mut self.samples_frame_dt_ms, dt_ms.clamp(0.1, 1000.0));
        if let Some(cpu_ms) = eframe_cpu_ms {
            push_ring(&mut self.samples_eframe_cpu_ms, cpu_ms);
        }

        let is_slow = update_ms > SLOW_FRAME_THRESHOLD_MS
            || eframe_cpu_ms.is_some_and(|c| c > SLOW_FRAME_THRESHOLD_MS);
        if is_slow {
            self.slow_frame_count = self.slow_frame_count.saturating_add(1);
            let should_log = self
                .last_slow_log_at
                .is_none_or(|prev| now.duration_since(prev).as_secs() >= SLOW_LOG_COOLDOWN_SECS);
            if should_log {
                self.last_slow_log_at = Some(now);
                self.append_slow_frame_log(update_ms, eframe_cpu_ms, dt_ms, tex_count, tex_bytes);
            }
        }
    }

    fn append_slow_frame_log(
        &self,
        update_ms: f32,
        eframe_cpu_ms: Option<f32>,
        dt_ms: f32,
        tex_count: usize,
        tex_bytes: usize,
    ) {
        let Some(ref path) = self.log_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            let eframe_str = eframe_cpu_ms
                .map(|v| format!("{v:.2}ms"))
                .unwrap_or_else(|| "n/a".to_string());
            let _ = writeln!(
                f,
                "[{ts}] PERF-HUD slow frame: update={update_ms:.2}ms eframe_cpu={eframe_str} dt={dt_ms:.2}ms textures={tex_count} ({:.1} KB)",
                tex_bytes as f32 / 1024.0
            );
        }
    }

    pub fn stats(&self) -> PerfHudStats {
        if self.samples_update_ms.is_empty() {
            return PerfHudStats {
                tex_count: self.last_tex_count,
                tex_kb: self.last_tex_bytes as f32 / 1024.0,
                slow_frame_count: self.slow_frame_count,
                total_frames: self.total_frames,
                ..Default::default()
            };
        }
        let mut sorted: Vec<f32> = self.samples_update_ms.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let sum: f32 = sorted.iter().sum();
        let avg_update_ms = sum / sorted.len() as f32;
        let p95_idx = ((sorted.len() as f32 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(sorted.len() - 1);
        let p95_update_ms = sorted[p95_idx];
        let max_update_ms = *sorted.last().unwrap_or(&0.0);

        let avg_eframe_cpu_ms = if self.samples_eframe_cpu_ms.is_empty() {
            0.0
        } else {
            self.samples_eframe_cpu_ms.iter().sum::<f32>() / self.samples_eframe_cpu_ms.len() as f32
        };

        let avg_dt = if self.samples_frame_dt_ms.is_empty() {
            16.67
        } else {
            (self.samples_frame_dt_ms.iter().sum::<f32>() / self.samples_frame_dt_ms.len() as f32)
                .max(0.1)
        };

        PerfHudStats {
            fps: 1000.0 / avg_dt,
            avg_update_ms,
            p95_update_ms,
            max_update_ms,
            avg_eframe_cpu_ms,
            tex_count: self.last_tex_count,
            tex_kb: self.last_tex_bytes as f32 / 1024.0,
            slow_frame_count: self.slow_frame_count,
            total_frames: self.total_frames,
        }
    }

    pub fn show_overlay(&self, ctx: &Context) {
        if !self.enabled {
            return;
        }
        let s = self.stats();
        egui::Area::new(egui::Id::unique("turna_perf_hud"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-10.0, -34.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(15, 20, 28, 224))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(56, 72, 92)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_min_width(236.0);
                        let badge_color = if s.p95_update_ms > SLOW_FRAME_THRESHOLD_MS {
                            Color32::from_rgb(248, 113, 113)
                        } else if s.p95_update_ms > 8.0 {
                            Color32::from_rgb(251, 191, 36)
                        } else {
                            Color32::from_rgb(74, 222, 128)
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("PERF HUD")
                                    .font(FontId::monospace(10.5))
                                    .strong()
                                    .color(badge_color),
                            );
                            ui.label(
                                RichText::new(format!("{:.0} FPS", s.fps))
                                    .font(FontId::monospace(10.5))
                                    .color(Color32::from_rgb(226, 232, 240)),
                            );
                            ui.label(
                                RichText::new(format!("slow: {}", s.slow_frame_count))
                                    .font(FontId::monospace(10.0))
                                    .color(if s.slow_frame_count > 0 {
                                        Color32::from_rgb(251, 191, 36)
                                    } else {
                                        Color32::from_rgb(148, 163, 184)
                                    }),
                            );
                        });
                        ui.label(
                            RichText::new(format!(
                                "frame: avg {:.2} / p95 {:.2} / max {:.2} ms",
                                s.avg_update_ms, s.p95_update_ms, s.max_update_ms
                            ))
                            .font(FontId::monospace(10.0))
                            .color(Color32::from_rgb(203, 213, 225)),
                        );
                        ui.label(
                            RichText::new(format!(
                                "eframe(tess+ui): {:.2} ms | tex: {} ({:.0} KB) | #{}",
                                s.avg_eframe_cpu_ms, s.tex_count, s.tex_kb, s.total_frames
                            ))
                            .font(FontId::monospace(10.0))
                            .color(Color32::from_rgb(148, 163, 184)),
                        );

                        // Mini 16.7ms budget sparkline
                        let graph_size = Vec2::new(220.0, 28.0);
                        let (rect, _) = ui.allocate_exact_size(graph_size, egui::Sense::hover());
                        let painter = ui.painter();
                        painter.rect_filled(
                            rect,
                            CornerRadius::same(3),
                            Color32::from_rgb(10, 14, 20),
                        );
                        let scale_max = 25.0_f32.max(s.max_update_ms);
                        let budget_y =
                            rect.bottom() - (SLOW_FRAME_THRESHOLD_MS / scale_max) * rect.height();
                        painter.line_segment(
                            [
                                Pos2::new(rect.left(), budget_y),
                                Pos2::new(rect.right(), budget_y),
                            ],
                            Stroke::new(
                                0.8_f32,
                                Color32::from_rgba_unmultiplied(248, 113, 113, 140),
                            ),
                        );
                        let n = self.samples_update_ms.len();
                        if n > 0 {
                            let bar_w = rect.width() / MAX_SAMPLES as f32;
                            for (i, &ms) in self.samples_update_ms.iter().enumerate() {
                                let x0 = rect.right() - (n - i) as f32 * bar_w;
                                let h = (ms / scale_max).clamp(0.0, 1.0) * rect.height();
                                let col = if ms > SLOW_FRAME_THRESHOLD_MS {
                                    Color32::from_rgb(248, 113, 113)
                                } else if ms > 8.0 {
                                    Color32::from_rgb(251, 191, 36)
                                } else {
                                    Color32::from_rgb(74, 222, 128)
                                };
                                painter.rect_filled(
                                    Rect::from_min_max(
                                        Pos2::new(x0, rect.bottom() - h),
                                        Pos2::new(x0 + bar_w.max(1.0), rect.bottom()),
                                    ),
                                    CornerRadius::ZERO,
                                    col,
                                );
                            }
                        }
                    });
            });
    }
}

fn push_ring(buf: &mut VecDeque<f32>, val: f32) {
    if buf.len() >= MAX_SAMPLES {
        buf.pop_front();
    }
    buf.push_back(val);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_hud_tracks_stats_and_logs_slow_frames() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let log_path = tmp.path().join("app.log");
        let mut hud = PerfHud::new(true, Some(log_path.clone()));

        for i in 0..20 {
            let ms = if i == 19 { 24.5 } else { 2.0 };
            hud.record_frame(ms, Some(ms + 0.5), 4, 512 * 1024);
        }
        let s = hud.stats();
        assert_eq!(s.total_frames, 20);
        assert_eq!(s.slow_frame_count, 1);
        assert!((s.max_update_ms - 24.5).abs() < 0.01);
        assert_eq!(s.tex_count, 4);
        assert!((s.tex_kb - 512.0).abs() < 0.1);

        let log_text = std::fs::read_to_string(&log_path).expect("slow frame log written");
        assert!(log_text.contains("PERF-HUD slow frame"));
        assert!(log_text.contains("24.50ms"));
    }
}
