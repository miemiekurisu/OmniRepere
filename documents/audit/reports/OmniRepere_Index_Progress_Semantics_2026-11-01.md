# OmniRepere 索引进度语义审计：设置页"进度 100%"为何不等于索引完成

**日期**：2026-11-01（CST）
**类型**：缺陷记录 + 设计建议（**不含任何代码修改**）
**状态**：已记录，未修复。按用户 2026-11-01 指令，本轮不改代码，将来统一修改。
**关联**：`documents/audit/KNOWN_ISSUES.md` → KI-2026-11-01-01（本文主题）、KI-2026-11-01-02（backlog 不可观测）
**实测现场**：staging 实例 `_tmp/staging/OmniRepere/Release/`，索引正在运行，未暂停、未重启、未停止。

> 本报告只记录问题与建议。本轮**未修改任何 production code**，未重启、暂停或停止任何进程，未运行 `cargo build` / `cargo test`。

---

## 0. 结论摘要

| 问题 | 结论 | 依据 |
|---|---|---|
| 索引是否已结束 | **否** | `content_docs` 持续增长；`doctor` 报 `heavy-pending`；日志仍在刷 heavy 车道 |
| 设置页"进度 100%"是否正确 | **数值计算正确，语义错误** | 15,522 + 136 = 15,658 = expected，比例恰为 1.0；但分母只是文件普查数量 |
| "进度 100%"是否等于完成 | **否** | 同一行同时显示"重型任务 4,097"；且不显示"已完成" |
| "已完成"标记是否正确抑制 | **是** | `heavyPending != 0` 时不会追加"已完成" |
| heavy 剩余量是否可精确获知 | **否** | `durable_heavy_pending()` 截断在 4,097 |
| 是否需要改代码 | **需要，但延后** | 用户明确要求本轮只记录 |

一句话：**设置页的百分比是"文件普查完成度"，而用户读到的语义是"索引进度"。两者不是一回事，100% 也不代表 heavy 深度分析结束。**

---

## 1. 实测现场（2026-11-01 10:26–10:39 CST）

### 1.1 端点读数（`ps index-status`，只读）

| CST 时刻 | object_docs | content_docs | pending | heavy | object_gen | content_gen |
|---|---:|---:|---:|---:|---:|---:|
| 10:26:24 | 15,524 | 83,880 | 0 | 4,097 | 5,651 | 5,638 |
| 10:35:48 | 15,524 | 84,268 | 0 | 4,097 | 5,691 | 5,678 |
| 10:39:19 | 15,524 | 84,423 | 0 | 4,097 | 5,712 | 5,699 |
| 10:47:01 | 15,524 | 84,766 | 0 | 4,097 | 5,765 | 5,752 |

`scan` 行在三次读数中完全一致：

```text
scan expected_total=15658 skipped_total=136 (roots may nest)
#6 ↻no  🤖up files=15522 expected=15658 skipped=136 denied=0 hashes=15412c/0r offline=no path=Z:\Library\电影\Other\zhcn
```

### 1.2 content_docs 增速（关键证据：仍未收敛）

| 窗口（CST） | 增量 docs | 时长 | 速率 |
|---|---:|---:|---:|
| 10:07:33 → 10:12:37 | +291 | 304 s | 57.4 /min |
| 10:12:37 → 10:23:02 | +521 | 625 s | 50.0 /min |
| 10:23:02 → 10:26:24 | +89 | 202 s | 26.4 /min |
| 10:26:24 → 10:35:48 | +388 | 564 s | 41.3 /min |
| 10:35:48 → 10:39:19 | +155 | 211 s | 44.1 /min |
| **10:12:37 → 10:39:19** | **+1,153** | **1,602 s** | **43.2 /min** |

`object_docs` 自 09:15 起恒为 15,524，说明增长完全来自 heavy fan-out（图片/视频关键帧派生的文档），不是文件普查。

### 1.3 车道仍在活动（`indexd.log` 尾部）

10:35:38–10:35:48 CST（UTC 02:35:38–02:35:48）连续出现：

