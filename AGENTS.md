# AGENTS.md

# Personal Search Engine — Rust 开发、审计与测试强制规范

**状态：Repository-level Mandatory Instructions / 强制执行**  
**适用范围：本仓库全部 Rust production code、测试、Benchmark、脚本、构建辅助工具、平台适配代码及 Agent 自动生成内容**  
**主要语言：Rust**  
**目标平台：Windows / macOS / Linux**  
**主要开发方式：Linux 无桌面环境开发后端；Windows 负责主要 GUI 与集成；正式产品三平台均提供 GUI**  
**项目许可证方向：GPL-3.0-or-later（正式发布前完成法律审查）**

---

# 0. 本文件的地位

本文件是所有 AI Coding Agent、自动化编码工具和人工开发者必须遵守的仓库级开发规范。

如本文件与某个临时实现习惯冲突：

> **以本文件为准。**

如架构实现与 `ARCHITECTURE.md` 冲突：

> **先停止实现，确认架构决策，再继续。**

禁止通过“先实现，后补规范”的方式绕开本文要求。

---

# 1. 总体工程目标

项目的技术优先级：

```text
1. 正确性
2. 可证明的正确性
3. 查询速度
4. 检索质量
5. CPU 使用可控
6. RAM 使用可控
7. I/O 使用可控
8. 可恢复性
9. 跨平台一致性
10. 依赖与维护复杂度
11. 最终制品体积
```

本项目强调：

```text
bounded CPU
bounded RAM
bounded queues
bounded caches
bounded threads
bounded I/O
bounded temporary storage
bounded retries
bounded query expansion
```

任何数据结构、队列、缓存、任务列表、线程池、递归、批处理、查询扩展，如果没有明确上限，都视为需要修复的问题。

---

# 2. 强制开发流程

每个模块、功能、Issue、Batch 必须严格执行以下顺序：

```text
1. 理解业务目标
2. 阅读相关架构与现有代码
3. 明确输入/输出/状态/边界
4. 设计接口与失败模型
5. 实现 production code
6. 完整逐行代码审计
7. 修复代码审计发现的问题
8. 单元测试
9. 覆盖率验证
10. 集成测试
11. 业务场景测试
12. 达到业务跑通后执行性能测试
13. 跨平台验证
14. 静态检查
15. 许可证检查
16. 临时文件清理
17. 最终 Definition of Done 检查
```

## 2.1 关键顺序要求

**逐行代码审计必须发生在正式测试之前。**

测试通过不能替代代码审计。

原因：

```text
tests prove observed cases
audit reviews all implemented logic
```

例如以下问题可能暂时没有被测试触发：

```text
overflow
resource leak
wrong retry semantics
deadlock path
unbounded allocation
path encoding assumption
platform-specific undefined behavior
error swallowed
wrong default
silent fallback
security boundary mistake
```

所以：

> **实现完成 → 逐行审计 → 修正 → 再测试**

是硬性规则。

---

# 3. Definition of Done

任何模块只有全部满足以下项目才可以标记完成。

```text
[ ] 业务需求已经实现
[ ] 架构边界正确
[ ] 已完成逐行代码审计
[ ] 审计问题已修复
[ ] cargo fmt 通过
[ ] cargo check 通过
[ ] cargo clippy 通过
[ ] production build 无 warning
[ ] 单元测试全部通过
[ ] 自有 production code 单元测试覆盖率 100%
[ ] 正常值测试完成
[ ] 最小值测试完成
[ ] 最大值测试完成
[ ] 边界前/边界点/边界后测试完成
[ ] 非法输入测试完成
[ ] 越界测试完成
[ ] 随机值/属性测试完成
[ ] 解析或协议边界的 fuzz 测试完成（适用时）
[ ] 模块集成测试完成
[ ] 真实业务场景测试完成
[ ] 测试尽可能使用真实组件
[ ] 跨平台相关代码已在对应 OS 测试
[ ] 达到业务场景跑通后，性能集成测试完成
[ ] CPU/RAM/I/O 没有出现无界增长
[ ] 崩溃/重启/恢复路径测试完成（适用时）
[ ] 新依赖许可证已审核
[ ] _tmp 之外无临时测试产物
[ ] _tmp 可以整体删除后重新运行所有测试
```

