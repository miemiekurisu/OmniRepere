# UAT 追加验收 — PPTX 放映顺序页级 locator（PR-4）2026-11-11

**性质**：验收记录 + 逐行审计结论。未改 production code，未重启 staging 守护进程，未重索引。
**记录时间**：2026-11-11 14:55 CST
**源码基线**：`f991a4f`（feat(pr4)：pptx playback-order slide locators，wire v29）
**被验收制品**：`_tmp/staging/OmniRepere/Release/`（2026-11-11 13:33–13:36 构建）
**索引结构**：未改动。PR-4 只扩展抽取产物的 section 语义与 IPC 证据字段，不新增 index/DB schema。

---

## 1. 制品与源码一致性

| 制品 | 时间 | 大小 |
|---|---|---:|
| `OmniRepere.exe` | 2026-11-11 13:36:10 | 2,747,392 B |
| `personal-indexd.exe` | 2026-11-11 13:34:43 | 42,032,128 B |
| `personal-queryd.exe` | 2026-11-11 13:34:35 | 36,433,920 B |
| `personal-searchd.exe` | 2026-11-11 13:33:07 | 23,266,816 B |
| `ps.exe` | 2026-11-11 13:33:33 | 22,891,520 B |

字节级探测（Rust 二进制为 UTF-8，GUI 侧含 UTF-16LE 字面量）：

| 探测串 | 制品 | 命中数 |
|---|---|---:|
| `sldIdLst` | `personal-indexd.exe` | 1 |
| `slide-` | `personal-indexd.exe` | 2 |
| `张幻灯片`（UTF-16LE） | `OmniRepere.exe` | 是 |

结论：staging 制品确实包含 PR-4 的放映顺序解析与页级定位实现，不是旧制品。

## 2. 实现要点（逐行审计结论）

### 2.1 放映顺序解析 — `crates/ps-engine/src/office.rs` L230–420

- 真实放映顺序由 `ppt/presentation.xml` 的 `p:sldIdLst` + `ppt/_rels/presentation.xml.rels` 决定，而非文件名排序。
- `MAX_SLIDES = 4096`；`presentation.xml` 与 `.rels` 各 4 MiB 上限，超限拒绝而非截断。
- 损坏 manifest / 缺失 rels 时**降级为无 locator**，不猜测物理位置。
- `ppt/_rels` 仅在显式允许读取依赖时打开，避免无谓 IO。

### 2.2 分片不跨张 — `crates/ps-engine/src/content.rs` L164–200

- PPTX 走 `extract_office_sections`，逐张 `chunk_paragraphs`。
- 每个 chunk 的 section 严格归属单张幻灯片，**不存在跨页 chunk**。
- 空幻灯片占号但不产 chunk，页号不会因空页而错位。

### 2.3 证据字段 — `crates/ps-engine/src/lib.rs`

| 位置 | 内容 |
|---|---|
| L2478 | `MatchEvidence.slide_no` 字段 |
| L2514 | 由 section 解析出 `slide_no` |
| L2593 | `slide_no_from_section()` |
| L9456 | `PreviewLocator::Slide` 在 `preview_reparse` 中真正重解析 |

`PreviewLocator::Slide` 的校验：格式限 `pptx`；页号 1-based，`0` 直接拒绝；路径 hash、root、大小、mtime、云占位状态全部校验；任一失败回退 `BodyPrefix`，不向用户抛错。

### 2.4 IPC — wire v29

- `MatchEvidence.slide_no` 作为尾部字段追加，保持帧布局的向后兼容演进方式。
- `crates/ps-ipc` golden fixtures 已同步更新。
- `apps/ps-cli` 不打印 `slide_no`，CLI 输出需要另行扩展（见 §6 验证缺口）。

### 2.5 GUI 接线 — `apps/ps-gui-native`

| 位置 | 行为 |
|---|---|
| `MainWindow.cpp` L5304 | 命中提示显示页号 |
| `MainWindow.cpp` L5807 | 预览标题显示页号 |
| `MainWindow.cpp` L7523 | 请求 `PreviewLocator::Slide` |
| `SearchClient.cpp` L689 | 编码 `slide_no` |
| `SearchClient.cpp` L1244 / L1376 | 解码并拒绝 `0` 值 |

## 3. `PARSER_VERSION` 决策：保持 3，不升版

理由：

1. 旧索引的 PPTX 只会产出 `chapter-N` 或空 section（旧路径 `extract_office` 拼平文本后走 `chunk_hierarchical`），**绝不会产出 `slide-N`**，不存在旧段被误解释为新 locator 的风险。
2. 方案文档 `documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md` §4.5 明确要求增量建立、**禁止 RC 强制全库重建**。
3. 升版会让所有已入库文档在下次 reconcile 被判 `Stale` 并重抽，破坏 staging 压测基线索引。

这是显式决策，不是遗漏。旧文件的 PPTX 在重建前只显示概括内容；新/变更文件逐步获得页级 locator。

## 4. 自动化测试

| 测试 | 命令 | 结果 |
|---|---|---|
| engine slide 单测 | `cargo test -p ps-engine --lib slide` | **13 passed / 0 failed**（881 filtered out） |
| IPC dispatch 正向往返 | `cargo test -p ps-engine --lib document_preview_request` | **2 passed / 0 failed** |
| IPC 全量 | `cargo test -p ps-ipc` | **102 + 4 passed / 0 failed** |
| LogicProbe 证据链 | `--logic-probe --case docevidence` | **44 passed / 0 failed** |
| LogicProbe 预览 | `--logic-probe --case docpreview` | **35 passed / 0 failed** |

