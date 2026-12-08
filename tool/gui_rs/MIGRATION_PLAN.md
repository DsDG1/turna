# Turna GUI → Rust (`tool/gui_rs`) 迁移规划

> 分支：`Notwish`  
> 目标：将 `tool/gui/`（PySide6，约 336 文件 / 9.7 万行 Python）按里程碑渐进式重写为纯 Rust 桌面课程编辑器，最终脱离 Python/PyInstaller 依赖。  
> 技术选型：`egui / eframe`（纯 Rust 原生 GUI）+ 旁路 Cargo Workspace（`tool/gui_rs/`），迁移期间保留 `tool/gui/` 作为行为对照与回归基线。

---

## 1. 四项不变设计约束（与 Python 版对齐）

1. **单一校验源 (Validation Single Source)**：首期调用 `tool/course_cli.py validate --format json` 与 `lint`；后续在 M5 将校验与 lint 规则原生迁入 `turna-course-core` 并通过双跑对照验收。
2. **JSON 为唯一真相源 (JSON as Ground Truth)**：所有课程结构与资源保存为与 Flutter App / `course_cli` 完全兼容的 UTF-8 格式化 JSON（保留未知字段，避免无损回写破坏手工编辑字段）。
3. **ID 强不可变性 (Immutable IDs)**：已有 Section / Unit / Lesson / Resource ID 只读不可改；新增节点确定性/短 ID 生成，保护跨文件引用。
4. **保存失败自动回滚 (Atomic Rollback)**：写入同卷临时目录 → 触发校验 → 校验失败则恢复内存快照并清理临时目录 → 校验通过后先备份（保留最近 20 份）再原子替换目标文件。

---

## 2. Cargo Workspace 架构

```text
tool/gui_rs/
├── Cargo.toml                  # Workspace 根配置
├── MIGRATION_PLAN.md           # 本迁移规划
└── crates/
    ├── turna-course-core/      # 无 GUI 依赖的领域与 IO 核心库（对应 src/backend + src/application）
    │   └── src/
    │       ├── lib.rs
    │       ├── schema.rs       # TemplateType / InteractionType / 字段规范 / 配色常量
    │       ├── model.rs        # CourseBundle / Index / Section / Unit / Lesson / Resource（保未知字段）
    │       ├── io.rs           # 加载、project_section_shells、快照、同卷暂存、备份、原子回滚保存
    │       ├── validator.rs    # course_cli validate/lint 子进程桥接（M5 替换为原生校验）
    │       ├── stats.rs        # OverviewStats（对应 backend/overview_stats.py）
    │       ├── health.rs       # 课程体检扫描（M2，对应 backend/course_health.py）
    │       └── commands.rs     # Undo/Redo 历史栈与节点 CRUD/排序/克隆操作
    └── turna-gui/              # eframe / egui 桌面前端（对应 src/app.py + widgets + dialogs + teacher）
        └── src/
            ├── main.rs         # eframe 启动入口、中文字体加载、Turna 主题
            ├── theme.rs        # Turna 品牌色板（Dark/Light，对应 theme_tokens.py）
            ├── app.rs          # 单壳多视图（Activity Bar + 编辑/总览/资源/校验面板 + 状态栏）
            └── views/
                ├── tree.rs     # 三级课程树（搜索过滤、模板徽标、增删改排序、克隆）
                ├── editor.rs   # 节点属性编辑器 + 17 种题型表单编辑器 + JSON 视图
                ├── overview.rs # 全局总览统计、覆盖率、课型分布、空课高亮、导出 Markdown
                └── resources.rs# vocab / expressions / grammar_points 表格、跨表搜索、引用检测、CSV 交换
```

后续里程碑再按需拆分独立 crate（避免初期过度碎片化）：
- `turna-ai`（M3）：OpenAI 兼容流式客户端、双模型路由、LRU 响应缓存、精修流水线状态机、教材切章与知识点提取。
- `turna-git`（M4）：Git 资源库协作、LAN Smart HTTP 服务、团队留言板。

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

### M5 — 原生校验引擎与单文件原生发布（已完成；旧 `tool/gui/` 保留待退场确认）
- [x] 将 `tool/course_cli.py` 的 `validate` 与 `lint` 规则原生实现进 `turna-course-core::native_validator`，并通过真实课程 `nouveau-turkish` + 新建脚手架 + 5 类错误夹具的双跑差分验收。
- [x] `turna-gui` 默认切换为 `NativeCourseValidator`（零 Python 运行时依赖），保留 `--cli-validator` 调试开关。
- [x] 新增 GitHub Actions 单文件原生发布工作流 `.github/workflows/gui_rs_release.yml`。
- [ ] 待用户确认最终退场时机后，归档/移除旧 `tool/gui/` Python 实现。

### M6 — Experience OS 与右侧 Copilot Dock（已完成）
- [x] 新增 `turna-experience` crate：`ContextBus`、`DeferStore`、`CircuitBreaker`、`P0~P3` 主动建议引擎、`IntentRouter` 自然语言意图路由、`SoftAutopilot` 保存前安全规范化。
- [x] `turna-gui` 接入右侧可折叠 Copilot Dock（`Ctrl+J`、`[`/`]` 切换建议、Activity Bar 未读角标）与底部状态栏上方悬浮 PreviewHost 待应用确认条。
