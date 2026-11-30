# UAT Live Monitor — 2026-11-30（staging 重启普查 + 索引结算后稳态观测）

状态：**观测完成**（83 采样 × 10 s，窗口 906.9 s，14:37:21–14:52:28 CST）

被测 commit：`74c05c6`（`fix(ipc): let SimilarTo accept the object-only form so similar groups expand`）
观测方式：只读采样（进程计数器 / 索引状态 / 模型状态 / 日志增量），未写入 data，未启动推理。

---

## 0. 结论摘要

- **本次窗口不是重索引窗口**：索引在窗口开始前已经结算。窗口内 `object_docs` 恒为 38,387、`content_docs` 恒为 262,444、`pending=0`、`heavy=0`、`heavy_in_flight=0`，`parse_failures=0`、`extract_errors_session=0`。
- 窗口捕获的是 **重启后的普查/校准阶段 + 结算后空闲**：`census_settled` 于 14:37:43 变为 `true`，距 indexd 启动（14:35:50）约 **113 s**。
- CPU：`personal-indexd` 窗口内合计 **4.27 核秒**。普查段 2.50 s / 78 s = **3.22% 单核**（峰值 3.9%）；结算后 1.38 s / 806 s = **0.171% 单核**，接近零占用。
- 峰值内存（WS / Priv）：indexd **591.1 / 577.5 MiB**；queryd **685.2 / 670.6 MiB**（一次性装载，随后回落至 526.0 / 512.4）；GUI **78.7 / 79.7 MiB**；searchd **7.3 / 2.1 MiB**。
- 常驻合计（典型）约 **1.17 GiB**，峰值约 **1.33 GiB**；无 llama-server 常驻，窗口内无 VLM 推理。
- **窗口内 0 新增 WARN/ERROR**；`errors.csv` 的 5 条记录全部为旧日志（`in_window_count=0`）。无崩溃、无自动重启、无 OOM。
- 模型 `ready 6/6`（bge / picodet / asr 已装载；ocr / clip / vlm 工件就绪按需装载）。
- 待处理发现见 §10：config 的 `l2=false` 被持久化策略覆盖（新 KI-2026-11-30-01）；root#2 watcher 降级 reconcile-only；queryd 约 512 MiB 常驻（新 KI-2026-11-30-02）；`similar_truncated=true`。

---

## 1. 被测实例

| 项 | 值 |
|---|---|
| staging 根 | `_tmp\staging\OmniRepere\Release`（自包含：`data` / `models` / `ps.exe` 均在根下） |
| 进程 | `OmniRepere` 60176（14:35:48.65）/ `personal-searchd` 22180（14:35:50.35）/ `personal-indexd` 14908（14:35:50.41）/ `personal-queryd` 55576（14:35:52.68） |
| 版本 | `ps --version` = 1.1.0；daemon 1.1.0 / protocol 0.41；`doctor ok` |
| manifest | tag=staging，built_at 2026-11-30T06:35:01Z，commit 74c05c6，dirty=false，self_contained=true |
| 自动重启 | **0**（`restarts.csv` 仅含启动基线，窗口内 PID 未变化） |
| 主机 | i7-11800H，8 核 / 16 线程，63.6 GiB RAM，Windows 10 专业版 |

### 修复说明（本实例已包含）

`74c05c6` 放宽 IPC `Request::validate()`，允许 `SimilarTo{root_id:0}` 的对象式请求，使 GUI 相似组可展开。**未改 wire 格式、未改索引结构，无需重索引**；本实例可直接验证相似组展开。

---

## 2. 索引结算状态（窗口首尾对照）

| 指标 | 14:37:21（开始） | 14:52:28（结束） |
|---|---|---|
| `object_docs` | 38,387 | 38,387 |
| `content_docs` | 262,444 | 262,444 |
| `pending` | 0 | 0 |
| `heavy` | 0 | 0 |
| `heavy_in_flight` | 0 | 0 |
| `heavy_done` | 36,030 | 36,030 |
| `parse_failures` | 0 | 0 |
| `extract_errors_session` | 0 | 0 |
| `heavy_enabled` | true | true |
| `census_settled` | **false** | **true（14:37:43）** |
| `paused` | false | false |
| generation（object / content） | 36,220 / 36,076 | 36,220 / 36,076 |

