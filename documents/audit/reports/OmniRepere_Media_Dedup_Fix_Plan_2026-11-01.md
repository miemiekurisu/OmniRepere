# OmniRepere — 大体积媒体去重与"同一视频合并"修复设计（待实施）

- 状态：**设计记录，未实施**（用户 2026-11-01 指示：先记录到报告，稍后统一修改）
- 关联缺陷：KI-2026-11-01-05（>64 MiB 不参与精确去重）、KI-2026-11-01-12（大体积视频永不合并）、
  KI-2026-11-01-08（heavy 状态不可观测）、KI-2026-11-01-09（score 列未输出）
- 关联证据：`documents/audit/reports/OmniRepere_Media_Dedup_Coverage_2026-11-01.md`、
  `_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` §37.11 / §37.13
- 约束：本文只描述方案与验收；未改任何 production code

## 1. 用户可感知的目标

1. 两份字节相同的视频在搜索结果里**折叠为一行**，并显示副本数（例如 `副本 2`）。
2. 若用户展开，能看到两条真实路径（`group` 展开已有通道）。
3. 非完全相同但关键帧一致的视频**不得**被标成"重复"，只能标"相似"，且误报率有实测基线。
4. 任何"未参与去重"的对象都要能在 CLI/UI 看到原因，不允许静默。

## 2. 现场事实（实测，勿再重复验证）

| 项 | Korea 副本 | zhcn 根目录副本 |
|---|---|---|
| 路径 | `Z:\Library\电影\Other\zhcn\Korea\13 伪娘…\<同名>.mp4` | `Z:\Library\电影\Other\zhcn\13 伪娘…\<同名>.mp4` |
| object_id | 6198122715306033229 | 17944049434431001015 |
| size | 225,610,042 B | 同左 |
| mtime | 2023-08-19 03:03:50 | 同左 |
| `duplicates` | `no confirmed duplicates` | `no confirmed duplicates` |
| `video-similar`（top_k=10000，19:17） | 空（无 pHash） | 8 条，全部无关，不含 Korea 副本 |

- `HASH_CAP_DEFAULT = 64 MiB`（`crates/ps-engine/src/identity.rs:45`）；
  `should_hash(size, cap)`（`identity.rs:858`）要求 `size <= cap`。
- `duplicates_of`（`identity.rs:1059-1076`）在 `hash = None` 时直接返回空，无任何提示。
- 规模：root 6 视频 6,026 个 / 1,532.10 GB，其中 3,608 个（59.9%，1,486.54 GB）> 64 MiB。

## 3. 方案 A —— 采样哈希（把精确通道扩展到任意大小）

### 3.1 设计

在 L0（元数据层）为**所有**文件计算一个"采样内容哈希"，不受 64 MiB 上限影响：

> **2026-11-07 实施修订（最终落地版本）**：计划中的 BLAKE3 三段采样未采用。
> 实际实现为 **XXH3-128，头部 64 KiB + 尾部 64 KiB**，`SAMPLE_VERSION = 2`：
>
> ```
> sample_digest = XXH3_128( "ps-sample-v2\0" || u8(version) || LE64(size)
>                           || LE64(window) || head || tail )
> head = 文件前 64 KiB            (window = 64 KiB)
> tail = 文件最后 64 KiB
> ```
>
> - 组键仍强制包含 `size`；头尾一致且大小一致才进入同一重复组。
> - `size <= 2 * window` 时退化为整文件顺序读取。
> - 文件名与文本 SimHash 保留为 identity 元数据/辅助信号，**不进入最终组键**：
>   否则改名后的同内容大文件不会合并，与 ≤64 MiB 的纯内容去重语义不一致。
> - 旧 `SAMPLE_VERSION = 1` 行仍可解码；stat-identical 重扫描时强制重算并迁移到 v2。
> - 中间 64 KiB 之外的字节变化不影响采样摘要，这是大文件采样的已知取舍。

- 历史计划参数：`SAMPLE_BYTES` 建议 256 KiB（3 段合计 768 KiB/文件）。
- 小于 3×`SAMPLE_BYTES` 的文件退化为"全量读取"，此时 `sample_hash` 即完整哈希。
- 采样段用 `seek + read_exact`，不使用 `read_to_end`；读取错误按 `TransientIo` 重试一次，
  仍失败则 `sample_hash = None` 并记录原因（不阻塞入库）。

### 3.2 为什么不是直接把 cap 提到 2 GiB

- `HASH_CAP_MAX = 2 GiB` 虽已存在（`identity.rs:44`），但直接全量哈希意味着
  root 6 一次性多读约 1.49 TB；按实测 indexd 读速（heavy 期 ~0.3 MB/s 有效、峰值更高）
  会产生数小时额外 I/O，并挤占 heavy lane。
- 采样哈希把成本降到约 `3,608 × 768 KiB ≈ 2.7 GB`（root 6 超限部分），
  比全量低 3 个数量级，且对"同尺寸 + 同内容"的复制文件判等极其可靠。

### 3.3 二次确认（避免采样误判）

