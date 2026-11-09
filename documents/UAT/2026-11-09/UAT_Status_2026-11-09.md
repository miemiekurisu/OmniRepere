# OmniRepere UAT 运行状态 — 2026-11-09（真实大目录压测索引进行中）

本文件记录本轮压测的阶段性实测读数与观察项。索引仍在推进，最终 UAT 报告在
收敛后另行汇总；此处只记录已核实的数据，不做推测性结论。

## 1. 制品与源码状态

| 项 | 值 |
|---|---|
| 源码 HEAD | `9abeceb`（`origin/master`，无未推送提交） |
| 运行中的 staging 制品 | `9abeceb`（`_tmp/staging/OmniRepere/Release`，`data/` 为压测基线索引，未重索引） |
| HEAD release 构建 | `cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release -j 1`，Idle 优先级，**12m34s** |
| 构建产物时间（CST） | `ps.exe` 14:17:24、`personal-indexd.exe` 14:23:43、`personal-queryd.exe` 14:27:33、`personal-searchd.exe` 14:28:30 |

SHA-256（HEAD `9abeceb`；`9abeceb` 为纯文档提交，二进制与 `e9ab003` 构建逐字节一致，已与 `_tmp/target/release` 比对）：

```text
ps.exe                33B75B9655779275633D486FAD6B21F9C23FB24DF7F7664496DB59B1E4B63C75
personal-indexd.exe   30AB1290879E7CFA174B6E2B91F3C57779CA8C47A66627B5CE410F23AEB5D7AD
personal-queryd.exe   3AFAFB264238CFDEE18117F7260B071CE9DF88068767FA25202C1C7A7912391F
personal-searchd.exe  D70AAA22939CC7D3BB4CF5A5572848FA2843A35A5F62A04632ABD9F0904823EB
```

## 2. 索引快照

