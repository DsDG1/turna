//! Fast rule-based natural-language intent router for the Copilot Dock input box.
//!
//! Mirrors `tool/gui/src/backend/experience/intent_router.py`.

use turna_course_core::CourseStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutedIntent {
    RunSoftAutopilot,
    RunHealthAudit,
    RunValidate,
    OpenWorkshop,
    OpenCoursePlan,
    OpenDelivery,
    OpenResources,
    JumpToLesson {
        section_id: String,
        unit_id: String,
        lesson_id: String,
        name: String,
    },
    Unknown(String),
}

pub fn route_user_intent(input: &str, store: &CourseStore) -> RoutedIntent {
    let q = input.trim();
    let lower = q.to_lowercase();

    if lower.contains("规范") || lower.contains("autopilot") || lower.contains("清理") || lower.contains("去重") {
        return RoutedIntent::RunSoftAutopilot;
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

    // Try matching a lesson name or ID directly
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
