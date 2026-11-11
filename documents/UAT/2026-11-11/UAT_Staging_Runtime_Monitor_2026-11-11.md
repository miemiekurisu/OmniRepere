# UAT 现场读数 — staging 运行期资源与错误监控 2026-11-11

**性质**：只读采样记录。未改 production code，未重启 staging 守护进程。
**记录时间**：2026-11-11 08:37–08:38 CST
**源码 HEAD**：`f89131b`
**索引实例**：`_tmp/staging/OmniRepere/Release`（压测基线索引，保留不动）
**探针**：`tools/gui-verify/Measure-Resources.ps1 -Label staging-idle-verify-20261111 -DurationSeconds 60 -SampleMs 2000`
**原始产物**：`_tmp/bench-results/resource-staging-idle-verify-20261111-20261111T003717Z/summary.json`、`samples.csv`

---

## 1. 实例与索引状态

| 项 | 值 |
|---|---|
| ping | `pong server=0.1.0 protocol=0.28` |
| 二进制构建 | `personal-indexd` 06:17:25、`personal-queryd` 06:16:54、`personal-searchd` 06:15:24、`OmniRepere.exe` 01:28:53 |
| 二进制与 HEAD 的关系 | 三个 Rust 二进制早于 `f89131b`（08:27:49），KI-DOC-OBS-3 的 parse-fail GC 尚未包含 |
| 索引快照 | `object_docs=140435`、`content_docs=1289206`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、`census_settled=true` |
| parse-fail 行 | `parse_failures=318`、`parse_failures_saturated=false`（旧残留，等待新二进制首趟 sweep） |
| 模型 | `models ready 6/6`：bge 已装载、picodet 已装载、asr 已装载；ocr/clip/vlm 工件就绪、按需装载 |
| `data/` 体积 | 51,042 文件 / 2,209 MiB（约 2.157 GiB） |

采样窗口内 `index_status_start` 与 `index_status_end` 完全一致：`pending=0`、`heavy=0`，
没有索引活动，因此本窗口只给出**空闲基线**，不产生吞吐读数。

## 2. 空闲资源基线（60.98 s，每进程 30 个采样）

| 进程 | WorkingSet | Private Commit | CPU 增量 | 平均占用 | 读字节增量 | 写字节增量 | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `personal-indexd` | 302.8 MiB | 287.5 MiB | 0.797 s | 0.013 核 | 6,291,324 | 0 | 31 | 516 |
| `personal-queryd` | 87.8 MiB | 74.7 MiB | 0.000 s | 0.000 核 | 0 | 0 | 3 | 466 |
| `personal-searchd` | 22.8 MiB | 2.1 MiB | 0.000 s | 0.000 核 | 0 | 0 | 3 | 88 |
| **合计** | **413.4 MiB** | **364.3 MiB** | **0.797 s** | **0.013 核** | 6.0 MiB | 0 | — | — |

系统物理内存 68,273,082,368 B（63.6 GiB），窗口结束时可用 16,298,450,944 B（15.2 GiB）。

`personal-indexd` 窗口内有约 6.0 MiB 读、0 写、0.8 s CPU，属于空闲维护/后台读取，不是索引提交；
没有出现内存增长（WorkingSet 与 Private 全窗口保持单值）。

## 3. 日志错误扫描

| 日志 | ERROR | WARN | 内容 |
|---|---:|---:|---|
| `data/logs/indexd.log` | 7 | 7 | 全部为网络盘：UNC `ReadDirectoryChangesW` error 64（2026-11-09、2026-11-10），`z:\OneDrive` 瞬断 os error 53 与相应 reconcile 保留行（2026-11-09） |
| `data/logs/queryd.log` | 0 | 0 | — |
| `data/logs/daemon.log` | 0 | 0 | — |

窗口内（2026-11-11 08:37–08:38 CST）没有新增 ERROR / WARN。
没有任何 docx/pptx/xlsx/pdf 抽取错误；`extract_errors_session=0`。

## 4. 遗留风险

