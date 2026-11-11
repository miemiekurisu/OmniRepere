# UAT 现场读数 — 文档索引错误审计 + 索引库体积 2026-11-11

**性质**：只读观测记录（未改 production code，未重启 staging 守护进程）。
**记录时间**：2026-11-11 02:03 CST
**源码 HEAD**：`d48a74a`
**索引实例**：`_tmp/staging/OmniRepere/Release`（压测基线，保留不动）
**观测方式**：`ps.exe index-status` / `models` / `doctor`、`data/logs/*.log` 只读读取、目录递归尺寸统计。

---

## 1. 结论先行

| 问题 | 结论 |
|---|---|
| 文档索引有没有报错 | **INFO 及以上没有任何文档解析错误**。`indexd.log` 仅 2 条 ERROR + 7 条 WARN，全部是网络盘相关（UNC `ReadDirectoryChangesW` error 64、`z:\OneDrive` 瞬断 os error 53），与 docx/pptx/xlsx/pdf 无关。`queryd.log`、`daemon.log` 为 0 ERROR / 0 WARN。 |
| 但这个“没有报错”的证明力 | **受限**：抽取失败走 `tracing::debug!`（运行级别 INFO）+ `engine.redb` 的 `ParseFailRecord`，既不落日志也不上 `doctor`/`index-status`；`Indexer.extract_errors()` 无产线读取路径。盲区仍在（KI 见 §4）。 |
| 已知失败的真实来源 | 2026-11-10 的实测抽样（`documents/UAT/2026-11-09/UAT_Status_2026-11-09.md` §10.4）：`Z:\OneDrive\文档` 1,735 个 OOXML 文件中 **8 个容器损坏（0.46%）**，2 个 0 字节、6 个缺 zip 目录尾记录；属于文件本身损坏，不是抽取器缺陷。 |
| 索引库体积 | `data/` 合计 **51,042 文件 / 2.157 GiB**，已收敛（`pending=0`、`heavy=0`、`census_settled=true`），与 2026-11-10 收敛读数（2.16 GiB）基本一致，无异常膨胀。 |

## 2. 索引收敛状态（只读快照）

`ps.exe index-status`：

```text
index paused=false object_docs=140435 content_docs=1289206 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=19865 heavy_done_saturated=false
heavy_enabled=true census_settled=true
generations object=44484 content=44047
scan expected_total=140566 skipped_total=136 (roots may nest)
#6 files=15522 expected=15658 skipped=136 denied=0 offline=no path=Z:\Library\电影\Other\zhcn
#9 files=124906 expected=124906 skipped=0 denied=0 offline=no path=z:\OneDrive\
#10 files=2 expected=2 skipped=0 denied=0 offline=no path=_tmp\uat\scanprobe
```

`ps.exe models`：`ready 5/6`（bge/picodet 已装载；ocr/clip/vlm 工件就绪按需装载；asr 运行时未编译）。

守护进程（未中断，842 s CPU 累计）：

| 进程 | PID | WorkingSet | Private | CPU s |
|---|---:|---:|---:|---:|
| `personal-indexd` | 115884 | 66.6 MB | 172.3 MB | 783.1 |
| `personal-queryd` | 59568 | 19.4 MB | 78.3 MB | 0.41 |
| `personal-searchd` | 63104 | 22.7 MB | 2.3 MB | 0.06 |

## 3. 索引库体积明细（2026-11-11 02:00 CST）

根：`_tmp/staging/OmniRepere/Release/data` → **51,042 文件 / 2,209 MiB（约 2.157 GiB）**

| 组件 | 文件数 | MiB | 说明 |
|---|---:|---:|---|
| `content-index/` | 246 | 1,114.83 | 39 个 `.idx` 分片合计 678.39 MiB，最大单段 90.24 MiB（含待 GC 旧段） |
| `textstore/` | 25,061 | 351.33 | 256 个哈希分片，均值 ≈14.7 KiB，最大 blob 10.58 MiB |
| `object-index/` | 118 | 283.24 | 最大 `.idx` 31.44 MiB |
| `previews/` | 23,597 | 173.80 | ingest 预览缓存，单文件 ≤0.03 MiB |
| `engine-state/engine.redb` | 1 | 126.25 | 最大单文件；含 file/parse-fail 状态行 |
| `image-vectors.bin` | 1 | 63.79 | 根目录 |
| `vectors.bin` | 1 | 62.94 | 根目录 |
| `dup-plane/` | 3 | 28.50 | 去重平面 |
| `logs/` | 4 | 1.78 | indexd/queryd/daemon |
| `timeline/` | 2,008 | 1.27 | — |
| `concepts.sqlite` | 1 | 1.25 | — |
| `business/` | 1 | 0.16 | SQLite 业务真值 |

磁盘余量：D: **5.02 GiB**、C: 10.15 GiB、Z: 1,991.72 GiB。
注意：`content-index` 下次大合并约需 1.1 GiB 临时空间，D: 已进入警戒区。

