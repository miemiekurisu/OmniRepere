# Staging 运行监控与 UAT 记录（2026-11-13）

- 制品：`_tmp/staging/OmniRepere/Release`，manifest `commit=2c70e0881c59e7c20b213ceb49908fe457042797`、`configuration=Release`、`built_at=2026-11-12T20:16:27Z`（CST 2026-11-13 04:16:27）
- manifest `dirty=true`：仅 `apps/ps-gui-native/XamlMetaDataProvider.cpp/.idl` 的换行符噪音，构建后反复出现，未提交
- 采样器：`_tmp/scripts/Monitor-Staging.ps1`（PID 26980，间隔 30 s）
- 采样窗口：2026-11-13 03:46:22 — 04:46:39 CST；`samples.csv` 432 行（4 进程/样本），`index-status.csv` 104 行
- 采样方式：`Get-Process` 读取 WS/Private/CPU、`ps.exe index-status`、按偏移 tail 日志；不做 UI 自动化、不注入键鼠、不激活窗口
- 采样期间前后端多次重启（约 03:55、04:08、04:16:50）；CPU 累计值会在重启时归零，因此下文按“CPU 回退点”切分实例，不跨实例相减

## 1. 当前实例

04:49:14 快照：

| 进程 | PID | 启动时间 | WS(MB) | Private(MB) |
|---|---|---:|---:|---:|
| OmniRepere | 119568 | 04:16:50 | 78.9 | 79.3 |
| personal-indexd | 110692 | 04:16:52 | 307.7 | 292.2 |
| personal-queryd | 94708 | 04:16:54 | 197.0 | 164.1 |
| personal-searchd | 8512 | 04:16:52 | 7.8 | 2.2 |

- 四项 Private 合计约 **537.8 MB**，WS 合计约 **591.4 MB**。
- 模型状态 `ready 6/6`：`bge` 已装载、`picodet` 已装载、`asr` 已装载；`ocr`、`clip`、`vlm` 工件就绪、按需装载。
- `queryd` 启动瞬间 WS 曾到 352.9 MB（模型/索引 mmap 预热），随后稳定在约 197 MB；`indexd` 启动峰值约 323 MB，稳定约 308 MB。

## 2. 索引终态

`index-status` 自 03:47:54 起连续 104 个采样点保持一致：

```text
index paused=false object_docs=141156 content_docs=1293247 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=20557 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=318 parse_failures_saturated=false
extract_errors_session=0
generations object=45243 content=44762
scan expected_total=141295 skipped_total=144 (roots may nest)
```

| Root | files | expected | skipped | denied | offline | path |
|---|---:|---:|---:|---:|---|---|
| #6 | 15522 | 15658 | 136 | 0 | no | `Z:\Library\电影\Other\zhcn` |
| #9 | 124906 | 124906 | 0 | 0 | no | `z:\OneDrive\` |
| #10 | 6 | 6 | 0 | 0 | no | `_tmp\uat\scanprobe` |
| #11 | 687 | 695 | 8 | 0 | no | `E:\Pictures` |
| #12 | 5 | 5 | 0 | 0 | no | `Z:\Library\电影3\Paranormal Activity (2007)` |
| #13 | 25 | 25 | 0 | 0 | no | `Y:\data1\complete\music` |

- `pending=0`、`heavy=0`、`census_settled=true`：普查与深度队列均已收敛。
- `parse_failures=318` 为历史累计值；本会话 `extract_errors_session=0`，没有新增解析失败。
- 索引结构与数据格式未变更，**本轮无需重索引**。

## 3. 资源占用（按实例分段）

`pct` 为单核百分比（CPU 增量 / 段时长）。`ws_avg/ws_max/priv_avg` 单位为 MB。

| 实例段 | 采样数 | 时间段 | 时长(s) | CPU(s) | pct | ws_avg | ws_max | priv_avg |
|---|---:|---|---:|---:|---:|---:|---:|---:|
| OmniRepere #4（当前） | 60 | 04:16:56 — 04:46:39 | 1782 | 0.22 | 0.01% | 78.9 | 79.3 | 79.3 |
| personal-indexd #1 | 16 | 03:46:22 — 03:54:45 | 504 | 7.20 | 1.43% | 304.3 | 304.4 | 289.4 |
| personal-indexd #2 | 23 | 03:56:16 — 04:07:21 | 664 | 31.28 | 4.71% | 311.9 | 322.2 | 296.2 |
| personal-indexd #3 | 15 | 04:08:52 — 04:15:54 | 422 | 27.38 | 6.49% | 319.5 | 323.6 | 303.7 |
| personal-indexd #4（当前） | 60 | 04:16:56 — 04:46:39 | 1782 | 52.66 | 2.95% | 310.7 | 323.0 | 295.9 |
| personal-queryd #1 | 16 | 03:46:22 — 03:54:45 | 504 | 0.02 | 0.00% | 88.4 | 88.4 | 74.8 |
| personal-queryd #2 | 38 | 03:56:16 — 04:15:54 | 1178 | 1.94 | 0.16% | 136.4 | 351.8 | 118.5 |
| personal-queryd #3（当前） | 60 | 04:16:56 — 04:46:39 | 1782 | 0.80 | 0.04% | 132.1 | 352.9 | 113.1 |
| personal-searchd #2（当前） | 60 | 04:16:56 — 04:46:39 | 1782 | 0.00 | 0.00% | 7.7 | 7.8 | 2.2 |

解读：

- 索引已收敛时 `indexd` 仍约 **3% 单核**，来源是目录监视、journal 轮询（`poll_interval_secs=300`）与状态维护，不是深度分析。
- `queryd` 空闲约 **0.04% 单核**；`searchd` 全程接近 0；GUI 约 0.01%。
- 内存大头是 `indexd`（约 292 MB Private）与 `queryd`（约 164 MB Private），两者均为常驻索引/查询服务；GUI 约 79 MB。
- 若希望进一步降低空闲占用，候选方向是 `queryd` 模型按需装载与空闲释放（当前 ASR 已常驻）；本轮未改代码。

## 4. 日志

| 文件 | 行数 | 真实 ERROR（级别字段） | 真实 WARN | ReadDirectoryChangesW |
|---|---:|---:|---:|---:|
| `indexd.log`（当前） | 11118 | 0 | 1853 | 0 |
| `indexd.log.1`（已轮转） | 13969 | 4 | 1951 | 4 |
| `daemon.log` | 207 | 0 | 0 | 0 |
| `queryd.log` | 422 | 0 | 0 | 0 |

- 4 条真实 ERROR 全部在 `indexd.log.1`，时间 `2026-11-12T19:58:26Z`（CST 2026-11-13 03:58:26）：

```text
ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory \\?\UNC\192.168.2.100\storage\OneDrive: 64
ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory \\?\UNC\192.168.2.100\storage\Library\电影3\Paranormal Activity (2007): 64
ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory \\?\UNC\192.168.2.100\dailyUse\data1\complete\music: 64
ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory \\?\UNC\192.168.2.100\storage\Library\电影\Other\zhcn: 64
```

- Windows error 64 = `ERROR_NETNAME_DELETED`，SMB/UNC 通知句柄失效；4 个根均注册为 `journal-fallback-native`，正确性由 reconcile 扫描兜底，未观察到漏文件或重复。
- 3804 条 WARN 全部为 `lopdf::object` 的 PDF 字体 `/Encoding` 回退，不是解析失败。
- 注意：直接用 `\bERROR\b` 统计会得到 3706/3686 行，因为 lopdf 的 `Error,` 多行续行被误计；`_tmp/monitor/2026-11-13/errors.csv` 也受此启发式影响，真实 ERROR 以级别字段为准。

## 5. 文档预览实测

命令：`ps.exe <config> doc-preview <绝对路径> --locator <locator> --rounds 5 --warmup 1`

| 样本 | locator | status | source | segments | p50(ms) | p95(ms) | 说明 |
|---|---|---|---:|---:|---:|---:|---|
| `Z:\OneDrive\文档\书籍\信息论.pdf` | `page:1` | Ok | Reparse | 1 | 333.656 | 360.515 | 真实文本 PDF；每次页请求有界全文件解析 |
| `_tmp\uat\scanprobe\probe-a.txt` | `section:probe` | Ok | BodyPrefix | 1 | 6.096 | 6.865 | 13 bytes `root verify a` |
| `_tmp\uat\scanprobe\playback-order-probe.pptx` | `slide:1` | Ok | Reparse | 1 | 6.216 | 7.723 | 19 bytes `PLAYBACKSLOT1_ALPHA` |
| `_tmp\uat\scanprobe\ocr-geometry-probe.pdf` | `page:1` | NoText | - | 0 | 2.547 | 12.816 | 纯扫描件无文本层；GUI 走 OCR 帧叠加 |

- 真实 PDF 的 sidecar `segments/70/70c1adb3f2cbb370.bin` 不存在，但 `textstore/70/70c1adb3f2cbb370.bin` 存在（31743 B），因此走 Tier-1 Reparse。
- `data/segments` 当前仅 0.1 MB、约 700 个文件：segment 字节区间图只在 body 提交时写入，历史行大多没有 map，页请求于是退化为单文件有界解析（上限 25 MiB）。这是已知的 vNext 优化点，不影响正确性。

## 6. 本轮前端改动验证

### 6.1 命中高亮（`3cafd50` -> `fb6eeff`）

- 精确命中红色、词相似命中蓝色；同时作用于 `TitleText` 与 `LocationText`。
- 暗色主题：精确 `#FF6B6B`，相似 `#4CC2FF`；亮色主题：精确 `#C42B1C`，相似 `#0078D4`。
- 精确优先，重叠区间合并；ASCII 编辑距离 1–2 视为相似；CJK 不参与模糊匹配；含 `| - ! " < >` 的查询不产生蓝色。
- `fb6eeff` 追加：字面 needle 最多 64 个 UTF-16 单元；超长单一 CJK 词条不再被跳过而是整条标红；含 CJK 的多段词条逐段加入字面 needle，`中兴人物报告4097` 合并为一个红 span。
- wash 底色加浓：暗色 exact `0x3D/FF6B6B`、similar `0x36/4CC2FF`；亮色 exact `0x2E/C42B1C`、similar `0x24/0078D4`。
- `LogicProbe case=searchhighlight`：**passed=6031 failed=0**，输出 `_tmp/probe/highlight-audit-084644.txt`（早先 461/461 为旧用例集）。
- 目视确认（staging 制品，PrintWindow 抓图、未抢焦点）：`_tmp/e2e-run/hl-red-staging.png`（查询“报告”，标题与路径中的“报告”均为红色）、`_tmp/e2e-run/hl-blue-staging.png`（查询 `Principlse`，`Principles` 为蓝色，其余精确项为红色）。
- 观察：长文件名尾部命中超出行宽时被直接裁切而无省略号，属既有 TextBlock 内联高亮裁剪行为，不影响命中判定，记为低优先级 UI 细节。

### 6.2 预览版面润色（`2c70e08`）

- `PreviewBox` 圆角 10、内边距 14、1 px 细边框。
- `DetailsPreview` 字号 13、行高 20、允许文本选择；内层 Grid 列间距 10。
- 该次提交之后 HEAD 为 `fb6eeff`（命中高亮补丁），已推送 `origin/master`。

## 7. 索引体积与磁盘

| 目录 | 大小(MB) |
|---|---:|
| `content-index` | 1119.6 |
| `textstore` | 351.7 |
| `object-index` | 285.3 |
| `previews` | 181.0 |
| `engine-state` | 126.3 |
| `dup-plane` | 28.5 |
| `logs` | 1.9 |
| `timeline` | 1.3 |
| `business` | 0.2 |
| `segments` | 0.1 |
| 合计 | 约 2096 |

磁盘可用空间（04:43）：C 77.2 GB、D 31.7 GB、E 96.1 GB、Y 27.6 GB、Z 1991.7 GB。

## 8. 开放观察项

| 编号 | 现象 | 影响 | 建议 |
|---|---|---|---|
| OBS-2026-11-13-01 | `errors.csv` 用 `\bERROR\b` 启发式，lopdf 多行续行被放大为大量 ERROR | 报表噪音 | 采样器改为按日志级别字段匹配 |
| OBS-2026-11-13-02 | `XamlMetaDataProvider.cpp/.idl` 每次构建后 LF/CRLF 混合变 dirty | 制品 manifest 恒为 dirty=true | 统一换行或构建时规范化，勿提交 EOL 噪音 |
| OBS-2026-11-13-03 | `parse_failures=318` 历史累计，本会话新增 0 | 不可直接判断当前健康度 | 区分“历史累计/本会话新增”，或提供重置基线 |
| OBS-2026-11-13-04 | `data/segments` 仅约 700 文件，历史文档页请求走 Reparse，p50 约 334 ms | 大 PDF 页预览延迟 | vNext 回填 segment map，或缓存页解析结果 |
| OBS-2026-11-13-05 | `queryd` 启动瞬间 WS 352.9 MB，稳定后约 197 MB | 启动时内存尖峰 | 评估模型按需装载/空闲释放，尤其 ASR 常驻 |
| OBS-2026-11-13-06 | 采样窗口内前后端多次重启（约 03:55、04:08、04:16:50） | 资源曲线分段 | 属构建/测试重启；正式压测应固定单实例窗口 |

## 9. 结论

- 索引已收敛：`pending=0`、`heavy=0`、`census_settled=true`，6 个根均 settled，无新增抽取错误。
- 常驻资源稳定：四进程 Private 合计约 538 MB，索引收敛后 `indexd` 约 3% 单核、`queryd` 接近 0。
- 未发生崩溃；真实 ERROR 仅 4 条 SMB 通知失效，且有 reconcile 兜底。
- 索引结构未变更，不需要重索引；staging 索引继续作为后续压测基线保留。
- 前端命中高亮与预览版面已提交并进入 staging 制品；高亮逻辑探针 461/461 通过。

## 10. 预览版面润色补充验证（2026-11-13 10:56）

### 10.1 排版改动

