# UAT Live Monitor — 2026-11-26（staging 重索引全程观测）

状态：**进行中**（heavy 后备分析未完成）。本文档随采样增量更新，最终报告另立文件。

## 1. 被测实例

| 项 | 值 |
|---|---|
| 启动 | 2026-11-26 07:06:33 CST |
| staging 根 | `_tmp/staging/OmniRepere/Release` |
| 进程 | `OmniRepere` 14428 / `personal-indexd` 21916 / `personal-queryd` 25632 / `personal-searchd` 4312 / `llama-server` 4004 |
| 主机 | i7-11800H，8 核 / 16 线程，63.6 GiB RAM，D: 66.89 GB free |
| 索引根 | #1 `W:\downloads\complete\other` 2249 文件；#2 `Z:\Library\电影\Other` 36244 文件 |
| 普查 | expected_total 38732 / skipped 239 / denied 0 / offline no，`census_settled=true` |
| 模型 | `ps models` = **ready 6/6**（bge 已装载，ocr/picodet/clip/vlm/asr 就绪，按需装载） |
| llama-server | `Qwen3.5-0.8B-Q4_K_M.gguf` + `mmproj-Q8_0.gguf -t 4 --threads-batch 4 -c 8192 -np 1 --cache-ram 0` |

## 2. 进度与吞吐（heavy 车道）

| 时间 | heavy_done | heavy 剩余 | content_docs | 窗口速率 |
|---|---|---|---|---|
| 07:42:55 | 1786 | 34295 | 49077 | — |
| 10:03:09 | 5411 | 30670 | 70490 | 18.8/min |
| 11:08:10 | 5496 | 30585 | 71104 | 17.0/min |
| 11:13:10 | 5579 | 30502 | 71545 | 16.6/min |
| 11:18:11 | 5658 | 30423 | 72098 | **15.8/min** |
| 11:23:11 | 5745 | 30336 | 72604 | 17.4/min |
| 11:28:12 | 5837 | 30244 | 73241 | 18.4/min |
| 11:33:12 | 5922 | 30159 | 74025 | 17.0/min |
| 11:38:13 | 6016 | 30065 | 74636 | 18.8/min |
| 11:43:14 | 6103 | 29978 | 75001 | 17.3/min |
| 11:48:14 | 6194 | 29887 | 75619 | 18.2/min |
| 11:53:15 | 6278 | 29803 | 76187 | 16.8/min |
| 11:58:15 | 6360 | 29721 | 76708 | 16.4/min |
| 12:03:16 | 6448 | 29633 | 77270 | 17.6/min |
| 12:08:16 | 6537 | 29544 | 77792 | 17.8/min |
| 12:13:17 | 6626 | 29455 | 78508 | 17.8/min |

- 全程（07:42–10:58，39 窗口）：mean **18.09/min**，median 18.20，min 15.00，max 20.20。
- 11:13–11:18 出现两个低窗口（16.6 / 15.8），11:17 单分钟 llama CPU 掉到 1.53 核（其余分钟 2.4–3.0 核），11:23 回升到 17.4/min —— 判定为**队列中长视频/大图引起的瞬时抖动，非算力饥饿、非退化趋势**。
- 视频占比：covers 1453(11:12) → 1483(11:24) → 1495(11:26)，≈ 4/min，占 heavy 吞吐 ≈ 23%（单视频成本约为照片的 2 倍）。
- heavy 分母 = `heavy_done + heavy` = 36081，已处理 15.9%。
- 11:23 后速率回升至 17–18.8/min；最新 heavy 剩余 30065，已处理 16.7%。
- content_docs 连续增长 72604 → 73241 → 74025（约 157/min），轻任务车道持续产出，`pending=0`。
- ETA：剩余 30.2k → **≈ 28–29 h**（11-27 15:00–17:30 CST）。
- 采样车道：`pending=0`、`parse_failures=0`、`extract_errors_session=0`、`heavy_dropped_oldest=0`、`sample_backfill=done`、`heavy_backfill=done`。

## 3. 资源占用（215+ 个 1-min 采样）

| 进程 | CPU 均值 | CPU 峰值 | Priv 最小 | Priv 最大 | 最新 Priv |
|---|---|---|---|---|---|
| llama-server | 2.59 核 | **3.24 核** | 1295 MB | 1302 MB | 1300 MB |
| personal-indexd | 0.61 核 | 1.04 核 | 1068 MB | **1273 MB** | 1211 MB |
| personal-queryd | ~0% | 4.0%（探针） | 395 MB | 587 MB（探针峰） | 434 MB |
| OmniRepere (GUI) | 0.1% | 9.4%（启动） | 85 MB | 123 MB | 123 MB |
| personal-searchd | 0% | 0.1% | 2 MB | 2 MB | 2 MB |

- 稳态合计私有内存 **≈ 3.0 GB**（llama 1.30 + indexd 1.21 + queryd 0.43 + GUI 0.12），CPU 合计 ≈ **3.2 核 = 8 物理核的 40%**，峰值 4.3 核（54%）。
- indexd 内存为锯齿形态（1151↔1273），周期与 tantivy merge 同步；近 1 h 斜率 +11.9 MB/h，非典型泄漏形态。
- 线程：GUI 43 / indexd 41 / queryd 18 / llama 9。句柄：GUI 1445 / indexd 409 / queryd 370 / llama 135。
- 11:30 瞬时：llama 298.7% / WS 1053 MB / Priv 1300 MB；indexd 47.8% / 1173 / 1172；queryd 0% / 451 / 434；GUI 148 / 123；searchd 7 / 2 —— 合计 ≈3.5 核（8 核 44%）。
- 系统：可用内存 37.3 GiB / 63.6 GiB，提交 31.6 / 79.6 GiB，**无 OOM**。D: 66.89 → 66.87 GB（≈0.06 GB/h）。
- `llama-server /health` = `{"status":"ok"}`（满载期间仍健康）。
- data/ 体积约 615 MB：previews 256 MB / 24770 文件，object-index 116.4 MB，content-index 99.8 MB，engine-state 40 MB，textstore 30.1 MB，covers 9.6 MB / 1526 文件，`vectors.bin` 8.64 MB，`image-vectors.bin` 8.49 MB（11:31:35 仍在更新）。
- `captions/` 1526 文件、`segments/` 5120 文件均存放在 **年月子目录**（254 / 256 个），顶层直接计数会显示 0，勿误判为清理或丢失。

## 4. 查询延迟（满载下，CLI 端到端含进程启动）

高跟鞋 254 ms（首次冷启动）→ 70 ms；电脑 30 ms；猫 70 ms；盘腿 33 ms。

## 5. 错误面

| 源 | 结论 |
|---|---|
| `indexd.log` 5.17 万行（5.14 MB） | WARN **17** / 字面 ERROR 2（ffmpeg stderr 文本嵌在 WARN 行）/ **panic 0**，全部为 11-25 00:24–04:32 UTC 历史条目；11:32 复核尾 3000 行 **零 warn/err**，错误面无新增 |
| `personal-queryd.stderr.log` 84 行 | **4 条 warn**：`image vector store open failed ... image recall disabled` |
| `daemon.log` / `queryd.log` | 无 warn/error |
| `ps doctor` | 仅 `warn heavy-pending`（预期），daemon 1.1.0 / protocol 0.41 |
| Windows Application 事件 | 五进程无 Error/Critical |

## 6. 本次新增问题（待修，未改动任何 production code）

**KI-26-01 queryd 图像语义召回整会话关闭**
`data/image-vectors.bin` 由 indexd 在 **11:15:15** 才首次写出（8.4 MB），queryd 于 07:06:36 启动时打开一次失败即永久降级，4 条 warn 无重试。后果：全新安装或空索引冷启动时，图像语义召回在本会话内始终不可用，与"索引未生成"无关。修法：惰性重试/文件出现后热重载，或由 indexd 初始化即创建空向量库。

**KI-26-02 tantivy INFO 日志噪声占 96%，且无轮转**
48592 行中 46688 行（96.1%）为 `INFO tantivy::indexer::segment_updater`（save metas / garbage collection）。实测增长 **16.9 KB/min（≈1 MB/h，约 24 MB/天）**；文件已越过 5 MiB 仍继续增长（5,281,509 B），**确认不存在大小轮转**。无功能影响，但属可消除的写放大与审计噪声。

**KI-26-04 提交频率过高（KI-26-02 的根因）**
实测 `save metas` **66 次/min（≈1.1 次/s）**，累计 20003 次；heavy 吞吐 ≈16–17 个对象/min，即 **每个对象约 4 次提交**。`ps_engine: lexical segment governance merged` 1710 次（≈7/min）。每次提交都伴随 metas 写入 + GC，属 fsync 与日志写放大。可评估按 N 条/按时间窗口批量提交（需保证崩溃恢复语义与 §24 恢复测试）。

**KI-26-03 queryd 空闲私有内存缓慢爬升**
412 MB(09:00) → 431(10:58) → 451(11:11) → 434(11:17)，探针峰值 587 MB 可释放。暂列观察项。

**KI-25-16（沿用）** root#2 `hashes` 持续增长（2546→2893），采样车道漏算，不影响 heavy 推进。

## 7. 外部噪声

10:22–10:33 VS `BackgroundDownload.exe` 读 47–64 MB/s，期间吞吐降至 16.8/min（−7%），进程退出后恢复。纯净基准应暂停 VS Installer / Windows Update。

## 8. 测量方法

- 1 min 资源采样 `_tmp/monitor/watch.csv`（CPU 秒差/秒数 → 核数，WorkingSet, Private, D: free）
- 5 min 索引快照 `_tmp/monitor/index.csv`（`ps doctor` 输出原文）
- 5 min 日志计数 `_tmp/monitor/logstats.csv`（行数/WARN/ERROR/panic）
- 查询探针：在 `Release` 目录执行 `ps.exe .\config.toml search <词> --top-k 5`

## 9. 待用户拍板

1. 重启 `queryd` 以使 `image-vectors.bin` 生效（会短暂中断实例）。
2. `_tmp/target/debug` 27.5 GB 是否删除。
3. 是否暂停外部进程以获得纯净基准。

## 7. 11:28–11:33 CST 采样补充

- 窗口速率：11:23→11:28 **18.4/min**，11:28→11:33 **17.0/min**；仍在全程均值 18.09/min 附近波动，无退化。
- `heavy_in_flight=16`（HEAVY_BATCH=16）恒定，单 worker 顺序消费；无 `heavy_dropped_oldest`。
- 轻任务车道：content_docs 72604→74025（+157/min），object_docs 恒定 38496，说明当前增长来自文本内容投影而非新对象。
- queryd 私有内存 451 MB(WS) / 434 MB(Priv) 在过去 25 min 未继续上升，暂不判定泄漏；KI-26-01（图像向量库启动即降级）仍未消除，`image-vectors.bin` 已在 11:31:35 更新 8.49 MB，重启 queryd 即可验证图像召回。
- 视频封面 covers 1522(11:26)→1526(11:33)，约 1/min 回落（与 heavy 车道内视频占比一致），未见缩略图生成缺口扩大。

## 8. 11:38 采样

- 11:33→11:38 `heavy_done` 5922→6016（+94 = **18.8/min**），content_docs 74636（+611），heavy 剩余 30065，`pending=0`、`parse_failures=0`、`heavy_dropped_oldest=0` 不变。
- 11:37 瞬时：llama 273.2%/1054/1300，indexd 51.4%/1174/1173，queryd 0%/451/434，GUI 148/123，searchd 7/2；D: 66.86 GB。
- 结论：吞吐回到均值 18/min，无退化；错误面自 11-25 以来零新增。

## 9. 11:39–11:43 采样（句柄波动已排除泄漏）

- 11:38→11:43 `heavy_done` 6016→6103（+87 = **17.3/min**），content_docs 75001，heavy 剩余 29978，采样车道全部为 0 异常。
- 48 个窗口全量统计：mean **17.96/min**、median 18.20、min 15.00、max 20.20；最近 6 窗口 mean 17.43/min。ETA **28.7 h**。
- **句柄加密采样（30 s × 8）**：indexd 457 → 456 → 450 → 445 → **397** → 432 → 433 → 420，随批次打开/关闭上下波动，**非单调增长，不构成句柄泄漏**。线程恒定 40；内存 1168–1261 MB 锯齿，与 merge 同步。
- 11:42 复核 `indexd.log` 53268 行，WARN 17 / ERROR 2 / panic 0 仍恒定；`llama-server /health` ok；D: 66.86 GB。

## 10. 11:48 采样（磁盘增速校正）

- 11:43→11:48 `heavy_done` 6103→6194（+91 = **18.2/min**），content_docs 75619（+618 = 123.6/min），heavy 剩余 29887，异常计数全 0。
- 瞬时：llama 244.6%/1055/1302，indexd 63.2%/1202/1202，queryd 0%/451/434 → 合计 ≈3.08 核（38.5%）。
- **磁盘校正**：D 盘 07:42→11:48（4.08 h）66.98→66.81 GB，**净减 0.17 GB = 41.7 MB/h ≈ 1 GB/天**（此前 0.06 GB/h 为短窗噪声）。按此速率剩余 28 h 约再增 1.2 GB，余量充足。
- **data/ 体积随 merge 波动**：615 MB(11:31) → **576 MB(11:48)**；object-index 116.4→111.4 MB（105→62 段），content-index 99.8→94.1 MB（186→108 段），previews 固定在 256 MB（24739 文件），engine-state 40 MB 恒定 —— merge 回收有效，无膨胀。

## 11. 11:53 / 11:58 采样

- 11:48→11:53 6194→6278（+84 = **16.8/min**）；11:53→11:58 6278→6360（+82 = **16.4/min**）。两窗略低于均值但仍高于历史 min 15.0，属正常波动区间。
- content_docs 76187 → 76708（+521，104.2/min）；heavy 剩余 29721，已处理 17.6%；异常计数全 0。
- 11:58 瞬时：llama 277.7%/1054/1300，indexd 54.0%/1176/1175，queryd 0%/451/434 → 合计 ≈3.32 核（41.5%）。
- indexd 句柄继续振荡（476→396→354），进一步确认与批次打开文件相关，非泄漏；D: 66.80 GB（短期波动 ±0.07 GB，长期 41.7 MB/h）。
- `indexd.log` 54835 行：WARN 17 / ERROR 2 / panic 0 恒定。

## 12. 12:03 采样

- 11:58→12:03 `heavy_done` 6360→6448（+88 = **17.6/min**），content_docs 77270（112.4/min），heavy 剩余 29633，异常计数全 0。
- 瞬时：llama 247.0%/1052/1298，indexd 74.9%/1172/1171，queryd 0%/451/434 → 合计 **≈3.22 核（40.2%）**。
- covers 1526(11:33) → **1636(12:04)**，31 min 内 +110（≈3.5/min），视频封面持续生成，无缩略图缺口迹象。
- `indexd.log` 56311 行，WARN 17 / ERROR 2 / panic 0 恒定；D: 66.79 GB；`/health` ok。

## 13. 12:08 采样 + 满载查询复核

- 12:03→12:08 `heavy_done` 6448→6537（+89 = **17.8/min**），content_docs 77792（104.4/min），heavy 剩余 29544，异常计数全 0。
- 12:06 瞬时：llama 266.1%/1054/1301，indexd 59.7%/1214/1214，queryd 0%/451/434 → 合计 **≈3.26 核**。
- **查询复核（heavy 满载 + VLM 并发）**：`高跟鞋` 104 ms（CLI 端到端，含进程启动），`电脑` 33 ms，各返回 5 条 —— 与早前 70/30 ms 同量级，前台查询未被索引拖慢。
- `indexd.log` 56311 行（下个统计点尚未到），WARN 17 / ERROR 2 / panic 0；D: 66.80 GB。

## 14. 12:13 采样 + 事件日志复查

- 12:08→12:13 `heavy_done` 6537→6626（+89 = **17.8/min**），content_docs 78508（143.2/min），heavy 剩余 29455，异常计数全 0。
- 12:12 瞬时：llama 273.9%/1051/1297，indexd 61.7%/1171/1170 → 合计 **≈3.36 核（42%）**。
- **Windows Application 事件（近 6 h，Error/Critical）**：按 Application Error / .NET Runtime / Windows Error 过滤，**0 条匹配**。
- `indexd.log` 57096 行：WARN 17 / ERROR 2 / panic 0 恒定。D: 66.88 GB（较 11:48 的 66.81 回升，属系统侧波动）。

## 15. 12:18–15:09 汇总采样（含日志轮转与 CPU 采样方法学修正）