窗口内所有计数零增长，说明本次没有可见的轻任务补索引或重任务分析；`heavy_done=36,030`、`heavy=0` 表示此前的重任务队列已清空。

### 索引根

| # | 路径 | 文件 | expected | skipped | denied | offline |
|---|---|---|---|---|---|---|
| 1 | `W:\downloads\complete\other`（UNC `\\192.168.2.29\share`） | 2,188 | 2,200 | 12 | 0 | no |
| 2 | `Z:\Library\电影\Other`（UNC `\\192.168.2.100\storage`） | 36,196 | 36,424 | 228 | 0 | no |

`skipped_total=240`，`expected_total=38,624`（两目录可能嵌套，合计不等于简单相加）。

### 普查耗时

- 14:37:21 采样时 root#2 仍为 `↻yes expected=unknown`；14:37:43 采样 `census_settled=true`，root#2 已给出 `files=36,196 expected=36,424`。
- indexd 14:35:50 启动 → 14:37:43 结算：约 **113 s**（其中监控窗口覆盖约 22 s）。普查以目录遍历为主，CPU 低、读 I/O 低。

---

## 3. CPU 占用

### 3.1 窗口总量（906.9 s）

| 进程 | 窗口 CPU 核秒 | 平均（单核占比） | 平均（16 线程占比） |
|---|---|---|---|
| personal-indexd | 4.27 | 0.47% | 0.03% |
| personal-queryd | 0.59 | 0.07% | 0.004% |
| OmniRepere (GUI) | 0.33 | 0.04% | 0.002% |
| personal-searchd | 0.03 | 0.003% | 0.0002% |

> 合计约 0.58% 单核。窗口整体是**空闲观察**，不代表索引满载时的 CPU。满载/重任务数据见 `documents/UAT/2026-11-26/UAT_LIVE_MONITOR_2026-11-26.md`。

### 3.2 indexd 分段

| 阶段 | 区间 | ΔCPU | 时长 | 单核利用率 |
|---|---|---|---|---|
| 普查 / 校准 | 14:37:21–14:38:50 | 2.50 s | 78 s | **3.22%**（峰值 3.9% @14:38:17） |
| 结算后空闲 | 14:39:01–14:52:27 | 1.38 s | 806 s | **0.171%** |

- 普查窗口 CPU 的构成：目录遍历、stat、状态行汇总；每 11–12 s 采样间隔内增量 0.33–0.42 s。
- 14:39:01 后进入平台，`cpu_seconds` 曲线斜率约 0.001 核，符合“无任务时几乎不占 CPU”的目标。
- 系统整体负载（27 个 10 s 级样本）：min 16% / avg **33.07%** / max 62%（含用户桌面、监控脚本与后台服务，非本项目独占）。

---

## 4. 内存与 I/O

### 4.1 窗口统计（83 采样）

| 进程 | WS 范围 MiB | WS 峰值 | Priv 范围 MiB | Priv 峰值 | 读增量 | 写增量 | 线程 | 句柄 |
|---|---|---|---|---|---|---|---|---|
| personal-indexd | 588.6–591.1 | **591.14** | 574.0–577.5 | **577.47** | 6.7 MiB | 0.01 MiB | 29 | 381 |
| personal-queryd | 405.1–685.2 | **685.21** | 396.9–670.6 | **670.62** | 241.9 MiB | 0.01 MiB | 13 | 345 |
| OmniRepere (GUI) | 78.4–78.7 | **78.71** | 79.2–79.7 | **79.70** | 0.0 MiB | 0.00 MiB | 39 | 844 |
| personal-searchd | 7.2–7.3 | **7.30** | 2.1 | **2.14** | 0.0 MiB | 0.00 MiB | 1 | 82 |

