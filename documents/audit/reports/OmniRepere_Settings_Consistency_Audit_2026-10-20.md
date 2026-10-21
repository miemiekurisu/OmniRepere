# OmniRepere 设置项一致性与勾稽审计报告

**审计日期：2026-10-20　代码基线：`20a72f2`　审计对象：WinUI 3 前端 Settings 全套设置项与声明的功能、用例之间的勾稽**

## 1. 范围、方法与证据等级

- 前端范围：`apps/ps-gui-native/SettingsWindow.xaml`（576 行）、`SettingsWindow.cpp`（1,986 行）、`insights/Preferences.h`、`insights/History.h` 与 `insights/History.cpp`（合计 1,125 行）、`insights/Hotkey.h`、`MainWindow.cpp` 的偏好读取与应用段（1272-1310、1461-1620）、`ipc/SearchClient.cpp`、`ipc/WireFormat.h`。
- 后端范围：`crates/ps-engine/src/lib.rs`（设置、根、策略、分析通道的处理与持久化点）、`crates/ps-engine/src/state.rs`（策略键）、`crates/ps-ipc/src/messages.rs`（请求契约与上限）、`crates/ps-config/src/lib.rs`（可调项全集）。
- 规范基线：唯一权威 `documents/audit/documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md`（§4、§8、§9、§11）；从属实施指南 `documents/GUI指南/OmniRepere_GUI_Interaction_Guide_v1.4.2.md`（§2.2、§4.3、§7.3、§9、§10、§11）。
- 勾稽方法：每个设置项走五段链路 —— UI 控件 → 存储键或 IPC 请求 → 后端落点（是否持久）→ 运行时生效点 → 声明出处；判定分为「一致」「一致（文档缺项）」「偏差」「断裂」。
- 证据等级：本轮为静态逐行核对，并引用既有探针结论（`LogicProbe --case all` 2968/2968、`ShellProbe --case fileops` 30/30，见权威文档 CR-16、CR-17）。P0-01、P0-02、P0-03 由「唯一构造点、唯一调用点、无写入点」的负向证据直接证明，属已确认；§10 列出的运行时回归仍待补。 §11 与 §13 为同日追加的**运行时实测证据**（隔离查询平面 + 真实语料 + 阈值扫描），其结论优先于纯静态推断。
- 局限：不评估展现层与视觉保真（另见 `documents/GUI指南/Presentation_Layer_Gap_Assessment_v1.md`），不评估检索质量本身，只审计设置项声明、实际行为、文档声明三者之间的对应关系。

## 2. 结论摘要

| 严重度 | 数量 | 摘要 |
|---|---|---|
| P0 | 4 | 语义搜索只有查询侧开关、没有索引侧开关（默认开实为词法）；本地历史整套存储库未接线；排除规则不持久，daemon 重启后隐私边界回退；**CLIP 语义准入门在数学上不成立，「语义相关」对任意查询无条件出现，且融合层丢弃真实 cosine（P0-04，见 §13.2，裁决 CR-28）** |
| P1 | 10 | 危险动作零确认零进度；扫描根状态不达标；`Space` 与 Quick Look 三方矛盾；扫描与排除冲突无提示；Onboarding 与登录自启缺失；**配置面无权威声明（P1-06）；`ipc.endpoint_name` 与 GUI/ingest 面脱钩（P1-07）；`data.data_dir` 允许相对路径且三进程各自解析（P1-08）**；**GUI「图片」tab 承诺 10 个扩展名而后端只索引 3 个（P1-09，见 §13.3）；视频关键帧从不进 CLIP 向量库，视频自然语言场景检索未接线（P1-10，见 §13.4）** |
| P2 | 14 | 面板命名与权威 §8 九分区不一致；热键默认值未记录；诊断能力清单缺 Tray 与 Global Hotkey；快捷键表缺 `Ctrl+,`；busy 期未锁部分控件；悬停缺自定义区间；唤起策略缺清空查询态；后端可调项未声明为 config-only；**外观写后不回读（P2-09）；`gui.duplicate_hover_delay` 写而不核（P2-10）；`concepts` 默认开而收益默认关（P2-11）；ASR/抽帧默认值声明了不成立的能力（P2-12）；通道有效态无可读出口（P2-13）；§10 资源 Gate 无对应可观察项（P2-14）** |

总体判断：**「设置项写了但没有落点」是本轮主要风险形态**。18 个 GUI 设置键的读写配对、写后回读、失败反馈三项整体质量良好（见 §3.3），但存在四处整条链路或门槛缺失，且都集中在用户明确关心的能力上：语义索引侧开关、CLIP 语义准入门、本地历史、排除目录隐私边界。§12 的全量清点补上第二个风险形态：**「能调的东西没有声明」**——24 个 TOML 键与 16 个产品级环境变量在全部文档里命中 0 次，导致设置、功能、用例三者今天无法逐键勾稽（P1-06）。

> 自洽性更正（同日追加）：本节计数原为 §1–§10 静态审计口径（P0 3 / P1 8），§12.5 与 §13 的运行时新增未同步进来。现按 §13.8 统一为 **P0 4 / P1 10 / P2 14**，§9 修复顺序同步为 P0-04 优先；本报告的编号权威表以 §2 为准，各详证位置见行内交叉引用。

## 3. 勾稽总表

### 3.1 扫描位置（PivotItem 1）

| 设置项 / 控件 | 请求 | 后端落点 | 持久 | 声明出处 | 判定 |
|---|---|---|---|---|---|
| `NewRootBox` + `AddRootButton` | `AddRoot(path,label)` | `crates/ps-engine/src/lib.rs:5574` → `BusinessStore::add_source_root` + `state_set_root{needs_reconcile:true}` | 是 | guide 10.3；authority 8 | 一致 |
| `BrowseRootButton` | 原生 `IFileOpenDialog` + `FOS_PICKFOLDERS` | 本地路径 | 不适用 | guide 10.3「系统原生 folder picker」 | 一致 |
| `RefreshButton` | `GetRoots()` | `list_roots` | 只读 | guide 10.3 | 一致 |
| `RootList` 状态列 | `RootSettingsItem.Status` | 只有 `已启用 / 已暂停`（`SettingsWindow.cpp:1844`） | 不适用 | guide 10.3「在线状态 / 索引阶段」；authority 8「权限、离线与重建状态」 | **偏差 → P1-02** |
| 启用 / 暂停 | `SetRoot(id,enabled)` | `set_source_root_enabled` | 是 | guide 10.3 | 一致 |
| 移除 | `RemoveRoot(id)` | `remove_source_root` + `purge_root_docs` + `journal_cursor_remove`，不触碰磁盘 | 是 | guide 10.3「移除索引来源，不删除磁盘原文件」 | 一致 |
| 整理 | `ReconcileRoot(id)` | 标记并排队 reconcile | 是 | guide 10.3 | 一致 |
| 重建 | `RescanRoot(id)` | 排队全量重扫 | 是 | guide 10.3「按需重扫」 | 一致 |
| 扫描根与排除、扫描根彼此嵌套的冲突提示 | 无 | 无 | 不适用 | guide 10.3「明确提示当前规则冲突」 | **断裂 → P1-04** |
| 登录时运行 GUI Host | 无 | 无（无 `CurrentVersion\Run`、无计划任务、无首次运行面板） | 不适用 | guide 10.1；authority 8 Onboarding | **断裂 → P1-05** |

### 3.2 排除位置（PivotItem 2）

| 设置项 / 控件 | 请求 | 后端落点 | 持久 | 声明出处 | 判定 |
|---|---|---|---|---|---|
| `ExcludeBox` 文本解析 | `ParseExcludeRules`（`SettingsWindow.cpp:409`）：上限 64 条、必须绝对路径 | 与 `crates/ps-ipc/src/messages.rs:197 MAX_EXCLUDE_RULES = 64` 对齐（GUI 更严） | 不适用 | authority 8「独立操作不能无提示覆盖」 | 一致 |
| `BrowseExcludeButton` | 原生 folder picker | 本地路径 | 不适用 | guide 10.3 | 一致 |
| `SaveExcludesButton` | `IndexAction::SetExcludeDirs` | `lib.rs:7341` → `set_exclusions()`（`lib.rs:7634`）只替换内存里的 `Arc<RwLock<Arc<Exclusions>>>` | **否** | 按钮文案「保存」；authority 8「设置写入必须具备顺序确定性、结果回读和失败反馈」 | **断裂 → P0-03** |
| 载入回读 | `GetExcludeDirs()` | 读同一份内存 `Exclusions::rules()` | 否 | guide 10.3 | 会话内一致，跨进程不一致 |
| `Exclude > Include` 与 canonicalization | 由 `Exclusions::new(rules, cfg!(windows))` 承担 | 后端 | 不适用 | guide 10.3 | 一致 |

### 3.3 偏好（PivotItem 3）

所有 `gui.*` 键经 `PutSetting / GetSetting / DeleteSetting` 落到 `ps_business::BusinessStore`（SQLite，`lib.rs:5433`），持久化本身可靠；「生效」列为真实读取点。

