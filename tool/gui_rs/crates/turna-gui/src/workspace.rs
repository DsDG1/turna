//! Dockable, stackable, and floatable multi-window workspace manager (`egui_dock`).
//!
//! Replaces the fixed column-based `ActiveView` + side-panel shell with a unified
//! window/tab workspace supporting:
//! - Drag-and-drop tab stacking, horizontal/vertical splitting, and tear-off floating windows
//! - Built-in workspace presets (Authoring / AI Workshop / Quality Review / Floating Studio)
//! - Persistent layout serialization to `<config_dir>/workspace_layout.json`
//! - Turna design-system theming (`TurnaPalette`)

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, Context, CornerRadius, Id, Margin, Stroke};
use egui_dock::{DockState, NodeIndex, Style, SurfaceIndex, TabStyle};
use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::theme::{current_theme_compact, current_theme_mode, soft_tint, ThemeMode, TurnaPalette};

/// All first-class dockable / stackable / floatable panes in Turna Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Pane {
    CourseTree = 0,
    Editor = 1,
    Teacher = 2,
    Workshop = 3,
    Overview = 4,
    Resources = 5,
    Copilot = 6,
    Validation = 7,
}

impl Pane {
    pub const ALL: [Pane; 8] = [
        Pane::CourseTree,
        Pane::Editor,
        Pane::Teacher,
        Pane::Workshop,
        Pane::Overview,
        Pane::Resources,
        Pane::Copilot,
        Pane::Validation,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Pane::CourseTree => "课程树",
            Pane::Editor => "编辑器",
            Pane::Teacher => "教师试做",
            Pane::Workshop => "AI 工坊",
            Pane::Overview => "课程总览",
            Pane::Resources => "资源库",
            Pane::Copilot => "助手",
            Pane::Validation => "校验问题",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Pane::CourseTree => Icon::Layers,
            Pane::Editor => Icon::Pencil,
            Pane::Teacher => Icon::GraduationCap,
            Pane::Workshop => Icon::Sparkles,
            Pane::Overview => Icon::Map,
            Pane::Resources => Icon::Library,
            Pane::Copilot => Icon::Bot,
            Pane::Validation => Icon::AlertTriangle,
        }
    }

    pub fn accent(self, p: &TurnaPalette) -> Color32 {
        match self {
            Pane::CourseTree => p.domain_tree,
            Pane::Editor => p.domain_editor,
            Pane::Teacher => p.domain_teacher,
            Pane::Workshop => p.domain_workshop,
            Pane::Overview => p.domain_overview,
            Pane::Resources => p.domain_resources,
            Pane::Copilot => p.domain_copilot,
            Pane::Validation => p.domain_validation,
        }
    }

    #[inline]
    pub const fn bit(self) -> u16 {
        1u16 << (self as u8)
    }

    pub fn rail_tooltip(self) -> &'static str {
        match self {
            Pane::CourseTree => {
                "课程树 (Ctrl+B) — 章节 / 单元 / 课时三级大纲与批量编排\n右键可浮窗或关闭"
            }
            Pane::Editor => {
                "编辑器 (Ctrl+1) — 节点属性、视觉蓝图、17 种互动题型与 JSON 源码\n右键可浮窗或关闭"
            }
            Pane::Teacher => {
                "教师试做 (Ctrl+5) — 沉浸式课堂试做、内联出题与词库核对\n右键可浮窗或关闭"
            }
            Pane::Workshop => {
                "AI 工坊 (Ctrl+2) — 教材切章抽取、知识池与多阶段 AI 创作流水线\n右键可浮窗或关闭"
            }
            Pane::Overview => {
                "课程总览 (Ctrl+3) — 课程结构指标、资源覆盖率、质量均值与健康体检\n右键可浮窗或关闭"
            }
            Pane::Resources => {
                "资源库 (Ctrl+4) — 词汇、常用表达、语法点与 Git 协同资源库\n右键可浮窗或关闭"
            }
            Pane::Copilot => "智能助手 Copilot (Ctrl+J)",
            Pane::Validation => "校验与 Lint 问题 (Ctrl+Shift+M)",
        }
    }

    #[allow(dead_code)]
    pub fn subtitle(self) -> &'static str {
        match self {
            Pane::CourseTree => "章节 / 单元 / 课时三级大纲与批量编排",
            Pane::Editor => "节点属性、视觉蓝图、17 种互动题型与 JSON 源码",
            Pane::Teacher => "沉浸式课堂试做、内联出题与词库核对",
            Pane::Workshop => "教材切章抽取、知识池与多阶段 AI 创作流水线",
            Pane::Overview => "课程结构指标、资源覆盖率、质量均值与健康体检",
            Pane::Resources => "词汇、常用表达、语法点与 Git 协同资源库",
            Pane::Copilot => "上下文感知建议、斜杠指令与目标沙箱",
            Pane::Validation => "Schema 校验与 Lint 问题定位与 AI 修复",
        }
    }

    pub fn shortcut_hint(self) -> Option<&'static str> {
        match self {
            Pane::CourseTree => Some("Ctrl+B"),
            Pane::Editor => Some("Ctrl+1"),
            Pane::Workshop => Some("Ctrl+2"),
            Pane::Overview => Some("Ctrl+3"),
            Pane::Resources => Some("Ctrl+4"),
            Pane::Teacher => Some("Ctrl+5"),
            Pane::Copilot => Some("Ctrl+J"),
            Pane::Validation => Some("Ctrl+Shift+M"),
        }
    }

    pub fn id(self) -> Id {
        Id::unique(("turna_pane", self))
    }

    pub fn requires_loaded_course(self) -> bool {
        !matches!(self, Pane::Workshop | Pane::Copilot)
    }

    /// Semantic surface fill for each pane category so navigation/utility panels,
    /// preview stages, and primary authoring surfaces are visually distinct.
    pub fn body_fill(self, p: &TurnaPalette) -> Color32 {
        match self {
            Pane::CourseTree | Pane::Copilot | Pane::Validation => p.bg_sidebar,
            Pane::Teacher => p.bg_stage,
            Pane::Editor | Pane::Workshop | Pane::Overview | Pane::Resources => p.bg,
        }
    }

    pub fn default_floating_size(self) -> egui::Vec2 {
        match self {
            Pane::CourseTree => vec2(300.0, 560.0),
            Pane::Editor => vec2(680.0, 580.0),
            Pane::Teacher => vec2(440.0, 580.0),
            Pane::Workshop => vec2(760.0, 600.0),
            Pane::Overview => vec2(680.0, 540.0),
            Pane::Resources => vec2(680.0, 540.0),
            Pane::Copilot => vec2(340.0, 540.0),
            Pane::Validation => vec2(640.0, 260.0),
        }
    }
}

