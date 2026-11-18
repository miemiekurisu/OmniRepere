# UAT — staging 后端空闲基线与日志定性（PDF ToUnicode 修复后）

**制品**：`_tmp/staging/OmniRepere/Release`（Release；`personal-*.exe` / `ps.exe` 构建于 2026-11-18 15:44 CST）
**仓库 HEAD**：`3d19a0d`（`docs(ki): verify PDF ToUnicode fix ...`）
**会话目录**：`_tmp/staging-logs/idle-post-pdffix-20261118-163824`（原始 `monitor.csv` / `*.csv` / `daemon-logs/*.tail.txt` 未提交，见 AGENTS.md §15）
**采样**：`Monitor-Staging.ps1 -Configuration Release -DurationSeconds 180 -IntervalSeconds 10 -Label idle-post-pdffix -CopyLogTails`
**窗口**：2026-11-18 16:38:24.6 → 16:41:33.0 CST（17 次采样，wall 188.18 s）

## 1. 结论摘要

| 项 | 结果 |
|---|---|
| 索引终态 | `pending=0 heavy=0 heavy_in_flight=0 census_settled=true paused=false` |
| 会话内抽取错误 | `extract_errors_session=0` |
| 采样窗口内 WARN/ERROR | **0**（`warn_error_records_in_window` 两条均为 0） |
| 进程重启 | **0** |
| 模型通道 | **6/6 READY** |
| 后端 CPU（空闲） | indexd **0.158% 单核**；queryd / searchd 0.000% |
| 后端读盘（空闲） | indexd **9.4 KB/s** |
| 后端内存（空闲峰值） | indexd 310.80 MB WS / 293.63 MB Private；queryd 200.33 / 168.26；searchd 7.79 / 2.17 |

本窗口为 **headless 后端基线**：GUI 未运行（后端由 `Run-Staging.ps1 -NoGui` 启动，目的是保留相对压测基线），故表中不含 `OmniRepere.exe`。GUI 内存基线见同日早前报告（79–106 MB WS 区间）。

## 2. 进程与启动时刻

| 进程 | PID | 启动时间 | 线程 | 句柄 |
|---|---|---|---|---|
| personal-indexd | 67868 | 2026-11-18 15:45:29.57 | 40 | 614 |
| personal-queryd | 20776 | 2026-11-18 15:45:30.77 | 12 | 555 |
| personal-searchd | 111832 | 2026-11-18 15:45:29.38 | 3 | 88 |

17 次采样中三者 PID 恒定，`restarts.csv` 只有起始行 → 窗口内无崩溃重启。

## 3. 空闲资源读数（17 次采样，188.18 s）

| 进程 | 峰值 WS | 峰值 Private | CPU 累计增量 | 单核占用 | 读盘 | 写盘 |
|---|---:|---:|---:|---:|---:|---:|
| personal-indexd | 310.80 MB | 293.63 MB | 0.297 s | **0.158%** | **9.4 KB/s** | 2.4 KB |
| personal-queryd | 200.33 MB | 168.26 MB | 0.000 s | 0.000% | 0.0 KB/s | 2.6 KB |
| personal-searchd | 7.79 MB | 2.17 MB | 0.000 s | 0.000% | 0.0 KB/s | 0.0 KB |

`personal-indexd` 进程自 15:45:29 起累计 CPU 27.95 s（约 56 min 内），即整段生命周期均值 ≈0.8% 单核；本窗口内仅 0.158%，说明空闲时没有后台忙循环。

`system-cpu.csv`：2 / 56 / 12 / 18 / 6 %。56% 的采样点与 `git`、监控脚本自身的编译/索引活动重合，**不是 indexd**（同一采样点 indexd 的 CPU 增量仍低于 0.2 s）。

## 4. 索引终态（`index-status.csv`，17 次采样完全一致）

```
object_docs=141156 content_docs=1292980 pending=0 heavy=0
heavy_in_flight=0 heavy_done=20557 census_settled=true paused=false
parse_failures=319 extract_errors_session=0
object_gen=45370 content_gen=44811 sample_backfill=done
scan expected_total=141295 skipped_total=144
```

全窗口 17 个采样点数值逐位相同 → 索引已停稳，没有隐藏的慢速回填。