| 设置项 / 控件 | 存储键 | 生效点 | 默认 | 声明出处 | 判定 |
|---|---|---|---|---|---|
| `HotkeyBox` + 保存 / 重置 | `gui.hotkey` | `MainWindow.cpp:1529-1562` 先注册新键 → 成功再注销旧键 → 失败回滚旧键并经托盘文案反馈（`MainWindow.cpp:5269`） | `alt+2`（`insights/Hotkey.h:9`） | guide 9.3、10.2 | 一致；默认值属**文档缺项 → P2-02** |
| `TerminalCombo`（wt / powershell / cmd） | `gui.terminal` | `ApplyPreferences` + 终端动作分派 | `wt` | guide 10.4；authority 8 Terminal | 一致 |
| `ThemeCombo`（跟随系统 / 浅 / 深） | `gui.theme` | `RequestedTheme` | 跟随系统 | guide 10.1 | 一致 |
| `DensityCombo`（标准 / 紧凑） | `gui.density` | `ApplyDensity()` | 标准 | guide 10.4 `ResultDensity` | 一致 |
| `PreviewDefaultToggle` | `gui.preview_default` | 记忆关闭时作为预览下限生效（`MainWindow.cpp:1306`） | 关 | guide 4.3、10.1「首次默认关闭」 | 一致 |
| `PreviewRememberToggle` | `gui.preview_remember` | 同上，决定 `gui.preview`（运行态由 `MainWindow` 自己写）是否优先 | 开 | guide 4.3 | 一致 |
| `PreviewHoverDelayCombo`（off/150/300/500/1000，`SettingsWindow.xaml:225-237` SelectedIndex=1） | `gui.preview_hover_delay` | `previewHoverDelayMs`，悬停刷新节流，钳制 `[100, 5000]`（`insights/Preferences.h:100-102`） | **150 ms** | guide 10.4「建议默认 300 ms」 | **偏差 → P2-15**（v1.4.2 指南被 SHA256 冻结，正文不可改，走 bump 流程） |
| `BlurHideToggle` | `gui.blur_hide` | 失焦自动隐藏，仅紧凑态生效，扩展态保留（`MainWindow.cpp:2124`） | 开 | guide 10.1、12 | 一致 |
| `InvokeSelectAllToggle`（全选 / 保留光标） | `gui.invoke_select_all` | 唤起时对上次查询全选 | 开 | guide 2.2「保留并全选；可改为**清空查询**」 | **偏差 → P2-07**（关态是「保留光标」，不是文档要求的「清空查询」） |
| `DuplicateHoverExpand` + `HoverDelayCombo`（500/1000/1500/2000/3000） | `gui.duplicate_hover_expand`、`gui.duplicate_hover_delay` | `HoverDelayFromSetting`；关闭时写 delay `0`，开关联动正确 | 展开，1000 ms | guide 7.3、10.4 | 基本一致；缺「自定义 500-3000 ms」→ **P2-06** |
| `ReducedMotionToggle` | `gui.reduced_motion` | 动画抑制 | 关 | authority 8 | 一致 |
| `FuzzySearchToggle` | `gui.search_fuzzy` | `SearchOptions.fuzzy`，经 `EncodeStreamSearchFilteredOptions`（`ipc/SearchClient.cpp:282`）随查询下发 | 开 | authority 3 | 一致 |
| `SemanticSearchToggle` | `gui.search_semantic` | `SearchOptions.semantic`，仅驱动 settle 之后的语义 refine 支线（`MainWindow.cpp:2506`、`2515`） | 开 | authority 3、5；用户明确要求「重要的是语义搜索项」 | **半边断裂 → P0-01** |
| `IndexModeCombo`（Adaptive / Quiet / Fast） | 后端策略 `policy/index_mode` | `lib.rs:7581 set_index_mode` → EngineState 持久 + governor override（auto / Eco / Aggressive） | auto | guide 10.5；authority 10 | 一致 |
| `IncludeHiddenToggle` | 后端策略 `policy/include_hidden` | `lib.rs:7557` → EngineState 持久 + `mark_needs_reconcile()` | 关 | guide 10.3；authority 8 | 一致 |
| `GlobalIndexButton`（暂停 / 继续索引） | 无键，`PauseIndexing / ResumeIndexing` | `paused` 原子量（`lib.rs:7300`），**不持久** | 不暂停 | guide 9.2、10.5 | 一致（瞬时开关；重启后回到运行态是既定语义） |
| `HistoryToggle` | `gui.history_enabled` | **仅 Settings 自己读回**，无任何记录者 | 开 | authority 1（36 行）、4（100 行）；guide 7.3 | **断裂 → P0-02** |
| `HistoryRetentionCombo`（30/90/180/365） | `gui.history_retention_days` | 仅 Settings 解析用于回显；生产端无裁剪调用 | 90 天 | authority 4「遵循保留周期」 | **断裂 → P0-02** |
| `ClearHistoryButton` | 删除 `gui.history_records` | 该键从无写入，只有删除与判空（`SettingsWindow.cpp:874-881`、`924`） | 空 | authority 4「遵循清除历史设置」 | **断裂且无确认 → P0-02 + P1-01** |
| `ClearPreviewCacheButton` | `ClearPreviewCache` | `lib.rs:7059` → `preview.clear()` 真实删除缓存 | 不适用 | guide 10.5 | 功能一致；**无确认 → P1-01** |
| `SavePreferencesButton` | 批量写 11 键 | 写后逐项回读，不匹配即报「后台没有完全接受偏好，已回读当前设置」（`SettingsWindow.cpp:790-805`） | 不适用 | authority 8「结果回读和失败反馈」 | 一致 |
| 保存后即时生效 | `PreferencesChanged` → `ApplyPreferences`（`MainWindow.cpp:1461`） | 重新读取 13 个键并重放热键注册、主题、密度、延迟、搜索选项 | 不适用 | guide 10「配置保存后对搜索浮层即时生效」 | 一致 |

### 3.4 快捷键（PivotItem 4）

面板为静态键位表 + 动态「当前组合」行（`HotkeySummaryText`），文案明确「不提供重绑定，只有全局唤起热键可改」，与 guide 11「沿用现有键位」一致。

| 面板声明 | 代码实现 | 声明出处 | 判定 |
|---|---|---|---|
| 当前组合 → 唤起 / 收起 | `RegisterHotKey` + `WM_HOTKEY` | guide 9.3 | 一致 |
| `Tab` / `Shift+Tab` 六类循环 | `insights/TypeFilter.h` 顺序表 + 根元素单次认领（CR-13、CR-16） | authority 9；guide 4.2、11 | 一致（已三方核验） |
| `Up`/`Down`、`PageUp`/`PageDown`、`Enter`、`Right`/`Left` | `MainWindow.cpp:1767-1810`、`2042-2056` | guide 11 | 一致 |
| `Ctrl+A/C/V/X/Z` | XAML 输入框原生语义 | guide 11 | 一致 |
| `Ctrl+L`、`Ctrl+Enter`、`Alt+P`、`F6`、`Shift+F10`/`Menu`、`Esc` | `MainWindow.cpp:1818`、`2006`、`1998`、`2014`、`2023`、`1767` | guide 11 | 一致 |
| `Space` → 结果列表 Quick Look | **未实现**：代码刻意不认领 `Space`（`MainWindow.cpp:1762-1770`、`2183-2184`），且 `QuickLookOverlay` 生产本体已在 CR-20 删除 | authority 9 明写 `Space` = Quick Look；authority 11 又把 Quick Look 列为 P1 保留 | **矛盾 → P1-03** |
| `Ctrl+,` → 打开设置 | 已实现（`MainWindow.cpp:1825`，`VirtualKeyComma`） | 两份文档均未声明 | **偏差 → P2-04** |
| 注册成功 / 失败状态提示 | 状态条文本呈现，胶囊态下镜像为托盘通知（`MainWindow.cpp:5104-5128`） | guide 10.2 | 一致 |

### 3.5 高级（PivotItem 5）

| 设置项 / 控件 | 请求 | 后端落点 | 声明出处 | 判定 |
|---|---|---|---|---|
| `DiagnosticsButton` | `GetIndexStatus` + `QueryModelStatus` + 平台能力 + `Capabilities()` | 索引规模、逐根状态（含 `indexedFiles`、`watcherAlive`、`offline`、`permissionDeniedSkipped`）、模型通道就绪、后台能力清单 | guide 10.5 | 一致 |
| 平台能力清单 | `BuildDiagnosticsText:214-226` | 打印 open / openWith / properties / revealAndSelect / systemContextMenu / openTerminalHere / rename / copy / move / recycle / shortcut | guide 10.5 要求含 **Tray、Global Hotkey** | **偏差 → P2-03** |
| `ExportDiagnosticsButton` | 原生目录选择 + 写文件，且只导出屏幕上的那一份 | 本地文件 | guide 10.5 | 一致 |
| `RebuildIndexButton` | 逐根 `RescanRoot`，单次上限 32 根，超出提示再点一次 | 排队全量重扫 | guide 10.5「重扫」；authority 8「危险 Rebuild 需确认、进度、无法撤销告知」 | 功能一致；**无确认无进度 → P1-01** |
| 分析通道（L2 描述、L2-CLIP 图像向量、视频抽帧、视频 ASR、概念库） | **GUI 无任何控件、无 `SetAnalysisLanes` 调用** | 后端存在 `IndexAction::SetAnalysisLanes`（`messages.rs:230`）、`lib.rs:7600`、能力位 `analysis-lanes`（`lib.rs:1962`），配置项在 `ps-config`（默认 `l2=false`、`l2_clip=false`、`video_frames=true`、`video_asr_seconds=600`、`concepts=true`），但 `set_analysis_lanes` 只改内存原子量、**不落 EngineState** | authority 5「预览、证据和多模态」；用户要求「重要的是语义搜索项」 | **断裂 → P0-01** |

## 4. 阻断级（P0）

### P0-01 — 语义搜索是半边接线：查询侧有开关，索引侧根本没有入口（已确认）

- **位置**：查询侧 `SettingsWindow.xaml:287` → `gui.search_semantic` → `MainWindow.cpp:1497` → `MainWindow.cpp:2506`（settle 后 refine）→ `ipc/SearchClient.cpp:283 options.semantic`。索引侧 `crates/ps-engine/src/lib.rs:7600 set_analysis_lanes` 只能由 `IndexAction::SetAnalysisLanes` 触发，而 `apps/ps-gui-native` 对该请求的调用数是 **0**：`ipc/WireFormat.h:282` 自己写明「the daemon has SetAnalysisLanes too and the GUI never sends it」，`tests/LogicProbe.cpp:8106` 亦记录「the GUI has no call for them」。
- **实际影响**：GUI 默认「语义搜索 = 开」，但 `l2_clip` / `l2` 默认关，索引侧从不写图像向量与深度描述，查询侧的语义支线打到空平面上，结果静默退化为纯词法命中。这与用户实测「搜『鸟』搜不到图片里的动物」完全吻合：此前实测 `ps.exe search 鸟` 语义 n=0，而词法 `IMG` 有 5 条命中，`data\vectors.bin` 为 0 字节、`image-vectors.bin` 不存在。用户唯一的替代手段是环境变量 `PS_L2_CLIP` / `PS_L2` / `PS_OCR` / `PS_ASR` 或手改 TOML，这不属于 GUI 产品面。
- **依据**：authority §5 要求多模态证据与语义能力属于 GUI 体验；authority §8 要求设置写入具备顺序确定性、结果回读与失败反馈；guide 10.5 要求 GUI 作为 daemon 的配置客户端能操作索引策略。用户在本轮明确追加「重要的是语义搜索项」。
- **修复**：在设置里新增「分析通道」分组：载入时读 `IndexStatus` 尾部的 v17 通道字段与 `QueryModelStatus` 的 lane 就绪态，写时调 `SetAnalysisLanes` 并回读；未就绪的通道显示为不可用并说明缺哪个 artifact（CLIP 需要 `data_dir/model/clip` 的 `text_tower.onnx` / `vision_tokenizer`），禁止把「开关打开」当作「能力可用」。同时把 `set_analysis_lanes` 的五个值持久化（新增 `policy/analysis_lanes` 位图或复用 settings 表），否则一次 daemon 重启就回退，与 guide 10「配置保存后即时生效」的可预期性不符。
### P0-02 — 本地历史是完整的库加一个空开关：没有任何生产者（已确认）

