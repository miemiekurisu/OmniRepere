# UAT — 文档命中预览方案 PR-1..PR-5 覆盖审计（2026-11-16）

**对象**：`documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md`（PR-1..PR-5）
**制品**：staging Release，HEAD `93650a6`，GUI SHA-256 `7726B678E0630146AA33F9172391F2797796D8E11952B69EAB12E2AA0A158384`
**结论**：PR-1、PR-2、PR-3、PR-4 已实现；PR-5 为部分交付，cell 级坐标、DOCX 视觉页码、PDF 文本层 bbox 明确保持 vNext。方案文档 §7 的 Tier 2（PPTX 原版面、Shell Preview Handler）未进入本轮范围。

## 1. 逐 PR 覆盖

| PR | 方案要求 | 状态 | 证据 |
| --- | --- | --- | --- |
| PR-1 | 文档类型化说明、多段片段、证据同步 | 已实现 | `insights/Insights.cpp:429 BuildMatches`、`:706 BuildQuickLook`、`:783 KindWantsDocumentPreview`、`:870 BuildDocumentPreviewView`、`:958 LocateDocumentPreviewMatch`；探针 `docpreview 81/0`、`expcache 1019/0`、`statusline 1316/0` |
| PR-2 | `DocumentPreview(TextContext)`、低优先级 worker、取消 | 已实现 | `ps-ipc/messages.rs:1221/1262`；`ps-engine/lib.rs:10155` 起；`MAX_CONCURRENT_PREVIEW_PARSES=1`（`lib.rs:1822`）；GUI `MainWindow.cpp:8227 DocumentPreviewWorker`；`docpreview 81/0`；UAT 实测 p99 561 ms、取消 ack 0.602 ms |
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

PDF page 1/17/80 真值由 pdfplumber 核对通过；150 s 资源窗口内 `indexd` peak 349.92/332.50 MB、`queryd` 240.33/175.97 MB、`searchd` 7.75/2.15 MB，restarts=0。

## 4. 遗留

- KI-2026-11-16-02：>25 MiB 容器文档正文索引为空（前缀截断导致 PDF 解析失败），本轮只记录，未修。
- PR-5 剩余项与 Tier 2 均已在 KNOWN_ISSUES / 方案文档登记为 vNext，不阻塞 RC。