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
