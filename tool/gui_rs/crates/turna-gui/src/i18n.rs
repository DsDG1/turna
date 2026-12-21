//! Teacher-facing Chinese field & layer label mapping.
//!
//! Mirrors `retired-python-gui/src/i18n/labels.py` 1:1 so raw engineering JSON keys
//! (`frontHtml`, `correctIndex`, `wordFormMap`, etc.) never leak into the UI.

/// Map an engineering JSON field key to its teacher-facing Chinese display label.
pub fn field_label(field: &str) -> &'static str {
    match field {
        "id" => "编号",
        "name" => "名称",
        "description" => "描述",
        "term" => "词",
        "translation" => "翻译",
        "pronunciation" => "发音",
        "audioAsset" => "音频",
        "audioAssets" => "音频列表",
        "imageAsset" => "图片",
        "imageAssets" => "图片列表",
        "imageAlt" => "插图替代文本",
        "wordFormMap" => "词形映射",
        "frontAudioAssets" => "正面音频列表",
        "frontImageAssets" => "正面图片列表",
        "backAudioAssets" => "背面音频列表",
        "backImageAssets" => "背面图片列表",
        "tags" => "标签",
        "wordId" => "词",
        "expressionId" => "表达",
        "grammarPointId" => "语法点",
        "linkedGrammarPointIds" => "关联语法点",
        "prompt" => "题干",
        "options" => "选项",
        "correctIndex" => "正确答案",
        "correctIndices" => "正确答案索引",
        "minSelections" => "最少选择数",
        "maxSelections" => "最多选择数",
        "sentence" => "句子",
        "answer" => "答案",
        "answerText" => "参考答案",
        "choices" => "选择填空词块",
        "hint" => "提示",
        "source" => "原文",
        "expected" => "期望译文",
        "acceptedAnswers" => "其他可接受答案",
        "hints" => "提示词",
        "scrambled" => "打乱顺序",
        "correct" => "正确顺序",
        "statement" => "陈述",
        "targetText" => "朗读目标句",
        "expectedAnswer" => "参考答案",
        "transcript" => "听力原文",
        "context" => "上下文",
        "example" => "例句",
        "front" => "正面",
        "back" => "背面",
        "frontHtml" => "正面 HTML",
        "backHtml" => "背面 HTML",
        "pos" => "词性",
        "prerequisiteLessonIds" => "先修课",
        "prerequisiteSectionIds" => "先修章节",
        "prerequisiteUnitIds" => "先修单元",
        "title" => "标题",
        "explanation" => "解释",
        "exampleExpressionIds" => "示例表达",
        "exampleSentenceIds" => "示例句子",
        "learningGoal" => "学习目标",
        "introducedInLessonId" => "引入课时",
        "sourceNoteId" => "Anki 笔记 ID",
        "sourceCardId" => "Anki 卡片 ID",
        "mediaBasePath" => "媒体基路径",
        "allowJs" => "允许脚本",
        _ => "",
    }
}

/// Zero-allocation field display label with optional override hint (e.g. `showWord` overrides),
/// falling back to the raw field key only for unknown custom keys.
pub fn field_display_label_str<'a>(runtime_type: &str, field: &'a str) -> &'a str {
    if runtime_type == "showWord" {
        match field {
            "term" => return "展示词（可留空自动回退词表）",
            "translation" => return "展示翻译（可留空自动回退词表）",
            "pronunciation" => return "展示发音（可留空自动回退词表）",
            _ => {}
        }
    }
    let zh = field_label(field);
    if zh.is_empty() {
        field
    } else {
        zh
    }
}

/// Return a formatted field label with optional override hint (e.g. `showWord` overrides)
/// falling back to the raw field key only for unknown custom keys.
pub fn field_display_label(runtime_type: &str, field: &str) -> String {
    field_display_label_str(runtime_type, field).to_string()
}

/// Map a nested content layer key to its teacher-facing Chinese display label.
pub fn layer_label(layer: &str) -> &'static str {
    match layer {
        "section" => "章节",
        "unit" => "单元",
        "lesson" => "课",
        "subLessons" | "subLesson" => "教学环节",
        "stages" | "stage" => "教学步骤",
        "items" | "item" => "题目",
        "listeningPhases" => "听力阶段",
        "readingPassage" => "阅读材料",
        "pages" => "导览页面",
        "dialogueScene" => "情景对话",
        "reviewPolicy" => "复习抽题策略",
        _ => "内容",
    }
}

/// Map a CEFR level to its Chinese teacher label.
pub fn level_label(level: &str) -> &'static str {
    let t = level.trim();
    if t.eq_ignore_ascii_case("A1") {
        "入门 (A1)"
    } else if t.eq_ignore_ascii_case("A2") {
        "初级 (A2)"
    } else if t.eq_ignore_ascii_case("B1") {
        "中级 (B1)"
    } else if t.eq_ignore_ascii_case("B2") {
        "中高级 (B2)"
    } else if t.eq_ignore_ascii_case("C1") {
        "高级 (C1)"
    } else if t.eq_ignore_ascii_case("C2") {
        "精通 (C2)"
    } else {
        "未分级"
    }
}

/// Whether a field should be hidden from simplified teacher authoring views.
pub fn is_teacher_hidden_field(field: &str) -> bool {
    matches!(
        field,
        "id" | "grammarPointId"
            | "imageAsset"
            | "minSelections"
            | "maxSelections"
            | "runtimeType"
            | "sourceNoteId"
            | "sourceCardId"
            | "mediaBasePath"
            | "allowJs"
    )
}
