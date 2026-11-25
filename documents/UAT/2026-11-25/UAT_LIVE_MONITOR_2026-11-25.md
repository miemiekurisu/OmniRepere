# OmniRepere staging 实机验证 — 实时监控记录 (2026-11-25)

会话: 当前实例 07:35:37 启动 (indexd 130216 / queryd 90776 / searchd 88136 / OmniRepere 88400)
数据根: _tmp/staging/OmniRepere/Release/data   日志: data/logs/indexd.log (UTC, 本地=UTC+8)
监控进程: 资源采样 PID 106564 (30s x 480) / 状态监视 PID 130248 (60s x 240)

## 1. 任务进度
pending=0 census_settled=true sample_backfill=done parse_failures=0 heavy=0 heavy_enabled=false
object_docs=38495 content_docs=43101 generations object=53 content=13
scan expected_total=38745 skipped_total=252

## 2. 轻任务跳过明细 (独立遍历复核, 与守护进程 100% 吻合)
W:\downloads\complete\other  skipped=25  (8 个点前缀目录 + 17 个 JDownloader .parts)
Z:\Library\电影\Other        skipped=227 (163 macOS AppleDouble ._* + 41 .DS_Store + 20 点前缀目录 + .gitattributes + .SMBDelete* + 1 其他)
合计 252 = 100% 「名字以 . 开头」策略跳过。denied=0 符号链接=0 排除规则命中=0 max_files/max_depth 截断=0

## 3. 索引时长 (基于文件 mtime 硬证据, 非日志尾部时间)
roots registered 07:55:58 / 07:56:39 -> 最后一次平面提交 12:46:19
wall ~= 4h49m40s (17380s); 38493 files => 2.21 files/s (133 files/min)
indexd 累计 read 97.4 GB (走 SMB) => ~5.6 MB/s
直方图 (previews+textstore+segments 写入):
  08:00-08:29 仅 96 文件; 08:30-08:59 零写入 (约 30 分钟扫描期, 无任何产出/日志)
  09:00 起稳定 ~1200-1500 文件/10min; 11:20 凹陷 703
注: engine.redb 最后写 13:49:39, 无日志伴随 => 「完成时刻」无法精确证明

## 4. 报错盘点
indexd.log: 493 INFO / 17 WARN / 0 ERROR;  daemon.log, queryd.log 无错误
17 WARN 全部为视频单遍抽取降级: 15 全拒 (media rejected by the single-pass extractor),
  2 部分恢复 (h264 "Error splitting the input into NAL units", keyframes=8 cues=0 samples=0)
2 INFO 图片解码被策略拒绝: DVD1TRG-078A.jpg 8920800 px, RHJ-068B.jpg 10378760 px (上限保护, 正常)
extract_errors_session=1 与 17 条 WARN 口径不一致 (见问题日志 O-2)
明细: _tmp/uat/monitor-live/content-quality-ledger.txt

## 5. 资源占用
空闲 (14:48-14:49 采样):
  personal-indexd  WS 86.6 MB / Private 74.1 MB / 26 线程 / 308 句柄 / CPU +0.4s per 66s (0.6% 单核) / SMB 读 ~40 KB/s 持续
  personal-queryd  WS 35.2 MB / Private 16.5 MB / 14 线程 / 215 句柄
  personal-searchd WS 7.2 MB  / Private 2.1 MB  / 1 线程
  OmniRepere GUI   WS 214.8 MB / Private 197.8 MB / 45 线程 / 1487 句柄
  系统内存占用 61.7%, 可用 ~24.9 GB
GUI Private 增长: 190.1 MB(14:07) -> 197.8 MB(14:49) = +7.7 MB / 42min, 需持续观察是否泄漏

## 6. 查询延迟 (CLI 端到端 wall, 含 ps.exe 进程启动; 8 次/词)
高跟鞋 p50 28.5ms p95 59.2ms | 猫 p50 48.6 p95 63.7 | 电脑 p50 31.8 p95 33.6 | 黑丝 白丝 p50 31.5 p95 37.0
守护进程内部延迟 (前一轮 bench, top-k 20): 高跟鞋 10.7ms / 猫 37.7ms / 电脑 7.8ms => CLI 开销 ~15-25ms

## 7. 功能抽查 (真实数据)
AND 语义: 黑丝=1500 白丝=276 黑丝+白丝=15 (交集成立)
用户此前报告的重复未合并对已修复: group 555acedf... n=2
  Korea\13 伪娘...\13 伪娘....mp4 与 zhcn\13 伪娘...\13 伪娘....mp4 同组, 折叠行 duplicates=1, group/also 齐备
dup-plane revision=25 groups=1918 metas=4121 similar=563 bytes=1070142 truncated=false skipped_rows=0
索引磁盘占用 26689 文件 457.5 MB (~12.2 KB/文件); 最大平面 previews 24911 文件 256.0 MB

## 8. 问题日志 (只记录, 不当场改)
O-1 进度可观测性缺口: 长时间 ingest 期间 indexd.log 无周期性心跳; resource governor 仅在状态
    跃迁时打印 (21h 仅 42 条); 08:30-08:59 三十分钟零产出且零日志; 12:46 之后 redb 仍在写但无日志
O-2 extract_errors_session=1 与 17 条视频降级 WARN 口径不一致, 无法量化内容覆盖率损失
O-3  lanes 优先级: config.toml [index].l2=false, 但 queryd 启动时从 indexd 采纳 l2=true
    —— engine.open 时 load_analysis_lanes() 读持久化平面, 已保存的 GUI 设置静默覆盖 config.toml
    (test: saved_analysis_lanes_win_over_config_seed)。当前有效值 lanes l2=off, 说明中途被改写过,
    而 SetAnalysisLanes 无任何日志 => 「配置文件不是权威来源」+「车道变更不可审计」
O-4 网络根 watcher: watch="journal" 在 SMB 上回落 journal-fallback-native (USN journal 仅本地卷),
    状态显示 "no journal / native watcher up" 表达正确, 但 config 里仍写 journal, 用户无从得知真实语义
O-5 持续 SMB 读 ~40 KB/s (5min 轮询遍历 3352 目录), 夜间/NAS 休眠场景需评估
O-6 磁盘: D: 仅剩 26.29 GB (4.4%), 仓库在此; _tmp/target 8.99 GB + _tmp/build 2.62 GB 为可回收项

## 9. 当前有效车道与模型
lanes l2=off clip=off frames=on asr_seconds=600 concepts=on
models ready 0/6 (本轮为「不接模型的新用户」基线, 有意为之)
heavy_enabled=false 与 l2 车道关闭一致, heavy_done=0

---

# Rev 2 — 15:00-15:25 追加取证（只读监控，未改任何 production code / 未重启实例）

## R2.1 空闲 I/O 定性完成：持续读走网络，不是本地盘，也不是 5min 轮询突发
1s 粒度 WMI ReadTransferCount 采样 (14:58:33-14:59:35, 40 个样本):
  每秒都有读数, 无空档, 稳态 ~60 KB/s; private 65.39 MB 全程恒定, 句柄 308 全程恒定
PerfCounter 三方对照 (15:15 前后):
  \Process(personal-indexd)\IO Read Bytes/sec      = 45.4 KB/s
  \PhysicalDisk(1 d: e:)\Disk Read Bytes/sec       =  2.0 KB/s (本地盘几乎为零)
  \Network Interface(Wi-Fi 6 AX201)\Bytes Received = 41-75 KB/s
  \Process(personal-indexd)\IO Read Operations/sec = 20.5 ops/s (=> ~2.9 KB/op)
  结论: 20.5 ops/s x 2.9 KB = 纯元数据/目录级操作, 非文件内容读取; 流量落在 Wi-Fi 到 NAS
量化影响: ~40-60 KB/s 永久持续 = 3.4-5.2 GB/天 NAS 流量, 且阻止 Wi-Fi 省电与 NAS 盘休眠

## R2.2 排除「reconcile 全树 pass 占满」假设（修正前一轮猜测）
代码事实链:
  crates/ps-config/src/lib.rs:286    reconcile_cadence_secs 默认 3600 (staging config 未覆盖)
  apps/ps-indexd/src/main.rs:77      -> IndexerConfig.reconcile_cadence
  crates/ps-engine/src/indexer.rs:1473-1477  needs_reconcile(): now - last >= cadence
  crates/ps-engine/src/indexer.rs:1861-1863  last_reconcile 在 pass 成功结束时才重置