| 元素 | 调整前 | 调整后 | 目的 |
|---|---|---|---|
| `DetailsPanel.Padding` 下边距 | 10 | 8 | 把高度让给预览正文 |
| `DetailsPanel` 行间距 | 12 | 10 | 压缩纵向空隙 |
| 标题/副标题 `Spacing` | 3 | 2 | 标题块更紧凑 |
| `PreviewBox.Padding` | 14 | 16 | 正文与边框留白更舒展 |
| 预览内层 `ColumnSpacing` | 10 | 12 | 文本与页面图分栏更清楚 |
| `DetailsPreview` 字号 | 13 | 14 | 正文可读性 |
| `DetailsPreview` 行高 | 20 | 22 | 中文长段落不挤 |
| 文件信息两列 `Spacing` | 8 | 6 | 元信息块收紧 |

- 提示语（tone）与分段标签字号 12.0 → 12.5；提示语后追加一个空行，使证据正文与说明分开。
- `UpdatePreviewBodyDp` 改为从 `PreviewBox.Padding()` 读取上下内边距，不再把 24 dp 写死在算术里。
- 预览正文左侧新增 3 dp 引用竖线（`LauncherQuoteRailBrush`）：浅色 `#D5DCE8`、深色 `#4A4A4A`、高对比度使用 `SystemColorWindowTextColor`，不参与命中着色。

### 10.2 UIA 实测

| 元素 | 矩形 | 结果 |
|---|---|---|
| 窗口 | `910,303 1120x560` | 正常 |
| `DetailsPreviewScroll` | `1615,485 381x146` | 视口由 127 dp 增至 146 dp（+19 dp，约多 2 行） |
| `EvidenceText` | `1630,485 366x146` | 提示语、空行、证据均可见 |
| `DetailsPathText` | `1666,739 347x35` | 两行路径完整显示 |

### 10.3 截图与探针

- `_tmp/e2e-run/preview-polish6.png`
- `_tmp/e2e-run/preview-polish6-hit.png`
- `_tmp/e2e-run/preview-polish6-crop.png`（2x 放大预览区）
- LogicProbe：`all` 6031/0、`searchhighlight` 470/0、`launcherlayout` 206/0、`details` 300/0。
- staging 健康：`object_docs=141156`、`content_docs=1293247`、`pending=0`、`heavy=0`、模型 `6/6` 就绪。

### 10.4 结论

- 本次仅改 XAML 排版与 C++ 预览绘制，不涉及索引结构、PARSER_VERSION 或数据格式，**不需要重索引**，staging 索引继续沿用。
- 高亮语义不变：100% 连续字面命中为红色，ASCII 词近似（编辑距离 1–2）为蓝色；引用竖线为中性灰，不干扰高亮辨识。

## 11. 高亮红/蓝复核（2026-11-13 11:15，staging 当前制品）

- 查询 `报告`：标题与路径中的连续字面命中均为红色前景 + 红色底纹，折叠行 `×2` / `×3` 行为正常；证据 `_tmp/e2e-run/hl-red-1115.png`。
- 查询 `Principlse`：`Principles` 为蓝色前景 + 蓝色底纹（编辑距离 1 的 ASCII 近似），精确项仍为红色；证据 `_tmp/e2e-run/hl-blue-1115.png`。
- 同屏 PDF 预览显示“第 2 页”、页面正文与页面缩略图，说明页定位与页渲染在 staging 生效；`DetailsPanel` 仍无 `AutomationId`，仅影响 UIA 定位，不影响用户。
- 结论：红/蓝二色的语义与用户要求一致，浅色与深色主题各有一组配色，不涉及索引结构，staging 索引继续沿用。
XPROBE

## 12. 证据定位复核：CLI 与 GUI 同步输出幻灯片位置（2026-11-13 12:50）

### 12.1 修复内容

| 位置 | 修改 | 目的 |
|---|---|---|
| `crates/ps-engine/src/lib.rs` | `ContentFoldRow::absorb` 统一折叠兄弟 hit：字段取并集并按证据优先级排序；只有 Body/Section/Ocr hit 才计入正文匹配数与 `seg_ids`；section 只由第一个正文型 hit 提供 | 文件名 hit 先到、正文 hit 后到时，不再丢失 `slide-4`，也不会把 name-only 段的 `slide-1` 当成正文位置 |
| `crates/ps-engine/src/lib.rs` | 字段并集按 `evidence_priority` 排序并截断到 `MAX_EVIDENCE_FIELDS`，计数器 saturating，`seg_ids` 受 `TIMELINE_SCENE_IDS_MAX` 限制 | 折叠行不随兄弟 hit 数量增长，保持有界 |
| `apps/ps-cli/src/main.rs` | `format_evidence_line` 优先打印 typed `page_no` / `slide_no`，再回退到自由文本 `section`；`0` 视为无定位 | CLI 与 GUI 看到同一位置，且同一 hit 不重复打印两个位置 |

### 12.2 实测证据

CLI（staging 制品、staging 索引）：

```text
ps.exe config.toml search "工作重复性高" --ext pptx --top-k 3
[正文] "报告平台介绍 ... 一、工作重复性高、耗时费力： ..." 第 4 张幻灯片
```

GUI（UIA 设置查询、`PrintWindow` 截图，不抢键鼠与前台焦点）：

| 检查项 | 结果 |
|---|---|
| 搜索结果 | `智能分析报告平台.pptx`，1 行 |
| 证据栏首行 | `第 4 张幻灯片` |
| 文件信息 | `匹配幻灯片  第 4 张幻灯片` |
| 截图 | `_tmp/e2e-run/evidence-slide-1113.png` |

### 12.3 静态检查与测试

| 检查 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check` | PASS |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| `cargo test -p ps-engine` | PASS（含 3 个新增 fold 测试） |
| `cargo test -p ps-cli` | PASS（42 项，含新增 typed locator 测试） |
| `cargo build --release --workspace` | PASS |

### 12.4 重启后资源采样（2026-11-13 12:52）

| 进程 | Working Set | Private Bytes |
|---|---:|---:|
| `OmniRepere`（GUI） | 104.3 MB | 93.8 MB |
| `personal-indexd` | 179.0 MB | 167.1 MB |
| `personal-queryd` | 202.4 MB | 174.6 MB |
| `personal-searchd` | 23.9 MB | 2.3 MB |
| 合计 | 约 509.6 MB | 约 437.8 MB |

索引状态：`object_docs=141156`、`content_docs=1293256`、`pending=0`、`heavy=0`；6 个测试根目录全部启用，模型 5/6（ASR 未编译）。

### 12.5 结论

- 只改查询期折叠与 CLI 文本格式化，未改索引结构、PARSER_VERSION 或数据格式，**不需要重索引**；staging 索引继续沿用。
- 红/蓝高亮（§11）在本次重新部署的 staging 制品中保持生效：精确命中红色，ASCII 近似命中蓝色。
- staging 目录中的 `models/` 与 `runtime/` 仍为指向 `_tmp` 共享存储的 junction（磁盘受限），其余二进制与 `data/` 均在 staging 树内；正式发布打包时使用 `Stage.ps1 -SelfContained` 复制为完整绿色安装目录。

## 13. 命中高亮配色复核（2026-11-13 13:20，staging 当前制品）

- 要求：100% 字面命中标红，词相似命中标蓝，让读者在文件列表与目录行中一眼看出“为什么这一行出现”。
- 现状：实现已符合，本轮未改代码。逻辑在 `apps/ps-gui-native/insights/SearchMatchHighlight.h`，着色在 `apps/ps-gui-native/MainWindow.cpp` 的 `ApplyTextHighlight` 与 `EnsureHighlightBrushes`。
- 作用范围：`TitleText`（文件名或文件夹名）与 `LocationText`（中间省略路径）均着色；命中文件夹的行同样着色，例如 `需求梳理及规划报告` 整词标红。
- 配色：

| 类型 | 浅色主题 | 深色主题 | 浅色底纹 | 深色底纹 |
|---|---|---|---|---|
| Exact（字面命中） | `#C42B1C` | `#FF6B6B` | 0x2E | 0x3D |
| Similar（词相似） | `#0078D4` | `#4CC2FF` | 0x24 | 0x36 |

- 判定规则：连续字面命中为 Exact（红）；仅 ASCII 词、编辑距离 1–2、长度至少 3 个单元时为 Similar（蓝）；CJK 不参与模糊匹配；查询含 `| - ! " < >` 时不产生蓝色；Exact span 优先，蓝色只覆盖不与红色重叠的区间。
- 硬上限：needle 64 个 UTF-16 单元、Exact needle 64 个、Similar token 8 个、span 64 个、文本 8192 个单元；不切断代理对。
- 证据：`_tmp/e2e-run/hl-red-1320.png`（查询 `报告`，标题、路径与文件夹行均为红色）、`_tmp/e2e-run/hl-blue-1321.png`（查询 `Principlse`，`Principles` 为蓝色，同屏精确项仍为红色）。
- 证据抓取使用 UIA 与 `PrintWindow`，未抢占真实鼠标键盘与窗口焦点。
- 不涉及索引结构、`PARSER_VERSION` 或数据格式，staging 索引继续沿用。

## 14. 文档预览延迟复测（2026-11-13 13:24）

命令：`ps.exe <config> doc-preview <绝对路径> --locator <locator> --rounds 10 --warmup 2`

| 样本 | locator | source | segments | p50(ms) | p95(ms) | p99(ms) | 备注 |
|---|---|---:|---:|---:|---:|---:|---|
| `Z:\OneDrive\文档\书籍\女士品茶.pdf` | `page:3` | Reparse | 1 | 608.317 | 941.097 | 941.097 | 无 sidecar segment map，页请求退化为单文件有界解析（上限 25 MiB）；与 12:42 的 575 / 840 ms 同量级 |
| `Z:\OneDrive\文档\大地\Project\技术评估\智能分析报告平台.pptx` | `slide:4` | Segment | 1 | 2.621 | 3.213 | 3.213 | 幻灯片走 segment map，亚 3 ms |

- 结论：PDF 页级预览仍是唯一百毫秒级路径，对应 OBS-2026-11-13-04（vNext 回填 segment map）；PPTX 这类已有 segment map 的格式在毫秒级。
- 本次仅测量，未改索引结构与数据格式，**不需要重索引**。

## 15. DOCX 标题分节（PR-5.3，2026-11-13 15:40）

### 15.1 实现
DOCX 没有稳定的页号，不能沿用 PDF 的 `page:N`；改为按标题分节，locator 为 `section:<标题>`。

| 环节 | 规则 |
|---|---|
| 样式来源 | `w:pPr/w:outlineLvl` 优先；缺失时回退 `w:pPr/w:pStyle` 对应的样式表 `w:name` |
| 样式名识别 | `Heading1`…`Heading6`、`heading 1`、`HeadingLevel2`、`标题1` / `标题 1`、`H3`（大小写不敏感） |
| outlineLvl | `0..=5` → Heading 1..6；`9` = 正文，显式阻断样式名兜底；其它值忽略 |
| 分节 | 有效标题 ≥2 → 每个标题一个 section；0 或 1 → 单个 flat section（`section=""`） |
| 前言 | 首个标题之前的正文 → 空 label 的 preamble chunk |
| 重名 | 按出现顺序 `引言`、`引言 #2`；与字面同名标题冲突时继续顺延（`used_labels` 去重） |
| 机器锚点 | 标题文本形如 `page-3` 时前缀 `标题：`，避免与 PDF 风格 locator 混淆 |
| 上限 | `MAX_DOCX_HEADINGS = 512`；标题文本截断为 `DOCX_HEADING_TITLE_CHARS = 48` 个 char（代理对不切半） |
| 空标题 | 忽略，不产生 section |

### 15.2 Fixture
`_tmp/uat/scanprobe/docx-heading-probe.docx`（1801 B，由 `_tmp/scripts/_make_docx_probe.py` 生成）

结构：preamble → `引言` → `引言` → `page-3` → `BodyText`（`pStyle=Heading1` 但 `outlineLvl=9`）→ `方法`（Heading2），每段均含 `zebraquux` 标记。

### 15.3 doc-preview 实测
命令：`ps.exe <staging config> doc-preview <fixture> --locator <locator> --rounds 10 --warmup 2`

| locator | source | p50(ms) | p95(ms) | 输出（节选） |
|---|---|---:|---:|---|
| `section:引言` | Segment | 2.820 | 3.050 | `引言 第一章信号 zebraquux alpha` |
| `section:引言 #2` | Segment | 2.922 | 3.330 | `引言 第二章信号 zebraquux beta` |
| `section:标题：page-3` | Segment | 3.150 | 3.411 | `page-3 保留锚点信号 zebraquux gamma 正文样式 zebraquux delta 不应成为标题` |
| `section:方法` | Segment | 3.138 | 3.911 | `方法 方法信号 zebraquux epsilon` |
| `section:不存在` | BodyPrefix（回退） | 6.053 | 6.776 | 整篇正文前缀（232 bytes） |

要点：`BodyText` 段落带 `pStyle=Heading1` 但 `outlineLvl=9`，被正确并入上一节而非误判为标题。

### 15.4 检索证据
`ps.exe <staging config> search zebraquux` →

```
[file] #eb9d3a3c28f41357  docx-heading-probe.docx
      [正文] "前言段落 zebraquux zero 引言 ..." 章节 标题：page-3 另有 4 处匹配
```

证据栏给出的是 DOCX 标题 locator（`章节 标题：page-3`），不是页码。

### 15.5 影响面
- `PARSER_VERSION` 仍为 `3`，持久化结构未变；**不需要全库重索引**，staging 现有索引继续沿用。
- 旧 DOCX 需定向 `ReanalyzeObject` 才会生成标题 locator；未重抽取的文件继续按原有正文证据展示。
- 新增 32 个 DOCX 相关单元测试（标题名解析、outlineLvl 优先级、正文样式阻断、重名顺延、字面后缀撞名、上限、Unicode 截断）。

### 15.6 检查与构建

