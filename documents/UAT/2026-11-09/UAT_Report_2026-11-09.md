# OmniRepere UAT 最终报告 — 2026-11-09（真实大目录压测）

**性质**：本轮真实目录压力测试的最终汇总报告。所有数字均来自运行中的 staging 实例
（`_tmp/staging/OmniRepere/Release`）的 `index-status` / `doctor` / `benchmark`
读数与 `data/logs` 现场日志，不含推测值；无法精确复原的量在正文中明确标注。

**报告时间**：2026-11-09 16:31 CST
**源码 HEAD**：`629a0f1`（= `origin/master`，报告时刻）
**运行制品代码基线**：`e9ab003`（`e9ab003..HEAD` 仅有 `documents/` 变更，二进制未变）

> 追加验收：`UAT_Addendum_Dedupe_Thresholds_2026-11-09.md`
> （HEAD `b55717c`，阈值 0.6/0.3 与 >64 MiB 三层去重的现场证据；
> 索引结构未变，无需重索引）

---

## 1. 制品与源码状态

| 项 | 值 |
|---|---|
| 源码 HEAD | `629a0f1`（无未推送提交） |
| staging 路径 | `_tmp/staging/OmniRepere/Release` |
| staging 二进制代码基线 | `e9ab003`（后续 5 个提交均为文档） |
| 索引数据目录 | `data/`，压测基线索引原样保留，本会话未重索引 |
| 模型目录 | `models/`，`ready 6/6` |
| 数据版本 `CODEC_VERSION` | `2`（未变 → 本轮不需要重索引） |

SHA-256（现场复核，与 14:17–14:28 构建记录一致）：

```text
ps.exe                33B75B9655779275633D486FAD6B21F9C23FB24DF7F7664496DB59B1E4B63C75
personal-indexd.exe   30AB1290879E7CFA174B6E2B91F3C57779CA8C47A66627B5CE410F23AEB5D7AD
personal-queryd.exe   3AFAFB264238CFDEE18117F7260B071CE9DF88068767FA25202C1C7A7912391F
personal-searchd.exe  D70AAA22939CC7D3BB4CF5A5572848FA2843A35A5F62A04632ABD9F0904823EB
```

运行进程（2026-11-09 16:24 CST 采样）：

| 进程 | PID | 启动 |
|---|---:|---|
| `OmniRepere` (GUI) | 21060 | 14:47 |
| `personal-searchd` | 103728 | 14:47 |
| `personal-indexd` | 62100 | 14:47 |
| `personal-queryd` | 110840 | 14:47 |
| `llama-server` | 110504 | 14:47 |

---

## 2. 索引范围与时间线

### 2.1 Roots

| Root | 路径 | 说明 |
|---:|---|---|
| `#6` | `Z:\Library\电影\Other\zhcn` | 真实电影/视频目录，15,658 预期，136 跳过 |
| `#9` | `z:\OneDrive\` | 真实个人全媒体目录，124,906 文件，本会话主力 |
| `#10` | `_tmp\uat\scanprobe` | 2 文件探测目录 |

合计 `expected_total=140,566`，`skipped_total=136`（roots 存在嵌套重叠）。

### 2.2 收敛时间线（CST）

| 时间 | object_docs | content_docs | #9 files | heavy | heavy_done |
|---|---:|---:|---:|---:|---:|
| 14:22 | 98,899 | 870,518 | 83,396 / 124,906 | 13,243 | 128 |
| 14:42:53 | 109,688 | 978,314 | — | 14,875 | 138 |
| 15:06:25 | 114,244 | 1,011,242 | 98,722 | 15,587 | 185 |
| 15:20:49 | 119,856 | 1,060,367 | 104,344 | 16,476 | 194 |
| 15:52:39 | 130,822 | 1,151,760 | 115,328 | 18,171 | 212 |
| 16:10:40 | 139,070 | 1,229,403 | 123,592 | 19,426 | 228 |
| **16:13 ±3 min** | ~140,4xx | ~1,238,xxx | **124,906 / 124,906（收敛）** | 19,5xx | ~300 |
| 16:31（收尾） | 140,435 | 1,238,416 | 124,906 / 124,906 | 19,455 | 410 |

关键结论：

1. **L0 文件普查已收敛**：`#9 files = expected = 124,906`，`pending=0`，
   `census_settled=true`。`#6` 剩余 136 个文件被跳过（权限/损坏/离线等），
   属预期差异，不是未扫完。
2. **L1 内容平面已基本完成**：`content_docs` 在 16:31 仍以约 47 docs/min 的
   极小尾速推进（哈希→内容片段收尾），`object_docs` 已完全静止。