任何一项缺失：

> **模块状态不得标记为 Done。**

---

# 4. 强制逐行代码审计

## 4.1 审计范围

模块完成实现以后，在运行该模块正式测试前，必须对：

```text
全部新增 production code
全部修改 production code
受修改影响的相邻关键逻辑
```

执行逐行审计。

“逐行”意味着：

> **每一行可执行 production logic 都必须被主动检查，而不是只快速浏览 diff。**

---

## 4.2 审计输出

建议生成临时审计记录：

```text
_tmp/audit/<module>/<timestamp>.md
```

审计记录至少包括：

```text
Changed files
Reviewed line ranges
State invariants
Resource bounds
Concurrency assumptions
Error paths
Cross-platform assumptions
Unsafe blocks
Potential issues
Fixes applied
Remaining known risks
```

该审计记录是开发过程文件，可以清理，不要求提交仓库。

---

## 4.3 每行必须检查的问题

### Correctness

```text
这一行是否符合业务规则？
条件判断方向是否正确？
边界包含/排除是否正确？
状态更新顺序是否正确？
返回值是否正确？
```

### Integer / Numeric

检查：

```text
overflow
underflow
truncation
signed/unsigned conversion
usize/u64 conversion
duration conversion
timestamp arithmetic
offset + length
buffer size calculation
multiplication before allocation
```

优先使用：

```rust
checked_add
checked_sub
checked_mul
try_from
```

当 overflow 属于真正错误条件时。

禁止依赖 release 模式整数 wrap。

### Allocation

每个：

```text
Vec::with_capacity
String allocation
HashMap growth
buffer allocation
read_to_end
collect
clone
to_vec
```

必须检查：

```text
输入是否受控？
最大分配是多少？
损坏文件能否制造巨大分配？
是否可以 streaming/chunking？
是否会在循环中重复分配？
```

### Loop / Recursion

每个循环检查：

```text
终止条件
最坏迭代次数
输入驱动的无限循环
重试是否有上限
backoff
CPU busy loop
```

递归必须检查：

```text
最大深度
symlink loop
archive nesting
directory cycles
parser recursion
```

### Collections

每个集合检查：

```text
最大元素数
何时删除
是否会长期增长
是否需要 LRU
是否按 item 限制还是 bytes 限制
```

缓存优先按 bytes 设置硬上限。

### Filesystem

检查：

```text
Unicode
invalid UTF-8
case sensitivity
case preservation
symlink
junction
hardlink
mount point
long path
deleted while open
renamed while indexed
permissions
network disconnect
removable disk
```

禁止通用文件系统核心逻辑使用：

```rust
path.to_str().unwrap()
```

内部路径优先保持：

```rust
Path
PathBuf
OsStr
OsString
```

### I/O

检查：

```text
是否一次读取整个大文件？
能否 streaming？
buffer多大？
是否发生重复读取？
是否破坏 HDD 顺序访问？
是否会对 NAS 并发打开太多流？
```

TB 级媒体处理遵循：

```text
one read → fan-out features
```

### Error Handling

每个错误分支检查：

```text
是否 retry？
是否 permanent failure？
是否 surface user？
是否 mark dirty/reconcile？
是否吞掉错误？
是否丢失上下文？
```

library production code 禁止随意：

```rust
unwrap()
expect()
panic!()
todo!()
unimplemented!()
```

只有真正 programmer invariant 可以使用，并应有注释。

### Concurrency

每个：

```text
Mutex
RwLock
channel
atomic
thread
condition variable
```

检查：

```text
lock ordering
deadlock
starvation
blocking duration
queue capacity
shutdown semantics
cancellation
```

禁止默认无界 channel。

### Search / Index

查询路径检查：

```text
candidate hard cap
Top-K cap
fuzzy expansion cap
regex expansion cap
deadline
thread budget
stored field load count
snippet generation count
```

索引路径检查：

```text
writer memory budget
batch size
queue capacity
commit frequency
merge concurrency
free disk guard
```

### Unsafe

任何 `unsafe` 必须有：

```rust
// SAFETY: ...
```

