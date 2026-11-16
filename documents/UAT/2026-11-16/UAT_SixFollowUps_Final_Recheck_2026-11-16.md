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