```text
phase="lane.vlm" object_id=1893480362380283031 micros=2040016
phase="lane.photo_pipeline" object_id=1893480362380283031 micros=2164122
phase="lane.picodet" object_id=1893480362380283031 micros=122169
phase="lane.bge" object_id=1893480362380283031 micros=91585
phase="heavy.video" object_id=1893480362380283031 micros=19900871
```

日志窗口统计（10:10:53 → 10:37:18 CST，1,585 s，3,415 行 INFO，WARN=0 / ERROR=0）：

| phase | 事件数 |
|---|---:|
| lane.picodet | 508 |
| lane.vlm | 507 |
| lane.photo_pipeline | 507 |
| lane.bge | 129 |
| heavy.photo | 77 |
| lane.clip | 76 |
| lane.ocr | 76 |
| light.build_docs | 76 |
| light.identity | 76 |
| heavy.video | 54 |
| light.reconcile | 1 |

补充观察（不是缺陷，但有助于理解工作量结构）：photo_pipeline 共 507 次、只覆盖 130 个唯一对象，其中 53 个对象各 8 次、76 个对象 1 次 —— 与"视频按关键帧做多轮图片流水线"一致。

### 1.4 进程资源（10:39:19 CST）

| 进程 | PID | Private MB | Working Set MB |
|---|---:|---:|---:|
| personal-indexd | 71860 | 1,869.1 | 621.9 |
| llama-server | 71188 | 1,299.9 | 861.5 |
| OmniRepere (GUI) | 105340 | 160.0 | 110.8 |
| personal-queryd | 103840 | 88.2 | 66.1 |
| personal-searchd | 11456 | 2.2 | 21.6 |
| **合计 Private** | | **3,396.2 MB** | |

单位换算：3,396.2 MB ≈ **3.40 GB（十进制）** ≈ **3.32 GiB**。此前报告中 "3.39 GB" 与 "3.32 GB" 属同数值在不同单位下的混用，见 §9.2。

### 1.5 用户复核与最新读数（2026-11-01 11:19–11:23 CST）

| CST 时刻 | object_docs | content_docs | pending | heavy | content_gen |
|---|---:|---:|---:|---:|---:|
| 11:19:09 | 15,524 | 86,575 | 0 | 4,097 | 5,926 |
| 11:22:41 | 15,524 | 86,739 | 0 | 4,097 | 5,947 |
| 11:23:17 | 15,524 | 86,823 | 0 | 4,097 | 5,957 |

- 11:19:09 → 11:23:17：`content_docs` **+248 / 248 s ≈ 60.0 docs/min**（单窗口读数，仅用于证明"仍在运行"，不作为正式速率基线）。
- 同一时刻 `doctor` 仍输出 `doctor warn heavy-pending`；`scan` 行仍是 `files=15522 expected=15658 skipped=136`，与 10:39 完全一致。
- 结论：索引**未结束**；设置页"进度 100%"在 11:23 仍可复现。KI-2026-11-01-01 不是历史偶发现象。

**用户指令（2026-11-01 11:23 CST，要点）**

1. 索引未结束时，设置里显示"进度 100%"，这个进度的口径存在问题。
2. 可选方向：**剥离各阶段进度**，而不是只修一个总百分比。
3. **现在不要改**；记录到问题日志与独立报告，将来统一改。

记录位置：`documents/audit/KNOWN_ISSUES.md` → KI-2026-11-01-01（新增"用户复核"段）；本报告 §6 为分阶段进度设计稿，§7 为验收标准，§6.5 为两条修复路线对比。

---

## 2. 进度数值的完整计算链路（逐段引用）

### 2.1 分母来源：后端完整普查

`crates/ps-engine/src/indexer.rs:1201-1234`：

```rust
let mut expected_files: u64 = 0;
let mut skipped_files: u64 = 0;
...
match ps_fs::scan_tree(&self.root_path, &scan_limits, &mut visitor) {
    Ok(summary) => {
        scan_ok = true;
        truncated = summary.truncated;
        permission_denied = summary.permission_denied;
        expected_files = summary.files_visited.saturating_add(summary.files_skipped);
        skipped_files = summary.files_skipped;
```

注释（1204-1205）已明确：这是"完整扫描的分母"，截断/拒绝访问/根不可达时保持 0。

写入原子字段：`indexer.rs:1359-1360` 与 `:1376-1377`。