/// Built-in workspace layout presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WorkspacePreset {
    #[default]
    Authoring,
    AiWorkshop,
    QualityReview,
    FloatingStudio,
}

impl WorkspacePreset {
    pub const ALL: [WorkspacePreset; 4] = [
        WorkspacePreset::Authoring,
        WorkspacePreset::AiWorkshop,
        WorkspacePreset::QualityReview,
        WorkspacePreset::FloatingStudio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WorkspacePreset::Authoring => "精编模式（树 + 编辑 + 试做/助手）",
            WorkspacePreset::AiWorkshop => "AI 生产模式（树 + 工坊/编辑 + 助手）",
            WorkspacePreset::QualityReview => "质检发布模式（树 + 总览 + 校验 + 试做）",
            WorkspacePreset::FloatingStudio => "多窗浮层模式（自由浮动窗口组）",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            WorkspacePreset::Authoring => "精编",
            WorkspacePreset::AiWorkshop => "AI 生产",
            WorkspacePreset::QualityReview => "质检",
            WorkspacePreset::FloatingStudio => "多窗浮层",
        }
    }

    pub fn toolbar_label(self) -> &'static str {
        match self {
            WorkspacePreset::Authoring => "布局: 精编 ▾",
            WorkspacePreset::AiWorkshop => "布局: AI 生产 ▾",
            WorkspacePreset::QualityReview => "布局: 质检 ▾",
            WorkspacePreset::FloatingStudio => "布局: 多窗浮层 ▾",
        }
    }

    pub fn build_dock_state(self) -> DockState<Pane> {
        match self {
            WorkspacePreset::Authoring => {
                let mut state = DockState::new(vec![Pane::Editor]);
                let surface = state.main_surface_mut();
                let [center, _left] =
                    surface.split_left(NodeIndex::root(), 0.22, vec![Pane::CourseTree]);
                let [_editor, _right] =
                    surface.split_right(center, 0.70, vec![Pane::Teacher, Pane::Copilot]);
                state
            }
            WorkspacePreset::AiWorkshop => {
                let mut state = DockState::new(vec![Pane::Workshop, Pane::Editor]);
                let surface = state.main_surface_mut();
                let [center, _left] =
                    surface.split_left(NodeIndex::root(), 0.20, vec![Pane::CourseTree]);
                let [_main, _right] = surface.split_right(center, 0.72, vec![Pane::Copilot]);
                state
            }
            WorkspacePreset::QualityReview => {
                let mut state = DockState::new(vec![Pane::Overview, Pane::Editor]);
                let surface = state.main_surface_mut();
                let [center, _left] =
                    surface.split_left(NodeIndex::root(), 0.22, vec![Pane::CourseTree]);
                let [mid, _right] = surface.split_right(center, 0.70, vec![Pane::Teacher]);
                let [_top, _bottom] = surface.split_below(mid, 0.70, vec![Pane::Validation]);
                state
            }
            WorkspacePreset::FloatingStudio => {
                let mut state = DockState::new(vec![Pane::Editor]);
                let tree_surface = state.add_window(vec![Pane::CourseTree]);
                if let Some(ws) = state.get_window_state_mut(tree_surface) {
                    ws.set_position(pos2(36.0, 96.0));
                    ws.set_size(vec2(290.0, 560.0));
                }
                let teacher_surface = state.add_window(vec![Pane::Teacher, Pane::Copilot]);
                if let Some(ws) = state.get_window_state_mut(teacher_surface) {
                    ws.set_position(pos2(880.0, 96.0));
                    ws.set_size(vec2(420.0, 560.0));
                }
                state
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PersistedWorkspace {
    version: u32,
    active_preset: WorkspacePreset,
    dock_state: DockState<Pane>,
}

const WORKSPACE_LAYOUT_VERSION: u32 = 1;

/// `egui::Rect::NOTHING` and `Rect::EVERYTHING` use `±f32::INFINITY`, which `serde_json`
/// encodes as `null` and then refuses to deserialize back into `f32`. Normalize those
/// runtime layout rects to finite numbers so `DockState<Pane>` round-trips cleanly in JSON.
fn sanitize_dock_json(val: &mut serde_json::Value, parent_key: Option<&str>) {
    match val {
        serde_json::Value::Object(map) => {
            if parent_key == Some("bounds") && map.contains_key("min") && map.contains_key("max") {
                if let Some(min) = map.get_mut("min") {
                    replace_null_coords(min, -1_000_000.0);
                }
                if let Some(max) = map.get_mut("max") {
                    replace_null_coords(max, 1_000_000.0);
                }
                return;
            }
            if matches!(parent_key, Some("rect") | Some("viewport"))
                && map.contains_key("min")
                && map.contains_key("max")
            {
                if let Some(min) = map.get_mut("min") {
                    replace_null_coords(min, 0.0);
                }
                if let Some(max) = map.get_mut("max") {
                    replace_null_coords(max, 0.0);
                }
                return;
            }
            for (k, v) in map.iter_mut() {
                sanitize_dock_json(v, Some(k.as_str()));
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                sanitize_dock_json(item, None);
            }
        }
        _ => {}
    }
}

fn replace_null_coords(val: &mut serde_json::Value, fallback: f64) {
    if let serde_json::Value::Object(map) = val {
        for coord in ["x", "y"] {
            if matches!(map.get(coord), Some(serde_json::Value::Null)) {
                map.insert(coord.to_string(), serde_json::json!(fallback));
            }
        }
    }
}

fn serialize_workspace(payload: &PersistedWorkspace) -> Result<String, serde_json::Error> {
    let mut val = serde_json::to_value(payload)?;
    sanitize_dock_json(&mut val, None);
    serde_json::to_string_pretty(&val)
}

pub struct WorkspaceState {
    pub dock_state: DockState<Pane>,
    pub active_preset: WorkspacePreset,
    float_cascade: usize,
    layout_path_override: Option<PathBuf>,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            dock_state: WorkspacePreset::Authoring.build_dock_state(),
            active_preset: WorkspacePreset::Authoring,
            float_cascade: 0,
            layout_path_override: None,
        }
    }
}

struct WorkspaceSaveJob {
    path: PathBuf,
    payload: PersistedWorkspace,
}

enum WorkspaceWriteCmd {
    Save(Box<WorkspaceSaveJob>),
    Flush(mpsc::Sender<()>),
}

static WORKSPACE_WRITER: OnceLock<mpsc::Sender<WorkspaceWriteCmd>> = OnceLock::new();

fn write_persisted_workspace(path: &Path, payload: &PersistedWorkspace) {
    if let Ok(json) = serialize_workspace(payload) {
        let _ = crate::settings::atomic_write_file(path, json.as_bytes());
    }
}

fn workspace_writer() -> &'static mpsc::Sender<WorkspaceWriteCmd> {
    WORKSPACE_WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<WorkspaceWriteCmd>();
        let _ = std::thread::Builder::new()
            .name("turna-workspace-writer".to_string())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut latest = match first {
                        WorkspaceWriteCmd::Save(job) => job,
                        WorkspaceWriteCmd::Flush(ack) => {
                            let _ = ack.send(());
                            continue;
                        }
                    };
                    let mut flush_ack: Option<mpsc::Sender<()>> = None;
                    // Coalesce bursts of pane toggles / drags within 150ms into a single disk write
                    let deadline = Instant::now() + Duration::from_millis(150);
                    loop {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        match rx.recv_timeout(rem) {
                            Ok(WorkspaceWriteCmd::Save(newer)) => {
                                if newer.path != latest.path {
                                    write_persisted_workspace(&latest.path, &latest.payload);
                                }
                                latest = newer;
                            }
                            Ok(WorkspaceWriteCmd::Flush(ack)) => {
                                flush_ack = Some(ack);
                                break;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout)
                            | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    write_persisted_workspace(&latest.path, &latest.payload);
                    if let Some(ack) = flush_ack {
                        let _ = ack.send(());
                    }
                }
            });
        tx
    })
}