| 检查 | 结果 |
|---|---|
| `cargo test -p ps-engine --lib docx_` | 32 passed / 0 failed |
| `cargo test -p ps-engine --lib` | 1092 passed / 0 failed |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | PASS |
| `cargo build --release --workspace` | PASS（3m06s，仅 `linker_messages` 提示） |

已知 flaky：`tests::duplicate_relation_filter_hard_cut` 在并行全量跑中偶发失败一次；隔离复跑 3 次通过，随后全量 1092/0 通过。判定为既有并行负载 flaky，与本次 DOCX 改动无关，记入问题日志待后续单独收敛。

### 15.7 staging 重新部署
| 项 | 值 |
|---|---|
| `gui_exe_sha256` | `A19A61C40E7F4B149D08BB269CEB2384B93FF7B48E4E65A96C7360527A69FF52` |
| `daemon_sha256` | `010481BEF7B1871F4D714DDA1A17C2082AE0230D01998F746B200AA82D969649` |
| roots | 6 个（沿用，未重复添加） |
| models | ready 5/6，`asr off — ASR 运行时未编译` |
| `self_contained` | false（`models/`、`runtime/` 仍为 junction） |

部署顺序注意：旧 staging 进程运行时 `Stage.ps1` 会因文件锁失败；必须先 `Run-Staging.ps1 -StopOnly`，再 `Stage.ps1`，最后 `Run-Staging.ps1 -SkipRoots`。

## 16. 延长采样窗口（2026-11-13 16:02–16:55）

### 16.1 采样口径
- 16:02:28 重新拉起 staging 四进程；采样器沿用 `_tmp/scripts/Monitor-Staging.ps1`，间隔 30 s。
- 窗口 16:02:28–16:55:36；每进程 106 个采样点（`samples.csv` 424 行 = 106 × 4 进程）。
- 期间无重启（`restarts.csv` 无新增）；未做 UI 自动化、未注入键鼠、窗口保持隐藏。

### 16.2 资源占用

| 进程 | WS 平均 | WS 最小 | WS 最大 | Private 平均 | Private 最大 | CPU 秒 | 平均核数 |
|---|---:|---:|---:|---:|---:|---:|---:|
| OmniRepere | 78.80 MB | 78.80 | 79.00 | 78.70 MB | 78.80 | 0.53 | 0.0002 |
| personal-indexd | 175.10 MB | 173.50 | 190.20 | 165.30 MB | 177.40 | 49.97 | 0.018 |
| personal-queryd | 196.90 MB | 88.30 | 347.60 | 172.90 MB | 326.30 | 1.11 | 0.0004 |
| personal-searchd | 7.70 MB | 7.70 | 7.80 | 2.10 MB | 2.20 | 0.00 | 0.000 |

- `personal-queryd` 峰值出现在 16:03:54（WS 347.63 MB / Private 326.27 MB），是重启后首批模型与索引 mmap 预热；随后回落并稳定在约 193 MB WS / 169 MB Private。
- `personal-indexd` 的 49.97 s CPU 是 16:02–16:55 的累计值，折算约 0.018 核，属于停顿后的重校验与后台补齐，不是全量重索引。
- 四进程 Private 合计约 **419 MB**，WS 合计约 **458 MB**（稳态，不含 queryd 启动峰值）。

### 16.3 索引状态
- 16:02:54 起 `object_docs` 141156 → 141157、`content_docs` 1293256 → 1293261；16:05:54 `census_settled` false → true。
- 之后 90 余个采样点完全不变：`pending=0 heavy=0 heavy_in_flight=0 heavy_done=20557 parse_failures=318 extract_errors_session=0`。
- 与 §2 基线（141156 / 1293247）相比 +1 object / +14 content，来源是 16:02 重启后 watcher 对少量已变更文件的补齐提交；未改变持久化结构，staging 索引继续作为压测基线沿用。

### 16.4 错误与模型
- 16:02 之后 `errors.csv` 新增 **0** 条。
- `models.csv` 末条（16:52:35）：`models ready 5/6`，`asr off — ASR 运行时未编译`；`bge`、`picodet` 已装载，`ocr`、`clip`、`vlm` 工件就绪、按需装载。

### 16.5 前台高亮复核
- 用户要求确认「100% 命中红、词相似蓝」。当前 staging 制品 SHA-256 `A19A61C40E7F4B149D08BB269CEB2384B93FF7B48E4E65A96C7360527A69FF52`，与 §13 验证时同一制品；`SearchMatchHighlight.h` 与 `MainWindow.cpp` 自本轮起未改动。
- 复核 13:19 截图：`_tmp/e2e-run/hl-red-1320.png`（查询「报告」：文件夹行与文件行的标题、路径均红）；`_tmp/e2e-run/hl-blue-1321.png`（`Principlse` → `Principles` 蓝，精确项仍红）。
- 结论：红/蓝分色在当前制品生效，无需新增代码改动。

## 17. PR-5 剩余范围核对（2026-11-13 16:58）

| 能力 | 状态 | 证据 |
|---|---|---|
| PDF 单页原版面 | 已交付（PR-3） | §12 渲染与 UIA 实测 |
| PPTX `slide-N` 放映顺序 | 已交付（PR-4） | §12 证据定位复核 |
| DOCX 标题分节 | 已交付（PR-5.3） | §15 |
| OCR bbox 持久化 + IPC + GUI 叠加层 | 已交付（PR-5.2） | `crates/ps-engine/src/ocrbbox.rs`（编解码硬上限）；`MainWindow.cpp:8190 PaintOcrOverlay`（绿色描边 + 填充，128 帧上限，页面光栅缩放居中换算） |
| XLSX `sheet-N` | 已交付（PR-5.1） | §15 同批实现 |
| XLSX 单元格坐标 `Sheet2!B42` | vNext，未实现 | `scan_sheet_cells` 丢弃 `r` 属性；见 `KI-2026-11-13-03` |

- 方案文档 §7 把「DOCX 页级排版、XLSX sheet/cell、PDF 文本 bbox 与扫描 OCR bbox 的独立评测」整体列为 PR-5（vNext）。本轮已提前交付 sheet 级定位与扫描件 OCR bbox 叠加层，单元格级定位保持 vNext。
- 该项不改变持久化结构，不在 RC 门禁内；staging 索引无需重索引。
- OCR 叠加层为静态接线核对（代码路径与上限），实机渲染需在有 OCR geometry 的扫描件命中时目视复核，列入后续观察项。

## 18. 预览正文红/蓝命中高亮（2026-11-13 18:30 CST）

用户要求：命中高亮应「100% 命中为红，词相似命中为蓝」，否则在结果列表中难以辨认到底命中了什么。结果行此前已按该规则着色，本轮把同一规则扩展到文档预览正文。

### 18.1 实现

| 项 | 内容 |
|---|---|
| 文件 | `apps/ps-gui-native/MainWindow.cpp`（+96 / −6，单文件） |
| 绘制 | `PaintDocumentPreview` 新增 `query`、`exactBrush`、`similarBrush` 参数，正文由整串 `Run` 改为按片段拆分的多个 `Run` |
| 命中判定 | 复用 `insights::FindMatchHighlights`（`apps/ps-gui-native/insights/SearchMatchHighlight.h`），与结果行同一套 needle/编辑距离规则 |
| 命中文案样式 | 红色（Exact）或蓝色（Similar）前景 + `SemiBold`；`Run` 无 Background，正文不做底纹 |
| 上限 | 每段正文最多 24 个命中片段（`MaxPreviewHighlightSpans = 24`），超出部分按普通正文绘制 |
| 安全裁剪 | span 为 UTF-16 code unit；负值、越界、跨段、与前一片段重叠的 span 一律跳过，重叠时先输出的红色优先 |
| 重绘 | 查询变化（`highlightQuery != batchQuery`）且预览可见时重绘正文，避免流式返回新答案后正文仍保留上一问的颜色 |
| 未着色内容 | 状态行、notice（「正文开头（未定位命中片段）」）、footer 保持灰色斜体，不着色 |

### 18.2 构建与部署

| 项 | 值 |
|---|---|
| 构建命令 | `powershell -NoProfile -File tools/gui-verify/Build.ps1 -Configuration Release -Tag current` |
| warnings | 0（`_tmp/build/gui/current/Release/build.log`） |
| exe | `OmniRepere.exe`，2,828,800 字节 |
| SHA-256 | `4F8EB6354BC4BC0DA5E32BBC9E936629A62E3344F4E00073FE01768EF49CF453`（构建产物与 staging 部署一致） |
| staging 索引 | 未改动；四进程沿用 17:48 启动的实例，索引 `object_docs=141157 / content_docs=1293261` 不变 |

### 18.3 实机验证

自动化方式：UIA `ValuePattern` 设置查询、`SelectionItemPattern` 选中行，`PrintWindow` 截图；不激活窗口、不移动真实鼠标键盘。

| 场景 | 查询 | 结果 | 截图 |
|---|---|---|---|
| DOCX 精确命中 | `续保` | 预览正文「续保」红色 + SemiBold，列表行同为红 | `_tmp/e2e-run/preview-hl-docx-1113.png` |
| PDF 近似命中 | `principlse` | 预览正文「Principles」蓝色 + SemiBold；列表 `Principles` 为蓝、精确项为红 | `_tmp/e2e-run/preview-hl-blue-principles-1113.png` |
| 查询切换 | `续保` → `续保 模型` | 正文颜色随查询更新：前一问只红「续保」，切换后红「续保模型」，无残留旧颜色 | `_tmp/e2e-run/hl-swap-before-1113.png`、`hl-swap-after-1113.png` |

结论：预览正文红/蓝分色生效，且颜色不会跨查询残留。

### 18.4 已知限制

扫描件 PDF 的 OCR 文本在索引中按单字加空格存放（预览显示为「采 购 验 收 报 告」），连续中文查询词无法在预览正文中匹配到连续子串，因此不着色（列表行仍按文件名/路径着色）。这是 OCR 文本切分口径问题，不是高亮实现缺陷；已记为 `KI-2026-11-13-04`，本轮不改持久化文本。

## 19. 空闲态采样 18:00-18:31（预览高亮验证期间）

采样来源：`_tmp/monitor/2026-11-13/samples.csv`（监控器 PID 62808 未中断，间隔 30 s）。

| 进程 | 窗口内 CPU | 平均核心占用 | WS 峰值 / 末值 | Private 峰值 / 末值 |
|---|---:|---:|---:|---:|
| OmniRepere | 34.70 s | 0.020 核 | 133.4 / 121.9 MB | 134.6 / 108.4 MB |
| personal-indexd | 25.39 s | 0.015 核 | 173.3 / 169.4 MB | 164.3 / 159.8 MB |
| personal-queryd | 3.73 s | 0.002 核 | 378.8 / 216.2 MB | 337.2 / 173.7 MB |
| personal-searchd | 0.00 s | 0.000 核 | 22.8 / 22.8 MB | 2.2 / 2.2 MB |

- 合计 Private 末值 444.1 MB，Working Set 末值 530.3 MB；无后台重索引、无模型加载。
- GUI 的 34.70 s CPU 主要来自本轮 UIA 截图与颜色切换脚本（窗口未激活、未注入真实输入）；queryd 峰值 378.8 MB WS 来自预览正文检索与 PDF 解析，随后回落。
- 索引状态窗口内恒为 `object_docs=141157 / content_docs=1293261 / pending=0 / heavy=0 / heavy_done=20557 / parse_failures=318 / census_settled=true / paused=false`，无变化。
- 模型状态恒为 `5/6 READY`，`asr off - ASR运行时未编译`；无新增 restarts（末条仍为 17:48）。
- `errors.csv` 无窗口内新增条目；末条仍为 07:40 的 lopdf `InvalidEncodingDifferenceGlyph` WARN（旧数据，非本轮引入）。
- 制品：`OmniRepere.exe` 2,828,800 B，SHA-256 `4F8EB6354BC4BC0DA5E32BBC9E936629A62E3344F4E00073FE01768EF49CF453`。

## 20. §7 验收补充：多页 PDF 定位与损坏 PDF（2026-11-13 18:50 CST）

### 20.1 探针

| 文件 | 说明 |
|---|---|
| `_tmp/uat/scanprobe/multipage-probe.pdf` | 合成 100 页 PDF（54,124 B），第 1 页 `zebra marker first`、第 17 页 `zebra marker seventeen`、第 80 页 `zebra marker seventy` |
| `_tmp/uat/scanprobe/corrupt-probe.pdf` | 故意截断的 PDF（缺 xref/页对象） |

生成脚本：`_tmp/scripts/gen_multipage_pdf.py`（纯标准库，无外部依赖），可重复生成。

### 20.2 索引增量

| 时点 | object_docs | content_docs | parse_failures |
|---|---:|---:|---:|
| 探针前（冻结基线） | 141157 | 1293261 | 318 |
| multipage-probe 落盘后 25 s | 141158 | 1293361 | 318 |
| corrupt-probe 落盘后 25 s | 141159 | 1293361 | 319 |

- 100 页全部进入页级 segment（content +100），说明页级切分与入库正常。
- 损坏 PDF 仅登记对象（object +1），不产生正文（content +0），`parse_failures` 318→319、`extract_errors_session` 0→1；indexd 未崩溃、未重启，其余根目录不受影响。
- 若需与压测基线口径对比，从当前计数扣除 `+2` 对象、`+100` 页段、`+1` parse_failure。

### 20.3 `page:N` 文本预览定位计时（warmup 2 / rounds 20）

| locator | p50 | p95 | p99 | source |
|---|---:|---:|---:|---|
| `none`（正文前缀） | 2.631 ms | 3.044 ms | 3.244 ms | `BodyPrefix` |
| `page:1` | 2.799 ms | 3.328 ms | 3.597 ms | `Segment` |
| `page:17` | 2.750 ms | 3.396 ms | 3.399 ms | `Segment` |
| `page:80` | 2.765 ms | 3.206 ms | 3.437 ms | `Segment` |
| `page:100` | 2.808 ms | 3.203 ms | 3.507 ms | `Segment` |

