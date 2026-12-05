# Pre-Release RC 修复方案（2026-12-05 修订 v4）

状态：**v4 已全部实施（P1-01、restore 换库、P2-01、P2-04、P2-06）；fmt / check / clippy / 全部目标 crate 测试通过；RC 制品构建见 §9**
基线：`12cd916`
范围：只修 P1 与经复核确认的真实 P2（P1-01、restore 换库、P2-01、P2-04、P2-06）
硬约束：
- 不改 schema（`SCHEMA_VERSION = 10`）、不改索引/向量格式 → **无需重索引**
- 不 kill / 重启 / 替换当前 staging UAT 实例；staging 索引压测产物保留
- 先取证、先测试、逐行审计，再改 production code（AGENTS.md §2、§49）

## 0. 结论速览

| 编号 | 判定 | 依据要点 | 处置 |
|---|---|---|---|
| P1-01 根目录查询热路径反复 RW 打开 SQLite | **真实，必修** | `BusinessStore::open` = `Connection::open`（RW\|CREATE）+ `journal_mode=WAL` 写 PRAGMA + migrate；`enabled_root_ids`/`list_roots`/`preview_root_path`/`live_root_ids`/`normalized_root_paths_for_metadata` 均在查询路径每次调用 | RC P1：只读连接 + 不可变根快照 |
| P1-01b queryd 搜索路径产生第二写者 | **真实（并入 P1-01）** | queryd 进程在 `fold_content_hits`/`content_group_members` 等路径同样 `BusinessStore::open`（RW+migrate） | RC P1：查询侧全部改只读打开 |
| P1-02 相同/相似合并链路的 staging 取证缺口 | 验收缺口，非代码缺陷 | 无代码动作 | UAT 验收项 |
| P1-03 `restore_business` 换库 | **真实，必修** | `fs::copy` 源可能带 hot WAL（不一致）；删 sidecar 无重试且其他只读连接可使其失败；`fs::rename` 无重试（WinError 5/32/33） | RC P1 |
| P2-01 列表 CJK 跨空白高亮未启用 | **真实** | `MainWindow.cpp:1323` `FindMatchHighlights(view, query)` 缺第三参；预览路径 `:353` 已传 `true` | RC 修（一行） |
| P2-04 `index_status` 持 `indexers` 锁做 redb/SQLite 点读 | **真实（低风险）** | `lib.rs:11834` 先 census、`:11852` 前打开 store（RW），之后持锁循环 `state_get_root`/`*_backfill_get` | RC 修（缩小锁范围） |
| P2-06 POSIX `include_hidden=true` 仍跳过点文件 | **真实，仅 POSIX** | `ps-fs/src/lib.rs:379-380`；`portable.rs:118-120`、`watcher.rs:151` 正确 | RC 修（一行，cfg 块内） |
| 时钟回拨导致刷新风暴 | **不成立** | `service.rs` / `Engine::now_ms` 基于单调 `Instant` | 无需处理 |
| `backup_business` 一致性 | **已安全** | `ps-business/src/lib.rs:1552` 使用 `VACUUM INTO` 生成一致副本 | 不改 |
| P2-05 锁中毒策略不一致 | 真实、非阻塞 | 多处 `unwrap_or_else(into_inner)` 混用 | 披露，延后 |
| P2-07 列表查询无 LIMIT | 真实、非阻塞 | 写入侧已有上限常量约束 | 披露，延后 |
| P2-02/P2-03 视频抽帧范围、`similar_to` 同 root | 产品决策 | — | 披露，延后 |
| P3-01..04 | 文档/清理项 | — | 发布说明披露 |

## 1. 复核依据

### 1.1 代码事实（逐行复核，全部为当前 HEAD 实际代码）

