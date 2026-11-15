# UAT — staging 文档预览 E2E、查询延迟与资源读数（2026-11-16）

**性质**：Release 文档命中预览增量实施方案（PR-2 / PR-3 / PR-4）的活体验收记录，使用保值的压测索引，不重索引。
**环境**：`_tmp/staging/OmniRepere/Release`，`config.toml`；`generation object=45293 content=44768`。

## 1. 基线

- 索引：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、
  `heavy_done=20557`、`parse_failures=319`、`census_settled=true`。
- 6 个 root 原样保留（`Z:\Library\电影\Other\zhcn`、`z:\OneDrive\`、`_tmp\uat\scanprobe`、
  `E:\Pictures`、`Z:\Library\电影3\Paranormal Activity (2007)`、`Y:\data1\complete\music`）。
- 模型：`models ready 6/6`；`bge` 已装载、`ocr` 工件就绪按需装载、`picodet` 已装载、
  `clip` 工件就绪按需装载、`vlm` 工件就绪按需装载、`asr` 已装载。
- 进程：`personal-indexd` PID 122520、`personal-queryd` PID 16756、`personal-searchd` PID 107468；
  未启动 GUI，探针未创建窗口，未影响真实鼠标键盘与窗口激活。

## 2. 方法

- `ps.exe <config> doc-preview <PATH> --locator <...> --rounds N --warmup 3 --max-chars 8192`，四类文档顺序执行，避免互相争抢。
- 同期资源监控：`tools/gui-verify/Monitor-Staging.ps1 -Configuration Release -Label e2e-docpreview-run2 -DurationSeconds 150 -IntervalSeconds 3`。
- PDF 单页渲染：`OmniRepere.exe --logic-probe --case pdfpage --out _tmp\probe\pdfpage-20261116.txt`（无窗口）。

## 3. 预览延迟（2026-11-16 03:44–03:45 CST）

| 类型 | 文件 | locator | rounds | source | p50 ms | p95 ms | p99 ms | status |
| --- | --- | --- | ---: | --- | ---: | ---: | ---: | --- |
| PDF | `CMMI-DEV v1.3 ML3基础培训教程.pdf` | `page:3` | 20 | Reparse | 432.898 | 525.405 | 561.570 | Ok |
| PPTX | `智能分析报告平台.pptx` | `slide:2` | 30 | Segment | 2.989 | 3.773 | 3.903 | Ok |
| DOCX | `第二次验收合格报告.docx` | `section:验收` | 30 | BodyPrefix | 90.183 | 104.665 | 107.757 | Ok |
| XLSX | `模型报告.xlsx` | `none` | 30 | BodyPrefix | 3.258 | 3.703 | 3.917 | Ok |

- 四类全部 `status=Ok`；最慢的 PDF 页定位为全文重解析（`source=Reparse`），p99 561.570 ms，仍低于 2500 ms 墙钟预算。
- PPTX 返回 `slide-2` 真实幻灯片文本，验证 PR-4 的 `slide-N` 顺序。
- 原始输出：`_tmp/probe/docpreview-e2e-20261116/{pdf,pptx,docx,xlsx}-run2.txt`。

## 4. 取消延迟（跨进程）

```text
doc-preview-cancel ... request_id=11307524495713836397 cancel_after_ms=100
preview_ms=134.024 ack="cancelled 1 preview(s)" ack_ms=0.602
```

- 引擎日志 `indexd.log:5506`：`document preview cancel released its worker token ... latency_ms=32`。
- 取消命中 in-flight 预览，32 ms 释放 worker token。原始输出：`_tmp/probe/docpreview-e2e-20261116/cancel-100ms.txt`。

## 5. 同期查询延迟

`ps.exe benchmark <query> --rounds 50 --warmup 5 --top-k 20`（generation 45293）：

| query | p50 ms | p95 ms | p99 ms | last_hits |
| --- | ---: | ---: | ---: | ---: |
| `中兴` | 37.006 | 43.752 | 93.413 | 19 |
| `report` | 21.099 | 26.981 | 34.651 | 20 |
| `CMMI DEV` | 27.828 | 33.776 | 77.319 | 20 |

## 6. 资源读数（150 s 窗口，32 个采样）

| 进程 | peak Working Set MB | peak Private MB |
| --- | ---: | ---: |
| `personal-indexd` | 349.92 | 332.50 |
| `personal-queryd` | 240.33 | 175.97 |
| `personal-searchd` | 7.75 | 2.15 |

- `restarts=0`；`warn_error_records`：`indexd.log WARN lopdf: 601`（既有索引期累计，与预览无关）。
- 监控目录：`_tmp/staging-logs/e2e-docpreview-run2-20261116-034352`（`summary.json`、`monitor.csv`、`system-cpu.csv`）。

## 7. PDF 单页渲染（PR-3，无窗口探针）

- 结果：`LOGICPROBE_RESULT case=pdfpage passed=49 failed=0`。
- 覆盖：fixture 可达、页面真实渲染且保留内容像素、请求宽度保持、高度受上限约束、越界页拒绝、预先取消立即返回、
  缺失文件在 open 步骤失败、页码边界与目标尺寸计算。原始输出：`_tmp/probe/pdfpage-20261116.txt`。

## 8. 本轮新发现

- `KI-2026-11-16-01`：CLI `doc-preview` 无法按路径解析折叠重复组中的非代表副本；GUI 不受影响。详见
  `documents/audit/KNOWN_ISSUES.md`。

## 9. 结论

- PR-2 文本预览、PR-3 PDF 单页渲染探针、PR-4 PPTX 幻灯片顺序在 staging 活体全部通过。
- 四类文档预览 p99 均低于 2500 ms 预算；取消可命中 in-flight 预览并快速释放 worker。
- 150 s 监控无重启、无新增错误；索引计数与 generation 未变化，未改索引结构，不需要重索引。

## 10. KI-2026-11-16-01 修复与六副本复核（2026-11-16 04:41 CST）

制品：`_tmp/staging/OmniRepere/Release/ps.exe`（重新构建后覆盖）。索引未改动：
generation object=45293、`object_docs=141161`、`content_docs=1293363`、`pending=0`、
`heavy=0`。后台仍是 PID 122520 / 16756 / 107468 的原实例。

组 `cb369a9d88f52d84f9175801e5c8f4df643fe39ea286e9278bf5bccf4633ea94`，
`group` 返回 6 个物理副本。逐条
`ps.exe <config> doc-preview "<path>" --locator page:1 --rounds 1 --warmup 0`：

| # | guid 后缀 | object_id | status / source | p50 ms | segments |
| --- | --- | --- | --- | ---: | ---: |
| 1 | `CMM\参考目录`（代表） | #1377b8b51b9ef540 | Ok / Reparse | 475.365 | 3 |
| 2 | `CMM\CMMI3\组织级财富库\培训经验库` | #f3aac4ed2d07cbe2 | Ok / Reparse | 491.936 | 3 |
| 3 | `CMM\CMMI3\组织级工作区\...\培训教材` | #f9886d3227999a84 | Ok / Reparse | 431.100 | 3 |
| 4 | `SVN_NEW\CMM\参考目录` | #7073b6e6b29a0b45 | Ok / Reparse | 437.898 | 3 |
| 5 | `SVN_NEW\CMM\CMMI3\组织级工作区\...\培训教材` | #18ce840a8e03c03d | Ok / Reparse | 529.066 | 3 |
| 6 | `SVN_NEW\CMM\CMMI3\组织级财富库\培训经验库` | #f2a857153e6fe65f | Ok / Reparse | 454.987 | 3 |

修复前第 5、6 条返回 `no indexed row matches ... 8 duplicate group(s) expanded,
last rejected: invalid request: EmptyPath`；修复后全部 Ok，且每条返回的就是该副本
自己的 `object_id`（引擎 `preview_reparse` 的 path→object 比对成立）。

回归检查：

- 代表路径 `--locator page:3 --rounds 3 --warmup 1`：p50 272.697 / p95 323.252 /
  p99 323.252 ms，`status=Ok source=Reparse segments=1 more=0`。
- 不存在路径：仍返回 `error: no indexed row matches`，`expanded` 受 8 封顶，
  不产生请求风暴。

静态与单元验证：`cargo test -p ps-cli -j 1` 51 passed；`cargo fmt --all -- --check`
EXIT=0；`cargo clippy -p ps-cli --all-targets -- -D warnings` EXIT=0。
新增单测：`group_lookup_tokens_prefers_the_named_file_and_caps_the_count`、
`find_group_copy_reaches_a_copy_outside_the_sample_window`，以及既有
`find_preview_copy_*` / `find_duplicate_copy_*` 全部保持通过。

## 11. 方案 §7 验收补测（2026-11-16 05:50-06:05 CST）

制品与后台未重启：`_tmp/staging/OmniRepere/Release/ps.exe`，generation 45293，
PID 122520 / 16756 / 107468。探针不创建窗口，不影响真实鼠标键盘。

### 11.1 PDF 同关键词页定位（page 1 / 17 / 80）

文件：`Z:\OneDrive\Backup\tysx\Project\CMMI3\CMMI_SVN\CMM\参考目录\CMMI-DEV v1.3 ML3基础培训教程.pdf`
（213 页，4,304,582 B，object `#5dcfca2d6becd796`）。命令
`doc-preview --locator page:N --rounds 5 --warmup 1 --max-chars 8192`。

