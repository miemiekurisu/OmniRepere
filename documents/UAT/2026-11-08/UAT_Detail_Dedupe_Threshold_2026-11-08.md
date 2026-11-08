# OmniRepere UAT — 检索阈值校准与 64 MiB 大文件去重分层

生成时间：2026-11-08（CST）
仓库 HEAD：`4f66033c94d722d0cfd86e0f3d54784b480d833e`（`master`）
被测制品：`_tmp/staging/OmniRepere/Release`

## 1. 制品与环境

| 项目 | 值 |
| --- | --- |
| staging manifest commit | `4f66033c94d722d0cfd86e0f3d54784b480d833e` |
| dirty | `false` |
| built_at | 2026-11-08T02:15:59Z（10:15:59 CST） |
| files / payload | 303 files / 250,590,098 bytes |
| 索引数据目录 | `_tmp/staging/OmniRepere/Release/data`（保留，未重建） |
| 根目录 | `#6 Z:\Library\电影\Other\zhcn` |

关键二进制 SHA-256：

```text
AF13D46D62FF0BA8FD919700E2DA5354FEFA27AF9C66E71C5F4096EB58A19E3E  OmniRepere.exe   (2026-11-08 01:05:27)
6860713F30E893E6F1F8D7134405EA18481B5A384271F87D65551657F8D19E51  ps.exe           (2026-11-08 10:12:52)
059DD57482E246DF1A50B267840EA20682A1DB3E6261ACDD4BF0773865B790F5  personal-indexd.exe (2026-11-08 10:15:17)
7DEE4DD46D79106C1CBFEC6EDA38AB4240AE44808538210FC180EB58DC0CE64F  personal-queryd.exe (2026-11-08 10:14:38)
776F0314FDC84180140396D3B5918763CEC5455BF82D18B3A8AD7B6C1CF1CBF2  personal-searchd.exe (2026-11-08 10:12:02)
```

GUI 源码 `MainWindow.cpp` / `MainWindow.h` / `insights/TypeFilter.h` 的修改时间为 00:55:33，早于
`OmniRepere.exe` 的构建时间 01:05:27，因此文档统计修复（`ac65b03`）包含在本次 staging 制品中。

## 2. 需求与实现对照

| 编号 | 需求 | 实现 | 证据 |
| --- | --- | --- | --- |
| 1 | BGE 文本向量绝对下限 0.60 | 编译默认值 + staging 配置 | `crates/ps-config/src/lib.rs:194`；staging `config.toml` `vector_min_similarity = 0.6` |
| 1 | CLIP 下限 0.30 | 同上 | `crates/ps-config/src/lib.rs:195`；staging `config.toml` `clip_min_similarity = 0.3` |
| 2 | a 层：文件名文本完全一致 + 文本 SimHash + 文件大小完全一致 | `CandidateSignals::{same_filename, same_sim_hash, same_size}` 与 `triple()` | `crates/ps-engine/src/identity.rs:327-394` |
| 2 | b 层：至少大小一致后读头/尾 64 KiB，XXH3-128 完全一致判同一文件 | `SAMPLE_WINDOW_BYTES = 64 KiB`、`SAMPLE_WINDOWS = 2`、`TailSample{version,size,digest}` | `crates/ps-engine/src/identity.rs:62-76`、`:1132-1225` |
| 2 | 大文件层级从 64 MiB 起 | `SAMPLE_DEDUPE_MIN_BYTES = 64 MiB`，采样仅对严格大于 64 MiB 的文件启用；≤64 MiB 由 BLAKE3 全量摘要判定 | `crates/ps-engine/src/identity.rs:76`；`dupplane.rs:39` `MAX_MIRROR_FILE_BYTES` |
| 2 | 索引兼容 | `CODEC_VERSION = "2"` 未变；仅新增 `b'S'` 前缀采样游标键 | `crates/ps-search/src/tantivy_backend.rs:569`；`crates/ps-engine/src/identity.rs:1386` |

递进比较顺序：全量 BLAKE3 摘要（若双方都有）→ 大小不一致直接拒绝（不触发 b 层读取）→
大小一致且 `version + XXH3-128(head ‖ tail)` 一致才判定同一文件。文件名与 SimHash 是筛查信号，
不单独作为判据，因此重命名/移动的大文件副本仍能归并（见 KI-2026-11-08-02）。

