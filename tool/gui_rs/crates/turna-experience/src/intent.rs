//! Slash-command (48 canonical commands) & natural-language intent router for Copilot Dock
//! and Command Palette.
//!
//! Mirrors `tool/gui/src/backend/experience/{intent_router.py, why.py, compare_sections.py}`.

use std::collections::{BTreeMap, HashSet};

use turna_course_core::{iter_lesson_interactions, CourseStore, ProblemLevel};

use crate::policy::ExperienceMode;

/// Full canonical slash command registry (48 commands covering Experience OS, AI, Editor, Media & Git).
pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/help", "查看全部斜杠命令分类导览"),
    ("/why", "解释当前校验/Lint 错误的根因与修复步骤"),
    ("/fix", "启动 AI 自动修正当前章节的校验错误"),
    ("/validate", "执行原生 Schema 校验与 Lint"),
    ("/validate.open_and_fix", "打开校验面板并启动 AI 自动修错"),
    ("/edit <要求>", "打开单节点 AI 局部编辑器并预填修改要求"),
    ("/section.edit <要求>", "对当前章节发起 AI 局部编辑"),
    ("/unit.edit <要求>", "对当前单元发起 AI 局部编辑"),
    ("/lesson.fill <要求>", "用 AI 填充当前空课时或扩充题项"),
    ("/item.rewrite <要求>", "用 AI 改写当前课时的目标题项"),
    ("/autopilot", "执行 Soft Autopilot 卫生规范化（支持 Undo）"),
    ("/autopilot.preview", "预览 Soft Autopilot 逐字段规范化 Diff"),
    ("/health", "运行全课健康体检"),
    ("/campaign", "打开质量专项战役（按 6 维评分治理最差章节）"),
    ("/quality", "查看课程质量专项战役与低分章节"),
    ("/goal <目标>", "分解长期目标并在课程沙箱中预演变更"),
    ("/compare [secA] [secB]", "对比两个章节的规模、词汇重叠与题型分布"),
    ("/course.compare [secA] [secB]", "详细对比课程内两个章节结构"),
    ("/plan", "打开整门课程规划窗口"),
    ("/delivery", "打开定稿检查、版本号 Bump 与 App 交付窗口"),
    ("/publish.brief", "生成发布前就绪简报（错误/空课/音频/冲突）"),
    ("/save.brief", "生成当前课程保存与状态简报"),
    ("/resources", "切换至语言资源库"),
    ("/vocab", "切换至资源库 → 词汇表"),
    ("/expressions", "切换至资源库 → 表达短语表"),
    ("/grammar", "切换至资源库 → 语法点表"),
    ("/workshop", "切换至 AI 课程工坊"),
    ("/teacher", "切换至教师试做与内联出题模式"),
    ("/git", "切换至 Git 协作资源库"),
    ("/git.status", "检查当前课程目录的 Git 分支、领先/落后与变更文件"),
    ("/git.commit", "根据当前 Git 变更建议规范化提交信息"),
    ("/audio", "打开 MiniMax TTS 听力音频批量生成器"),
    ("/manifest", "打开媒体与音频清单审校器"),
    ("/preview", "打开网页预览与审校留言窗口"),
    ("/ocr", "选择本地图片运行离线 Tesseract OCR 识别"),
    ("/screenshot [问题]", "截取当前界面帧缓冲并交由多模态 AI 只读审校"),
    ("/voice", "启动离线语音转写并填入命令输入框（绝不自动提交）"),
    ("/pos", "运行词汇词性对齐检查（POS Skill）"),
    ("/conflicts", "运行同词异译冲突检查与仲裁建议"),
    ("/outline <大纲>", "将多级列表大纲确定性生成为当前章节的 Unit/Lesson 课壳"),
    ("/pin", "钉住当前选中节点到工作焦点"),
    ("/unpin", "取消钉住当前节点"),
    ("/mute", "静音主动建议 4 小时"),
    ("/mute.today", "静音主动建议至今日结束"),
    ("/unmute", "恢复主动建议并清空暂缓列表"),
    ("/mode <0..3|observer|copilot|active|immersive>", "切换 Experience OS 自主模式"),
    ("/demote", "紧急降级至 Observer 模式并锁定危险技能 (Ctrl+Shift+D)"),
    ("/clear-profile", "清除跨项目作者偏好画像（AuthorMemory）"),
    ("/reset-breakers", "手动重置全部技能熔断器状态"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutedIntent {
    ShowHelp(String),
    RunSoftAutopilot,
    PreviewSoftAutopilot,
    RunHealthAudit,
    RunValidate,
    OpenWorkshop,
    OpenTeacher,
    OpenCoursePlan,
    OpenDelivery,
    OpenResources,
    OpenResourcesSubtab(String),
    OpenGitLibrary,
    OpenAudioGenerator,
    OpenManifestEditor,
    OpenWebPreview,
    OpenQualityCampaign,
    ExplainValidationWhy(String),
    TriggerAiNodeEdit(String),
    TriggerAiUnitEdit(String),
    TriggerAiItemRewrite(String),
    TriggerAiFix,
    PlanGoal(String),
    CompareSections(String),
    ShowSaveBrief,
    ShowPublishBrief,
    RunGitStatusSkill,
    RunOcrSkill,
    RunScreenshotSkill(String),
    RunVoiceSkill,
    RunPosSkill,
    RunTermConflictSkill,
    ApplyOutlineShell(String),
    PinCurrent,
    UnpinCurrent,
    MuteSuggestions(u64),
    MuteUntilEndOfDay,
    UnmuteSuggestions,
    SetExperienceMode(ExperienceMode),
    EmergencyDemote,
    ClearAuthorProfile,
    ResetCircuitBreakers,
    JumpToLesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        name: String,
    },
    Unknown(String),
}

