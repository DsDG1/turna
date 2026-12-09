//! Slash-command & natural-language intent router for Copilot Dock and Command Palette.
//!
//! Mirrors `tool/gui/src/backend/experience/{intent_router.py, why.py, compare_sections.py}`.

use turna_course_core::{CourseStore, ProblemLevel};

pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/why", "解释当前校验/Lint 错误的根因与修复步骤"),
    ("/fix", "启动 AI 自动修正当前章节的校验错误"),
    ("/edit <要求>", "打开单节点 AI 局部编辑器并预填修改要求"),
    ("/campaign", "打开质量专项战役（按 6 维评分治理最差章节）"),
    ("/goal <目标>", "分解长期目标并在课程沙箱中预演变更"),
    ("/autopilot", "执行 Soft Autopilot 卫生规范化（支持 Undo）"),
    ("/health", "运行全课健康体检"),
    ("/validate", "执行原生 Schema 校验与 Lint"),
    ("/compare", "对比当前课程前两个章节的规模与题型分布"),
    ("/plan", "打开整门课程规划窗口"),
    ("/delivery", "打开定稿检查、版本号 Bump 与 App 交付窗口"),
    ("/resources", "切换至语言资源库"),
    ("/workshop", "切换至 AI 课程工坊"),
    ("/pin", "钉住当前选中节点到工作焦点"),
    ("/unpin", "取消钉住"),
    ("/mute", "静音主动建议 4 小时"),
    ("/unmute", "恢复主动建议并清空暂缓列表"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutedIntent {
    RunSoftAutopilot,
    RunHealthAudit,
    RunValidate,
    OpenWorkshop,
    OpenCoursePlan,
    OpenDelivery,
    OpenResources,
    OpenQualityCampaign,
    ExplainValidationWhy(String),
    TriggerAiNodeEdit(String),
    TriggerAiFix,
    PlanGoal(String),
    CompareSections(String),
    PinCurrent,
    UnpinCurrent,
    MuteSuggestions(u64),
    UnmuteSuggestions,
    JumpToLesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        name: String,
    },
    Unknown(String),
}