- **吞吐**：07:42:55 → 15:05:18 共 86 个 5-min 窗口，`heavy_done` mean **17.73/min**，last10 17.81，last30 17.40，min 15.0 / max 20.2 → 无退化。15:00→15:05 +87（17.4/min），content_docs 97048（+147.4/min）。
- **进度**：`heavy_done=9621 / heavy=26460`（分母 36081，**26.7%**）；`heavy_in_flight=16`（=HEAVY_BATCH），`pending=0`，`parse_failures=0`，`extract_errors_session=0`，`heavy_dropped_oldest=0`，`census_settled=true`。ETA ≈ 25.4 h → 11-27 约 16:24 CST。
- **资源**：合计私有内存 ≈ **3.13 GB**（llama 1.36 + indexd 1.26 + queryd 0.46 + GUI 0.13）；CPU 合计 ≈ **3.1–3.4 核 / 16 ≈ 20–21%**；系统总 CPU 35%，可用内存 37.4 GiB / 63.6 GiB；D: free 66.52 GB（14:48 起净耗为 0）。
- **索引 I/O**（12×5 s 采样）：写 mean 0.107 MB/s（max 0.163）≈385 MB/h；读 mean 1.789 MB/s（max 3.676）≈6.4 GB/h。
- **错误面**：轮转后新 `indexd.log` 4378 行 **WARN 0 / ERROR 0 / panic 0**；`indexd.log.1` 80277 行 WARN 17 / ERROR 2 / panic 0（全为 11-25 历史）。`personal-queryd.stderr.log` 84 行 4 warn 恒定；Windows Application Error/.NET Runtime 近 2 h 0 条；`/health` = ok。
- **日志轮转（KI-26-02 结案）**：06:41 UTC（14:41 CST）`indexd.log` → `indexd.log.1`（8.39 MB）。代码核实 `crates/ps-log/src/lib.rs:64` 文件上限 **8 MiB**、`:66` 保留 **4 份备份**（1 live + 4 backup ≈ 40 MiB/进程），与 `documents/audit/KNOWN_ISSUES.md:882-887` 一致；此前“无轮转/2 MiB”判断作废。遗留仅为观测脚本按单文件计数：轮转后 logstats 复位为 0/0，属测量断点，需累积读取 `.log` + `.log.1..4`。
- **CPU 采样方法学**：10 s `Get-Process` CPU delta 曾读到 0.00 s（相位间隙），但同期 1-min 平均 llama 240.9–264.4%。30 s 分箱实测 llama **12.7–16.0% 整机（约 2.0–2.6 核）**，indexd 1.9–8.1%。结论：llama 推理呈阶段性突发，短窗采样会误判；后续统一用 ≥30 s 窗口或性能计数器。
- **封面/字幕**：covers 2359 / captions 2359 / previews 24471（256 MB），与 heavy_done 26.7% 同比例 → 视频缩略图缺口来自 heavy 未跑完，非缺陷。
- **进程关系**：llama-server(PID 4004) 监听 127.0.0.1:54572，父进程 personal-indexd(21916)，生命周期绑定索引服务，符合设计。

## 16. 15:25–15:42 采样（满载查询压测 + 观测脚本修轮转计数）

- **吞吐**：15:25→15:30 +84（**16.8/min**），15:30→15:35 +88（**17.6/min**），15:35→15:41 +116（**≈20.0/min**）；heavy_done **10253**，heavy 25828 → 进度 **28.4%**（分母 36081），ETA ≈ 24 h（11-27 约 16:00 CST）。content_docs 101157（+114/min），heavy_in_flight=16，pending=0，parse_failures=0，xtract_errors_session=0，heavy_dropped_oldest=0。
- **CPU（30 s 分箱，heavy+llama 并发期）**：personal-indexd **0.82 核**，llama-server **2.45 核**，queryd/GUI/searchd ≈ 0 → 栈合计 **3.27 核 / 16（20.4%）**；系统总 CPU **30%**（Win32_PerfFormattedData_PerfOS_Processor），即栈占系统已用 CPU 约 68%，其余为本机其他应用。
- **内存**：indexd **1205–1233 MB**（2 s×6 锯齿，中位 ≈1210，与 15:00 持平；15:32 单点 1272 为锯齿上沿，非上移），llama 1052/1302，queryd 467/445，GUI 148/123，searchd 7/2 → 栈私有合计 ≈ **3.1 GB**；可用内存 **36.7 GiB / 63.6 GiB**；D: free **66.59 GiB**。
- **满载查询延迟（压力下前台可用性验证，CLI 端到端含进程启动）**：高跟鞋 28 ms，电脑 屏幕 15 ms，猫 17 ms；复测 14/14/14 ms。索引满载 + llama 2.45 核期间查询无劣化迹象。
- **重任务阶段 I/O**：indexd 读 **0.23 MB/s**、写 **0.16 MB/s**；llama-server 读/写 **0 MB/s**（模型常驻 RAM）→ 当前瓶颈是 **CPU 推理**，不是磁盘。
- **错误面**：indexd.log 7906 行 WARN 0 / ERROR 0 / panic 0；personal-indexd.stderr.log 今日 69880 行 **WARN 0 / ERROR 0 / panic 0**；queryd stderr 84 行 4 warn 恒定；ps doctor 仅 warn heavy-pending（预期）；ps lanes l2/clip/frames/asr(600s)/concepts 全 on；ps models **ready 6/6**；llama /health **HTTP 200**。
- **观测脚本修正**：新增 _tmp/scripts/logstats2.ps1，按 .log + .log.1..4 **累积**计数并输出 d_warn/d_err 增量；实测累积 indexd.log 89168 行（live 7906 + 备份 81262）WARN 17 / ERROR 2 / panic 0，**增量 0** → 旧脚本的“轮转后复位 0/0”测量断点已消除。
- **策略边界样例（非缺陷）**：12:32 photo decode declined by policy 于 Z:\...\OLDAV\Hola1014 - TRG-078\DVD1TRG-078A.jpg；实测该 JPEG 为 **504×17700** 长条扫描，高超过 crates/ps-media/src/photo.rs:35 的 PHOTO_DECODE_MAX_AXIS = 8192，按设计拒绝像素lane（仍有 L0 元数据）。今日仅 1 例。全局上限：24,000,000 px / 8192 轴 / 64 MiB JPEG。
- 15:36 root#2 hashes=6322c/0r（持续增长，KI-25-16 采样车道漏算仍成立）；generations object=10195 content=10112。

## 17. 15:40–15:53 采样（全天 CPU 无漂移、previews LRU 结案、磁盘构成）

- **吞吐**：15:35→15:40 +87（17.4/min），15:40→15:45 +90（18.0/min），15:45→15:50 **+92（18.4/min）**；`heavy_done` **10406 / 25675**（分母 36081，进度 **28.8%**），content_docs **102333**（+130/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，heavy_dropped_oldest=0。ETA ≈ 23.5 h → 11-27 约 15:20–15:40 CST。
- **全天 CPU 趋势复核（按 15-min 桶聚合 watch.csv 07:45–15:45）**：llama-server 均值稳定在 **2.52–2.69 核**（首桶 272.5%、末桶 268.6%），personal-indexd 均值 **0.56–0.68 核**；**无单调上行**。15:52 单点 282.5% 为 ±10% 正常振荡，非漂移。栈合计 **3.26 核 / 16（20.4%）**，系统总 CPU 30%。
- **资源（15:52，30 s 分箱）**：llama 2.68 核/WS 1053/Priv 1300 MB；indexd 0.59 核/1214/1212；queryd 0/467/445；GUI 0/148/123；searchd 0/7/2 → 栈私有合计 ≈ **3.09 GB**；可用内存 **37.4 GiB / 63.6 GiB**；D: free **66.57 GB**。
- **previews 条目下降结案（设计行为，非丢失）**：`crates/ps-engine/src/preview.rs:31-33` 定义 `PREVIEW_CACHE_BYTES = 256 MiB`、`PREVIEW_MAX_ENTRIES = 32768`、`PREVIEW_MAX_ENTRY_BYTES = 512 KiB`，为字节上限 LRU；封面域独立预算 `COVER_CACHE_BYTES = 128 MiB` / `COVER_MAX_ENTRIES = 65536`（KI-2026-11-25-17）。实测 `data/previews` = **24396 条目 / 256.0 MB**（顶满）、均值 10.7 KB，条目 24471→24396（−75）源于更大新条目换入；`data/covers` 2508 条目 / 15.2 MB 远未触顶，无驱逐。照片预览可按需重建，封面不被照片流量驱逐。
- **磁盘构成（15:53，data 共 47,110 文件 / 0.65 GB）**：content-index 155.5 MB、object-index 110.3 MB、engine-state 40.0 MB、textstore 31.1 MB、vectors.bin 15.4 MB、image-vectors.bin 15.5 MB、covers 15.2 MB、segments 3.5 MB、dup-plane 2.0 MB、concepts.sqlite 0.7 MB、captions 0.7 MB、logs 18.1 MB、previews 256.0 MB（可重建）→ **持久索引本体 ≈374 MB，可重建缓存 ≈271 MB**。D: 净耗 15:00 起为 0。
- **错误面**：累积日志（含轮转）indexd 90106 行 **WARN 17 / ERROR 2 / panic 0**（全为 11-25 历史），queryd 84 行 4 warn 恒定，daemon.log/queryd.log 无错 → **今日增量 0**。


## 18. 15:55–16:12 采样（内存小时级漂移发现 + stderr 增长定时复测）

- **吞吐**：15:55→16:00 +88（**17.6/min**），16:00→16:05 **+98（19.6/min）**，16:05→16:10 +90（**18.0/min**）；`heavy_done` **10770 / heavy 25311**（分母 36081，进度 **29.9%**），content_docs **103978**，heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，heavy_dropped_oldest=0。ETA ≈ 23.4 h → 11-27 约 15:30 CST。
- **内存小时级漂移（本轮关键新发现）**：按小时聚合 `personal-indexd` 私有内存：07h 1072.5 → 09h 1156.9 → 12h 1182.3 → 15h 1215.5 → 16h 1215.5 MB；**每小时最小值单调上行 1063 → 1211**，9 h 累计 **+143 MB ≈ +15.9 MB/h**。这修正了 §17 “锯齿中位持平、非上移”的判断：CPU 确实无漂移，但**私有内存存在缓慢单调增长**。按 ETA 再 23 h 预计 +370 MB（indexd ≈1.6 GB）。疑似 tantivy 写入器 segment/generation arena 回收不及时（generations 10555→10780 同期增长），需专项定位；暂列 KI 候选，未改代码。
- **stderr 无界增长（定时定量复测）**：`personal-indexd.stderr.log` 16:08:15 9,769,924 B → 16:11:15 9,814,736 B，+44,812 B/180 s = **14.9 KB/min ≈ 0.87 MB/h**；已 9.36 MiB，超 8 MiB 设计上限且无轮转备份。根因：`apps/ps-daemon/src/main.rs:33` 的 8 MiB 上限只在启动打开文件时检查；子进程 stdout 与 stderr 共用该文件，ps-log `tee_stdout` 把 tracing 行镜像到 stdout 落盘。内容无害（今日 0 ERROR），属 AGENTS.md “bounded temporary storage” 违规 → 建议 KI（低危）。
- **运行健康**：`ps doctor` = warn heavy-pending（预期）；`ps lanes` 全 on（l2/clip/frames/asr 600s/concepts）；`ps models` **ready 6/6**；llama-server PID 4004（父 21916）监听 **127.0.0.1:54572**，`/health` = **HTTP 200**；命令行确认 `Qwen3.5-0.8B-Q4_K_M + mmproj-Q8_0`、4 线程、ctx 8192、`-np 1`。
- **CPU 1-min（16:04–16:06）**：llama 262.7–289.2%，indexd 42.1–62.5% → 栈合计 **3.1–3.5 核 / 16（19–22%）**；16:03 llama 299.7% 为振荡上沿，非趋势。
- **缓存/磁盘**：previews 24,373 条目 / 256.0 MB（LRU 字节上限稳态），covers 2,578 / captions 2,578 随 heavy 同步增长；data 目录 content-index 155.8 / object-index 111.8 / logs 18.6 MB，索引本体未变。D: free **71.47 GB**（较 15:53 的 66.57 GB 增加约 4.9 GB，来自实例外清理，非本栈行为）。
- **错误面**：累积 indexd stderr 94,151 行 **WARN 17 / ERROR 2 / panic 0**（全为 11-25 历史，今日增量 0）；queryd stderr 84 行 4 warn 恒定（KI-26-01 image recall disabled）；daemon.log 44 行、queryd.log 80 行无错。


### 18.1 16:12–16:20 复核（WS/Priv 同步上行 + 段数基线）

- **吞吐**：16:10→16:15 +99（**19.8/min**），16:15→16:20 +91（**18.2/min**）；`heavy_done` **10960 / heavy 25121**（30.4%），content_docs 105202（+122/min），异常计数全 0；ETA ≈ 23.0 h → 11-27 约 15:20 CST。
- **内存口径修正**：watch.csv 实为 `(ts, name, cpu, ws, priv, disk_free)`；按小时聚合后 **WS 与 Priv 同步上行、差值 <1 MB**（07h 1072.5/1075.8 → 15h 1215.5/1215.5，最小值 1068→1209），9 h **+139 MB ≈ +15.5 MB/h** → 排除 mmap 页假象，判定为**真实堆增长**，KI 候选成立。
- **瞬时误判排除**：16:20 单点 indexd 1269.8/1267.5、llama 1106.4/1364.9 同时抬升；同期 1-min 序列 indexd WS 1211–1245、llama Priv 1049–1056 → 属采样相位（大 prefill 上下文分配），以 1-min 序列为准。
- **段数基线**：content-index **28** segments（180 文件，opstamp 433593）、object-index **14** segments（74 文件，opstamp 139447），merge ~7/min，段数稳定 → 堆增长更可能来自分配器保留/reader 缓存，索引结束后用 compaction 前后对比验证（仅观测）。


### 19 16:36-16:45 复核（速率口径纠正 + IO 探针）

- **吞吐**：16:25->16:30 原始 `heavy_done` 11056->11140，实际 **+84（16.8/min）**；此前“+180/36min”为读数错位，已纠正。16:20->25 +96（19.2）、16:30->35 +94（18.8）、16:35->40 +88（17.6）；`heavy_done` **11322 / heavy 24759**（**31.4%**），content_docs 107411，异常计数全 0。ETA 剩余 24759 @17.8/min ≈ **23.2 h** → 11-27 约 15:50 CST。
- **IO 探针（30 s，6 样本）**：indexd read **0.52 MB/s** avg（max 1.25）、write **0.12 MB/s**（max 0.18）；llama-server read **0 B/s**、write 0.5 KB/s（权重常驻内存映射）。→ 索引期磁盘不是瓶颈，瓶颈是 CPU 推理（llama 2.57 核）。
- **资源**：indexd WS/Priv 1216.3/1215.8 MB（锯齿带内）；栈私有合计约 3.1 GB；可用内存 **37.37 GiB / 63.6 GiB**；系统总 CPU **27.3%**；D: free **66.50 GB**。
- **磁盘口径纠正**：watch.csv 全天 66.98→66.50 GB（-0.48 GB/9 h，与 data 0.66 GB 增长一致）；§18 中“71.47 GB、实例外清理 +4.9 GB”为读数错源，撤回。
- **日志**：indexd.log 最新 08:40Z（16:40 CST），近 3000 行 **0 WARN / 0 ERROR**；累积 17 WARN/2 ERROR 全为 11-25 历史。stderr 16:11 9,814,736 B → 16:41 10,314,031 B（**+16.4 KB/min ≈ 0.94 MB/h**），持续越过 8 MiB 且无轮转（KI 候选 B 成立）。
- **健康**：lanes 全 on；models **6/6 READY**（asr 已装载）；实例 uptime 9.55 h，无重启/无崩溃。

- **16:40->16:45 续测**：`heavy_done` 11322->11404（**+82，16.4/min**），四窗区间 16.4-19.2/min；进度 **11404/36081 = 31.6%**；content_docs 108074（+133/min）；异常计数 0。
- **产出核验**：covers/captions 2578（16:15）→ **2728**（16:47），约 4.7/min，占 heavy 完成量约 25%，封面/caption 管道正常。
- **stderr**：10,314,031 B（16:41）→ 10,400,202 B（16:47），**14.2 KB/min ≈ 0.82 MB/h**，与前窗一致；仍属 KI 候选 B（越过 8 MiB 无轮转），内容无错误。
- **瞬时资源**：indexd 1213/1211 MB、llama 1053/1300 MB、GUI 148/123 MB、queryd 467/446 MB；previews 24,319 条目/256.0 MB（LRU 顶满稳态）。实例无重启。

- **16:45->17:00 续测**：+92/+88/+91（18.4/17.6/18.2 per min），`heavy_done` **11675 / 24406**（**32.4%**），content_docs 109593；异常计数 0；ETA 约 23.0 h → 11-27 约 16:00 CST。
- **内存斜率细化**：15:00–15:50 priv floor **1201**（avg 1214.8）→ 16:00–16:50 floor **1208**（avg 1218.0）→ 16:48–16:53 floor 1216。本小时仅 +7 MB，低于前 9 h 的 +15.5 MB/h → 增长仍在但**斜率可能减速**，继续逐小时验证。
- **stderr**：11 分钟 +177 KB（**≈0.95 MB/h**），今日 WARN/ERROR 增量仍为 0。

- **17:00->17:10**：两窗各 **+88（17.6/min）**，`heavy_done` **11851 / 24230**（**32.8%**），content_docs 110700；异常计数 0；ETA 约 23.0 h → 11-27 约 16:15 CST。
- **stderr**：12.8 分钟 +198 KB（**≈0.89 MB/h**）；17:06 采样 d_warn=0、d_err=0。indexd 单点 1222/1222 MB（带内上沿）。
- **常驻汇总**：新增只读 `_tmp/scripts/hourly-rollup.ps1`（PID 30900，15 min），输出 `_tmp/monitor/hourly.md`；首块报告 60 min 速率 18.1/min、indexd cpu 60.5%、llama 264.9%、日志零增量。

## 20. 17:10-17:22 检查点（内存斜率减速确认 + 推理进程零漂移）

