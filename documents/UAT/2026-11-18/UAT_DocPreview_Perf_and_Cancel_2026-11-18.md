# UAT Addendum — 文档命中预览重测与取消闭环（2026-11-18 09:00–09:07 CST）

**性质**：在用户正在使用的 staging 实例上，对 `documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md` 的 PR-2/PR-3 指标做一次现行制品重测，并把 KI-2026-11-14-05（预览取消）从“ack 有回包”升级为“worker 真正释放”的日志证据。
**约束**：只读探针；不重启进程、不重索引、不创建窗口、不操作真实鼠标键盘。

## 1. 制品与环境

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `d352564`（仅文档提交；二进制等价于 `a5090b3`） |
| staging manifest | `_tmp/build/staging-manifest-release.json`（commit `a5090b3…`，dirty=true） |
| staging 根 | `_tmp/staging/OmniRepere/Release` |
| 运行进程 | OmniRepere 127932 · personal-indexd 108408 · personal-queryd 126276 · personal-searchd 25052 |
| 进程占用（探针前） | GUI 82.8 MB WS · indexd 330.4 MB · queryd 250.9 MB · searchd 8.1 MB |
| 索引状态 | 终态，`pending=0 heavy=0 heavy_in_flight=0 census_settled=true paused=false`，generation=45352 |
| 原始输出 | `_tmp/staging-logs/docpreview-20261118/*.txt` |

## 2. `preview_text_p95` — 正文前缀路径（无 locator）

命令：`ps.exe <cfg> doc-preview <path> --rounds 20 --warmup 3`

| 类型 | 文件 | locator | 样本 | p50 | p95 | p99 | status | source | segments | more |
| --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- | ---: | ---: |
| DOCX | `第二次验收合格报告.docx` | none | 20 | 2.187 ms | **2.606 ms** | 3.020 ms | Ok | BodyPrefix | 1 | 0 |

说明：无 locator 时直接返回已索引正文前缀（963 B），不触发重新解析；这是 GUI 默认（证据句）路径的真实成本。

## 3. `preview_text_p95` — locator 重解析路径

命令：`ps.exe <cfg> doc-preview <path> --locator <page:N|slide:N|section:Sheet1!A1> --rounds 20 --warmup 3`

| 类型 | 文件 | locator | 样本 | p50 | p95 | p99 | status | source | segments | more |
| --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- | ---: | ---: |
| PDF | `知识图谱深度调研报告.pdf` | `page:3` | 20 | 59.455 ms | **65.974 ms** | 74.131 ms | Ok | Reparse | 3 | 18 |
| PPTX | `述职报告.pptx` | `slide:2` | 20 | 45.785 ms | **54.304 ms** | 63.895 ms | Ok | Reparse | 1 | 0 |
| XLSX | `模型报告.xlsx` | `section:Sheet1!A1` | 20 | 29.481 ms | **42.594 ms** | 50.088 ms | Ok | Reparse | 3 | 23 |

说明：

- 三个 locator 路径 p95 为 42.6 ms / 54.3 ms / 66.0 ms，均低于方案 §7 的 `preview_text_p95 < 150 ms` 门槛。
- PDF `more=18`、XLSX `more=23` 是 `MAX_PREVIEW_SEGMENTS=3` 截断后的真实剩余匹配段数，未伪报。
- XLSX `section:Sheet1!A1` 按单元格锚点返回原始单元格文本（`,` 分隔的数值串），定位正确但可读性一般；这是 PR-5 已交付的“首文本单元锚点”，不是 vNext 的“精确 cell 坐标”。
- 与 2026-11-16 同一制品族的旧读数（PDF p95 83.3 ms / PPTX p95 121.7 ms）相比，本次读数更低；差异来自缓存与文件集，不能据此宣称性能提升，仅作为现行基线。

## 4. KI-2026-11-14-05 取消闭环 — 本轮新证据

命令：`ps.exe <cfg> doc-preview <pdf> --locator page:3 --cancel-after-ms 5`

| 项 | 值 |
| --- | --- |
| request_id | `16313010792520391514` |
| preview 返回耗时 | 27.010 ms |
| cancel ack | `cancelled 1 preview(s) under 16313010792520391514`（0.315 ms） |
| indexd 日志 | `2026-11-18T01:06:16.312550Z INFO ps_engine: document preview cancel released its worker token request_id=16313010792520391514 latency_ms=20` |
| 返回帧 | `status=Ok source=BodyPrefix segments=1` |

**为什么 `status=Ok` 不是“取消失败”**：按 `crates/ps-engine/src/lib.rs::document_preview_controlled` 与 `preview_terminal_content` 的设计，取消/超时一律降级为**终止性正常帧**，优先返回命名位置的 Tier-0 内容，否则返回有界正文前缀；不允许把取消变成 IPC 错误。因此 `Ok/BodyPrefix` 正是取消后的设计返回值。

**真正的验收证据**是 `document preview cancel released its worker token`：该行由 `end_preview_token` 在 token 真正 deregister 后打印，`latency_ms` 是 cancel 时刻到 worker 释放解析槽的实测延迟。本轮 20 ms（cancel 在 5 ms 发出，总 preview 27 ms），说明 worker 没有把整页重新解析跑完。

补充：上一轮同一探针（request_id `14314441968064675933`）日志为 `latency_ms=41`；两次都 < 50 ms。

## 5. PR-5 交付边界（不夸大）

| 能力 | 状态 |
| --- | --- |
| XLSX 段落锚点 `SheetN!<cell>` | 已交付（`93e3113`，KI-2026-11-13-03） |
| DOCX 标题分节 | 已交付 |
| OCR bbox 几何 | 已交付 |
| DOCX 视觉页码锚点 | vNext，未交付 |
| PDF 文本层 bbox（精确高亮矩形） | vNext，未交付 |
| XLSX 精确单元格坐标几何 | vNext，未交付 |
| PPTX 原版面渲染 / Shell Preview Handler | vNext，未交付 |

## 6. 本轮日志卫生

探针窗口（2026-11-18T00:55–01:10Z）内：`daemon.log` 0 条 ERROR/WARN，`queryd.log` 0 条，`indexd.log` 0 条新增（历史 2264 条 WARN 为 lopdf 旧 PDF 告警，非本轮产生）。无进程重启、无 PID 变化。
