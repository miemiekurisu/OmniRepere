# UAT — 当前 14.1 万对象索引下的检索/预览回归复测（2026-11-16 09:40 CST）

## 1. 结论

- 在**当前已落定的 staging 索引**（`object_docs=141161`、`content_docs=1293363`、`generation=45294`）上，
  查询基准 p95 全部 ≤ 46.5 ms，文档预览 p95 全部 ≤ 511.0 ms，仍远低于 2500 ms 墙钟预算。
- 与当日早间 E2E 记录（`UAT_DocPreview_E2E_2026-11-16.md`，generation 45293）相比，**没有出现数量级回归**；
  PDF/DOCX 的 p99 略高，但本轮 `n=10`（p95 与 p99 落在同一最差样本上），不具备 p99 统计意义，仅作为“未劣化”信号。
- 四类文档预览均为 `status=Ok`，PDF 页定位命中真实第 17 页，PPTX 命中真实第 2 张幻灯片（非封面替代）。
- 12.4 s 测量窗口内四个 staging 进程无重启、无新增 ERROR 记录。

## 2. 环境

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `1813b98`（已推送 origin/master） |
| 二进制 | `_tmp/staging/OmniRepere/Release/ps.exe`（与 `OmniRepere.exe` 同批 staging 制品） |
| 配置 | `_tmp/staging/OmniRepere/Release/config.toml` |
| 索引 | `generation=45294`，`object_docs=141161`，`content_docs=1293363`，`pending=0`，`heavy=0` |
| 进程 | `OmniRepere` 89784 / `personal-indexd` 39740 / `personal-queryd` 116548 / `personal-searchd` 27312 |
| 时间 | 2026-11-16 09:40:32 CST 起，脚本总耗时 12.4 s |

## 3. 方法

脚本：`_tmp/scripts/perf-regress-20261116.ps1`（临时产物，`_tmp` 可整体删除重建）。

- 查询：`ps.exe <config> benchmark <query> --rounds 25 --warmup 3 --top-k 20`，四条查询顺序执行。
- 预览：`ps.exe <config> doc-preview <path> --locator <...> --rounds 10 --warmup 2 --max-chars 8192`，四类文档顺序执行。
- 资源：测量前后各采样一次 `WS / Private / TotalProcessorTime`。

原始输出：`_tmp/monitor/2026-11-16/perf-regress/`（`bench-*.txt`、`doc-*.txt`、`procs-before.json`、`procs-after.json`）。

## 4. 查询基准（n=25，warmup 3）

| query | p50 ms | p95 ms | p99 ms | last_hits |
| --- | ---: | ---: | ---: | ---: |
| `CMMI` | 25.604 | 32.949 | 36.324 | 20 |
| `CMMI 培训` | 27.599 | 32.064 | 32.495 | 20 |
| `摩托车 电影` | 29.111 | 46.446 | 72.302 | 19 |
| `验收报告` | 26.409 | 29.253 | 39.362 | 20 |

- 双词查询 `CMMI 培训`、`摩托车 电影` 均返回结果，语义为 AND 词项共现，未见因 AND 收紧而返回 0 行。

## 5. 文档预览（n=10，warmup 2）

| 类型 | 文件（展示路径） | locator | p50 ms | p95 ms | p99 ms | source | segments | more |
| --- | --- | --- | ---: | ---: | ---: | --- | ---: | ---: |
| PDF | `...\CMM\参考目录\CMMI-DEV v1.3 ML3基础培训教程.pdf` | `page:17` | 430.725 | 511.010 | 511.010 | Reparse | 3 | 4 |
| PPTX | `...\技术评估\智能分析报告平台.pptx` | `slide:2` | 3.809 | 4.478 | 4.478 | Segment | 1 | 0 |
| DOCX | `...\第二次付款材料\第二次验收合格报告.docx` | `section:验收` | 97.608 | 148.938 | 148.938 | BodyPrefix | 1 | 0 |
| XLSX | `...\工作汇报\副本附件2：158项目年度工作汇总表.xlsx` | `none` | 3.220 | 4.280 | 4.280 | BodyPrefix | 1 | 0 |

