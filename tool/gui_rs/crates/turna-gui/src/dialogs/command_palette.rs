//! Command Palette (`Ctrl+K`) for rapid view switching, action dispatch, and node jump.

use egui::{Context, Key, RichText, ScrollArea, TextEdit};
use turna_course_core::CourseStore;
use turna_experience::{route_user_intent_meta, SLASH_COMMANDS};

use crate::theme::{BRAND_TEAL, WARN_AMBER};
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
    action: PaletteAction,
}

#[derive(Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_idx: usize,
    pub focus_requested: bool,
}

impl CommandPaletteState {
    pub fn trigger_open(&mut self) {
        self.open = true;
        self.query.clear();
        self.selected_idx = 0;
        self.focus_requested = true;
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

    let mut items = vec![
        PaletteItem {
            category: "窗口",
            title: "打开 / 聚焦编辑器窗口".to_string(),
            subtitle: "Ctrl+1".to_string(),
            action: PaletteAction::SwitchEditor,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 聚焦 AI 课程工坊窗口 (四阶段画布)".to_string(),
            subtitle: "Ctrl+2".to_string(),
            action: PaletteAction::SwitchWorkshop,
        },
        PaletteItem {
            category: "动作",
            title: "打开整门课程规划窗口".to_string(),
            subtitle: "纲领导入与逐节生成".to_string(),
            action: PaletteAction::OpenCoursePlan,
        },
        PaletteItem {
            category: "发布",
            title: "定稿与媒体硬门检查".to_string(),
            subtitle: "同 ID Diff + 媒体清单硬门 + Markdown 报告".to_string(),
            action: PaletteAction::OpenDeliveryCheck,
        },
        PaletteItem {
            category: "媒体",
            title: "生成听力音频 (MiniMax TTS)".to_string(),
            subtitle: "t2a_v2 批量合成 MP3".to_string(),
            action: PaletteAction::OpenAudioGenerator,
        },
        PaletteItem {
            category: "发布",
            title: "网页预览与 SSH 发布".to_string(),
            subtitle: "生成静态题目审校页".to_string(),
            action: PaletteAction::OpenWebPreview,
        },
        PaletteItem {
            category: "Copilot",
            title: "打开 / 收起右侧 Copilot 建议面板".to_string(),
            subtitle: "Ctrl+J".to_string(),
            action: PaletteAction::ToggleCopilot,
        },
        PaletteItem {
            category: "Copilot",
            title: "运行 Soft Autopilot 安全规范化".to_string(),
            subtitle: "补齐缺失 ID / 修剪空白 / 引用去重".to_string(),
            action: PaletteAction::RunSoftAutopilot,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 聚焦课程总览与体检窗口".to_string(),
            subtitle: "Ctrl+3".to_string(),
            action: PaletteAction::SwitchOverview,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 聚焦语言资源库窗口".to_string(),
            subtitle: "Ctrl+4".to_string(),
            action: PaletteAction::SwitchResources,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 聚焦教师试做窗口".to_string(),
            subtitle: "Ctrl+5".to_string(),
            action: PaletteAction::SwitchTeacher,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 关闭校验问题窗口".to_string(),
            subtitle: "Ctrl+Shift+M".to_string(),
            action: PaletteAction::ToggleValidationPane,
        },
        PaletteItem {
            category: "布局",
            title: "切换布局：精编模式（树 + 编辑 + 试做/助手）".to_string(),
            subtitle: "工作区预设".to_string(),
            action: PaletteAction::ApplyWorkspacePreset(WorkspacePreset::Authoring),
        },
        PaletteItem {
            category: "布局",
            title: "切换布局：AI 生产模式（树 + 工坊/编辑 + 助手）".to_string(),
            subtitle: "工作区预设".to_string(),
            action: PaletteAction::ApplyWorkspacePreset(WorkspacePreset::AiWorkshop),
        },
        PaletteItem {
            category: "布局",
            title: "切换布局：质检发布模式（树 + 总览 + 校验 + 试做）".to_string(),
            subtitle: "工作区预设".to_string(),
            action: PaletteAction::ApplyWorkspacePreset(WorkspacePreset::QualityReview),
        },
        PaletteItem {
            category: "布局",
            title: "切换布局：多窗浮层模式（自由浮动窗口组）".to_string(),
            subtitle: "工作区预设".to_string(),
            action: PaletteAction::ApplyWorkspacePreset(WorkspacePreset::FloatingStudio),
        },
        PaletteItem {
            category: "布局",
            title: "重置当前窗口布局".to_string(),
            subtitle: "恢复预设默认排布".to_string(),
            action: PaletteAction::ResetWorkspaceLayout,
        },
        PaletteItem {
            category: "动作",
            title: "打开课程目录...".to_string(),
            subtitle: "加载本地课程".to_string(),
            action: PaletteAction::OpenCourseDir,
        },
        PaletteItem {
            category: "动作",
            title: "新建课程目录...".to_string(),
            subtitle: "初始化示例课程脚手架".to_string(),
            action: PaletteAction::NewCourse,
        },
        PaletteItem {
            category: "导入",
            title: "导入 Anki 牌组 (.apkg)...".to_string(),
            subtitle: "解析 ZIP/SQLite 卡片并转为课程章节".to_string(),
            action: PaletteAction::ImportAnkiApkg,
        },
        PaletteItem {
            category: "动作",
            title: "保存课程 (含校验与回滚)".to_string(),
            subtitle: "Ctrl+S".to_string(),
            action: PaletteAction::SaveCourse,
        },
        PaletteItem {
            category: "动作",
            title: "运行原生校验与 Lint".to_string(),
            subtitle: "校验当前课程".to_string(),
            action: PaletteAction::ValidateCourse,
        },
        PaletteItem {
            category: "动作",
            title: "执行课程体检扫描".to_string(),
            subtitle: "空课/螺旋/阅读/听力/依赖环".to_string(),
            action: PaletteAction::RunHealthAudit,
        },
        PaletteItem {
            category: "动作",
            title: "打开偏好与设置".to_string(),
            subtitle: "Ctrl+,".to_string(),
            action: PaletteAction::OpenSettings,
        },
        PaletteItem {
            category: "动作",
            title: "切换深色 / 浅色主题".to_string(),
            subtitle: "外观".to_string(),
            action: PaletteAction::ToggleTheme,
        },
        PaletteItem {
            category: "窗口",
            title: "打开 / 关闭课程树窗口".to_string(),
            subtitle: "Ctrl+B".to_string(),
            action: PaletteAction::ToggleSidebar,
        },
    ];

    if store.is_loaded() {
        for s in &store.bundle.sections {
            items.push(PaletteItem {
                category: "章节",
                title: format!("{} ({})", s.name, s.id),
                subtitle: s.level.clone().unwrap_or_default(),
                action: PaletteAction::SelectNode(SelectedNode::Section(s.id.clone())),
            });
            for u in &s.units {
                items.push(PaletteItem {
                    category: "单元",
                    title: format!("{} / {}", s.name, u.name),
                    subtitle: u.id.clone(),
                    action: PaletteAction::SelectNode(SelectedNode::Unit {
                        section_id: s.id.clone(),
                        unit_id: u.id.clone(),
                    }),
                });
                for l in &u.lessons {
                    items.push(PaletteItem {
                        category: "课时",
                        title: format!("{} · {}", l.name, l.template_type().label()),
                        subtitle: format!("{} / {} ({})", s.name, u.name, l.id),
                        action: PaletteAction::SelectNode(SelectedNode::Lesson {
                            section_id: s.id.clone(),
                            unit_id: u.id.clone(),
                            lesson_id: l.id.clone(),
                        }),
                    });
                }
            }
        }
    }

    // Add recent session intents/skills when query is empty or matching
    for rec in recent_intents.iter().rev().take(6) {
        if !rec.trim().is_empty() {
            items.push(PaletteItem {
                category: "最近指令",
                title: rec.clone(),
                subtitle: "Experience OS 历史".to_string(),
                action: PaletteAction::ExecuteIntent(rec.clone()),
            });
        }
    }

    // Expose Experience OS slash commands directly inside Command Palette
    for &(cmd, desc) in SLASH_COMMANDS {
        items.push(PaletteItem {
            category: "斜杠技能",
            title: cmd.to_string(),
            subtitle: desc.to_string(),
            action: PaletteAction::ExecuteIntent(cmd.to_string()),
        });
    }

    let q_raw = state.query.trim().to_string();
    let q = q_raw.to_lowercase();
    let mut filtered: Vec<PaletteItem> = items
        .into_iter()
        .filter(|it| {
            q.is_empty()
                || it.title.to_lowercase().contains(&q)
                || it.subtitle.to_lowercase().contains(&q)
                || it.category.to_lowercase().contains(&q)
        })
        .take(50)
        .collect();

    // If user typed a slash command or natural language query, offer direct Experience OS routing
    if !q_raw.is_empty() {
        let meta = route_user_intent_meta(&q_raw, store);
        let confirm_tag = if meta.requires_confirm_s04 {
            " · S-04 需确认"
        } else {
            ""
        };
        filtered.push(PaletteItem {
            category: "意图路由",
            title: format!("✨ 执行 Experience OS 指令：{q_raw}"),
            subtitle: format!("自然语言/斜杠路由{confirm_tag}"),
            action: PaletteAction::ExecuteIntent(q_raw.clone()),
        });
    }

    if state.selected_idx >= filtered.len() && !filtered.is_empty() {
        state.selected_idx = filtered.len() - 1;
    }

    let mut chosen: Option<PaletteAction> = None;

    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        state.open = false;
        return None;
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowDown)) && !filtered.is_empty() {
        state.selected_idx = (state.selected_idx + 1) % filtered.len();
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowUp)) && !filtered.is_empty() {
        state.selected_idx = if state.selected_idx == 0 {
            filtered.len() - 1
        } else {
            state.selected_idx - 1
        };
    }
    if ctx.input(|i| i.key_pressed(Key::Enter)) {
        if let Some(it) = filtered.get(state.selected_idx) {
            chosen = Some(it.action.clone());
            state.open = false;
        }
    }

    let mut open = state.open;
    egui::Window::new("⌘ 命令面板 (Ctrl+K)")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 64.0])
        .fixed_size([540.0, 380.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mic_tip = if allow_voice_skill {
                        "离线语音输入命令（结果将填入搜索框，绝不自动按 Enter）"
                    } else {
                        "离线语音转写已关闭 — 请在 设置 → 体验 OS 中开启第 10 项开关"
                    };
                    if ui
                        .add_enabled(allow_voice_skill, egui::Button::new("🎙").small())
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
                .max_height(310.0)
                .id_salt("command_palette_scroll")
                .show(ui, |ui| {
                    if filtered.is_empty() {
                        ui.weak("无匹配命令或课程节点");
                    } else {
                        for (idx, it) in filtered.iter().enumerate() {
                            let is_sel = idx == state.selected_idx;
                            let cat_col = if it.category == "意图路由" {
                                WARN_AMBER
                            } else {
                                BRAND_TEAL
                            };
                            let resp = ui
                                .horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("[{}]", it.category))
                                            .small()
                                            .color(cat_col),
                                    );
                                    let btn = ui.selectable_label(is_sel, &it.title);
                                    if !it.subtitle.is_empty() {
                                        ui.weak(&it.subtitle);
                                    }
                                    btn
                                })
                                .inner;
                            if resp.clicked() {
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