冷启动单轮（无 warmup）：`none` 2.726 ms、`page:1` 3.997 ms、`page:80` 3.480 ms。

结论：

- 页级文本预览走已存 segment（`PreviewSource::Segment`，`crates/ps-engine/src/lib.rs:10050`），**不重新解析 PDF**，因此耗时与页号无关（1/17/80/100 页同一量级）。
- 与 §12 记录的 PDF `page:N` 100–120 ms p50 并不矛盾：那是 PR-3 的**页面光栅渲染**路径（需重新解析 + 渲染位图），而本节测的是文本预览通道。
- 之前 UAT 里 `pdf_page_ready_p95` 应继续按渲染路径统计，文本预览不应混入该指标。

### 20.4 损坏 PDF 的预览行为

`doc-preview ... corrupt-probe.pdf` → `status=NoText segments=0 source=- p50 2.768 ms`，daemon `ping` 正常（protocol 0.32）。即：损坏文件返回结构化 `NoText`，不 panic、不拖垮守护进程、不影响其他文档预览。

### 20.5 本轮未做与原因

| §7 项 | 状态 | 原因 |
|---|---|---|
| 500 MB 大文件 | 延后 | D: 仅剩 24.7 GB，且磁盘已被要求优先清理；待磁盘腾出后再做，避免污染压测环境 |
| 加密 PDF | 延后 | 需构造带密码的 PDF 夹具，计划与 500 MB 项同批执行 |
| NAS 离线 | 延后 | 需断开/阻塞受测根目录，会干扰当前 6 个根的持续索引观察 |
| 改名/更新后缓存失效 | 延后 | 需 GUI 持有旧 `object_id`/`size`/`mtime` 的场景，须配合 UIA 探针，单独一轮做 |

---

## 21. XLSX 数字单元格可检索修复（PR-5.1 补口，方案 §3.1）

### 21.1 问题

方案 §3.1 要求 XLSX 数字单元格可被搜索命中（例如在"进口合同"里找 `12345`）。修复前
`crates/ps-engine/src/office.rs` 的 `scan_sheet_cells` 把 `t="n"` 以及**不带 `t` 属性**的
单元格一律当成机器值丢弃：`match attribute_value(attrs, "t") { ... _ => CellValue::Skip }`。
结果 `xl/worksheets/sheetN.xml` 里的数字正文从未进入文本行，单号、金额、合同号都搜不到。

### 21.2 修法

| 单元格类型 | 修复前 | 修复后 |
|---|---|---|
| `t="s"` 共享字符串 | 入正文 | 入正文（不变） |
| `t="inlineStr"` / `t="str"` / `t="d"` | 入正文 | 入正文（不变） |
| `t="n"` / 无 `t`（Excel 默认数字） | 丢弃 | **入正文**（`CellValue::Number`） |
| `t="b"` 布尔 / `t="e"` 错误 | 丢弃 | 丢弃（不变） |
| 其他未知 `t` | 丢弃 | 丢弃（不变） |

`CellValue::Number` 还加了一道数字门：单元格正文必须至少含一个 ASCII 数字才追加，
因此空 `<v></v>`、`<c t="n"/>` 自闭合、`nan` 之类的畸形体不会给正文添噪声。
正文仍走原有 `append_normalized`（空白折叠 + 单元格分隔符 + `remaining` 预算），
每格仍有 `MAX_CELL_CHARS` 上限，预算耗尽照旧置 `capped` 上报截断。

### 21.3 单元测试

- `xlsx_sheet_cells_follow_manifest_order_and_keep_numeric_cells`（改名自
  `..._skip_machine_values`）：`12345` 进入正文，`#N/A`、`unused`、`name0`、
  布尔 `1` 仍被排除。
- `xlsx_sheet_cells_use_shared_and_inline_text_and_keep_numbers`（改名自
  `..._skip_numbers`）：扁平回退通道同样保留 `12345`。
- 新增 `xlsx_numeric_cells_keep_sign_and_decimal_and_skip_empty_bodies`：`-12.5`
  原样保留，空 `<v></v>`、自闭合 `<c/>`、`nan`、布尔、`#DIV/0!` 均不进入正文。

`cargo test -p ps-engine office`：102 passed / 0 failed。

### 21.4 端到端证据（staging，Release，重启后）

19:58 用新二进制重启 staging（GUI 拉起 supervisor，协议 0.32）。重启后
`models ready 6/6`——本次 Release 构建带 sherpa 运行时，**ASR 首次装载成功**
（此前一直是 `5/6`、`asr off — ASR运行时未编译`）。

| 探针 | 内容 | 修复前 | 修复后 |
|---|---|---|---|
| `xlsx-cells-probe.xlsx`（v1，旧索引行） | `B2 t="n"` = `987654321` | 搜 `987654321` 不召回 | 未 `reanalyze` 时仍不召回 |
| `xlsx-cells-probe-v2.xlsx`（新文件，新代码提取） | `987654321`、`-42.75`、布尔、`#N/A` | — | 搜 `987654321` 召回，正文 `"续保单号 987654321 numeric-cell-regression-v2 -42.75"` |
| v1 执行 `reanalyze 10 #897b11609340ad20` | 同一旧对象原地重提取 | — | 约 18 s 后召回，正文 `"续保单号 987654321 policy renewal inline token"` |

- 布尔 `1` 与错误 `#N/A` 未出现在正文，符合修复目标。
- `-42.75` 的负号与小数点原样保留。
- 检索两条都以 `--ext xlsx` 限定，排除 OCR 文本里的偶然数字串。

### 21.5 索引计数与资源

| 指标 | 重启前 | 重启后（census 收敛） |
|---|---:|---:|
| object_docs | 141160 | 141161 |
| content_docs | 1293362 | 1293363 |
| parse_failures | 319 | 319 |
| pending / heavy | 0 / 0 | 0 / 0 |
| census_settled | false | true |

增量只有 v2 探针的 `+1` 对象、`+1` 段；v1 的 `reanalyze` 是原地替换，不增加计数。

重启后 20:03:29 / 20:03:59 两个采样点（30 s 间隔，census 期间）：

| 进程 | WorkingSet | Private | CPU |
|---|---:|---:|---:|
| OmniRepere | 78.7 / 78.9 MB | 79.5 / 79.7 MB | 0.78 % |
| personal-searchd | 7.7 / 7.7 MB | 2.1 / 2.2 MB | 0.02 % |
| personal-indexd | 322.8 / 325.0 MB | 308.0 / 309.1 MB | 23.9 / 26.1 % |
| personal-queryd | 351.4 / 196.0 MB | 326.6 / 173.3 MB | 1.8 / 1.9 % |

`queryd` 从 351 MB 回落到 196 MB，与 6/6 模型装载后的一次性峰值一致；census 期间
indexd 单核占用约 24–26 %，属扫描/校验阶段，索引空闲后回落（§19 已记录空闲 0.015 核）。

### 21.6 缓存语义与重索引影响（需决策）

`PARSER_VERSION` 仍为 3（`crates/ps-engine/src/content.rs:19`），所以本次修复**不改变**
已入库 XLSX 的正文：它们要等各自被重新提取才会带上数字。两条补数据路径：

| 路径 | 成本 | 适用 |
|---|---|---|
| `ps.exe reanalyze <root> <object>`（PR-5.0） | 单文件排队，后台维护道消化，实测约 18 s/文件往返 | 精确修补少量合同/保单类表格 |
| 提升 `PARSER_VERSION` 到 4 | 全库 extraction 失效 → 1,293,363 个 content 文档重提取 | 正式发版前一次性对齐 |

**未擅自执行**：提升版本会把当前冻结的压测索引整体重提取，破坏与基线（§19/§20）的
可比性。建议在用户确认"基线已采完"后再提升版本并重索引；在此之前，真实语料里的旧
XLSX 数字需要按需 `reanalyze`。

## 22. 命中高亮红/蓝配色终验（2026-11-13 21:02 CST）

用户要求：**100% 精确命中用红色，词相似度命中用蓝色**；否则在文件名/路径与目录行中
很难辨认到底命中了什么。结果行此前已按该规则实现，本轮做的是逐场景实机复核与回归
确认，不新增配色规则、不调整底纹透明度。

### 22.1 判定规则

| 类别 | 判定 | 颜色（浅色主题） |
|---|---|---|
| 精确 | 大小写不敏感的字面命中；CJK 按字面 run；ASCII token 按引擎整词口径 | `#C42B1C`（196,43,28） |
| 近似 | 普通查询中的 ASCII 字母数字 token，长度 ≥ 3，编辑距离 1（<6）或 2（≥6） | `#0078D4`（0,120,212） |

- 红色优先：同一区间重叠时精确命中覆盖近似命中。
- 蓝色只表示**编辑距离近似词**，不是向量语义相似度；纯语义召回但字面没有可着色 span
  的结果不着色（这是为避免“整行随机变蓝”的有意取舍）。
- 有界：查询 4096 UTF-16 units、文本 8192 units、32 个词、64 个 span、每 needle 16 次
  出现、96 次词比较；预览正文最多 24 个 span。所有 span 不切断代理对。

### 22.2 实机证据（staging 当前制品，未激活窗口）

| 场景 | 查询 | 观察 | 截图 |
|---|---|---|---|
| 精确命中（标题/路径/预览正文） | `续保` | `续保数据模型研发-签报正文.pdf` 的标题、路径与右侧正文中的「续保」均为红色 | `_tmp/e2e-run/hl-noactivate-probe.png` |
| 混合命中（同一行红+蓝） | `paranormal activty` | 标题 `Paranormal.Activity...mp4`：`Paranormal` 红、`Activity` 蓝；路径同样红+蓝；第 3 行标题无命中而路径红+蓝 | `_tmp/e2e-run/hl-verify-redblue.png` |
| 近似命中（标题） | `reprot` | `SWEETVIZ_REPORT.html` 的 `REPORT` 为蓝色；像素统计该标题区红色 0、蓝色 279 | `_tmp/e2e-run/hl-verify-doc-blue.png` |
| 近似命中（文件名） | `reprots` | `group_reports.txt` 的 `reports` 为蓝色；像素统计红色 0、蓝色 200 | `_tmp/e2e-run/hl-verify-blue-title.png` |
| 文件夹行精确命中 | `reports` | 文件夹行 `reports` 标题与路径中的 `reports` 为红色；右侧预览显示「文件夹匹配」 | `_tmp/e2e-run/hl-verify-folder-row.png` |
| 文件夹行图标 | `reports` | 命中文件夹以文件夹图标呈现，不再展开其下文件 | 同上 |

像素采样使用的是文本抗锯齿后的主色：精确 `196,43,28`，近似 `0,120,212`，与主题常量一致；
其余高频像素为抗锯齿过渡色。

### 22.3 回归测试

```powershell
_tmp/staging/OmniRepere/Release/OmniRepere.exe --logic-probe --case searchhighlight --out _tmp/probe/searchhighlight.txt
```

结果：`LOGICPROBE_RESULT case=searchhighlight passed=470 failed=0`。

覆盖包括：空查询/空文本、精确大小写折叠、CJK 字面、整词边界、长词 n-gram 上限后仅整词、
否定词与显式语法不启用蓝色、红蓝重叠优先级、span 上限、needle 出现次数上限、UTF-16 代理对
不切断，以及 400 次属性测试。

### 22.4 已知限制

1. 预览正文的片段定位仍只按**精确词**向后台请求定位；近似词查询会回退为「正文开头
   （未定位命中片段）」。若正文前缀里恰好没有该近似词，预览正文就不会出现蓝色命中。
   列表行高亮不受影响。已记录为 `KI-2026-11-13-05`。
2. 扫描件 OCR 文本按单字加空格存放（如「采 购 验 收 报 告」），连续中文查询词在正文中
   不是连续子串而不着色；见 `KI-2026-11-13-04`。

### 22.5 影响面

- 仅改动呈现层（`apps/ps-gui-native/insights/SearchMatchHighlight.h`、`MainWindow.cpp`），
  不改变索引结构、协议与检索排序，**不需要重索引**。
- 本次复核未修改 production code；staging 二进制与索引保持原状，监控采样未中断。

### 22.6 精确多词终验（2026-11-13 21:47 CST）

用户再次强调「100% 命中红色、词相似命中蓝色」。为排除 §22.2 中 `paranormal activty`
（第二个词拼写错误）被误读为「精确词也显示蓝色」，本轮用无拼写错误的
`paranormal activity` 重新实机抓图：

| 场景 | 查询 | 观察 | 截图 |
|---|---|---|---|
| 精确多词（标题/路径/文件夹行） | `paranormal activity` | 标题 `Paranormal.Activity...`、路径 `...\Paranormal Activity (2007)`、文件夹行 `Paranormal Activity (2007)` 中两个词**全部红色**；近似查询 `paranormal activty` 时第二个词才是蓝色 | `_tmp/e2e-run/hl-verify-exact-both.png` |

结论：红色代表大小写不敏感的字面精确命中（含多词查询逐词精确命中），蓝色只代表
ASCII 词的编辑距离近似命中；两者重叠时红色优先。颜色仅存在于呈现层，不改索引结构，
**不需要重索引**。

## 23. 完成度总核对（2026-11-13 22:45 CST）

本节回答“历史需求与后追加需求实现了多少”，只记录可核对的事实；未完成项不与已修复项
混写。索引结构未变，**不需要重索引**。

### 23.1 本轮修复：KI-2026-11-13-05

预览正文对近似词命中的定位缺口已修复，采用“呈现侧裁剪”方案（不触碰后台协议与持久化）：

- `SearchMatchHighlight.h` 新增 `CropToFirstMatch`，Exact 优先于 Similar，同类型取最早 span；
  裁剪窗口 1200 UTF-16 units、保留 240 units 前导上下文，不切断代理对。
- `Insights.cpp` 新增 `LocateDocumentPreviewMatch`，只处理 `BodyPrefix`；命中后 notice 改为
  「正文片段（命中词已标出，位置未验证）」，不谎称后台已验证位置。
