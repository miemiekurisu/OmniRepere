# OmniRepere 云同步目录隔离护栏审计报告

**审计日期：2026-10-20　代码基线：working tree（未提交，含未跟踪 `crates/ps-fs/src/cloud.rs`）　审计对象：守护进程 / CLI / GUI / 测试 / 开发脚本对云同步目录的全部可达路径**

## 1. 裁决、范围与判定口径

- 用户裁决（standing，2026-10-20）：本项目**任何进程**（daemon、CLI、GUI、测试、开发脚本）不得读取云同步目录（OneDrive）。实测语料固定为 `E:\Pictures`（图片 / CLIP 通道）与 `Z:\Library\电影3`（视频通道），全部索引、数据库、日志、模型位于仓库 `_tmp`。
- 范围内：`crates/ps-fs`（排除器 + `CloudGuard`）、`crates/ps-engine`（客户端指名路径的入口拒绝、根注册、扫描剪枝）、三个 daemon、`ps-cli`、WinUI 前端、`_tmp/scripts` 开发工具、持久状态（dev TOML 配置、`business.db`）。
- 范围外：OneDrive 客户端自身行为、用户手动操作、其它厂商软件对该目录的访问（仅在第 5 节以全机句柄普查形式记录观测值）。
- 判定口径：**"访问"以是否发生 open/resolve 为准**。对受保护目录的一次元数据查询（`canonicalize`、`metadata`、目录枚举）同样计为访问，因为该根是 KFM/占位根（实测 `E:\OneDrive reparse=True`），任何解析都可能触发水化。

## 2. 防线总览

| 层 | 位置 | 语义 | 触发时机 |
|---|---|---|---|
| L1 探测 | `CloudGuard::detect()` | `OneDrive` / `OneDriveConsumer` / `OneDriveCommercial` 三个环境变量加 `<profile>\OneDrive`，上限 `MAX_SYNC_ROOTS = 4`，只取绝对路径 | daemon 启动，结果写 INFO 日志 |
| L2 扫描剪枝 | `Exclusions`（pinned 层）→ `scan_tree` / `portable` | 目录级 prune，从不进入子树，因此从不 open；设置项无法解除 | 每次全量扫描、每次 watcher 事件 |
| L3 入口拒绝 | `Engine::refuse_cloud_path`（`add_root`、`preview_path`、`backup_business`、`restore_business` 的第一条语句） | 早于 `canonicalize` / `metadata` / decode，命中即返回带 protected root 的错误并记 WARN | 任何客户端指名路径的 RPC |
| L4 持久面 | 根注册即拒绝 + `roots remove` 清除产物 | 受保护路径不可能成为持久根，也不可能残留行 | CLI / GUI / ingest 自动注册 |
| L5 开发门 | `_tmp/scripts/onedrive_guard.ps1`、`start_daemons.ps1` | 离线配置门（config）、注册根门（roots）、活体拒绝门（refuse）、残留行探针（probe）、句柄普查（census） | 启动前 + 启动后 + 人工复核 |

## 3. 本轮发现与修复

### F1（P0，已修复）`..` 可绕过护栏

规则侧构造时折叠 `.` / `..`，而命名侧的 `parts_of()` 不折叠：任何客户端自报路径（如 `E:\Pictures\..\OneDrive\a.jpg`）被当作另一棵子树，`is_excluded` / `is_pinned` 双双放行。交接记录一度把根因误记为 `std::path::absolute()` 不折叠；实测（`_tmp/scratch/abs.exe`）证明 `absolute()` **会**折叠 `.` / `..`，真正缺口只在 `parts_of()`。

- 修复：`parts_of()` 折叠 `CurDir`、对 `ParentDir` 弹栈，`floor` 锚定在 Prefix / RootDir 之后，`..` 无法越过盘符或 UNC 根；保持零文件系统 I/O，扫描热路径成本不变。
- 补强：`canonical()` 快速路径失败后改为 `collapse(absolute(path))` + `deepest_existing()`，缺失叶子也按"存在前缀由文件系统决定、尾部按文本拼接"解析，避免 symlink 目录下的规则失配。

### F2（P0，已修复并加流程门）部署二进制滞后于护栏代码

15:03 之前运行的 `personal-searchd.exe`（构建于 10-20 11:41）根本不含护栏：`roots add "E:\OneDrive\__ps_guard_probe__"` 被**接受**并登记为 #23，`preview` 返回的是 `preview is not cached` 而不是拒绝。立即 `roots remove 23`，`roots list` 恢复 `n=5`；daemon 日志显示该目录不存在（`os error 2`），索引器退化为 reconcile-only，**未读取任何文件**——但 daemon 确实命名了一次受保护路径。

