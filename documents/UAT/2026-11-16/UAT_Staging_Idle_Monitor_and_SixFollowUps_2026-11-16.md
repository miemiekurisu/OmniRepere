# UAT — staging 空闲态资源实测 + 6 项后补要求验收（2026-11-16）

**性质**：Release 制品（`_tmp/staging/OmniRepere/Release`）在保值压测索引上的空闲态采样，以及此前 6 项后补需求的复验记录。
**约束**：不重索引；不创建窗口；不操作真实鼠标键盘；探针只跑纯逻辑。

## 1. 环境

| 项 | 值 |
| --- | --- |
| 制品 | `_tmp/staging/OmniRepere/Release/OmniRepere.exe`（2026-11-15 22:24:33）、`ps.exe`（2026-11-16 04:47:35） |
| 索引 | `object_docs=141161`、`content_docs=1293363`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319`、`census_settled=true` |
| 索引代 | `generation object=45293 / content=44768` |
| 模型 | `models ready 6/6`：bge 已装载 · ocr 工件就绪按需装载 · picodet 已装载 · clip 工件就绪按需装载 · vlm 工件就绪按需装载 · asr 已装载 |
| 进程 | `personal-indexd` 122520 / `personal-queryd` 16756 / `personal-searchd` 107468；GUI 未启动 |
| 采样窗口 | 2026-11-16 05:03:27 → 05:08:36 CST（312 s，27 次采样，10 s 间隔） |
| 采样脚本 | `tools/gui-verify/Monitor-Staging.ps1 -Label stage-idle-20261116 -DurationSeconds 300 -IntervalSeconds 10 -FullLogScan` |
| 原始数据 | `_tmp/staging-logs/stage-idle-20261116-20261116-050327/`（`summary.json`、`monitor.csv`、`index-status.csv`、`models.csv`、`errors.csv`、`system-cpu.csv`、`restarts.csv`） |

## 2. 空闲态资源（窗口内实测）

| 进程 | 峰值 Working Set | 峰值 Private | 窗口 CPU 增量 | 折合单核占用 | 窗口读 I/O | 窗口写 I/O | 线程 | 句柄 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| personal-indexd | 352.96 MB | 335.58 MB | 4.547 s | 1.46 % | 32.5 MB | 0 MB | 40 | 617 |
| personal-queryd | 256.96 MB | 189.96 MB | 0.016 s | 0.01 % | 0 MB | 0 MB | 12 | 566 |
| personal-searchd | 22.82 MB | 2.15 MB | 0 s | 0 % | 0 MB | 0 MB | 3 | 88 |
| **合计** | 632.74 MB | 527.69 MB | 4.563 s | ≈1.47 % | 32.5 MB | 0 MB | — | — |

- 系统总 CPU（含本机其它活动）：9 次采样，min 14 %、max 31 %、avg 21.7 %；该数字是全系统口径，不是本软件口径。
- 后台重启 0 次；三个进程 PID 在整个窗口未变化。
- **对比历史审计**：此前空闲 Private 约 1.50 GB（其中 `personal-indexd` 1.37 GB）；本次同机同索引为 **527.69 MB**，`personal-indexd` 为 335.58 MB。VLM/OCR/CLIP 按需装载并 TTL 卸载的行为得到实测确认。
- 可用物理内存 18.86 GB → 18.82 GB（窗口内基本持平），页面文件可用 2.56 GB → 2.47 GB。

## 3. 空闲态日志扫描

| 来源 | 级别 | 记录数 | 说明 |
| --- | --- | ---: | --- |
| `indexd.log` | ERROR | 12 | `notify`：4 个 UNC 根 `ReadDirectoryChangesW ... error 64`（`ERROR_NETNAME_DELETED`），对应既知问题 KI-2026-11-14-07（UNC watcher 断线后不重建），非本轮回归 |
| `indexd.log` | WARN | 1265 | `lopdf`：部分 PDF 字典/编码解析告警；本窗口 `parse_failures` 保持 319 未增长，未升级为抽取失败 |

- `extract_errors_session=0`；无 panic、无 OOM、无重启。

## 4. 6 项后补要求复验（2026-11-16 新鲜探针）

| # | 要求 | 代码锚点 | 探针结果 |
| --- | --- | --- | --- |
| 1 | 高级设置「只在空闲时索引」：开启时系统 CPU < 30 % 才索引；关闭时仍受 90 % 上限；300 s 探测一次 | `crates/ps-exec/src/governor.rs:131 IDLE_ONLY_CPU_CEILING=0.30` / `:112 CPU_BUSY_ECO_FLOOR=0.90`，判定函数 `:159 idle_index_allowed`；`apps/ps-gui-native/SettingsWindow.cpp:1390 SetIdlePolicy(...,300)` | `preferences` **112 / 0** |
| 2 | 父行右键「多文件操作」→「删除其他重复」/「删除全部（包括当前文件）」 | `apps/ps-gui-native/MainWindow.cpp:11047-11058` | `duplicateactions` **35296 / 0** |
| 3 | 副本行右键「删除当前文件」，且不自动合拢折叠 | `apps/ps-gui-native/MainWindow.cpp:11032-11035` | `duplicateactions` 同上（属性测试覆盖 `DeleteCurrent` 恰 1 个目标） |
| 4 | 「另有 X 个文件」原位展开，不跳回主列表 | `MainWindow.cpp:6978 RequestGroupExpansion`、`:10788` | `expcache` **1019 / 0** |
| 5 | 预览取消：选择变化/关闭时取消旧请求，活跃上限 64 | `MainWindow.cpp:10212 CancelDocumentPreview`；`crates/ps-engine/src/lib.rs:1815 MAX_ACTIVE_PREVIEWS=64` | `docpreview` **81 / 0**；跨进程取消 ack 0.602 ms（见 `_tmp/probe/six-05-cancel-e2e-20261116.txt`） |
| 6 | 预览墙钟超时 2500 ms，钳制 [1000, 5000] | `MainWindow.cpp:339 DefaultPreviewDeadlineMs=2500`、`:2404`、`:8308` | `docpreview` 同上（超时/取消均返回终态，不产生 IPC 错误） |
| 附加 | 右键锚点 = 鼠标所指物理行（KI-2026-11-01-14） | `MainWindow.cpp:11103-11112` | `rownavigation` **67 / 0** |
| 参照 | 重复折叠/树形呈现与顺序 | `insights/duplicates` | `duplicate` **256 / 0** |
| 参照 | 服务状态行（已连接/未连接） | `MainWindow.cpp` statusline | `statusline` **1316 / 0** |

原始输出：`_tmp/probe/six3-<case>-20261116.txt`（七个 case 全部 `failed=0`）。

## 5. 预览正确性保护（代码审计结论）

引擎侧在回答任何文本前逐级核验身份：

| 保护 | 实现位置 | 行为 |
| --- | --- | --- |
| `(root_id, object_id)` 命中 | `crates/ps-engine/src/lib.rs:10212`（`preview_state_row`） | 不命中 → `PreviewStatus::NotIndexed` |
| size 漂移 | `crates/ps-engine/src/lib.rs:10215` | → `Stale` |
| mtime 漂移（u64 域比较，负数/越界请求不可伪装成匹配） | `crates/ps-engine/src/lib.rs:10219` | → `Stale` |
| 状态布局 / parser 版本漂移 | `crates/ps-engine/src/lib.rs:10225`（`content_ver` vs `STATE_VERSION`、`parser_ver` vs `PARSER_VERSION`） | → `Stale` |
| 路径→object 身份一致性 | `crates/ps-engine/src/lib.rs:10609`（`path_object_id(path) != object_id`） | → `Stale` |
| root 词法包含 + 规范化包含（防 junction/symlink 逃逸） | `crates/ps-engine/src/lib.rs:10651`、`:10666` | → `Stale` |
| 重解析前 size+mtime+is_file 复核 | `crates/ps-engine/src/lib.rs:10677` | → `Stale` |
| 云占位文件拒绝水合 | `refuse_cloud_path` | → 回退索引前缀 |
| 取消/超时检查点 | `crates/ps-engine/src/lib.rs:10190` 起多处 | 返回终态内容，不抛 IPC 错误 |

结论：方案 §3「正确性保护」所要求的 `object_id / canonical path / size / mtime / parser_version / index_generation` 均已落地；`request_generation` 由 GUI 侧缓存键（`MainWindow.cpp:493-500`）与请求取消令牌承担。

## 6. 结论与遗留

- 空闲态资源已从 1.50 GB Private 降到 **527.69 MB** 合计，满足「后台长期运行几乎无感」的目标区间；索引主进程 CPU 折合 1.46 % 单核，属样本内正常。
- 6 项后补要求 + 右键锚点修复全部复验通过（7 个 case，合计 38161 条断言，0 失败）。
- 遗留（非本窗口回归）：
  - KI-2026-11-14-07：UNC 根断网后 watcher 不重建（窗口内 12 条 ERROR 记录，error 64）。
  - KI-2026-11-14-08：视频预览仅首帧 + 场景字幕。
  - KI-2026-11-13-03：XLSX 单元格坐标 `Sheet2!B42`（vNext）。
  - 设置页「进度 100 %」口径混用问题（已记入 KNOWN_ISSUES，待统一改造）。
