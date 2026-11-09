# UAT 追加验收 — 相似阈值与大文件三层去重（2026-11-09）

**性质**：对 UAT 报告（`UAT_Report_2026-11-09.md`）的追加验收记录。
本文件记录两件事的现场证据：(1) BGE 0.6 / CLIP 0.3 阈值；(2) 大于 64 MiB
文件的 a/b 层渐进式去重。所有数值来自仓库源码、staging 配置与运行中实例的
实际调用，不含推测。

**记录时间**：2026-11-09 17:10 CST
**源码 HEAD**：`b55717c`（= `origin/master`，无未推送提交）
**索引结构**：`CODEC_VERSION = "2"`，未变更 → 本轮不需要重索引

---

## 1. 制品状态

| 项 | 值 |
|---|---|
| staging 路径 | `_tmp/staging/OmniRepere/Release` |
| `ps.exe` | 由 `HEAD b55717c` 重新构建，SHA-256 `36934815D37915023CE933FA4EB1FE18DEEBFFCB930AE494A281AF1CF721CF0D` |
| `personal-indexd/queryd/searchd.exe` | 构建于 `e9ab003`（14:23–14:28） |
| 两者差异 | `git diff e9ab003..HEAD -- crates/ps-engine/src` = 空；`-- '*.rs'` 仅 `apps/ps-cli/src/main.rs`、`crates/ps-ipc/src/messages.rs` 的 8 增 5 删，全部为文档注释 |
| 索引数据 | `data/` 压测基线索引原样保留（2.06 GB），未重索引 |

结论：运行中守护进程与 `HEAD` 的 production 逻辑等价，差异仅为
`ps.exe` 的注释级更新；因此本轮 UAT 读数对 `b55717c` 有效。

## 2. 相似阈值 0.6 / 0.3

| 位置 | 证据 |
|---|---|
| 默认值 | `crates/ps-config/src/lib.rs:194` `vector_min_similarity = 0.60`、`:195` `clip_min_similarity = 0.30` |
| 合法区间 | `MIN_/MAX_VECTOR_MIN_SIMILARITY`、`MIN_/MAX_CLIP_MIN_SIMILARITY` = `0.0..=1.0`（`lib.rs:11-14`） |
| 解析 | `lib.rs:379-385`；测试 `lib.rs:537-620` |
| staging 生效值 | `config.toml:21` `vector_min_similarity = 0.6`、`:22` `clip_min_similarity = 0.3`（现场读取） |

口径说明（需要用户确认）：“绝对下限”按“候选进入结果列表前必须达到的
相似度下限（默认阈值）”实现，而不是把合法配置区间钳制在 0.6/0.3。
即用户仍可在 `0.0..=1.0` 内配置，默认值为 0.6 / 0.3。

## 3. 大于 64 MiB 的三层去重

常量与行为（`crates/ps-engine/src/identity.rs`）：

