# OmniRepere 重索引 E2E 实测报告（DRAFT — 待收敛后定稿）

> 附录：开发期完整会话记录（2026-11-03 起草并滚动更新）。其中部分 ETA、中间结论与状态口径已被主报告取代，仅用于追溯测量过程与问题发现；验收结论以 `OmniRepere_UAT_Index_Query_Perf_2026-11-04.md` 为准。

生成时间：2026-11-03 01:57 (Asia/Shanghai)；最近更新：2026-11-03 11:47
**12:54 更新（当前最新采样）**：`content_docs=129,667`（12:20 的 128,973 → +694/34.1min = **+20.4 条/分钟**，斜率与前几段完全一致，无拐点）；`object_docs=15,524`、`pending=0`、`heavy=4097`（cap 哨兵）、`err=0 panic=0`，四个后端 PID 全程未变（indexd 71860 / queryd 103840 / searchd 11456 / llama 7196）。pass2 heavy 累计 **2,115 个**（4.89 h，**432.6 个/小时**，最近 3h 431.3/h），pass2 事件覆盖 **8,533/15,133（56.4%，这是 light 扫描口径）**；heavy 墙钟占用 17,505 s / 17,604 s ≈ 99.4%。重复计算比例进一步升到 **2,089/2,115（98.8%）**。覆盖率仍与 08:17 字节级一致：photo 7,405/9,475、video 4,388/5,658，缺口 **3,340**；另 389 个对象从未 heavy。按 432.6 个/小时，剩余 13,018 个 → **heavy ETA ≈ 30.1 小时**。CPU 累计（12:53:42）：`llama-server 238,295.16 s`、`personal-indexd 96,068.12 s`。常驻四进程 private **3,418.0 MiB / WS 1,981.6 MiB**（llama 1300.9 / 867.0；indexd 1,964.5 / 956.1；queryd 130.7 / 122.4；searchd 2.2 / 21.7）。
**GUI 口径（用户 12:53 再次确认）**：Quick Search GUI 是**随需唤醒**程序，只有需要时才被唤起；窗口关闭或隐藏属设计行为，**不纳入任何崩溃排查、常驻资源基线或 E2E 常驻口径**。相关结论见 §7 与 §9.8.1。
**13:05 更新（第二次「崩溃」取证 + 连续采样）**：用户 12:55 前后再次报告「突然崩溃」，逐项取证后确认**应用栈无崩溃**（详见 §9.8.2）：四个后端 PID 与启动时间全部未变、`indexd.log` 持续追加、无新 dump、无 `Application Error/Hang/WER` 事件、GUI PID 105340 `Responding=True` 且 `visible_count=0/8`。13:01:40→13:04:41 每分钟采样：`content_docs` 129,789 → 129,849（**+19.9 条/分钟**），`object_docs=15524` 恒定。13:05 查询基准 `报告`：**p50 23.4 ms / p95 38.7 / p99 40.5**，`last_hits=20`，与 12:34 的 24.1 ms 同档，heavy 满载下查询仍健康。pass2 heavy 累计 **2,194 个**（5.09 h，**430.8 个/小时**，最近 3h 425.0/h），墙钟占用 18,238 s / 18,324 s≈99.5%，重复计算 98.8% 不变。新增 §9.9：提出「失焦自动隐藏 + IME 候选窗口抢焦点」成因假设（未验证）。
**12:40 更新（持续采样，含 ETA 口径修正）**：`content_docs=129,203`（12:10 的 128,787 → +416/21min，约 +19.8 条/分钟，斜率稳定）；`object_docs=15,524`、`pending=0`、`heavy=4097`、`err=0 panic=0`。**口径修正**：pass2_probe 的 **8,389/15,133（55.4%）是 light 扫描进度，不是 heavy 完成度**；pass2 的 heavy 实际只完成 **1,991 个**（4.59 h，433.5 个/小时，heavy 墙钟占用 16,436 s / 16,524 s = 99.5%），剩余 13,142 个 → **heavy ETA 约 30.3 小时**。其中 **1,958/1,991（98.3%）是对已完成对象的整条 heavy 重跑**（已浪费 16,138 s = 4.48 h），只有 33 个是新对象。CPU 斜率（12:31:39→12:32:39）：`llama-server +178.6 s ≈ 2.98 核`、`personal-indexd +22.1 s ≈ 0.37 核`。常驻 private 合计 3,385.6 MiB / WS 1,947.0 MiB。模型 `ready 6/6`。覆盖率仍与 08:17 一致（缺口 3,340），本轮不会自愈（§9.6.9 / §9.6.11）。
**12:11 更新**：用户明确 Quick Search GUI 是**按需唤醒（on-demand wake）**的程序，窗口关闭/隐藏属于设计行为，**不再作为崩溃或缺陷排查对象**。因此「11:34 突然崩溃」最终定性为：前端窗口侧观测现象，**应用栈无崩溃**，后端索引全程未中断。12:10 采样：`content_docs=128,787`（11:47 的 128,287 → +500/23min，约 +21.7 条/分钟），`object_docs=15,524`、`pending=0`、`heavy=4097`（cap 哨兵）、`err=0 panic=0`；pass2 **8,231/15,133（54.4%）**；覆盖率与 08:17 完全一致（photo 7,405/9,475、video 4,388/5,658、缺口 3,340）。常驻四进程 private 合计 3,390.9 MiB / WS 1,957.2 MiB（indexd 12:08 曾冲高至 private 2,154.3 / WS 1,141.5，随后回落）。
**11:56 更新**：`content_docs=128,441`（11:47 的 128,287 → +154/8min，约 +19.3 条/分钟），`object_docs=15,524`、`pending=0`、`heavy=4097`（cap 哨兵），后端 PID 未变（indexd 71860 / queryd 103840 / searchd 11456 / llama 7196）。pass2 前沿 **8,127/15,133（53.7%）**，OID 单调 8,122/8,126；覆盖率与 08:17 相同：photo 7,405/9,475、video 4,388/5,658，缺口仍 **3,340**（photo 2,070 / video 1,270），pass2 复碰缺口仍为 photo 3 / video 3。`coverage_now.py` 另报告 **389 个媒体对象从未执行过 heavy**（与 3,340 个"heavy 无 VLM 产物"是两个不同集合，含义待根因确认）。
状态：**测量进行中，索引未收敛**。11:47 复查：后端 PID 未变、日志持续追加且无 `ERROR/panic`；`content_docs=128287`、`pending=0`、`heavy=4097`（cap 哨兵），pass2 已到 **8,062/15,133（53.3%）**。覆盖率自 08:17 起零增长：photo 7,405/9,475（78.2%）、video 4,388/5,658（77.6%），合计 **3,340 个媒体对象仍缺 VLM 产物**（photo 2,070 / video 1,270）；pass2 至今只再次碰到 6 个缺口对象（photo 3 / video 3）且均未产生 VLM 产物，因此**这一轮扫描不会修复缺口**。`doctor` 同时返回 `warn heavy-pending`，在 `pending=0` 的情况下仍报告 durable backlog，直接印证内存队列读数不能用于收敛判定。常驻资源统计不含按需唤醒的 Quick Search GUI。本文档待根因修复且缺口归零后定稿。

**13:15 更新（口径收口 + 连续采样）**：用户第三次明确：**Quick Search 的 GUI 不用管，它本来就是按需唤醒的程序，只有需要才会被唤起**。因此窗口隐藏一律按设计行为处理：不排查、不计入资源基线、不作为 E2E 缺陷。§9.9 的 IME 抢焦点假设**就此收口归档，不再安排窗口激活类验证**（250 ms 前台探针只保留只读采样，不再驱动任何动作）。13:14 采样：`content_docs=130,091`（13:07 的 129,922 → +169/7min ≈ **+24 条/分钟**，斜率稳定），`object_docs=15,524`、`pending=0`、`heavy=4097`（cap 哨兵），`generations object=20553 content=20527`，扫描前沿仍在 `Z:\Library\电影\Other\zhcn`；四进程 PID 全部未变，探针 `err=0 panic=0`。13:12:54 → 13:13:54 `indexd` private 1,960.9 → 1,967.1 MiB、WS 952.4 → 958.7 MiB；`llama-server` private 1,296.0 → 1,300.7 MiB、WS 862.2 → 867.0 MiB；`queryd` private 稳定 130.7 MiB；`searchd` 2.3 MiB。CPU 累计（13:14:44）：`llama-server 242,419.73 s`、`personal-indexd 96,393.98 s`。索引仍未收敛，heavy 缺口结论不变（3,340 + 389），本轮不自愈。

**13:20 更新（连续采样，索引未收敛）**：`content_docs` 13:07=129,922 → 13:18:29=130,223，57 分钟窗口（12:20:48=128,973 → 13:17:55=130,194）斜率 **+21.38 条/分钟**，与全天斜率一致，无拐点；`object_docs=15,524` 恒定，`pending=0`，`heavy=4097`（cap 哨兵），`generations object=20588 content=20562`，扫描前沿仍为 `Z:\Library\电影\Other\zhcn`。`doctor` 仍返回 `warn heavy-pending`。pass2 heavy 累计 **2,290 个**（5.31 h，**431.4 个/小时**，最近 3 h 428.0/h，heavy 墙钟占用 19,015 s / 19,122 s ≈ 99.4%）；按此速率剩余约 13,000 个 → **heavy ETA ≈ 30 小时**。查询基准 13:19 `报告`：**p50 24.19 ms / p95 30.86 / p99 34.04**，`generation=20590`、`last_hits=20`，heavy 满载下与 13:05（23.4 ms）同档。60 s 探针自 11:37:42 起共 **102 条，`err=0 panic=0`**，唯一 `new_bytes=0` 为首条基线，之后最小 311 B/min，无停滞。四进程 PID 未变；13:18 private：indexd 1,963.8 MiB / WS 955.3，llama 1,300.8 / 865.7，queryd 130.9 / 122.6，searchd 2.2 / 22.0。CPU 斜率（13:16:45→13:17:45）：llama **+196.69 s ≈ 3.28 核**、indexd **+16.86 s ≈ 0.28 核**、queryd +1.42 s。

**13:22 更新（I/O 与磁盘取证）**：进程 I/O（5 s 采样）：`personal-indexd` 读 **avg 3.79 MB/s（峰值 18.1 MB/s）**、写 62 KB/s；`llama-server` 读 **0 B/s**（权重已常驻/页缓存）、写 270 B/s —— 说明索引期主要磁盘读来自取媒体文件与视频帧，VLM 不再重复读模型。磁盘：C 剩 21.4 GB、D 剩 39.2 GB；1 分钟窗口 C **-3.3 MB/min**、D +1.2 MB/min。追查发现 C 的消耗方**不是 OmniRepere**：`%LOCALAPPDATA%\Temp` 共 **35.9 GB / 318,970 文件**，其中 Visual Studio Installer 的 `BackgroundDownload.exe`（PID 112460，工作目录 `Temp\h5nkygso.vl5`）正在写 `dd_BackgroundDownload_20261103132241.log`，属 VS 后台下载。Temp 中 **21.4 GB / 2,024 项 ≥30 天**（含 `DockerDesktop` 461 MB、大量 ~10.6 MB GUID 解包目录，最大单项约 2.7 GB 级别分组）。按用户“谨慎清理”要求，本次仅盘点、未删除；工作区外递归删除被命令策略拦截，需用户手工或批准后用资源管理器/存储感知清理。页文件在 D：`D:\pagefile.sys` 64 GB，当前用 9.5 GB；系统可用内存 19.7 GB，页文件使用率 14.8%。

**13:28 更新（10 分钟采样）**：`content_docs` 13:28:05=**130,436**（12:20:48=128,973 → +1,463 / 67.1 min = **+21.79 条/分钟**），`object_docs=15,524`、`pending=0`、`heavy=4097`，`generations object=20651 content=20625`，前沿仍为 `Z:\Library\电影\Other\zhcn`。pass2 heavy 累计 **2,352 个**（5.46 h，**430.8 个/小时**，最近 3 h **429.3/h**，heavy 累计 19,558 s），剩余约 12,781 个 → **ETA ≈ 29.7 小时**。探针连续 `err=0 panic=0`；`indexd.log` 尾部 4,000 行 `ERROR|panic|FAILED|CRITICAL` **0 条**。覆盖率与 08:17 起的基线**逐字节一致**：photo `lane.vlm` **7,405/9,475（78.2%）**、OCR/CLIP 7,236（76.4%）；video `lane.vlm` **4,388/5,658（77.6%）**、ASR 5,657（100%）、CLIP 0；`pending media (no heavy)=389` 不变，缺口合计仍 **3,340**（photo 2,070 / video 1,270）。即：第二轮仍在整条重跑已完成对象，缺口对象未被重新调度。

**13:30 更新（连续查询序列，来自常驻探针）**：`query_latency_probe.py`（PID 67696，自 10-31 03:39 持续运行，2 分钟一轮）最近 30 分钟共 **45 个样本**（每个 query 各 15 个）。p50-of-p50：`1080` **20.7 ms**（max 23.5）、`视频 mp4` **21.6 ms**（max 25.4）、`韩国 制服` **15.6 ms**（max 19.0）；三查询合并 **median 19.3 ms / p95-of-p50 24.5 ms / max 25.4 ms**。与 13:19 单次 benchmark（24.19 ms）及 13:05（23.4 ms）同一量级，说明 heavy 满载期间查询延迟没有随时间恶化。查询序列原始数据：`_tmp/bench-results/stress-zhcn-20261031T0200Z/query_latency.csv`。

## 1. 结论摘要
- 索引未收敛（截至 11:47）：object_docs=15524、content_docs=128287（11:25 为 127831，22 分钟 +456，约 +20.7 条/分钟）、pending=0、heavy=4097（cap 哨兵，不是真实 backlog）。覆盖率 photo 7405/9475（78.2%）、video 4388/5658（77.6%），合计 **3340 个媒体对象仍缺 VLM 产物**（photo 2070 / video 1270），自 08:17 起零增长。最近 1,409 个 heavy 对象中 **1,376 个（97.7%）是对已完成对象的整条流水线重跑，只有 2 个（0.1%）命中缺口，33 个（2.3%）为 pass1 无活动的新对象**；pass2 至今只再次碰到 6 个缺口对象（photo 3 / video 3）且均未产生 VLM 产物 → 本轮扫描不会修复缺口（§9.6）。`doctor` 返回 `warn heavy-pending`，与 `pending=0` 同时出现，证明 durable backlog 仍然存在。原 ETA 08:45–09:45 已失效；pass2 已扫 8,062 个，剩余 7,071 个，按约 480 对象/小时约 14.7 小时，但“跑完”≠“收敛”。
- 查询延迟：重索引前 p50 16.7 ms → 重索引期间 p50 19.3 ms（+2.6 ms / +16%）；最近 60 分钟 p50 18.3 ms、p95 23.3 ms、p99 25.3 ms，未随索引继续恶化（§8）。绝对增量 ≤3 ms，查询路径未被 VLM 满载显著拖垮。
- 模型 6/6 ready：BGE 已装载、OCR 就绪按需、PicoDet 已装载、CLIP 就绪按需、VLM 就绪按需、ASR 已装载。
- 视频帧通道产生 5,904 条 `single-pass video fan-out partially recovered` WARN，去重后 2,089 个唯一路径，全部 `cues=0`；其中 5,669 条是「视频无字幕流」，5,801 条仍取到 8 个关键帧，属提示级别噪声而非数据损坏（§9.7）。
- 已确认缺陷清单 15 项 + 专项核查 §9.1–§9.7，均只记录，未修改 production code。