增量扫描的口径（`indexer.rs:1495-1511`）：

```rust
self.indexed_files.store(current.saturating_add(new_files).saturating_sub(remove_count), Ordering::Relaxed);
// Keep the census denominator at least as large as the tracked set ...
// Never shrink it here: only a fresh complete scan may lower the denominator.
let expected_now = self.expected_files.load(Ordering::Relaxed);
if expected_now < indexed_new { self.expected_files.store(indexed_new, Ordering::Relaxed); }
```

即：`expected_files` 只增不减，增量扫描不会让分母变小。

### 2.2 IPC 字段

`crates/ps-ipc/src/messages.rs`：

- `RootStatus`：`indexed_files`、`expected_files`、`skipped_files`、`permission_denied_skipped`、`offline`、`watcher_alive`
- `IndexStatus`：`object_docs`、`content_docs`、`pending_changes`、`heavy_pending`、`object_generation`、`content_generation`、`paused`、各 lane 状态

**结论：IPC 里根本没有"heavy 已完成 / heavy 总数"字段。**

### 2.3 前端按 root 去重汇总

`apps/ps-gui-native/SettingsWindow.cpp:564-592`：

```cpp
snapshot.indexedFiles  = insights::SumUniqueRootCounts(rootPaths, rootIndexed);
snapshot.expectedFiles = insights::SumUniqueRootCounts(rootPaths, rootExpected);
snapshot.skippedFiles  = insights::SumUniqueRootCounts(rootPaths, rootSkipped);
snapshot.pendingChanges = index.pendingChanges;
snapshot.heavyPending   = index.heavyPending;
```

注释（581-585）说明：嵌套 root 会被后端走两遍，因此必须按去重后的 root 集合聚合，否则总和会超过磁盘真实文件数。

### 2.4 百分比与文案

`apps/ps-gui-native/insights/ServiceStatusLine.h:39-51`：

```cpp
inline unsigned long long ProgressPercent(std::uint64_t indexed, std::uint64_t total)
{
    if (total == 0 || indexed >= total) { return 100; }
    ...
}
```

`ServiceStatusLine.h:58-115`：

```cpp
const std::uint64_t completed = SaturatingAdd(indexed, skippedFiles);
...
const std::uint64_t counted = completed < expectedFiles ? completed : expectedFiles;
progress += L" · 进度 " + std::to_wstring(ProgressPercent(counted, expectedFiles)) + L"%";
if (pendingChanges > 0) { progress += L" · 待处理 " + CountText(pendingChanges); }
if (heavyPending > 0)  { progress += L" · 重型任务 " + CountText(heavyPending); }
if (completed >= expectedFiles && pendingChanges == 0 && heavyPending == 0) {
    progress += L" · 已完成";
}
```

### 2.5 用实测数值走一遍

```text
completed  = 15,522 + 136 = 15,658
expected   = 15,658
counted    = min(15,658, 15,658) = 15,658
percent    = 100            (15,658 >= 15,658 → 提前返回 100)
heavyPending = 4,097 > 0   → 追加"重型任务 4,097"，抑制"已完成"
```

因此 UI 实际渲染为：

```text
共 15,658 个文件 · 已索引 15,522 · 跳过 136 · 进度 100% · 重型任务 4,097
```

---

## 3. 为什么"100%"不等于"完成"：三个独立原因

### 3.1 分母是"文件数"，不是"工作量"

- 分母 = 文件普查结果（15,658 个文件）。
- 一个视频文件在 heavy 阶段会展开为多轮关键帧工作（实测同一对象 8 次 photo_pipeline），一个图片对象也可能产生多条文档。
- 所以"文件数到达分母"只意味着"每个文件都被认领过一次"，不意味着"每个文件的分析工作都做完"。

### 3.2 heavy 深度被截断，无法参与百分比

- `HEAVY_QUEUE_CAP = 4096`（`crates/ps-engine/src/lib.rs:47`）。
- `durable_heavy_pending()` 用 `max_items = HEAVY_QUEUE_CAP + 1`（`lib.rs:10559`）扫描，返回的 `count` 最多 4,097（`lib.rs:10568-10575`）。
- 语义是"真实剩余 ≥ 4096，深度未知"，**不是精确值**。
- `refill_heavy_backlog()` 仅在 `queue.is_empty() && in_flight_len() == 0` 时补货（`lib.rs:10586-10595`），4,096 是装载窗口而非总量。

