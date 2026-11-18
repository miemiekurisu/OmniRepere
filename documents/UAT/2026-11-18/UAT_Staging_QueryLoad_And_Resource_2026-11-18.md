# UAT — staging 查询负载与常驻资源窗口（2026-11-18）

**制品**：`_tmp/staging/OmniRepere/Release`（Release，后端在跑，索引已收敛）
**仓库提交**：`89b6d3d`
**会话目录**：`_tmp/staging-logs/goal-query-load-20261118-185809`
**采样**：38 次 × 5 s（wall 244.5 s，18:58:09–19:02:14 +08:00），`Monitor-Staging.ps1 -CopyLogTails`

## 1. 结论摘要

| 项 | 结果 |
|---|---|
| 索引终态 | `object_docs=141156 / content_docs=1292980`，`pending=0 heavy=0 heavy_in_flight=0` |
| 普查收敛 | `census_settled=true`，`sample_backfill=done`，`skipped_total=144`（6 个 root 有嵌套） |
| 模型通道 | **6/6 READY**（`bge` `picodet` `asr` 已装载；`ocr` `clip` `vlm` 工件就绪、按需装载） |
| 进程重启 | **0**（三个进程均自 18:07:27 起持续运行） |
| 窗口内新增 WARN/ERROR | **0**（`warn_error_records_in_window` 全为 0） |
| 系统 CPU（12 次 × 20 s） | min 4% / avg 11% / max 20% |
| 单查询 p95 | 16.7–30.6 ms（CLI 直连，不含 GUI 渲染） |

## 2. 索引终态（会话结束快照）

```
index paused=false object_docs=141156 content_docs=1292980 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=20557 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=319 parse_failures_saturated=false
extract_errors_session=5 heavy_dropped_oldest=0 sample_backfill=done
generations object=45379 content=44811
scan expected_total=141295 skipped_total=144 (roots may nest)
```

192 秒采样窗口内 `index-status` 保持不变（首末两行一致），说明索引确已收敛，窗口内无后台写入活动。

6 个 root 全部 `offline=no`：

```
#6  files=15516  expected=15652  skipped=136  Z:\Library\电影\Other\zhcn
#9  files=124906 expected=124906 skipped=0    z:\OneDrive\
#10 files=12     expected=12     skipped=0    _tmp\uat\scanprobe
#11 files=687    expected=695    skipped=8    E:\Pictures
#12 files=5      expected=5      skipped=0    Z:\Library\电影3\Paranormal Activity (2007)
#13 files=25     expected=25     skipped=0    Y:\data1\complete\music
```

## 3. 常驻资源（窗口内 38 次采样）

| 进程 | PID | WS 均值 | WS 峰值 | Private 均值 | Private 峰值 | 窗口 CPU 增量 | 窗口读 I/O | 窗口写 I/O |
|---|---|---|---|---|---|---|---|---|
| personal-indexd | 9852 | 310.9 MB | 311.0 MB | 292.4 MB | 292.5 MB | 0.42 s（0.17%） | 2.50 MB | 0.01 MB |
| personal-queryd | 95800 | 247.8 MB | 359.8 MB | 218.2 MB | 328.0 MB | 3.23 s（1.32%） | 476.2 MB | 0.40 MB |
| personal-searchd | 109696 | 7.8 MB | 7.8 MB | 2.2 MB | 2.2 MB | 0.00 s | 0.00 MB | 0.00 MB |

口径说明：

- **CPU 增量**用 `cpu_seconds` 首末差值除以 wall 244.5 s，是窗口内真实占用，不是生命周期累计。
- `queryd` 的 WS 从 88.5 MB 抬升到 359.8 MB，同时读 I/O 增加 476 MB：这是本窗口触发查询后
  `bge + picodet + asr` 三条通道装载造成的，**不是内存泄漏**。窗口结束时回落到 213.9 MB WS / 178.3 MB Private。
