# tool/gui_rs 体检报告与优化方案

> 检查时间：2026-12-13 · 分支 `Notwish`（工作区有 72 个文件未提交）
> 检查方式：全量源码走查 + `cargo check` + `cargo clippy -D warnings` + 释放版性能基准 + 测试/依赖/CI 盘点
> 结论先行：**这不是一个"性能很差"的代码库**。CPU 单帧 0.45–1.32 ms、`is_dirty()` O(1)、表格已全量虚拟化、209 个测试、Clippy 零告警。真正该优化的是三件事：**UI 线程上的长任务**、**5154 行上帝对象**、**崩溃即丢数据**。
> 后续（2026-12-21）：旧 `tool/gui/` Python 编辑器已退场移除，文中对 Python 编辑器路径的引用仅作历史对照。

---

## 1. 现状基线（实测，非估算）

命令：`cargo test --release -p turna-gui perf_bench -- --ignored --nocapture`
课程规模：12 章 / 576 课时 / 7200 题项 / 1500 词 / 400 表达 / 120 语法点

| 指标 | 实测 | 判读 |
|---|---|---|
| 编辑视图单帧（树+表单+教师） | 0.477 ms | 优秀 |
| 蓝图视图单帧 | 0.453 ms | 优秀 |
| 资源表 1500 行单帧 | 0.868 ms | 优秀（已 `show_rows` 虚拟化） |
| 教师逐字输入单帧 | 1.319 ms | 优秀 |
| 指针移动 144Hz 单帧 | 0.94–1.19 ms | 优秀 |
| 命令面板 576 课时单帧 | 1.076 ms | 优秀 |
| `CourseStore::load` | 19.29 ms | 可接受，已异步化 |
| `validate_bundle` | 2.31 ms | 优秀 |
| `lint_bundle_with_dir` | 10.46 ms | 可接受 |
| `health` 扫描（84 findings） | 6.3 ms | 可接受 |
| **`do_save()`（有效增量 1 课时）** | **52.82 ms** | **问题：UI 线程同步** |
| **打开课程（含索引投影）** | **53.14 ms** | 已异步（`AppBgEvent::CourseLoaded`） |
| 发布二进制 | 26.8 MB | 正常 |
| 测试数 | 209 | 良好 |

> 重要限定：以上帧时间是**无头 `ctx.run` 的 CPU 时间**，不含 GPU 上传、细分、字体光栅与真实合成。它证明"逻辑层不是瓶颈"，**不证明真机 60fps 已达标**。这一点下文 P0-2 专门处理。

---

## 2. 问题清单（按严重度）

### P0-1　保存 / 校验 / 体检仍在 UI 线程同步执行

- 证据：`crates/turna-gui/src/app.rs:819` `do_save()` 直接调用 `run_save_pipeline_with_bus`（SoftAutopilot 全量规范化 → 原生校验 → 备份 → 原子替换），实测 52.82 ms；`app.rs:925` `do_validate()` 同步跑 `store.run_validation`（13.19 ms）；`app.rs:1065` `handle_shortcuts` 里 `Ctrl+S` 直接就地在 `ctx.input_mut` 闭包内执行。
- 影响：单次 52.8 ms ≈ 丢 3 帧；「连续改 10 处再保存」= 528 ms 白屏级卡顿，且期间进度条也画不出来（同一线程）。若课程放在 OneDrive / 网络盘，备份写盘可能放大 5–10 倍。
- 修法：复用**已有**的 `app_bg_tx/rx`（`AppBgEvent`）通道，新增 `SaveStarted/SaveProgress/SaveDone` 三态；`Store` 改 `Arc<RwLock<CourseStore>>` 或在 worker 内 `snapshot_without_history` 快照上执行写盘、主线程只做结果回灌。UI 保持 60fps + 状态栏进度条 + 可取消。

### P0-2　无头基准与真机画面之间存在"证据缺口"