=> 相邻两轮 pass 的间隔 = pass 耗时 + 3600s
实测 pass 边界: engine.redb mtime 13:49:39 -> 14:51:25 = 3706s => pass 耗时 ~= 106s
=> 全树 reconcile pass (38745 文件) 占空比仅 ~2.9%, 不是持续 40 KB/s 的来源
副产物(已确认为真问题): 一个成功且完整的 reconcile pass 不打印任何日志,
  但会经 state_set_root 清 needs_reconcile 而写 engine.redb
  => 「每小时 redb 被写一次 + 日志零输出」由此完全解释, 属 O-1 心跳缺口的具体成因

## R2.3 可证伪预测（待验证, 用于确认 pass 周期模型）
由 14:51:25 边界外推: 下一轮 reconcile pass 约 15:51:25 开始, 约 15:53:11 结束
预测特征: 该 106s 窗口内 indexd 读操作率应从 ~20 ops/s 突增至数百 ops/s,
          且 engine.redb mtime 在 pass 结束时更新, indexd.log 仍零输出
红蓝判定: 若窗口内未见突增 => R2.2 的周期模型需重做, 40 KB/s 另有来源

## R2.4 当前最强嫌疑：SMB 上的递归原生 change notification
日志: 两个 root 均 watch="journal-fallback-native" (SMB 无 USN journal, 回落 native RDCW)
支持证据: indexd 仅 26 线程 / 308 句柄 => 不可能是逐目录挂 watch
          (notify Windows 后端对 RecursiveMode::Recursive 用单棵子树句柄, 每 root 1 个)
          句柄数 40s 内完全不变 => 读发生在已注册句柄上, 而非反复 open/close
          与 RDCW-over-SMB 的已知行为一致: 递归变更通知使重定向器持续维持/校验目录状态
反证缺口: daemon 未暴露 watcher 事件计数器 (index-status 无 events 字段), 无法直接归因
需要的判定实验(会重启后端, 必须用户授权): 临时把 watch 改为 poll 或摘掉一个 root,
          观察 40 KB/s 是否消失; 或在同一 tree 上跑纯 RDCW 探针做对照

## R2.5 新发现 O-7：GUI Private 内存单调增长（疑似与设置页状态刷新相关）
连续 41+16 个采样, Private 无任何一次回落:
  14:32:16 194.5 MB -> 15:06:03 200.9 MB -> 15:21:59 203.8 MB
  斜率 ~11 MB/h (两段独立测算 11.0 / 10.9 MB/h, 高度线性)
非句柄/线程泄漏: 线程恒 45; 句柄 1487 -> 1485 (略降, 会波动)
非用户操作驱动: 每 33s 增量恒定 0.1-0.2 MB, GUI 每 33s dCPU 恒 0.1-0.2s (约 0.45% 单核)
当前 GUI 状态: 主窗与「OmniRepere 设置」两窗 visible=True, 均非前台; GUI 另有 3.9 read ops/s 稳态小读
外推: ~271 MB/天, ~1.9 GB/周 —— 对常驻桌面程序不可接受, 需定位是否定时器驱动的分配未释放
待验证 A/B: 关闭设置窗口后斜率是否归零 (用户此前反馈「点了刷新才更新状态」, 刷新路径是首要嫌疑)

## R2.6 新发现 O-8：object_docs 与逐根 files 之和对不上 2 个
逐根账目自洽: #1 expected 2274 - files 2249 = 25 = skipped(25)
              #2 expected 36471 - files 36244 = 227 = skipped(227)
但 2249 + 36244 = 38493, 而 object_docs = 38495 (+2), 无字段可解释该差值
(header 自带 "(roots may nest)" 提示, 但嵌套应使 object_docs <= files 之和, 方向相反)

## R2.7 本时段健康状态（无回归）
索引面完全静置: 14:42-14:53 每 60s 采样, generations object=53 / content=13 零变化,
  pending=0 heavy=0 census_settled=true parse_failures=0 全程不变
日志零新增: indexd.log 最后一条仍是 12:46:19 本地; 无新 WARN/ERROR; 日志文件 72714 B 未增长
daemon.log / queryd.log 无错误
磁盘: D: 26.28 GB free (与 14:50 一致, 无消耗趋势)
indexd 内存无泄漏: Private 74.1 -> 65.4 MB (14:51 pass 后下降并稳定), 属 Windows 修剪
仓库状态(前一轮遗留, 本轮未触碰): 10 个文件已修改未提交 + third_party/llama.cpp/ 未跟踪
监控进程: 资源采样 PID 106564 (至~18:32) / 状态监视 PID 130248 (至~18:42) /
          细粒度 pass+GUI 探针 PID 11772 (10s x 700, 至~17:04)

---

## R4. 16:00-16:10 复核：推翻 R3 第 3 条，并对 40 KB/s 连续读重新归因

### R4.1 工具/路径更正
- engine.redb 真实路径是 data\engine-state\engine.redb（41,947,136 B，固定大小原地写）。R3 期间 io-now 探针写成 data\engine\engine.redb，len=0 属探针自身 bug，非文件异常。
- redb-sentinel.ps1（2s 粒度）路径正确且存活，写入事件零遗漏。

### R4.2 redb 写入完整序列（sentinel 实测）
| # | 写入时刻 | 与上一次间隔 |
|---|---|---|
| 1 | 13:49:39 | - |
| 2 | 14:51:25 | 3706 s |
| 3 | 15:30:49 | 2364 s（孤立写入，未归因） |
| 4 | 15:53:08 | 与 #2 相隔 3703 s |

3706 s / 3703 s 两次只差 3 s，而 reconcile_cadence_secs 默认 3600（crates/ps-config/src/lib.rs:286）。差值 103-106 s 即一次全树对账 pass 的时长（38745 文件 => ~373 files/s）。

### R4.3 结论更正：不存在"reconcile 首尾相接 / 索引器永不空闲"
R3 第 3 条作废。代码级证据（只读，未改 production code）：
- crates/ps-engine/src/indexer.rs:1625-1631 pass 入口先清 reconcile_requested 与 pending.overflow（并先做 parked-offline 早退）。
- indexer.rs:1840-1864 仅在 !deferred 时清持久化 root.needs_reconcile，并把 last_reconcile 置为 **pass 结束**时刻 => 相邻两次 redb 写入间隔 = cadence + pass 时长，与实测 3703/3706 s 吻合。
- 能重新置位的全部生产路径都要求"有事发生"，且已逐条实测排除：
  - pending 溢出 indexer.rs:1544-1546（cap 50000）=> 实测 pending=0（14:42 与 15:58 两次）。
  - pass 失败重挂 crates/ps-engine/src/service.rs:499-503 必打 WARN "indexer pass failed; reconcile re-armed" => 12:46 之后日志 0 行。
  - truncated / empty-scan 重挂 indexer.rs:1700、1761 同样必打 WARN => 无。
  - ps.exe CLI 只读（index-status/status/doctor 反复调用，mtime 纹丝不动）。

### R4.4 40 KB/s 连续 SMB 读的重新归因
30.5 s 精确采样（personal-indexd, pid 130216）：

| 指标 | 实测 |
|---|---|
| CPU | 0.61% 单核（0.04% 全机 16 逻辑核） |
| read | 1213 KB / 846 ops（39.8 KB/s、27.7 ops/s、1.43 KB/op） |
| write | 5.3 KB |
| WS / Private | 86.7 MB / 73.4 MB |
| 句柄 | 308（恒定） |

关键：目录枚举走 IRP_MJ_DIRECTORY_CONTROL，**不**计入 ReadTransferCount/ReadOperationCount；而 ReadDirectoryChangesW 本质是 READ IRP，其完成**会**计入。"每 ~1.4 KB 一次完成 + 近零 CPU + 句柄恒定"与 SMB 变更通知流量吻合，与全树走查不吻合（全树走查在这两个计数器上几乎不可见）。

=> 稳态 3.4-5.2 GB/天 SMB 读的真实来源是**实时监听通道**（NAS 侧改动经 RDCW 通知），不是重复扫描。