## 2. 环境与配置
- Staging：`_tmp\staging\OmniRepere\Release\`（`ps.exe`、`config.toml`、`staging.env`）
- 数据目录：`...\Release\data\`（business、content-index、object-index、engine-state、previews、textstore、logs）
- 索引根：1 个，`Z:\Library\电影\Other\zhcn`（label `zhcn`）
- 通道策略：`lanes l2=on clip=on frames=on asr_seconds=600 concepts=on`
- 进程：`personal-indexd`、`personal-queryd`、`personal-searchd`、`llama-server`
- Quick Search GUI `OmniRepere.exe` 为**按需唤醒**程序，不计入常驻统计。

## 3. 数据规模
- `scan expected_total=15658`，`files=15522`，`skipped=136`（口径差异见 §10）
- 唯一 light.build_docs 对象：15522
- heavy 产物覆盖（11:15 复查，覆盖率与 08:17 完全一致）：photo 9475 个对象中 7405 有 lane.vlm（78.2%）、7236 有 OCR/CLIP（76.4%）；video 5658 个对象中 4388 有 lane.vlm（77.6%）、5657 有 ASR（100%）、0 有 CLIP。缺口：photo 2070 + video 1270 = 3340。
- 全历史累计（11:15）：`lane.vlm` 48,173 次、`lane.photo_pipeline` 48,173 次（一一对应，说明每次 pipeline 只发一次 VLM span）；`heavy.*` 16,518 条事件落在 15,133 个唯一对象上，其中 **1,385 个对象执行了 2 次 heavy**（photo 871 / video 514），13,748 个只执行 1 次。
- 去重后日志共 244,211 条 `index phase timing` 记录（3 个日志源合并去重，丢弃 158,322 条重复行），用于本节与 §5、§9 的全部统计。
- 文件类型分布（测量期扫描口径，待独立核对）：.jpg 9177 / .mp4 5328 / .avi 377 / .mov 75 / .png 57 / .TS 54 / .m4v 47 / .wmv 25 / .mkv 2

## 4. 时间线
- 重索引起点：2026-11-01T05:00:19Z（13:00 本地）
- 最近活动：2026-11-03T03:13:53Z（11:13 本地），heavy.photo/lane.vlm 仍在写入。
- 观测窗口：46.2 小时（含暂停窗口与 heavy 停摆窗口，见 §6.1、§9.6、§10）。

## 5. 阶段性能（去重后）
| lane | calls | sum_s | mean_s | p50 | p90 | p95 | p99 | max |
|---|---|---|---|---|---|---|---|---|
| `lane.vlm` | 48173 | 92916.0 | 1.929 | 1.882 | 2.457 | 2.661 | 3.112 | 12.527 |
| `lane.photo_pipeline` | 48173 | 113975.1 | 2.366 | 2.062 | 3.681 | 4.635 | 6.016 | 15.440 |
| `lane.picodet` | 48172 | 6049.3 | 0.126 | 0.119 | 0.151 | 0.176 | 0.279 | 2.109 |
| `light.build_docs` | 23797 | 80465.5 | 3.381 | 2.719 | 7.455 | 12.103 | 22.374 | 187.331 |
| `light.identity` | 23797 | 2126.8 | 0.089 | 0.063 | 0.128 | 0.180 | 0.635 | 20.296 |
| `lane.bge` | 13167 | 580.5 | 0.044 | 0.014 | 0.117 | 0.127 | 0.144 | 0.293 |
| `heavy.photo` | 10342 | 84239.3 | 8.145 | 4.118 | 6.364 | 7.139 | 22.153 | （含污染值，见 §10） |
| `lane.clip` | 8079 | 1496.6 | 0.185 | 0.163 | 0.277 | 0.316 | 0.414 | 0.707 |
| `lane.ocr` | 8078 | 14985.8 | 1.855 | 1.697 | 3.039 | 3.349 | 4.347 | 10.524 |
| `heavy.video` | 6167 | 81818.6 | 13.267 | 15.581 | 20.611 | 22.107 | 25.940 | 41.796 |
| `lane.asr` | 6098 | 13099.3 | 2.148 | 1.406 | 4.498 | 6.532 | 13.013 | 30.008 |
| `light.reconcile` | 168 | 43039.0 | 256.185 | 0.000 | 46.544 | 52.570 | 59.177 | （含污染值） |

统计窗口 `2026-11-01T05:00:19Z – 2026-11-03T03:13:53Z`（46.23 h），来自 `agg_all.py` 对 3 个日志源按完整行合并去重后的 48,173 条 `lane.vlm` 记录（all lanes 共 244,211 条 timing 记录）。

注：`heavy.photo` / `light.reconcile` 各含一条约 11.5 小时（41463170978 µs / 41503033056 µs）的异常长尾，落在 2026-11-02T07:33Z，期间其他 lane 持续活动 → 计时器跨阻塞窗口未停，非真实计算耗时。

## 6. 吞吐与 ETA
| 时间 | photo | video | pending |
|---|---|---|---|
| 00:02 | 7445 | 4504 | 3573 |
| 00:17 | 7505 | 4543 | 3474 |
| 00:32 | 7568 | 4580 | 3374 |
| 00:47 | 7627 | 4621 | 3274 |
| 01:02 | 7703 | 4657 | 3162 |
| 01:17 | 7765 | 4698 | 3059 |
| 01:32 | 7838 | 4733 | 2951 |
| 01:48 | 7904 | 4770 | 2848 |
| 02:03 | 7971 | 4809 | 2742 |
| 02:18 | 8029 | 4844 | 2649 |
| 02:33 | 8082 | 4882 | 2558 |
| 02:48 | 8131 | 4919 | 2472 |
| 03:03 | 8135 | 4922 | 2465 |
| 03:18 | 8280 | 4993 | 2249 |
| 03:33 | 8350 | 5021 | 2151 |
| 03:49 | 8414 | 5053 | 2055 |
| 04:04 | 8486 | 5082 | 1954 |
| 04:19 | 8541 | 5119 | 1862 |
| 04:34 | 8604 | 5152 | 1766 |
| 04:49 | 8677 | 5188 | 1657 |
| 05:04 | 8729 | 5221 | 1572 |
| 05:19 | 8796 | 5252 | 1474 |
| 05:34 | 8846 | 5290 | 1386 |
| 05:49 | 8922 | 5327 | 1273 |
| 06:05 | 8978 | 5366 | 1178 |
| 06:20 | 9044 | 5404 | 1074 |
| 06:35 | 9110 | 5441 | 971 |
| 06:50 | 9172 | 5478 | 872 |
| 07:12 | 9255 | 5536 | 731 |
| 07:22 | 9285 | 5561 | 676 |
| 07:42 | 9372 | 5606 | 544 |
| 07:52 | 9408 | 5629 | 485 |
| 07:02 | 9222 | 5508 | 792 |
| 08:12 | 9475 | 5658 | 389 |

补充：03:03–03:18 之间 photo/video 计数几乎不动（8131→8135 / 4919→4922），随后恢复，疑似一次短暂的调度/GC/源 I/O 停顿；不影响最终收敛判定，但需在定稿时复核该窗口日志。

05:19 复核：35 分钟内 pending 1691→1474（−217），photo +143、video +74；`content_docs` 118688→119666 同步增长；`llama-server` 累计 CPU 每秒约 +2.6 s（≈2.6 核），`indexd` 约 +0.2 核 → VLM 推理持续满载，通道无停滞。

04:12 交叉核对：index-status 显示 content_docs=117967 且仍在增长，pending=0、heavy=4097（队列封顶假读数）；llama-server 实时约 3.4 核、personal-indexd 约 0.2 核，证明 heavy 阶段仍在做 VLM 推理而非空转。
07:02 复核：06:52–07:02 十分钟 pending 859→792（−67），photo +43、video +24，约 6.7 媒体对象/分钟（≈400/h）；media_remaining=631，按当前速率 ETA 约 08:30–08:45。常驻资源保持平稳：llama-server 1297.8 MB / 3.1 核，personal-indexd 1935.9 MB，queryd 127.5 MB，最近 10 分钟 ERROR=0。


### 6.1 收敛判定口径修正（2026-11-03 08:35，只读核查）

- pending = docs(15522) − photo(9475) − video(5658) = 389，这是非媒体文件数（文本/其他文档），不是待办队列；media_remaining = pending − 161 只是同一错值再减常量。
- 因此 pending ≤ 1 的收敛条件永不成立：原 watcher（PID 15688）会跑满 40 轮（约 13:12）后退出，且不会写出 CONVERGED。该判定逻辑属于测量脚本缺陷，不是应用缺陷。
- 正确收敛口径应为：heavy.* 日志活动连续 20 分钟为 0，且 photo / video / content_docs 三个计数稳定，且 lane.vlm 覆盖不再增长。
- 真实待办应以“缺产物的媒体对象”计量：照片 2,070 张（9475 − 7405 有 lane.vlm），视频 1,270 个（5658 − 4388 有 lane.vlm），合计 3,340 个对象处于修复性重跑。
- 交叉验证：同一 photo OID 3100219473395010673 在 2026-11-01T05:36:29Z 与 2026-11-03T00:34:36Z 各有一次 heavy.photo（micros 4908564 / 3451801），证明重跑是同一对象再次处理，而非重复日志行。
- 修复吞吐（08:15–08:32 窗口）：heavy.photo 70 个唯一 OID、heavy.video 47 个唯一 OID，约 4.1 张/分 + 2.8 个/分；按此推算剩余 3339 个对象 ETA 约 16:30–17:30（若吞吐保持）。
- 结论：索引主体（L0/L1 + 首轮 heavy）已完成，但 09:27 复查否定了“正在补产物”的判断：heavy 在冗余重跑，覆盖率不增长；在根因修复且 3340 个缺口归零前不应宣称“索引收敛”。

**09:27 复查（只读，仍无收敛）**

- 最近 heavy 窗口（>=2026-11-03T01:04Z）：176 个事件、176 个唯一 OID，**176/176 在事件之前已有 lane.vlm，first-ever = 0**；类型为 heavy.photo 108 / heavy.video 68。
- 覆盖率 08:53 → 09:27 无增长（photo lane.vlm 7405、video 4388 完全一致），说明 heavy 的算力没有转化为缺口修复。
- 全历史去重后，有 545 个 OID 出现 >1 次 heavy.*（脚本口径：按完整行去重后统计 heavy OID 频次）；这是“同一对象多轮处理”的直接证据。
- 因此当前吞吐指标（约 74–83 条 heavy 日志/10 分钟）不能换算为收敛 ETA；应先修复重复入队/状态不新鲜问题，再重新计时。

**10:18 复查（只读）：给出"本轮扫描不会修复缺口"的判定**

- 吞吐：11-03T00 424 条 heavy/h、T01 453 条/h、T02（前 18 分钟）84 条 → 约 **430 个对象/小时**。
- 覆盖：photo `lane.vlm` 7,405、video 4,388，自 **08:17 起 2 小时零增长**；同期 `content_docs` 从 125,060 涨到 126,266（+1,206），说明算力全部消耗在重跑而非补缺。
- 第二轮扫描进度（`_tmp/scripts/pass2_probe.py`，按 OID 单调）：已处理 7,339 个唯一对象，覆盖全部 15,133 个 heavy 对象的 **48.5%**，OID 单调性 7,335/7,338。
- **扫描前沿已越过全部缺口**：pass2 当前最大 OID = 18,446,450,892,497,736,188；缺口 photo 最大 OID = 15,565,351,614,772,868,558，缺口 video 最大 OID = 17,391,851,516,943,359,882，两者均小于前沿，"heavy 对象 OID ≤ 前沿" = 15,133/15,133。缺口对象已被扫过却未被重新入队 → **扫描跑完也不会修复它们**。
- 剩余合法待办估算：15,133 − 7,339 − 3,340 ≈ **4,454 个对象**，按 430/h 约 **10.4 小时**（本地约 20:30 前后）。这只是"第二轮跑完"，不等于收敛，也不等于缺口修复。

**10:45 复查（只读，仍无收敛）**

- `index-status`：object_docs=15524、content_docs=126805（10:28 为 126457，约 +15 条/分钟）、pending=0、heavy=4097（cap 哨兵）。
- 第二轮扫描：7,587 / 15,133 = **50.1%**；OID 单调性 7,583/7,586；当前最大 OID 18,446,450,892,497,736,188，仍大于全部缺口 OID。
- 最近 heavy 窗口（>=2026-11-03T00:00Z）：1,183 个唯一对象；1,148（97.0%）为 pass1 heavy+vlm 的完整重跑，2（0.2%）命中缺口，33（2.8%）为 pass1 无活动的新对象；heavy 后新增 lane.vlm = 0。
- 覆盖率仍为 photo 7,405 / video 4,388（自 08:17 未变）；缺口仍为 2,070 / 1,270。
- 剩余合法待办 ≈ 15,133 − 7,587 − 3,340 ≈ **4,206 个对象**，按约 430/h 约 **9.8 小时**（本地约 20:30 前后）。

**11:15 复查（只读，仍无收敛）**

- `index-status`：object_docs=15524、content_docs=127582（10:28 为 126457，约 +17 条/分钟）、pending=0、heavy=4097（cap 哨兵）。
- 第二轮扫描：7,814 / 15,133 = **51.6%**；OID 单调性 7,810/7,813；当前最大 OID 18,446,450,892,497,736,188，仍大于全部缺口 OID。
- 最近 heavy 窗口（>=2026-11-03T00:00Z）：1,409 个唯一对象；1,376（97.7%）为 pass1 heavy+vlm 的完整重跑，2（0.1%）命中缺口，33（2.3%）为 pass1 无活动的新对象；heavy 后新增 lane.vlm = 0。
- 覆盖率仍为 photo 7,405 / video 4,388（自 08:17 未变）；缺口仍为 2,070 / 1,270。
- 全历史 heavy 事件 16,518 条 / 15,133 个唯一对象，其中 1,385 个对象执行 2 次（photo 871 / video 514），无 3 次及以上。
- 剩余合法待办 ≈ 15,133 − 7,814 − 3,340 ≈ **3,979 个对象**，按约 430/h 约 **9.3 小时**（本地约 20:30 前后）。

## 7. 资源占用（常驻后端，排除按需唤醒的 Quick Search GUI）

**测量口径（用户 2026-11-03 11:56 明确）**：Quick Search GUI 是随需唤醒程序，只有需要时才被唤起，因此 **不进入常驻资源基线**，也不计入 E2E 常驻口径。常驻统计固定为四个后端进程：`llama-server + personal-indexd + personal-queryd + personal-searchd`。GUI 的内存、CPU、Tab 切换延迟只在唤醒时段单独测量与评估（见 §8、§9.12）。

采样窗口 2026-11-03 00:02-03:16，195 个样本（`probe-proc.csv`）；06:30-07:02 抽查（`watch-detached.jsonl`）数值与下表一致：

| 进程 | Private MB min/mean/max | WS MB min/mean/max | CPU 核数 mean/p95 |
|---|---|---|---|
| llama-server | 1294.8 / 1298.7 / 1302.3 | 859.9 / 863.5 / 866.9 | 3.15 / 3.63 |
| personal-indexd | 1924.2 / 1948.6 / 2274.1 | 679.3 / 723.5 / 955.5 | 0.31 / 0.52 |
| personal-queryd | 121.8 / 124.4 / 125.9 | 86.7 / 97.8 / 111.3 | - |
| personal-searchd | 2.2 / 2.2 / 2.2 | - | - |
| **常驻合计 Private** | **3346.9 / 3373.8 / 3699.5** | - | - |

说明：

- `OmniRepere.exe`（Quick Search）为按需唤醒程序，**不计入常驻统计**（采样约 235 MB，仅在唤醒时存在）。用户已确认（2026-11-03 06:24）：该 GUI 只在需要时才被唤起，因此常驻资源口径仅统计 `llama-server + personal-indexd + personal-queryd + personal-searchd`；GUI 的内存/卡顿仅在唤醒时段单独评估，不进入后台占用基线。
- 索引期间总线数约 3.5 核，其中 `llama-server` 稳定占约 3.15 核（p95 3.63），`indexd` 仅 0.31 核 -> heavy 通道瓶颈是 VLM 推理，不是磁盘解析。
- 常驻 3.3-3.7 GB 中 `llama-server` 约 1.3 GB 为 Qwen VLM 常驻；这是后续 LLM 轻量化（Q4 / LFM2.5 / 彻底卸载）的主要目标。
- 10:41 复查（Get-Process）：llama-server 1300.4 MiB private / 866.6 MiB WS；personal-indexd 1952.0 / 874.3；personal-queryd 128.3 / 115.8；personal-searchd 2.2 / 21.7 → 常驻合计 **3382.9 MiB private / 1878.4 MiB WS（约 3.30 GiB / 1.83 GiB）**。OmniRepere.exe 235.6 / 131.9 存在，但按需唤醒，不计入。CPU：10:28 5 秒差分为 llama 3.95 核、indexd 0.08 核（00:02–03:16 窗口的 llama 3.15 / indexd 0.31 为更长时间均值）。
- 11:13 复查（Get-Process）：llama-server 1301.9 MiB private / 867.9 MiB WS；personal-indexd 1953.7 / 944.4；personal-queryd 128.3 / 117.1；personal-searchd 2.2 / 21.7 → 常驻合计 **3386.1 MiB private / 1951.1 MiB WS（约 3.31 GiB / 1.91 GiB）**。`personal-indexd` 的 Working Set 由 874 MiB 升到 944 MiB 而 Private 基本不变，属于重跑期间页表/缓存驻留变化，不是新增内存泄漏证据。OmniRepere.exe 235.7 / 131.9 存在但按需唤醒，不计入。
- 用户 2026-11-03 09:26 再次确认：Quick Search GUI 只在需要时唤起，常驻统计不得包含它；GUI 卡顿/内存只在唤醒时段单独评估。
- 用户 2026-11-03 11:56 再次确认同一口径。
- 11:55 复查（Get-Process）：llama-server 1296.7 MiB private / 862.9 MiB WS；personal-indexd 1955.7 / 946.5；personal-queryd 129.1 / 119.7；personal-searchd 2.2 / 21.7 → 常驻合计 **3383.7 MiB private / 1950.8 MiB WS（约 3.30 GiB / 1.90 GiB）**。较 11:47 的峰值 3491.6 / 2050.6 回落，说明该峰值是波动（indexd WS 复用缓存），不是单调增长。OmniRepere.exe 未计入。
- 收敛后的空闲值需在模型 TTL 卸载后单独采样（待补）。

## 8. 查询延迟（重索引前 vs 重索引期间）

探针：固定 3 个查询（`1080`、`视频 mp4`、`韩国 制服`），`--top-k 20`，每轮 3 条，约 1 分钟一轮；数据 `_tmp\bench-results\stress-zhcn-20261031T0200Z\query_latency.csv`。

**基线（重索引前，2026-10-30T18:42Z – 2026-11-01T05:00Z，n=3045）**

| 指标 | p50 | p95 | p99 | max |
|---|---|---|---|---|
| 单次 p50_ms | 16.7 | 24.4 | 27.4 | 36.5 |
| 单次 p95_ms | 20.7 | 35.1 | 43.0 | 104.8 |
| 单次 p99_ms | 26.0 | 43.9 | 61.8 | 414.2 |

**重索引期间（2026-11-01T05:00Z 起，仅取 object_docs≥1000，n=3954，截至 2026-11-03T02:45Z）**

| 指标 | p50 | p95 | p99 | max |
|---|---|---|---|---|
| 单次 p50_ms | 19.3 | 27.1 | 29.9 | 35.1 |
| 单次 p95_ms | 23.2 | 37.7 | 45.8 | 79.7 |
| 单次 p99_ms | 27.2 | 45.6 | 57.4 | 122.8 |

分查询中位 p50：`1080` 22.2 / `视频 mp4` 20.8 / `韩国 制服` 15.9 ms（基线对应值 18.7 / 17.5 / 15.6 ms）。

**最近 60 分钟窗口（2026-11-03T01:12Z – 02:45Z，n=141，object_docs 稳定 15524）**

| 指标 | p50 | p95 | p99 | max |
|---|---|---|---|---|
| 单次 p50_ms | 18.3 | 23.3 | 25.3 | 25.9 |
| 单次 p95_ms | 22.0 | 29.0 | 35.9 | 38.1 |
| 单次 p99_ms | 24.8 | 37.0 | 41.9 | 42.2 |

结论与限制：

- 重索引期间相对基线：p50 +2.6 ms（+16%）、p95 +2.7 ms（+11%）、p99 +2.5 ms（+9%），绝对增量不超过约 3 ms；查询路径在 VLM 满载（llama 约 3.95 核）下仍保持 20-30 ms 量级，最近 60 分钟 p50 反而回落到 18.3 ms；分查询 recent 60min p50 为 `1080` 19.4 / `视频 mp4` 20.3 / `韩国 制服` 14.3 ms（各 n=47）。
- 命中数在所有窗口恒为 20，是 `--top-k 20` 的分页上限，**不能据此判断召回率**；召回质量需在用标注集做 A/B（现有 3 个查询只证明延迟，不证明质量）。
- 早期 `object_docs=2` 的样本属于重索引启动时索引被清空的重建窗口，已在此表中排除；全量口径（n=3648）会略微低估延迟。
- 查询探针在收敛后仍继续运行，将自动产出空闲期基线，用于确认"重索引结束后延迟是否回落"。
- 本条为后端查询路径；Quick Search GUI 的输入/列表/tab 切换体验属于前端工作流，单独测量，不计入本表。

**12:34 实时复测（heavy 满载进行中，`generation=20277`、`last_hits=20`，每个 query 15 rounds / warmup 2）**

| query | p50_ms | p95_ms | p99_ms |
|---|---:|---:|---:|
| `报告` | 24.1 | 36.2 | 36.2 |
| `视频` | 31.8 | 42.3 | 42.3 |
| `风景` | 23.7 | 25.6 | 25.6 |
| `中兴` | 28.3 | 34.9 | 34.9 |

结论：在 `llama-server ≈ 2.98 核`、`indexd ≈ 0.37 核` 的 heavy 满载状态下，四个查询的 p50 仍在 **23.7–31.8 ms**，与 §8 的历史窗口同量级；无查询超时、无 `last_hits=0`。绝对值受 query 长度/语义展开影响，跨 query 不可直接比较。

## 9. 已确认问题清单
1. `heavy=4097` 为封顶假读数（`HEAVY_QUEUE_CAP=4096`+1），GUI 100% 进度口径不可信 → 需分阶段进度。
2. **已纠正（20:41 复核）**：~~`heavy.photo` 日志约 1.5 行/对象，重复执行~~。整行去重后，20:01–20:41 窗口 `heavy.photo`=184 对象、`heavy.video`=106 对象；`_today_progress.py` 今日 `sum=8,905 / distinct=8,905`，即**每个对象恰好 1 次 heavy，本轮无重复入队**。历史“1.5 行/对象”来自三份日志源时间重叠 + `log_preserve_resume.ps1` 重叠续写（42 处时间戳回跳），属测量假象。真实冗余是 §9 第 12 条的“heavy 全量重跑 pass1 已完成对象”，与 `PhotoAnalyze → force_rescan` 设计有关，但不表现为重复日志行。
3. 两个高度相似视频目录未归并：`Z:\Library\电影\Other\zhcn\...\13 伪娘 小哥哥好厉害...`。
4. 去重展示：界面无目录列，疑似同路径重复行。
5. 右键菜单位置错误：应出现在对应文件行。
6. 磁盘接近写满，测量期间未清理。
7. Tab 切换卡顿（quick search，本次不计入）。
8. 高级选项缺"只在空闲时索引"开关（开 CPU<30% / 关 CPU<90%，5 分钟探测）。
9. 视频分段抽取延后；视频预览待做。ASR 设计已定案（ADR-MODEL-004，sherpa-onnx + Dolphin-base 主候选），本次 ASR lane 实际运行（见 §9.4）；但歌曲（纯音乐/歌词）检索尚未验证。
10. 陈旧 durable heavy-pending 行需收敛后核查。
11. 阶段计时器跨阻塞窗口未停（§5 注释），需拆分"队列等待 vs 实际执行"。
12. **heavy 全量冗余重跑、缺口不收敛**：10:28 复查，最近 1,061 个 heavy 对象中 1,026（96.7%）在 pass1 已完成且有 lane.vlm，仅 2 个（0.2%）命中缺口，33 个（3.1%）为 pass1 无活动的新对象；覆盖率与 09:40、10:00 完全一致，3340 个媒体对象仍缺 VLM 产物（§9.6）。
13. 视频 `single-pass video fan-out partially recovered` WARN 全历史去重后 5,904 条/2,089 个唯一路径，全部 `cues=0`；其中 5,669 条为「视频无字幕流」、5,801 条仍取到 8 个关键帧 → 判定为提示级噪声，不阻塞索引；建议把无字幕流降为 DEBUG/INFO（§9.7）。

### 修法（全部未实施，按优先级排序）

**P0 — 数据正确性（必须先改，否则索引"完成"不可信）**

1. **源离线期间 heavy 快速失败被记为完成（§9.2）**
   - 根因：heavy 执行路径把"文件读不到"归入可跳过的结果并提交完成；`os error 1231`（网络位置不可用）属瞬时 I/O，不是格式不支持。
   - 修法：heavy 完成状态改为三态并持久化：`Done{content_version, model_version, lane_version}` / `TransientPending{retry_after, attempts}` / `PermanentSkip{reason}`；瞬时 I/O 一律 `TransientPending` + 有上限的 backoff。
   - `reconcile` 在源恢复后，把 offline 窗口内产生的 `Done` 降级为 pending（按内容版本比对），自动重跑。
   - 验证：真实断网共享目录 → 断连 → 恢复 → 断言每个对象的 lane 集合完整；再做一次查询召回核对。
   - 影响面：`crates\ps-engine\src\indexer.rs` 的 heavy 完成路径 + durable state 行编码；需要持久化格式迁移与恢复测试。
2. **陈旧 durable heavy-pending 行核查**
   - 收敛后核对 `b'h'` 行数 vs 实际队列 vs `heavy` 封顶读数，确认没有永远不会被消费的行。
   - 修法（若确认）：启动时对 pending 做一次抽样校验（文件存在性 + 内容版本），过期行按 reconcile 规则清理。

**P1 — 索引时长与可观测性（收益最大）**

3. **视频 8 帧 fan-out（§9.3）**
   - 位置：`crates\ps-engine\src\indexer.rs:4271` `video_frame_lanes`；当前固定 8 帧，每帧一次 picodet+VLM。
   - 修法：帧数改为配置（建议默认 3：首/中/尾）+ 近似帧去重（pHash/SSIM 阈值跳过重复帧）；VLM 输出 32 token、336px。
   - 预期：VLM 调用从 80.3% 降到约 30%，索引 wall 时间下降约 50–60%（需实测）。
   - 前置条件：先做视频语义召回 A/B（Recall@20），帧数下降不得使召回下降超过 1 个百分点。
4. **`PhotoAnalyze → force_rescan` 重复入队**
   - 位置：`crates\ps-engine\src\indexer.rs:4708` 附近，heavy 路径调用 `force_rescan` 重跑整套 pipeline。
   - 修法：拆出独立 semantic segment，只重算 caption + BGE 向量并原子更新，不触发 OCR/CLIP/pHash 重算；segment 记录 `(content_version, model_version)`。
   - 预期：消除 `heavy.photo` 约 1.5 行/对象的重复，附带解决重复入队与并发重复结果。
5. **进度口径（`heavy=4097`）**
   - 位置：`crates\ps-engine\src\lib.rs:10559` 用 `HEAVY_QUEUE_CAP + 1` 探测是否封顶，读数是 4096+1 的哨兵值，被 GUI 当成真实 pending。
   - 修法：返回 `(sampled_count, cap_hit: bool)`；cap_hit 时改读 durable state 的精确计数（索引查询，O(1)），或直接暴露分阶段进度。
   - GUI：按 `scan / light / heavy / semantic` 四阶段显示 `done/total`，不再用单一百分比。
6. **阶段计时器跨阻塞窗口未停**
   - `heavy.photo` 41.4e9 µs、`light.reconcile` 41.5e9 µs 是暂停窗口被计入的结果。
   - 修法：计时拆成"队列等待"与"实际执行"两段，只在执行段累加；暂停/离线期间不计入。

**P2 — 前端体验（独立工作流，不与索引测量混算）**

7. 结果行增加父目录列（同名不同目录可区分，§9.1）。
8. 右键菜单定位到实际命中行（当前出现在窗口默认位置）。
9. 分页策略：首屏固定一页；开启预览时固定高度、不足留白、显示总数、下拉延迟加载；关闭预览时高度随列表变化。
10. 文件夹命中显示文件夹图标（与 Listary 行为一致）。
11. Tab 切换卡顿：需 GUI 侧 profiling（ETW/WPA），先定位是重绘、布局还是数据绑定。
12. 设置页：文件总数/已索引数/分阶段进度；蓝 i 改为绿/红灯表示索引服务连接状态；右侧加服务启动/重启按钮。
13. 高级选项"只在空闲时索引"：开 → 总 CPU <30% 才索引；关 → 总 CPU <90% 仍持续索引；探测间隔 5 分钟（避免与索引抢 CPU）。
14. Quick Search 双词查询语义（AND/OR）需先对照 Everything/Listary 的实际行为再定，并做 A/B 测延迟与召回。

**P3 — 资源与功能**

15. 磁盘守卫：索引前检查剩余空间，低于阈值暂停写入并提示；本次测量期间磁盘接近写满。
16. 模型轻量化：Qwen3.5-0.8B Q4 对照 LFM2.5-VL-450M Q4/Q5+Vision Q8；DeepVisionScheduler 把 L2 移出关键路径并空闲卸载。
17. CLIP FP32→INT8 实验（851 MB 两塔，占模型体积 43%）。
18. 视频分段抽取（延后）、视频预览、ASR 设计确认。

## 10. 方法学限制
- 保留日志存在重复行：`indexd-history.log` 内实测 **42 处时间戳回跳**，786,055 条带时间戳行中约 27% 为重复块（20:41 复核）。`log_preserve_resume.ps1` 续读窗口重叠所致。所有统计必须先整行去重：WARN 由 8,855 降到 **5,909**，`heavy` 事件由 553 降到 **290**（=290 个不同对象）。去重前后“唯一对象”结论一致。
- 全量统计口径：3 个日志源（`indexd-history.log` + `indexd.log.1` + `indexd.log`）按完整行合并去重，共 371,687 条 span 记录；`gap_audit.py` / `pass2_probe.py` / `pass1_vs_recent.py` 在 10:26–10:28 重新运行。
- heavy 事件数 1,058 与唯一对象 1,061 相差 3 条，来自两个脚本对窗口起点/完成判定的边界不同；比例结论不受影响。
- pass2 OID 单调性 7,462/7,465；3 个非单调样本疑为并行完成顺序，不影响“前沿持续推进”的判断。
- 视频 WARN 统计按完整行去重；日志行不含 `object_id`，`unique oid: 0` 是格式限制，不代表对象缺失。5,904 条全部 `cues=0`，5,801 条仍取到 8 个关键帧，故不定性为对象损坏。
- `expected_total` 与 `files` 差 136 = skipped，口径需澄清。
- `resources.csv` 中 indexd private 列存在错位/采样缺陷，以 `probe-proc.csv` 为准。
- 2026-11-03 06:28 左右测量会话（Agent CLI）自身中断一次；索引服务 PID 未变化、日志无 ERROR/panic，判定为观测工具中断而非应用崩溃。06:32 起改为独立后台采样器 `_tmp\scripts\watch-detached.ps1`（PID 15688，10 分钟/次，写 `watch-detached.jsonl`），不再受会话中断影响。
- `watch-converge2.csv` 的列头为 12 列但实际只写 8 列（`ts,sd,idx_priv,idx_ws,llama_priv,llama_cores,heavy2m,status`），解析以 `watch-detached.jsonl` 为准。
- 阶段计时存在跨阻塞 outlier：`heavy.photo` max 41,463 s、`light.reconcile` max 41,503 s（同一阻塞窗口），会严重抬高 sum/mean；因此本报告结论优先使用 p50/p90，sum 仅作量级参考（如 `lane.vlm` 46,973 次 / 90,969.9 s / p50 1.890 s）。

## 11. 原始数据
- `_tmp\e2e-measure\probe-objects.csv`、`probe-proc.csv`、`resources.csv`、`window-watch-4.csv`
- `_tmp\e2e-measure\log-preserve\indexd-history.log`
- `_tmp\e2e-measure\agg-latest.json`、`agg-latest-2.json`、`gap-sets.json`
- `_tmp\bench-results\stress-zhcn-20261031T0200Z\query_latency.csv`
- 聚合脚本：`_tmp\scripts\report_agg.py`、`report_query.py`、`query_lat.py`、`gap_audit.py`、`pass2_probe.py`、`pass1_vs_recent.py`、`recent_rerun_evidence.py`、`vlm_composition2.py`、`video_warn.py`、`agg_all.py`、`coverage_now.py`、`pass2_probe_now.py`、`heavy_split.py`；持续探针：`probe-1m.ps1`

### 9.1 相似视频目录核查（只读实测，2026-11-03 02:06）
查询 `小哥哥好厉害`（`--top-k 10`）返回两行，路径分别为：
- `Z:\Library\电影\Other\zhcn\13 伪娘 ... 仙女棒被操射了\13 伪娘 ... 仙女棒被操射了.mp4` → identity `#f90611e3934f11b7`
- `Z:\Library\电影\Other\zhcn\Korea\13 伪娘 ... 仙女棒被操射了\13 伪娘 ... 仙女棒被操射了.mp4` → identity `#560427c54018804d`