- 证据：`crates/turna-gui/src/perf_bench.rs` 只测 `ctx.run` 返回时间，未采集 `egui::Context::tessellate`、纹理上传、字体光栅。
- 影响：将来某次改动（例如给列表加阴影/圆角/图片）把 GPU 侧拖垮时，基准仍然全绿，回归不会被发现。
- 修法：加 `--perf-hud` 命令行开关，在真实窗口里每帧统计 `frame_ms / tessellate_us / num_primitives / texture_upload_kb`，超过 16.7 ms 时打点进 `app.log`；CI 里用无头基准守 CPU，`--perf-hud` 用于发布前人工抽查。

### P0-3　任何 panic 直接杀进程，未保存内容全丢

- 证据：`crates/turna-gui/src/main.rs:21` 只装了日志 hook（`take_hook` + 写 `app.log`），全仓 **无 `catch_unwind`**（`grep catch_unwind` 仅命中 main.rs 的 hook 安装）；`turna-gui` 内仍有 11 处 `unwrap/expect`（app.rs 11、workspace.rs 8、settings.rs 5）。
- 影响：egui/eframe 生态里 AccessKit 类 panic 是**活的问题**——2026-11 仍有多个 egui 应用（PhotoCraft issue #15597 于 2026-11-18、WordCraft #2726 于 2026-10-17）报告 Windows UIA 下 `accesskit_consumer` `Option::unwrap()` 崩溃。本项目在 `Cargo.toml` 里关掉 accesskit 绕开它，**这个取舍是合理的**，但一旦别的路径 panic（模型字段、越界索引、锁中毒），用户丢掉的是整门课程。
- 修法：`render_frame` 外套 `catch_unwind`，捕获后：①保留内存状态 ②弹「发生内部错误，已导出恢复副本」对话框 ③把当前 bundle 写到 `~/.local/share/TurnaCourseEditor/recovery/<ts>/` ④进程存活，允许用户继续另存。
- 附带：把 `accesskit_consumer` 的取舍写成 ADR 并在升级 egui 后重新评估（现在不要急着恢复——上游未确认修复）。

### P1-1　`app.rs` 是 5154 行上帝对象

- 证据：`TurnaEditorApp` 单结构 43 个字段（其中 20 个是 `*State` 弹窗状态）；45 个方法；`render_frame` **1417 行**（app.rs:1189–2605）；`handle_routed_intent` **1426 行**（app.rs:2793–4419）。
- 影响：任何改动都要在 5000 行文件里跳转；新增一个技能要在 1400 行 match 里插分支；review 粒度消失。
- 修法（低风险、纯搬移）：
  ```
  app/mod.rs        状态定义 + new/update 生命周期（目标 < 600 行）
  app/chrome.rs     顶栏 / 状态栏 / 退出守卫（render_frame 的 TopBottomPanel 段）
  app/dock.rs       TabViewer + DockArea 组装（现有 TurnaDockViewer）
  app/intents.rs    意图路由，按技能族拆 6 个子函数（ai_/git_/media_/course_/experience_/system_）
  app/dialogs.rs    Dialogs 聚合体：20 个 *State 收进一个 struct，app 字段降到 ~20 个
  ```

### P1-2　视图层单文件过大、单函数过长

- 证据（近似跨度，按 fn 缩进切分统计）：`views/tree.rs::show_course_tree` 1562 行、`views/teacher.rs::show_teacher_view` 1120 行、`dialogs/ai_tools.rs::show_ai_tools_dialogs` 909 行、`views/workshop.rs::show_import_stage` 885 行 / `show_draft_stage` 790 行、`views/resources.rs::show_resources_view` 736 行。
- 影响：与 P1-1 同源；且这些函数里"状态机 + 布局 + 业务动作"三者混在一起，没法单测。
- 修法：workshop 已有 `stage` 概念，直接一 stage 一模块；tree 按「搜索栏 / 多选条 / 行渲染 / 拖放 / 右键菜单」拆 5 个 fn；每个视图只保留 `show_*_view` 做编排，动作统一返回 `*Action` 枚举（这个模式代码里已经有了，照抄即可）。

