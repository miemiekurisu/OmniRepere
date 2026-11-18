# UAT — staging 空闲采样与索引终态复核（2026-11-18 08:48）

采集方式：`tools/gui-verify/Monitor-Staging.ps1 -Label stage-audit-20261118b -DurationSeconds 180 -FullLogScan`。
采样窗口 186.7 s，17 个采样点，全部落在同一个进程世代内（无重启）。原始 CSV 位于 `_tmp/staging-logs/stage-audit-20261118b-20261118-084835/`，按 AGENTS.md 不进入仓库。

## 运行实例

| 进程 | PID | 峰值 Working Set | 峰值 Private |
|---|---:|---:|---:|
| OmniRepere.exe | 127932 | 79.02 MB | 79.29 MB |
| personal-searchd.exe | 25052 | 7.76 MB | 2.17 MB |
| personal-indexd.exe | 108408 | 305.40 MB | 294.58 MB |
| personal-queryd.exe | 126276 | 214.96 MB | 174.44 MB |

- 系统 CPU 负载采样 6%–9%，可用物理内存 22.1–24.4 GB。
- `restarts.csv`：0 次重启；四个 PID 在窗口内不变。
- queryd 的 Working Set 在窗口内恒定 214.96 MB，Private 174.44 MB，CPU 累计 1.97 s（窗口内无查询）；与 KI-2026-11-16-07 的 CLIP 文本塔 TTL 结论一致，不视为新增泄漏。

## 索引终态

窗口内每一点都相同：

``text
object_docs=141155 content_docs=1293415 pending=0 heavy=0 heavy_in_flight=0
heavy_done=20557 parse_failures=319 census_settled=true paused=false
extract_errors_session=0 heavy_dropped_oldest=0
``

根目录普查：

| root | path | files | expected | skipped |
|---|---|---:|---:|---:|
| 6 | Z:\Library\电影\Other\zhcn | 15516 | 15652 | 136 |
| 9 | z:\OneDrive\ | 124906 | 124906 | 0 |
| 10 | D:\workspace\github\personal_search\_tmp\uat\scanprobe | 11 | 11 | 0 |
| 11 | E:\Pictures | 687 | 695 | 8 |
| 12 | Z:\Library\电影3\Paranormal Activity (2007) | 5 | 5 | 0 |
| 13 | Y:\data1\complete\music | 25 | 25 | 0 |

合计 expected=141294、skipped=144，与 01:16 基线一致；object_docs 不变，content_docs 较基线 +76，对应启动普查与 duplicate plane revision=549 提交，无丢行。

## 模型

`models ready 6/6`，窗口内稳定：

``text
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
``

## 日志分类

| 来源 | 级别 | 条数 | 归属 |
|---|---|---:|---|
| daemon.log | ERROR | 1 | 2026-11-16T12:11:58Z 上一次关闭：`personal-indexd exited with exit code: 0xc000013a`（STATUS_CONTROL_C_EXIT，人为终止） |
| indexd.log | WARN | 2264 | lopdf `InvalidEncodingDifferenceGlyph`，属历史 PDF 解析告警；本次会话 `extract_errors_session=0`，`parse_failures=319` 未增长 |

本次窗口内没有新增 ERROR，没有进程崩溃或重启。两个计数均来自 `-FullLogScan` 对整份日志的扫描，不是本窗口产生。

## 环形日志

`indexd.log` = 769,839 B，未达到 8 MiB 单段上限，四段轮转尚未在真实进程上触发；`indexd.log.1` = 1,048,397 B 是 03:24 旧 1 MiB 规则遗留文件。轮转逻辑的单测见 `cargo test -p ps-log`（16 passed），live 轮转仍需在高流量索引后复核。

## 结论

- 目标 1（staging 日志与资源记录）：本次采样补齐了持续 3 分钟的 CPU/RAM/错误/重启证据，索引与模型状态稳定。
- 目标 2（文档命中预览方案）：PR-1/PR-2/PR-3/PR-4 已交付并有既有 UAT（`documents/UAT/2026-11-16/UAT_DocPreview_PR_Coverage_2026-11-16.md`）；PR-5 仅交付 DOCX 标题级分节与 XLSX 首文本单元锚点，PDF/OCR bbox 定位仍属 vNext。
- 未完成项（不得宣称整体 Done）：仓库覆盖率 91.66% 与 AGENTS.md §5 的 100% 要求仍有差距；下列 KNOWN_ISSUES 仍开放，见 `documents/audit/KNOWN_ISSUES.md`。
  - KI-2026-11-01-06 视频重复走 photo pipeline（P2，等用户决定）
  - KI-2026-11-02-16 网络盘瞬断 source offline（P2）
  - KI-2026-11-02-17 llama-server 生命周期日志缺失（P3）
  - KI-2026-11-08-01 大文件采样回填无进度（P3）
  - KI-2026-11-08-03 第二个 daemon 复用首个 indexd 端点（P2）
  - KI-2026-11-09-07 `vector_min_similarity=0.6` 整批门控（P2，待决策）
  - KI-2026-11-18-01 `reanalyze` 无只读状态查询（P3）
  - KI-2026-11-13-02 `duplicate_relation_filter_hard_cut` 并行偶发失败（P3）