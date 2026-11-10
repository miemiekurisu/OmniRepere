# UAT 追加验收 — 检查器文档正文预览（PR-2）2026-11-10

**性质**：对 `documents/UAT/2026-11-09/UAT_Report_2026-11-09.md` 的追加验收记录。
本文件只记录现场实测证据，不含推测；所有临时产物位于 `_tmp/`。

**记录时间**：2026-11-10 11:30 CST
**源码 HEAD**：`101803b`（本轮 GUI 改动尚未提交时为测得状态，提交后 HEAD 前移）
**索引结构**：本轮未改动 Rust production 代码与 `CODEC_VERSION` → 不需要重索引，
`_tmp/staging/OmniRepere/Release/data/` 压测基线索引原样沿用（2.16 GiB）。

---

## 1. 制品状态

| 项 | 值 |
|---|---|
| staging 路径 | `_tmp/staging/OmniRepere/Release` |
| `OmniRepere.exe` | 构建于 2026-11-10 09:24:12，SHA-256 `C6CA9FB558E7071A9A99EFBEADE8047253DD9170988F790AC2A7E3465290C70C`，含本轮 PR-2 代码 |
| `personal-searchd/indexd/queryd.exe`、`ps.exe` | 构建于 2026-11-10 08:02–08:05，对应 HEAD `101803b`；Rust 源码自该构建后无改动（`git status` 仅 5 个 C++ 文件） |
| 后端启动 | `tools/gui-verify/Run-Staging.ps1 -Configuration Release -SkipRoots -NoGui -ForceStop` |
| ping | `ping_ms=1284`，`pong server=0.1.0 protocol=0.26` |
| roots | n=3：`Z:\Library\电影\Other\zhcn`、`z:\OneDrive\`、`_tmp\uat\scanprobe` |
| 索引快照 | `object_docs=140435`、`content_docs=1289206`、`pending=0`、`heavy=0`、`heavy_done=19865`、`heavy_saturated=false` |
| 模型 | `ready 5/6`（`asr` 未编译，其余 bge/ocr/picodet/clip/vlm 就绪） |

## 2. 接线说明（实现要点）

| 环节 | 行为 |
|---|---|
| 触发 | `PreparePreview` 判断 `KindWantsDocumentPreview(kind, path)`（排除目录，扩展名表与 Quick Look 正文共用 `DocumentBodyLabel`）；悬停延迟由 `documentPreviewTimer` 承担，`PreviewEnrichDelayMs == 0` 时直接入队 |
| 队列 | `documentPreviewRequests` 单槽 newest-wins（`assign(1u, ...)`），与 `previewRequests` 同一契约，队列长度恒为 0/1 |
| worker | 独立线程、单个 `SearchClient`，先按 generation / `previewActive` 丢弃已离开的行，再发 `DocumentPreview`；控制面超时 10 s（`DefaultControlTimeoutMs`），线程入口整体 `try/catch` + `RecordBoundaryThrow` |
| 请求身份 | `objectId` 必需，`path` 必需，携带 `expectedSize` / `expectedMtimeMs`（未携带则不填），`mode=TextContext`，`maxChars=MaxDocumentPreviewChars=8192`；`page>0` 才请求 Page locator |
| 回写 | `PresentDocumentPreview` 在 UI 线程复核 `generation`、`previewActive`、`previewHit.objectId`、`previewPath` 四项后才写入 `documentPreviewBody` 并置 `documentPreviewShown` |
| 重绘 | `ApplyPreview` 只在 `documentPreviewShown && objectId && path` 三项都匹配时才绘制正文，否则回落到 `item.Evidence()`，渲染/元数据到达不会覆盖正文 |
| 渲染 | `FormatDocumentPreview` 每个状态一句固定文案；locator 仅渲染引擎证明过的 Page/Slide/Section；空段整段跳过；总量 `MaxDocumentPreviewChars + 256`，trailer 先从预算中扣除后再截断正文 |
| 生命周期 | 析构 join `documentPreviewWorker`；teardown 置 `documentPreviewTimer=nullptr`；`ClearPreview` / 新 Active Result 均清空 body、身份与 shown 标记；transport 失败固定句 `文档预览暂时不可用。` |

## 3. E2E 结果（9/9 通过）

探针：`_tmp/scripts/docpreview-e2e.ps1`（UTF-8 with BOM，UI Automation 驱动 staging GUI）
报告：`_tmp/probe/docpreview-e2e/report.json`（`success=true`，`finished_at=11:19:40+08:00`）

| case | IPC µs | 正文字符 | 关键证据 | pass |
|---|---:|---:|---|---|
| docx_ok | 2620.8 | 2942 | `大地保险…开发合同` | true |
| pptx_ok | 2474.0 | 3541 | `部门述职报告通用PPT模板` | true |
| xlsx_ok | 2675.9 | 2965 | `OWN_SEX USEYEARS SEATCOUNT…` | true |
| pdf_ok | 3286.0 | 3007 | `中国大地财产保险股份有限公司采购验收报告`（OCR 正文） | true |
| txt_index_sync | 2468.2 | 57 | 含本次 sync marker；refresh 28962 ms | true |
| txt_ok | 2710.1 | 13 | 严格等于 `root verify a`（无 BOM 残留）；refresh 6718 ms | true |
| txt_after_mutation | 2889.3 | 59 | 含本次 mutate marker；refresh 6791 ms | true |
| txt_after_restore | 2708.9 | 13 | 恢复后严格等于 `root verify a`；refresh 6790 ms | true |
| transport_failure | 145.3 | 10 | `pipe_gone=true`，正文严格等于固定句 `文档预览暂时不可用。` | true |

启动与资源：`startup_window_ms=187`、`composition_ms=476`、`preview_toggle=On`、
`Private=99,160,064 B`（94.6 MiB）、`WorkingSet=108,503,040 B`（103.5 MiB）。

说明：txt 三个 case 的 `refresh_ms`（6.7–6.8 s，首次 29.0 s）是 watcher + 重索引收敛时间，
与预览 IPC 无关；文档正文 IPC 稳定在 **2.5–3.3 ms**。`transport_failure` 流程为：选中目标行 →
取消选中 → 杀 `personal-queryd` → 等管道消失 → 再选行，因此 0.15 ms 是“连接即失败”的读数。

## 4. 逻辑探针

| 项 | 结果 |
|---|---|
| `docpreview` 用例组 | `passed=33 failed=0`（扩展名族、大小写、目录排除、五种状态文案、三种 locator 前缀、空段跳过、8192+256 硬上限、trailer 保留） |
| 全量逻辑探针 `--case all` | `passed=5460 failed=0` |
| 输出 | `_tmp/probe/logic/docpreview.txt`、`_tmp/probe/logic/all.txt` |

## 5. 本轮发现并修复的问题

| 编号 | 问题 | 归属 | 处理 |
|---|---|---|---|
| DP-01 | E2E 探针用 `Set-Content -Encoding utf8` 写夹具，PowerShell 5.1 写入 BOM，`txt_ok` 正文显示 `﻿root verify a`（14→18 字节），基线 15 字节被污染 | 测试脚本，非 production | 改为 `[System.IO.File]::WriteAllText/AppendAllText` + `UTF8Encoding($false)`；夹具恢复 15 字节；复跑后 `evidence_chars=13` |
| DP-02 | `report.json` 带 BOM，机器解析需 `utf-8-sig` | 测试脚本 | 同样改为无 BOM 写入 |

## 6. 已知限制（未修改，记录备查）

| 编号 | 限制 | 位置 |
|---|---|---|
| DP-L1 | 引擎对每个对象只保存一段合并正文，没有 segment→byte-range 映射，回复恒为 `PreviewLocator::None`，真实 E2E 不会出现“第 N 页 ·”前缀；该映射属 PR-5 | `crates/ps-engine/src/lib.rs:9213-9216`、`:9291-9293` |
| DP-L2 | transport 失败不自动重试，只显示固定句；重新选中行才会再次请求 | `MainWindow.cpp` `RequestDocumentPreview` / `PresentDocumentPreview` |
| DP-L3 | 关闭窗口时 join worker，若守护进程卡住，UI 线程理论最长等待控制面超时 10 s（有界，不会无限） | `ipc/SearchClient.h:16` `DefaultControlTimeoutMs` |
| DP-L4 | 正文预览与图片预览按扩展名族互斥，同一行不会同时跑两条 lane；`hoverRefreshDisabled` 时保留证据句 | `PreparePreview` |
| DP-L5 | worker 只有在 `std::bad_alloc`/锁故障这类逃逸异常时才会整体退出；此后正文 lane 静默失效（回落证据句），不自动重启，下一次进程启动恢复。队列仍恒为 0/1，无无界增长 | `DocumentPreviewWorker` catch 分支 |

## 7. 临时产物

| 路径 | 内容 |
|---|---|
| `_tmp/scripts/docpreview-e2e.ps1` | E2E 探针（UTF-8 with BOM） |
| `_tmp/probe/docpreview-e2e/report.json` | 9 case 结果 |
| `_tmp/probe/logic/docpreview.txt`、`all.txt` | 逻辑探针输出 |
| `_tmp/uat/scanprobe/probe-a.txt` | 15 字节夹具（`root verify a\r\n`），探针结束后已还原 |