- 根因不是代码而是门：门只核对"配置里写了什么"，从不核对"正在跑的进程会怎么做"。
- 修复：新增活体门 `-Action refuse`（`preview` 与 `roots add` 两次探针必须都回答 `protected`，否则 FAIL，并顺手摘掉任何落在同步根下的注册根）；`start_daemons.ps1` 启动成功后立即跑一次，失败即 `Write-Warning`。15:03 重建后两条探针均 PASS。

### F3（P1，已修复）拒绝动作自身会解析被拒路径

`CloudGuard::violation()` 原先遍历所有 root 调 `rule_under_root()`，而后者对**被拒路径**执行 `canonical()` → `fs::canonicalize` + 祖先回退。后果：一次拒绝会产生 N 次元数据查询，其中至少一次落在受保护目录上；`E:\OneDrive` 是占位根，这类查询正是可能触发水化的动作。

- 修复：改为两阶段。第一阶段 `Exclusions::pinned_covering()` 纯文本判定（零 I/O），命中立即返回 owning root；只有文本未命中的路径才付一次 `pinned_covering_after_resolve()` 的有界祖先解析——它顺带补上了旧实现漏掉的别名场景（symlink / junction 指向受保护树，文本判定看不见，解析判定看得见）。
- 副作用收益：拒绝路径不再随 root 个数产生 N 次文件系统往返。

### F4（P1，已修复）启动前门在 daemon 停机时必然 UNKNOWN

旧 `start_daemons.ps1` 预启动跑 `-Action roots`，而该步骤要 `ps.exe roots list`——daemon 尚未启动时只能返回 UNKNOWN（exit 2），于是启动被 `throw` 挡掉，实际上一路都在用 `-SkipGuard` 绕过，等于门不存在。

- 修复：新增**离线** `-Action config`（只读持久状态：`_tmp/gui-smoke` / `_tmp/joint` 下 7 个 TOML/JSON，加两个 `business.db` 的 `onedrive_rows_total`），启动器改用它；在线的 roots/refuse 留给启动之后。

### F5（P2，已修复）`-Action all` 覆盖不足

`all` 原为 Roots;Procs;Links;Refs，不含残留行探针与活体拒绝。现 `all` = config + roots + procs + links + refs + refuse + probe；慢速的全机句柄普查改为显式 `-Census` 开关。

## 4. 测试

| 测试 | 断言 | 结果 |
|---|---|---|
| `ps-fs cloud::a_parent_component_in_a_named_path_is_still_a_violation` | `Pictures\..\Sync\a.jpg` 仍是违规（F1 回归） | ok |
| `ps-fs cloud::a_protected_name_is_refused_without_resolving_it`（新增） | 磁盘上完全不存在的路径也能凭文本判出 root，即拒绝不依赖任何 resolve | ok |
| `ps-fs cloud::an_alias_into_the_sync_root_is_still_a_violation`（新增，`cfg(windows)`） | 真实目录符号链接：文本判定放行，解析判定捕获；无建链权限时显式 skip | ok（本机真实建链） |
| `ps-fs cloud::the_policy_from_the_guard_prunes_a_real_scan` | 真实 `scan_tree`：受保护子树枚举 0 项，父目录扫描 `files_visited=1` | ok |
| `ps-fs cloud::violation_names_the_owning_sync_root` 等 | owning root 可解释、兄弟目录不误伤、重复候选折叠、相对/空候选不保护任何东西 | ok |
| `ps-engine tests::client_named_reads_refuse_a_cloud_sync_path_before_opening_it` | 连不存在的受保护路径也必须先被拒（顺序证明） | ok |
| `ps-engine tests::add_root_refuses_a_cloud_sync_location_and_keeps_the_rest_usable` | 根注册拒绝且不影响其它根 | ok |
| `ps-engine tests::cloud_policy_pins_the_guard_alongside_user_rules` | 空排除列表保存不能解除护栏 | ok |

- `cargo test -p ps-fs --lib` 211 passed / 0 failed；`cargo test -p ps-engine --lib -- cloud` 3 passed；`cargo fmt` 已跑；`cargo clippy -p ps-fs --all-targets` 无告警。
- 已知无关失败（非本轮引入，属视频/ASR 通道）：`ps-engine indexer::tests::video_heavy_keyframe_updater_completes_phashes_without_rerunning_subtitle`、`video_heavy_rescan_forwards_identity_corruption_to_worker`。

## 5. 运行证据（2026-10-20 15:03 之后，release 重建并重启）

- 重建：`cargo build --release -p ps-daemon -p ps-indexd -p ps-queryd -p ps-cli`，2m03s，停旧进程后构建（运行中的 exe 被锁）。
- 启动器双闸：预启动 `-Action config` → `GUARD: PASS`（7 配置 / 两库 `onedrive_rows_total=0`）；启动后 `-Action refuse` → `PASS preview` / `PASS roots add` / `post-probe roots rows=5 cloud=0`。
- 实机拒绝文案（`ps.exe _tmp/gui-smoke/config-live.toml`，exit 均为 1）：
  - `preview rejected: cloud-sync location is protected and never read: E:\OneDrive\__ps_guard_probe__\missing.jpg (protected root: E:\OneDrive)`
  - `add-root rejected: cloud-sync location is protected and never indexed: E:\OneDrive\__ps_guard_probe__ (protected root: E:\OneDrive)`