| locator | p50 ms | p95 ms | p99 ms | status / source | segments | more | 返回片段（与 pdfplumber 真值一致） |
| --- | ---: | ---: | ---: | --- | ---: | ---: | --- |
| `page:1` | 353.571 | 364.209 | 364.209 | Ok / Reparse | 3 | 2 | `- 适用于 CMMI - Dev` / `v1.3` / `V2011.07.1005` |
| `page:17` | 348.859 | 440.344 | 440.344 | Ok / Reparse | 3 | 4 | `目标 ：进行过程改进…` / `度量 ：…W.Edwards.Deming…` / `“ In God we trust…` |
| `page:80` | 344.722 | 376.157 | 376.157 | Ok / Reparse | 3 | 0 | `CMMI 基础培训` / `－第 5 讲` / `模型规范` |

- 三页均定位到真实页码，未出现“回退到正文开头”；p99 440.344 ms，低于 2500 ms 墙钟预算。
- 真值核对：`pdfplumber 0.11.9` 提取对应页文本，与返回片段一致（脚本 `_tmp/scripts/pdf_truth.py`）。

### 11.2 单次预览的 I/O 与 CPU 核秒（page:17，5 rounds + 1 warmup）

对 `personal-indexd`（PID 122520）取前后快照：`GetProcessIoCounters`（`_tmp/scripts/IoCounters.ps1`）
与 `TotalProcessorTime`。