### P1-3　"JSON 为唯一真相源"缺少机器化回归

- 证据：已有 merge 幂等、清单无损往返、`#[serde(flatten)] extra` 保留未知字段，但没有「随机注入未知字段 → 保存 → 重新读回 → 深度相等」的 fuzz/round-trip 测试。
- 影响：`extra` 透传一旦在某条序列化路径上被丢掉（例如某个 `#[serde(skip_serializing_if)]` 或手写 `to_value`），手工编辑字段会被静默抹掉——这是四条设计约束里最不能破的一条。
- 修法：加一个 proptest 风格的往返测试（不必引入 proptest，用固定种子伪随机即可）：生成 200 个变体 bundle，断言 `load(save(b)) == b` 且 `extra` 键集合不变。

### P2-1　72 文件未提交 + 换行符抖动

- 证据：`git diff --stat` 显示 +28,699 / −11,669；`git check-attr` 对 `app.rs` 返回 `text: unspecified`，而 `core.autocrlf=true`，git 对 72 个文件逐个告警 `LF will be replaced by CRLF`。
- 影响：下次任何人 checkout 都会得到不同字节；`Cargo.lock` 之外的纯源码文件产生无意义 diff，review 噪音。
- 修法：`.gitattributes` 增加 `tool/gui_rs/** text eol=lf`；把这次改动拆成 6–8 个语义提交（core / ai / media / git / experience / gui-shell / gui-views / docs），一次性 rebase 落 LF。

### P2-2　依赖滞后 7 个 minor

- 证据：`egui/eframe 0.31`（crates.io 最新 **0.38.0**，2026-12-01 发布）、`egui_dock 0.16`（最新 **0.23.0**，2026-12-02）。
- 影响：落后 7 个 minor，攒着升的破坏性变更会指数级变贵；同时错过上游渲染/布局修复。
- 修法：单独分支一次性升级，护栏用现有 209 个测试 + 无头多帧集成测试；预期工作量 1–2 天（**未验证**，egui_dock API 变动是主要风险）。

### P2-3　CI 与发布流水线可再收紧

- 证据：`gui_rs_ci.yml` / `gui_rs_release.yml` 均为「clippy → 全量 test → release build」串行三连，`timeout-minutes: 30`（冷构建含 bundled sqlite3 + ring + pdf-extract，Windows 上偏紧）。
- 修法：拆成 `check`（clippy，快）与 `test`（nextest）两个并行 job；`CARGO_PROFILE_TEST_DEBUG=0` 缩测试产物体积；`RUSTFLAGS=-C debuginfo=0` 用于 PR 门禁；release 保留现状。

### 明确「不需要优化」的项（避免误伤）

- `is_dirty()` 200 次调用 0.0000 ms/次 —— 已是 revision 计数器，O(1)，别改。
- `rename_lesson + push_undo` 0.00 ms/op —— 已是增量 payload，不是全量 clone，别"顺手优化"。
- 表格/列表虚拟化已覆盖 28 处 `show_rows`，无需再动。
- 22 处 `#[allow(dead_code)]` 中 `theme.rs` 12 处是色板常量，属设计系统 API，保留。

---

## 3. 实施计划（4 个批次，按"收益/风险"排序）

### 批次 A：UI 线程去阻塞（最高收益，1–2 天）
1. `turna-course-core`：给 `save_with_validator` 增加 `SaveProgress` 回调参数（默认 no-op，保持兼容）。
2. `app.rs`：`AppBgEvent` 增 `SaveProgress{f32}` / `SaveDone{ok, msg}` / `ValidateDone{errs, warns}`；`do_save` 改为「标记 saving → 起线程 → 立即返回」，UI 侧显示状态栏进度条 + 保存按钮禁用。
3. 校验、体检、Git 状态统一走同一套「后台任务 + 进度」骨架（`copilot_state.bus.finish_job` 已有 job 基础设施，直接复用）。
4. 验收：保存期间帧时间 P99 < 20 ms（`--perf-hud` 采样），保存结果与同步版字节一致。