- daemon 日志：启动 `INFO cloud-sync guard active ... roots=E:\OneDrive, C:\Users\Kurisu Chan\OneDrive`；每次探针一条 `WARN request refused: cloud-sync location is never opened path=... action=read|indexed`。
- 注册根 5 个，全部白名单：`_tmp\gui-smoke\corpus`、`E:\Pictures`、`E:\Pictures\上海野生动物园`、`Z:\Library\电影3\Paranormal Activity (2007)`、`Z:\Library\电影3`。
- `-Action all` → `GUARD: PASS` exit 0；`E:\Pictures`、`Z:\Library` 及 profile 云目录均无 reparse，图片语料下 reparse 子目录 0（`E:\OneDrive` 本身 reparse=True，见 F3）。
- 残留行：6 条词法 / 融合语义探针全部 `onedriveHits=0`；两个 `business.db` `onedrive_rows_total=0`。
- 句柄普查（新二进制，pid 57032 / 42380 / 27068，GUI 70076）：启动初期 daemon `fileHandles=2998 onedrive=0`、`censusChecked=True`；**再持续 7 分钟真实索引（`E:\Pictures` + `Z:\Library\电影3`，句柄升到 3133）之后复测仍 `onedrive=0`**；GUI `fileHandles=16 onedrive=0`；无关常驻 python（anaconda ipython、`http.server`）`fileHandles=45 onedrive=0`。
- 拒绝日志计数：`request refused` 共 8 条，全部来自本轮 4 组探针（每组 preview + roots add 各一条），逐行核对无任何一条来自扫描、watcher 或查询通道——即没有任何内部线路自己尝试过受保护路径。
- 全机普查（`_tmp/scratch/system_census.ps1`，627 进程）：落在云同步树内的文件句柄 **0 条**。

## 6. 残余风险与建议

- **R1 检测面**：护栏可见性依赖三个环境变量或 `<profile>\OneDrive`。若将来以服务模式运行且进程环境不含这些变量，`detect()` 将看不见同步根。建议加 `HKCU\Environment` 回退（`crates/ps-fs` 已依赖 `windows-sys`，需补 `Win32_System_Registry`），并在 `ps doctor` 增列 guard roots 供人工核对。本轮未做，属独立增强。
- **R2 已注册根本身被换成 junction**：`Step-Links` 只检查两个语料根及其一层子项。建议改为对 `roots list` 的每个根做 reparse 判定（需活体 daemon）。
- **R3 句柄普查覆盖**：只能打开与当前权限同级的进程，提权进程不在覆盖内；`censusChecked` 已作为可信标记输出。
- **R4 部署滞后**：F2 类风险已由"启动后活体拒绝自检"缓解，但手工直接拉起 `personal-searchd.exe` 仍绕过该闸。建议约定：一切重启走 `start_daemons.ps1`，禁止手敲 `Start-Process`。
- **R5 无关进程**：`python -m http.server 8000 --bind 0.0.0.0`（10-07 起）服务根未知，虽句柄普查干净，仍建议用户自查其工作目录。与本项目护栏无关，仅记录。
- **R6 未清理项**：视频/ASR 通道遗留调试输出（`crates/ps-engine/src/indexer.rs` 的 `DBG upsert` / `DBG apply`、`crates/ps-engine/src/text_fp.rs` 的 `dbg_shingle_scratch`）属另一条未完工线路，本轮未动。
- **R7 仓库级 fmt 门当前不绿**：`cargo fmt --all -- --check` 只在 `crates/ps-media/src/pipeline.rs` 报错（该文件的改动属视频/ASR 线路，非本轮引入）。本轮触及的 `ps-fs` / `ps-engine` 单独跑 fmt 与 clippy 均干净；未在别人的线路上代跑 fmt，以免混淆归属。

## 7. 复核命令

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File _tmp/scripts/start_daemons.ps1 -Action stop
$env:CARGO_TARGET_DIR="_tmp\target"; cargo build --release -p ps-daemon -p ps-indexd -p ps-queryd -p ps-cli
powershell -NoProfile -ExecutionPolicy Bypass -File _tmp/scripts/start_daemons.ps1 -Action start   # 双闸：config 前置 + refuse 后置
powershell -NoProfile -ExecutionPolicy Bypass -File _tmp/scripts/onedrive_guard.ps1 -Action all    # exit 0 = 干净
powershell -NoProfile -ExecutionPolicy Bypass -File _tmp/scripts/onedrive_guard.ps1 -Action census
powershell -NoProfile -ExecutionPolicy Bypass -File _tmp/scratch/system_census.ps1
```