固定配置：`vector_min_similarity=0.6`、`clip_min_similarity=0.3`；roots 共 3 个
（`Z:\Library\电影\Other\zhcn`、`z:\OneDrive\`、`_tmp\uat\scanprobe`）。

| 时间 (CST) | object_docs | content_docs | pending | heavy | heavy_in_flight | heavy_done | census_settled | OneDrive files |
|---|---:|---:|---:|---:|---:|---:|---|---:|
| 14:22 | 98,899 | 870,518 | 0 | 13,243 | 16 | 128 | true | 83,396 / 124,906 |
| 14:29 | 103,189 | 915,201 | 0 | 13,726 | 16 | 132 | true | 86,690 / 124,906 |
| 14:39 | 107,720 | 957,466 | 0 | 14,599 | 16 | 136 | true | 92,225 / 124,906 |
| 14:42:53 | 109,688 | 978,314 | 0 | 14,875 | 16 | 138 | true | — |

派生速率（14:29 → 14:39 窗口）：

- OneDrive 普查：**1,535 files / 10 min ≈ 154 files/min**；剩余 22,681 文件，
  按此速率约 **2.5 h** 收敛（不含后续高位分析）。
- content 平面：**42,265 docs / 10 min ≈ 4,227 docs/min**。
- heavy 完成：14:22→14:42:53 共 **10 个 / 20.9 min ≈ 0.48 /min**；
  最近 3.9 min 为 2 个（≈0.51 /min）。

进程内存（同一时点采样，Private Bytes）：

| 进程 | Working Set | Private |
|---|---:|---:|
| `personal-indexd` | 1,540 MB | 2,013 MB |
| `llama-server` | 1,046 MB | 1,292 MB |
| `personal-queryd` | 119 MB | 102 MB |
| `OmniRepere` (GUI) | 79 MB | 79 MB |
| `personal-searchd` | 8 MB | 2 MB |

合计 Private ≈ **3.49 GB**（含 VLM 进程；VLM 空闲 TTL 到期后应回落）。

## 3. 观察项（待定性，不阻塞当前压测）

1. **heavy lane 只有单 worker，吞吐受串行排空限制**：`heavy_in_flight=16` 恒定
   并非 16 路并发，而是 **单个** `run_heavy_worker` 一次 `pop_batch` 的批大小
   `HEAVY_BATCH = 16`（`crates/ps-engine/src/lib.rs:50`，spawn 点
   `crates/ps-engine/src/lib.rs:3021`）；批内任务由同一 worker 顺序执行。
   实测 `heavy_done` 从 128（14:22）到 138（14:42:53），约 **0.48 /min**。
   按此速率，当前 14,875 条待处理约需 **21 天**；即便按早期较快样本
   1.1 /min 也需约 9 天。结论：L2 深度分析在本机不会随首轮索引收敛，
   需要把"索引完成"与"深度分析完成"分开验收，并把 heavy lane 的并发/分型
   调度（照片并行 vs 视频/ASR 串行）列为后续架构事项。
2. **heavy 积压随普查增长**（13,243 → 14,599）：符合"深度分析不阻塞首轮索引"
   的设计，但意味着"索引完成"必须区分 L0/L1 提交与 L2 深度分析两个口径。
3. **content_docs 曾短暂冻结**在 850,383（约 14:0x），随后恢复增长（现 957,466）。
   需在最终报告中复核是否存在停滞窗口及其原因。
4. **日志噪声**：symphonia mp3 `malformed bitstream` 以 INFO 级别大量输出；
   `single-pass video fan-out partially recovered` WARN（keyframes=8、samples 有值）。
   两者都不导致崩溃，但会掩盖真实告警，建议后续降级/聚合。
5. **偶发 IPC 连接失败**：14:04 左右 `ps.exe index-status` 报
   `connect to daemon at 'personal-searchd.sock'` 失败，同目录重试成功。
6. **跨版本兼容已核实**：用 HEAD `e9ab003` 的 `ps.exe` 直连仍在运行的
   `6d2692b` 服务执行 `duplicates 6 17944049434431001015 5` → `n=1`，
   证明 b 层去重判定与索引持久化格式兼容，**不需要重索引**。

## 4. staging 制品替换与免重索引验证（2026-11-09 14:5x CST）

- `Stage.ps1` 按"跳过 `data/`"重新布置 `_tmp/staging/OmniRepere/Release`，源码 HEAD
  由 `6d2692b` 提升到 `9abeceb`；`data/`（压测基线索引）原样保留，**未重索引**。
- 二进制 SHA-256 与 `_tmp/target/release` 逐一比对一致（4 个 exe 全部相同），
  说明 staging 内没有混杂旧制品。
- 重启后 5 个进程齐全：`OmniRepere`(GUI)、`personal-searchd`、`personal-indexd`、
  `personal-queryd`、`llama-server`；`models` 输出 `ready 6/6`，
  `lanes l2=on clip=on frames=on asr_seconds=600 concepts=on`。
- 重启后索引计数未归零（`object_docs≈114,000 / content_docs≈1,010,000`），
  `census_settled=true`，证明索引持久化格式与当前二进制兼容。

## 5. 语义检索"零命中"的定性结论：阈值门控，不是缺陷

用独立只读 probe（临时 endpoint `ps-trace-probe` + `PS_QUERY_TRACE`，不影响主实例）
抓取 gate 级 trace：

BGE 文本塔（`vector_min_similarity=0.6`）：

```text
stream "日落"      bge_gate raw=12 top1=0.525 top3=0.517 p50=0.506 min=0.501 floor=0.600
stream "海边日落"  bge_gate raw=12 top1=0.538 top3=0.536 p50=0.522 min=0.513 floor=0.600
                   bge_kept kept=0 dropped=12
```

CLIP 图像塔（`clip_min_similarity=0.3`，打开 clip lane 后测得）：

```text
stream "日落"           clip_gate raw=12 top1=0.274 top3=0.267 p50=0.260 min=0.255 floor=0.300
stream "beach sunset"   clip_gate raw=96 top1=0.298 / 0.282（AND 集合两叶子各 96）
                        kept=0 dropped=12 / 96
