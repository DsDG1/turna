//! Slash-command (70+ canonical commands), natural-language & LLM intent router for Copilot Dock
//! and Command Palette, structured `/why` diagnostics (warnings + 6 quality dimensions),
//! and detailed `/compare` section diff (Jaccard overlap %, only_a/only_b samples, CEFR, empty lessons).
//!
//! Mirrors the retired Python editor.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_ai::{score_section_quality, AiClient, AiConfig, ChatMessage};
use turna_course_core::{iter_lesson_interactions, CourseStore, ProblemLevel};

use crate::policy::ExperienceMode;

/// Minimum LLM classification confidence required before returning a candidate intent (`intent_llm.py`).
pub const LLM_INTENT_MIN_CONFIDENCE: f32 = 0.55;

/// Full canonical slash command registry covering Experience OS, all 8 Health action_ids,
/// AI editing/generation skills, Editor views, Media, and Git.
pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/help", "查看全部斜杠命令分类导览"),
    (
        "/why",
        "解释当前校验/Lint 错误、警告与 6 维质量问题的根因与修复步骤",
    ),
    ("/fix", "启动 AI 自动修正当前章节的校验错误"),
    ("/validate", "执行原生 Schema 校验与 Lint"),
    ("/validate.open_and_fix", "打开校验面板并启动 AI 自动修错"),
    ("/edit <要求>", "打开单节点 AI 局部编辑器并预填修改要求"),
    ("/section.edit <要求>", "对当前章节发起 AI 局部编辑"),
    ("/unit.edit <要求>", "对当前单元发起 AI 局部编辑"),
    ("/lesson.fill <要求>", "用 AI 填充当前空课时或扩充题项"),
    (
        "/lesson.fill_empty",
        "用 AI 填充当前空课时（健康体检修复动作）",
    ),
    ("/fill", "用 AI 填充当前空课时（/lesson.fill_empty 别名）"),
    ("/item.rewrite <要求>", "用 AI 改写当前课时的目标题项"),
    ("/ai-edit [要求]", "打开单节点 AI 局部编辑器（/edit 别名）"),
    ("/regenerate [要求]", "用 AI 重生成当前选中的课时或单元"),
    ("/lesson.regenerate [要求]", "用 AI 重生成当前课时"),
    ("/unit.regenerate [要求]", "用 AI 重生成当前单元"),
    ("/batch-regen [要求]", "批量重生成当前章节多节课时"),
    ("/unit-batch-regen [要求]", "批量重生成当前章节多个单元"),
    ("/balance", "用 AI 调整当前课时的题型配比（lesson.balance）"),
    ("/lesson.balance", "调整当前课题型配比以消除题型单一"),
    (
        "/batch-template <课型>",
        "批量切换多节课时模板（单次 Undo）",
    ),
    (
        "/lesson.batch_set_template <课型>",
        "批量切换多节课时模板（单次 Undo）",
    ),
    ("/reading-gen", "用 AI 为阅读课生成分级短文与理解题"),
    ("/reading.passages_gen", "生成阅读短文与配套阅读理解题"),
    ("/spiral", "用 AI 为当前单元补充词汇螺旋复现题"),
    ("/unit.spiral_vocab", "为当前单元新词补充后续螺旋复现练习"),
    ("/listening", "用 AI 补齐当前章节的听力音频与字幕缺口"),
    (
        "/listening.fill_gaps",
        "补齐听力阶段缺失的音频配置、文本与题项",
    ),
    (
        "/transcript-gap",
        "用 AI 仅补齐听力阶段缺失的 transcript 文本",
    ),
    (
        "/listening.transcript_gap",
        "补齐听力阶段缺失的听力原文 transcript",
    ),
    (
        "/to-listening",
        "确定性将当前题项转换为听音选图/选词题（零 LLM）",
    ),
    (
        "/item.to_listening",
        "将当前题项转换为 listenAndPick 听力题",
    ),
    ("/similar", "用 AI 基于当前题项生成一道平行巩固新题"),
    ("/item.similar", "生成当前题项的平行巩固新题"),
    ("/distractors", "用 AI 强化当前选择题干扰项质量与区分度"),
    (
        "/item.distractor_boost",
        "强化当前选择题干扰项（防歧义/长度均衡）",
    ),
    ("/stubs", "批量 AI 补全全部 [待补] 与 needs-review 资源词条"),
    (
        "/fill-stubs",
        "批量补全待补/待审资源词条并清除 needs-review 标签",
    ),
    (
        "/resource.fill_stubs_batch",
        "全课资源池批量补全待补词条并清理标签",
    ),
    (
        "/polish",
        "对选中资源词条运行 AI 批量润色（闭集字段白名单）",
    ),
    (
        "/resource.batch_polish",
        "批量润色选中词汇/表达的释义、读音与词性",
    ),
    ("/dedupe", "扫描并打开重复词条查重合并视图"),
    ("/resource.dedupe_suggest", "查重并建议合并重复词条"),
    (
        "/resource.resolve_term_conflicts",
        "运行同词异译冲突检查与仲裁建议",
    ),
    ("/autopilot", "执行 Soft Autopilot 卫生规范化（支持 Undo）"),
    (
        "/autopilot.preview",
        "预览 Soft Autopilot 逐字段规范化 Diff",
    ),
    (
        "/soft",
        "预览 Soft Autopilot 逐字段规范化 Diff（/autopilot.preview 别名）",
    ),
    ("/health", "运行全课健康体检"),
    ("/campaign", "打开质量专项战役（按 6 维评分治理最差章节）"),
    ("/quality", "查看课程质量专项战役与低分章节"),
    ("/quality.campaign_worst_n", "进入低质章节专项治理战役"),
    ("/goal <目标>", "分解长期目标并在课程沙箱中预演变更"),
    ("/goal-run", "打开 Goal 沙箱预演并合并（/goal 别名）"),
    (
        "/goal-expand <目标>",
        "用 AI 将自然语言目标智能展开为可执行沙箱步骤",
    ),
    (
        "/compare [secA] [secB]",
        "对比两个章节的规模、CEFR 等级、Jaccard 词汇重叠与题型分布",
    ),
    (
        "/course.compare [secA] [secB]",
        "详细对比课程内两个章节结构与词汇差异",
    ),
    ("/plan", "打开整门课程规划窗口"),
    ("/delivery", "打开定稿检查、版本号 Bump 与 App 交付窗口"),
    ("/publish", "生成发布前就绪简报（/publish.brief 别名）"),
    (
        "/publish.brief",
        "生成发布前就绪简报（错误/空课/音频/冲突）",
    ),
    ("/save.brief", "生成当前课程保存与状态简报"),
    ("/resources", "切换至语言资源库"),
    ("/vocab", "切换至资源库 → 词汇表"),
    ("/expressions", "切换至资源库 → 表达短语表"),
    ("/grammar", "切换至资源库 → 语法点表"),
    ("/workshop", "切换至 AI 课程工坊"),
    (
        "/attachments",
        "切换至 AI 课程工坊查看教材附件（/workshop 别名）",
    ),
    ("/import-draft", "导入 AI 课程工坊未入库章节草稿"),
    (
        "/grounded-fill [要求]",
        "基于教材提取知识池执行有依据章节生成/填充",
    ),
    ("/teacher", "切换至教师试做与内联出题模式"),
    ("/git", "切换至 Git 协作资源库"),
    (
        "/git.status",
        "检查当前课程目录的 Git 分支、领先/落后与变更文件",
    ),
    ("/git.commit", "根据当前 Git 变更建议规范化提交信息"),
    (
        "/commit-message",
        "用 AI 生成 Conventional Commit 提交信息（/git.commit_message 别名）",
    ),
    (
        "/git.commit_message",
        "用 AI 读取 git diff HEAD 生成 Conventional Commit 提交信息",
    ),
    (
        "/explain-diff",
        "用 AI 解释当前工作树 git diff HEAD 的意图与影响",
    ),
    ("/git.explain_diff", "用 AI 审阅并解释当前 Git 改动"),
    ("/audio", "打开 MiniMax TTS 听力音频批量生成器"),
    ("/manifest", "打开媒体与音频清单审校器"),
    ("/preview", "打开网页预览与审校留言窗口"),
    ("/ocr", "选择本地图片或 PDF 运行离线 Tesseract OCR 识别"),
    (
        "/screenshot [问题]",
        "截取当前界面帧缓冲并交由多模态 AI 只读审校",
    ),
    (
        "/screenshot-explain [问题]",
        "截取当前界面帧缓冲交由多模态 AI 只读审校（/screenshot 别名）",
    ),
    ("/voice", "启动离线语音转写并填入命令输入框（绝不自动提交）"),
    ("/pos", "运行词汇词性对齐检查（POS Skill）"),
    ("/pos-align", "运行词汇词性对齐检查（/pos 别名）"),
    ("/conflicts", "运行同词异译冲突检查与仲裁建议"),
    (
        "/outline <大纲>",
        "将多级列表大纲确定性生成为当前章节的 Unit/Lesson 课壳",
    ),
    ("/pin", "钉住当前选中节点到工作焦点"),
    ("/unpin", "取消钉住当前节点"),
    ("/mute", "静音主动建议 4 小时"),
    ("/mute.today", "静音主动建议至今日结束"),
    ("/unmute", "恢复主动建议并清空暂缓列表"),
    (
        "/mode <0..3|observer|copilot|active|immersive>",
        "切换 Experience OS 自主模式",
    ),
    (
        "/demote",
        "紧急降级至 Copilot 模式并锁定危险技能 (Ctrl+Shift+D)",
    ),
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
    // ── Newly added parity variants ──
    GenerateReadingPassage,
    FillEmptyLesson,
    SpiralVocabUnit,
    FillListeningGaps,
    FillListeningTranscriptGap,
    DedupeResources,
    FillResourceStubs,
    BatchPolishResources,
    RegenerateNode(String),
    BatchRegenerateLessons(String),
    BatchRegenerateUnits(String),
    BalanceLesson,
    BatchSetTemplate(String),
    ConvertItemToListening,
    GenerateSimilarItem,
    BoostDistractors,
    ExplainGitDiff,
    GenerateGitCommitMessage,
    ExpandGoalWithAi(String),
    ImportWorkshopDraft,
    RunGroundedFill(String),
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
        • AI 编辑与重生成：/edit · /section.edit · /unit.edit · /lesson.fill_empty · /item.rewrite · /regenerate · /batch-regen · /unit-batch-regen\n\
        • 教学法与内容生成：/balance · /spiral · /reading-gen · /listening · /transcript-gap · /similar · /distractors · /to-listening · /batch-template\n\
        • 资源与确定性技能：/stubs · /polish · /dedupe · /pos · /conflicts · /autopilot · /autopilot.preview · /outline · /save.brief · /publish.brief\n\
        • 规划与工坊：/campaign · /goal · /goal-expand · /plan · /workshop · /import-draft · /grounded-fill · /teacher · /delivery\n\
        • 视图、Git 与外设：/resources · /vocab · /expressions · /grammar · /audio · /manifest · /preview · /git.status · /git.commit_message · /explain-diff · /ocr · /screenshot · /voice\n\
        • 边界与控制：/pin · /unpin · /mute · /mute.today · /unmute · /mode · /demote · /clear-profile · /reset-breakers",
        SLASH_COMMANDS.len()
    )
}

