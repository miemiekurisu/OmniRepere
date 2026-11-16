# UAT — 六项后补回归确认 + KI-2026-11-01-11 时间/尺寸过滤修复（2026-11-16 14:20 CST）

**范围**
- 用户点名复核的六项"后补要求"（右键菜单族、另有一组重复可展开、预览取消/超时、空闲索引开关）。
- KI-2026-11-01-11：`search` 带尺寸/时间过滤无条件返回空结果。
- staging 重编译、优雅停机/启动、索引保留与新索引状态。

**结论**
- 六项后补全部仍落在 `934da51`（已推送），本轮 9 个探针复跑 **48,578 passed / 0 failed**。
- KI-11 已修复并验证；**未改 IPC wire、未改索引 schema，无需重索引**。
- staging 重启后 census 已收敛（`census_settled=true`，`expected_total=141300`，所有根 `↻no`），
  `pending=0`、`heavy=0`，压测基线索引完整保留。

## 1. 六项后补：源码锚点与探针

| # | 要求 | 源码锚点 | 探针 / 通过数 |
| --- | --- | --- | ---: |
| 1 | 只在空闲时索引（30% / 90% / 300 s） | `crates/ps-exec/src/governor.rs`：`CPU_BUSY_ECO_FLOOR=0.90`、`IDLE_ONLY_CPU_CEILING=0.30`、`MIN_IDLE_PROBE_INTERVAL_SECS=300`；`SettingsWindow.xaml:562/569` | `sixcheck-preferences` 112 |
| 2 | 多文件操作二级菜单（删除其他重复 / 删除全部） | `insights/ResultContextMenu.h:89` Submenu「多文件操作」、`:91` 1005、`:93` 1006；`platform/NativeResultMenu.cpp:94` `MF_POPUP` | `sixcheck-resultmenu` 10,401 + `resultmenu-native` 27 |
| 3 | 重复列表内右键「删除当前文件」 | `insights/ResultContextMenu.h:20` `DeleteCurrent=1007`；`MainWindow.cpp:10472` `PinCopyRowForMenu`、`:10522` 右键入口 | `sixcheck-duplicateactions` 35,296 |
| 4 | 「另有 X 个文件」可点击展开 | `MainWindow.cpp:6979`、`:6984` `RequestGroupExpansion`、`:10794`；`insights/DuplicatePresentation.h:78-79` | `sixcheck-duplicate` 256 |
| 5 | 预览取消（有界在途） | `crates/ps-ipc/src/messages.rs:174` `MSG_CANCEL_DOCUMENT_PREVIEW=106`；`crates/ps-engine/src/lib.rs:1815` `MAX_ACTIVE_PREVIEWS=64`；`MainWindow.cpp:341` `MaxPendingPreviewCancels=16` | `sixcheck-docpreview` 84 |
| 6 | 预览超时自动取消 | `MainWindow.cpp:345` `DefaultPreviewDeadlineMs=2500`；`:2410/2424/2440`、`:8314`；`lib.rs:1844` 钳制 `[1000,5000]` | `sixcheck-docpreview` 84（同上） |

补充探针：`rownavigation` 67、`statusline` 1,316、`expcache` 1,019。

合计：

```
docpreview        84
duplicate        256
duplicateactions 35296
expcache        1019
preferences      112
resultmenu-native 27
resultmenu      10401
rownavigation     67
statusline      1316
----------------------
total          48578   failed 0
```

证据目录：`_tmp/probe/sixcheck-*-recheck4-20261116.txt`。

## 2. KI-2026-11-01-11 修复

### 2.1 根因（逐行复核）

1. 数值过滤会让 `resolve_file_filters` 置 `plan.time_size_present = true`；
2. allowlist 需要 per-object `FileRecord`（`size`/`mtime_ms`），事实只在 ingest plane；
3. `personal-queryd` 的 query mirror 是 `Engine::open_query_plane*`，EngineState 平面为 `EmptyState`；
4. mirror 上 allowlist 恒空 → 所有 file hit 被拒 → **静默 n=0**。
5. 次要成本：旧实现每个文件一次 `state_get`（约 141k 点查/查询），且 100k 扫描上限会误报超限。

### 2.2 修改（3 个 Rust 文件）

