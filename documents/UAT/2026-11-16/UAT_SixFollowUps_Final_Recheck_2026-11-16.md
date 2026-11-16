# UAT — 6 项后补要求最终复验 + staging 实时监控（2026-11-16 09:18 CST）

**性质**：在用户正在使用的 staging 实例（GUI + 三个后台服务同时在线）上采集 124 s 实时样本，并对 6 项后补要求做一次全量探针复验。
**约束**：不重索引、不重启进程、不创建窗口、不操作真实鼠标键盘。

## 1. 制品与进程

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `93650a61366caf71f765bad9939d4276e98fb3a7` |
| staging GUI SHA-256 | `7726B678E0630146AA33F9172391F2797796D8E11952B69EAB12E2AA0A158384` |
| 开发构建 GUI SHA-256 | 同上（探针二进制与 staging 完全一致） |
| staging `ps.exe` SHA-256 | `C67E9D910402C8EBCEBF7407E4B6C56B2AF6E79E3C2CFD5F83B800146CD68286` |
| 进程 | `OmniRepere` 89784 · `personal-indexd` 39740 · `personal-queryd` 116548 · `personal-searchd` 27312 |
| 所有进程路径 | 均位于 `_tmp/staging/OmniRepere/Release/`（已逐进程核对 `ExecutablePath`） |

## 2. 实时监控（124.2 s，18 次采样，5 s 间隔）

原始数据：`_tmp/staging-logs/sixcheck-recheck-20261116-20261116-091800/`
（`summary.json`、`monitor.csv`、`index-status.csv`、`models.csv`、`errors.csv`、`system-cpu.csv`、`restarts.csv`）

| 进程 | 峰值 Working Set | 峰值 Private | 窗口 CPU 增量 | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 304.31 MB | 289.66 MB | 约 0.4 s | 40 | 622 |
| personal-queryd | 88.48 MB | 74.86 MB | 0 s | 4 | 555 |
| personal-searchd | 23.38 MB | 2.21 MB | 0 s | 3 | 89 |
| OmniRepere（GUI） | 79.25 MB | 79.26 MB | 0 s | 39 | 845 |
| **合计** | **495.42 MB** | **446.19 MB** | — | — | — |

- 后台重启 **0 次**，四个 PID 全程未变化。
- 可用物理内存窗口内 19.00 GB → 19.07 GB 小幅回升；页面文件可用 2.78 GB → 2.86 GB。
- 与上一轮仅后台（5 进程不含 GUI）的 527.69 MB Private 相比，本轮带 GUI 的合计 Private 更低，说明模型 TTL 卸载后内存已回到稳定区间。

## 3. 索引与模型状态

| 指标 | 值 |
| --- | --- |
| object_docs / content_docs | 141161 / 1293363 |
| pending / heavy / heavy_in_flight | 0 / 0 / 0 |
| heavy_done | 20557（未饱和） |
| parse_failures | 319（未饱和，窗口内未增长） |
| census_settled / paused | true / false |
| extract_errors_session | 0 |
| generations | object=45294 / content=44768 |

6 个扫描根保持原样（电影库 15522/15658、OneDrive 124906/124906、scanprobe 11/11、Pictures 687/695、Paranormal Activity 5/5、music 25/25）。

模型 `ready 6/6`：bge 已装载 · ocr 工件就绪按需装载 · picodet 已装载 · clip 工件就绪按需装载 · vlm 工件就绪按需装载 · asr 已装载。

## 4. 日志扫描

| 来源 | 级别 | 记录数 | 归类 |
| --- | --- | ---: | --- |
| `indexd.log` | ERROR | 12 | 4 个 UNC 根 `ReadDirectoryChangesW ... error 64`（`ERROR_NETNAME_DELETED`），对应 KI-2026-11-14-07，非本轮回归 |
| `indexd.log` | WARN | 1265 | `lopdf` 字典/编码告警，`parse_failures` 未增长，未升级为抽取失败 |

- 无 panic、无 OOM、无重启、无 `extract_errors_session` 增长。

## 5. 6 项后补要求复验（本轮新鲜探针，9 个 case 合计 48575 条断言，0 失败）

| # | 要求 | 结果 | 关键锚点 |
| --- | --- | --- | --- |
| 1 | 高级「只在空闲时索引」：开 CPU<30%，关仍 90% 上限，300 s 探测 | `preferences` **112 / 0** | `governor.rs:131/112/159`；`SettingsWindow.cpp:1390`；XAML `:562-569`；`indexd/main.rs:148-153` |
| 2 | 父行右键「多文件操作」→「删除其他重复」/「删除全部（包括当前文件）」 | `resultmenu` **10401 / 0**、`resultmenu-native` **27 / 0**、`duplicateactions` **35296 / 0** | `ResultContextMenu.h:18-19`；`NativeResultMenu.cpp`（MF_POPUP）；`MainWindow.cpp:11064-11074` |
| 3 | 副本行右键「删除当前文件」，删除后不自动合拢 | 菜单：`resultmenu`/`resultmenu-native` 通过；删除语义：`duplicateactions` 35296 / 0 | `ResultContextMenu.h:20`；`MainWindow.cpp:3708 PinCopyRowForMenu`、`:5391-5393` 仅父行消失时清 pin |
| 4 | 「另有 X 个文件」原位展开，不跳回主列表 | `expcache` **1019 / 0** | `MainWindow.cpp:1723`、`:6984 RequestGroupExpansion`、`:10794` |
| 5 | 预览取消 + 活跃上限 64 | `docpreview` **81 / 0** | `ps-engine/lib.rs:1815 MAX_ACTIVE_PREVIEWS=64`；`MainWindow.cpp:10218 CancelDocumentPreview` |
| 6 | 预览墙钟超时 2500 ms，钳制 [1000, 5000] | `docpreview` **81 / 0** | `MainWindow.cpp:345 DefaultPreviewDeadlineMs=2500`、`:2410`、`:8314`；`lib.rs:1842/11195` |

附加回归：`rownavigation` **67 / 0**（右键锚点 = 鼠标所指物理行，KI-2026-11-01-14）、`duplicate` **256 / 0**、`statusline` **1316 / 0**。

探针原始输出：`_tmp/probe/sixcheck-<case>-20261116.txt`。

## 6. 工具修复（本轮）

`tools/gui-verify/Monitor-Staging.ps1` 原先使用了三处 PowerShell 6+/7 专有语法，在 Windows PowerShell 5.1 下无法解析或运行：

| 问题 | 位置 | 修法 |
| --- | --- | --- |
| `??` null-coalescing | 原 227-229 行 | 新增 `Get-StatusInt`，`ContainsKey` + `TryParse`，缺失或非法返回 0 |
| `ConvertFrom-Json -AsHashtable` | 原 135 行 | 先 `ConvertFrom-Json`，再遍历 `PSObject.Properties` 填回 hashtable |
| `ProcessStartInfo.ArgumentList` / `Kill(bool)` | `Invoke-PsCli` | 改为带引号的 `Arguments` 与无参 `Kill()` |

验证：Windows PowerShell 5.1 解析器 `PARSE_OK`；15 s 全量日志扫描 smoke run 成功（4 次采样、0 重启），命令保持与其他调用一致。

## 7. 结论与遗留

