//! Experience OS Policy Engine & Trust Boundary.
//!
//! Mirrors `retired-python-gui/src/backend/experience/policy.py`, `presence_mode.py`, and `presence_drive.py`:
//! - 4-tier autonomy ladder (`Observer` / `Copilot` / `Active` / `Immersive`, presence_level 0..3)
//! - Active-mode bundle semantics (`effective_flags`) without mutating saved checkboxes
//! - Daily AI USD budget circuit breaker
//! - Set B (hard deny — never auto-executed) & Set C (dangerous — always confirm)
//! - Immersive silent-drive allowlist (`SILENT_DRIVE_ALLOWLIST` + `can_silent_drive`)
//! - Single-use `AutoApplyToken` for Immersive non-dangerous skills
//! - 50-entry audit ring buffer & `Ctrl+Shift+D` emergency demote to `Copilot`

use std::collections::{HashSet, VecDeque};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 4-tier autonomy ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExperienceMode {
    /// Presence 0: strictly passive, no proactive interruptions or auto-apply.
    Observer,
    /// Presence 1 (default): proactive suggestions with explicit PreviewHost confirmation.
    #[default]
    Copilot,
    /// Presence 2: proactive + auto-runs safe read-only analysis and save hygiene.
    Active,
    /// Presence 3: may auto-apply non-dangerous reversible patches via `AutoApplyToken`.
    Immersive,
}

impl ExperienceMode {
    pub const ALL: [ExperienceMode; 4] = [
        ExperienceMode::Observer,
        ExperienceMode::Copilot,
        ExperienceMode::Active,
        ExperienceMode::Immersive,
    ];

    pub fn presence_level(self) -> u8 {
        match self {
            Self::Observer => 0,
            Self::Copilot => 1,
            Self::Active => 2,
            Self::Immersive => 3,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Observer => "observer",
            Self::Copilot => "copilot",
            Self::Active => "active",
            Self::Immersive => "immersive",
        }
    }

    pub fn from_str_id(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "observer" | "0" | "静默" | "观察" => Self::Observer,
            "active" | "2" | "积极" | "主动" => Self::Active,
            "immersive" | "3" | "沉浸" | "托管" => Self::Immersive,
            _ => Self::Copilot,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Observer => "0 · Observer（观察者 / 零打扰）",
            Self::Copilot => "1 · Copilot（副驾 / 预览确认）",
            Self::Active => "2 · Active（积极 / 自动分析与保存卫生）",
            Self::Immersive => "3 · Immersive（沉浸 / 非危险补丁自动生效）",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Observer => "Observer",
            Self::Copilot => "Copilot",
            Self::Active => "Active",
            Self::Immersive => "Immersive",
        }
    }
}

/// Granular feature toggles for Experience OS (wired to Settings → Experience OS tab).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExperienceFeatureFlags {
    pub ambient_banner: bool,
    pub soft_autopilot_on_save: bool,
    pub proactive_suggestions: bool,
    pub auto_save_brief: bool,
    pub auto_publish_brief: bool,
    pub allow_llm_intent: bool,
    pub allow_goal_ai: bool,
    pub allow_ocr_skill: bool,
    pub allow_screenshot_skill: bool,
    pub allow_voice_skill: bool,
    pub allow_git_ai_skill: bool,
    pub persist_author_memory: bool,
    pub persist_project_memory: bool,
    pub dangerous_skill_lock: bool,
    /// Immersive P3: allow full-auto apply of reversible non-dangerous actions (default `true`).
    pub immersive_full_auto: bool,
    /// Immersive P3: concise/opaque status notifications during silent drive (default `true`).
    pub immersive_opaque: bool,
    /// Surface inline fix suggestions inside PreviewHost / validation preview (default `true`).
    pub preview_fix_suggest: bool,
}

impl Default for ExperienceFeatureFlags {
    fn default() -> Self {
        Self {
            ambient_banner: true,
            soft_autopilot_on_save: true,
            proactive_suggestions: true,
            auto_save_brief: true,
            auto_publish_brief: true,
            allow_llm_intent: false,
            allow_goal_ai: true,
            allow_ocr_skill: true,
            allow_screenshot_skill: true,
            allow_voice_skill: false,
            allow_git_ai_skill: true,
            persist_author_memory: true,
            persist_project_memory: true,
            dangerous_skill_lock: true,
            immersive_full_auto: true,
            immersive_opaque: true,
            preview_fix_suggest: true,
        }
    }
}

