# UAT — staging 六模型就绪基线与监控窗口口径（2026-11-18）

**制品**：`_tmp/staging/OmniRepere/Release`（Release，进程在跑）
**仓库提交**：`343615f`（本文所属提交在其后，只改工具与文档）
**会话目录**：`_tmp/staging-logs/asr-ready-final-20261118-131131`
**采样**：6 次 × 10 s（wall 59.8 s），`Monitor-Staging.ps1 -Configuration Release`

## 1. 结论摘要

| 项 | 结果 |
|---|---|
| 模型通道 | **6/6 READY**（此前采样为 5/6，ASR 未编译） |
| ASR | `已装载`，真实中文语音转写冒烟通过 |
| 进程重启 | 0 |
| 采样窗口内 WARN/ERROR | **0**（`warn_error_records_in_window` 全为 0） |
| 索引状态 | `pending=0 heavy=0 census_settled=true sample_backfill=done` |
| 系统 CPU | 9%（空闲态，2 个采样点） |

## 2. 模型通道明细

```
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

`ocr / clip / vlm` 是“工件就绪、按需装载”的惰性通道，与设计一致（按层加载，避免常驻大模型）。
`bge / picodet / asr` 在本次空闲采集中显示为已装载。

## 3. 空闲资源基线（6 次采样峰值）

| 进程 | PID | 峰值 Working Set | 峰值 Private | 线程 | 句柄 |
|---|---|---|---|---|---|
| personal-indexd | 91072 | 331.32 MB | 323.85 MB | 40 | 612 |
| personal-queryd | 113600 | 196.52 MB | 171.34 MB | 14 | 566 |
| OmniRepere (GUI) | 97196 | 79.11 MB | 78.30 MB | 39 | 833 |
| personal-searchd | 30520 | 22.79 MB | 2.19 MB | 3 | 88 |
| **合计** | | **629.74 MB** | **575.68 MB** | 96 | |

采样期间系统可用物理内存约 23.0–23.4 GB，CPU 负载 9%（`system-cpu.csv` sample 3/6）。

口径说明：

- 本表是**空闲态**读数，不含 VLM/OCR/CLIP 按需装载后的峰值；那些通道在索引 heavy lane 运行时会显著抬升。
- `read_bytes` 是进程生命周期累计值，不是本次窗口增量，不能用于计算本窗口 I/O。

## 4. 索引状态快照（会话结束）

```
index paused=false object_docs=141155 content_docs=1293415 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=20557 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=319 parse_failures_saturated=false
extract_errors_session=0 heavy_dropped_oldest=0 sample_backfill=done
generations object=45358 content=44800
scan expected_total=141294 skipped_total=144 (roots may nest)
```

6 个 root 全部 `offline=no`：

```
#6  files=15516  expected=15652  skipped=136  Z:\Library\电影\Other\zhcn
#9  files=124906 expected=124906 skipped=0    z:\OneDrive\
#10 files=11     expected=11     skipped=0    _tmp\uat\scanprobe
#11 files=687    expected=695    skipped=8    E:\Pictures
#12 files=5      expected=5      skipped=0    Z:\Library\电影3\Paranormal Activity (2007)
#13 files=25     expected=25     skipped=0    Y:\data1\complete\music
```

该索引是压测基线，**不得清理**：`_tmp/staging/OmniRepere/Release/data`。

## 5. ASR 真实转写冒烟（同一制品）

命令（编译期需 `SHERPA_ONNX_DLL_DIR`，运行期需 `PS_ASR_DOLPHIN_DIR`）：

```powershell
$env:PS_ASR_DOLPHIN_DIR='D:\workspace\github\personal_search\_tmp\models\dolphin'
$env:SHERPA_ONNX_DLL_DIR='D:\workspace\github\personal_search\_tmp\runtime\sherpa'
cargo test --release -p ps-asr --test integration -- --nocapture --test-threads=1
```

| 用例 | 结果 |
|---|---|
| `speech_zh.wav`（5 s） | 输出“对我做了介绍哈那么我想说的是呢大家如果对我的研究感兴趣呢。” |
| `transcribes_reference_chinese_wav_with_timestamps` | 通过 |
| `decodes_real_flac_24bit_48k_then_transcribes` | 通过 |
| `missing_dll_dir_*` / `corrupt_onnx_*` | 通过 |
| `transcribes_real_song_slice_60s` | **失败**：60 s 切片仅输出 4 字符（要求 > 40），已记 `KI-2026-11-18-02` |

冒烟期间临时挂载的 root 已移除（`roots remove 14`），`object_docs` 还原为 141155。

## 6. 本次发现并修复的工具缺陷

**现象**：`errors.csv` / `summary.json` 把日志里的历史记录与本次采样窗口混在一起。
在 `asr-ready-20261118-125802` 会话中，`daemon.log ERROR`（2026-11-16 旧实例退出）与
660 条 `lopdf` WARN（2026-11-17T19:24Z）都被计入本次 `warn_error_records`，
若直接用于 UAT 会误判为“本轮出现大量错误”。

**根因**：新会话目录没有 `log-offsets.json` 时从 `len-262144` 起读（尾部 256 KiB），
这段历史内容被无条件聚合成“本次”记录。

**修复**（`tools/gui-verify/Monitor-Staging.ps1`）：

- 记录每行时间戳，与 `startedAtUtc` 比较，聚合 `count` 与 `inWindow` 两个计数；
- `errors.csv` 增加 `in_window_count` 列；
- `summary.json` 增加 `warn_error_records_in_window`；
- 时间戳无法解析时按“窗口内”处理（宁可上报，不静默丢弃）；
- 去掉原先的 `try/catch` 兜底，改用 `[datetimeoffset]::TryParse`，避免把变量未定义等编码错误吞成“窗口内”。

**验证**（`asr-ready-smoke3` 与 `asr-ready-final`）：

```
warn_error_records            : daemon.log ERROR personal_searchd 1 | indexd.log WARN lopdf 660
warn_error_records_in_window  : daemon.log ERROR personal_searchd 0 | indexd.log WARN lopdf 0
```

修复前同一份日志被判为 `in_window=660/1`，修复后为 `0/0`，历史记录与窗口记录可区分。

## 7. 仍未达标的硬指标（不在本报告范围内，但必须一并说明）

- 覆盖率：`cargo llvm-cov` 实测 **89.49%**（`LF=74351 LH=66534`），
  `xtask/src/main.rs:136` 的门槛仍是 `72`；AGENTS.md §5 要求 100%。
- `KI-2026-11-01-06`（视频关键帧 8 次 photo pipeline）、`KI-2026-11-18-02`（歌曲切片质量门）仍开放。
- 文档命中预览方案 PR-5（DOCX 页级排版 / XLSX sheet·cell / PDF bbox 独立评测）为 vNext，未实现。

## 8. 复现命令

```powershell
pwsh -NoProfile -File tools\gui-verify\Monitor-Staging.ps1 `
  -Configuration Release -Samples 6 -IntervalSeconds 10 `
  -Label asr-ready-final -CopyLogTails
```

产物：`monitor.csv` / `index-status.csv` / `models.csv` / `errors.csv` /
`system-cpu.csv` / `restarts.csv` / `summary.json` / 各日志尾部副本。