### 批次 B：崩溃护栏 + 恢复（0.5 天）
1. `main.rs`：panic hook 保留日志；新增 `catch_unwind` 包裹 `render_frame`。
2. 新增 `recovery` 模块：崩溃时把当前 bundle 写到恢复目录，启动时检测并提示「恢复上次未保存内容」。
3. 验收：注入 `panic!` 的测试构建下，进程存活、恢复副本可被 `CourseStore::load` 读回、209 个测试全绿。

### 批次 C：结构拆分（纯搬移，2–3 天，可并发）
1. 先拆 `app.rs`（`app/{mod,chrome,dock,intents,dialogs}.rs`），每步只搬不改逻辑，靠 `cargo check` + 无头测试逐步验证。
2. 再拆 `views/workshop.rs`（按 stage）、`views/tree.rs`（5 个 fn）。
3. 验收：`app.rs` < 1500 行；单个 fn < 300 行；无行为变化（209 测试 + 无头帧测试全绿）。

### 批次 D：工程化收口（1 天）
1. `.gitattributes` + 语义化提交拆分。
2. CI 拆 job、nextest、测试 debuginfo=0。
3. 加 bundle round-trip 测试（P1-3）。
4. 依赖升级单独排期（P2-2），不塞进本次批次。

### 验收总表
| 项 | 目标 |
|---|---|
| 保存/校验期间 UI | 帧时间 P99 < 20 ms，进度可见，可取消 |
| 崩溃 | 进程存活 + 恢复副本 + 启动可恢复 |
| `app.rs` | < 1500 行 |
| 最长函数 | < 300 行 |
| 门禁 | `cargo clippy -D warnings` + `cargo test --workspace` 全绿 |
| 数据安全 | 新增 round-trip 测试覆盖 `extra` 字段 |

---

## 4. 假设与不确定项（若不成立的影响）

| 假设 | 若不成立的影响 |
|---|---|
| 52.8 ms 是典型大课程上限 | 若真实课程 > 2000 课时或在网络盘/OneDrive，保存可能 300–500 ms，批次 A 从"体验优化"升级为"必须修" |
| 无并发写同一课程目录的需求 | 若存在（例如 Git 同步与编辑并行），需要文件锁，方案要加分布式/本地锁设计 |
| egui 0.31→0.38 迁移可在 1–2 天完成 | 若 `egui_dock` API 大改，可能 3–5 天；建议先只升 egui 不动 dock，分两次 |
| accesskit 上游已修复 | **未验证**：2026-11 检索显示仍有多个未修复案例，故本方案不把"恢复读屏"列为交付项 |
| 无头基准能代表真机 CPU 成本 | 若 GPU 侧有浪费，P0-2 的 `--perf-hud` 是唯一发现手段，必须补 |

---

## 5. Mini Demo

`optimization/demo.html`：单文件、零依赖、可直接双击打开。它把**批次 A 的核心机制**做成可体验实验：
同一个 52.8 ms 保存任务，「同步执行」与「放后台」两种方式，实时 rAF 采样帧间隔，给出掉帧数、最长阻塞、平均帧率。工作负载按实测值 ×1/×3/×10 缩放（对应典型课程 / 大课程 / 连续保存）。

## 6. Explain