| 项 | 值 | 位置 |
|---|---|---|
| 全量哈希上限 | `HASH_CAP_DEFAULT = 64 MiB` | `:50` |
| 采样启用门槛 | `SAMPLE_DEDUPE_MIN_BYTES = 64 MiB`，判定为 `size > 64 MiB` | `:50-76`、测试 `:2499-2509`（64 MiB、±1、cap 0/最小/最大） |
| a 层信号 | `same_size` / `same_filename`（字节精确，Windows 同时接受 `\` 与 `/`）/ `same_sim_hash` | `CandidateSignals :327-345`、`candidate_signals :368` |
| b 层权威判定 | 头部 64 KiB + 尾部 64 KiB，`XXH3-128`（`SAMPLE_VERSION = 2`），两窗相等 ⇒ `SampleEqual` ⇒ 同一文件 | `dedupe_evidence :431`、`sample_hash_into/reader :1210-1310` |
| 向后兼容 | `SAMPLE_VERSION_LEGACY = 1`（BLAKE3 head/mid/tail 128 KiB）行触发重新采样并增量更新 | `indexer.rs:2738`、回填通道 `indexer.rs:1660` |
| 哈希优先 | 已有全量 BLAKE3 时先用全量哈希；全量哈希对采样摘要 ⇒ `NoEvidence`，不误合并 | `dedupe_evidence :431` |
| 分组键 | `IdentityRecord::dedupe_token()`（优先 `hash`，否则域分隔采样 token） | `:310`、`indexer.rs:3163` |

设计取舍（已在 `KNOWN_ISSUES.md` KI-13 记录）：a 层的文件名/SimHash
只是“廉价筛”，不作为否决条件；重命名或移动后的副本仍必须折叠。因此
“三要素去重”不是 AND 门，而是 a(筛) + b(权威) 的渐进式判定。

## 4. 实测

用户报告的两个目录：

```text
Z:\Library\电影\Other\zhcn\Korea\13 伪娘 ... .mp4
Z:\Library\电影\Other\zhcn\13 伪娘 ... .mp4
```

现场调用（运行中的 staging 实例，脚本 6，对象 `17944049434431001015`）：

```text
duplicates n=1
obj=6198122715306033229 name=13 伪娘 ... .mp4
path=Z:\Library\电影\Other\zhcn\Korea\13 伪娘 ...\13 伪娘 ... .mp4
```

即 215.15 MiB 的两份文件已折叠为一个对象（保留 Korea 子目录路径）。
全程未重索引，证明结构向后兼容。

## 5. 测试与覆盖

- `cargo test -p ps-engine --lib identity` → 65 passed / 0 failed（HEAD 复跑）
- `cargo fmt --all -- --check` 干净
- `cargo clippy -p ps-cli -p ps-ipc --all-targets --all-features -- -D warnings` 干净
- lcov `_tmp/coverage/ps-engine-final-2026-11-09.lcov`：`identity.rs`
  `LF=1043 / LH=1043`、`FNF=94 / FNH=94`，零命中 `DA` 行 = 0（本文件复核
  1020 条 `DA` 记录，未命中 0）
- `git diff e9ab003..HEAD -- crates/ps-engine/src` 为空，故该 lcov 与 HEAD 等价

## 6. 已知遗留

- KI-2026-11-08-01：大文件采样回填进度无对外可观测口径。
- 视频“近似相似”折叠仍延后（按用户指示，当前只做精确内容折叠）。
- KI-2026-11-09-07：语义阈值与语料分布的关系仍需按召回率 A/B 决定。

## 7. 最终 staging 制品替换（2026-11-09 17:05 CST）

按目标要求“最终应替换当前 staging 文件提供 UAT 测试”，已用
`tools/gui-verify/Build-Staging.ps1 -Configuration Release` 在 `HEAD d3f29f2`
（`crates/ps-engine/src` 与 `b55717c` 相同）上重建整套制品：

| 制品 | SHA-256 |
|---|---|
| `OmniRepere.exe` | `41683CBDE807AD34A4F4B54FA44BB0AEBE6EE49B880FB83C977BE443743B18F2` |
| `personal-searchd.exe` | `09738545CCF9F072FF0156A917193727F0F892E1D73268DD7349EE3AE09D1060` |
| `personal-indexd.exe` | `DB060D2398473066D1FE6AE4688C110445DFB7B0C085E18FD9AD808C963F8DDF` |
| `personal-queryd.exe` | `34487FB530EA2D119191901AC5A21E67B7C98605051CF146AC23A104BBA637DC` |
| `ps.exe` | `284555ECDE7884C8987A24A0BE783BAF03718B7434CD83764E7F3E9FDF0628C7` |

替换约束与结果：

- `Stage.ps1` 明确跳过 `data/`；重建前后 `data/` 为 37,505 → 37,507 个文件、
  2,172,670,614 → 2,173,171,114 字节（差额来自关闭前的一次落盘），基线索引未被删除。
- `config.toml` 由脚本重新生成，`l2 = false` / `l2_clip = false` 与替换前一致，
  `[search]` 仍固定 0.6 / 0.3；`data_dir` 指向 staging 内 `data`。
- `cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release`
  与 GUI 增量构建均通过；`manifest.json` 校验所有 staged 二进制与构建输出同哈希、同时间戳。
- 重启后进程全部来自 staging 目录：GUI 98,904；`personal-searchd` 73,828；
  `personal-indexd` 5,696；`personal-queryd` 76,620；`llama-server` 121,248。
- 启动 `ping_ms = 5733`、`protocol 0.25`；`models ready 6/6`；`roots n=3` 原样保留。
- 重启后 `duplicates 6 17944049434431001015 5` 仍为 `n=1`，`object_docs=140435`
  与替换前一致 —— 旧索引无需重建，结构兼容。

## 8. 阈值语义的代码证明（“绝对下限”）

`Engine::admit_semantic_hits`（`crates/ps-engine/src/lib.rs:3980-3990`）：

```rust
let gate = if best.is_finite() && best > 0.0 {
    floor.max(best * SEMANTIC_RELATIVE_RATIO)
} else {
    floor
};
```

即配置值就是绝对下限：相对门（`best * 0.85`）只可能抬高门限，永远不会低于它。
BGE 平面传入 `vector_min_similarity`（`lib.rs:4307-4361`），CLIP 平面传入
`clip_min_similarity`（`lib.rs:4032-4075`），因此 0.6 / 0.3 就是两条向量通道
的绝对准入下限；`lib.rs:11263-11295` 的单元测试分别覆盖“全部低于下限被丢弃”、
“相对门更高时保留边界值”、“相对门更低时下限生效”三种分支。