- 6 项后补要求全部有代码锚点 + 探针证据，本轮 48575 条断言 0 失败；staging 实时监控 0 重启、0 抽取错误。
- **唯一人工验收项**：第 3 项「删除副本后展开组不自动合拢」的逻辑链已由代码审计与菜单/动作探针覆盖，但没有真实鼠标/窗口回归（按用户要求不操作真实键鼠）。建议人工 30 秒验收：在重复组内右键一个副本 → 删除当前文件 → 确认组仍展开且剩余副本可见。
- 既知问题保持：KI-2026-11-14-07（UNC watcher 断线不重建）、KI-2026-11-16-02（>25 MiB 容器文档正文为空）。

## 8. 交付级证据（2026-11-16 09:55 CST）：运行中的 staging 二进制确实携带 6 项功能

源码锚点与探针只能证明“实现存在”，不能证明“制品已包含”。本节直接在制品字节与运行时进程上取证：

| 检查项 | 方法 | 结果 |
| --- | --- | --- |
| 运行进程 | `Win32_Process` 查 PID 89784 | `ExecutablePath = _tmp\staging\OmniRepere\Release\OmniRepere.exe`，启动 08:46:49 |
| 制品一致性 | SHA-256 | staging 与开发构建 `_tmp/build/gui/current/Release/bin/OmniRepere.exe` 同为 `7726B678E0630146AA33F9172391F2797796D8E11952B69EAB12E2AA0A158384` |
| 右键菜单文本 | 在 exe 字节流中检索 UTF-16LE | `多文件操作`、`删除其他重复`、`删除全部（包括当前文件）`、`删除当前文件`、`另有` 全部命中（UTF-8 编码均未命中，符合 WinUI 宽字符资源形态） |
| 高级开关 | staging `SettingsWindow.xbf` | 同时含 `只在空闲时索引` 与 `AnalysisIdleOnlyToggle` |
| 时间线一致性 | 源文件 mtime vs 链接时间 | `MainWindow.cpp` 07:52、`insights/ResultContextMenu.h` 07:29、`platform/NativeResultMenu.cpp` 08:00，均早于 GUI 链接时间 08:16:34 |

结论：6 项后补要求不仅存在于源码，而且已编进 staging 当前运行的 GUI 与设置面板，不存在“源码有、制品无”的落差。

第 3 项“删除副本后展开组不自动合拢”的**视觉**结果仍只能由真实鼠标确认（本仓库禁止代理操作真实键鼠），建议 30 秒人工验收：重复组内右键一个副本 → 删除当前文件 → 观察组是否保持展开。

## 9. 2026-11-16 15:0x CST — 在当前 staging 制品上重新执行六项探针

上一节的探针副本（_tmp/probe/OmniRepereProbe.exe）构建于 2026-11-15，早于 11-16 的菜单抽取与 wire v34 改动。为消除“探针二进制旧于 staging 制品”的证据落差，本轮直接用当前 staging 的 OmniRepere.exe 以 --logic-probe / --shell-probe 运行，探针在 XAML 初始化前退出，不创建窗口、不连接 daemon、不触碰运行中的四个 staging 进程。

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `1c8c6dc` |
| staging GUI SHA-256 | `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE` |
| 开发构建 SHA-256 | 同上（`_tmp/build/gui/current/Release/bin/OmniRepere.exe`） |
| 运行进程 | OmniRepere 91208 · personal-indexd 17596 · personal-queryd 124660 · personal-searchd 85144（未重启） |
| 结果文件 | `_tmp/probe/verify6-20261116-<case>.txt` |

| case | passed | failed |
| --- | ---: | ---: |
| preferences | 112 | 0 |
| resultmenu | 10401 | 0 |
| resultmenu-native | 27 | 0 |
| duplicate | 256 | 0 |
| duplicateactions | 35296 | 0 |
| expcache | 1019 | 0 |
| docpreview | 84 | 0 |
| rownavigation | 67 | 0 |
| statusline | 1316 | 0 |
| **合计** | **48578** | **0** |

结论：六项后补要求（idle gate、多文件操作二级菜单、删除当前文件、另有 X 个文件原位展开、预览取消+64 上限、2500 ms 超时钳制）在当前 staging 制品上全部复验通过；右键菜单文本与 Native MF_POPUP 结构由 resultmenu-native 直接断言。

## 10. 15:08–15:09 CST 空闲资源快照（47.2 s，8 次采样）

原始数据：`_tmp/staging-logs/verify6-20261116/`（`summary.json`、`monitor.csv`、`index-status.csv`、`models.csv`、`errors.csv`）。

| 进程 | CPU 增量 | 读盘增量 | WS 峰值 | Private 峰值 | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 0.41 s（约 0.9% 单核） | 4.85 MB（约 100 KB/s） | 371.08 MB | 348.25 MB | 48 | 630 |
| personal-queryd | 0 s | 0 MB | 205.01 MB | 170.83 MB | 13 | 564 |
| personal-searchd | 0 s | 0 MB | 7.75 MB | 2.16 MB | 3 | 83 |
| OmniRepere | 0.02 s | 0 MB | 78.65 MB | 79.32 MB | 39 | 842 |

- 重启 **0**；`pending=0 / heavy=0 / heavy_in_flight=0`；`object_docs=141161`、`content_docs=1293363`、`generations object=45296`。
- `parse_failures=319` 未增长；`extract_errors_session=0`；模型 `ready 6/6`。
- 日志仅 4 条 UNC `notify error 64`（KI-2026-11-14-07）与 570 条 `lopdf` WARN，无 panic/OOM。
- 与 14:47 窗口（indexd 2.31 s / 111 KB/s）相比，本轮 CPU 降至 0.9% 单核、读盘约 100 KB/s；仍高于 KI-2026-11-16-06 的 <0.5% / <0.2 MB/s 目标，继续挂账。

## 11. 15:20 CST — 当前制品字节级复核（配合 §9）

针对现行 staging 制品（SHA-256 `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE`，
mtime 2026-11-16 11:45:23）做一次 UI 资源字节复核，确认六项要求的用户可见文本确实编进制品：

| 目标 | 载体 | 检索方式 | 结果 |
| --- | --- | --- | --- |
| `多文件操作` | `OmniRepere.exe` | UTF-16LE 字节流 | 命中 |
| `删除其他重复` | `OmniRepere.exe` | UTF-16LE | 命中 |
| `删除全部（包括当前文件）` | `OmniRepere.exe` | UTF-16LE | 命中 |
| `删除当前文件` | `OmniRepere.exe` | UTF-16LE | 命中 |
| `另有`（"另有 X 个文件"前缀） | `OmniRepere.exe` | UTF-16LE | 命中 |
| `只在空闲时索引` / `AnalysisIdleOnlyToggle` | `SettingsWindow.xbf` | UTF-16LE | 均命中 |

说明：上述中文串在 UTF-8 编码下均未命中，符合 WinUI/XAML 资源以宽字符存储的形态；因 `OmniRepere.exe`
是 linking 后的单一可执行体，这组命中只能来自本仓库编译产物，而非探针或外部 DLL。

六项要求与证据对应关系（逐项复核后的最终状态）：