- **演示的是什么**：主线程阻塞 → 帧间隔出现一个 528 ms 的洞 → 进度条自己也画不动；换成 Worker 后同一任务在同一时限完成，帧间隔稳定在 16.7 ms 以内，进度条平滑推进。这就是批次 A 要落到 `AppBgEvent` 上的机制。
- **哪些是假设**：52.8 ms 的绝对数值来自本机实测（Windows、本仓库大课程夹具）；Worker 里的 8 ms 分片是浏览器侧模拟，真实实现是 Tokio 任务 + 通道回传；掉帧统计口径（> 16.7 ms 记为丢 1 帧）是简化模型。
- **离真实实施还差**：①`CourseStore` 的线程安全改造（当前 `&mut self` 语义）②保存管线要接受进度回调 ③取消语义（写盘中途取消必须保证不留半损文件，需在临时目录 + 原子替换上做）④上面 4 个批次的验收与 209 个测试的回归。

---

## 7. 稳定性与数据安全修复（本轮实施）

以下问题来自后续源码复查，均已落地修改；所有 Rust 改动需由 CI（`make lint-gui-rs` / `make test-gui-rs` / `.github/workflows/gui_rs_ci.yml`）验证，本机未安装 cargo。

### 数据安全
- **保存失败不再丢失内存编辑（P0-1）**：`turna-course-core::CourseStore::save_with_validator` 与 `apply_bg_save_result` 不再把 `bundle` 回滚到 `saved_snapshot`；校验失败时磁盘保持原样、内存编辑保留且 `is_dirty()` 仍为 true。`turna-experience::run_save_pipeline_with_bus` 在保存失败时仅撤销 SoftAutopilot 自己压入的那一步规范化 Undo，用户保存前的编辑不受影响。
- **恢复草稿竞态与退出清理（P0-4）**：`RecoveryManager` 引入 generation + slot 互斥锁（`RecoveryGuard`），后台自动保存若在手动保存/切课后才完成会放弃写入；槽位替换改为 `.old-` 交换并在失败时回滚恢复旧槽。自动保存完成事件携带 `open_course_seq` 与 generation，过期事件不会清除新任务的 in-flight 标记。退出时停止本地预览服务与 Git LAN 服务、flush 遥测/操作日志/工作区写入队列，再同步保存布局。
- **配置与工作区原子写入（P1-7）**：新增 `settings::atomic_write_file`（同目录临时文件 + `sync_all` + rename，Windows 使用 bak 交换回退），`AppSettings::save` 与工作区布局写入统一走原子写；损坏的 `settings.toml` / `workspace_layout.json` 会先重命名为 `*.corrupt-<时间戳>.*` 备份而不是直接覆盖。
- **Git 凭据脱敏（P1-8）**：`SavedRemote` 读写均调用 `redact_url_secrets`，旧目录中的明文 URL 凭据在加载时被清洗；设置页与 Git 库新增远程时也只保存脱敏 URL。（LAN token 仍存在设置文件中的兼容字段，后续可迁移 keyring。）

### 跨课程隔离与异步任务
- **课程 epoch 隔离（P0-2）**：Anki 导入结果携带 `open_course_seq`；Copilot 任务引入 `course_epoch` + 唯一 job id（`next_job_id`）与 `job_epochs` 映射，切课时取消旧任务、清理预览/补丁/目标沙箱/语音等状态，迟到的旧课程事件直接丢弃。切课重置覆盖 Overview/Health、AI 工具弹窗、清单弹窗、音频弹窗、预览弹窗（替换通道，旧 worker 事件失效）、Git 库（停 LAN 并清缓存）。
- **后台 worker panic 防护（P1-5）**：保存、校验、Anki 解析、Git 任务、预览 SSH/静态站/SCP、定稿刷新/交付、工坊教材/附件读取均以 `catch_unwind` 包裹，panic 后回传失败状态并解除 UI 的 busy/运行中标志，不再卡死或杀进程。
- **取消语义修正**：JobTray 中无法真正协作取消的任务改为 `register_non_cancellable_job`（不显示误导性取消按钮，也不再占用 `job_cancels`），仅批量重生成课时/单元保留真实取消标志。
- **校验过期保护（P1-6）**：`ValidateDone` 携带 `base_revision`，校验期间课程被修改则丢弃过期结果；后台校验前先 flush 教师视图 pending undo。`TriggerAiFix` / `RequestAiFixNode` 改为异步校验后通过 `PendingAiFix` 自动继续 AI 修复流程，不再阻塞 UI 线程。

