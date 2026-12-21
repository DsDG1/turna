//! Command Palette (`Ctrl+K`) for rapid view switching, action dispatch, and node jump.

use egui::{Context, Key, RichText, ScrollArea, TextEdit};
use turna_course_core::CourseStore;
use turna_experience::{route_user_intent_meta, SLASH_COMMANDS};

use crate::theme::palette;
use crate::ui_kit::{flexible_scroll_height, responsive_window, soft_badge};
use crate::views::SelectedNode;
use crate::workspace::WorkspacePreset;

#[derive(Debug, Clone)]
pub enum PaletteAction {
    SwitchEditor,
    SwitchWorkshop,
    SwitchOverview,
    SwitchResources,
    SwitchTeacher,
    ToggleValidationPane,
    ApplyWorkspacePreset(WorkspacePreset),
    ResetWorkspaceLayout,
    OpenCoursePlan,
    OpenDeliveryCheck,
    OpenAudioGenerator,
    OpenWebPreview,
    ToggleCopilot,
    RunSoftAutopilot,
    OpenCourseDir,
    NewCourse,
    ImportAnkiApkg,
    TriggerVoiceInput,
    SaveCourse,
    ValidateCourse,
    RunHealthAudit,
    OpenSettings,
    ToggleTheme,
    ToggleSidebar,
    SelectNode(SelectedNode),
    ExecuteIntent(String),
}

struct PaletteItem {
    category: &'static str,
    title: String,
    subtitle: String,
    search_low: String,
    action: PaletteAction,
}

fn hash_recent_intents(recent_intents: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    recent_intents.len().hash(&mut h);
    for rec in recent_intents.iter().rev().take(6) {
        rec.hash(&mut h);
    }
    h.finish()
}

#[derive(Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_idx: usize,
    pub focus_requested: bool,
    /// `(is_loaded, structure_revision, resources_revision, recent_intents_hash)`
    cached_items_key: Option<(bool, u64, u64, u64)>,
    cached_items: Vec<PaletteItem>,
    cached_filter_items_key: Option<(bool, u64, u64, u64)>,
    cached_filter_query: String,
    cached_filtered_indices: Vec<usize>,
    /// `(store.revision(), trimmed_query)`
    cached_intent_key: Option<(u64, String)>,
    cached_intent_item: Option<PaletteItem>,
}