### R4.5 修正后的真实影响（仍属产品级问题，但性质不同）
- 网络根目录上的实时监听是**永久**流量与功耗源：索引 100% 完成后仍 ~27 通知/s，永不收敛 => NAS 无法休眠、Wi-Fi 省电失效、笔记本电池受损。竞品在本地盘用 USN 日志（近零流量），网络目录普遍退化为周期对账；本项目两个 root 均为 journal-fallback-native（indexd.log:111-112），没有"网络目录降频/关闭实时监听"策略。
- 观测缺口（诊断能力，非正确性）：index-status/doctor 不暴露 watcher 事件速率、last_reconcile 时刻、最近一次 pass 时长；对账 pass 正常完成不打 INFO => 无法区分"空闲"与"正在全树对账"。本轮只能靠外部 redb mtime + 进程计数器反推。

### R4.6 可证伪预测（已挂 10 s 粒度采样 pass-capture.csv）
下一次 redb 写入应为 15:53:08 + 3703 s ≈ **16:54:51 +/-15 s**；pass 起点应落在 16:53:07 前后，期间 cpuPct 由 ~0.44% 抬升、句柄数抖动。命中即证明"cadence + pass 时长"模型成立。

### R4.7 O-7 GUI 内存增长继续（无回落）
204.6 MB(15:26) -> 205.7(15:34) -> 209.8 MB(15:56) => **+10.4 MB/h 单调**；线程恒 45、句柄恒 1487 => 非句柄/线程泄漏，是托管堆/位图缓存增长。首要嫌疑仍是设置页状态刷新路径。

### R4.8 其他
- index-status 与 14:42 完全一致（object_docs=38495 / content_docs=43101 / expected=38745 / skipped=252 / hashes=31204c+0r / gen object=53 content=13）=> 索引结果零变化，无静默重写。
- doctor ok，daemon ok protocol=0.40，uptime 30695 s。
- models ready 0/6：符合本轮"全新用户不接模型"基线，非故障。

---

## R5. Rev-5 复核（本地 16:12–16:35，纯观测，未干预实例）

### R5.1 进程与会话连续性
- 四个进程全部为 07:35:36–07:35:37 启动的同一会话，至 16:20 已连续 **8 小时 45 分**，无崩溃、无重启、无子进程漂移：`OmniRepere.exe` 88400 / `personal-indexd.exe` 130216 / `personal-queryd.exe` 90776 / `personal-searchd.exe` 88136。
- 无 `llama-server.exe`。与 `models ready 0/6`、`heavy_enabled=false` 一致，即本轮是用户有意要求的"新用户不接模型"基线，深度分析通道按设计未启用（不是故障）。

### R5.2 日志与错误面
- `data/logs/indexd.log` = 510 行 / 72,714 B，mtime 仍为 **12:46:19**，此后 **0 新增行**，即 12:46 之后没有任何 WARN/ERROR，也没有触发任何降级、截断、失败重挂路径。
- 全部 19 条 WARN/declined 记录都落在索引窗口（本地 07:59–12:32），构成：
  - `single-pass video fan-out degraded` **15** 条（`error=media rejected by the single-pass extractor`）
  - `video fan-out partially recovered` **2** 条
  - `photo decode declined by policy` **2** 条（INFO，策略拒绝，跳过像素 lane）
  - 结论：**零解析错误、零 IO 错误、零 panic**；所有告警都是媒体解码策略拒绝，属预期门控而非缺陷。
- `extract_errors_session=1` 与上述窗口一致（单文件抽取失败计数）。
- 索引期治理动作计数：`save metas` 136、`Starting merge` 35、`duplicate plane published` 25（最终 revision=25 / groups=1918 / metas=4121 / similar=563 / truncated=false / skipped_rows=0）。

### R5.3 索引状态静态一致性（与 14:42 完全相同）
- `index-status`：object_docs=38,495、content_docs=43,101、expected=38,745、skipped=252、parse_failures=0、pending=0、heavy=0、heavy_in_flight=0、heavy_done=0、census_settled=true、generations object=53 / content=13、hashes 31,204c/0r。
- 60s 采样的 `status-timeline.csv` 从 14:42 到 16:18 全部字段零变化 ⇒ 索引已完全收敛，GUI 查询不产生任何写副作用（复核 R3 结论）。

### R5.4 GUI 内存泄漏——已定量（本轮最重要结论）
- 采用 `gui-win-samples.csv` 61s 粒度长程序列，n=240，窗口 12:18:47 → 16:22:18（4.058 h）：
  - 私有内存 170.1 MB → 214.5 MB，**+44.4 MB**
  - 最小二乘斜率 **+10.984 MB/h**，**R² = 0.9999**
  - **240 个采样点中负增量个数 = 0**（严格单调，无任何回落）
  - 单步最大增量仅 +0.30 MB，分布均匀 ⇒ 时间驱动，而非用户动作驱动
- 同一进程 `OmniRepere.exe` 线程数恒 45、句柄数恒 1487（10s 粒度 405 点）⇒ 不是句柄/线程泄漏，是**纯堆持有**。
- GUI 侧 **零磁盘写入**（12:46 之后 `data/` 目录只有 `engine.redb` 被 indexd 写过），且诊断记录器 `omni::diag::LatencyLog` 为 env 开关（`OMNIREPERE_GUI_DIAG`）且默认关闭 ⇒ 排除"日志缓冲在内存里无界增长"这一解释。
- 与索引活动无关：同一窗口内 indexd 私有内存从 102.5 MB 降到 73.4 MB，GUI 仍严格等速上升 ⇒ 泄漏源在 GUI 内部定时器/常驻回调，而不是索引回推。
- 影响外推：约 **264 MB/天**、**1.9 GB/周**。quick search GUI 虽为按需唤起，但用户实机验证已证明它实际常驻整个桌面会话，这违反 AGENTS.md 的 bounded RAM 原则，属发布前必修项。
- 候选（仅阅读代码定位，未改动）：`MainWindow.cpp` 内 `DispatcherQueueTimer` 集群（`beatTimer` 已被 diag 开关排除，其余 `busyTimer/hoverTimer/collapseTimer/marqueeTimer/scrollSettleTimer/announceTimer/toastTimer/revealTimer/refitTimer/renderTimer` 及设置页刷新路径待逐一验证）。需 ETW/VirtualAlloc 级堆轨迹，非监控可判定。

### R5.5 空闲基线（索引收敛后）
- `personal-indexd.exe`：CPU **0.5% 单核**（15s 精确差分）、Private 73.4 MB、WS 86.7 MB、句柄 308 恒定；持续读 **约 40 KB/s / 28 ops/s**，与 R4.3 监听通知流量结论一致。
- `OmniRepere.exe`：CPU **0.2% 单核**。
- 索引完成后 indexd 私有内存由 102.5 → 73.4 MB（-28%）⇒ 索引期工作集回收有效。

### R5.6 预览磁盘缓存有界性验证（AGENTS.md §37 正例）
- 常量：`PREVIEW_CACHE_BYTES = 256 MiB`、`PREVIEW_MAX_ENTRIES = 32,768`、`PREVIEW_MAX_ENTRY_BYTES = 512 KiB`、LRU（`crates/ps-engine/src/preview.rs:24-26`）。
- 实测 `data/previews` = **24,911 个条目 / 256.0 MiB / 均值 10.5 KB** ⇒ 已精确压在字节上限，字节 cap 先于条目 cap 生效，上限逻辑在生产路径确实起作用。
- 15:27:40 → 16:32:52（65.2 min）用户实际使用窗口内：**淘汰 0 次、重建 0 次、条目数不变** ⇒ 该窗口无 LRU 抖动。
- 风险备注（不改代码，仅记录）：按 10.5 KB/条换算，字节 cap 约在 **2.5 万个媒体文件**处饱和；语料超过该规模后浏览将触发缩略图重建（重复解码）。另外 24,911 个条目平铺在单一目录，无分片。

### R5.7 测量自身污染排查
- 早期遗留采样器（PID 131832 / 14884 / 68208）历史累计 CPU 分别为 501.9s / 24s / 6.4s，但 15s 精确差分窗口内均为 **0.0% CPU**（处于 sleep 节拍）⇒ 不污染本轮读数，故保留其历史数据而未终止。
- 当前有效采样器：`resource-sample`(30s×480)、`live-monitor`(60s×240)、`redb-cadence`(10s×700)、`redb-sentinel`(2s×3000)、`pass-capture`(10s×420)。