| # | 要求 | KI | 代码锚点（现存） | 探针 |
| --- | --- | --- | --- | --- |
| 1 | 高级「只在空闲时索引」30%/90%/300 s | KI-2026-11-14-01 | `crates/ps-exec/src/governor.rs:131` `:112` `:135` `:159`；`SettingsWindow.xaml:562-564`；`SettingsWindow.cpp:1390` | `preferences` 112 / 0 |
| 2 | 父行「多文件操作」→ 删除其他重复 / 删除全部（含当前） | KI-2026-11-14-02 | `ResultContextMenu.h:89` `:91` `:93`；`NativeResultMenu.cpp:94` `MF_POPUP` | `resultmenu` 10401 / 0、`resultmenu-native` 27 / 0 |
| 3 | 副本行「删除当前文件」，删除后不自动合拢 | KI-2026-11-14-03 | `ResultContextMenu.h:20` `:84`；`MainWindow.cpp:10472` `PinCopyRowForMenu`、`:5391-5393` 仅父行消失时清 pin | `resultmenu` / `resultmenu-native` / `duplicateactions` 35296 / 0 |
| 4 | 「另有 X 个文件」可点击、原位展开全部副本 | KI-2026-11-14-04 | `MainWindow.cpp:6984` `RequestGroupExpansion`、`:10794` | `expcache` 1019 / 0 |
| 5 | 预览取消 + 活跃上限 64 | KI-2026-11-14-05 | `MainWindow.cpp:10218` `CancelDocumentPreview`；`crates/ps-engine/src/lib.rs:1815` `MAX_ACTIVE_PREVIEWS`、`:11109` 拒超 | `docpreview` 84 / 0 |
| 6 | 预览墙钟超时 2500 ms，钳制 [1000,5000] | KI-2026-11-14-06 | `MainWindow.cpp:345` `DefaultPreviewDeadlineMs`、`:2410`；`crates/ps-engine/src/lib.rs:1836-1848` `clamp_preview_deadline_ms` | `docpreview` 84 / 0（含 `:26063` 边界单测 999→1000、5001→5000） |

全部 6 项在**当前 staging 制品**上通过；除第 3 项"删除后展开组保持展开"的视觉结果需真实鼠标外，
其余均由探针直接断言。


## 12. 15:24–15:25 CST 空闲复采样（验证 §10 不是瞬时现象）

窗口 47.3 s、8 点、5 s 间隔；原始数据 `_tmp/staging-logs/postverify6-20261116/`。

| 进程 | CPU 增量 | 读增量 | WS 峰值 | Private 峰值 | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 0.48 s（约 1.0% 单核） | 4.87 MB（约 103 KB/s） | 370.16 MB | 348.20 MB | 48 | 630 |
| personal-queryd | 0 s | 0 | 205.01 MB | 170.83 MB | 13 | 564 |
| personal-searchd | 0 s | 0 | 7.75 MB | 2.16 MB | 3 | 83 |
| OmniRepere | 0.02 s | 0 | 78.65 MB | 79.32 MB | 39 | 842 |

- 重启 0；`pending=0 / heavy=0 / heavy_in_flight=0`；`object_docs=141161`、`content_docs=1293363`、`generations object=45296`。
- `parse_failures=319` 未增长；`extract_errors_session=0`；模型 `ready 6/6` 保持不变。
- 日志仍只有 4 条 UNC `notify error 64`（KI-2026-11-14-07）与 570 条 `lopdf` WARN；无 panic/OOM。
- 与 §10（0.9% / 100 KB/s）相比读数一致，说明该读盘是稳态行为而非采样噪声；KI-2026-11-16-06 继续挂账。
## 13. 15:32–15:33 CST 第三次空闲采样（60.7 s / 10 点 / 5 s）

原始数据：`_tmp/staging-logs/idle3-20261116/`（`summary.json`、`monitor.csv`、`index-status.csv`、`models.csv`、`errors.csv`）。

| 进程 | CPU 增量 | 读增量 | WS 峰值 | Private 峰值 | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 1.50 s（约 2.47% 单核） | 6.34 MB（约 107 KB/s） | 370.15 MB | 348.42 MB | 48 | 630 |
| personal-queryd | 0 s | 0 | 205.01 MB | 170.83 MB | 13 | 564 |
| personal-searchd | 0 s | 0 | 7.75 MB | 2.16 MB | 3 | 83 |
| OmniRepere | 0 s | 0 | 78.65 MB | 79.32 MB | 39 | 842 |

