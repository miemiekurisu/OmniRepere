# OmniRepere RC：PDF / PPTX / DOCX / XLSX 命中预览最小扩展方案

**基线**：`/mnt/data/personal_search-master (1).zip`（2026-11-08 上传 RC 快照）及前一轮《全媒体统一命中证据》方案。  
**目标**：搜索结果选中后，直接看到有来源的文档内容；具备可靠位置时进入对应 PDF 页面 / PPTX 幻灯片。保持 GUI 现有右侧预览、搜索流式结果与查询优先级。  
**界限**：本报告来自静态源码检查和官方 API 文档。未在 Windows 本机编译或实测 PDF 渲染延迟；所有具体数值属于候选工程预算。

## 1. 现有源码的能力与缺口

| 来源 | 代码路径 | 当前已实现 | 当前缺口 |
|---|---|---|---|
| PPTX / DOCX / XLSX | `crates/ps-engine/src/office.rs`，`content.rs` | OOXML ZIP 有界解压和抽取纯文本 | 未生成可点击的 `slide-N`、cell locator；无法还原原版面 |
| PDF | `crates/ps-engine/src/pdf.rs`，`content.rs::pdf_page_chunks` | `lopdf` 抽取文本、按 `page-N` 分片 | 无页面图像渲染器；无字符到页面坐标映射 |
| 扫描 PDF | `crates/ps-engine/src/indexer.rs::scanned_pdf_segments` | 无文本层时可对限定的页内 DCTDecode JPEG 执行 OCR，带 `page-N` | 仅覆盖可抽取的嵌入 JPEG，不是通用 PDF 页面光栅化，也无 OCR bbox 渲染高亮 |
| 其他文本 | `content.rs` | TXT/MD/LOG/HTML/SRT/EPUB 等已抽取 | 缺少命中段附近可交互的长预览 |
| 检索证据 | `crates/ps-engine/src/lib.rs::HitEvidence`，`evidence_for` | 保存匹配片段 ID、PDF 页码、媒体时间 | 普通文档 `body` 非 stored；父文件 TextStore 的前缀 excerpt 可能错段/错页 |
| WinUI3 GUI | `apps/ps-gui-native/insights/Insights.cpp::BuildQuickLook`，`MainWindow.cpp::PreparePreview/PreviewWorker` | 显示证据、图片及视频封面，支持旧请求丢弃与有界缓存 | 目前文档仅显示证据短句；`KindWantsPreviewImage` 不接入 PDF/PPTX 文档页 |
| IPC | `crates/ps-ipc/src/messages.rs::Request::PhotoPreview` | 取得照片缓存路径 | 没有文档页/幻灯片预览请求；不可复用 `PhotoPreview` 偷带文档页号 |

**重要审计结论**：`office.rs::target_entries()` 只按 ZIP central-directory 遍历目标 `ppt/slides/*.xml`，拼接文字后 `content.rs::chunk_hierarchical()` 会丢失页界限。PowerPoint 真正显示顺序来自 `ppt/presentation.xml` 的 `p:sldIdLst` 与 `ppt/_rels/presentation.xml.rels`，不能用 ZIP 顺序或 `slide12.xml` 的数字代替。DOCX 不存在仅靠 XML 即可准确恢复的视觉页码。XLSX 当前只索引 `xl/sharedStrings.xml`，不能推断单元格地址。

## 2. 一套统一的右侧预览容器，三个能力档

### Tier 0（当前 RC 即可交付）：搜索命中证据
- 列表保持一行真实来源提示，右侧呈现 **文件名 / 命中字段 / 可证实位置 / 已索引摘要 / 更多命中**。
- 无法确认原文位置时只说“正文相关”，不展示捏造的段落号、页码或幻灯片号。
- 纯语义向量结果不做词级假高亮。
- 即时显示搜索结果已携带的元数据，不阻塞首屏。

### Tier 1（RC 首要新增）：文档内容预览
- 在既有 `Preview settle gate` 之后，通过 **新增的可取消、有界文档文本预览请求** 获取小段真实文本（建议最大 4–8 KiB，最多 3 个相关片段；一次只处理当前选中文件）。
- 优先走精确 `segment_id` 关联；新索引可存紧凑 `segment→TextStore字节区间`，选中后只需一次定位读取。
- RC 不愿改持久格式时：当前结果已有 snippet 则立即用它；用户明确选择后，在独立低优先级 worker 对文件做一次有限的文档解析，按真实页/幻灯片定位（需文件大小和耗时闸门），失败则回退证据摘要。不要把旧 TextStore 父文件前缀错当作命中片段。
- DOCX：段落/标题/周围文字可读；不承诺视觉页码。PPTX：在修复 slide locator 后提供“第 N 张”对应文字；PDF：`page-N` 可直接与页面绑定。XLSX：旧索引只能显示文本，工作表和单元格号需后续解析。