// ── Structured `/why` Diagnostics (Warnings + All 6 Quality Dimensions) ────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhyItem {
    pub message: String,
    pub detail: String,
    pub rule_id: String,
    pub action_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhyExplanation {
    pub summary: String,
    pub items: Vec<WhyItem>,
}

fn classify_problem_rule(
    path: &str,
    message: &str,
) -> (&'static str, &'static str, Option<&'static str>) {
    let blob = format!("{message} {path}").to_lowercase();
    if blob.contains("wordid")
        || blob.contains("word id")
        || blob.contains("dangling")
        || blob.contains("missing word")
    {
        (
            "dangling_word",
            "题目引用了词库中不存在的 wordId，请在资源库补词或运行 `/stubs` 补全。",
            Some("resource.fill_stubs_batch"),
        )
    } else if blob.contains("expressionid") || blob.contains("missing expression") {
        (
            "dangling_expression",
            "题目引用了不存在的 expressionId，请在表达表中补齐对应条目。",
            Some("resource.fill_stubs_batch"),
        )
    } else if blob.contains("duplicate option") || blob.contains("重复选项") {
        (
            "duplicate_options",
            "选择题 options 中存在重复文案，请改写或运行 `/distractors` 强化干扰项。",
            Some("item.distractor_boost"),
        )
    } else if blob.contains("duplicate") || blob.contains("重复") {
        (
            "duplicate_id",
            "存在重复节点 ID，请检查跨文件 ID 唯一性或运行 `/validate.open_and_fix`（切勿静默删除 ID）。",
            Some("validate.open_and_fix"),
        )
    } else if blob.contains("cycle") || blob.contains("prereq") || blob.contains("先修") {
        (
            "prereq_cycle",
            "先修依赖存在环路或越界引用，请检查同级 prerequisiteIds 并解除循环。",
            Some("validate.open_and_fix"),
        )
    } else if blob.contains("transcript")
        || blob.contains("audioasset")
        || blob.contains("listening")
        || blob.contains("听力")
        || blob.contains("音频")
    {
        (
            "missing_transcript",
            "听力阶段缺少 audioAsset 或 transcript，可运行 `/listening` 或 `/transcript-gap` 补齐。",
            Some("listening.fill_gaps"),
        )
    } else if blob.contains("empty lesson") || blob.contains("no items") || blob.contains("空课")
    {
        (
            "empty_lesson",
            "课时没有可用题目或内容，可运行 `/lesson.fill_empty` 生成教学内容。",
            Some("lesson.fill_empty"),
        )
    } else if blob.contains("runtimetype")
        || blob.contains("unknown interaction")
        || blob.contains("非法题型")
    {
        (
            "unknown_runtime",
            "题型 runtimeType 不在课程 Schema 允许列表中，请切换为规范题型或运行 `/fix`。",
            Some("validate.open_and_fix"),
        )
    } else if blob.contains("[待补]")
        || blob.contains("needs-review")
        || blob.contains("needs_review")
        || blob.contains("待补")
    {
        (
            "placeholder",
            "存在待补占位或 needs-review 词条，可运行 `/stubs` 批量补全并清理标签。",
            Some("resource.fill_stubs_batch"),
        )
    } else if blob.contains("pos") || blob.contains("词性") {
        (
            "unknown_pos",
            "词汇 POS 不在 10 类规范闭集内或与标签冲突，可运行 `/pos` 对齐。",
            Some("resource.align_pos_tags"),
        )
    } else if blob.contains("guide") || blob.contains("导览") {
        (
            "guide_schema",
            "导览块 Schema 不规范，请按 5 种规范块（text/terms/classification/suffixBuilder/wordOrder）修正。",
            Some("validate.open_and_fix"),
        )
    } else if blob.contains("missing") || blob.contains("required") || blob.contains("缺少") {
        (
            "missing_field",
            "必填字段缺失：补全字段或运行 `/fix` 让 AI 修正。",
            Some("validate.open_and_fix"),
        )
    } else {
        (
            "fallback",
            "在底部校验面板点击定位，或运行 `/fix` 提议补丁（需预览确认）。",
            Some("validate.open_and_fix"),
        )
    }
}