impl CommandPaletteState {
    pub fn trigger_open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected_idx = 0;
        self.focus_requested = true;
        self.cached_filter_items_key = None;
        self.cached_intent_key = None;
    }

    fn ensure_items(
        &mut self,
        store: &CourseStore,
        recent_intents: &[String],
    ) -> (bool, u64, u64, u64) {
        let recent_hash = hash_recent_intents(recent_intents);
        let key = (
            store.is_loaded(),
            store.structure_revision(),
            store.resources_revision(),
            recent_hash,
        );
        if self.cached_items_key == Some(key) {
            return key;
        }
        let mk = |category: &'static str,
                  title: String,
                  subtitle: String,
                  action: PaletteAction|
         -> PaletteItem {
            let search_low = format!("{category} {title} {subtitle}").to_lowercase();
            PaletteItem {
                category,
                title,
                subtitle,
                search_low,
                action,
            }
        };
        let mut items = vec![
            mk(
                "窗口",
                "打开 / 聚焦编辑器窗口".to_string(),
                "Ctrl+1".to_string(),
                PaletteAction::SwitchEditor,
            ),
            mk(
                "窗口",
                "打开 / 聚焦 AI 课程工坊窗口 (四阶段画布)".to_string(),
                "Ctrl+2".to_string(),
                PaletteAction::SwitchWorkshop,
            ),
            mk(
                "动作",
                "打开整门课程规划窗口".to_string(),
                "纲领导入与逐节生成".to_string(),
                PaletteAction::OpenCoursePlan,
            ),
            mk(
                "发布",
                "定稿与媒体硬门检查".to_string(),
                "同 ID Diff + 媒体清单硬门 + Markdown 报告".to_string(),
                PaletteAction::OpenDeliveryCheck,
            ),
            mk(
                "媒体",
                "生成听力音频 (MiniMax TTS)".to_string(),
                "t2a_v2 批量合成 MP3".to_string(),
                PaletteAction::OpenAudioGenerator,
            ),
            mk(
                "发布",
                "网页预览与 SSH 发布".to_string(),
                "生成静态题目审校页".to_string(),
                PaletteAction::OpenWebPreview,
            ),
            mk(
                "Copilot",
                "打开 / 收起右侧 Copilot 建议面板".to_string(),
                "Ctrl+J".to_string(),
                PaletteAction::ToggleCopilot,
            ),
            mk(
                "Copilot",
                "运行 Soft Autopilot 安全规范化".to_string(),
                "补齐缺失 ID / 修剪空白 / 引用去重".to_string(),
                PaletteAction::RunSoftAutopilot,
            ),
            mk(
                "窗口",
                "打开 / 聚焦课程总览与体检窗口".to_string(),
                "Ctrl+3".to_string(),
                PaletteAction::SwitchOverview,
            ),
            mk(
                "窗口",
                "打开 / 聚焦语言资源库窗口".to_string(),
                "Ctrl+4".to_string(),
                PaletteAction::SwitchResources,
            ),
            mk(
                "窗口",
                "打开 / 聚焦教师试做窗口".to_string(),
                "Ctrl+5".to_string(),
                PaletteAction::SwitchTeacher,
            ),
            mk(
                "窗口",
                "打开 / 关闭校验问题窗口".to_string(),
                "Ctrl+Shift+M".to_string(),
                PaletteAction::ToggleValidationPane,
            ),
            mk(
                "布局",
                "切换布局：精编模式（树 + 编辑 + 试做/助手）".to_string(),
                "工作区预设".to_string(),
                PaletteAction::ApplyWorkspacePreset(WorkspacePreset::Authoring),
            ),
            mk(
                "布局",
                "切换布局：AI 生产模式（树 + 工坊/编辑 + 助手）".to_string(),
                "工作区预设".to_string(),
                PaletteAction::ApplyWorkspacePreset(WorkspacePreset::AiWorkshop),
            ),
            mk(
                "布局",
                "切换布局：质检发布模式（树 + 总览 + 校验 + 试做）".to_string(),
                "工作区预设".to_string(),
                PaletteAction::ApplyWorkspacePreset(WorkspacePreset::QualityReview),
            ),
            mk(
                "布局",
                "切换布局：多窗浮层模式（自由浮动窗口组）".to_string(),
                "工作区预设".to_string(),
                PaletteAction::ApplyWorkspacePreset(WorkspacePreset::FloatingStudio),
            ),
            mk(
                "布局",
                "重置当前窗口布局".to_string(),
                "恢复预设默认排布".to_string(),
                PaletteAction::ResetWorkspaceLayout,
            ),
            mk(
                "动作",
                "打开课程目录...".to_string(),
                "加载本地课程".to_string(),
                PaletteAction::OpenCourseDir,
            ),
            mk(
                "动作",
                "新建课程目录...".to_string(),
                "初始化示例课程脚手架".to_string(),
                PaletteAction::NewCourse,
            ),
            mk(
                "导入",
                "导入 Anki 牌组 (.apkg)...".to_string(),
                "解析 ZIP/SQLite 卡片并转为课程章节".to_string(),
                PaletteAction::ImportAnkiApkg,
            ),
            mk(
                "动作",
                "保存课程 (含校验，失败保留编辑)".to_string(),
                "Ctrl+S".to_string(),
                PaletteAction::SaveCourse,
            ),
            mk(
                "动作",
                "运行原生校验与 Lint".to_string(),
                "校验当前课程".to_string(),
                PaletteAction::ValidateCourse,
            ),
            mk(
                "动作",
                "执行课程体检扫描".to_string(),
                "空课/螺旋/阅读/听力/依赖环".to_string(),
                PaletteAction::RunHealthAudit,
            ),
            mk(
                "动作",
                "打开偏好与设置".to_string(),
                "Ctrl+,".to_string(),
                PaletteAction::OpenSettings,
            ),
            mk(
                "动作",
                "切换深色 / 浅色主题".to_string(),
                "外观".to_string(),
                PaletteAction::ToggleTheme,
            ),
            mk(
                "窗口",
                "打开 / 关闭课程树窗口".to_string(),
                "Ctrl+B".to_string(),
                PaletteAction::ToggleSidebar,
            ),
        ];

        if store.is_loaded() {
            for s in &store.bundle.sections {
                items.push(mk(
                    "章节",
                    format!("{} ({})", s.name, s.id),
                    s.level.clone().unwrap_or_default(),
                    PaletteAction::SelectNode(SelectedNode::Section(s.id.clone())),
                ));
                for u in &s.units {
                    items.push(mk(
                        "单元",
                        format!("{} / {}", s.name, u.name),
                        u.id.clone(),
                        PaletteAction::SelectNode(SelectedNode::Unit {
                            section_id: s.id.clone(),
                            unit_id: u.id.clone(),
                        }),
                    ));
                    for l in &u.lessons {
                        items.push(mk(
                            "课时",
                            format!("{} · {}", l.name, l.template_type().label()),
                            format!("{} / {} ({})", s.name, u.name, l.id),
                            PaletteAction::SelectNode(SelectedNode::Lesson {
                                section_id: s.id.clone(),
                                unit_id: u.id.clone(),
                                lesson_id: l.id.clone(),
                            }),
                        ));
                    }
                }
            }
        }

        for rec in recent_intents.iter().rev().take(6) {
            if !rec.trim().is_empty() {
                items.push(mk(
                    "最近指令",
                    rec.clone(),
                    "Experience OS 历史".to_string(),
                    PaletteAction::ExecuteIntent(rec.clone()),
                ));
            }
        }

        for &(cmd, desc) in SLASH_COMMANDS {
            items.push(mk(
                "斜杠技能",
                cmd.to_string(),
                desc.to_string(),
                PaletteAction::ExecuteIntent(cmd.to_string()),
            ));
        }

        self.cached_items = items;
        self.cached_items_key = Some(key);
        self.cached_filter_items_key = None;
        key
    }

    fn ensure_filtered(&mut self, store: &CourseStore, recent_intents: &[String]) {
        let items_key = self.ensure_items(store, recent_intents);
        let q_raw = self.query.trim();
        let filter_hit =
            self.cached_filter_items_key == Some(items_key) && self.cached_filter_query == q_raw;
        if !filter_hit {
            let q = q_raw.to_lowercase();
            self.cached_filtered_indices.clear();
            for (i, it) in self.cached_items.iter().enumerate() {
                if q.is_empty() || it.search_low.contains(&q) {
                    self.cached_filtered_indices.push(i);
                    if self.cached_filtered_indices.len() >= 50 {
                        break;
                    }
                }
            }
            self.cached_filter_items_key = Some(items_key);
            self.cached_filter_query.clear();
            self.cached_filter_query.push_str(q_raw);
        }

        let store_rev = store.revision();
        let intent_hit = self
            .cached_intent_key
            .as_ref()
            .is_some_and(|(rev, q)| *rev == store_rev && q == q_raw);
        if !intent_hit {
            self.cached_intent_item = if !q_raw.is_empty() {
                let meta = route_user_intent_meta(q_raw, store);
                let confirm_tag = if meta.requires_confirm_s04 {
                    " · S-04 需确认"
                } else {
                    ""
                };
                Some(PaletteItem {
                    category: "意图路由",
                    title: format!("✨ 执行 Experience OS 指令：{q_raw}"),
                    subtitle: format!("自然语言/斜杠路由{confirm_tag}"),
                    search_low: String::new(),
                    action: PaletteAction::ExecuteIntent(q_raw.to_string()),
                })
            } else {
                None
            };
            self.cached_intent_key = Some((store_rev, q_raw.to_string()));
        }
    }
}