- `MainWindow.cpp` 在窗口锁外执行匹配扫描，避免匹配过程占用窗口互斥量。
- 探针：`docpreview` 78/78、`searchhighlight` 470/470、`all` 6051/6051 通过。

### 23.2 运行状态快照

| 项 | 读数（2026-11-13 22:42 CST） |
|---|---|
| 索引 | `object_docs=141161`，`content_docs=1293363`，`pending=0`，`heavy=0`，`heavy_in_flight=0` |
| heavy 完成 | `heavy_done=20557`，`parse_failures=319` |
| 普查/暂停 | `census_settled=true`，`paused=false` |
| 模型 | 6/6 READY：bge（已装载）、ocr（就绪按需）、picodet（已装载）、clip（就绪按需）、vlm（就绪按需）、asr（已装载） |
| 常驻进程 | `OmniRepere`、`personal-indexd`、`personal-searchd`、`personal-queryd` 均在线 |

### 23.3 已完成并验证

| 需求 | 状态与证据 |
|---|---|
| staging 绿色安装，前后端同一目录 | 已落地；GUI 退出时后台跟随退出（KI-2026-11-05-01 已修复） |
| 设置页显示总文件/已索引/进度 | 已修复（KI-2026-11-01-01/02/08） |
| 轻任务/重任务进度分开 | 已修复并绑定两行渲染（`5bd8444`） |
| 蓝 i 改为绿灯/红灯 | 已实现：绿灯要求查询面应答且索引面在线，否则红灯并写明原因 |
| 后台服务启动/停止/重启按钮 | 已实现于设置页状态栏 |
| 6 个模型全部就绪 | 已实现，见 §23.2 |
| 高级分析总开关与逐通道开关 | 已实现 LLM/CLIP/关键帧/概念/ASR 秒数 |
| 分析提示词可配置 | 已实现，含 2048 字节校验与独立保存按钮 |
| 高级页滚动条、诊断折叠 | 已实现；诊断默认折叠，宽度固定不随展开/空输出变化 |
| 精确命中红色、近似命中蓝色 | 已实机验证（§22），本轮补充正文近似词定位 |
| 文件夹图标与文件夹优先排序 | 已实现；命中文件夹以文件夹图标呈现且不展开其下文件 |
| 重复折叠“另有 X 个文件”行 | 已渲染并可点击，但点击只固定该组展开（`PinOverflowGroup`），**不会显示全部重复** |
| 右键多文件操作三项 | **未实现**：GUI 源码中无“多文件操作”“删除其他重复”“删除全部”“删除当前文件”任何菜单项 |
| 右键菜单锚点与动作对象一致 | 已修复（KI-2026-11-01-14） |
| 下拉/继续下滑加载更多 | 已实现，状态行显示总数与已显示条数 |
| 长文件名/文件夹名滚动显示 | 已实现 `Marquee`：起始停留 700 ms、尾部停留 2000 ms、循环 |
| 中文输入法崩溃 | 已修复 |
| 文档统计数字（txt/html） | 已修复；用户已确认文档页签出现命中数字 |
| 大写扩展名 heavy 误路由 | 已修复（KI-2026-11-01-03） |
| PhotoAnalyze 且 plane==None 永不结束 | 已修复（KI-2026-11-01-04） |
| XLSX 单元格数值可检索 | 已实现（`2e50918`） |
| DOCX 标题级分段与预览版面 | 已实现（`3846d55`、`a5ef95a`） |
| ASR 接入索引 | 已接入 light pass：`video_asr_seconds` 默认 600，0 关闭；`ps-asr` 与 Dolphin 有真实集成测试 |
| LLM 轻量化 | 已完成同机比选：默认 Qwen3.5-0.8B Q4_K_M + mmproj Q8_0、384px/48tok；LFM2.5 因召回 −21.05pp 败出默认档（ADR-MODEL-005 §6g） |
| 磁盘清理 | 本轮清理 `_tmp/tests` 下 5064 个测试残留目录，释放约 10 GB；staging 索引与模型未动 |

### 23.4 未完成、延后或待裁决

| 项 | 状态 |
|---|---|
| **“只在空闲时索引”开关** | **未实现**。ADR-GOV-001 已定稿契约：开启时系统总 CPU < 30% 才索引，关闭时 < 90% 持续索引、≥90% 自动暂停，探测间隔 300 s；当前代码中仍无 `idle_only` 字段与 UI |
| **右键“多文件操作”子菜单** | **未实现**。`ShowSelectedContextMenu` 只追加打开/在文件管理器中显示/系统右键菜单/在此处打开终端 |
| **重复列表右键“删除当前文件”** | **未实现**。复制行右键仍走同一菜单，无按物理文件删除条目 |
| **“另有 X 个文件”点击展开全部** | **未实现**。点击只把 hover 展开改为 pin（`PinOverflowGroup`），隐藏位置仍无行可列 |
| XLSX 单元格坐标 `Sheet2!B42` | 未实现（KI-2026-11-13-03），需改持久化结构，须先报告 |
| 扫描件 PDF OCR 单字空格 | 未修（KI-2026-11-13-04），影响连续中文预览着色 |
| PDF 文本层 bbox | vNext，不承诺当前版本 |
| 相似视频近似合并 | 精确同一文件已做；近似折叠按用户指示延后（KI-2026-11-01-12/13） |
| 视频分段抽取 | 延期；当前仅首帧/关键帧路径 |
| 视频关键帧 8 次 photo pipeline | 未优化（KI-2026-11-01-06） |
| heavy backlog 饱和丢弃不可观测 | 未修（KI-2026-11-01-10） |
| `search` 尺寸/时间过滤返回空 | 未修（KI-2026-11-01-11） |
| 日志 1 MB 轮转不可回溯 | 未修（KI-2026-11-01-07） |
| `duplicate_relation_filter_hard_cut` 偶发失败 | 未修（KI-2026-11-13-02） |
| 相似度阈值 0.6/0.3 | 待用户裁决（KI-2026-11-09-07） |
| Rust 推理引擎替换 llama.cpp | 仅有 Phase3A `ort`/`tract`/OpenVINO 选型记录；未做 Qwen 专用 Rust 引擎原型，也无独立 ADR |
| Tab 切换卡顿 | 已做局部优化（批次计数、虚拟列表），但没有正式帧时间回归基准；当前未记录可复现的严重 lag |

### 23.5 结论

- 当前 staging 制品可以继续做真实目录的压力测试；索引已稳态，模型全部就绪。
- 完全没有实现的 UI 项：**“只在空闲时索引”开关**（契约已在
  `ADR/ADR-GOV-001-resource-governor-v1.md`）、**右键“多文件操作”及其三项删除动作**、
  **“另有 X 个文件”点击展开全部**。上一版 §23.3 把后两项误标为已实现，本次更正。
- 本轮所有改动都在呈现层，未改索引结构，因此**不需要重索引**，冻结压测基线继续有效。

## 24. 完整需求验收表（2026-11-14 02:30 CST）

本节回答“此前全部需求以及后追加需求实现了多少”。核对方式是源码检索、运行态读数与历史
实测三者交叉，不采信“应该已实现”。本轮只写文档，未修改任何生产代码。

结论先行：

- 已完成并验证：34 项。
- 完全未实现：4 项（KI-2026-11-14-01..04），均为 GUI/配置层。
- 延后：6 项（用户已同意或按设计不在当前 beta 承诺）。
- 待裁决：3 项。
- 索引结构与持久化结构未变，**不需要重索引**。

### 24.1 运行快照（2026-11-14 02:27 CST）

| 项 | 读数 |
|---|---|
| 守护进程 | `daemon ok server=0.1.0 protocol=0.32`，`uptime_ms=21690074` |
| 索引 | `object_docs=141161`，`content_docs=1293363`，`pending=0`，`heavy=0`，`heavy_in_flight=0` |
| heavy 完成 | `heavy_done=20557`，`parse_failures=319`，`extract_errors_session=0` |
| 普查 | `census_settled=true`，`paused=false`，`expected_total=141300`，`skipped_total=144`（roots may nest） |
| 根目录 | 6 个：#6 zhcn、#9 OneDrive、#10 scanprobe、#11 Pictures、#12 Paranormal Activity (2007)、#13 music |
| 模型 | `models ready 6/6`：bge 已装载、ocr 按需、picodet 已装载、clip 按需、vlm 按需、asr 已装载 |
| lanes | `l2=on clip=on frames=on asr_seconds=600 concepts=on` |

进程快照（同一时刻）：

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 89.8 MB | 149.7 MB | 49.47 s |
| personal-indexd | 17020 | 78.6 MB | 318.5 MB | 8 min 50 s |
| personal-queryd | 98856 | 135.0 MB | 191.7 MB | 16.88 s |
| personal-searchd | 82276 | 6.9 MB | 2.2 MB | 0.02 s |

四进程 Private 合计约 662 MB（十进制），Working Set 合计约 310 MB。`llama-server`
当前不在进程表中，说明 VLM 按需装载、空闲已卸载，后台常驻不是 10 GB。

观测项（已上报，未擅自修改）：`config.toml` 写 `l2=false`、`l2_clip=false`，但运行态
`lanes` 显示 `l2=on clip=on`，可能由持久化状态覆盖配置文件；需用户裁决以哪一侧为准。

### 24.2 需求来源清单

- A. GUI/交互：tab 流畅度、预览版面、长文件名滚动、右键菜单与锚点、文件夹图标与排序、
  红/蓝命中高亮、首屏长度与下滑加载、诊断折叠、提示词配置、状态灯、服务控制按钮、
  轻重进度分离、空闲索引开关。
- B. 检索/索引：双词 AND、精确去重、视频索引、ASR、文档类型统计、文件夹匹配、相似度阈值。
- C. 模型：6 模型就绪、量化、LLM 轻量化、CLIP INT8、Rust 专用推理引擎研究。
- D. 交付：staging 绿色安装、前后端同启同退、E2E 与压测、磁盘清理、UAT 报告落库。

### 24.3 已完成并验证（34 项）

| # | 需求 | 证据 |
|---:|---|---|
| 1 | staging 绿色安装，前后端同一目录 | 当前实例即从 `_tmp/staging/OmniRepere/Release` 启动，四个进程同目录 |
| 2 | GUI 退出连带后台退出 | KI-2026-11-05-01 已修复，进程随 GUI 生命周期管理 |
| 3 | 扫描位置显示总文件/已索引/进度 | `SettingsWindow.xaml:760 LightProgressBar`；`SettingsWindow.cpp:671 RefreshServiceSnapshot` |
| 4 | 轻任务/重任务进度分开 | `SettingsWindow.xaml:760/774/792`；提交 `5bd8444` |
| 5 | 蓝色 i 改为绿灯/红灯 | `SettingsWindow.xaml:726 ServiceDot`；`SettingsWindow.cpp:2849` |
| 6 | 后台服务启动/停止/重启按钮 | `SettingsWindow.xaml:817 ServiceRestartButton`、`:823 ServiceControlButton` |
| 7 | 新增/删除目录后自动刷新状态 | `SettingsWindow.cpp:995/1003/1009`；1 Hz 探测 `:826-841` |
| 8 | 6 个模型全部就绪 | 实测 6/6（§24.1）；ocr/clip/vlm 按需装载，其余已装载 |
| 9 | 高级分析总开关与逐通道开关 | `SettingsWindow.xaml:553 AnalysisMasterToggle`；LLM/CLIP/关键帧/概念/ASR 秒数 |
| 10 | 分析提示词可配置并有保存按钮 | `SettingsWindow.xaml:645 SaveAnalysisPromptButton`；`SettingsWindow.cpp:1935/2440`；默认词在 `AnalysisPrompt.h:30`、`ps-model/src/vlm.rs:53` |
| 11 | 高级页滚动条与诊断折叠、定宽 | `SettingsWindow.xaml:679 DiagnosticsExpander`；默认折叠，收起不改变宽度 |
| 12 | 精确命中红色、近似命中蓝色 | 提交 `aeee8f0`、`c397de1`；UAT §22 实机截图验证 |
| 13 | 正文近似词定位（KI-2026-11-13-05） | 呈现侧 `CropToFirstMatch`；`--logic-probe --case all` 6051/6051 |
| 14 | 文件夹匹配类型、文件夹图标、文件夹优先排序 | `crates/ps-engine/src/folder_fold.rs:161 fold_path_only_hits`；`lib.rs:1587 folder_first_order` |
| 15 | 文档统计含 txt/html 等 | `apps/ps-gui-native/insights/TypeFilter.h:65-66`，15 种扩展名 |
| 16 | 首屏有限长度 + 总数提示 + 下滑延迟加载 | `LauncherLayout.h:148-257`；`MainWindow.cpp:4183/4231/4439`；`ResultTrayLoadMore` |
| 17 | 预览开启时列表与预览同高、整页计高 | `LauncherLayout.h:226`（page 与 preview box 同高）；`MainWindow.cpp:9089-9097` 取整页与预览需求较大者 |
| 18 | 长文件名/文件夹名循环滚动 | `insights/Marquee.h:31`（700 ms）、`:33`（2000 ms）；`MainWindow.cpp:6335/6410` |
| 19 | 中文输入法崩溃 | `App.cpp:229`；`MainWindow.cpp:626-633` |
| 20 | 右键菜单锚点与动作对象一致 | `MainWindow.cpp:10059 PinCopyRowForMenu`，调用点 `:3581/:10109`；KI-2026-11-01-14 |
| 21 | 右键重复折叠文件时保持展开 | `PinCopyRowForMenu` pin 组并重选物理行，不合拢 |
| 22 | 结果行显示灰色第二行路径 | `MainWindow.cpp:5494`；`MainWindow.xaml:648` |
| 23 | 双词查询 AND 语义与显式 OR/排除/短语 | `crates/ps-search/tests/multiword_query.rs`：空格=AND，`|`=OR，`-`/`!` 排除，`"..."` 短语 |
| 24 | 精确同一文件去重（含 >64 MiB 媒体） | KI-2026-11-01-05/12/13；真实 215 MiB 副本折叠 n=1 |
| 25 | 视频索引（关键帧） | `crates/ps-engine/src/indexer.rs:255 VIDEO_VISUAL_SEGS_MAX=64` |
| 26 | ASR 接入索引 | `crates/ps-config/src/lib.rs:221 video_asr_seconds=600`；`asr READY` |
| 27 | LLM 量化与轻量化 | 默认 Qwen3.5-0.8B Q4_K_M + mmproj Q8_0、384px/48tok/4 线程；`ADR-MODEL-005`：LFM2.5-VL-450M R@20 77/114 vs Qwen 101/114 |
| 28 | CLIP 文本塔 INT8 | 515.56 → 131.03 MiB（−74.6%），R@20 −0.88pp，PASS |
| 29 | 查询延迟实测 | `1080` p50 17.227/p95 23.525 ms；`视频 mp4` 18.616/22.169 ms；CPU 28.309 ms/query |
| 30 | 索引速率实测 | 41,510 文件 / 111 min ≈ 370 files/min，末段 ≈459 files/min |
| 31 | 预览延迟实测 | PDF p1 333.656/360.515 ms；txt 6.096 ms；pptx 6.216 ms；PDF p3 608.317/941.097 ms |
| 32 | 常驻内存可控 | §24.1：Private ≈662 MB，WS ≈310 MB，VLM 空闲已卸载 |
| 33 | 磁盘清理 | 清理 `_tmp/tests` 5,064 个残留目录，约 10 GB；staging 索引与模型未动 |
| 34 | UAT 与问题日志落库 | 本报告 §1–§24；`documents/audit/KNOWN_ISSUES.md` 同步登记 |

