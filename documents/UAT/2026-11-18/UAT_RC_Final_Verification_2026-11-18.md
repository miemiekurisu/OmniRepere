# OmniRepere RC 最终核验报告（2026-11-18）

**核验对象**：`documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md` 的 Tier 0/1/2 与 PR-1~PR-5
**源码基线**：`master` @ `f510849`（含 `3e40665`、`24c7afb`、`2880ed3`；本轮 GUI walk 改动尚未提交，manifest 记为 `dirty=true`）
**制品**：`_tmp/staging/OmniRepere/Release`，manifest `commit=f510849 dirty=true`，装配 2026-11-18T14:13:23Z，`OmniRepere.exe` 22:13:06，GUI sha256 `0B670CB5…F41`
**后端**：`personal-indexd 106248` / `personal-queryd 52508` / `personal-searchd 54108`，2026-11-18 20:01:20 启动
**索引**：`object_docs=141156`、`pending=0`、`heavy=0`，6 个根目录保留；本轮未重索引、未改索引结构

## 1. 结论

Tier 0、Tier 1 与 Tier 2 的 PDF 单页渲染均已实现并有实测证据；PR-1~PR-4 全部落地。
**未完成项**：PR-5（DOCX 视觉页码 / PDF 文本层 bbox）明确延后到 vNext；视频分段抽取延后；纯器乐 VAD 幻觉文本仍开放。
**证据已齐**：“另有 X 个文件”点击于 22:14 由无人值守 walk 在真实索引上走通（`overflowself.verdict=31`、`done=0`），选区停在组内、组保持展开；真实鼠标点击降级为可选抽查。多文件删除链路已于 21:39 干跑走通，仅剩确认框与真实回收入口未人工点击。

## 2. Tier 状态

| 档 | 内容 | 状态 | 证据 |
|---|---|---|---|
| Tier 0 | 命中证据：文件名 / 命中字段 / 可证实位置 / 已索引摘要 / 更多命中；不能确认时不编造页码 | 已交付 | `insights/Insights.cpp` `BuildQuickLook`、`BuildMatches`；GUI 列表与右侧证据区 |
| Tier 1 | 可取消、有界的文档文本预览（≤8 KiB，≤3 段，稳定选择后触发，失败回退证据摘要） | 已交付 | `MSG_DOCUMENT_PREVIEW_REPLY=103`、`MAX_PREVIEW_CHARS=8192`、`MAX_PREVIEW_SEGMENTS=3`、`MAX_PREVIEW_SECTION_LEN=256`；`crates/ps-engine/src/lib.rs:10659/10715/10819/10983` |
| Tier 2 | PDF 命中页原版面渲染（CPU bitmap，单页，有界） | 已交付 | `apps/ps-gui-native/insights/PdfPageRender.cpp`（`Windows.Data.Pdf` + `RenderToStreamAsync`，`MaxPreviewSurfaceEdge=4096`，`MaxEncodedPngBytes=16 MiB`）；GUI `MainWindow.cpp:2197/2493/7666` |
| Tier 2 | PPTX 文本型幻灯片预览 | 已交付 | `extract_pptx_sections`（`crates/ps-engine/src/office.rs:724`，按 `p:sldIdLst` 真实放映顺序，`MAX_SLIDES=4096`） |
| Tier 2 | DOCX 视觉页码 / PDF 文本层 bbox | **延后（PR-5，vNext）** | 计划文档本身列为后续；DOCX 不存在仅凭 XML 可确证的视觉页码 |

## 3. PR 清单

