# UAT 现场读数 — staging 运行期资源与错误监控 2026-11-11

**性质**：只读采样记录。未改 production code，未重启 staging 守护进程。
**记录时间**：2026-11-11 08:37–08:38 CST
**源码 HEAD**：`f89131b`
**索引实例**：`_tmp/staging/OmniRepere/Release`（压测基线索引，保留不动）
**探针**：`tools/gui-verify/Measure-Resources.ps1 -Label staging-idle-verify-20261111 -DurationSeconds 60 -SampleMs 2000`
**原始产物**：`_tmp/bench-results/resource-staging-idle-verify-20261111-20261111T003717Z/summary.json`、`samples.csv`

---

## 1. 实例与索引状态

| 项 | 值 |
|---|---|
| ping | `pong server=0.1.0 protocol=0.28` |
| 二进制构建 | `personal-indexd` 06:17:25、`personal-queryd` 06:16:54、`personal-searchd` 06:15:24、`OmniRepere.exe` 01:28:53 |
| 二进制与 HEAD 的关系 | 三个 Rust 二进制早于 `f89131b`（08:27:49），KI-DOC-OBS-3 的 parse-fail GC 尚未包含 |
| 索引快照 | `object_docs=140435`、`content_docs=1289206`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、`census_settled=true` |
| parse-fail 行 | `parse_failures=318`、`parse_failures_saturated=false`（旧残留，等待新二进制首趟 sweep） |
| 模型 | `models ready 6/6`：bge 已装载、picodet 已装载、asr 已装载；ocr/clip/vlm 工件就绪、按需装载 |
| `data/` 体积 | 51,042 文件 / 2,209 MiB（约 2.157 GiB） |

采样窗口内 `index_status_start` 与 `index_status_end` 完全一致：`pending=0`、`heavy=0`，
没有索引活动，因此本窗口只给出**空闲基线**，不产生吞吐读数。

## 2. 空闲资源基线（60.98 s，每进程 30 个采样）

| 进程 | WorkingSet | Private Commit | CPU 增量 | 平均占用 | 读字节增量 | 写字节增量 | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `personal-indexd` | 302.8 MiB | 287.5 MiB | 0.797 s | 0.013 核 | 6,291,324 | 0 | 31 | 516 |
| `personal-queryd` | 87.8 MiB | 74.7 MiB | 0.000 s | 0.000 核 | 0 | 0 | 3 | 466 |
| `personal-searchd` | 22.8 MiB | 2.1 MiB | 0.000 s | 0.000 核 | 0 | 0 | 3 | 88 |
| **合计** | **413.4 MiB** | **364.3 MiB** | **0.797 s** | **0.013 核** | 6.0 MiB | 0 | — | — |

系统物理内存 68,273,082,368 B（63.6 GiB），窗口结束时可用 16,298,450,944 B（15.2 GiB）。

`personal-indexd` 窗口内有约 6.0 MiB 读、0 写、0.8 s CPU，属于空闲维护/后台读取，不是索引提交；
没有出现内存增长（WorkingSet 与 Private 全窗口保持单值）。

## 3. 日志错误扫描

| 日志 | ERROR | WARN | 内容 |
|---|---:|---:|---|
| `data/logs/indexd.log` | 7 | 7 | 全部为网络盘：UNC `ReadDirectoryChangesW` error 64（2026-11-09、2026-11-10），`z:\OneDrive` 瞬断 os error 53 与相应 reconcile 保留行（2026-11-09） |
| `data/logs/queryd.log` | 0 | 0 | — |
| `data/logs/daemon.log` | 0 | 0 | — |

窗口内（2026-11-11 08:37–08:38 CST）没有新增 ERROR / WARN。
没有任何 docx/pptx/xlsx/pdf 抽取错误；`extract_errors_session=0`。

## 4. 遗留风险

1. `parse_failures=318` 仍可见，原因是运行中的二进制早于 `f89131b`。需要重建 staging 并重启
   `personal-indexd`，首趟 `gc_orphan_parse_fail` 才会退休这些行；不改变磁盘布局，
   因此不需要重索引，但重启会触发 root census（`z:\OneDrive\` 124,906 文件）。
2. 本次为 60 秒空闲窗口，未覆盖索引写入、查询高峰或模型按需装载。需要在真实使用期间重复采样。
3. 重复采样命令已固定，输出目录按 UTC 时间戳命名，可直接做前后对比。