| 位置 | 事实 |
|---|---|
| `crates/ps-business/src/lib.rs:13` | `SCHEMA_VERSION = 10` |
| `:364` `open_connection` | `Connection::open(file)`：默认 `READ_WRITE\|CREATE\|URI\|NO_MUTEX` |
| `:370-374` `configure` | 写 `journal_mode=WAL`、`synchronous=FULL`、`foreign_keys=ON`、`busy_timeout=5000` |
| `:381` `BusinessStore::open` | open + migrate（写事务阶梯） |
| `:1552` `backup_into` | `VACUUM INTO`，目标须不存在，生成 live 一致副本 → 安全 |
| 各 `list_*` / `*_limited`（`:454/:631/:653/:779/:800/:866/:1148/:1481/:1517`） | 纯 SELECT，可在只读连接安全调用 |
| `crates/ps-engine/src/lib.rs:2068` | `RootRegistryCache { roots: Vec<RootInfo>, loaded_at_ms: Option<u64> }` |
| `:2073` | `ROOT_REGISTRY_TTL_MS = 60_000` |
| `:10856` `fold_content_hits` | 调 `enabled_root_ids` |
| `:11031` `enabled_root_ids` | 每次 `BusinessStore::open`（RW+migrate）；失败静默返回 `None` |
| `:11047` `content_group_members` | 内部再次调 `enabled_root_ids`（`:11052`）；调用点 `:11103`、`:11193`、测试 `:18722` |
| `:11086` `duplicates` | `root_id == 0` → `live_root_ids`（`:11130`） |
| `:11597` `similar_to` | `root_id == 0` → `live_root_ids`（`:11612`） |
| `:12446` `preview_state_row` | `root == 0` → `live_root_ids`（`:12456`） |
| `:12468` `live_root_ids` | 失败**静默返回空 Vec** |
| `:12486` `preview_root_path` | 每次 open；调用点 `:12256`、`:13032` |
| `:11791` `roots_for_registry` | **持锁期间**调 `list_roots()` 做 SQLite I/O |
| `:11803` `list_roots` | 每次 open（RW） |
| `:11834-11852` `index_status` | 先做 durable census，打开 business store 后才持 `indexers` 锁；锁内对每个 root 做 `state_get_root`/`sample_backfill_get`/`heavy_backfill_get` |
| `:8380` `normalized_root_paths_for_metadata` | 每次 open；`:8337` 在 `hits_from_merged` 惰性调用（搜索热路径） |
| `:8130` | search backfill 时 open（数据为只读语义） |
| `:9242` | filter plan 时 open（只读语义） |
| `:6328` `reload_notes` | 启动期 open（只读语义） |
| `:4153` `load_vlm_runtime_config` | `BusinessStore::open`（RW）；`:4369` `Engine::open` 启动期调用（首启合法建库），运行期低频披露 |
| `:9801` `business_guard` | poison-tolerant mutex |
| `:10461` `restore_business` | `business_guard` 内：`fs::copy(source→*.db.restore-tmp)` 验证，删 live sidecar，`fs::rename`，invalidate registry |
| `apps/ps-queryd/src/main.rs:181-225` | lane change 先 forward 后 mirror；Ack 处理 |
| `:366` | `should_serve_locally` 覆盖 `ListRoots`/`Search`/`ContentGroup`/`Duplicates` 等 |
| `:396-406` | `AddRoot`/`RemoveRoot`/`SetRoot`/`RestoreBusiness` 转发 ingest；Ack 后无 invalidate |
| `apps/ps-queryd/src/lib.rs:4889` `open_query_plane_with_profile` | 构造 `vlm_runtime: Arc::new(RwLock::new(VlmRuntimeConfig::from_env()))`，注释明确 “Read-only plane: it never runs indexing” → **queryd 启动路径不调用 `load_vlm_runtime_config`，无 RW open** |
| `apps/ps-gui-native/MainWindow.cpp:1323` | 列表路径 `FindMatchHighlights(text, query)` **缺第三参**（真实 bug） |
| `MainWindow.cpp:353` | 预览路径已传 `true`（对照证据） |
| `insights/SearchMatchHighlight.h:632` | 签名 `(text, plan, allowCjkSpacing=false)`；跨空白仅允许两个非 ASCII 词单元、上限 2 个分隔单元；`gapped = allowCjkSpacing && HasNonAsciiWordUnit(needle)` |
| `crates/ps-fs/src/lib.rs:379-380`（POSIX `scan_walk_read_dir`） | `hidden = starts_with('.') \|\| (!include_hidden && hidden_attribute)` → include_hidden=true 仍跳过点文件 |
| `crates/ps-fs/src/portable.rs:118-120`（Windows） | 正确：`hidden = (entry.hidden \|\| dot) && !include_hidden` |
| `crates/ps-fs/src/watcher.rs:151` | 正确门控 |
| `crates/ps-fs/src/lib.rs:663/:681` | 测试 `scanner_skips_dot_hidden_*`、`scanner_hidden_policy_includes_hidden_*`；后者未 cfg 门控，在 POSIX 上应因该 bug 失败（Windows 走 portable 所以未暴露） |
| 测试 `:27617/:27655/:27702/:27734` | 四个 registry 测试；`:27617` 的“TTL-1 内外部写入后仍复用旧快照”断言与新 SWR 设计冲突，需改写；`:27734` 显式 invalidate + 锁中毒 → 必须仍返回 `Err`（契约保留） |
| `crates/ps-ipc/src/messages.rs:252` | `pub const MAX_ROOTS: usize = 1_024;`（**已存在**，快照可直接引用） |

### 1.2 本地探针结果（`_tmp/probe_p1_01/`）

探针运行环境：Python 3.50.4 内置 SQLite；项目运行时 SQLite 由 `rusqlite` bundled（`libsqlite3-sys 0.39.1`）提供，**两者版本需分别标注，结论以项目内置版本回归测试为准**。

| 探针 | 结论 |
|---|---|
| `ro_flags_check.py` | RO 连接能看到 WAL 中已提交行；`query_only` 拒绝写；RO 打开会创建 `-wal/-shm`；不存在的库 RO 打开报错且不建库 |
| `vacuum_query_only_probe.py` | 设置 `query_only` 后 `VACUUM INTO` 失败；热 WAL 场景同样失败 → **`open_read_only` 不得设 `query_only`** |
| `restore_snapshot_probe.py` | 不带 `query_only` 的 RO 连接可读 hot WAL、可 `VACUUM INTO`、可作 backup API 源 |
| `ro_live_probe.py` | RO 连接存续期间 `rename` 失败 `WinError 32`；连接关闭后成功 |
| `ro_closed_probe.py` | RO 打开会重建 sidecar；RO 存续期间无法删除 `-wal/-shm` |

### 1.3 MCP / 官方文档依据

1. `docs.rs/rusqlite` `OpenFlags`：默认 `READ_WRITE|CREATE|URI|NO_MUTEX`；`READ_ONLY` 不创建数据库；`FULLMUTEX` 文档原文 “should probably never be used with rusqlite”（只减速、无收益）。
2. `sqlite.org/c3ref/backup_finish.html`：backup 对 **destination 持有写事务直到结束**；destination 已有读写事务时 `backup_init` 失败；source 仅在读取期间短暂持读锁。
3. `sqlite.org/pragma.html#pragma_query_only`：`query_only` 为连接级禁止写。
4. `sqlite.org/wal.html`（2026-12-05 重新取证，原文）："It is not possible to open read-only WAL databases. The opening process must have write privileges for \"-shm\" wal-index shared memory file associated with the database, if that file exists, or else write access on the directory containing the database file ..."；3.22+ 允许只读打开的前提是 sidecar 已存在/可创建，或数据库 **immutable**。`immutable` 会漏读未 checkpoint 的 WAL，**禁止用于 live DB**。
5. `sqlite.org/lang_vacuum.html`（原文）："The VACUUM INTO command is transactional in the sense that the generated output database is a consistent snapshot of the original database."；"The file named by the INTO clause must not previously exist, or else it must be an empty file, or the VACUUM INTO command will fail with an error." 这两句是本方案 `snapshot_database_into` 的直接依据。
6. `sqlite.org/atomiccommit.html`（原文语义）：hot journal 是崩溃/断电后遗留的 rollback journal；下一次打开该库时由第一个连接负责回滚。只读连接不能回滚 hot journal，因此 restore 必须在快照前显式拒绝非空 `-journal`。
7. `learn.microsoft.com` `MoveFileExW` / `ERROR_SHARING_VIOLATION(32)` / `ERROR_LOCK_VIOLATION(33)` / `ERROR_ACCESS_DENIED(5)`：目标或 sidecar 被其他句柄占用时替换失败，属瞬态，需应用侧有界退避重试。