## 4. 仍开放的问题（本次未改代码）

| 编号 | 问题 | 影响 |
|---|---|---|
| KI-DOC-OBS-1 | 抽取失败只写 `debug!` + `ParseFailRecord`，`extract_errors()` 无读取路径，`doctor` 不暴露 parse-fail 计数 | 「文档索引有没有报错」无法直接从运行实例回答；Permanent 类 7 天退避期间失败的文档对用户完全不可见 |
| KI-DOC-OBS-2 | `Z:\OneDrive\文档\大地\工作汇报\述职报告\创新规划汇报.pptx`（11 slides）只命中 `[文件名]`，同目录 4 个变体均有正文 | 单文件正文缺失，疑似 parse-fail 未重试；需 KI-DOC-OBS-1 修复后确认 |
| DP-L1 | 引擎每对象只存一份合并正文，无 segment→byte-range 映射，`DocumentPreview` 恒返回 `PreviewLocator::None` | 命中位置（第 N 页 / 幻灯片 N）无法在正文预览中显示 |
| PR-4 待办 | PPTX 按 ZIP 顺序读 `ppt/slides/*.xml`，未走 `p:sldIdLst` + rels 真实放映顺序，因此没有 `slide-N` 定位；DOCX/XLSX 无 section 语义 | 文档定位与多片段预览未达设计 Tier 1 |

状态更新：KI-DOC-OBS-1 已在 `5d2eeff` 修复（`index-status` / doctor 暴露 `parse_failures`）；
KI-DOC-OBS-3（parse-fail 残行）见 §6。§4 其余条目仍开放。

**PR-4 的索引影响（需决策，未执行）**：修正 PPTX 放映顺序与 section 分块后，若同时提升 `PARSER_VERSION`（当前 3），
所有已入库文档会在下一次 reconcile 时被判为 `Stale` 并**重新抽取正文**（文档面，不含媒体面），
届时 staging 压测基线索引的正文分片会整体重写。当前代码保持 `PARSER_VERSION = 3`，未触发任何重索引。

## 6. KI-DOC-OBS-3：删除/重命名/清空后残留的 parse-fail 行

**现象**：`parse_failures=318` 中全部 318 行在 `engine.redb` 里都找不到对应的 `file_key`。

**根因**：删除、重命名、`purge()` 统一走 `Indexer::apply_removes`，它会同时清理 object / content / textstore /
identity / heavy 行，但没有清理 `b'f' + be(root) + be(obj)` 的 parse-fail 行。于是状态普查把已不存在的文件
继续算作“解析失败”，而用户看到的是“318 个文档报错”，实际上这些文件早已不在索引内。

**修复**：
- `apply_removes` 在 `state_keys` 中追加 `parse_fail_key(root, object)`，失败行与文件行同生命周期；
  删除、重命名、`purge()` 三条路径都被覆盖。
- 新增 `Engine::gc_orphan_parse_fail`：只判定**已注册 root**（未挂载/离线的盘按 doc §53 保留失败记忆，
  回到在线后重新判定），每页 256 行、单趟上限 4096 次检查，损坏 key 永不删除。
- `maintenance_loop` 以 1 小时节拍运行 sweep（`PARSE_FAIL_GC_INTERVAL`），重启后首趟立即执行；
  有删除时同步失效状态快照，Settings 下一次轮询即反映真实值。
- **未修改磁盘布局，也未提升 `PARSER_VERSION`（仍为 3）**，因此不需要重索引；staging 压测基线索引继续沿用。

**验证**：
- `cargo test -p ps-engine`：863 个 lib 测试 + 3 个集成测试全部通过；新增 10 个 parse-fail 用例
  （删除/重命名/purge 生命周期、离线 root、预算分趟、零预算/空 root、损坏 key、步进快照失效、
  维护节拍门控与故障重臂、scan/get 故障注入），并扩展了 per-root 前缀边界用例。
- `cargo fmt --all -- --check` 与 `cargo clippy -p ps-engine --all-targets -- -D warnings` 通过。

**部署注意（2026-11-11 17:40 更新）**：staging 的 `personal-indexd.exe` 构建于 17:06、进程启动于 17:08，
已包含本修复；但 17:29 的 `doctor` 仍报告 `parse_failures=318`。根因是维护循环首趟 sweep 早于 registry
附加 root（日志：17:08:38.17 首趟 tick，17:08:38.23 起注册 root #10/#6/#9），空 registry 也把 1 小时
时钟上弦，孤儿行因此要等下一个周期。已在 `fix(engine): defer the parse-fail sweep until a root is registered`
修复：无注册 root 时直接返回、不上弦，下一 tick 重试。该实例下一次 sweep 预计在 18:08 前后自然触发；
不重启 indexd，观察该次采样即可确认 318 → 0（单趟预算 4096 检查，远大于 318）。

## 5. 临时产物

无。本次全部为只读命令与目录统计，未生成任何中间文件。