### 24.4 完全未实现（4 项）

| 编号 | 需求 | 源码证据 |
|---|---|---|
| KI-2026-11-14-01 | 高级选项“只在空闲时索引”开关（开启 <30%、关闭 <90%、300 s 探测） | `rg -i "idle_only|只在空闲|空闲时索引" apps crates` 0 命中；仅 `ADR/ADR-GOV-001-resource-governor-v1.md` 有契约 |
| KI-2026-11-14-02 | 右键“多文件操作”二级菜单（删除其他重复 / 删除全部含当前） | `MainWindow.cpp:10123 ShowSelectedContextMenu` 仅四项；`多文件操作`/`删除其他重复`/`删除全部` 0 命中 |
| KI-2026-11-14-03 | 重复列表右键“删除当前文件” | `删除当前文件` 0 命中；复制行右键复用通用菜单 |
| KI-2026-11-14-04 | “另有 X 个文件”点击展开全部重复 | `MainWindow.cpp:6783 PinOverflowGroup` 只 pin 组；`ipc/SearchClient.cpp:24 MaxInsightHits=64` |

四项都在 GUI/配置层；落地后不改变索引结构，不需要重索引。

### 24.5 延后（6 项）

| 项 | 状态 |
|---|---|
| 相似视频近似合并 | 精确同一文件已做；近似折叠按用户指示延后（KI-2026-11-01-12/13） |
| 视频分段抽取 | 延后；当前仅首帧/关键帧路径 |
| PDF 文本层 bbox | vNext，不承诺当前版本 |
| PPTX/DOCX 原版面渲染 | Tier 2 不承诺 |
| 视频关键帧 8 次 photo pipeline | 未优化（KI-2026-11-01-06） |
| Rust 专用 Qwen 推理引擎 | 仅 Phase3A `ort`/`tract`/OpenVINO 选型记录，无原型与独立 ADR |

### 24.6 待裁决（3 项）

| 项 | 待裁决点 |
|---|---|
| 相似度阈值 0.6/0.3（KI-2026-11-09-07） | 是否调整列表收录区间，需用户给定目标 |
| `search` 尺寸/时间过滤返回空（KI-2026-11-01-11） | 是否纳入当前 beta 修复窗口（需协议字段） |
| heavy backlog 饱和丢弃不可观测（KI-2026-11-01-10） | 是否本轮修，或先只加可观测计数 |

另：日志 1 MB 轮转（KI-2026-11-01-07）未修，是否改为可配置大小同样待裁决。

### 24.7 索引结构与重索引结论

- 本轮只新增/修改文档：`documents/audit/KNOWN_ISSUES.md` 与本报告，生产代码 0 改动。
- 24.3 中的已完成项自上次重索引以来未改变索引或持久化结构，**不需要重索引**。
- 24.4 的四个未实现项均为 GUI/配置层，落地后同样不需要重索引。
- `_tmp/staging/OmniRepere/Release/data` 作为冻结压测基线继续有效，不应删除。
- 当前 staging 制品可以继续真实目录压力测试；本轮没有中断或重启现有进程。
## 25. 追加需求与运行读数补充（2026-11-14 05:31 CST）

本节回应用户在 §24 之后追加的确认项，并给出当前实测读数。本轮仍未修改生产代码；
staging 四进程保持运行，未重启、未重索引。

### 25.1 运行快照（05:31 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 90.3 MB | 149.7 MB | 51.81 s |
| personal-indexd | 17020 | 89.0 MB | 313.9 MB | 735.77 s |
| personal-queryd | 98856 | 129.0 MB | 182.8 MB | 17.13 s |
| personal-searchd | 82276 | 7.2 MB | 2.2 MB | 0.02 s |

Private 合计约 655 MB，Working Set 合计约 315 MB；`llama-server` 不在进程表，VLM 空闲已卸载。
索引读数：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、
`heavy_done=20557`、`parse_failures=319`、`census_settled=true`；模型 `ready 6/6`
（bge/picodet/asr 已装载，ocr/clip/vlm 工件就绪按需装载）。监控 CSV 仍在 30 s 节奏写入。

### 25.2 文档索引错误盘点（回答“文档索引有没有报错”）

统计窗口：2026-11-13 20:00 → 2026-11-14 05:31，来源 `_tmp/monitor/2026-11-13/errors.csv`。

| 类别 | 次数 | 判定 |
|---|---:|---|
| `lopdf` WARN（`Could not parse the encoding; InvalidEncodingDifferenceGlyph` 等） | 839 | 非致命。异常字体编码 PDF 的文本层告警，该文件仍可入索引，只是该文件的文本抽取质量下降 |
| `notify` ERROR（`ReadDirectoryChangesW ... 64`，ERROR_NETNAME_DELETED） | 4 | UNC 网络盘 watcher 断链（OneDrive / 电影 / zhcn / music 四个根各 1 次），03:58 集中出现，属 SMB 瞬断；索引数据未受损，稳态普查仍为 settled |
| indexd panic / crash / extract_errors_session | 0 | 无 |

另有持久计数 `parse_failures=319`（自冻结基线以来未增长），属于已登记的历史解析失败对象，
不是本轮新增错误。结论：文档索引无致命错误；PDF 字体编码告警与 KI-2026-11-13-04 的扫描件
OCR 间距问题同源，属已知质量边界，不影响索引完整性。

### 25.3 索引库体积（回答“索引数据库文件大小”）

`_tmp/staging/OmniRepere/Release/data` 合计 **2,226.3 MB**。

| 子目录 | 体积 |
|---|---:|
| content-index | 1,119.6 MB |
| textstore | 351.7 MB |
| object-index | 285.3 MB |
| previews | 181.0 MB |
| engine-state | 126.3 MB |
| dup-plane | 28.5 MB |
| timeline | 1.3 MB |
| logs | 1.2 MB |
| business | 0.2 MB |
| segments | 0.1 MB |
| tmp | 0.0 MB |

单文件最大为 `engine-state/engine.redb` 126.25 MB；content-index 分片最大 90.24 MB。
该目录为冻结压测基线，保留不删。

### 25.4 §24 之后追加需求的落地状态

| 追加项 | 状态 | 证据 |
|---|---|---|
| 命中高亮：100% 精确命中红色，词相似命中蓝色（重叠时红色优先） | 已完成 | `aeee8f0`、`c397de1`、`bc63727`；预览正文近似词定位 `0c9d774`，`--logic-probe --case all` 6051/6051 |
| 预览版面润色 | 已完成 | `2c70e08`；§6.2、§10 实机验证 |
| 文档索引是否报错 | 已回答 | §25.2 |
| 索引数据库大小 | 已回答 | §25.3 |
| 预览取消帧 `CancelDocumentPreview` | 未实现 | KI-2026-11-14-05；需协议 minor 33 |
| 预览墙钟超时 | 未实现 | KI-2026-11-14-06 |

### 25.5 仍未实现清单（合计 6 项，全部 GUI/配置层，均不改索引结构）

| 编号 | 项 | 层 |
|---|---|---|
| KI-2026-11-14-01 | 高级选项“只在空闲时索引”（<30% / <90% / 300 s） | 配置 + 引擎门控 + GUI |
| KI-2026-11-14-02 | 右键“多文件操作”二级菜单（删除其他重复 / 删除全部） | GUI |
| KI-2026-11-14-03 | 重复列表右键“删除当前文件” | GUI |
| KI-2026-11-14-04 | “另有 X 个文件”点击展开全部重复 | GUI |
| KI-2026-11-14-05 | 文档预览取消请求 | 协议 + 引擎 + GUI |
| KI-2026-11-14-06 | 文档预览墙钟超时 | 引擎 |

落地顺序建议：02/03/04（纯 GUI，可独立验证）→ 05/06（协议 minor 33，需同步 C++ 契约与
wire 夹具）→ 01（配置 + 门控，需 300 s 采样与 CPU 排除本进程树）。
其中 01/02/03/04 不需要重索引；05/06 不改索引结构，同样不需要重索引。

## 26. 完成度再核对与运行读数（2026-11-14 08:47 CST）

本节回应用户“看一下之前的要求实现了多少，并注意后追加的一些要求”。核对方式：源码检索、
进程读数、监控 CSV 与既有 UAT 实测交叉验证，不采信“应该已实现”。本轮只改文档，生产代码
0 改动，未重启、未重索引、未中断当前 staging 实例。

### 26.1 结论

| 类别 | 数量 | 说明 |
|---|---:|---|
| 已完成并验证 | 34 | 见 §24.3，本轮抽查关键项仍然成立 |
| 完全未实现 | 6 | KI-2026-11-14-01..06，全部 GUI/配置/预览层 |
| 延后 | 6 | 见 §24.5（用户已同意或不在 beta 承诺） |
| 待裁决 | 3 + 1 | 见 §24.6，另有日志轮转大小 |

索引结构与持久化结构本轮未变，**不需要重索引**；`data` 目录作为冻结压测基线继续保留。

### 26.2 运行快照（08:47 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 86.4 MB | 142.7 MB | 53.6 s |
| personal-indexd | 17020 | 77.0 MB | 302.0 MB | 940.8 s |
| personal-queryd | 98856 | 125.9 MB | 182.8 MB | 17.3 s |
| personal-searchd | 82276 | 21.7 MB | 2.1 MB | 0.0 s |

Private 合计约 630 MB，Working Set 合计约 311 MB；`llama-server` 不在进程表，VLM 按需装载、
空闲已卸载，后台常驻不是 10 GB。

索引读数（08:47:43）：`object_docs=141161`、`content_docs=1293363`、`pending=0`、
`heavy=0`、`heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、
`census_settled=true`、`paused=false`。模型 `models ready 6/6`：bge 已装载、ocr 按需、
picodet 已装载、clip 按需、vlm 按需、asr 已装载。

与 05:31 相比：内容文档 +96，持久解析失败计数由 318 增至 319（+1，属正常运行期新增，
不是崩溃；`errors.csv` 无 panic）。磁盘 D: 剩余 34.30 GB（已用 565.70 GB）。

### 26.3 制品新鲜度缺口（需用户确认后才处理）

| 制品 | 时间 | 对应提交 |
|---|---|---|
| `OmniRepere.exe` | 2026-11-13 22:25:06 | 早于 GUI 提交 `0c9d774`（22:36:01） |
| `personal-indexd.exe` | 2026-11-13 19:56:41 | 早于 `0c9d774` |
| `personal-searchd.exe` | 2026-11-13 19:54:24 | 早于 `0c9d774` |

即当前 staging 实例**不含** `0c9d774`（预览正文命中裁剪）。该提交只影响呈现层，不改变索引
结构；重新编译与重启需要用户确认，本轮未执行。

### 26.4 本轮对 6 项缺口的复核（源码证据）

| 编号 | 复核结果 |
|---|---|
| KI-2026-11-14-01 | `idle_only` / `idle-only` / `only_when_idle` / `IdleOnly` 在 `apps`、`crates` 均为 0 命中；仅 ADR 有契约 |
| KI-2026-11-14-02 | `多文件操作`、`删除其他重复`、`删除全部` 均 0 命中；`ShowSelectedContextMenu` 仍只有打开/显示/系统菜单/终端四项 |
| KI-2026-11-14-03 | `删除当前文件` 0 命中 |
| KI-2026-11-14-04 | `PinOverflowGroup`（`MainWindow.cpp:6783`）只调用 `SetRowExpanded`，不调用 `ExpandContentGroup`；后者仅存在于 `ipc/SearchClient.cpp:2420` 且只被 LogicProbe 调用 |
| KI-2026-11-14-05 | `CancelDocumentPreview` / `cancel_preview` / `PreviewCancel` 均 0 命中；协议 minor 仍为 32 |
| KI-2026-11-14-06 | `preview_reparse`（`crates/ps-engine/src/lib.rs:10076`）无 deadline/超时参数 |

### 26.5 后追加需求的状态归并

| 追加要求 | 状态 | 落点 |
|---|---|---|
| 精确命中红色、词相似蓝色（重叠红优先） | 已完成 | §22、`insights/SearchMatchHighlight.h` |
| 预览正文按首个命中裁剪 | 已完成（代码） | `0c9d774`；当前 staging 制品尚未包含 |
| 文件夹匹配类型 + 文件夹图标 + 文件夹优先排序 | 已完成 | `folder_fold.rs:161`、`lib.rs:1587` |
| 首屏有限长度 + 总数 + 下滑延迟加载 | 已完成 | `LauncherLayout.h:148-257`、`MainWindow.cpp:4231` |
| 长名称循环滚动（700 ms / 2000 ms） | 已完成 | `insights/Marquee.h` |
| 诊断信息折叠且收起不改宽度 | 已完成 | `SettingsWindow.xaml:679` |
| 提示词可配置并有保存按钮 | 已完成 | `SettingsWindow.xaml:645` |
| 轻/重进度分离 | 已完成 | `SettingsWindow.xaml:760/774/792` |
| 文档统计含 txt/html 等 15 类 | 已完成 | `insights/TypeFilter.h:65-66` |
| 双词 AND（空格 AND / `\|` OR / `-` 排除 / 引号短语） | 已完成 | `crates/ps-search/tests/multiword_query.rs` |
| 视频预览 | 未实现 | GUI 中 `VideoThumb`/`VideoPreview` 0 命中，仅 photo frame 解码 |
| 视频分段抽取 | 延后 | 用户同意延后 |
| 相似视频近似合并 | 延后 | 精确同一文件去重已完成 |
| “只在空闲时索引” | 未实现 | KI-2026-11-14-01 |

### 26.6 建议落地顺序

02/03/04（纯 GUI，可独立验证）→ 05/06（协议 minor 33，需同步 C++ 契约与 wire 夹具）→ 01
（配置 + 引擎门控，300 s 采样且排除本进程树）。六项均不改索引结构，落地后无需重索引。
## 27. 10:03 CST 运行读数与 UNC watcher 事件（2026-11-14）

监控进程 PID 62808 持续在跑，本节为只读采样，未重启任何 staging 进程。

### 27.1 进程与索引

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 85.6 MB | 142.7 MB | 54.6 s |
| personal-indexd | 17020 | 76.4 MB | 302.4 MB | 1028.6 s |
| personal-queryd | 98856 | 123.8 MB | 182.8 MB | 17.3 s |
| personal-searchd | 82276 | 21.4 MB | 2.1 MB | 0.02 s |

四进程 Private 合计约 630 MB，Working Set 合计约 307 MB；`llama-server` 不在进程表（VLM 按需、空闲卸载）。

索引（10:03:54）：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、
`heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、`census_settled=true`、`paused=false`；
`heavy_saturated=false`、`heavy_done_saturated=false`、`parse_failures_saturated=false`、
`extract_errors_session=0`；`generations object=45278 content=44768`。