> 取证限制：搜索引擎 API 本轮超时，以上均以 `fetch_page` 直接读取官方页面原文为准；SQLite 探针版本与项目内置 `libsqlite3-sys 0.39.1` 分别标注，最终以 crate 测试回归为准。

### 1.6 MCP 复核补充（2026-12-05/06，MCP 恢复后）

MCP 恢复后对三个核心机制再次外部复核，均与方案一致：

| 机制 | 外部证据 | 结论 |
|---|---|---|
| 只读打开 live WAL | SQLite 论坛与实测文一致：RO 打开 WAL 需要对 `-shm` 或所在目录有写权限；`immutable=1` 会跳过未 checkpoint 的 WAL，只适用于不变文件 | 与 §1.3(4)、§10 披露一致：`READ_ONLY` 连接会创建 sidecar，需目录可写；禁止对 live DB 用 `immutable` |
| `VACUUM INTO` 快照 | sqlite.org `lang_vacuum.html` 原文：输出为一致快照，`INTO` 目标必须不存在或为空；中断可能产生不完整文件 | 与 `snapshot_database_into`（目标不存在 + 校验后换库）一致 |
| Windows 原子替换 | `ERROR_SHARING_VIOLATION(32)` / `ERROR_ACCESS_DENIED(5)` / `ERROR_LOCK_VIOLATION(33)` 均为瞬态；LLVM、CMake、Go `robustio` 均采用约 500ms 内退避重试 | 与 `rename_with_retry`（10 次 × 25ms，有界）一致 |

> 结论：MCP 复核未发现方案遗漏；只读连接仍会创建 `-shm/-wal` 的披露保留于 §10。

### 1.4 本版对上一版方案的更正（防回归）

1. **“`MAX_ROOTS` 不存在”** → 错误。`ps-ipc/src/messages.rs:252` 已有 `MAX_ROOTS = 1024`，快照上限直接引用，超限返回 `Err`。
2. **`open_read_only` 用 `READONLY|FULLMUTEX|URI` + `query_only=ON`** → 错误。正确为 `READ_ONLY|NO_MUTEX`、不设 `query_only`（否则 `VACUUM INTO` 失败）、不设 `journal_mode`/`synchronous`/不 migrate。restore 侧另设 `snapshot_into`（RO、无 `query_only`、`VACUUM INTO`）。
3. **`duplicates` root_id==0 回退“启用根集合”** → 错误。`root_id==0` 语义是“全部根”，必须使用**全量根快照**（`similar_to`、`preview_state_row` 同）；`enabled_root_ids` 的集合语义仅用于 enabled 过滤。
4. `queryd` 启动无 RW open（`VlmRuntimeConfig::from_env()`）；双写者风险来自查询路径每次 `BusinessStore::open`（`:11031/:11803/:12468/:12486/:8380`），修复后消除。
5. **restore 的 `snapshot_into` 不得复用严格校验 schema 的 `open_read_only`** → restore 源是用户提供的备份，旧 schema 是合法输入（现状 `BusinessStore::open(&tmp)` 会在 tmp 上迁移）。修订为独立函数 `snapshot_database_into(source, target)`：只读打开、**不校验 `user_version`**、不设 `query_only`、`VACUUM INTO`；快照保留原 `user_version`，随后仍由 `BusinessStore::open(&tmp)` 负责校验与迁移。
6. **hot rollback journal 必须拒绝**：崩溃残留 `-journal` 时，只读连接可打开但任何读取（含 `VACUUM INTO`）报 `attempt to write a readonly database`（探针 `_tmp/probe_rc4/crash_hot_journal_probe.py`）；故 restore 在快照前显式拒绝非空 `-journal`，给出可操作错误，而不是透传误导性的只读错误。

### 1.5 调用点与失败路径复核补充（v4，逐行核对 HEAD）

| 位置 | 事实 / 方案影响 |
|---|---|
| `enabled_root_ids:11031` | 现返回 `Option<HashSet<u64>>`；改为 `Option<Arc<HashSet<u64>>>`，`distinct_group_members(:10792)` 已接收 `Option<&HashSet<u64>>`，调用点 `.as_deref()`（`:10829/:11054`）+ 测试 `:18722` |
| `normalized_root_paths_for_metadata:8380` | 现为静态 `fn`；改为 `&self`，调用点 `:8337` 先取快照 paths，零开库 |
| `list_roots():11817` | 改 RO 后影响写路径读调用：`scan_root:6425`、`rescan(:6506/:6570)`、`arm_full_pipeline:6603`、`reconcile_root:6658`、filter plan `:9231/:9277`、`Request::ListRoots:14061`；均在写锁内，读语义不变 |
| `Engine::open_with_profile:4293` | 构造本身不开 BusinessStore，但 `:4369 load_vlm_runtime_config(&business_path)` 内部建库+迁移 → ingest 启动后 RO 可读 |
| queryd 构造器 `:4880-5090` | 不调 `load_vlm_runtime_config`；冷启动空目录时 RO `list_roots` 会 Err —— queryd 启动探针允许 indexd 缺席，**披露而非缺陷** |
| `restore_active` | 当前不存在；需加入 `Engine`（两处构造 `:4550/:5090`，紧邻 `business_lock`）+ `set_restore_active(bool)` |
| `invalidate_root_registry:11809` | 私有 fn；queryd 需公开入口（`pub fn invalidate_and_refresh_root_registry()`） |
| `reanalyze_object:12272` | 经 `resolve_reanalyze_target:12247` 调 `preview_root_path:12256`；快照不可用时返回 `None`→现有 `OUTSIDE_ROOT` 拒绝（行为不变） |
| restore tail `:10529-10551` | rename→invalidate(`:10531`)→apply_chunked→vector tombstones→`reload_notes:10549`；若 `reload_notes` 失败：DB 已替换、投影半修，下次启动自愈 —— 方案显式写明，不新增回滚复杂度 |
| rename 重试 seam | 现有 retry helper 均为 backoff 计算（`model_download::run_with_retries:1683`、`attach_retry_*:749`），**无可直接复用的 rename 重试**；需纯 helper `rename_with_retry` 注入错误以便测试 |
| `roots_for_registry` 返回类型 | `Result<Arc<RootSnapshot>, String>`；`service.rs:824` 仅 `.len()`/遍历 `root.enabled`（`:832-838`），适配 `snapshot.roots` |
| P2-01 测试 | 无需新增 LogicProbe 用例：`:12931` 已有 CJK 跨空白命中、`:12939` 已有 ASCII 不命中；唯一缺陷是 `MainWindow.cpp:1323` 缺第三参 |
| 测试 `:27617/:27655/:27702/:27734` | `:27617` 的 TTL 内旧快照断言改为 SWR 契约；`:27662/:27666/:27683/:27692` 失效测试保留；`:27734` 显式 invalidate+锁中毒→Err 契约保留 |
| `ps-ipc/messages.rs:252` | `MAX_ROOTS = 1024` 已存在；`RootInfo:708` |
| `source_roots` 查询 | `ORDER BY id`（`:1562`），快照可直接依赖 id 升序 |