| 文件 | 修改 |
| --- | --- |
| `crates/ps-ipc/src/messages.rs` | `SearchFilter::requires_file_metadata()`、`SearchFilterExpr::requires_file_metadata()`（显式栈 + `MAX_SEARCH_FILTER_EXPR_NODES` 硬上限，超预算保守返回 true） |
| `apps/ps-queryd/src/main.rs` | `search_requires_ingest_state()` 覆盖 6 类搜索请求；`should_serve_locally` 对带 size/mtime 过滤者返回 false（转发 ingest） |
| `crates/ps-engine/src/lib.rs` | mirror 上 `time_size_present` 返回 typed error（含 `read-only query mirror`）；allowlist 改 `indexer::ChunkedScan` 顺序扫 `b'o'` 行；`FILE_FILTER_SCAN_ROWS` 100,000 → 1,000,000 |

diff 规模：`apps/ps-queryd/src/main.rs` +122/−7、`crates/ps-engine/src/lib.rs` +99/−25、`crates/ps-ipc/src/messages.rs` +104/−0。

### 2.3 测试

- `file_metadata_requirement_is_time_size_only_and_expr_aware`
- `time_size_filters_route_to_the_ingest_plane`
- `query_plane_refuses_time_size_filters_instead_of_answering_empty`
- `search_filtered_metadata_filters_hard_cut`（追加：删除 identity 行后 size 过滤仍返回该文件）

结果：

```
cargo fmt --all -- --check                                            -> OK
cargo clippy --workspace --all-targets --all-features -- -D warnings  -> 零告警
cargo test -p ps-engine --lib                                         -> 1123 passed, 0 failed (71.75s)
cargo test -p ps-ipc -p ps-queryd                                     -> 110 / 4 / 21 passed, 0 failed
```

已知偶发（非本轮引入）：并行全量跑时 `duplicate_relation_filter_hard_cut` 曾失败 1 次（GI-13-02），
单独跑与串行全量跑均通过。

## 3. staging 实测（根 12 = Paranormal Activity (2007)）

修复前所有数值过滤均 `n=0`；修复后：

| 命令 | 结果 |
| --- | ---: |
| `search "Paranormal" --root-id 12 --size-min 0 --top-k 5` | 5 |
| `search "Paranormal" --mtime-start 0 --top-k 5` | 5 |
| `search "Paranormal" --size-min 0 --top-k 5` | 5 |
| `search "Paranormal" --size-max 18446744073709551615 --top-k 5` | 3 |
| `search "Paranormal" --mtime-end 9223372036854775807 --top-k 5` | 3 |
| `search "Paranormal" --mtime-start 9999999999999 --top-k 5` | 0（诚实的空结果） |
| `search "Paranormal" --size-min 18446744073709551615 --top-k 5` | 0（诚实的空结果） |

延迟（5 次，含 `ps.exe` 进程启动开销）：

| 场景 | avg | min | max |
| --- | ---: | ---: | ---: |
| 未过滤 | 17.2 ms | 14.8 ms | 24.0 ms |
| root + size-min | 17.1 ms | 14.9 ms | 19.4 ms |
| 无 root + size-min | 17.8 ms | 16.3 ms | 21.1 ms |
| 无 root + mtime-start | 18.6 ms | 16.3 ms | 21.9 ms |

结论：过滤原语仅 +0～1.4 ms；顺序扫描成本可控，1M 硬上限未触发。

## 4. staging 重编译与进程

停机方式：GUI 处于托盘隐藏态（`MainWindowHandle=0`），使用
`_tmp/scripts/graceful-close-gui.ps1`（EnumWindows 找 `WinUIDesktopWin32WindowClass`，
`PostMessageW(hwnd, WM_CLOSE)`），**未使用真实鼠标键盘、未激活窗口**。
GUI 约 **0.5 s** 退出，`indexd/queryd/searchd` 全部自动停止，验证"GUI 关闭即停止 owned 后台服务"契约。

重建命令：

```
pwsh -NoProfile -File tools\gui-verify\Build-Staging.ps1 -Configuration Release -Jobs 4 -AdvancedAnalysis
-> [staging] OK
```

| 制品 | SHA-256 |
| --- | --- |
| `OmniRepere.exe` | `B4AAC46D...C2F72C3F11AE`（GUI 未改，复用） |
| `personal-indexd.exe` | `FFAD7D36...110593E9E` |
| `personal-queryd.exe` | `797229D6...EF4E9E98C` |
| `personal-searchd.exe` | `9E1FDB00...5D61E2DC` |
| `ps.exe` | `DEFADF9D...A2C6E7D611` |

清单：`_tmp/build/staging-manifest-release.json`。

当前活体（未激活窗口、未操作鼠标键盘）：

