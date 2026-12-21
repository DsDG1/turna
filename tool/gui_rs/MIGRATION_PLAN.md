# Turna GUI → Rust (`tool/gui_rs`) 迁移规划

> 分支：`Notwish`  
> 目标：将 `tool/gui/`（PySide6，约 336 文件 / 9.7 万行 Python）按里程碑渐进式重写为纯 Rust 桌面课程编辑器，最终脱离 Python/PyInstaller 依赖。  
> 技术选型：`egui / eframe`（纯 Rust 原生 GUI）+ 旁路 Cargo Workspace（`tool/gui_rs/`）。迁移期间曾保留 `tool/gui/` 作为行为对照与回归基线，Python 编辑器已在退场提交中移除。

---

## 1. 四项不变设计约束（与 Python 版对齐）

1. **单一校验源 (Validation Single Source)**：首期调用 `tool/course_cli.py validate --format json` 与 `lint`；后续在 M5 将校验与 lint 规则原生迁入 `turna-course-core` 并通过双跑对照验收。
2. **JSON 为唯一真相源 (JSON as Ground Truth)**：所有课程结构与资源保存为与 Flutter App / `course_cli` 完全兼容的 UTF-8 格式化 JSON（保留未知字段，避免无损回写破坏手工编辑字段）。
3. **ID 强不可变性 (Immutable IDs)**：已有 Section / Unit / Lesson / Resource ID 只读不可改；新增节点确定性/短 ID 生成，保护跨文件引用。
4. **保存失败自动回滚 (Atomic Rollback)**：写入同卷临时目录 → 触发校验 → 校验失败则恢复内存快照并清理临时目录 → 校验通过后先备份（保留最近 20 份）再原子替换目标文件。

---

## 2. Cargo Workspace 架构（最终态）

> 生产编辑器零 Python 运行时依赖；差异对照桥 `cli_validator.rs` 仅在 `#[cfg(test)]` 下编译；独立网页预览服务保留在 `tool/course_preview_service/`。

```text
tool/gui_rs/
├── Cargo.toml                  # Workspace 根配置（Cargo.lock 入库锁定）
├── MIGRATION_PLAN.md           # 本迁移规划
├── docs/adr/                   # 架构决策记录（0001-accesskit-disabled）
├── optimization/               # 体检报告、优化方案与演示
└── crates/
    ├── turna-course-core/      # 无 GUI 依赖的领域与 IO 核心库
    │   └── src/
    │       ├── lib.rs
    │       ├── schema.rs       # TemplateType / InteractionType / 字段规范 / 配色常量
    │       ├── model.rs        # CourseBundle / Index / Section / Unit / Lesson / Resource（保未知字段）
    │       ├── io.rs           # 加载、project_section_shells、快照、同卷暂存、备份、原子回滚保存
    │       ├── store.rs        # CourseStore：Undo/Redo、节点 CRUD/排序/克隆、资源 CRUD 与脏状态
    │       ├── validator.rs    # CourseValidator trait 与 ValidationResult / Problem
    │       ├── native_validator.rs # 原生 validate/lint 引擎（单一校验源）
    │       ├── cli_validator.rs# 仅 #[cfg(test)] 的 course_cli.py 差分对照桥
    │       ├── diff.rs / merge.rs / health.rs / grading.rs / pedagogy.rs
    │       └── presets.rs / scaffold.rs / stats.rs / exchange.rs / anki_import.rs / media_service.rs
    ├── turna-ai/               # 流式客户端、LRU 缓存、精修流水线、教材切章、用量计费
    ├── turna-media/            # 定稿检查、MiniMax TTS、网页预览与本地审校服务、SSH 发布
    ├── turna-git/              # Git 协作同步、LAN Smart HTTP 服务、团队留言板
    ├── turna-experience/       # ContextBus、主动建议引擎、IntentRouter、SoftAutopilot
    └── turna-gui/              # eframe / egui 桌面前端
        └── src/
            ├── main.rs         # 启动入口、--gallery / --perf-hud、panic 日志钩子
            ├── theme.rs / ui_kit.rs / icons.rs / i18n.rs / settings.rs / workspace.rs
            ├── recovery.rs / perf_hud.rs / perf_bench.rs / media_player.rs
            ├── app/            # mod（状态与生命周期）、chrome、dock、dialogs、intents/、headless_ui_tests
            ├── views/          # tree/、editor、blueprint、overview、resources、teacher、workshop、health、copilot、git_library
            └── dialogs/        # command_palette、course_plan、delivery、audio、manifest、preview、new_lesson、ai_tools、diff_view
```