```

结论：

1. 两条语义通道都在运行、模型都已装载、候选集都非空（raw=12 / 96），
   但 top1 相似度低于既定绝对下限，因此全部被 gate 丢弃。
2. 这是**阈值门控**行为，不是索引缺失、模型未加载或查询解析失败。
3. 词法通道正常：`search "海滩"`、`search "日落"` 均有命中。
4. 语义查询的 natural-language 解析正确：`"海边日落"` → `whole`；
   `"海滩 黄昏"` → `sets`（AND 两叶）；带数字/扩展名的词形 → `blocked`。
5. 由于 objective 明确要求 `vector_min_similarity=0.6` / `clip_min_similarity=0.3`
   固定不变，本轮**不修改阈值**，只登记为待用户决策项（见 KNOWN_ISSUES 新增条目）。

probe 已完全清理：queryd 探针进程已退出；`_tmp/trace-probe/` 与
`Release/config.trace.toml` 均已删除。

## 6. 最新快照（2026-11-09 15:06 CST）

```text
index paused=false object_docs=114244 content_docs=1011242 pending=0
      heavy=15587 heavy_in_flight=16 heavy_saturated=false heavy_done=184
      heavy_enabled=true census_settled=true
scan  expected_total=140566 skipped_total=136 (roots may nest)
#6 Z:\Library\电影\Other\zhcn   files=15522 / 15658 skipped=136 hashes=0c/0r
#9 z:\OneDrive\                files=98722 / 124906 skipped=0  hashes=5047c/0r  (reconcile 进行中)
#10 scanprobe                  files=2 / 2
models ready 6/6（bge 已装载、ocr 就绪、picodet 已装载、clip 就绪、vlm 就绪、asr 已装载）
lanes  l2=on clip=on frames=on asr_seconds=600 concepts=on
```

资源（Private / WorkingSet）：

| 进程 | Private | WorkingSet | 累计 CPU 秒 |
|---|---:|---:|---:|
| `llama-server` | 1,297 MB | 1,046 MB | 698 |
| `personal-indexd` | 1,376 MB | 1,124 MB | 538 |
| `personal-queryd` | 158 MB | 186 MB | 3 |
| `OmniRepere` (GUI) | 80 MB | 79 MB | 1.3 |
| `personal-searchd` | 2 MB | 8 MB | 0 |

合计 Private ≈ **2.91 GB**（较 14:42 的 3.49 GB 回落约 0.58 GB，主要是
`personal-indexd` 从 2,013 MB 降到 1,376 MB）。

heavy 排空速率修正：`heavy_done` 14:42:53 = 138 → 15:06:25 = 185，即
**47 个 / 23.5 min ≈ 2.0 /min**，明显快于早前 0.48 /min 的窗口。说明此前
0.48 /min 的样本受当时批次构成（视频/ASR 重任务）影响，不能作为稳态结论；
需要按对象类型分别统计（照片 vs 视频 vs 音频）后再定并发方案。

#9 reconcile 的推进形态（15:06→15:10）：files 99,259 → 100,097（+838 / 3.7 min ≈ 226 files/min），
随后 1 分钟内 files 不变而 hashes 从 6,093 → 6,427（+334），即先枚举、再批量哈希的两段式推进，
单点采样会看到“忽快忽慢”。按 226 files/min 估算，剩余约 24,800 文件需约 1.8 h 完成枚举，哈希阶段另计。

15:14–15:20 的 6 分钟连续采样（每分钟一次，`index-status`）：

| 时间 (CST) | object_docs | content_docs | heavy | heavy_done | #9 files | #9 hashes |
|---|---:|---:|---:|---:|---:|---:|
| 15:14:49 | 117,345 | 1,036,156 | 16,041 | 189 | 101,828 | 8,012 |
| 15:15:49 | 117,345 | 1,036,156 | 16,041 | 189 | 101,828 | 8,424 |
| 15:16:49 | 118,152 | 1,041,364 | 16,181 | 190 | 102,636 | 8,708 |
| 15:17:49 | 118,493 | 1,046,171 | 16,242 | 191 | 102,978 | 9,222 |
| 15:18:49 | 119,226 | 1,051,895 | 16,369 | 192 | 103,712 | 9,699 |
| 15:19:49 | 119,443 | 1,056,479 | 16,412 | 193 | 103,930 | 9,972 |
| 15:20:49 | 119,856 | 1,060,367 | 16,476 | 194 | 104,344 | 10,394 |

6 分钟窗口派生速率：

- `#9 files`：+2,516 ≈ **419 files/min**；剩余 20,562 → 约 **49 min** 完成枚举。
- `#9 hashes`：+2,382 ≈ **397 files/min**（哈希只覆盖需要内容摘要的文件，约占普查量的 10%）。
- `content_docs`：+24,211 ≈ **4,035 docs/min**；`object_docs`：+2,511 ≈ 419/min（与文件普查同步）。
- `heavy_done`：+5 ≈ **0.83 /min**；当前积压 16,476，按此速率约 13 天，属 L2 后台分析口径，
  不代表首轮索引未完成。

