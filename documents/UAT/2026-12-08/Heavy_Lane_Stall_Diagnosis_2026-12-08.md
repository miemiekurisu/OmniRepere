# RC2 Heavy Lane「卡死」定性诊断 — 2026-12-08（只读现场采样）

状态：**诊断完成（结论：不是死锁，也不是 governor 停用；是 heavy 单线程批次内串行长任务导致 `heavy_done` 长时间不涨）**

被测实例：`E:\OmniRepere\`（ps 1.1.0，用户视角解压安装目录）
观测方式：**严格只读**——`ps.exe ... index-status` 查询、进程计数器读取、`data\logs\indexd.log` 读取。
本次诊断未修改任何文件、未杀进程、未重启、未触发重索引、未执行任何删除类菜单操作。

---

## 0. 结论摘要

1. **不是死锁。** 00:32–00:59 窗口内 `heavy_done` 由 401 → **402**，`object_docs` 166,328 → **169,649**，`content_docs` 1,902,759 → **1,942,798**，`extract_errors_session` 121 → **128**，`parse_failures` 170 → **171**；`ffmpeg` 子进程在 00:44 / 00:57:08 / 00:59:28 三次新生，`indexd.log` 在 `16:59:45Z`（本地 00:59:45）仍在 demux MP4，CPU 持续消耗。五条独立证据链同向，排除死锁/静止。
2. **不是 governor 停用。** `indexd.log` 全文 governor 记录仅两条：`16:19:48Z mode=eco cpu_busy=0.723 user_uninterruptible=true model_lane=Skip` 与 `16:19:59Z mode=balanced cpu_busy=0.391 user_uninterruptible=false model_lane=Run`。此后无任何 `park`/停用记录，终态为 **Run**；且 heavy 通路的 park 分支只在 `Defer|Skip` 命中时进入（`crates/ps-engine/src/heavy.rs:475-493`），当前为 Run，不会进入。
3. **主因：heavy 是「单线程、批次内串行」执行，且单 job 内含 600 s ASR 窗口。** `heavy_in_flight=16` 是**批次标记（HEAVY_BATCH=16），不是 16 路并行**（`crates/ps-engine/src/lib.rs:58`，`heavy.rs:520,522`，`InFlightGuard` 整批结束才释放）。`heavy_done` 只在 job apply 后递增（`indexer.rs:3076,3087`），因此视频/音频长 job 可让 `heavy_done` 数十分钟纹丝不动，而机器实际在忙。
4. **真正的系统性问题不是「卡死」，而是 heavy 吞吐远低于 backlog 到达速率。** 27 分钟内 `heavy` 队列 40,909 → 42,012（+1,103），`heavy_done` +1；`heavy_dropped_oldest` 26,831 → 27,935。按当前串行吞吐（约 0.4 job/min、平均约 2.5 min/job）heavy 永远追不上普查队列。
5. **积压丢旧任务按用户口径可接受**（“新任务无所谓，因为本来任务就分轻重”），`heavy_dropped_oldest` 不算缺陷。

---

## 1. 被测实例与方法

| 项 | 值 |
|---|---|
| 安装根 | `E:\OmniRepere\`（只读观测） |
| 版本 | `ps 1.1.0`（`ps --version`） |
| 关键配置 | `l2 = false`、`l2_clip = true`、`video_frames = true`、`video_asr_seconds = 600`、`concepts = true`、`watch = "journal"`、`poll_interval_secs = 300` |
| 运行时 lane | `l2=on clip=on frames=on asr_seconds=600 concepts=on`（config `l2=false` 但 lane `l2=on`，属既有 KI-2026-11-30-01，非本问题） |
| 观测命令 | `ps.exe E:\OmniRepere\config.toml index-status`，单次探针耗时 **104 ms**（00:59:28 实测），对被测进程扰动可忽略 |
| 日志时区 | `indexd.log` 为 **UTC**；本地 Asia/Shanghai = UTC+8 |
| 主机 | i7-11800H（8C/16T）/ 63.6 GiB RAM |

只读约束说明：本次未递归遍历 `E:\OmniRepere\data`，只读 `data\logs\indexd.log` 与指定状态查询。

---

## 2. 采样明细

### 2.1 连续 6 点采样（00:32:40–00:42:41，每 2 min）

| 本地时刻 | heavy_done | in_flight | heavy 队列 | object_docs | content_docs | parse_failures | extract_errors | dropped_oldest | indexd CPU(s) | WS(MB) |
|---|---|---|---|---|---|---|---|---|---|---|
| 00:32:40 | 401 | 16 | 40909 | 166328 | 1902759 | 172 | 121 | 26831 | 48791.6 | 1816.6 |
| 00:34:40 | 401 | 16 | 40909 | 166328 | 1902759 | 172 | 121 | 26831 | 48886.3 | 1816.8 |
| 00:36:40 | 401 | 16 | 40909 | 166328 | 1902759 | 172 | 121 | 26831 | 48921.1 | 1777.6 |
| 00:38:40 | 401 | 16 | 40909 | **167328** | 1902759 | 173 | 122 | 26831 | 48955.6 | 1818.1 |
| 00:40:40 | 401 | 16 | 40909 | 167328 | 1902759 | 173 | 122 | 26831 | 49031.5 | 1783.6 |
| 00:42:41 | 401 | 16 | 40909 | 167328 | 1902759 | 173 | 122 | 26831 | 49093.9 | 1821.3 |

- CPU 增量：**+302.3 s / 601 s ≈ 0.50 核持续**（不是 0，也不是满载）。
- `object_docs` 在 00:36→00:38 间 +1,000，说明**轻任务通路仍在提交**，heavy 序号指标不动与轻通路无关。
- WS 在 1.78–1.82 GB 之间波动（批次 apply 的分配/释放），无单调增长。

### 2.2 前序采样（记录值）

| 本地时刻 | heavy_done | object_docs | parse_failures | extract_errors_session |
|---|---|---|---|---|
| 约 00:11–00:16 | 400 → 401 | — | — | — |
| 约 00:48:43 | 401 | 168328 | 177 | 126 |
| 约 00:53:00 | 401 | 169328 | 170 | 127 |
| 00:55:05 | 401 | 169328 | 170 | 127 |

> `parse_failures` 出现 177 → 170 的回落，说明该值是**按轮次重算的 gauge，不是累计计数器**；本报告按实测值记录，不做单调性断言，并列入“口径待明确”清单（§7）。

### 2.3 决定性采样（00:59:28，本次实测）

```
index paused=false object_docs=169649 content_docs=1942798 pending=4
heavy=42012 heavy_in_flight=16 heavy_saturated=false heavy_done=402
heavy_done_saturated=false heavy_enabled=true census_settled=true
parse_failures=171 parse_failures_saturated=false extract_errors_session=128
heavy_dropped_oldest=27935 sample_backfill=pending 1/2 heavy_backfill=pending 1/2
generations object=695 content=565
scan expected_total=464164 skipped_total=2386 (roots may nest)
#1 files=150767 expected=445039 skipped=2337 denied=0 hashes=100744c/0r/3631s/8f offline=no path=z:\
#2 files=19076 expected=19125 skipped=49 denied=0 hashes=6920c/0r/1217s/0f offline=no path=w:\downloads\complete\
```

与 00:55:05 对照：`heavy_done 401 → 402`、`object_docs 169328 → 169649`、`content_docs 1902759 → 1942798`、`extract_errors 127 → 128`、`generations object 693 → 695`。**四类独立计数同时前进**，死锁不成立。

---

## 3. 进程与 `ffmpeg` 生命周期（未卡死的第二证据链）

| 本地时刻 | 进程 | PID | CPU(s) | WS | 启动时间 |
|---|---|---|---|---|---|
| 00:55 | personal-indexd | 44852 | 49543.88 | 1204.0 MB | 2026-12-07 07:51:44 |
| 00:55 | llama-server | 10260 | 2793.77 | 934.8 MB | 2026-12-07 07:58:14 |
| 00:55 | OmniRepere (GUI) | 44188 | 84.00 | 118.7 MB | 2026-12-07 07:51:42 |
| 00:59:28 | personal-indexd | 44852 | **49735.83** | **1693.1 MB** | 同上（未重启） |
| 00:59:28 | llama-server | 10260 | **2793.77（4 分钟零增量）** | 934.8 MB | 同上 |
| 00:59:28 | OmniRepere (GUI) | 44188 | 84.00 | 118.8 MB | 同上 |
| 00:59:28 | ffmpeg | **45716** | 0.047 | 11.1 MB | **2026-12-08 00:59:28** |

- `indexd` PID 全程未变 → 无崩溃、无自动重启；CPU 从 49,543.88 → 49,735.83（**+191.9 s / 263 s ≈ 0.73 核**），全程真实计算。
- `ffmpeg` 出现 **三次新生**：35988（≈00:44）→ 00:48 前退出；29280（00:57:08）→ 退出；45716（00:59:28）。子进程按需拉起，证明视频/音频抽取队列持续被消费。
- `llama-server` 4 分钟 CPU 零增长 → **空闲挂载，未在做推理**；当前 CPU 压力不是 VLM 造成的。
- `indexd` WS 从 1.20 GB 升到 1.69 GB（00:55→00:59），是批次 apply 阶段的峰值抬升，非泄漏（此前 6 点采样在 1.78–1.82 GB 后回落过）。

### 3.1 `indexd` 长时平均负载

启动 2026-12-07 07:51:44 → 00:59:28 共 **61,664 s wall**，累计 CPU **49,735.8 s** → 平均 **0.81 核**（8C/16T 机器上约 5% 全机占用）。这是「能干活但不抢机器」的形态，符合设计目标，但也解释了吞吐上限。

---

## 4. Governor 证据（排除“被限流停掉”）

`indexd.log` 全文匹配 `mode=` / `model_lane` 只有两条记录：

```
2026-12-07T16:19:48.973477Z INFO ps_engine: resource governor mode=eco override_mode=None
  cpu_busy=Some(0.7228682) cpu_pressure=Normal on_battery=Some(false)
  mem_available=Some(31195947008) commit_available=Some(31173603328)
  user_uninterruptible=Some(true) foreground_queries=0 model_lane=Skip