判定：这是**两个不同目录下的两个文件**（父目录不同，BLAKE3 身份不同），不是同一文件被重复索引；用户此前看到的两条相似路径，实际是 `zhcn\<名>` 与 `zhcn\Korea\<名>` 被界面省略目录列后看起来相同。因此：
- 不应对它们按"同一文件"折叠；
- 若期望按"近似同一视频"合并，必须走 `video-similar`（关键帧 pHash）规则，而不是 BLAKE3 身份规则。该规则的实测验证需在收敛后用 `ps.exe video-similar 6 <object_id>` 完成（当前 CLI 的 identity 哈希不直接等于 OBJECT_ID，需另取）。
- 关联缺陷：结果行**没有目录列**，导致"同名不同目录"在 UI 上不可区分（§9 第 4 项）。

### 9.2 已确认严重缺陷：源离线期间 heavy 快速失败被记为完成（2026-11-01T19:59Z）

**证据链（全部来自只读日志与索引状态，未改 production code）**

1. `2026-11-01T19:58Z` 仍正常：`lane.vlm` 18 次、median 2.44 s；`heavy.photo` 2 次 median 8.24 s。
2. `2026-11-01T19:59Z` 同一分钟内切换为批量快速失败：`heavy.photo` 1,743 条、`heavy.video` 1,049 条，median 0.00 s（多为 ~2 ms）。
3. `2026-11-01T20:00Z` 再 455 photo + 302 video，同样 ~0 ms；`20:01Z` 无记录。
4. `2026-11-01T20:00:56Z` 出现 `WARN source scan failed with a transient I/O error; marking source offline  error=不能访问网络位置 (os error 1231)  root=6 path=Z:\...`。
5. `2026-11-01T20:00:57Z` 出现 `WARN reconcile removed nothing: scan was incomplete; retaining unvisited state rows`。
6. `20:02Z` 起只剩 `lane.asr` 正常记录（median 0.6–4.6 s），说明视频音频通道仍在独立工作。

**规模**

| 项 | 数量 |
|---|---|
| burst 唯一对象 | 3,332（photo 2,066 / video 1,266） |
| burst heavy 记录 | 2,197 photo + 1,350 video |
| burst 对象后续重新分析（≥0.5 s heavy） | 0 |
| burst 照片中有任何 `lane.vlm` 记录 | 0 |
| burst 照片中有任何 `lane.ocr` / `lane.clip` | 0 |

**口径说明（2026-11-03 10:28）**：burst 唯一对象 3,332 与当前缺口 3,340（photo 2,070 / video 1,270）不是同一集合，差 8 个：部分 burst 对象在后续 pass 中被完整重跑（已有 `lane.vlm`），另有少量缺口对象不在 burst 窗口内。两者数量接近但不是一一对应；缺口判定以 `heavy.* 且 lane.vlm=0` 为准（`gap-sets.json`）。

**独立交叉验证（不依赖 burst 时间窗）**

- 本代 `heavy.photo` 唯一对象：8,242
- 其中无 `lane.vlm`：**2,070**（25.1%）
- 其中无 `lane.ocr`：2,197；无 `lane.clip`：2,198
- 上述 2,070 中，**2,067 个的全部 `heavy.photo` 记录都落在 burst 窗内**（1743 条在 19:59Z，455 条在 20:00Z）
- 视频侧：`heavy.video` 4,982 个对象，仅 1 个完全无 `lane.asr`；3,536 个有 ≥0.5 s 真实 ASR → 音频通道基本未受影响
- **但视频的帧级通道同样缺失**：1,269 个视频（24.5%）的 lane 集合只有 `heavy.video + lane.asr`，完全没有 `lane.photo_pipeline` / `lane.vlm` / `lane.picodet` / `lane.clip`（其中 1,268 个有 ASR，896 个 ASR ≥0.5 s）。数量与 burst 的 1,266 个 video 相符。
- 因此 burst 期间被误标完成的媒体合计约 **2,067 张照片 + 1,269 个视频**，都不会自动重试。

**结论**

- 约 **2,067–2,070 张照片**（约占照片总量 25%）在本代索引中**没有 VLM 描述、OCR 文本、CLIP 向量**，且 heavy 状态被记为"已完成"，因此**不会自动重试**。
- 这些照片只能靠文件名/路径/EXIF 命中；语义检索、OCR 检索、照片 pHash 去重都会漏项。
- 与同类通道的对比证明这不是"模型不支持该格式"，而是**源不可访问时的错误分类**（瞬时 I/O 失败被当成成功或永久跳过）。

**修法建议（尚未实施）**

1. 源离线 / 扫描不完整时，heavy 结果**不得**提交为完成；应保留 durable pending。
2. heavy 完成状态必须绑定 `(content_version, model_version, lane_version)`；版本不匹配即视为未完成。
3. 瞬时 I/O 错误按 backoff 重试，并设上限；永久失败（不支持的格式）才允许标记 skipped。
4. `reconcile` 恢复后应对比内容版本，自动把 burst 期间的"完成"记录重新入队。
5. 增加回归测试：扫描中途断开网络共享 → 恢复 → 断言所有对象最终都有各 lane 的产物。
6. 修复后需对本次 2,067 张照片执行一次定向重跑，并用查询验证召回。

**顺带污染项**

- `heavy.photo` 有一条 41,463,170,978 µs（11.5 h）与 `light.reconcile` 一条 41,503,033,056 µs（11.5 h），都在 `2026-11-02T07:33Z` 结算 —— 计时器跨越阻塞窗口未停止，属测量口径缺陷，不代表真实计算耗时。

### 9.3 VLM 成本结构：视频帧 fan-out 是索引时间的主因（2026-11-03 04:40，只读日志分析）

配置 `video_frames = true`。实测行为：每个视频对象固定执行 **8 次** `lane.photo_pipeline`，每次包含 `lane.picodet` + `lane.vlm`，合计约 8×1.5 s ≈ 12 s，之后才结算 `heavy.video` 一次。

**历史窗口快照（2026-11-02T20:00Z 起 41 分钟）——仅证明 fan-out 形态，当前构成见下表**

| 对象类型 | 数量 | `lane.photo_pipeline` 次数分布 |
|---|---|---|
| video | 57 | 8 次：57（100%） |
| photo | 111 | 1 次：108；8 次：3（疑似动图/GIF 走多帧） |

**全日志去重后的 VLM 调用构成**

| 来源 | VLM 调用次数 | 占比 | 累计耗时 |
|---|---|---|---|
| 视频帧 | 37,703 | 80.1% | 71,426 s（19.8 h） |
| 照片 | 9,353 | 19.9% | 19,685 s（5.5 h） |
| **合计** | **47,056** | 100% | **91,112 s ≈ 25.3 h** |

- 视频侧每对象 VLM 次数分布（10:28）：8 次 3,924 个；0 次 1,270 个（burst 缺口，见 §9.2）；16 次 386 个；1 次 69 个；2 次 9 个。
- 照片侧：1 次 6,609 个；0 次 2,070 个（burst 缺口）；2 次 628 个；8 次 151 个；16 次 17 个（多帧图片）。

**结论**

1. 索引时间的主因不是 OCR、也不是磁盘，而是**视频 8 帧 × 每帧一次 VLM**，占全部 VLM 计算的 78.4%。这解释了 `llama-server` 长时间稳定占用 3.15–3.95 核、而 `indexd` 仅 0.08–0.31 核。
2. 若把视频帧数从 8 降到 2–3（或对视频只取首帧 + 1 个代表帧做 caption，其余帧只做 pHash/CLIP），VLM 计算量可下降约 60%，重索引时间同比例缩短；这是比换模型更直接的优化杠杆。
3. 帧级 VLM 与视频 ASR 是两条独立通道：burst 期间 ASR 仍完成，但帧级通道完全缺失，说明两者不在同一失败域，修复时要分别检查。
4. 该项仅为记录，未修改 production code；帧数策略需先做检索质量 A/B（Recall@20）再定。

### 9.4 ASR 通道实测证据（重索引窗口，只读日志）

统计窗口：2026-11-01T05:03Z（重索引开始）起，去重后的 `lane.asr` 记录。

| 指标 | 值 |
|---|---|
| `lane.asr` 调用 | 6,060 |
| 唯一对象 | 5,907 |
| 累计 ASR 计算 | 3.6 h |
| 每对象 mean / p50 / p90 / p99 / max | 2.13 s / 1.39 s / 4.47 s / 12.44 s / 30.0 s |
| 处理音频总量 | 116.1 GB |

- ASR 成本远低于 VLM（3.6 h vs 21.0 h），不是索引瓶颈。
- `heavy.video` 4,982 个对象中 3,536 个有 ≥0.5 s 的真实 ASR；burst 期间 ASR 仍独立完成（§9.2），说明 ASR 与帧级通道不在同一失败域。
- 结论：语音/录音检索的证据链已具备（transcript → 文本索引，具体召回需定稿后用查询验证）；歌曲检索另需评估歌词文本是否足以覆盖音乐语义。

### 9.5 CLIP 图像向量覆盖缺口（代码路径已确认，2026-11-03 06:40）

问题：视频关键帧与部分照片没有 CLIP 图像向量，语义检索只能依赖 caption/BGE 文本或 ASR。

代码证据：

- 照片路径：`build_file_docs` 在解码后调用 `embed_photo_clip`（`crates\ps-engine\src\indexer.rs:3061`），再进入 `photo_segments_rowed`。
- 视频路径：`video_frame_lanes`（`indexer.rs:4271`）对每帧调用 `photo_frame_pipeline(&decoded, false, ...)`（`indexer.rs:4315`），只产出 pHash、PicoDet 概念与 VLM caption；**没有任何 `embed_photo_clip` 调用点**。
- 因此视频帧的 CLIP 向量覆盖率为 0%，与 06:20 的日志统计一致（video n=5401：vlm 76.5%、ocr 0%、clip 0%、asr 100%）。

照片侧：

- 06:20 快照：photo n=9040，`lane.ocr` 与 `lane.clip` 唯一对象集合**完全相同**（均为 6816，75.4%），`lane.vlm` 6969（77.1%）。
- 差集约 153 张照片有 VLM caption 但没有 OCR/CLIP，说明这些对象处理的 ModelPlane 快照里 `vlm` 可用而 `ocr`/`clip` 不可用（同一 plane epoch 内二者同生同灭）。
- 注意：`lane.vlm` span 在 `l2_caption` 入口处发出，但调用前已由 `l2_live` 检查过 `models.vlm.is_some()`，所以它代表真实 VLM 调用，不是空标记。

影响：

- “视频画面语义搜索”（不含台词/ASR）会弱于照片，因为没有图像向量召回，只剩 caption 文本。
- 约 1.7% 的照片同样没有图像向量，属于平面可用性波动造成的永久缺口（除非重跑）。

建议修法（未实施）：

1. 在 `video_frame_lanes` 的同一帧解码上调用 `embed_photo_clip`，受 `l2_clip` 门控与 `VIDEO_PHASHES_MAX`/帧数上限约束（每视频 ≤8 个向量），不增加 JPEG 解码次数。
2. 对“有 heavy 记录但缺 `lane.clip`”的照片增加幂等补跑队列（按模型版本 + 内容版本记录），避免整文件 `force_rescan`。
3. 监控 `lane.clip` 与 `lane.ocr` 的集合差，作为索引健康指标写入状态页。

### 9.6 heavy 冗余重跑与缺口不收敛（2026-11-03 10:28 复查，只读日志/进程核查）

**结论：重索引没有结束，也没有在补缺口。** heavy 通道仍在满负荷执行，但执行对象几乎全部是已经完成过的对象；3,340 个缺 VLM 产物的媒体对象没有获得修复。

#### 9.6.1 直接证据

| 指标 | 值 |
|---|---|
| 最近 heavy 窗口 | >=2026-11-03T00:00Z |
| heavy 唯一对象 | 1,061 |
| pass1 已 heavy + 有 lane.vlm（完整重跑） | **1,026（96.7%）** |
| pass1 heavy 但无 lane.vlm（命中缺口） | **2（0.2%）** |
| pass1 无活动（新增/重命名对象） | 33（3.1%） |
| 本轮 heavy 重复 | 无（每个 OID 1 次） |
| heavy 前 60 秒内有 lane.vlm 的对象 | 1,056 / 1,058（99.8%），窗口内共 3,905 次 |
| heavy 后新增 lane.vlm | 0 |
| 全历史重复 heavy OID | 1,022 个对象出现 2 次 heavy.*（14,111 个 1 次） |

#### 9.6.2 第二轮扫描进度与前沿（pass2_probe.py，10:26）

| 指标 | 值 |
|---|---|
| pass2 已处理 | 7,466 / 15,133 = **49.3%** |
| OID 单调推进 | 7,462 / 7,465（3 个非单调样本，疑为并行完成顺序） |
| pass2 最大 OID | 18,446,450,892,497,736,188 |
| 缺口最大 OID（photo / video） | 15,565,351,614,772,868,558 / 17,391,851,516,943,359,882 |
| 前沿是否越过全部缺口 | **是**（15,133/15,133 个 heavy 对象 OID ≤ 前沿） |
| 剩余合法待办 | ≈ 15,133 − 7,466 − 3,340 ≈ **4,327 个对象** |
| 按约 430 对象/小时估算 | 约 **10.1 小时**，本地 20:30 前后跑完 |

注意：跑完第二轮 ≠ 收敛；缺口对象在本轮不会被重扫，必须等根因修复后的定向重跑。

覆盖率（coverage.py / gap_audit.py，基于去重历史日志）：

| 类型 | 对象数 | lane.vlm | lane.ocr | lane.clip | lane.asr |
|---|---:|---:|---:|---:|---:|
| photo | 9475 | 7405 (78.2%) | 7236 (76.4%) | 7236 (76.4%) | 249 (2.6%) |
| video | 5658 | 4388 (77.6%) | 0 | 0 | 5657 (100%) |

- photo 缺口 = 9475 − 7405 = **2070**；video 缺口 = 5658 − 4388 = **1270**；合计 **3340**。
- 09:40、10:00、10:28 三次统计完全相同（2,070 / 1,270），说明最近 1,061 次 heavy 没有改变覆盖率。

#### 9.6.3 已确认的“缺口形成窗口”

按小时统计去重日志（UTC）：

| 时间段 | heavy/h | vlm/h | build_docs/h | 判断 |
|---|---:|---:|---:|---|
| 11-01T05–T18 | 313–397 | 1119–1431 | 195–272 | 首轮 heavy 正常推进 |
| 11-01T19 | **3099** | 1119 | 198 | 首次 burst 高峰 |
| 11-01T20 | **542** | **0** | — | burst 收尾，VLM 已完全停止 |
| 11-01T21–11-02T06 | **0** | **0** | **698–1702** | heavy/VLM 完全停摆，light 大规模推进 |
| 11-02T07 | 228 | 753 | 1180 | heavy/VLM 恢复 |
| 11-02T08–11-03T00 | 319–469 | 1206–1717 | 182–290 | heavy 持续，但大量冗余 |
| 11-03T00 | 424 | 1534 | — | 第二轮冗余重跑 |
| 11-03T01 | 453 | 1635 | — | 第二轮冗余重跑 |
| 11-03T02（前 28 分） | 184 | 740 | — | 第二轮冗余重跑 |

- 11-01T20 起 heavy 542 次但 VLM 为 0；11-01T21–11-02T06 的 10 小时窗口内 heavy/VLM 完全为 0，而 light build_docs 每小时 698–1702 次：这正好解释了“元数据齐全、语义产物缺失”的 3340 个缺口，以及随后 heavy 的第二轮重跑。
- 该窗口需要与 §9.2（源离线期间 heavy 快速失败被记为完成）一起审计：若 heavy worker 在模型未就绪或源离线时被记为完成，light 仍会持续推进，缺口就会固化为 durable 状态。
- 需要只读核对（尚未执行）：PARSER_VERSION / STATE_VERSION、apply_upserts_locked 的 state 行写入顺序、force_rescan / video_heavy_rescan 完成后 seg_count 是否保留、heavy_pending_remove 与 state commit 的先后顺序。