- **位置**：`insights/History.cpp` 实现了 `HistoryStore::Record / TogglePin / IsPinned / Prune / Clear / Encode / Decode / Evict`（671-956 行）与 `BuildRevisit`（443 行）、`MergeFileRows`（100 行）。对 `apps/ps-gui-native` 全项目检索：`HistoryStore` 只出现在 `History.h`、`History.cpp`、`tests/LogicProbe.cpp`；`MainWindow.cpp` 对 "history" 的匹配数是 **0**；`BuildRevisit`、`MakeHistoryEntry` 在生产代码里没有调用点。`gui.history_records` 的唯一读者是 Settings 用来判空与删除（`SettingsWindow.cpp:874-881`、`924-935`）。
- **实际影响**：设置页的「记录本地历史」只写一个布尔位，「保留期」只用于回显，「清空本地历史」永远在删一个从不被写入的键并报告成功。用户以为历史已开启，实际没有任何 Recent / Frequent / Pinned / Continue 数据；authority §4 声明的 History / Revisit 面板因此没有数据源。反向风险同样存在：若后续只接线不改文案，「记录本地历史」在用户眼里就是隐私开关，其当前语义与文案不符。
- **依据**：authority §1「是否记录搜索历史是明确的用户设置」；authority §4「History / Revisit：Recent、Frequent、Pinned、Continue 仅高级模式/工作区展示，遵循显式关闭、保留周期和清除历史设置」。
- **修复**：二选一并写进权威文档变更记录。方案 A（补齐）：在 GUI 侧持有 `HistoryStore`，在查询提交、结果打开、预览打开三类事件按 `gui.history_enabled` 记录，保存时 `Prune(retention)` + `Encode()` 写 `gui.history_records`，并在高级模式接 `BuildRevisit` 面板；同时补「关闭即清空」的既有行为回归（当前已有读回证明）。方案 B（诚实降级）：暂时移除这三个控件，把 `History.h/.cpp` 连同其 364 行相关探针标注为「未接线，等待高级模式 Revisit 落地」，避免继续对外声明能力。推荐 A，因为它同时补上 authority §4 的缺口。

### P0-03 — 排除规则不落任何持久层：daemon 重启后隐私边界静默回退（已确认）

- **位置**：`lib.rs:7634 set_exclusions()` 只把新的 `Arc<Exclusions>` 换进 `self.exclusions` 写锁；`IndexAction::SetExcludeDirs` 分支（`lib.rs:7341-7346`）直接返回 Ack，没有 `state::*` 写入。引擎两个构造点 `lib.rs:1919` 与 `lib.rs:2212` 一律 `Exclusions::default()`（空集）。`crates/ps-config/src/lib.rs` 里不存在 exclude 字段，`apps/ps-daemon`、`apps/ps-indexd` 亦无任何排除目录装配代码。对照：`include_hidden` 与 `index_mode` 各有 EngineState 键（`state.rs:23-24`），根与 `gui.*` 设置在 SQLite。
- **实际影响**：按钮文案是「保存排除规则」，Settings 也报告成功，但作用域只在当前 daemon 进程。daemon 重启（升级、崩溃恢复、开机自启）后，被排除的目录重新落入扫描范围，用户主动划定的隐私边界失效；由于 `add_root` 会置 `needs_reconcile`，重扫随时可能发生，用户不会收到任何提示。同时 `GetExcludeDirs()` 会在重启后返回空列表，用户重新添加前的这段时间索引到的内容已经越界。
- **依据**：authority §8「设置写入必须具备顺序确定性、结果回读和失败反馈」；guide 10.3 把排除目录列为与扫描位置同级的持久配置；authority §1「用户信息默认本地处理」的隐私优先约束。
- **修复**：与 `INCLUDE_HIDDEN_KEY` 同构，新增 `policy/exclude_rules`（有序字符串集合，写入前校验条数不超过 `MAX_EXCLUDE_RULES` 且全部绝对路径），引擎启动时先读 EngineState 再装配 `Exclusions`；`SetExcludeDirs` 成功后回读 EngineState 而不是内存镜像；GUI 的成功文案改为「已保存并生效」，失败时保留旧值显示。补一条集成回归：设置排除 → 关闭并重开引擎 → `GetExcludeDirs()` 仍为同一集合，且重扫不索引被排除目录。

### P0-04 — CLIP 语义准入门在数学上不成立：「语义相关」是无条件标签（已确认）

- 本项由运行时标定得出，完整方法与九档阈值证据表见 §13.2；连带缺陷（融合层只保留 RRF 名次分、丢弃真实 cosine，平票由 `object_id` 破平）同在 §13.2。裁决项记为 CR-28（方案 A/B/C 已在 §13.2 末尾列出，等待用户裁决）。
- 定级理由：用户无法从界面区分「模型真的认出来了」与「模型在瞎猜」，而这条通道正是本轮用户点名的重点能力。

## 5. 高优先级（P1）