| 项 | 状态 | 实现位置 | 测试证据 |
|---|---|---|---|
| PR-1 文档类型化 + `KindWantsDocumentPreview` | 完成 | `insights/Insights.cpp:429`、`:706`、`:783`；GUI `MainWindow.cpp:2438`、`:7574` | 单元测试 + `UAT_Addendum_DocumentPreview_PR2` |
| PR-2 `DocumentPreview(TextContext)` IPC 与 worker、取消 | 完成 | `crates/ps-ipc/src/messages.rs`；`crates/ps-engine/src/lib.rs:10659/10715/10819/10983`、取消分支 `:11121/:11595`；GUI `MainWindow.cpp:2438-2468`、`:2162-2186`、`:5135/:6246` | `UAT_DocPreview_E2E`、`UAT_DocPreview_Perf_and_Cancel`；CLI 跨连接取消探针 `ps-cli/src/main.rs:2169-2222` |
| PR-3 PDF 单页渲染 | 完成 | `insights/PdfPageRender.cpp`；GUI 预览增益延迟 `PreviewEnrichDelayMs`、页缓存 `ReuseCachedPdfPage` | `UAT_Addendum_PdfPageRender_PR3`、`UAT_PdfPage_Timing_Addendum` |
| PR-4 PPTX `slide-N` 真实顺序 | 完成 | `office.rs:724 extract_pptx_sections`、`:799` sldIdLst 解析 | `office.rs:3467-3681` 单元测试、`UAT_Addendum_PptxSlideLocator_PR4` |
| PR-5 DOCX 视觉页码 / PDF bbox | **延后** | — | — |

## 4. 本轮（11-18）已交付的追加修正

| 提交 | 内容 | 证据 |
|---|---|---|
| `2880ed3` | 截断容器解析失败归类为 cap 而非 corruption（KI-2026-11-18-06） | `UAT_CappedParse_And_SessionSelfTest_2026-11-18.md` |
| `24c7afb` | 会话自测按 clear/keep 设置断言并输出裁决 | 同上 |
| `3e40665` | “另有 X 个文件”press 被消费，选区不再被拉回 parent（KI-2026-11-17-03） | `overflow.press` / `overflow.repair` 诊断；见第 6 节 |
| `fc9d680` | 计数行 press walk + pinned 组的选区修复优先规则（KI-2026-11-17-03） | `overflowself.*` 全绿；见第 6.1 节 |

## 5. 实测数据（本轮采样）

### 查询

| 场景 | 读数 |
|---|---|
| CLI `search 中兴 --top-k 5`（含进程启动与 IPC） | 168 ms |
| CLI 双词 `search 钱穆 中兴` | 534 ms |
| GUI 内单词查询 p95 | 16–31 ms |
| GUI 内双词查询 p50 | 42 ms |

多词语义为 **AND 共显**（`钱穆 中兴` 有结果，`钱穆 微博` 为 0）。

### 资源（21:44 CST，GUI 持有“中兴”结果集 + 诊断日志开启）

| 进程 | Working Set | Private |
|---|---|---|
| OmniRepere | 148.5 MB | 158.3 MB |
| personal-indexd | 69.1 MB | 298.2 MB |
| personal-queryd | 122.0 MB | 168.5 MB |
| personal-searchd | 6.6 MB | 2.2 MB |

空闲基线（无结果集、无查询）时的 GUI 为 78–82 MB WS；queryd 的 122 MB 来自本次真实查询加载的向量/模型页，属按需驻留，非常驻增长。

### 索引与磁盘

- `object_docs=141156`、`pending=0`、`heavy=0`；`vectors.bin` 65.2 MB、`image-vectors.bin` 65.1 MB、`concepts.sqlite` 1.3 MB。
- D 盘 Free 11.54 GB。**未删除**：`_tmp/staging/OmniRepere/Release/data`（压测基准索引）、`_tmp/models`、`_tmp/runtime`。

## 6. 多文件删除链路的干跑复验（2026-11-18 21:39 CST）

条件：`OMNIREPERE_GUI_DUPSELF=12`、`DUPSELFTERM=中兴`、`DUPSELFMS=800`，真实索引，dry-run 闸门打开。
日志：`_tmp/staging-logs/dupself-20261118-213950/gui-diag.log`。

- `dupself.listed detail=7`、`dupself.candidates detail=2`：真实查询 7 条命中，2 组带重复；
- `dupself.fire detail=6`：被测组 declaredTotal=6；
- t=4040 `dupself.enter`：needsCensus=1、locations=4 → `dupself.refused detail=27`，可恢复的“census 未到齐”分支，已发出 `RequestGroupExpansion`；
- t=4231 重入：plan 为允许态，`dupself.dryrun detail=5` → 规划 5 个删除目标（组共 6 个位置），停在确认框前，未排队、未触碰磁盘。

结论：菜单命令 → `ExecuteDuplicateAction` → census 往返 → 重入 → `PlanDuplicateAction` 在真实索引上走通。“只有菜单没有功能”不成立；未验证的只剩 `MessageBoxW` 确认与 `QueueDuplicateDelete` 实际回收。

