# 附加记录：PR-5 独立评测（DOCX 页级 / XLSX sheet-cell / PDF bbox / OCR bbox）

- 对应方案：`documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md` §7 PR-5
- 日期：2026-11-11
- 结论口径：PR-5 在方案里是 **vNext 的「独立评测」**，不是 RC 交付项。本文给出四项的可行性、成本与风险判定，并用两个表征测试把「今天会丢什么」固定成可回归事实。

## 0. 结论摘要

| 项目 | 今天的能力 | 差距 | 成本 | 建议 |
|---|---|---|---|---|
| OCR bbox | 检测层**已产出**四角坐标 | 引擎层把坐标丢弃，只留文本 | 低（无新模型/新依赖） | **PR-5.2 优先做** |
| XLSX sheet-cell | 只读 `sharedStrings.xml` | sheet 名、cell 坐标、inline 文本、数字全部丢失 | 中（纯 OOXML，需有界解析器） | **PR-5.1 做** |
| DOCX 页级 | 平文本，无页码 | DOCX 本身没有可信页码 | 高 / 低：标题级做得到，页码做不到 | **只做标题级（PR-5.3）；拒绝 page-N** |
| PDF 文本 bbox | `page-N` 已有，无坐标 | 需布局引擎（pdfium/mupdf/poppler） | 高（native 依赖 + 三平台构建 + FFI 崩溃隔离） | **不做**，`page-N` 已够定位 |

## 1. 当前实现事实（源码定位）

- `crates/ps-engine/src/office.rs:82-101` `OFFICE_FORMATS`：docx → `word/document.xml`（精确），pptx → `ppt/slides/*.xml`（目录+后缀），xlsx → **仅** `xl/sharedStrings.xml`。
- `crates/ps-engine/src/office.rs:166` `extract_office_sections`：只有 PPTX 走有序切分；docx/xlsx 一律落到 `extract_office_flat`，产出**一个** `section` 为空串的扁平段。
- `crates/ps-engine/src/pdf.rs:67` `extract_pdf_text`：基于 `lopdf` 的 `extract_text_with_limit`，返回 `page_starts`，用字节偏移把正文映射回页号 —— 页级定位已具备，坐标没有。
- `crates/ps-engine/src/content.rs:226` `pdf_page_chunks`：按 `page_starts` 切页，产出 `page-N` section。
- `crates/ps-model/src/ocr.rs:563` `TextBox { x0, y0, x1, y1, corners[4] }`；`ocr.rs:1280` `recognize` 返回 `Vec<(TextBox, OcrLine)>` —— **坐标在模型层是有的**。
- `crates/ps-engine/src/indexer.rs:4444` `ocr_body_admitted`：只取 `line.text`，`TextBox` 在这一步被丢掉。
- GUI 预览请求 `apps/ps-gui-native/MainWindow.cpp:7519-7526`：只发 `Page` 与 `Slide`，`Section` 虽已在 IPC 中定义但未接线。

## 2. 实测基线（新增两个表征测试）

`crates/ps-engine/src/office.rs`：

1. `xlsx_sheet_cells_are_invisible_to_the_shared_string_lane`
   构造一个含 `xl/workbook.xml`（sheet 名 `sheet-name`）、`xl/worksheets/sheet1.xml`（`A1` 共享字符串引用、`B1` inlineStr、`C1` 数字 12345）的工作簿。
   当前输出仅为 `"shared-only "` —— sheet 名、inline 文本、数字、cell 坐标全部不进入索引。
2. `docx_explicit_page_break_yields_no_page_locator_today`
   构造含 `<w:br w:type="page"/>` 的两页 DOCX。
   当前输出为 **1 个** section，`section == ""`，两页文本被拼在同一段里。

这两个测试的目的不是「认可现状」，而是给未来的 PR-5 实现一个可度量的 before 基线；任何实现一旦改变行为，测试会失败并提醒同步更新本文档。

## 3. 逐项评测

### 3.1 XLSX sheet-cell（建议实施）

**现状损失**：`sharedStrings.xml` 只包含字符串池。数字单元格、公式结果、inline 字符串、日期格式化后的值、sheet 名与行列坐标都不进索引。于是「在『进口合同』表里找 12345」这类查询完全无召回。

**可行方案**：
1. 读 `xl/workbook.xml` 的 `<sheets><sheet name=... sheetId=... r:id=...>`；
2. 读 `xl/_rels/workbook.xml.rels` 把 `r:id` 解析成 `worksheets/sheetN.xml`；
3. 对每个 sheet 遍历 `<c r="A1" t="s|inlineStr|str|n|b"><v>` / `<is><t>`，`t="s"` 时按索引查 strings 表。