### R5.8 磁盘与产物体积
- D: 可用 **26.1 GB**（与上一轮持平，本轮无消耗趋势）；C: 55.3 GB、Z: 1.99 TB。
- staging 索引 `data/` 合计 **0.45 GB / 26,689 个文件**：`previews` 256.0 MB、`object-index` 101.2 MB、`textstore` 28.9 MB、`content-index` 28.0 MB、`engine-state` 40.0 MB（固定长度原地写）、`segments` 1.1 MB、`dup-plane` 1.7 MB、`business`/`timeline` 各 0.2 MB。
- 对 38,745 文件语料，索引自身（不含 previews）约 **199 MB**，即 ~5.1 KB/文件。

### R5.9 待验证预测（R4.6）
- 由 redb 写入序列 13:49:39 / 14:51:25 / 15:30:49 / 15:53:08 与 `reconcile_cadence_secs=3600` 推出的模型：下一次写入应落在 **16:54:51 ±15s**，对应全树 pass 起点约 16:53:07。
- 观测手段：`redb-sentinel`（2s 粒度）+ `pass-capture`（10s 粒度，pass 期间 indexd CPU% 应从 ~0.44% 抬升且句柄抖动）。结果将如实记录，无论是否命中。

---

## R6. R4.6 预测验证——**命中**，并发现第二个未归因写入者

### R6.1 预测 vs 实测
| 项目 | R4.6 预测 | 实测 | 偏差 |
|---|---|---|---|
| 下一次 redb 写入 | 16:54:51 ±15s | **16:54:52** | +1 s |
| 对应全树 pass 起点 | ≈16:53:07 | 16:53:08–16:53:19 之间（0.44% → 5.17% 阶跃） | ≤ 12 s |
| pass 时长 | ≈104 s | 105 s（16:53:07 → 16:54:52） | +1 s |
| 写入间隔 | 3703 s | 3704 s（15:53:08 → 16:54:52） | +1 s |

- 完整 A 序列（reconcile pass 完成写盘）：13:49:39 / 14:51:25 / 15:53:08 / 16:54:52，相邻间隔 **3706 / 3703 / 3704 s**（σ ≈ 1.5 s）。
- 结论：R4 的"写入间隔 = `reconcile_cadence_secs`(3600) + 一次全树 pass 时长(≈104 s)"模型成立，误差 1 秒。R3 第 3 条（索引器永不空闲、reconcile 首尾相接）**确认作废**：pass 之间是 3600 s 真空闲。

### R6.2 pass 期间的资源剖面（10 s 粒度，首次完整捕获）
- CPU（单核百分比）：0.44 → 阶跃 **5.17**（16:53:19）→ 持续 3.4–4.6 约 100 s → 写完 16:55:05 回落到 0.44。
- indexd 私有内存 73.4 → 峰值 **77.2 MB**（+3.8 MB），WS 86.7 → **89.0 MB**（+2.3 MB）；句柄 308，pass 期间仅 308↔309 抖动。
- pass 结束后 16:56:51 出现一次回收：私有 **64.6 MB** / WS **78.6 MB**，比 pass 之前（73.4 / 86.7）**再低 8.8 / 8.1 MB** ⇒ 全树 pass 的工作集能彻底归还，无残留。
- 读字节流全程平坦（397–506 KB / 10 s，280–350 ops），pass 期间**没有**读放大 ⇒ 全树枚举走 `IRP_MJ_DIRECTORY_CONTROL`，不计入 `ReadTransferCount`，与 R4.3 归因一致。
- GUI 在整个 pass 期间无扰动：私有 220.4 → 220.9 MB 仍按自己的等速走，线程 45 / 句柄 1485–1487 不变。

### R6.3 新发现：独立的第二个小时级写入者（B）
- 事件：**16:31:02**（另 15:30:49），与 A 序列不同相。15:30:49 → 16:31:02 间隔 **3613 s**。
- 资源剖面与 A 明显不同：CPU 0.29 → **2.66 / 2.22**，持续约 **25 s** 即回落；私有内存与 WS **零增长**（73.4 / 86.7 全程不动）；句柄无抖动；日志 **0 新增行**。
- 判定：B 是一次**轻量小时级状态提交**，不是全树 pass，也不是模型/深度分析（`heavy_enabled=false`）。
- 已排除的候选：`omni::diag::LatencyLog`（env 开关，默认关闭，且 GUI 无磁盘写入）；词法治理 `lexical segment governance`（每次合并必打 INFO，最后一次 12:46:19，此后无日志）；`ps-vectors` 的 `refresh_tail(Duration::from_secs(3600))`（位于 `#[test]`，非 production）。
- 遗留待办（需代码级定位，本轮不改）：reconcile 之外还有谁在每小时写 `engine-state`。可观测证据已足够——周期 3613 s、耗时 ≈13–25 s、有 CPU 无内存增长、不写日志。
- 观测缺口再次确认：B 类事件在 `index-status` / `doctor` 里**完全不可见**，既无 `last_reconcile` 时间戳，也无"最近一次后台维护耗时"读数（R4.5 的结论加强）。

### R6.4 预测的下一批事件与延长观测
- 预测 B：**17:31:15 ±15 s**；预测 A：**17:56:36 ±15 s**（16:54:52 + 3704 s）。
- 已挂载长程哨兵 `redb-watch.ps1`（PID 43820，2 s 粒度，运行至约 18:37，输出 `monitor-live/redb-watch-events.csv`），覆盖 B 与 A 两次预测。

### R6.5 对产品的意义（不变，但现已双次实测）
- 索引 100% 收敛、零变更、零模型的情况下，引擎每小时仍要做一次 **105 s** 的全树 pass；叠加常态 **40 KB/s / 28 ops/s** 的监听通知流，网络盘（W:/Z:）永远无法进入休眠。这是发布版本 NAS 场景的确定性功耗/流量问题（R4.4），现已在 15:53、16:54 两次独立复现。
- 正面结论：pass 的工作集完全可回收（-8.8 MB），pass 期间 GUI 无感，符合"搜索/前台优先"的设计意图；问题只在**默认 cadence 对网络根过激进**，而非资源失控。

---

## R7 查询延迟实测（2026-11-25 17:37，daemon 常驻路径，权威口径）

工具：`ps.exe config.toml benchmark <query> --rounds 25 --warmup 5`（走 daemon IPC，与 GUI 同路径；只读，不写 redb）。
机器同时有用户 GUI 活动（整机 CPU 采样区间 3%-24%），因此这是**带负载上界**而非空载最优值。

| 查询 | 命中总数 | p50 ms | p95 ms | p99 ms |
| --- | --- | --- | --- | --- |
| `电脑` | 3 | 6.463 | 7.588 | 8.389 |
| `高跟鞋` | 153 | 8.499 | 9.579 | 11.912 |
| `黑丝` | 753 | 8.389 | 9.438 | 9.440 |
| `report` | 2 | 7.683 | 9.196 | 14.695 |
| `黑丝 高跟鞋`（AND） | 9 | 6.246 | 6.681 | 7.148 |
| `高跟鞋 红色`（AND，空结果） | 0 | 4.672 | 5.449 | 6.097 |
| `猫`（单汉字） | 63 | **27.778** | **34.497** | 35.636 |
| `狗`（单汉字） | 679 | **32.557** | **35.390** | 37.969 |

结论：
- 常规多字查询 p95 <= 9.6 ms，AND 与空结果更快（4.7-6.7 ms）。
- **单汉字查询 p50 是常规查询的 3.3-3.9 倍**（27.8/32.6 ms vs 6.5-8.5 ms），且与结果数不成比例（`猫` 63 命中 27.8 ms，`黑丝` 753 命中 8.4 ms）。根因见 R11。
- 33 ms 已超过 60 fps 的单帧预算，是"输入/切换时感觉得到一顿"的量化来源之一。

### R7.1 CLI 冷进程口径（含进程启动，作为上界参考）

91 次往返（13 组 x 7 轮），`_tmp/uat/monitor-live/query-bench.csv`。`ping` 下限 15.2 ms 即进程启动+IPC 握手地板价，扣除后服务端净耗时与 R7 一致。

| 组 | min | p50 | p95 | max |
| --- | --- | --- | --- | --- |
| ping | 15.2 | 17.4 | 23.8 | 23.8 |
| 猫 | 41.6 | 48.6 | 51.0 | 51.0 |
| 狗 | 47.9 | 51.9 | 140.5 | 140.5 |
| 电脑 | 21.6 | 23.3 | 26.3 | 26.3 |
| 高跟鞋 | 23.8 | 27.1 | 28.6 | 28.6 |
| 黑丝 | 23.9 | 27.0 | 33.7 | 33.7 |
| top-k 500 | 61.1 | 66.1 | 81.4 | 81.4 |
| ext 过滤 | 42.5 | 43.5 | 58.3 | 58.3 |
| kind 过滤 | 44.4 | 48.0 | 59.7 | 59.7 |