常驻合计：典型 ≈ **1.17 GiB**（591.1 + 526.0 + 78.7 + 7.3 MiB）；峰值 ≈ **1.33 GiB**（591.1 + 685.2 + 78.7 + 7.3 MiB）。

### 4.2 queryd 一次性装载曲线（重点）

| 时间 | WS MiB | Priv MiB | 累计读 MB | 说明 |
|---|---|---|---|---|
| 14:37:21–14:37:55 | 405.14 | 396.95 | 250.0 | 启动后基线 |
| **14:38:06** | **685.21** | **670.62** | **503.65** | 单次 +273.7 MiB Priv、+253.6 MB 读 |
| **14:39:12** | 525.98 | 512.43 | 503.65 | 归还 ≈158.2 MiB |
| 14:40:52 | 526.02 | 512.49 | 503.65 | 稳定 |
| 撰写时复采 | 532.4 | 520.0 | — | 较窗口末 +6.4 / +7.6 MiB，与工作集噪声同量级 |

判定：**一次性装载后部分归还，无上行斜率，不是泄漏形态**；但 ~512 MiB 空闲常驻对 8 GB 机器偏重，列为观察项（KI-2026-11-30-02）。

### 4.3 indexd 内存

窗口内 WS 588.6→591.1 MiB、Priv 574.0→577.5 MiB，波动 <3 MiB，无锯齿、无增长。相比 2026-11-26 重任务窗口（indexd 1.2 GiB + llama-server 1.3 GiB），本次因 **VLM 未装载**，baseline 明显更低。

---

## 5. 系统负载与可用内存

| 指标 | 值 |
|---|---|
| load_percent（27 样本） | min 16 / **avg 33.07** / max 62 |
| 可用物理内存 | min 23,962 MiB / avg 24,131 MiB / max 24,353 MiB（总 63.6 GiB） |
| 撰写时可用物理内存 | 24,158 MB |
| OOM / 提交失败 | 无 |
| D: 可用空间 | 67,071,102,976 B ≈ **62.5 GiB** |

---

## 6. 错误面

### 6.1 汇总

| 源 | 结论 |
|---|---|
| `errors.csv` | 5 条记录，**全部 `in_window_count=0`**（旧日志，窗口内零新增） |
| `data\logs\indexd.log` | 75,079 行；最后写入 **14:35:52**，窗口内**没有任何新行**（连 INFO 都没有，引擎已完全空闲） |
| `personal-indexd.stderr.log` | 最后写入 14:35:52；WARN/ERROR 均为 11-28/11-29 旧条目 |
| `personal-queryd.stderr.log` | 最后写入 14:35:54；窗口内零新增；历史 `ort` panic 行集中在 11-25/11-27/11-28 |
| `queryd.log` / `daemon.log` | 仅 INFO，窗口内零新增 |
| `crash.log` | 不存在 |
| Windows Application 事件（14:30 起，Level 1–2） | **无记录** |

### 6.2 五条旧记录明细（均为窗口前）

| 级别 | 内容 | 时间（UTC） |
|---|---|---|
| ERROR | `ReadDirectoryChangesW` UNC `\\192.168.2.100\storage\Library\电影\Other`，error 64 | 2026-11-28T21:00:14Z |
| ERROR | `ReadDirectoryChangesW` UNC `\\192.168.2.29\share\downloads\complete\other`，error 64 | 2026-11-28T21:00:24Z |
| WARN | `single-pass video fan-out partially recovered`（W: 某视频，ffmpeg `Output file does not contain any stream`，keyframes=0 cues=0 samples=7,274,496） | 2026-11-29T14:37:33Z |
| WARN | `watch handle lost; root degraded for re-attach root=2` | 2026-11-29T20:01:49Z |
| WARN | `watcher unavailable; degrade to reconcile-only mode root=2 path=Z:\Library\电影\Other error=io error: 找不到网络路径。 (os error 53)` | 2026-11-29T20:01:59Z |

### 6.3 root#2 当前处于 reconcile-only