| 编号 | 位置 | 判断 | 影响与修复 |
|---|---|---|---|
| P1-01 | `SettingsWindow.cpp:1312`（清空历史）、`1318`（清理 Preview cache）、`1330`（重建全部索引） | **已确认** | 三个不可逆或高代价动作直接 `Submit...()`，全文件 `ContentDialog` 匹配数为 0，无确认、无进度、无「无法撤销」告知。authority §8 明确要求危险 Reset/Clear/Rebuild 需要确认、进度与撤销性告知。修复：统一走一个确认对话框，写清影响范围（重建会提交 N 个根、Preview cache 会被删除且无法恢复、历史清空即消失），执行期显示进度并禁用同类按钮 |
| P1-02 | `SettingsWindow.cpp:1844-1856 RenderRoots` | **已确认** | 扫描根只显示 `已启用 / 已暂停`，而 `IndexStatus.roots` 已经带着 `needsReconcile`、`indexedFiles`、`watcherAlive`、`permissionDeniedSkipped`、`offline`（`ipc/SearchClient.h:125-135`，Rust 侧 `messages.rs:557-582`，还含 `offline_since_ms`），诊断面板也已经在打印这些值。guide 10.3 要求「查看在线状态 / 索引阶段」，authority §8 要求「显示权限、离线与重建状态」。修复：按 root id 把两份数据 join 后渲染状态副标题（离线 / 监听未运行 / 待整理 / 无权限跳过 N / 已索引 N），无需新增 IPC |
| P1-03 | `MainWindow.cpp:1762-1770`、`2183-2184`；`QuickLookOverlay` 生产本体已随 CR-20 删除；快捷键面板无 `Space` 行 | **文档与实现三方矛盾** | authority §9 声明 `Space` 在结果列表上 = Quick Look，authority §11 又把 Quick Look 列为 P1 保留；代码则以 guide 6.1「预览只在右栏」为由刻意不认领 `Space`；设置面板既不显示该键位也不说明。用户按权威文档按键会得到一个空格或无反应。修复：需要一次裁决 —— 要么按 §9 在结果列表上实现轻量 Quick Look（同窗口 overlay，authority §2 允许），要么在权威文档补 CR 行正式作废 §9 该行并把「预览仅右栏」写进 §9，同时在快捷键面板加一行说明。不允许保持现状 |
| P1-04 | `SettingsWindow.cpp` 全文（`冲突`、`conflict` 检索为 0）；后端 `add_root` 亦不做包含判断 | **已确认** | guide 10.3 要求「若用户添加的扫描子路径处于排除父路径之内，明确提示当前规则冲突」。当前添加任意根目录都不与排除集合比对，也不检测根与根嵌套（`ps.exe index-status` 实测：#3 `E:\Pictures` files=687 与 #4 `E:\Pictures\上海野生动物园` files=135 同时登记，后者被双份索引）。修复：本地做一次前缀比较（Windows 大小写不敏感、走 `ps_fs` 同构的词汇规范化即可，不做磁盘 IO 以免冻结 UI），冲突时给出 InfoBar 说明「该目录被排除规则覆盖，实际不会索引」或「该目录已被另一个根覆盖，会重复索引」；后端确实不支持重新包含例外，因此按 guide 要求**不得**提供例外编辑器 |
| P1-05 | 全项目无 `CurrentVersion\Run`、无计划任务、无首次运行面板；设置页无对应开关 | **已确认** | guide 10.1「登录时运行 GUI Host；托盘常驻」；authority §8「Onboarding 仅在首次运行或无有效根目录时出现，提供文档、桌面、下载、图片、视频扫描位置选择」。当前首次启动即无根目录、无引导，且每次开机需手动启动 GUI。修复：设置加「登录时启动」项（写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`，卸载路径负责清理），并补最小 Onboarding（无有效根时列出 文档 / 桌面 / 下载 / 图片 / 视频 勾选添加） |

- P1-09（GUI「图片」tab 10 个扩展名 vs 后端 `is_photo_ext()` 只认 `jpg/jpeg/png`，实测 12 436 个真实图库文件仅 76.8 % 可索引）与 P1-10（视频关键帧从不调用 `embed_photo_clip`，唯一调用点是图片路径 `crates/ps-engine/src/indexer.rs:2453`，因此视频自然语言场景检索未接线）为运行时新增，证据见 §13.3、§13.4；同节另附 HEIC 决策记录 D-1（NO-GO）。

## 6. 一般级与设计漂移（P2）

| 编号 | 证据 | 影响与建议 |
|---|---|---|
| P2-01 | 实际 5 个 PivotItem（扫描位置 / 排除位置 / 偏好 / 快捷键 / 高级）vs authority §8 声明的 9 分区（General、Search、Index Locations、Indexing & Performance、Shortcuts、Terminal、Appearance、Privacy、Advanced） | 内容大体可映射（Terminal、Appearance、Privacy 三项都塞在「偏好」里），但用户无法按权威分区找到设置。建议补一条 CR 行正式记录「5 面板映射 9 分区」的对应表，或按 §8 重排 PivotItem；二者取一，不要继续漂移 |
| P2-02 | `insights/Hotkey.h:9 DefaultHotkey = L"alt+2"`，XAML `PlaceholderText="Alt + 2"`；guide 9.3 默认示例 `Ctrl+Alt+Space`；权威文档仅在 CR-15 正文里顺带出现 Alt+2 | 默认值本身合法（guide 9.3 也声明默认组合不是硬编码依赖），但缺少正式记录。建议补 CR 行：默认 `Alt+2`，并说明选择理由与 `Ctrl+Alt+Space` 的让位原因 |
| P2-03 | `BuildDiagnosticsText:214-226` 打印 11 项 Shell 能力 + 模型通道 + 后台能力清单 | guide 10.5 要求的 capability 清单包含 **Tray** 与 **Global Hotkey**，两者当前只在运行时状态里，不在诊断面板。补两行：托盘已注册（`trayAdded`）、全局热键当前组合与注册结果（`hotkey` / `hotkeyStatus`） |
| P2-04 | `MainWindow.cpp:1825` 实现了 `Ctrl+,` 打开设置；两份文档与快捷键面板均未声明 | 属于隐藏键位。要么在快捷键面板补一行，要么移除该绑定。推荐补文档，因为 `Ctrl+,` 是 Windows 惯例 |
| P2-05 | `SetBusy`（`SettingsWindow.cpp:1866-1888`）未禁用 `HistoryToggle`、`HistoryRetentionCombo`、`ClearHistoryButton`、`TerminalCombo`、`ThemeCombo`、`DensityCombo`、预览三项、`FuzzySearchToggle`、`SemanticSearchToggle`、`DuplicateHoverExpand`、`HoverDelayCombo`、`ReducedMotionToggle` | 忙定期仍可继续改动这些项，依赖 `MaxPendingSettingsActions = 32` 的有界队列兜底，顺序确定性弱化（authority §8 第一条）。建议统一：忙定期禁用全部写操作控件，只保留导航与刷新 |
| P2-06 | guide 7.3、10.4 要求 `DuplicateHoverDelayMs` 支持「自定义 500-3000 ms」；UI 只有 5 个预设（`HoverDelayCombo`） | 补一个数值输入（校验 500-3000 闭区间，越界拒绝并保持旧值），或在文档里把「自定义」降级为可选实现 |
| P2-07 | XAML `InvokeSelectAllToggle` 的 OffContent 是「保留光标」；guide 2.2 与 10.1 声明的是「保留上次查询并全选」/「清空查询」两态 | 关态语义与文档不同（文本仍在，只是不选中）。建议改为三态（全选 / 仅定位光标 / 清空查询）或在 guide 侧记录本次实现裁量 |
| P2-08 | guide 10.4 允许「设置合理预览宽度范围」；当前宽度由布局推导，设置页无项 | 属可选项。若近期不做，请在权威文档变更记录里标注「预览宽度范围本期不暴露」 |
| P2-15 | `insights/Preferences.h:100 DefaultPreviewHoverDelayMs = 150`、`SettingsWindow.xaml:231 SelectedIndex="1"`（档位 off/150/300/500/1000）vs guide 10.4「建议默认 300 ms」 | 实现选择 150 ms 有量化理由：缓存命中的 256 px 缩略图成本 = 一次管道往返 + 一次解码，短于人类决定悬停所需时间，300 ms 只是把等待加在已经就绪的位图上。指南 v1.4.2 已被 `documents/GUI指南/SHA256SUMS.txt` 冻结，因此本轮不改正文：建议下一版 bump 为 v1.4.3，把 10.4 的建议默认改为 150 ms 并重算校验和（需用户批准） |

## 7. 后端可调、GUI 未暴露（应显式声明为 config-only）

以下项在 `crates/ps-config/src/lib.rs` 里存在且已被 clamp/有界校验，但没有任何 GUI 入口，也没有任何文档说明「只能通过 TOML 调整」：

- 扫描与调度：`watch`（auto / poll / slow / journal）、`poll_interval_secs`、`queue_cap`、`tick_ms`、`debounce_quiet_ms`、`debounce_max_ms`、`reconcile_cadence_secs`、`priority`（background / below_normal（默认）/ normal / above_normal，设定 ingest 进程调度类）。
- 检索排序（authority 附录 B.2 的校准常量）：`rrf_k`、`vector_min_similarity`、`clip_min_similarity`、`object_name_boost`、`object_path_boost`、`content_name_boost`、`content_ocr_boost`、`and_terms_phrase_boost`、`cjk_bigram_bonus`、`fold_fetch_multiplier`。
- 模型通道：`l2`、`l2_clip`、`video_frames`、`video_asr_seconds`、`concepts`（见 P0-01，其中至少 `l2_clip`、`video_frames`、`concepts` 应当提升为 GUI 设置项，其余保持 config-only）。
- 环境杠杆：见 §12.4 的全量清单与更正（本行原先漏列 `PS_L1`、`PS_CONCEPT_BOOST` 与模型目录族，并把 `PS_HEAVY_LANES` 误写为 `PS_HEAVY_GATE`）。这些是调试面，不属于产品设置，应在诊断面板里显示「当前取值」而不是让用户去猜。

建议：在权威文档 §8 加一句边界声明 —— 「GUI 只暴露上表列出的设置项，其余为 config-only；诊断面板必须回显影响检索结果的 config-only 取值」，之后诊断面板就是这份声明的机器可核验形式。

## 8. 需要写入权威文档变更记录的裁决（下一编号 CR-21 起）

1. **CR-21（P0-01）**：新增「分析通道」设置分组，`SetAnalysisLanes` 进入 GUI 面并持久化；同时声明「语义开关打开不等于语义可用，就绪判定以模型 artifact 为准」。
2. **CR-22（P0-02）**：本地历史的记录点、保留周期裁剪点、清除范围，以及 Recent / Frequent / Pinned / Continue 的展示位置。
3. **CR-23（P0-03）**：排除规则的持久层与重启装配顺序，成功文案与回读来源。
4. **CR-24（P1-03）**：`Space` / Quick Look 的最终裁决（实现或作废 §9 该行）。
5. **CR-25（P2-01、P2-02、P2-07、P2-08）**：5 面板对 9 分区的映射表、默认热键 `Alt+2`、唤起策略关态语义、预览宽度范围不暴露。
6. **CR-26（P1-06、P1-08）**：权威架构文档新增「配置契约」附录（逐键 name / 类型 / 默认 / 钳制 / 平面 / 唯一装配点 / GUI 可见性），并声明 §7A.2 的 Config API 本期实现范围；同时裁决 `data.data_dir` 启动即绝对化 + 三进程一致性 Gate。
7. **CR-27（P2-11、P2-12、P2-13）**：分析通道在 `IndexStatus` 同时输出 `requested` 与 `effective` 双值（合取规则的唯一投影），`concepts` 与 `video_asr_seconds` 的默认值裁决，以及 GUI 侧「分析通道」分组的显示语义（开关态 ≠ 可用态）。
8. **CR-28（P0-04）**：语义相关性的判定口径。三选一 —— A：null-prompt 基线相对余弦 `cos(q,i) - cos(null,i) >= margin`（推荐，代价是多一次文本 forward 约 2 ms，且需要 `ps-vectors` 新增多向量批量扫描）；B：把真实 cosine 透传到 wire 并分级标注（`[弱相关]` / `[语义相关]`），需同步 IPC 契约、GUI 与 golden；C：按查询分类决定是否放行语义腿（不推荐）。无论选哪种，`clip_min_similarity` 默认值都从 `0.12` 改入实测可分辨区间 `[0.23, 0.24]`，并在权威文档写明它是「兜底下限」而不是「质量门」。

## 9. 修复顺序建议

1. **先裁决 CR-28 并修复 P0-04（语义准入门，见 §13.2）**：这是用户点名能力（自然语言搜图）的信任基础，改动集中在后端且可用既有标定脚本复验。推荐方案 A —— 以 null-prompt 基线相对余弦 `cos(q,i) - cos(null,i) >= margin` 取代绝对阈值；无论选哪种方案，都先把 `clip_min_similarity` 默认值从死配置 `0.12` 调进实测可分辨区间 `[0.23, 0.24]`，并把真实 cosine 透传到 wire 以便界面诚实标注。落地前置：`crates/ps-vectors` 当前只有 `search(query, top_k)` 单向量入口，需要新增多向量批量扫描 API。
2. **先补 P0-01 的索引侧开关并做一次真实语料验证**：它同时是本轮总目标（语义搜索项 + 性能与索引耗时）的前置条件。落地顺序为 UI 分组 → 读回 `IndexStatus` / `QueryModelStatus` → 写 `SetAnalysisLanes` → EngineState 持久化 → 用 `E:\Pictures` 做有界实跑，核对 `image-vectors.bin` 是否真的产生，再用自然语言查询验证召回。
3. **P0-03 排除规则持久化**：改动面小（一个 EngineState 键 + 启动装配 + 集成回归），但影响隐私边界，应与 P0-01 同批提交。
4. **P1-07 / P1-08 端点与数据目录**：两处都是十来行改动（GUI 侧端点来源、`data_dir` canonicalize + 启动指纹），但决定「改一处配置会不会静默失联 / 索引会不会跑到项目目录外」，属于必须在真实语料长跑之前落地的护栏。
5. **P0-02 历史**：工作量最大（涉及高级模式 Revisit 展示），可拆成「先接线记录 + 清除」与「后接 Revisit 面板」两步；若本轮不做，必须先按方案 B 降级文案，不允许保持现状。
6. **P1-01、P1-02、P1-04** 同批：三者都在 `SettingsWindow` 内，共用一套 InfoBar / ContentDialog 基建。
7. **P1-05 Onboarding 与自启** 单独一批（涉及注册表与首启流程，需要 Windows 实机验收）。
8. **P2 批量收尾**（含 P2-09、P2-10 两处小补丁，可与 P0-03 同批），随附带文档变更记录一起提交。

## 10. 本轮未覆盖与待实测项

- 已做的运行时核验（全部只读，不触碰用户输入设备）：`ps.exe index-status` 与 `ps.exe roots` 对运行中的 `personal-searchd` 取样，确认三根并存、#3 与 #4 嵌套重叠、`paused=false pending=0 heavy=0 object_docs=695 content_docs=17`。
- 未做 daemon 重启实验（P0-03 目前靠唯一构造点与无写入点的静态证明）；建议补 `_tmp/tests/gui-native/settings-persistence/<run-id>` 下的重启回归，不落系统 TEMP（AGENTS §15）。
- 未运行 `LogicProbe` / `ShellProbe` 复测（基线取 CR-16、CR-17 的既有结果）。P0-02 的接线若要补齐，需同步新增 `HistoryStore` 的生产路径集成测试，不能只依赖既有的纯逻辑断言（AGENTS §11 要求真实组件）。
- 未审计多语言与右至左文案（authority §8 i18n 项），设置页当前为硬编码中文单语言。
- 未审计 Onboarding 之外的辅助功能项（UIA 可读名称在结果列表侧已有部分覆盖，设置页本轮未逐项核验）。
- 本节所列「待实测」之后的运行时实测结果与新增缺陷（含一个已修复的 P0 空转缺陷）见 §11。
- §3 的勾稽总表按 GUI 面板组织；§12 另按**持久层**做全量穷尽清点（TOML 25 键 / EngineState 2 键 / `gui.*` 18 键 / env 41 个字面量），并给出用例反查与本轮新增的 P1-06…P1-08、P2-09…P2-14。

## 11. 运行时实测补充（同日追加，代码基线 `20a72f2` + 本轮 GUI 修复）

方法：只读实跑（`ps.exe` 走真实 IPC、`Get-Counter`、`_tmp/scripts/thread_census.ps1`、`_tmp/scripts/req_cost.py`），GUI 只在虚拟桌面上起停，不使用物理键鼠。新增 **P0 ×1（本轮已修复）、P1 ×4、P2 ×2**，均为「声明的功能 ↔ 实际行为」不勾稽，因此并入本审计而不是另立报告。

### F1（P0，已修复）无人交互时后台空转：StatusWorker 自激轮询

- 现象：`personal-indexd` 恒定 99.3% 单核、3 479 read ops/s、5.5–6.6 MB/s，RSS 15 分钟由 75 MB 涨到 500 MB；GUI 进程自身 57–61% CPU；`personal-queryd` 0%。
- 根因：`apps/ps-gui-native/MainWindow.cpp:4947` 的 `DrainControlQueues` 结尾**无条件** `PostToUi([this]{ RefreshStatus(); })`，而 `RefreshStatus()` 递增的 `statusGeneration` 正是同一个 worker 的等待谓词（`MainWindow.cpp:5131`、`5167`、`5189`、`5200`）。每一次 pass 都为下一次 pass 排定唤醒 ⇒ 谓词恒真，管道满速轮询 `GetIndexStatus`，且窗口隐藏时同样成立。
- 传播路径：GUI → queryd `forward_to`（`apps/ps-queryd/src/main.rs:245`，每请求新建一条命名管道连接，`crates/ps-ipc/src/server.rs:253` 每连接一次 `thread::spawn`）→ indexd `index_status` → `durable_heavy_pending()` 全 keyspace 扫描（`crates/ps-engine/src/lib.rs:8091`）。
- 速率更正：先前记录的「7 req/s」是线程普查被 TID 复用低估的假象。按权威口径重算：3 479 read ops/s ÷ 21 reads/request ≈ **165 req/s**，单请求 8.3 ms CPU ⇒ 与 99% 吻合。
- 定位链（可复现）：indexd 单起 = 0% → 加 queryd = 99% → queryd 改假 endpoint = indexd 回 0% ⇒ 流量由 queryd 转发；再由进程表发现遗留测试 GUI（`OmniRepereW`，累计 3 426 s CPU）是唯一发起方。
- 修复：只在真正 drain 到取消 / 暂停 / 恢复时才补一次状态刷新（`MainWindow.cpp:4947` 起，改为 `if (!cancels.empty() || !controls.empty())`），并把不变量写进注释。
- 验证（重建后，虚拟桌面 launch + hide，与出故障时同一条件）：indexd **0.5–1.0%**、queryd **0.0%**、GUI **0.0–0.5%**、indexd 11.9 read ops/s、Handle Count 435 恒定、RSS 76 MB 不涨。逐行审计记录：`_tmp/audit/ps-gui-native/20261020-0515.md`。
- 顺带修复（P2）：`ps.exe roots set N <true|false>` 之前把布尔值当可选 flag，`roots set N false` 也返回启用；已改 `BoolishValueParser` + `ArgAction::Set`（`apps/ps-cli/src/main.rs:329`），补回归测试 `roots_set_takes_an_explicit_boolean_and_rejects_omission`。此前的「根已禁用但仍在跑」误判即来自这个缺陷。
- 遗留（P2）：单次 `index-status` 仍要 8.3 ms CPU / 21 reads / 35 KB（全 keyspace 扫描）。事件驱动轮询下可接受；**在做状态推送或高频轮询之前必须先缓存该值**。

### F2（P1）每张新图片被语义嵌入两次

- 证据：`_tmp/gui-smoke/data/image-vectors.bin` 812 行 vs 672 唯一 object id；唯一入队点 `crates/ps-engine/src/indexer.rs:2409`，重车道没有 (id, epoch) 幂等。
- 影响：CLIP vision tower（351 MB）前向次数翻倍 ⇒ 索引耗时与向量库体积直接翻倍，正是「索引时间/效率」目标的反向。修复需与 generation header 持久化同批（CR-21 范围），并配套 `legacy_zero_generation_header_still_opens_and_refreshes` 兼容测试。

### F3（P1）查询平面禁用查询缓存的理由已失效

- 现状：`crates/ps-engine/src/lib.rs:2239` 对查询镜像使用 `QueryCache::disabled()`，注释理由是「镜像的 generation 观察不到跨进程提交（附录 A.3.1）」。
- 反证：只读镜像 `TantivyBackend` 每次检索前 `reload_reader()`（`crates/ps-search/src/tantivy_backend.rs:1587/1620/1633/1756`），并有 `live_read_only_mirror_advances_generation_on_reload` 测试覆盖 ⇒ generation 能观察跨进程提交。缓存签名已是四元组（object / content / BGE epoch / CLIP image epoch，`crates/ps-engine/src/query_cache.rs:15-19`），且 generation 进程内单调 ⇒ 打开缓存最坏只是多一次 miss，不可能返回过期命中。
- 影响：GUI「删一个字再打回来」这类重复查询每次仍付全量 ~170 ms。属性能预算问题，不改语义。

### F4（P1）语义腿是固定成本 ~170 ms，与召回无关

- 实测：`benchmark "鸟"` p50 **175.7 ms** / `benchmark "zzzqqqxx"` p50 **163.8 ms**（无意义查询几乎同价 ⇒ 成本是固定推理而非召回）；同一批 8 次查询在 queryd 侧消耗 1 500 ms CPU（187 ms/query）、8.2 MiB、1 943 read ops/s。
- 已有正确设计：GUI 只在 settle 之后跑语义腿（`QuerySettleDelayMs = 260`，`MainWindow.cpp:1171`），词法批不被阻塞。但「缓存关闭 + 每请求固定推理」叠加，就是 quick search 卡顿的直接来源。
- 建议（需裁决，属性能预算不改外观）：查询平面启用缓存，并对语义腿结果按 (text, model epoch) 记忆一次。

### F5（P1）语义置信度阈值过松，垃圾查询仍返回 20 条

- `clip_min_similarity` 默认 0.12（`crates/ps-config/src/lib.rs:154`）**确实接进了查询路径**（`crates/ps-engine/src/lib.rs:2687/2713` 的 `retain`），不是未接线；问题是 CLIP 中英文短句与照片的余弦本身多落在 0.1–0.2，`search "zzzqqqxx" --top-k 8` 实测仍返回 8 条 `[语义相关]`（照片与 settings 条目混排）。
- 勾稽结论：这与 §3.3 的 P0-01 相互咬合——GUI 只有查询侧开关，用户既不能调阈值也不能关掉索引侧，只能在结果里看到无根据的「语义相关」。建议按 0.25 起重新校准默认值，或把置信度分级显示出来（属权威文档 §9 结果行语义，需 CR 行）。

### F6（P2）常驻内存画像（修复后）

- `personal-searchd` 7.7 MB / `personal-indexd` 75.8 MB / `personal-queryd` 606 MB。queryd 的 606 MB 主要是模型常驻（CLIP text tower 540 MB + vision tower 351 MB 按需 + BGE），而 `MAX_RESIDENT_BYTES = 256 MiB` 只约束 FlatStore。应把模型驻留预算声明为 config-only（并入 §7）。

### 当前实测快照

- `index-status`：`paused=false object_docs=718 content_docs=17 pending=0 heavy=0`，`generations object=840 content=66`，`lanes l2=false l2_clip=true frames=true asr=600s concepts=true`；三根 `#1 files=18`、`#3 files=687`、`#4 files=135`，均 `↻no 🤖up offline=no`（#3/#4 嵌套重复索引 = P1-04 仍未修）。
- 更正：先前「每个转发请求 ~150 ms CPU / ~800 KB」的估计作废（受 TID 复用影响的线程普查误导）。可信口径 = `thread_census.ps1` 的 `process_cpu_delta_ms` + `req_cost.py` 的单请求实测。
- 仍未做：daemon 重启实验（P0-03）、`LogicProbe`/`ShellProbe` 复测、视频轨 `Z:\Library\电影3\` 与音频轨 `y:\data1\complete\music\`、P0-02 历史生产者。

## 12. 全量设置项穷尽勾稽（closed-world inventory）

§3 按 GUI 面板组织，容易被「面板里没有的项」漏掉。本节改为按**持久层**穷尽清点，并给出用例反查，用来回答「所有设置项是否与声明的功能、用例相互勾稽」。

### 12.1 清点方法与完整性判据

设置面一共四个持久层，逐项清点而非抽样：

| 持久层 | 数量 | 清点方式 | 写入者 | 读取者 |
|---|---:|---|---|---|
| TOML（`ps-config`） | 25 键 | `crates/ps-config/src/lib.rs` 内 `Config` / `IndexConfig` / `SearchConfig` 字段全集（含后加的 `index.priority`）；`deny_unknown_fields` ⇒ 拼错的键硬失败 | 人工编辑 TOML | 三个 daemon 各自 `Config::load` |
| EngineState 策略键 | 2（`policy/include_hidden`、`policy/index_mode`） | `crates/ps-engine/src/state.rs:23-24` 常量全集 | `set_include_hidden`、`set_index_mode` | 引擎启动装配 |
| SQLite `gui.*` 偏好 | 18 键 | `apps/ps-gui-native` 全项目 `"gui.*"` 字面量枚举 | SettingsWindow 17 键（含 `gui.history_records` 的判空与删除）+ MainWindow 仅 `gui.preview` | MainWindow（15 键）、SettingsWindow（17 键） |
| 环境变量杠杆 | 41 个字面量（产品面 16） | `apps`+`crates` 的 `"PS_*"` 字面量枚举 + GUI 侧 `PS_GUI_ENDPOINT` | 启动脚本 / 人工 | 引擎与 GUI 门控 |

双向闭环核对（本轮实测计数，不是引用旧结论）：

- XAML `SettingsWindow.xaml` 共 **42** 个 `x:Name` 控件，在 `SettingsWindow.cpp` 中 **全部** 有引用 —— **0 个死控件**。
- 18 个 `gui.*` 键中，除 `gui.preview`（运行态，MainWindow 自写自读，符合 authority 7A.1 前端无状态例外的既定裁量）与 `gui.history_records`（无生产者，P0-02）外，均具备「控件 ↔ 键 ↔ 消费者」三段闭环。
- 反向：MainWindow 读的 15 个键（14 个与设置页共享 + 自持的 `gui.preview`）全部有写入者，不存在「读了没人写」的孤儿键。

### 12.2 TOML 25 键逐项

拓扑（2 键）：

| 键 | 默认 | 校验 | 装配 → 生效 | GUI | 判定 |
|---|---|---|---|---|---|
| `ipc.endpoint_name` | `personal-searchd.sock` | 非空、≤200 B | `apps/ps-queryd/src/main.rs:65-76` 监听 | 无 | **断裂 → P1-07** |
| `data.data_dir` | `"data"`（**相对**） | 仅「非空」，不绝对化 | `apps/ps-{daemon,indexd,queryd}/src/main.rs` 各自 `Engine::open` 与日志路径 | 无 | **偏差 → P1-08** |

索引调度（8 键）——装配点唯一：`apps/ps-indexd/src/main.rs:55-88 index_service_config()`：

| 键 | 默认 | 钳制 | 生效 | 判定 |
|---|---|---|---|---|
| `index.watch` | `auto` | `auto/native/poll/slow/journal`，非法值**报错** | `WatchMode::{JournalWith,PollWith,PollSlow}` | 一致（config-only 未声明 → P1-06） |
| `poll_interval_secs` | 600 | `[1, 86400]` | 同上三个变体的载荷 | 一致 |
| `queue_cap` | 8192 | `[64, 1048576]` | `IndexServiceConfig.queue_cap` | 一致 |
| `tick_ms` | 200 | `[20, 5000]` | 维护 tick | 一致 |
| `debounce_quiet_ms` | 3000 | `[50, 600000]` | `IndexerConfig.debounce_quiet` | 一致 |
| `debounce_max_ms` | 30000 | `[100, 3600000]` | `IndexerConfig.debounce_max` | 一致 |
| `reconcile_cadence_secs` | 3600 | `[60, 86400]` | `IndexerConfig.reconcile_cadence` | 一致 |
| `priority` | `below_normal` | **不钳制**：只接受 `PROCESS_PRIORITY_TOKENS` 的 background / below_normal / normal / above_normal 四个拼写，其余报错拒绝（`crates/ps-config/src/lib.rs` `parse_index`） | `crates/ps-exec/src/priority.rs` 设定 ingest 进程调度类；实测常驻 `personal-indexd` 的 PriorityClass = BelowNormal | 一致（config-only 未声明 → P1-06） |

分析通道（5 键）——同一装配点，但生效还要过 env 门与 artifact 门（§12.3）：

| 键 | 默认 | 复合规则 | GUI | 判定 |
|---|---|---|---|---|
| `l2` | false | `config ∨ PS_L2=1`，再 `heavy_lanes_enabled()` + VLM artifact | 无 | **偏差 → P0-01 / P2-13** |
| `l2_clip` | false | `config ∨ PS_L2_CLIP=1`，再 CLIP artifact（`model/clip` 两座塔） | 无 | **断裂 → P0-01** |
| `video_frames` | **true** | 直传，另需动态 `ffmpeg` | 无 | **声明存疑 → P2-12** |
| `video_asr_seconds` | **600** | 直传，`[0,3600]`；`speech` 为 None 时零效果 | 无 | **声明存疑 → P2-12** |
| `concepts` | **true** | 直传，写 `concepts.sqlite`；查询侧收益另需 `PS_CONCEPT_BOOST=1` | 无 | **偏差 → P2-11** |

检索排序（10 键）——装配点唯一：`apps/ps-queryd/src/main.rs:57 config.search` → `Engine.ranking`。逐键消费者均已定位：`rrf_k`（`crates/ps-engine/src/lib.rs:3529/3574/3643/3678`）、`vector_min_similarity`（`2747`）、`clip_min_similarity`（`2687/2713`）、`object_name_boost`/`object_path_boost`/`content_name_boost`/`content_ocr_boost`（`3420-3429`）、`and_terms_phrase_boost`/`cjk_bigram_bonus`（`3443/3453` → `crates/ps-search/src/backend.rs:279-280/514-516`）、`fold_fetch_multiplier`（`5715`）。判定：**全部一致、无死键**；钳制区间 `crates/ps-config/src/lib.rs:8-33`；仅缺文档声明（P1-06），其中 `clip_min_similarity=0.12` 过松另列 F5。

### 12.3 「设置打开」不等于「通道运行」：三重门控

每条重通道的实际运行条件是三者合取：

```text
([index] 标志  ∨  PS_* env)  ∧  通道门未关（PS_HEAVY_LANES / PS_OCR / PS_ASR / PS_L1 / PS_L2_CLIP）  ∧  artifact 在场
```

- 第一层：`apps/ps-indexd/src/main.rs:55-88` 的 `l2_enabled()` / `l2_clip_enabled()` 是 **config ∨ env**。
- 第二、三层：`crates/ps-engine/src/lib.rs:1973-2000 model_status()`、`2407 heavy_lanes_enabled()`、`heavy_ocr_artifacts_present()`。

两个读数面**互不相交**：`model_status()` 只报 artifact × env gate，`IndexStatus.lanes` 只报索引侧原子量。 ⇒ 用户与 GUI 无法回答「CLIP 这条通道今天会不会跑」，新增 **P2-13**。

### 12.4 环境变量杠杆全量（并更正 §7）

产品面 16 个：门控 `PS_L1`、`PS_L2`、`PS_L2_CLIP`、`PS_OCR`、`PS_ASR`、`PS_HEAVY_LANES`、`PS_CONCEPT_BOOST`；artifact 目录 `PS_MODEL_DIR`、`PS_L1_MODEL_DIR`、`PS_L2_MODEL_DIR`、`PS_CLIP_MODEL_DIR`、`PS_OCR_MODEL_DIR`、`PS_ASR_DOLPHIN_DIR`；资源 `PS_OCR_THREADS`；进程拓扑 `PS_INDEXD_ENDPOINT`、`PS_GUI_ENDPOINT`。
开发/测试面 25 个：`PS_GUI_*`（9 个 smoke/bin）、`PS_UAT_*`（3）、`PS_WINAPI/PROBE/BENCH/DIAG/USN/IPC_GOLDEN/OCR_DIR/BGE_DIR/ASR_CORRUPT_CHILD/VIDEO_STAGING` 等。
**更正 §7**：原文的 `PS_HEAVY_GATE` 不存在，实际字面量是 `PS_HEAVY_LANES`（常量名才叫 `HEAVY_GATE_ENV`，`crates/ps-engine/src/lib.rs:50`），并漏列 `PS_L1`、`PS_CONCEPT_BOOST` 与整个模型目录族。

### 12.5 本轮新增缺陷

| 编号 | 位置 | 判断 | 影响与修复 |
|---|---|---|---|
| **P1-06** | `documents/**/*.md` 对 24 个 TOML 键与 16 个产品 env 的命中数 = **0**（除本审计自身）；架构 authority §7A.2 声明了 `Config API` 能力域，但 IPC 里没有任何读/写配置的请求（`crates/ps-ipc/src/messages.rs` 只有 `SetIncludeHidden`、`SetExcludeDirs`、`SetIndexMode`、`SetAnalysisLanes`、`Get/Put/DeleteSetting`） | **配置面完全无权威声明** | 「设置项是否与声明一致」目前**不可机械核验**。修复：权威架构文档新增附录「配置契约」，逐键列 `name / 类型 / 默认 / 钳制区间 / 所属平面 / 唯一装配点 / 是否 GUI 可见`，并声明 §7A.2 的 Config API 在本期 = GUI 偏好 + 策略键，TOML 为部署面 |
| **P1-07** | `ipc.endpoint_name` 只决定 queryd 监听（`apps/ps-queryd/src/main.rs:65-76`）；索引面端点来自 `PS_INDEXD_ENDPOINT`（`crates/ps-engine/src/lib.rs:89-96`，**不读 config**）；GUI 拨号来自 `PS_GUI_ENDPOINT`，否则硬编码 `\\.\pipe\personal-searchd.sock`（`apps/ps-gui-native/ipc/SearchClient.cpp:37-42`） | **一处改配置即静默失联** | 操作员按 TOML 改端点后，GUI 继续拨默认管道，只会看到「后台不可用」，诊断面板不解释。修复：GUI 启动时读同一 config 或由 queryd 在 `Capabilities` 里回报端点；诊断面板显示三端点及其来源（config / env / 默认） |
| **P1-08** | `data.data_dir` 默认 `"data"` 是**相对路径**，`parse()` 不做绝对化校验（`crates/ps-config/src/lib.rs:286-292`），且三个 daemon 的测试**断言**该相对默认值（`apps/ps-queryd/src/main.rs:302-322` 等） | **索引落点依赖进程 CWD** | 同一份 TOML 从不同 CWD 启动会让 daemon 各写各的数据目录，queryd 可能对着空的只读镜像应答；也与本轮「索引与临时文件只能落在 `_tmp`」的约束直接冲突（今天只靠启动脚本兜住）。修复：启动即 `canonicalize` 并落日志绝对路径；三进程启动时比对 data_dir 指纹（`data_dir` 内的 instance id），不一致直接拒绝启动 |
| **P2-09** | `SettingsWindow.cpp:834-853 SetAppearance` 写 `gui.theme`/`gui.density` 后直接 `themeIndex = action.themeIndex` 并报「外观已保存」，**没有 `GetSetting` 回读** | 违反 authority §8「结果回读和失败反馈」 | 与同文件其余六个动作（都回读）不一致。修复：写后回读，不一致时报错并回落到后台值 |
| **P2-10** | `SettingsWindow.cpp:725-793 SavePreferences` 写 11 键，但 `preferencesMatch` 只核 10 项，`gui.duplicate_hover_delay` 仅通过 `duplicateHoverExpand` 的布尔被间接核对 | 数值被写而不核 | 后台若把 3000 ms 钳成别的值，UI 仍报「偏好已保存」。修复：把 `*hoverDelayMs == requestedHoverDelay` 纳入判定（预览延迟已有同构写法，见 `786-788` 注释） |
| **P2-11** | `index.concepts` 默认 **true** ⇒ 常态写 `data_dir/concepts.sqlite`；查询侧 `concept_boost_enabled()` 需 `PS_CONCEPT_BOOST=1`，默认关（`crates/ps-engine/src/lib.rs:202-206/3392`） | 设置默认开、收益默认不可见 | 用户付了写放大看不到效果。修复：二者同暴露（GUI 一个开关或诊断一行 `boost=off`），否则把 `concepts` 默认降为 false |
| **P2-12** | `video_frames=true` 需动态 `ffmpeg`；`video_asr_seconds=600` 需 dolphin artifact，本机 `speech: None` | 默认值声明了当前不成立的能力 | 诊断面板把「通道开」显示为「能力有」。修复：`IndexStatus.lanes` 输出 `effective` 与 `requested` 两值（与 P2-13 同批） |
| **P2-13** | §12.3 | 通道有效态无处可读 | 修复：新增 `lane_effective(name) = flag ∧ gate ∧ artifact` 单一投影，`IndexStatus` 与 `ModelStatus` 共用它；GUI 分析通道分组只渲染该投影（P0-01 的 UI 就是它的消费者） |
| **P2-14** | authority §10 声明 GUI `Private Bytes` 常态 ≤40 MB / 上限 ≤80 MB、图片缓存 32/64 MB 等 Gate；设置页与诊断面板无任何对应读数（`SettingsWindow.cpp` 无内存相关输出） | 验收 Gate 不可观察 | 至少诊断面板回显 GUI 进程 WorkingSet/Private Bytes 与当前缓存档位，否则 Gate 只能靠外部测量 |

### 12.6 用例 → 设置反查

| 声明的用例（出处） | 需要的设置 | 现状 | 判定 |
|---|---|---|---|
| 只记得内容/场景也能找回（authority §1:29） | 扫描根、内容/OCR 通道、语义通道 | 根与开关 ✓，OCR 只能靠 env 门，语义索引侧无入口 | **断裂**（P0-01、P1-06） |
| 图片自然语言检索（§5 多模态证据） | `gui.search_semantic` + `[index].l2_clip` + CLIP artifact | 查询侧 ✓，索引侧无 GUI 入口；且 HEIC/DNG/GIF 30.6 % 无法解码 | **断裂**（P0-01 + 解码面） |
| 视频场景与字幕（§5、guide 场景） | `[index].video_frames` + ffmpeg + 字幕轨 | `ps-media/src/subtitle.rs` 有 srt/vtt/ass/ssa 真解析器，但**没有任何设置项与文档声明**指向字幕通道 | **偏差**（P1-06、P2-12） |
| 音频转写（§1、§5） | `[index].video_asr_seconds` + dolphin artifact | 默认 600 s 但 `speech=None` | **声明不成立**（P2-12） |
| 隐私：排除目录 | 排除规则持久化 | 只在进程内存 | **断裂**（P0-03） |
| 隐私：历史可记录可关可清 | `gui.history_*` | 无生产者 | **断裂**（P0-02） |
| 隐藏文件纳入索引 | `policy/include_hidden` | 持久 + 回读 + `mark_needs_reconcile` | 一致 |
| 精确重复 / 近似重复展开（guide 7.3） | hover 展开 + 500–3000 ms 自定义 | 5 档预设；delay 值不回读 | **偏差**（P2-06、P2-10） |
| 全局唤起热键可改（§9） | `gui.hotkey` | 注册 + 校验 + 回读 + 冲突提示 | 一致（默认值待记录 P2-02） |
| 索引节奏可控（guide 10.5） | `IndexModeCombo` → `policy/index_mode` | 持久 + 回读 + governor override | 一致 |
| 资源与延迟预算（§10 Gate） | 无设置项亦无诊断读数 | — | **偏差**（P2-14） |

### 12.7 正向结论（勾稽一致的部分）

- 24 个 TOML 键**全部**有唯一且可指认的消费者链，无死键、无重复来源（唯一例外是 lane 键的 config ∨ env 复合，§12.3）。
- 数值键全部 clamp（区间集中在 `crates/ps-config/src/lib.rs:8-33`），非法值降级为有界默认而非拒绝启动；未知键 `deny_unknown_fields` 硬失败，防止配置漂移静默生效。
- GUI 写侧回读矩阵整体达标：`SetRoot`、`ExcludeRules`、`SaveHotkey`、`SavePreferences`、`SetIndexMode`、`SetIncludeHidden`、`SetHistoryEnabled` 七个动作写后一律重读并不一致即报错，唯二破口是 P2-09、P2-10。
- 42 个设置页控件无一悬空；`gui.terminal` 确有消费者（`MainWindow.cpp:5028-5030 OpenTerminalHere`）。

### 12.8 结论

三者今天**不能**逐键勾稽，根因不是设置写错，而是**声明缺失**：25 键 + 16 个产品 env 在文档里命中 0 次，§7A.2 的 Config API 没有实现面与 schema。因此建议顺序为：先补一次纯文档的「配置契约」附录（P1-06，成本最低且让后续勾稽变成可机械核对），再修两处真行为断裂（P1-07 端点脱钩、P1-08 相对 `data_dir`），其余按 §9 既有顺序推进；P2-09/P2-10 是两处小补丁，可与 P0-03 同批。

## 13. 语义门标定与多模态实测（同日追加，代码基线 `20a72f2`）

### 13.1 标定方法与隔离

- 隔离手段：为标定单独起一个查询平面（`_tmp/gui-smoke/config-calib.toml`，独立 `ipc.endpoint_name = ps-calib.sock`，同一 `data_dir`，只读镜像），逐阈值重启读档。生产 GUI 栈（`personal-searchd/indexd/queryd`）全程不受影响，`_tmp\scripts\calib_host.ps1`、`_tmp\scripts\calib_sweep.ps1` 只按 CommandLine 匹配 `config-calib.toml` 来停自己的进程。
- 语料全部是真实目录：图片根 #3 `E:\Pictures`(687)、#4 上海野生动物园(135)、#17 普吉岛(308)、#18 狗狗(7)；视频根 #20 `Z:\Library\电影3\Paranormal Activity (2007)`（SMB 网络盘）。
- 原始数据：`_tmp/calibration/clip-sweep-20261020-061814.txt`（0.12–0.32 粗扫）、`_tmp/calibration/clip-sweep-20261020-062024.txt`（0.23–0.30 细扫）。
- 判据：`clip_image_search()` 是「按 cosine 降序 → `retain(sim >= floor)`」，所以某个阈值下 CLIP 存活行数**首次归零**就把该查询的 top-1 cosine 夹在一个区间里。9 档阈值 = 10 条查询的 top-1 全部可反推。

### 13.2 P0-04（新，已确认）：CLIP 语义准入门在数学上不成立，`[语义相关]` 是无条件标签

阈值 → CLIP 存活行数（C = 与照片无关的对照查询，G = 真实命中查询；`--top-k 20`）：

| 查询 | 0.12–0.22 | 0.23 | 0.24 | 0.25 | 0.26 | 0.27 | 0.28 | 0.29 | top-1 区间 |
|---|---|---|---|---|---|---|---|---|---|
| C 量子色动力学费曼图 | 20 | 20 | 8 | 6 | 2 | 2 | 0 | 0 | `[0.27, 0.29)` |
| C 如何在Ubuntu上编译Linux内核模块 | 17 | 17 | 13 | 2 | 0 | 0 | 0 | 0 | `[0.24, 0.26)` |
| C zzzqxqv（乱码） | 19 | 19 | 4 | 0 | 0 | 0 | 0 | 0 | `[0.24, 0.26)` |
| C 三角函数的傅里叶级数展开 | 20 | 20 | 6 | 2 | 0 | 0 | 0 | 0 | `[0.24, 0.26)` |
| C 请帮我预订明天的会议室 | 20 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | `[0.23, 0.24)` |
| G 海滩（普吉岛） | 20 | 20 | 20 | 20 | 20 | 19 | 2 | 0 | `[0.27, 0.29)` |
| G 椰子树 | 20 | 20 | 20 | 20 | 20 | 8 | 6 | 4 | `[0.29, 0.30)` |
| G 潜水 | 20 | 20 | 20 | 20 | 6 | 0 | 0 | 0 | `[0.26, 0.27)` |
| G 狗（狗狗相册） | 20 | 13 | 5 | 0 | 0 | 0 | 0 | 0 | `[0.24, 0.26)` |
| G 婚纱照 | 20 | 20 | 5 | 0 | 0 | 0 | 0 | 0 | `[0.24, 0.26)` |

结论（全部由上表直接得出）：

1. **默认值 `clip_min_similarity = 0.12` 是死配置**：0.12 / 0.14 / 0.16 / 0.18 / 0.20 / 0.22 六档的返回集合逐条相同，整个观测分布都在 0.22 之上，该门**一个噪声行都不过滤**。F5 原先的措辞「过松」偏轻，实际是「不生效」。
2. **不存在能同时保精度与召回的绝对阈值**：乱码与物理学术语查询的 top-1（`[0.24,0.29)`）**高于**真实「狗」「婚纱照」的 top-1（`[0.24,0.26)`）。取 0.26 仍漏 2 条噪声且杀掉「狗/婚纱照」全部召回；取 0.24 时 5 条对照查询合计仍返回 31 条 `[语义相关]`。
3. 因此在今天的实现下，**任何查询都会得到 `[语义相关]` 照片**（§11 F5 的对照组实测已复现），与 authority §11.2「语义相关」作为证据种类的语义相冲突，也与 §5 多模态用例的承诺相冲突。P0 定级理由：用户无法从界面上区分「模型真的认出来了」和「模型在瞎猜」，而这条通道正是用户点名的重点能力。
4. 加重症状（同一根因）：融合层只保留 RRF 名次分（`1/(60+rank)`），真实 cosine 在 `semantic_fusion_with_cancel` 里被丢弃，所以界面既看不到置信度也无法按置信度过滤。实测精确短语命中被随机照片压住：查 `"What happened to the little handheld"`，第 1 行是 `E:\Pictures\IMG_20160723_100801039.jpg [语义相关] 0.0164`，第 2 行才是逐字命中的 `Paranormal.Activity.720p.BluRay.x264.YIFY.srt [正文] 0.0164` —— 两侧同为 `1/(60+1)`，平票由 `object_id` 破平。

**需要裁决（建议 CR-28，替代 §11 F5 的「按 0.25 起重新校准」）**——上表证明单纯改数字不能收敛，三个候选：

| 方案 | 做法 | 代价 | 效果预判 |
|---|---|---|---|
| A 空提示基线（推荐） | 模型开启时预嵌一个中性提示（如「一张照片」/空提示）；同一趟扫库同时算 `cos(q,i)` 与 `cos(null,i)`，准入条件改为 `cos(q,i) − cos(null,i) ≥ margin` | 每查询 +1 次文本前向（~2 ms），`ps-vectors` 增加一个多向量扫描 API | 消掉图片侧公共分量，是唯一有机会在「狗」与「量子色动力学」之间分开的手段；margin 仍需在同一语料上标定 |
| B 置信度分级显示 | 保留现门，把真实 cosine 透出到 `MatchEvidence`，界面只在 ≥ 高阈值时显示 `[语义相关]`，中间带显示 `[弱相关]` | 改 IPC 契约 + GUI + golden | 不提升精度，但至少诚实；用户自己判断 |
| C 承认能力边界 | 语义腿只在查询被判定为「视觉描述」时启用，否则不出照片行 | 需要一个查询分类器 | 误分类风险高，不建议 |

无论选哪个，`clip_min_similarity` 的默认值都必须按上表重定为观测分布内的数（建议 0.23–0.24）并在权威文档标注标定语料与日期，否则该键继续是死配置。

### 13.3 P1-09（新）：GUI「图片」tab 承诺 10 个扩展名，后端只索引 3 个

- 前端：`apps/ps-gui-native/insights/TypeFilter.h:57-60` 图片过滤集合 = `png jpg jpeg webp bmp gif svg heic tif tiff`（10 个）。
- 后端：`crates/ps-media/src/photo.rs:883-886 is_photo_ext()` 只认 `jpg | jpeg | png`；调用点 `indexer.rs:1904/2390/3068/3092`、`preview.rs:157`。后果是这些文件既没有 metrics、没有 pHash，也没有 CLIP 向量，选中「图片」后必然「搜不到」。
- 真实库分布（`E:\Pictures` 12 436 个文件 / 87.9 GB）：jpg 6207、**heic 2295**、png 1749、dng 1407（42.6 GB）、mp4 428、mov 248、gif 97、webp 4、bmp 1。今天能进语义面的只有 7 956 张（图片类的 76.8 %）。
- 勾稽判定：**断裂**。要么前端过滤集合收到与后端一致（3 个），要么后端扩到与前端声明一致；两者都必须写进权威文档，不能各说各话。

### 13.4 P1-10（新）：视频关键帧不进 CLIP 向量库 ⇒ 视频自然语言场景检索未接线

- `embed_photo_clip()` 唯一调用点在照片摄入路径（`crates/ps-engine/src/indexer.rs:2453`）；视频路径 `video_keyframe_sample()`（`indexer.rs:3503-3520`）只做关键帧 pHash（`video-similar`）与可选 concept/caption（需 L1/VLM，默认关），**从不调 CLIP 视觉塔**。
- 实测印证：索引该影片时 `image-vectors.bin` 只 +1 行，而那 1 行来自同目录的 `WWW.YIFY-TORRENTS.COM.jpg` 封面；mp4 本身 0 行。
- 结果：视频只能靠**字幕/ASR 文本**被召回，authority §5「视频场景」承诺的画面级自然语言检索今天做不到；且 GUI 没有任何设置项或诊断行说明这件事。
- 顺带记录（不是缺陷）：非照片文件的正文**故意**不产 BGE 文本向量（`indexer.rs:3012-3015` 注释 + 2026-09-13 用户裁决：full-file 索引经济性另算），所以 `vectors.bin` 自进程启动后不再增长是设计行为，正文的语义面本来就由词法平面承担。写在这里是为了防止后来者误判成断线。

### 13.5 决策记录 D-1：HEIC 不能走 ffmpeg（NO-GO）

- ffmpeg master `N-127696`（`_tmp/extracted/_ff/.../ffmpeg.exe`）对 HEIC 返回 0，但 Apple HEIC 是 **HEVC tile grid**：`ffprobe` 报 `Stream group #0:0 Tile Grid hevc 4032x3024` + 独立 320×240 缩略图，ffmpeg 不组装 grid。`-map 0:v -frames:v 1` 产出 **48 个 512×512 碎片 + 1 张缩略图**；默认映射给的是缩略图。
- 抽样 500 个真实 HEIC：**495 个含 `dimg`（grid）**，0 个单 ispe。⇒ 任何基于 ffmpeg 的 HEIC 解码都会把**图片碎片**塞进语义索引，污染向量库。判定 NO-GO，不做。
- 正解需裁决：WinRT `Windows.Graphics.Imaging.BitmapDecoder`（`cfg(windows)`，需 HEIF/HEVC 扩展，`windows` crate，异步）／libheif／或在权威文档明确 HEIC 不在支持范围（配合 §13.3 一起收口）。