- **吞吐**：17:10:32 `heavy_done` 11851 → 17:15:33 **11944（+93，18.5/min）** → 17:21 **12045（+101，18.3/min）**；`heavy_done` **12045 / heavy 24036**（分母 36081，进度 **33.4%**），content_docs **111787**，heavy_in_flight=16，heavy_saturated=false，pending=0，parse_failures=0，extract_errors_session=0，heavy_dropped_oldest=0，census_settled=true。近 8 个 5-min 窗口区间 **16.4–19.6/min**，均值 18.4。ETA 剩余 24036 @18.4/min ≈ **21.8 h** → 11-27 约 15:15 CST。
- **内存斜率（10-min 分箱，14:00–17:20，本节关键更新）**：priv floor **1191 → 1217**（3.3 h，**+26 MB ≈ +7.8 MB/h**）。分段：14:00–15:20 **+14 MB/80 min（10.5 MB/h）**，15:20–17:20 **+12 MB/120 min（6.0 MB/h）** → **减速确认，但未平台化**，仍是单调缓慢上行；avg 1204 → 1233，峰值 1246 → 1304，提交期尖峰幅度同步增大（与 `save metas`/merge 提交同相位）。按 6 MB/h 外推，剩余 22 h 再 +130 MB（indexd 约 1.35 GB），不构成 OOM 风险，但违反“bounded RAM”预期，需索引结束后 compaction 前后 RSS 对比验证归属（分配器保留 vs reader 缓存）。
- **尖峰相位辨析**：17:04（1282/1304）、17:11（1252/1252）、17:15（1250/1249）、17:18（1291/1300）均为每 ~10 min 重复的提交尖峰，非基线；floor 逐箱只上移 2–5 MB。基准仍以 floor 为准。
- **llama-server 零漂移**：近 25 个 1-min 样本 WS **1052–1057**（range 5 MB）、Priv **1298–1303**（range 5 MB）、CPU **232.3–300.0%**（2.3–3.0 核），无增长趋势、无泄漏；与 indexd 的提交尖峰不同步，说明两进程内存行为独立。
- **运行健康**：`/health` = **HTTP 200**，`127.0.0.1:54572` 由 PID 4004 监听（父 indexd 21916）；indexd 21916 与三个监控进程（3460/42396/30900）全部存活；实例 uptime **10.2 h**，07:06:36 启动后**无重启、无崩溃**。
- **错误面今天增量仍为 0**：17:16 窗口 indexd.log 104,038 行 **WARN 17 / ERROR 0 / panic 0 / rotated 1**，`d_warn=0 d_err=0`；stderr 10.39 MiB（0.89 MB/h 持续越过 8 MiB 上限，KI 候选 B 未变）；单窗 +774 行（2.6 行/s）为正常 INFO 审计流。queryd stderr 84 行 4 warn 恒定（KI-26-01），daemon.log 44 行 / queryd.log 80 行无错。
- **资源快照（17:18）**：indexd 1291/1300（尖峰相位）、llama 1053/1301、GUI 148/123、queryd 467/446、searchd 7/2 MB；D: free **66.46 GB**（全天 66.98→66.46，-0.52 GB/10 h，与 data 0.66 GB 增长吻合）。

## 21. 17:35-17:50 检查点（推理吞吐探针 `/slots` + 段合并实证）

- **吞吐**：17:25:34 12,122 → 17:30:35 **12,218（+96，19.1/min）** → 17:35:35 **12,316（+98，19.5/min）** → 17:40:36 **12,409（+93，18.5/min）** → 17:45:36 **12,501（+92，18.4/min）**；进度 **12,501/36,081 = 34.6%**，content_docs 114,822，heavy_in_flight=16，pending=0，异常计数全 0。剩余 23,580 @18.7/min ≈ **21.0 h** → 11-27 约 14:45 CST。
- **`/slots` 探针（新增能力，重要）**：`GET 127.0.0.1:54572/slots` 返回 `id_task`、`n_prompt_tokens`、`is_processing`、`max_tokens=48`、`n_predict=48`、`temperature=0`。**5 s 粒度 8 样本验证**：处理中 `id_task` 每次 +51/+101，空闲时 **增量为 0** → `id_task` 是 **token 级解码计数，不是请求计数**（若按请求理解会得到 936/min 的错误结论）。4 分钟窗口 589,606 → 593,350 = **+3,744 token / 240 s = 15.6 tok/s**（突发段 20 tok/s）。与 heavy 18/min × 48 token/项 ≈ 864 tok/min（14.4 tok/s）吻合，推导 **单图 caption wall ≈ 3.2 s**，与审计基线 3.15–3.80 s 一致。
- **caption prompt 形态**：`n_prompt_tokens` 分布 **181–228**（图像 token 已压缩）；偶见 `n_prompt_tokens=4` 的极短请求（疑似探活/预热），仅 ~50 token 增量，不影响吞吐，列为观测项而非缺陷。
- **段合并实证（解释内存/磁盘行为）**：stderr 09:44Z 两行 `lexical segment governance merged` 显示 **object_segments 16→8**（object_merges=3）、**content_segments 18→17**（content_merges=2），间隔 10 s；对应 content-index 磁盘 **155.8→153.3 MB**（merge 回收空间），object-index 111.8→112.8 MB。→ 早前 “28/14 段” 是峰值快照，段数并未单调膨胀；merge 回收正常。
- **内存**：17:42 单点 indexd 1287/1302 属 10-min 周期提交尖峰；17:43/17:45 回到 1221/1219、1290/1290；floor 仍未抬升（§20 的 +6 MB/h 结论有效）。llama-server 累计 CPU 100,858 s / 10.2 h = **2.75 核均值**，WS 1055 / Priv 1301 MB，无漂移。
- **产出**：covers = captions = **2,893**（16:47 的 2,728 → +165/41 min ≈ 4.0/min，约占 heavy 完成量 22%）；previews 24,237 文件 / **256.0 MB**（LRU 字节上限顶满，条目数随淘汰轻微波动，符合设计）。
- **磁盘/日志**：D: free **66.43 GB**（近 40 min −0.01 GB）；`indexd.log` 2.8 MB + `indexd.log.1` 8.0 MB（轮转正常）对比 `personal-indexd.stderr.log` **10.8 MB 且无 `.1` 备份** → KI 候选 B 证据链完整；indexd.log 尾 800 行无 ERROR/WARN/panic。

## 22. 17:50-18:02 检查点（系统级压力 + uptime 校验）

- **吞吐**：17:50:37 12,590 → 17:55:37 **12,678（+88，17.6/min）** → 18:00:38 **12,772（+94，18.7/min）**；进度 **12,772/36,081 = 35.4%**，content_docs 115,993，heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。剩余 23,309 @18.1/min ≈ **21.5 h** → 11-27 约 15:30 CST（随吞吐波动在 14:45–15:30 区间）。
- **系统级压力**：总 CPU **27.9 / 24.4 / 27.2%**（3×2 s 采样），可用 RAM **36.4 GiB / 63.6 GiB**；栈内 indexd ≈0.6 核 + llama ≈2.75 核，GUI/queryd 0% → 合计约 **3.3 核 / 16（21%）**，机器余量充足，无资源争抢。
- **运行健康**：`ps status` uptime_ms=**39,337,700（10.93 h）**，与 07:06:36 启动吻合，**无重启**；`ps doctor` 仅 `warn heavy-pending`（预期）；`ps roots` 2 个均 enabled。
- **资源**：indexd 1226/1224 MB（带内）、llama 1055/1301 MB（零漂移）、D: free 66.43 GB（全天 −0.55 GB，与索引增长一致）。错误面今日增量仍为 0。

## 23. 18:02-18:25 检查点（稳态延续 + 内存上沿刷新判定为瞬峰）

- **吞吐**：18:00:38 12,772 → 18:05:38 **12,860（+88，17.5/min）** → 18:10:39 **12,954（+94，18.7/min）** → 18:15:40 **13,045（+91，18.1/min）** → 18:20:40 **13,132（+87，17.3/min）**；进度 **13,132/36,081 = 36.4%**，content_docs 118,506，in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。五窗均值 17.9/min → ETA ≈ **21.4 h** → 11-27 约 15:45 CST。
- **内存上沿刷新判定**：18:04 瞬时读点出现 **WS 1334 / Priv 1336 MB**（此前观测上限 1304），但同一分钟 watch 采样为 1260/1259，17:55 为 1240/1238，18:05 1254/1255，18:20 1225/1224 → 判定为**提交期瞬峰**（周期约 9–10 min），**floor 仍 1217–1220 MB**，§20 的 +6 MB/h 斜率结论不变。索引结束后必须以 compaction 前后对比确认上沿是否回收。
- **CPU 均值（全生命周期）**：llama-server 106,430 s / 11.3 h = **2.62 核**；indexd 24,651 s / 11.3 h = **0.61 核**；合计 3.23 核 / 16 ≈ 20%，与 §22 系统级 24–28% 一致。
- **日志**：stderr 40 min 内 111,221 → 113,614 行（约 60 行/min，对应 **0.85 MB/h**），今日 WARN 17 / ERROR 0 / panic 0 未变；`indexd.log` 轮转正常。
- **磁盘**：D: free **66.41 GB**（23 min −0.02 GB），按此速率全天约 −0.6 GB，符合索引增长。

## 24. 18:25-18:47 检查点（小时聚合交叉核对 + stderr 阈值跟踪）

- **吞吐**：18:20:40 13,132 → 18:30:41 **13,315（+183/10 min，18.3/min）** → 18:35:42 **13,403（+88，17.5/min）** → 18:40:42 **13,494（+91，18.2/min）** → 18:45:43 **13,582（+88，17.5/min）**；进度 **13,582/36,081 = 37.7%**，content_docs 121,132，in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。ETA 剩余 22,499 @17.9/min ≈ **20.9 h** → 11-27 约 15:35 CST。
- **hourly-rollup（18:18，60 min 窗口）交叉核对**：+1,009 = **18.3/min**；indexd cpu_avg 63.3%，priv_min **1,216** / max 1,302；llama cpu_avg **261.2%**，priv 1,295–1,303；GUI 0% / 123 MB；queryd 0% / 446 MB；**d_warn=0 d_err=0**。与逐分钟采样完全一致，说明 1-min 与 60-min 两个口径无系统性偏差。
- **stderr 阈值跟踪**：11.34 MiB（18:18）→ **11.62 MiB（18:36）**，约 **0.93 MB/h**；行数 113,614（18:16）→ 118,294（18:46，indexd.log）。今日 WARN 17 / ERROR 0 / panic 0 未变。**升级阈值**：超 20 MiB 或出现任何 ERROR 即上报。
- **产出**：covers = captions = **3,157**（17:43 的 2,893 → +264/58 min ≈ 4.6/min，占同期 heavy 完成量约 **27%**）；previews 24,129 文件 / 256.0 MB（LRU 稳态，条目数在 24.1–24.4k 间随淘汰波动）。
- **资源**：18:46 单点 indexd 1,236/1,234 MB（带内）、llama 1,054/1,300 MB（零漂移）；全生命周期均值 llama **2.61 核** / indexd **0.61 核**（uptime 11.67 h）；D: free 66.40 GB。


## 25. 18:47-18:51 检查点（速率回升 + 内存带上沿 + 监控进程健康）

- **吞吐**：18:45:43 13,582 -> 18:50:29 **13,672（+90/4.8 min，18.9/min）**；进度 **13,672/36,081 = 37.9%**，content_docs 121,611（+479/4.8 min ≈ 100/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0，heavy_saturated=false。ETA 剩余 22,409 @18.5/min ≈ **20.2 h** -> 11-27 约 15:00 CST。
- **CPU 实时**：67 s 窗口内 llama-server +169 s = **2.52 核**，indexd +43 s = **0.64 核**，与全生命周期均值（2.61 / 0.61）一致；系统总 CPU 两采样 **33.4% / 28.5%**，剩余余量充足。
- **内存**：indexd 单点 1,259/1,257 MB（处于 10-min 提交周期带的**上沿**，floor 未变），llama 1,056/1,303 MB（零漂移）。hourly-rollup 18:48 60-min 窗口：indexd cpu_avg 64.9%、priv_min **1,216** / avg 1,230 / max 1,272；llama cpu_avg 259.9%、priv 1,295-1,303。
- **错误面**：今日增量 WARN 0 / ERROR 0 / panic 0（累积 WARN 17 为 11-25 历史）；queryd stderr 84 行 4 warn 恒定；daemon.log 44 行、queryd.log 80 行无错。
- **stderr 跟踪**：18:48 **11.80 MiB**（11.62 @18:36 -> 0.93 MB/h 稳定），仍无 `.1` 轮转备份；未达 20 MiB 升级阈值。
- **磁盘**：D: free **66.41 GB**（18:50），较 18:47 的 66.40 GB 无变化。
- **监控进程**：watch(3460) / logstats3(42396) / hourly-rollup(30900) 全部存活，产出新鲜（watch.csv 至 18:48:43，hourly.md 至 18:48:29）。


## 26. 18:51-19:05 检查点（吞吐 18.8/min + 产物幂等验证 + 段数振荡修正）

- **吞吐**：18:50:29 13,672 -> 18:58:20 **13,819（+147/7.85 min，18.7/min）** -> 19:04:39 **13,939（+120/6.32 min，19.0/min）**；两点合计 **+267/14.2 min = 18.8/min**。进度 **13,939/36,081 = 38.6%**，content_docs 123,685（14.2 min +2,074 ≈ 146/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。ETA 剩余 22,142 @18.8/min ≈ **19.6 h** -> 11-27 约 14:40 CST。
- **CPU**：19:04:39 窗口内 llama +984 s / 379 s = **2.60 核**，indexd +248 s = **0.65 核**；watch 单点 19:03:45 llama 266.6% / indexd 57.8%，19:04:45 264.8% / 62.0%。系统总 CPU 两采样 **28.9% / 45.5%**（后者落在 merge 提交相位）。全生命周期均值（2.61 / 0.61）继续成立。
- **内存**：indexd 19:04:39 **1,226/1,224 MB**（带内），19:04:45 watch 采样 **1,247/1,245 MB** 为提交尖峰；floor 保持 1,216-1,220 MB 未抬升。llama **1,052/1,299 MB**，零漂移（近 3 h range 5 MB）。
- **产物幂等验证**：`data/covers` 与 `data/captions` 各 **3,200 文件，数量完全相等**（covers 19.28 MB / captions 0.86 MB）-> 每个被 L2 分析的图片/视频恰好一份封面与一份 caption，未出现重复写入。captions/covers 覆盖率 = 3,200 / 13,939 heavy 完成 = **23.0%**，与"仅图片+视频进入 L2、文档类不走 caption"的预期一致。
- **数据目录（19:04）**：content-index **174.4 MB**、object-index 118.0 MB、engine-state 40.0 MB、textstore 31.7 MB、segments 11,241 文件 / 4.29 MB、previews 24,116 文件 / 256.0 MB（LRU 字节上限顶满）。数据目录合计约 669 MB。
- **段数口径修正**：indexd.log 尾 1,500 行中 `lexical segment governance` 出现 8 次，object_segments 在 **8-15**、content_segments 在 **17-21** 间振荡，同时出现 126 次 `End merge`。结论修正：段数**随 merge 周期振荡属正常**，此前"段数稳定在低位"的表述不准确；衡量指标应看 merge 后收敛值与磁盘回收，而非单点段数。
- **日志与错误面**：尾 1,500 行**无 ERROR/WARN/panic**；INFO 流以 tantivy 提交为主（598 次 `save metas`、599 次 GC、126 次 `End merge`），对应约 150 次提交周期，符合 KI-26-04 记录的 66/min 频率。今日增量 WARN 0 / ERROR 0。
- **stderr 跟踪**：12,655,308 B = **12.07 MiB**（11.87 MiB @18:51 -> +108 KB/6.4 min ≈ **1.01 MB/h**），仍无 `.1` 备份；远低于 20 MiB 升级阈值。
- **磁盘**：D: free **66.41 GB**（18:50 -> 19:05 无变化）。
- **观测缺口（记录，不改代码）**：`engine-state` 为 redb 单文件，为免写入者争锁未做并发只读探测；INFO 日志不含 heavy 路由字段，因此**heavy 剩余任务的类型构成（图片/视频/文档）当前不可实时读取**。需在索引结束后做离线统计，或将路由计数加到 status 输出。


## 27. 19:05-19:14 检查点（吞吐 17.8/min + llama 15 tok/s + health 探活）

- **吞吐**：19:04:39 13,939 -> 19:14:16 **14,110（+171/9.62 min，17.8/min）**；自 18:50 起累计 **+438/23.8 min = 18.4/min**。进度 **14,110/36,081 = 39.1%**，content_docs 124,897（+1,212/9.6 min ≈ 126/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0，heavy_saturated=false。ETA 剩余 21,971 @18.4/min ≈ **19.9 h** -> 11-27 约 14:55-15:20 CST。
- **CPU**：llama +1,495 s / 577 s = **2.59 核**，indexd +365 s = **0.63 核**；watch 单点 19:13:46 255.7% / 64.5%，19:14:46 259.5% / 62.1%。三者（实时窗口、watch 单点、全生命周期均值 2.61/0.61）互相吻合。
- **内存**：indexd **1,231/1,228 MB**（19:14，带内）；watch 19:13:46 1,229/1,227、19:14:46 1,230/1,227，floor 未抬升。llama **1,055/1,301 MB**，13 h 累计无漂移。
- **llama 探活**：`/health` = **ok**；`/slots` 30 s 窗口 id_task 671,943 -> 672,394 = **15.0 tok/s**，与 heavy 18/min × 48 token ≈ 14.4 tok/s 相符 -> **单图 caption wall 仍约 3.2 s**，解码速率 13 h 未退化。当前请求 `n_prompt_tokens=240`（略高于早前 181-228，提示词模板已含更完整指令，属设置可配项）。
- **stderr 跟踪**：12,806,048 B = **12.21 MiB**（12.07 MiB @19:05 -> +151 KB/10.5 min ≈ **0.86 MB/h**）。无 `.1` 备份，未达 20 MiB 阈值。
- **磁盘**：D: free **66.40 GB**（19:05 -> 19:14 -0.01 GB）。
- **错误面**：今日增量 WARN 0 / ERROR 0 / panic 0 不变；实例 uptime 12.1 h，无重启、无崩溃。


## 28. 19:14-19:25 检查点（吞吐回落 16.5/min + 内存 floor 斜率三段减速）

