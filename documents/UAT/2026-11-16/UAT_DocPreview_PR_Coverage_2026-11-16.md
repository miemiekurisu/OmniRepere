# UAT — 文档命中预览方案 PR-1..PR-5 覆盖审计（2026-11-16）

**对象**：`documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md`（PR-1..PR-5）
**制品**：staging Release，HEAD `1c8c6dc`，GUI SHA-256 `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE`（2026-11-16 15:0x 直接以该制品重跑探针）
**结论**：PR-1、PR-2、PR-3、PR-4 已实现；PR-5 为部分交付，cell 级坐标、DOCX 视觉页码、PDF 文本层 bbox 明确保持 vNext。方案文档 §7 的 Tier 2（PPTX 原版面、Shell Preview Handler）未进入本轮范围。

## 1. 逐 PR 覆盖

| PR | 方案要求 | 状态 | 证据 |
| --- | --- | --- | --- |
| PR-1 | 文档类型化说明、多段片段、证据同步 | 已实现 | `insights/Insights.cpp:429 BuildMatches`、`:706 BuildQuickLook`、`:783 KindWantsDocumentPreview`、`:870 BuildDocumentPreviewView`、`:958 LocateDocumentPreviewMatch`；探针 `docpreview 84/0`、`expcache 1019/0`、`statusline 1316/0` |
| PR-2 | `DocumentPreview(TextContext)`、低优先级 worker、取消 | 已实现 | `ps-ipc/messages.rs:1221/1262`；`ps-engine/lib.rs:10155` 起；`MAX_CONCURRENT_PREVIEW_PARSES=1`（`lib.rs:1822`）；GUI `MainWindow.cpp:8227 DocumentPreviewWorker`；`docpreview 84/0`；UAT 实测 p99 561 ms、取消 ack 0.602 ms |
| PR-3 | PDF 单页原版面渲染 | 已实现 | `apps/ps-gui-native/insights/PdfPageRender.cpp`（`RenderPdfPage` `:263`，`Windows.Data.Pdf` + `RenderToStreamAsync`，单并发 worker、取消令牌、10 ms deadline 轮询、WIC、16 MiB 上限）；GUI `MainWindow.cpp:8445-8507` worker、`:8625-8672` 缓存键；探针 `pdfpage 49/0` |
| PR-4 | PPTX 真实播放顺序 / `slide-N` | 已实现（超前交付） | `ps-engine/office.rs:176 extract_office_sections`（`:708-853` 播放序）；`ps-engine/content.rs:171-196` locator 归属；单测 `content.rs:868/955/1004/1063`、`office.rs` 容器测试；UAT `slide:2` p99 3.903 ms |
| PR-5 | DOCX 页级、XLSX sheet/cell、PDF bbox、OCR bbox | 部分交付 | 已交付：XLSX `sheet-N`（`content.rs:1063`）、OCR bbox、DOCX 标题分节、PDF 单页。vNext：`Sheet2!B42` cell 坐标（KI-2026-11-13-03）、DOCX 视觉页码、PDF 文本层 bbox（KNOWN_ISSUES 镜像条目） |
| Tier 2 | PPTX 原版面、Shell Preview Handler | vNext，明确延后 | 方案文档 §7 标为可选增强，本轮未实现 |

## 2. `PreviewMode::RenderPage` 返回 Unsupported 是设计选择

`ps-engine/lib.rs:10207` 对 `PreviewMode::RenderPage` 返回 `PreviewStatus::Unsupported`，而不是错误帧。PDF 光栅化由 GUI 的独立 `PdfPageWorker` 完成，不经过 daemon IPC。原因：

- 渲染依赖 WinRT `Windows.Data.Pdf` 与 WIC，只存在于 GUI 进程；
- daemon 保持无 UI 依赖，跨平台后端不被 Windows API 绑定；
- 客户端收到 Unsupported 后自动降级为文本上下文，不产生错误弹窗。

因此这不是 PR-3 缺口。

## 3. 实测性能（引用既有 UAT，未重跑）

`documents/UAT/2026-11-16/UAT_DocPreview_E2E_2026-11-16.md`：

| 类型 | 预览路径 | p50 | p95 | p99 |
| --- | --- | ---: | ---: | ---: |
| PDF | page:3 | 432.9 ms | 525.4 ms | 561.6 ms |
| PPTX | slide:2 | 2.99 ms | 3.77 ms | 3.90 ms |
| DOCX | section | 90.2 ms | 104.7 ms | 107.8 ms |
| XLSX | sheet (none) | 3.26 ms | 3.70 ms | 3.92 ms |