## 2. P1-01：只读连接 + 不可变根快照

### 2.1 缺陷后果
每次 `BusinessStore::open`：打开 RW 连接、写 `PRAGMA journal_mode=WAL`、`synchronous=FULL`、执行迁移阶梯。查询/预览/状态 tick 路径反复执行 ⇒ 磁盘写、锁竞争、WAL 抖动；queryd 与 ingest 形成双写者。

### 2.2 数据结构

```rust
struct RootSnapshot {
    roots: Arc<Vec<RootInfo>>,        // id 升序，len <= ps_ipc::messages::MAX_ROOTS
    enabled: Arc<HashSet<u64>>,
    paths: Arc<HashMap<String, u64>>, // 词法规范化路径 -> root id
    path_by_id: Arc<HashMap<u64, String>>, // root id -> 原始路径（preview_root_path）
    loaded_at_ms: u64,
}

struct RootRegistryCache {
    current: Option<Arc<RootSnapshot>>,
    generation: u64,                  // 仅用于丢弃刷新中的过期 swap；快照本身不带 generation
    last_failure_ms: Option<u64>,     // 失败门控（成功不清零）
    last_error: Option<String>,
    last_warn_ms: Option<u64>,
    probe_fingerprint: Option<(u64, u64, u64, u64)>, // (db len, db mtime), (wal len, wal mtime)
    probe_at_ms: Option<u64>,
    refreshing: bool,
    invalidated: bool,
}
```

### 2.3 刷新协议（single-flight + generation + SWR）

1. 热路径持锁只做：读 `current` 的 `Arc` clone、判断 TTL/探测/在飞标志；**锁内不做任何 SQLite I/O**。
2. 需要刷新时：置 `refreshing=true`（RAII guard 保证异常时复位），锁外以 `open_read_only` 读取 roots；捕获 `generation`，仅在未变化时 swap 快照。
3. TTL 60s；另设 5s 指纹探测（只 `stat` `business.db` 与 `-wal`），指纹变化才触发刷新；探测失败不计入快速重试路径。
4. 刷新在飞时并发调用者立即用旧快照返回，不等待、不重复打开。
5. 刷新期间不取 `business_guard`；前后检查 `restore_active: AtomicBool`，restore 期间跳过刷新（refresh 开始前为 true 则直接返回旧快照；结束后若 generation 变化则丢弃结果）。
6. `< 2.5s` 内不重复 warn（`last_warn_ms` 限频）。

### 2.4 失败语义矩阵

| 场景 | 行为 |
|---|---|
| 冷启动首次刷新失败 | `roots_for_registry` 返回 `Err`（service tick 记 warn 并跳过本轮） |
| 有旧快照、刷新失败、未显式 invalidate | 返回旧快照（SWR），`last_attempt_ms` 门控 5s 重试 |
| 有旧快照、已显式 invalidate、刷新失败 | 返回 `Err`（对齐现有 `:27734` 契约：显式失效后不可静默用旧数据） |
| `enabled_root_ids` 无快照 | 返回 `None`（= 全部启用，保持 fail-open） |
| `enabled_root_ids` 有旧快照（含 invalidated） | 返回旧快照集合（过滤类语义允许 SWR） |
| `live_root_ids` 无快照 / 读取失败 | 返回 `Err`（不再静默空 Vec） |
| `duplicates` / `similar_to` 的 `root_id == 0` | `live_root_ids` 失败 → `Err`（不得把“无法读取”伪装成“没有命中”） |
| `preview_state_row` 的 `root_id == 0` | 根列表不可读 → `Ok(None)` → `PreviewStatus::NotIndexed`（只读预览降级，不把按键预览变成 IPC 失败）；`state_get` 真失败仍 `Err` |
| 根数量 > `MAX_ROOTS` | 返回 `Err`，不截断、不分配 |

### 2.5 `BusinessStore::open_read_only` 与 `snapshot_database_into`（v3 修订）

```rust
/// 查询侧：必须已是当前 schema；不建库、不 migrate、不写 PRAGMA。
pub fn open_read_only(file: &Path) -> Result<Self> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(file, flags)?;
    conn.busy_timeout(Duration::from_millis(300))?;
    // 不设 query_only / journal_mode / synchronous / foreign_keys；不 migrate；不建库
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if v != SCHEMA_VERSION { return Err(/* schema behind/ahead：明确错误 */); }
    Ok(Self { conn })
}

/// restore 侧：源可以是旧 schema 的用户备份；只读 + VACUUM INTO 生成一致快照。
/// 不校验 user_version（校验/迁移由后续 BusinessStore::open(tmp) 负责）。
pub fn snapshot_database_into(source: &Path, target: &Path) -> Result<()> { ... }
```