#### 9.6.4 同一 OID 的排队/重跑时间线（示例）

OID 2824898974658882262：

`
2026-11-01T05:00:22.188744Z lane.vlm
2026-11-01T05:00:22.199900Z light.build_docs
2026-11-01T05:00:22.253255Z light.identity
2026-11-01T05:00:22.423520Z heavy.photo
2026-11-01T22:36:36.325265Z light.build_docs
2026-11-01T22:36:36.418822Z light.identity
2026-11-03T00:04:55.419907Z lane.vlm
2026-11-03T00:04:55.428833Z light.build_docs
2026-11-03T00:04:55.473607Z light.identity
2026-11-03T00:04:55.735100Z heavy.photo
`

- 11-01 首次 heavy → 11-01T22:36 仅 light 元数据 pass（无 VLM、无 heavy）→ 11-03T00:04 再次 heavy，间隔约 25 小时。
- 说明对象在 light reconcile 中被重新视为需要 heavy，或 durable backlog 中保留了旧行；这不是“正在补首次缺口”。

#### 9.6.5 口径提醒

- heavy=4097 = HEAVY_QUEUE_CAP(4096)+1，是扫描上限哨兵，不是真实 backlog；不能用它算 ETA。
- pending=0 只是内存队列状态；durable backlog 可能仍然非空。
- watch-detached.jsonl 的 pending=389 / media_remaining=228 是“非媒体文件数”及推导值，不能用于收敛判定。
- 正确收敛判据：heavy.* 连续 20 分钟为 0，且 photo/video/content_docs 稳定，且 lane.vlm 覆盖不再增长，且缺口数 = 0。

#### 9.6.6 资源与磁盘（10:28）

- 常驻后端合计 **3382.4 MiB private / 1878.0 MiB WS（3.30 GiB / 1.83 GiB）**（不含按需唤醒的 Quick Search GUI）。
- llama-server 1301.7 MiB private、867.9 MiB WS、5 秒差分 **3.95 核**；personal-indexd 1949.5 MiB private、871.7 MiB WS、**0.08 核**；personal-queryd 129.0 / 116.7；personal-searchd 2.2 / 21.7。
- 磁盘：D 39.26 GB free / 560.74 GB used；Z 1991.72 GB free / 12791.71 GB used。本次未清理任何文件。

#### 9.6.7 11:25 复查（只读）

- `index-status`：`object_docs=15524 content_docs=127831 pending=0 heavy=4097`；根 #6 `files=15522 expected=15658 skipped=136`，当前路径 `Z:\Library\电影\Other\zhcn`。
- 增长率：content_docs 10:28 126457 → 11:13 127633 → 11:25 127831（11:13→11:25 = +198，约 +16 条/分钟；10:28→11:25 均值约 +24 条/分钟）。
- pass2：7,906 / 15,133 = **52.2%**，OID 单调 7,902/7,905，前沿仍为 18446450892497736188；缺口命中 photo 3 / video 3。
- heavy 频率：`watch-detached.jsonl` 连续 5 次采样 `heavy_lines_10min` = 77/79/82/71/80，`error_lines_10min` 恒为 0。
- 资源（11:25 `Get-Process`）：llama-server 1298.6 MiB private / 864.6 MiB WS；personal-indexd 1954.9 / 945.2；personal-queryd 129.1 / 118.6；personal-searchd 2.2 / 21.7 → 常驻合计 **3384.8 MiB private / 1950.1 MiB WS（约 3.30 GiB / 1.90 GiB）**，不含按需唤醒的 Quick Search GUI（本次采样 235.6 / 131.9，仅作参考）。
- 磁盘：D 39.24 GB free / 560.76 GB used；Z 1991.72 GB free / 12791.71 GB used。未清理任何文件。
- 结论不变：进程活着、在干活、无 ERROR，但缺口覆盖不再增长；等待用户决定根因修法（`force_rescan` 去重、durable pending 恢复、缺口重投）。

#### 9.6.8 11:47 复查与 durable backlog 证据（只读）

- `index-status`：`object_docs=15524 content_docs=128287 pending=0 heavy=4097`；`generations object=19948 content=19922`；根 #6 `files=15522 expected=15658 skipped=136 denied=0 offline=no`，当前路径 `Z:\Library\电影\Other\zhcn`。
- 增长率：content_docs 11:25 127831 → 11:43 128160 → 11:47 128287（11:25→11:47 共 +456，约 +20.7 条/分钟）。
- pass2：**8,062 / 15,133 = 53.3%**，OID 单调 8,057/8,061，前沿仍为 18446450892497736188；缺口命中 photo 3 / video 3，覆盖率 photo 7,405/9,475、video 4,388/5,658，合计缺口仍为 **3,340**。
- 60s 探针 11:38–11:46：`personal-indexd` PID 71860 未变，`indexd.log` 每分钟新增 20,764–28,005 B，`err=0 panic=0`；`personal-queryd` PID 103840、`personal-searchd` PID 11456、`llama-server` PID 7196 均未变。
- `ps.exe doctor` 返回 `warn heavy-pending`；daemon `uptime_ms=295614455`（约 3.42 天），索引状态同时为 `pending=0`、`heavy=4097`。这是 durable heavy-pending 残留的直接证据：内存 pending 清零并不代表 durable backlog 已清空。
- 资源（11:47 `Get-Process`）：llama-server 1299.6 MiB private / 865.7 MiB WS；personal-indexd 2060.7 / 1044.1（前一分钟 1954.9 / 945.8，属波动而非单调增长）；personal-queryd 129.1 / 119.1；personal-searchd 2.2 / 21.7 → 常驻合计 **3491.6 MiB private / 2050.6 MiB WS（约 3.41 GiB / 2.00 GiB）**。按用户口径，Quick Search GUI 为按需唤醒程序，**不计入常驻资源**。
- 结论不变：进程活着、在干活、无 ERROR，但缺口覆盖不再增长；等待用户决定根因修法（`force_rescan` 去重、durable pending 恢复、缺口重投）。本次复查未修改 production code，也未中断索引。

### 9.7 视频关键帧 WARN 专项（2026-11-03 10:26，只读日志核查）

日志签名：`WARN ps_engine::indexer: single-pass video fan-out partially recovered path=... stderr="[out#0/srt ...] Output file does not contain any stream" keyframes=N cues=0 samples=...`

| 指标 | 值 |
|---|---|
| 唯一 WARN 行（按完整行去重） | 5,904 |
| 唯一路径 | 2,089 |
| `cues=0` | 5,904（100%） |
| stderr 为「视频无字幕流 / Output file does not contain any stream」 | 5,669 |
| 其他 stderr | 223 |
| invalid data | 12 |
| `keyframes=8` | 5,801 |
| `keyframes=1` | 102 |
| `keyframes=0` | 1 |
| 含 object_id | 0（日志格式不含 OID） |

**判定**

- 所有 5,904 条都是 `cues=0`（srt 字幕封装失败），但没有一条导致关键帧提取整体失败：5,903/5,904 仍提取到 ≥1 帧，其中 5,801 条提取到 8 帧。因此这是**字幕通道缺失**，不是**帧通道损坏**。
- ASR 走音轨而非 srt：§9.4 显示 video ASR 覆盖 5,657/5,658（100%），因此字幕缺失不影响语音检索。
- 唯一需要跟进的是 1 条 `keyframes=0`（无法解码或无视频流），应升级为 ERROR 并记录 OID；其余建议降为 DEBUG/INFO 并聚合计数，避免 5,904 条 WARN 掩盖真正的 fan-out 失败。
- 该 WARN 行不含 `object_id`，所以 `unique oid: 0` 是格式限制，不代表对象缺失。

### 9.8 崩溃排查与 60s 探针（2026-11-03 11:35–11:40，只读）

用户于 11:34 反馈「突然崩溃了」。只读核查结论：**应用栈没有崩溃，后端索引从未中断**。

| 证据 | 实测 |
|---|---|
| 进程 PID | personal-indexd 71860（起于 10-31 01:41:05）、personal-queryd 103840、personal-searchd 11456、llama-server 7196（起于 11-02 15:33:12）全部仍在 |
| 索引日志 | `indexd.log` 11:34:45 仍在追加；全文 0 条 `panic` / `ERROR` / `fatal` / `access violation` |
| Windows 事件 | Application 日志最近 90 分钟 0 条 Error/Critical；WER ReportArchive 无新条目（最近转储为 10-26 的开发期变体与 10-31 WindowsTerminal） |
| GUI 进程 | `OmniRepere` PID 105340 `Responding=True`，但 `MainWindowHandle=0`：窗口已关闭、进程按需常驻，不是崩溃 |
| 索引状态 | 11:38 content_docs=128067、pending=0、heavy=4097、pass2 7,979/15,133（52.7%），继续增长 |

判定：用户看到的「崩溃」属于**前端窗口/观测会话侧**（GUI 窗口关闭或 CLI 会话中断），不是 `personal-indexd` 或模型服务崩溃。为避免下次无法区分，已新增 60s 粒度探针：

- 脚本：`_tmp\scripts\probe-1m.ps1`；输出：`_tmp\e2e-measure\probe-1m.jsonl`
- 每次记录：三个后端进程 PID/private/WS、`indexd.log` 新增字节数、新增 ERROR/panic 计数、完整 `index-status`
- 判定规则：PID 变化或 `panic>0` = 真实崩溃；PID 不变但 `new_bytes=0` 持续 10 分钟 = 索引停滞
- 首两条（11:37:42 / 11:38:42）正常，`err=0 panic=0`，PID 未变

查询路径同步复测：`ps.exe benchmark 报告 --rounds 20 --warmup 3 --top-k 20` → p50 **25.0 ms**、p95 39.5 ms、p99 40.9 ms，`generation=19875`、`last_hits=20`。查询正常返回；该查询串与 §8 的 18.3 ms 基线不是同一 query，绝对值不可直接比较，只作为健康性检查。

#### 9.8.1 用户口径确认：Quick Search GUI 按需唤醒（12:11）

用户明确：**“quick search 的 GUI 不用管，它本来就是个随需唤醒的程序，只有需要才会被唤起。”**

据此修订排查口径：

| 项 | 结论 |
|---|---|
| GUI 窗口消失 | **设计行为**，不代表崩溃；GUI 进程常驻、窗口按需创建/隐藏 |
| 11:34 «崩溃» 定性 | 前端**窗口/观测会话侧**现象，应用栈无崩溃，后端索引未中断 |
| 资源口径 | Quick Search GUI **不计入常驻资源基线**，也不计入 E2E 常驻口径；仅在唤醒时段单独评估 |
| 后续动作 | 不再为 GUI 窗口隐藏做崩溃取证；保留 `OmniRepere` PID 105340 存活记录作为旁证 |

12:11 复核：GUI PID 105340 仍存活（`Responding=True`，private 235.6 MiB / WS 131.9 MiB / CPU 累计 270.7s），主窗口句柄为 0（已隐藏），与按需唤醒语义一致；四个后端 PID 未变，探针 `err=0 panic=0`。

#### 9.8.2 第二次「突然崩溃」报告（12:56）—— 仍为窗口隐藏，非应用栈崩溃

用户于 12:55 前后再次报告「突然崩溃了」。按只读取证原则逐项核查，结果与 11:34 一致：

| 取证项 | 12:56 实测 | 判定 |
|---|---|---|
| 四个后端 PID | indexd 71860 / queryd 103840 / searchd 11456 / llama 7196（与 31 日启动时完全相同） | **未重启** |
| 后端启动时间 | indexd 2026-10-31 01:41:05，queryd 01:41:07，searchd 01:41:05，llama 2026-11-02 15:33:12 | **整个测量期零重启** |
| `personal-indexd` 写盘 | `indexd.log` 12:56:24 仍在追加（935,296 B） | **索引未中断** |
| `content_docs` | 12:54 129,667 → 12:55 129,692 → 12:57 129,704 | **持续推进** |
| 探针 | `err=0 panic=0`，连续 300+ 条 | **无错误行** |
| `indexd.log` ERROR/WARN/panic | 当前日志段 0 条 | **无异常** |
| GUI 进程 | PID 105340 存活，`Responding=True`，HandleCount=1476，private 235.6 MiB | **进程未退出** |
| GUI 窗口 | `visible_count=0 / total_windows=8`；主窗口自 2026-11-01 21:21:57 起 `main_visible=False` | **全部窗口隐藏** |
| 崩溃转储 | `%LOCALAPPDATA%\CrashDumps` 最新为 OmniRepere.exe 2026-10-26 13:07；**本轮无新 dump** | **无崩溃** |
| Windows 事件日志 | 近 2 小时 `Application Error` / `Application Hang` / WER / .NET Runtime **0 条** | **无系统级崩溃记录** |
| 子进程 | `ParentProcessId=105340` 无子进程 | **无渲染器/辅助进程崩溃** |

补充：`window-watch-4.csv` 最后 6 条（12:54:44–12:56:24）全部为 `main_visible=False / main_alive=True`，GUI 累计 CPU 仅从 271.1 s 涨到 271.2 s（即完全空闲），符合按需唤醒后的休眠状态。

**结论**：第二次「崩溃」同样是 Quick Search 窗口按需隐藏，用户感知为程序消失；应用栈、后端索引、模型服务均无崩溃或重启。本条不改动既有 §9.8.1 口径，仅追加证据。若用户指的是「输入中文后窗口消失」，成因假设见 §9.9（尚未复现验证）。

### 9.9 「输入中文后窗口消失」成因假设：失焦即隐藏 vs IME 候选窗口抢焦点（13:15 收口归档）

**13:15 收口**：用户确认 Quick Search GUI 为按需唤醒程序，窗口隐藏属设计行为，**本条不再作为缺陷跟踪，也不再安排任何窗口激活/IME 复现实验**。以下内容仅作为测量期现象记录保留，供将来若出现「窗口应显示但未显示」的实际缺陷时参考；结论不作为本轮 E2E 的问题项。

`window-watch-4.csv`（20 s 采样，2026-11-01 21:21 → 2026-11-03 12:56，共 7,112 行）中**只有 4 次可见性翻转**：

| 时刻 | 变化 | visible_count | 当时前台窗口 |
|---|---|---:|---|
| 2026-11-02 07:58:09 | False → True | 1 | `OmniRepere@pid105340` |
| 2026-11-02 08:00:10 | True → False | 0 | `⠼ 分析项目并清理多余文件 / personal_search@pid113756`（切到终端后隐藏） |
| 2026-11-02 20:32:01 | False → True | 1 | `OmniRepere 设置@pid105340` |
| 2026-11-02 20:32:21 | True → False | 0 | `192.168.2.38 (kurisu)-显卡@pid34312`（切走 20 s 内隐藏） |

两次“可见→隐藏”都发生在**前台窗口换成别的进程之后**，与“失焦自动隐藏”的实现一致。据此提出假设（**尚未验证，未改动任何代码**）：

1. Quick Search 窗口在失去前台焦点时自动隐藏；
2. Windows 中文输入法的候选窗口（`TextInputHost.exe` / IME UI）在某些布局下会短暂成为前台窗口；
3. 于是用户刚开始输入中文，主窗口就被判为失焦并隐藏 → 用户感知为「输入中文时崩溃」。

这与用户先后两次的反馈（“中文输入法输入崩溃了”、“突然崩溃了”）吻合，但**目前没有抓到大范围 IME 抢焦点的窗口记录**，因为 20 s 采样可能漏掉短暂的前台切换。

验证方式（不改 production code，需用户同意后才执行，因为要激活窗口）：
- 把 `window-watch` 采样间隔降到 200 ms，只做 `GetForegroundWindow` + `GetWindowText` 读操作；
- 复现时记录前台窗口 PID/类名（`TextInputHost.exe`、`ChsIME.exe`、`ctfmon.exe`）与主窗口可见性翻转的因果顺序；
- 若确认为 IME 抢焦点触发隐藏，修法是“失焦隐藏加 debounce + 忽略 IME 类前台窗口”，而不是关掉隐藏。

#### 9.6.9 缺口根因闭环：3,340 个对象全部是"源离线窗口内快速失败被记完成"（2026-11-03 12:20，只读历史日志）

对 `gap-sets.json` 中全部 3,340 个缺口对象（photo 2,070 / video 1,270）逐个回溯其**首次** `heavy.photo` / `heavy.video` 计时记录：

| 指标 | photo 缺口 | video 缺口 |
|---|---:|---:|
| 存在 heavy 记录 | 2,070 / 2,070 | 1,270 / 1,270 |
| 首次 heavy < 50 ms | **2,065（99.8%）** | **1,265（99.6%）** |
| 首次 heavy < 200 ms | 2,069（100.0%） | 1,266（99.7%） |
| 首次 heavy 耗时 p50 | **0.002 s** | **0.002 s** |
| 首次 heavy 耗时 p90 | 0.006 s | 0.005 s |

失败时间高度集中：

```text
2026-11-01T19:59  → 2,789 个
2026-11-01T20:00  →   541 个
合计 3,330 / 3,340（99.7%）首次 heavy 耗时 < 50 ms
```

这与 §9.2 记录的源离线窗口完全重合：素材源（Z:）不可用期间，heavy 阶段在 2 ms 内失败返回，但**被写入"已完成"状态**，此后永不重试；其余 10 个为二次/三次重跑仍无产物的个例（含 pass2 复碰的 6 个）。

**pass2 无法自愈的决定性证据**：当前 pass2 前沿 OID 为 `18446450892497736188`，而全部 3,340 个缺口对象的 OID **均 ≤ 该前沿**（photo 2,070/2,070、video 1,270/1,270）——第二轮扫描已经越过它们的位置却没有重投 heavy，因为"已完成"标记让 heavy 被跳过。因此**本轮重索引跑完也不会修复任何缺口**，必须做缺口重投或清除假完成状态后才可能收敛。

#### 9.6.10 当前 pass2 单位成本与剩余时间（12:15 实测，30 分钟窗口）

| lane | 30 min 调用数 | 唯一对象 | mean | p50 | p95 |
|---|---:|---:|---:|---:|---:|
| `heavy.photo` | 142 | 142 | 4.696 s | 3.726 s | 5.522 s |
| `heavy.video` | 78 | 78 | 14.575 s | 14.375 s | 18.524 s |
| `lane.vlm` | 798（视频关键帧 fan-out） | 220 | 1.641 s | 1.599 s | 2.142 s |
| `lane.ocr` | 136 | 136 | 1.503 s | 1.303 s | 2.578 s |
| `lane.clip` | 137 | 137 | 0.156 s | 0.137 s | 0.253 s |
| `lane.picodet` | 797 | 220 | 0.108 s | 0.102 s | 0.141 s |
| `lane.asr` | 6 | 6 | 7.616 s | 6.710 s | 12.840 s |
| `lane.bge` | 220 | 220 | 0.039 s | 0.012 s | 0.112 s |
| `light.build_docs` | 142 | 142 | 4.463 s | 3.499 s | 5.297 s |

- 30 分钟窗口内 `heavy.photo + heavy.video` 的耗时合计 **1,803.7 s，约等于整个 1,800 s 墙钟** → heavy 通道**满负荷串行**，没有空转余量。
- 吞吐：**约 433.5 个 heavy 对象/小时**（pass2 heavy 从 2026-11-03T00:00:10Z 起，4.59 h 完成 1,991 个；最近 3 h 为 435.3/h）。
- **ETA 口径修正（重要）**：pass2_probe 输出的 `8,389/15,133（55.4%）` 是 **light 扫描进度**，不能当 heavy 完成度。heavy 实际完成 **1,991/15,133**，剩余 **13,142** → 约 **30.3 小时**；若含缺口重投与 VLM 复核，实际更长。
- 叠加已知冗余：pass2 已完成 heavy 中 **1,958/1,991（98.3%）是对已完成对象的整条重跑**，合计 **16,138 s = 4.48 h 重复计算**；只有 33 个（297.9 s）是新对象。按此比例，完整 pass2 的约 30 小时里绝大部分仍是重复计算。
- heavy 墙钟占用：16,436 s / 16,524 s 墙钟 = **99.5%** → heavy 通道完全饱和，没有空转余量；索引速度只能靠降低单对象成本或跳过已完成对象。
- 进程 CPU（12:11→12:15:29，269.5 s 墙钟）：`llama-server +812 s ≈ 3.01 核`、`personal-indexd +92 s ≈ 0.34 核` → VLM 是主要 CPU 消耗方，符合"视频帧 fan-out 主导"的结论（§9.3）。

#### 9.6.11 另一类缺口：389 个媒体对象从未执行过 heavy（12:22 只读核查）

`coverage_now.py` 报告的 389 个"有 docs、无 heavy"对象，与 §9.6.9 的 3,340 个"heavy 假完成"是**不同集合**：

| 特征 | 实测 |
|---|---|
| lane 签名 | 387 个只有 `light.build_docs + light.identity`；1 个另有 `lane.clip`；1 个另有 `lane.asr` |
| 首次 light | 2026-11-01 89 个、2026-11-02 300 个 |
| 最后一次活动 | 全部停在 2026-11-01/02，之后无任何 lane 事件 |
| 是否越过后扫描前沿 | **389 / 389 的 OID 均 ≤ 当前 pass2 前沿 18446450892497736188** |
| 是否曾跑 VLM | 0 / 389 |

判定：这些对象在 light 阶段已建 docs，但 heavy 从未入队或入队后丢失（与 `HEAVY_QUEUE_CAP=4096` 封顶、队列满丢弃、缺乏 durable 重投一致）。由于 pass2 已越过其 OID 位置且 heavy 不会因"无记录"而重投，**本轮同样不会自愈**。

