# UAT：staging v36（采样回填可观测）+ 文档预览门限实测

- 日期：2026-11-18 CST
- 实例：`_tmp/staging/OmniRepere/Release`（Release，非 self-contained，`models`/`runtime` 走 junction）
- 端点：`\\.\pipe\personal-searchd-staging`，`protocol=0.36`
- 目的：把含 KI-2026-11-08-01 修复的二进制真正装进 staging，并在**保留下来的压测基线索引**上复测
  索引状态、查询延迟、文档预览与 PDF 页面渲染门限。

## 1. 结论

1. v36 二进制已进入 staging，`index-status` 输出 `sample_backfill=done`；KI-2026-11-08-01 的
   残余验收闭合。
2. 基线索引未被重建：`object_docs=141155`、`content_docs=1293415`、`pending=0`，
   `generations object=45354 content=44798`。
3. 重启后的启动普查已完成：`census_settled=true`，`scan expected_total=141294 skipped_total=144`，
   6 个 enabled root 全部 `files == expected`（#6 与 #11 的差值即 skipped 计数）。
4. 查询 p95 ≤21.6 ms、p99 ≤21.6 ms，远低于方案 §5 的 60 ms / 100 ms 门限。
5. 文档预览四类格式全部 `status=Ok`，含真实 `page:N` / `slide:N` locator；解析 p95 2.5–5.7 ms。
6. 空闲 30 s 采样：四进程合计 0.26% 单核（0.010% 系统 CPU），`Private` 合计约 417 MB。
7. 今日（2026-11-18）日志 `ERROR` 行数为 0。

## 2. 制品与装配

`tools/gui-verify/Stage.ps1 -Configuration Release -GuiBin _tmp/build/gui/ki1108-01/Release/bin`：

| 项 | 值 |
|---|---|
| `file_count` | 303 |
| `payload_bytes` | 254128125 |
| `data_dir` | `_tmp\staging\OmniRepere\Release\data`（保留，未清理） |
| `OmniRepere.exe` SHA256 | `52BF8AE3510B64EBEF42489750D6B188085C1F305EF4FD6D3AE5824B997B203A` |
| `personal-indexd.exe` SHA256 | `CDB73017759202DC6FC9CF58D121F6C2F8A572CBEE645A85A1F8C915B7B65492` |
| `personal-queryd.exe` SHA256 | `981EE13BB624C8D4DEA36F5855F25E4B4BC37CD4EB157AE0485BDE238BF4C6CB` |
| `ps.exe` SHA256 | `4865A03BC9971914771C125FEF42843F86BA1DFF475119C92E6906BE8A84BD97` |

## 3. staging 工具缺陷（本轮发现并修复，提交 `096ad6a`）

**缺陷**：`Stage.ps1` 接受相对 `-GuiBin`，但载荷相对路径是用 `FullName.Substring($GuiBin.Length + 1)`
推导的。相对路径长度与绝对 `FullName` 前缀长度不一致，整个 GUI 载荷被装到
`staging/<cfg>/tmp/build/gui/ki1108-01/Release/bin/...`，随后脚本在硬链接别名处抛
`cannot hard link staging alias, primary missing`，staging 实际没有 `OmniRepere.exe`。

**影响**：任何用相对 `-GuiBin`（含文档示例写法）装配的 staging 都是不完整制品；固定路径启动脚本
会失败或启动到旧二进制。此缺陷此前未暴露，因为默认 `$GuiBin` 由 `Join-Path $repo ...` 生成，
本身就是绝对路径。

**修复**：入口处 `$GuiBin = [System.IO.Path]::GetFullPath($GuiBin)`，并保留 `data` 目录与载荷精确性约束。

**验证**：修复后重新装配得到 `file_count=303`，`OmniRepere.exe` 位于 staging 根，硬链接别名
`OmniRepereNoHeap.exe/.pri` 正常创建；`Run-Staging.ps1 -SkipRoots` 拉起 4 进程成功。

## 4. 索引状态（基线保持 + 普查回落）

```
index paused=false object_docs=141155 content_docs=1293415 pending=0 heavy=0 heavy_in_flight=0
heavy_saturated=false heavy_done=20557 heavy_done_saturated=false heavy_enabled=true
census_settled=true parse_failures=319 parse_failures_saturated=false extract_errors_session=0
heavy_dropped_oldest=0 sample_backfill=done
generations object=45354 content=44798
scan expected_total=141294 skipped_total=144 (roots may nest)
#6  files=15516 expected=15652 skipped=136  Z:\Library\电影\Other\zhcn
#9  files=124906 expected=124906 skipped=0 z:\OneDrive\
#10 files=11 expected=11 skipped=0 _tmp\uat\scanprobe
#11 files=687 expected=695 skipped=8   E:\Pictures
#12 files=5 expected=5 skipped=0       Z:\Library\电影3\Paranormal Activity (2007)
#13 files=25 expected=25 skipped=0     Y:\data1\complete\music
```

- 重启瞬间曾观察到 `census_settled=false`、`files=0 expected=0`（普查进行中，OneDrive 12.4 万文件）；
  约 90 s 后回落为上述稳定值。这是启动期普查，不会丢弃已有索引。
- `parse_failures=319` 与基线一致（历史累计），本轮 `extract_errors_session=0`。

## 5. 查询延迟（`ps benchmark`，rounds=20，warmup=3，top-k=20）

| 查询 | p50 | p95 | p99 | last_hits |
|---|---|---|---|---|
| `paranormal` | 14.782 ms | 17.221 ms | 17.355 ms | 3 |
| `发动机` | 19.694 ms | 21.301 ms | 21.584 ms | 4 |
| `报告` | 17.451 ms | 19.061 ms | 19.421 ms | 20 |