/// Metadata wrapper returned by `route_user_intent_meta` supporting confidence & S-04 confirm gate.
#[derive(Debug, Clone)]
pub struct IntentMeta {
    pub intent: RoutedIntent,
    pub confidence: f32,
    pub requires_confirm_s04: bool,
    pub skill_id: &'static str,
}

/// Categorized clickable help summary for `/help`.
pub fn build_help_summary() -> String {
    format!(
        "📖 Experience OS 命令导览（共 {} 条规范斜杠命令）：\n\
        • 诊断与校验：/why · /validate · /validate.open_and_fix · /fix · /health · /compare\n\
        • AI 编辑与规划：/edit · /section.edit · /unit.edit · /lesson.fill · /item.rewrite · /campaign · /goal · /plan\n\
        • 确定性技能：/autopilot · /autopilot.preview · /pos · /conflicts · /outline · /save.brief · /publish.brief\n\
        • 视图与发布：/workshop · /teacher · /resources · /vocab · /expressions · /grammar · /audio · /manifest · /preview · /delivery\n\
        • Git 与外设：/git · /git.status · /git.commit · /ocr · /screenshot · /voice\n\
        • 边界与控制：/pin · /unpin · /mute · /mute.today · /unmute · /mode · /demote · /clear-profile · /reset-breakers",
        SLASH_COMMANDS.len()
    )
}

/// Explain current validation/lint problems in plain Chinese (`/why`).
pub fn explain_validation_why(store: &CourseStore) -> String {
    if store.last_problems.is_empty() {
        return "✅ 当前无校验或 Lint 问题。可运行 `/health` 检查空课/音频缺口或 `/campaign` 检查 6 维质量。".to_string();
    }
    let errs: Vec<_> = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .collect();
    let warns: Vec<_> = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Warning)
        .collect();
    let mut out = format!(
        "🩺 /why 诊断摘要：共 {} 条阻断错误、{} 条规范提示。\n",
        errs.len(),
        warns.len()
    );
    for (i, p) in errs.iter().take(8).enumerate() {
        let low = p.message.to_lowercase();
        let hint = if low.contains("missing") || low.contains("required") || p.message.contains("缺少") {
            "→ 必填字段缺失：补全字段或运行 `/fix` 让 AI 修正。"
        } else if low.contains("duplicate") || p.message.contains("重复") {
            "→ ID 重复：运行 `/autopilot` 或检查跨文件 ID 唯一性。"
        } else if low.contains("reference") || low.contains("wordid") || p.message.contains("引用") {
            "→ 悬空资源引用：运行 `/resources` 补齐词条/表达/语法点，或运行 `/fix`。"
        } else if low.contains("cycle") || low.contains("prereq") || p.message.contains("先修") {
            "→ 先修依赖环路/越界：检查同级先修列表解除环路。"
        } else if low.contains("audio") || p.message.contains("音频") {
            "→ 听力/音频路径异常：打开 `/audio` 生成 TTS 或检查 `media/` 路径。"
        } else if low.contains("guide") || p.message.contains("导览") {
            "→ 导览块 Schema 不规范：在蓝图编辑器按 5 种规范块修正。"
        } else {
            "→ 在底部校验面板点击定位，或运行 `/fix` 自动修复。"
        };
        out.push_str(&format!("{}. [{}] {}\n   {}\n", i + 1, p.path, p.message, hint));
    }
    if !warns.is_empty() {
        out.push_str(&format!("另有 {} 条规范提示（可用 `/health` 与 `/campaign` 进一步治理）。", warns.len()));
    }
    out
}