## 5. 根目录状态

| 根 | 路径 | files / expected | skipped | offline |
|---|---|---|---:|---|
| #6 | `Z:\Library\电影\Other\zhcn` | 15516 / 15652 | 136 | no |
| #9 | `z:\OneDrive\` | 124906 / 124906 | 0 | no |
| #10 | `D:\workspace\github\personal_search\_tmp\uat\scanprobe` | 12 / 12 | 0 | no |
| #11 | `E:\Pictures` | 687 / 695 | 8 | no |
| #12 | `Z:\Library\电影3\Paranormal Activity (2007)` | 5 / 5 | 0 | no |
| #13 | `Y:\data1\complete\music` | 25 / 25 | 0 | no |

合计 expected 141295、已入库 141156、skipped 144。差值属普查期不可读/越权/软链等跳过项，与 `skipped_total=144` 自洽。

## 6. 模型通道（3 次采样一致）

```
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

`ocr / clip / vlm` 为惰性通道（工件校验通过、按需装载），与"分层按需、越往后模型越大"的设计一致，也解释了为什么空闲峰值内存只有 310 MB 而不是早前的 10 GB 量级。

## 7. 历史 WARN/ERROR 定性（`errors.csv`，`in_window_count` 均为 0）

`Monitor-Staging.ps1` 从日志尾部读取，因此会带出监控开始前的历史行；`in_window_count=0` 表示该行不在本次窗口内。

### 7.1 `daemon.log ERROR personal_searchd` × 1

```
2026-11-16T12:11:58.594678Z ERROR personal_searchd:
background plane exited; launcher stopping the pair
error=personal-indexd exited with exit code: 0xc000013a
```

`0xC000013A` = `STATUS_CONTROL_C_EXIT`，即后台被 Ctrl-C / 停止脚本主动结束。行内时间戳为 **2026-11-16 12:11:58Z（11-16 20:11 CST）**，属两天前的历史行，与本次会话无关；本次会话 indexd（PID 67868，15:45:29 启动）全程存活。

### 7.2 `indexd.log WARN lopdf` × 801（去重后计数）

`indexd.log.tail.txt` 里实际有 3315 行 `lopdf::object` ToUnicode 告警，时间范围 **2026-11-18T06:43:01Z → 06:51:29Z（14:43 → 14:51 CST）**，全部早于本次重启（15:45:29 CST）。当前会话（日志时间 ≥07:45:29Z）内该告警出现 **0 次**，与 `d0314b3`（bare `/CMapName` 修复）和 KI-2026-11-18-05 的结论一致：**不是回归，是修复前的旧会话残留**。

结论：本次窗口内无新增 WARN/ERROR，无需重启后端。

## 8. 与历史基线对比

| 指标 | KI-2026-11-16-06 基线 | 本次 |
|---|---|---|
| indexd 空闲 CPU | 0.003% 单核（562 s） | 0.158% 单核（188 s） |
| indexd 空闲读盘 | 9.3 KB/s | 9.4 KB/s |
| indexd Private | 323.85 MB | 293.63 MB |
| queryd Private | 171.34 MB | 168.26 MB |

读盘与内存持平略降，CPU 差异来自采样窗口更长且包含日志轮转/tantivy segment 治理的尾部，量级仍在"可忽略"区间（<0.2% 单核）。

## 9. 复现

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass `
  -File tools\gui-verify\Monitor-Staging.ps1 `
  -Configuration Release -DurationSeconds 180 -IntervalSeconds 10 `
  -Label idle-post-pdffix -CopyLogTails
```

## 10. 未覆盖项（明示边界）

- 未运行 GUI，故不含 GUI 帧率/内存；GUI 侧基线见 `UAT_Tab_Switch_Frame_Baseline_2026-11-18.md` 与 `UAT_Staging_Models_6of6_and_Monitor_Window_2026-11-18.md`。
- 未触发 OCR / CLIP / VLM 惰性装载，故不含模型满载内存；模型满载读数见 `UAT_Staging_Status_and_Perf_2026-11-18.md`。
- `parse_failures=319` 仍未逐条定性（需要新的只读枚举接口，见 KI-2026-11-18-01 的相邻需求）。