impl WorkspaceState {
    #[cfg(test)]
    pub(crate) fn with_layout_path(path: PathBuf) -> Self {
        Self {
            layout_path_override: Some(path),
            ..Self::default()
        }
    }

    pub fn layout_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "turna", "TurnaCourseEditor")
            .map(|d| d.config_dir().join("workspace_layout.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::layout_path() else {
            return Self::default();
        };
        Self::load_from_path(&path)
    }

    fn load_from_path(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<PersistedWorkspace>(&raw) {
            Ok(persisted) if persisted.version == WORKSPACE_LAYOUT_VERSION => Self {
                dock_state: persisted.dock_state,
                active_preset: persisted.active_preset,
                float_cascade: 0,
                layout_path_override: None,
            },
            _ => {
                let backup = path.with_file_name(format!(
                    "workspace_layout.corrupt-{}.json",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ));
                let _ = fs::rename(path, backup);
                Self::default()
            }
        }
    }

    /// Synchronously serialize and persist workspace layout (used on shutdown and in deterministic tests).
    pub fn save_sync(&self) {
        let Some(path) = self.layout_path_override.clone().or_else(Self::layout_path) else {
            return;
        };
        let payload = PersistedWorkspace {
            version: WORKSPACE_LAYOUT_VERSION,
            active_preset: self.active_preset,
            dock_state: self.dock_state.clone(),
        };
        write_persisted_workspace(&path, &payload);
    }

    /// Persist workspace layout without blocking the UI thread (debounced/coalesced on a
    /// background writer thread in normal sessions; synchronous when a test path override is active).
    pub fn save(&self) {
        if self.layout_path_override.is_some() {
            self.save_sync();
            return;
        }
        let Some(path) = Self::layout_path() else {
            return;
        };
        let payload = PersistedWorkspace {
            version: WORKSPACE_LAYOUT_VERSION,
            active_preset: self.active_preset,
            dock_state: self.dock_state.clone(),
        };
        let _ = workspace_writer().send(WorkspaceWriteCmd::Save(Box::new(WorkspaceSaveJob {
            path,
            payload,
        })));
    }

    /// Wait briefly for queued background layout writes to finish before a synchronous final save.
    pub fn flush_writes(&self) {
        if self.layout_path_override.is_some() {
            return;
        }
        if let Some(tx) = WORKSPACE_WRITER.get() {
            let (ack_tx, ack_rx) = mpsc::channel();
            if tx.send(WorkspaceWriteCmd::Flush(ack_tx)).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_secs(2));
            }
        }
    }

    pub fn is_open(&self, pane: Pane) -> bool {
        self.dock_state.find_tab(&pane).is_some()
    }

    /// Compute a bitmask of all open panes once per frame to avoid repeated tab-tree scans.
    pub fn open_panes_mask(&self) -> u16 {
        let mut mask = 0u16;
        for pane in Pane::ALL {
            if self.dock_state.find_tab(&pane).is_some() {
                mask |= pane.bit();
            }
        }
        mask
    }

    /// Return the semantic ContextBus surface id corresponding to the currently focused pane.
    pub fn focused_surface_name(&self) -> &'static str {
        if let Some(path) = self.dock_state.focused_leaf() {
            if let Ok(leaf) = self.dock_state.leaf(path) {
                if let Some(pane) = leaf.tabs.get(leaf.active.0) {
                    return match pane {
                        Pane::CourseTree => "tree",
                        Pane::Editor => "editor",
                        Pane::Teacher => "teacher",
                        Pane::Workshop => "workshop",
                        Pane::Overview => "overview",
                        Pane::Resources => "resources",
                        Pane::Copilot => "copilot",
                        Pane::Validation => "validation",
                    };
                }
            }
        }
        "editor"
    }

    /// Focuses `pane` if already present anywhere (docked or floating), otherwise opens it
    /// in a sensible default location.
    pub fn focus_or_open(&mut self, pane: Pane) {
        if let Some(path) = self.dock_state.find_tab(&pane) {
            let _ = self.dock_state.set_active_tab(path);
            self.dock_state
                .set_focused_node_and_surface(path.node_path());
            return;
        }

        // Insert into a semantically appropriate spot
        match pane {
            Pane::CourseTree => {
                if self.dock_state.main_surface().is_empty() {
                    self.dock_state.push_to_first_leaf(pane);
                } else {
                    self.dock_state.main_surface_mut().split_left(
                        NodeIndex::root(),
                        0.22,
                        vec![pane],
                    );
                }
            }
            Pane::Validation => {
                if self.dock_state.main_surface().is_empty() {
                    self.dock_state.push_to_first_leaf(pane);
                } else {
                    self.dock_state.main_surface_mut().split_below(
                        NodeIndex::root(),
                        0.74,
                        vec![pane],
                    );
                }
            }
            Pane::Copilot => {
                if self.dock_state.main_surface().is_empty() {
                    self.dock_state.push_to_first_leaf(pane);
                } else {
                    self.dock_state.main_surface_mut().split_right(
                        NodeIndex::root(),
                        0.76,
                        vec![pane],
                    );
                }
            }
            _ => {
                if self.dock_state.focused_leaf().is_some() {
                    self.dock_state.push_to_focused_leaf(pane);
                } else {
                    self.dock_state.push_to_first_leaf(pane);
                }
            }
        }

        if let Some(path) = self.dock_state.find_tab(&pane) {
            let _ = self.dock_state.set_active_tab(path);
            self.dock_state
                .set_focused_node_and_surface(path.node_path());
        }
    }

    pub fn toggle_pane(&mut self, pane: Pane) {
        if let Some(loc) = self.dock_state.find_tab(&pane) {
            let _ = self.dock_state.remove_tab(loc);
        } else {
            self.focus_or_open(pane);
        }
    }

    /// Opens `pane` as an independent draggable floating window.
    /// If it is already docked elsewhere, moves it out into a floating window.
    pub fn open_floating(&mut self, pane: Pane) {
        if let Some(path) = self.dock_state.find_tab(&pane) {
            if path.surface != SurfaceIndex::main() {
                let _ = self.dock_state.set_active_tab(path);
                self.dock_state
                    .set_focused_node_and_surface(path.node_path());
                return;
            }
            let _ = self.dock_state.remove_tab(path);
        }

        let offset = (self.float_cascade % 6) as f32 * 28.0;
        self.float_cascade = self.float_cascade.wrapping_add(1);
        let surface_idx = self.dock_state.add_window(vec![pane]);
        if let Some(ws) = self.dock_state.get_window_state_mut(surface_idx) {
            ws.set_position(pos2(120.0 + offset, 110.0 + offset));
            ws.set_size(pane.default_floating_size());
        }
    }

    /// Adds `pane` directly into a specific `(surface, node)` leaf (used by tab-bar `+` popup).
    pub fn add_pane_to_leaf(&mut self, surface: SurfaceIndex, node: NodeIndex, pane: Pane) {
        if let Some(loc) = self.dock_state.find_tab(&pane) {
            let _ = self.dock_state.remove_tab(loc);
        }
        self.dock_state
            .set_focused_node_and_surface(egui_dock::NodePath::new(surface, node));
        self.dock_state.push_to_focused_leaf(pane);
        if let Some(loc) = self.dock_state.find_tab(&pane) {
            let _ = self.dock_state.set_active_tab(loc);
        }
    }

    pub fn apply_preset(&mut self, preset: WorkspacePreset) {
        self.active_preset = preset;
        self.dock_state = preset.build_dock_state();
        self.save();
    }

    pub fn reset_layout(&mut self) {
        self.apply_preset(self.active_preset);
    }

    /// Keep any floating dock windows reachable when the main viewport shrinks steplessly.
    pub fn clamp_floating_windows(&mut self, viewport: egui::Rect) {
        let max_w = (viewport.width() - 24.0).max(240.0);
        let max_h = (viewport.height() - 48.0).max(200.0);
        let surface_count = self.dock_state.surfaces_count();
        for idx in 1..surface_count {
            let surf = SurfaceIndex(idx);
            if let Some(ws) = self.dock_state.get_window_state_mut(surf) {
                let rect = ws.rect();
                let new_w = rect.width().min(max_w).max(220.0_f32.min(max_w));
                let new_h = rect.height().min(max_h).max(180.0_f32.min(max_h));
                let new_x = rect.min.x.clamp(
                    viewport.left() + 8.0,
                    (viewport.right() - new_w - 8.0).max(viewport.left() + 8.0),
                );
                let new_y = rect.min.y.clamp(
                    viewport.top() + 8.0,
                    (viewport.bottom() - new_h - 8.0).max(viewport.top() + 8.0),
                );
                if (new_w - rect.width()).abs() > 1.0 || (new_h - rect.height()).abs() > 1.0 {
                    ws.set_size(vec2(new_w, new_h));
                }
                if (new_x - rect.min.x).abs() > 1.0 || (new_y - rect.min.y).abs() > 1.0 {
                    ws.set_position(pos2(new_x, new_y));
                }
            }
        }
    }
}