/// Compare two sections structurally including vocabulary overlap and interaction distribution (`/compare [secA] [secB]`).
pub fn compare_sections_summary(store: &CourseStore) -> String {
    compare_sections_summary_args(store, "")
}

pub fn compare_sections_summary_args(store: &CourseStore, args: &str) -> String {
    if store.bundle.sections.len() < 2 {
        return "当前课程章节不足 2 个，无法对比。".to_string();
    }
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let resolve_idx = |tok: &str, fallback: usize| -> usize {
        if let Ok(n) = tok.parse::<usize>() {
            if n >= 1 && n <= store.bundle.sections.len() {
                return n - 1;
            }
            if n < store.bundle.sections.len() {
                return n;
            }
        }
        store
            .bundle
            .sections
            .iter()
            .position(|s| {
                s.id.eq_ignore_ascii_case(tok)
                    || s.name.to_lowercase().contains(&tok.to_lowercase())
            })
            .unwrap_or(fallback)
    };
    let idx_a = tokens.first().map(|t| resolve_idx(t, 0)).unwrap_or(0);
    let idx_b = tokens
        .get(1)
        .map(|t| resolve_idx(t, if idx_a == 0 { 1 } else { 0 }))
        .unwrap_or(if idx_a == 0 { 1 } else { 0 });

    let a = &store.bundle.sections[idx_a];
    let b = &store.bundle.sections[idx_b];

    let stats_for = |sec: &turna_course_core::Section| {
        let lessons: usize = sec.units.iter().map(|u| u.lessons.len()).sum();
        let mut items = 0usize;
        let mut types: BTreeMap<String, usize> = BTreeMap::new();
        let mut word_ids: HashSet<String> = HashSet::new();
        for u in &sec.units {
            for l in &u.lessons {
                for it in iter_lesson_interactions(l) {
                    items += 1;
                    if let Some(rt) = it.get("runtimeType").and_then(|v| v.as_str()) {
                        *types.entry(rt.to_string()).or_insert(0) += 1;
                    }
                    if let Some(wid) = it.get("wordId").and_then(|v| v.as_str()) {
                        word_ids.insert(wid.to_string());
                    }
                }
            }
        }
        let top_types: Vec<String> = types
            .into_iter()
            .take(5)
            .map(|(k, v)| format!("{k}:{v}"))
            .collect();
        (lessons, items, word_ids, top_types.join(", "))
    };

    let (la, ia, wa, ta) = stats_for(a);
    let (lb, ib, wb, tb) = stats_for(b);
    let overlap = wa.intersection(&wb).count();

    format!(
        "📊 章节对比（词汇重叠 {overlap} 词）：\n\
        • {} ({})：{} Units · {} 课 · {} 题 · 关联 {} 词 [{}]\n\
        • {} ({})：{} Units · {} 课 · {} 题 · 关联 {} 词 [{}]",
        a.name,
        a.id,
        a.units.len(),
        la,
        ia,
        wa.len(),
        ta,
        b.name,
        b.id,
        b.units.len(),
        lb,
        ib,
        wb.len(),
        tb
    )
}

pub fn route_user_intent(input: &str, store: &CourseStore) -> RoutedIntent {
    route_user_intent_meta(input, store).intent
}