---

## 3. 分阶段里程碑（Milestones）

### M1 — 核心闭环与可用编辑器（已完成）
- [x] 建立 `tool/gui_rs` Cargo workspace（`turna-course-core` + `turna-gui`）。
- [x] `turna-course-core`：
  - 完整解析与无损回写 `index.json`、`sections/*.json`、`vocab.json`、`expressions.json`、`grammar_points.json`（通过 `#[serde(flatten)] extra: BTreeMap<String, Value>` 保留所有未知/扩展字段）。
  - 17 种 `InteractionType` 与 9 种 `TemplateType` 元数据与字段 Schema 单一真源。
  - `CourseStore`：加载、脏状态检测、Undo/Redo 历史栈、新增/删除/克隆/上下移 Section/Unit/Lesson、资源 CRUD 与引用扫描。
  - 原子保存 + `course_cli validate --format json` / `lint` 桥接 + 失败自动回滚 + 自动备份（保留 20 份）。
  - `OverviewStats` 纯函数统计与 Markdown 导出。
- [x] `turna-gui` (`egui/eframe`)：
  - 自动加载系统 CJK 字体（Windows 微软雅黑/黑体，macOS PingFang，Linux Noto Sans CJK），确保中土双语（`ı/ş/ğ/ü/ç/ö` + 中文）清晰渲染。
  - Turna 品牌主题（Dark / Light 切换，色值与 `theme_tokens.py` 一致）。
  - 单壳多视图：Activity Bar（编辑 / 总览 / 资源 / 教师 / 校验角标）+ 顶部快捷栏（打开 / 新建 / 最近 / 保存 `Ctrl+S` / 撤销 `Ctrl+Z` / 重做 `Ctrl+Shift+Z` / 校验 / 命令面板 `Ctrl+K` / 设置 `Ctrl+,`）。
  - **编辑视图**：左侧搜索 + 三级课程树（模板色徽标、空课标记、增删/克隆/排序）；右侧可折叠属性栏 + 蓝图 / 高级编辑 / JSON 三段切换 + 17 种题型表单编辑 + 预设套用。
  - **总览视图**：汇总卡片、资源覆盖率进度条、课型分布、按名称/ID/课型过滤、导出 Markdown、内嵌课程体检工作单。
  - **资源视图**：词汇 / 表达 / 语法点三标签页表格、跨表搜索、新增/原地编辑/删除前引用检查、全三表 CSV 交换（UTF-8/GBK）、查重与冲突检测、统一 JSON 资源包导入导出。
  - **校验面板**：展示 `validate` & `lint` 问题，点击跳转对应节点。

### M2 — 蓝图编辑器、教师试做模式与课程体检（已完成）
- [x] `listening` / `reading` / `dialogue` / `guide` 专用可视化蓝图编辑器（重排阶段/段落/轮次/页面）。
- [x] 课程体检（`health.rs` + `views/health.rs`）：空课、词汇螺旋缺口、阅读空段、听力缺音频/文本/空阶段、语法未覆盖、前置依赖异常与环检测、资源查重/冲突与修复工作单定位。
- [x] 教师预览与交互试做模式（`grading.rs` 土耳其语 `İ/ı` 折叠 + LCS 朗读评分 + `views/teacher.rs`）。
- [x] 预设套用（`presets.rs`）、新建课程脚手架（`scaffold.rs`）、命令面板 (`Ctrl+K`)、偏好持久化与双栏设置 (`settings.rs`，API Key 仅驻内存)、未保存退出/切换保护。

### M3 — 课程工坊 (AI 创作中心) 与整门课程规划（已完成）
- [x] 新增 `turna-ai` crate：`reqwest` 异步流式 OpenAI 兼容客户端、双模型 (`model_chat`/`model_json`)、JSON Schema 严格度回退（HTTP 400 自动降级 `json_object`）、LRU(128) 缓存、Token 用量与费用统计。
- [x] 教材解析（DOCX/MD/TXT 加载、文档类型启发式识别、多级/土语单元词切章、滑窗抽取、失败级联降级 `standard→vocab_only`、规则质量打分、项目持久化）。
- [x] 四阶段画布 UI（`views/workshop.rs`：项目库 ↔ 素材 / 知识 / 草稿 / 导入）+ 幂等合并预览与撤销（`turna-course-core::merge`）。
- [x] 整门课程规划窗口（`dialogs/course_plan.rs` + `CoursePlanStore` 持久化、纲领启发式解析、确定性 ID、逐节生成与 `APPEND_AS_NEW` 导入）。

