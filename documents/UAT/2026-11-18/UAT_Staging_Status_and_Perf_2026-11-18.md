# UAT — staging 终态核对、查询基准与空闲态资源采样（2026-11-18 01:16 CST）

**性质**：对 2026-11-17 16:42 启动的 staging 实例做只读核对与采样；不重索引、不改索引、不创建窗口、不操作真实鼠标键盘。
**结论**：索引已终态（`pending=0`、`heavy=0`、`census_settled=true`），模型 6/6 READY，查询 p95 33–55 ms，90 s 窗口内四进程零重启、无新增 ERROR。**KI-2026-11-17-03 的 GUI 端到端复验仍未完成**，因此本报告不代表该问题已闭环。

## 1. 环境

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `0799906`（与 `origin/master` 齐平，工作树干净） |
| 制品 | `_tmp/staging/OmniRepere/Release/`（GUI `OmniRepere.exe` 2026-11-17 16:39，后端 2026-11-16 22:44） |
| 配置 | `_tmp/staging/OmniRepere/Release/config.toml` |
| 进程启动时刻 | 2026-11-17 16:42:05–08 CST |
| 采样窗口 | 2026-11-18 01:16:32 → 01:18:03 CST（90.4 s，8 次采样，10 s 间隔） |
| 采样脚本 | `tools/gui-verify/Monitor-Staging.ps1 -Label stage-status-20261118 -DurationSeconds 90 -FullLogScan` |
| 原始数据 | `_tmp/staging-logs/stage-status-20261118-20261118-011632/`（`monitor.csv`、`index-status.csv`、`models.csv`、`errors.csv`、`restarts.csv`、`summary.json`） |
| 查询基准原始输出 | `_tmp/uat/monitor/20261118-011553/bench-*.txt` |

## 2. 索引终态

`ps.exe config.toml index-status`（01:16 CST）：

```text
index paused=false object_docs=141155 content_docs=1293339 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=20557 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=319 parse_failures_saturated=false
extract_errors_session=0 heavy_dropped_oldest=0
generations object=45315 content=44770
scan expected_total=141294 skipped_total=144 (roots may nest)
```

| 根 | ID | 文件数 | expected | skipped | offline | 路径 |
| --- | --- | ---: | ---: | ---: | --- | --- |
| 电影 | #6 | 15516 | 15652 | 136 | no | `Z:\Library\电影\Other\zhcn` |
| OneDrive | #9 | 124906 | 124906 | 0 | no | `z:\OneDrive\` |
| scanprobe | #10 | 11 | 11 | 0 | no | `_tmp\uat\scanprobe` |
| Pictures | #11 | 687 | 695 | 8 | no | `E:\Pictures` |
| Paranormal Activity | #12 | 5 | 5 | 0 | no | `Z:\Library\电影3\Paranormal Activity (2007)` |
| music | #13 | 25 | 25 | 0 | no | `Y:\data1\complete\music` |

- 六个根 watcher 全部 `up`，无 `offline`；`parse_failures=319` 与 2026-11-16 持平，未增长。
- staging 数据目录合计 **2227.2 MB**：`engine-state/engine.redb` 126.25 MB，`content-index` 分片最大 90.24 MB，`image-vectors.bin` 65.11 MB，`vectors.bin` 65.02 MB。

## 3. 模型状态

`ps.exe config.toml models`：