`狗` 出现一次 140.5 ms 离群（7 轮中的 1 次），其余 6 轮均 <52 ms；样本内不可复现，暂记为观测点，不作为结论。

### R7.2 Top-K 有界性（AGENTS.md 33 条正例）

- `--top-k 5000` 接受；`--top-k 100000` 被拒：`search rejected: invalid request: TopKTooLarge(100000)`。
- Top-K 上限守卫生效，不存在无界取回。

---

## R8 写入者 B 第三次命中（预测-实测，未归因状态保持）

| 次序 | 时刻（本地） | 预测 | 偏差 | 与上次间隔 |
| --- | --- | --- | --- | --- |
| 1 | 15:30:49 | — | — | — |
| 2 | 16:31:02 | — | — | 3613 s |
| 3 | **17:31:19.6** | 17:31:15 +/-15 s | **+4.6 s** | **3617 s** |

B 窗口资源画像（`_tmp/uat/resource-live-20261125.csv`，30 s 节拍）：
- indexd CPU 累计 2196.8 -> 2197.4 s（33 s 墙钟内 +0.6 s ≈ 单核 1.8%）。
- private 64.8 -> 65.6 MB（+0.8），WS 78.8 -> 79.4 MB（+0.6），句柄无抖动。
- `indexd.log` 该窗口 **0 新增行**。
- 结论：轻量、周期性、静默的小时级状态提交，画像与前两次完全一致（第三次复现）。仍未代码级归因，保持"未归因"标记。

A 序列（全树 reconcile pass）下一次预测：**17:56:36 +/-15 s**（ cadence 3704 s，起点 16:54:52）。待观测。

---

## R9 检索正确性验证（实测集合对照）

脚本 `_tmp/scripts/and-verify5.ps1`，`--top-k 5000` 取完整结果集后做集合运算。

| 组 | nA | nB | nAND | AND 是否为 A 子集 | AND 是否为 B 子集 | 手工 A∩B |
| --- | --- | --- | --- | --- | --- | --- |
| 黑丝 / 高跟鞋 | 753 | 153 | 9 | 违例 0 | 违例 0 | 9（=nAND） |
| 高跟鞋 / 红色 | 153 | 10 | 0 | 违例 0 | 违例 0 | 0（=nAND） |
| 猫 / 狗 | 63 | 679 | 0 | 违例 0 | 违例 0 | 0（=nAND） |

- **多词 = AND 语义成立且非 OR**：AND 结果集对两侧均为严格子集（0 违例），且与手工交集大小逐一相等。
- **同页无重复 object id**：对 `猫`（63 行）与 `黑丝` 全页扫描，dupIds = 0。此前怀疑的"unique < n"是**测量假象**——短 object id 前导零被省略（如 `#490579b8e04a4bf` 仅 15 位十六进制），未被 16 位正则匹配。已纠正口径，非产品缺陷。
- **文件夹优先排序再次确认**：`猫` 第 1 行是 `[folder] #466f6c64e523f125 0.0029`，其分数远低于同页文件行（0.0161-0.0188）仍排首位。

---

## R10 新发现（P1，重要）：文件夹折叠在真实媒体库目录名上整体失效

### 现象

产品要求：仅因**目录名**命中的文件不应铺成 N 行文件，而应折叠为 1 个文件夹图标行。实现存在于 `crates/ps-engine/src/folder_fold.rs:165 fold_path_only_hits`（Listary 形态，见文件头注释）。实测该折叠在本压测语料上基本不生效：

| 查询 | folder 行 | 仅 `[路径]` 的文件行 | `[文件名]` 文件行 | 命中所在父目录名长度 p90 / max |
| --- | --- | --- | --- | --- |
| `电脑` | 2 | **0** | 1 | 35 / 35 |
| `电影` | 1 | **0** | 11 | 12 / 14 |
| `猫` | 1 | 41 | 19 | 42 / 60 |
| `黑丝` | 16 | 410 | 326 | 53 / 82 |
| `狗` | 0 | 585 | 88 | 55 / 68 |
| `高跟鞋` | 0 | **136** | 17 | 67 / 67 |
| `丝袜` | 3 | **688** | 69 | 67 / 92 |

相关性非常干净：父目录名 p90 <= 35 字符时 path-only 行 100% 折叠（`电脑`/`电影` 为 0 残留）；p90 >= 42 时折叠基本失效（`高跟鞋` 136/153、`丝袜` 688、`狗` 585 行残留）。

### 根因（代码级）

`folder_fold.rs:98 component_matches_leaf` 第 100 行：

```
if component_tokens.len() > MAX_FOLDER_LEAF_TOKENS { return false }
```

`MAX_FOLDER_LEAF_TOKENS = 32`（`:41`）。该判断作用在**目录名自身**的 token 数上。媒体库的真实"货架名"是 50-90 字的长标题（例：`0132-高潮之后背部骨头带着肌肉的抽搐是最美的，性感御姐『Fairy1129』丝袜还没脱就在他公司楼梯间被抓着高跟鞋后入啦(51V)`），token 数远超 32，于是 `component_matches_leaf` 恒为 false -> `matched_ancestor` 返回 None -> 文件行原样保留，永远不折叠。

即：该功能在短目录名的合成夹具上成立（既往 UAT 判定"已完成"即基于此），在真实媒体库目录形态上被自身的有界上限短路。

### 用户可见后果

这正是此前反馈"结果里很多无关的文件，很可能因为文件夹名字符合但文件未必符合"的根因，且解释了为何该问题在合成测试里查不出来。

### 建议修法（未改 production code，等决策）

有界性目标不必靠"整名 token 化后数数"来实现。候选：
1. 目录名匹配改用**有界子串/span 判定**（O(len) 扫描、按字节上界截断），与词法面 Path 字段的实际匹配语义保持一致，去掉 token 数硬门限。
2. 保留 token 化，但把上限从"整名 token 数"改为"窗口内 token 数"（滑动窗口），成本仍为 O(len * 窗口)。
3. 若维持现状，则必须在 GUI 侧对 `[路径]` 行做视觉降级/聚合，否则会持续被判定为"无关结果"。

无论哪种，均需补一条**长目录名（>32 token）**的回归用例，否则夹具永远测不到。

---

## R11 单汉字查询：特例路径解释了"慢"与"不准"（回答此前"是否 hardcode"的质疑）

代码事实：单汉字查询走**专用特例分支**，不是通用方案的自然结果。

- `crates/ps-engine/src/lib.rs:6520`：`rerank::single_cjk_char(query).filter(|_| !fuzzy && top_k >= 2)` 进入专属取回；
- `lib.rs:281/285` + `:10545`：取回窗口变成 `max(fetch, SINGLE_CJK_POOL_BASE=800) * SINGLE_CJK_PLANE_FETCH_FACTOR=8` = **每平面 6400 行**，随后整体送入 rerank；
- `crates/ps-engine/src/rerank.rs:78-116`：一整套专属权重与分层（`SINGLE_CJK_SHORT_NAME`、`SINGLE_CJK_PATH_ONLY=0.2`、`SINGLE_CJK_NOISE=0.05`、`SINGLE_CJK_TIER_NAME/CAPTION/BODY/NAME_WEAK/VECTOR`）；
- `folder_fold.rs:172-180`：为单汉字额外引入"强主题名"过滤与**复合词黑名单**（`母狗`、`猫七工作室`、长营销标题），命中即放弃折叠。

对应实测：
- 慢：每平面 6400 行取回 + 专属重排，实测 p50 27.8-32.6 ms，是常规查询（6.5-8.5 ms）的 3.3-3.9 倍。窗口是有界的（受 `MAX_TOP_K / SINGLE_CJK_PLANE_FETCH_FACTOR` 天花板保护，`lib.rs:30284`），因此不是 37 条无界风险，而是**成本换排序质量的设计取舍**。
- 不准：精度取决于人工阈值与复合词黑名单。对 `猫` 的 63 行逐行归因：20 行文件名含"猫"、41 行仅命中父目录名、2 行为正文命中；即 **65% 的结果本身不含该字**，与用户"单个汉字查询非常不准确"的主观反馈一致。