解释：

```text
precondition
lifetime
aliasing
alignment
thread-safety
ownership
OS API contract
```

涉及 unsafe 的模块应额外执行：

```text
Miri where applicable
sanitizer/fuzz where applicable
```

### Cross-platform

所有：

```rust
#[cfg(target_os = "...")]
```

代码必须检查：

```text
另一平台是否有对应实现？
fallback 是什么？
行为语义是否一致？
error mapping 是否一致？
```

---

# 5. 单元测试覆盖率：100%

## 5.1 硬性要求

项目自有 production Rust code：

```text
Line coverage     = 100%
Function coverage = 100%
Region coverage   = 100%
```

Branch coverage 工具若无法稳定提供百分比，测试设计仍必须显式覆盖所有逻辑分支：

```text
if true / false
match every arm
Result::Ok / Err
Option::Some / None
early return
fallback
retry
timeout
cancel
```

---

## 5.2 Coverage 工具

首选：

```text
cargo llvm-cov
```

标准命令：

```bash
cargo llvm-cov \
  --workspace \
  --all-features \
  --all-targets \
  --fail-under-lines 100
```

生成报告：

```bash
mkdir -p _tmp/coverage

cargo llvm-cov \
  --workspace \
  --all-features \
  --all-targets \
  --lcov \
  --output-path _tmp/coverage/lcov.info
```

所有 coverage 临时产物：

```text
_tmp/coverage/
```

禁止提交。

---

## 5.3 平台代码覆盖

Windows/macOS/Linux 的 `cfg` 代码需要对应平台实际执行。

CI 至少：

```text
Linux coverage
Windows coverage
macOS coverage
```

禁止通过 mock OS enum 冒充真实平台 API 覆盖。

---

## 5.4 Coverage 排除

只允许：

```text
generated code
bindgen output
third-party code
pure ABI declarations
compiler-generated glue
```

排除必须有明确原因。

---

# 6. 单元测试输入规范

每个可测试逻辑至少覆盖以下类别。

## 6.1 正常值

典型有效输入。

## 6.2 Empty / Zero

```text
empty string
empty bytes
empty Vec
0
zero duration
empty query
```

## 6.3 Minimum

```text
minimum legal value
minimum configured capacity
one-element collection
one-byte buffer
one-result Top-K
```

## 6.4 Maximum

测试：

```text
maximum legal configuration
maximum allowed batch
maximum queue cap
maximum query length
maximum prefix length
maximum retry count
maximum cache budget
```

数值算法根据实际类型考虑：

```text
u8::MAX
u16::MAX
u32::MAX
u64::MAX
i64::MAX
i64::MIN
usize boundary
```

禁止真的申请接近 `usize::MAX` 的内存；测试 validation/rejection 和 checked arithmetic。

## 6.5 Boundary - 1 / Boundary / Boundary + 1

例如：

```text
MAX_QUERY_LEN = 4096
```

必须测试：

```text
4095
4096
4097
```

同理：

```text
K=0
K=1
K=MAX_K
K=MAX_K+1
```

## 6.6 Invalid / Out-of-range

```text
invalid enum
bad UTF-8 bytes where API accepts bytes
negative logical value through deserialization
offset > file size
length causing overflow
invalid IPC frame
bad magic
bad version
bad checksum
truncated data
corrupt index manifest
```

---

# 7. 随机值与 Property-based Testing

任何具有大输入空间的纯逻辑模块必须使用属性测试。

首选：

```text
proptest
```

适用：

```text
ID encoding
path normalization
query parser
ranking normalization
Top-K merge
range arithmetic
offset/length
journal codec
IPC frame codec
manifest codec
state transitions
```

随机测试必须可复现：

```text
seed
minimal failing input
```

典型属性：

```text
decode(encode(x)) == x
normalize(normalize(x)) == normalize(x)
result.len() <= K
Top-K sorted
no duplicate stable ID after fusion
```

---

# 8. Fuzz Testing

以下边界默认必须 fuzz：

```text
IPC frame parser
query parser
journal/WAL parser
manifest parser
binary metadata parser
archive metadata
PDF adapter boundary
media metadata boundary
path normalization from raw OS input
model manifest parser
```