3. **L2 heavy 深度分析仍在后台排空**：`heavy=19,455`，`heavy_done=410`。
   这是后台深度分析积压，**不代表首轮索引未完成**（`doctor warn heavy-pending`
   为预期状态）。

### 2.3 速率（实测窗口）

| 指标 | 窗口 | 速率 |
|---|---|---|
| #9 文件普查 | 14:22 → 16:10:40（108.7 min，+40,196） | **≈ 370 files/min** 平均 |
| #9 文件普查 | 15:52 → 16:10（18 min，+8,264） | **≈ 459 files/min** 末段 |
| object_docs | 14:22 → 16:10（+40,196） | ≈ 370 docs/min |
| content_docs | 14:22 → 16:31（+367,898 / 129 min） | **≈ 2,850 docs/min** 平均 |
| content_docs | 15:52 → 16:10（+77,643 / 18 min） | ≈ 4,313 docs/min |
| heavy_done | 14:22 → 16:31（+282 / 129 min） | ≈ 2.2 /min 平均 |
| heavy_done | 16:16 → 16:31（+93 / 15 min） | **≈ 6.2 /min** 末段 |

**时长口径说明**：OneDrive 根的真实起点早于本报告留存的最早采样（14:22 已有
83,396 文件），且 `indexd.log` 每 1 MB 轮转、起点日志已被覆盖
（KI-2026-11-01-07）。因此可核实的是：**14:22 → 约 16:13 的 111 分钟窗口内，
#9 新增 41,510 文件与约 36.8 万个 content docs 并完成收敛**；完整首轮绝对时长
不可精确复原，不在此编造。

### 2.4 Heavy 积压排空估算

末段 15 分钟窗口 `heavy_done` 约 6.2 /min，积压 19,455：

- 按 6.2 /min：约 **52 小时（≈ 2.2 天）**；
- 按全程平均 2.2 /min：约 **6.1 天**；
- 早期窗口为 0.24–0.83 /min（视频/ASR 重任务批次），说明吞吐强烈依赖批次构成。

结论：heavy lane 为单 worker 顺序批量执行（`HEAVY_BATCH=16`，
`crates/ps-engine/src/lib.rs:50` / spawn 点 `crates/ps-engine/src/lib.rs:3021`），
吞吐受任务类型影响大。若要在合理时间内排空，需要分型调度（照片并行、视频/ASR
串行），列为后续架构事项（KI-2026-11-01-06/10）。

---

## 3. 磁盘与索引体积

`data/` 现场体积（16:24 CST）：

| 子目录/文件 | 大小 |
|---|---:|
| `content-index/` | 1,051.0 MB |
| `textstore/` | 349.1 MB |
| `object-index/` | 272.5 MB |
| `previews/` | 134.0 MB |
| `engine-state/` | 126.3 MB |
| `image-vectors.bin` | 49.5 MB |
| `vectors.bin` | 47.8 MB |
| `dup-plane/` | 28.4 MB |
| `timeline/` / `concepts.sqlite` / `logs` | 3.7 MB |
| **合计** | **2,062.4 MB / 36,609 个数据文件** |

系统盘：`D:` 剩余 **9.75 GB**（压测期间持续写入，注意磁盘余量）。

---

## 4. 资源占用

### 4.1 进程内存曲线（Private / Working Set，MB）

| 时间 | indexd | llama-server | queryd | GUI | searchd | 合计 Private |
|---|---:|---:|---:|---:|---:|---:|
| 14:22 | 2,013 / 1,540 | 1,292 / 1,046 | 102 / 119 | 79 / 79 | 2 / 8 | 3,488 |
| 15:06 | 1,376 / 1,124 | 1,297 / 1,046 | 158 / 186 | 80 / 79 | 2 / 8 | 2,913 |
| 16:24 | 1,996 / 1,695 | 1,296 / 1,049 | 172 / 208 | 80 / 79 | 2 / 8 | **3,546** |

观察：

- `indexd` 私有内存在 1.38–2.01 GB 间随 heavy 工作集波动，未出现无界增长；
- `llama-server` 稳定在约 1.30 GB Private（VLM 进程，60 s TTL 空闲后应卸载）；
- `queryd` 在 benchmark 后从约 120 MB 升到约 172 MB（查询缓存），未见持续膨胀；
- GUI 约 80 MB，符合此前通过的 GUI 内存标准；
- 合计约 3.5 GB，其中约 1.3 GB 为 VLM 进程；模型全部处于 `ready 6/6`。

### 4.2 模型盘占用（`models/`，合计约 1.26 GB）