补充现场事实（12:22）：当前 `roots list` 只剩 1 个根 `#6 Z:\Library\电影\Other\zhcn`（enabled），`object_docs=15,524`、`#6 files=15,522`，说明索引规模与单一根一致；`doctor` 仍返回 `warn heavy-pending`，而内存队列显示 `pending=0`、`heavy=4097`（cap 哨兵）。这再次说明 durable backlog 存在但内存读数不可见。

### 9.10 只读采样续记（2026-11-03 13:31–13:34）

#### 9.10.1 范围裁定：Quick Search GUI 按需唤醒

用户明确：Quick Search GUI 是**按需唤醒**的程序，只有需要时才会被唤起。窗口隐藏属于设计行为。

因此本轮报告与后续基线中：

- 不把 Quick Search 窗口隐藏/退出计入崩溃；
- 不把 Quick Search GUI 内存计入常驻后端资源；
- GUI 流畅度问题仅在用户主动唤起后单独评估，不计入 E2E 索引稳定性判定。

#### 9.10.2 索引状态（13:34:08，只读 `index-status`）

| 指标 | 13:31:30 | 13:33:57 / 13:34:08 |
|---|---:|---:|
| `object_docs` | 15,524 | 15,524 |
| `content_docs` | 130,506 | **130,656** |
| `generations object` | 20,678 | 20,700 |
| `generations content` | 20,652 | 20,674 |
| `pending` | 0 | 0 |
| `heavy` | 4,097（cap 哨兵） | 4,097（cap 哨兵） |
| `paused` | false | false |
| 扫描前沿 | `Z:\Library\电影\Other\zhcn` | 同左 |
| `files / expected / skipped` | 15,522 / 15,658 / 136 | 同左 |

- 内容斜率：12:20:48 `128,973` → 13:33:57 `130,656`，**+1,683 / 73.2 min = 23.01 条/分钟**。
- 该斜率相对 12:20–13:30 窗口的 21.75 条/分钟略有回升，但仍在同一量级，未见收敛拐点。
- `pending=0` 与 `heavy=4097` 同时出现，仍是内存视图不可见 durable backlog 的表现（§9.6.11）。

#### 9.10.3 pass2 heavy 速率与 ETA（13:33:57）

| 指标 | 实测 |
|---|---:|
| 窗口 | 2026-11-03T00:00:10Z → 05:33:46Z |
| heavy 完成数 | 2,400 |
| 墙钟 | 5.56 h |
| 平均速率 | **431.7 个/小时** |
| 最近 3 h 速率 | 430.3 个/小时 |
| heavy 累计耗时 | 19,919 s（5.53 h） |
| 总 heavy 需求对象 | 15,133（photo 9,475 + video 5,658） |
| 剩余 heavy | **12,733** |
| ETA | **≈ 29.5 小时** |

速率与 12:15 的 433.5/h 基本一致，没有改善；heavy 通道仍接近满负荷串行。

#### 9.10.4 覆盖率（13:33，与 08:17 基线一致）

| 类别 | 对象数 | `lane.vlm` | OCR / CLIP | PicoDet | ASR |
|---|---:|---:|---:|---:|---:|
| photo | 9,475 | 7,405（78.2%） | 7,236（76.4%） | 7,404（78.1%） | 249（2.6%） |
| video | 5,658 | 4,388（77.6%） | 0（0.0%） | 4,388（77.6%） | 5,657（100.0%） |

- `pending media (no heavy)=389`。
- 缺口合计 **3,340**（photo 2,070 / video 1,270），仍与 §9.6.9 / §9.6.11 的结论一致：本轮不会自愈。

#### 9.10.5 内存与 CPU

进程（13:32:57–13:33:57，`probe-1m.jsonl`）：

| 进程 | PID | Private | Working Set |
|---|---:|---:|---:|
| `personal-indexd` | 71860 | 1,959.5 → 1,962.0 MB | 951.5 → 953.7 MB |
| `personal-queryd` | 103840 | 130.9 MB | 123.3 → 123.6 MB |
| `llama-server` | 7196 | 1,298.3 → 1,299.2 MB | 864.7 → 865.7 MB |

CPU（13:31 5×1 s 采样 / 累计斜率）：

| 进程 | 瞬时 CPU | 累计斜率 |
|---|---:|---:|
| `llama-server` | **387.1% of one core（≈3.87 核）** | +196.69 s/min（≈3.28 核） |
| `personal-indexd` | 15.8%（≈0.16 核） | +16.86 s/min（≈0.28 核） |
| `personal-queryd` | 0.0% | — |

- VLM 仍是主要 CPU 消耗方，符合视频关键帧 fan-out 主导的结论。
- `new_bytes` 最近为 26,108 / 30,397 B/min，`err=0`、`panic=0`，无停滞或报错。

#### 9.10.6 数据目录体积（13:31）

`_tmp\staging\OmniRepere\Release\data` 合计 **0.54 GB / 20,010 files**：

| 子目录 | 体积 | 文件数 |
|---|---:|---:|
| `content-index` | 281 MB | 224 |
| `previews` | 88.7 MB | 11,294 |
| `object-index` | 72.4 MB | 105 |
| `textstore` | 23.2 MB | 7,015 |
| `engine-state` | 21.2 MB | 1 |
| `logs` | 1.7 MB | 4 |
| `dup-plane` | 1.5 MB | 3 |
| `timeline` | 0.4 MB | 1,360 |
| `business` | 0.2 MB | 1 |

#### 9.10.7 稳定性复核

- 四个后端 PID 与启动时间全部未变：`indexd 71860`（10-31 01:41:05）、`queryd 103840`（10-31 01:41:07）、`searchd 11456`（10-31 01:41:05）、`llama-server 7196`（11-02 15:33:12）。
- `indexd.log` 近端仍无 `ERROR|panic|FAILED|CRITICAL`。
- `%LOCALAPPDATA%\CrashDumps` 无新增 OmniRepere dump（最新仍为 2026-10-26 13:07）。
- Windows Application 近 2 小时 Level=1 事件 0 条。
- 结论不变：应用栈未崩溃；用户看到的窗口消失为 Quick Search 按需唤醒设计行为。

#### 9.10.8 磁盘现状（只读盘点，未删除任何文件）

| 位置 | 可用/占用 |
|---|---:|
| C: 可用 | 21.4 GB |
| D: 可用 | 39.2 GB |
| `_tmp` 合计 | 8.0 GB |
| ├ `target`（编译缓存） | 3.82 GB |
| ├ `staging`（当前运行环境） | 2.05 GB |
| ├ `models`（推理必需） | 1.26 GB |
| ├ `models-bench` | 0.60 GB |
| └ 其余（`extracted` / `e2e-measure` / `bench-results` 等） | ≈0.27 GB |

- C 盘每分钟约 -3.3 MB 的写入来自 VS Installer `BackgroundDownload.exe`（PID 112460），**不是 OmniRepere**。
- `%LOCALAPPDATA%\Temp` 共 35.9 GB / 318,970 files，其中约 21.4 GB / 2,024 项超过 30 天；建议用系统「存储感知」清理，保留正在写入的 `h5nkygso.vl5`。
- 本轮未执行任何删除；`target` 可删但会拖慢下次编译。

#### 9.10.9 采样确认（13:36–13:42）

| 时间 | `content_docs` | 备注 |
|---|---:|---|
| 13:36:38 | 130,712 | 本轮起点 |
| 13:38:08 | 130,777 | +65 / 1.5 min ≈ 43/min |
| 13:39:38 | 130,817 | +40 / 1.5 min ≈ 27/min |
| 13:41:08 | 130,852 | +140 / 4.5 min = **31.1/min** |

- `object_docs` 始终 15,524，`pending=0`，`heavy=4097`，`paused=false`。
- `indexd.log` 全量 `ERROR|panic|FAILED|CRITICAL` 计数仍为 **0**。
- 四个后端 PID 与启动时间全部未变。
- 内存瞬时尖峰：13:41 一次直接读数出现 `indexd` Private **2,141 MB / WS 1,105 MB**；随后 30 秒内回到 **1,959.9–1,963.4 MB / 951.7–955.4 MB**。判定为 heavy 任务期间的**短时分配峰值**，不是持续性泄漏；但峰值幅度（约 +180 MB）建议纳入后续内存审计。
- `llama-server` 稳定在 Private 1,298–1,300 MB / WS 864–866 MB。

### 9.11 用户报告「突然崩溃」的取证结果（2026-11-03 13:43–13:53，只读）

### 9.11.1 结论

**没有发现进程级崩溃证据。** 四个后端进程与 GUI 进程的 PID、启动时间全部未变；索引、查询、VLM 均持续工作。若用户看到的是某个窗口突然消失或界面失去响应，需要进一步确认具体窗口与提示文本；现有证据不支持「应用崩溃」这一判断。

### 9.11.2 进程状态

| 进程 | PID | StartTime | 判定 |
|---|---:|---|---|
| `personal-indexd` | 71860 | 2026-10-31 01:41:05 | 存活，未重启 |
| `personal-queryd` | 103840 | 2026-10-31 01:41:07 | 存活，未重启 |
| `personal-searchd` | 11456 | 2026-10-31 01:41:05 | 存活，未重启 |
| `llama-server` | 7196 | 2026-11-02 15:33:12 | 存活，未重启 |
| `OmniRepere`（GUI） | 105340 | 2026-10-31 02:05:45 | 存活，`Responding=True`，`MainWindowHandle=0`（按需唤醒，无可见窗口） |

- `ps.exe doctor`：`daemon ok server=0.1.0 protocol=0.22`，`uptime_ms=302,796,571`（约 3.50 天）。
- `OmniRepere` 有 50 个线程、1,476 个句柄、Private 235.6 MB / WS 132.5 MB；无子进程，未使用 WebView2（系统中仅有 Excel 的 WebView2 实例）。

### 9.11.3 崩溃转储与系统事件

| 检查项 | 结果 |
|---|---|
| `%LOCALAPPDATA%\CrashDumps` | 无新增；最新 OmniRepere dump 仍为 **2026-10-26 13:07** |
| 工作区内 `.dmp/.crash/.panic`（近 6 h） | **0 个** |
| WER ReportArchive | 最新为 2026-10-31 00:10，**无 OmniRepere 条目** |
| Application 日志（近 30 min，Level ≤ 2） | **0 条** |
| Application Hang / AppCrash（Id 1000/1001/1002 等，近 2 h） | **0 条** |
| AppModel-Runtime / TWinUI（近 45 min，Level ≤ 3） | **0 条** |
| System 日志（近 2 h，Level ≤ 2 或 41/2004/2019/2020） | 仅 10 条 Schannel `36871` TLS 内部错误，与应用无关 |

### 9.11.4 服务连续性

- `indexd.log` 在 13:43 前后最大事件间隙为 **7.216 s**（13:37:40 → 13:37:47），属于视频 heavy 正常处理间隙；13:43 附近无异常停顿。
- 索引持续前进：13:41:08 `content_docs=130,852` → 13:53:03 `131,197`（**+345 / 12 min ≈ 28.8 条/分钟**）；`object_docs=15,524`、`pending=0`、`paused=false`。
- `indexd.log` 在 13:43:38 发生 **1 MB 日志轮转**（`indexd.log` → `indexd.log.1`），这是 tracing appender 的正常行为，不是进程重启；轮转后新日志继续写入。
- 查询探针在 13:41–13:47 每 2 分钟连续写入，无缺行、无错误；对应 p50：

| 时间（本地） | `1080` | `视频 mp4` | `韩国 制服` |
|---|---:|---:|---:|
| 13:41 | 27.28 ms | 24.26 ms | 15.23 ms |
| 13:43 | 20.09 ms | 18.97 ms | 12.89 ms |
| 13:45 | 20.64 ms | 19.58 ms | 14.17 ms |
| 13:47 | 26.26 ms | 24.58 ms | 18.13 ms |

- `probe-1m.jsonl` 13:53:00：`err=0`、`panic=0`、`new_bytes=21,270`。

### 9.11.5 资源与环境

| 指标 | 值 |
|---|---:|
| 物理内存可用 | 19,702 MB / 65,110 MB |
| 页面文件 | `D:\pagefile.sys` 当前 9,451 MB / 64,049 MB，峰值 14,680 MB |
| `Z:\Library\电影\Other\zhcn` 可达 | **True** |
| 日志中 offline / denied / timeout / disconnect | **0 条** |

### 9.11.6 一处需澄清的日志现象

13:45 曾出现同一 `object_id=5813543791326473541` 连续 7 次 `lane.vlm + lane.photo_pipeline + lane.picodet`，随后 `lane.bge` 与 `heavy.video`（15.62 s）收尾。

判定：这是**视频关键帧 fan-out**，不是重试死循环。每个关键帧各跑一次 VLM/PicoDet；同一 object 的多条记录属于同一 heavy 任务内部。

### 9.11.7 待用户确认

现有证据无法定位“崩溃”的具体表现。需要用户补充：崩溃的是哪个窗口（Quick Search / 设置 / 预览）、是否出现错误提示或白屏、发生时间。若只是 Quick Search 窗口隐藏，则属于已确认的按需唤醒设计行为。

---

## 9.12 14:05–14:10 追加记录（Quick Search 澄清 + 探针缺陷修正）

### 9.12.1 “崩溃”定性：Quick Search 按需唤醒，不是崩溃

用户已确认：**Quick Search 窗口本身是按需唤醒的设计，关闭/隐藏属于正常行为，不需要排查。**

因此 §9.11.7 中“待用户确认崩溃表现”的疑问按如下口径归档：

| 现象 | 定性 |
|---|---|
| Quick Search 窗口消失 / `MainWindowHandle=0` | **正常**：按需唤醒，不常驻窗口 |
| `OmniRepere` 进程仍存活、`Responding=True` | 正常：宿主进程常驻，窗口按需创建 |
| 未出现 WER / CrashDump / AppHang / panic 记录（§9.11） | 与“无进程级崩溃”一致 |

结论修正：**本轮不存在已证实的崩溃事件。** §9.11 的全部取证结果保留，作为“排除崩溃”的证据链；不再等待用户补充崩溃信息。

同时确认：Quick Search 不常驻显示，因此 **其 GUI 内存/CPU 不计入常驻资源基线**；常驻基线仍为 `indexd + queryd + searchd + llama-server`（GUI 宿主进程仅在设置窗口打开时计入）。

### 9.12.2 `query_latency.csv` 中 `hashes` 列的异常：探针缺陷，非索引退化

现象：14:04 行的 `hashes` 记为 `3679`，而同一时刻 `index-status` 实际为 `hashes=36790c/0r`。

根因（`_tmp/scripts/query_latency_probe.py:29`）：

```python
hashes = int(part.split("=")[1].split("c")[0].rstrip("c/0r") or 0)
```

`rstrip("c/0r")` 的字符集合包含 `0`，因此**末尾的 `0` 会被当作填充字符剥掉**：

| 实际值 | 解析结果 | 结果 |
|---|---:|---|
| `36790` | `3679` | 少一位 |
| `36810` | `3681` | 少一位 |
| `36812` | `36812` | 正确（末位不是 0） |

影响范围：仅影响 CSV 中 `hashes` 列，**不影响 p50/p95/p99、hits、generation、object_docs**；也不影响索引本身。凡历史行 `hashes` 末位为 `0`，该值均被截短一位。

修正：已改为正则提取首个数字：

```python
int(__import__("re").search(r"\d+", part.split("=",1)[1]).group(0))
```

探针已于 14:10 重启（旧 PID 67696 → 新 PID 100772），继续追加写入同一 CSV，序列不断档。重启不影响索引进程。

**报告使用规则**：14:10 之前的 `hashes` 列如末位可疑，一律以 `probe-1m.jsonl` 中原始 `status` 字符串为准，不直接引用 CSV 该列。

### 9.12.3 最新吞吐（14:08:02）

`index paused=false object_docs=15524 content_docs=131627 pending=0 heavy=4097`
`scan files=15522 expected=15658 skipped=136 denied=0 hashes=36812c/0r offline=no path=Z:\Library\电影\Other\zhcn`

| 指标 | 值 |
|---|---:|
| `content_docs` 斜率 | 12:20:48 `128,973` → 14:08:02 `131,627` = **+2,654 / 107.2 min = 24.75 条/min ≈ 1,485 条/h** |
| heavy 完成速率（今日） | 6.14 h 完成 **2,686** 个 = **437.2 个/h**；最近 3 h 为 **438.7 个/h** |
| heavy 累计耗时 | **22,018 s = 6.12 h** |
| `heavy=4097` | 队列**容量哨兵**，表示队列持续饱和（backlog ≥ 4097），不是剩余量 |
| 可见 backlog 排空下界 | 4097 / 437.2 ≈ **9.4 h**，且队列仍在被补充，实际收敛时间显著更长 |

### 9.12.4 heavy 覆盖率（14:09:22 事件，与 13:33 完全一致）

| 类别 | 对象数 | `lane.vlm` | OCR/CLIP | PicoDet | ASR |
|---|---:|---:|---:|---:|---:|
| photo | 9,475 | 7,405（78.2%） | 7,236（76.4%） | 7,404（78.1%） | 249（2.6%） |
| video | 5,658 | 4,388（77.6%） | 0（0.0%） | 4,388（77.6%） | 5,657（100%） |

- `pending media (no heavy) = 389`
- heavy 缺口：photo 2,070 + video 1,270 = **3,340**
- 该缺口在 13:33 → 14:09 的 36 分钟内**没有减少**，与“离线窗口内已标记完成、本轮不会重投”的判断一致；需在收敛后统一重投，不能等它自愈。

### 9.12.5 进程与内存（14:08 采样）

| 进程 | PID | 启动时间 | Private | WS |
|---|---:|---|---:|---:|
| personal-indexd | 71860 | 2026-10-31 01:41:05 | 1,963.2 MB | 982.7 MB |
| personal-queryd | 103840 | 2026-10-31 01:41:07 | 132.3 MB | 125.1 MB |
| personal-searchd | 11456 | 2026-10-31 01:41:05 | 2 MB | 22 MB |
| llama-server | 7196 | 2026-11-02 15:33:12 | 1,299.3 MB | 865.8 MB |
| OmniRepere（GUI 宿主） | 105340 | 2026-10-31 02:05:45 | 236 MB | — |

五个进程 PID 与启动时间**自 10-31/11-02 起未变化**，本轮无重启。

### 9.12.6 查询延迟（14:08 最新一轮）

| 查询 | p50 | p95 | p99 | hits |
|---|---:|---:|---:|---:|
| `1080` | 22.26 ms | 25.74 ms | 25.86 ms | 20 |
| `视频 mp4` | 26.52 ms | 36.78 ms | 39.96 ms | 20 |
| `韩国 制服` | 13.96 ms | 16.34 ms | 21.84 ms | 20 |

索引持续写入期间 p95 仍在 40 ms 以内，暂无因 heavy 负载导致的查询劣化。

### 9.13 14:16–14:20 采样（含 CPU 归属）

崩溃取证复检（近 40 分钟窗口）：`%LOCALAPPDATA%\CrashDumps` 无新增（最新 OmniRepere dump 仍为 2026-10-26 13:07）、工作区 `.dmp/.panic/.crash` 0 个、Application 日志 Level ≤2 **0 条**、AppHang/AppCrash（1000/1001/1002/1003/1005）**0 条**。五个进程 PID 与启动时间均未变化。

| 指标 | 14:17:03 值 |
|---|---:|
| `object_docs` | 15,524 |
| `content_docs` | 131,870 |
| `pending` | 0 |
| `heavy` | 4097（容量哨兵，队列饱和） |
| `content_docs` 斜率（12:20 起） | **24.92 条/min** |
| heavy 完成速率（今日） | 2,748 个 / 6.28 h = **437.8 个/h**；近 3 h **439.7 个/h** |
| heavy 累计耗时 | 22,499 s = 6.25 h |

日志健康：`data/logs/indexd.log` 14:17:45 仍在写入，13:50 之后 **0 条 WARN/ERROR**；最近事件为 `heavy.photo`（4.91 s）、`lane.picodet`（0.09–0.11 s）、`lane.vlm`（1.85 s）。

### 9.13.1 CPU 归属（20 秒窗口，重要）

| 进程 | CPU（核） | Private |
|---|---:|---:|
| personal-indexd | 0.16 | 1,965 MB |
| personal-queryd | 0.00 | 131 MB |
| llama-server | **2.37** | 1,297 MB |
| OmniRepere（GUI 宿主） | 0.00 | 236 MB |
| 系统总负载 | 70% | — |

结论：heavy 阶段的计算几乎全部落在 `llama-server`（VLM 推理），`indexd` 自身只有 0.16 核，说明索引进程主要是编排与 I/O。**后续做资源优化时，线程/CPU 预算应针对 `llama-server` 而不是 `indexd`**；这也是之前“indexd 看起来 CPU 很低”的原因。

需要注意：系统总负载 70% 已接近“关闭空闲索引时 90% 自动暂停”的阈值，若重索引期间同时跑其他大任务，可能触发暂停。此项记为待观察，不改配置。

### 9.14 14:25 采样：逐分钟抖动与环境噪声

`content_docs` 逐分钟增量（13:46–14:25，40 个 1 分钟区间）：

| 统计 | 值 |
|---|---:|
| 区间平均 | **26.05 条/min** |
| 最小 | 2（14:08） |
| 最大 | 74（13:46） |
| 连续 0 增量区间 | 0 |

判定：**没有停顿**，但增量高度抖动（2–74 条/min）。原因是大视频与小照片混合处理，单条记录的成本差异极大，不能把某分钟的 2 条当作卡死。测量报告里一律用 30–60 分钟窗口的均值，不用单分钟值。