优先：

```text
cargo-fuzz
libFuzzer
```

Fuzz corpus：

```text
_tmp/fuzz/
```

crash artifacts：

```text
_tmp/fuzz/artifacts/
```

发现 crash 后：

```text
1. 保存最小复现
2. 转成永久 regression test
3. 修复
4. 再 fuzz
```

---

# 9. 并发测试

多线程模块必须额外测试：

```text
simultaneous queries
query + index write
query + merge
watcher + reconcile
shutdown during work
cancel during work
resource budget exhaustion
```

适合的小型并发状态机可使用：

```text
loom
```

真实线程 stress：

```text
1000+ repeated runs
random scheduling delays
query cancellation storms
index update storms
```

输出：

```text
_tmp/stress/
```

---

# 10. 模块集成测试：强制

每个模块开发完成后必须有集成测试。

### SearchBackend

```text
write documents
commit
reload reader
query
update
delete
merge
restart
query again
```

### File watcher

```text
create
modify
rename
move
delete
directory create
directory delete
overflow/reconcile
```

### EngineState

```text
write
close
reopen
kill simulation
recovery
```

---

# 11. 尽可能使用真实组件，减少 Mock

集成和业务场景测试优先：

```text
real filesystem
real SearchBackend
real SQLite
real EngineState
real IPC
real daemon
real parser
real model runtime when testing model path
```

例如搜索测试不要只写：

```text
MockSearchBackend returns vec![...]
```

然后声称 SearchCoordinator 集成通过。

Mock/Fake 只用于难以强制触发的外部边界：

```text
cloud service
paid API
battery/thermal OS signal
rare OS error injection
```

即便使用 mock，也应另有真实边界集成测试。

FakeClock 允许用于：

```text
timeout
schedule
backoff
debounce
```

---

# 12. 业务场景测试：强制

## 12.1 Phase 1

### Fast file search

真实目录：

```text
100k / 1M files
nested dirs
Unicode
Chinese
ASCII
long names
duplicate names
```

查询：

```text
exact
prefix
path
extension
Chinese
mixed Chinese/ASCII
```

### Incremental file change

```text
create 1000
rename 500
modify 200
delete 300
move dirs
```

验证最终索引一致。

### Restart recovery

```text
indexing
→ hard kill daemon
→ restart
→ recover
→ search
```

### Business search

真实创建：

```text
note
bookmark
collection
schedule
```

验证：

```text
SQLite truth
→ Search projection
→ search result
```

## 12.2 后期场景

### Movie

```text
“有部摩托车飙车的电影”
“机器人动画片”
```

### Novel

```text
“击败恶魔的小说”
```

### Photo

```text
“适合做海报的旅游生活照”
```

### Duplicate

```text
same content
different encoding
different filename
```

功能一旦存在，就进入永久回归场景。

---

# 13. 性能测试：业务跑通后强制

某模块已经：

```text
unit tests pass
integration passes
business scenario works
```

以后：

> **对应集成测试必须增加性能测试。**

性能不能只靠单独 Benchmark 项目。

至少记录：

### Search

```text
query p50
query p95
query p99
first batch
CPU/query
RSS
page faults
```

### Index

```text
files/s
docs/s
bytes/s
CPU
RSS
disk reads
disk writes
write amplification
```

### Background

```text
idle CPU
idle RSS
merge CPU
merge disk writes
watcher latency
```

---

## 13.1 两级性能测试

### CI Smoke Performance

较小数据集：

```text
10k / 100k docs
```

用于发现明显回归。

### Fixed Hardware Performance

正式性能结论必须在固定机器运行，记录：

```text
CPU
RAM
OS
filesystem
storage
commit
rustc
backend version
```

输出：

```text
_tmp/bench-results/
```

---

## 13.2 性能回归

已有 baseline 后，对：

```text
p95
RSS
index size
CPU/query
write amplification
```

设置模块级允许回归阈值。

超过阈值：

```text
fail CI
or
require explicit performance review
```

---

# 14. Benchmark 规范

Microbenchmark：

```text
Criterion
```

系统 Benchmark：

```text
ps-bench
```