## 7. 收敛状态（2026-11-09 16:31 CST 复核）

- **#9 已收敛**：`files=124,906 / expected=124,906`、`skipped=0`、
  `pending=0`、`census_settled=true`；`object_docs` 静止在 140,435。
- `#6` 稳定在 `15,522 / 15,658`（136 个文件被跳过，属预期差异）；
  `#10` 为 2/2。
- `content_docs` 仅剩极小尾速（约 47 docs/min）收尾。
- **heavy 仍在后台排空**：`heavy=19,455`、`heavy_done=410`，末段约
  6.2 /min，属 L2 深度分析口径，不代表首轮索引未完成
  （`doctor warn heavy-pending` 为预期状态）。
- 完整报告见 `documents/UAT/2026-11-09/UAT_Report_2026-11-09.md`。

## 8. 后续步骤

- 语义检索阈值（BGE 0.6 / CLIP 0.3）是否下探，待用户决策后再改配置并重测。
- heavy 分型并发（照片并行 / 视频与 ASR 串行）列为下一轮架构事项。

## 9. 文档索引错误审计与库体积（2026-11-10 CST 只读复核）

索引进程未中断，本节全部为只读观测（日志读取用共享读句柄，DB 未打开）。

### 9.1 日志侧：无真实错误

| 日志 | 字节 | 行数 | 级别 token 统计 |
|---|---:|---:|---|
| `indexd.log` | 700,565 | 6,711 | INFO=6,772 |
| `indexd.log.1` | 1,048,547 | 10,067 | INFO=10,067 |

`ERROR` / `WARN` / `PANIC` / `DEBUG` / `TRACE` 作为日志级别出现次数全部为 **0**。
正则 `\bERROR\b` 命中 3 次，全部是 INFO 行里的结构化字段 `error=`（照片像素超过策略上限，
`photo decode declined by policy`），不是文档解析错误。关键词
`parse_fail` / `docx` / `xlsx` / `pptx` / `Unsupported` / `corrupt` / `merge_conflict` 均为 0 命中。

结论：**日志层面文档索引没有报错**，但这一结论的证明力受限（见 9.3）。

### 9.2 正向抽检：正文抽取可用

`ps.exe search <q> --ext <ext>` 实测（全部返回 `[正文]` 片段）：

| 查询 | 类型 | 结果字段 |
|---|---|---|
| 违约责任 | pdf | `[正文]`（专利共同申请协议） |
| 合计 / 金额 | docx | `[正文]`（理赔数据结构） |
| 意外险新规 | pptx | `[正文]`（2022Q1 处室汇报） |
| CHINA CONTINENT INSURANCE | pptx | `[正文]`（司庆模板、理赔反欺诈汇报、创新规划汇报-KURISU 系列） |