fn compute_dock_style(ctx: &Context, mode: ThemeMode, narrow: bool) -> Style {
    let p = TurnaPalette::for_mode(mode);
    let mut style = Style::from_egui(ctx.global_style().as_ref());

    style.dock_area_padding = Some(Margin::same(if narrow { 4 } else { 6 }));
    style.main_surface_border_stroke = Stroke::NONE;
    style.main_surface_border_rounding = CornerRadius::same(8);

    // Subtle canvas gutters between docked panes — soft separation without heavy frames
    style.separator.width = if narrow { 4.0 } else { 6.0 };
    style.separator.extra_interact_width = 4.0;
    style.separator.color_idle = p.bg_canvas;
    style.separator.color_hovered = p.border_strong;
    style.separator.color_dragged = p.accent;

    style.tab_bar.bg_fill = p.bg_chrome;
    style.tab_bar.height = 33.0;
    style.tab_bar.hline_color = p.border_subtle;
    style.tab_bar.corner_radius = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };

    style.tab.tab_body.bg_fill = p.bg;
    style.tab.tab_body.stroke = Stroke::new(1.0_f32, p.border_subtle);
    style.tab.tab_body.inner_margin = Margin::same(if narrow { 8 } else { 10 });
    style.tab.tab_body.corner_radius = CornerRadius {
        nw: 0,
        ne: 0,
        sw: 8,
        se: 8,
    };

    // Active (selected in leaf, not necessarily focused)
    style.tab.active.bg_fill = p.bg;
    style.tab.active.text_color = p.text;
    style.tab.active.outline_color = p.border_subtle;
    style.tab.active.corner_radius = CornerRadius {
        nw: 6,
        ne: 6,
        sw: 0,
        se: 0,
    };

    // Focused (selected in currently focused leaf) — soft elevation instead of bright outline
    style.tab.focused.bg_fill = p.bg_elevated;
    style.tab.focused.text_color = p.text;
    style.tab.focused.outline_color = p.border;
    style.tab.focused.corner_radius = style.tab.active.corner_radius;

    // Inactive
    style.tab.inactive.bg_fill = Color32::TRANSPARENT;
    style.tab.inactive.text_color = p.text_muted;
    style.tab.inactive.outline_color = Color32::TRANSPARENT;
    style.tab.inactive.corner_radius = style.tab.active.corner_radius;

    // Hovered
    style.tab.hovered.bg_fill = p.bg_surface;
    style.tab.hovered.text_color = p.text;
    style.tab.hovered.outline_color = Color32::TRANSPARENT;
    style.tab.hovered.corner_radius = style.tab.active.corner_radius;

    // Drop target overlay highlight
    style.overlay.selection_color = p.accent;
    style.overlay.hovered_leaf_highlight.color =
        Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 32);
    style.overlay.hovered_leaf_highlight.stroke = Stroke::new(1.2_f32, p.accent_text);

    style
}