- `root=2`（`Z:\Library\电影\Other`，SMB `\\192.168.2.100\storage`）的 watcher 在 2026-11-30 04:01 CST 因 `os error 53`（网络路径不可用）降级为 **reconcile-only / journal-fallback-native**，依靠 `poll_interval_secs=300` 周期校准兜底。
- 本次重启普查仍成功枚举 36,196 个文件，说明读取路径可用；只是实时事件通道未恢复。
- 与 KI-2026-11-14-07（UNC watcher）同族。UNC 上的 `ReadDirectoryChangesW error 64` 也属同一类 SMB 事件通道问题，均未在窗口内复现新增。

---

## 7. 模型状态

| 车道 | 状态 |
|---|---|
| bge | READY，已装载 |
| ocr | READY，工件就绪，按需装载 |
| picodet | READY，已装载 |
| clip | READY，工件就绪，按需装载 |
| vlm | READY，工件就绪，按需装载 |
| asr | READY，已装载 |

- `models ready 6/6`，整个窗口保持不变。
- **无 `llama-server` 进程**：VLM 未常驻，窗口内未触发推理，因此本次内存数据是“索引/查询基线”，不是 VLM 满载数据。
- 模型目录：72 文件 / **1,417.7 MiB**。

| 文件 | MiB |
|---|---|
| `models\vlm\Qwen3.5-0.8B-Q4_K_M.gguf` | 507.8 |
| `models\clip\vision_tower.onnx` | 335.4 |
| `models\clip\text_tower.onnx` | 129.1 |
| `models\vlm\mmproj-Q8_0.gguf` | 108.3 |
| `models\onnx_model_quantized.onnx` | 112.8 |
| `models\dolphin\model.int8.onnx`（ASR） | 98.9 |
| `models\bge-small-zh-v1.5\onnx_model_quantized.onnx` | 22.9 |
| `models\tokenizer.json` | 16.3 |
| `models\vlm\bin\llama-connect.exe` | 10.9 |
| `models\ppocr\ch_PP-OCRv4_rec_infer.onnx` | 10.4 |
| `models\vlm\bin\llama-server-impl.dll` | 9.2 |
| `models\picodet\*.onnx` | 4.6 |

> 观察：`models\onnx_model_quantized.onnx`（112.8 MiB）与 `models\tokenizer.json`（16.3 MiB）位于 models 根目录，疑似残留或共享副本，归属未确认。**未删除**，待核对引用后决定清理。

---

## 8. 查询延迟（空闲态，CLI 端到端含进程启动）

| 查询 | 本次复测 | 窗口前首次 |
|---|---|---|
| 高跟鞋 | **57 ms** | 389 ms（冷启动） |
| 电脑 | **42 ms** | 51 ms |
| 猫 | **114 ms** | 98 ms |

- 均为 `ps.exe .\config.toml search <q> --top-k 5`，daemon 已预热。
- 单字 CJK（猫）约为双字查询的 2 倍，与 KI-2026-11-25-11 的既有观察一致，无新增退化。
- CLI 参数注意：config 是**位置参数**（`ps.exe <config> <command>`），不支持 `--config`。

---

## 9. data 体积

合计 **96,142 文件 / 1,122,608,178 B ≈ 1.045 GiB**（十进制 1.12 GB）。

| 目录/文件 | MiB | 文件数 |
|---|---|---|
| content-index | 421.5 | 159 |
| previews | 256.0 | 22,355 |
| object-index | 113.1 | 76 |
| covers | 46.6 | 7,913 |
| engine-state | 40.0 | 1 |
| textstore | 36.5 | 28,834 |
| logs | 31.7 | 8 |
| segments | 10.2 | 28,834 |
| captions | 2.1 | 7,897 |
| dup-plane | 2.1 | 3 |
| business / timeline | 0.4 | 59 |
| tmp | 0.0 | 0 |

- `logs` 含环形轮转：`indexd.log` 7.5 MiB（本次未增长，最后写入 14:35:52）+ `.1/.2/.3` 各约 8 MiB + stderr 日志。
- `segments` / `captions` 按年月子目录组织，顶层计数为 0 属正常，勿误判为丢失。