因此即便想算 heavy 百分比，当前 API 也给不出分母。

### 3.3 "已完成"判定有三条件，但百分比只看一条

- 百分比：`completed >= expectedFiles` 即 100%。
- "已完成"：`completed >= expectedFiles && pendingChanges == 0 && heavyPending == 0`。

这是一个**有意为之**的设计（`LogicProbe` 已固化），但它导致 UI 出现"100% + 重型任务 4,097"这种对普通用户自相矛盾的组合。
---

## 4. 现有 UI 行为已被测试固化（修改时必须同步改测试）

`apps/ps-gui-native/tests/LogicProbe.cpp:443-483`（摘要）：

| 断言标签 | 输入 | 期望输出 |
|---|---|---|
| `statusline.no_census_scanning` | 12/0/0 | "已索引 12 · 正在扫描" |
| `statusline.complete_census` | 717/725/8, pending 0, heavy 0 | "共 725 个文件 · 已索引 717 · 跳过 8 · 进度 100% · 已完成" |
| `statusline_in_progress_with_queues` | 500/1000/0, pending 12, heavy 3 | "… · 进度 50% · 待处理 12 · 重型任务 3" |
| `statusline_skips_count_as_completed` | 800/1000/300 | "… · 进度 100% · 已完成" |
| `statusline_u64_max_does_not_wrap` | u64::MAX ×3 | "… · 进度 100% · 已完成" |
| `statusline_pending_blocks_complete_badge` | 725/725/0, pending 4 | "… · 进度 100% · 待处理 4" |
| `statusline_heavy_blocks_complete_badge` | 725/725/0, pending 0, heavy 2 | "… · 进度 100% · 重型任务 2" |

要点：

- 最后两条断言**明确把"100% + 重型任务 2"定义为正确输出**。所以这不是回归缺陷，而是设计口径问题。
- 将来修改口径时，这两条断言必须同步改写，否则测试会"保护"旧语义。
- 第一部分（disconnected / counts unavailable / 无普查"正在扫描"）行为是正确的，应保留。

---

## 5. 影响评估

### 5.1 用户视角

- 100% 被读成"索引已结束"，从而误判可以开始正式使用、做性能对比或删除中间状态。
- "进度 100% · 重型任务 4,097" 在同一条状态行里自相矛盾，降低整体可信度。
- 没有阶段 ETA，无法判断还要 20 分钟还是 20 小时。

### 5.2 开发/测试视角

- 无法通过 UI 判断 heavy 是否收敛，只能靠 `doctor` 的 `heavy-pending` 告警与日志尾部推断。
- 性能测试的"索引完成"判定只能外部脚本实现（`index-status` + 日志静默），无法内建。
- 缺字段导致任何 ETA 都只能靠 docs 增速间接推算，误差 ±25%。

---

## 6. 分阶段进度模型建议（设计稿，本轮不实施）

### 6.1 阶段划分

| 阶段 | 含义 | 可用数据 | 完成条件 |
|---|---|---|---|
| S0 普查 | 遍历文件系统，建立文件身份 | `files` / `expected` / `skipped` | `files + skipped >= expected` |
| S1 light | 元数据、OCR（light 部分）、基础文档 | `object_docs`、`light.build_docs` | 所有文件产出对象文档 |
| S2 heavy fan-out | 图片/视频关键帧展开、VLM、Picodet、CLIP、ASR | 当前只有 4,097 哨兵 | heavy 剩余 == 0 且 in-flight == 0 |
| S3 收敛 | 段合并、reconcile、索引落盘 | `*_generation` 稳定、merge 日志静默 | 无 pending、无 in-flight、无 merge |

### 6.2 需要的字段（IPC 层）