正式 Benchmark：

```text
release build
warmup
multiple iterations
distribution
```

禁止单次 `Instant::now()` 结果作为正式性能证据。

---

# 15. `_tmp` 临时文件强制规则

所有可随时删除、可重新生成的开发文件必须放：

```text
<repo>/_tmp/
```

包括：

```text
temporary test scripts
generated test data
large synthetic corpus
benchmark data
coverage reports
fuzz corpus
fuzz crash artifacts
profiling output
downloaded framework zip/tar
downloaded model files
temporary binaries
logs
trace files
flamegraphs
temporary database
temporary indexes
temporary vector stores
test media
unpacked external archives
debug dumps
audit reports
```

---

## 15.1 禁止默认使用系统 Temp

无特殊理由禁止：

### Linux/macOS

```text
/tmp
/var/tmp
$TMPDIR
```

### Windows

```text
%TEMP%
%TMP%
```

Rust 测试也不要默认：

```rust
tempfile::tempdir()
```

因为通常落系统 temp。

---

## 15.2 项目 Temp Helper

应提供：

```rust
test_support::tmp_dir(test_name)
```

生成：

```text
_tmp/tests/<crate>/<test-name>/<run-id>/
```

测试成功可以删除 run 目录；失败默认保留。

整个：

```text
_tmp
```

必须可以随时删除，之后重新运行测试可自动重建。

`.gitignore` 必须包含：

```gitignore
/_tmp/
```

---

# 16. 永久测试 Fixture

只有：

```text
small
deterministic
legally redistributable
essential regression fixture
```

可以进入：

```text
tests/fixtures/
```

禁止提交：

```text
large test video
downloaded archives
model weights
million-file corpus
temporary indexes
```

---

# 17. 测试数据生成

大规模数据通过 generator：

```bash
cargo run -p ps-testgen -- \
  files \
  --count 1000000 \
  --out _tmp/corpus/files-1m
```

generator 必须支持：

```text
deterministic seed
configurable size
edge-mode
```

Edge mode 至少生成：

```text
empty file
1-byte file
long filename
Unicode
Chinese
emoji
combining chars
same prefix
same filename in different dirs
deep hierarchy
wide hierarchy
duplicate contents
read-only
broken symlink where supported
```

---

# 18. 文件系统真实测试

文件系统是核心业务边界，必须真实测试。

## Windows

至少：

```text
NTFS
USN Journal
ReadDirectoryChangesW
long paths
Unicode
hard links
junctions
rename
volume ID
```

条件允许增加：

```text
exFAT
SMB
removable
```

## macOS

至少：

```text
APFS
FSEvents
case behavior
clone
Unicode normalization
```

## Linux

至少：

```text
ext4
inotify
inode
statx
symlink
mount
```

固定环境增加：

```text
Btrfs
reflink
NFS/SMB
```

---

# 19. SearchBackend Contract Test

所有 search backend 跑同一套 contract tests：

```text
empty index
one doc
many docs
exact
prefix
Chinese
phrase
field boost
filter
Top-K
K=0
K=1
K=max
update
delete
reinsert
commit
reload
restart
large common term
rare term
```

建议：

```rust
search_backend_contract!(TantivyBackend);
search_backend_contract!(XapianBackend);
```

---

# 20. EngineState Contract Test

统一覆盖：

```text
put/get
delete
batch
range
restart
overwrite
concurrent readers
single writer
invalid/corrupt state
crash/recovery
large identity set
```

---

# 21. IPC 测试

必须覆盖：

```text
partial frame
multiple frames in one read
large allowed frame
oversize frame
wrong magic
wrong version
disconnect mid-frame
client restart
daemon restart
cancel
stale response
parallel clients
```

真实集成：

```text
Named Pipe on Windows
Unix Domain Socket on Linux/macOS
```

---

# 22. GUI 测试

覆盖：

```text
rapid typing
result reordering
stale result
1000+ candidates
virtual list
Chinese IME
DPI scaling
window hide/show
hotkey
daemon unavailable
daemon restart
offline source
```

GUI 不持有业务 authority。

---

# 23. Parser 测试

每个 parser：