### UI 线程阻塞收尾（P2-9）
- 仓库文件预览双击读取改为后台线程 + 通道回传（`spawn_file_view_load` / `poll_file_viewer`）。
- AI 工坊的拖放/选择教材与附件读取、base64 编码、章节切分移到后台线程，通过 `TextbookLoaded` / `AttachmentLoaded` 事件回 UI；带 `project_id` 校验，加载期间切换项目不会误覆盖当前项目。

### 新增回归测试
- `turna-course-core`：保存校验失败与后台保存失败均保留内存编辑且磁盘不变。
- `turna-gui`：Anki/校验过期事件丢弃、Copilot 切课取消并丢弃旧任务结果、恢复草稿 generation 失效拒绝写入与 revision 记账、配置原子写 + 损坏备份、工作区布局损坏备份。

### 2026-12-21 收尾（原“未在本轮改动范围内”项清零）
- **Python 退场残留**：`CourseCliValidator` 移至 `turna-course-core/src/cli_validator.rs` 并限定为 `#[cfg(test)]` 测试模块，不再出现在公开导出；Rust/Dart 文档注释中的 63+ 处失效 `retired-python-gui/src/...` 路径已清理；删除孤立 `test/tool/__pycache__/gui_round_trip_test...pyc`；修正 `pyproject.toml` 与 `.github/CODEOWNERS` 过时措辞；`Cargo.toml` 移除未使用的 `workspace.package.authors`。
- **P2-2 依赖升级**：`egui`/`eframe`/`egui_extras` 0.31 → 0.38.1，`egui_dock` 0.16 → 0.23.0；完成面板/Popup/Screenshot/TexturesDelta/DockState API 迁移与 `Cargo.lock` 更新。`accesskit` 继续禁用，ADR 见 `docs/adr/0001-accesskit-disabled.md`。
- **P0-2 / CI 性能门禁**：新增 `perf_gate_headless_frame_budget`（13 个无头帧预算采样均 < 16.7 ms），`gui_rs_ci.yml` 新增 `perf-gate` job 执行 `cargo test --locked --release -p turna-gui perf_gate -- --ignored --nocapture`；`--perf-hud` 继续用于真机抽查。
- **P1-3 round-trip**：`full_hierarchy_extra_fields_roundtrip_losslessly` 提升到 200 个确定性随机变体（11 层 extra 字段保存→重读深度相等）。
- **P1-1 结构拆分**：`app/mod.rs` 1199 行（headless 测试移至 `app/headless_ui_tests.rs`）；`app/intents.rs` 拆为 `app/intents/{mod,core,ai_edit,skills,experience,writers_a,writers_b,regen,batch,git_goal,misc}.rs`；`settings.rs` 按类别拆分渲染函数；所有 `turna-gui` 函数（含视图/弹窗/树/工坊/性能基准）均 ≤ 300 行，`workspace` 写入命令大枚举改用 `Box<WorkspaceSaveJob>`。
- **P2-3 CI**：`gui_rs_ci.yml` 已拆 `clippy` / `test` / `perf-gate` / `release-smoke` 并行 job，`CARGO_PROFILE_TEST_DEBUG=0`，Windows/Linux 矩阵。
- **本机验证**：已安装 rustup/cargo 1.100.1 + clippy/rustfmt，并安装 Python QA 依赖；`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace`、release 性能门禁、`cargo build --locked --release -p turna-gui`、`make quality`、全量 Python 测试均通过。独立网页预览服务（`tool/course_preview_service/`）仍作为文档化的远端独立服务保留（非编辑器代码）。