```text
heavy_total_units: u64          // durable 队列总工作量（入队时 +1 持久计数）
heavy_done_units: u64           // 完成时 +1
heavy_in_flight: u64            // 已取出未完成
heavy_remaining: u64            // total - done - in_flight
heavy_last_activity_ms: u64     // 最近一次 heavy 完成时间
stage: enum { Census, LightDocs, HeavyFanout, Converge, Idle }
stage_percent: u8               // 各阶段独立百分比
eta_seconds_est: Option<u64>    // 用最近 N 分钟的完成速率推算，标注"估算"
```

### 6.3 关键实现约束

- **不要**用 `scan_range(cap + 1)` 当作计数（这是当前 4,097 的来源）。
- 计数必须是持久化且可恢复的：崩溃重启后按 durable 行重算一次，允许 ±in-flight 的误差。
- 计数器本身要有上界（AGENTS.md 要求 bounded）：用 `u64` + `saturating_*`，不要用无界集合。
- 状态行不得出现"100% + 未完成工作"的组合：百分比至少要在最慢阶段（S2）收敛后才允许 100%。
- ETA 必须标注为估算，并在速率波动时给出区间而非单点。

### 6.4 UI 文案建议

```text
普查 15,658/15,658 · 深度分析 已完成 9,412 / 剩余 ≥4,096 · 速率 43 docs/min · 预计 18–24 h（估算）
```

未收敛时不要出现"进度 100%"字样；收敛后显示"已完成 · 索引空闲"。

### 6.5 两条修复路线对比（将来择一或组合）

| 路线 | 做法 | 改动面 | 前置依赖 | 风险 |
|---|---|---|---|---|
| A 口径修正（最小改动） | 保留单一百分比，把 heavy 工作量并入分子/分母；未收敛时封顶 99% | `ServiceStatusLine.h`、`SettingsWindow.cpp` | 需要 heavy 真实总量 | heavy 总工作量难精确预估，百分比可能长期停滞 |
| B 阶段剥离（用户倾向） | 按 §6.1 输出 S0/S1/S2/S3 独立进度与阶段枚举；全局不显示 100%，直到 `Idle` | IPC 字段 + UI 布局 + 已固化测试断言 | **必须先修 KI-2026-11-01-02**（4,097 截断） | 字段增多；需要持久化计数与崩溃恢复口径 |

结论：路线 B 更符合"不把 100% 误读为完成"的目标，但它依赖 heavy 真实剩余量可观测。若 KI-2026-11-01-02 不同步修复，S2 百分比无法计算，只能退回路线 A，或只显示"剩余 ≥4,096"。

---

## 7. 验收标准建议（将来修复时使用）

```text
[ ] 未收敛时：状态行不出现"进度 100%"
[ ] light 完成 + heavy 未完成：显示 heavy 完成量与剩余量，且百分比 < 100%
[ ] heavy 剩余 > 4096 时：数值不得被截断为 4097
[ ] 重启后：heavy_remaining 与 durable 行数一致（允许 ±in-flight）
[ ] 全部收敛：显示"已完成"，且无"重型任务"字样
[ ] 分阶段百分比单调不下降（除 reconcile 重新统计的允许窗口外）
[ ] 各阶段独立可测：LogicProbe 覆盖 S0/S1/S2/S3 四态 × 有/无 pending × 有/无 heavy
[ ] 文案与"已完成"语义一致：100% <=> 已完成
[ ] ETA 标注为估算，且随速率更新
```

---

## 8. 复现命令（全部只读）

```powershell
cd D:\workspace\github\personal_search\_tmp\staging\OmniRepere\Release

# 索引状态（10 秒一次，观察 content_docs 增长 / heavy 恒定）
.\ps.exe config.toml index-status

# 告警检查（应看到 doctor warn heavy-pending）
.\ps.exe config.toml doctor

# 车道状态（只读）
.\ps.exe config.toml lanes

# 进程资源
Get-Process personal-indexd,llama-server,OmniRepere,personal-queryd,personal-searchd |
  ForEach-Object { "{0} pid={1} private_mb={2:N1} ws_mb={3:N1}" -f
    $_.Name, $_.Id, ($_.PrivateMemorySize64/1MB), ($_.WorkingSet64/1MB) }

# 日志尾部（时间戳为 UTC，CST = UTC+8）
Get-Content data\logs\indexd.log -Tail 20
```

---

## 9. 数据口径与更正记录