/// Explain current validation/lint problems in plain Chinese (`/why`).
pub fn explain_validation_why(store: &CourseStore) -> String {
    if store.last_problems.is_empty() {
        return "✅ 当前无校验或 Lint 问题。".to_string();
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
    for (i, p) in errs.iter().take(6).enumerate() {
        let hint = if p.message.contains("missing") || p.message.contains("required") {
            "→ 建议补全缺失的必填字段或点击「AI 自动修正」。"
        } else if p.message.contains("duplicate") || p.message.contains("id") {
            "→ 建议执行 `/autopilot` 或检查跨文件 ID 唯一性。"
        } else if p.message.contains("reference") || p.message.contains("wordId") {
            "→ 建议在「资源库」补齐对应词条/表达/语法点 ID。"
        } else {
            "→ 可在底部校验面板点击定位，或运行 `/fix` 自动修复。"
        };
        out.push_str(&format!("{}. [{}] {}\n   {}\n", i + 1, p.path, p.message, hint));
    }
    out
}

/// Compare two sections structurally (`/compare`).
pub fn compare_sections_summary(store: &CourseStore) -> String {
    if store.bundle.sections.len() < 2 {
        return "当前课程章节不足 2 个，无法对比。".to_string();
    }
    let a = &store.bundle.sections[0];
    let b = &store.bundle.sections[1];
    let lessons_a: usize = a.units.iter().map(|u| u.lessons.len()).sum();
    let lessons_b: usize = b.units.iter().map(|u| u.lessons.len()).sum();
    let items_a: usize = a
        .units
        .iter()
        .flat_map(|u| u.lessons.iter())
        .map(|l| l.item_count())
        .sum();
    let items_b: usize = b
        .units
        .iter()
        .flat_map(|u| u.lessons.iter())
        .map(|l| l.item_count())
        .sum();
    format!(
        "📊 章节对比：\n• {} ({})：{} Units · {} 课 · {} 题/页\n• {} ({})：{} Units · {} 课 · {} 题/页",
        a.name,
        a.id,
        a.units.len(),
        lessons_a,
        items_a,
        b.name,
        b.id,
        b.units.len(),
        lessons_b,
        items_b
    )
}

pub fn route_user_intent(input: &str, store: &CourseStore) -> RoutedIntent {
    let q = input.trim();
    let lower = q.to_lowercase();

    // 1. Slash commands first (mirrors 43-command Experience slash syntax)
    if lower == "/why" || lower.starts_with("/why ") {
        return RoutedIntent::ExplainValidationWhy(explain_validation_why(store));
    }
    if lower == "/fix" || lower.starts_with("/validate.open_and_fix") {
        return RoutedIntent::TriggerAiFix;
    }
    if let Some(rest) = q
        .strip_prefix("/edit")
        .or_else(|| q.strip_prefix("/section.edit"))
        .or_else(|| q.strip_prefix("/lesson.fill"))
        .or_else(|| q.strip_prefix("/item.rewrite"))
    {
        return RoutedIntent::TriggerAiNodeEdit(rest.trim().to_string());
    }
    if lower == "/campaign" || lower.starts_with("/quality") {
        return RoutedIntent::OpenQualityCampaign;
    }
    if let Some(rest) = q.strip_prefix("/goal") {
        return RoutedIntent::PlanGoal(rest.trim().to_string());
    }
    if lower == "/compare" || lower.starts_with("/course.compare") {
        return RoutedIntent::CompareSections(compare_sections_summary(store));
    }
    if lower == "/pin" {
        return RoutedIntent::PinCurrent;
    }
    if lower == "/unpin" {
        return RoutedIntent::UnpinCurrent;
    }
    if lower == "/mute" {
        return RoutedIntent::MuteSuggestions(4);
    }
    if lower == "/unmute" || lower == "/clear" {
        return RoutedIntent::UnmuteSuggestions;
    }
    if lower == "/autopilot" {
        return RoutedIntent::RunSoftAutopilot;
    }
    if lower == "/health" {
        return RoutedIntent::RunHealthAudit;
    }
    if lower == "/validate" {
        return RoutedIntent::RunValidate;
    }
    if lower == "/plan" {
        return RoutedIntent::OpenCoursePlan;
    }
    if lower == "/delivery" {
        return RoutedIntent::OpenDelivery;
    }
    if lower == "/resources" {
        return RoutedIntent::OpenResources;
    }
    if lower == "/workshop" {
        return RoutedIntent::OpenWorkshop;
    }

    // 2. Natural-language keyword routing
    if lower.contains("规范") || lower.contains("autopilot") || lower.contains("清理") || lower.contains("去重") {
        return RoutedIntent::RunSoftAutopilot;
    }
    if lower.contains("战役") || lower.contains("最差") || lower.contains("质量") {
        return RoutedIntent::OpenQualityCampaign;
    }
    if lower.contains("为什么") || lower.contains("报错原因") {
        return RoutedIntent::ExplainValidationWhy(explain_validation_why(store));
    }
    if lower.contains("目标") || lower.contains("沙箱") || lower.contains("goal") {
        return RoutedIntent::PlanGoal(q.to_string());
    }
    if lower.contains("修复") || lower.contains("修正") {
        return RoutedIntent::TriggerAiFix;
    }
    if lower.contains("体检") || lower.contains("健康") || lower.contains("health") || lower.contains("空课") {
        return RoutedIntent::RunHealthAudit;
    }
    if lower.contains("校验") || lower.contains("验证") || lower.contains("validate") {
        return RoutedIntent::RunValidate;
    }
    if lower.contains("工坊") || lower.contains("教材") || lower.contains("生成") || lower.contains("workshop") {
        return RoutedIntent::OpenWorkshop;
    }
    if lower.contains("规划") || lower.contains("大纲") || lower.contains("plan") {
        return RoutedIntent::OpenCoursePlan;
    }
    if lower.contains("定稿") || lower.contains("发布") || lower.contains("媒体") || lower.contains("delivery") {
        return RoutedIntent::OpenDelivery;
    }
    if lower.contains("词汇") || lower.contains("表达") || lower.contains("语法") || lower.contains("资源") {
        return RoutedIntent::OpenResources;
    }

    // 3. Direct lesson name/ID jump
    if !lower.is_empty() && store.is_loaded() {
        for s in &store.bundle.sections {
            for u in &s.units {
                for l in &u.lessons {
                    if l.id.to_lowercase().contains(&lower)
                        || l.name.to_lowercase().contains(&lower)
                    {
                        return RoutedIntent::JumpToLesson {
                            section_id: s.id.clone(),
                            unit_id: u.id.clone(),
                            lesson_id: l.id.clone(),
                            name: l.name.clone(),
                        };
                    }
                }
            }
        }
    }

    RoutedIntent::Unknown(q.to_string())
}