采样哈希相同时，**不直接判定重复**，而是进入 `verify_queue`：

- 由 MaintenancePool 低优先级任务做**流式全量 BLAKE3**（`BufReader` + 1 MiB buffer，
  单流顺序读），并发上限 2，单文件无大小上限但受 free-disk / IO governor 约束；
- 校验成功后写入正式的 `hash`（即现有 `IdentityRecord.hash`），此后走原有
  `ContentIdentity` 组与 `fold_content_hits`，无需改查询路径；
- 校验失败（磁盘消失/权限）则保留 `sample_hash`、标记 `unverified`，不产生折叠。

这样查询路径零改动，折叠语义仍由"确认过的内容相同"驱动。

### 3.4 数据结构

`IdentityRecord` 增加（版本化 codec，旧记录默认 `sample: None`）：

```rust
pub struct SampleHash {
    pub len: u8,            // 段数（1..=3），便于未来调参
    pub chunk: u32,         // 每段字节数
    pub digest: [u8; 32],   // BLAKE3
}
```

`duplicates_of` 增加一条并列分支：`hash` 为 `None` 但 `sample` 为 `Some` 时，
按 `(size, sample.digest)` 匹配候选；命中后调用方决定是否触发 `verify`。

### 3.5 配置

`IndexConfig` 增加（`crates/ps-config/src/lib.rs`）：

```toml
[index]
sample_hash_bytes = 262144     # 0 = 关闭采样哈希（退回现行行为）
hash_max_file_bytes = 67108864 # 保持不变；只影响"直接全量哈希"的阈值
verify_duplicates = true       # 采样命中后是否做全量确认
```

- `sample_hash_bytes` 上限建议 1 MiB，避免用户配置造成 I/O 暴涨。
- `apps/ps-indexd/src/main.rs` 目前 `IndexerConfig { ..Default::default() }`，需改为从配置读。

### 3.6 回填（不要求全量 reindex）

- 新增 `backfill.sample_hash` lane（幂等，断点续跑），按 `object_id` 升序扫描
  缺少 `sample` 的记录；
- 先跑"仅超限文件"（>64 MiB），root 6 约 3,608 个对象、约 2.7 GB 读取；
- 回填期间 `index-status` 暴露该 lane 的进度（避免又出现"100% 但其实没做完"）。

## 4. 方案 B —— 视频相似通道（近似，仅"相似"不"重复"）

### 4.1 现状问题

- `lib.rs:8320 video_similar` 只比尾部 pHash（每个视频最多 8 个），
  阈值 `SIMHASH_HAMMING_MAX = 6`（`text_fp.rs:20`）在 8×8 比对下过松：
  实测 zhcn 副本的 8 条命中全部无关（8/8 误报）。
- 该查询不参与折叠，且 GUI 侧 `FindVideoSimilar` 无调用点（`SearchClient.cpp:2091`）。

### 4.2 设计

1. **视频专用阈值**：新增 `VIDEO_HAMMING_MAX`，初值 2，并用真实样本标定。
2. **关键帧一致性**：除最小 hamming 外，额外要求
   `min(|a.phash_len - b.phash_len|) <= 1`，避免"8 帧 vs 2 帧"的偶然命中。
3. **多段采样**：关键帧不取尾部连续 8 帧，改为"首/中/尾各 2–3 帧"，
   对"整段复制"和"掐头去尾复制"都稳定。
4. **折叠语义**：`video similar` 命中**不**复用 `duplicates` token，
   用独立 token `sim:video:<group>`，UI 显示"相似视频 N"，不显示"副本"。

### 4.3 标定流程（实施前必须先做）

- 用 root 6 现有 6,026 个视频的 pHash 做全对采样（每对象取 top-20 邻居）；
- 人工抽检 ≥200 对，统计 precision@阈值 曲线；
- 只有在"同内容副本召回 100%"且"无关视频误报 < 1%"的阈值下才默认启用。

## 5. 方案 C —— GUI 重复组展示

- `apps/ps-gui-native/insights/ResultDedupe.h` 目前只按 `object_id` / 归一化路径去重；
  需增加 `content_token` / `sim_token` 维度：同 token 折叠为一行，显示 `副本 N` / `相似 N`。
- 折叠默认开启，展开走已有 `group` 通道（`ps.exe group <token>`）。
- 保留"关闭预览时高度随列表变化"的既有行为，折叠后行数变少不影响高度策略。

## 6. 方案 D —— 可观测性（同期改）

- `duplicates` 在 `hash=None` 且 `sample=None` 时输出
  `no content hash (size 225,610,042 B > cap 67,108,864 B; sample hash disabled)`，
  而不是 `no confirmed duplicates`。
- `index-status` 增加每个 lane 的"剩余对象数 + 已处理数"（现只有 `heavy=4097` 饱和哨兵）。
- `duplicates` / `video-similar` 的 score 列按 help 文本实际输出（KI-09）。

## 7. 实施顺序与工作量（估算，未开始）