```text
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

- VLM 为量化配置：`Qwen3.5-0.8B-Q4_K_M.gguf`（532.5 MB）+ `mmproj-Q8_0.gguf`（113.6 MB），与轻量化方案一致。
- OCR / CLIP / VLM 常驻策略为“工件就绪、按需装载”，空闲态不占推理内存。

## 4. 查询基准（n=20，warmup 3，Top-K 20）

| query | p50 ms | p95 ms | p99 ms | last_hits | generation |
| --- | ---: | ---: | ---: | ---: | ---: |
| `CMMI` | 31.998 | 41.952 | 44.449 | 20 | 45315 |
| `CMMI 培训` | 47.124 | 54.650 | 59.461 | 20 | 45315 |
| `摩托车 电影` | 37.904 | 43.198 | 51.426 | 19 | 45315 |
| `验收报告` | 30.846 | 33.483 | 34.514 | 20 | 45315 |

- 双词查询均为 AND 共现语义且返回非空（19–20 条），未见收紧后归零。
- 与 2026-11-16 基准（p95 32.0–46.4 ms，同规模索引）相比偏差在 +1.8 ms 至 +8.5 ms 区间，属同数量级，无回归性劣化；本轮与 11-16 数据集一致但机器负载不同，不能当严格的 A/B 结论。

## 5. 空闲态资源（90.4 s 窗口峰值）

| 进程 | PID | 峰值 Working Set | 峰值 Private | 窗口结束时 WS / Private |
| --- | ---: | ---: | ---: | --- |
| OmniRepere (GUI) | 119844 | 56.55 MB | 79.32 MB | 56.6 / 79.3 MB |
| personal-indexd | 119340 | 71.19 MB | 299.80 MB | 71.2 / 299.9 MB |
| personal-queryd | 6208 | 393.52 MB | 339.12 MB | 235.1 / 177.7 MB |
| personal-searchd | 33304 | 21.62 MB | 2.14 MB | 21.6 / 2.1 MB |

- 窗口内重启 **0** 次，四个 PID 全程不变。
- `personal-queryd` 的 393.52 MB 峰值来自紧邻窗口之前的四次查询基准（含首查装载），不是空闲态基线；空闲回落至 WS 235.1 MB / Private 177.7 MB。这与既知问题 KI-2026-11-16-07（queryd 首查 +164 MB 后不回落至原始基线）相符，本轮未修。
- 与 2026-11-16 空闲采样相比：`personal-indexd` Private 335.58 → 299.80 MB，`personal-queryd` Private 189.96 → 177.70 MB，均在正常波动范围，未出现增长趋势。

## 6. 日志扫描（全量，非仅窗口）

| 来源 | 级别 | 记录数 | 判定 |
| --- | --- | ---: | --- |
| `daemon.log` | ERROR | 1 | **历史记录**：`2026-11-16T12:11:58Z background plane exited ... exit code 0xc000013a`（`STATUS_CONTROL_C_EXIT`，控制台/进程被终止）。窗口内无新增。 |
| `indexd.log` | ERROR | 20 | `notify`：4 个 UNC 根 `ReadDirectoryChangesW ... error 64`（`ERROR_NETNAME_DELETED`），对应 KI-2026-11-14-07，历史累积，非本轮回归。 |
| `indexd.log` | WARN | 1265 | `lopdf` 字典/编码告警；`parse_failures` 保持 319 未增长。 |

- `extract_errors_session=0`，无 panic、无 OOM、无重启。

## 7. 仍未闭环（不得视为“全部做完”）

| # | 事项 | 状态 |
| --- | --- | --- |
| 1 | KI-2026-11-17-03：点击“另有 X 个文件”应原位展开全部重复，不得跳回主列表 | 代码已改（`37dd9ee`、`3056190`），**缺 GUI 端到端复验证据** |
| 2 | 多文件右键“删除其他重复 / 删除全部（包括当前文件）”实际删除动作 | 纯逻辑探针已覆盖（`duplicateactions 35296/0`），**缺 GUI 端到端复验** |
| 3 | 前端关闭联动停掉 indexd/queryd/searchd 三个后端 | 设计已实现，**未在本轮复验**（复验需关闭 staging 实例） |
| 4 | PR-5：DOCX 页级、XLSX sheet/cell 预览（KI-2026-11-13-03 XLSX 坐标丢失） | 未实现，vNext 范围 |
| 5 | KI-2026-11-16-07：queryd 首查内存抬升后不回落到基线 | 已知未修 |
| 6 | 延后项：KI-2026-11-01-06/-07/-09、KI-2026-11-13-02、KI-2026-11-14-07/-08、视频分段抽帧预览 | 按既定决策延后 |

## 8. 复现命令

```powershell
Set-Location _tmp\staging\OmniRepere\Release
.\ps.exe .\config.toml index-status
.\ps.exe .\config.toml models
.\ps.exe .\config.toml benchmark "CMMI 培训" --rounds 20 --warmup 3 --top-k 20

# repo root
powershell -NoProfile -ExecutionPolicy Bypass -File tools\gui-verify\Monitor-Staging.ps1 `
  -Label stage-status-20261118 -DurationSeconds 90 -IntervalSeconds 10 -FullLogScan
```

## 9. 收尾复验补充（2026-11-18，同日追加，不是新一轮索引）