```
OmniRepere        91208   WS 82.5 MB   CPU 0.98 s
personal-indexd   17596   WS 385.2 MB  CPU 25.02 s
personal-queryd   124660  WS 92.4 MB   CPU 0.48 s
personal-searchd  85144   WS 8.1 MB    CPU 0.02 s
```

## 5. 索引状态（重启后收敛）

```
paused=false
object_docs=141161  content_docs=1293363
pending=0  heavy=0  heavy_in_flight=0  heavy_saturated=false
heavy_done=20557  heavy_enabled=true
census_settled=true
generations object=45296  content=44768   (重启普查提交 +1)
scan expected_total=141300  skipped_total=144
#6  Z:\Library\电影\Other\zhcn  files=15522 expected=15658 ↻no
#9  z:\OneDrive\                files=124906 expected=124906 ↻no
#10 _tmp\uat\scanprobe          files=11 expected=11 ↻no
#11 E:\Pictures                  files=687 expected=695 ↻no
#12 Z:\Library\电影3\Paranormal Activity (2007) files=5 expected=5 ↻no
#13 Y:\data1\complete\music      files=25 expected=25 ↻no
```

停止前基线（`_tmp/staging-logs/ki0111-rebuild-20261116/index-status-before-rebuild.txt`）：
`object_docs=141161`、`content_docs=1293363`、`heavy_done=20557`、`pending=0`、`heavy=0`、`census_settled=true`。

重启后 census 会重算一次；本轮已从 `census_settled=false` 收敛回 `true`，
`expected_total` 保持 141300，未触发 heavy/photo 流水线重跑。

## 6. 兼容性与后续

- IPC wire：未变（只新增分类判断函数，消息枚举与字段未改）。
- 索引 schema：未变。
- **无需重索引；staging `data` 目录为压测基线，继续沿用，不得删除。**
- 下一步：继续 `Monitor-Staging.ps1` 采样，确认 `pending/heavy` 保持 0、CPU/RAM/error 正常。

## 7. 空闲采样（2026-11-16 14:21:59–14:24:03 CST）

命令：

```
pwsh -NoProfile -File tools\gui-verify\Monitor-Staging.ps1 `
  -Configuration Release -DurationSeconds 120 -IntervalSeconds 10 `
  -IndexEvery 1 -SystemCpuEvery 1 -Label six-followups-confirm `
  -OutDir _tmp\staging-logs\six-followups-confirm -CopyLogTails
```

结果（11 个采样点，126.4 s，**0 次重启**）：

| 进程 | 峰值 Working Set | 峰值 Private |
| --- | ---: | ---: |
| `OmniRepere` | 78.74 MB | 79.34 MB |
| `personal-queryd` | 88.12 MB | 75.05 MB |
| `personal-indexd` | 367.61 MB | 346.25 MB |
| `personal-searchd` | 7.75 MB | 2.16 MB |

- 模型：`models ready 6/6`（bge/picodet/asr 已装载；ocr/clip/vlm 工件就绪、按需装载）。
- 索引：11 个采样点均为 `pending=0`、`heavy=0`、`census_settled=true`、`object_docs=141161`、
  `content_docs=1293363`、`heavy_done=20557`、`parse_failures=319`。
- 系统 CPU：15–25%（含其它桌面进程）。
- 日志：`indexd.log` 采样期间无新增行（677 KB，最后写入 14:08:51 本地时间）。
  既有 `notify` ERROR ×4（4 个 UNC 根的 `ReadDirectoryChangesW ... 64`，KI-2026-11-14-07）
  与 `lopdf` WARN 570 条（对应 `parse_failures=319`），均非本轮新增。
- 发现并登记：`personal-indexd` 空闲时 CPU +1.56 s / 124 s（约 1.3% 单核）、
  `ReadTransferCount` +13.9 MB（约 1.1 MB/s），见 KI-2026-11-16-06。

采样数据：`_tmp/staging-logs/six-followups-confirm/`（`monitor.csv`、`index-status.csv`、
`models.csv`、`errors.csv`、`summary.json`）。

## 8. 证据路径

- 探针：`_tmp/probe/sixcheck-*-recheck4-20261116.txt`
- 停机前读数：`_tmp/staging-logs/ki0111-rebuild-20261116/index-status-before-rebuild.txt`、`procs-before-rebuild.txt`
- 构建清单：`_tmp/build/staging-manifest-release.json`
- 优雅关闭脚本：`_tmp/scripts/graceful-close-gui.ps1`
- 空闲采样：`_tmp/staging-logs/six-followups-confirm/`