### 13.6 性能与资源实测（用户口径：CPU、索引时间、效率）

| 场景 | 墙钟 | CPU | RSS | 产物 |
|---|---|---|---|---|
| 图片语义索引 315 张（普吉岛 308 + 狗狗 7，本机盘） | ≈ 4 min | 恰好 1.00 core，≈ 800 ms CPU/张，1.25 张/s | indexd ≈ 1.0 GB | `image-vectors.bin` +288 行（2 048 B/行），`object_docs 718→1033` |
| 视频（550 MB 720p mp4 + 1 286 cue srt，SMB 网络盘） | < 10 s | ≈ 3.3 s | 不涨（重车道单线程） | `content_docs +1 128`、timeline sidecar 43 KB、8 关键帧 pHash |
| 语义查询（BGE + CLIP 双塔） | 81–134 ms | ≈ 187 ms/查询（queryd） | queryd 606 MB | 见 §11 F3/F4 |
| 自然语言图片查询正确率（本轮 6 条） | 81–134 ms | — | — | 海滩/椰子树/潜水/狗/婚纱照/鸟 **全部命中** |

- 视频外推：`Z:\Library\电影3` 214 目录 / 2 988 文件 / 1 337 GB，按 3.3 s CPU/部（有字幕的 89/214）折算 ≈ **1.1 CPU·h**；无字幕的只剩关键帧 pHash（ffmpeg seek 8 帧，成本更低）。结论：视频侧瓶颈不在算力，在**画面语义没接线**（§13.4）。
- 图片外推：87.9 GB 图库按 1.25 张/s 需 ≈ 2.8 h 单线程（dng 已排除）。重车道是单 `ps-heavy-worker` 线程（`crates/ps-engine/src/lib.rs:1869-1885`），提高并发前 CPU 上限就是 1 core——这是「CPU 可控」的正面证据，也是全库首建耗时的下界。