**单个异常样本**：`Z:\OneDrive\文档\大地\工作汇报\述职报告\创新规划汇报.pptx`
（3.37 MiB / 11 slides）离线可读出 slide1 文本「中国大地保险 人工智能创新规划汇报 / 信息科技部 /
人工智能-数据分析应用处」，但 `--ext pptx` 查询「创新目标划分」「各创新目标详细介绍」「中国大地保险」
对该文件只在 `[文件名]` 命中、无 `[正文]`；同目录 `-KURISU-HOME-SERVER`、`-2`、`-3`、`-4`
四个变体均有正文。判定为**单文件正文未入库**（疑似抽取失败被持久化为 parse-fail 且未重试），
不是 PPTX 格式整体失效。

### 9.3 新发现 KI：解析失败完全不可观测（记录，暂不改）

- 内容抽取失败在 `crates/ps-engine/src/indexer.rs:3837` 走 `tracing::debug!`，而运行级别为 INFO，
  因此**任何 docx/xlsx/pptx/pdf 解析失败在日志里都不留痕**（9.1 的「0 错误」因此不能证明零失败）。
- 失败行持久化在 `engine.redb` 的 `engine_state` 表：key = `b'f' + root_id_be + object_id_be`
  （17 B），value 为 17 B `ParseFailRecord { parser_ver u32, class u8, attempt_count u32, retry_after_ms u64 }`
  （`indexer.rs:39xx` 附近）。该库被 indexd 以 redb 单写者方式独占，**在线无法读取**，
  所以在不重启 daemon 的前提下无法给出 parse-fail 行数。
- `Indexer.extract_errors: AtomicU64`（`indexer.rs:595/954/3837`）存在但**未暴露**给 CLI/doctor，
  是第二个观测盲区。
- 建议（下一轮修复）：抽取失败按聚合方式 WARN 输出（限速、每类每 N 条聚合一次），并在 `doctor`
  中暴露 `extract_errors` 与 `parse_fail_rows`，使「文档索引有没有报错」可被直接回答。

### 9.4 索引库体积（读取时刻仍在增长）

根目录 `_tmp/staging/OmniRepere/Release/data`：**48,970 文件 / 2,294,014,746 B = 2,187.7 MiB（≈2.14 GiB）**。

| 区域 | 文件数 | MiB |
|---|---:|---:|
| content-index | 264 | 1,104.2 |
| textstore | 24,000 | 351.0 |
| object-index | 151 | 283.4 |
| previews | 22,535 | 167.8 |
| engine-state（`engine.redb`） | 1 | 126.3 |
| 根目录（`image-vectors.bin` 61.7 + `vectors.bin` 60.5 + `concepts.sqlite` 1.2） | 3 | 123.4 |
| dup-plane | 3 | 28.5 |
| logs | 4 | 1.7 |
| timeline | 2,008 | 1.3 |
| business | 1 | 0.2 |

单文件最大：`engine.redb` 126.3 MiB、`content-index` 最大 `.idx` 约 90 MiB。
textstore 分片 24,000 个、previews 22,535 个，随 heavy 深度分析继续增长。磁盘 D: 余量 **8.21 GB / 591.79 GB 已用**。

## 10. 复核 2026-11-10 06:30（索引已收敛后）：文档索引错误 + 索引库体积

索引已收敛：`pending=0 heavy=0 heavy_in_flight=0 census_settled=true heavy_done=19865`，
`generations object=44435 content=44027`，进程未中断，全部为只读观测。

### 10.1 文档索引错误——INFO 及以上仍无文档解析错误

| 日志 | 字节 | 行数 | DEBUG/TRACE | WARN | ERROR |
|---|---:|---:|---:|---:|---:|
| `indexd.log` | 664,712 | 6,361 | 0 / 0 | 7 | 2 |
| `indexd.log.1` | 1,048,530 | 10,065 | 0 / 0 | 0 | 0 |
| `queryd.log` | 37,114 | 222 | 0 / 0 | 0 | 0 |
| `daemon.log` | 13,921 | 106 | 0 / 0 | 0 | 0 |