建议（等决策，未动手）：把单汉字从"特例规则集"改造成通用方案的自然结果，方向是可复用的中文分词/字-词混合索引 + 统一的字段级打分，而不是继续加人工阈值与黑名单；同时用 R7 的 daemon benchmark 作为改动前后的守门指标（目标：单汉字 p50 不高于多字查询的 2 倍）。

---

## R12 覆盖面缺口：本实例无语料，文档内容检索质量**未经验证**

当前 staging 只挂 2 个媒体 root（`doctor` 确认）：`W:\downloads\complete\other`（2249 文件）、`Z:\Library\电影\Other`（36244 文件）。

- 正文词全为 0 命中：`合同`、`甲方`、`违约`、`本报告`、`第一条`、`中华人民共和国`、`invoice`、`revenue`。
- 用常见字 `的` 逐扩展名探测内容面命中：txt=1、html=1、htm=1、ass=1，**md/pdf/docx/doc/rtf/csv/log/json/xml/srt/vtt/epub 均为 0**。
- `content_docs=43101` > `object_docs=38495`，说明内容面在跑，但语料形态以 html/ass/txt 为主。

结论：此前"庞大的重文档内容扫描"不在本索引内。因此本轮**不能对文档内容检索质量（含 PDF/DOCX 抽取、版面预览、正文高亮、章节/相关内容）给出通过判定**——这是覆盖面缺口，不是已证伪的缺陷。建议发布前补一轮挂真实文档目录的验证。

---

## R13 本轮健康快照（17:32-17:38）

- `doctor ok`；`server=1.1.0 protocol=0.40`；`uptime_ms=36039792`（10 h 00 m 39 s），进程 07:35:36-37 启动至今**零重启、零崩溃**。
- `index-status`：paused=false，object_docs=38495，content_docs=43101，pending=0，heavy=0，heavy_enabled=false，census_settled=true，parse_failures=0，extract_errors_session=1，generations object=53 / content=13。与 14:42 基线**零漂移**。
- `lanes`（只读打印）：`l2=off clip=off frames=on asr_seconds=600 concepts=on` —— 与"新用户不接模型"基线一致（VLM/CLIP 关，无 llama-server）。
- 空闲态 indexd：private 64.8 MB / WS 78.8 MB / 句柄 308（自 16:56 回收后稳定）；持续 read 约 41 KB/s、约 28-300 ops/s（网络根目录变更通知流，非索引活动）。
- 磁盘 D: 可用 24.0-24.2 GB，本窗口无消耗趋势。
- GUI（OmniRepere 88400）private 由 16:57 的 220.9 MB 升至 223.4 MB，与 R5 泄漏斜率 +10.984 MB/h 一致，线程恒 45、句柄恒 1485-1487。


## R14 预览缓存复核（17:44-17:51，只读源码 + 目录取证，未触碰实例）

### R14.1 现场取证：缓存已满，但这 5 小时里根本没有新的预览请求
- data/previews 仍是 24,911 条 / 精确 256.0 MiB，与 R5.6 完全一致，体积与条数零变化。
- 近 120 分钟内 **0 个预览文件被写入**（目录内最新 mtime = 12:46:15），条数未变。
- 同期 indexd 读计数 163s 内 +0.1 MB（约 0.6 KB/s）、queryd 同样 +0.1 MB —— 这段时间内**没有任何图片解码/缩略图生成发生**。
- 因此对 R5.6 的结论作出更正：LRU 淘汰路径"65 分钟 0 淘汰 0 重建"的真正原因是**没有请求**，不是"满了就不再动"。**淘汰路径在真实实例上至今未被现场触发过**，目前只有单元测试覆盖（preview.rs:926-967、:1074-1109）。

### R14.2 代码级结论：是"淘汰"而不是"拒绝"（AGENTS.md 25 / 37 正例）
- crates/ps-engine/src/preview.rs:406 prune_locked：while over_limits 时 order.pop_front 删最旧条目并扣减台账；仅当单次 reserve 大于 256 MiB 才返回 Limit，而单条目硬上限是 512 KiB（preview.rs:26），所以实际运行中**永不拒绝**。
- crates/ps-engine/src/preview.rs:432 over_limits：条目数 + 字节双上限，全部 saturating 运算，无溢出面。
- crates/ps-engine/src/preview.rs:167 ensure：命中只做一次 stat 加内存 LRU 提升（不 SetFileTime、不开第二个句柄）；未命中才 generate 到 prune 到 write。
- crates/ps-engine/src/preview.rs:294 init_state_locked：冷启动扫一次目录建立台账，命中路径不再扫目录。
- 结论：有界性成立，无无界增长面；字节上限会在真实媒体库先于条目数饱和（本例 24,911 条已用满 256 MiB，条目数仅占 32,768 上限的 76%）。

### R14.3 新发现 P3-A：LRU 提升是互斥锁保护下的 O(n) 线性扫描
- crates/ps-engine/src/preview.rs:319 lru_touch_locked 用 order.iter().position 在 VecDeque 上按 id 找位置，再 remove + push_back。
- order 长度上限等于 PREVIEW_MAX_ENTRIES = 32,768，所以一次"命中"最坏要扫 3.2 万次比较，**且全程持有预览缓存 Mutex**。
- crates/ps-engine/src/preview.rs:171 命中路径注释自称 one stat and nothing else，与实现不符：实际还包含一次最坏 3.2 万元素的线性扫描。
- 量级评估：单次约 20-50 微秒，浏览一页 30-60 张缩略图即 1-3 ms 且串行在锁上。不是当前查询延迟的主要来源，但属 AGENTS.md 33 热路径上的无谓开销。
- 建议修法（**未改 production code，等决策**）：换 O(1) touch 的有界 LRU（HashMap 加侵入式链表节点），或限制 order 容量并配合分片锁。

### R14.4 新发现 P3-B（潜在，规模触发）：目录条目超过 32,768 后，被"遗忘"的头段永远最先淘汰
- crates/ps-engine/src/preview.rs:305 forget = len - 32,768；:310 用 skip(forget) 只把最新的 32,768 条装进 order。
- crates/ps-engine/src/preview.rs:317 注释明确：未跟踪的 id "is nobody"，即 lru_touch 对其直接 return。
- 后果：一旦磁盘条目数超过 32,768，头段 (len - 32,768) 条**即使被反复命中也永不提升**，prune 永远从它们开刀，形成"刚解码写回就又被淘汰"的稳定抖动（每次抖动都要重新解码一张 SMB 大图）。真实 10 万张照片库必然命中。
- 现场缓解：本实例 24,911 小于 32,768，forget = 0，**当前未触发**；且字节预算通常先于条目数饱和。
- 建议：条目淘汰时同步删除磁盘文件以保证 len == tracked，或允许未跟踪 id 在命中时受控重新入链。

### R14.5 代码注释与产品定位不符（文档缺陷 P4）
- crates/ps-engine/src/preview.rs:21-23 断言"预算大到超过它所服务的语料，浏览一遍库就基本不再淘汰任何东西"。
- 本实例证据：38,495 对象，24,911 条预览即已占满 256.0 MiB。浏览到任何未缓存的新图**必然**发生淘汰。
- 该假设对"个人全媒体库"定位不成立，应改写为"满则按 LRU 淘汰"的明确语义，并把淘汰次数/重建次数纳入可观测指标（当前无法从日志看到淘汰，这也是 R14.1 只能靠 mtime 间接推断的原因）。

### R14.6 附带观察
- 预览平铺在单一目录（24,911 个文件，无分片）。init_state_locked 与 prune_by_scan_locked 都要整目录扫描，注释声明"每次准入最多扫一次而非每个受害者一次"，本地 D: 盘可接受；若 data 目录被放到 NAS 或对象数上万，这两处扫描会成为可感知的卡顿点。


## R15 A 序列第 5 次全树 reconcile pass 完整剖面（17:55:07-17:56:39，5 秒粒度）

### R15.1 周期模型第 5 次验证：命中，偏差 0.4 秒
- 预测 17:56:36 正负 15 秒，实测 redb mtime = **17:56:36.357**（检测于 17:56:37.701，2 秒轮询延迟）。
- A 序列完整历史：13:49:39、14:51:25、15:53:08、16:54:52、17:56:36.4，相邻间隔 3706 / 3703 / 3704 / 3704 秒，标准差 1.5 秒。
- 该周期与任何外部定时器无关（无日志、无网络触发），性质是守护进程内部固定 cadence 的后台维护 pass。产品含义见 R15.5。