fn quality_dimension_rule(
    dim: &str,
) -> (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
) {
    match dim {
        "coverage" => (
            "quality_coverage",
            "课时/词汇覆盖不足",
            "存在空课时或词条复用偏低，可运行 `/lesson.fill_empty` 填充空课或手编补题。",
            Some("lesson.fill_empty"),
        ),
        "balance" => (
            "quality_balance",
            "题型配比失衡",
            "题型分布过于单一，可运行 `/balance`（lesson.balance）丰富题型梯度。",
            Some("lesson.balance"),
        ),
        "distractor" => (
            "quality_distractor",
            "干扰项质量不足",
            "选择题选项不足 3 个、重复或存在歧义，可运行 `/distractors`（item.distractor_boost）强化干扰项。",
            Some("item.distractor_boost"),
        ),
        "level_fit" => (
            "quality_level_fit",
            "难度与 CEFR 级别不匹配",
            "单课题量偏少或超出 CEFR 级别规范，建议调整题量/句长或运行 `/fix`。",
            Some("validate.open_and_fix"),
        ),
        "audio_ready" => (
            "quality_audio_ready",
            "听力材料不完整",
            "部分听力阶段缺少 audioAsset 或 transcript，可运行 `/listening`（listening.fill_gaps）补全。",
            Some("listening.fill_gaps"),
        ),
        "resource_hygiene" => (
            "quality_resource_hygiene",
            "资源卫生不达标",
            "存在缺失 runtimeType、占位词条或待审资源，可运行 `/stubs` 或 `/autopilot` 清理。",
            Some("resource.fill_stubs_batch"),
        ),
        _ => (
            "quality_other",
            "内容质量提示",
            "建议进入 `/campaign` 查看低分维度并定向治理。",
            Some("quality.campaign_worst_n"),
        ),
    }
}

/// Structured `/why` diagnostic covering validation Errors, Warnings, AND all 6 `content_quality` dimensions.
pub fn explain_validation_why_structured(store: &CourseStore) -> WhyExplanation {
    let mut items: Vec<WhyItem> = Vec::new();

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

    for p in errs.iter().take(10) {
        let (rule_id, detail, action_id) = classify_problem_rule(&p.path, &p.message);
        items.push(WhyItem {
            message: format!("[错误][{}] {}", p.path, p.message),
            detail: detail.to_string(),
            rule_id: rule_id.to_string(),
            action_id: action_id.map(ToString::to_string),
        });
    }
    for p in warns.iter().take(10) {
        let (rule_id, detail, action_id) = classify_problem_rule(&p.path, &p.message);
        items.push(WhyItem {
            message: format!("[警告][{}] {}", p.path, p.message),
            detail: detail.to_string(),
            rule_id: rule_id.to_string(),
            action_id: action_id.map(ToString::to_string),
        });
    }

    // Evaluate all 6 content_quality dimensions across sections
    let mut seen_dims: BTreeSet<(String, String)> = BTreeSet::new();
    for sec in &store.bundle.sections {
        let report = score_section_quality(sec);
        for issue in report.issues.iter().take(12) {
            let key = (sec.id.clone(), issue.dimension.clone());
            if seen_dims.insert(key) {
                let (rule_id, label, detail, action_id) = quality_dimension_rule(&issue.dimension);
                items.push(WhyItem {
                    message: format!(
                        "[质量·{}][{}/{}] {}：{}",
                        issue.dimension, sec.id, issue.lesson_id, label, issue.message
                    ),
                    detail: detail.to_string(),
                    rule_id: rule_id.to_string(),
                    action_id: action_id.map(ToString::to_string),
                });
            }
        }
        for d in &report.dimensions {
            if d.score < 0.85 {
                let key = (sec.id.clone(), d.dimension.clone());
                if seen_dims.insert(key) {
                    let (rule_id, label, detail, action_id) = quality_dimension_rule(&d.dimension);
                    items.push(WhyItem {
                        message: format!(
                            "[质量·{}][{}] {}（评分 {:.0}%）",
                            d.dimension,
                            sec.id,
                            label,
                            d.score * 100.0
                        ),
                        detail: d.fix_hint.clone().unwrap_or_else(|| detail.to_string()),
                        rule_id: rule_id.to_string(),
                        action_id: action_id.map(ToString::to_string),
                    });
                }
            }
        }
    }

    let summary = if errs.is_empty() && warns.is_empty() {
        if items.is_empty() {
            "✅ 当前无校验或 Lint 问题。可运行 `/health` 检查空课/音频缺口或 `/campaign` 检查 6 维质量。".to_string()
        } else {
            format!(
                "✅ 当前无校验或 Lint 问题（另检出 {} 条 6 维内容质量可优化项）。",
                items.len()
            )
        }
    } else {
        format!(
            "🩺 /why 诊断摘要：共 {} 条阻断错误、{} 条规范警告（含 6 维内容质量共 {} 条建议）。",
            errs.len(),
            warns.len(),
            items.len()
        )
    };

    WhyExplanation { summary, items }
}