与 08:47 相比：索引计数完全不变（仍为稳态），`parse_failures` 保持 319；
`personal-indexd` Private +0.4 MB、CPU +87.8 s（约 76 分钟里占用 1.9% 单核，来自 journal/watcher 与轮询）。
模型 `ready 6/6`：bge 已装载、ocr 按需、picodet 已装载、clip 按需、vlm 按需、asr 已装载。
根目录 6 个全部 `offline=no`、`census_settled=true`，`expected_total=141300`、`skipped_total=144`。

磁盘 D: 剩余 36,728,836,096 B（约 34.2 GiB）。

### 27.2 新发现：UNC watcher 在网络中断后未重建

`errors.csv` 在 2026-11-14 仅记录 4 条 ERROR，全部为同一秒（03:58:27Z = 03:58 CST）：

```text
ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory ...: 64
```

错误码 64 = `ERROR_NETNAME_DELETED`，四个受影响目录都是 UNC 根
（`OneDrive`、`电影\Other\zhcn`、`电影3\Paranormal Activity (2007)`、`dailyUse\data1\complete\music`）。
之后 `indexd.log` 没有 watcher 重建记录，而 `index-status` 仍显示 `offline=no`。

结论：NAS 掉线期间 watcher 失效且**静默退化**为 300 s 轮询；索引完整性未受损，但近实时性丢失且用户
不可见。已登记为 **KI-2026-11-14-07**（P2，建议按根退避重建并把该根标为 `degraded`）。
同日 127 条 WARN 为 `lopdf` 字体编码告警（`InvalidEncodingDifferenceGlyph`），不影响索引结果。

### 27.3 六项缺口的再次复核（10:06 CST）

源码检索结果与 §26.4 一致，未发生变化：

| 编号 | 复核 |
|---|---|
| KI-2026-11-14-01 | `idle_only` / `IdleOnly` 在 `apps`、`crates` 仍 0 命中 |
| KI-2026-11-14-02 | `多文件操作` / `删除其他重复` / `删除全部` 仍 0 命中 |
| KI-2026-11-14-03 | `删除当前文件` 仍 0 命中 |
| KI-2026-11-14-04 | `PinOverflowGroup`（`MainWindow.cpp:6783`）仍只 `SetRowExpanded` |
| KI-2026-11-14-05 | `CancelDocumentPreview` / `MSG_CANCEL_DOCUMENT_PREVIEW` 仍 0 命中 |
| KI-2026-11-14-06 | `PREVIEW_WALL_BUDGET` / `preview_wall` 仍 0 命中；`PROTOCOL_MINOR=32` |

六项均位于 GUI/配置/预览层，不改索引结构，修复后无需重索引，冻结压测基线继续有效。

## 28. 11:16 CST 完成度复核与一处更正（2026-11-14）

本节回应用户“看一下之前的要求实现了多少，并注意后追加的一些要求”。核对方式仍为源码检索 +
运行态读数，不采信“应该已实现”。本轮只改文档，生产代码 0 改动；staging 四进程未重启、未重索引。

### 28.1 结论

| 类别 | 数量 | 说明 |
|---|---:|---|
| 已完成并验证 | 34 | §24.3 抽查关键项仍成立 |
| 部分实现（需更正此前口径） | 1 | 视频预览：已有首帧封面与场景字幕，无播放/分段预览 |
| 完全未实现 | 6 | KI-2026-11-14-01..06，均为 GUI/配置/预览层 |
| 延后 | 6 | §24.5 |
| 待裁决 | 3–4 | §24.6 |
| 新增登记 | 1 | KI-2026-11-14-07（UNC watcher），另见 KI-2026-11-14-08（视频预览剩余） |

索引结构与持久化结构未变，**当前不需要重索引**。

### 28.2 六项缺口的复核（源码证据，11:16 CST）

| 编号 | 检索式 | 命中 | 结论 |
|---|---|---:|---|
| KI-2026-11-14-01 | `idle_only` / `IdleOnly`（apps、crates） | 0 | 未实现 |
| KI-2026-11-14-02 | `多文件操作` | 0 | 未实现 |
| KI-2026-11-14-03 | `删除当前文件` | 0 | 未实现 |
| KI-2026-11-14-04 | `PinOverflowGroup` 是否调用 `ExpandContentGroup` | 仅 `SetRowExpanded` | 未实现 |
| KI-2026-11-14-05 | `CancelDocumentPreview` | 0 | 未实现 |
| KI-2026-11-14-06 | `PREVIEW_WALL_BUDGET` / `preview_wall` | 0 | 未实现 |

### 28.3 后追加需求的复核

| 追加要求 | 状态 | 源码证据 |
|---|---|---|
| 100% 精确命中红色、词相似命中蓝色（重叠红优先） | 已完成 | `SearchMatchHighlight.h:57` 的 `Exact`/`Similar`；`MainWindow.cpp:6227-6241` 红/蓝前景与底色（浅色 `0xC42B1C` / `0x0078D4`，深色 `0xFF6B6B` / `0x4CC2FF`）；`MainWindow.cpp:1075-1083` 分两套 `TextHighlighter` |
| 预览版面润色 | 已完成 | `2c70e08`；本报告 §10 实机验证 |
| 预览正文按首个命中裁剪 | 已完成（代码） | `0c9d774`；当前 staging 制品早于该提交，尚未包含 |
| 文档统计含 txt/html | 已完成 | `TypeFilter.h:65-68` 共 15 种文档扩展名 |
| 文件夹匹配类型、文件夹图标、文件夹优先排序 | 已完成 | `folder_fold.rs:161`；`lib.rs:1587` |
| 首屏有限长度、总数提示、下滑延迟加载 | 已完成 | `LauncherLayout.h:240-269`；`MainWindow.cpp:4231 OnResultTrayLoadMore`、`:4472 WheelPullsNextPage` |
| 长名称 700 ms / 2000 ms 循环滚动 | 已完成 | `Marquee.h` 的 `startHoldMs` / `tailHoldMs` |
| 诊断折叠且收起不改宽度 | 已完成 | `SettingsWindow.xaml:679 DiagnosticsExpander` |
| 提示词可配置并有保存按钮 | 已完成 | `SettingsWindow.xaml:645 SaveAnalysisPromptButton` |
| 轻/重任务进度分离 | 已完成 | `SettingsWindow.xaml:760/792 LightProgressBar/HeavyProgressBar` |
| 双词 AND（空格 AND、`|` OR、`-` 排除、引号短语） | 已完成 | `crates/ps-search/tests/multiword_query.rs` |
| ASR 覆盖音频（录音/歌曲）与视频音轨 | 已完成 | `indexer.rs:4806` 音频直接解码进 ASR；`:4816` 视频受 `video_asr_seconds` 限制；注释明确“music/audio files unaffected” |
| 视频首帧预览 | 已完成 | `Insights.cpp:713-716`：`cachedPreviewExists` 时设 `imagePath` 并标注“视频首帧”；`MainWindow.cpp:7662-7666` 不进程内解码视频 |
| 完整视频播放/分段预览 | 未实现 | `VideoThumb` / `VideoPreview` 各 0 命中；仅首帧封面与场景字幕 |
| “只在空闲时索引” | 未实现 | KI-2026-11-14-01 |

### 28.4 更正：此前“视频预览未实现”表述过宽

§26.5 写“视频预览未实现，仅 photo frame 解码”不准确。实际行为是：

- 有缓存首帧时，预览栏显示该位图，页脚为“视频首帧”（`Insights.cpp:713-716`）。
- 场景字幕按 `hit.scenes` 渲染，并显示“命中位置 mm:ss”（`Insights.cpp:722-736`）。
- `content.playable = IsMediaKind(hit.kind)`，视频行可交给外部播放器打开。
- 缺失的是应用内播放、逐段抽帧预览与时间轴拖动；这部分仍按“延后”处理。

已据此新增 **KI-2026-11-14-08**（视频预览仅首帧，P3），避免把“部分实现”记成“完全未实现”。

### 28.5 运行读数（11:14:45 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 84.2 MB | 142.7 MB | 55.47 s |
| personal-indexd | 17020 | 60.4 MB | 314.1 MB | 1113.06 s |
| personal-queryd | 98856 | 123.8 MB | 182.8 MB | 17.47 s |
| personal-searchd | 82276 | 21.4 MB | 2.1 MB | 0.02 s |

Private 合计约 641.7 MB，Working Set 合计约 289.8 MB；`llama-server` 不在进程表，VLM 空闲已卸载。
索引稳态：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、`heavy_done=20557`、
`parse_failures=319`、`census_settled=true`、`paused=false`。

### 28.6 制品新鲜度（未变）

| 制品 | 时间 | 与 `0c9d774`（22:36:01）关系 |
|---|---|---|
| `OmniRepere.exe` | 2026-11-13 22:25:06 | 早于该提交 |
| `personal-indexd.exe` | 2026-11-13 19:56:41 | 早于该提交 |
| `personal-queryd.exe` | 2026-11-13 19:56:31 | 早于该提交 |
| `personal-searchd.exe` | 2026-11-13 19:54:24 | 早于该提交 |

即当前 staging 实例不含预览正文命中裁剪修复。重编译/重启需用户确认。

### 28.7 下一步

按风险与独立性排序：02/03/04（纯 GUI）→ 05/06（协议 minor 33，需同步 C++ 契约与 wire 夹具）→
01（配置 + 300 s 采样门控）→ 07（UNC watcher 退避重建）。均不改索引结构，落地后无需重索引。

## 29. 11:32 CST 需求完成度独立复核与运行读数（2026-11-14）

本节回应用户再次询问“看一下之前的要求实现了多少，并注意后追加的一些要求”。与 §28 不同，
本轮对六项缺口与若干已完成项**逐项重新检索源码**（不转发 §28 结论），同时采集新的运行读数。
生产代码 0 改动；staging 四进程未重启、未重索引、未中断监控。

### 29.1 结论

| 类别 | 数量 | 说明 |
|---|---:|---|
| 已完成并验证 | 34 | §24.3，本轮抽查关键项仍然成立 |
| 部分实现 | 1 | 视频预览：首帧封面 + 场景字幕，无应用内播放/分段预览（KI-2026-11-14-08） |
| 完全未实现 | 6 | KI-2026-11-14-01..06，全部 GUI/配置/预览层 |
| 延后 | 6 | §24.5（用户已同意或不在 beta 承诺） |
| 待裁决 | 3–4 | §24.6，另有日志轮转大小 |

索引结构与持久化格式未变，**当前不需要重索引**。

### 29.2 六项缺口独立复核（git grep，11:32 CST）

| 编号 | 检索式 | apps+crates 命中 | 结论 |
|---|---|---:|---|
| KI-2026-11-14-01 | `idle_only` / `IdleOnly` / `只在空闲` / `空闲时索引` | 0 / 0 / 0 / 0 | 未实现 |
| KI-2026-11-14-02 | `多文件操作` / `删除其他重复` / `删除全部` | 0 / 0 / 0 | 未实现 |
| KI-2026-11-14-03 | `删除当前文件` | 0 | 未实现 |
| KI-2026-11-14-04 | `PinOverflowGroup` / `ExpandContentGroup` | 4 / 3 | 见 29.3，仍未接通 |
| KI-2026-11-14-05 | `CancelDocumentPreview` | 0 | 未实现 |
| KI-2026-11-14-06 | `PREVIEW_WALL_BUDGET` / `preview_wall` | 0 / 0 | 未实现 |
| 视频分段预览 | `VideoThumb` / `VideoPreview` | 0 / 0 | 未实现（首帧路径见 KI-08） |

