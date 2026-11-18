# UAT 补充 — PR-3 真实 PDF 单页渲染延迟（2026-11-18）

**环境**：staging `_tmp/staging/OmniRepere/Release`（v36 制品，进程在跑）
**探针**：`OmniRepere.exe --logic-probe --case pdfpagepath --path <pdf> --out <txt>`
**样本**：`Z:\OneDrive\文档\书籍\C++ Primer Plus（第6版）_中文版_带书签_超清.pdf`（264,784,397 B）
**渲染**：第 1 页，`PdfRenderMaxWidth`（768 px 宽），warmup 2 轮 + 10 轮计量

## 结果

```
PDFPAGE_TIMING path="Z:\OneDrive\文档\书籍\C++ Primer Plus（第6版）_中文版_带书签_超清.pdf"
               rounds=10 failures=0 p50_ms=165.279800 p95_ms=167.260400
LOGICPROBE_RESULT case=pdfpagepath passed=3 failed=0
```

| 指标 | 实测 |
|---|---|
| `pdf_page_ready_p95`（真实 264 MB PDF，热缓存） | **167.3 ms** |
| `pdf_page_ready_p50` | 165.3 ms |
| 失败轮次 | 0 / 10 |

## 口径说明

- 这是**页面光栅渲染**路径（`Windows.Data.Pdf` + `RenderToStreamAsync` + WIC），
  不是文本预览通道；不与 `preview_text_p95` 混算。
- 此前 2026-11-16 的补充报告已记录 396–413 ms（热）/ 620 ms（冷）一档；
  本次同一 v36 制品在更大文件上重复测得 165–167 ms，说明读数受文件结构、
  页码布局与 OS 缓存影响，报告应同时保留两档。
- 探针只做渲染与取消，不写业务索引；不改变 staging 压测基线索引。