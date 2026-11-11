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
| 文档索引有没有报错 | **日志层面：INFO 及以上没有任何解析错误**。`indexd.log` 仅 2 条 ERROR + 7 条 WARN，全部是网络盘相关（UNC `ReadDirectoryChangesW` error 64、`z:\OneDrive` 瞬断 os error 53）。**状态层面：`doctor` 报告 `parse_failures=318`**，18:30 复核确认这 318 条对应的文件行仍然存在，是真实解析失败（不是孤儿行），具体路径/扩展名需新增诊断命令才能枚举，见 §6。 |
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

## 5. 临时产物

本轮全部为只读命令与目录统计；更正报告用的临时脚本位于 `_tmp/scripts/`，未在仓库内生成任何中间文件。

## 6. KI-DOC-OBS-3：parse-fail 行生命周期与 318 条失败的定性

> **2026-11-11 18:30 CST 更正**：本节早期版本写“318 行全部找不到 `file_key`，属于删除/重命名后的孤儿行”，
> 该结论作废。那次“枚举”实际未能读取 `engine.redb`（redb 被 indexd 独占锁住，`Copy-Item` 与
> `FileShare.ReadWrite` 打开均失败；非管理员无法创建 VSS 快照），因此没有任何逐行证据。

### 6.1 运行实例证据（18:30 CST）

`ps.exe config.toml doctor`：

```text
daemon ok server=0.1.0 protocol=0.30
index paused=false object_docs=140436 content_docs=1289208 pending=0 heavy=0
heavy_done=19865 census_settled=true parse_failures=318 parse_failures_saturated=false
extract_errors_session=0
```

该实例 `personal-indexd` PID 124728 启动于 17:08:37，parse-fail 清扫时钟在首趟维护 tick（17:08:38.17）
上弦，节拍 1 小时，第二趟约在 18:08:38 执行。`gc_orphan_parse_fail` 的删除条件只有一条：对应
`file_key(root, object)` 不存在；并且仅在 `removed > 0` 时写 `retired orphaned parse-failure rows`。
18:30 的 `indexd.log` 中没有该行，说明第二趟 `removed = 0`，即 **318 行的文件行全部存在**。

**定性**：318 条是**真实的文档解析失败**（文件仍在索引内，抽取失败被持久化并处于退避期），
不是删除/重命名后残留的孤儿行。具体路径、扩展名、失败类别在运行实例上仍不可枚举（见 §6.3）。

### 6.2 KI-DOC-OBS-3 修复内容与部署状态

- `apply_removes` 在 `state_keys` 中追加 `parse_fail_key(root, object)`，删除、重命名、`purge()` 三条路径
  都让失败行与文件行同生命周期。
- 新增 `Engine::gc_orphan_parse_fail`：只判定已注册 root（离线/禁用 root 按 doc §53 保留失败记忆），
  每页 256 行、单趟上限 4096 次检查，损坏 key 永不删除。
- `maintenance_loop` 以 1 小时节拍运行（`PARSE_FAIL_GC_INTERVAL`）。
- `9748a4c` 追加：`registered_roots()` 为空时直接返回且**不上弦**，避免首趟空 registry 白白消耗
  一小时的节流窗口。当前 staging 实例构建于 17:06，早于该提交，所以它的首趟清扫被空 registry 消耗；
  但第二趟（18:08）已执行且 `removed = 0`，因此对 318 的定性不受影响。
- 未修改磁盘布局，也未提升 `PARSER_VERSION`（仍为 3），不需要重索引。

**验证**：`cargo test -p ps-engine` 863 lib + 3 集成全部通过；新增 10 个 parse-fail 用例；
`cargo fmt --all -- --check`、`cargo clippy -p ps-engine --all-targets -- -D warnings` 通过。

### 6.3 待补的观测能力

| 缺口 | 影响 | 建议 |
|---|---|---|
| 无 `ps parse-failures` 命令 | 318 条失败无法列出路径/扩展名/失败类别，用户与审计都无法判断是哪些文件 | 新增有界分页诊断（≤500/页，字段 root/object/path/extension/class/attempts/retry_after），协议 0.30 需加请求类型，下次 staging 重建时一并验证 |
| 抽取失败只写 `debug!` | INFO 级日志看不到失败原因，只能看到计数 | 保留计数 + 诊断命令，避免在 INFO 级打印每文件明细淹没日志 |

## 7. 18:30 CST 复测快照（只读）

进程内存：

| 进程 | PID | Private | Working Set |
|---|---:|---:|---:|
| `OmniRepere` | 109000 | 78.6 MB | 56.6 MB |
| `personal-indexd` | 124728 | 159.0 MB | 56.8 MB |
| `personal-queryd` | 118804 | 163.4 MB | 88.0 MB |
| `personal-searchd` | 104300 | 2.1 MB | 21.6 MB |

索引库体积：`data/` 合计 **51,061 文件 / 2.158 GiB**；`engine.redb` 132,386,816 B（126.25 MiB）；
`object-index/` 297.0 MB（124 文件）；`content-index/` 1.169 GB（258 文件）。

磁盘余量：D: 4.80 GB、C: 8.79 GB。`content-index` 下一次大合并约需 1.1 GiB 临时空间，D: 仍在警戒区。

## 8. 19:08 CST 稳态确认（首轮索引已结束）

采样来源：`_tmp/e2e-measure/staging-watch.jsonl`（300 s 节拍），三次连续读数与 `ps.exe index-status` 复核。

| 时刻 (CST) | OmniRepere Private/WS | indexd Private/WS/CPU s | queryd Private/WS/CPU s | searchd Private/WS |
|---|---|---|---|---|
| 18:54:37 | 78.6 / 57.3 MB | 159.4 / 57.1 MB / 99.0 | 163.4 / 88.0 MB / 1.4 | 2.1 / 21.6 MB |
| 18:59:37 | 78.6 / 57.3 MB | 159.4 / 57.3 MB / 101.5 | 163.4 / 88.0 MB / 1.4 | 2.1 / 21.6 MB |
| 19:04:38 | 78.6 / 57.3 MB | 159.4 / 57.3 MB / 105.7 | 163.4 / 30.4 MB / 1.4 | 2.1 / 21.6 MB |

1. **索引确已结束**：三轮 `index-status` 完全一致 —— `object_docs=140436 content_docs=1289208 pending=0
   heavy=0 heavy_in_flight=0 heavy_done=19865 census_settled=true parse_failures=318
   extract_errors_session=0`；`generations object=44490 content=44048`。
2. **写入已停**：`data/logs/indexd.log` 最后写入 17:48:46，`data/engine-state/engine.redb` 最后写入 18:23:05；
   33 分钟内无新增文件写入。
3. **静置 CPU**：18:54→19:04 的 600 s 内 indexd CPU 秒 99.0→105.7，约 **0.011 核**，来自每小时维护 tick；
   GUI 1.3→1.4 s（约 0.0002 核）。无后台重扫迹象。
4. **内存**：queryd Working Set 88.0→30.4 MiB 属系统工作集修剪，Private 无变化；四个进程 Private 合计
   约 **403.5 MB**，与 §8 的 687 MiB WS 基线（缓存仍热）相比更接近真实静置。
5. **日志**：每轮 `log_deltas` 为空，会话内（`^2026-11-11T`）无 ERROR/WARN。
6. **磁盘**：D: 余量 4.80 GB，仍在警戒区；`content-index` 下一次大合并约需 1.1 GiB 临时空间，
   未观察到索引侧继续吃盘。