---

## 10. 发现与风险

1. **analysis-lane 持久化策略优先于 config（新增 KI-2026-11-30-01，P2）**
   `config.toml` 写 `l2=false`、`l2_clip=false`，但本次启动 queryd 日志为 `analysis lanes adopted from indexd l2=true l2_clip=true video_frames=true video_asr_seconds=600 concepts=true`（2026-11-30T06:35:54Z）。根因是 engine-state 中保存的策略优先（`crates/ps-engine/src/lib.rs:3924 load_analysis_lanes`，单测 `saved_analysis_lanes_win_over_config_seed` 在 lib.rs:16476），config 仅作首次 seed。影响：在既有 data 目录上重建 staging 时，把 config 改为 off 不会生效；新用户首次安装默认 off 正常。本次 heavy 已在窗口前完成（heavy_done=36,030、heavy=0），没有产生额外算力，但配置语义需要澄清或修正。

2. **root#2 reconcile-only（P2 观察）**
   SMB 事件通道 `os error 53` 降级，300 s 轮询兜底；读取与普查正常。若长时间不恢复，Z: 的新增文件最长延迟约 5 分钟进入索引。

3. **queryd 空闲 ~512 MiB 常驻（新增 KI-2026-11-30-02，P3 观察）**
   一次性装载 +273.7 MiB、随后归还 158.2 MiB，之后平稳；无泄漏形态，但 baseline 偏高，需定位装载对象（向量库/文本存储 mmap 或分配器保留）。

4. **`similar_truncated=true`（观察）**
   duplicate plane 最新发布：`groups=1904 metas=4034 similar=3310`，相似条目被截断。属于有界设计，但 UI 侧“相似版本”可能无法展示全部；与相似组展开的 top_k 上限（128）叠加时需注意提示文案。

5. **进度口径问题（既有 KI-2026-11-01-01/02）**
   本次因索引已结算，设置页显示 100% 未暴露混用分母的问题；该口径问题仍待统一改造。

6. **models 根目录残留文件（P3 清理候选）**
   `models\onnx_model_quantized.onnx`、`models\tokenizer.json` 归属待确认；确认无引用后可清理，避免发布包体积浪费。

---

## 11. 测量方法

- 监控脚本：`tools\gui-verify\Monitor-Staging.ps1`，参数 `-IntervalSeconds 10 -DurationSeconds 900`（本次实际 83 样本 / 906.9 s）。
- 输出目录：`_tmp\staging-logs\staging-reconcile-1436-20261130-143721`。
  - `monitor.csv`：每进程 WS/Priv/CPU 秒/读写字节/线程/句柄；
  - `index-status.csv`：object/content/pending/heavy 等状态；
  - `system-cpu.csv`：系统负载与可用内存；
  - `models.csv`、`errors.csv`（含 `in_window_count`）、`restarts.csv`；
  - `daemon-logs\*.tail.txt`：日志尾部快照（含起始 offset）。
- 只读约束：未执行 `rescan`、未写入索引、未启动 llama-server；查询仅 3 次 CLI 只读调用。
- 判定规则：错误面以 `in_window_count` 为准，旧日志不计入本次窗口。

---

## 12. 主机信息

| 项 | 值 |
|---|---|
| CPU | 11th Gen Intel Core i7-11800H @ 2.30 GHz，8 核 / 16 线程 |
| RAM | 63.6 GiB（65,110 MiB） |
| OS | Windows 10 专业版 |
| 存储 | D: 已用约 537.5 GiB，可用 62.5 GiB |
| 网络根 | `\\192.168.2.29\share`、`\\192.168.2.100\storage`（SMB） |

---

## 13. 交叉引用

- 重任务满载观测：`documents/UAT/2026-11-26/UAT_LIVE_MONITOR_2026-11-26.md`
- 已知问题：`documents/audit/KNOWN_ISSUES.md`（本次新增 KI-2026-11-30-01 / -02）
- 本次修复提交：`74c05c6`（SimilarTo object-only，无索引结构变更）