本节只补第 7 节两处“未闭环”的最新证据；索引仍沿用 `_tmp\staging` 既有文件，未重建。

### 9.1 KI-2026-11-17-03 —— 多文件操作动词端到端（干跑）

- 构件：`apps/ps-gui-native/MainWindow.cpp` 新增仅由环境变量启用的 `dupself` 诊断钩子；
  Release 重建 0 warning，`--logic-probe --case all` 56182 通过 / 0 失败。
- 运行：`OMNIREPERE_GUI_DUPSELF=20` + `OMNIREPERE_GUI_DIAG`，日志
  `_tmp\uat\gui-diag-dupself-20261118-024719.log`。
- 关键读数：
  - `dupself.fire detail=2` —— 锚点组的 declaredTotal=2；
  - `dupself.plan detail=1099511627778` —— bit0 allowed=1、bits8.. targets=1、bit40 hasToken=1；
  - `dupself.dryrun detail=1` —— 干跑停在确认框之前，未排队任何 Recycle；
  - 无 `dupself.capture_failed`，无 `worker.groupExpansion.empty`。
- 结论：右键菜单返回的命令确实进入 census → plan 链，子菜单并非“只有菜单没有功能”；
  真实鼠标路径仍建议人工再点一次作为最终确认。

### 9.2 第 7 节第 3 项 —— GUI 退出联动停止后端

- 强杀 GUI（`Stop-Process -Force`）后 4 s 内 `personal-indexd` / `personal-queryd` /
  `personal-searchd` 全部消失（脚本输出 `OK: no daemons left after GUI exit`），
  由进程级 Job Object 兜底；随后 `staging-env.ps1` 重新拉起，GUI+3 daemon 四进程恢复正常。
- 该项在 KNOWN_ISSUES 的 KI-2026-11-05-01 已追加同日复验记录。

### 9.3 仍未闭环（不变）

- KI-2026-11-16-07（queryd 首查 +164 MB 不回落到基线）已记录、未修；
- KI-2026-11-13-03、KI-2026-11-14-07、KI-2026-11-14-08、KI-2026-11-01-06/-07/-09、
  KI-2026-11-13-02 按既定决策延后；
- Tab 切换仅有局部优化（批次计数、虚拟列表），没有独立的帧时间回归基准，因此不宣称“已量化达标”。
## 10. 文档预览方案 §5 硬约束核验（2026-11-18 实机 staging 证据）

对象：`documents/OmniRepere_RC_文档命中预览_增量实施方案_2026-11-08.md` §5。
全部读数取自当前 staging 实例（索引 generation=45318，未重建索引）。

### 10.1 约束 → 实现锚点 → 实测

| 约束 | 实现锚点 | 实测 / 结论 |
| --- | --- | --- |
| 检索主路径 p95 ≤60ms / p99 ≤100ms | `ps.exe benchmark` | `数据提取` p50 19.731 / p95 23.112 / p99 23.355；`发动机` p50 19.703 / p95 22.369 / p99 22.963。满足 |
| 文本响应 ≤8 KiB | `crates/ps-ipc/src/messages.rs:193` `MAX_PREVIEW_CHARS=8192`；engine `budget = max_chars.min(MAX_PREVIEW_CHARS)` | 实回 8192 / 8190 bytes，未越界 |
| 仅当前页 raster，640–768px，约 1 MP | `insights/PdfPageRender.h:22-24` `PdfRenderMinWidth=640` / `PdfRenderMaxWidth=768` / `PdfRenderMaxPixels=1024*1024`；GUI 请求 `PdfRenderMaxWidth` | 代码闸门完整（min/max 夹取 + 面积回缩） |
| 图像进现有 48 条 / 128 MiB LRU | `insights/PreviewCache.h:28-29` `MaxPreviewCacheEntries=48` / `MaxPreviewCacheBytes=128 MiB` | 无独立大图缓存 |
| 缓存键含对象代际 + 页/幻灯片 + 宽度 + renderer 版本 | `MainWindow.cpp:501-509` `PreviewCacheKeyFor(objectId,path,stamp,renderWidth,page,rendererVersion)` | 键字段齐全 |
| hover 不反复读整文档 | `MainWindow.cpp:2434` / `:7628`：hover 只 arm 定时器；`lib.rs::preview_reparse` 仅在 locator 为 Page/Slide/Section 时打开文件，`None` 直接回退 | 普通 hover 只走 Tier 0（segment sidecar）或索引前缀 |
| 并发最多 1 个解析 / 1 个渲染 | `lib.rs:1846` `MAX_CONCURRENT_PREVIEW_PARSES=1`；`try_begin_preview_parse()` 忙时降级 | 忙时返回 Tier 0/前缀，不阻塞连接线程 |
| 解析超时降级 | `lib.rs:1862-1864` deadline 1000–5000 ms，默认 2500 | 取消/超时都退化为终态内容，不抛 IPC 错误 |
| 输入防护 | `ContentLimits::default` `max_file_bytes=25 MiB`；`refuse_cloud_path`；`canonicalize` 双重根校验；path→objectId 一致性 | 大文件、云占位、junction 逃逸均回退 |
| 改名/更新后缓存与证据失效 | GUI `stamp = size+mtime`（`PreviewStampFor` 不 stat，UI 线程零 I/O）；engine 校验 size/mtime/`content_ver`/`parser_ver` → `Stale` | 修改或换版本即 miss/Stale，不返回旧文本 |