- `snapshot_database_into` 独立于 `BusinessStore` 实例：RO（`READ_ONLY|NO_MUTEX`，`busy_timeout 300ms`）+ **无 `query_only`** + `VACUUM INTO`；目标须不存在；路径按 UTF-8 校验并转义单引号（与 `backup_into` 同规则）。
- **不校验 `user_version`**：`_tmp/probe_rc4/snapshot_source_probe.py` 实证旧 schema（`user_version=5`）快照成功且原值保留；非 SQLite 文件 → `file is not a database`；`user_version=99` 快照成功（随后由 `open(tmp)` 拒绝为过新）。
- **hot `-journal` 拒绝在 restore 层完成**（见 §3.2）：探针实证崩溃残留 journal 时 RO 读取报 `attempt to write a readonly database`；RO 无法回滚 hot journal，必须先拒绝。
- 披露：只读连接仍会创建 `-shm/-wal`，需要数据库目录可写（与现状一致，不新增约束）。
- `vacuum_query_only_probe` 证明 `query_only` 会破坏 `VACUUM INTO`，故不设置。

### 2.6 调用点改造清单（v4：逐调用点复核）

| 函数/位置 | 现状 | 改造与返回类型 |
|---|---|---|
| `roots_for_registry(now_ms):11791` | 持锁调 `list_roots()`（RW open） | `Result<Arc<RootSnapshot>, String>`；锁内零 I/O；TTL+指纹+single-flight |
| `service.rs:824` | 已改为 `engine.roots_for_registry(engine.root_registry_now_ms())`，遍历 `snapshot.roots` | 完成；生产调用点统一走 `Engine::root_registry_now_ms()` |
| `enabled_root_ids():11031` | 每次 RW open，失败静默 `None` | `Option<Arc<HashSet<u64>>>`；走快照；无快照→`None`（fail-open） |
| `content_group_members():11047` | 内部调 `enabled_root_ids()` | 接收 `Option<&HashSet<u64>>`；调用点 `:11103/:11193` 传快照集合 |
| `distinct_group_members():10792` | 已是 `Option<&HashSet<u64>>` | 不改签名；调用点 `:10829` 用 `.as_deref()`，测试 `:18722` 同步 |
| `fold_content_hits():10856` | `enabled_root_ids()` 返回 `HashSet` | `as_deref()`/`Option<&HashSet>` 适配 |
| `duplicates():11130` | `root==0` 调 `live_root_ids()` | 用全量根快照 `roots`；`live_root_ids()` 失败→`Err` |
| `similar_to():11612` | 同上 | 同上 |
| `preview_state_row():12446` | `for root in self.live_root_ids()` | 根列表不可读 → `Ok(None)`（NotIndexed 降级）；`state_get` 真失败仍传播 `Err` |
| `live_root_ids():12468` | 静默空 `Vec` | `Result<Vec<u64>, String>`；无快照/读取失败→`Err`；按 id 升序 |
| `preview_root_path():12486` | 每次 RW open | 基于快照 `paths`；未命中→`None`；调用点 `:12256/:13032` |
| `normalized_root_paths_for_metadata():8380` | 静态函数，每次 RW open | 改为 `&self`，基于快照 `paths`；调用点 `:8337`；搜索热路径零开库 |
| `list_roots():11817` | RW open | `open_read_only`；schema 未迁移/不存在→明确错误，不建库 |
| `list_roots` 写路径调用 | `:6425/:6506/:6570/:6603/:6658` | 语义为读，保持调用；均在 `business_guard` 内 |
| `list_roots` filter plan | `:9231/:9277` | 同上 |
| `Request::ListRoots` | `:14061` | 同上（IPC 读） |
| `:8130` search backfill / `:9242` filter plan / `:6328` reload_notes | RW open | `open_read_only` |
| `load_vlm_runtime_config`（`:4153`, 调用 `:4369`） | RW open + migrate | **保持 RW**：ingest 启动期合法建库；运行期低频，披露 |
| queryd 构造器 `:4880-5090` | 不调用 `load_vlm_runtime_config` | 冷启动空目录时 RO `list_roots` 返回 Err，queryd 启动探针允许 indexd 缺席（披露） |
| 写路径 `add_root/remove_root/set_root/restore` | RW + `business_guard` | 成功后 `invalidate_root_registry()`；`restore` 期间 `restore_active=true` |
| `invalidate_root_registry():11809` | 私有 fn | 改为 `pub(crate)`，queryd 通过 `pub fn invalidate_and_refresh_root_registry()` 调用 |
| `restore_active` | 不存在 | `Engine` 增加 `AtomicBool`（两处构造 `:4550/:5090`，紧邻 `business_lock`），`set_restore_active(bool)` |

**时钟基准（v4 新增）**：缓存内 TTL/门控时间必须同一基准。生产调用点统一使用 `Engine::root_registry_now_ms()`（基于 `Engine.started` 单调时钟）；`service.rs:824` 改为传入该值。测试保留显式 `now_ms` 参数用于 TTL/5s 边界注入。

### 2.7 queryd 跨进程失效
- `AddRoot`/`RemoveRoot`/`SetRoot`/`RestoreBusiness` 在收到 ingest `Ack` 后调用 `engine.invalidate_root_registry()` 并触发一次刷新（异步、single-flight）。
- `RestoreBusiness` 转发前暂停刷新、Ack 后恢复（配合 `restore_active` 检查）。
- 兜底：TTL 60s + 5s 指纹探测，保证外部进程直接改库也能在探测窗口内收敛。

### 2.8 `index_status` 锁范围（P2-04）
- 先以只读连接取根快照（锁外）。
- 持 `indexers` 锁时只拷贝每 root 的 runtime 字段到有界 `Vec`（≤ `MAX_ROOTS`），立即释放。
- 释放锁后再做 `state_get_root` / `sample_backfill_get` / `heavy_backfill_get` 点读；单点失败返回明确错误字段，不 panic。
- 测试：阻塞探针（注入慢 state 读）证明锁等待与 state 读取无重叠。

## 3. P1-03：`restore_business` 换库加固