- **吞吐**：19:14:16 14,110 -> 19:25:18 **14,292（+182/11.0 min，16.5/min）**，为本时段最低窗。进度 **14,292/36,081 = 39.6%**，content_docs 126,004（+1,107/11 min ≈ 100/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。**全生命周期均值**（07:06:36 启动，12.32 h）= 14,292/739 min = **19.3/min**；近期窗口 16.5-19.0/min。ETA 按 18.9/min ≈ **19.2 h** -> 11-27 约 14:40 CST；按当前 16.5/min 则约 **22.0 h** -> 11-27 约 17:30 CST。给出区间 14:40-17:30。
- **CPU**：llama +1,632 s / 662 s = **2.47 核**，indexd +394 s = **0.60 核**；与吞吐回落一致（caption 数与解码量同步下降），非异常。系统余量仍充足。
- **内存 floor 分箱（10-min bins, 17:15-19:25）**：min 序列 1,217 (17:20) -> 1,217 (18:00) -> 1,219 (18:20) -> 1,222 (18:50) -> 1,224 (19:10) -> 1,224 (19:20)。**17:20-19:10 共 +7 MB / 1.83 h = +3.8 MB/h**。三段斜率：14:00-15:20 **10.5 MB/h** -> 15:20-17:20 **6.0 MB/h** -> 17:20-19:10 **3.8 MB/h**，**单调减速**，但尚未完全平台化。avg 稳定在 1,224-1,238，max 峰值 1,296（18:50 bin）仍属提交尖峰。按 3.8 MB/h 估算剩余 20 h 仅 +76 MB，结论从"需警惕"下调为"低风险，待 compaction 复核"。
- **stderr 跟踪**：12,978,623 B = **12.38 MiB**（12.21 MiB @19:14 -> +173 KB/11.4 min ≈ **0.89 MB/h**），速率平稳。
- **进程健康**：indexd 1,232/1,230 MB（带内），llama 1,053/1,300 MB（零漂移），GUI **148/123 MB**，queryd **467/446 MB**（均与 07:06 启动值一致，13 h 无增长）。
- **磁盘**：D: free **66.39 GB**（19:14 -> 19:25 -0.01 GB）。
- **错误面**：今日增量 WARN 0 / ERROR 0 / panic 0 不变；无 restart、无 crash。


## 29. 19:25-19:36 检查点（进度突破 40% + 60-min 窗口交叉核对）

- **吞吐**：19:25:18 14,292 -> 19:36:25 **14,466（+174/11.1 min，15.7/min）**。进度 **14,466/36,081 = 40.1%**，content_docs 127,247（+1,243/11.1 min ≈ 112/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0，census_settled=true，sample/heavy backfill 均 done。offset 口径一致（14,466 + 21,615 = 36,081）。
- **速率趋势**：近 3 窗 16.5 / 15.7 / 18.9-19.0/min，60-min 聚合 61.2% CPU 对应 **18.0/min**，说明分钟级波动存在但小时级稳定；全生命周期均值 **19.3/min**（12.5 h）。ETA 区间：按均值 ≈ **18.7 h** -> 11-27 约 14:20 CST；按当前 15.7/min ≈ 22.9 h -> 约 18:30 CST。
- **CPU**：llama +1,702 s / 667 s = **2.55 核**，indexd +363 s = **0.54 核**；hourly-rollup（19:33，60 min）llama cpu_avg **257.2%**、indexd **61.2%**，两者一致。
- **内存**：hourly 窗口 indexd priv_min **1,218** / avg 1,233 / max **1,327**（刷新观测峰值，仍属提交尖峰）；单点 19:36 indexd **1,248/1,246 MB**（带上沿）、llama 1,054/1,301 MB。floor 结论（+3.8 MB/h，减速）不变。
- **stderr 跟踪**：13,137,371 B = **12.53 MiB**（12.38 MiB @19:25 -> +159 KB/11.5 min ≈ **0.83 MB/h**）。
- **磁盘**：D: free **66.38 GB**（19:25 -> 19:36 -0.01 GB），全天累计 -0.60 GB。
- **错误面**：hourly-rollup 19:33 窗口 `d_warn=0 d_err=0`；累积 WARN 17 / ERROR 0 / panic 0（全为 11-25 历史）。GUI 148/123 MB、queryd 467/446 MB 13 h 无增长。


## 30. 19:36-19:47 检查点（速率回归 17.0/min，40.6%）

- **吞吐**：19:36:25 14,466 -> 19:47:31 **14,655（+189/11.1 min，17.0/min）**。进度 **14,655/36,081 = 40.6%**，content_docs 128,417（+1,170/11.1 min ≈ 105/min），heavy_in_flight=16，pending=0，parse_failures=0，extract_errors_session=0，dropped_oldest=0。
- **速率稳定性**：近 4 窗 15.7 / 17.0 / 18.0（60-min） / 19.0，标准差约 ±1.6/min；全生命周期 19.3/min。结论：**波动来自 caption 批次与 merge 相位，不构成趋势性下降**。ETA 按 18.9/min ≈ **18.9 h** -> 11-27 约 14:40 CST。
- **CPU**：llama +1,713 s / 666 s = **2.57 核**，indexd +414 s = **0.62 核**（回到均值附近，与吞吐回升一致）。
- **内存**：indexd **1,231/1,229 MB**（带内中位），llama **1,054/1,300 MB**（零漂移）。floor 趋势仍是 +3.8 MB/h 减速。
- **stderr 跟踪**：13,311,188 B = **12.69 MiB**（12.53 MiB @19:36 -> +174 KB/11.5 min ≈ **0.88 MB/h**）。
- **日志/错误**：logstats3 最新窗口 daemon.log 44 行 / queryd.log 80 行，`d_warn=0 d_err=0`；累积 WARN 17 / ERROR 0 / panic 0 未变。
- **磁盘**：D: free **66.37 GB**（19:36 -> 19:47 -0.01 GB）。


## 31. 全周期资源占用汇总（07:42–20:07，738 样本/进程，12.4 h）

采样来源 `_tmp\monitor\watch.csv`（60 s 周期，列 ts,proc,cpu_pct,ws_mb,priv_mb,free_d_gb），5 个进程各 738 样本。

### 31.1 进程级 CPU / 内存（全周期）

| 进程 | CPU avg | CPU p50 | CPU max | WS avg | WS min–max | Priv avg | Priv min–max |
|---|---|---|---|---|---|---|---|
| personal-indexd | 61.3% | 60.2% | 119.1% | 1,192.8 MB | 1,063–1,348 MB | 1,193.6 MB | 1,068–1,348 MB |
| llama-server | 260.0% | 261.0% | 324.5% | 1,053.1 MB | 1,048–1,057 MB | 1,299.7 MB | 1,295–1,304 MB |
| OmniRepere (GUI) | 0.1% | 0.0% | 10.0% | 146.8 MB | 93–169 MB | 122.2 MB | 85–140 MB |
| personal-queryd | 0.0% | 0.0% | 4.0% | 455.4 MB | 404–637 MB | 437.4 MB | 395–611 MB |
| personal-searchd | 0.0% | 0.0% | 0.1% | 7.0 MB | 7.0–7.0 MB | 2.0 MB | 2.0–2.0 MB |

### 31.2 系统级推算

- 逻辑核数 16；indexd 0.61 核 + llama 2.60 核 = **3.21 核 / 16 = 20.1%**，其余进程可忽略。
- 最近读数（20:07 实测）：indexd 1,247.7/1,243.6 MB，llama 1,051.6/1,298.6 MB，GUI 169.4/146.5 MB，queryd 467.3/446.1 MB。
- 物理内存 **63.58 GB，可用 33.27 GB**；D: free **66.31 GB**（较 19:50 的 66.36 回升，merge 临时文件已自回收）。
- 启动 07:06:33–07:06:37，至今 **13.0 h 无重启、无崩溃**。

### 31.3 按小时分箱（indexd priv floor 与平均 CPU）

```
hour  n   idx_min     idx_avg   idx_max   idx_cpu | llama_priv_min  llama_cpu
07   18   1,068      1,075.8    1,093     42.4%   | 1,296           256.9%
08   59   1,083      1,130.9    1,209     62.3%   | 1,295           256.4%
09   60   1,139      1,156.5    1,273     62.3%   | 1,295           262.5%
10   60   1,151      1,169.2    1,233     63.2%   | 1,296           260.2%
11   60   1,163      1,175.5    1,266     60.8%   | 1,295           260.9%
12   60   1,170      1,182.7    1,276     61.0%   | 1,297           263.2%
13   53   1,179      1,199.5    1,276     61.4%   | 1,296           253.7%
14   60   1,190      1,204.9    1,276     61.8%   | 1,297           265.4%
15   60   1,201      1,215.5    1,264     61.3%   | 1,298           257.7%
16   60   1,208      1,219.7    1,271     60.0%   | 1,295           265.7%
17   60   1,215      1,227.5    1,304     63.2%   | 1,295           259.9%
18   60   1,217      1,232.4    1,296     64.6%   | 1,295           259.9%
19   60   1,222      1,236.9    1,348     60.2%   | 1,295           256.2%
20    8   1,233      1,248.4    1,287     56.8%   | 1,297           247.1%   ← 不完整小时(20:00–20:07)
```

### 31.4 结论（三条）

1. **llama-server 零漂移**：13 h 内 WS 仅在 1,048–1,057 MB（±4.5 MB）、Priv 1,295–1,304 MB（±5 MB）波动，CPU 稳定 2.6 核。权重常驻、无泄漏，符合 Q4_K_M + mmproj Q8 配置。
2. **indexd 内存缓慢上行但持续减速**：floor 每小时 +11 → +7 → +7 → +2 → +5 MB；10-min 分箱斜率 10.5 → 6.0 → 3.8 MB/h，近 2 h 约 5.5 MB/h，最近 40 min 持平（1,226/1,226/1,233/1,233）。avg 稳定 1,232–1,248，max 1,348 为每 9–10 min 一次提交尖峰。判定低风险，待索引结束 compaction 后复核。
3. **前台与常驻进程资源极小**：GUI 平均 0.1% CPU / 122 MB Priv（峰值单点 10%/146 MB 属用户交互瞬峰），queryd 0% / 437 MB，searchd 2 MB。整机占用约 20%，仍有 33 GB 可用 RAM。

### 31.5 当前索引进度与 ETA

- 20:07 状态：heavy_done **14,997 / 21,084**，合计 **14,997/36,081 = 41.6%**；content_docs 130,552；pending 0，heavy_in_flight 16，parse_failures 0，extract_errors_session 0，dropped_oldest 0。
- 近 30 min 窗口速率 17.0–17.5/min，全生命周期均值 19.3/min。
- ETA（21,084 剩余 @18/min）≈ **19.5 h → 11-27 约 15:30 CST**；按 17.0/min 则约 20.7 h → 16:30 CST。

### 31.6 本轮新增问题（已记入问题清单）

- 新增 A：indexd priv floor 单调上行，三段斜率 10.5/6.0/3.8 MB/h，尚未完全平台化（待 compaction 验证）。
- 新增 B：`personal-indexd.stderr.log` 已达 13.00 MiB，越过 8 MiB 阈值仍未轮转（根因 `apps/ps-daemon/src/main.rs:33 CHILD_STDERR_MAX_BYTES` 仅在启动时截断）。
- 新增 C：打包冗余，`models\vlm\bin` 内整套 llama.cpp 工具（59.3 MB）与 `runtime\llama`（43.2 MB）重复，发布前可裁剪。
- 观测缺口：heavy defer 无计数器；INFO 日志不含 heavy 路由字段，剩余 heavy 的类型构成不可实时读取。


## 32. 20:07-20:22 检查点（吞吐 15.6/min，用户开始交互 GUI）

- **吞吐**：20:07:52 heavy_done 14,997 -> 20:22:40 **15,228（+231/14.8 min，15.6/min）**。进度 **15,228/36,071 = 42.2%**，content_docs 131,952（+1,400/14.8 min ≈ 95/min），pending 0，heavy_in_flight 16，parse_failures 0，extract_errors_session 0，dropped_oldest 0。
- **队列口径变化**：heavy 总量 21,084 -> **20,843（-241）**，而 heavy_done 仅 +231，差 **10 条**从 heavy 队列移除但未计入 done。推断为离线/删除/重复合并导致的条目剔除，需后续窗口观察是否持续；若持续需查 heavy 剔除路径是否应计入统计。
- **CPU**：llama 累计 +1,774 s / 888 s = **2.00 核**（低于全周期 2.67 核），indexd +443 s = **0.50 核**。同期 watch.csv 16 个 60 s 瞬时采样平均 llama 259.5% / indexd 60.2%，高于累计差分 -> **瞬时采样落在 caption 活跃相位，会高估窗口均值；累计 CPU 差分是权威口径**。全周期累计：llama 124,475 s / 46,600 s = 2.67 核，indexd 28,950 s = 0.62 核。
- **内存**：indexd 1,258.4/1,254.4 MB（窗口 avg 1,253.6，max 1,340 提交尖峰）；10-min floor 1,233 (19:50/20:00) -> 1,237 (20:10) -> **1,240 (20:20)**，近 1 h 约 +7 MB/h，仍在减速带内但未平台化。llama 1,050.8/1,297.7 MB（窗口 priv max 1,304，零漂移）。
- **用户交互信号（新增观测）**：本窗口 GUI CPU 7.0%（全周期 avg 0.1%）、WS 194.4 MB、Priv 163.2 MB（max **176**，刷新全周期峰值 140）；queryd CPU 2.7%、WS 493.6 MB、Priv 458.6 MB（max 467）。说明用户已开始操作前端，但 **indexd 吞吐与 llama CPU 未受挤压**（15.6/min 仍在波动带内），前台优先级设计初步有效。
- **stderr**：13.198 MiB（13.04 @20:11 -> +0.158 MB/11 min ≈ **0.86 MB/h**）。
- **磁盘**：D: free **66.46 GB**（20:11 66.47 -> 持平回升，merge 临时文件已回收）。
- **错误面**：parse_failures 0、extract_errors_session 0、dropped_oldest 0；logstats3 最新窗口（20:07）daemon/queryd 均 `d_warn=0 d_err=0`；无重启、无 panic。
- **健康**：进程均存活（indexd/llama/GUI/queryd），监控脚本 3460/42396/30900 存活。


## 33. P0 发现：查询侧 CLIP 文本塔 100% panic（KI-26-05 / KI-2026-11-26-01）

**现象**：用户开始前端查询后，`personal-queryd.stderr.log` 中出现成对重复的错误块，截至 20:25 已累计 **109 块**：

```
thread 'ps-exec-model-0' (12644) panicked at ...ort-2.0.0-rc.13\src\session\output.rs:192:41:
no output named `text_embeds`
warn: image vector plane deadline: timeout: lexical query exceeded 2000ms deadline
```

首次出现位置紧跟 11-25T23:06:37Z（= 11-26 07:06:37 CST 启动）之后的第一次查询，说明**本会话全部文本查询都走入了该 panic 路径**。

**证据链**：

1. 用 onnxruntime 直接检查 staging 模型：`models\clip\text_tower.onnx` 实际 **OUTPUTS = `last_hidden_state` [batch, seq, 768]**，INPUTS 为 `input_ids`/`attention_mask`（与代码一致）。
2. 同一目录 `vision_tower.onnx` OUTPUTS = `image_embeds` [batch, 512]，索引侧正常；`data\image-vectors.bin` 正在增长（24,077,832 B，20:25:15 更新），证明摄入面图像向量无问题。
3. `models\clip\text_dense.safetensors` 仅含 `linear.weight` [512, 768]，即 768→512 投影层在模型文件外，**未烘焙进 ONNX**。
4. `crates/ps-model/src/clip.rs:212` 直接 `outputs["text_embeds"]`（Index 访问，缺失即 panic），代码注释 `:6`/`:122` 假定 "Pooling + the 768→512 Dense are baked into the graph"。
5. `text_dense` 在代码中**只有** `crates/ps-model/src/catalog.rs:342` 的下载声明，没有任何加载/应用实现（全仓 grep `text_dense` 仅 2 处命中，均在 catalog）。

**根因**：预发布"多语言 Embedding 切换"把 CLIP 文本塔换成上游 M-CLIP ONNX，该导出只输出 `last_hidden_state`，Dense 投影外置；而 Rust 侧契约仍要求烘焙后的 `text_embeds`。契约断裂 + 输出索引 panic（而非返回 Err）共同造成每次查询必然失败。

**影响**：

- 查询侧图文语义平面在本会话 **100% 不可用**（与 KI-26-01 的"图像向量库启动未加载"叠加，构成双重失效）。
- 每次查询额外触发 `image vector plane deadline: timeout: lexical query exceeded 2000ms deadline`，即前台查询被迫等满 2 s 截止时间 → 用户感到"查询慢/卡"。
- 索引侧不受影响：vision 塔、OCR、BGE、caption 均正常。

**修复方向**（两选一，推荐 A）：

- A（推荐，制品已含模型，不需重新导出）：`clip.rs` 支持 `last_hidden_state` 契约 —— 取 CLS 位置 `[batch, 0, :]`（M-CLIP 官方实现为 `last_hidden_state[:, 0, :]`），乘以 `text_dense.safetensors` 的 `linear.weight`（512×768），再做 L2 归一化；同时把 `outputs[...]` 改为 `outputs.get(...).ok_or(ClipError::...)`，缺失输出名返回 Err 不得 panic。
- B：重新导出把 pooling + Dense 烘焙进图的 `text_tower.onnx`，恢复原契约；Rust 不改。

**验收要点**：

- 单测：两种输出名契约各一例；缺失输出名返回 `ClipError` 且不 panic。
- 实机：查询"高跟鞋"等中文词，图像语义召回生效；`personal-queryd.stderr.log` 增量 panic = 0。
- 性能：语义平面不再固定撞 2 s deadline，查询 p95 恢复到基线。
- 回归：`text_dense` 权重维度/数值校验（512×768），L2 范数=1。