### M4 — 定稿工作流、媒体生成、Git 资源库与网页预览（已完成）
- [x] 新增 `turna-media` crate：定稿检查器（同 ID 内容 Diff、媒体清单硬门 `approved`/`existing-asset` 阻断校验、Markdown 报告导出）、原生 MiniMax TTS (`t2a_v2`) 异步 MP3 合成（Key 仅内存/环境变量）、静态 HTML 网页预览与 `scp` 发布。
- [x] 新增 `turna-git` crate：Git 协作同步/分支/拉取冲突三选一（Rebase / Stash+Pull+Pop / 放弃）/双向资源池同步、Tokio LAN Smart HTTP 服务（`git http-backend` 桥接、端口重试、Token 鉴权、只读保护、在线 IP）、线程化团队留言板（按用户权限删改与自动 `pull --rebase` 同步）。
- [x] `turna-gui` 接入「🚀 发布」菜单（定稿检查 / 生成听力音频 / 网页预览）与资源视图第 4 标签页「🔗 Git 资源库」。

### M5 — 原生校验引擎与单文件原生发布（已完成）
- [x] 将 `tool/course_cli.py` 的 `validate` 与 `lint` 规则原生实现进 `turna-course-core::native_validator`，并通过真实课程 `nouveau-turkish` + 新建脚手架 + 5 类错误夹具的双跑差分验收。
- [x] `turna-gui` 默认切换为 `NativeCourseValidator`（零 Python 运行时依赖；退场时已移除 `--cli-validator` 调试开关）。
- [x] 新增 GitHub Actions 单文件原生发布工作流 `.github/workflows/gui_rs_release.yml`。
- [x] 退场完成：移除旧 `tool/gui/` Python 实现；独立网页预览服务与部署脚本迁至 `tool/course_preview_service/`。

### M6 — Experience OS 与右侧 Copilot Dock（已完成）
- [x] 新增 `turna-experience` crate：`ContextBus`、`DeferStore`、`CircuitBreaker`、`P0~P3` 主动建议引擎、`IntentRouter` 自然语言意图路由、`SoftAutopilot` 保存前安全规范化。
- [x] `turna-gui` 接入右侧可折叠 Copilot Dock（`Ctrl+J`、`[`/`]` 切换建议、Activity Bar 未读角标）与底部状态栏上方悬浮 PreviewHost 待应用确认条。

### M7 — 全量功能补齐与生产级闭环（已完成）
- [x] **核心编辑与工作流**：全编辑器/属性/表单/蓝图自动接入 Undo 栈；补齐 Section/Unit/Lesson 先修依赖与 `linkedGrammarPointIds`；新增 `media_service` 媒体选择器安全拷入；导览 5 种 `GuideBlock` 可视化编辑、阅读篇章全字段与蓝图内联题项编辑；课程树多选批量操作、跨级 Reparent、`F2`/`Del`/`Ctrl+↑↓` 快捷键与展开折叠；新增通用三色结构 Diff 弹窗、新建课时/功能课三步向导；课程总览展开 Unit 与可点击 Lesson 芯片。
- [x] **教师模式与本地媒体**：启用 `egui_extras` 光栅图 + SVG 渲染及跨平台本地音频播放器；补齐全部 17 种互动题型试做、5 种导览块交互试做、土语特殊字符栏、答错 AI 优化入口、教师内联卡片出题（含题级 AI 改写芯片与选词一键生成练习）及简化教师词库表。
- [x] **资源、定稿交付、TTS 与网页预览**：资源库补齐 `pos`/标签/音频选配与试听/引入课/语法配套练习弹窗/多选批量删/完整查重冲突弹窗；新增 `ManifestDialog` 清单审校写盘；定稿窗口补齐 6 域 Diff、确认定稿版本号联动 Bump、内置课登记（`assets/courses/manifest.json`）与 `.turnapack` 打包；MiniMax TTS 补齐官方下拉预设、base64 解码、取消按钮与保存联动；网页预览补齐 17 题型渲染、内置 Tokio 本地审校 HTTP 服务与评论反馈收集 + AI 自动修订闭环。
- [x] **Git 协作修复**：三表（vocab/expressions/grammar）双向同步；后台异步线程执行消除 UI 冻结；LAN Smart HTTP 彻底修复 64KB 截断（支持完整 `Content-Length`、`Transfer-Encoding: chunked` 与 CGI `Status:` 头）；留言板兼容原版 `.collaboration_memo.json` 并补齐编辑/分页/删除自动同步；补齐已保存远程目录、分支切换/删除、提交 Reset/Revert 与仓库文件浏览器。
- [x] **AI 引擎、单节点编辑、工坊与整门规划**：`turna-ai` 补齐多模态图片调用、流式 `include_usage`、6 维教学质量评分、真实 `section_json_schema` 约束、真正两阶段 Refine 流水线 + `NativeCourseValidator` 校验回灌重修循环；新增单节点 AI 编辑、校验错误 AI 自动修正、质量专项战役与脱敏 AI 错误诊断弹窗（全经三色 Diff + Undo）；工坊补齐项目删除、抽取取消中断、课型选择与聊天历史注入；整门课程规划补齐 LLM 大纲与全局词表生成、已保存规划切换/删除、全局词表/JSON Tab 及顺序批量生成。
- [x] **Experience OS & 8-Tab 设置**：补齐 `SoftAutopilot` 全部清洗规则（零宽/重复空格/包裹引号/空标签）、`/` 斜杠命令体系、`/why` 本地诊断、`/compare` 章节对比、Goal 目标沙箱预演与合并弹窗、Ambient 伴随建议条、PreviewHost `Enter`/`Esc` 确认闸；完整迁齐 8 个设置标签页、4 套主题（含高对比度深/浅）、AI 连接测试、AI 用量面板与持久化操作日志。

