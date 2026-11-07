# OmniRepere 媒体去重覆盖率与"未归并"根因分析

**日期**：2026-11-01（CST）
**范围**：`root #6 = Z:\Library\电影\Other\zhcn`，15,750 个文件 / 1,540.1 GiB
**性质**：只读现场取证 + 代码路径核对 + 影响面统计。**本轮未修改任何 production code，未重启/暂停任何进程。**
**关联**：`documents/audit/KNOWN_ISSUES.md` KI-2026-11-01-05

---

## 1. 摘要

用户报告两个同名视频未被归并，询问是"没扫描完"还是"没扫描到重复"。答案是**两者都不是**：

1. **已扫描完成并入库**：两个对象都能被搜索到，各自是一条独立结果行（`#560427c54018804d`、`#f90611e3934f11b7`），light 普查已收敛（15,522 / 15,658，跳过 136）。
2. **没归并是判定规则决定的**：精确去重只对 **≤ 64 MiB** 的文件计算 BLAKE3；这两个文件各 **225,610,042 B（215.15 MiB）**，按 `should_hash` 策略跳过哈希，`hash = None`，因此系统不知道它们内容相同。
3. **而且完全静默**：`duplicates_of` 在 `hash = None` 时返回空，搜索结果既不折叠也不标注，用户看到的就是"两条不同文件"。

三个关键数字：

- 这两个文件：首/尾 1 MiB SHA-256 完全一致，大小与 mtime 一致 → 内容极可能字节相同。
- 影响面：**3,614 / 15,750 文件（22.9%）**、**1,487.4 / 1,540.1 GiB（96.6% 字节）**不参与精确去重。
- 提高 cap 的代价：Z: 顺序读实测 **32.2 MiB/s**，单文件全量哈希约 **6.7 s**，3614 个文件约 **13 小时**纯 I/O。

---

## 2. 现场证据

### 2.1 磁盘事实（2026-11-01 11:55 CST）

| 项 | A（`...\Korea\<名>\<名>.mp4`） | B（`...\<名>\<名>.mp4`） |
|---|---|---|
| 大小 | 225,610,042 B | 225,610,042 B |
| mtime（UTC） | 2023-08-18 19:03:50 | 2023-08-18 19:03:50 |
| NTFS File ID | `0xc4950ac26ec1b67c` | `0x0000000019660eba` |
| 首 1 MiB SHA-256 | `CD92094ED9A8CBDF1E97BE58B5BA0A76D4B60E85E78E2DA614074917CA40E51B` | 同左 |
| 尾 1 MiB SHA-256 | `1C20B2F1C922D768A77745FA806E4F030AC44A706B9416CF8A937BA6119A3787` | 同左 |

取证命令：`fsutil file queryfileid <path>`；首/尾 1 MiB 用 `.NET SHA256` 直接读取后摘要。

判读：

- File ID 不同 ⇒ **两个真实物理文件**。硬链接共享同一 File ID，所以这不是同一文件的两种路径。
- 头条尾块摘要逐字节相同、大小与 mtime 相同 ⇒ 内容极可能是同一份拷贝（全量 BLAKE3 才能 100% 确认，但这正是当前系统不做的事）。
- `fsutil hardlink list` 在 Z: 返回 `The request is not supported`（该卷不支持查询硬链接信息），因此硬链接结论完全由 File ID 差异支撑。

### 2.2 索引侧事实（CLI 全部带 config：`cd _tmp\staging\OmniRepere\Release; .\ps.exe config.toml <cmd>`）

| 命令 | A `0x560427c54018804d` | B `0xf90611e3934f11b7` |
|---|---|---|
| `duplicates 6 <id>` | `no confirmed duplicates` | `no confirmed duplicates` |
| `video-similar 6 <id>` | `no confirmed video-similar` | n=3，全部落在 `91先生\…`，与 A 无关 |
| `search "仙女棒被操射了"` | 独立一行，无 `duplicates=` | 独立一行，无 `duplicates=` |

搜索输出摘录（generation=6134, n=20）：

```
[file] #f90611e3934f11b7   0.0354 13 伪娘 … 仙女棒被操射了.mp4
      Z:\Library\电影\Other\zhcn\13 伪娘 …\13 伪娘 ….mp4
      [文件名]
[file] #560427c54018804d   0.0299 13 伪娘 … 仙女棒被操射了.mp4
      Z:\Library\电影\Other\zhcn\Korea\13 伪娘 …\13 伪娘 ….mp4
      [文件名]
```