pub fn show_command_palette(
    ctx: &Context,
    state: &mut CommandPaletteState,
    store: &CourseStore,
    allow_voice_skill: bool,
    recent_intents: &[String],
) -> Option<PaletteAction> {
    if !state.open {
        return None;
    }

    state.ensure_filtered(store, recent_intents);
    let total_filtered =
        state.cached_filtered_indices.len() + usize::from(state.cached_intent_item.is_some());

    if state.selected_idx >= total_filtered && total_filtered > 0 {
        state.selected_idx = total_filtered - 1;
    }

    fn get_item(s: &CommandPaletteState, idx: usize) -> Option<&PaletteItem> {
        if idx < s.cached_filtered_indices.len() {
            s.cached_items.get(s.cached_filtered_indices[idx])
        } else if idx == s.cached_filtered_indices.len() {
            s.cached_intent_item.as_ref()
        } else {
            None
        }
    }

    let mut chosen: Option<PaletteAction> = None;

    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        state.open = false;
        return None;
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowDown)) && total_filtered > 0 {
        state.selected_idx = (state.selected_idx + 1) % total_filtered;
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowUp)) && total_filtered > 0 {
        state.selected_idx = if state.selected_idx == 0 {
            total_filtered - 1
        } else {
            state.selected_idx - 1
        };
    }
    if ctx.input(|i| i.key_pressed(Key::Enter)) {
        if let Some(it) = get_item(state, state.selected_idx) {
            chosen = Some(it.action.clone());
            state.open = false;
        }
    }

    let mut open = state.open;
    let p = palette(ctx);
    let cp_w = (ctx.content_rect().width() - 32.0).clamp(280.0, 560.0);
    let cp_h = (ctx.content_rect().height() - 96.0).clamp(220.0, 390.0);
    responsive_window("命令面板 (Ctrl+K)", ctx, [cp_w, cp_h])
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 48.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mic_tip = if allow_voice_skill {
                        "离线语音输入命令（结果将填入搜索框，绝不自动按 Enter）"
                    } else {
                        "离线语音转写已关闭 — 请在 设置 → 体验 OS 中开启第 10 项开关"
                    };
                    if ui
                        .add_enabled(
                            allow_voice_skill,
                            egui::Button::image(
                                crate::icons::Icon::Mic.widget(14.0, p.text_secondary),
                            ),
                        )
                        .on_hover_text(mic_tip)
                        .clicked()
                    {
                        chosen = Some(PaletteAction::TriggerVoiceInput);
                    }
                    let resp = ui.add(
                        TextEdit::singleline(&mut state.query)
                            .hint_text("输入命令、/斜杠技能、视图名、自然语言或节点 ID...")
                            .desired_width(f32::INFINITY),
                    );
                    if state.focus_requested {
                        resp.request_focus();
                        state.focus_requested = false;
                    }
                });
            });
            ui.separator();

            ScrollArea::vertical()
                .max_height(flexible_scroll_height(ui, 12.0, 120.0))
                .id_salt("command_palette_scroll")
                .show_rows(ui, 24.0, total_filtered.max(1), |ui, row_range| {
                    if total_filtered == 0 {
                        ui.weak("无匹配命令或课程节点");
                    } else {
                        let start = row_range.start.min(total_filtered);
                        let end = row_range.end.min(total_filtered);
                        for idx in start..end {
                            let Some(it) = get_item(state, idx) else {
                                continue;
                            };
                            let is_sel = idx == state.selected_idx;
                            let cat_col = if it.category == "意图路由" {
                                p.warn
                            } else {
                                p.accent_text
                            };
                            let clicked = ui
                                .push_id(idx, |ui| {
                                    let row_bg = if is_sel {
                                        p.soft_chip_bg(p.accent)
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    let frame_resp = egui::Frame::new()
                                        .fill(row_bg)
                                        .corner_radius(egui::CornerRadius::same(4))
                                        .inner_margin(egui::Margin::symmetric(4, 1))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                soft_badge(ui, it.category, cat_col);
                                                let title_rt = if is_sel {
                                                    RichText::new(&it.title)
                                                        .strong()
                                                        .color(p.accent_text)
                                                } else {
                                                    RichText::new(&it.title).color(p.text)
                                                };
                                                let btn = ui.add(
                                                    egui::Label::new(title_rt)
                                                        .truncate()
                                                        .sense(egui::Sense::click()),
                                                );
                                                if !it.subtitle.is_empty() {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&it.subtitle)
                                                                .small()
                                                                .color(p.text_muted),
                                                        )
                                                        .truncate(),
                                                    );
                                                }
                                                btn.clicked()
                                            })
                                            .inner
                                        });
                                    let row_click = ui.interact(
                                        frame_resp.response.rect,
                                        ui.scope_id().with("cp_row_click"),
                                        egui::Sense::click(),
                                    );
                                    frame_resp.inner || row_click.clicked()
                                })
                                .inner;
                            if clicked {
                                chosen = Some(it.action.clone());
                                state.open = false;
                            }
                        }
                    }
                });
        });

    if chosen.is_none() {
        state.open = open;
    }
    chosen
}