| 指标 | 6 次调用合计 | 每次平均 | 说明 |
| --- | ---: | ---: | --- |
| wall | 2,900.1 ms | 483.4 ms | 含 IPC 往返与预热 |
| CPU | 2.156 s | 0.359 s | 解析在 indexd 进程内 |
| 读字节 | 26,363,442 B | 4,393,907 B（4.19 MiB） | 源文件 4,304,582 B |
| 读操作 | 294 | 49 | 顺序读，无随机读风暴 |

- 结论：每次 `Reparse` 完整读取该 PDF 一次（读放大 ≈ 1.02 倍），没有重复读取或整目录扫描。

### 11.3 代码审计：`preview_reparse` 的读取上限

- `crates/ps-engine/src/lib.rs:10690` 传入 `content::ContentLimits::default()`。
- `crates/ps-engine/src/content.rs:42` `DEFAULT_MAX_FILE_BYTES = 25 * 1024 * 1024`；
  `:141` 用 `take(max_file_bytes + 1)` 只读前缀，`:134` 之后所有分支共用该字节数。
- 索引路径同口径：`crates/ps-engine/src/indexer.rs:4441-4455`。
- `crates/ps-engine/src/lib.rs:10230-10232`：`record.seg_count == 0` 时直接 `NoText`，
  不打开源文件。
- 结论：单次预览读上限 = 25 MiB + 1 B，注释与实际一致，无无界读取。

### 11.4 超大 PDF：25 MiB 上限的真实后果（新增 KI-2026-11-16-02）

两个已索引的大文件（`--locator page:1 --rounds 1 --warmup 0`，I/O 取 indexd 前后差）：

| 文件 | 大小 B | object | status | p50 ms | indexd 读增量 B |
| --- | ---: | --- | --- | ---: | ---: |
| `C++ Primer Plus（第6版）_中文版_带书签_超清.pdf` | 264,784,397 | `#eac31782fd3daa3f` | NoText | 3.150 | 41,288 |
| `《自己动手实现Lua…》_张秀宏_2018-9-27.pdf` | 219,263,766 | `#725a945374b3d76f` | NoText | 7.144 | 61,895 |

- 读增量只有索引库的几十 KB：预览在 `seg_count == 0` 处返回，**根本没有打开源文件**，
  因此不会因超大文件产生巨量 I/O 或长时间占用解析线程。
- 但正文索引为空：根因是前缀截断后 PDF 无法解析。
- 根因实测：取 Lua 书前 25 MiB + 1 B，`pypdf 6.10.2` 解析失败
  （`PdfReadError: Cannot find Root object in pdf`）；完整文件解析成功，424 页，首页有文本层。
  同一套 `strict: true` 的 `Document::load_mem_with_options`（`crates/ps-engine/src/pdf.rs:74`）
  在截断字节上必然失败 → `PdfError::Parse` → `seg_count = 0`。
- 规模：`Z:\OneDrive\文档` 下 1,621 个 PDF 中有 100 个 > 25 MiB（6.2%）走这条路径；
  OneDrive 根还有书籍以外的 PDF，实际占比按根统计会更高。
- 影响与修复方向见 `documents/audit/KNOWN_ISSUES.md` 的 `KI-2026-11-16-02`。

### 11.5 未能在活体复现的样本（如实记录）

- 加密 PDF：索引中没有已知加密样本；新增样本会改变压测索引的 generation，按“保留压测索引”
  约定不做。解析路径已由单测覆盖（`crates/ps-engine/src/pdf.rs:649`、`:671`、`:886`）。
- NAS 离线：`Z:` / `Y:` 是映射网络盘，断开连接会破坏既有压测资产。代码路径已审计：
  `canonicalize` 失败或元数据不可读时返回 `PreviewReparse::Fallback`
  （`crates/ps-engine/src/lib.rs:10659-10679`），客户端收到索引前缀而不是 IPC 错误。
- 500 MB 夹具：结论已由 264 MB 实测覆盖——更大的文件只会更快返回 `NoText`，
  因为根本不会读取源文件。

### 11.6 结论

- 方案 §7 的可测文档样本全部跑通：PDF 页定位 1/17/80、PPTX 真实顺序 `slide:2`、
  DOCX 长文档、XLSX `none`；取消与墙钟预算、I/O 与 CPU 均有实测读数。
- 新发现 1 个 P2：`KI-2026-11-16-02`（> 25 MiB 容器文档正文索引为空）。
  本轮只记录，不改代码，未改索引结构，**不需要重索引**。