**当前处置**：仅记录，未修改 production code；不中断正在运行的压测实例。修复需重新编译 + 重启 queryd，待用户批准。


---

## 34. 资源占用汇总快照（截至 2026-11-26 20:35 CST，运行 13 h 28 min）

本节为"到目前索引为止"的资源占用汇总，数据取 `_tmp/monitor/watch.csv`（765 样本/进程）、`index.csv`（154 样本）、`hourly.md`、`ps index-status` 与 5 s 级 Win32_PerfRawData 差分采样。

### 34.1 索引进度

| 项 | 值 |
|---|---|
| heavy_done | 15,402 / 36,071 = **42.7%** |
| heavy 剩余 | 20,653（in_flight 16，saturated=false） |
| content_docs | 133,305 |
| object_docs | 38,486 |
| pending / parse_failures / extract_errors_session / dropped_oldest | 0 / 0 / 0 / 0 |
| 扫描 #1 `W:\downloads\complete\other` | files=2242 / expected 2261（skipped 12） |
| 扫描 #2 `Z:\Library\电影\Other` | files=36241 / expected 36471（skipped 227） |

速率：近 60 min +900 条 = **15.0/min**；近 5 min 12.6/min（用户交互期）；全周期 768 min 均值 **17.7/min**。
按 15/min 计，剩余 20,653 条 ≈ 22.9 h → **11-27 约 19:00–20:00 CST**；按全周期均值 ≈ 19.4 h → 约 16:00 CST。

### 34.2 CPU（差分口径，权威）

自 07:06:33 起累计 CPU 时间（`Get-Process.CPU`）：

| 进程 | 累计 CPU | 折合核数 | 说明 |
|---|---|---|---|
| llama-server (PID 4004) | 126,225.5 s | **2.60 核** | VLM 推理主力，占全应用 81% |
| personal-indexd (PID 21916) | 29,361.9 s | **0.61 核** | 扫描/解析/OCR/向量/提交 |
| OmniRepere (PID 14428) | 105.1 s | 0.002 核 | GUI 空闲 |
| personal-queryd (PID 25632) | 40.3 s | 0.001 核 | 查询服务空闲 |

- 应用合计 **3.21 核 / 16 逻辑核 = 20.1%**。
- 近 60 min 瞬时均值：llama 255.8%、indexd **59.6%**、GUI 2.3%、queryd 0.7%。
- 系统瞬时 `\Processor(_Total)` = 32.9%（含其他软件），未出现满载抢占。
- 单位成本：每完成 1 个 heavy 对象约消耗 **10.1 核秒**（(126,226+29,362)/15,402）。

### 34.3 内存

| 进程 | WS 均值（min–max） | Priv 均值（min–max） | 当前 Priv |
|---|---|---|---|
| llama-server | 1,053 MB（1,048–1,057） | 1,300 MB（1,295–1,304） | 1,365 MB |
| personal-indexd | 1,195 MB（1,063–1,348） | 1,196 MB（1,068–1,348） | 1,301 MB |
| personal-queryd | 457 MB（404–637） | 438 MB（395–611） | 490 MB |
| OmniRepere | 149 MB（93–212） | 124 MB（85–176） | 184 MB |
| personal-searchd | 7 MB | 2 MB | —（已退出/极小） |

- 应用私有内存合计约 **3.34 GB**（WS 合计约 3.16 GB），占机器 63.6 GB 的 **5.2%**；系统可用 RAM 32.2 GB。
- llama-server 13 h 内 WS 波动 ≤9 MB，权重常驻无泄漏；当前 WS 1,106 MB / Priv 1,365 MB 为 caption 活跃相位。
- indexd Priv floor：19:00 1,225 → 20:30 1,237 MB，约 **+8 MB/h**，最近 20 min 持平；max 1,348 MB 为每 9–10 min 的提交尖峰。尚未完全平台化，待 compaction 后复核。

### 34.4 I/O 与磁盘

- 5 s 差分：personal-indexd read **3.29 MB/s**、write **0.12 MB/s**（读取媒体为主，索引写入很低）。
- D: 剩余 **66.45 GB**，13 h 内波动 66.14–66.98 GB，merge 临时文件回弹，无单向消耗。
- `personal-indexd.stderr.log` 13.33 MiB，+0.86 MB/h，越过 8 MiB 仍无轮转（问题 B 未修）。
- `indexd.log` 5.58 MiB + `indexd.log.1` 8.39 MiB（已有一次轮转）。

### 34.5 报错

- indexd：panics **0**、ERROR **0**、累计 WARN **17**（其中 single-pass video fan-out degraded 6 例、photo decode policy 拒绝 2 例，均为可预期降级，非缺陷）。
- queryd：**109 次 `no output named text_embeds` panic**（KI-2026-11-26-01，P0），每次附带 2 s deadline 超时；索引侧不受影响。
- 崩溃/重启：0 次（13 h 28 min 连续运行）。

### 34.6 结论

- CPU 侧资源符合设计：总量稳定在 ~3.2 核，llama 80% 以上、indexd 60% 单核；无抢占式爆发。
- 内存侧恒定 ~3.3 GB，llama 零漂移；唯一待观察项是 indexd Priv floor 的 +8 MB/h 缓慢上行。
- 报错侧唯一实质缺陷仍是查询侧 CLIP 文本塔契约断裂（P0），索引流水线本身无错误。


## 35. 资源占用汇总（截至 2026-11-26 20:56 CST，运行第 13 h 50 min）

### 35.1 进度基线

| 指标 | 数值 |
|---|---|
| heavy_done / heavy_total | 15,614 / 36,071 = **43.3%** |
| heavy 剩余 | 20,457（in_flight 16，saturated=false） |
| content_docs | 134,884 |
| object_docs | 38,486 |
| pending / parse_failures / extract_errors / dropped_oldest | 0 / 0 / 0 / 0 |
| generations（object / content） | 15,691 / 15,597 |
| 普查 | census_settled=true，expected 38,729，skipped 239 |

速率：全周期 heavy 17.6/min、content 109.2/min；近 60 min heavy 14.2/min；近 15 min 9.8/min（含用户交互期）。
ETA：20,457 个对象 @14.2–17.6/min ≈ **19.4–24.0 h**，即 11-27 16:00–21:00 CST。

### 35.2 CPU（累计口径，`Get-Process` CPU 总秒）

| 进程 | 累计 CPU | 折算核数 | 说明 |
|---|---|---|---|
| llama-server (4004) | 128,303 s | 2.60 核 | VLM caption 主消耗 |
| personal-indexd (21916) | 29,827 s | 0.60 核 | OCR / 解析 / 提取 / 提交 |
| OmniRepere (14428) | 105 s | 0.002 核 | GUI 空闲 |
| personal-queryd (25632) | 40 s | 0.001 核 | 查询服务空闲 |

- 应用合计 **3.21 核 / 16 逻辑核 = 20.1%**；llama-server 是 indexd 的子进程（ParentProcessId=21916），符合"按需分层启动"设计。
- 近 60 min 均值：llama 251.3%、indexd 56.8%、GUI 2.3%、queryd 0.7% → **3.11 核 = 19.4%**。
- 系统 `\Processor(_Total)` 三次 1 s 采样 21.6 / 34.1 / 40.1%，无满载抢占。
- 单位成本：累计 (128,303 + 29,827) 核秒 / 15,614 heavy 对象 ≈ **10.1 核秒/对象**（含前期轻索引，为上限口径）。

### 35.3 内存

| 进程 | 当前 WS | 当前 Priv | 全周期 Priv 均值（min–max） |
|---|---|---|---|
| llama-server | 867 MB | 1,303 MB | 1,300（1,295–1,304） |
| personal-indexd | 756 MB | 1,243 MB | 1,197（1,068–1,348） |
| OmniRepere | 188 MB | 176 MB | 125（85–176） |
| personal-queryd | 160 MB | 467 MB | 439（395–611） |

- 应用私有内存合计 **3,189 MB ≈ 3.12 GB**；WS 合计 1,971 MB（Windows 后台修剪了 indexd WS，Priv 未降）。
- 系统可用 RAM 39.4 GB / 63.6 GB。
- indexd Priv floor（10 min 分箱）：07:40 1,073 → 14:50 1,199 → 19:40 1,226 → 20:40 1,239 → 20:50 1,239 MB。
  平均 **+7.6 MB/h**，但 20:10→20:50 仅 +3 MB，出现平台化迹象，仍待 compaction 后复核。

### 35.4 I/O 与磁盘