### 9.1 更正：进度分子不是 `object_docs`

早前汇总报告 §1.5 曾表述为"设置页进度来自 `object_docs / expected_total`"。**该表述不准确**，现更正为：

```text
进度分子 = indexedFiles + skippedFiles        (按 root 去重后汇总)
进度分母 = expectedFiles                       (完整普查的 files_visited + files_skipped)
```

`object_docs` 是对象索引文档数，与文件数不是同一口径：实测 `object_docs = 15,524` 而 `files = 15,522`，两者差 2。**不可互相替代。**

### 9.2 更正：GB 与 GiB 混用

- Private 合计 3,396.2 MB = 3.40 GB（十进制 = 10^9） = 3.32 GiB（= 2^30）。
- 早前报告同时出现"3.39 GB"与"3.32 GB"，实为同一数值的两种单位。今后统一写 "MB + 括号内 GiB"。

### 9.3 修订：ETA 比早前估计更乐观地偏短

以 145,330 期望文档总量（模型估计，见早前报告 §9）为分母：

```text
剩余 docs = 145,330 − 84,423 = 60,907
```

| 采用速率 | 剩余时长 |
|---:|---:|
| 57.4 docs/min（10:07–10:12 窗口，最快） | 1,061 min ≈ 17.7 h |
| 50.0 docs/min | 1,218 min ≈ 20.3 h |
| 43.2 docs/min（10:12–10:39 整体） | 1,410 min ≈ 23.5 h |
| 41.3 docs/min（10:26–10:35 窗口） | 1,475 min ≈ 24.6 h |

**修订结论：ETA ≈ 18–25 h，按当前整体速率约 23.5 h。** 早前报告写的"18–19 h"偏乐观，原因是采样的 57.4 docs/min 属于高峰窗口。误差仍为 ±25%，且 heavy 真实剩余量不可观测（KI-2026-11-01-02）。

---

## 10. 代码与证据索引

| 主题 | 位置 |
|---|---|
| 百分比计算 | `apps/ps-gui-native/insights/ServiceStatusLine.h:39-51` |
| 状态行文案与"已完成"判定 | `apps/ps-gui-native/insights/ServiceStatusLine.h:58-115` |
| 前端读取与 root 去重汇总 | `apps/ps-gui-native/SettingsWindow.cpp:564-592` |
| 前端渲染 | `apps/ps-gui-native/SettingsWindow.cpp:2371-2419` |
| 已固化的测试断言 | `apps/ps-gui-native/tests/LogicProbe.cpp:443-483` |
| 普查分母写入 | `crates/ps-engine/src/indexer.rs:1201-1234`、`:1359-1360`、`:1376-1377` |
| 增量扫描不缩小分母 | `crates/ps-engine/src/indexer.rs:1495-1511` |
| heavy 队列上限 | `crates/ps-engine/src/lib.rs:47` |
| heavy 剩余量扫描截断 | `crates/ps-engine/src/lib.rs:10555-10576` |
| heavy 补货条件 | `crates/ps-engine/src/lib.rs:10586-10595` |
| IPC 状态字段 | `crates/ps-ipc/src/messages.rs`（RootStatus / IndexStatus） |
| 实测汇总报告（含采样与日志清单） | `_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` |
| 运行日志 | `_tmp/staging/OmniRepere/Release/data/logs/indexd.log`（1 MiB 轮转，保留 1 份） |
| 问题清单 | `documents/audit/KNOWN_ISSUES.md` |

---

## 11. 局限与未验证

1. **heavy 真实剩余量不可观测**：4,097 只是下界哨兵，无法精确计算百分比。
2. **期望文档总量是模型估计**：145,330 基于"视频 8 pass × 2.51 docs + 图片 1 pass × 2.51 docs"，误差 ±25%。
3. **未做 UI 截图核对**：UI 渲染字符串由代码逐行推导，并由 `LogicProbe` 断言佐证；未在窗口上做像素级核对（按用户要求本轮不触碰 GUI）。
4. **未改变任何状态**：索引继续运行；本报告所有读数均为观察期间采集。
5. **ETA 属估算**：不作为交付承诺；最终以 `heavy_remaining == 0` 与日志静默为准。