门限（方案 §5）：首批 p95 ≤60 ms / p99 ≤100 ms → **通过**。

另：`ps search paranormal` 进程级端到端（含 CLI 启动与 IPC 建连）475 ms，命中首行为文件夹条目
`[folder] Paranormal Activity (2007)`，与“文件夹优先排序”契约一致。

## 6. 文档预览（`ps doc-preview`，rounds=5，warmup=1，max-chars=8192）

| 文件 | locator | source | p50 | p95 | status |
|---|---|---|---|---|---|
| `probe-a.txt` | none | BodyPrefix | 2.388 ms | 2.573 ms | Ok |
| `docx-heading-probe.docx` | none | BodyPrefix | 2.672 ms | 2.743 ms | Ok |
| `multipage-probe.pdf` | page:2 | Segment | 2.486 ms | 2.754 ms | Ok |
| `playback-order-probe.pptx` | slide:2 | Reparse | 5.642 ms | 5.665 ms | Ok |
| `xlsx-cells-probe-v2.xlsx` | none | BodyPrefix | 3.277 ms | 4.404 ms | Ok |

- PDF 返回 `[page-2]` 与第 2 页真实文本；PPTX 返回 `[slide-2] "PLAYBACKSLOT2_BETA"`，
  即 `p:sldIdLst` 播放顺序（ZIP 内文件名不是顺序来源）。
- 进程级端到端 `doc-preview probe-a.txt` 572 ms（含 CLI 启动），解析 p50 10.81 ms（单轮冷启动）。

## 7. PDF 页面渲染（PR-3，WinUI3 `Windows.Data.Pdf`）

`OmniRepere.exe --logic-probe --case all --out _tmp/tests/gui-native/logicprobe/all.log`
→ **passed=56182 failed=0**，其中 pdfpage 用例：

```
ok pdfpage.fixture_is_reachable
ok pdfpage.fixture_page_renders
ok pdfpage.fixture_renders_without_a_failed_step
ok pdfpage.fixture_keeps_the_requested_width actual=768 expected=768
ok pdfpage.fixture_height_is_inside_the_ceiling
ok pdfpage.fixture_stride_is_four_bytes_a_pixel
```

渲染宽度 768 px、stride 为 4 字节/像素，符合 §5 的“640–768 px、约 1 MP、单页 raster”约束。

## 8. 资源占用（空闲 30 s 采样，逻辑核心数 24）

| 进程 | PID | Working Set | Private | 30 s CPU | 单核占比 | 系统占比 |
|---|---|---|---|---|---|---|
| `OmniRepere` | 38076 | 78.9 MB | 78.3 MB | 0.000 s | 0.00% | 0.000% |
| `personal-indexd` | 39460 | 170.7 MB | 162.4 MB | 0.047 s | 0.16% | 0.010% |
| `personal-queryd` | 113944 | 214.4 MB | 174.3 MB | 0.031 s | 0.10% | 0.007% |
| `personal-searchd` | 20328 | 7.8 MB | 2.2 MB | 0.000 s | 0.00% | 0.000% |

合计：Working Set ≈ 471.8 MB，Private ≈ 417.2 MB，单核占用 0.26%。
`queryd` 的 214 MB 是首次语义查询后按 60 s TTL 装载 CLIP text tower 的窗口值
（KI-2026-11-16-07 已复核为非泄漏）。

## 9. 日志与错误

- `daemon.log` 今日 7 行、`indexd.log` 70 行、`queryd.log` 14 行，`ERROR` 均为 0。
- `daemon.log` 中唯一的 `ERROR ... exit code: 0xc000013a` 来自 2026-11-16，是 Ctrl+C 正常退出的
  旧记录（`0xc000013a` = STATUS_CONTROL_C_EXIT），不是崩溃。
- `indexd.log` 仍含大量 `lopdf::object WARN Could not parse the encoding ...`，来自真实 PDF 的
  损坏 encoding 表；解析继续走 fallback，未产生错误。属于第三方库告警噪声，可后续降级过滤。

## 10. 未闭合项（不在本报告结论内）

- 覆盖率未达 AGENTS.md 的 100% 门槛（最新 lcov 自有代码行覆盖约 92.77%）。
- KI-2026-11-01-06（P2，视频关键帧重复 8 次 photo pipeline）仍按用户决定挂起。
- KI-2026-11-13-02（P3 偶发并行失败）、KI-2026-11-14-08（P3 视频分段预览，延后）、
  KI-2026-11-18-01（P3 `reanalyze` 无只读查询）未关闭。
- 方案 §7 的 vNext 项（PR-5：DOCX 视觉页码、PDF bbox、XLSX 精确 cell、PPTX 原版面 Shell Handler）
  仍未实现。

## 11. 复现命令

```powershell
pwsh -NoProfile -File tools/gui-verify/Run-Staging.ps1 -StopOnly -ForceStop
pwsh -NoProfile -File tools/gui-verify/Stage.ps1 -Configuration Release `
  -GuiBin _tmp/build/gui/ki1108-01/Release/bin
pwsh -NoProfile -File tools/gui-verify/Run-Staging.ps1 -Configuration Release -SkipRoots
$stage='D:\workspace\github\personal_search\_tmp\staging\OmniRepere\Release'
. (Join-Path $stage 'staging-env.ps1')
& (Join-Path $stage 'ps.exe') $env:PS_DAEMON_CONFIG index-status
& (Join-Path $stage 'ps.exe') $env:PS_DAEMON_CONFIG benchmark 发动机 --rounds 20 --warmup 3
& (Join-Path $stage 'ps.exe') $env:PS_DAEMON_CONFIG doc-preview <indexed-path> --locator page:2 --rounds 5
```