9 条告警全部是网络盘，与文档解析无关，且都集中在 19:58–20:00 的同一次网络瞬断：

- `ERROR notify::windows: unknown error in ReadDirectoryChangesW` ×2，目录为
  `\\?\UNC\192.168.2.100\storage\Library\电影\Other\zhcn` 与 `\\?\UNC\192.168.2.100\storage\OneDrive`（error 64）。
- `WARN source scan failed ... root=9 path=z:\OneDrive\ error=io error: 找不到网络路径 (os error 53)` ×3。
- `WARN reconcile removed nothing: scan was incomplete` ×4（保护性保留未访问状态行）。

正则 `WARN|ERROR` 共 13 命中，其中 4 条是 INFO 行的结构化字段
`error=photo decode refused: N pixels above policy`（大照片按像素策略拒绝解码），不是文档错误。
`DEBUG`/`TRACE` 级别出现次数为 0，即 §9.3 的盲区仍存在：docx/xlsx/pptx/pdf 解析失败依旧只走
`tracing::debug!`，日志不留痕。

正向证据（staging 稳定实例）：

- `search "剩余价值率"` → 5 条 docx/pptx，全部带 `[正文]` 片段与「另有 N 处匹配」。
- `search "root verify"` → `probe-a.txt` / `probe-b.txt` 返回 `[正文] "root verify a"`，纯文本通道
  （`content.rs:29` PLAINTEXT_EXTENSIONS = txt/md/log/htm/html/srt）正常。
- 索引库内 live 计数与 daemon 自报逐位一致：

| 索引 | segments | max_doc | deleted | live | 删除占比 |
|---|---:|---:|---:|---:|---:|
| `content-index` | 38 | 1,318,512 | 29,306 | 1,289,206 | 2.22% |
| `object-index` | 16 | 148,406 | 7,971 | 140,435 | 5.37% |

`content_docs=1,289,206`、`object_docs=140,435` 与上表相同，文档入库计数没有虚报。

### 10.2 索引库体积（2026-11-10 06:30 读数）

`_tmp/staging/OmniRepere/Release/data`：51,081 文件 / 2,209.01 MiB（约 2.16 GiB）。

| 组件 | 文件数 | MiB |
|---|---:|---:|
| `content-index/` | 264 | 1,115.01 |
| `textstore/` | 25,061 | 351.33 |
| `object-index/` | 139 | 283.27 |
| `previews/` | 23,597 | 173.80 |
| `engine-state/engine.redb` | 1 | 126.25 |
| `image-vectors.bin` | 1 | 63.79 |
| `vectors.bin` | 1 | 62.70 |
| `dup-plane/` | 3 | 28.50 |
| `logs/` | 4 | 1.68 |
| `timeline/` | 2,008 | 1.27 |
| `concepts.sqlite` | 1 | 1.25 |
| `business/` | 1 | 0.16 |

与 §9.4 相比：content-index +10.8 MiB、textstore 24,000→25,061 分片、previews 22,535→23,597，其余基本不变；
增量来自收敛前最后一批深度分析，heavy 队列此刻已为 0。
单文件最大 `engine.redb` 126.25 MiB；textstore 最大分片 11,092,996 B，均值约 14.7 KiB。
磁盘：D: 余 8.02 GiB，C: 余 12.52 GiB——content-index 下次大合并前需先腾空间。

### 10.3 仍未解决的单文件项（沿用 §9.2 样本）

`Z:\OneDrive\文档\大地\工作汇报\述职报告\创新规划汇报.pptx`（3.37 MiB / 11 slides）在收敛后仍然只在
`[文件名]` 命中：`search "创新目标划分"`、`search "中国大地保险"` 均未返回其正文，而同目录 4 个
`-KURISU-HOME-SERVER*` 变体都有正文。判定维持：单文件正文未入库（疑似 parse-fail 行按 Permanent 7 天窗口未重试），
不是 PPTX 通道整体失效；待 §9.3 的观测盲区修复后一次性确认。