### 2.3 对照组：小文件去重是正常工作的

同一搜索结果中，60 MiB 的 `guochan2048.com-CD小乔 (19).mp4` 带有：

```
duplicates=1 group=bdf06d2ca3cba333b4ae1da610181fb690ffe7918c69731a583449444ad83199
         also=guochan2048.com-CD小乔 (19).mp4@Z:\Library\电影\Other\zhcn\SM\…
```

⇒ **≤ 64 MiB 的精确去重链路（哈希 → content group → 折叠 + 标注）完好**。缺陷只在"超过 cap 的文件根本不进入该链路"。

### 2.4 扫描状态：light 已收敛，heavy 仍在跑

```
index paused=false object_docs=15524 content_docs=88440 pending=0 heavy=4097
generations object=6132 content=6119
scan expected_total=15658 skipped_total=136 (roots may nest)
#6 files=15522 expected=15658 skipped=136 denied=0 hashes=15672c/0r offline=no path=Z:\Library\电影\Other\zhcn
```

- light 普查：`files 15,522 + skipped 136 = 15,658 = expected` ⇒ 已收敛。
- heavy：`4,097` 为饱和哨兵（见 KI-2026-11-01-02），`content_docs` 仍在增长（≈60 docs/min）。
- 因此"没扫描完"这一可能性针对 **heavy 深度分析**仍然成立，但它**不是**这两个文件未归并的原因：归并判定发生在 light 阶段的 identity 哈希，已完成的 light 阶段对它们做出了"不哈希"的决定。

---

## 3. 判定链路（逐级短路）

```
light upsert (indexer.rs:2330-2360)
  cap = hash_cap_clamped(config.hash_max_file_bytes)   // 默认 64 MiB
  record.hash = None                                   // 初始
  if should_hash(size, cap):                           // 225,610,042 > 67,108,864 ⇒ false
      … compute BLAKE3, record.hash = Some(..)         // 本文件从不进入
  identity_put(record)                                 // hash = None 落盘

search fold (lib.rs:7923 fold_content_hits)
  仅对 hash 相同的对象归入同一 content group ⇒ 本文件无 group

duplicates_of (identity.rs:1059-1076)
  let Some(IdentityRecord { hash: Some(mine_hash), .. }) = identity_get(..) else { return Ok(Vec::new()) }
  ⇒ hash = None ⇒ 直接返回空 ⇒ CLI 打印 "no confirmed duplicates"（无任何 "skipped/unsupported" 提示）
```

关键代码：

| 位置 | 内容 |
|---|---|
| `crates/ps-engine/src/identity.rs:44` | `HASH_CAP_MAX = 2 GiB` |
| `crates/ps-engine/src/identity.rs:45` | `HASH_CAP_DEFAULT = 64 MiB` |
| `crates/ps-engine/src/identity.rs:852-860` | `hash_cap_clamped` / `should_hash(size, cap) = cap > 0 && size > 0 && size <= cap` |
| `crates/ps-engine/src/indexer.rs:2338` | `let cap = identity::hash_cap_clamped(self.config.hash_max_file_bytes);` |
| `crates/ps-engine/src/indexer.rs:2343` | `hash: None`（记录初始化） |
| `crates/ps-engine/src/indexer.rs:2358` | `if identity::should_hash(plan.size, cap) { … }` |
| `crates/ps-engine/src/indexer.rs:359, 460, 697` | `hash_max_file_bytes` 字段与默认值 |
| `crates/ps-engine/src/identity.rs:1059-1076` | `duplicates_of` 的 `hash = None ⇒ 空结果` |
| `crates/ps-engine/src/lib.rs:7923` | `fold_content_hits`（搜索结果折叠） |

配置面缺口：

- `crates/ps-config/src/lib.rs:104-147` 的 `IndexConfig` **没有** `hash_max_file_bytes` 字段。
- `apps/ps-indexd/src/main.rs:74-83` 用 `IndexerConfig { ..IndexerConfig::default() }`，不覆盖该字段。
- `_tmp/staging/OmniRepere/Release/config.toml` 的 `[index]` 段也没有该项。

⇒ 用户既不能提高 cap，也收不到任何"该文件未参与精确去重"的信号。**这是本条最严重的部分：系统对"没有重复"的结论是错的，而且是静默的。**