### 13.7 字幕轨实测（正面结论）

- 逐字引用 `"giant-ass camera"`、`"What happened to the little handheld"` 都能命中，且 **srt 与 mp4 各出一行**——字幕文本按 `parent` 折叠到了视频对象上，「搜一句台词找到电影」这条用例是真的通。
- 一份 85 KB / 1 286 cue 的 srt 产生 1 128 个 content doc（≈ 每 cue 一篇）。全库外推 2 988 部 × 平均 cue 数会主导 content 索引体积，建议在裁决字幕通道（§12.6 已列为 P1-06 缺声明）时一并裁决 chunk 粒度。

### 13.8 §10 未覆盖项状态更新

- 视频轨 `Z:\Library\电影3`：**已做**（1 部有界实跑，见 §13.6/§13.7）。
- 音频轨 `y:\data1\complete\music`：**未做**——本机无 dolphin ASR artifact（`speech: None`），跑了也只能验证 VAD。要测需先按 hf-mirror 下模型。
- daemon 重启实验（P0-03）：**仍未做**。CLI 没有暴露排除规则入口（`apps/ps-cli` 里 `exclude` 命中 0），必须先经 GUI 设置才能构造规则，属 GUI 自动化范围，与本轮「不动用户输入设备」的约束冲突。
- `LogicProbe` / `ShellProbe` 复测：未做。
- 计数更正（§2）：**P0 3 → 4**（新增 P0-04），**P1 8 → 10**（新增 P1-09 图片扩展名、P1-10 视频关键帧）。§9 修复顺序第 1 位改为 P0-04（含 CR-28 裁决），P0-01 紧随其后。