1. `parse_failures=318` 仍可见，原因是运行中的二进制早于 `f89131b`。需要重建 staging 并重启
   `personal-indexd`，首趟 `gc_orphan_parse_fail` 才会退休这些行；不改变磁盘布局，
   因此不需要重索引，但重启会触发 root census（`z:\OneDrive\` 124,906 文件）。
2. 本次为 60 秒空闲窗口，未覆盖索引写入、查询高峰或模型按需装载。需要在真实使用期间重复采样。
3. 重复采样命令已固定，输出目录按 UTC 时间戳命名，可直接做前后对比。

---

## 5. 查询负载窗口（2026-11-11 10:06–10:08 CST）

**性质**：只读采样 + CLI benchmark 查询负载，未重启进程、未改动索引。
**源码 HEAD**：`b62725c`
**探针**：`tools/gui-verify/Measure-Resources.ps1 -Label load-query -DurationSeconds 60 -SampleMs 1000`
**原始产物**：`_tmp/bench-results/resource-load-query-20261111/summary.json`、`samples.csv`
**并发负载**：5 组查询各 `--rounds 20 --warmup 3 --top-k 20`，连续执行约 3.7 s

### 5.1 查询延迟（daemon path，Top-K=20）

| 查询 | 命中行 | p50 | p95 | p99 |
|---|---:|---:|---:|---:|
| `中兴人物` | 0 | 16.33 ms | 18.41 ms | 18.57 ms |
| `重型任务` | 0 | 18.39 ms | 21.90 ms | 22.34 ms |
| `报告` | 20 | 17.96 ms | 22.31 ms | 24.73 ms |
| `photo` | 20 | 16.85 ms | 22.28 ms | 24.37 ms |
| `zhcn` | 2 | 17.14 ms | 18.55 ms | 19.95 ms |

五组 `generation=44485` 一致，采样窗口内索引未换代。
`中兴人物` / `重型任务` 返回 0 行属于词面（lexical）不命中，不是查询超时；后续需用语义/文件名路径复核。

### 5.2 负载期资源读数（60.72 s，60 个采样点）

| 进程 | WorkingSet | Private Commit | CPU 增量 | 平均占用 | 读字节增量 | 写字节增量 | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `personal-indexd` | 303.0 MiB | 287.8 MiB | 0.859 s | 0.014 核 | 6,435,384 | 0 | 31 | 516 |
| `personal-queryd` | 358.9 MiB | 324.4 MiB | 3.125 s | 0.051 核 | 297,203,313 | 331,499 | 12 | 475 |
| `personal-searchd` | 22.8 MiB | 2.1 MiB | 0.000 s | 0.000 核 | 0 | 0 | 3 | 88 |
| **合计** | **684.7 MiB** | **614.4 MiB** | **3.984 s** | **0.065 核** | 283.4 MiB | 0.3 MiB | — | — |

系统物理内存 63.6 GiB，窗口结束时可用 17.7 GiB。

观察：

1. `personal-queryd` 由空闲 87.8 MiB 涨到 358.9 MiB，私有提交 324.4 MiB，读 283.4 MiB。
   这是查询期向量/文本索引按需装载与页缓存，采样窗口内无回收；需在 2–3 分钟静置后复核是否回落。
2. `personal-indexd` 负载期仅增长约 0.2 MiB，查询不经过索引写入路径，符合 query/index 进程分离设计。
3. 总 CPU 平均 0.065 核，查询 p50 约 16–18 ms，未观察到资源争抢或队列饱和。

### 5.3 负载期日志

`indexd.log` / `queryd.log` / `daemon.log` 在 10:06–10:08 窗口内新增 ERROR/WARN 均为 0，
`extract_errors_session=0`，`pending=0`，`heavy=0`，`census_settled=true`。

### 5.4 遗留风险

1. 采样窗口只有 60 s，尚不足以判定 `queryd` 的 358.9 MiB 是否为稳态；需静置后复采样确认回落曲线。
2. 本轮采样使用的是 `b62725c` 之前构建的 Release 二进制；Tier 1 重解析需重启后才生效。

---
 
## 6. 重建后复核窗口（2026-11-11 10:19–10:33 CST）

**性质**：只读复核 + 静置资源采样 + 新二进制查询基准。未重建索引、未改动数据结构。
**源码 HEAD**：`b62725c`
**staging 实例**：10:19 启动（`OmniRepere` 107988、`personal-indexd` 123572、`personal-queryd` 51028、`personal-searchd` 101956）

### 6.1 模型与 lane

```
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载