fn compute_tab_overrides(base: &TabStyle, mode: ThemeMode) -> [TabStyle; 8] {
    let p = TurnaPalette::for_mode(mode);
    std::array::from_fn(|i| {
        let pane = Pane::ALL[i];
        let fill = pane.body_fill(&p);
        let accent = pane.accent(&p);
        let mut ts = base.clone();
        ts.tab_body.bg_fill = fill;
        ts.active.bg_fill = fill;
        ts.active.outline_color = p.border_subtle;
        ts.focused.bg_fill = p.soft_surface(accent);
        ts.focused.text_color = p.text;
        ts.focused.outline_color = soft_tint(accent, 90);
        ts
    })
}

/// Per-app cache of `egui_dock::Style` and all 8 per-pane `TabStyle` overrides,
/// invalidated only when `(ThemeMode, narrow, compact)` changes.
#[derive(Default)]
pub struct CachedDockStyles {
    key: Option<(ThemeMode, bool, bool)>,
    dock_style: Option<Style>,
    tab_overrides: Option<[TabStyle; 8]>,
}

impl CachedDockStyles {
    pub fn get_style_and_tab_overrides(&mut self, ctx: &Context) -> (Style, &[TabStyle; 8]) {
        let mode = current_theme_mode(ctx);
        let narrow = ctx.content_rect().width() < 860.0;
        let compact = current_theme_compact(ctx);
        let key = (mode, narrow, compact);
        if self.key != Some(key) || self.dock_style.is_none() || self.tab_overrides.is_none() {
            let style = compute_dock_style(ctx, mode, narrow);
            let overrides = compute_tab_overrides(&style.tab, mode);
            self.key = Some(key);
            self.dock_style = Some(style);
            self.tab_overrides = Some(overrides);
        }
        (
            self.dock_style.as_ref().expect("dock style cached").clone(),
            self.tab_overrides.as_ref().expect("tab overrides cached"),
        )
    }
}