### Tier 2（选中后按需触发）：原版面预览
- **PDF：优先**使用 WinUI3 Windows 上的 `Windows.Data.Pdf.PdfDocument` + `PdfPage.RenderToStreamAsync` 验证单页渲染。只渲染搜索命中的一页，输出 640–768 px 宽的 CPU bitmap / WIC decoded surface；复用当前 GUI 的有界缓存。跨平台后端可另评估 PDFium。引擎兼容性和性能须做 WinUI3 unpackaged PoC，不视为已完成。
- **PPTX：默认文本型幻灯片预览**。可展示第 N 张中的标题、段落及内嵌图片（如果已有低成本、可验证的对应关系）。`docProps/thumbnail` 是文档级封面，仅能标注“文档封面”，不能代替第 N 张幻灯片。可选：在有用户安装的系统预览处理程序时，通过 `IPreviewHandler` 进程外提供“查看原版面”功能，明确为额外的、可能较重的用户动作；不要默认启动 PowerPoint COM / LibreOffice headless。
- **DOCX：文本预览优先**，需要视觉版面时使用可选系统 Preview Handler；不得臆造固定页码。
- **XLSX：文本预览优先**；sheet / cell 定位需在解析 `workbook.xml` / rels / `sheet*.xml` / `sharedStrings` 后才能准确提供。
- 旧 OLE `.doc/.ppt/.xls` 等当前是 object-only；可提供“系统打开/系统预览（如已安装）”的显式动作，不暗示已建立内容索引。

## 3. 推荐最小协议（新增独立 IPC 变体，不破坏现有结构）

新请求名仅作为设计示意：

```rust
DocumentPreview {
    object_id: u64,
    path: String,
    expected_size: Option<u64>,
    expected_mtime_ms: Option<i64>,
    segment_id: Option<u64>,
    locator: PreviewLocator,   // Page(u32), Slide(u32), Section(String), None
    mode: PreviewMode,         // TextContext / RenderPage
    max_chars: u32,            // e.g. <= 2048 or <= 4096
}
```

响应：`DocumentPreviewContent { source: EvidenceSource, verified_locator, text, highlight_spans, optional_raster_ref, status }`。只响应当前任务授权的真实对象；不能把任意用户路径作为无验证的文件读取接口。实际 IPC 序列化需追加枚举 variant、更新 `message_type` / capabilities / C++ Decoder / golden fixtures；旧 daemon/GUI 不具备能力时透明降级。**RC 可以先只做 TextContext 变体，PDF 页面渲染由 Windows GUI 独立后台处理，避免索引进程承担页面栅格化。**

正确性保护：`(object_id, canonical path, size, mtime, parser_version, index_generation, request_generation)` 逐级核验；后台读取文件变化时舍弃旧结果。已知 size+mtime 可能碰撞，安全性敏感的证据还应绑定已有文件身份/变更代际（若可获得）。过期选中结果绝不更新新的预览框。

## 4. PPTX 索引最小补丁

1. `office.rs` 继续保留 ZIP 安全校验、XML 文本扫描、格式注册表；增加 `extract_office_sections()`，允许返回带 `section` 的文本部件列表；旧 `extract_office()` 包装该接口以保持测试兼容。
2. PPTX 特例按 `presentation.xml` 中 `sldIdLst` 的 r:id 读取 `presentation.xml.rels`，按真实放映顺序解析目标 `ppt/slides/slideN.xml`；canonicalize zip path，拒绝遍历攻击与缺失关系。
3. `content.rs` 对幻灯片内文本使用 `chunk_paragraphs()`；同一张幻灯片的子 chunk 均带 `section=slide-N`，保证绝不跨张。保持每文件总文本字符、解压字节与 segment 数上限。
4. `HitEvidence` 在内部保留最佳命中 segment 的 `section`，支持 `slide-N` 但不影响 PDF `page-N`；正式发出页码/幻灯片号前核验索引版本和来源。
5. 解析器版本变更依原有 `PARSER_VERSION` 策略版本化，不能把旧 PPTX 索引段强行解释成新 slide locator。允许新/变更文件逐步建立；旧文件只显示概括内容，用户可选择按需解析。禁止 RC 强制全库重建。
6. 需要明确：PPTX 中图表数据、SmartArt、图片中的文字、嵌入对象可能不在当前 XML 文本提取范围；渲染可以显示，但语义检索未必命中。

## 5. 对性能的硬约束（初始建议，非实测）

| 条件 | 闸门 / 目标 |
|---|---|
| 检索主路径 | 维持当前 `lexical→fused`，默认没有任何文档渲染和文档重新解析；首批 p95 ≤60ms / p99 ≤100ms，A/B 退化 ≤5% |
| 触发 | 普通 hover 仅现有 metadata/snippet；丰富文本在稳定选择后；页面光栅化只能由更明确的预览动作或已稳定选择、可配置策略触发 |
| 并发 | 文档解析最多 1 个 worker，PDF 页面渲染最多 1 个；旧 generation 弃结果，任务尽可能主动取消 |
| 资源 | 文档文本响应 ≤8KiB；仅当前页 raster；640–768px 宽、像素上限约 1 MP，约 4MiB/bitmap；图像进入现有 48 条 /128MiB GUI LRU，不另设无界缓存 |
| 输入防护 | PDF/PPTX/Office 有界源文件读取/解压预算；加解析耗时/异常降级；对巨大文件和不支持格式快速返回“文字预览/在原程序打开” |
| 缓存 | 键包含对象内容代际 + 页面/幻灯片号 + 渲染宽度 + renderer 版本；缓存容量必须从现有预算分配，不得增长为独立常驻大图缓存 |
| 跨磁盘 | SMB/NAS/HDD 不应因为普通鼠标移动而反复读取整个文档；离线源只显示已有索引证据 |