### 3.1 现状缺陷
- `fs::copy(source→*.db.restore-tmp)`（`:10513-10514`）：若 source 是正在使用的库且带未 checkpoint 的 `-wal`，复制出的主文件不一致。
- 删除 live `-wal/-shm/-journal` 无重试；探针证明其他 RO 连接存续时删除失败（`WinError 32`）。
- `fs::rename`（`:10527`）无重试；Windows 下句柄占用会抛 `AccessDenied/SharingViolation/LockViolation(5/32/33)`。

### 3.2 修法（`business_guard` 内顺序）
1. `restore_active = true`（RAII 复位），阻止根快照刷新。
2. source 校验（顺序固定）：
   a. 同目录存在**非空 `-journal`** → 拒绝（hot rollback journal；RO 无法回滚，见 v3 修订 6），错误信息提示用户关闭占用程序或改用备份文件；
   b. 清理 stale `business.db.restore-tmp` 及其 `-wal/-shm/-journal`；
   c. `snapshot_database_into(source, tmp)`：一致快照，读取差异用 WAL 中**已提交**帧；**不校验 schema**（旧备份合法）。
   非空 `-wal` 不拒绝：快照按已提交内容读取；若目录不可写导致 `-shm` 无法建立，错误明确失败且旧库完整。
3. live `PRAGMA wal_checkpoint(TRUNCATE)`，校验 `(busy, log, ckpt)`；busy 则 5×50ms 有界重试，仍 busy → 中止且旧库完整。
4. 删除 live sidecar：有界重试，`NotFound` 忽略。
5. 对 tmp 做 `BusinessStore::open(&tmp)` 验证+迁移（旧 schema 在此升级）；验证后 `wal_checkpoint(TRUNCATE)` 并清理 tmp sidecar。
6. `fs::rename(tmp→business.db)`：WinError 5/32/33 退避 20ms→120ms、最多 8 次；永久错误立即失败，旧库完整。
7. 成功后删 sidecar，`invalidate_root_registry()` + 锁外刷新。
8. 披露：`TRUNCATE` 可能 BUSY；restore 期间唯一写者假设；backup API 中途失败会污染 destination，故只允许 source→tmp。

## 4. P2-01：列表 CJK 跨空白高亮
- `apps/ps-gui-native/MainWindow.cpp:1323` → `FindMatchHighlights(std::wstring_view{text.c_str(), text.size()}, query, true)`。
- 语义由 `SearchMatchHighlight.h:632` 保证：跨空白仅限两个非 ASCII 词单元之间、最多 2 个分隔单元；纯 ASCII 不跨空白。
- LogicProbe：`"采 购\n验 收"` 命中 `"采购验收"`；`"foo bar"` vs `"foobar"` 不命中（已有相近用例 `:12931/:12939`）。

## 5. P2-06：POSIX 点文件
- `crates/ps-fs/src/lib.rs:379-380`（仅 POSIX cfg 块）改为：
  `let hidden = (file_name.starts_with('.') || hidden_attribute(&path)) && !limits.include_hidden;`
- Windows 走 `portable.rs`，不在本次改动范围。
- 现有 `scanner_hidden_policy_includes_hidden_files_and_directories`（`:681`）在 Linux/macOS 上即为回归用例。

## 6. 测试矩阵（先写测试/探针，再改代码）

### 6.1 根快照
- 冷启动读取成功；`TTL-1/TTL/TTL+1` 边界；
- 5s 指纹探测边界：指纹不变不刷新、变化触发刷新；`Arc::ptr_eq` 证明 warm 后查询零刷新、零开库；
- 16 线程查询 + invalidate 风暴：无死锁、无 panic、单飞（记录打开次数）；
- 刷新失败（库替换为目录）→ 旧快照可用 + 5s 门控 + 冷失败 `Err`；
- 显式 invalidate 后刷新失败 → `Err`（保留 `:27734` 契约）；
- 外部 root 新增：将 `:27617` 改写为 SWR 契约（TTL 内可见为允许行为；断言最终一致、不阻塞、不重复打开）；
- queryd `AddRoot` Ack 后立即失效（集成）；
- generation 竞态：刷新中再次 invalidate，旧 generation 结果被丢弃；
- schema behind（`user_version < 10`）→ 明确错误，不建库；
- MAX_ROOTS 超限 → `Err`；
- `enabled_root_ids` 无快照 → `None`；invalidated + 失败 → 旧快照；
- `live_root_ids` 失败 → `Err`（duplicates / similar_to）；
- 根列表不可读时 preview 降级 `NotIndexed`，不返回 IPC 失败（回归 `document_preview_root_zero_survives_an_unopenable_business_store`）；state 行损坏仍 `Err`；
- `normalized_root_paths_for_metadata` 与 `preview_root_path` 零开库（计数探针）；
- `:8130/:9242/reload_notes` 只读路径测试。

已落地测试（`crates/ps-engine/src/lib.rs`）：`roots_for_registry_serves_a_snapshot_inside_the_ttl`、`roots_for_registry_probe_sees_an_out_of_process_mutation`、`roots_for_registry_survives_a_concurrent_invalidation_storm`、`roots_for_registry_serves_stale_and_gates_a_failed_refresh`、`roots_for_registry_refuses_a_store_over_max_roots`、`warm_metadata_lookups_do_not_reopen_a_poisoned_store`、`restore_business_rejects_bad_sources_and_keeps_the_live_db_intact`、`restore_business_swaps_in_a_valid_backup_and_keeps_a_readable_live_db`、`document_preview_root_zero_survives_an_unopenable_business_store`；`crates/ps-engine/src/service.rs` 集成：`disabled_root_unregisters_but_keeps_data`（提交可见性轮询）。

### 6.2 restore
- 正常 restore；source 带 hot WAL（`snapshot_database_into` 路径）；
- **旧 schema 备份（`user_version=5`）**：快照成功 → `open(tmp)` 迁移 → restore 成功；
- **过新 schema（`user_version=99`）**：明确错误且 live DB 完整；
- **非 SQLite 文件**：明确错误且 live DB 完整；
- **崩溃残留 hot `-journal`**：restore 拒绝并给出可操作错误，live DB 完整；
- live WAL 未 checkpoint / 外部 RO busy → 有界中止；
- 外部 RO 连接 busy → 有界中止；sidecar 删除失败 → 中止；
- rename 注入 5/32/33 → 重试成功；永久错误 → 旧库完整；
- tmp sidecar 清理；restore 后快照刷新；queryd pause/resume。