lanes l2=on clip=on frames=on asr_seconds=600 concepts=on
```

`-AdvancedAnalysis` 生效，6 个模型全部 ready，四个高级 lane 均为 on。

### 6.2 索引账本（未重建，长期压测基线保留）

```
object_docs=140435 content_docs=1289206 pending=0 heavy=0 heavy_in_flight=0
heavy_done=19865 census_settled=true parse_failures=318 extract_errors_session=0
generations object=44487 content=44047
```

`generations` 相对上一窗口（44485）仅 +2，来自 dup/plane 发布，不是重索引。
三个根目录的 census 均已 settle（#6 15522/15658、#9 124906、#10 2）。

### 6.3 静置资源读数（120.6 s，120 个采样点）

| 进程 | WorkingSet | Private Commit | CPU 增量 | 平均占用 | 读字节增量 |
|---|---:|---:|---:|---:|---:|
| `OmniRepere` | 79.1 MiB | 79.7 MiB | 0.031 s | 0.000 核 | 0 |
| `personal-indexd` | 302.7 MiB | 287.5 MiB | 1.609 s | 0.013 核 | 12.4 MiB |
| `personal-queryd` | 204.6 MiB | 173.6 MiB | 0.000 s | 0.000 核 | 0 |
| `personal-searchd` | 7.7 MiB | 2.2 MiB | 0.000 s | 0.000 核 | 0 |
| **合计** | **623.0 MiB** | **569.5 MiB** | **1.640 s** | **0.014 核** | — |

原始产物：`_tmp/bench-results/resource-idle-post-rebuild-20261111/summary.json`、`samples.csv`。

结论：

1. `personal-queryd` 从查询期 358.9 MiB 回落到 214.6 MiB，并在 120 s 内保持平稳（峰值 214.6 MiB），说明查询期增长的主要部分已释放；剩余约 127 MiB 是查询路径按需装载的索引/向量工作集，窗口内未观察到持续增长。
2. 空闲期四个进程合计 CPU 0.014 核；indexd 的 1.6 s CPU 增量来自后台维护节拍（dup plane、census 探针），不是扫描。
3. 合计 WorkingSet 623 MiB、Private Commit 569.5 MiB，符合“后台几乎感觉不到”的目标区间下沿。

### 6.4 新二进制查询基准（daemon path，Top-K=20，20 轮 + 3 预热）

| 查询 | 命中行 | p50 | p95 | p99 |
|---|---:|---:|---:|---:|
| `报告` | 20 | 18.14 ms | 22.18 ms | 27.14 ms |
| `接口` | 20 | 18.51 ms | 20.85 ms | 21.55 ms |
| `photo` | 20 | 17.02 ms | 21.61 ms | 32.74 ms |
| `zhcn` | 2 | 16.51 ms | 20.04 ms | 53.57 ms |
| `中兴人物` | 0 | 14.72 ms | 17.03 ms | 18.39 ms |

五组均为 `generation=44487`。`中兴人物` 返回 0 行符合当前 AND 语义：`中兴` 与 `人物` 单独查询都有命中，但同文档同时包含两词的候选为 0。这是词面 AND 的预期结果，不是查询故障。

正文证据抽查（`接口`、`索引`、`人物`、`中兴`）：文档正文证据可正常返回，例如 epub 与 txt 命中显示 `[正文]` 片段并标注“另有 N 处匹配”，说明正文投影在位。`接口` 的前 8 行全部为文件名命中，属于标题字段权重高于正文的正常排序结果。

### 6.5 新发现：图片描述出现提示词回显与退化重复（KI-2026-11-11-CAP-1）

查询 `索引` 时，正文证据里出现如下已入库描述：

```
[正文] "sthe where Var weights (1-0)8' : add up to one, and gbted 为搜索索引客观描述画面：
        为搜索索引客观描述画面：  为搜索索引客观描述画面：  …"

[正文] "…这是一张关于“二、二”的图文信息图，内容涉及“二、二”的搜索索引、
        搜索索引的搜索索引、搜索索引的搜索索引、…"
