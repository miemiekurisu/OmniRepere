# Staging 运行监控记录（2026-11-12）

- 采样器：`_tmp/scripts/staging_watch.ps1`（PID 12256，间隔 300 s）
- 原始数据：`_tmp/e2e-measure/staging-watch.jsonl`、`_tmp/e2e-measure/staging-watch.csv`
- 采样窗口：2026-11-12 00:00:09 — 15:03:43 CST，共 181 个采样点
- 当日多次重启前后端（`personal-indexd` 6 个 PID、`personal-queryd` 6 个 PID），下文按 PID 分组，避免把重启前后的 CPU 累计值混算

## 1. 索引终态

最新采样（15:03:43）：

```text
index paused=false object_docs=140438 content_docs=1289210 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=19865 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=318 parse_failures_saturated=false
extract_errors_session=0
generations object=44520 content=44067
scan expected_total=140569 skipped_total=136
#6  files=15522 expected=15658 skipped=136 denied=0 path=Z:\Library\电影\Other\zhcn
#9  files=124906 expected=124906 skipped=0  path=z:\OneDrive
#10 files=5      expected=5      skipped=0  path=_tmp\uat\scanprobe
```

- `pending=0`、`heavy=0`、`census_settled=true`：普查与深度队列均已收敛。
- `parse_failures=318` 为历史累计值；本会话新增解析失败 0、抽取错误 0。
- 三个扫描根全部 settled；`Z:\Library\电影\Other\zhcn` 的 136 个 skipped 为既有跳过规则。

## 2. 进程资源（按 PID 分组）

| 进程 | PID | 采样数 | 时间窗口 | CPU 增量(s) | 末次 Private(MB) | 末次 WS(MB) |
|---|---|---:|---|---:|---:|---:|
| personal-indexd | 72664 | 72 | 09:09:51 – 15:03:43 | 284.3 | 299.1 | 315.7 |
| personal-indexd | 91680 | 63 | 03:14:31 – 08:24:48 | 314.5 | 207.8 | 217.2 |
| personal-indexd | 71560 | 26 | 01:05:14 – 03:09:31 | 139.4 | 300.8 | 137.9 |
| personal-indexd | 116480 | 8 | 00:25:12 – 01:00:14 | 45.6 | 289.4 | 129.2 |
| personal-indexd | 107332 | 7 | 08:29:49 – 08:59:50 | 28.7 | 160.4 | 166.3 |
| personal-indexd | 102276 | 3 | 00:00:09 – 00:10:10 | 17.3 | 175.5 | 57.1 |
| personal-queryd | 95096 | 72 | 09:09:51 – 15:03:43 | 0.7 | 169.0 | 183.5 |
| personal-queryd | 28092 | 63 | 03:14:31 – 08:24:48 | 8.3 | 175.1 | 262.9 |
| personal-queryd | 54180 | 26 | 01:05:14 – 03:09:31 | 3.5 | 171.9 | 199.4 |
| personal-queryd | 90480 | 7 | 08:29:49 – 08:59:50 | 0.1 | 168.0 | 183.4 |
| personal-searchd | 95312 | 72 | 09:09:51 – 15:03:43 | 0.0 | 2.1 | 22.8 |

当日各实例的极值：

| 进程 | Private 范围(MB) | WS 最大值(MB) |
|---|---|---|
| OmniRepere（GUI） | 77.8 – 269.2 | 255.9 |
| personal-indexd | 156.0 – 310.2 | 325.0 |
| personal-queryd | 74.7 – 331.0 | 405.5 |
| personal-searchd | 2.1 – 2.3 | 22.8 |

说明：

- 最新 indexd 实例持续约 6 小时，CPU 增量 284.3 s，折合约 1.3% 单核占用；该实例期间索引已收敛，占用主要来自目录监视与轮询，不是深度分析。
- queryd 空闲单实例 6 小时仅消耗 0.7 s CPU；`searchd` 全程接近 0。
- 索引收敛后仍常驻 Private 约 299 MB（indexd）+ 169 MB（queryd）+ 2 MB（searchd），合计约 470 MB；GUI 另计。

## 3. 磁盘

| 时间(CST) | 可用空间 |
|---|---:|
| 00:05:09 | 0.89 GB |
| 06:09:41 | **0.01 GB** |
| 07:54:47 – 08:04:47 | 0.51 GB |
| 14:23:41 | 0.73 GB |
| 15:03:43（当前） | 10.14 GB |

- 06:09 与 14:23 两次接近写满，属于真实运行风险；已通过清理可重建产物恢复。
- 待确认：索引写入路径是否在低磁盘时有明确的拒绝/暂停行为，以及是否有用户可见提示。本条作为开放问题记录，未修改 production code。

## 4. 日志

| 文件 | ERROR | WARN | panic |
|---|---:|---:|---:|
| `data/logs/indexd.log` | 0 | 606 | 0 |
| `data/logs/indexd.log.1` | 0 | 1060 | 0 |
| `daemon.log` / `queryd.log` | 0 | 0 | 0 |

