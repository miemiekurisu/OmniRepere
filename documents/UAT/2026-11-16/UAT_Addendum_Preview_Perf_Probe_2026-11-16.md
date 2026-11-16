# UAT Addendum — 文档预览性能补测（PR-2/PR-3 验收指标闭环，2026-11-16 14:34–14:50 CST）

**性质**：在用户正在使用的 staging 实例上补测方案 §7 明确要求、但既有 UAT 尚未记录的三个指标：
\preview_text_p95\（含 locator 重解析路径）、\pdf_page_ready_p95\（真实像素渲染）、取消到 worker 释放的延迟。
**约束**：不重启进程、不重索引、不创建窗口、不操作真实鼠标键盘；全部为只读探针。

## 1. 制品

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | \dedb877\（本轮无代码改动，仅补测与记录） |
| staging GUI SHA-256 | \$sha\ |
| staging \ps.exe\ SHA-256 | \$psha\ |
| staging \personal-indexd\ SHA-256 | \$idxsha\ |
| staging \personal-queryd\ SHA-256 | \$qsha\ |
| 进程 | OmniRepere 91208 · personal-indexd 17596 · personal-queryd 124660 · personal-searchd 85144 |
| 路径 | 全部 \_tmp/staging/OmniRepere/Release/\ |

## 2. \preview_text_p95\ —— 正文前缀路径（无 locator）

命令：\ps.exe <cfg> doc-preview <path> --rounds 20 --warmup 3\
原始输出：\_tmp/staging-logs/preview-perf-20261116/docpreview-{pptx,pdf,xlsx}.txt\

| 类型 | 样本 | p50 | p95 | p99 | status | source | segments |
| --- | ---: | ---: | ---: | ---: | --- | --- | ---: |
| PPTX | 20 | 2.503 ms | **2.957 ms** | 3.203 ms | Ok | BodyPrefix | 1 |
| PDF | 20 | 2.711 ms | **3.540 ms** | 3.589 ms | Ok | BodyPrefix | 1 |
| XLSX | 20 | 2.652 ms | **3.255 ms** | 3.268 ms | Ok | BodyPrefix | 1 |

说明：无 locator 时命中已索引正文前缀，不触发重新解析；这是 GUI 默认（证据句）路径的真实成本。

## 3. \preview_text_p95\ —— locator 重解析路径

命令：\ps.exe <cfg> doc-preview <path> --locator <page:N|slide:N> --rounds 15 --warmup 2\

| 目标 | locator | 样本 | p50 | p95 | p99 | status | source | segments | more |
| --- | --- | ---: | ---: | ---: | ---: | --- | --- | ---: | ---: |
| PPTX 述职报告 | \slide:1\ | 15 | 46.718 ms | **121.657 ms** | 121.657 ms | Ok | Reparse | 1 | 0 |
| PPTX 述职报告 | \slide:9\ | 15 | 52.525 ms | **64.333 ms** | 64.333 ms | Ok | Reparse | 1 | 0 |
| PDF 知识图谱调研 | \page:1\ | 15 | 69.267 ms | **83.297 ms** | 83.297 ms | Ok | Reparse | 3 | 8 |
| PDF 知识图谱调研 | \page:7\ | 15 | 64.684 ms | **82.188 ms** | 82.188 ms | Ok | Reparse | 3 | 8 |

说明：locator 路径按页/张重新解析容器，p95 落在 64–122 ms；\more=8\ 表示该页还有 8 个未返回的匹配段（\MAX_PREVIEW_SEGMENTS\ 截断如实上报）。PPTX \slide:1\ 的 121.7 ms 是冷读 ZIP 目录的首次成本，重复轮 p50 46.7 ms。

## 4. \pdf_page_ready_p95\ —— 真实页面像素渲染

探针：\_tmp/scripts/pdf-smoke/pdf-smoke.exe\（链接 \pps/ps-gui-native/insights/PdfPageRender.cpp\，该文件自 \c87a908\ 后未改动；宽度取 \PdfRenderMaxWidth=768\，与 GUI 一致）。
源文件位于 Z: 网络盘，故首开包含网络延迟。