2026-12-07T16:19:59.018395Z INFO ps_engine: resource governor mode=balanced override_mode=None
  cpu_busy=Some(0.39069313) cpu_pressure=Normal on_battery=Some(false)
  mem_available=Some(31418908672) commit_available=Some(31438524416)
  user_uninterruptible=Some(false) foreground_queries=0 model_lane=Run
```

- 本地时间 00:19:48 短暂 eco（`model_lane=Skip`，11 秒），00:19:59 恢复 `balanced / model_lane=Run`，**此后 40 分钟无任何 governor 状态变化**。
- 结论：`Skip` 只影响 model lane，且只持续 11 秒；heavy 队列在此期间并未进入 park（park 仅由 `Defer|Skip` 触发，见 `heavy.rs:475-493`）。**“CPU 高导致停止”不成立**；CPU 高是 heavy 自己在干活。
- 附带观测：`cpu_busy=0.72` 时判 eco 是整机口径（含 GUI/其他应用），与“低资源不打扰用户”的目标一致，但会周期性给 model lane 让路——这与 `heavy_done` 长时间不动无关（heavy 不依赖 model lane 的 park 开关，VLM caption job 才依赖）。

---

## 5. 代码事实：为什么 `heavy_done` 会长时间不涨

| 位置 | 事实 |
|---|---|
| `crates/ps-engine/src/lib.rs:58` | `HEAVY_BATCH = 16` |
| `crates/ps-engine/src/lib.rs:61` | `HEAVY_IDLE_TTL = 60s` |
| `crates/ps-engine/src/lib.rs:63` | `HEAVY_TICK = 500ms` |
| `crates/ps-engine/src/heavy.rs:245` | `pop_batch(max)` 一次取出最多 16 个 job |
| `crates/ps-engine/src/heavy.rs:520` | `InFlightGuard::new(queue, queue.pop_batch(options.batch))` |
| `crates/ps-engine/src/heavy.rs:522` | `for job in jobs.jobs()` —— **批次内串行 apply**，无并行 |
| `crates/ps-engine/src/heavy.rs:555` | `Drop for InFlightGuard` 整批结束才 `release_in_flight` → 期间 `heavy_in_flight` 恒为 16 |
| `crates/ps-engine/src/indexer.rs:3076` | `complete_heavy_job` |
| `crates/ps-engine/src/indexer.rs:3087` | `heavy_done_put` 在 **job apply 之后** 递增 |
| `crates/ps-engine/src/state.rs:32` | `ANALYSIS_VIDEO_ASR_SECONDS_KEY = b"policy/analysis_video_asr_seconds"` |
| `E:\OmniRepere\config.toml:25` | `video_asr_seconds = 600` |

推论：

- `heavy_in_flight=16` 是「本批 16 个 job 已被标记在飞」，**不是 16 线程并行**。
- 单 job 若是长视频：抽帧（多段）+ 音频解码 + ASR（窗口 600 s）+ 概念识别，单 job 几分钟到十几分钟是正常值。
- 16 个 job 串行时，整批可达 **数十分钟**；`heavy_done` 是 per-job 计数，只有在每个 job 的 apply 完成那一刻才 +1，所以会「半小时不动一下、然后 +1」——本次观测到的正是这一形态。
- 对照实测：`heavy_done` 402 次累计、约 61,664 s wall → 平均 **≈153 s/job**，与“视频/ASR 主导、串行执行”一致。

---

## 6. 日志口径（避免误计数）

窗口 `2026-12-07T16:00–16:29Z`（本地 00:00–00:29）逐行统计：

- 窗口行数 **2,126**
- `ERROR` **1 条**：`16:17:58.161Z ERROR lopdf::reader: Object load error at offset 4791507`（损坏 PDF 内联对象，容错后继续）
- `WARN` **108 条**：`symphonia_core::formats::probe: skipped N bytes of junk`（音频容器容错）、PDF 字体 fallback 等，全部可继续

> 更正：早前“窗口内 40 条 ERROR”的说法是误计数（把含 `ERROR` 字样的上下文/换行重复计入），实际为 **1 条**。

活动性证据（证明 heavy 通路在工作，而非空转）：

```
2026-12-07T16:59:29.195709Z INFO symphonia_format_isomp4::demuxer: stream is seekable with len=18063371 bytes.
2026-12-07T16:59:31.503707Z INFO symphonia_bundle_mp3::demuxer: using xing header for duration
2026-12-07T16:59:44.514745Z INFO symphonia_format_isomp4::demuxer: stream is seekable with len=39100760 bytes.
2026-12-07T16:59:45.822170Z INFO symphonia_format_isomp4::demuxer: stream is seekable with len=39100760 bytes.
```

- `heavy` 关键字在 `indexd.log` 中出现 **0 次** → 当前**没有 per-heavy-job 日志**，这是本次诊断只能靠计数器间接判定的根本原因（见 §8 建议 1）。

---

## 7. 已知问题清单（本次一并记录，均不阻塞）

| 编号 | 问题 | 影响 | 处置 |
|---|---|---|---|
| KI-2026-11-30-01（既有） | config `l2=false` 但运行时 lane `l2=on` | 与“默认不烧 CPU 做生成式分析”的预期不一致 | 已在册，后续统一修；本次不影响结论 |
| 新观察 A | `.ts`（TypeScript 源文件）被当作 MPEG-TS 视频进入抽取器 → `single-pass video fan-out degraded` | 产生无效 WARN、浪费少量 CPU（实例：`...\typescript-language-features\node_modules\...\Compiler...ts`，16:59:34Z） | 建议：视频抽取按容器嗅探而非扩展名白名单，或把 `.ts` 从视频扩展名表剔除 |
| 新观察 B | 真实 mp4 单遍 fan-out 拒绝：`Z:\Library\动画片\機動戦士ガンダム 第08MS小隊\...第3話...mp4` 于 16:33:00Z degraded | 该文件走降级路径，特征质量下降 | 需单独跟进（可列出拒绝原因码） |
| 新观察 C | `parse_failures` 非线性（177→170） | 口径不明：疑似按轮次重算的 gauge | 建议明确为 session 累计或改名 `parse_failures_current` |
| 新观察 D | `heavy_in_flight` 易被误解为并行度 | 运维/审计误判（本次问题即由此引发） | 建议改名为 `heavy_batch_in_flight` 或在文档标注 |
| 新观察 E | heavy 无 per-job 日志 | 无法直接证明“正在处理哪个文件、耗时多少” | 建议按 job 记录 object id / path / kind / 耗时 / 结果 |
| 新观察 F | `heavy` 队列增长快于消费（+1,103 / 27 min，done +1） | heavy 实际不可收敛；`dropped_oldest` 持续上升 | 属吞吐设计问题，非缺陷；需在 RC 决策中明确「heavy 允许丢弃」与默认策略 |

---

## 8. 结论与建议动作（本次不改代码）

**定性结论：RC2 的 heavy 通路没有死锁、没有被 governor 停用、没有崩溃或 OOM。** 现象是「单线程串行长 job + per-job 才计数」造成的观感停滞，叠加「backlog 到达速率远高于串行吞吐」造成的永久追赶不上。

建议（按优先级，待排期）：

1. **加 per-heavy-job 日志**（object id、path、kind、阶段耗时、apply 结果）。这是消除此类误判的最低成本手段。
2. **拆解 heavy 单 job 成本分布**：抽帧 vs 音频解码 vs ASR vs 概念识别 vs VLM；确认 `video_asr_seconds=600` 是否是主要成本项，评估长媒体的窗口上限/跳过策略。
3. **明确 heavy 队列语义**：既然允许丢弃旧任务，建议在状态输出里区分「已丢弃」与「已完成」，并把 `heavy_done` 的 ETA 口径写进设置页说明。
4. **修 `.ts` 误路由**（低成本，减少无效 CPU 与 WARN 噪声）。
5. 上述 1–2 完成后，再做一次正式 heavy 吞吐基准（固定机器、固定目录、记录 job/s、CPU 核秒、WS 峰值）。

---

## 9. 采样产物

- `_tmp/uat/heavy_stall_sample3.log`（00:32:40–00:42:41，6 点）
- 本报告 §2.3 / §3 的 00:55 与 00:59:28 读数为本次现场直采