`identity.rs` 模块注释自己承认该策略："oversized and zero-byte files skip hashing … oversized files keep size+mtime identity until batch 2C/2E attach cheaper media features"。

---

## 4. 与架构设计的偏离

`documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md` 第 **2797** 行 §32.2：

```
候选生成：same size + partial blocks
候选确认：BLAKE3 full hash
禁止首次扫描就给 10TB 全盘做 full hash
```

架构本意是**分层判重**：size + 局部块 → 候选集；候选集才做全量 BLAKE3。当前实现漏掉了 partial-block 候选层，退化成"≤cap 全量哈希 / >cap 完全不哈希"。

这解释了三点：

1. 为什么 60 MiB 文件能正确合并（走完整链路）。
2. 为什么 225 MiB 文件既没合并、也没有"疑似"提示（根本没进链路）。
3. 为什么修法应当优先回到 §32.2，而不是简单把 cap 调到 2 GiB。

---

## 5. 影响面统计

2026-11-01 11:57 CST，独立枚举 `Z:\Library\电影\Other\zhcn` 全树（41.1 s，15,750 个非空文件）：

| 大小区间 | 文件数 | 字节 | GiB | 参与精确去重 |
|---|---:|---:|---:|---|
| ≤ 64 MiB | 12,136 | 56,634,119,022 | 52.7 | 是 |
| 64–128 MiB | 784 | 76,850,696,262 | 71.6 | 否 |
| 128–256 MiB | 954 | 182,385,049,957 | 169.9 | 否 |
| 256–512 MiB | 942 | 366,760,501,040 | 341.6 | 否 |
| 512 MiB–2 GiB | 892 | 839,506,493,874 | 781.9 | 否 |
| > 2 GiB | 42 | 131,559,124,757 | 122.5 | 否（超出 `HASH_CAP_MAX`，提高配置也无法覆盖） |
| **合计** | **15,750** | **1,653,695,984,912** | **1,540.1** | |

- **> 64 MiB：3,614 个文件（22.9%）**
- **> 64 MiB 的字节量：1,487.4 GiB（96.6%）**

结论：这不是个例。该媒体库的**绝大多数字节**永远无法被判重，且用户无法从界面或 CLI 得知这一限制。

---

## 6. 成本测算

对同一文件在 Z: 顺序读 64 MiB（1 MiB 缓冲，64 次读）：

```
read64MiB = 1.989 s   → 32.2 MiB/s
单文件 225,610,042 B 全量哈希 ≈ 6.7 s
3,614 个 >64 MiB 文件 ≈ 1,487.4 GiB ÷ 32.2 MiB/s ≈ 13 小时（纯 I/O 下限）
```

说明：

- 这是**上限成本**（全部 >64 MiB 文件全量哈希）。partial-block 方案只需每文件读固定块（例如 2 × 1 MiB），候选确认后才全量读，成本低一个数量级。
- Z: 为 32 MiB/s 量级的慢速/网络卷；本地 NVMe 上结论会显著不同，不能混用。
- 未计入 CPU、并发争用、以及索引主路径被拖慢的代价。

---

## 7. 方案对比

| 方案 | 做法 | 首次扫描成本 | 误判风险 | 实现复杂度 | 贴合架构 |
|---|---|---|---|---|---|
| **A 提高 cap** | 提高 `HASH_CAP_DEFAULT`（>2 GiB 还需提高 `HASH_CAP_MAX`），并把 `hash_max_file_bytes` 暴露到 `IndexConfig` / `config.toml` | +13 小时量级 I/O（Z:） | 无 | 低 | 否，违背 §32.2"禁止全盘 full hash" |
| **B partial-block 候选（推荐）** | 按 §32.2：size + head/tail 固定块哈希生成候选，仅对候选做 BLAKE3 全量哈希 | 每文件固定块读取，量级 ~2 MiB/文件 | 无（候选确认仍全量哈希） | 中 | 是 |
| **C UI 标注"疑似重复（未确认）"** | size + mtime 相同但无确认哈希的对象，搜索结果与详情页标注"疑似重复（未确认）"，绝不折叠 | 极低（无额外 I/O） | 表述为"疑似"，不构成断言 | 低 | — |