`pdf_page_ready_p95` 与取消到 worker 释放延迟见 `documents/UAT/2026-11-16/UAT_Addendum_Preview_Perf_Probe_2026-11-16.md`：768 px 页渲染冷 620 ms、热 396–413 ms；取消 ack 0.32 ms、worker 释放 42 ms。

### 3.1 正文前缀与 locator 重解析补充（2026-11-16 14:40 CST）

ps.exe doc-preview 直接测得的三条 preview_text 路径（n=20，warmup 3，_tmp/staging-logs/preview-perf-20261116/）：

| 类型 | 文件 | p50 ms | p95 ms | p99 ms | source |
| --- | --- | ---: | ---: | ---: | --- |
| PPTX | 述职报告 | 2.503 | 2.957 | 3.203 | BodyPrefix（1 段） |
| PDF | 知识图谱调研 | 2.711 | 3.540 | 3.589 | BodyPrefix（1 段） |
| XLSX | 模型报告 | 2.652 | 3.255 | 3.268 | BodyPrefix（1 段） |

locator 重解析路径（n=15，warmup 2）：

| 目标 | locator | p50 ms | p95 ms | p99 ms | more |
| --- | --- | ---: | ---: | ---: | ---: |
| PPTX | slide:1 | 46.718 | 121.657 | 121.657 | 0 |
| PPTX | slide:9 | 52.525 | 64.333 | 64.333 | 0 |
| PDF | page:1 | 69.267 | 83.297 | 83.297 | 8 |
| PDF | page:7 | 64.684 | 82.188 | 82.188 | 8 |

more=8 是 MAX_PREVIEW_SEGMENTS 的真实截断上报；PPTX slide:1 首次 121.7 ms 为冷读 ZIP 目录，p50 46.7 ms。

检索主路径口径（方案 §5：p95 ≤60 ms、p99 ≤100 ms）由 UAT_Perf_Regression_Current_Index_2026-11-16.md §4 覆盖：四条查询 p95 29.3–46.4 ms、p99 32.5–72.3 ms，全部达标；本轮未改检索代码，不重复测量。

PDF page 1/17/80 真值由 pdfplumber 核对通过；150 s 资源窗口内 `indexd` peak 349.92/332.50 MB、`queryd` 240.33/175.97 MB、`searchd` 7.75/2.15 MB，restarts=0。

## 4. 遗留

- KI-2026-11-16-02：>25 MiB 容器文档正文此前只回 `NoText`。**已修复（wire v34，提交 `c47fc3f`/`a4ca62c`/`5915bd0`）**：引擎读取持久化 parse-failure 行并返回 `PreviewStatus::ExtractSkipped`（`ps-engine/src/lib.rs:10273`），IPC `messages.rs:1449` 追加枚举值（v34 向后兼容），GUI `Insights.cpp:802/890` 以“提取被跳过”文案呈现。`docpreview` 探针 84/0 覆盖该终态。
- PR-5 剩余项与 Tier 2 均已在 KNOWN_ISSUES / 方案文档登记为 vNext，不阻塞 RC。

## 附录（2026-11-18）：PR-5 的 XLSX 单元格坐标已交付，本文第 1 节状态已过期

**背景**：本文（2026-11-16）第 1 节把 `Sheet2!B42` 形式的 cell 级坐标列为 PR-5 vNext（随 KI-2026-11-13-03）。
该项已于 2026-11-18 交付并通过 staging 验收，以本附录为准。

| 项 | 现值 |
| --- | --- |
| 实现位置 | `crates/ps-engine/src/office.rs:947` `extract_xlsx_sections`；`:1039-1041` 生成 `Sheet{1-based}!{first-cell}`；`:1680` `record_first_cell` 记录首个带文本单元格；`:1689-1705` 解析 `SheetN!B42` 与旧版 `sheet-N` 两种形式 |
| 回退策略 | 无法证明工作簿顺序或首个单元格时，退回扁平文本与 `sheet-N`，不伪造 `SheetN!A1`（`office.rs:160-176` 注释与实现一致） |
| 验收证据 | `documents/UAT/2026-11-18/UAT_KI13_03_XLSX_Cell_Anchor_2026-11-18.md`；`ps.exe doc-preview <xlsx> --locator section:Sheet1!A1` 返回 `status=Ok source=Reparse segments=3`，p95 42.594 ms |
| 索引影响 | 仅 `PARSER_VERSION` 版本化新增段标签，无需全库重建；旧段仍按 `sheet-N` 解释 |

因此 PR-5 的剩余 vNext 收敛为三项：DOCX 视觉页码、PDF 文本层 bbox（含扫描 OCR bbox 高亮）、PPTX 原版面 / Shell Preview Handler。
DOCX 标题分节、XLSX sheet+cell、PDF 单页渲染、OCR 文本均已在 2026-11-18 前交付。