```text
valid minimal
valid representative
empty
truncated
corrupt
oversized declared length
unexpected encoding
unsupported feature
malformed metadata
```

损坏文件必须返回错误，不得导致 daemon 崩溃。

---

# 24. 恢复测试

持久化和索引模块必须覆盖：

```text
kill before commit
kill during batch
kill after commit
restart
duplicate replay
partial temp file
old generation
new generation
atomic switch
```

验证：

```text
no user data loss
search recover/rebuild
no infinite retry
```

---

# 25. Resource Limit 测试

每个资源上限都测试：

```text
below limit
at limit
above limit
```

包括：

```text
queue
cache
writer memory
candidate count
query expansion
preview size
parser depth
retry
```

验证正确执行：

```text
reject
evict
backpressure
defer
```

---

# 26. OOM 防护

不需要真的 OOM 主机。

使用：

```text
low configured budget
huge declared sizes
allocation guards
```

验证：

```text
reject
stream
graceful error
```

---

# 27. Timeout / Cancellation

覆盖：

```text
normal
deadline
cancel before start
cancel during work
cancel after result
stale generation
```

取消不得破坏索引状态。

---

# 28. Rust Formatting / Clippy

必须：

```bash
cargo fmt --all -- --check

cargo clippy \
  --workspace \
  --all-targets \
  --all-features \
  -- \
  -D warnings
```

production CI 禁止 warning。

---

# 29. `unsafe` 原则

优先 safe Rust。

允许 unsafe 的边界：

```text
OS FFI
mmap wrapper
SIMD
native backend FFI
media FFI
```

每个 block 必须有 `// SAFETY:` 说明。

unsafe wrapper 对外提供 safe interface。

---

# 30. Panic Policy

外部输入错误：

```text
Result
```

禁止用户文件导致 panic。

只有内部 invariant violation 可以 panic。

---

# 31. Error Type

结构化错误至少区分：

```text
NotFound
PermissionDenied
Unsupported
Corrupt
TransientIo
PermanentIo
Timeout
Cancelled
ResourceLimit
VersionMismatch
```

禁止依赖错误字符串解析业务逻辑。

---

# 32. 日志

使用：

```text
tracing
```

默认日志禁止记录：

```text
完整个人正文
私人 note body
完整搜索历史
原始模型输入
```

---

# 33. 热路径审计

热路径包括：

```text
query
Top-K
posting iteration
vector distance
fusion
```

所有：

```rust
.clone()
.to_owned()
.to_string()
.collect::<Vec<_>>()
```

都应检查必要性。

优先：

```text
borrow
slice
Arc
small Copy IDs
```

---

# 34. 路径规范

内部物理路径：

```text
PathBuf
OsString
```

搜索字符串 projection 与物理文件 identity 分离。

禁止 lossy path string 作为 file identity。

---

# 35. Thread Pool

禁止模块自行随意创建线程池。

统一通过：

```text
QueryGovernor
ResourceGovernor
```

预算。

逻辑池：

```text
QueryPool
IOPool
ParserPool
ModelPool
MaintenancePool
```

---

# 36. Channel

默认：

```text
bounded
```

队列满时必须有明确策略：

```text
backpressure
coalesce
drop stale
mark reconcile
```

---

# 37. Cache

缓存必须声明：

```text
purpose
key
max bytes
eviction
invalidation
```

无 hard bound 的 cache 禁止进入 production。

---

# 38. Dependency 规则

新增 crate 前检查：

```text
maintenance
license
transitive deps
unsafe/native code
platform support
runtime overhead
```

不要仅为少写几行代码引入大型框架。

---

# 39. 许可证检查

CI 使用：

```text
cargo deny
cargo audit
```

维护：

```text
THIRD_PARTY.md
SBOM
MODEL_BOM.json
```

模型的 code license、weight license、redistribution、commercial use 独立检查。

---

# 40. 外部下载规范

下载：

```text
framework archive
model
test corpus
tool binary
sample media
```

必须默认放：

```text
_tmp/downloads/
```

解压：

```text
_tmp/extracted/
```

---

# 41. 临时脚本规范

临时 Python/Rust/Shell/PowerShell：

```text
_tmp/scripts/
```