### R15.2 pass 的资源剖面（首次拿到 5 秒分辨率的起止沿）
| 时刻 | 事件 | priv MB | WS MB | indexd 累计 CPU s |
| --- | --- | --- | --- | --- |
| 17:55:01 | 空闲基线 | 65.6 | 79.4 | 2205.9 |
| 17:55:07 | pass 起点（priv/WS 开始抬升，CPU 速率 0.3 秒/6 秒） | 66.1 | 79.8 | 2206.1 |
| 17:55:38 | 中段 | 69.6 | 82.6 | 2207.2 |
| 17:56:27 | 提交前 | 72.7 | 84.8 | 2208.7 |
| 17:56:39 | redb 已提交（mtime 17:56:36.357） | 73.3 | 86.7 | 2209.3 |
| 17:57:04 起 | 回到空闲速率，平台稳定 | 73.4 | 86.7 | 2209.5 |

- pass 墙钟时长 **92 秒**（不是此前估计的 105 秒），峰值私有内存增量 **+7.8 MB**（65.6 到 73.4），WS 增量 +7.3 MB。
- pass 总 CPU 消耗 **3.4 CPU-秒**，折合单核 3.7%、16 逻辑核整机 **0.23%**。对 38,745 文件的全树一致性核对而言代价极低且有界。
- **读字节零增长**：30 秒粒度采样器显示 17:54:50 到 17:57:01 期间 indexd 读计数每 32.7 秒稳定 +1.3 MB（约 40 KB/s，与 R2.1/R4.4 的常驻 SMB 通知流同值），pass 全程没有额外文件内容读取 ⇒ 该 pass 只做目录元数据枚举与内存/redb 状态核对，不重读内容。
- 状态零漂移：pass 前后 object_docs 38495、content_docs 43101、pending 0、heavy 0、expected 38745、skipped 252、generation 53-13、census_settled true 全部不变。即 pass 的净结果是"确认无变化并写一次 redb"。

### R15.3 内存回收：无棘轮效应（对 R6 疑虑的正面回答）
- 逐小时 indexd priv 统计（389 个 30 秒样本）：14 时 65.1-76.0，15 时 65.4-73.4，16 时 64.6-77.3，17 时 64.6-73.4，18 时 73.4。
- 每个 pass 结束约 10-15 分钟后 priv 回落到同一地板 **64.6 MB**，跨 5 次 pass 地板不抬升 ⇒ 守护进程堆内存**有界且可回收**，不存在逐轮棘轮。
- 对照 GUI：OmniRepere priv 在同一窗口 230.1（17:46）单调升到 232.4（17:59），期间无任何回落平台，斜率 +11 MB/小时不变。**唯一未回收的进程是 GUI。**

### R15.4 自我更正：一次取错窗口的延迟测量（诚实记录）
- 我在 17:57:55 跑了一组 benchmark 并标注为"pass 期间"，但按 R15.2 的剖面，pass 忙碌段是 17:55:07 到 17:56:39，17:57:55 已在提交之后。因此该组数据实际是"提交后尾巴"，不能用于论证"后台 pass 期间的查询延迟"。
- 已有的两组配对数据（仅能说明提交后与 3.5 分钟后无差异）：
  - 17:57:55 黑丝 8.295/8.821/9.590，电脑 6.613/7.488/8.219，高跟鞋 9.586/11.741/12.528（p50/p95/p99，n=20）
  - 18:00:15 黑丝 8.916/10.705/11.283，电脑 6.538/7.377/7.986，高跟鞋 9.060/10.341/10.501
  - 两组差异正负 15% 以内且方向不一致，说明该量级的 pass 在提交后不影响查询；但"忙碌段内"的结论仍待下一轮验证。
- 另需在忙碌段内补测的原因：pass 峰值仅占单核 3.7%，理论上不该造成可感知劣化，但 高跟鞋 p50 在 17:37 是 8.5 ms、17:57-18:00 两次都是 9.1-9.6 ms，需要一次严格同窗配对才能排除后台活动的贡献。

### R15.5 产品级观察（记录，不当场改）
- **P2 观测性缺口**：这已是第 5 次实测确认——一次覆盖 38,745 文件、含一次 redb 提交的全树 reconcile pass，**日志零输出**（indexd.log 停在 12:46:19，510 行 / 72,714 字节，5 小时未变）。一旦某个根因 SMB 异常被静默跳过，事后无任何证据链。AGENTS.md 31/34 要求错误可区分并可上报，建议至少按 pass 输出一行结构化摘要（根数、枚举数、diff 数、耗时、提交世代）。
- **P3 空转成本**：净结果为零变化却固定每 3704 秒消耗 3.4 CPU 秒加一次 redb 写与约 8 MB 临时峰值。可考虑在通知流与世代号均无变化时跳过整树枚举（例如以 root 级 change counter 作为门）。
- 工具侧教训：我的 5 秒采样器把 ReadTransferCount 取在了 System.Diagnostics.Process 上（该类型无此属性），导致读字节列恒为 0；正确来源是 Win32_Process.ReadTransferCount（同一脚本里 30 秒采样器取值正常，结论以其为准）。另一个既有 watcher 的 priv 列取 Win32_Process.WorkingSetPrivate（该属性不存在）恒为 0，故 redb-watch-events.csv 第 4 列不可用。

### R15.3 更正（18:15，自查后推翻上一条的回收结论）
上一条"每个 pass 后 10-15 分钟回落到 64.6 地板"是错的，错因是我用小时分桶的最小值反推时间点，掩盖了真实时序。按 30 秒原始序列逐点核对，真实行为是**双峰分布**：
| pass | 峰值 | 峰值时刻 | 回落到 64.6 的时刻 | 滞留时长 |
| --- | --- | --- | --- | --- |
| 14:51 | 76.0 MB | 14:50:57 | 14:51:30 | 约 0.5 分钟 |
| 15:53 | 73.4 MB | 15:53:12 | 16:57:00（发生在下一次 pass 之后） | **约 64 分钟** |
| 16:54 | 77.3 MB | 16:54:50 | 16:57:00 | 约 2 分钟 |
| 17:56 | 73.4 MB | 17:57:01 | 截至 18:14:48 仍为 73.4 | 已超 18 分钟，观测中 |
- 修正后的结论：indexd 在 pass 期间的约 8 MB 临时内存，**释放时机不确定**。5 次里至少 1 次完整滞留一个 60 分钟周期，直到下一次 pass 才开始回落（15:53 那次一路 73.4 保持到 16:53:44，16:54 pass 冲到 77.3，16:57:00 才降到 64.6）。
- 仍然成立的部分：**峰值有界**（最大 77.3 MB）、**地板不棘轮**（5 次 pass 之后地板仍是 64.6 MB），所以不是泄漏，是"释放不及时/arena 复用"式行为。
- 产品含义（记录，不改）：对"低资源常驻个人搜索"定位，indexd 空闲私有内存在 65.6 与 73.4 之间随机浮动、且高值可能持续一小时，属于可优化项而非缺陷；若要修，应在 pass 结束时主动归还（例如提交后显式 shrink/释放枚举缓冲），并补一条"pass 结束后 N 秒内 priv 必须回到基线"的断言测试。
- 待验证预测（可证伪）：下一次 A pass 预测 19:01:40（17:56:36.4 加 3704 秒，忙碌段约 19:00:10 起）。若 priv 在 19:00-19:05 之间才回到 64.6，则"下一次 pass 触发回收"模型获得第二次确认；若在 19:00 之前自行回落，则该模型被推翻。已挂 5 秒粒度采样器（pass-capture3.csv）与忙碌段内查询探针（probe-inramp.csv）。