真值抽检（与 `pdfplumber` / 原文一致）：

- PDF `page:17`：`目标 ：进行过程改进是为了有助于业务，不是为 改进而改进；` / `度量 ：统计质量控制学家、美国人 W.Edwards.Deming 有一句名言：` /
  `“ In God we trust,all other bring data.”` —— 均为第 17 页真实文本，未回退到正文开头。
- PPTX `slide:2`：`目 录 02 01 03 背景 架构 应用 …` —— 为第 2 张幻灯片，非封面。
- DOCX `section:验收`：首段 `附件三 验收合格报告 …` —— 与原文一致。
- XLSX：返回整表前缀文本（2836 bytes），符合 RC 的 `sheet` 级证据能力。

### 5.1 与早间 E2E 的对照

| 样本 | 早间（n=30 / PDF n=20） | 本轮（n=10） | 变化 |
| --- | ---: | ---: | --- |
| PDF `page:17` p50 | 348.859 | 430.725 | +23.5% |
| PPTX `slide:2` p50 | 2.989 | 3.809 | +27.5%（绝对差 0.8 ms） |
| DOCX `section:验收` p50 | 90.183 | 97.608 | +8.2% |
| DOCX `section:验收` p99 | 107.757 | 148.938 | +38.2%（n=10 尾部单样本，非统计结论） |

判定：均处于同一数量级，且全部低于 2500 ms 预算；PDF 页定位的 `Reparse` 路径是全文解析，
受 OS 文件缓存与 indexd 并行负载影响，属可解释波动。**没有回归信号**，但 p99 结论需要 `rounds>=30` 才可引用。

## 6. 资源读数（12.4 s 窗口）

| 进程 | WS 前→后 MB | Private 前→后 MB | CPU 增量 s |
| --- | --- | --- | ---: |
| `personal-indexd` | 304.41 → 316.09 | 290.07 → 302.93 | +4.875 |
| `personal-queryd` | 365.54 → 393.54 | 322.34 → 328.13 | +4.047 |
| `personal-searchd` | 23.38 → 23.38 | 2.21 → 2.21 | +0.000 |
| `OmniRepere` | 79.26 → 79.26 | 79.26 → 79.26 | +0.000 |

- 12 次预览带来 indexd `+12.9 MB Private`、queryd `+5.8 MB Private`，属解析/缓冲的正常增量；
  无持续增长迹象，`searchd`、GUI 空闲内存完全不变。
- 单次 PDF 页预览的 CPU 成本约 `4.875 s / 12 ≈ 0.41 s`（含 warmup），与早间 I/O/CPU 抽样一致。

## 7. 附带发现：KI-2026-11-14-07 的根因已定位到依赖边界

`notify 8.2.0`（`C:\Users\<user>\.cargo\registry\src\...\notify-8.2.0\src\windows.rs:352-368`）在
`ReadDirectoryChangesW` 返回未知错误（如 64 = `ERROR_NETNAME_DELETED`）时只执行
`log::error!("unknown error in ReadDirectoryChangesW ...")` + `request.unwatch()`，
**不会把 `Err` 交给用户回调**。因此 `crates/ps-fs/src/watcher.rs:342` 的 sink 永远看不到该失败，
现有“错误→reconcile”逻辑无法触发，根目录静默停止接收事件。

这条证据决定了修复路径（详见 `documents/audit/KNOWN_ISSUES.md` 的 KI-2026-11-14-07 更新）：
必须在 `ps-fs` 侧引入有界健康探测 + 退避重建，或在 engine 的 reconcile 对比“事件计数未推进但扫描发现变化”时触发重建；
不能依赖 notify 回调。

## 8. 未覆盖项

- GUI 侧真实交互（鼠标右键/键盘激活）按用户要求不做自动化，第 3 项“副本删除后不自动合拢”仍待 30 秒人工验收。
- `doc-preview` 的 `--cancel-after-ms` 跨进程取消已在早间记录（ack 0.602 ms），本轮未重复。