## 3. 去重隔离 E2E

夹具位于 `_tmp/dedupe-e2e/root`（10 个 64 MiB 级文件），独立 daemon 端点 `personal-indexd-dedupe`，
不触碰 staging 索引。daemon 日志记录：

```text
duplicate plane published revision=2 groups=2 metas=7 truncated=false skipped_rows=0
```

结果与预期一致：

- 归并组 1：`big_pair_a1`、`big_pair_a2`、`big_head_a`、`size_gate_a`（4 个 meta）。
- 归并组 2：`exactly64_a`、`exactly64_b`、`exactly64_c`（3 个 meta，64 MiB 整走 BLAKE3）。
- 未归并：`big_head_b`（大小相同但头部不同）、`exactly64_d`（中间字节不同）、`size_gate_b`（大小不同）。

## 4. 测试与覆盖

| 项目 | 结果 |
| --- | --- |
| `cargo test -p ps-engine --lib`（2026-11-08 本轮重跑） | 806 passed / 0 failed（65.73 s） |
| `cargo test -p ps-engine identity` | 65 passed / 0 failed |
| 工作区全量 Rust 测试（本轮修复前基线） | 1708 passed / 0 failed |
| GUI LogicProbe `--case all` | 3993 passed / 0 failed（含 10 个 `(N+)` 边界用例） |
| `cargo fmt --all -- --check` / `cargo clippy -p ps-engine -D warnings` | 通过 |

覆盖率（`_tmp/coverage/report-identityfix.txt`，`engine-lcov-identityfix.info`）：

- `identity.rs`、`dupplane.rs`、`text_fp.rs`：无未覆盖源码行（扫描报告中计数为 0 的行为 0）。
- `indexer.rs` 新增的采样回填区间（1539-1678、2602-2615）无未覆盖行；其余未覆盖行属既有历史代码。
- `identity.rs` 汇总 LF=1031 / LH=1030 的差值来自 llvm-cov 对无 `DA` 记录行的计数假象，实际未覆盖区间为 0。

## 5. 索引兼容性现场核对

`ps.exe index-status`（staging 环境下实测）：

```text
index paused=false object_docs=15525 content_docs=171420 pending=0 heavy=0 heavy_in_flight=0
heavy_saturated=false heavy_enabled=true
generations object=27037 content=26982
scan expected_total=15658 skipped_total=136 (roots may nest)
#6 files=15522 expected=15658 skipped=136 denied=0 offline=no
```

- `data/object-index/ps_codec.version` 与 `data/content-index/ps_codec.version` 内容均为 `2`。
- 因此旧索引结构未变，可直接复用；采样回填 lane 在后台补齐大文件头/尾摘要，无需重索引。
- staging `data` 目录保留，作为后续压测基线。

## 6. 文档统计修复（相邻修复）

- 文档页签扩展名集合含 `txt`（`apps/ps-gui-native/insights/TypeFilter.h`，共 15 项：
  pdf/docx/doc/txt/md/xlsx/pptx/csv/rtf/ofd/log/htm/html/srt/epub）。
- 批次只是答案的一部分时显示下限 `(N+)`，批次完整时显示精确 `(N)`；不改变后端 IPC 口径。
- 实测：`ps.exe search "txt" --top-k 5` 返回 `.txt` 文件。

## 7. 已知问题（不阻塞本次 UAT）

- KI-2026-11-08-01：采样回填没有可观测进度，去重结果在回填完成前是“部分生效”。
- KI-2026-11-08-02：b 层判定不要求文件名/SimHash 一致（重命名副本仍归并），属语义确认项。
- KI-2026-11-08-03：第二个 daemon 实例若未显式设置 `PS_INDEXD_ENDPOINT` 会复用首个实例端点并串写索引。

## 8. 复现命令

```powershell
# 启动 staging 后端（不启动 GUI、不改 roots）
tools\gui-verify\Run-Staging.ps1 -NoGui -SkipRoots

# 索引状态
. _tmp\staging\OmniRepere\Release\staging-env.ps1
& '.\_tmp\staging\OmniRepere\Release\ps.exe' '_tmp\staging\OmniRepere\Release\config.toml' index-status

# 去重隔离 E2E 日志
Get-Content _tmp\dedupe-e2e\daemon.out.log -Tail 20
```