- `indexd` WS 全程平稳在 310.9–311.0 MB 区间，说明空闲态无持续增长。
- 都是**空闲态 + 轻查询负载**读数；`ocr / clip / vlm` 未装载，重型媒体索引期间会显著高于此表
  （历史 VLM 装载峰值约 1.24 GB WS，TTL 60 s 卸载）。

## 4. 查询延迟（CLI 直连，本轮重跑）

```powershell
.\ps.exe config.toml benchmark <QUERY> --rounds 30 --warmup 3 --top-k 20
```

| 查询 | 语义 | n | p50 | p95 | p99 | last_hits |
|---|---|---|---|---|---|---|
| `中兴` | 人名/字面 | 30 | 27.856 ms | 30.563 ms | 30.930 ms | 19 |
| `重型任务` | 字面 | 30 | 16.698 ms | 20.294 ms | 20.375 ms | 0 |
| `report` | 字面（英文） | 30 | 17.320 ms | 19.318 ms | 22.380 ms | 20 |
| `风景` | 语义（BGE 向量） | 30 | 27.521 ms | 30.578 ms | 30.744 ms | 20 |

多词 AND 共显（`benchmark` 不支持一词以上，故用 `search` 计时，n=20）：

| 查询 | min | avg | p50 | p95 | max |
|---|---|---|---|---|---|
| `钱穆 中兴` | 37.6 ms | 43.7 ms | 42.0 ms | 46.4 ms | 79.7 ms |

多词数值包含每次进程冷启动开销（约 15–20 ms），因此比 `benchmark` 的同进程数字高，属预期。

语义正确性复核：`search 钱穆 中兴` 返回 1 行（钱穆《中国历史研究法》），`search 钱穆 微博` 返回 0 行，
证明多词是 **AND 共显**，不是 OR。

## 5. 模型通道明细

```
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

4 次采样（18:58–19:02）均稳定为 `6/6`，窗口内无通道回退或装载失败。

## 6. 日志与错误

`errors.csv` 汇总（`count` = 日志尾部历史累计，`in_window_count` = 本次窗口）：

| 来源 | 级别 | 条数 | 窗口内 | 说明 |
|---|---|---|---|---|
| `indexd.log` | WARN `lopdf` | 713 | **0** | ToUnicodeCMap 解析告警，均为历史记录（已修复项之前的存量） |
| `daemon.log` | ERROR `personal_searchd` | 1 | **0** | `personal-indexd exited with exit code: 0xc000013a` |

`0xc000013a` = `STATUS_CONTROL_C_EXIT`，是上一次 `Run-Staging.ps1 -StopOnly` 终止配对进程的正常停机记录，
不是崩溃。`restarts.csv` 无重启记录。

## 7. 限制与未覆盖

- 本报告只覆盖**后端 CLI 查询路径**；GUI 渲染、虚拟列表滚动、输入法开销不在测量范围。
- GUI 制品 `OmniRepere.exe` 时间戳为 12:34，早于 `f648150` 对 `ProtocolContract.h` 的改动。
  两条新增消息（`reanalyze-status` 71、`parse-failures` 72）为 CLI-only，GUI 不解码，
  功能上兼容；但**最终验收前需重建含 GUI 的 staging**。
- `parse_failures=319`、`extract_errors_session=5` 的定性见
  `UAT_ParseFailures_Triage_2026-11-18.md`（含 KI-2026-11-18-06/07）。

## 8. 复现命令

```powershell
pwsh -NoProfile -File tools\gui-verify\Monitor-Staging.ps1 `
  -Configuration Release -Label goal-query-load -DurationSeconds 240 `
  -IntervalSeconds 5 -CopyLogTails

cd _tmp\staging\OmniRepere\Release
.\ps.exe config.toml benchmark 中兴 --rounds 30 --warmup 3 --top-k 20
.\ps.exe config.toml search 钱穆 中兴 --top-k 20
.\ps.exe config.toml models
.\ps.exe config.toml index-status
```

产物：`monitor.csv` / `index-status.csv` / `models.csv` / `errors.csv` /
`system-cpu.csv` / `restarts.csv` / `summary.json` / `daemon-logs/`。