建议组合：**B 为正式修复路线；C 必须同期落地作为止血项**（消除静默误导）；A 可作为可选的手动暴力开关，但必须同时解决 `> 2 GiB` 的 `HASH_CAP_MAX` 上限，并在 UI 标明代价。

---

## 8. 待复核观察（未定性）

### 8.1 同一对象 10 秒内 6 次 VLM

`_tmp\staging\OmniRepere\Release\data\logs\indexd.log` 中 `object_id=2307846058354917119` 共出现 **26** 行，
在 03:40:47–03:40:59 UTC（11:40 CST）约 10 秒内连续 6 次 `lane.vlm`（2.01–2.38 s）+ 6 次 `lane.photo_pipeline` + 6 次 `lane.picodet`：

```
03:40:47.746 lane.picodet         micros=129253
03:40:49.793 lane.vlm             micros=2046756
03:40:49.793 lane.photo_pipeline  micros=2176451
03:40:49.947 lane.picodet         micros=134649
03:40:52.326 lane.vlm             micros=2378435
…
```

疑似重试循环，或与 KI-2026-11-01-04（`PhotoAnalyze` 且 `plane == None` 时 durable 行永不结束）相关。
**需构造最小复现后再定性，不作为本条结论。**

### 8.2 这两个对象的重型分析尚未完成

- 两个对象的十进制 object_id 为 `6198122715306033229`（A）、`17944049434431001015`（B）。
- 在 `indexd.log`（03:06–04:04 UTC 窗口，7,612 行）与 `indexd.log.1` 中，二者**均无任何条目**。
- 当前日志窗口内 `phase="lane.frames"` 计数为 0；`heavy.video` 有 117 条。

⇒ `video-similar` 对这两个对象返回空，**不能**用来证明"内容不同"：他们的视频关键帧分析很可能仍在 4,097 的 heavy backlog 中。本条缺陷的定性完全依赖 §2.1/§2.2/§3 的 light 阶段证据，与该观察无关。

### 8.3 hashes 计数口径

`index-status` 显示 `hashes=15,672c/0r` 而 `files=15,522`。`hash_computes` 大于文件数（会话累计，含重扫/重启后的重复计数），口径需在进度报告中说明，暂不断言为缺陷。

---

## 9. 结论与建议

1. **直接回答**：不是没扫描到，也不是（light 阶段）没扫描完。两个文件都已入库、都能搜索；未归并是因为 **> 64 MiB 的文件按设计跳过精确哈希**，而且系统对此**没有任何提示**。
2. **缺陷定性**：P1 —— 用户可见功能缺失 + "没有重复"的结论是错的 + 完全静默。
3. **修复优先级**：
   - 先做 **C**（UI 区分"确认重复" / "疑似重复（未确认）"），立刻消除静默误导；
   - 正式修复走 **B**（§32.2 的 partial-block 候选 + 候选全量哈希）；
   - **A** 仅作为可选手动开关，必须同时在 UI 标注 I/O 代价与 `>2 GiB` 无法覆盖的限制。
4. **验收门槛**：同字节 225 MiB 文件必须归并；size+mtime 相同但内容不同的文件不得误判；任何未参与精确去重的对象都不得静默显示为"无重复"。

---

## 附：本轮使用的只读命令

```powershell
# 物理身份
fsutil file queryfileid "<path>"
# 首/尾 1 MiB SHA-256、大小、mtime：.NET IO + SHA256（见 §2.1）
# 索引侧
cd _tmp\staging\OmniRepere\Release
.\ps.exe config.toml index-status
.\ps.exe config.toml duplicates 6 0x560427c54018804d
.\ps.exe config.toml duplicates 6 0xf90611e3934f11b7
.\ps.exe config.toml video-similar 6 0x560427c54018804d
.\ps.exe config.toml video-similar 6 0xf90611e3934f11b7
.\ps.exe config.toml search "仙女棒被操射了"
# 影响面与读速：PowerShell 枚举 + 定时顺序读（见 §5、§6）
```

## Postscript 2026-11-07

本报告是 v1（大文件不采样、仅 ≤64 MiB 全量哈希）的取证记录，保留作为问题证据。
此后已由 `SAMPLE_VERSION = 2` 修复：大文件使用 XXH3-128 头/尾 64 KiB 采样，
组键强制包含 size；v1 行可解码并在重扫描时迁移。详见
`OmniRepere_Media_Dedup_Fix_Plan_2026-11-01.md` 的 2026-11-07 修订段。