长期有用后再重构到：

```text
tools/
crates/ps-testgen/
```

并增加测试。

---

# 42. 禁止提交

```text
coverage reports
flamegraphs
profraw/profdata
downloaded models
generated large corpus
temporary indexes
temporary DB
benchmark raw logs
crash dumps
framework archives
external extracted repos
```

---

# 43. 测试命名

推荐：

```rust
fn parse_empty_frame_returns_error()
fn topk_k_zero_returns_empty()
fn journal_truncated_record_is_detected()
```

表达：

```text
condition + expected behavior
```

---

# 44. Snapshot / Golden

可用于：

```text
query AST
small protocol output
normalized display
```

Snapshot 更新必须人工审查。

---

# 45. 测试执行层次

日常：

```text
target unit
target integration
```

模块完成：

```text
workspace unit
coverage
integration
scenario
```

提交前：

```text
fmt
check
clippy
test
coverage
scenario
perf smoke when applicable
```

Nightly/固定机：

```text
full cross-platform
full corpus
performance
stress
fuzz budget
```

---

# 46. 建议统一 xtask

建议实现：

```text
cargo xtask audit
cargo xtask test-unit
cargo xtask test-integration
cargo xtask test-scenario
cargo xtask test-perf
cargo xtask coverage
cargo xtask clean-tmp
```

`xtask` 自身也需要测试。

---

# 47. Agent 完成任务前的强制报告

Agent 宣布模块完成前必须给出：

```text
Implemented:
...

Line-level audit:
- files reviewed
- issues found/fixed
- remaining risks

Tests:
- unit
- edge
- property
- fuzz
- integration
- scenario

Coverage:
100% / exception reason

Performance:
measured/not-yet-required
key numbers

Cross-platform:
Linux/Windows/macOS

Dependencies/licenses:
...

Temporary artifacts:
all under _tmp
```

禁止只回复：

```text
“已完成，测试通过。”
```

---

# 48. Agent 禁止事项

```text
跳过逐行审计直接测试并宣布完成
降低覆盖率换进度
把 mock 测试冒充真实集成测试
在系统 /tmp 或 %TEMP% 大量生成项目测试文件
把下载框架/模型塞进仓库
创建无界 channel
创建无界 cache
无上限创建线程
吞掉 parser/filesystem 错误
对用户文件 unwrap()
修改持久化格式但没有恢复测试
修改 SearchBackend 但没有 contract test
修改热路径但没有性能回归测试
```

---

# 49. 逐行审计模板

临时审计文件：

```text
_tmp/audit/<module>/<timestamp>.md
```

模板：

```markdown
# Line-level Audit

Module:
Commit/Working tree:
Reviewer/Agent:

## Files
- path: lines ...

## Invariants
- ...

## Correctness
- ...

## Boundaries
- ...

## Integer/Overflow
- ...

## Allocation
- ...

## CPU
- ...

## Memory
- ...

## I/O
- ...

## Concurrency
- ...

## Error Handling
- ...

## Cross-platform
- ...

## Unsafe
- ...

## Security
- ...

## Issues Found
1. ...

## Fixes Applied
1. ...

## Remaining Risks
- none / ...
```

正式测试只有在审计和问题修正完成后开始。

---

# 50. 最终质量原则

> **每一行 production code 先经过完整审计；每个逻辑单元达到 100% 单元测试覆盖；每个边界主动测试最小、最大、越界和 Boundary±1；大输入空间使用随机/属性测试；解析与协议边界使用 fuzz；每个模块完成后执行真实集成与业务场景；业务跑通以后通过性能集成测试锁定速度、CPU、RAM 和 I/O。**

以及：

> **所有可重新生成的测试数据、脚本、下载、索引、数据库、模型、日志、审计和分析产物统一进入仓库 `_tmp`；删除 `_tmp` 不得影响项目重新构建与重新测试。**

最终完成标准：

```text
Correct
Line-by-line Audited
100% Unit Covered
Edge Tested
Property Tested
Fuzzed where applicable
Integrated with real components
Scenario Proven
Performance Measured
Resource Bounded
Cross-platform
Recoverable
License Reviewed
Clean Repository
```