/// Resolved runtime feature flags after applying presence-level bundle semantics
/// (without mutating the user's saved `ExperienceFeatureFlags` checkboxes).
///
/// Mirrors `retired-python-gui/src/backend/experience/policy.py:235-246`:
/// - `Observer` (`presence_level == 0`): zeros proactive/autonomous capabilities.
/// - `Active` / `Immersive` (`presence_level >= 2`): implicitly ORs on
///   `soft_autopilot_on_save`, `ambient_live`, `defer_resurface`, and `campaign_auto`.
/// - `Immersive` (`presence_level >= 3`): enables `immersive_full_auto` / `immersive_opaque`
///   when their respective checkboxes are enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveExperienceFlags {
    pub presence_level: u8,
    pub is_observer: bool,
    pub is_active_bundle: bool,
    pub soft_autopilot_on_save: bool,
    pub ambient_live: bool,
    pub defer_resurface: bool,
    pub campaign_auto: bool,
    pub proactive_suggestions: bool,
    pub allow_llm_intent: bool,
    pub allow_goal_ai: bool,
    pub allow_ocr_skill: bool,
    pub allow_screenshot_skill: bool,
    pub allow_voice_skill: bool,
    pub allow_git_ai_skill: bool,
    pub immersive_full_auto: bool,
    pub immersive_opaque: bool,
    pub preview_fix_suggest: bool,
    pub dangerous_skill_lock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub mode: ExperienceMode,
    /// Daily AI USD spending limit; `<= 0.0` disables budget gating.
    pub daily_ai_budget_usd: f64,
    pub flags: ExperienceFeatureFlags,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            mode: ExperienceMode::Copilot,
            daily_ai_budget_usd: 2.0,
            flags: ExperienceFeatureFlags::default(),
        }
    }
}

impl PolicyConfig {
    /// Compute runtime effective flags incorporating the Active-mode bundle (`presence_level >= 2`)
    /// and Observer zeroing (`presence_level == 0`), without mutating `self.flags`.
    pub fn effective_flags(&self) -> EffectiveExperienceFlags {
        let level = self.mode.presence_level();
        let is_observer = level == 0;
        let active_bundle = level >= 2 && !is_observer;
        let immersive = level >= 3 && !is_observer;
        let f = &self.flags;

        EffectiveExperienceFlags {
            presence_level: level,
            is_observer,
            is_active_bundle: active_bundle,
            soft_autopilot_on_save: (f.soft_autopilot_on_save || active_bundle) && !is_observer,
            ambient_live: (f.ambient_banner || active_bundle) && !is_observer,
            defer_resurface: active_bundle && !is_observer,
            campaign_auto: active_bundle,
            proactive_suggestions: (f.proactive_suggestions || active_bundle) && !is_observer,
            allow_llm_intent: f.allow_llm_intent && !is_observer,
            allow_goal_ai: f.allow_goal_ai && !is_observer,
            allow_ocr_skill: f.allow_ocr_skill,
            allow_screenshot_skill: f.allow_screenshot_skill,
            allow_voice_skill: f.allow_voice_skill,
            allow_git_ai_skill: f.allow_git_ai_skill,
            immersive_full_auto: immersive && f.immersive_full_auto,
            immersive_opaque: immersive && f.immersive_opaque,
            preview_fix_suggest: f.preview_fix_suggest && !is_observer,
            dangerous_skill_lock: f.dangerous_skill_lock,
        }
    }
}

/// Set B: Hard-denied actions that Experience OS must never execute automatically.
pub const SET_B_HARD_DENY: &[&str] = &[
    "git.force_push",
    "git.reset_hard",
    "course.delete_disk",
    "delivery.publish_prod",
    "secrets.export",
];

/// Set C: Dangerous actions that always require explicit human confirmation even in Immersive mode.
pub const SET_C_DANGEROUS_CONFIRM: &[&str] = &[
    "section.delete",
    "unit.delete",
    "lesson.delete",
    "goal.merge",
    "ai.batch_rewrite",
    "ai.fix_section",
    "delivery.export",
    "git.push",
    "profile.clear",
];