**必须的界（AGENTS.md §1）**：
- sheet 数 ≤ 256、cell 数 ≤ 200k、单 cell 文本 ≤ 4k 字符，总文本沿用现有共享 budget；
- rels 与 sheet 名沿用现有 `member_path_is_safe` 校验，拒绝 `..` 与 `_rels` 逃逸；
- sheet 名做长度与字符过滤（非法 XML 字符、控制字符）；
- 缺 `workbook.xml` 时**回退到当前行为**（sharedStrings 平文本），不返回错误。

**locator 设计**：`section = sheet-<序号>`（序号取 playback 顺序，名称放 evidence），cell 坐标作为命中证据字段而不是 section 串——否则一个 section 会退化成「每命中都不同」，破坏现有 `Section(label)` 精确匹配语义。

**成本估算**：生产代码约 400–600 行 + 现有 `ZipWriter` 测试夹具复用；需补 fuzz（zip 结构、rels、sheet XML）与边界测试。

### 3.2 DOCX 页级（只做标题级，拒绝页码）

**事实约束**：DOCX 不存页码。只有
- `<w:br w:type="page"/>` 显式分页符，和
- `<w:lastRenderedPageBreak/>`（Word 排版缓存，可能过期，且只在保存时写入）。

用分页符计数得到 `page-N` 会和 Word 实际页码不一致（字体、纸张、边距、Word 版本都会改变分页）——那会是**错误跳转**，比没有更糟。

**推荐**：只做标题级 `Section(label)`：
- 解析 `w:pStyle` 的 `Heading1..Heading6`（含中文样式名映射），生成 `section = <标题文本>`；
- `PreviewLocator::Section(label)` 已在 IPC 与 daemon 实现，GUI 未接线；
- 缺失/未知样式时保持单一扁平段。

**成本**：中低（约 200–300 行 + 样式名映射表）。

### 3.3 PDF 文本 bbox（不建议实施）

`lopdf` 的文本抽取不保留字形位置。要 bbox 只能换布局引擎：

| 选项 | 许可 | 体积/构建 | 风险 |
|---|---|---|---|
| pdfium | BSD-3 | 10–15 MB native，三平台二进制 | 需 FFI 崩溃隔离，索引进程内调用有栈溢出历史（CVE 频发） |
| mupdf | AGPL-3.0 | 大，构建复杂 | 与 GPL-3 兼容但分发/构建成本高 |
| poppler | GPL-2/3 | 依赖链长 | Windows 构建困难 |

**结论**：PDF 已有 `page-N` + 文本片段，命中预览的「跳到第几页」体验已满足。bbox 高亮收益/成本比不划算，进 RC 无意义。

### 3.4 OCR bbox（建议实施，最便宜）

坐标**已经算出来了**，只是没存。方案：
- 照片/关键帧 OCR 完成后，在对象 sidecar（或 content store 的附加段）写入按行记录 `{ x0, y0, x1, y1 }`，坐标量化为 i32（源像素），带上图像宽高便于按显示尺寸映射；
- 界：每图 ≤ 200 行，单 sidecar ≤ 64 KB，超限截断并标记；
- IPC：`PreviewLocator` 增加 `OcrLine { index }` 或直接返回 bbox 列表（预览响应已按 `maxChars` 有界，bbox 列表需独立上限）。

**体积估算**：140,436 个对象，若 5% 有 OCR 命中，约 7k × 2 KB ≈ 14 MB sidecar，可接受。

**风险**：不对应新的解析版本，但需要 sidecar schema 标记与「缺失即无 bbox」的降级路径。

## 4. PARSER_VERSION 与重索引影响

- XLSX 新增 `sheet-N` section：旧索引里的 xlsx 段没有该标签，重解析不会误解释；**version 可以保持 3**。
- DOCX 新增标题切块：段落边界会变化，旧索引存的 body offset 与新文本不再对齐 → 需要**按扩展名定向重抽取**，而不是全库 reindex。
- 结论：PR-5 必须先提供「按扩展名/按对象定向重抽取」能力（与 KI-CAP-1 存量 47 对象重算所需的 `Request::ReanalyzeObject` 是同一个能力），否则任何切块改动都会迫使全量重建。

## 5. 建议拆分

| 包 | 内容 | 依赖 |
|---|---|---|
| PR-5.0 | `Request::ReanalyzeObject`（单对象定向重抽取） | 无 |
| PR-5.1 | XLSX sheet locator + cell evidence | PR-5.0 |
| PR-5.2 | OCR bbox sidecar + 预览定位 | 无（可并行） |
| PR-5.3 | DOCX 标题级 section + GUI `Section` 接线 | PR-5.0 |
| 不做 | DOCX `page-N`、PDF bbox | — |

## 6. 本次未做

- 未修改任何 production 抽取逻辑（只加了两个表征测试）。
- 未在 1k 级真实 xlsx/docx 语料上跑抽取吞吐基准。
- 未评估 DOCX 标题切块对现有召回与排序的影响。