注意：对取消的文件渲染任务，`generation` 只能保证结果不串台，不能自动中断 OS API 内部正在执行的解析；必须用并发上限、保守文件限额和任务超时降级控制持续资源占用。系统预览处理程序有外部进程内存/CPU 成本，不能算作轻量默认能力。

## 6. GUI 行为范例

```
搜索：发动机

[文件] 2026_技术方案.pptx
       演示文稿内容命中 · (旧索引没有真实页号时不显示)

【右侧预览】
  2026_技术方案.pptx                  [在默认程序中打开]
  来源：演示文稿文本
  片段：……电机与发动机的扭矩曲线…… [高亮实际存在的词]
  其它相关位置：2 处（确有多段时）
  [原版面预览（可选）]
```

新索引完成 slide 定位后：`第 12 张幻灯片 · ...`；若轻量插件或 Shell Handler 能展示该页画面，则在右侧同一预览框显示第 12 张；否则仍显示可信文本片段。

PDF：`第 17 页 · 原文“……发动机的润滑油……”`，预览右侧显示第17页渲染图；原文高亮放在画面上方的文本区，不画未经 PDF 坐标转换验证的页面边框。上一页/下一页只按用户动作生成。

DOCX：`第 3 节 · “……”`（只有真实标题/段位时），无页面编号承诺；文本预览保留前后文及高亮。

XLSX：旧索引显示 `电子表格内容 · “……”`；未来能证明 sheet/cell 时才展示 `Sheet2!B42`。

## 7. 独立实施包及回归

- **PR-1（RC 低风险）**：`Insights.cpp::BuildQuickLook/BuildMatches` 文档类型化说明、片段多条展示、证据同步、保留现有固定预览栏；无渲染器、无索引变更。
- **PR-2（RC 有界请求）**：追加 `DocumentPreview(TextContext)` IPC + 查询端低优先级文档预览 worker；索引有真实 locator 优先，否则保守回退。`ps-ipc` postcard 版本、C++ 解码器、golden fixtures 一起修改。
- **PR-3（RC 或稳定后）**：Windows 单页 PDF 原版面渲染 PoC；使用 `Windows.Data.Pdf` 异步 API，独立于搜索/UI 线程，精确 page-N；通过内存、异常、跨文件兼容性测试后开启。
- **PR-4（vNext）**：PPTX 真实幻灯片顺序、`slide-N` index locator、段级文本 offset sidecar；可选本地 Shell Preview Handler 原版面预览。状态（2026-11-16 核实）：`slide-N` 顺序与 locator **已交付**（`crates/ps-engine/src/office.rs:723` `extract_pptx_sections`，顺序取自 `ppt/presentation.xml` 的 `p:sldIdLst`，上限 `MAX_SLIDES=4096`，测试 `office.rs:3467-3681`）；仅 Shell Preview Handler 原版面预览仍为可选项。
- **PR-5（vNext）**：DOCX 页级排版、XLSX sheet/cell、PDF 文本 bbox 与扫描 OCR bbox 的独立评测。若系统 Preview Handler 可用只作为增强，不能作为跨平台一致性的唯一依赖。

验收样本：同一关键词在 PDF 第 1/17/80 页；PPTX 实际顺序不同于 ZIP 中顺序、含隐藏/重复及不按 `slideN.xml` 编号排序；DOCX 长文档；XLSX 数字/inline-string；PDF 扫描图、加密/破损；500MB 大文件、NAS 离线、快速 ↑↓/query 变更；文件改名/更新后缓存与证据失效。测 `first_result_ms`、`preview_text_p95`、`pdf_page_ready_p95`、峰值 RSS、后台 CPU core-seconds、I/O 字节、取消到实际负载结束时间，不能只看 UI 丢弃结果。

## 8. 参考依据

- [Microsoft Windows.Data.Pdf](https://learn.microsoft.com/en-us/uwp/api/windows.data.pdf)
- [PdfPage.RenderToStreamAsync](https://learn.microsoft.com/en-us/uwp/api/windows.data.pdf.pdfpage.rendertostreamasync)
- [Microsoft IPreviewHandler / Prevhost](https://learn.microsoft.com/en-us/windows/win32/shell/preview-handlers)
- [Microsoft PPTX PresentationML slide 结构](https://learn.microsoft.com/en-us/office/open-xml/presentation/working-with-presentation-slides)
- [Microsoft PresentationDocument.ThumbnailPart](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.packaging.presentationdocument.thumbnailpart)

**最终边界**：本功能必须坚持“先给真实匹配内容，再按需显示真实原版面”。任何时候都不得为了获得一张页面图片延迟检索首屏，也不得用文档封面假冒命中的幻灯片。