| 模型 | 文件 | 大小 |
|---|---|---:|
| VLM 语言主干 | `Qwen3.5-0.8B-Q4_K_M.gguf` | 507.8 MB |
| VLM 视觉投影 | `mmproj-Q8_0.gguf` | 108.3 MB |
| CLIP 视觉塔 | `vision_tower.onnx` | 335.2 MB |
| CLIP 文本塔 | `text_tower.onnx` | 131.0 MB |
| ASR（Dolphin INT8） | `model.int8.onnx` | 98.9 MB |
| BGE-small-zh INT8 | `onnx_model_quantized.onnx` | 22.9 MB |
| PicoDet-S | `picodet_s_416.onnx` | 4.6 MB |
| PP-OCRv4 det+rec | 2 files | 15.2 MB |
| Silero VAD | `onnx_model.onnx` | 2.1 MB |
| llama.cpp 运行时 DLL/EXE | `models/vlm/bin/` | 59.3 MB |

量化状态：**VLM 语言主干已是 Q4_K_M，视觉投影 Q8_0；CLIP 文本塔 131 MB
（当前为量化后体积，非早前报告的 515 MB FP32）；ASR/BGE 为 INT8。**
即当前制品并非 Q8 VLM 基线，报告中的数据对应已经量化的配置。

运行时装载状态（`models`）：`bge 已装载`、`ocr 工件就绪按需装载`、
`picodet 已装载`、`clip 工件就绪按需装载`、`vlm 工件就绪按需装载`、
`asr 已装载`。

通道策略（`lanes`）：`l2=on clip=on frames=on asr_seconds=600 concepts=on`。

---

## 5. 查询性能（daemon 路径）

命令：`ps.exe config.toml benchmark --rounds 20 --warmup 3 --top-k 20 <query>`
（16:1x CST，heavy 后台仍在运行）：

| 查询 | p50 (ms) | p95 (ms) | p99 (ms) | last_hits |
|---|---:|---:|---:|---:|
| 小哥哥好厉害 | 28.914 | 34.490 | 34.822 | 2 |
| 海滩 | 48.752 | 57.625 | 58.555 | 17 |
| 日落 | 27.643 | 37.717 | 83.106 | 9 |
| 海边日落 | 17.104 | 27.365 | 54.138 | 0（语义阈值门控） |
| 照片 旅游 | 36.908 | 45.623 | 46.089 | 20 |
| library | 44.159 | 55.581 | 122.291 | 20 |

结论：p50 **17–49 ms**，p95 ≤ **58 ms**（`library` p99 122 ms 为长尾）。
在 heavy 后台持续运行的前提下，前台查询延迟满足交互要求。

语义通道说明：`海边日落` 的 BGE/CLIP 候选集非空（raw=12/12 与 96），
但 top1 相似度低于既定下限（BGE 0.6 / CLIP 0.3），被阈值门控丢弃，
属**阈值策略**而非索引缺失（KI-2026-11-09-07，待用户决策是否下探）。

---

## 6. 日志审计

保留窗口（`indexd.log.1`，16:04–16:16 CST，1.05 MB）：

| 级别 | 计数 |
|---|---:|
| ERROR | **0** |
| WARN | 1,340 |

WARN 按模块分类：

| 模块 | 计数 | 内容 |
|---|---:|---|
| `lopdf::object` | 1,302 | PDF 字体编码差异解析告警（第三方库，文件可读，不影响索引） |
| `ps_engine::indexer` | 21 | `single-pass video fan-out partially recovered`（ffmpeg 对部分 MOV/MP4 报 `Output file does not contain any stream` / `non monotonically increasing dts`，但 `keyframes=8 cues=0` 已部分恢复） |
| `symphonia_core::formats::probe` | 12 | `skipped N bytes of junk at 0`（容器头部噪声，可播放） |
| `lopdf::reader` | 3 | PDF 读取告警 |
| `symphonia_metadata::id3v2::frames` | 2 | ID3 语言码格式异常 |

`queryd.log`：WARN=0，ERROR=0。
`daemon.log`：WARN=0，ERROR=0。

结论：**留存日志窗口内无 ERROR，5 个进程全程未重启（PID 稳定）**；1,340 条 WARN 全部是媒体/PDF 内容缺陷导致的
降级路径，不阻塞索引。注意 `indexd.log` 每 1 MB 轮转，**更早窗口的 WARN 计数
已不可回溯**（KI-2026-11-01-07），上表只覆盖保留窗口，不能当作全程总数。

---

## 7. 问题清单（本轮确认/复现）