### 9.14.1 系统 CPU 复测

用 `Get-Counter '\Processor(_Total)\% Processor Time'` 取 10 个 1 秒样本：

| 指标 | 值 |
|---|---:|
| 平均总 CPU | **41.0%** |
| 平均用户态 | 33.0% |

之前 14:18 的 `LoadPercentage=70` 是瞬时采样，不代表持续负载。41% 远低于 90% 自动暂停阈值，因此 `paused=false` 符合预期。

### 9.14.2 环境噪声（非本项目）

进程累计 CPU 排名中出现与本项目无关的高占用进程：

| 进程 | 备注 |
|---|---|
| `SPUpDateServer`（PID 56684） | 累计 CPU 约 1,363,918 s；当前约 **0.46 核**，Private 82 MB |
| `XWin_MobaX`（PID 39444） | 累计 206,288 s |
| `msedge`（PID 25132） | Private 1,780 MB |
| `Battle.net`（PID 76884） | 累计 118,186 s |

这些会占用系统 CPU 与磁盘带宽，**会影响本机 E2E 计时可信度**。若要做正式性能基线，建议在固定机上关闭或隔离这些进程；本轮数据保留为“混合负载”条件下的实测值。

### 9.15 14:40：覆盖率口径缺陷纠正 + 当前重索引真实进度

#### 9.15.1 先说结论：没有重复 heavy 循环

上一节观察到“最近 1 小时的 474 个 heavy 对象全部早已有 `lane.vlm`”，一度怀疑是重复重跑。逐对象核对后**否定了这个怀疑**：

| 检查 | 结果 |
|---|---|
| 最近 24 h 内每个对象的 heavy 次数 | **全部为 1**（9,327 个对象，无一个 >1） |
| 最近 1 h 内 heavy.photo | 321 个事件 / **321 个不同对象**，无重复 |
| 最近 1 h 内 heavy.video | 157 个事件 / **157 个不同对象**，无重复 |
| 同一对象的多次 `lane.vlm` | 9,574 个对象有多次，但 75,114/77,986 个间隔 **< 10 s**，属于视频多关键帧扇出（同一 heavy 任务内部），不是重跑 |

结论：**heavy 队列没有自循环，也没有对同一对象在一轮内重复处理。**

#### 9.15.2 覆盖率为什么“不动”：统计口径混入了 11-01 旧运行

`coverage_now.py` 读取的是 `log-preserve/indexd-history.log + indexd.log + indexd.log.1`，其中包含 **11-01/11-02 的历史运行**。而 `lane.vlm` 只要在该对象的**任意一次**运行里出现过就算“已覆盖”。

本次是**全量重索引**，正在重新处理 11-01 已分析过的对象，因此：

- 对象级覆盖率（photo 78.2% / video 77.6%）保持不动是**预期现象**；
- 它衡量的是“历史是否覆盖过”，**不能用来衡量本轮重索引进度**。

此项记为**报告口径缺陷**，正式报告必须改用“本轮已处理对象数”。

#### 9.15.3 本轮真实进度（按今日 heavy 事件统计）

以本地 11-03 00:00（`2026-11-02T16:00Z`）为界：

| 指标 | 值 |
|---|---:|
| 媒体对象总数（photo 9,475 + video 5,658） | **15,133** |
| 今日已完成 heavy 的对象 | **6,089（40.2%）** |
| 今日尚未 heavy 的对象 | **9,044** |
| 从未 heavy 的文档对象 | 389（非媒体） |

逐小时新增（对象/小时），无明显衰减：

| 小时（UTC） | 新增 | 累计 |
|---|---:|---:|
| 16 | 404 | 404 |
| 17 | 425 | 829 |
| 18 | 373 | 1,202 |
| 19 | 404 | 1,606 |
| 20 | 390 | 1,996 |
| 21 | 387 | 2,383 |
| 22 | 404 | 2,787 |
| 23 | 379 | 3,166 |
| 00 | 424 | 3,590 |
| 01 | 453 | 4,043 |
| 02 | 428 | 4,471 |
| 03 | 433 | 4,904 |
| 04 | 419 | 5,323 |
| 05 | 454 | 5,777 |
| 06 | 309（进行中） | 6,086 |

**ETA：9,044 / ≈420 对象每小时 ≈ 21.5 小时**（按当前恒定速率外推，不含暂停与其他负载影响）。

#### 9.15.4 与 `content_docs` 的关系

`content_docs` 14:36 为 **132,287**，60 分钟窗口斜率 26.41 条/min，与 heavy 420 对象/h 同向。由于 `object_docs` 恒为 15,524，说明本轮是在**为已有对象重新写入内容文档**，而不是新增对象。

待确认项（记入问题日志）：重索引写入过程中，旧内容文档是否被正确替换而非累积。若为累积，会造成索引体积膨胀与结果重复。当前证据（object_docs 恒定、content_docs 单调增长）**无法排除**该风险，需在索引结束后核对 `content_docs` 是否回落到稳定值。

### 9.16 14:51 复测（ETA 更新）

| 指标 | 14:36 | 14:51 | 变化 |
|---|---:|---:|---:|
| 今日 heavy 对象数 | 6,086 | **6,173** | +87（15 min，348 个/h） |
| `content_docs` | 132,287 | **132,686** | +399（26.6 条/min） |
| `object_docs` | 15,524 | 15,524 | 不变 |
| `pending` / `heavy` | 0 / 4097 | 0 / 4097 | 队列持续饱和 |
| 命中率（`hashes`） | 36,939 | 37,017 | 单调增长 |

剩余媒体对象 8,960，按 350–420 个/h 外推，**ETA 24–26 小时**（比 14:40 的 21.5 h 略延长，因最近 15 分钟速率回落）。

15 分钟窗口内无 WARN/ERROR、无 panic、无进程重启；`indexd` Private 稳定在 1.96–1.97 GB。

### 9.17 14:54 复测：内存尖峰回落 + Quick Search 口径确认

用户再次确认：**Quick Search 是随需唤醒的程序，窗口隐藏/消失属于正常设计，不需要常驻管理，也不计入常驻资源**。本节起，报告中不再把 Quick Search 窗口不可见列为异常；后续资源表只统计 `personal-indexd` / `personal-queryd` / `personal-searchd` / 常驻 `llama-server`。

| 指标 | 14:51 | 14:54 | 说明 |
|---|---:|---:|---|
| 今日 heavy 对象数 | 6,173 | **6,199** | +26（3 min，约 520 个/h 瞬时） |
| `content_docs` | 132,686 | **132,745** | 斜率 24.7–25.3 条/min |
| `object_docs` | 15,524 | 15,524 | 不变 |
| `pending` / `heavy` | 0 / 4097 | 0 / 4097 | 队列持续饱和 |
| `hashes` | 37,017 | 37,029 | 单调增长 |

多窗口斜率（`convergence_watch.py`）：

| 窗口 | 起点 | `content_docs` 增量 | 条/min |
|---|---:|---:|---:|
| 10 min | 132,497 | 248 | 24.72 |
| 30 min | 132,004 | 741 | 24.65 |
| 60 min | 131,226 | 1,519 | 25.26 |
| 120 min | 129,648 | 3,097 | 25.75 |

`personal-indexd` 内存：

| 时刻 | Private | Working Set |
|---|---:|---:|
| 14:52:07 | 1,998.1 MB | 1,017.1 MB |
| 14:53:08 | 1,965.7 MB | 984.5 MB |
| 14:54:08 | 1,964.4 MB | 983.3 MB |
| 14:54:41（手工 Get-Process） | 2,104.6 MB | 1,110.4 MB |

结论：2.10 GB 读数与 1.96 GB 读数在 30 秒内交替出现，**属于 heavy 任务（视频/VLM/OCR）瞬时分配，不是持续泄漏**；`Private` 基线仍是约 1.96 GB。该瞬时峰值需要继续观察，但不构成崩溃或内存失控证据。

其余进程（14:54:41）：

| 进程 | PID | Private | WS | 启动时间 |
|---|---:|---:|---:|---|
| llama-server | 7,196 | 1,302.1 MB | 868.6 MB | 2026-11-02 15:33:12 |
| personal-queryd | 103,840 | 133.3 MB | 123.5 MB | 2026-10-31 01:41:07 |
| personal-searchd | 11,456 | 2.2 MB | 22.0 MB | 2026-10-31 01:41:05 |

`probe-1m.jsonl` 最近 3 条均为 `err=0`、`panic=0`，进程 PID 与启动时间自 10-31/11-02 起全部未变化，未发现崩溃证据。

ETA 维持 **24–26 小时**（今日 heavy 6,199 / 15,133，完成 41.0%）。

### 9.18 关键帧 fan-out 取证（14:56）

`indexd.log` 中出现同一 `object_id=6487698628028383118` 在 10 秒内重复 5 次 `lane.vlm` / `lane.photo_pipeline` / `lane.picodet`，一度疑似重复回环。逐条核对后确认：该对象是**视频**，结尾有一条 `heavy.video micros=19968683`（19.97 s），期间约 8 个关键帧各自执行一次 photo_pipeline：

```text
lane.vlm             ~2.17-2.37 s / 关键帧
lane.photo_pipeline  ~2.27-2.49 s / 关键帧
lane.picodet         ~0.09-0.12 s / 关键帧
lane.bge             110 ms（整对象一次，bytes=2135）
heavy.video          19.97 s（整对象一次）
```

结论：**不是重复回环，是视频关键帧 fan-out**。同一视频的 VLM 耗时约为 `关键帧数 × 2.2 s`，是当前 heavy 队列的主要成本来源。该项与“分段抽取延后”“视频近重复帧去重”两个已记录待办相关，暂不改代码。

同日 14:56 采样：`object_docs=15524`、`content_docs=132777`、`pending=0`、`heavy=4097`、`paused=false`；进程 PID/启动时间未变；`indexd` Private 1,963.4 MB、WS 982.3 MB（尖峰已回落）。

#### 9.18.1 关键帧倍率与 ETA 修正（14:58）

对 `indexd.log` 最近 34 分钟（06:23:25Z–06:57:52Z）逐对象统计：

| 指标 | 值 |
|---|---:|
| `heavy.video` 事件 | 93 |
| 涉及视频对象 | 93（无重复，确认无回环） |
| 每视频 `lane.vlm` 次数 | min 1 / p50 8 / p90 8 / max 8 / mean 7.85 |
| 该窗口 `lane.vlm` 总调用 | 944 |
| 每视频 `lane.bge` | 1 次（整对象） |

即关键帧上限为 8，绝大多数视频跑满 8 帧，VLM 成本约 `8 × 2.2 s ≈ 17.6 s`/视频。

今日 heavy 完成量按类型拆分（去重后，截止 06:57Z）：

| 类型 | 今日已完成 | 总对象 | 剩余 |
|---|---:|---:|---:|
| photo | 3,950 | 9,475 | 5,525 |
| video | 2,281 | 5,658 | 3,377 |
| 合计 | **6,231** | **15,133** | **8,902** |

按实测单对象成本（photo ≈ 2.5 s，video ≈ 20 s）估算剩余：`5,525×2.5 s + 3,377×20 s ≈ 22.6 h`。与按平均速率外推的 21–25 h 一致；**剩余对象中视频占比更高，ETA 取 22–25 小时**。

修正：此前 `_today_mix.py` 因时间前缀过滤条件过窄（只匹配 `2026-11-02T16` 与 `2026-11-03T`）漏计了 17–23 点数据，得到 3,466 的错误值；正确值为 6,231。`_today_progress.py` 的 6,199→6,231 与逐类型统计一致。

### 9.19 15:05–15:16 采样（crash-watch 恢复）

原 crash-watch 循环在 14:03 停止写入（脚本进程退出），已用 `_tmp\scripts\crash_watch_resume.ps1` 只读恢复，输出 `_tmp\e2e-measure\crash-watch-20261103-1505.jsonl`，每 60 s 记录：索引状态、四个进程 Private/WS/启动时间、最近 5 分钟 Application 事件（Level≤2 或 1000/1001/1002/1003/1005）、最新 CrashDumps 条目。

| 时刻 | 今日 heavy 对象 | `content_docs` | `indexd` Private | WS | `err`/`panic` |
|---|---:|---:|---:|---:|---:|
| 15:04:37 | 6,280 | 132,957 | 1,980.4 MB | 999.3 MB | 0/0 |
| 15:16:17 | 6,351 | 133,158 | 1,979.4 MB | 998.0 MB | 0/0 |

- 12 分钟新增 71 个对象（355 个/h），`content_docs` +201（16.8 条/min）。
- `indexd` Private 在 1,964–2,105 MB 间随 heavy 任务波动，基线稳定；无单调上升。
- `heavy=4097`、`pending=0`、`paused=false`；`object_docs` 恒为 15,524。
- crash-watch 首条记录：`evt=[]`，最新 dump 仍是 `WindowsTerminal.exe` 2026-10-31，OmniRepere dump 仍是 2026-10-26。
- 查询延迟（15:04）：`1080` p95 21.0 ms、`视频 mp4` p95 20.0 ms、`韩国 制服` p95 16.9 ms。

ETA 维持 22–25 小时。

#### 9.19.1 15:24 复测

| 指标 | 15:16 | 15:24 |
|---|---:|---:|
| 今日 heavy 对象 | 6,351 | **6,414**（+63，472 个/h） |
| `content_docs` | 133,158 | **133,363**（+205，25.6 条/min） |
| `object_docs` | 15,524 | 15,524 |
| `indexd` Private / WS | 1,979.4 / 998.0 MB | 1,975.3 / 994.3 MB |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | 21.0 / 20.0 / 16.9 ms | **21.8 / 19.0 / 13.0 ms** |
| crash-watch `evt` | [] | [] |

crash-watch 编码已修正（`[Console]::OutputEncoding = UTF8`），中文根路径与图标字符不再乱码，采样文件连续无缺行。索引仍未收敛，继续只读采样。

#### 9.19.2 15:36 复测（含磁盘与索引体积）

| 指标 | 15:24 | 15:36 |
|---|---:|---:|
| 今日 heavy 对象 | 6,414 | **6,505**（+91，约 442 个/h） |
| `content_docs` | 133,363 | **133,691**（+328，27.3 条/min） |
| `object_docs` | 15,524 | 15,524 |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | 21.8 / 19.0 / 13.0 ms | 24.1 / 28.3 / 21.4 ms |
| `content-index` | 302.1 MB | **305.0 MB**（≈16 MB/h） |
| `previews` | 93.9 MB | **94.5 MB**（≈3 MB/h） |
| `object-index` | 47.1 MB | 47.5 MB |

磁盘：`D:` 剩余 **39.2 GB**，`Z:` 剩余 1,991.7 GB。按当前写入速率（≈20 MB/h）本轮剩余 22–25 小时约增加 0.5 GB，**不构成磁盘风险**。查询 p95 在 13–28 ms 区间波动，仍满足前台优先目标；波动与 heavy 视频任务并发相关，需在收敛后做无负载基线对比。

### 9.20 模型车道状态（15:40）

```text
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载

lanes l2=on clip=on frames=on asr_seconds=600 concepts=on
```

六个车道全部 READY；`vlm` / `ocr` / `clip` 为按需装载，符合“空闲卸载 + 按需加载”的设计。当前 `llama-server`（VLM）常驻 Private 约 1.30 GB、WS 868 MB。

查询复核：用真实文件名 `不知道你们以前看过没有…mp4` 搜索，结果只出现一条对应路径，未出现同路径重复行；另有一条 `duplicates=1 group=…` 的同名图片（不同目录的真实 BLAKE3 重复），行为符合预期。

#### 9.20.1 15:49 复测

| 指标 | 15:36 | 15:49 |
|---|---:|---:|
| 今日 heavy 对象 | 6,505 | **6,598**（+93，429 个/h） |
| `content_docs` | 133,691 | **134,000**（+309，23.8 条/min） |
| `object_docs` | 15,524 | 15,524 |
| `pending` / `heavy` / `paused` | 0 / 4097 / false | 0 / 4097 / false |

模型车道 6/6 READY（`models` 输出见 §9.20）。索引仍未收敛，继续采样。

#### 9.20.2 16:04 复测（按类型拆分）

| 指标 | 15:49 | 16:04 |
|---|---:|---:|
| 今日 heavy 对象 | 6,598 | **6,723**（+125，500 个/h） |
| 其中 photo | — | 4,264（剩余 5,211） |
| 其中 video | — | 2,460（剩余 3,198） |
| `content_docs` | 134,000 | **134,442**（+442，29.5 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | — | 22.1 / 23.4 / 15.7 ms |
| `indexd` Private / WS | — | 1,967.5 / 986.0 MB |
| crash-watch `evt` | — | [] |

14:57→16:04（67 min）按类型增量：photo +314（4.7 个/min）、video +179（2.7 个/min）。剩余 5,211 photo + 3,198 video，按当前混合吞吐约 **19–20 小时**；ETA 区间收紧为 19–25 小时（取决于后续 photo/video 占比）。

#### 9.20.3 16:21 复测

| 指标 | 16:04 | 16:21 |
|---|---:|---:|
| 今日 heavy 对象 | 6,723 | **6,850**（+127，457 个/h） |
| `content_docs` | 134,442 | **134,883**（+441，26.0 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | 22.1 / 23.4 / 15.7 ms | **22.0 / 20.9 / 14.8 ms** |
| `object_docs` / `pending` / `paused` | 15,524 / 0 / false | 15,524 / 0 / false |

速率稳定在 440–500 个/h，查询延迟未随索引推进上升。ETA 维持 19–25 小时。

#### 9.20.4 16:40 复测

| 指标 | 16:21 | 16:40 |
|---|---:|---:|
| 今日 heavy 对象 | 6,850 | **6,992**（+142，448 个/h） |
| photo / video | — | 4,438 / 2,554 |
| 剩余 photo / video | — | 5,037 / 3,104 |
| `content_docs` | 134,883 | **135,286**（+403，21.2 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | 22.0 / 20.9 / 14.8 ms | **20.3 / 22.3 / 16.5 ms** |
| `object_docs` / `pending` / `paused` | 15,524 / 0 / false | 15,524 / 0 / false |

采样完整性核对：`probe-1m.jsonl`（16:21 写入）、`cpu-1m.jsonl`（16:21）、`crash-watch`（16:20）、`indexd-history.log`（16:20）均在持续更新；8 个只读探针进程存活，无中断。

#### 9.20.5 16:41 `indexd` Private 分布（303 样本）

数据源：`_tmp/e2e-measure/probe-1m.jsonl`（`_priv_stats.py` 复算，16:44 重跑确认 305 样本、1 行解析错误）。

| 指标 | 值（MB） |
|---|---:|
| min | 1,954.6 |
| p50 | 1,964.3 |
| p90 | 1,997.4 |
| p95 | 2,062.6 |
| p99 | 2,148.4 |
| max | 2,214.5 |
| mean | 1,975.5 |

同期直接读到的一次 **2,107 MB** 瞬时读数落在 p99 之上、max 之下，属于 heavy 任务（视频关键帧 fan-out / VLM 解码）期间的短时分配尖峰；30 秒内即回落到 ≈1,965 MB 基线。303 个样本的 p50 与 min 仅相差 9.7 MB，**没有单调增长趋势，不构成泄漏证据**。

对照 15:36–16:43 的稳态读数（1,967.1 / 1,967.3 / 1,968.5 MB），基线可视为 **≈1.96 GB Private / ≈0.99 GB Working Set**。该基线本身仍是当前最大的常驻内存项，已列入待优化清单（见 §9.13、§10）。

#### 9.20.6 16:58 / 17:13 复测

| 指标 | 16:58 | 17:13 |
|---|---:|---:|
| 今日 heavy 对象 | 7,131 | **7,249**（+118，454 个/h） |
| photo / video | 4,525 / 2,606 | **4,602 / 2,647** |
| 剩余 photo / video | — | 4,873 / 3,011（合计 7,884） |
| `content_docs` | 135,659 | **136,078**（+419，26.7 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | — | **21.9 / 24.9 / 15.7 ms** |
| `indexd` Private / WS | 2,067.3 / — | **1,972.8 / 992.0 MB** |
| `llama-server` Private / WS | 1,298.6 / — | **1,301.1 / 867.7 MB** |
| crash-watch `evt` | — | `[]`（无事件） |

口径修正：`Engine::durable_heavy_pending()` 以 `scan_range(..., HEAVY_QUEUE_CAP + 1)` 扫描 durable `heavy_pending` 行，`HEAVY_QUEUE_CAP = 4096`。因此 `heavy_pending == 4097` 表示实际 backlog `>= 4097`（被扫描上限截断）；低于 4097 时则是精确剩余量。18:37 读到 4,002、18:38 读到 3,996，说明 backlog 已首次跌破上限，当前真实剩余约 **3,996 个 heavy 任务**，按 453 个/h 线性外推约 **8.8 小时**。

ETA 因此改为两个口径并列：媒体对象口径约 17 小时（上界，含不需要 heavy 的对象），durable heavy backlog 口径约 9 小时（下界，后续视频占比升高时可能拉长）。

#### 9.20.9 18:58 / 19:28 复测：backlog 斜率与查询抖动

| 指标 | 18:58 | 19:28 |
|---|---:|---:|
| 今日 heavy 对象 | 8,017 | **8,213**（+196，387 个/h） |
| photo / video | 5,096 / 2,921 | **5,216 / 2,997** |
| `heavy_pending` | 3,852 | **3,656**（-196，与完成数一致） |
| `content_docs` | 138,713 | **139,302**（+589，19.4 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | — | **37.9 / 35.5 / 27.8 ms** |
| `indexd` Private | 2,064 MB（尖峰） | **1,978.1 MB**（probe 19:27 为 1,989.9） |
| crash-watch `evt` | — | `{}`（无事件） |