### 6.3 P2-01
- `FindMatchHighlights(L"采 购\n验 收", L"采购验收", true)` 命中；
- ASCII 跨空白不命中；非 CJK 混合场景不放松。

### 6.4 P2-04
- 慢 state 读探针证明不持 `indexers` 锁；全量 root 含 disabled；state 失败 → 明确错误字段。

### 6.5 P2-06
- Linux/macOS：点文件/点目录在 `include_hidden=true/false` 两个方向；现有 `:681` 测试回归。

## 7. 无遗漏检查表

- [x] P1-01 全部已知 open 调用点已覆盖（`:11031/:11047 内部/:11086/:11597/:12446/:12468/:12486/:11791/:11803/:8380/:8130/:9242/:6328`）
- [x] `content_group_members` 内部 open 已删除，所有调用点/测试已更新
- [x] `duplicates`/`similar_to`/`preview_state_row` root==0 使用全量根快照
- [x] `open_read_only` 未设 `query_only`，`snapshot_into` 单独测试
- [x] 失败语义矩阵每格有测试
- [x] `:27617` 已改写为 SWR；`:27734` 契约保留
- [x] queryd Ack 后失效 + restore 暂停刷新
- [x] 所有生产调用点使用 `Engine::root_registry_now_ms()`，不与 service 时钟混用
- [x] `live_root_ids` 失败向 `duplicates`/`similar_to`/`preview_state_row` 传播 `Err`
- [x] queryd 冷启动空目录 Err 已披露且启动探针不误判
- [x] restore 后 `reload_notes` 失败的自愈语义已写入披露
- [x] rename 重试 helper 可注入 5/32/33 错误并有测试
- [x] restore 第 2-7 步均有失败路径测试
- [x] P2-01/P2-06 各一行 + 回归测试（P2-06 POSIX 分支需 Linux/macOS CI 实际执行，本机 Windows 仅 cfg 编译）
- [x] `cargo fmt --check` / `check` / `clippy -D warnings` 通过；`ps-engine`/`ps-business`/`ps-fs`/`ps-queryd` 全测试通过（workspace `--all-targets` 由 check/clippy 覆盖）
- [x] `_tmp` 之外无临时产物

## 8. 兼容性声明
- 不改 `SCHEMA_VERSION`、不改任何表结构、trie、向量文件格式；只读连接与快照均为进程内行为 → **无需重索引**。
- staging 现有索引与压测产物保持可复用。

## 9. 实施顺序与门禁
1. 本方案（已完成）；
2. 先写/改测试与探针（已完成）；
3. 逐行审计记录 `_tmp/audit/<module>/`（AGENTS §49 模板）（已完成，见 `_tmp/audit/rc_2026-12-05/`）；
4. 实现 P1-01、restore、P2-01、P2-04、P2-06（已完成）；
5. 门禁命令全部通过（fmt / check / clippy / 目标 crate 全测试；见 `_tmp/*_rc6.log`）；
6. 构建 RC 到独立输出目录（已完成，见 `_tmp/rc_build/`），**未替换 staging**；用户批准后再替换；
7. commit + push（含 `documents/prerelease/`；`ro_live/`、`ro_closed/` 已移入 `_tmp/probe_p1_01/`）。

## 10. 披露与延后项
- 只读连接会创建 `-shm/-wal`（需目录写权限）；
- `wal_checkpoint(TRUNCATE)` 可能 BUSY，restore 有界重试后中止；
- 双写者风险在修复后消除，但运行期 VLM config 读取仍为 RW（低频）；
- `fs::copy` 源带 hot WAL 的不一致风险 → 已由拒绝 sidecar / `snapshot_into` 覆盖；
- P2-05/P2-07/P2-02/P2-03/P3 见 §0；
- 探针 SQLite 版本与项目内置版本需分别标注；
- queryd 冷启动空目录时只读 `list_roots` 返回 Err：启动探针允许 indexd 缺席，属预期；
- restore 成功后 `reload_notes` 失败：live DB 已替换、搜索投影半修，**下一次启动由 boot projector 自愈**；不引入第二轮回滚。

## 11. 参考
- `documents/prerelease/PreRelease_Known_Errors_2026-12-04.md`
- `documents/prerelease/PreRelease_Final_Code_Audit_2026-12-04.md`
- `_tmp/audit/whole-project-readonly-audit-2026-12-05.md`
- `_tmp/audit/p1-01-fix-best-practice-2026-12-05.md`
- `_tmp/audit/p1-01-side-effects-recheck-2026-12-05.md`
- 探针：`_tmp/probe_p1_01/`（`ro_flags_check.py`、`vacuum_query_only_probe.py`、`restore_snapshot_probe.py`、`ro_live_probe.py`、`ro_closed_probe.py`、`wal_ro_probe.py`、`rc_ro_flags_probe.py`）
- 探针（v3）：`_tmp/probe_rc4/snapshot_source_probe.py`（旧/新 schema、空库、非 SQLite）、`crash_hot_journal_probe.py`（崩溃残留 journal）
- 官方原文（2026-12-05）：`lang_vacuum.html` §2.1 consistent snapshot / INTO 目标必须不存在；`wal.html` 只读 WAL 的 `-shm`/目录写权限；`atomiccommit.html` hot journal 回滚语义。
- 官方：rusqlite `OpenFlags`、sqlite.org `backup_finish`/`pragma_query_only`/`wal`、Microsoft `MoveFileExW`

## 12. RC7 补充修复（2026-12-06）

**范围**：诊断诚实性收尾 + 文档真实性；不改 schema/索引/向量格式 → **无需重索引**，staging 现有索引继续可用。

### 12.1 已实施
1. **KI-2026-11-25-06**：新增 `Engine::heavy_lane_block_reason(worker_present, gate_enabled, light_plane_ready, artifacts_present)`，
   按“操作意图优先”顺序输出四态真实原因：`PS_HEAVY=0，后台服务未启用` / `文本向量平面未就绪（BGE 或向量库缺失）` /
   `重型模型工件缺失` / `后台服务未启用`（worker 缺失兜底）。`model_lane_status` 与 `vlm_lane_status`
   改为消费 `Option<&str>`；仅在工件就绪时输出 `重型车道未运行（<原因>）`，`loaded` / `未启用` 分支语义不变。