/// Explain current validation/lint problems and 6-dimension quality findings in plain Chinese (`/why`).
pub fn explain_validation_why(store: &CourseStore) -> String {
    let exp = explain_validation_why_structured(store);
    if exp.items.is_empty() {
        return exp.summary;
    }
    let mut out = format!("{}\n", exp.summary);
    for (i, item) in exp.items.iter().take(12).enumerate() {
        let act = item
            .action_id
            .as_deref()
            .map(|a| format!(" [动作: `{a}`]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}. {}{}\n   → {}\n",
            i + 1,
            item.message,
            act,
            item.detail
        ));
    }
    out
}

// ── Detailed `/compare` Section Diff (Jaccard %, only_a/only_b, CEFR, Empty) ──

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionCompareSnapshot {
    pub section_id: String,
    pub name: String,
    pub level: String,
    pub unit_count: usize,
    pub lesson_count: usize,
    pub empty_lesson_count: usize,
    pub item_count: usize,
    pub terms: BTreeSet<String>,
    pub runtime_types: BTreeMap<String, usize>,
}

#[derive(Debug, Clone)]
pub struct SectionCompareReport {
    pub a: SectionCompareSnapshot,
    pub b: SectionCompareSnapshot,
    pub overlap_terms: Vec<String>,
    pub only_a: Vec<String>,
    pub only_b: Vec<String>,
    /// Jaccard similarity `|A ∩ B| / |A ∪ B|` in `[0.0, 1.0]`.
    pub jaccard_overlap: f64,
}