### 10.2 `doc-preview` 实测（CLI 走真实 daemon 路径）

| 类型 | 文件 | locator | source | n | p50 ms | p95 ms |
| --- | --- | --- | --- | --- | --- | --- |
| PDF | `Z:\OneDrive\文档\书籍\A Field Guide to GP.pdf` | none | BodyPrefix | 20 | 2.294 | 3.022 |
| PDF | 同上 | page:17 | Reparse | 10 | 769.072 | 829.836 |
| PPTX | `...\PPT模板\Eco Friendly Electric Car PowerPoint Templates.pptx` | slide:1 | Reparse | 5 | 125.593 | 148.147 |
| DOCX | `...\理赔数据结构资料\数据提取说明文档.docx` | none | BodyPrefix | 10 | 2.345 | 3.667 |

- PDF `page-17` 回 3 段共 2066 bytes；PPTX `slide-1` 回真实标题文本，证明 locator 落到正确页/张。
- Tier 0/前缀路径 2–4 ms；唯一开销较大的 Reparse 也在 deadline 内（830 ms < 2500 ms）。

### 10.3 取消与资源

- `doc-preview --locator page:17 --cancel-after-ms 100`：127.122 ms 返回 `BodyPrefix`，
  `ack="cancelled 1 preview(s)"`，`ack_ms=0.602`；同条件不取消需 830 ms。
  取消能在解析中途真正释放 worker，而不是只丢弃 UI 结果。
- 60 轮 `doc-preview`（10 轮 warmup）后 `personal-queryd` private 332 MB → 328 MB（Δ −4 MB），
  预览路径无累积泄漏。

### 10.4 本次核验仍未覆盖

- PDF 单页 raster 的渲染闸门与耗时已在 HEAD 制品上实测（`--case pdfpage` 49/49、
  `--case pdfpagepath` 5 个来源各 10 轮，p95 76–182 ms，见 §12）。
- 仍未覆盖：GUI 窗口内真实选中 PDF 命中后 `preview.pdf.render` / `preview.pdf.paint`
  的运行时日志样本。staging 的 `data/logs/gui` 为空（诊断日志默认关闭），需要人工选中一次
  或打开 GUI 诊断才能拿到；无头探针不能替代这一条证据。
- PR-5（DOCX 页级、XLSX sheet/cell、PDF 文本 bbox）按方案仍属 vNext，不在本次范围。

## 11. queryd 常驻内存归因（KI-2026-11-16-07 复核，2026-11-18 03:20–03:45 CST）

- 实例：staging generation=45318，personal-queryd PID 114488，自 2026-11-17 18:50 启动后未重启；索引 `pending=0 heavy=0 census_settled=true`。
- 方法：PowerShell 采样 `PrivateMemorySize64` 与 `WorkingSet64`，在真实 daemon 上先做一次普通查询，再按 15 s 间隔连续采样 2 分钟。

| 时刻 | Private | Working Set | 说明 |
| --- | ---: | ---: | --- |
| 空闲基线 | 174.7 MB | 228.0 MB | 无查询 |
| 首次查询 `旅游` 后 | 326.0 MB | 383.4 MB | +151.3 MB |
| +15 / +30 / +45 / +60 s | 326.0 MB | 383.4 MB | 保持 |
| +75 / +90 / +105 / +120 s | 173.9 MB | 228.4 MB | 已回落 |