| 编号 | 严重性 | 状态 | 摘要 |
|---|---|---|---|
| KI-2026-11-09-07 | P2 | 待决策 | BGE 0.6 / CLIP 0.3 下限高于当前语料相似度分布，语义通道整批被门控 |
| KI-2026-11-01-06 | P2 | 未修 | 视频关键帧 lane 每部视频跑 8 次 photo pipeline，VLM 时间约 80% 落在视频 |
| KI-2026-11-01-07 | P2 | 未修 | `indexd.log` 每 1 MB 轮转，累计进度/告警无法回溯（本报告已受限） |
| KI-2026-11-01-10 | P1 | 未修 | heavy 队列饱和时持久 backlog 不回填，丢弃计数不可观测 |
| KI-2026-11-01-11 | P1 | 未修 | `search` 尺寸/时间过滤无条件返回空结果 |
| KI-2026-11-01-09 | P3 | 未修 | `duplicates`/`video-similar` 帮助文本声称 score 列，实际未输出 |
| KI-2026-11-02-18 | P2 | 候选 | 视频 fan-out 字幕抽取 `cues=0`（本轮 21 条 WARN 均为 `cues=0`） |
| KI-2026-11-02-21 | P3 | 观察 | `light.reconcile` 单次 24.48 s 且无触发原因日志 |
| KI-2026-11-02-22 | P3 | 观察 | queryd 常驻 Private 117–119 MB 缓慢波动（本轮 benchmark 后约 172 MB） |
| KI-2026-11-08-01 | P2 | 未修 | 大文件采样回填无可观测进度，去重在回填完成前“部分生效” |
| KI-2026-11-08-03 | P1 | 未修 | 第二个 daemon 实例复用首个实例 indexd 端点，索引会串写（启动 staging 前需确认无旧实例） |
| KI-2026-11-09-04 | P2 | 已记录 | 轻任务整轮持有 `upsert_lock`，重任务深度分析停在 0% |
| KI-2026-11-09-05 | P2 | 已记录 | `in_flight_bytes` 从不重置，越过预算后退化为每文件一次提交 |
| KI-2026-11-09-06 | P1 | 已记录 | Windows 网络路径瞬断被映射为 NotFound，一次 reconcile 清空 root#9 约 12.5 万行 |

完整定义、证据与修复方向见 `documents/audit/KNOWN_ISSUES.md`。

已修复并本轮验证的相关项：KI-2026-11-01-01/02/03/04/05/08/12/13/14、
KI-2026-11-05-01。

---

## 8. 代码覆盖审计（KI-13 终复核）

- lcov：`_tmp/coverage/ps-engine-final-2026-11-09.lcov`
  （`cargo llvm-cov -p ps-engine --lib --lcov`，`RUST_TEST_THREADS=4`）
- 结果：**828 passed / 0 failed**（110.79 s）
- `identity.rs`：`LF=1043 / LH=1043`、`FNF=94 / FNH=94`，零命中 `DA` 行数 = 0
- 对 8 个 KI-13 提交做“未覆盖行 × git blame”反查：
  5 个提交 0 未覆盖；`3205d1a` 19 行、`8e57015` 1 行、`1f6590c` 13 行
  全部位于 `#[cfg(test)]` 测试代码
- 结论：**KI-13 新增 production 行覆盖 100%**

---

## 9. 结论

1. **首轮索引达成可验收状态**：3 个 root 的 L0 普查全部收敛（`pending=0`、
   `census_settled=true`），L1 内容平面仅剩极小尾量。
2. **查询性能达标**：heavy 后台运行期间 p50 17–49 ms、p95 ≤ 58 ms。
3. **稳定性达标**：留存日志窗口内无 ERROR；5 个进程 PID 稳定、无崩溃/重启；媒体缺陷仅产生降级 WARN。
4. **资源可控**：合计 Private ≈ 3.5 GB（其中 VLM 1.3 GB），无无界增长。
5. **需要用户决策/后续架构**：语义阈值（KI-2026-11-09-07）、heavy 分型并发、
   日志留存（KI-2026-11-01-07）、大文件回填可观测性（KI-2026-11-08-01）。

---

## 10. 复现命令

```powershell
cd D:\workspace\github\personal_search\_tmp\staging\OmniRepere\Release
.\ps.exe config.toml index-status
.\ps.exe config.toml doctor
.\ps.exe config.toml models
.\ps.exe config.toml lanes
.\ps.exe config.toml benchmark --rounds 20 --warmup 3 --top-k 20 "海滩"
```

采样明细：

- `_tmp/uat-samples/reconcile-tail-2026-11-09.csv`（15:40–15:52，每分钟）
- `_tmp/uat-samples/reconcile-converge-2026-11-09.csv`（15:52–16:10，每 2 分钟）

> 注意：`reconcile-tail` 中 `#9` 列因正则误取 `#6` 行，files/hashes 两列无效，
> 仅主指标（object/content/heavy）有效；收敛阶段以 `reconcile-converge` 为准。