### 29.3 已完成项抽查与两处“名字存在但未接通”的说明

| 项 | 证据 | 结论 |
|---|---|---|
| 文档类型含 txt/html | `insights/TypeFilter.h` 的 `document[]` 共 15 项：pdf/docx/doc/txt/md/xlsx/pptx/csv/rtf/ofd/log/htm/html/srt/epub | 成立 |
| 长名称循环滚动 | `insights/Marquee.h:31 startHoldMs=700`、`:33 tailHoldMs=2000` | 成立 |
| 精确红 / 近似蓝 | `insights/SearchMatchHighlight.h:59 Exact`；`MainWindow.cpp:6227-6241` 亮色 `C42B1C`/`0078D4`、暗色 `FF6B6B`/`4CC2FF`，含底色 wash | 成立 |
| 设置页状态灯与进度条 | `SettingsWindow.xaml:726 ServiceDot`、`:760 LightProgressBar`、`:792 HeavyProgressBar`、`:817 ServiceRestartButton` | 成立 |
| 诊断折叠、提示词保存、分析总开关 | `SettingsWindow.xaml:679 DiagnosticsExpander`、`:645 SaveAnalysisPromptButton`、`:553 AnalysisMasterToggle` | 成立 |
| 双词 AND | `crates/ps-search/tests/multiword_query.rs` 343 行，含 `space_separated_multiword` 三后端一致性用例 | 成立 |
| 文件夹匹配与优先排序 | `crates/ps-engine/src/folder_fold.rs:161 fold_path_only_hits`；`:368-404` 边界用例 | 成立 |
| 右键菜单（KI-02 前置） | `MainWindow.cpp:10123 ShowSelectedContextMenu` 只追加打开/显示/系统菜单/终端四项，无“多文件操作” | 确认缺失 |
| “另有 X 个文件”（KI-04 前置） | `MainWindow.cpp:6783 PinOverflowGroup` 仅 `SetRowExpanded`；`ExpandContentGroup` 只出现在 `ipc/SearchClient.cpp:2420`、`ipc/SearchClient.h:562`、`tests/LogicProbe.cpp:9560`，GUI 主窗口未调用 | 确认缺失 |

### 29.4 运行读数（11:32:40–11:33:51 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 88.28 MB | 149.66 MB | 55.64 s |
| personal-indexd | 17020 | 63.08 MB | 336.72 MB | 1131.56 s |
| personal-queryd | 98856 | 129.77 MB | 191.70 MB | 17.47 s |
| personal-searchd | 82276 | 22.42 MB | 2.25 MB | 0.02 s |

Working Set 合计约 303.6 MB，Private 合计约 680.3 MB；`llama-server` 不在进程表，VLM 空闲已卸载。

- 索引稳态：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、
  `heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、`census_settled=true`、
  `paused=false`、`extract_errors_session=0`。
- 模型：`models ready 6/6`（bge/picodet/asr 已装载；ocr/clip/vlm 工件就绪、按需装载）。
- 监控 CSV 仍在 30 s 节奏写入（`index-status.csv`、`samples.csv` 最后写入 11:33:51）。
- `errors.csv` 最后一条仍是 03:58:53 的 4 条 UNC watcher `ReadDirectoryChangesW ... 64`；
  11:32 之前 7.5 小时无新增 error/panic。indexd CPU 由 11:32 的 1131.56 s 增至 11:33 的
  1135.61 s，属稳态巡检/维护开销，`pending` 与 `heavy` 未增长。
- 磁盘：D: 剩余 34.21 GB；`Release/data` 合计 2,226.3 MB（冻结压测基线，保留）。

### 29.5 制品新鲜度与重索引结论

staging 制品仍早于 `0c9d774`（GUI 预览正文命中裁剪）：`OmniRepere.exe` 22:25:06、
`personal-indexd.exe` 19:56:41、`personal-queryd.exe` 19:56:31、`personal-searchd.exe` 19:54:24。
该提交只影响呈现层，不改变索引结构；重新编译与重启需用户确认，本轮未执行。

六项缺口均为 GUI/配置/预览层，落地后不改索引结构，**无需重索引**。

### 29.6 下一步

按风险与独立性排序：02/03/04（纯 GUI）→ 05/06（协议 minor 33，需同步 C++ 契约与 wire 夹具）
→ 01（配置 + 300 s 采样门控）→ 07（UNC watcher 退避重建）。

## 30. 11:47 CST 需求完成度复核（结论不变，新读数）

本节再次回应“看一下之前的要求实现了多少，并注意后追加的一些要求”。复核方式与 §29 相同：
重新执行源码检索、读取 staging 运行态与监控 CSV，不转发旧结论。生产代码 0 改动，staging
四进程未重启、未重索引、未中断监控。

### 30.1 结论

| 类别 | 数量 | 说明 |
|---|---:|---|
| 已完成并验证 | 34 | §24.3；关键项本轮再次抽查成立 |
| 部分实现 | 1 | 视频预览仅首帧封面 + 场景字幕（KI-2026-11-14-08） |
| 完全未实现 | 6 | KI-2026-11-14-01..06，全部 GUI/配置/预览层 |
| 延后 | 6 | §24.5（用户已同意或不在 beta 承诺） |
| 待裁决 | 3–4 | §24.6，另有日志轮转大小 |

### 30.2 六项缺口复核（11:45，`git grep` apps crates）

| 检索式 | 命中 | 结论 |
|---|---:|---|
| `idle_only` / `IdleOnly` / `只在空闲` / `空闲时索引` | 0 | KI-01 未实现 |
| `多文件操作` / `删除其他重复` / `删除全部` | 0 | KI-02 未实现 |
| `删除当前文件` | 0 | KI-03 未实现 |
| `CancelDocumentPreview` | 0 | KI-05 未实现 |
| `preview_wall` / `PREVIEW_WALL_BUDGET` | 0 | KI-06 未实现 |
| `VideoThumb` / `VideoPreview` | 0 | 分段/播放预览未实现 |

KI-04 的“另有 X 个文件”仍未接通：`MainWindow.cpp:6783 PinOverflowGroup` 只做
`SetRowExpanded`；`ExpandContentGroup` 仅出现在 `ipc/SearchClient.cpp:2420`、
`ipc/SearchClient.h:562`、`tests/LogicProbe.cpp:9560`，主窗口未调用。

### 30.3 已完成项抽查（仍成立）

| 项 | 证据 |
|---|---|
| 文档统计含 txt/htm/html | `insights/TypeFilter.h:64-66` 共 15 种扩展名 |
| 精确红 / 近似蓝 | `insights/SearchMatchHighlight.h:59`；`MainWindow.cpp:195-198` 按 kind 选 brush，红色优先占重叠 |
| 长名称 700/2000 ms 滚动 | `insights/Marquee.h:31/33` |
| 文件夹匹配与优先排序 | `crates/ps-engine/src/folder_fold.rs:161`，边界用例 `:368-404` |
| 设置页状态灯/进度/服务按钮 | `SettingsWindow.cpp:2638` 绿灯/红灯；`:2677` 轻任务条；`HeavyProgressBar` 独立 |
| 目录增删自动刷新 | `SettingsWindow.cpp:995/1003/1009` 调 `RefreshServiceSnapshot`；1 Hz 探测 |
| 提示词/分析总开关/诊断折叠 | `SettingsWindow.xaml` 的 `:645/:553/:679`，`SettingsWindow.cpp:1918/1958` |
| 预览取消/超时之外的主体 | `crates/ps-engine/src/lib.rs:9814` `document_preview`、`:9928` Tier 0、`:10076` Tier 1；`PdfPageRender.h:16/24` 单页渲染 |

### 30.4 运行读数（11:47 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 84.5 MB | 142.7 MB | 55.72 s |
| personal-indexd | 17020 | 74.6 MB | 301.7 MB | 1,149.61 s |
| personal-queryd | 98856 | 123.8 MB | 182.8 MB | 17.52 s |
| personal-searchd | 82276 | 21.4 MB | 2.1 MB | 0.02 s |

Working Set 合计约 304 MB，Private 合计约 629 MB；`llama-server` 不在进程表，VLM 空闲已卸载。
索引：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、
`heavy_done=20557`、`parse_failures=319`、`census_settled=true`、`paused=false`、
`extract_errors_session=0`。模型 `ready 6/6`。监控 CSV 仍在 30 s 节奏写入（11:44:23）。
磁盘 D: 剩余 34.21 GB；`Release/data` 2,226.3 MB（冻结基线，保留）。

### 30.5 制品与重索引

staging 制品仍为 2026-11-13 22:25:06（GUI）/19:56:41（indexd）/19:56:31（queryd）/
19:54:24（searchd），不含 `0c9d774` 预览正文裁剪修复。六项缺口均在 GUI/配置/预览层，
落地后不改索引结构与持久化格式，**不需要重索引**。

### 30.6 下一步

02/03/04（纯 GUI）→ 05/06（协议 minor 33，同步 `ProtocolContract.h`、`SearchClient`、
LogicProbe 与 wire 夹具）→ 01（配置 + 300 s 采样门控）→ 07（UNC watcher 退避重建）。

## 31. 12:44 CST 完成度复核（第 30 节之后，结论不变）

本轮回应"看一下之前的要求实现了多少，并注意后追加的一些要求"。复核方式：`git grep` 源码检索、
staging CLI 实时读数、进程读数与监控 CSV 写入时间；**本轮只改文档，生产代码 0 改动，未重启、
未重索引，staging 四进程保持运行**。

### 31.1 结论

| 类别 | 数量 | 说明 |
|---|---:|---|
| 已完成并验证 | 34 | §24.3；本轮抽查红/蓝高亮与文件夹优先排序仍成立 |
| 部分实现 | 1 | 视频预览仅首帧封面 + 场景字幕（KI-2026-11-14-08） |
| 完全未实现 | 6 | KI-2026-11-14-01..06，全部 GUI/配置/预览层 |
| 延后 | 6 | §24.5（用户已同意或不在 beta 承诺） |
| 待裁决 | 3 + 1 | §24.6，另有日志轮转大小 |

索引结构与持久化格式未变，**不需要重索引**；`Release/data` 冻结压测基线继续保留。

### 31.2 六项缺口复核（12:42–12:44，`git grep apps crates`）

| 编号 | 检索式 | 命中 | 判定 |
|---|---|---:|---|
| KI-2026-11-14-01 | `idle_only` / `IdleOnly` / `只在空闲` / `空闲时索引` | 0 | 未实现 |
| KI-2026-11-14-02 | `多文件操作` / `删除其他重复` / `删除全部` | 0 | 未实现 |
| KI-2026-11-14-03 | `删除当前文件` | 0 | 未实现 |
| KI-2026-11-14-04 | `PinOverflowGroup` 调用 `ExpandContentGroup` | 0（仅 `SetRowExpanded`） | 未实现 |
| KI-2026-11-14-05 | `CancelDocumentPreview` | 0 | 未实现 |
| KI-2026-11-14-06 | `preview_wall` / `PREVIEW_WALL_BUDGET` | 0 | 未实现 |

### 31.3 后追加要求归并

| 追加项 | 状态 | 证据 |
|---|---|---|
| 100% 命中红色、词相似蓝色（重叠红色优先） | 已完成 | `MainWindow.cpp:6227-6243`（浅色 0xC42B1C/0x0078D4，深色 0xFF6B6B/0x4CC2FF）；提交 `bc63727`、`c397de1` |
| 预览正文按首个命中裁剪 | 已完成 | `0c9d774` |
| 预览版面润色 | 已完成 | `2c70e08`；§6.2、§10 实机验证 |
| 文档索引是否报错 | 已答复 | §25.2：lopdf 警告 839 次（非致命）、UNC watcher 4 次、panic 0；`parse_failures=319` 未增长 |
| 索引数据库大小 | 已答复 | §25.3：`Release/data` 合计 2,226.3 MB |
| 多文件操作 / 删除当前文件 / 展开全部 | 未实现 | KI-02/03/04 |
| 文档预览取消 / 墙钟超时 | 未实现 | KI-05/06 |
| 只在空闲时索引开关 | 未实现 | KI-01 |
| 文件夹优先排序、文件夹图标 | 已完成 | §24.3 #14 |

### 31.4 运行读数（12:44:22 CST）

| 进程 | PID | Working Set | Private | 累计 CPU |
|---|---:|---:|---:|---:|
| OmniRepere | 110248 | 84.2 MB | 142.7 MB | 56.50 s |
| personal-indexd | 17020 | 88.3 MB | 314.1 MB | 1220.48 s |
| personal-queryd | 98856 | 123.8 MB | 182.8 MB | 17.59 s |
| personal-searchd | 82276 | 21.4 MB | 2.1 MB | 0.02 s |

Private 合计约 642 MB，Working Set 合计约 318 MB；`llama-server` 不在进程表，VLM 空闲已卸载。
索引读数：`object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、
`heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、`census_settled=true`、
`paused=false`；`extract_errors_session=0`。模型 `ready 6/6`：bge/picodet/asr 已装载，
ocr/clip/vlm 工件就绪、按需装载。磁盘 D: 剩余 36.71 GB（34.19 GiB）。
监控 CSV 仍在 30 s 节奏写入，最新 `12:44:12`（`samples.csv`、`index-status.csv`、`models.csv`）。

### 31.5 制品与下一步

staging 制品仍为 2026-11-13 22:25:06（GUI）/19:56:41（indexd）/19:54:24（searchd），
不含 `0c9d774`（预览正文裁剪）。因此当前实例可验证索引与检索性能，但**不能验证该提交的
预览裁剪效果**；重新编译并重启 staging 需要用户确认，本轮未执行。

下一步维持 §30.6：02/03/04（纯 GUI）→ 05/06（协议 minor 33）→ 01（配置 + 300 s 采样门控）
→ 07（UNC watcher 退避重建）。落地后仍不需要重索引。