/// Builds an `egui_dock::Style` aligned with the active `TurnaPalette`, cached per thread
/// by `(ThemeMode, narrow, compact)` so steady frames avoid rebuilding from `egui::Style`.
#[allow(dead_code)]
pub fn build_dock_style(ctx: &Context) -> Style {
    type DockStyleCacheEntry = ((ThemeMode, bool, bool), Style);
    thread_local! {
        static CACHE: RefCell<Option<DockStyleCacheEntry>> = const { RefCell::new(None) };
    }
    let mode = current_theme_mode(ctx);
    let narrow = ctx.content_rect().width() < 860.0;
    let compact = current_theme_compact(ctx);
    let key = (mode, narrow, compact);
    CACHE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some((cached_key, cached_style)) = slot.as_ref() {
            if *cached_key == key {
                return cached_style.clone();
            }
        }
        let style = compute_dock_style(ctx, mode, narrow);
        *slot = Some((key, style.clone()));
        style
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_workspace_layout_is_backed_up_and_reset() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workspace_layout.json");
        fs::write(&path, "{ definitely not valid json").unwrap();
        let ws = WorkspaceState::load_from_path(&path);
        assert_eq!(ws.active_preset, WorkspacePreset::Authoring);
        assert!(!path.exists(), "corrupt layout should be moved aside");
        let backups: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("workspace_layout.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "expected corrupt backup, got {backups:?}");
    }

    #[test]
    fn presets_contain_expected_panes() {
        let auth = WorkspacePreset::Authoring.build_dock_state();
        assert!(auth.find_tab(&Pane::CourseTree).is_some());
        assert!(auth.find_tab(&Pane::Editor).is_some());
        assert!(auth.find_tab(&Pane::Teacher).is_some());
        assert!(auth.find_tab(&Pane::Copilot).is_some());

        let ai = WorkspacePreset::AiWorkshop.build_dock_state();
        assert!(ai.find_tab(&Pane::Workshop).is_some());
        assert!(ai.find_tab(&Pane::Editor).is_some());
        assert!(ai.find_tab(&Pane::Copilot).is_some());

        let qr = WorkspacePreset::QualityReview.build_dock_state();
        assert!(qr.find_tab(&Pane::Overview).is_some());
        assert!(qr.find_tab(&Pane::Validation).is_some());
        assert!(qr.find_tab(&Pane::Teacher).is_some());

        let fl = WorkspacePreset::FloatingStudio.build_dock_state();
        assert!(fl.find_tab(&Pane::Editor).is_some());
        let tree_path = fl.find_tab(&Pane::CourseTree).expect("floating tree");
        assert_ne!(tree_path.surface, SurfaceIndex::main());
    }

    #[test]
    fn toggle_focus_and_float_do_not_duplicate_panes() {
        let mut ws = WorkspaceState::default();
        assert!(!ws.is_open(Pane::Overview));

        ws.focus_or_open(Pane::Overview);
        assert!(ws.is_open(Pane::Overview));
        ws.focus_or_open(Pane::Overview);

        // Toggle closes it
        ws.toggle_pane(Pane::Overview);
        assert!(!ws.is_open(Pane::Overview));

        // Open as floating window
        ws.open_floating(Pane::Validation);
        let val_path = ws
            .dock_state
            .find_tab(&Pane::Validation)
            .expect("floating validation");
        assert_ne!(val_path.surface, SurfaceIndex::main());

        // Move already-docked pane into floating window
        ws.open_floating(Pane::Teacher);
        let teacher_path = ws
            .dock_state
            .find_tab(&Pane::Teacher)
            .expect("floating teacher");
        assert_ne!(teacher_path.surface, SurfaceIndex::main());
    }

    #[test]
    fn dock_state_json_round_trip() {
        let mut ws = WorkspaceState::default();
        ws.open_floating(Pane::Validation);
        let payload = PersistedWorkspace {
            version: WORKSPACE_LAYOUT_VERSION,
            active_preset: ws.active_preset,
            dock_state: ws.dock_state.clone(),
        };
        let json = serialize_workspace(&payload).expect("serialize");
        let restored: PersistedWorkspace = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored.active_preset, WorkspacePreset::Authoring);
        assert!(restored.dock_state.find_tab(&Pane::Editor).is_some());
        let restored_val = restored
            .dock_state
            .find_tab(&Pane::Validation)
            .expect("restored floating validation");
        assert_ne!(restored_val.surface, SurfaceIndex::main());
    }
}