- 结论：非泄漏。增量是查询侧语义 lane 首次使用时按需装载 CLIP text tower；`L2_CLIP_TEXT_IDLE_TTL=60 s` 与 `L2_CLIP_REAPER_TICK=5 s`（`crates/ps-engine/src/lib.rs:478`、`:481`，释放 `:4531`）在最后一次查询后 60–65 s 释放，实测落在 +60～+75 s 窗口。
- 原 KI 条目“空闲后不回落”的判断源于采样窗口短于 TTL；无需改代码，无需重索引。
- 预览路径对照：`doc-preview --locator page:17` 3 轮 Reparse（p50 758.031 ms / p95 1041.116 ms）前后 Private 172.6 → 169.5 MB，未持有文档映射。
- 语义 lane 健康检查：`猫` n=3、`风景 照片` n=2、`sunset beach` n=1；`适合做海报的旅游生活照` n=0 属真实无匹配，不是 lane 失效。
- 采样脚本产物：`_tmp/staging-logs/preview-gate-20261118-20261118-031920/`（60 s、6 样本；peak private queryd 172.64 MB、indexd 303.87 MB、GUI 79.38 MB、0 次重启；该窗口内 queryd 处于 TTL 释放后的空闲态）。

## 12. PDF 单页 raster：GUI 侧闸门与实测耗时（2026-11-18 03:55 CST）

- 制品：staging `OmniRepere.exe`（2026-11-18 02:46:49，2,988,544 bytes）复制为同目录临时探针
  `OmniRepereProbe-20261118.exe`，以 `--logic-probe` 运行；探针在 XAML 初始化前退出，不创建窗口、
  不连接 daemon、不触碰运行中的 4 个 staging 进程。运行后该副本已删除。
- 调用点：`apps/ps-gui-native/MainWindow.cpp:8598` 在 `PdfPageWorker` 线程调用 `RenderPdfPage`，
  结果经 `LatencyLog::Phase("preview.pdf.render")` 记账后由 `PresentPdfPage` 在 UI 线程校验
  （generation + objectId + path + page）再 paint；旧 generation 与已离开的行不入队、不渲染。
- 闸门：`--case pdfpage` → `LOGICPROBE_RESULT case=pdfpage passed=49 failed=0`。覆盖 fixture 可达、
  真实渲染 step==0、宽度 768、高度上限、stride=4、单一有界缓冲、画面非空白、第 2 页被拒（step==3）、
  预取消、缺失文件 step==1、page 1..N 边界、640/768 宽度上下限、超宽/超高/零/负/NaN/Inf 拒绝、deadline 边界。
- 耗时：`--case pdfpagepath`，page 1，768 px，warmup 2 + 10 轮。

| 来源 | 文档 | 体积 | p50 | p95 |
| --- | --- | ---: | ---: | ---: |
| 本地 fixture | `one-page.pdf` | 1 页 | 74.77 ms | 76.43 ms |
| SMB `Z:` | `A Field Guide to GP.pdf` | 3.59 MB | 75.64 ms | 90.05 ms |
| SMB `Z:` | `HMM学习最佳范例.pdf` | 0.39 MB | 90.29 ms | 104.19 ms |
| SMB `Z:` | `workshop.bayes.pdf` | 1.94 MB | 75.24 ms | 76.78 ms |
| SMB `Z:` | `费马大定理-解开一个古代数学难题的秘密.pdf` | 2.11 MB | 176.85 ms | 182.23 ms |
| 本地副本（同一 GP 字节） | `gp-field-guide.pdf` | 3.59 MB | 75.46 ms | 90.71 ms |

- 结论：单页 raster p95 ≤ 182 ms，远低于 `PdfRenderTimeoutMs = 2500`；SMB 直读与本地副本同量级，
  说明预览路径不会因网络盘退化到不可用。
- 探针陷阱（记录以免复现）：`Start-Process -ArgumentList` 的数组参数不会自动给含空格的值加引号。
  `A Field Guide to GP.pdf` 未加引号时被拆成 5 个 argv，`RenderPdfPage` 在 step 1（打开）立即失败，
  12 次尝试合计 409 ms；这不是产品缺陷——加引号后同一文件 10/10 通过。定位方式：同字节本地副本可渲染、
  无空格的 SMB 文档可渲染。