- 5 s 差分（Win32_PerfRawData）：personal-indexd read **3.28 MB/s**、write **0.07 MB/s**；llama-server 磁盘 I/O 0（模型常驻内存）。
- `data\` 总占用 **749.7 MB**：content-index 202.3、previews 256.0、object-index 114.5、engine-state 40.0、logs 27.1、vectors.bin 23.0、image-vectors.bin 23.6。
- D: 剩余 **66.44 GB**；Z: 1,992 GB；W: 252 GB。
- `personal-indexd.stderr.log` 13.56 MiB（+0.6–0.9 MB/h，超 8 MiB 无轮转，问题 B 未修）。
- `indexd.log` 5.78 MiB + `indexd.log.1` 8.39 MiB（已轮转一次）。

### 35.5 报错

- indexd：panic **0**、tracing ERROR **0**、累计 WARN **17**（6 例 single-pass video fan-out degraded、2 例 photo decode policy 拒绝、其余为可预期降级）。
- 备注：日志中出现 2 处 ` Error while decoding stream` 文本，系被引用的 ffmpeg stderr，不是 tracing ERROR 行，已用 `Z  ERROR` 模式复核为 0。
- queryd：**109 次 `no output named text_embeds` panic**（KI-2026-11-26-01，P0），每次附带 2 s deadline；索引侧不受影响。
- 崩溃/重启：0 次。

### 35.6 结论

CPU 与内存均处于设计预算内（3.1–3.2 核、3.1 GB 私有内存），13 h 50 min 无泄漏、无崩溃、无实质错误。唯一需要跟踪的是 indexd Priv floor 的缓慢上行（已趋平）与 queryd 的 CLIP 文本塔契约断裂（P0，修复方案待批准）。

## 36. 资源占用汇总（截至 2026-11-26 21:05 CST，运行 13 h 58 min）

本次汇总以 `ps.exe index-status`、`Get-Process` 累计 CPU、`_tmp/monitor/watch.csv`（793 个 1 分钟样本，07:42:55–21:02:59）为准，均未中断索引进程。

### 36.1 索引进度

| 指标 | 数值 |
| --- | --- |
| heavy.pending / heavy.done | **20,224 / 15,847**（合计 36,071） |
| heavy.in_flight / saturated | 16 / false |
| object_docs / content_docs | 38,486 / 136,254 |
| pending / parse_failures / extract_errors | 0 / 0 / 0 |
| heavy_dropped_oldest | 0 |
| census_settled / backfill | true / sample+heavy done |

- 吞吐：近 60 min **15.3 heavy/min**，全周期 **17.6/min**；content_docs 平均 **108.8/min**。
- ETA：按近 60 min 速率约 **22.0 h**（11-27 约 19:00 CST）；按全周期速率约 **19.2 h**（11-27 约 16:20 CST）。
- 备注：heavy 总数是"移动分母"（删除对象会同步收缩 heavy/heavy_done），本时段 object_docs 稳定在 38,486，未见删除扰动。

### 36.2 CPU（累计实测）

| 进程 | CPU 秒 | 折合核·时 | 平均核 | 占比 |
| --- | --- | --- | --- | --- |
| llama-server (VLM) | 130,543.5 | 36.26 | 2.60 | **81.2%** |
| personal-indexd | 30,302.3 | 8.42 | 0.60 | 18.8% |
| personal-queryd | 40.3 | 0.011 | ~0.001 | <0.1% |
| OmniRepere (GUI) | 105.4 | 0.029 | ~0.002 | <0.1% |
| **合计** | **160,845.8** | **44.68** | **3.20** | 100% |

- 平均占用 **3.20 核 / 16 逻辑核 ≈ 20%**；瞬时（21:02:59）llama 258.8% + indexd 59.3% ≈ **3.18 核**。
- 曲线（1 min 采样）：llama 均值 259.4%、p95 289.2%、峰值 324.5%；indexd 均值 61.0%、p95 84.5%、峰值 119.1%。
- 结论：算力主体是 VLM（约 4.3 : 1），符合 heavy 深度分析设计；前台搜索仍有约 12.8 核空闲余量。

### 36.3 单位成本

| 口径 | CPU 核秒 | 说明 |
| --- | --- | --- |
| 每个 heavy job | **10.15** | llama 8.24 + indexd 1.91 |
| 每个 object_doc | 4.18 | 含未完成 heavy 的摊薄 |
| 每个 content_doc | 1.18 | 轻任务侧 |

- 若把 VLM 换成 Q4/336px 方案，按审计估算可将单图核秒压到当前约 40%–50%，剩余 20,224 个 heavy 的耗时可从约 19–22 h 缩短到约 8–11 h（待实测定案）。

### 36.4 内存

| 进程 | Working Set (MB) | Private (MB) |
| --- | --- | --- |
| llama-server | 869 | 1,302 |
| personal-indexd | 821 | 1,307 |
| personal-queryd | 160 | 467 |
| OmniRepere (GUI) | 188 | 176 |
| personal-searchd | 6 | 2 |
| **合计** | **2,044** | **3,254** |

- 系统可用 **39.6 / 63.6 GB**。
- 对比 20:56 快照（3.12 GB private）本次为 3.18 GB，+60 MB，全部来自 indexd（1,246 → 1,307）；llama/queryd/GUI 持平。
- indexd 该增幅出现在 heavy 批量提交窗口，仍属短时波动；是否回落需在 compaction 后复核（沿用既有观察项）。

### 36.5 磁盘与 I/O

| 项 | 体积 |
| --- | --- |
| `data\previews` | 256.0 MB |
| `data\content-index`（186 文件） | 207.2 MB |
| `data\object-index` | 115.6 MB |
| `data\engine-state\engine.redb` | 40.0 MB |
| `data\textstore` | 32.2 MB |
| `data\logs` | 27.7 MB |
| `data\covers` | 21.9 MB |
| `vectors.bin` / `image-vectors.bin` | 23.4 / 24.0 MB |
| **`data\` 合计** | **791.9 MB** |

- D 盘剩余 66.43 GB；13.3 h 内从 66.98 GB 降至 66.43 GB（**-0.55 GB**）。
- indexd I/O 均值约 read 3.3 MB/s、write 0.07 MB/s（批量提交，非持续写）。
- 日志：`indexd.log` 5.77 MiB + `indexd.log.1` 8.00 MiB（轮转已生效）+ `personal-indexd.stderr.log` 13.73 MiB（**无轮转，仍为 KI 观察项**）。

### 36.6 错误

- indexd：panic **0**、tracing ERROR **0**、WARN **17**（全部在已轮转的 `indexd.log.1`，为 single-pass video fan-out degraded 等可预期降级）。
- queryd：**109 次 `no output named text_embeds` panic**（KI-2026-11-26-01，P0），21:00 后无新增；仅影响查询侧语义召回，索引不受影响。
- 进程重启/崩溃：**0**。

### 36.7 结论

- 整体资源处于设计预算内：**3.2 核（20%）、3.25 GB private、792 MB data**，13 h 58 min 无崩溃。
- VLM 占 81% CPU，是 heavy 剩余 20,224 个任务的主要耗时；这为 Q4/336px 轻量化实验提供了直接基线（10.15 核秒/任务）。
- 待跟踪项：indexd private 在批量提交窗口 +60 MB 是否回落；stderr 日志无轮转；queryd CLIP 文本塔 P0（方案待批准）。


---

## 37. 重任务分类型测速（截至 2026-11-26 21:41 CST，运行 14 h 35 min）

**触发背景**：用户提问「重任务现在有哪些？每种平均速度多少」。本节给出重任务分类、实测速率、间接测量方法与口径缺口，供人工审查。

### 37.1 重任务只有两类

| HeavyKind | `as_str` | 触发对象 | 执行路径 |
|---|---|---|---|
| `PhotoAnalyze` | `photo` | 图片（jpg/png/heic/tiff…） | `force_rescan()`：**整条 light+heavy 流水线重跑**（OCR → PicoDet → CLIP → VLM caption）；`indexer.rs:6215` |
| `VideoAnalyze` | `video` | 视频（mp4/mkv/avi/mov…） | `video_heavy_rescan()`：关键帧-only 更新器；**不重跑字幕/ASR**，不需要 live plane；`indexer.rs:6240` |

- OCR、PicoDet、CLIP、VLM、ASR **都不是独立 heavy kind**：前四者内联在 `PhotoAnalyze` 的 fan-out 中；ASR 属于 light pass，video heavy 从不重跑它。
- `HeavyKind` 定义：`crates/ps-engine/src/heavy.rs:36-51`；调度批大小 `HEAVY_BATCH = 16`（`crates/ps-engine/src/lib.rs:58`）。
- 视频关键帧上限：8 个关键帧 / 视觉块 64 段（`VIDEO_VISUAL_SEGS_MAX`，`indexer.rs:265`）；pHash 近重复门限 `KEYFRAME_CAPTION_MIN_HAMMING = 8`（`indexer.rs:281`），用于跳过同一镜头的重复帧。

### 37.2 整体完成率（photo + video 合计，`heavy_done`）

数据源：`_tmp/monitor/index.csv`（每 5 min 采样），末行 21:41:04：`heavy=19645 heavy_in_flight=16 heavy_done=16426`。

| 窗口 | 完成数 | 实测跨度 | 速率 |
|---|---|---|---|
| 30 min | 449 | 30.1 min | 14.9/min |
| 60 min | 935 | 60.1 min | 15.5/min |
| 90 min | 1383 | 90.2 min | 15.3/min |
| 180 min | 2932 | 180.3 min | 16.3/min |
| 360 min | 6202 | 360.7 min | 17.2/min |
| 720 min | 12547 | 723.0 min | 17.4/min |

- 结论：混合吞吐稳定在 **15.0–15.5/min（近期）**，全周期均值 **17.4/min**；越早越快是因为 backlog 中 photo 比例与缓存命中不同，且 GUI 交互开始后（20:07 起）速率下探约 10%–15%。

### 37.3 分类型速率（间接测量，方法与证据）

`heavy_done` 是两类合计（`HEAVY_DONE_KIND_PHOTO` + `HEAVY_DONE_KIND_VIDEO`，`state.rs:702-703`），**没有 per-kind 计数器**，因此分类型速率采用两条独立证据链：

**Video 侧（直接代理指标）**：`store_caption_block` 只在 `video_heavy_rescan` 内调用（`indexer.rs:2708`，写入"video visual block"提交之后），每次视频 heavy 都写一个 caption 侧车文件；photo 不写 caption 侧车。

- 目录：`_tmp/staging/OmniRepere/Release/data/captions`，当前 **3759 个文件，0 个空块、0 个损坏块**（按 `captions.rs` 的 u32 count + row 格式解析）。
- 每个视频 caption 行数：mean **2.23**、median **2**、max **9**；分布 `1→868, 2→1848, 3→785, 4→119, 5→38, 8→98, 6/7/9→各1`。8 行档来自 pHash 门限未折叠的镜头切换视频。
- 近 60 min 新增 **197 个 caption 文件**（21:41 采样），rate = **3.28/min**。

| 窗口 | caption 新增 | video 速率 | 推导 photo 速率（混合 − video） |
|---|---|---|---|
| 30 min | 87 | 2.90/min | 12.0/min |
| 60 min | 194 | 3.23/min | 12.3/min |
| 90 min | 285 | 3.17/min | 12.1/min |
| 180 min | 611 | 3.39/min | 12.9/min |
| 360 min | 1296 | 3.60/min | 13.6/min |

**误差说明**：caption 写入发生在 `finish_heavy_job` 之前，因此 caption 计数相对 `heavy_done` 略超前，最多 1 个批次（16 个任务）≈ 1 分钟窗口误差，不影响量级结论。

### 37.4 单任务平均耗时（wall-clock，含排队与 plane 持有）

| 类型 | 速率 | 平均单任务耗时 | 说明 |
|---|---|---|---|
| `PhotoAnalyze` | ≈12.1–12.3/min | ≈ **4.9 s/张** | 含 1 次解码 + OCR + PicoDet + CLIP + VLM caption；VLM 单张 2.2–2.8 s 是主要项（§36：10.15 核秒/任务） |
| `VideoAnalyze` | ≈3.2/min | ≈ **18.8 s/个** | ffmpeg 关键帧抽取（含 I/O）+ pHash + 每视频约 2.2 个关键帧过 PicoDet+VLM；8 帧为硬上限 |

- video 的 wall-clock 明显高于 photo，但每个视频只付一次容器解析 + 关键帧抽取，且 pHash 门限把同镜头帧折叠到 1–2 帧，因此”每秒有效推理帧数”并不低于 photo。
- 视频速率受 I/O 影响更大（`Z:` 盘为外部/网络式挂载，`os.walk` 36k 文件耗时约 100 s，说明随机路径遍历本身慢）。

### 37.5 分母与守恒交叉验证（21:41 实测文件盘点）

| 根目录 | video | image | doc | other |
|---|---|---|---|---|
| `W:\downloads\complete\other` | 759 | 1434 | 64 | 55 |
| `Z:\Library\电影\Other` | 7494 | 26885 | 934 | 1248 |
| **合计** | **8253** | **28319** | 998 | 1303 |

- heavy 分母 ≈ image + video = **36,572**；已完成 16,426 → **44.9%**。
- 结构占比：video **22.6%**、photo **77.4%**，与速率推导（3.2 / 15.4 ≈ 20.8% video）一致，交叉验证通过。
- 剩余 19,645 个（`heavy=19645`，含 16 个 in-flight）：
  - photo ≈ 15,200 → /12.2 ≈ 20.8 h；
  - video ≈ 4,450 → /3.2 ≈ 23.2 h；
  - 同一 worker 池串行消费，整体 **≈ 19,645 / 15.4 ≈ 21.3 h**，与 20–22 h 的既有 ETA 一致。

### 37.6 测量口径声明（必须与报告一起审查）

1. **`PS_INDEX_TIMING` 探针本次未启用**：启动时未设置该环境变量，5 个日志文件（`indexd.log`、`indexd.log.1`、`personal-indexd.stderr.log`、`queryd.log`、`personal-queryd.stderr.log`）中 `ps_index_timing` / `heavy.photo` / `heavy.video` 行数均为 **0**。探针代码存在（`indexer.rs:6195-6210`），启用后每任务落一行 tracing（含 object_id / root_id / 微秒耗时），可直接聚合出直方图。
2. 本节分类型速率是**间接测量**（caption 侧车代理 video；混合减 video 得 photo），不是逐任务直方图。
3. `ps index-status` 只暴露聚合 `heavy_done`；单对象可用 `ps object <root> <object_id>` 查 `done_photo/done_video`，但 object_id 是哈希 ID（文件名 hex 解码），不是顺序整数。
4. `heavy` backlog 是**移动分母**（新发现文件与完成同时发生），UI 若用 `heavy_done/heavy` 显示百分比会漂移；已登记 KI-2026-11-26-03。

### 37.7 观测缺口（已登记 KNOWN_ISSUES）

- **KI-2026-11-26-02**：heavy 无 per-kind 完成计数与耗时直方图，分类型速度只能间接测量（P2）。
- **KI-2026-11-26-03**：heavy backlog 为移动分母，设置页进度口径需区分"已发现总数"与"当前排队深度"（P2，与 KI-2026-11-01-01/02 同源）。
- caption 侧车只在 video 路径写入，可作 video 完成代理指标——这是**诊断知识**，不是 bug，已记录于本节 37.3。


---

## 38. 21:50 检查点（14 h 44 min：瞬时 3.07 核、45.1%、错误零新增）

### 38.1 索引状态（21:46:04 采样）

```
index paused=false object_docs=38486 content_docs=140415 pending=0
heavy=19571 heavy_in_flight=16 heavy_saturated=false heavy_done=16500
heavy_enabled=true census_settled=true parse_failures=0
extract_errors_session=0 heavy_dropped_oldest=0
sample_backfill=done heavy_backfill=done
```

- heavy 已完成 16,500 / 媒体总量 36,572 = **45.1%**；剩余 ≈ 19,571，按 15.4/min ≈ **21.1 h**。
- 近 5 min（21:41→21:46）完成 74 个 = **14.8/min**；30 min 14.9/min；60 min 15.5/min，速率稳定。
- generations：object 16,577、content 16,483，持续递增但无异常跳变。

### 38.2 瞬时 CPU（20.6 s 增量实测，非累计均值）

| 进程 | 核占用 | 占 16 逻辑核 |
|---|---|---|
| llama-server | 2.60 | 16.3% |
| personal-indexd | 0.47 | 2.9% |
| OmniRepere（GUI） | 0.00 | 0% |
| personal-queryd | 0.00 | 0% |
| **合计** | **3.07** | **19.2%** |

- 近 60 min 均值：llama-server 252.4%（2.52 核）、indexd 54.2%（0.54 核）、GUI 0.3%、queryd 0.1%。
- 结构解释：indexd 只做解码/提交（0.47 核），CPU 主体是 llama-server 的关键帧 VLM 推理（2.60 核），与 §36 的 81% VLM 占比一致。

### 38.3 内存与磁盘

| 进程 | Working Set | Private |
|---|---|---|
| llama-server | 871 MB | 1,304 MB |
| personal-indexd | 784 MB | 1,244 MB |
| personal-queryd | 167 MB | 468 MB |
| OmniRepere（GUI） | 194 MB | 182 MB |
| personal-searchd | 6 MB | 2 MB |
| **合计** | **≈ 2.02 GB** | **≈ 3.20 GB** |

- `data\` 合计 **769.4 MB**：previews 256.0、content-index 213.1、object-index 117.5、engine-state 40.0、textstore 32.4、logs 28.9、covers 22.7、segments 5.1、dup-plane 2.0 MB。
- D 盘剩余 **66.16 GiB**（71.03 GB 十进制），与 §36 的 66.43 GiB 相比仅 -0.27 GiB/45 min，符合预览/索引增量写入速率。

### 38.4 错误与健康

- indexd：ERROR **0**、panic **0**；WARN 累计 **17**（全部在已轮转 `indexd.log.1`，无新增）；`parse_failures=0`、`extract_errors_session=0`、`heavy_dropped_oldest=0`。
- queryd：`text_embeds` panic 累计 **118 次**（KI-2026-11-26-01，P0），stderr 最后写入在 21:15 前后，**近 35 min 无新增**（用户已停止查询）；CPU 0%、无监听端口（IPC 走命名管道）。
- llama-server：`GET http://127.0.0.1:54572/health` → `{"status":"ok"}`；端口为每次 heavy 任务动态分配（当前 54572），不是固定端口。
- 进程重启/崩溃：**0**（4 个 PID 自 07:06 启动后未变）。

### 38.5 结论

- 当前负载 3.07 核（19.2%）、私有内存 3.20 GB、data 769 MB，全部处于设计预算内；14 h 44 min 无崩溃、无索引错误。
- 重索引仍在健康推进（15/min 量级），按当前速率预计仍需约 21 h；期间 GUI/queryd 空闲时几乎不占 CPU，符合"后台可被前台抢占"的设计目标。
- 唯一未闭环问题是 KI-2026-11-26-01（查询侧 CLIP 文本塔），仅影响查询语义召回，与索引无关。


---

## 39. 22:04 检查点（14 h 58 min：10 min 同窗采样，2.94 核 / 14.5 任务/min）

### 39.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 21:51 | 19,500 | 16,571 | 140,806 |
| 21:56 | 19,429 | 16,642 | 141,304 |
| 22:01 | 19,355 | 16,716 | 141,764 |

- 21:51→22:01 完成 **145 个 / 10 min = 14.5/min**；21:31→22:01 同为 14.5/min（较 60 min 的 15.5/min 略降约 6%）。
- `content_docs` 15 min 增加 1,349（≈90/min），为关键帧 caption/OCR 段文档；`pending=0`、`in_flight=16` 恒定、`saturated=false`。
- 剩余 19,355 → 按 14.5/min ≈ **22.2 h**；45.7%（16,716 / 36,572）。

### 39.2 10 分钟同窗 CPU（每 60 s 采样，按 CPU 秒增量算核）

| 进程 | 核占用 |
|---|---|
| llama-server | 2.46 |
| personal-indexd | 0.48 |
| OmniRepere（GUI） | 0.00 |
| personal-queryd | 0.00 |
| **合计** | **2.94（18.4% / 16 逻辑核）** |

- 与 §38 的 20.6 s 瞬时值（3.07 核）一致，波动 ±0.1 核；CPU 结构稳定：VLM 推理 ~84%，解码/提交 ~16%。
- 内存 10 min 内完全平稳：indexd WS 790 MB / priv 1,246 MB；llama 871 / 1,303；queryd 167 / 468；GUI 194 / 182 → 合计 **WS 2.02 GB / private 3.20 GB**，无泄漏斜率。

### 39.3 错误与磁盘

- indexd：`personal-indexd.stderr.log` 146,077 行，WARN **17**（旧会话遗留，无新增）、ERROR **0**、panic **0**；本轮日志中 `heavy rescan deferred/abandoned/failed` 均为 **0**。
- queryd：WARN 143 / panic 118 均与 §38 相同（KI-2026-11-26-01），stderr **48 min 未写入**，确认无新增 panic。
- D 盘剩余 66.15 GiB；15 min 内仅 -0.01 GiB。
- 进程 PID 不变，14 h 58 min 无重启、无崩溃。

### 39.4 结论

- 索引在稳定吞吐（14.5–15.5/min）下继续推进，CPU 恒定约 2.9–3.1 核、内存无增长，属于健康长跑状态。
- 速率小幅下探与 VLM 每帧耗时波动、`Z:` 盘 I/O 有关，未发现队列饥饿、饱和或错误重试。


---

## 40. 22:10 重任务分类型刷新（运行 15 h 04 min）

**触发**：用户再次询问「重任务现在有哪些、每种速度多少」。本节用最新采样复核 §37，口径相同。

### 40.1 类型清单（不变，仍是两类）

| HeavyKind | 对象 | 主要内容 | 单任务组成 |
|---|---|---|---|
| PhotoAnalyze（photo） | 图片 | orce_rescan() 全流水线重跑 | 解码 → OCR → PicoDet → CLIP → VLM caption |
| VideoAnalyze（video） | 视频 | ideo_heavy_rescan() 关键帧更新 | 容器解析 → ffmpeg 抽帧（≤8 帧）→ pHash 折叠 → 每帧 PicoDet+VLM |

OCR / PicoDet / CLIP / VLM / ASR 都不是独立 heavy kind；ASR 属于 light pass，video heavy 不重跑 ASR。

### 40.2 最新采样（22:06:07）

heavy=19285 heavy_in_flight=16 heavy_done=16786，content_docs=142231，pending=0，heavy_dropped_oldest=0，parse_failures=0。完成率 16,786 / 36,572 = **45.9%**。

### 40.3 混合吞吐（heavy_done 差分）

| 窗口 | 完成数 | 速率 |
|---|---|---|
| 30 min | 432 | 14.37/min |
| 60 min | 890 | 14.80/min |
| 90 min | 1,368 | 15.17/min |
| 180 min | 2,829 | 15.68/min |
| 360 min | 6,106 | 16.93/min |

### 40.4 分类型速率（caption 侧车代理，22:10 盘点）

caption 侧车递归盘点 **3,842 个文件**（256 个哈希分片目录），最近 600 个全部可解析、无空块。

| 窗口 | video 新增 caption | video 速率 | 推导 photo 速率 | photo 单任务 | video 单任务 |
|---|---|---|---|---|---|
| 30 min | 100 | 3.33/min | 11.04/min | 5.4 s | 18.0 s |
| 60 min | 189 | 3.15/min | 11.65/min | 5.2 s | 19.0 s |
| 90 min | 295 | 3.28/min | 11.89/min | 5.0 s | 18.3 s |
| 180 min | 596 | 3.31/min | 12.37/min | 4.8 s | 18.1 s |
| 360 min | 1,290 | 3.58/min | 13.35/min | 4.5 s | 16.8 s |

结论：**video ≈ 3.2–3.4/min（约 18–19 s/个）**，**photo ≈ 11–12.5/min（约 4.8–5.4 s/张）**，photo 随缓存/短图占比上升略快。

### 40.5 资源（22:07–22:08 瞬时，60 s 采样）

| 进程 | CPU（核） | WS MB | Private MB |
|---|---|---|---|
| llama-server | 2.38–2.58 | 868–870 | 1,301–1,302 |
| personal-indexd | 0.42–0.58 | 788–792 | 1,243–1,246 |
| OmniRepere | 0.00 | 194 | 182 |
| personal-queryd | 0.00 | 167 | 468 |
| **合计** | **约 2.8–3.1** | **约 2.02 GB** | **约 3.20 GB** |

D 盘剩余 66.15 GiB，无变化。无新增 ERROR / panic；heavy_dropped_oldest=0。

### 40.6 剩余量估算

backlog 19,285（photo ≈77%、video ≈23%）：photo 约 14,900 / 11.5 ≈ 21.6 h；video 约 4,400 / 3.3 ≈ 22.2 h；共用 16 并发池串行消费，整体 **≈ 19,285 / 14.4 ≈ 22.3 h**。

口径缺口不变：heavy_done 无 per-kind 计数（KI-2026-11-26-02），分母随重扫滚动（KI-2026-11-26-03），PS_INDEX_TIMING 未启用，分类型速率为代理测量。

---

## 41. 22:11 健康巡检与 CPU 时序全量分析（运行 15 h 05 min）

### 41.1 进程与吞吐

| 项 | 值 |
|---|---|
| PID | indexd 21916 / llama 4004 / GUI 14428 / queryd 25632 / searchd 4312 |
| 存活 | 全部存活，无重启、无崩溃 |
| `heavy_done` | 16,786（22:06）→ 45.9% |
| `pending` / `in_flight` | 0 / 16（恒定） |
| indexd 累计 CPU | 32,400 s（15 h 内均值 ≈0.60 核） |
| llama 累计 CPU | 140,580 s（15 h 内均值 ≈2.59 核） |

### 41.2 日志增量（22:11:04）

| 日志 | 行数 | WARN | ERROR | panic | 变化 |
|---|---|---|---|---|---|
| indexd.log（14:41 轮转后新文件） | 66,814 | 0 | 0 | 0 | 无新增 |
| personal-indexd.stderr.log | 146,658 | 17 | 0 | 0 | 无新增（17 条为 11-24/11-25 旧会话） |
| personal-queryd.stderr.log | 578 | 143 | 0 | 118 | 无新增，最后写入 21:15:57（55 min 静默） |

- 本轮 `deferred` / `abandoned` / `failed` / `oom` 关键词计数均为 0。
- 唯一含 "error" 的行是 INFO：`photo decode declined by policy ... 10,378,760 pixels above policy`（08:45:33），属像素上限策略的正常拒绝，不是故障。
- `heavy_dropped_oldest=0`、`parse_failures=0`、`extract_errors_session=0`。

### 41.3 861 个 60 s 样本的 CPU 时序分析（07:42:55–22:11:08）