LogicProbe 在 XAML 初始化前执行，不创建窗口、不激活窗口、不连接 daemon，因此不干扰真实鼠标键盘与前台窗口。

`document_preview_request_answers_a_verified_slide_locator` 覆盖 `engine.handle(Request::DocumentPreview)` 的真实分发路径：真实 PPTX fixture（放映顺序与成员编号相反）+ 身份守卫字段（size/mtime）→ `source=Reparse`、`segments[0].locator=Slide(1)`、正文为第一张放映内容。这补齐了「引擎层重解析正确、但 IPC 分发层未验证」的缺口。

```powershell
$r = '_tmp\staging\OmniRepere\Release'
$o = Join-Path $r 'probe-docpreview.json'
$p = Start-Process -FilePath (Join-Path $r 'OmniRepere.exe') `
  -ArgumentList @('--logic-probe','--case','docpreview','--out',$o) `
  -WorkingDirectory $r -NoNewWindow -Wait -PassThru
$p.ExitCode   # 0
Get-Content $o | Select-Object -Last 1
# LOGICPROBE_RESULT case=docpreview passed=35 failed=0
```

注意：`--out` 必须提供，否则退出码 2 且无输出；`Start-Process -Wait -PassThru` 才能取到退出码。

## 5. 真实索引验证（scanprobe）

`_tmp/uat/scanprobe/playback-order-probe.pptx`（1,066 B）是专门构造的反向放映顺序样本：

- `presentation.xml`：`rId1` → `slides/slide2.xml`（内容 `PLAYBACKSLOT1_ALPHA`）
- `rId2` → `slides/slide1.xml`（内容 `PLAYBACKSLOT2_BETA`）

实测：

| 检查 | 结果 |
|---|---|
| 搜索 `playbackslot1_alpha` | 命中 |
| 正文顺序 | `PLAYBACKSLOT1_ALPHA PLAYBACKSLOT2_BETA` |
| 正文落盘 | `data/textstore/f6/5b8fac85c853a9f6.bin`（`rg -a` 确认） |
| 根 #10 files/expected | 3 / 3，已 settle |

结论：抽取按**放映顺序**而非文件名顺序，PR-4 的核心语义在真实索引中生效。

## 6. 验证缺口（如实记录）

1. **引擎内部 IPC 分发层已覆盖**（`document_preview_request_answers_a_verified_slide_locator`），但仍**未做真实 `personal-queryd` 进程的跨进程往返实测**：CLI `ps.exe search` 不打印 `slide` 字段，`apps/ps-cli/src/main.rs` 中无 `slide`/`section` 字样，无法从命令行直接观测端到端页号。剩余差一段是「真实 daemon 进程 + 真实命名管道的编解码」，不是引擎语义。
2. 磁盘上的 section 不保证明文存储，未能直接从 `textstore` 二进制确认 `slide-N` 字面量。
3. GUI 内肉眼确认“点第 2 页跳转到第 2 页幻灯片”尚未由人工完成。

建议后续补一项 daemon 级集成测试：`DocumentPreview` 携带 `PreviewLocator::Slide` 请求 → 断言返回该页正文前缀，作为永久回归。

## 7. `parse_failures=318` 的部署状态

当前运行实例：

```text
index paused=false object_docs=140436 content_docs=1289208 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=19865 census_settled=true
parse_failures=318 parse_failures_saturated=false extract_errors_session=0
```

这 318 条在 `engine.redb` 中找不到对应 `file_key`，是删除/重命名/purge 未清 `parse_fail_key` 的残留（详见 `UAT_Document_Index_Health_2026-11-11.md` §6，KI-DOC-OBS-3）。

修复 `gc_orphan_parse_fail` + 1 小时节拍 sweep 已提交（`crates/ps-engine/src/lib.rs` L11454 起）。当前实例尚未收敛，原因是 sweep 需要重启后首个节拍或 1 小时周期才生效；`personal-indexd.exe` 符号可能被 strip，`rg -a` 无命中不能据此判定缺失。

按用户要求**未重启、未重建 staging 实例**，所以 318 仍会显示。下一次计划内重启后应观测其收敛。

## 8. 运行期资源读数（同期采样）

监控进程 PID 19856，输出目录 `_tmp/staging-logs/resource-20261111T061057Z`。

| 指标 | 值（2026-11-11T06:53:04Z） |
|---|---|
| 采样时长 | 2,525,011 ms |
| 样本数 | 2,024 |
| WS 合计 | 278,208,512 B（约 265 MiB） |
| Private Commit 合计 | 563,605,504 B（约 537 MiB） |
| 系统可用物理内存 | 23,881,371,648 B（约 22.2 GiB） |

分进程：

| 进程 | WS | Private Commit | CPU 秒 | 线程 | 句柄 |
|---|---:|---:|---:|---:|---:|
| `OmniRepere` | 58.8 MB | 82.8 MB | 1.09 | 39 | 839 |
| `personal-indexd` | 63.1 MB | 301.2 MB | 68.88 | 31 | 531 |
| `personal-queryd` | 149.4 MB | 177.4 MB | 2.13 | 13 | 491 |
| `personal-searchd` | 6.9 MB | 2.3 MB | 0.02 | 3 | 83 |

模型状态：`ready 6/6`（bge 已装载 / ocr 按需 / picodet 已装载 / clip 按需 / vlm 按需 / asr 已装载）。

## 9. 结论

PR-4 的实现、审计与自动化验证通过；真实索引证明按放映顺序抽取生效。剩余缺口是 daemon 级 Slide 预览往返实测与 GUI 人工目检，均已列入 §6。

**未改动索引结构，无需重索引。**