### M8 — 全功能收尾核验与 100% 行为对齐（已完成）
- [x] **核心领域与无损数据保障**：补齐 `parse_course_bundle` 对旧字段的无损兼容、合并幂等去重、17 题型 Schema 完备性、`audit_course` 健康体检规则、CSV/Anki/Preset 全量对齐与单步原子撤销保护。
- [x] **媒体、交付、预览与 Git**：对齐 `nouveau-turkish` 清单无损往返、MiniMax TTS URL 验证与超时进程终止、内置本地审校 HTTP 服务（含 XSS 转义与反馈 AI 修订闭环）、跨平台音频播放及 Git 协作双向资源同步与 LAN Smart HTTP 服务。
- [x] **AI Schema、体裁路由与批处理 UI**：开启 `strict: true` 与 `additionalProperties: false` 结构化输出、`reasoning_effort: "high"` 与深蓝/小米精准计费模型、体裁/范围自动规划绑定、流式章节抽取、`delete_plan` 路径遍历加固，以及工坊逐单元/课时冲突预览合并 UI。
- [x] **Experience OS 闭环与教师/GUI 细节**：全量打通 LLM 意图回退队列、`ConflictGuard` 并发指纹护栏、Goal 步骤 `depends_on` 依赖校核与 `goal.merge` 策略门禁、批量任务 `AtomicBool` 实时取消、真实消费日预算熔断、`PrecogCache`/`FocusRing`/`AuthorMemory` 风格注入与 Telemetry 落盘；补齐 `--gallery` UI Kit 画廊、OS 动态窗口标题与保存时间、近期目录相对时间、教师模式隐藏技术字段过滤/自由指令 AI 改写/防抖 Undo 落盘、树右键克隆单元与章节、词汇 `learningGoal` 下拉选择，并清零全部 Workspace 编译与 Clippy 警告。
- [x] **收尾工程化门禁与无头 UI 测试**：纳入 `tool/gui_rs/Cargo.lock` 版本锁定；补充 `Makefile`（`lint-gui-rs` / `test-gui-rs` / `build-gui-rs` 并接入 `ci`）；新增 `.github/workflows/gui_rs_ci.yml` PR/分支门禁并修复 `gui_rs_release.yml` 标签触发；新增测试隔离持久化路径与 `turna-gui` 多帧无头 `egui` 集成测试（覆盖空壳/UI Kit 全主题画廊、4 套布局预设与 8 个 Pane、全部主要弹窗、编辑/保存/撤销/重做/校验/斜杠意图及 `nouveau-turkish` 真实课程冒烟），并修复了无头测试暴露的 `handle_shortcuts` 首帧 `egui::Context` `RwLock` 自死锁问题。