/// Compute a detailed pairwise comparison between two sections (`compare_sections.py` parity).
pub fn compare_sections_detailed(
    store: &CourseStore,
    args: &str,
) -> Result<SectionCompareReport, String> {
    if store.bundle.sections.len() < 2 {
        return Err("当前课程章节不足 2 个，无法对比。".to_string());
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

    let vocab_map: HashMap<&str, &str> = store
        .bundle
        .vocab
        .iter()
        .map(|v| (v.id.as_str(), v.term.as_str()))
        .collect();
    let expr_map: HashMap<&str, &str> = store
        .bundle
        .expressions
        .iter()
        .map(|e| (e.id.as_str(), e.term.as_str()))
        .collect();

    let snapshot_of = |sec: &turna_course_core::Section| -> SectionCompareSnapshot {
        let mut lesson_count = 0usize;
        let mut empty_lesson_count = 0usize;
        let mut item_count = 0usize;
        let mut terms = BTreeSet::new();
        let mut runtime_types: BTreeMap<String, usize> = BTreeMap::new();

        for u in &sec.units {
            for l in &u.lessons {
                lesson_count += 1;
                if l.is_empty() {
                    empty_lesson_count += 1;
                }
                for it in iter_lesson_interactions(l) {
                    item_count += 1;
                    if let Some(rt) = it.get("runtimeType").and_then(|v| v.as_str()) {
                        *runtime_types.entry(rt.to_string()).or_insert(0) += 1;
                    }
                    if let Some(wid) = it.get("wordId").and_then(|v| v.as_str()) {
                        let w = wid.trim();
                        if !w.is_empty() {
                            if let Some(&t) = vocab_map.get(w) {
                                let clean = t.trim().to_lowercase();
                                if !clean.is_empty() {
                                    terms.insert(clean);
                                }
                            } else {
                                terms.insert(format!("id:{w}"));
                            }
                        }
                    }
                    if let Some(eid) = it.get("expressionId").and_then(|v| v.as_str()) {
                        let e = eid.trim();
                        if !e.is_empty() {
                            if let Some(&t) = expr_map.get(e) {
                                let clean = t.trim().to_lowercase();
                                if !clean.is_empty() {
                                    terms.insert(clean);
                                }
                            } else {
                                terms.insert(format!("id:{e}"));
                            }
                        }
                    }
                    for key in ["word", "term", "targetText"] {
                        if let Some(t) = it.get(key).and_then(|v| v.as_str()) {
                            let clean = t.trim().to_lowercase();
                            if !clean.is_empty() {
                                terms.insert(clean);
                            }
                        }
                    }
                }
            }
        }
        SectionCompareSnapshot {
            section_id: sec.id.clone(),
            name: sec.name.clone(),
            level: sec
                .level
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("—")
                .to_string(),
            unit_count: sec.units.len(),
            lesson_count,
            empty_lesson_count,
            item_count,
            terms,
            runtime_types,
        }
    };

    let a = snapshot_of(&store.bundle.sections[idx_a]);
    let b = snapshot_of(&store.bundle.sections[idx_b]);
    let overlap_terms: Vec<String> = a.terms.intersection(&b.terms).cloned().collect();
    let only_a: Vec<String> = a.terms.difference(&b.terms).cloned().collect();
    let only_b: Vec<String> = b.terms.difference(&a.terms).cloned().collect();
    let union_len = a.terms.union(&b.terms).count();
    let jaccard_overlap = if union_len == 0 {
        0.0
    } else {
        overlap_terms.len() as f64 / union_len as f64
    };

    Ok(SectionCompareReport {
        a,
        b,
        overlap_terms,
        only_a,
        only_b,
        jaccard_overlap,
    })
}

/// Compare two sections structurally including CEFR levels, empty lessons, Jaccard overlap %,
/// `only_a`/`only_b` term samples, and interaction distribution (`/compare [secA] [secB]`).
pub fn compare_sections_summary(store: &CourseStore) -> String {
    compare_sections_summary_args(store, "")
}

pub fn compare_sections_summary_args(store: &CourseStore, args: &str) -> String {
    let report = match compare_sections_detailed(store, args) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let fmt_types = |types: &BTreeMap<String, usize>| -> String {
        if types.is_empty() {
            return "—".to_string();
        }
        types
            .iter()
            .take(6)
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let sample =
        |list: &[String]| -> String { list.iter().take(8).cloned().collect::<Vec<_>>().join(", ") };

    let mut lines = vec![
        format!(
            "📊 章节对比（词汇重叠 {} 词 · Jaccard {:.0}%）：",
            report.overlap_terms.len(),
            report.jaccard_overlap * 100.0
        ),
        format!("• CEFR 级别：{} vs {}", report.a.level, report.b.level),
        format!(
            "• {} ({}) [{}]：{} Units · {} 课（空 {}）· {} 题 · 关联 {} 词 [{}]",
            report.a.name,
            report.a.section_id,
            report.a.level,
            report.a.unit_count,
            report.a.lesson_count,
            report.a.empty_lesson_count,
            report.a.item_count,
            report.a.terms.len(),
            fmt_types(&report.a.runtime_types)
        ),
        format!(
            "• {} ({}) [{}]：{} Units · {} 课（空 {}）· {} 题 · 关联 {} 词 [{}]",
            report.b.name,
            report.b.section_id,
            report.b.level,
            report.b.unit_count,
            report.b.lesson_count,
            report.b.empty_lesson_count,
            report.b.item_count,
            report.b.terms.len(),
            fmt_types(&report.b.runtime_types)
        ),
        format!(
            "• 词汇分布：仅 A {} 词 · 仅 B {} 词",
            report.only_a.len(),
            report.only_b.len()
        ),
    ];
    if !report.only_a.is_empty() {
        lines.push(format!("• 仅 A 样例：{}", sample(&report.only_a)));
    }
    if !report.only_b.is_empty() {
        lines.push(format!("• 仅 B 样例：{}", sample(&report.only_b)));
    }
    lines.join("\n")
}

// ── Synchronous Slash + Natural-Language Router ────────────────────────────

pub fn route_user_intent(input: &str, store: &CourseStore) -> RoutedIntent {
    route_user_intent_meta(input, store).intent
}

pub fn route_user_intent_meta(input: &str, store: &CourseStore) -> IntentMeta {
    let q = input.trim();

    let wrap = |intent: RoutedIntent,
                confidence: f32,
                requires_confirm_s04: bool,
                skill_id: &'static str| {
        IntentMeta {
            intent,
            confidence,
            requires_confirm_s04,
            skill_id,
        }
    };

    // 1. Slash commands (exact & argument forms — all canonical & health action_ids)
    //    Single-pass token dispatch: zero repeated `to_lowercase()` or `format!("{cmd} ")`.
    if q.starts_with('/') {
        let (first_tok, rest_opt) = match q.find(' ') {
            Some(idx) => (&q[..idx], Some(q[idx + 1..].trim())),
            None => (q, None),
        };
        let has_arg = rest_opt.is_some();
        let rest_str = rest_opt.unwrap_or("");
        let cmd = first_tok.to_ascii_lowercase();

        match cmd.as_str() {
            "/help" | "/?" | "/app.help" if !has_arg => {
                return wrap(
                    RoutedIntent::ShowHelp(build_help_summary()),
                    1.0,
                    false,
                    "help",
                );
            }
            "/why" => {
                return wrap(
                    RoutedIntent::ExplainValidationWhy(explain_validation_why(store)),
                    1.0,
                    false,
                    "why",
                );
            }
            "/app.why" if !has_arg => {
                return wrap(
                    RoutedIntent::ExplainValidationWhy(explain_validation_why(store)),
                    1.0,
                    false,
                    "why",
                );
            }
            "/fix" if !has_arg => {
                return wrap(
                    RoutedIntent::TriggerAiFix,
                    1.0,
                    true,
                    "validate.open_and_fix",
                );
            }
            "/validate.open_and_fix" => {
                return wrap(
                    RoutedIntent::TriggerAiFix,
                    1.0,
                    true,
                    "validate.open_and_fix",
                );
            }
            "/validate" if !has_arg => {
                return wrap(RoutedIntent::RunValidate, 1.0, false, "validate");
            }
            "/reading.passages_gen" | "/reading-gen" if !has_arg => {
                return wrap(
                    RoutedIntent::GenerateReadingPassage,
                    1.0,
                    true,
                    "reading.passages_gen",
                );
            }
            "/lesson.fill_empty" | "/fill" if !has_arg => {
                return wrap(
                    RoutedIntent::FillEmptyLesson,
                    1.0,
                    true,
                    "lesson.fill_empty",
                );
            }
            "/unit.spiral_vocab" | "/spiral" if !has_arg => {
                return wrap(
                    RoutedIntent::SpiralVocabUnit,
                    1.0,
                    true,
                    "unit.spiral_vocab",
                );
            }
            "/quality.campaign_worst_n" if !has_arg => {
                return wrap(
                    RoutedIntent::OpenQualityCampaign,
                    1.0,
                    false,
                    "quality.campaign_worst_n",
                );
            }
            "/listening.fill_gaps" | "/listening" if !has_arg => {
                return wrap(
                    RoutedIntent::FillListeningGaps,
                    1.0,
                    true,
                    "listening.fill_gaps",
                );
            }
            "/listening.transcript_gap" | "/transcript-gap" if !has_arg => {
                return wrap(
                    RoutedIntent::FillListeningTranscriptGap,
                    1.0,
                    true,
                    "listening.transcript_gap",
                );
            }
            "/resource.dedupe_suggest" | "/dedupe" if !has_arg => {
                return wrap(
                    RoutedIntent::DedupeResources,
                    1.0,
                    false,
                    "resource.dedupe_suggest",
                );
            }
            "/resource.resolve_term_conflicts" | "/conflicts" if !has_arg => {
                return wrap(
                    RoutedIntent::RunTermConflictSkill,
                    1.0,
                    false,
                    "resource.resolve_term_conflicts",
                );
            }
            "/stubs" | "/fill-stubs" | "/resource.fill_stubs_batch" | "/resource.fill_stubs"
                if !has_arg =>
            {
                return wrap(
                    RoutedIntent::FillResourceStubs,
                    1.0,
                    true,
                    "resource.fill_stubs_batch",
                );
            }
            "/polish" | "/resource.batch_polish" if !has_arg => {
                return wrap(
                    RoutedIntent::BatchPolishResources,
                    1.0,
                    true,
                    "resource.batch_polish",
                );
            }
            "/unit-batch-regen" | "/unit.batch_regenerate" => {
                return wrap(
                    RoutedIntent::BatchRegenerateUnits(rest_str.to_string()),
                    1.0,
                    true,
                    "unit.batch_regenerate",
                );
            }
            "/batch-regen" | "/lesson.batch_regenerate" => {
                return wrap(
                    RoutedIntent::BatchRegenerateLessons(rest_str.to_string()),
                    1.0,
                    true,
                    "lesson.batch_regenerate",
                );
            }
            "/regenerate" | "/lesson.regenerate" | "/unit.regenerate" => {
                return wrap(
                    RoutedIntent::RegenerateNode(rest_str.to_string()),
                    1.0,
                    true,
                    "lesson.regenerate",
                );
            }
            "/balance" | "/lesson.balance" if !has_arg => {
                return wrap(RoutedIntent::BalanceLesson, 1.0, true, "lesson.balance");
            }
            "/batch-template" | "/lesson.batch_set_template" => {
                return wrap(
                    RoutedIntent::BatchSetTemplate(rest_str.to_string()),
                    1.0,
                    true,
                    "lesson.batch_set_template",
                );
            }
            "/to-listening" | "/item.to_listening" if !has_arg => {
                return wrap(
                    RoutedIntent::ConvertItemToListening,
                    1.0,
                    true,
                    "item.to_listening",
                );
            }
            "/similar" | "/item.similar" if !has_arg => {
                return wrap(RoutedIntent::GenerateSimilarItem, 1.0, true, "item.similar");
            }
            "/distractors" | "/item.distractor_boost" if !has_arg => {
                return wrap(
                    RoutedIntent::BoostDistractors,
                    1.0,
                    true,
                    "item.distractor_boost",
                );
            }
            "/explain-diff" | "/git.explain_diff" if !has_arg => {
                return wrap(RoutedIntent::ExplainGitDiff, 1.0, false, "git.explain_diff");
            }
            "/git.commit_message" | "/commit-message" if !has_arg => {
                return wrap(
                    RoutedIntent::GenerateGitCommitMessage,
                    1.0,
                    false,
                    "git.commit_message",
                );
            }
            "/goal-expand" => {
                return wrap(
                    RoutedIntent::ExpandGoalWithAi(rest_str.to_string()),
                    1.0,
                    false,
                    "goal.expand_llm",
                );
            }
            "/import-draft" | "/textbook.import_draft" if !has_arg => {
                return wrap(
                    RoutedIntent::ImportWorkshopDraft,
                    1.0,
                    true,
                    "workshop.import_draft",
                );
            }
            "/grounded-fill" | "/textbook.grounded_fill" => {
                return wrap(
                    RoutedIntent::RunGroundedFill(rest_str.to_string()),
                    1.0,
                    true,
                    "workshop.grounded_fill",
                );
            }
            "/unit.edit" => {
                return wrap(
                    RoutedIntent::TriggerAiUnitEdit(rest_str.to_string()),
                    1.0,
                    true,
                    "ai.unit_edit",
                );
            }
            "/item.rewrite" => {
                return wrap(
                    RoutedIntent::TriggerAiItemRewrite(rest_str.to_string()),
                    1.0,
                    true,
                    "ai.item_rewrite",
                );
            }
            "/edit" | "/ai-edit" | "/lesson.edit" | "/section.edit" | "/lesson.fill" => {
                return wrap(
                    RoutedIntent::TriggerAiNodeEdit(rest_str.to_string()),
                    1.0,
                    true,
                    "ai.node_edit",
                );
            }
            "/autopilot.preview" | "/soft" if !has_arg => {
                return wrap(
                    RoutedIntent::PreviewSoftAutopilot,
                    1.0,
                    false,
                    "autopilot.preview",
                );
            }
            "/autopilot" if !has_arg => {
                return wrap(RoutedIntent::RunSoftAutopilot, 1.0, false, "autopilot.soft");
            }
            "/health" if !has_arg => {
                return wrap(RoutedIntent::RunHealthAudit, 1.0, false, "health");
            }
            "/campaign" if !has_arg => {
                return wrap(
                    RoutedIntent::OpenQualityCampaign,
                    1.0,
                    false,
                    "quality.campaign",
                );
            }
            "/quality" => {
                return wrap(
                    RoutedIntent::OpenQualityCampaign,
                    1.0,
                    false,
                    "quality.campaign",
                );
            }
            "/goal" | "/goal-run" => {
                return wrap(
                    RoutedIntent::PlanGoal(rest_str.to_string()),
                    1.0,
                    true,
                    "goal.plan",
                );
            }
            "/compare" | "/course.compare" | "/course.compare_sections" => {
                return wrap(
                    RoutedIntent::CompareSections(compare_sections_summary_args(store, rest_str)),
                    1.0,
                    false,
                    "compare",
                );
            }
            "/plan" if !has_arg => {
                return wrap(RoutedIntent::OpenCoursePlan, 1.0, false, "plan");
            }
            "/delivery" if !has_arg => {
                return wrap(RoutedIntent::OpenDelivery, 1.0, false, "delivery");
            }
            "/publish.brief" | "/publish" if !has_arg => {
                return wrap(RoutedIntent::ShowPublishBrief, 1.0, false, "publish.brief");
            }
            "/save.brief" if !has_arg => {
                return wrap(RoutedIntent::ShowSaveBrief, 1.0, false, "save.brief");
            }
            "/resources" | "/resource.open_hygiene" if !has_arg => {
                return wrap(RoutedIntent::OpenResources, 1.0, false, "resources");
            }
            "/vocab" if !has_arg => {
                return wrap(
                    RoutedIntent::OpenResourcesSubtab("vocab".to_string()),
                    1.0,
                    false,
                    "resources",
                );
            }
            "/expressions" if !has_arg => {
                return wrap(
                    RoutedIntent::OpenResourcesSubtab("expressions".to_string()),
                    1.0,
                    false,
                    "resources",
                );
            }
            "/grammar" if !has_arg => {
                return wrap(
                    RoutedIntent::OpenResourcesSubtab("grammar".to_string()),
                    1.0,
                    false,
                    "resources",
                );
            }
            "/workshop" | "/attachments" | "/textbook.open_workshop" if !has_arg => {
                return wrap(RoutedIntent::OpenWorkshop, 1.0, false, "workshop");
            }
            "/teacher" if !has_arg => {
                return wrap(RoutedIntent::OpenTeacher, 1.0, false, "teacher");
            }
            "/git" if !has_arg => {
                return wrap(RoutedIntent::OpenGitLibrary, 1.0, false, "git");
            }
            "/git.status" | "/git.commit" if !has_arg => {
                return wrap(RoutedIntent::RunGitStatusSkill, 1.0, false, "git.status");
            }
            "/audio" if !has_arg => {
                return wrap(RoutedIntent::OpenAudioGenerator, 1.0, false, "audio");
            }
            "/manifest" if !has_arg => {
                return wrap(RoutedIntent::OpenManifestEditor, 1.0, false, "manifest");
            }
            "/preview" if !has_arg => {
                return wrap(RoutedIntent::OpenWebPreview, 1.0, false, "preview");
            }
            "/ocr" | "/textbook.ocr_suggest" if !has_arg => {
                return wrap(RoutedIntent::RunOcrSkill, 1.0, false, "ocr.local");
            }
            "/screenshot" | "/screenshot-explain" | "/app.screenshot_explain" => {
                return wrap(
                    RoutedIntent::RunScreenshotSkill(rest_str.to_string()),
                    1.0,
                    false,
                    "screenshot.review",
                );
            }
            "/voice" if !has_arg => {
                return wrap(RoutedIntent::RunVoiceSkill, 1.0, false, "voice.capture");
            }
            "/pos" | "/pos-align" | "/resource.align_pos_tags" if !has_arg => {
                return wrap(
                    RoutedIntent::RunPosSkill,
                    1.0,
                    false,
                    "resource.align_pos_tags",
                );
            }
            "/outline" | "/course.outline_shells" => {
                return wrap(
                    RoutedIntent::ApplyOutlineShell(rest_str.to_string()),
                    1.0,
                    true,
                    "outline.apply",
                );
            }
            "/pin" | "/app.pin" if !has_arg => {
                return wrap(RoutedIntent::PinCurrent, 1.0, false, "focus.pin");
            }
            "/unpin" if !has_arg => {
                return wrap(RoutedIntent::UnpinCurrent, 1.0, false, "focus.unpin");
            }
            "/mute.today" if !has_arg => {
                return wrap(RoutedIntent::MuteUntilEndOfDay, 1.0, false, "mute");
            }
            "/mute" if !has_arg => {
                return wrap(RoutedIntent::MuteSuggestions(4), 1.0, false, "mute");
            }
            "/unmute" | "/clear" if !has_arg => {
                return wrap(RoutedIntent::UnmuteSuggestions, 1.0, false, "unmute");
            }
            "/mode" => {
                return wrap(
                    RoutedIntent::SetExperienceMode(ExperienceMode::from_str_id(rest_str)),
                    1.0,
                    false,
                    "policy.mode",
                );
            }
            "/demote" if !has_arg => {
                return wrap(
                    RoutedIntent::EmergencyDemote,
                    1.0,
                    false,
                    "policy.emergency_demote",
                );
            }
            "/clear-profile" | "/memory.clear_author" if !has_arg => {
                return wrap(RoutedIntent::ClearAuthorProfile, 1.0, true, "profile.clear");
            }
            "/reset-breakers" if !has_arg => {
                return wrap(
                    RoutedIntent::ResetCircuitBreakers,
                    1.0,
                    false,
                    "circuit.reset",
                );
            }
            _ => {}
        }
    }

    let lower = q.to_lowercase();

    // 2. Chinese-first natural-language keyword routing
    if lower.contains("帮助") || lower == "help" {
        return wrap(
            RoutedIntent::ShowHelp(build_help_summary()),
            0.85,
            false,
            "help",
        );
    }
    if lower.contains("截图") || lower.contains("screenshot") {
        return wrap(
            RoutedIntent::RunScreenshotSkill(q.to_string()),
            0.85,
            false,
            "screenshot.review",
        );
    }
    if lower.contains("ocr") || lower.contains("识图") || lower.contains("图片转文字") {
        return wrap(RoutedIntent::RunOcrSkill, 0.85, false, "ocr.local");
    }
    if lower.contains("语音") || lower.contains("听写命令") {
        return wrap(RoutedIntent::RunVoiceSkill, 0.85, false, "voice.capture");
    }
    if lower.contains("词性") || lower.contains("pos") {
        return wrap(
            RoutedIntent::RunPosSkill,
            0.85,
            false,
            "resource.align_pos_tags",
        );
    }
    if lower.contains("冲突") || lower.contains("同词异译") {
        return wrap(
            RoutedIntent::RunTermConflictSkill,
            0.85,
            false,
            "resource.resolve_term_conflicts",
        );
    }
    if lower.contains("待补") || lower.contains("needs-review") || lower.contains("清待补") {
        return wrap(
            RoutedIntent::FillResourceStubs,
            0.85,
            true,
            "resource.fill_stubs_batch",
        );
    }
    if lower.contains("批量润色") || lower.contains("润色词条") {
        return wrap(
            RoutedIntent::BatchPolishResources,
            0.85,
            true,
            "resource.batch_polish",
        );
    }
    if lower.contains("题型配比") || lower.contains("平衡题型") {
        return wrap(RoutedIntent::BalanceLesson, 0.85, true, "lesson.balance");
    }
    if lower.contains("螺旋复现") || lower.contains("螺旋题") {
        return wrap(
            RoutedIntent::SpiralVocabUnit,
            0.85,
            true,
            "unit.spiral_vocab",
        );
    }
    if lower.contains("阅读短文") || lower.contains("阅读段落") {
        return wrap(
            RoutedIntent::GenerateReadingPassage,
            0.85,
            true,
            "reading.passages_gen",
        );
    }
    if lower.contains("听力缺口") || lower.contains("补听力") {
        return wrap(
            RoutedIntent::FillListeningGaps,
            0.85,
            true,
            "listening.fill_gaps",
        );
    }
    if lower.contains("换干扰") || lower.contains("干扰项") {
        return wrap(
            RoutedIntent::BoostDistractors,
            0.85,
            true,
            "item.distractor_boost",
        );
    }
    if lower.contains("转听力") || lower.contains("改为听力题") {
        return wrap(
            RoutedIntent::ConvertItemToListening,
            0.85,
            true,
            "item.to_listening",
        );
    }
    if lower.contains("相似题") || lower.contains("平行题") {
        return wrap(
            RoutedIntent::GenerateSimilarItem,
            0.85,
            true,
            "item.similar",
        );
    }
    if lower.contains("解释改动") || lower.contains("解释diff") || lower.contains("解释 diff")
    {
        return wrap(
            RoutedIntent::ExplainGitDiff,
            0.85,
            false,
            "git.explain_diff",
        );
    }
    if lower.contains("规范")
        || lower.contains("autopilot")
        || lower.contains("清理")
        || lower.contains("去重")
    {
        return wrap(
            RoutedIntent::RunSoftAutopilot,
            0.85,
            false,
            "autopilot.soft",
        );
    }
    if lower.contains("战役") || lower.contains("最差") || lower.contains("质量") {
        return wrap(
            RoutedIntent::OpenQualityCampaign,
            0.85,
            false,
            "quality.campaign_worst_n",
        );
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
        return wrap(
            RoutedIntent::PlanGoal(q.to_string()),
            0.85,
            true,
            "goal.plan",
        );
    }
    if lower.contains("修复") || lower.contains("修正") {
        return wrap(
            RoutedIntent::TriggerAiFix,
            0.80,
            true,
            "validate.open_and_fix",
        );
    }
    if lower.contains("体检")
        || lower.contains("健康")
        || lower.contains("health")
        || lower.contains("空课")
    {
        return wrap(RoutedIntent::RunHealthAudit, 0.85, false, "health");
    }
    if lower.contains("校验") || lower.contains("验证") || lower.contains("validate") {
        return wrap(RoutedIntent::RunValidate, 0.85, false, "validate");
    }
    if lower.contains("工坊")
        || lower.contains("教材")
        || lower.contains("生成")
        || lower.contains("workshop")
    {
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
    if lower.contains("词汇")
        || lower.contains("表达")
        || lower.contains("语法")
        || lower.contains("资源")
    {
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

// ── Async LLM Intent Classification (`intent_llm.py` parity) ───────────────

/// Closed set of classifiable action IDs permitted for `classify_intent_llm`.
pub const ALLOWED_LLM_ACTION_IDS: &[&str] = &[
    "validate",
    "validate.open_and_fix",
    "why",
    "health",
    "compare",
    "autopilot.soft",
    "autopilot.preview",
    "quality.campaign_worst_n",
    "lesson.fill_empty",
    "lesson.balance",
    "lesson.regenerate",
    "lesson.batch_regenerate",
    "lesson.batch_set_template",
    "unit.regenerate",
    "unit.batch_regenerate",
    "unit.spiral_vocab",
    "reading.passages_gen",
    "listening.fill_gaps",
    "listening.transcript_gap",
    "item.rewrite",
    "item.to_listening",
    "item.similar",
    "item.distractor_boost",
    "resource.fill_stubs_batch",
    "resource.batch_polish",
    "resource.dedupe_suggest",
    "resource.resolve_term_conflicts",
    "resource.align_pos_tags",
    "git.status",
    "git.commit_message",
    "git.explain_diff",
    "goal.plan",
    "goal.expand_llm",
    "workshop.import_draft",
    "workshop.grounded_fill",
    "ocr.local",
    "screenshot.review",
    "voice.capture",
    "save.brief",
    "publish.brief",
    "plan",
    "delivery",
    "resources",
    "workshop",
    "teacher",
    "audio",
    "manifest",
    "preview",
];

/// Map a closed-set `action_id` directly to an `IntentMeta` (returns `None` if unknown).
pub fn route_action_id(
    action_id: &str,
    raw_input: &str,
    store: &CourseStore,
) -> Option<IntentMeta> {
    let aid = action_id.trim();
    if !ALLOWED_LLM_ACTION_IDS.contains(&aid) {
        return None;
    }
    let slash_cmd = match aid {
        "item.rewrite" => format!("/item.rewrite {}", raw_input.trim()),
        "goal.plan" => format!("/goal {}", raw_input.trim()),
        "goal.expand_llm" => format!("/goal-expand {}", raw_input.trim()),
        "workshop.import_draft" => "/import-draft".to_string(),
        "workshop.grounded_fill" => format!("/grounded-fill {}", raw_input.trim()),
        "ocr.local" => "/ocr".to_string(),
        "screenshot.review" => format!("/screenshot {}", raw_input.trim()),
        "voice.capture" => "/voice".to_string(),
        "autopilot.soft" => "/autopilot".to_string(),
        "autopilot.preview" => "/autopilot.preview".to_string(),
        other => format!("/{other}"),
    };
    let meta = route_user_intent_meta(&slash_cmd, store);
    if matches!(meta.intent, RoutedIntent::Unknown(_)) {
        None
    } else {
        Some(meta)
    }
}

/// Pure parser for `classify_intent_llm` JSON output
/// `{"action_id":"...","confidence":0.0..1.0,"label":"..."}`.
/// Enforces closed-set membership and `LLM_INTENT_MIN_CONFIDENCE` (`0.55`).
pub fn parse_llm_intent_reply(
    raw: &Value,
    raw_input: &str,
    store: &CourseStore,
) -> Option<IntentMeta> {
    let action_id = raw
        .get("action_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let conf = raw
        .get("confidence")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0) as f32;
    if conf < LLM_INTENT_MIN_CONFIDENCE {
        return None;
    }
    let mut meta = route_action_id(action_id, raw_input, store)?;
    meta.confidence = conf;
    Some(meta)
}

/// Async LLM intent fallback classifier (`intent_llm.py` parity).
/// Maps free-text input strictly onto `ALLOWED_LLM_ACTION_IDS`, rejecting low-confidence
/// (`< 0.55`) or out-of-set predictions without ever auto-dispatching mutations.
pub async fn classify_intent_llm(
    client: &AiClient,
    cfg: &AiConfig,
    raw_input: &str,
    store: &CourseStore,
) -> Result<IntentMeta, String> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err("输入为空，无法分类意图".to_string());
    }
    let sys = "You are an intent classifier for the Turna language-course editor command palette.\n\
               Map the author's free-text request to exactly ONE `action_id` from the allowed list.\n\
               Reply ONLY with JSON: {\"action_id\":\"<id>\"|null,\"confidence\":0.0-1.0,\"label\":\"<short chinese>\"}\n\
               If nothing fits clearly, reply {\"action_id\":null,\"confidence\":0.0}. Never invent action ids.";
    let user = format!(
        "Allowed action_ids:\n{}\n\nAuthor text:\n{trimmed}",
        ALLOWED_LLM_ACTION_IDS.join(", ")
    );
    let reply = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    parse_llm_intent_reply(&reply, trimmed, store)
        .ok_or_else(|| "LLM 未命中高置信度允许技能（已拦截以防误执行）".to_string())
}