| 轮次 | 结果 | 尺寸 | 像素字节 | 耗时 |
| --- | --- | --- | ---: | ---: |
| 1（冷） | ok | 768×1086 | 3,336,192 | **620 ms** |
| 2 | ok | 768×1086 | 3,336,192 | 413 ms |
| 3 | ok | 768×1086 | 3,336,192 | 396 ms |
| 4 | ok | 768×1086 | 3,336,192 | 412 ms |
| 5 | ok | 768×1086 | 3,336,192 | 409 ms |

- 冷启动 620 ms、热态 396–413 ms，均远低于 \PdfRenderTimeoutMs=2500\ 与 GUI \DefaultPreviewDeadlineMs=2500\。
- 负路径同轮验证：缺失文件 \step=1\ 失败（17–43 ms），预置取消令牌 \cancelled=1\ 不产出像素。
- 输出：\_tmp/staging-logs/preview-perf-20261116/pdf-page-ready.txt\

## 5. 取消到 worker 释放延迟

命令：\doc-preview <pdf> --locator page:7 --cancel-after-ms 5\
结果：\status=Ok preview_ms=47.970\，\ck="cancelled 1 preview(s)" ack_ms=0.323\。
daemon 侧落地记录（\indexd.log\）：\document preview cancel released its worker token request_id=14696186442531648294 latency_ms=42\。

即：取消 ack 0.32 ms，解析 worker 真正释放 42 ms（本次为 PDF 单页重解析）。原始输出 \_tmp/staging-logs/preview-perf-20261116/cancel-probe.txt\。

## 6. 同窗口资源占用（151.7 s，14 次采样）

原始数据：\_tmp/staging-logs/previewperf-post-20261116/\（\summary.json\、\monitor.csv\）

| 进程 | WS 峰值 | Private 峰值 | 窗口 CPU 增量 | 读字节 | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 371.08 MB | 348.25 MB | 2.31 s | 16.67 MB | 48 | 630 |
| personal-queryd | 205.01 MB | 170.83 MB | 0.00 s | 2.26 KB | 13 | 564 |
| personal-searchd | 7.75 MB | 2.16 MB | 0.00 s | 0 | 3 | 83 |
| OmniRepere | 78.65 MB | 79.32 MB | 0.03 s | 0 | 39 | 842 |

- 重启 **0 次**；\pending=0 / heavy=0 / heavy_in_flight=0\，\object_docs=141161\、\content_docs=1293363\ 与压测基线一致。
- \parse_failures=319\、\xtract_errors_session=0\ 未增长。
- 日志：\indexd.log\ ERROR \
otify\ 4 条（UNC \rror 64\，KI-2026-11-14-07）、WARN \lopdf\ 570 条（未升级为抽取失败）。
- 模型 \eady 6/6\：bge 已装载 · ocr/clip/vlm 工件就绪按需装载 · picodet 已装载 · asr 已装载。
- 空闲 5 分钟 CPU 目标仍未达成：本窗口 indexd 约 1.5% 单核（KI-2026-11-16-06 继续挂账）。

## 7. 六项后补要求状态（本轮复核，未改动）

\documents/UAT/2026-11-16/UAT_SixFollowUps_Final_Recheck_2026-11-16.md\ 记录的九组探针在 \*recheck4*\ 复跑结果：

| case | 断言 |
| --- | ---: |
| docpreview | 84 |
| duplicate | 256 |
| duplicateactions | 35296 |
| expcache | 1019 |
| preferences | 112 |
| resultmenu | 10401 |
| resultmenu-native | 27 |
| rownavigation | 67 |
| statusline | 1316 |
| **合计** | **48578 / 0 failed** |

仍未闭环的只有一项**人工鼠标验收**：重复组内右键某个副本 →「删除当前文件」→ 该组保持展开（需要真实鼠标，自动化已覆盖语义：\duplicateactions\ 35296/0）。