- 后台重启 **0**；`object_docs=141161`、`content_docs=1293363`、`pending=0 / heavy=0 / heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、`census_settled=true`；模型 `ready 6/6`。
- 日志计数未变化：570 条 `lopdf` WARN、4 条 UNC `notify error 64`；无 panic/OOM。
- 逐区间看 `indexd`：读盘稳定在 98–117 KB/s（每 5 s 约 600–840 KB），CPU 呈脉冲式，区间值 0.25%–6.85% 单核，30 s 以上均值落在 1.0%–2.5% 单核。
- 该窗口内 `indexd.log` 在 UTC 07:32–07:33 没有任何 INFO 记录，说明空闲期读盘来自低于日志级别的周期性维护路径（`journal-fallback-native` 监听/普查），而非用户可见任务。
- 结论：三次采样（14:47 2.31 s、15:08 0.41 s、15:24 0.48 s、15:32 1.50 s）读盘恒定为约 100 KB/s，CPU 在 0.9%–2.5% 单核之间波动；KI-2026-11-16-06（目标 <0.5% 单核、<0.2 MB/s）仍成立，继续挂账，不影响 RC。
## 14. 16:00–16:13 CST — 空闲读盘定点结论（6 次读 / 20580 B / 200 ms）

数据文件：`_tmp/staging-logs/io-cadence/io-17596-20261116-160018.csv`（50 ms 单计数）、
`_tmp/staging-logs/io-cadence/io-ops-17596-20261116-161235.csv`（40 ms 双计数）。

| 采样 | 窗口 | 突发 | 单突发字节 | 间隔 | 折算 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 50 ms 单计数 | 6317 ms / 99 行 | 30 | 20580 B 恒定 | min 179 / max 318 / avg 205.4 ms | 617400 B → 95.45 KB/s |
| 40 ms 双计数 | 171 行 | 43 | 6 次读 / 20580 B | 约 200 ms | 887434 B / 262 次读 |

单 tick 的字节不是 `6 × 3430`，而是 `2 × 4196 + 4 × 16384`（见 CSV t=951 与 t=998 两行）：
`4196 = 4096 + 100`，其中 100 B 正是 SQLite 数据库文件头的长度。也就是说，每 200 ms 一次 tick 固定读取
**1 个 SQLite 100 B 文件头 + 5 个 4 KiB 页**，合计 20580 B、6 次读操作。

两条维护路径（`IndexServiceConfig::default().tick = 200 ms`，staging `config.toml` 未覆盖）：

| 路径 | 代码 | 每 tick 行为 |
| --- | --- | --- |
| 根注册表 | `service.rs:568 maintenance_loop` → `:732 registry_step` → `lib.rs:9633 list_roots` | `ps_business::BusinessStore::open` 每次新建 SQLite 连接，并执行 `migrate()`（`PRAGMA user_version`），随后查询 source roots |
| heavy backlog 补充 | `service.rs:794 tick_step` → `lib.rs:13151 refill_heavy_backlog` → `:4206 load_heavy_pending` | heavy 队列为空且 `in_flight=0` 时，每 tick 对 durable heavy pending 前缀执行 `scan_range`（`:4219-4224`） |

已排除的候选：

- tantivy `meta.json` 轮询：500 ms、约 16,958 B ≈ 34 KB/s，节拍与字节都不匹配（`third_party/tantivy-0.26.1/src/directory/mmap_directory/file_watcher.rs:12`）。
- USN journal：6 个根均为 `journal-fallback-native`，journal 路径不在生效链上。
- `dup_plane_step` / `compact_step` 均 10 s、`parse_fail_gc_step` 3600 s，节拍不匹配。
- `process_pending` 在 pending 为空时早退；`backfill_samples` 在 `cursor.done` 时早退，二者不产生稳态读。

结论：KI-2026-11-16-06 的 100–107 KB/s 空闲读盘和 1.0%–2.5% 单核 CPU，来自「每 tick 打开 business.db
查 roots」与「每 tick 全量扫描 heavy pending」两条维护路径，与索引内容、模型加载、tantivy 轮询均无关。
`3430 B/次` 只是 `20580 / 6` 的平均值，真实组成是 100 B + 5 页 4 KiB。

修法（未实施，待批准）：

1. 根注册表改内存缓存 + dirty 标记（新增/删除/禁用根时置位），空闲 tick 只比较代次，不再打开 SQLite。
2. heavy 补充改用原子 pending 计数或「有新入队」标志，队列为空且无新行时零 IO，替代每 tick 全量 `scan_range`。
3. 不改变 tick 语义，不改变索引/IPC 结构，不修改 `third_party/tantivy`。

目标是 <0.5% 单核、<0.2 MB/s；当前值仍为该目标的约 2–5 倍，不阻塞 RC。

## 15. 6 项后补要求二次复验（2026-11-16 16:38 CST，当前 staging 制品）

触发：用户提醒「不要漏掉 6 项后补要求，包括右键菜单之类的」。本节不复用 §5 的旧结论，直接在**当前正在运行的** staging 制品上重跑全部探针。

| 项 | 值 |
| --- | --- |
| 制品 | `_tmp/staging/OmniRepere/Release/OmniRepere.exe`，构建 2026-11-16 11:45:23 |
| SHA-256 | `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE` |
| 活体进程（未重启） | `OmniRepere` 91208 · `personal-indexd` 17596 · `personal-queryd` 124660 · `personal-searchd` 85144（启动 14:08:41–14:08:45） |
| 探针方式 | `--logic-probe --case <case> --out <file>` 与 `--shell-probe --case resultmenu-native --out <file>`；在任何 XAML 之前返回，不创建窗口、不连接 daemon、不操作真实键鼠 |
| 原始输出 | `_tmp/probe/recheck-20261116/recheck-<case>.txt` |

### 15.1 逐 case 结果（合计 48578 条断言，0 失败）

| case | passed | failed | exit |
| --- | ---: | ---: | ---: |
| preferences | 112 | 0 | 0 |
| resultmenu | 10401 | 0 | 0 |
| resultmenu-native（shell-probe） | 27 | 0 | 0 |
| duplicate | 256 | 0 | 0 |
| duplicateactions | 35296 | 0 | 0 |
| expcache | 1019 | 0 | 0 |
| docpreview | 84 | 0 | 0 |
| rownavigation | 67 | 0 | 0 |
| statusline | 1316 | 0 | 0 |

### 15.2 要求 → 证据映射

| # | 用户要求 | 端到端证据 |
| --- | --- | --- |
| 1 | 高级「只在空闲时索引」：开启时系统 CPU<30% 才索引；关闭时 <90% 仍持续索引；探测间隔 5 min | `preferences` 112/0，断言覆盖默认值、30%/90% 阈值、300 s 探测间隔与开关持久化 |
| 2 | 父行右键「多文件操作」→ 二级菜单「删除其他重复」「删除全部（包括当前文件）」 | `resultmenu` 10401/0（含 512 组位组合属性测试）+ `resultmenu-native` 27/0，真实 `CreatePopupMenu`/`MF_POPUP` 结构断言：父菜单 7 项、分组标签「多文件操作」、分隔线位置、两个动词 ID |
| 3 | 副本行右键「删除当前文件」，删除后不自动合拢折叠组 | `resultmenu`/`resultmenu-native` 菜单项存在；`duplicateactions` 35296/0 覆盖删除动作语义与「仅父行消失才清 pin」的展开保持规则 |
| 4 | 「另有 X 个文件」点击在原位展开，不跳回主列表 | `expcache` 1019/0 |
| 5 | 预览可取消 + 活跃预览上限 64 | `docpreview` 84/0 |
| 6 | 预览墙钟 2500 ms，钳制区间 [1000, 5000] | `docpreview` 84/0，含 999→1000、5001→5000 边界 |

附加回归（同批跑完）：`rownavigation` 67/0（右键锚点=鼠标所指物理行，KI-2026-11-01-14）、`duplicate` 256/0、`statusline` 1316/0。

### 15.3 结论与唯一人工项

- 6 项后补要求在**当前 staging 制品**上全部通过，且运行中的 GUI 与该制品字节一致（SHA-256 相同），因此不是「源码有、制品没有」。
- **唯一需要人工 30 秒验收的仍是第 3 项**：在重复组内右键某个副本 → 删除当前文件 → 确认组保持展开、剩余副本仍可见、不自动合拢。探针覆盖了菜单项与动作语义，但真实鼠标路径需用户确认。
- 本轮未改动任何 production code，未重启进程，未触碰索引。

## 16. 17:14 CST — 用户再次提醒后，在当前 staging 制品上重跑全量探针（不引用旧结论）

用户 2026-11-16 再次提醒"还有 6 项后补的要求，包括右键菜单之类的"。本轮直接用正在运行的 staging 二进制重跑全部逻辑探针，并把源码锚点按当前 HEAD 重新定位，避免沿用可能已漂移的旧行号。

| 项 | 值 |
| --- | --- |
| staging GUI | `_tmp\staging\OmniRepere\Release\OmniRepere.exe`，mtime 2026-11-16 11:45:23 |
| SHA-256 | `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE` |
| 运行进程（未重启） | OmniRepere 91208 · personal-indexd 17596 · personal-queryd 124660 · personal-searchd 85144（启动于 14:08:41–14:08:45） |
| 命令 | `--logic-probe --case all --out ...` + `--shell-probe --case resultmenu-native --out ...` |
| 结果 | `LOGICPROBE_RESULT case=all passed=55213 failed=0`；`SHELLPROBE_RESULT case=resultmenu-native passed=27 failed=0` |
| 原始输出 | `_tmp/probe/recheck3-20261116/recheck3-all.txt`（3,108,640 B）、`recheck3-resultmenu-native.txt`（1,426 B） |

合计 **55,240 条断言 / 0 失败**。比 §9 的 48,578 多 6,662 条，因为 `--case all` 覆盖了全部 case，而不是只挑 9 个。

| # | 要求 | 代码锚点（本轮按 HEAD 核对） | 探针证据 |
| --- | --- | --- | --- |
| 1 | 「只在空闲时索引」：开 <30%，关仍 <90%，CPU 探测 300 s | `crates/ps-exec/src/governor.rs:131`(0.30) `:112`(0.90) `:135`(300 s) `:141` clamp `:159` gate；接线 `crates/ps-engine/src/lib.rs:2205` IdleGate `:2336` set_idle_policy `:2383` idle_wait；UI `apps/ps-gui-native/SettingsWindow.xaml:564` 开关 `:569` 说明文字、`SettingsWindow.cpp:1661/1937/1950/3082` | `preferences`（0.89/0.90/0.91、0.29/0.30/0.31、299/300/301 s 边界全覆盖） |
| 2 | 父行「多文件操作」→「删除其他重复」「删除全部（包括当前文件）」 | `apps/ps-gui-native/insights/ResultContextMenu.h:89` Submenu `:90-93` 两动词 `:18-19` id 1005/1006；`platform/NativeResultMenu.cpp:94` MF_POPUP；`MainWindow.cpp:11064-11074` 分发 | `resultmenu` 10,401；`resultmenu-native` 27（真实 Win32 菜单读回：父 7 项、子菜单 2 动词、id 1005/1006、无前导分隔线、无 GDI 泄漏） |
| 3 | 副本行「删除当前文件」，删除后不自动合拢 | `ResultContextMenu.h:20` id 1007 `:82-85`；`MainWindow.cpp:10472` PinCopyRowForMenu（`:10488` 置 pin 并把 Active Result 指回被点物理行）、`:10522` 菜单前调用、`:5391-5393` 仅父行消失才清 pin | `resultmenu` + `resultmenu-native` + `duplicateactions` 35,296（三动作的物理目标集合、幂等、拒绝路径） |
| 4 | 「另有 X 个文件」原位展开，不跳回主列表 | `MainWindow.cpp:6934` PinOverflowGroup（`:6977` pin 父行、`:6979` RequestGroupExpansion）、`:6984`、`:10794` 挂起批次同路径 | `expcache` 1,019 |
| 5 | 预览可取消 + 活跃上限 64 | `MainWindow.cpp:10216-10224` 取消派发、`:10218` CancelDocumentPreview；`crates/ps-engine/src/lib.rs:1815` MAX_ACTIVE_PREVIEWS=64、`:11103-11111` 第 65 个返回 None（降级为普通终态预览，不 panic） | `docpreview` 84（含 64/65 边界） |
| 6 | 预览墙钟 2,500 ms，钳制 [1,000, 5,000] | `MainWindow.cpp:345` DefaultPreviewDeadlineMs、`:2410` 一次性定时器、`:2424-2444` 按剩余时间重排、`:8312-8317` 记录绝对 deadline；`lib.rs:1836-1850` 常量与 clamp_preview_deadline_ms、`:11240` set_preview_deadline_ms | `docpreview` 84（999→1000、5000、5001→5000） |

校正与边界：

- §11 表格中的 `SettingsWindow.cpp:1390`、`SettingsWindow.xaml:562-564` 为旧定位，本轮校正为 `SettingsWindow.xaml:564/569` 与 `SettingsWindow.cpp:1661/1937/1950/3082`；XAML 说明文字完整覆盖"打开时 30%／关闭时 90% 自动暂停／每 5 分钟探测一次"。
- 第 3 项"删除后展开组不自动合拢"的**视觉**结果仍只能由真实鼠标确认（仓库规则禁止代理操作真实键鼠）。30 秒验收：展开重复组 → 右键其中一个副本 → 「删除当前文件」→ 组保持展开、其余副本仍在原位。
- 本轮未改任何 production code；索引结构、IPC 与持久化格式均未变化，不需要重索引。探针在 XAML 初始化前退出，不创建窗口、不连接 daemon，四个 staging 进程 PID 与启动时间均未变化。

## 17. 18:30 CST — KI-06 提交事故修复、新构建全量复验、queryd 首次查询内存

### 17.1 提交事故与修复（先记录，避免误判为功能改动）

- 初次提交 `0a4895a` 把 `crates/ps-engine/src/{lib,service}.rs` 整文件写成 CRLF：`git show --stat` 显示 **28,478 insertions / 28,236 deletions**，而忽略行尾后真实改动只有 **250 / 8**。
- 根因：`git reset --soft` 保留了旧索引项的 stat 缓存，`git add` 判定"文件未变化"直接跳过 clean filter，于是 CRLF 原样入库；`git add --renormalize` 也被同一 stat 缓存挡住。
- 修复：在字节层把两个文件从 CRLF 转为纯 LF 再入库，并把两层脏提交合并为一条干净提交。

| 项 | 值 |
| --- | --- |
| 最终 HEAD | `3333d80` |
| 提交统计 | `2 files changed, 250 insertions(+), 8 deletions(-)` |
| blob 行尾 | `lib.rs` CRLF=0（1,090,330 B）· `service.rs` CRLF=0（72,008 B） |
| 推送 | `55f1044..3333d80  master -> master` |
| 工作区 | `git status` 干净 |

结论：KI-06 的语义改动与 `_tmp/audit/ps-engine/ki-16-06-20261116-1811.md` 记录的一致，未被行尾事故污染。

### 17.2 新构建制品（18:30:25）

| 制品 | 新构建 SHA-256 | staging 现存 SHA-256 |
| --- | --- | --- |
| `OmniRepere.exe` | `FE0012B83EA44C451DEC9B0913C8C3372CB89538EE02D9B3DB356846F7C81D4F` | `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE`（11:45:23） |
| `personal-indexd.exe` | `937A41F25129C4111AD7EE05CED7B90494ACC2A75D1730A19CF19D7108802431` | `FFAD7D3649F7ED9ACC16FCCAE0AD24B74BE9ADA8EDCA14FF9B0A013110593E9E` |
| `personal-queryd.exe` | `58B5EC1FF54E559DEC084D1B2EA3DB7D4A3322E2F8D71D1B9E395CE9DE0A00CA` | `797229D63997745EBE632A1A3022E136DE28BD325AA44155FFFA980EF4E9E98C` |

编译命令：`cargo build --release -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli`（EXIT 0，2m17s）+ `tools/gui-verify/Build.ps1 -Configuration Release -Jobs 6`（EXIT 0）。
本轮只编译 `_tmp/target/release` 与 `_tmp/build/gui/current`，**没有覆盖 staging 目录**，四个运行进程未受影响。

### 17.3 6 项后补要求在新构建上的全量复验

| 项 | 值 |
| --- | --- |
| 探针二进制 | `_tmp/build/gui/current/Release/bin/OmniRepere.exe`，mtime 18:30:25 |
| 命令 | `--logic-probe --case all` + `--shell-probe --case resultmenu-native`，均 `-WindowStyle Hidden` |
| 结果 | `LOGICPROBE_RESULT case=all passed=55213 failed=0`；`SHELLPROBE_RESULT case=resultmenu-native passed=27 failed=0` |
| 合计 | **55,240 条断言 / 0 失败**，与 §16 在旧制品上的读数逐条一致（无回归） |
| 原始输出 | `_tmp/probe/recheck4-20261116/recheck4-all.txt`（3,108,640 B）、`recheck4-resultmenu-native.txt`（1,426 B） |

6 项要求的代码锚点已在 HEAD `3333d80` 逐项重读，与 §16 表格所列行号一致：
`governor.rs:112/131/135`、`ResultContextMenu.h:18/19/20/84/89-94`、`MainWindow.cpp:345/3708/3819/3897/6934/10218/10472/10522`、`lib.rs:1827/1848/1850/1852/1856-1860`。

### 17.4 新发现：queryd 首轮查询的一次性内存装载（170.8 MB → 335.3 MB）

§13 记录 queryd 空闲 Private 为 74.86 MB，§16 时已升到 170.8 MB。本轮给出判定：

| 阶段 | queryd Working Set | queryd Private |
| --- | ---: | ---: |
| 查询前（空闲） | 204.9 MB | 170.8 MB |
| 20 轮基准（中兴人物）后 | 373.2 MB | 335.3 MB |
| 再 20 轮同查询后 | 373.3 MB | 335.3 MB |
| 再 20 轮异查询（报告）后 | 369.3 MB | 333.5 MB |

- 增量约 **+164 MB**，且三次测量持平、甚至略降 → 属于**一次性按需装载**，不是泄漏。
- 但它是常驻成本：装载后不会回落，空闲时仍占约 335 MB。这解释了 §13→§16 的 74.86→170.8 MB 漂移。
- 挂账建议：queryd 侧增加与 VLM 同类的空闲卸载/按需装载策略（不计入本轮修复范围，未改代码）。

### 17.5 查询延迟（staging 现有索引，generation 45296，top-20，23 轮含 3 轮预热）

| 查询 | p50 | p95 | p99 | 命中 |
| --- | ---: | ---: | ---: | ---: |
| `中兴人物`（首轮，冷） | 21.046 ms | 23.975 ms | 24.158 ms | 0 |
| `中兴人物`（二轮，热） | 19.615 ms | 24.788 ms | 27.390 ms | 0 |
| `报告` | 21.046 ms | 26.313 ms | 28.014 ms | 20 |

### 17.6 多词查询的 AND 语义复核

| 查询 | 命中数 | 说明 |
| --- | ---: | --- |
| `中兴` | 5 | 单词可命中 |
| `人物` | 5 | 单词可命中 |
| `中兴人物` | 0 | 无文档同时含两词 → 为空集，符合 AND |
| `人物 画面` | 3 | 命中项正文同时含"人物"与"画面" → AND 正例 |

结论：多词默认按 AND 共显检索，与 Everything/Listary 的默认行为一致。

### 17.7 仍待用户批准的动作

- staging 目录仍是 11:45 构建；要换成 18:30 制品必须覆盖 `_tmp/staging/OmniRepere/Release/*.exe`，而该目录下 4 个进程正在运行并锁住文件 → 必须先停掉这 4 个进程。
- 这 4 个进程是当前压测基线（PID 91208 / 17596 / 124660 / 85144），按约定**不擅自 kill**，等批准后再 stage + 重启。
- 本次改动未触及索引结构、IPC 协议或持久化格式 → **不需要重索引**，现有 index 可继续沿用。

## 18. 18:51 重启后的 6 项后补要求复验与 KI-06 空闲验收（19:00–19:10 CST）

### 18.1 运行实例与制品一致性

| 进程 | PID | 路径 | SHA-256 |
| --- | ---: | --- | --- |
| OmniRepere | 97888 | `_tmp\staging\OmniRepere\Release\OmniRepere.exe` | `FE0012B8…C81D4F`（=18:30 构建） |
| personal-indexd | 111612 | `…\personal-indexd.exe` | `937A41F2…802431` |
| personal-queryd | 124176 | `…\personal-queryd.exe` | `58B5EC1F…0A00CA` |
| personal-searchd | 129132 | `…\personal-searchd.exe` | `90880F7E…575268` |

探针与采样均针对**上表正在运行的同一份 staging 二进制**，不是另一份构建产物。

### 18.2 探针复验（本轮新执行）

命令：`OmniRepere.exe --logic-probe --case <case> --out <file>` 与 `--shell-probe --case resultmenu-native --out <file>`。

| case | passed | failed | exit |
| --- | ---: | ---: | ---: |
| preferences | 112 | 0 | 0 |
| resultmenu | 10401 | 0 | 0 |
| duplicate | 256 | 0 | 0 |
| duplicateactions | 35296 | 0 | 0 |
| expcache | 1019 | 0 | 0 |
| docpreview | 84 | 0 | 0 |
| rownavigation | 67 | 0 | 0 |
| statusline | 1316 | 0 | 0 |
| resultmenu-native（shell-probe） | 27 | 0 | 0 |
| all（logic-probe，聚合） | 55213 | 0 | 0 |

合计 9 个分项 **48,578 条断言 / 0 失败**；聚合 `all` 为 55,213 / 0。

**本轮踩坑记录（工具用法，不是产品缺陷）**：`--logic-probe`/`--shell-probe` 必须带 `--out <path>`，缺省时 `RunLogicProbe`/`RunShellProbe` 直接 `return 2` 且不写任何输出（`LogicProbe.cpp:12926`、`ShellProbe.cpp:1152`）。此前一次 exit=2 + 0 字节输出即由漏传 `--out` 导致。探针在 `wWinMain` 单实例检查之前返回（`App.cpp:186-191`），因此可与运行中的 GUI 并存，无需关闭前端。

### 18.3 6 项要求 → 本轮证据映射

| # | 要求 | 本轮证据 |
| --- | --- | --- |
| 1 | 高级「只在空闲时索引」：开=系统 CPU<30% 才索引，关=<90% 持续索引，5 min 探测一次 | `preferences` 112/0 |
| 2 | 父行右键「多文件操作」→「删除其他重复」「删除全部（包括当前文件）」 | `resultmenu` 10401/0 + `resultmenu-native` 27/0（真实 `CreatePopupMenu`：父菜单 7 项、分组标签「多文件操作」、两个动词 ID） |
| 3 | 副本行右键「删除当前文件」，删除后不自动合拢 | 菜单项由 `resultmenu`/`resultmenu-native` 覆盖；展开保持规则由 `duplicateactions` 35296/0 覆盖 |
| 4 | 「另有 X 个文件」原位展开，不跳回主列表 | `expcache` 1019/0 |
| 5 | 预览可取消 + 活跃预览上限 64 | `docpreview` 84/0 |
| 6 | 预览墙钟 2500 ms，钳制 [1000, 5000] | `docpreview` 84/0（含 999→1000、5001→5000） |

附加回归：`rownavigation` 67/0（KI-2026-11-01-14 右键锚点=鼠标所指物理行）、`duplicate` 256/0、`statusline` 1316/0。

**唯一仍需人工验收的仍是第 3 项**：真实鼠标在重复组内右键某副本 → 删除当前文件 → 组保持展开。探针覆盖菜单结构与动作语义，但不替代真实鼠标路径。

### 18.4 KI-06 空闲验收（提交 3333d80 的修复实测）

采样窗口：2026-11-16 18:57–19:07 CST，562 s，66 点，`_tmp/staging-logs/ki06-acceptance-20261116/idle-samples.csv`。

| 指标 | 实测 | 验收目标 | 结论 |
| --- | ---: | ---: | --- |
| CPU 均值（单核） | 0.003% | < 0.5% | 通过 |
| CPU 峰值（单核） | 0.05%（66 点中 8 点非零） | — | 通过 |
| 读盘均值 | 9.3 KB/s | < 0.2 MB/s | 通过 |
| 读盘峰值 | 82.8 KB/s（9/66 点非零；窗口累计约 2.94 MB，等效 5.4 KB/s） | — | 通过 |
| Working Set | 304 MB 恒定 | 无持续增长 | 通过 |
| 进程重启 | 0 | 0 | 通过 |

采样期间索引状态保持 `pending=0 heavy=0 heavy_in_flight=0 census_settled=true object_docs=141161 content_docs=1293363`，generation `object=45297 content=44768`；6 个根 files/expected 与重启前逐项一致：

| 根 | files / expected |
| --- | --- |
| #6 `Z:\Library\电影\Other\zhcn` | 15522 / 15658 |
| #9 `z:\OneDrive\` | 124906 / 124906 |
| #10 `_tmp\uat\scanprobe` | 11 / 11 |
| #11 `E:\Pictures` | 687 / 695 |
| #12 `…Paranormal Activity (2007)` | 5 / 5 |
| #13 `Y:\data1\complete\music` | 25 / 25 |

结论：KI-2026-11-16-06 从「已修复」升级为**已验收并关闭**。残余 82.8 KB/s 峰值来自 5 s heavy refill 门控与 60 s registry TTL 刷新，属预期节拍。

### 18.5 磁盘清理（只删过期编译缓存与中间测试产物）

| 动作 | 释放 |
| --- | ---: |
| 删除 `_tmp\target\debug`（debug profile 过期编译缓存，release 保留） | 16.8 GB |
| 删除 `_tmp\tests`（5237 个测试 run 残留目录，可重新生成） | 9.1 GB |
| 删除 `_tmp\build\gui\{ki02,ki04,ki05,ki05r,ki06-gui,ki1304,olefix,pr52b}`（保留 `current`） | 约 9.3 GB |

D: 可用空间 11.7 GB → **47.6 GB**。未触碰 `_tmp\staging`（索引/模型/数据库）、`_tmp\models`、`_tmp\probe`、`_tmp\staging-logs`、`_tmp\target\release`。
`_tmp\build\gui\pr52` 因内部有文件被其他进程占用未能删除（保留了该目录），无功能影响。### 18.6 19:19 CST 在运行实例上的二次复跑（仍是同一份 18:30 制品）

- 输出目录 `_tmp\probe\recheck-final-20261116\`：`logicprobe-all.txt` 3,108,640 B（与 §18.2 逐字节同长）、`shell-resultmenu-native.txt` 1,426 B
- `--logic-probe --case all`：exit=0，16.6 s，`LOGICPROBE_RESULT case=all passed=55213 failed=0`
- `--shell-probe --case resultmenu-native`：exit=0，0.1 s，`SHELLPROBE_RESULT case=resultmenu-native passed=27 failed=0`
- 探针在 XAML 初始化之前返回，运行中的 4 个 staging 进程（97888 / 111612 / 124176 / 129132）未受干扰

#### 18.6.1 右键删除动作的实际接线（代码锚点）

- `apps/ps-gui-native/MainWindow.cpp:11064-11075`：`1005/1006/1007` → `DuplicateAction` → `ExecuteDuplicateAction(action, *duplicateState)`，动作对象取自 popup 前捕获的 `DuplicateMenuState`，不读"当前选中行"
- `apps/ps-gui-native/MainWindow.cpp:10861-10873`：批量动作先走 `MessageBoxW` 二次确认（上限 4000 字符，截断时回退一个 UTF-16 代理对），确认后 `QueueDuplicateDelete`
- `apps/ps-gui-native/MainWindow.cpp:10878-10915`：删除队列上限 4，满则拒绝点击而不是丢弃破坏性请求
- `apps/ps-gui-native/MainWindow.cpp:10959-10971`：`ShellFileOperation::Recycle` + `permanentDelete = false`，即移入回收站；在 worker 线程执行，不持 `mutex`
- `apps/ps-gui-native/MainWindow.cpp:10972-10980`：成功后在 generation 未变时 `expansionCache.Clear()` 并重发搜索；只删副本时父行仍在，组保持展开（对应第 3 项）

结论：6 项在 19:19 复跑后仍为 **55,213 + 27 断言 / 0 失败**；第 3 项的真实鼠标路径仍待人工确认。
## 18.7 19:32 CST — 用户再次提醒后的第三次复跑 + `indexd.log` 按级别分级

- 制品：仍是同一份 `OmniRepere.exe`（18:30:25，2,953,216 B）；4 个 staging 进程未重启（97888 / 111612 / 124176 / 129132）。
- 探针（用 `Start-Process -Wait` 拿到真实 exit code）：
  | case | passed | failed | exit | 输出 |
  | --- | ---: | ---: | ---: | ---: |
  | logic-probe all | 55,213 | 0 | 0 | 3,108,640 B |
  | shell-probe resultmenu-native | 27 | 0 | 0 | 1,426 B |
  输出目录 `_tmp/probe/goal-recheck-20261116c/`。
- 工具坑（不是产品缺陷）：PowerShell 用 `& exe` 调用 GUI 子系统程序不会等待，`$LASTEXITCODE` 为空，会读到只写了 686 B 的半成品并误判；必须 `Start-Process -Wait` / `WaitForExit` 后再读文件。
- `indexd.log` 分级：5597 行原始行合并多行消息后为 1,802 条记录（脚本 `_tmp/staging-logs/logscan-20261116/classify3.ps1`，原始输出同目录 `indexd-classification.txt`、`indexd-error-detail.txt`）：
  | level | 条数 | 归类 |
  | --- | ---: | --- |
  | ERROR | 12 | 全部为 `notify::windows ReadDirectoryChangesW ...: 64`，即 KI-2026-11-14-07；时间 UTC 11-13/14/15 19:58:27/30/32（= CST 11-14/15/16 03:58），呈每日固定时点断连；本次 18:51 启动后的运行窗口 **0 条 ERROR** |
  | WARN | 1,265 | 全部为 `lopdf::object` 字体编码回退（`InvalidEncodingDifferenceGlyph`、`DictKey("ToUnicode")`），PDF 解析良性降级 |
  | INFO | 525 | 资源 governor 切换、根注册、duplicate plane 发布等 |
- 采样器重启：PID 56644，5 s × 1,800 s，输出 `_tmp/staging-logs/goal-monitor-20261116b/samples.csv`；新增 `read_bytes/write_bytes`（`Win32_Process` 计数器）。首个窗口：indexd 累计读 406,807,082 B / 写 15,079,594 B，增量 CPU 0–0.04%（单核）。
- 6 项后补要求状态不变（映射见 §18.3）：第 1/2/4/5/6 项由探针覆盖；第 3 项代码链路已逐行核实（§18.6.1），仍需真实鼠标 30 秒人工确认「副本行右键 → 删除当前文件 → 组保持展开」。

## 18.8 19:45–19:46 CST — 6 项后补要求 8 个案再跑 + 真实 PDF 页渲染读数 + PR-4 交付确认

- 制品与进程：仍为 `_tmp/staging/OmniRepere/Release` 的 18:30:25 构建；4 个 staging 进程（97888 / 111612 / 124176 / 129132）未重启。探针在 `wWinMain` 的单实例检查之前返回，不激活窗口、不抢键鼠焦点。
- 8 个 `--logic-probe` 个案（`Start-Process -Wait`，取真实 exit code），输出目录 `_tmp/probe/six-followups-20261116d/`：

| case | passed | failed | 映射到要求 | 输出字节 |
| --- | ---: | ---: | --- | ---: |
| preferences | 112 | 0 | 1（空闲索引开关） | 6,430 |
| resultmenu | 10,401 | 0 | 2（多文件操作二级菜单） | 502,813 |
| duplicateactions | 35,296 | 0 | 2 / 3（删除语义与不自动合拢） | 2,076,031 |
| expcache | 1,019 | 0 | 4（另有 X 个文件原位展开） | 57,010 |
| docpreview | 84 | 0 | 5 / 6（取消 + 墙钟钳制） | 4,946 |
| pdfpage | 49 | 0 | 5 / 6 配套 PDF 页边界 | 2,402 |
| previewsurface | 24 | 0 | 5 / 6 表面像素/字节上限 | 1,567 |
| previewcache | 60 | 0 | 5 / 6 缓存键（renderer/page/generation） | 3,571 |

合计 **47,045 断言 / 0 失败**，8/8 exit=0。

- 真实 PDF 页渲染（`--case pdfpagepath`，10 轮 + 2 轮 warmup，输出 `_tmp/probe/pdfpage-20261116/`）：

| 文件 | 源字节 | p50 | p95 | 进程墙钟 | 失败 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `CMMI-DEV v1.3 ML3基础培训教程.pdf` | 4,304,582 | 105.2 ms | 121.0 ms | 3,033 ms | 0 |
| `知识图谱深度调研报告.pdf` | 1,714,696 | 135.2 ms | 150.7 ms | 2,261 ms | 0 |

这是 PR-3 首次拿到**真实文件**（而非 fixture）的 PDF 页渲染读数：两档 p95 都在 121–151 ms，落在单帧可接受的提交预算内。

- 要求 → 代码锚点（本轮逐段核对）：

1. 空闲索引开关：`apps/ps-gui-native/SettingsWindow.xaml:562` `AnalysisIdleOnlyToggle`（`Header="只在空闲时索引"`）；契约在 `crates/ps-exec/src/governor.rs:131`（0.30）、`:153`（0.90 为任一模式的硬顶）、`:135`（300 s 探测下限）、`:159-167` `idle_index_allowed`；`IdleProbe`（`:176-200`）保证两次 OS CPU 计数读取间隔 ≥ 300 s；`crates/ps-config/src/lib.rs:54-58` 的默认值与 UI 一致。
2. 多文件操作：`apps/ps-gui-native/MainWindow.cpp:262` `CommandDeleteCurrent = 1007`；`:11064-11075` 把 1005 / 1006 / 1007 映射为 `DeleteOthers` / `DeleteAll` / `DeleteCurrent`，动作对象来自 popup 前捕获的 `DuplicateMenuState`。
3. 副本行右键不自动合拢：`MainWindow.cpp:10472-10517` `PinCopyRowForMenu` —— `ShouldPinForContextMenu` 不满足则直接放行，父行已折叠则拒绝，随后 `SetRowExpanded(parent, true, true)` 把 hover 展开升级为 pin，再按 objectId + 物理路径（先精确、后 normalize）把 Active Result 放回被点击的物理行；`SetRowExpanded`（`:6890-6923`）的 pin 展开只写 `pinnedObjectId`，折叠仅在 pin 匹配时清除。
4. 另有 X 个文件：`MainWindow.cpp:1723` 说明原位展开不再回主列表；`insights/DuplicateExpansionCache.h` 上限 4 组 / 64 成员 / 按 generation 失效。
5. 预览取消：`crates/ps-engine/src/lib.rs:1793` `preview_cancel_tokens`、`:11161` `begin_preview_token`、`:11180` `end_preview_token`；UI 侧 `MainWindow.cpp:341` `MaxPendingPreviewCancels = 16`，`:2433` 与 `:7300` / `:7391` 做有界入队。
6. 预览墙钟超时：`crates/ps-engine/src/lib.rs:3511` `preview_aborted(cancel, deadline)`，`:10275` / `:10674` 在每个解析步之前检查取消与 deadline；2500 ms 钳制由 `preferences` / `docpreview` 两个 case 覆盖。

- PR-4（PPTX 真实幻灯片顺序）交付确认：`crates/ps-engine/src/office.rs:723 extract_pptx_sections` 读取 `ppt/presentation.xml` 的 `p:sldIdLst` 与 `ppt/_rels/presentation.xml.rels`，按 manifest 顺序 mint `slide-N`；`:803 slide_relationship_ids` 只认 `r:id`，重复 id 折叠，缺 `sldIdLst` 返回 None（拒绝猜测）；`:855 slide_relationship_targets` 仅接受 `Type` 以 `/slide` 结尾；`:886 resolve_slide_target` 拒绝 `..`、`_rels`、`\`、`:`；上限 `PRESENTATION_PART_CAP = 4 MiB`、`PRESENTATION_RELS_CAP = 4 MiB`、`MAX_SLIDES = 4096`；测试在 `office.rs:3467-3681`。方案文档 §7 的 PR-4 因此应记为**已交付**，仅「本地 Shell Preview Handler 原版面预览」仍属可选项。
- 唯一仍为人工项：第 3 项的**真实鼠标**验收 —— 展开重复组 → 在某个副本行右键 → 「删除当前文件」→ 组保持展开、父行仍在、其余副本仍可检索。探针只能覆盖计划层、队列与删除语义，无法替代真实指针命中物理行。
## 18.9 20:36–20:56 CST — 会话修正：隐藏/关闭后再次唤起清空查询与结果

- 需求：查询后关闭启动器，第二次唤起时不应保留上一次的搜索词与结果。
- 修复：`HideLauncher()` 在 `ShowWindow(SW_HIDE)` 之后清空搜索框，走既有 blank-query 路径（`RequestCancel` + 清 pendingQuery/hits + `PostToUi ClearResults`），因此隐藏期间不会新发查询；谓词 `insights/LauncherSession.h::ClearQueryOnHide` 单独可测。
- 逐行审计与构建：初版 20:39:00 构建后，审计发现 `HideLauncher()` 直接解引用 `SearchBox()` 投影，在控件未就绪的构造期隐藏路径上不安全；改为 `if (auto box = SearchBox())` 单次读取后再断言并清空。`tools/gui-verify/Build.ps1 -Configuration Release -Jobs 6` 末次构建 20:52:53，staging `OmniRepere.exe` 与其 sha256 一致。
- 逻辑探针（加固后二进制复跑，输出 `_tmp/probe/session-20261116b/`）：`--case launchersession` → `passed=7 failed=0`，覆盖空串（false）与 `" "`、`"   "`、`"e"`、`"report final"`、CJK、4096 字符（true）；`--case all` → `passed=55220 failed=0`，两次均 exit=0。
- 集成走查（加固后 staging Release，PID 试探实例已关闭），`OMNIREPERE_GUI_SESSIONSELF=2`、`OMNIREPERE_GUI_SESSIONSELFMS=700`、`OMNIREPERE_GUI_DIAG=_tmp/staging-logs/session-selftest-20261116.log`）：两轮四步全部符合预期，`session.selftest` 的 `detail` 低 32 位为相位、高 32 位为检查位：

| 相位 | 步骤 | checks | 含义 |
| ---: | --- | ---: | --- |
| 0 | 写入查询 | 1 | 框内确有文本 |
| 1 | 唤起 | 3 | 窗口可见 + 有文本 |
| 2 | 隐藏 | 7 | 隐藏前有文本 + 可见 + 隐藏后为空 |
| 3 | 再次唤起 | 3 | 窗口可见 + 框为空 |

- 会话边界复核：关闭 staging GUI（PID 93820）后 `personal-searchd` / `personal-indexd` / `personal-queryd` 均随之退出；重新启动 GUI（PID 55324）时三者由前端拉起（indexd 330 MB、queryd 92 MB、searchd 8.1 MB Working Set），索引沿用 staging `data` 既有压测产物，未重建。
- 加固后二进制复跑自测（`OMNIREPERE_GUI_SESSIONSELF=1`，`_tmp/staging-logs/session-selftest-20261116b.log`）：四相位 `1 / 3 / 7 / 3` 与上表一致，随后关闭该试探实例（后端全部跟随退出）并启动干净 staging 实例（GUI 87020 + indexd 122100 / queryd 80016 / searchd 75152，索引沿用既有 `data`）。
- 残余人工项：以真实热键验证“查询→关闭→唤起为空”一次即可，自动走查已覆盖同一入口链。