`heavy_pending` 的下降数（196）与今日 heavy 完成数（196）逐一对应，进一步证明该字段是真实 durable 剩余队列，且期间没有新增 heavy 任务。按 387 个/h 外推，剩余 3,656 个约需 **9.4 小时**。

查询 p95 在 19:27 的采样窗口升到 27.8–37.9 ms（此前为 15–25 ms）。同一窗口 `indexd` Private 为 1,990 MB 且处于 heavy 尖峰附近，属于索引写入与 VLM 解码竞争 CPU/IO 的抖动，尚不足以判定为回归；需要后续连续窗口确认是否为持续性劣化。

#### 9.20.10 19:59 / 20:29 复测

| 指标 | 19:59 | 20:29 |
|---|---:|---:|
| 今日 heavy 对象 | 8,434 | **8,650**（+216，426 个/h） |
| photo / video | — | **5,499 / 3,151** |
| `heavy_pending` | 3,435 | **3,219**（-216，与完成数一致） |
| `content_docs` | 140,077 | **141,178**（+1,101，36.0 条/min） |
| 查询 p95（1080 / 视频 mp4 / 韩国 制服） | 20.3 / 23.9 / 25.7 ms | — |
| `indexd` Private | 1,975.6 MB | **2,131.4 MB 尖峰**（probe 20:28 为 1,977） |
| crash-watch `evt` | — | `{}`（无事件） |

19:57 查询 p95 为 28.8 / 25.0 / 17.8 ms，较 19:27 的 37.9 / 35.5 / 27.8 ms 回落但未完全回到 15–25 ms 基线；抖动呈间歇性，尚未形成持续回归。`content_docs` 在 20:00–20:29 增速升至 36 条/min，对应视频关键帧 caption 批量写入。剩余 backlog 3,219 个，按 426 个/h 约需 **7.6 小时**。

16:46→17:13 的近 40,000 行日志扫描中 `ERROR|WARN|panic|failed|timeout|denied|corrupt|retry` 命中 **0** 次。剩余 7,884 个对象，按 450–460 个/h 估算 ETA **约 17–18 小时**，与 §9.20.4 的 19–25 小时区间一致（偏向区间下沿）。

#### 9.20.7 17:34 / 18:05 复测与索引体积

| 指标 | 17:34 | 18:05 |
|---|---:|---:|
| 今日 heavy 对象 | 7,399 | **7,623**（+224，439 个/h） |
| photo / video | 4,697 / 2,702 | **4,843 / 2,780** |
| 剩余 photo / video | — | 4,632 / 2,878（合计 7,510） |
| `content_docs` | 136,660 | **137,410**（+750，24.5 条/min） |
| `indexd` Private | 1,970.2 MB | 1,970 MB 量级（probe 17:33 为 1,971.6） |
| crash-watch `evt` | `{}` | 无事件 |
| D: 可用空间 | — | **42.0 GB**（15:36 为 39.2 GB） |

18:05 索引目录体积（`data/` 顶层，合计 ≈531 MB）：

| 目录/文件 | MB |
|---|---:|
| content-index | 277.4 |
| previews | 101.2 |
| object-index | 52.8 |
| vectors.bin | 44.5 |
| image-vectors.bin | 27.3 |
| textstore | 23.5 |
| engine-state | 21.2 |
| dup-plane / logs / concepts / timeline / business | 1.5 / 1.4 / 0.7 / 0.4 / 0.2 |

`content-index` 从 15:36 的 305 MB 降到 277.4 MB，说明后台 Tantivy segment merge 正在进行并回收空间；磁盘没有压力。D: 可用空间反而从 39.2 GB 上升到 42.0 GB，属于并行回收/清理后的结果，写入速率仍远低于安全阈值。

按 439 个/h、剩余 7,510 个对象估算，ETA 约 **17.1 小时**（落在 19–25 小时区间的下沿）。

#### 9.20.8 18:38 复测与 `heavy_pending` 口径修正

| 指标 | 18:05 | 18:38 |
|---|---:|---:|
| 今日 heavy 对象 | 7,623 | **7,872**（+249，453 个/h） |
| photo / video | 4,843 / 2,780 | **5,002 / 2,870** |
| `content_docs` | 137,410 | **138,259**（+849，25.7 条/min） |
| `heavy_pending` | 4,097 | **3,996** |
| 查询 p95 | — | **21.1 / 24.8 / 15.6 ms** |
| `indexd` Private | 1,970 MB | **1,976.8 MB** |
| crash-watch `evt` | — | `[]`（无事件） |

#### 9.20.11 20:26–20:32 分钟级复测、WARN 归因与 ETA

`probe-1m` 的 60 秒采样（20:26:53 → 20:31:54）：

| 时间 | heavy 剩余 | `content_docs` | `indexd` Private | `llama` Private | 新增日志字节 |
|---|---:|---:|---:|---:|---:|
| 20:26:53 | 3,239 | 141,012 | 1,974.2 MB | 1,301.2 MB | 20,913 |
| 20:27:53 | 3,231 | 141,083 | 1,974.2 MB | 1,300.3 MB | 27,399 |
| 20:28:53 | 3,224 | 141,126 | 1,975.2 MB | 1,301.2 MB | 27,788 |
| 20:29:53 | 3,217 | 141,184 | 1,974.2 MB | 1,297.4 MB | 22,492 |
| 20:30:53 | 3,211 | 141,267 | 1,974.2 MB | 1,300.3 MB | 24,061 |
| 20:31:54 | 3,206 | 141,312 | 1,975.3 MB | 1,298.0 MB | 21,219 |
| 20:32:07（直接查询） | 3,203 | 141,343 | 1,976.5 MB | 1,299.2 MB | — |

- heavy backlog 32 分钟内从 3,435 降到 3,203（−232，约 435 个/h），与 19:59–20:29 的 432 个/h 一致；按此斜率 ETA 约 **7.4 小时**（durable backlog 口径下界）。
- `content_docs` 同期从 140,077 增至 141,343（+1,266，39.5 条/min），明显快于 18:38–19:59 的约 25 条/min。原因已定位：当前批次以视频为主，每个视频 8 个关键帧各写一条 content doc，日志中同一 `object_id` 在 12:31:40–12:31:53 连续出现 8 次 `lane.picodet` + 8 次 `lane.vlm`，符合既有单遍视频扇出设计，不是重复入队。
- 单个视频关键帧 VLM 耗时实测 1.40–2.29 s/帧，单视频 8 帧合计约 15 s；`lane.picodet` 稳定在 0.10–0.12 s/帧。视频 heavy 的瓶颈仍是 VLM 解码。
- 进程 ID / StartTime 未变化（`personal-indexd` 71860、`llama-server` 7196、`personal-queryd` 103840），无重启、无 panic。

**日志严重度精确归因（`indexd-history.log` 全量 103.6 MB 扫描）**

| 严重度 | 条数（整行去重后） | 说明 |
|---|---:|---|
| ERROR | **0** | 无 |
| WARN | **5,909** | 全部为 `ps_engine::indexer` |

WARN 明细（去重后；原始行数 8,855 系日志保留脚本重叠追加所致，见后）：

| 类别 | 条数 |
|---|---:|
| `single-pass video fan-out partially recovered` | 5,904 |
| `single-pass video fan-out degraded` | 3 |
| `source scan failed with a transient I/O error`（Z: 网络位置 os error 1231） | 2 |
| `reconcile removed nothing: scan was incomplete` | 2 |
| **11-03（本轮重索引）合计** | **0** |

按日分布（去重后）：11-01 = 1,436，11-02 = 4,473，11-03 = **0**。

**测量基础设施问题（已记录，未修复）**：`log_preserve_resume.ps1` 在多次重启后从重叠偏移续写，`indexd-history.log` 中存在 **42 处时间戳回跳**和成块重复行（例如同一 `object_id=9429706505670473264` 的整段 phase 日志出现两次）。全量 786,055 条带时间戳行中约 27% 为重复。所有统计现已改为“整行去重后再聚合”；原始计数不可直接引用。该问题污染的是日志计数，不影响索引行为与进程状态。

- “partially recovered” 均为音频流损坏（AAC `channel element 0.0 duplicate` 或声道数异常），视频关键帧仍成功抽取 8 帧，属于可恢复降级，不影响语义索引主体。
- “degraded” 共 3 个文件被 single-pass 抽取器整体拒绝，**关键帧数为 0**，是视频语义覆盖缺口的确定候选（需收敛后单独重投）：
  1. `Z:\Library\电影\Other\zhcn\洛洛\26 一秒就能有恋爱的感觉...\fuu92.com-直播大秀平台推荐.mp4`（11-01 23:25）
  2. `Z:\Library\电影\Other\zhcn\惠奈\23 TS惠奈酱...\fuu96.com-直播大秀.mp4`（11-02 02:32）
  3. `Z:\Library\电影\Other\zhcn\黑丝\黑丝漂亮伪娘...\2048.cc-黑丝漂亮伪娘....mp4`（11-02 07:04）
- 11-01 20:00 的 Z: 网络中断导致整轮 scan 不完整，引擎按设计“保留未访问状态行”而未误删，恢复策略正确；这是 `os error 1231` 的正常处理路径，不是缺陷。
- 报告内小节编号当前为 9.20.1–9.20.6、9.20.9、9.20.10、9.20.7、9.20.8 的非顺序排列（多次追加快照所致），最终汇总时统一重排；内容不受影响。

**E2E 计时口径（截至 20:32）**

| 口径 | 剩余量 | 速率 | 预计剩余 |
|---|---:|---:|---:|
| durable heavy backlog（下界） | 3,203 | 435 个/h | ≈7.4 h |
| 媒体对象总数（上界，含无需 heavy 的对象） | 约 7.3k | 435–453 个/h | ≈16–17 h |

以 10-31 01:41 进程启动为基准，`doctor` 报告 uptime 327,366,794 ms ≈ **90.9 小时**（含两次全量扫描与历史夹具清理后的重建）。

#### 9.20.12 20:35–20:40 索引内部计数核对：旧文档确认被删除替换

直接读取 `data/content-index/meta.json`（只读）：

| 指标 | 数值 |
|---|---:|
| 段数 | 16 |
| `max_doc` 合计 | 165,860 |
| `num_deleted_docs` 合计 | **24,098**（段 fa25ad4a 10,702 + efc2ad3c 13,396） |
| 存活文档 = max_doc − deleted | **141,762** |
| `index-status` 的 `content_docs`（20:35） | 141,653 |

存活文档数与 `content_docs` 一致（差值 109 为读取时间差内的新增），说明：

- `content_docs` 统计的是**存活文档**，不是历史累计写入数；
- 旧内容文档确实被 `delete_term` 标记删除并重建，**不存在“只追加不替换”的累积**；
- 24,098 个墓碑（约 14.5%）压在两个大段上，等待 Tantivy merge 物化回收；因此 `content-index` 磁盘体积从 18:05 的 277.4 MB 升到 294.3 MB 属于正常阶段性增长，收敛后 merge 会回落。

存活文档 141,762 / 对象 15,524 ≈ 9.1 条/对象。按当前证据，主要来源是视频的 8 个关键帧文档 + ASR 分段文档（`asr_seconds=600`）+ 图片 OCR 文本分块，不是重复对象。**待收敛后按 kind 做一次精确分摊**，作为最终报告的一项验证项。

**同一路径重复检查（只读查询）**

`search '视频' --top-k 200`：返回 200 行、200 条路径、**唯一路径 200、重复路径 0**。结果按 `group=` 折叠同内容文件（如 `企鹅免费视频.jpg duplicates=3`），不同目录的同名同内容文件以 `duplicates/group/also=` 呈现，符合去重设计；未发现同一绝对路径出现两次。

**当前体积与磁盘（20:40）**

| 目录/文件 | MB |
|---|---:|
| content-index | 294.3 |
| previews | 107.4 |
| object-index | 57.5 |
| textstore | 23.7 |
| engine-state | 21.2 |
| dup-plane / logs / timeline / business / tmp | 1.5 / 2.0 / 0.4 / 0.2 / 0.0 |
| **data/ 合计** | **≈507.8** |

D: 已用 560.1 GB，可用 **39.9 GB**；索引写入速率约 20–28 KB/s，磁盘无压力。

**模型与通道状态（`models` / `lanes`）**

```text
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
lanes l2=on clip=on frames=on asr_seconds=600 concepts=on
```

6/6 模型工件就绪；`doctor` 仅报 `warn heavy-pending`，即 durable 队列仍有剩余（3,173 @ 20:35），属于本轮已知 backlog，不是故障。

#### 9.20.13 20:01–20:41 lane 级性能聚合（40 分钟窗口，去重后）

窗口内唯一日志行 7,317 条。按 phase 聚合（`micros` 字段）：

| phase | 次数 | 均值 ms | p95 ms | 最大 ms | 累计 s |
|---|---:|---:|---:|---:|---:|
| heavy.photo | 184 | 4,961.3 | 6,298.1 | 28,958.3 | 912.9 |
| heavy.video | 106 | 14,753.3 | 19,424.1 | 20,440.0 | 1,563.8 |
| lane.vlm | 1,052 | 1,734.4 | 2,238.1 | 2,704.6 | 1,824.5 |
| lane.photo_pipeline | 1,052 | 2,112.0 | 4,268.4 | 5,752.7 | 2,221.8 |
| lane.picodet | 1,053 | 112.8 | 141.8 | 318.3 | 118.8 |
| lane.ocr | 177 | 1,577.9 | 2,699.4 | 3,464.6 | 279.3 |
| lane.clip | 177 | 165.0 | 262.2 | 300.6 | 29.2 |
| lane.bge | 290 | 39.9 | 115.1 | 137.0 | 11.6 |
| lane.asr | 8 | 5,518.9 | 6,733.5 | 13,571.3 | 44.2 |
| light.build_docs | 184 | 4,709.3 | 6,059.6 | 28,591.8 | 866.5 |
| light.identity | 184 | 71.6 | 124.1 | 1,378.0 | 13.2 |
| light.reconcile | 1 | 43,867.5 | 43,867.5 | 43,867.5 | 43.9 |

**计数一致性（重要）**

- `heavy.photo` 去重后 **184 个不同对象**、`heavy.video` **106 个不同对象**，合计 290 个，40 分钟 → **435 个/h**，与 `heavy_pending` 在 19:59–20:32 的下降斜率（432–435 个/h）完全吻合。
- 因此**不存在重复索引/重复入队**；早前“每个对象 2 次”是把日志重叠重复当成事件重复，已纠正。
- 视频扇出得到确认：1,052 次 `lane.vlm` ≈ 184 张照片 + 106 个视频 × 8 关键帧（848）+ 20 次额外帧。`lane.picodet` 与 `lane.vlm` 调用数一致（1,053 vs 1,052）。

**瓶颈判定**

- 窗口 wall = 2,400 s。`heavy.photo` + `heavy.video` 累计 2,476.7 s ≈ **1.03× wall**，说明 heavy 队列实际以**单 worker 串行**推进，没有并行加速。
- `lane.vlm` 累计 1,824.5 s，占 wall 的 **76%**；视频贡献 1,563.8/1,824.5 = 86% 的 heavy 时间。VLM 是当前唯一的硬瓶颈。
- 视频单位成本稳定：14.75 s/个（8 帧 × ≈1.73 s VLM + 8 × ≈0.11 s PicoDet + 解码）。照片单位成本 4.96 s/个。
- OCR 单次 1.58 s，仅在 177/1,052 帧上触发（文本帧占比约 17%），暂非瓶颈；ASR 只在 8 个视频上触发，均值 5.5 s。

**ETA 复算（20:41）**

- durable backlog ≈ 3,170（20:41 采样），速率 435 个/h → **≈7.3 h**。
- 若剩余队列中视频比例上升（当前 106/290 = 37% 视频），按视频占比 60% 估算，均值成本升至 ≈10.9 s/个，ETA 约 **8.8 h**。区间 7.3–9 h 属合理预期，与 9.20.11 的下界一致。

**性能改进候选（只记录，不改代码）**

1. heavy 单 worker 是吞吐上限；若 CPU 有余量（当前 indexd 约 1 核 + llama 约 3.6 核），可评估 heavy 与 lane 的流水线重叠度，但需先确认 VLM 侧是否已串行化（llama-server 单流）。
2. 视频 8 帧固定抽样是成本主因；若质量允许，可评估按视频时长自适应帧数，直接线性降低 VLM 时间。
3. `lane.photo_pipeline` 均值 2.11 s 与 `lane.vlm` 1.73 s 高度重叠，疑似嵌套计时；需代码审计确认，避免重复统计误导优化方向。

#### 9.20.14 CPU 占用（19:41–20:47，66 分钟，16 逻辑核）

由 `cpu-1m.jsonl` 的进程累计 CPU 秒做差分：

| 进程 | 平均占用 | 占整机 |
|---|---:|---:|
| personal-indexd | **0.31 核** | 1.9% |
| llama-server | **3.08 核** | 19.2% |
| personal-queryd | 0.01 核 | <0.1% |
| personal-searchd | ≈0 | ≈0 |
| **合计** | **≈3.4 核** | **≈21%** |

- llama-server 配置 8 线程，但实际只吃到 3.08 核，说明 VLM 单流推理存在大量等待（视觉编码/解码分段、内存带宽、单请求串行）；提高线程数不会成比例提速。
- indexd 仅 0.31 核即可维持 435 个 heavy/h，说明主进程开销主要在 I/O 与等待 VLM，而不是 CPU 计算。
- 内存：indexd ≈1,975 MB Private / ≈980 MB WS；llama-server ≈1,300 MB Private / ≈865 MB WS；queryd 143 MB。常驻合计约 **3.4 GB Private**（含 VLM 已加载）。
- 对用户的直接结论：索引期间后台约占整机 21% CPU、3.4 GB 内存；不以 8 线程满载，风扇/功耗压力低于“8 线程全速”预期。若按设计在索引结束后 VLM 60 s TTL 卸载，可回落到 ≈2.1 GB Private。

#### 9.20.15 查询延迟稳定性（19:41–20:47，每个查询 36 次采样，N=20 结果）

| 查询 | p50 中位数 | p95 中位数 | p95 的 p95 | p95 最大值 |
|---|---:|---:|---:|---:|
| `1080` | 20.0 ms | 24.0 ms | 32.2 ms | 36.4 ms |
| `视频 mp4`（双词 AND） | 21.0 ms | 25.2 ms | 30.1 ms | 37.3 ms |
| `韩国 制服`（双词 AND） | 15.1 ms | 18.1 ms | 25.7 ms | 28.2 ms |

- 三个查询全程无失败、无超时；双词查询（AND 语义）稳定在 15–25 ms 中位、p95 峰值 <38 ms。
- 19:27 窗口的 37.9 ms 尖峰未复现，20:00 后未见持续劣化；判定为 heavy 尖峰期间的短时抖动，暂不列为回归。
- 查询探针每 2 分钟一次、每次 3 查询 × 20 结果，属于轻量前台负载，未干扰索引吞吐（heavy 速率保持 435 个/h）。

#### 9.20.16 21:08 复测

| 指标 | 20:32 | 21:08 | 变化 |
|---|---:|---:|---:|
| `heavy_pending` | 3,203 | **2,963** | −240（36 min，**400 个/h**） |
| `pending` | 0 | 0 | — |
| `object_docs` | 15,524 | 15,524 | 不变 |
| `content_docs` | 141,343 | **143,576** | +2,233（62 条/min） |
| 今日 heavy 对象 | 8,650 | **8,905** | +255 |
| photo / video | 5,499 / 3,151 | **5,653 / 3,252** | +154 / +101 |
| `indexd` Private | 1,976.5 MB | **1,976.6 MB** | 持平 |
| `llama-server` Private | 1,299.2 MB | **1,299.3 MB** | 持平 |
| 查询 p95 | 20.3 / 23.9 / 25.7 ms | **23.5 / 26.7 / 17.3 ms** | 稳定 |

- `_today_progress.py` 输出 `sum 8905 / distinct objects 8905`，**事件数与不同对象数完全相等**，独立确认本轮不存在重复入队或重复 heavy。
- 速率从 435 回落到 400 个/h，对应视频占比上升（101/255 = 40% 视频）。按 400 个/h、剩余 2,963 估算 ETA **≈7.4 h**。
- `content_docs` 增速 62 条/min，与视频 8 关键帧 + ASR 分段写入一致；`object_docs` 恒为 15,524，说明没有对象级重复累积。
- `doctor` uptime 329,214,962 ms ≈ **91.4 h**；仅 `warn heavy-pending`。
- 进程 PID 全部未变，无重启、无 panic、无 ERROR。

#### 9.20.17 21:18 复测 + Quick Search 口径澄清

用户确认：**Quick Search 是随需唤醒的前台程序**，窗口不常驻、隐藏或退出属于设计行为，**不计入崩溃、不计入常驻资源**。此前把 Quick Search 窗口消失列为待核查项，作废；常驻资源只统计 `personal-indexd` / `personal-queryd` / `personal-searchd` / `llama-server`。

| 指标 | 21:08 | 21:18 | 变化 |
|---|---:|---:|---:|
| `heavy_pending` | 2,963 | **2,895** | −68（10 min，**408 个/h**） |
| `pending` | 0 | 0 | — |
| `object_docs` | 15,524 | 15,524 | 不变 |
| `content_docs` | 143,576 | **144,247** | +671（≈67 条/min） |
| 今日 heavy 对象 | 8,905 | **8,982（photo 5,703 / video 3,280）** | +77 |
| `indexd` Private / WS | 1,976.6 MB | **1,976.8 MB / 982.5 MB** | 持平 |
| `llama-server` Private / WS | 1,299.3 MB | **1,300.3 MB / 866.5 MB** | 持平 |
| `personal-queryd` Private | 142.7 MB | **144.5 MB** | 持平 |