- 1666 条 WARN 全部为 `lopdf` PDF 字体 `/Encoding` 回退（`Could not parse the encoding` → `Using standard encoding as a fallback`），不是解析失败。
- 当日 `alerts_logged` 合计 832 条，均属上述字体回退噪声；早期记录保存在 `_tmp/e2e-measure/staging-watch-errors.pre-20261112-noisy.log`，已改为 benign 分类。
- 无崩溃、无 panic、无 stack overflow / access violation。

## 5. 索引库体积

`_tmp/staging/OmniRepere/Release/data` 合计 **2209.2 MB / 51046 个文件**：

| 目录/文件 | 大小(MB) | 文件数 |
|---|---:|---:|
| content-index | 1114.9 | 253 |
| textstore | 351.3 | 25064 |
| object-index | 283.3 | 112 |
| previews | 173.8 | 23597 |
| engine-state | 126.3 | 1 |
| image-vectors.bin | 63.8 | 1 |
| vectors.bin | 63.1 | 1 |
| dup-plane | 28.5 | 3 |
| concepts.sqlite | 1.2 | 1 |
| logs | 1.7 | 4 |
| timeline | 1.3 | 2008 |

## 6. staging 制品一致性

| 制品 | 构建时间 |
|---|---|
| `personal-indexd.exe` | 09:05:33 |
| `personal-queryd.exe` | 09:05:25 |
| `personal-searchd.exe` | 09:03:49 |
| `OmniRepere.exe` | 09:07:22 |

最新源码提交 `3badbaa feat(engine): xlsx sheet-order locators for document preview (PR-5.1)` 于 14:44:10 提交，**晚于 staging 制品**。因此当前运行实例不含 PR-5.1 的 `sheet-N` 定位，XLSX 预览仍走旧行为；需重新构建并移植 staging 才会生效。

## 7. 结论

- 索引已完整收敛，无 ERROR、无 panic；资源占用稳定且有界。
- 主要运行风险是磁盘空间曾接近耗尽，已恢复。
- staging 制品落后源码一个提交，需要在受控重启后重新验证 PR-5.1。

## 8. 重建后会话（16:36 起重启，源码 `a62ca6e`）

- staging 制品重建于 16:36–16:40（Rust release 2m17s + WinUI），`3badbaa` 的 XLSX `sheet-N` 定位已进入制品；`data` 目录完整保留。
- 采样窗口 16:43:47 – 17:08:49 CST，6 个采样点（300 s 间隔）。

| 进程 | PID | 采样数 | CPU 增量(s) | 折合核数 | 末次 Private(MB) | 末次 WS(MB) |
|---|---|---:|---:|---:|---:|---:|
| llama-server | 77004 | 6 | 3171.5 | 2.11 | 1295.7 | 1047.0 |
| personal-indexd | 89300 | 6 | 1107.2 | 0.74 | 1084.6 | 972.0 |
| personal-queryd | 41668 | 6 | 1.9 | 0.00 | 163.5 | 202.8 |
| OmniRepere | 52652 | 6 | 0.2 | 0.00 | 79.5 | 78.9 |
| personal-searchd | 36792 | 6 | 0.0 | 0.00 | 2.1 | 22.8 |

索引状态（17:08:49）：

```text
object_docs=141155 content_docs=1291630 pending=0 heavy=409 heavy_in_flight=16
heavy_done=20147 census_settled=true extract_errors_session=0 parse_failures=318
```

### 8.1 `llama-server` 常驻 2 个核的真实原因（非泄漏）

- `config.toml` 写的是 `l2 = false`、`l2_clip = false`，但 CLI `models` 报告 `READY vlm 工件就绪，按需装载`。
- 按 `crates/ps-engine/src/lib.rs:3364`，`vlm_ready = l2_enabled && artifacts`；该输出只可能出现在 `l2_enabled = true` 时。
- 根因：`lib.rs::load_analysis_lanes`（:2958）规定 **engine-state 里持久化的 GUI 分析开关优先于配置文件**。当前持久值 `ANALYSIS_L2_KEY = true`，因此配置文件里的 `l2 = false` 被覆盖。
- 交叉证据：`/slots` 显示 `max_tokens=48 / n_prompt_tokens=216`（caption 请求形状），20 秒内任务号 14193→14394；`content_docs` 5 分钟增长约 390（caption/concept 段写入），`object_docs` 不变；`heavy_in_flight=16`。
- 影响：409 个 heavy 任务在跑 VLM caption，常驻约 1.30 GB Private、约 2.1 核，预计约 35–40 分钟排空。
- 处理：如需关闭，按持久策略关闭 GUI 的"启用 LLM 分析"（或清 `ANALYSIS_L2_KEY`），仅改 `config.toml` 无效。

### 8.2 PR-5.1 实测

- 搜索 `工作簿1`：命中行显示 `[文件名] 章节 sheet-1`，`sheet-N` 定位生效。
- `doc-preview Z:\OneDrive\工作簿1.xlsx`：`source=BodyPrefix segments=1 p50_ms=3.5`。该对象是 PR-4 之前建立的索引条目，没有段级 offset sidecar，因此仍走正文前缀降级；重抽取后才会带 segment map。

### 8.3 磁盘

- C: 9.20 GB、D: 9.90 GB 可用；`data` 目录约 2.21 GB 未变。