```

现象：

1. 部分图片的 caption 把提示词前缀“为搜索索引客观描述画面：”原样回显，且重复多次。
2. 部分 caption 进入退化重复循环（`搜索索引的搜索索引的…`），不再是可检索的客观描述。
3. 这些文本已经写入 content 索引，会污染正文召回与正文证据展示。

定位：提示词为 2026-11-11 新配置的“为搜索索引客观描述画面：先写可辨认的主体与动作…”，小尺寸 VLM 在指令较长时回显指令并进入重复循环；旧 caption 也保留了同类污染。

建议修复（待批准，涉及索引内容变更）：

1. 入库前剥离固定的提示词前缀，并对 n-gram 循环/超长占用做拒绝或截断。
2. 生成侧限制 `max_new_tokens`，并在重复检测命中时按空描述处理，不写入 content。
3. 修复后只重算受影响图片的 caption 段，不做全量重索引；需先量出受影响对象数再决定。

#### 受影响对象量化（2026-11-11，staging 索引 generation=44487）

用 daemon 路径的 `search --top-k 500` 对两种污染形态分别取证，并按 `object_id` 去重：

| 形态 | 查询 | 命中对象数 |
|---|---|---:|
| 提示词原样回显（`为搜索索引客观描述画面：`） | `为搜索索引客观描述画面` | 45 |
| 退化重复（`搜索索引的搜索索引`） | `搜索索引的搜索索引` | 7 |
| **去重并集** | — | **47** |

补充：`data/textstore`（351.3 MB / 25061 个小文件）中 39 个文件含提示词回显串，与上面的 45 个 content 命中
部分重叠（textstore 只保存长正文，短 caption 只在 content 索引里）。结论是污染面很小，**按对象定点重算
caption 段即可，不需要全量重索引**；这也把修复成本从小时级降到分钟级。

### 6.6 遗留问题定性：`parse_failures=318`（KI-2026-11-11-OBS-4）

重启后的首个维护节拍执行了 parse-fail orphan sweep（单趟预算 4096 行，远大于 318），`indexd.log` 没有出现 `retired orphaned parse-failure rows`，即 `removed=0`。

结合 `UAT_Document_Index_Health_2026-11-11.md` §6 的结论（318 行都找不到对应 `file_key`），可以判定这些行属于**已注销的旧测试根**：sweep 按 §53 只判定当前注册根（#6/#9/#10），不删除离线/注销根的失败状态，所以它们既不会被 GC，也不会被判定为当前索引的解析失败。

因此 `index-status` / `doctor` 报出的 318 不是“当前 3 个根目录里有 318 个文件解析失败”，而是历史根留下的诊断残留。建议的修法（未实施）：

1. 统计 `parse_failures` 时只计入 business DB 中仍存在且启用的根，注销根的残留不计入用户可见数字。
2. 或在显式删除根时同步删除该根的 parse-fail/文件行残留（需与 §53 离线语义对齐）。

本轮不改代码，避免在最终测试阶段改动诊断口径。

## 7. 查询负载资源探针（2026-11-11，两次独立运行）

目的：回答“索引静置低占用”之外的问题——**用户连续搜索时**后台进程的真实 CPU / RAM / I/O 代价。
方法：`Measure-Resources.ps1`（1 s 采样）与 CLI 查询循环并发执行，查询经 daemon 路径（`ps.exe search`），
16 个中英文词轮转，`--top-k 20`，每次间隔 300 ms。产物：

- `_tmp/bench-results/resource-queryload-20261111/summary.json`（90 s，237 次查询，约 2.6 qps）
- `_tmp/bench-results/resource-queryload-20261111/run2/summary.json`（60 s，155 次查询，约 2.6 qps）
- 两次均 `models 6/6`、`generation=44487`、`pending=0 heavy=0`，索引账本全程未变。

### 7.1 进程资源

| 进程 | Run A CPU 秒 / 平均核 | Run A WS 峰值 / 结束 | Run B CPU 秒 / 平均核 | Run B WS 结束 |
|---|---:|---:|---:|---:|
| personal-queryd | 8.594 s / 0.095 | 443.8 → 263.0 MiB | 5.484 s / 0.090 | 265.4 MiB |
| personal-indexd | 0.875 s / 0.010 | 302.8 MiB | 0.406 s / 0.007 | 302.8 MiB |
| OmniRepere (GUI) | 0.016 s / 0.000 | 79.0 MiB | 0.000 s / 0.000 | 79.0 MiB |
| personal-searchd | 0.000 s / 0.000 | 7.7 MiB | 0.000 s / 0.000 | 7.7 MiB |
| **合计** | **9.484 s** | **峰值 833.2 / 结束 652.5 MiB** | **5.891 s** | **654.9 MiB** |

### 7.2 I/O

| 运行 | queryd 读 | queryd 写 | indexd 读 |
|---|---:|---:|---:|
| Run A（237 次查询） | 942.5 MiB | 1.32 MiB | 9.2 MiB |
| Run B（155 次查询） | 521.9 MiB | 0.86 MiB | 6.0 MiB |

按查询折算约 **3.4～4.0 MiB 读/查询**。这是 Tantivy 索引 mmap 页进入（1.29 M content docs 的 term/fst 与
posting 页），不是每次重新打开索引文件；两次运行数值接近，说明是稳定的工作集补齐，而不是泄漏。

### 7.3 端到端延迟（含 CLI 进程启动）

| 运行 | 查询数 | empty | p50 | p95 | p99 | max |
|---|---:|---:|---:|---:|---:|---:|
| Run A | 237 | —（见说明） | 41.63 ms | 91.78 ms | 123.42 ms | 420.13 ms |
| Run B | 155 | 0 | 42.57 ms | 93.54 ms | 110.07 ms | 117.04 ms |

说明：Run A 的命中计数正则误匹配了首行 `generation=44487`，因此只采用其延迟与资源数据；
Run B 修正解析后 16 个词全部有命中（empty=0）。该口径包含 `ps.exe` 进程启动（约 20～25 ms），
**不是 daemon 查询延迟**；daemon 内延迟见 §6 基准：p50 14.7～18.5 ms（Top-K 20，20 轮 + 3 预热）。

### 7.4 结论

1. 连续搜索期间后台 CPU 只有约 **0.09 核**，其中 indexd 仅 0.007～0.01 核；GUI 进程几乎不耗 CPU。
2. 内存增量集中在 queryd：查询期峰值 +180 MiB Working Set，负载结束后回落到约 265 MiB，
   比静置基线（204.6 MiB）高约 60 MiB；两次运行结束后数值稳定（263.0 / 265.4 MiB），未见持续增长。
3. 合计驻留在负载结束后约 **655 MiB Working Set**，相对静置基线 623 MiB 增加约 32 MiB，
   属于 queryd 工作集补齐；仍远低于此前 10 GB 级的模型常驻问题。
4. I/O 约 4 MiB/查询，在 NVMe 上无感知；若后续面向 HDD/NAS，需要评估 mmap 预读策略，本次不改。

## 8. 空闲资源探针（2026-11-11 11:10–11:11 CST，90.7 s）

目的：给长期压测基线补一份真正静置的读数，作为后续 UAT 的资源对照（与 §7 的查询负载窗口分开看）。
方法：`Measure-Resources.ps1 -Label goal-continue-idle -DurationSeconds 90 -SampleMs 1000`，
90 个采样点、360 条进程样本（4 个进程 × 90）。产物：
`_tmp/bench-results/resource-idle-20261111c/summary.json`、`samples.csv`。

探针前后 `ping` 均为 `protocol=0.28`，模型状态前后一致为 `models ready 6/6`
（bge 已装载、picodet 已装载、asr 已装载；ocr/clip/vlm 工件就绪按需装载）。

### 8.1 进程资源

| 进程 | 结束 WS | Private Commit 峰值 | CPU 增量 | 平均核 |
|---|---:|---:|---:|---:|
| OmniRepere (GUI) | 82.8 MiB | 83.5 MiB | 0.031 s | 0.000 |
| personal-indexd | 317.5 MiB | 301.6 MiB | 1.203 s | 0.013 |
| personal-queryd | 278.3 MiB | 196.2 MiB | 0.000 s | 0.000 |
| personal-searchd | 8.1 MiB | 2.3 MiB | 0.000 s | 0.000 |
| **合计** | **686.7 MiB** | **583.6 MiB** | **1.234 s** | — |

其中 indexd 的 1.203 s CPU 分布在 90 s 内，主要来自 USN/目录一致性例行检查与慢速内存回收，
不是索引写入；queryd 在完全静置窗口内为 0 CPU、0 I/O。indexd 读增量 9.1 MiB、写增量为 0。

### 8.2 索引账本与系统

探针前后 `index-status` 完全一致：

```text
object_docs=140435 content_docs=1289206 pending=0 heavy=0 heavy_in_flight=0
heavy_done=19865 census_settled=true parse_failures=318 extract_errors_session=0
generations object=44487 content=44047
```

系统总物理内存 63.6 GiB，探针结束时可用 17.7 GiB。

### 8.3 结论

1. 完全静置时四个进程合计约 **687 MiB Working Set / 584 MiB Private Commit**，
   相比缓存仍热的 §6.3 静置读数（623 MiB）高约 64 MiB，差异来自 indexd 的工作集未被系统修剪。
2. indexd 平均 **0.013 核**、queryd 0 核，符合"后台常驻近乎零 CPU"的设计目标。
3. 索引账本零变化，说明静置期没有隐性重扫或后台重算。
4. 该读数作为后续 RC 版本的对照基线；任何版本空闲 WS 超出 687 MiB 的 15% 以上都应视为回归。