- `_today_progress.py`：`sum 8,983 / distinct 8,983`，仍然零重复入队。
- 10 分钟净减 68 个，折算 408 个/h；按此速率剩余 2,895 个的下界 ETA **≈7.1 h**（11-04 约 04:25 本地）。视频占比继续抬升时可能延长至 8–9 h。
- 三个常驻进程 PID 与 StartTime 均未变（`71860` / `103840` / `7196`），索引进程仍为 10-31 01:41 起、`llama-server` 为 11-02 15:33 起，无重启。
- `doctor` 唯一告警仍为 `heavy-pending`，daemon `ok`，uptime 3.3×10^8 ms ≈ 91.6 h。
- **结论：索引尚未结束**，仍在 heavy（L2 VLM/视频关键帧）阶段收尾；未收敛前不做缺口统计、不宣布完成。

#### 9.20.18 21:20 “崩溃”事件取证（未中断测量）

用户报告“突然崩溃了”（疑为前端/会话侧）。取证结论：**本次事件未落在索引与测量路径上，采样无断点**。

| 检查项 | 结果 |
|---|---|
| `personal-indexd` | PID 71860 存活，StartTime 2026-10-31 01:41:05（未重启） |
| `personal-queryd` | PID 103840 存活，StartTime 2026-10-31 01:41:07 |
| `personal-searchd` / `llama-server` | PID 11456 / 7196 存活，StartTime 未变 |
| 查询可用性 | `search 视频 --top-k 5` 正常返回，含进程启动口径 106.6 ms |
| 索引日志 | `indexd-history.log` 21:21:55 仍在写入 `lane.vlm` / `lane.photo_pipeline` / `lane.picodet` |
| 8 个采样探针 | 2996/13412/100772/105572/48268/102396/115208/69132 **全部 ALIVE** |
| 采样文件 | `probe-1m.jsonl` 21:25:01、`cpu-1m.jsonl` 21:24:40、`crash-watch-20261103-1505.jsonl` 21:24:21 均在更新 |
| CrashDumps | 无新增；最新仍为 `WindowsTerminal.exe.82392.dmp`（2026-10-31 00:10:07） |
| Application Error / Hang | 近 24 h 事件为 0 |
| `crash_watch` 事件数组 | `evt: []`（21:24:20 采样） |

| 指标 | 21:18 | 21:24 | 变化 |
|---|---:|---:|---:|
| `heavy_pending` | 2,895 | **2,854** | −41（6 min，**410 个/h**） |
| `content_docs` | 144,247 | **144,666** | +419 |
| `object_docs` | 15,524 | 15,524 | 不变 |
| `indexd` Private | 1,976.8 MB | 1,975.7–2,009.3 MB | 区间波动，无趋势上升 |

- 判定：**属于前端（随需唤醒的 Quick Search / 设置窗口）或终端会话侧事件**，不是索引守护进程崩溃。由于 Quick Search 按需唤醒，其窗口退出不计入稳定性缺陷。
- 待补证：若能提供崩溃发生的时间与界面动作（唤起/输入/切换 Tab），可据此定位是 GUI 还是 shell；当前系统事件与 dump 均无对应记录。
- 采样继续，不重启任何后端进程。

#### 9.20.19 性能记录汇总快照（21:37）

口径：`indexd-history.log` 整行去重后 314,178 条 `ps_index_timing` 记录（丢弃 188,794 条重叠重复行）；时间基准 UTC，本地 = UTC+8；统计窗口为本地 11-03 00:00 起 22 小时。

**索引吞吐（heavy 阶段）**

| 小时（本地） | 完成对象 | photo | video |
|---|---:|---:|---:|
| 08:00 | 424 | 267 | 157 |
| 09:00 | 453 | 287 | 166 |
| 10:00 | 428 | 263 | 165 |
| 11:00 | 433 | 271 | 162 |
| 12:00 | 419 | 257 | 162 |
| 13:00 | 454 | 295 | 159 |
| 14:00 | 464 | 298 | 166 |
| 15:00 | 448 | 285 | 163 |
| 16:00 | 450 | 292 | 158 |
| 17:00 | 445 | 283 | 162 |
| 18:00 | 445 | 287 | 158 |
| 19:00 | 410 | 260 | 150 |
| 20:00 | 413 | 257 | 156 |
| 21:00（至 21:37） | 264 | 165 | 99 |

- 今日累计 heavy 完成 **9,076 个**（photo 5,764 / video 3,312），22 h 平均 **412 个/h**；最近 40 分钟 **394 个/h**；小时区间稳定在 373–464 个/h。
- 单对象成本：**photo 4.79 s**（p95 6.42 s），**video 15.05 s**（p95 19.77 s）；video = 8 关键帧 × ≈1.73 s VLM + ASR。
- 剩余 `heavy_pending=2,781`，ETA **≈7.0 h**（11-04 约 04:40 本地）。

**分阶段耗时（今日 22 h）**

| phase | 次数 | 均值 | p95 | 最大 | 累计 |
|---|---:|---:|---:|---:|---:|
| lane.photo_pipeline | 33,097 | 2,126 ms | 4,187 ms | 29.97 s | 70,359 s |
| lane.vlm | 33,097 | 1,733 ms | 2,315 ms | 25.56 s | 57,351 s |
| heavy.video | 3,312 | 15,053 ms | 19,773 ms | 36.63 s | 49,855 s |
| heavy.photo | 5,764 | 4,786 ms | 6,421 ms | 45.50 s | 27,586 s |
| light.build_docs | 5,764 | 4,540 ms | 6,144 ms | 45.21 s | 26,168 s |
| lane.ocr | 5,579 | 1,657 ms | 2,818 ms | 12.55 s | 9,243 s |
| lane.picodet | 33,095 | 113 ms | 149 ms | 1.34 s | 3,749 s |
| light.reconcile | 22 | 43,849 ms | 52,267 ms | 60.85 s | 965 s |
| lane.clip | 5,580 | 167 ms | 270 ms | 1.23 s | 934 s |
| lane.asr | 183 | 4,613 ms | 15,217 ms | 30.01 s | 844 s |
| light.identity | 5,764 | 66 ms | 125 ms | 2.04 s | 378 s |
| lane.bge | 9,072 | 41 ms | 117 ms | 347 ms | 372 s |

- **VLM 是绝对瓶颈**：57,351 s 占 heavy 累计 77,441 s 的 **74%**；photo_pipeline 与 vlm 次数完全相同（33,097），均值差≈393 ms，判定为**嵌套计时**，实际不重复占用 CPU（待代码审计确认）。
- OCR 仍是第二大头（9,243 s，12%）；CLIP/BGE/PicoDet 合计 <6,000 s，可忽略。
- `lane.vlm` 33,097 次 ≈ 5,764 photo + 3,312×8 关键帧（26,496）= 32,260，多出 837 次，需核对是否有重复帧或二次调用。

**资源占用**

| 进程 | 平均 CPU（9.28 h） | 占 16 核 | Private | Working Set |
|---|---:|---:|---:|---:|
| personal-indexd | 0.32 核 | 2.0% | 1,975.9 MB | 958 MB |
| llama-server | 3.09 核 | 19.3% | 1,301.2 MB | 864 MB |
| personal-queryd | 0.01 核 | 0.1% | 144.8 MB | 140 MB |
| personal-searchd | 0.00 核 | 0% | 2.2 MB | 22 MB |

- 常驻 Private 合计 **≈3.42 GB**；`llama-server` 配 8 线程但只消耗 3.09 核，说明瓶颈在单流解码等待，加线程不会线性提速。
- 索引收敛后 `llama-server` 按 60 s TTL 卸载，常驻预计回落至 ≈2.1 GB。

**查询延迟（最近 30 次采样，N=20）**

| 查询 | p50 中位 | p95 中位 | p95 最大 |
|---|---:|---:|---:|
| `1080` | 21.2 ms | 25.6 ms | 45.7 ms |
| `视频 mp4`（AND） | 22.7 ms | 26.7 ms | 50.6 ms |
| `韩国 制服`（AND） | 16.5 ms | 19.8 ms | 37.0 ms |

- 索引满载期间查询仍稳定在 **p50 16–23 ms / p95 20–27 ms**，双词 AND 未出现劣化。

#### 9.20.20 21:47–21:59 速率回落与归因

| 时刻 | `heavy_pending` | 10 min 完成 | 折算速率 |
|---|---:|---:|---:|
| 21:37 | 2,781 | — | — |
| 21:47 | 2,739 | 42 | 252 个/h |
| 21:57 | 2,686 | 53 | 265 个/h |

最近 20 分钟（去重日志）：heavy 95 个（photo 57 / video 38），**285 个/h**；40 min 308 个/h；60 min 340 个/h。

| 阶段 | 今日均值 | 最近 20 min | 变化 |
|---|---:|---:|---:|
| `heavy.photo` | 4,786 ms | **6,972 ms** | +46% |
| `heavy.video` | 15,053 ms | **20,905 ms** | +39% |
| `lane.vlm` | 1,733 ms | **2,385 ms** | +38% |
| `lane.ocr` | 1,657 ms | **2,757 ms** | +66% |

归因证据：

- **整机 CPU 已被占满**：`\Processor(_Total)` 三次采样 75.1% / 76.5% / 65.3%，可用内存 21.2 GB（内存不是瓶颈）。
- **非索引进程抢占**：10 秒窗口内 `SPUpDateServer` 1.30 核、微信系（Weixin + 3×WeChatAppEx）合计 ≈1.95 核、`explorer` 0.75 核、`Taskmgr` 0.28 核、`msedge` 常驻 Private 1.6 GB。
- **`llama-server` 可用算力下降**：21:48–21:59 平均 **2.85 核**（今日均值 3.09 核），近 10 秒回升到 3.18 核。
- **Z: 是网络存储且随机读延迟高**：枚举首个 mp4 耗时 **1,387 ms**；读取首个 64 KB 块耗时 **118.75 ms**（≈0.5 MB/s 首块）。OCR/解码阶段会直接受此影响，与 `lane.ocr` +66% 相吻合。

结论：本轮回落是**环境噪声 + Z: 网络 I/O 延迟**叠加，不是索引引擎退化；同一批对象在空载时的基线仍为 photo ≈4.8 s、video ≈15.0 s。按 285 个/h 重算 ETA **≈9.4 h**（11-04 约 07:25 本地）；若机器恢复空载，ETA 回到 ≈7 h。

#### 9.20.21 22:07–22:27 持续低速段

| 时刻 | `heavy_pending` | 10 min 完成 | 速率 |
|---|---:|---:|---:|
| 22:07 | 2,639 | 47 | 282 个/h |
| 22:17 | 2,584 | 55 | 330 个/h |
| 22:27 | 2,536 | 48 | 288 个/h |

- 21:57→22:27 合计 150 个 / 30 min = **300 个/h**；最近 20 min 279 个/h（photo 53 / video 40）。
- 最近 20 min：photo **6,967 ms**、video **19,131 ms**、`lane.vlm` **2,267 ms**、`lane.ocr` **2,471 ms**——与 21:47 段落一致，未继续恶化也未恢复。
- 整机 CPU 进一步升高：三次采样 **86.3% / 82.0% / 78.2%**；`llama-server` 已拿到 **3.75 核**（高于今日均值 3.09），但单次 VLM 仍 2.27 s，说明**瓶颈不是 llama 线程数**，而是内存带宽/整机争抢/Z: I/O。
- 当前非索引主要占用：`explorer` 0.67 核、`SPUpDateServer` 0.56 核、`BackgroundDownload` 0.50 核、微信系 ≈0.85 核。
- 按 290 个/h 估算：剩余 2,536 → **≈8.7 h**（11-04 约 07:00 本地）。

#### 9.20.22 22:37–22:57 稳定段

| 时刻 | `heavy_pending` | 10 min 完成 | 速率 |
|---|---:|---:|---:|
| 22:37 | 2,481 | 55 | 330 个/h |
| 22:47 | 2,430 | 51 | 306 个/h |
| 22:57 | 2,380 | 50 | 300 个/h |

- 21:57→22:57 一小时完成 **306 个**，速率稳定在 **300 个/h**；photo/video 混合比约 55/45（最近 20 min 为 photo 53 / video 40）。
- `content_docs` 22:07→22:57 从 146,687 增至 149,116（+2,429，≈49 条/min），增速与视频关键帧+ASR 写入一致。
- `personal-indexd` Private 在 22:47 瞬时升到 **2,096.2 MB**，22:57 回到 **1,978.8 MB**，判定为 Tantivy merge 缓冲，非常驻增长；`llama-server` 稳定 1,298–1,300 MB。
- 按 300 个/h 估算：剩余 2,380 → **≈7.9 h**（11-04 约 06:55 本地）。
- 进程 PID/StartTime 全部未变，无 ERROR、无 panic、无新增 dump。

## 9.20.23 23:24 性能与速率快照（重索引进行中）

状态：`paused=false object_docs=15524 content_docs=150127 pending=0 heavy=2275`；四进程 PID/StartTime 均未变化，无重启、无 ERROR。

吞吐：
- 近 20 min：heavy 105 个（photo 68 / video 37）=> 315/h
- 近 40 min：204 个 => 306/h
- 近 60 min：306 个（photo 193 / video 113）=> 306/h
- 今日累计 heavy：9,631 个（photo 6,107 / video 3,526；sum=9,633，差 2 为日志边界重复行）
- 剩余 2,275 个，按 306/h 估算 ETA 约 7.4 h（11-04 06:50 左右）

近期单任务耗时（近 60 min）：
- heavy.photo：mean 6,894 ms，p95 10,645 ms
- heavy.video：mean 19,850 ms，p95 27,427 ms
- lane.vlm：mean 2,317 ms，p95 3,232 ms
- lane.ocr：mean 2,679 ms，p95 5,084 ms
- lane.asr：mean 3,106 ms，p95 5,335 ms

资源（12:17–23:24，11.11 h，666 采样点，16 逻辑核）：
- personal-indexd：0.31 核（1.9%），Private 1,978 MB
- llama-server：3.06 核（19.1%），Private 1,300 MB
- personal-queryd：0.02 核，Private 145 MB
- personal-searchd：~0 核，Private 2.2 MB
- 常驻 Private 合计约 3.42 GB（收敛后 llama-server 按 60s TTL 卸载，预计回落约 2.1 GB）

近 1 h（22:24–23:24）：indexd 0.30 核、llama-server 2.87 核，未见异常抬升。

查询延迟（本机实测，rounds=15 / warmup=3 / top-k=20，索引同时在跑）：
- `1080`：p50 31.6 ms / p95 41.2 ms
- `视频 mp4`（AND）：p50 25.2 ms / p95 28.2 ms
- `韩国 制服`（AND）：p50 15.8 ms / p95 16.8 ms

结论：索引仍在稳定推进，未崩溃；速率维持约 306/h，瓶颈为整机 CPU 争抢 + Z: 网络存储 I/O，而非引擎退化。

## 9.20.24 00:29 复核（11-04 凌晨）

状态：`heavy=1898 pending=0 object_docs=15524 content_docs=153641`，进程与启动时间仍为原 PID，无重启、无 ERROR。

10 分钟采样轨迹：23:27 2220 → 23:37 2167 → 23:47 2102 → 23:57 2048 → 00:07 2006 → 00:17 1955 → 00:27 1898。
- 区间速率：23:27–00:27 共 322 个 => 322/h；近 20 min 303/h，近 40 min 291/h
- 今日（11-04 起）累计 heavy 新增约 377 个
- 剩余 1,898 个，按 300/h 估算 ETA 约 6.3 h（11-04 06:40 前后）

近期耗时：photo mean 6,525 ms / p95 9,604 ms；video mean 19,721 ms / p95 24,751 ms；vlm 2,274 ms / p95 3,014 ms；ocr 2,494 ms / p95 4,302 ms。

资源（近 1 h）：indexd 0.30 核 / Private 1,980 MB；llama-server 2.89 核 / 1,297 MB；queryd ~0 核 / 147 MB。indexd 23:27 瞬时 2,148.9 MB 后回落，再次确认属 merge 缓冲瞬态。

`content_docs` 增速约 45–56 条/min，`object_docs` 恒 15,524，无对象级重复增长。

## 9.20.25 01:27 每小时复核

状态：`heavy=1543 pending=0 object_docs=15524 content_docs=156832`，四进程 PID/启动时间不变，无重启、无 ERROR。

轨迹：00:07 2006 → 00:17 1955 → 00:27 1898 → 00:37 1847 → 00:47 1783 → 00:57 1725 → 01:07 1666 → 01:17 1599 → 01:27 1543。
- 00:27–01:27 共完成 355 个 => **355/h**
- 近 20 min 334/h、近 40 min 348/h；速率较 23:30 前后（291–306/h）回升约 15%
- 剩余 1,543 个，按 350/h 估算 ETA 约 4.4 h（11-04 05:50 前后）

资源保持平稳：indexd Private 1,980 MB / 0.30 核；llama-server 1,297 MB / 2.89 核；content_docs 增速约 50–53 条/min。

## 9.20.26 01:37–02:17 复核

状态：`heavy=1226 pending=0 object_docs=15524 content_docs=159591`，进程 PID/启动时间不变，无重启、无 ERROR。

轨迹：01:37 1493 → 01:47 1427 → 01:57 1364 → 02:07 1293 → 02:17 1226。
- 01:27–02:17 共完成 317 个 => **380/h**
- 单 10 分钟区间速率 300–426/h，均值约 380/h
- 剩余 1,226 个，按 380/h 估算 ETA 约 3.2 h（11-04 05:30 前后）

资源：indexd Private 1,982–2,031 MB（01:47 瞬时 2,031 MB，merge 缓冲）；llama-server 1,296–1,302 MB；queryd 147.5 MB；全部平稳。
磁盘：D: 剩余 39.10 GB（20:40 为 39.9 GB），索引写入消耗约 0.8 GB / 5.5 h。

## 9.20.27 01:57–02:57 复核

状态：`heavy=971 pending=0 object_docs=15524 content_docs=162068`，进程 PID/启动时间不变，无重启、无 ERROR。

轨迹：01:57 1364 → 02:07 1293 → 02:17 1226 → 02:27 1163 → 02:37 1108 → 02:47 1038 → 02:57 971。
- 01:57–02:57 共完成 393 个 => **393/h**，为今日凌晨最高持续速率
- 剩余 971 个，按 390/h 估算 ETA 约 2.5 h（11-04 05:30 前后）

资源：indexd 1,982–1,996 MB / 0.30 核；llama-server 1,296–1,303 MB / 2.89 核；queryd 147.5 MB。均无抬升。
注意：`content_docs` 已达 162,068，接近早前 `meta.json` 的 `max_doc=165,860`；需在收敛后确认 max_doc 是否随写入继续增长，以及墓碑回收情况。

## 9.20.28 02:57–03:47 复核

状态：`heavy=655 pending=0 object_docs=15524 content_docs=165258`，进程 PID/启动时间不变，无重启、无 ERROR。

轨迹：02:57 971 → 03:07 895 → 03:17 833 → 03:27 772 → 03:37 717 → 03:47 655。
- 02:57–03:47 共完成 316 个 => **379/h**
- 单区间 330–456/h
- 剩余 655 个，按 375/h 估算 ETA 约 1.75 h（11-04 05:30 前后）

资源：indexd 1,994–2,001 MB / 0.30 核；llama-server 1,298–1,301 MB / 2.89 核；queryd 147.5 MB；平稳。

`content-index/meta.json` 现为多 segment 结构（最大 segment max_doc=74,886，共 29 段），需在收敛后按 num_docs 汇总核对存活文档数与墓碑回收，不能直接用 max_doc 相加。

## 9.20.29 04:27 测量源修正 + 夜间性能改善

**测量源问题（已修正，不改 production）**：
- `indexd.log` 按 1 MB 轮转：`indexd.log.1` 最后写入 03:33，`indexd.log` 持续写入
- `log_preserve_resume.ps1` 的副本 `indexd-history.log` 停在 03:04，导致旧版 `_recent_rate.py` 近 60 分钟读到 0 条 heavy（误报，索引实际仍在推进）
- 新脚本 `_tmp/scripts/_recent_rate_live.py` 直接读取 `indexd.log.1 + indexd.log` 并整行去重，已恢复正确统计
- 最终报告必须用「history.log + indexd.log.1 + indexd.log(+后续轮转)」拼接去重后的全量语料，不能用单一文件

**当前状态**：`heavy=430 pending=0 object_docs=15524 content_docs=167237`，进程不变，无 ERROR。

**实时日志统计（UTC 20:22 窗口）**：
- 近 20 min：heavy 109（photo 64 / video 45）=> 327/h
- 近 40 min：226 => 339/h
- 近 60 min：339（photo 191 / video 148）=> 339/h
- 近 120 min：582 => 291/h（含 02:20 前后较慢时段）

**夜间性能改善（相对 23:00 前后）**：
- heavy.photo 均值 6,028 ms（此前 6,894 ms），p95 14,892 ms（含个别长尾）
- heavy.video 均值 16,512 ms（此前 19,850 ms）
- lane.vlm 均值 1,900 ms（此前 2,317 ms）
- lane.ocr 均值 1,807 ms（此前 2,679 ms）
- 判断：凌晨后台程序（微信/更新服务/浏览器）活动下降，CPU 与 Z: 网络盘争抢减少，单项耗时应以夜间低负载值作为「空载基线」修订

**磁盘**：D: 剩余 39.68 GB（先前 39.10 GB，merge 回收后回升），无空间风险。