2. **KI-2026-12-01-01**：`crates/ps-media/src/frames.rs` 模块注释改为诚实描述（解码顺序前 N 个关键帧），
   显式指向该条；抽帧行为不改，分段均匀采样按既定计划延后。

### 12.2 测试与门禁
- 新增 `heavy_lane_block_reason_names_the_real_blocker`（5 分支）；更新 `model_lane_status_reports_loaded_gate_disabled_and_lazy_states`
  与 `vlm_lane_status_names_the_missing_half`（缺失文本平面不得再显示“后台服务未启用”）。
- `cargo fmt --all -- --check`：通过。
- `cargo check --workspace --all-targets --all-features`：通过。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`：通过（零 warning）。
- `cargo test --workspace --all-targets --all-features -- --test-threads=1`：**3043 passed / 0 failed**（61 个套件；日志 `_tmp/rc_full_test.log`）。
- 逐行审计：`_tmp/audit/rc_rc7/20261206_011520.md`。

### 12.3 已知残留
- 诊断修复只改变文案归因，不改变“文本平面缺失时 heavy worker 不创建”的行为（按设计）。
- 视频相似阈值标定（12-01-02）、预览缓存可配（25-13）、解码上限（25-14）、
  analysis-lane 策略覆盖（30-01）继续按披露/延后处理。
- 覆盖率门（24-02）按**生产口径**实测 **86.00% 行**（23,130 / 26,894）、函数 52.69%，AGENTS §5.1
  「零未覆盖行」判定 FAIL；棘轮地板 `min-lines 82` PASS。89.91% 是含 `#[cfg(test)]` 脚手架的原始
  lcov 求和，不是发布门口径。等待用户豁免或棘轮补齐。

### 12.4 部署
- 本轮产物未替换 staging 二进制；staging 四进程与索引保持不变。是否需要替换由用户确认。

### 12.5 RC7 工具修复（2026-12-06）

- **`cargo xtask coverage` 永久 exit 1（工具缺陷）**：测量命令对每个 `exclude-crate` 传 `--exclude`，
  被排除 crate 在 lcov 中必然没有记录；`xtask/src/coverage.rs::audit` 却把「无记录」判成策略漂移，
  导致门径在正确策略下也永远失败。修复为：被排除 crate 无记录是预期状态（不再记 violation），
  §5.4 例外匹配不到插桩文件仍记 stale exception。
- 回归：`audit_accepts_an_excluded_crate_that_the_measuring_command_skips` 新增；
  `audit_reports_stale_exceptions_as_violations` 改写为只断言 stale exception。
- `cargo test -p xtask`：69 passed / 0 failed；`coverage-audit --ratchet-only` exit 0，5 条误报消失。
- 该修复只影响开发期度量工具，不进制品、不改索引/线格式 → **无需重索引**。

## 13. RC8 补充修复（2026-12-06）

**范围**：诊断诚实性收尾（KI-2026-11-25-15/16）；不改 schema/索引/向量格式 → **无需重索引**，staging 现有索引继续可用。

### 13.1 已实施
1. **KI-2026-11-25-15**：`PhotoError::TooLarge(u64)` 改为 `TooLarge { pixels, cause }`，
   `DecodeRefusal` 区分 `ZeroDimension` / `AxisExceeded` / `AreaExceeded` / `PlaneOverflow`；
   `decode_refusal_for()` 统一判定顺序（zero → axis → area），Display 按成因输出数值与上限。
   行为不变，仅诊断细分。
2. **KI-2026-11-25-16**：indexer 新增 `hash_samples`/`hash_failures`（会话累计、Relaxed 原子）；
   全量哈希与采样车道的读失败均计数并升为 WARN；`RootStatus` 追加两个 `serde(default)` 尾字段，
   CLI 状态行改为 `hashes=Xc/Yr/Zs/Wf`，UAT 收敛比较纳入两计数。

### 13.2 测试与门禁
- 新增/更新 `identity_sample_reused_for_stat_identical_upsert`、`identity_legacy_sample_is_recomputed_under_current_layout`、
  `identity_sample_read_failure_leaves_sample_none`、`identity_full_hash_read_failure_counts`、
  `sample_backfill_reads_oversized_row_then_latches_done`、`sample_backfill_read_failure_skips_row_and_advances_cursor`、
  `stat_change_rebuilds_identity_digest`、`assert_fresh_indexer_accessors` 的计数断言。
- `cargo fmt --all -- --check`：通过。
- `cargo check --workspace --all-targets --all-features`：通过。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`：通过（零 warning）。
- `cargo test --workspace --all-targets --all-features -- --test-threads=1`：**61 套件全部 ok，
  3046 passed / 0 failed / 7 ignored**（rc7 为 3043 passed，净增 3 个用例）；日志 `_tmp/rc8_full_test.log`。
- `cargo test -p ps-uat --test eval_scenarios`：**1 passed**；avg Recall@5=0.997、Recall@20=0.998、
  MRR@5=0.812、nDCG@20=0.860；延迟 p50=2.89ms、p95=6.66ms、p99=15.83ms（2226 采样）。
- 逐行审计：`_tmp/audit/rc_rc8/20261206_024511.md`。

### 13.3 部署
- 本轮产物未替换 staging 二进制；staging 四进程与索引保持不变。是否需要替换由用户确认。
- **UAT 门环境要求**：`ps-uat` 的 e2e 基线门会拉起 `_tmp/target/release` 下的 daemon 二进制。
  若 release daemons 早于本次 wire 变更构建，旧 daemon 返回旧 `RootStatus` 帧，
  新 client 反序列化报 `DeserializeBadBool`——这是 IPC 版本偏斜，不是代码缺陷。
  正确流程：先 `cargo build --release -p ps-indexd -p ps-queryd`，再跑 `cargo test -p ps-uat`。