| 步骤 | 内容 | 预估 |
|---|---|---|
| 1 | `IdentityRecord` 版本化 + `sample_hash` 计算 + 单测/属性测试 | 0.5–1 d |
| 2 | `duplicates_of` 采样分支 + `duplicates` 提示文案 | 0.5 d |
| 3 | 配置项接线（ps-config / indexd） | 0.5 d |
| 4 | `backfill.sample_hash` lane + 进度暴露 | 1 d |
| 5 | verify_queue 全量确认（低优先级、限额） | 1 d |
| 6 | root 6 回填 + 端到端验证（A/B 折叠为一行） | 0.5 d |
| 7 | 视频阈值标定 + `VIDEO_HAMMING_MAX` | 1–2 d |
| 8 | GUI 折叠与"副本 N"展示 | 1 d |

## 8. 测试要求（按 AGENTS.md）

- 单测：`should_sample` 边界（`0 / 1 / 3*chunk-1 / 3*chunk / 3*chunk+1 / >cap`）、
  空文件、1 字节、恰好等于 chunk 的倍数、`seek` 越界、EOF 短读；
- 属性测试：`sample(x) == sample(copy(x))`、`decode(encode(x)) == x`、
  `duplicates 结果条数 <= top_k`、组内无重复 object_id；
- 集成：真实文件系统创建两份 225 MB 相同文件（`_tmp/tests`），验证折叠与 `group` 展开；
- 性能：采样成本（每文件 µs 级）、回填总 I/O 与耗时、查询 p95 不受影响；
- 覆盖率：新增代码 100%，`cargo llvm-cov --fail-under-lines 100`。

## 9. 风险与未决

1. **采样误判**：256 KiB×3 对高度重复的媒体（例如同一素材不同码率）仍可能相同；
   二次全量确认是该风险的兜底，不允许跳过。
2. **NAS/慢盘**：`seek` 三次跳到远距离位置会破坏顺序读；对 HDD/SMB 需评估
   （方案：先读 head，再在顺序扫描窗口内读 middle/tail，或对网络盘禁用采样）。
3. **可移除盘消失**：采样阶段设备断开 → 记录 `sample=None` + 原因码，重扫时重试。
4. **迁移**：旧索引记录无 `sample`，必须保证回填可中断、可续跑、幂等。

## 10. 明确不做

- 不在查询路径做任何全量哈希；
- 不把"相似"当"重复"折叠（语义必须分开）；
- 不为满足 A/B 案例而临时把 `HASH_CAP_DEFAULT` 调到 2 GiB（会造成 1.49 TB 额外读盘）。

## 11. 实测对照（2026-11-01 20:26 CST，未修改 production code）

本节是在**未重建二进制、未改配置、未重启进程**的前提下取得的现场读数，用于固定修复后的验收基线。

| 项 | 读数 |
|---|---|
| K `6198122715306033229` 的 `heavy.video` | 20:26:32 CST 完成，**17.59 s**（`micros=17585887`，`indexd.log` 第 794 行） |
| 该轮关键帧流水线 | 8 组 `lane.picodet → lane.vlm → lane.photo_pipeline`；`lane.vlm` 累计 **14.73 s（83.7%）** |
| K → `video-similar` top20 | n=8：含 R `17944049434431001015` + 7 个无关对象 |
| R → `video-similar` top20 | n=8：含 K `6198122715306033229` + 同一批 7 个无关对象 |
| 近似通道误报 | **7/8 = 87.5%** |
| `duplicates`（K / R） | 两侧均为 `no confirmed duplicates` |
| score 列 | **未输出**（KI-09），无法得到 hamming 距离分布 |
| `index-status` | `object_docs=15524 content_docs=116998 pending=0 heavy=4097`；`heavy=4097` 是 cap 4096+1 的饱和哨兵，索引当时未结束 |

7 个无关 `object_id`（两次返回完全一致）：

```
2337618347842963143   2967312311748031953   3322109833622401743   4162971502721098239
4985291474607156367   14097980267755631161  14124839984538900227
```

### 结论

1. **近似通道在数据上可达两份副本**：K/R 互相命中，且无自命中 ⇒ 方案里"相似 N"的合并路径可行。
2. **现阈值不可用**：`SIMHASH_HAMMING_MAX=6` 加 any-pair 规则（`lib.rs:8358-8369`）产生 87.5% 误报，
   必须改用 `VIDEO_HAMMING_MAX`（初值 2）+ 关键帧数量一致性 + 首/中/尾多段一致性。
3. **精确通道仍必须独立实现**：没有采样哈希，K/R 只能停留在"相似"，拿不到"副本 N = 2"。
4. **标定前先补 score 列**：否则无法做阈值扫描，只能看命中个数。
5. **收益预估（估算，非实测）**：视频 heavy 内 VLM 占 83.7%，若把 VLM 移出关键路径，
   该对象 heavy 约可降到 2.9 s 量级；需在解耦实现后用同一批对象复测确认。

### 状态

- production code：**未修改**；二进制未重建；`config.toml` 未改动；进程未重启。
- 本方案仍为"已记录、待统一实施"，实施前不再改动本节内容。