### R15.6 磁盘快照（18:13，只读盘点，未删除任何东西）
- D: 剩余 26.04 GB（已用 573.96 GB）。当前不构成压力。
- _tmp 占用排序（GB / 文件数）：target 8.99/20101、build 2.62/4229、models-fresh 2.14/17、tests 1.93/20114、models 1.38/71、artifacts 1.37/315、staging 0.69/26994、uat 0.53/1322、downloads 0.27/25、e2e 0.07/11931、bench-results 0.06/192、staging-index-archive 0.04/980。
- 明确不动：staging（在跑的实例与压测索引）、staging-index-archive、uat、bench-results、staging-logs。
- 可谈但需用户拍板：target（重编即恢复，但发布前重编要时间）、models 与 models-fresh（删了要重新下载，用户正在测模型下载页，风险最高）、artifacts（历史制品，可能含要对比的 zip）、tests（测试运行残留，按 AGENTS.md 15 可再生，但需先确认无保留的失败用例）。
- 结论：当前无需清理；保持观察，若剩余低于 15 GB 再提请决策。

---

## R16 轻任务"跳过"完整归因（独立镜像遍历复算，未触碰实例）

用独立脚本对两个扫描根做一次只读镜像遍历，逐项复刻引擎的跳过判定，结果与引擎计数**完全一致**：

| 根 | 已访问文件 | 跳过 | 目录数 | 耗时 |
| --- | --- | --- | --- | --- |
| #1 W:\downloads\complete\other | 2249 | 25 | 412 | 14.1 s |
| #2 Z:\Library\电影\Other | 36244 | 227 | 3332 | 96.8 s |
| 合计 | 38493 | 252 | 3744 | 110.9 s |

`expected_total=38745 skipped_total=252` 与 `index-status` 逐根读数一致（2249/2274-25，36244/36471-227）。

归因（全部为**点号规则**命中，`crates/ps-fs/src/portable.rs:118`）：

- reparse point（符号链接/junction）= 0；隐藏属性 = 0；目录枚举错误 = 0；ACL 拒绝 = 0。
- 224 个点号文件：17 个 `.<40hex>.parts`（qBittorrent 下载副文件，根#1）+ 根#2 的 207 个（其中 141 个带媒体扩展名，**140 个是 macOS AppleDouble `._*` 伴生文件**，最小/中位 4096 B，最大 437,227 B，合计 0.97 MB；134 个的原始文件在库且已索引，6 个为孤儿伴生文件）+ `.DS_Store` 与无扩展名垃圾。
- 28 个点号目录：26 个 `.unwanted`（用户**主动放弃下载**的 113 个文件）+ 根#1 的 2 个真实内容目录 `.xyz <标题>`（约 2 个文件）⇒ **真实召回损失 ≈ 0.005%**。

结论：普查分母可信；跳过策略正确（`.unwanted`/AppleDouble/下载中分片本就不该索引）；无权限型丢失。唯一的策略代价是"目录名以点开头即整树跳过"会漏掉极少数以点开头的真实内容目录，属可接受的既定策略，若需修正应为"点号目录仅跳过已知工具产物名"白/黑名单，而非取消规则。

明细数据：`_tmp/uat/monitor-live/skip-rows-{1,2}.csv`、`skip-summary-{1,2}.txt`。
**注意：`skip-scan-rows.csv` / `skip-scan-summary.txt`（388/82）作废**，由一版误用 `PSIsContainer` 的脚本产生，不得引用。

---

## R17 重任务（heavy）为何未启用：根因确诊

### 现象

```
models ready 0/6（未启用 2）
off      bge      BGE工件缺失
off      ocr      重型车道未运行（后台服务未启用）
off      picodet  重型车道未运行（后台服务未启用）
disabled clip     未启用（可在设置开启）
disabled vlm      未启用（可在设置开启）
off      asr      ASR 打开失败
index-status: heavy=0 heavy_in_flight=0 heavy_done=0 heavy_enabled=false
```

无 `llama-server` 进程；`data\vectors.bin` 只有 16 B（仅文件头，创建 01:18:04，从未写入）。

### 根因：制品落地晚于后端启动，而 heavy 判定是**启动期一次性冻结**

时间线（本地时间）：

| 时刻 | 事件 |
| --- | --- |
| 07:23:40 | Stage.ps1 建 `Release\models`（**空目录**）并写 `staging.env` |
| 07:35:36 / 07:35:37 | 当前实例启动：OmniRepere 88400 / personal-indexd 130216 / queryd 90776 / searchd 88136 |
| 07:54:56 → 07:57:08 | 模型制品才逐个落地（e5 `onnx_model_quantized.onnx` 07:54:56、tokenizer 07:55:00、ppocr 07:55:01、picodet 07:55:04、clip 07:55:05-30、vlm 07:55:30-07:57:01、silero 07:57:02、dolphin 07:57:02-08） |

即：后端启动时 `staging.env` 里 `PS_MODEL_DIR=Release\models` 指向的是一个**空目录**，19–21 分钟后工件才出现。

代码链路（均为只读取证，未改 production code）：

1. `crates/ps-engine/src/lib.rs:4359` `heavy_available = models.is_some() && heavy_lanes_enabled() && heavy_artifacts_present(...)`；
2. `:4371` 只有 `heavy_available` 为真才创建 `HeavyQueue`；
3. `:4484` 把结论**存入结构体字段** `heavy_enabled`（字段定义 `:2135`），`:11762` `index_status` 直接回报该冻结值 ⇒ **永不重新装配**；
4. `open_embedder`（`:4975`）在 `artifact_root`（`:380`：override → `PS_MODEL_DIR` → `data_dir/model` → `<exe_dir>/models`）下找 `MODEL_FILE_CANDIDATES`（`:349`，含在用的 `onnx_model_quantized.onnx`）+ `tokenizer.json`；当时两者皆不存在 ⇒ `models=None`；
5. 旁证：`index-status` 报 `heavy_enabled=false`，当前实例 406 行日志里 **没有** `heavy worker started`；而全日志仅 2 次该记录，均属更早实例（17:47:24Z、23:34:04Z；当前实例 23:35:37Z 启动）。更早实例的 `Release\models` 同样为空 ⇒ 它们只能是从开发态 shell 启动、继承了 `PS_MODEL_DIR=_tmp\models`（该树有 1418 MB 真工件）才可能点亮 heavy。

`data\model` 不存在，故 GUI 启动路径与 `staging.env` 的 `PS_MODEL_DIR` 收敛到同一个空 `Release\models` —— 两条路径同因，非环境变量丢失。

### 本次实测的有效性边界（重要）

本轮是**纯词法（lexical-only）实例**：

- 向量车道关（`vectors.bin` 空）⇒ `vec_min=0.60` 恒不得分；
- OCR/PicoDet/CLIP/VLM/ASR 全部未参与；
- 因此本轮测得的索引时长是**轻车道下界**，不能当作"深度分析已计入"的 E2E 数字；语义检索/相似检索/图片描述相关的任何结论在本实例上**不成立**。
- 配置侧另有既定策略：`config.toml` `l2=false l2_clip=false` ⇒ CLIP/VLM 报"未启用（可在设置开启）"属**用户设置**，非故障。

### 需要立项的产品缺陷（Release-blocking）

- **KI-A（阻断，新用户体验）**：heavy/车道是启动期一次性判定，应用内"模型下载"页下载完成后**不重启后端就永远不会启用**。这正好命中"新用户先装后下载模型"的主流程。建议：下载完成后由 GUI 触发后端重载/重启，或引擎支持工件到达后重新装配 heavy（保留现有 fail-closed 语义）。
- **KI-B（诊断误导）**：`model_status` 混用"启动期冻结的 plane 状态"与"实时工件存在性检查"，导致工件已到却报错误原因——
  - bge：`model_lane_status(false,false,...)`（`:4615`）落到兜底分支 ⇒ "BGE工件缺失"，而文件其实在；
  - asr：`speech_open_plan`（`:1070`）现在返回 `Ok`，`.err()` 为 None ⇒ 兜底文案 "ASR 打开失败"，而预检其实全过；
  - ocr/picodet：报"重型车道未运行（后台服务未启用）"，掩盖真实原因。
  六条车道真实原因同一个：**启动时工件不在，需要重启后端**。建议增加"工件在启动后到达（需重启后端）"这一显式状态，且不要把 plane=None 直接说成"工件缺失"。

### 重启会怎样（等用户决定，未执行）

按现有代码推演，重启后：bge/ocr/picodet/asr 会点亮（预检现已全部通过），CLIP/VLM 仍需设置里打开 L2 两个开关。代价必须先讲清：**这会改动那份被指定为压测产物的 staging 索引**——heavy 会一次性入队 38k 对象的深度分析（NAS 侧 OCR/抽帧），并首次写入 `vectors.bin` 与重写 tantivy 段。属于不可逆的索引演化，需用户确认后再做。