## 6.1 “另有 X 个文件”点击的无人值守复验（2026-11-18 22:14 CST）

条件：`OMNIREPERE_GUI_OVERFLOWSELF=14`、`OVERFLOWSELFTERM=中兴`、`OVERFLOWSELFMS=700`，staging 重建后启动，复用同一索引（`object_docs=141156`，未重索引）。
日志：`_tmp/staging-logs/overflowself-20261118-221431/gui-diag.log`。

walk 把原生 ListView 的“选区落到不命名文件的行”这一步显式做出来：先展开一个 6 个位置的重复组，再把选区放到组内文件行，然后强制 `SelectedIndex` 指向“另有 N 个文件”行，最后通过鼠标 press 共用的 `HandleNoFileRowPress` 消费这次点击。

- `overflowself.expanded detail=38654705670`：低 32 位 locations=6，高位 labelSlot+1=9（计数行在第 8 slot）；
- `overflow.repair detail=327689`：`from=8`（计数行）→ `target=4`（组内 parent 行），修复落回组内而不是主列表；
- `overflowself.repair detail=5`：强制选中后 Active Result 为 slot 4，即该组自身（bit1）；
- `overflow.press detail=327697`：bit0=1（overflow 行）、SelectedIndex+1=5（parent）；
- `overflowself.verdict detail=31`：bit0…bit4 全置位（找到计数行 / 选区修回组内 / press 被消费 / pin==group / 组仍展开）；
- `overflowself.done detail=0`：全通过。

结论：“另有 X 个文件”点击不再把列表拉回主列表，组保持展开且 pin 生效；KI-2026-11-17-03 的验收要点 1 由该 walk 收口。真实鼠标点击仅作为可选抽查保留。

## 7. 仍未完成 / 已知开放项

| 编号 | 内容 | 状态 |
|---|---|---|
| KI-2026-11-17-03 | “另有 X 个文件”点击的 `overflow.press` 证据 | **已关闭**：22:14 walk 全绿（见 6.1）；真实鼠标为可选抽查 |
| KI-2026-11-18-01 | `reanalyze` 无只读状态查询 | 开放（P3） |
| KI-2026-11-18-04 | 纯器乐 VAD 幻觉文本（6/15 窗口通过 speech_admission） | 开放（P2） |
| KI-2026-11-18-07 | `reanalyze` 抽取失败仍返回 `Done`（`ps-engine/src/lib.rs:10272-10310`） | 开放（P3，待拍板） |
| KI-2026-11-13-02 | `duplicate_relation_filter_hard_cut` 并行全量测试偶发失败 | 开放（P3） |
| KI-2026-11-14-08 | 视频分段抽取预览 | 用户已同意延后 |
| PR-5 | DOCX 视觉页码 / PDF 文本层 bbox | 延后到 vNext |

## 8. 待拍板

1. **覆盖率门槛**：`xtask/src/main.rs:136/:519` 写死 `"72"`，与 AGENTS.md 的 100% 要求冲突；是否把 rc 门槛改为 100 或按模块分期收紧。
2. **KI-2026-11-18-07**：`execute_reanalyze` 抽取失败仍回 `Done`，是否改为回传 wire 错误码（会改变 CLI 与自测的期望值）。

## 9. 人工复验步骤（可选抽查）

1. 唤起 staging GUI（PID 101792 仍在线；如已关闭用 `Run-Staging.ps1 -Configuration Release`）。
2. 搜索任意含 3 个以上物理位置的重复组（如“中兴”）。
3. 点击某组的“另有 X 个文件”行：组应保持展开、副本数增加、列表不得回到主列表。
4. 读同一日志：应出现 `overflow.press`；若同时出现 `overflow.repair`，其 target 必须是该组 parent 行，而不是主列表行。
5. 右键重复组 → 多文件操作 → 删除其他重复：先出现“正在展开重复组，随后会请求确认”，随后出现确认框；真实路径日志应出现 `dupself.queue=1`。

**注意**：`dupself.refused` 会在可恢复的 census 等待中正常出现，判据应以“随后出现允许态 `dupself.plan` + `dupself.queue=1`”为准，而不是“无 refused”。