/// Closed allowlist of low-risk, Undo-backed skills permitted for Immersive silent drive
/// (mirrors `retired-python-gui/src/application/presence_drive.py:SILENT_DRIVE_ALLOWLIST`).
pub const SILENT_DRIVE_ALLOWLIST: &[&str] = &[
    "soft.preview_hygiene",
    "autopilot.soft",
    "lesson.fill_empty",
    "resource.fill_stubs",
    "resource.fill_stubs_batch",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoApplyToken {
    pub token_id: String,
    pub action_id: String,
    pub issued_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    AutoApply(AutoApplyToken),
    ConfirmRequired(String),
    Deny(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp: String,
    pub mode: String,
    pub action_id: String,
    pub decision: String,
    pub reason: String,
}

pub struct PolicyEngine {
    pub config: PolicyConfig,
    audit_ring: VecDeque<AuditEntry>,
    active_tokens: HashSet<String>,
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new(PolicyConfig::default())
    }
}

impl PolicyEngine {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            config,
            audit_ring: VecDeque::with_capacity(50),
            active_tokens: HashSet::new(),
        }
    }

    /// Resolve effective feature flags with Active-mode bundle semantics without mutating
    /// `self.config.flags`.
    pub fn effective_flags(&self) -> EffectiveExperienceFlags {
        self.config.effective_flags()
    }

    /// Whether `skill_id` may execute via Immersive silent drive (presence_level >= 3,
    /// `immersive_full_auto` enabled, in `SILENT_DRIVE_ALLOWLIST`, and never in Set B/C).
    pub fn can_silent_drive(&self, skill_id: &str) -> bool {
        let sid = skill_id.trim();
        if sid.is_empty() {
            return false;
        }
        if SET_B_HARD_DENY.contains(&sid) || SET_C_DANGEROUS_CONFIRM.contains(&sid) {
            return false;
        }
        if !SILENT_DRIVE_ALLOWLIST.contains(&sid) {
            return false;
        }
        let eff = self.effective_flags();
        eff.presence_level >= 3 && !eff.is_observer && eff.immersive_full_auto
    }

    pub fn evaluate(
        &mut self,
        action_id: &str,
        is_ai: bool,
        is_mutating: bool,
        today_spend_usd: f64,
    ) -> PolicyDecision {
        let eff = self.effective_flags();

        // 1. Set B hard deny
        if SET_B_HARD_DENY.contains(&action_id) {
            let msg = format!("策略拒绝（Set B 硬禁止操作）：{action_id}");
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }

        // 2. Skill-specific feature flag gates
        if action_id.starts_with("ocr.") && !eff.allow_ocr_skill {
            let msg = "OCR 技能已在设置中关闭".to_string();
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }
        if action_id.starts_with("screenshot.") && !eff.allow_screenshot_skill {
            let msg = "截图审阅技能已在设置中关闭".to_string();
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }
        if action_id.starts_with("voice.") && !eff.allow_voice_skill {
            let msg = "语音输入技能默认关闭，请在「设置 → 体验 OS」中开启".to_string();
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }
        if action_id == "intent.llm" && !eff.allow_llm_intent {
            let msg = "LLM 意图路由已在设置中关闭或在 Observer 模式下禁用".to_string();
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }

        // 3. Daily AI budget circuit breaker
        if is_ai
            && self.config.daily_ai_budget_usd > 0.0
            && today_spend_usd >= self.config.daily_ai_budget_usd
        {
            let msg = format!(
                "今日 AI 预算已达上限（${:.2} / ${:.2}），已暂停自动 AI 调用",
                today_spend_usd, self.config.daily_ai_budget_usd
            );
            self.record_audit(action_id, "deny", &msg);
            return PolicyDecision::Deny(msg);
        }

        // 4. Read-only actions are allowed across all modes
        if !is_mutating {
            self.record_audit(action_id, "allow", "只读操作放行");
            return PolicyDecision::Allow;
        }

        // 5. Set C dangerous actions
        let is_dangerous = SET_C_DANGEROUS_CONFIRM.contains(&action_id);
        if is_dangerous {
            if self.config.flags.dangerous_skill_lock && self.config.mode == ExperienceMode::Observer
            {
                let msg = format!("观察者模式 + 危险锁启用，禁止自动触发 {action_id}");
                self.record_audit(action_id, "deny", &msg);
                return PolicyDecision::Deny(msg);
            }
            let msg = format!("危险写操作 {action_id} 需要人工显式确认（Set C）");
            self.record_audit(action_id, "confirm", &msg);
            return PolicyDecision::ConfirmRequired(msg);
        }

        // 6. Mode ladder for reversible mutating actions
        match self.config.mode {
            ExperienceMode::Observer => {
                let msg = "当前为 Observer 模式，写操作需先手动切换或经确认执行".to_string();
                self.record_audit(action_id, "confirm", &msg);
                PolicyDecision::ConfirmRequired(msg)
            }
            ExperienceMode::Copilot => {
                let msg = format!("Copilot 模式：请经 PreviewHost 预览确认后应用 {action_id}");
                self.record_audit(action_id, "confirm", &msg);
                PolicyDecision::ConfirmRequired(msg)
            }
            ExperienceMode::Active => {
                if matches!(action_id, "autopilot.soft" | "soft.preview_hygiene")
                    && eff.soft_autopilot_on_save
                {
                    let tok = self.issue_token(action_id);
                    self.record_audit(
                        action_id,
                        "auto_apply",
                        "Active 模式允许安全保存卫生自动生效",
                    );
                    PolicyDecision::AutoApply(tok)
                } else {
                    let msg = format!("Active 模式：变更 {action_id} 需要 PreviewHost 确认");
                    self.record_audit(action_id, "confirm", &msg);
                    PolicyDecision::ConfirmRequired(msg)
                }
            }
            ExperienceMode::Immersive => {
                if eff.immersive_full_auto {
                    let tok = self.issue_token(action_id);
                    self.record_audit(
                        action_id,
                        "auto_apply",
                        "Immersive 模式签发可撤回 AutoApplyToken",
                    );
                    PolicyDecision::AutoApply(tok)
                } else {
                    let msg = format!(
                        "Immersive 模式但 full_auto 已关闭：变更 {action_id} 需要 PreviewHost 确认"
                    );
                    self.record_audit(action_id, "confirm", &msg);
                    PolicyDecision::ConfirmRequired(msg)
                }
            }
        }
    }

    fn issue_token(&mut self, action_id: &str) -> AutoApplyToken {
        let token_id = format!("aat-{}", &Uuid::new_v4().simple().to_string()[..10]);
        self.active_tokens.insert(token_id.clone());
        AutoApplyToken {
            token_id,
            action_id: action_id.to_string(),
            issued_at: Utc::now().to_rfc3339(),
        }
    }

    pub fn consume_token(&mut self, token: &AutoApplyToken) -> bool {
        self.active_tokens.remove(&token.token_id)
    }

    /// Emergency demote (`Ctrl+Shift+D`): immediately drops to `Copilot` (matching
    /// `retired-python-gui/src/application/presence_mode.py:39-79`), locks dangerous skills,
    /// revokes all auto-apply tokens, and writes an audit record.
    pub fn emergency_demote(&mut self) -> String {
        let prev = self.config.mode;
        self.config.mode = ExperienceMode::Copilot;
        self.config.flags.dangerous_skill_lock = true;
        self.active_tokens.clear();
        let msg = format!(
            "🚨 已触发紧急降级 (Ctrl+Shift+D)：{} → Copilot，危险锁已开启并吊销全部自动令牌",
            prev.short_label()
        );
        self.record_audit("policy.emergency_demote", "demote", &msg);
        msg
    }

    pub fn recent_audit(&self, limit: usize) -> Vec<&AuditEntry> {
        self.audit_ring.iter().take(limit).collect()
    }

    fn record_audit(&mut self, action_id: &str, decision: &str, reason: &str) {
        self.audit_ring.push_front(AuditEntry {
            timestamp: Utc::now().to_rfc3339(),
            mode: self.config.mode.as_str().to_string(),
            action_id: action_id.to_string(),
            decision: decision.to_string(),
            reason: reason.to_string(),
        });
        while self.audit_ring.len() > 50 {
            self.audit_ring.pop_back();
        }
    }
}