### 10.4 文档抽取失败的真实分布（2026-11-10 07:20–07:45 实测）

日志仍然看不到解析失败（§9.3 盲区未修），因此改用真实抽取器直接采样 `Z:\OneDrive\文档`：

| 扩展名 | 样本 | ok | err | truncated | 失败类别 |
|---|---:|---:|---:|---:|---|
| docx | 40 | 39 | 1 | 0 | `office container` |
| pptx | 40 | 39 | 1 | 0 | `office container` |
| xlsx | 40 | 38 | 2 | 0 | `office container` |
| txt | 40 | 40 | 0 | 1 | 超过 25 MiB 上限按策略截断 |
| htm / html | 40 / 40 | 80 | 0 | 0 | — |
| md / log | 7 / 4 | 11 | 0 | 0 | — |

即 Office 容器整体失败率约 3.3%（4/120），全部是容器级错误，不是编码或字段问题。
`parse-check` 不输出文件名，故追加一次 zip 目录级全量探测（等价于 OOXML 容器判定）：

- 枚举 `Z:\OneDrive\文档` 下全部 docx/pptx/xlsx：**1,735 个，8 个容器不可读（0.46%）**。
- 失败文件全部 `Attributes=Normal`（非 OneDrive 占位挂起态）：

| 文件 | 字节 | 失败原因 |
|---|---:|---|
| `icansee\工作分解（2016-07-20）.xlsx` | 112,120 | End of Central Directory record could not be found |
| `TPbackup\Merkel  OB用例\需求用例模板.docx` | 0 | Central Directory corrupt |
| `大地\服务器清单.xlsx` | 29,696 | End of Central Directory record could not be found |
| `大地\Project\创新技术实施方案\…- 各业务系统 机器学习模型服务系统.docx` | 1,092,096 | 同上 |
| `大地\Project\创新技术实施方案\…- 各业务系统.docx` | 1,096,192 | 同上 |
| `大地\Project\机器学习模型服务系统\XC\…- 各业务系统.docx` | 1,020,416 | 同上 |
| `大地\Project\机器学习模型服务系统\XC\验收材料更新\…现场技术验收报告（2023年）V6-定稿…docx` | 451,072 | 同上 |
| `大地\Project\爬虫\爬虫.docx` | 0 | Central Directory corrupt |

结论：**失败源是文件本身截断/损坏（2 个 0 字节、6 个缺失 zip 目录尾记录），不是抽取器缺陷**；
这些文件在索引里只留下 `ParseFailRecord`（Permanent 类 7 天退避），正文预期为空。
风险在于该状态对用户完全不可见——`extract_errors()` 无产线读取路径，`doctor` 不暴露 parse-fail 计数。
建议（未改生产代码）：把 parse-fail 计数与最近失败样本接入 `doctor` / 设置页诊断，并把失败日志从 `debug!`
提升为带 path 与错误分类的 `warn!`。

### 10.5 索引库体积复核（2026-11-10 07:30 读数）

`_tmp/staging/OmniRepere/Release/data`：51,081 文件 / 2,209.02 MiB（2.16 GiB），与 §10.2 一致，本轮无新增写入。

补充结构细节：

- `content-index/`：42 组 `.idx/.pos/.term/.store` 分片（含已合并待 GC 的旧分片），`.idx` 合计 678.46 MiB，最大单段 90.24 MiB。
- `object-index/`：21 组分片，`.idx` 合计 150.46 MiB，最大 31.44 MiB。
- `textstore/`：256 个哈希分片目录，25,061 个 blob，平均约 14.7 KiB，合计 351.33 MiB。
- 发现 1 个残留合并临时文件 `content-index/*.tmpsysSkE`（0.01 MiB），不影响正确性，下次提交或 GC 会清掉。
- 磁盘余量：C: 12.12 GiB、D: 7.09 GiB、Z: 1,991.72 GiB。content-index 下次大合并（约需 1.1 GiB 临时空间）前 D 盘仍有空间，但已进入警戒区。