pub fn route_user_intent_meta(input: &str, store: &CourseStore) -> IntentMeta {
    let q = input.trim();
    let lower = q.to_lowercase();

    let wrap = |intent: RoutedIntent, confidence: f32, requires_confirm_s04: bool, skill_id: &'static str| {
        IntentMeta {
            intent,
            confidence,
            requires_confirm_s04,
            skill_id,
        }
    };

    // 1. Slash commands (exact & argument forms — all 48 commands)
    if lower == "/help" || lower == "/?" {
        return wrap(RoutedIntent::ShowHelp(build_help_summary()), 1.0, false, "help");
    }
    if lower == "/why" || lower.starts_with("/why ") {
        return wrap(
            RoutedIntent::ExplainValidationWhy(explain_validation_why(store)),
            1.0,
            false,
            "why",
        );
    }
    if lower == "/fix" || lower == "/validate.open_and_fix" || lower.starts_with("/validate.open_and_fix ") {
        return wrap(RoutedIntent::TriggerAiFix, 1.0, true, "ai.fix_section");
    }
    if lower == "/validate" {
        return wrap(RoutedIntent::RunValidate, 1.0, false, "validate");
    }
    if let Some(rest) = strip_cmd(q, "/unit.edit") {
        return wrap(RoutedIntent::TriggerAiUnitEdit(rest), 1.0, true, "ai.unit_edit");
    }
    if let Some(rest) = strip_cmd(q, "/item.rewrite") {
        return wrap(RoutedIntent::TriggerAiItemRewrite(rest), 1.0, true, "ai.item_rewrite");
    }
    if let Some(rest) = strip_cmd(q, "/edit")
        .or_else(|| strip_cmd(q, "/section.edit"))
        .or_else(|| strip_cmd(q, "/lesson.fill"))
    {
        return wrap(RoutedIntent::TriggerAiNodeEdit(rest), 1.0, true, "ai.node_edit");
    }
    if lower == "/autopilot.preview" {
        return wrap(RoutedIntent::PreviewSoftAutopilot, 1.0, false, "autopilot.preview");
    }
    if lower == "/autopilot" {
        return wrap(RoutedIntent::RunSoftAutopilot, 1.0, false, "autopilot.soft");
    }
    if lower == "/health" {
        return wrap(RoutedIntent::RunHealthAudit, 1.0, false, "health");
    }
    if lower == "/campaign" || lower == "/quality" || lower.starts_with("/quality ") {
        return wrap(RoutedIntent::OpenQualityCampaign, 1.0, false, "quality.campaign");
    }
    if let Some(rest) = strip_cmd(q, "/goal") {
        return wrap(RoutedIntent::PlanGoal(rest), 1.0, true, "goal.plan");
    }
    if let Some(rest) = strip_cmd(q, "/compare").or_else(|| strip_cmd(q, "/course.compare")) {
        return wrap(
            RoutedIntent::CompareSections(compare_sections_summary_args(store, &rest)),
            1.0,
            false,
            "compare",
        );
    }
    if lower == "/plan" {
        return wrap(RoutedIntent::OpenCoursePlan, 1.0, false, "plan");
    }
    if lower == "/delivery" {
        return wrap(RoutedIntent::OpenDelivery, 1.0, false, "delivery");
    }
    if lower == "/publish.brief" {
        return wrap(RoutedIntent::ShowPublishBrief, 1.0, false, "publish.brief");
    }
    if lower == "/save.brief" {
        return wrap(RoutedIntent::ShowSaveBrief, 1.0, false, "save.brief");
    }
    if lower == "/resources" {
        return wrap(RoutedIntent::OpenResources, 1.0, false, "resources");
    }
    if lower == "/vocab" {
        return wrap(RoutedIntent::OpenResourcesSubtab("vocab".to_string()), 1.0, false, "resources");
    }
    if lower == "/expressions" {
        return wrap(RoutedIntent::OpenResourcesSubtab("expressions".to_string()), 1.0, false, "resources");
    }
    if lower == "/grammar" {
        return wrap(RoutedIntent::OpenResourcesSubtab("grammar".to_string()), 1.0, false, "resources");
    }
    if lower == "/workshop" {
        return wrap(RoutedIntent::OpenWorkshop, 1.0, false, "workshop");
    }
    if lower == "/teacher" {
        return wrap(RoutedIntent::OpenTeacher, 1.0, false, "teacher");
    }
    if lower == "/git" {
        return wrap(RoutedIntent::OpenGitLibrary, 1.0, false, "git");
    }
    if lower == "/git.status" || lower == "/git.commit" {
        return wrap(RoutedIntent::RunGitStatusSkill, 1.0, false, "git.status");
    }
    if lower == "/audio" {
        return wrap(RoutedIntent::OpenAudioGenerator, 1.0, false, "audio");
    }
    if lower == "/manifest" {
        return wrap(RoutedIntent::OpenManifestEditor, 1.0, false, "manifest");
    }
    if lower == "/preview" {
        return wrap(RoutedIntent::OpenWebPreview, 1.0, false, "preview");
    }
    if lower == "/ocr" {
        return wrap(RoutedIntent::RunOcrSkill, 1.0, false, "ocr.local");
    }
    if let Some(rest) = strip_cmd(q, "/screenshot") {
        return wrap(RoutedIntent::RunScreenshotSkill(rest), 1.0, false, "screenshot.review");
    }
    if lower == "/voice" {
        return wrap(RoutedIntent::RunVoiceSkill, 1.0, false, "voice.capture");
    }
    if lower == "/pos" {
        return wrap(RoutedIntent::RunPosSkill, 1.0, false, "pos.align");
    }
    if lower == "/conflicts" {
        return wrap(RoutedIntent::RunTermConflictSkill, 1.0, false, "term.conflicts");
    }
    if let Some(rest) = strip_cmd(q, "/outline") {
        return wrap(RoutedIntent::ApplyOutlineShell(rest), 1.0, true, "outline.apply");
    }
    if lower == "/pin" {
        return wrap(RoutedIntent::PinCurrent, 1.0, false, "focus.pin");
    }
    if lower == "/unpin" {
        return wrap(RoutedIntent::UnpinCurrent, 1.0, false, "focus.unpin");
    }
    if lower == "/mute.today" {
        return wrap(RoutedIntent::MuteUntilEndOfDay, 1.0, false, "mute");
    }
    if lower == "/mute" {
        return wrap(RoutedIntent::MuteSuggestions(4), 1.0, false, "mute");
    }
    if lower == "/unmute" || lower == "/clear" {
        return wrap(RoutedIntent::UnmuteSuggestions, 1.0, false, "unmute");
    }
    if let Some(rest) = strip_cmd(q, "/mode") {
        return wrap(
            RoutedIntent::SetExperienceMode(ExperienceMode::from_str_id(&rest)),
            1.0,
            false,
            "policy.mode",
        );
    }
    if lower == "/demote" {
        return wrap(RoutedIntent::EmergencyDemote, 1.0, false, "policy.emergency_demote");
    }
    if lower == "/clear-profile" {
        return wrap(RoutedIntent::ClearAuthorProfile, 1.0, true, "profile.clear");
    }
    if lower == "/reset-breakers" {
        return wrap(RoutedIntent::ResetCircuitBreakers, 1.0, false, "circuit.reset");
    }

    // 2. Chinese-first natural-language keyword routing
    if lower.contains("帮助") || lower == "help" {
        return wrap(RoutedIntent::ShowHelp(build_help_summary()), 0.85, false, "help");
    }
    if lower.contains("截图") || lower.contains("screenshot") {
        return wrap(RoutedIntent::RunScreenshotSkill(q.to_string()), 0.85, false, "screenshot.review");
    }
    if lower.contains("ocr") || lower.contains("识图") || lower.contains("图片转文字") {
        return wrap(RoutedIntent::RunOcrSkill, 0.85, false, "ocr.local");
    }
    if lower.contains("语音") || lower.contains("听写命令") {
        return wrap(RoutedIntent::RunVoiceSkill, 0.85, false, "voice.capture");
    }
    if lower.contains("词性") || lower.contains("pos") {
        return wrap(RoutedIntent::RunPosSkill, 0.85, false, "pos.align");
    }
    if lower.contains("冲突") || lower.contains("同词异译") {
        return wrap(RoutedIntent::RunTermConflictSkill, 0.85, false, "term.conflicts");
    }
    if lower.contains("规范") || lower.contains("autopilot") || lower.contains("清理") || lower.contains("去重") {
        return wrap(RoutedIntent::RunSoftAutopilot, 0.85, false, "autopilot.soft");
    }
    if lower.contains("战役") || lower.contains("最差") || lower.contains("质量") {
        return wrap(RoutedIntent::OpenQualityCampaign, 0.85, false, "quality.campaign");
    }
    if lower.contains("为什么") || lower.contains("报错原因") {
        return wrap(
            RoutedIntent::ExplainValidationWhy(explain_validation_why(store)),
            0.85,
            false,
            "why",
        );
    }
    if lower.contains("目标") || lower.contains("沙箱") || lower.contains("goal") {
        return wrap(RoutedIntent::PlanGoal(q.to_string()), 0.85, true, "goal.plan");
    }
    if lower.contains("修复") || lower.contains("修正") {
        return wrap(RoutedIntent::TriggerAiFix, 0.80, true, "ai.fix_section");
    }
    if lower.contains("体检") || lower.contains("健康") || lower.contains("health") || lower.contains("空课") {
        return wrap(RoutedIntent::RunHealthAudit, 0.85, false, "health");
    }
    if lower.contains("校验") || lower.contains("验证") || lower.contains("validate") {
        return wrap(RoutedIntent::RunValidate, 0.85, false, "validate");
    }
    if lower.contains("工坊") || lower.contains("教材") || lower.contains("生成") || lower.contains("workshop") {
        return wrap(RoutedIntent::OpenWorkshop, 0.85, false, "workshop");
    }
    if lower.contains("试做") || lower.contains("教师") || lower.contains("teacher") {
        return wrap(RoutedIntent::OpenTeacher, 0.85, false, "teacher");
    }
    if lower.contains("音频") || lower.contains("配音") || lower.contains("tts") {
        return wrap(RoutedIntent::OpenAudioGenerator, 0.85, false, "audio");
    }
    if lower.contains("清单") || lower.contains("manifest") {
        return wrap(RoutedIntent::OpenManifestEditor, 0.85, false, "manifest");
    }
    if lower.contains("网页预览") || lower.contains("审校留言") {
        return wrap(RoutedIntent::OpenWebPreview, 0.85, false, "preview");
    }
    if lower.contains("git") || lower.contains("仓库") || lower.contains("推送") {
        return wrap(RoutedIntent::OpenGitLibrary, 0.80, false, "git");
    }
    if lower.contains("规划") || lower.contains("大纲") || lower.contains("plan") {
        return wrap(RoutedIntent::OpenCoursePlan, 0.85, false, "plan");
    }
    if lower.contains("定稿") || lower.contains("发布") || lower.contains("delivery") {
        return wrap(RoutedIntent::OpenDelivery, 0.85, false, "delivery");
    }
    if lower.contains("词汇") || lower.contains("表达") || lower.contains("语法") || lower.contains("资源") {
        return wrap(RoutedIntent::OpenResources, 0.80, false, "resources");
    }

    // 3. Direct lesson name/ID jump
    if !lower.is_empty() && store.is_loaded() {
        for s in &store.bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if l.id.to_lowercase().contains(&lower)
                        || l.name.to_lowercase().contains(&lower)
                    {
                        return wrap(
                            RoutedIntent::JumpToLesson {
                                section_id: s.id.clone(),
                                unit_id: u.id.clone(),
                                lesson_id: l.id.clone(),
                                name: l.name.clone(),
                            },
                            0.75,
                            false,
                            "jump",
                        );
                    }
                }
            }
        }
    }

    wrap(RoutedIntent::Unknown(q.to_string()), 0.0, false, "unknown")
}

fn strip_cmd(input: &str, cmd: &str) -> Option<String> {
    let lower = input.to_lowercase();
    if lower == cmd {
        Some(String::new())
    } else if lower.starts_with(&format!("{cmd} ")) {
        Some(input[cmd.len()..].trim().to_string())
    } else {
        None
    }
}