| 指标 | 值 |
|---|---|
| 全进程合计均值 | 319.2%（≈3.19 核 / 16 逻辑核） |
| llama-server 均值 | 258.6%（≈2.59 核，占 81%） |
| 最大值 | 361.1%（≈3.61 核） |
| 合计 <20% 的样本 | 1 个（13:50:10） |
| llama <1% 的样本 | 2 个（07:42:55 首样本基线、13:50:10） |

13:50:10 单点判定为采样伪影，不是停顿：该样本五个进程 CPU 全部为 0，但 WS 未变（llama 1054 MB、indexd 1199 MB），且 `heavy_done` 在 13:50→13:55 由 8,310 → 8,397（87 个/5 min）正常推进；13:51:10 立即恢复 255.3% + 61.3%。结论：14.5 h 内无真实空闲间隙、无阶段空白、无队列饥饿。

### 41.4 磁盘与数据体积（22:11）

- D 盘剩余 66.14 GiB（15 h 内 -18 MB 量级波动）。
- `data\` 合计 778.5 MB：previews 256.0、content-index 218.2、object-index 118.8、engine-state 40.0、textstore 32.4、logs 29.3、covers 23.1、image-vectors.bin 25.4、vectors.bin 24.8、segments 5.2、dup-plane 2.0、concepts.sqlite 1.1、captions 1.0、timeline 0.2 MB。

### 41.5 结论

- 索引长跑健康：CPU 恒定约 3.2 核、无 ERROR/panic/队列丢弃、内存平稳、磁盘无异常增长。
- 唯一异常是 queryd 的 118 次历史 panic（KI-2026-11-26-01），已 55 min 无新增，且不影响索引路径。
---

## 42. 22:20 检查点：吞吐轻微下滑，无错误（运行 15 h 14 min）

### 42.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 22:06:07 | 19,285 | 16,786 | 142,231 |
| 22:11:08 | 19,220 | 16,851 | 142,694 |
| 22:16:08 | 19,151 | 16,920 | 143,251 |

- 22:06 到 22:16 完成 134 / 10 min = 13.4/min，较 60 min 均值 14.4/min 下探约 7%。
- 分窗口：15 min 13.57、30 min 13.97、60 min 14.43、180 min 15.42 /min，呈缓慢下降趋势。
- pending=0、in_flight=16 恒定、saturated=false、heavy_dropped_oldest=0，说明不是队列饥饿或饱和，而是单任务耗时上升。

### 42.2 分类型（caption 代理，22:20 统计最近 10 min）

- video：新增 caption 23 个 / 10 min = 2.3/min（约 26 s/个，比 30 min 窗口的 18 s 变慢）。
- photo：13.4 减 2.3 约 11.1/min（约 5.4 s/张）。
- 解释：近期 backlog 中视频占比升高（视频单任务约 18 到 26 s，是 photo 的 4 到 5 倍），混合速率下降符合预期，不是故障。

### 42.3 资源与错误

| 项 | 值 |
|---|---|
| CPU（22:11 到 22:20 累计差分） | llama 约 2.68 核、indexd 约 0.56 核，合计约 3.24 核 |
| WS / Private | llama 872 / 1,304 MB；indexd 796 / 1,244 MB |
| D 盘剩余 | 66.14 GiB（不变） |
| WARN / ERROR / panic | indexd 17 / 0 / 0（17 条为旧会话），无新增；queryd 143 / 0 / 118 无新增 |
| heavy deferred/abandoned/failed | 0 |

### 42.4 ETA

剩余 19,151，按 13.6/min 约 23.5 h；若视频占比继续上升，可能延至 24 到 26 h。仍是 16 并发单池串行消费，无并行扩容计划。
---

## 43. 22:25 写入放大探针：提交与合并频率（新发现）

对 indexd.log 最近 30 个 UTC 分钟（13:53-14:23Z，即 21:53-22:23 CST）做计数：

| 指标 | 30 min 合计 | 每分钟 |
|---|---|---|
| `save metas` | 1,478 | 49.3 |
| `Running garbage collection` | 1,478 | 49.3 |
| `Starting merge` | 319 | 10.6 |
| heavy 完成（同窗口） | 约 408 | 13.6 |

- 提交次数约为 heavy 完成数的 3.6 倍，符合 photo 流水线分段落盘（OCR / CLIP / caption / object doc 各自提交）的结构。
- 合并目标段 `max_doc` 多为 6-8，说明大量微小段被反复合并；每次提交都触发一次 metas 写入与 GC。
- 目录规模：object-index 105 个文件 / 119.4 MB；content-index 198 个文件 / 222.1 MB；engine-state 1 个文件 / 40.0 MB。
- 该项不构成当前故障（无 ERROR、无丢弃、吞吐稳定），但属于明确的写入放大与 CPU 开销来源，已登记 KI-2026-11-26-04（P2），留待索引结束后统一优化，不在本次长跑中修改。

结论：当前 0.5-0.6 核的 indexd 开销中，commit/merge/GC 占比值得在下一轮优化中实测拆分。
---

## 44. 22:30 检查点：吞吐回升至 14.4-14.7/min，内存无泄漏

### 44.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 22:16:08 | 19,151 | 16,920 | 143,251 |
| 22:21:09 | 19,074 | 16,997 | 143,791 |
| 22:26:10 | 19,004 | 17,067 | 144,361 |

- 22:16 到 22:26 完成 147 / 10 min = 14.7/min；15 min 14.37/min；30 min 14.14/min。
- 相比 22:20 的 13.4/min 已回升约 10%，确认前一段下滑是视频占比临时升高，不是退化。
- backlog 19,004，按 14.4/min 约 22.0 h 剩余；完成率 17,067 / 36,572 = 46.7%。

### 44.2 分类型（最近 15 min caption 代理）

- caption 总数 3,906，最近 15 min 新增 44 = 2.93/min（video 约 20 s/个）。
- photo 推导 14.37 - 2.93 约 11.4/min（约 5.3 s/张）。

### 44.3 内存趋势（近 60 个样本）

| 进程 | WS 范围 | Private 范围 | 结论 |
|---|---|---|---|
| personal-indexd | 773-856 MB | 1,241-1,332 MB | 锯齿波动，无单调增长 |
| llama-server | 867-872 MB | 1,300-1,304 MB | 完全平稳 |

- indexd 在 20:50 出现一次 WS 从 1,289 降到 756 MB 的修剪事件，Private 保持约 1,243-1,250 MB，属 Windows working-set trimming，不是内存泄漏或卸载。
- CPU 22:30 瞬时：llama 240.2%、indexd 47.3%，合计约 2.88 核。

### 44.4 错误与磁盘

- indexd WARN 17（旧会话）、ERROR 0、panic 0；queryd panic 118 无新增；heavy deferred/abandoned/failed = 0。
- D 盘剩余 66.13 GiB，30 min 内 -0.01 GiB，属正常索引增长。
---

## 45. 22:40 检查点：吞吐恢复至 15.0/min，VLM 健康

- 22:36:11：heavy_done=17217、heavy backlog=18854、content_docs=145388；22:26 到 22:36 完成 150 / 10 min = 15.0/min。
- 窗口速率：10 min 14.98、20 min 14.81、30 min 14.33、60 min 14.35 /min，已回到长跑均值附近。
- 分类型（最近 10 min）：video caption 新增 23 = 2.3/min（约 26 s/个）；photo 推导约 12.7/min（约 4.7 s/张）。
- llama-server 健康检查返回 status ok；瞬时 CPU 245.5%，indexd 41.4%，合计约 2.87 核。
- 内存：llama 870 / 1,302 MB，indexd 804 / 1,248 MB，均平稳。
- 日志：indexd WARN 17（旧会话）、ERROR 0、panic 0；queryd panic 118 无新增；heavy deferred/abandoned/failed = 0。
- D 盘剩余 66.12 GiB。完成率 17,217 / 36,572 = 47.1%，剩余约 21.8 h。
---

## 46. 22:51 检查点：重任务分类型速率确认，photo 约 5.6 s/张、video 约 22 s/个

### 46.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 22:41:12 | 18,779 | 17,292 | 145,748 |
| 22:46:12 | 18,716 | 17,355 | 146,166 |
| 22:51:13 | 18,644 | 17,427 | 146,689 |

- 22:41 到 22:51 完成 135 / 10 min = 13.48/min；20 min 14.26、30 min 14.30、60 min 14.24 /min。
- backlog 18,644；完成率 17,427 / 36,071 = 48.3%；按 14.3/min 约 21.7 h 剩余。
- 会话总平均（07:42 起 15.14 h）：17.22/min，前期普查/预热段拉高均值，不代表当前稳态。

### 46.2 重任务类型与分类型速率（caption 侧车代理，误差上限 1 批 16 个）

| HeavyKind | 对象 | 执行内容 | 最近 10 min | 最近 60 min | 单对象均时 |
|---|---|---|---|---|---|
| PhotoAnalyze | 图片 | force_rescan：解码→OCR→PicoDet→CLIP→VLM caption | 10.78/min | 11.46/min | 约 5.2-5.6 s |
| VideoAnalyze | 视频 | ffmpeg 抽帧 ≤8 → pHash 折叠（门限 8）→ 每帧 PicoDet+VLM | 2.70/min | 2.78/min | 约 22 s |
| 合计 | | | 13.48/min | 14.24/min | |

- caption 侧车文件累计 3,965，本次会话新增 3,340；video 完成量约占 heavy 完成量的 21.4%。
- OCR、PicoDet、CLIP、VLM 是上述两类任务内部的流水阶段，不是独立 heavy kind；ASR 属 light pass，video heavy 不重跑 ASR。

### 46.3 资源

- CPU 最近 10 min：合计 289.8%（2.90 核），其中 llama-server 236.1%、personal-indexd 53.6%。
- 内存（22:51 快照）：llama-server WS 912 MB / Private 1,364 MB；personal-indexd WS 881 MB / Private 1,327 MB；queryd Private 490 MB；GUI Private 191 MB。
- D 盘剩余 66.07 GiB，10 min 内基本持平（索引写入与压缩回收抵消）。

### 46.4 错误与健康

- indexd：ERROR 0、WARN 17（均为 11-24/11-25 旧会话）、panic 0；heavy deferred/abandoned/failed = 0。
- llama-server /health = ok；queryd panic 累计 118，21:15:57 后无新增。
---

## 47. 23:01 检查点：吞吐 13.4/min，提交频率仍为任务数 3.6 倍（KI-2026-11-26-04）

### 47.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 22:51:13 | 18,644 | 17,427 | 146,689 |
| 22:56:14 | 18,578 | 17,494 | 147,137 |
| 23:01:14 | 18,511 | 17,561 | 147,688 |

- 22:51 到 23:01 完成 134 / 10 min = 13.38/min；20 min 13.43、30 min 13.97、60 min 14.05 /min。
- backlog 18,511；完成率 17,561 / 36,072 = 48.7%；按 13.4/min 约 23.0 h 剩余。

### 47.2 分类型（caption 侧车代理）

- 最近 10 min：video 2.90/min（约 20.7 s/个），photo 推导 10.48/min（约 5.7 s/张）。
- 最近 60 min：video 2.66/min、photo 11.39/min；分类型速率与 §46 一致，无退化。
- caption 文件累计 3,986，最近 10 min 新增 29。

### 47.3 提交/合并频率（KI-2026-11-26-04 持续）

- 最近 15 min（14:44-14:59 UTC）：save metas 726 次（48.4/min）、GC 726 次、Starting merge 159 次（10.6/min）、lexical segment governance 81 次（5.4/min）。
- 同期 heavy 完成约 200，提交次数约为任务的 3.6 倍，小段反复合并仍未收敛，已登记待修。

### 47.4 资源与健康

- CPU 最近 10 min：合计 286.8%（2.87 核），llama-server 234.1%、indexd 52.7%（瞬时峰值 85.5%）。
- 内存：llama-server WS 908 MB / Private 1,361 MB；indexd WS 878 MB / Private 1,322 MB；queryd Private 490 MB。
- D 盘剩余 66.06 GiB；llama `/health` = ok。
- indexd 最近 15 min 新增 WARN/ERROR 均为 0；queryd panic 累计 118 无新增。
---

## 48. 23:11 检查点：速率稳定 13.5/min，CPU 回落至 2.70 核

### 48.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 23:01:14 | 18,511 | 17,561 | 147,688 |
| 23:06:15 | 18,442 | 17,630 | 148,133（约） |
| 23:11:16 | 18,374 | 17,697 | 148,560 |

- 23:01 到 23:11 完成 136 / 10 min = 13.55/min；20 min 13.47、30 min 13.47、60 min 14.07 /min。
- backlog 18,374；完成率 17,697 / 36,071 = 49.1%；按 13.5/min 约 22.7 h 剩余。

### 48.2 分类型（caption 侧车代理）

- 最近 10 min：video 2.69/min（约 22.3 s/个），photo 10.86/min（约 5.5 s/张）。
- caption 累计 4,012；60 min 口径 video 2.64/min、photo 11.42/min，与近期检查点一致。

### 48.3 资源与健康

- CPU 最近 10 min：合计 270.4%（2.70 核），llama-server 221.2%（峰值 250.5%）、indexd 49.2%（峰值 62.5%）。
- 内存：llama-server WS 911 MB / Private 1,364 MB；indexd WS 892 MB / Private 1,334 MB；queryd Private 490 MB。
- D 盘剩余 66.06 GiB；最近 15 min save metas 692 次（46.1/min）、merge 152 次（10.1/min），提交放大问题（KI-04）持续。
- indexd 最近 15 min 新增 WARN/ERROR = 0；heavy 队列 16 并发保持满载，deferred/abandoned/failed = 0。
---

## 49. 23:21 检查点：13.8/min，caption 侧车格式复核无误

### 49.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 23:11:16 | 18,374 | 17,697 | 148,560 |
| 23:16:16 | 18,310 | 17,761 | 149,065（约） |
| 23:21:17 | 18,236 | 17,835 | 149,577 |

- 23:11 到 23:21 完成 138 / 10 min = 13.78/min；20 min 13.67、30 min 13.57、60 min 13.94 /min。
- backlog 18,236；完成率 17,835 / 36,071 = 49.4%；按 13.6/min 约 22.3 h 剩余。

### 49.2 分类型（caption 侧车代理）

- 最近 10 min：video 2.80/min（约 21.5 s/个），photo 10.98/min（约 5.5 s/张）。
- 60 min 口径：video 2.74/min、photo 11.19/min；分类型速率稳定，波动来自视频占比而非引擎退化。

### 49.3 caption 侧车完整性复核（纠正此前格式记录）

- 实际格式为：u32 块数 + 每块 8 字节头部（两段 f32/保留字段）+ u16 文本长度 + UTF-8 文本，并非此前记录的 u32 长度。
- 对最近 200 个 caption 文件解析：439 个块，空块 0、截断 0、尾部残留 0；每文件块数 1-8，文本长度 12-249 字节（中位 105）。
- 结论：VLM caption 写入无损坏，块数 >1 对应视频多关键帧段落。

### 49.4 资源与健康

- CPU 最近 10 min：合计 290.9%（2.91 核），llama-server 237.2%（峰值 251.6%）、indexd 53.7%（峰值 64.2%）。
- 内存：llama-server WS 910 MB / Private 1,363 MB；indexd WS 883 MB / Private 1,323 MB；queryd Private 490 MB。
- D 盘剩余 66.06 GiB；最近 15 min save metas 724 次（48.3/min）、merge 158 次（10.5/min），KI-04 提交放大未收敛。
- indexd 最近 15 min 新增 WARN/ERROR = 0；heavy deferred/abandoned/failed = 0。
---

## 50. 23:31 检查点：13.6/min；indexd Private 呈缓慢线性上升（约 9-12 MB/h），需持续观察

### 50.1 索引推进

| 时间 | heavy backlog | heavy_done | content_docs |
|---|---|---|---|
| 23:21:17 | 18,236 | 17,835 | 149,577 |
| 23:26:18 | 18,170 | 17,901 | 149,892（约） |
| 23:31:18 | 18,100 | 17,971 | 150,208 |

- 23:21 到 23:31 完成 136 / 10 min = 13.58/min；20 min 13.68、30 min 13.64、60 min 13.80 /min。
- backlog 18,100；完成率 17,971 / 36,071 = 49.8%；按 13.6/min 约 22.2 h 剩余。

### 50.2 分类型（caption 侧车代理）

- 最近 10 min：video 2.50/min（约 24.0 s/个），photo 11.08/min（约 5.4 s/张）。
- 60 min 口径：video 2.63/min、photo 11.18/min；video 速率的小幅下降对应本窗口视频批次占比升高，photo 端保持稳定。

### 50.3 内存趋势（934 个采样，07:42-23:24）

| 进程 | Private min/avg/max | 小时均值走势 |
|---|---|---|
| personal-indexd | 1,068 / 1,207 / 1,358 MB | 1,076 → 1,131 → 1,169 → 1,200 → 1,228 → 1,248 → 1,261 → 1,270 MB |
| llama-server | 1,295 / 1,300 / 1,304 MB | 全程平稳，波动 < 10 MB |

- indexd Private 自 08 时后以约 9-12 MB/h 缓慢上升，斜率逐小时略降（07→08 +55 MB 为启动预热段）。
- 该趋势暂未出现加速或锯齿外跳；与段数量增长（见 50.4）方向一致，倾向为段元数据/索引缓存增长，但仍列为潜在泄漏候选，索引结束后需观察是否回落。
- WS 波动区间 748-1,348 MB，属 Windows working-set 修剪，不代表真实占用。

### 50.4 索引段统计（KI-04 佐证）

| 索引 | 文件数 | 总大小 | <1 MB 文件 | 大小中位数 |
|---|---|---|---|---|
| object-index | 79 | 103.5 MB | 71 | 5.6 KB |
| content-index | 174 | 234.6 MB | 137 | 11.1 KB |

- 绝大多数段小于 1 MB，中位仅 5.6/11.1 KB，与 save metas 47.6/min、merge 10.4/min 的频繁小段合并一致。

### 50.5 资源与健康

- CPU 最近 10 min：合计 276.8%（2.77 核），llama-server 225.6%（峰值 283.0%）、indexd 51.2%（峰值 71.8%）。
- 内存快照：llama-server WS 912 MB / Private 1,364 MB；indexd WS 899 MB / Private 1,338 MB；queryd Private 490 MB。
- D 盘剩余 66.05 GiB；最近 15 min 新增 WARN/ERROR = 0；heavy deferred/abandoned/failed = 0。
## 51. 23:41 检查点：两类重任务与分类型平均速度

### 51.1 当前重任务只有两类

| HeavyKind | 对象 | 实际工作 |
|---|---|---|
| PhotoAnalyze | 图片 | force_rescan：解码 -> OCR -> PicoDet -> CLIP -> VLM caption |
| VideoAnalyze | 视频 | 容器解析 -> ffmpeg 抽帧(<=8) -> pHash 折叠(门限 8) -> 每帧 PicoDet + VLM |

- OCR / PicoDet / CLIP / VLM / ASR 都不是独立 heavy kind，而是上面两类任务内部的流水阶段。
- ASR 属于 light pass，VideoAnalyze 不会重跑 ASR。
- 定义见 crates/ps-engine/src/heavy.rs:36-51；HEAVY_BATCH = 16；VIDEO_VISUAL_SEGS_MAX = 64；KEYFRAME_CAPTION_MIN_HAMMING = 8。

### 51.2 分类型平均速度（caption 侧车代理 video）

| 窗口 | 总速率 | video | video 单任务 | photo | photo 单任务 |
|---|---|---|---|---|---|
| 10 min | 12.76/min | 1.99/min | 30.1 s | 10.76/min | 5.6 s |
| 20 min | 13.17/min | 2.24/min | 26.7 s | 10.92/min | 5.5 s |
| 30 min | 13.37/min | 2.43/min | 24.7 s | 10.94/min | 5.5 s |
| 60 min | 13.42/min | 2.59/min | 23.1 s | 10.83/min | 5.5 s |
| 120 min | 13.91/min | 2.77/min | 21.7 s | 11.14/min | 5.4 s |

- 稳定区间：photo 10.8-11.1/min（约 5.4-5.6 s/张），video 2.6-2.8/min（约 21.7-23.1 s/个）。
- 窗口越短 video 越慢，是因为 backlog 中视频占比在升高，不是引擎退化；photo 端基本恒定。

### 51.3 每小时吞吐（index.csv 全量回放）

| 小时 | 完成增量 | 速率 |
|---|---|---|
| 08 | 1,076 | 17.9/min |
| 10 | 1,071 | 17.8/min |
| 12 | 1,062 | 17.7/min |
| 15 | 1,049 | 17.4/min |
| 18 | 1,094 | 18.2/min |
| 20 | 926 | 15.4/min |
| 22 | 852 | 14.2/min |
| 23 (45 min) | 605 | 13.4/min |

- 上午约 18/min，下午开始单边下降，22 时后 13-14/min；与视频占比随时间上升一致。

### 51.4 剩余构成与 ETA 修正

- heavy 分母 36,071（普查 image+video 36,572 中有 501 个不进入 heavy，如解码策略拒绝）。
- 已完成 18,099 / 36,071 = 50.2%，剩余 17,972，in-flight 16，saturated=false。
- 本次会话新增 caption 3,703（总 4,102，会话前 399）=> video 已完成约 3,703。
- 剩余估算：video 约 4,550（25.3%），photo 约 13,422（74.7%）。
- 单类型外推：photo 13,422 / 10.83 = 20.7 h；video 4,550 / 2.59 = 29.3 h。
- 结论：此前按混合速率直接除得到的 22.2 h 偏乐观；由于剩余 backlog 比已完成部分更偏视频，真实剩余预计 24-30 h，后续每 10-15 min 复测修正。

### 51.5 资源与健康（23:41 采样）

- CPU 最近 10 min：合计 289.6%（2.90 核）；llama-server 241.1%（峰值 273.6%）；indexd 48.5%（峰值 56.6%）。
- 内存（MiB，与 watch.csv 同口径）：llama-server WS 870 / Private 1,302；indexd WS 845 / Private 1,262；queryd Private 468；GUI WS 194。
- D 盘剩余 66.05 GiB；本窗口新增 WARN/ERROR 0；indexd ERROR 0、panic 0、WARN 累计 17（均为 11-24/11-25 旧会话）。
- heavy deferred / abandoned / failed 均为 0；heavy_dropped_oldest = 0；extract_errors_session = 0。
- queryd panic 累计 118（KI-2026-11-26-01），stderr 自 21:15:57 起无新增。
- 运行时长 16 h 35 min，无重启、无崩溃。

## 52. 23:56 检查点：速率回升至 14.45/min，KI-04 提交粒度问题持续

### 52.1 队列

- heavy=17,754，heavy_done=18,317，in_flight=16，pending=0，saturated=false。
- 完成率 18,317 / 36,071 = 50.8%，剩余 17,754。
- content_docs=152,427（23:56），object_docs=38,486 不变；scan skipped_total=239。

### 52.2 分类型速度

| 窗口 | 总速率 | video | video 单任务 | photo | photo 单任务 |
|---|---|---|---|---|---|
| 10 min | 14.45/min | 2.89/min | 20.8 s | 11.56/min | 5.2 s |
| 20 min | 14.06/min | 2.79/min | 21.5 s | 11.27/min | 5.3 s |
| 30 min | 13.84/min | 2.59/min | 23.1 s | 11.24/min | 5.3 s |
| 60 min | 13.69/min | 2.68/min | 22.4 s | 11.01/min | 5.5 s |
| 120 min | 13.93/min | 2.74/min | 21.9 s | 11.19/min | 5.4 s |

- 23:41 的 12.76/min 已回升到 14.45/min，说明前一段下滑是视频批次占比波动，不是引擎退化。
- 稳定区间仍为 photo 约 11/min（5.2-5.5 s/张）、video 约 2.7/min（约 22 s/个）。

### 52.3 提交粒度（KI-2026-11-26-04 持续）

- 最近 15 min：save metas 741 次（49.4/min）、GC 741、merge 162（10.8/min）、lexical segment governance 76。
- 同期 heavy 完成约 217 个，提交次数约为任务数的 3.4 倍，与分段落盘结构一致。
- 段文件：object-index 61 个 / 105.0 MB（<1 MB 53 个，中位 2.6 KB，最大 28.1 MB）；content-index 210 个 / 241.4 MB（<1 MB 172 个，中位 23.7 KB，最大 33.1 MB）。
- object-index 文件数由 79 降到 61，说明 merge 在持续推进；中位段仍只有 2.6 KB，确认小段合并压力持续存在。

### 52.4 资源与健康

- CPU 最近 10 min：合计 292.4%（2.92 核）；llama-server 233.7%（峰值 246.1%）；indexd 58.6%（峰值 65.8%）。
- 内存（MiB）：llama-server WS 870 / Private 1,302；indexd WS 849 / Private 1,266；queryd Private 468。
- D 盘剩余 66.03 GiB；本窗口新增 WARN/ERROR 0；heavy deferred/abandoned/failed 仍为 0。
- indexd Private 小时均值：21 时 1,252、22 时 1,261、23 时 1,271（KI-05 增速维持约 9-10 MB/h）。
## 53. 00:01 检查点：VLM 单槽串行与 I/O 归属确认

### 53.1 队列

- heavy=17,681，heavy_done=18,390，in_flight=16，pending=0，saturated=false。
- 完成率 18,390 / 36,071 = 51.0%，剩余 17,681。
- content_docs=152,892（23:56 为 152,427，10 min +465）；object_docs=38,486 不变。
- generations：object 18,467 / content 18,373。

### 53.2 分类型速度（00:01）

| 窗口 | 总速率 | video | video 单任务 | photo | photo 单任务 |
|---|---|---|---|---|---|
| 10 min | 14.68/min | 3.29/min | 18.2 s | 11.38/min | 5.3 s |
| 20 min | 14.53/min | 3.14/min | 19.1 s | 11.38/min | 5.3 s |
| 30 min | 13.94/min | 2.76/min | 21.7 s | 11.18/min | 5.4 s |
| 60 min | 13.79/min | 2.71/min | 22.1 s | 11.08/min | 5.4 s |
| 120 min | 13.92/min | 2.69/min | 22.3 s | 11.23/min | 5.3 s |

- photo 稳定在 11.1-11.4/min（5.3 s/张）；video 随批次占比在 2.7-3.3/min 波动（18-22 s/个）。
- Caption 落盘速率：10 min 3.90/min、30 min 2.97/min、120 min 2.72/min；累计 caption 4,157。caption 速率明显低于 photo 完成率，说明并非每张图片都会产生 caption，需在健康性审计中确认门控条件。

### 53.3 VLM 单 slot 串行确认

- llama-server 启动参数：-t 4 --threads-batch 4 -c 8192 -np 1 --threads-http 1 --ctx-checkpoints 0 --cache-ram 0。
- /slots 仅返回 1 个 slot；60 s 采样 id_task 增量 662，busy 采样 7/13。
- 结论：VLM 请求完全串行，16 个 in_flight 的 heavy 任务中同时只有一个在调用模型；photo 5.3 s/张基本等于单次 VLM 调用耗时，其余并发被序列化等待。
- /metrics 返回 501 Not Implemented，该 llama.cpp 构建不支持 Prometheus 指标，只能通过 /slots 差分测量。

### 53.4 I/O 归属

- 探针 30.5 s：indexd Read 1.22 MB/s、Write 0.07 MB/s；llama-server Read/Write 均为 0（权重已在内存/缓存）。
- 采样时 ffmpeg 子进程数为 0，说明视频帧解码在短时批量爆发完成，进程级 I/O 计数窗口难以捕获峰值。
- 结论：indexd 进程自身 I/O 很低，大文件读取发生在 ffmpeg 子进程与 SMB 重定向器路径，后续需要按 ffmpeg 存在时段采样才能量化网络存储吞吐。
- 数据源确认：Z: = \\192.168.2.100\storage（DriveType 4 / SMB，NTFS，15.9 TB 总量，剩 2.1 TB）；W: = \\192.168.2.29\share。video 单任务 22 s 与网络随机读特性一致。

### 53.5 资源与健康（00:03）

- CPU 最近 10 min：合计 290.8%（2.91 核）；llama-server 235.6%（峰值 267.1%）；indexd 55.2%（峰值 73.1%）；GUI / queryd / searchd 均约 0%。
- 内存：llama-server WS 871 / Private 1,303 MiB；indexd WS 848 / Private 1,264 MiB；queryd WS 167 / Private 468 MiB；GUI WS 194 / Private 182 MiB；searchd 约 6 MiB。
- D 盘剩余 66.02 GiB；parse_failures=0；extract_errors_session=0；heavy_dropped_oldest=0；deferred/abandoned/failed 均为 0。
- 运行时长 16 h 57 min，无重启、无崩溃；queryd panic 累计仍为 118，无新增。

### 53.6 ETA

- 剩余 17,681；按当前 video 占比约 25% 估算，photo 约 13,300、video 约 4,400。
- photo 侧约 20 h，video 侧约 27 h，混合后预计 24-29 h 完成。## 54. 00:11 检查点：caption 计量口径更正 + heavy 瓶颈根因定位（单 worker 串行）

### 54.1 对 §53.2 caption 速率的更正

- §53.2 的 "caption 速率 2.7-3.9/min" 实际统计的是 caption sidecar 分片文件数，不是 caption 条数，且该 sidecar 只由 VideoAnalyze 写入：照片 caption 走内容索引 segment（index-only body），不落 sidecar。
- 正确口径（00:12 解析全部 .bin，按 captions.rs 编解码格式）：4,169 个块（=4,169 个视频）、9,306 条 caption、平均 2.23 条/视频、坏块 0。
- 行数分布：1 条 965、2 条 2,041、3 条 874、4 条 135、5 条 44、8 条 106、其余（6/7/9）4 个。
- 结论：keyframe 采样上限 8 帧，pHASH 门限 8 把静止镜头折叠掉，平均只保留 2.23 个可描述场景，符合 KeyframeCaptionGate 设计，不是丢帧故障。
- 视频 caption 写入速率与视频完成速率一致（近 10 min：32 块 / 81 条，视频 3.00/min），说明每个完成的视频都正常落了 caption。

### 54.2 VLM slot 实测（120 s，0.2 s 轮询 /slots）

- 完成 31 个请求 / 120 s = 15.5 请求/min；占用区间 median 2.2 s、p90 2.5 s、max 3.5 s。
- slot 忙碌比 56%，空闲 44%。
- 推论：VLM 不是当前吞吐瓶颈；单次调用远低于此前按 photo 总时延估算的 5.3 s。

### 54.3 吞吐瓶颈根因：heavy 执行器只有 1 个线程

- crates/ps-engine/src/lib.rs:4410 只 spawn 一个 `ps-heavy-worker`；heavy.rs:526-536 在批次内 `for job in jobs.jobs() { sink.apply(job, plane) }` 顺序执行。
- `HEAVY_BATCH = 16` 只摊薄会话打开成本，不提供并发；in_flight=16 表示"已交给该线程的 16 个任务"，不是 16 路并行。
- 实测算术自洽：photo 墙钟 5.4-6.1 s ≈ VLM 等待 2.2 s + OCR/PicoDet/CLIP/解码/提交约 2.5-3 s + SMB 读等待；单线程吞吐 60/5.5 ≈ 10.9/min，与观测 9.9-11.4/min 一致。
- 资源侧证据：总 CPU 2.91 核/16 逻辑核，indexd 仅 0.55 核，VLM 0.56×4 线程；算力与模型都还有大量余量，限制完全来自单线程串行 + 线程在 VLM 等待期间的阻塞。
- 可行但需批准的优化路径（未实施）：
  1. 流水化：在同一 worker 内让 OCR/CLIP/PicoDet 与 VLM 重叠（VLM 调用期间线程做下一张的解码与特征），理论约 1.5-1.7x。
  2. `-np 2` 双 slot + ≥2 个 heavy worker（需 OCR/CLIP 会话各自独立，避免 mutex 串行），理论 2-3x，但内存与 CPU 会抬升，必须回到资源预算评估。
  3. 保持现状：符合"低资源个人搜索引擎"定位，代价是剩余 17.5k 需 24-29 h。

### 54.4 队列与速率（00:11）

- heavy=17,552，heavy_done=18,519，完成率 51.3%，剩余 17,552；in_flight=16，pending=0。
- content_docs=153,519（00:01 为 152,892，10 min +627）；object_docs=38,486 不变。
- 分类型：10 min 12.88/min（video 3.00/min 20.0 s、photo 9.88/min 6.1 s）；60 min 13.67/min（video 2.76/min 21.7 s、photo 10.91/min 5.5 s）；120 min 13.87/min。
- 近 10 min photo 单张 6.1 s 略高于 60 min 均值 5.5 s，属批次噪声，无退化趋势。

### 54.5 资源与健康（00:11）

- indexd WS 853 / Private 1,268 MiB（KI-05 斜率维持约 10 MB/h）；queryd Private 468 MiB；searchd 2 MiB。
- D 盘剩余 66.01 GiB；parse_failures=0；extract_errors_session=0；heavy_dropped_oldest=0；saturated=false。
- 日志：本窗口无新增 WARN/ERROR；queryd panic 累计 118 无新增；无重启、无崩溃。
## 55. 01:36 检查点：索引持续进行 + 相似组缺失定性

### 55.1 索引（01:36:35，`_tmp/monitor/index.csv`）

- object_docs=38,445（稳定）；content_docs=160,533（01:26 为 159,614，10 min +919）。
- pending=0；heavy=16,404、heavy_in_flight=16、heavy_done=19,655；heavy_enabled=true；census_settled=true。
- parse_failures=0、extract_errors_session=0、heavy_dropped_oldest=0、sample/heavy_backfill=done。
- 两个 root：`W:\downloads\complete\other` 2,208 文件；`Z:\Library\电影\Other` 36,234 文件；skipped_total=240（roots may nest）。
- 速率维持约 13-14/min，剩余 16.4k 对应约 19-20 h；无退化趋势。

### 55.2 资源取向确认

- 用户 01:40 明确："这不是瓶颈，这是特性"——桌面搜索引擎不应在 CPU/RAM 上给用户造成任何索引负担。
- 因此 KI-2026-11-27-01（heavy 单线程串行、VLM 忙 56%）保留为**by design**记录，不实施双 slot / 双 worker 的激进方案；后续只做不增资源的分类型耗时直方图（KI-2026-11-26-02）。

### 55.3 新问题：相似版本组没有树状展开（本轮待修复）

- 现象：结果行只有 duplicate（同内容重复）徽标可展开；similar（相似）徽标 `另有 N 个相似版本` 为纯展示，无箭头、不可点击、无子行、无右键动作，与同内容重复组的行为不一致。
- 结构原因：`SearchHit.similar` 只有 u16 计数，无 token/sample；`Request::SimilarTo` 存在但 GUI 未接入；`CopyGroup` 只承载 duplicate 的"同 objectId 多路径"子行。
- 语义差异（必须区分）：duplicate 子行 = 同一 objectId 的不同路径；similar 子行 = `FindSimilar` 返回的**不同 objectId 的独立文件**。批量删除相似版本是破坏性操作，确认框必须逐条列路径并明写"相似（非同一文件）"。
- 已记录为 KI-2026-11-27-02，本轮实现。
