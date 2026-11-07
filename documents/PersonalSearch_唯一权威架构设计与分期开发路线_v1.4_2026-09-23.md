# Personal Search Engine
# 唯一权威架构设计与开发路线

**文档版本：v1.4**  
**状态：Authoritative / 唯一权威基线（搜索内核与 EngineState 实现须经 Phase 0 Bake-off 冻结）**  
**日期：2026-09-23**  
**目标平台：Windows / macOS / Linux**  
**主要实现语言：Rust**  
**主要开发环境：Linux 无桌面开发环境（Backend Engine / daemon / CLI / Benchmark）+ Windows 桌面环境（GUI / 系统集成）；正式产品在 Windows / macOS / Linux 均提供 GUI**

> **2026-10-12 ADR-GUI-001 修正：** Windows 前端已由 `documents/ADR-GUI-001-Windows-Native-Frontend.md` 冻结为 WinUI 3 / Windows App SDK。本文中保留的 `egui/eframe` 段落是历史候选与测试思路，不再是 Windows 生产 GUI 基线；Rust UI crate 与 Windows GDI/自绘实验均已废弃。macOS/Linux 前端待独立 ADR。

---

## 0. 文档定位

本文是 Personal Search Engine 后续研发的唯一权威架构基线。

后续代码、PoC、组件替换、模型升级、性能优化均以本文为准。出现新的客观证据或本项目 Benchmark 结果时，通过 Architecture Decision Record（ADR）修改本文，禁止在业务代码中形成平行架构。

> **修改纪律（强制）：** 本文是唯一权威文档，修改门槛最高。任何 AI 编码 Agent 或自动化流程仅在仓库所有者**明示要求**修改本文时才允许改动；默认禁止自行改写本文内容。状态 / 进度 / 已实现清单（含 §74 Windows 开发重点、附录 B.3 等实施状态段落）一律以所有者指示为准，Agent 不得把“实现完成”当作自行更新本文的理由。架构分歧按本节 ADR 流程处理，且同样须先经所有者确认。

本文覆盖：

- 桌面进程模型；
- 前后端严格分离与 Backend-only 开发模式；
- Linux 无桌面开发模式与 Linux Desktop GUI 正式发布模式；
- Windows/macOS/Linux 文件变化感知；
- NTFS/APFS/ext4/Btrfs/网络文件系统差异；
- 本地磁盘、HDD、SSD、NAS、移动盘调度；
- SQLite/FTS/向量检索；
- 文档、图片、音频、视频索引；
- 内容身份与跨格式去重；
- 模型与推理运行时；
- GUI、IPC；
- 资源治理；
- 许可证和商业发布；
- 分阶段开发路线；
- 性能 SLA；
- Benchmark 和组件淘汰机制。

---

# 1. 产品目标

Personal Search Engine 的核心目标：

> **让用户通过自己还记得的“内容特征”，找到已经忘记文件名、路径、格式、时间甚至来源的个人内容。**

目标数据范围：

```text
Local Files
├── filename / path / metadata
├── PDF / Office / EPUB / HTML / Markdown / text
├── photos / screenshots / illustrations
├── audio / music
├── movies / videos
└── archives / supported containers

Personal Knowledge
├── bookmarks
├── saved webpages
├── selected webpage text
├── quick notes
├── random notes
└── search / access history

Derived Corpus
├── extracted text
├── OCR
├── ASR
├── image embeddings
├── video segment embeddings
├── fingerprints
├── duplicate/content identity
├── face clusters (optional)
└── ranking signals
```

典型检索场景：

1. **10TB 电影库**

   ```text
   “有部摩托车飙车的电影，帮我找一下”
   “有部讲机器人的动画片”
   ```

2. **数万份 PDF / 小说**

   ```text
   “有本关于击败恶魔的小说”
   “里面有一张恶魔图”
   ```

3. **TB 级照片**

   ```text
   “找张可以用在海报上的旅游生活照”
   ```

4. **跨格式内容身份**

   ```text
   同一专辑：
   WAV / FLAC / ALAC / single-FLAC+CUE / split tracks

   同一影片：
   4K REMUX / H265 / H264 / 不同文件名 / 加字幕 / 去片头

   同一照片：
   RAW / JPEG / resized / compressed / edited
   ```

---

# 2. 全局工程原则

## 2.1 优先级

所有技术决策按以下顺序优化：

```text
1. 查询响应速度
2. 检索 Recall / 排序质量
3. 后台索引吞吐
4. 用户前台无感
5. 稳定性与可恢复性
6. CPU / I/O 单位资源收益
7. 依赖和维护复杂度
8. 安装体积
```

安装体积属于二级指标。

当一个更大的模型或运行时能够显著改善：

- query latency；
- indexing throughput；
- Recall@20 / Recall@50；
- CPU-hours/TB；

且没有明显增加常驻负担，可以采用更大的组件。

## 2.2 组件准入原则

任何新组件必须回答：

```text
它解决什么当前缺口？
当前实现的实测瓶颈是什么？
新增后 Recall 提升多少？
新增后延迟下降多少？
新增多少 RAM？
新增多少 CPU？
新增多少 I/O？
新增多少运行时依赖？
许可证是否支持商业发布？
是否可以按需关闭？
```

缺少明确收益证据时维持现有实现。

## 2.3 证据等级

### A — 可进入正式基线

满足至少：

- 功能可直接验证；
- 许可证明确；
- 有独立/可复现证据，或已经通过本项目 Benchmark；
- 商业发布不存在已知阻断。

### B — PoC 候选

- 功能、接口、许可证基本明确；
- 性能主要来自项目方材料；
- 尚未通过本项目统一 Benchmark。

### C — 研发假设

- 技术路径合理；
- 需要本项目实测、量化或工程实现。

### X — 默认排除

包括：

- 商业权重许可不清；
- 强 copyleft 与目标发布方式冲突；
- 需要额外常驻服务器且收益不足；
- 大量依赖换取很小收益；
- 已有更轻方案覆盖主要需求。

---

# 3. 从现有桌面搜索产品吸收的设计原则

本项目不复制某一个产品，吸收已经被长期实践验证的架构模式。

## 3.1 Everything

Everything 在 NTFS 上利用 USN Journal 维护变化索引。

可吸收的设计：

```text
Filesystem-native fast path
+
persistent change cursor
+
startup catch-up
```

本项目扩展到：

- 内容全文；
- 多媒体；
- 语义；
- ContentIdentity。

参考：[S01][S02]。

## 3.2 Spotlight

Spotlight 的核心模式：

```text
background extraction
→ persistent metadata index
→ query searches index
```

这一结构直接验证：查询阶段应搜索已完成索引，文件解析留在后台。

参考：[S03][S04]。

## 3.3 Recoll

Recoll 把索引拆成多个阶段：

```text
filesystem walk
→ conversion/extraction
→ text processing
→ index update
```

并支持增量索引、OCR、语音转文本、移动盘。

本项目采用相同的流水线思想，并进一步增加：

- 有界队列；
- 优先级；
- ContentIdentity；
- 多模态；
- 自适应资源治理。

参考：[S05][S06]。

## 3.4 Baloo

Baloo 当前采用 session-wide 后台 indexer，并把 metadata extractor 设计为插件。

本项目采用：

```text
persistent daemon
+
parser/plugin boundary
```

参考：[S07]。

---

# 4. 唯一总体架构

## 4.1 核心结论

正式架构固定为四个彼此解耦的数据与执行域：

```text
1. Business Plane
2. Engine State Plane
3. Lexical Search Plane
4. Semantic Search Plane
```

### Business Plane

SQLite 仅承担本地应用业务信息：

```text
notes
bookmarks
collections
schedule
saved queries
UI settings
user preferences
manual tags
business-side history
source-root configuration
```

这些数据由用户显式创建、修改或配置，属于应用业务数据。

### Engine State Plane

搜索引擎运行需要的非业务状态使用独立轻量 EngineState：

```text
watcher cursor
scan cursor
volume identity
retry/failure state
parser/model version
content-identity maps
pending/background checkpoints
index generation metadata
resource-governor state
```

正式候选优先采用：

```text
redb
```

原因来自可核验事实：

- pure Rust；
- ACID；
- MVCC；
- crash-safe；
- MIT OR Apache-2.0；
- 当前稳定维护并声明稳定文件格式。

它不进入查询热路径。最终是否采用 redb，通过 Phase 0 的 `EngineState Bake-off` 与更简单的 append-only journal 方案比较后冻结。

### Lexical Search Plane

文件名、路径、标题、正文、OCR、ASR、标签投影、时间/类型过滤等真正的搜索数据进入专用 SearchBackend：

```text
ObjectIndex
ContentIndex
```

查询逻辑采用 Lucene/Solr 式：

```text
term dictionary
inverted postings
BM25
field weighting
Top-K collector
dynamic pruning / Block-WAND-like path where backend supports
phrase
prefix
bounded fuzzy
fast fields / doc values equivalent
immutable segments
merge
mmap / OS page cache
```

SQLite 不参与全文、文件名、路径或内容检索的首屏查询。

### Semantic Search Plane

语义向量采用独立 `VectorIndex`：

```text
text
image
video scene
audio
```

Lexical 与 Vector 在 QueryCoordinator 下并行执行，再进行 bounded Top-K fusion。

---

## 4.2 完整结构

```text
┌──────────────────────────────────────────────────────────────────────┐
│                           Frontend Clients                           │
│                                                                      │
│   Desktop GUI             ps-cli                 browser bridge      │
│   per-platform native     all platforms          short-lived         │
│   C++/WinRT / WinUI       terminal/API           native messaging    │
└──────────────┬─────────────────┬────────────────────┬────────────────┘
               │                 │                    │
               └─────────────────┴────────────────────┘
                                 │
                        Stable Local IPC Protocol
                                 │
┌────────────────────────────────▼─────────────────────────────────────┐
│                        personal-searchd                              │
│                    thin persistent process host                     │
│                                 │                                    │
│                                 ▼                                    │
│                          ┌──────────────┐                             │
│                          │  ps-engine   │                             │
│                          │ Rust backend │                             │
│                          └──────┬───────┘                             │
│                                 │                                    │
│      ┌──────────────────────────┼───────────────────────────────┐     │
│      ▼                          ▼                               ▼     │
│ QueryCoordinator          ProgressiveIndexer             File Engine │
│                                                                       │
│ ┌────────────────┐       ┌────────────────────┐        ┌───────────┐ │
│ │ QueryGovernor  │       │ Resource Governor  │        │ scanners  │ │
│ │ thread budget  │       │ bounded workers    │        │ watchers  │ │
│ │ channel fanout │       │ I/O budgeting      │        │ reconcile │ │
│ └───────┬────────┘       └─────────┬──────────┘        └─────┬─────┘ │
│         │                          │                         │       │
│   ┌─────┼─────────────┐            │                         │       │
│   ▼     ▼             ▼            ▼                         ▼       │
│ Object Content      Vector     parsers/models            EngineState │
│ Search  Search      Search                               / Identity  │
└────┬─────┬────────────┬───────────────────────────────────────┬──────┘
     │     │            │                                       │
     ▼     ▼            ▼                                       ▼
┌────────┐ ┌──────────┐ ┌─────────────┐                  ┌─────────────┐
│object  │ │content   │ │vector stores│                  │engine.redb  │
│index   │ │index     │ │mmap / ANN   │                  │or journal   │
└────────┘ └────┬─────┘ └─────────────┘                  └─────────────┘
                │
          ┌─────▼──────┐
          │ textstore  │
          │ compressed │
          └────────────┘

               Business-side, off search hot path
                           │
                           ▼
                    ┌─────────────┐
                    │ business.db │
                    │   SQLite    │
                    └─────────────┘
```

---

## 4.3 Backend-first 开发模式

Linux 开发机器可以没有桌面环境，只构建：

```text
ps-engine
ps-daemon
ps-cli
ps-bench
```

即可完成：

- native filesystem scanner；
- watcher；
- reconciliation；
- EngineState；
- search-engine indexing；
- lexical query；
- vector query；
- parallel fusion；
- parser；
- model inference；
- resource governor；
- crash recovery；
- benchmark。

正式产品在：

```text
Windows
macOS
Linux
```

均提供桌面 GUI；Windows 使用 WinUI 3，macOS/Linux 后续由独立 ADR 决定。

GUI 与 Backend 只通过协议耦合。

---

## 4.4 `ps-engine` 是核心产品单元

`personal-searchd` 只负责：

```text
process lifetime
IPC listener
user-session integration
Engine bootstrap
graceful shutdown
logging/tracing
```

以下全部位于 `ps-engine` 或其下层 crate：

```text
filesystem
search
indexing
ranking
ContentIdentity
model
resource governor
recovery
```

---

## 4.5 搜索数据的最终 authority

对本地文件和可重新生成内容：

```text
Raw filesystem / source data
        │
        ▼
Search Index Projection
```

源文件是原始事实来源。

SearchBackend 的索引文件是：

> **运行期检索权威投影**

当搜索索引损坏，可以从文件系统和业务数据重新构建。

业务数据自身仍由 SQLite 持久化。

EngineState 只提供：

```text
incremental cursor
checkpoint
identity lookup
failure/retry
```

不承担大规模全文查询。

---

## 4.6 前后端严格边界

GUI 禁止直接访问：

```text
business.db
engine.redb
object index
content index
vector files
model files
watcher
parser
```

所有搜索与状态经 Backend Protocol。

这使得：

```text
Linux backend-only development
Windows GUI development
macOS integration
third-party client
TUI
```

都能复用同一 Engine。

# 5. 进程模型

## 5.1 双守护进程（split，ADR-EXEC-002）

自 v1.4 起，权威进程形态是**两个守护进程 + 两个前端进程**：

```text
personal-indexd   生产常驻：扫描/变化感知/索引/后台维护/EngineState
personal-queryd   生产常驻：搜索/读取/镜像 SearchBackend/QueryGovernor
Desktop GUI / ps-cli   按需启动：搜索/CLI/管理
legacy ps-daemon  = compatibility/deprecation only（B5 launcher 收口已完成，
                   仅监督 split 进程；无业务执行路径）
```

分工（替代旧的“单一常驻后台进程”）：

- `personal-indexd`：文件变化感知（watcher / USN 增量）、初始扫描、增量扫描、索引写入、
  后台模型推理、数据库、ContentIdentity、缓存、资源治理、merge/compact 维护；
- `personal-queryd`：搜索服务（只读镜像 SearchBackend）、查询治理、stale-generation 防御、
  IPC 面向 GUI/CLI；
- legacy `ps-daemon`：仅保留以兼容旧配置/旧脚本；不承载生产执行逻辑；
  其 split 化后已退化为 launcher，按 B5 维护面收口保持直至删除。

### Windows

优先使用 per-user logon autostart，默认不安装高权限 Windows Service。

NTFS USN/MFT 快路径如果确实需要额外权限，采用单独最小辅助程序：

```text
ps-fs-helper.exe
```

辅助程序只提供：

```text
read volume metadata
read USN records
enumerate supported file records
```

helper 的统一命名与职责边界（NTFS MFT 枚举、USN Journal、卷元数据以及其他需要特殊权限的 filesystem fast path 是否纳入）由 Phase 1 的 Windows Fast Path ADR 冻结；名称随职责边界确定，不先于职责固定。 helper 名称统一为 `ps-fs-helper.exe`，`ps-usn-helper` 命名废弃。

主 daemon 长期以普通用户权限运行。

### macOS

使用 `LaunchAgent`。

### Linux Desktop / 正式产品

Linux 是正式桌面平台，与 Windows/macOS 同样提供桌面 GUI。

daemon 优先由：

```text
systemd --user
```

管理。

没有 systemd 时：

```text
XDG autostart / manual daemon
```

GUI：

```text
Linux native GUI (ADR pending)
→ Wayland/X11
→ local IPC
→ personal-queryd
```

### Linux 无桌面开发模式

这是**开发/CI运行方式**，不是产品功能裁剪版：

```bash
personal-indexd --config ... &
personal-queryd  --config ... &
ps search ...
ps benchmark ...
```

此模式用于：

- 后端开发；
- 自动化测试；
- 大规模索引测试；
- 模型 CPU benchmark；
- 文件系统测试；
- 服务器/远程开发机。

它与 Linux Desktop 使用完全相同的 Backend Engine、数据库和协议。

## 5.2 Desktop GUI

按需启动。

职责：

- Launcher；
- 搜索输入；
- 流式结果；
- Preview；
- Settings；
- Index status；
- Duplicate/version details；
- Notes / bookmarks。

GUI 退出不影响 daemon。

## 5.3 `ps-cli`

复用完整查询和管理 API：

```text
ps search
ps status
ps add-root
ps reindex
ps pause
ps benchmark
ps doctor
```

Linux 无桌面开发环境主要依赖 CLI 和 Backend API；Linux 正式桌面版本同时提供完整 GUI。

---

# 6. Rust Workspace

```text
personal-search/
│
├── Cargo.toml
├── Cargo.lock
├── ARCHITECTURE.md
├── THIRD_PARTY.md
├── MODEL_BOM.json
├── ADR/
│
├── crates/
│   ├── ps-engine/          # Backend facade / orchestration
│   ├── ps-domain/
│   ├── ps-config/
│   ├── ps-business/        # SQLite business plane only
│   ├── ps-engine-state/    # redb/journal abstraction
│   ├── ps-search/          # SearchBackend + QueryCoordinator
│   ├── ps-search-tantivy/  # Phase-0 candidate adapter
│   ├── ps-vector/
│   ├── ps-indexer/
│   ├── ps-fs/
│   ├── ps-dedupe/
│   ├── ps-parser-core/
│   ├── ps-parser-text/
│   ├── ps-parser-office/
│   ├── ps-parser-pdf/
│   ├── ps-media/
│   ├── ps-model/
│   ├── ps-ipc/
│   ├── ps-platform/
│   └── ps-bench/
│
├── apps/
│   ├── ps-daemon/
│   ├── ps-cli/
│   ├── native UI clients (per-platform; WinUI 3 for Windows)
│   ├── ps-native-bridge/
│   └── ps-fs-helper/         # Windows optional
│
└── models/
    ├── manifest/
    └── converters/
```

Cargo feature：

```text
gui
semantic
ocr
media
asr
face
pdfium
windows-usn
wayland-portal
deep-index
```

Backend-only build 必须能够完全排除 GUI、windowing、font、Wayland/X11/Win32 desktop UI 依赖；平台 GUI 客户端不属于 Backend crate graph。

---

# 7. GUI 基线

## 7.1 Windows

**WinUI 3 / Windows App SDK**，实现语言为 C++/WinRT；`.NET` 排除在前端候选之外。选型依据、边界、废弃范围与验收 gate 见 `ADR-GUI-001-Windows-Native-Frontend.md`。

全局热键走 Win32 `RegisterHotKey` / `WM_HOTKEY`；托盘走 Shell notification area interop。Windows 前端不得实现业务搜索逻辑。

## 7.2 macOS / Linux

尚未选型。不用 WinUI 作为跨平台方案；后续平台分别通过 ADR 决定。

## 7.3 共同要求

GUI 与 Rust daemon 进程分离；前端只消费 IPC。搜索框、结果列表、过滤器、Preview、Settings、托盘、热键、IME、DPI 和无障碍必须满足 `documents/audit/documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md` 与对应平台 ADR。静止 GUI 禁止固定帧率 repaint。

## 7.3 字体

不把大型 CJK 字体打进 binary。

运行时发现系统字体：

### Windows

```text
Microsoft YaHei UI
Segoe UI
system fallback
```

### macOS

```text
PingFang SC
SF Pro
system fallback
```

### Linux

```text
fontconfig
Noto Sans CJK if installed
system fallback
```

必要时提供可选字体包，核心程序保持系统字体优先。

## 7.4 全局快捷键

### Windows

使用 Win32 `RegisterHotKey` 快路径。

### macOS

使用原生 global hotkey adapter。

### Linux X11

X11 global shortcut adapter。

### Linux Wayland

使用 XDG Desktop Portal `GlobalShortcuts`。

官方 portal 已提供跨 compositor 的全局快捷键 session API。[S10]

Rust 可通过 `ashpd` 调用，该 crate 为 Rust wrapper、MIT。[S11]

Wayland portal 仅存在于 GUI 进程，daemon 不引入 D-Bus/async portal runtime。

---

# 7A. 前后端接口契约

## 7A.1 前端无状态原则

GUI 不承担索引状态的权威保存。

GUI 可以缓存：

```text
current query
visible results
preview cache
UI preferences
```

权威状态均由 Backend 保存。

因此 GUI 可以随时：

```text
crash
restart
upgrade
```

而不会破坏索引任务。

## 7A.2 Backend API 能力域

统一 API 分成：

```text
Search API
Catalog API
Index API
Source API
Note/Bookmark API
Status API
Config API
Preview API
Admin/Diagnostics API
```

例如：

```text
search(query, filters, cursor)
cancel_search(request_id)
get_item(id)
get_preview(id)
open_target(id)
add_source(path)
pause_indexing()
resume_indexing()
get_index_status()
```

## 7A.3 流式搜索

搜索协议必须天然支持：

```text
initial lexical result
→ semantic merge
→ async refinement
```

前端通过稳定 `result_id/content_id` 更新分数和排序，避免整页结果不断重建。

## 7A.4 协议版本

IPC protocol 独立于 GUI 版本：

```text
protocol_major
protocol_minor
capabilities[]
```

这样可以支持：

- CLI 与 GUI 同时连接；
- Backend 单独升级；
- 后续第三方前端；
- 开源插件/客户端。

---

# 8. IPC

## 8.1 唯一架构

```text
Windows
→ Named Pipe

Unix/macOS
→ Unix local socket
```

应用层使用 `interprocess` 的 local socket abstraction。

它在 Windows 使用 Named Pipe、Unix 使用本地 socket，绕开 TCP 网络栈。[S12]

## 8.2 默认不使用

```text
localhost HTTP
REST server
gRPC
WebSocket
Tokio-based daemon-wide runtime
```

## 8.3 协议

```text
FrameHeader {
    magic
    protocol_version
    message_type
    request_id
    payload_length
}

payload
→ compact binary serialization
```

### 8.3.1 Wire Format 冻结（协议级约束）

IPC 帧的所有定宽整数字段统一采用小端字节序：

```text
magic             原始字节，不编码整数
protocol_major    u16 LE
protocol_minor    u16 LE
message_type      u16 LE
request_id        u64 LE
payload_length    u32 LE
```

payload 序列化 codec（及 codec 的版本/配置，例如 integer encoding、enum encoding、length encoding）属于 wire format 的一部分，与端序一同冻结。

跨三平台的协议测试必须包含固定 golden wire vectors：以硬编码字节序列断言真实编码输出，防止端序或 codec 被静默改变。

任何端序或 codec 变更必须通过新的 IPC Wire Format ADR。

必须支持：

```text
SearchStart
SearchBatch
SearchRefine
SearchEnd
CancelSearch
Status
IndexControl
Config
```

第一屏结果以 batch 方式立即返回。

## 8.4 IPC 安全

Unix：

```text
socket permission = 0600
```

Windows：

```text
Named Pipe DACL = current user
```

不监听 TCP port。

---

# 9. Daemon 并发模型

Daemon 采用：

> **单进程 + 多个明确职责线程池 + bounded queues**

默认不引入全局 async runtime。

```text
Watcher Thread(s)
        │
        ▼
Event Normalizer
        │
        ▼
Priority Scheduler
        │
 ┌──────┼───────────────┐
 ▼      ▼               ▼
IO      Parser          Model
Pool    Pool            Pool
 │       │               │
 └───────┴──────┬────────┘
                ▼
          Single DB Writer
```

额外：

```text
IPC accept/query workers
Query high-priority executor
Resource Governor
Checkpoint/Maintenance worker
```

## 9.1 Bounded Queue

所有后台队列必须有容量上限。

文件变化高峰允许：

```text
coalesce
drop redundant MODIFY
mark root NEED_RECONCILE
```

确保文件变化风暴无法导致无限内存增长。

## 9.2 优先级

```text
P0  用户 query / IPC
P1  用户正在查看的 candidate refinement
P2  新建/刚修改文件的 metadata + text
P3  normal background indexing
P4  OCR / vision / ASR
P5  cold-library enhancement
```

P0 永远不会等待 P4/P5。

---

# 10. 文件身份模型

路径不承担文件唯一身份职责。

数据模型：

```text
Asset
└── physical filesystem object

PathAlias
└── one or more current paths

Content
└── logical content identity

Segment
└── searchable unit inside content
```

## 10.1 Windows

文件身份优先：

```text
VolumeSerialNumber
+
FILE_ID_128
```

Microsoft 文档明确说明该组合可以在一台计算机上唯一识别一个文件。[S13]

因此：

- rename 不创建新 Asset；
- hard link 可以落到同一 Asset；
- path 只作为 PathAlias。

## 10.2 Linux

基础身份：

```text
filesystem/device identity
+
inode
```

`inode` 只在单个 filesystem 内唯一。[S14]

新内核可额外使用：

```text
statx mount id
subvolume id
```

加强 mount/subvolume 识别。[S15]

## 10.3 macOS

采用：

```text
volume identity
+
inode/file id
```

APFS clone 仍视为不同 Asset。

APFS clone 可以共享底层 blocks，并在修改后产生独立数据。[S16]

ContentIdentity 通过内容 fingerprint 决定，避免把 block-sharing 与内容身份混在一起。

---

# 11. 文件变化感知

统一接口：

```rust
trait ChangeSource {
    fn start(...);
    fn cursor(...);
    fn reconcile_needed(...);
}
```

每个平台采用原生快路径。

---

# 12. Windows 文件扫描与变化感知

Windows 正式实现两条路径：

```text
Fast Volume Path
+
Portable Folder Path
```

## 12.1 NTFS Fast Volume Path

### Initial enumeration

**实现状态（v1.4）：IMPLEMENTED。**
`ps-fs` 已落地 whole-volume `FSCTL_ENUM_USN_DATA` 快路径（`scan_tree` 卷根闸门，
`MFT_ENUM_DATA_V0`，见 A.1 与附录 B），非卷根/非 NTFS/无卷权限/UNC 自动走 §12.2。

优先使用：

```text
FSCTL_ENUM_USN_DATA
```

Microsoft 文档明确说明该 API 可枚举 USN/MFT records。

用途：

```text
full-volume initial object enumeration
file reference number
incremental cursor bootstrap
```

这吸收 Everything 的核心经验：

```text
MFT-style enumeration
+
USN Journal incremental monitoring
```

Fast Path 可以放入最小权限 helper：

```text
ps-fs-helper.exe
```

主 daemon 保持普通用户权限。

### Incremental changes

**实现状态（v1.4.1）：IMPLEMENTED / PRODUCTION WIRING 闭环完成。**
`ps-fs` 已实现 `FSCTL_READ_USN_JOURNAL` 解码库（`UsnCursor` / `JournalEvent` /
`RenamePending` / USN 记录边界安全解码）；`WatchPolicy::Journal`（配置 `watch =
"journal"|"usn"`）已接到 `personal-indexd` 的
`WatchMode::JournalWith`。引擎 attach 在 Journal 模式下从 EngineState 读取持久化
cursor（key `b'c' + root_id`，32 字节）并传给 `ChangeSource::start_resumable`，
索引 pump 每批把最新 published cursor 幂等写回 state（at-least-once + 幂等 upsert，
cursor 损坏/版本变化按无 cursor 处理 → journal 全量 catch-up）。**重启后不再依赖
watcher + reconcile**；USN 增量闭环 = v1.4 Windows P0 已完成（见 §74 与附录 B）。

```text
FSCTL_READ_USN_JOURNAL
```

保存：

```text
journal id
next USN
volume identity
```

daemon crash/restart 后从 cursor catch-up。

### ReFS

Microsoft 提供 ReFS 对应的 MFT_ENUM_DATA_V1 / USN record 版本。

能力检测后启用。

---

## 12.2 Portable Folder Path

用于：

```text
FAT/exFAT
unsupported volume
folder-only indexing
network share
no helper/no privilege
```

目录枚举：

```text
FindFirstFileExW
+
FIND_FIRST_EX_LARGE_FETCH when supported
```

微软文档明确说明 `FIND_FIRST_EX_LARGE_FETCH` 使用更大的目录查询 buffer 来提高 find 操作性能。

实时变化：

```text
ReadDirectoryChangesW
```

使用 overlapped/asynchronous I/O。

---

## 12.3 Watcher overflow

任何实时 watcher 都被定义为：

```text
fast hint
```

持久正确性来自：

```text
USN catch-up
or
reconciliation scan
```

当：

```text
ERROR_NOTIFY_ENUM_DIR
buffer overflow
journal reset/id changed
volume remount
```

发生时，标记 root：

```text
NEEDS_RECONCILE
```

---

## 12.4 Windows File Identity

优先：

```text
VolumeSerialNumber
+
FILE_ID_128
```

路径只是 searchable alias。

因此 rename：

```text
update Object doc
```

而不是创建新逻辑文件。

> **实现状态（2026-09-22 已落地）**：`physical_identity_of_path` 在 Windows 走
> `CreateFileW + GetFileInformationByHandle`（`ps_fs::physical_file_identity`，
> `crates/ps-fs/src/usn.rs`），返回 `(VolumeSerialNumber, nFileIndexHigh:nFileIndexLow)`
> 64-bit file index：rename 稳定、hardlink 共享、删除重建后索引变化，与 Unix `(dev, ino)`
> 契约对齐。FAT/exFAT 无稳定 file id（index=0）时回退 size+mtime identity。
> 未采用 128-bit `FILE_ID`（`GetFileInformationByHandleEx` FileIdInfo）：本合约只要求
> 存活期内 rename-stable 身份，64-bit index 已足够且与 Unix 契约同构。
> 测试：`ps-fs` `physical_file_identity_stable_and_nonzero_on_real_volume` /
> `physical_file_identity_missing_path_returns_none`；`ps-engine`
> `upsert_writes_confirmed_identity_row`、`hardlink_twin_content_identity`、
> `duplicates_of_groups_same_hash_and_shared_dev`（Windows 现走真实 file id）。

---

# 13. macOS 文件扫描与变化感知

## 13.1 Initial enumeration

优先测试：

```text
getattrlistbulk()
```

Darwin/XNU 文档明确说明该系统调用可以：

> 一次迭代多个目录项并批量返回请求的文件属性。

这比：

```text
readdir
+
per-file stat
```

更适合作为 APFS 本地盘的快速扫描候选。

正式 adapter：

```text
MacBulkScanner
```

需要请求最小属性集合：

```text
name
object/file id where available
type
size
mtime
flags needed by indexer
```

避免为了首扫读取无关属性。

如果 filesystem/attribute 不支持：

```text
fallback readdir/getattrlist
```

---

## 13.2 Incremental

使用：

```text
FSEvents
```

保存：

```text
event id
root identity
```

Apple 文档明确要求在：

```text
KernelDropped
UserDropped
MustScanSubDirs
```

情况下重新扫描对应路径。

---

## 13.3 Dataless / Cloud files

Apple 技术说明明确提醒应用避免无意 materialize dataless files。

因此：

```text
metadata indexing
```

不触发云端文件实体下载。

需要正文时：

```text
placeholder detected
→ deferred content job
→ user policy
```

---

## 13.4 APFS

需要正确处理：

```text
clone
COW
snapshot-visible paths
case-sensitive / case-insensitive volumes
```

APFS clone 中两个文件仍是独立 Object。

ContentIdentity 再决定是否属于同一 Content。

---

# 14. Linux 文件扫描与变化感知

## 14.1 Initial directory enumeration

Linux 快路径基于：

```text
readdir/getdents64 semantics
```

`getdents64` 一次返回多个 directory entries，并带：

```text
inode
name
d_type where filesystem supplies it
```

对于：

```text
ext4
Btrfs
```

等常见文件系统，`d_type` 经常可用。

当 `d_type != DT_UNKNOWN`：

```text
避免为了判断 file/dir 再做一次 stat
```

需要 size/mtime/file identity 等属性时调用：

```text
statx()
```

只请求需要的 mask。

`statx` 还可以提供：

```text
mount id
birth time when supported
subvolume id on supported new kernels/filesystems
```

这对 mount/subvolume identity 有价值。

## 14.2 Implementation policy

第一实现优先使用稳定 Rust/std/libc 封装。

只有 profiler 证明 syscall/metadata overhead 成为首扫瓶颈时，再实现更底层的批量 `getdents64` scanner。

避免为了理论性能过早增加 unsafe syscall parser。

---

## 14.3 Incremental

使用：

```text
inotify
```

必须处理：

```text
IN_Q_OVERFLOW
max_user_watches
max_queued_events
new subdirectories
unmount
rename pairing
```

Linux man page明确指出 event queue 可能 overflow，健壮应用需要重建相应缓存/状态。

---

## 14.4 Filesystem differences

### ext4

本地普通目录树：

```text
inotify
inode identity
d_type usually available
```

### Btrfs

额外处理：

```text
subvolume
reflink
COW
mount/subvolume identity
```

Btrfs reflink 产生共享 blocks、逻辑上独立文件。

### XFS

采用通用 inode/statx/inotify 路径。

### NFS / SMB / FUSE

远端变化可能绕过本机 watcher。

因此：

```text
watch event = optimization
scheduled reconciliation = correctness path
```

---

## 14.5 Linux watch resource

daemon 启动时读取：

```text
/proc/sys/fs/inotify/max_user_watches
/proc/sys/fs/inotify/max_queued_events
```

根据 root规模估算需求。

资源不足：

```text
do not silently fail
→ switch affected root to hybrid/poll mode
→ surface diagnostic
```

# 15. 通用 watcher fallback

Rust `notify` 作为通用 fallback/快速开发层。

它当前支持：

- Windows；
- macOS；
- Linux；
- polling fallback；

并公开列出网络文件系统和大目录相关 caveat。[S21]

正式高性能路径仍保留平台原生 adapter。

---

# 16. 磁盘与源类型

每个 SourceRoot 启动时分类：

```text
LocalSSD
LocalHDD
Network
Removable
CloudPlaceholder
Unknown
```

## 16.1 Linux

可读取：

```text
/sys/block/.../queue/rotational
```

Linux kernel 文档明确提供该字段判断 rotational/non-rotational。[S22]

## 16.2 Source Profile

### SSD

允许：

```text
metadata scan concurrency: medium/high
parser concurrency: adaptive
random small reads: acceptable
```

### HDD

```text
1 dominant reader
sequential traversal
minimum random seek
large media files grouped
```

### NAS / network

```text
1–2 readers
aggressive batching
longer retry
offline aware
reconcile polling
```

### Removable

```text
volume identity
suspend index jobs on unmount
retain catalog
resume when same volume returns
```

---

# 17. 索引与业务数据存储位置

## 17.1 默认目录

所有搜索引擎索引默认位于本机快速磁盘：

```text
app-data/
├── business/
│   └── business.db
│
├── engine/
│   ├── state/
│   │   └── engine.redb        # candidate; Phase 0 freeze
│   │
│   ├── object/
│   │   └── generation_xxxx/
│   │
│   ├── content/
│   │   └── generation_xxxx/
│   │
│   ├── vectors/
│   ├── textstore/
│   └── manifests/
│
└── cache/
    ├── thumbnails/
    └── transient/
```

源数据即使位于：

```text
HDD
USB
NAS
SMB
NFS
```

搜索索引仍优先落本机 SSD/NVMe。

搜索索引不放网络文件系统。

---

# 18. Business Plane：SQLite 的唯一职责

SQLite 只保存应用业务数据。

建议唯一文件：

```text
business.db
```

内容：

```text
notes
bookmarks
collections
schedule
saved queries
UI settings
user preferences
manual tags
source-root user configuration
explicit user labels
business-side access history
```

SQLite 不保存：

```text
百万文件 catalog
全文 postings
OCR/ASR正文索引
搜索 segment
search merge state
watcher event queue
vector index
```

## 18.1 搜索业务数据

用户创建的：

```text
note
bookmark
manual tag
collection title
```

如果需要被搜索，则通过 `BusinessProjector` 投影进 ObjectIndex / ContentIndex。

查询阶段读取搜索索引。

用户真正打开、编辑业务对象时再访问 SQLite。

因此：

```text
Business truth
→ SQLite

Search projection
→ SearchBackend
```

---

# 19. Engine State Plane

## 19.1 目的

搜索引擎仍需要少量：

```text
watcher cursors
scan checkpoints
volume IDs
content identity lookup
retry state
parser/model versions
index generation pointers
background progress
```

这些状态具有：

```text
point lookup
small range scan
batch write
crash recovery
```

特征。

它们不适合进入倒排索引，也不属于应用业务 SQL。

## 19.2 Production Candidate A：redb

当前优先候选：

```text
redb
```

可核验属性：

```text
pure Rust
ACID
MVCC
concurrent readers + writer
copy-on-write B+tree
stable/maintained
MIT OR Apache-2.0
```

没有额外 server、GC runtime 或 C++ runtime。

Phase 0 只需要验证本项目实际 workload：

```text
startup
point read
batched write
1M/10M identity entries
disk bytes
RSS
crash recovery
compaction behaviour
```

## 19.3 Candidate B：append-only Journal + Snapshot

为了确保没有引入不必要组件，同时实现一个最小对照：

```text
state.snapshot
state.wal
```

WAL 为：

```text
length
type
sequence
payload
CRC
```

周期：

```text
replay
→ atomic snapshot
→ rotate WAL
```

它只覆盖：

```text
cursor/checkpoint/small state
```

ContentIdentity 大表如果需要大规模点查，则 journal 方案需要额外索引，复杂度会快速增加。

因此预计：

```text
small state only → journal可能更轻
large identity map → redb更合理
```

最终由 `ADR-STATE-001` 冻结。

## 19.4 不采用 LSM 作为默认 State

Fjall 等 LSM 引擎功能完整，但本场景 EngineState 以 point read、低写入和少量 batch 为主。

LSM 的：

```text
memtable
SST
background compaction
```

会增加另一个后台维护系统。

它保留为出现高随机写 workload 后的候选，不进入初始基线。

---

# 20. Search Plane：搜索索引自己管理文件与内容

SearchBackend 直接持有：

```text
file/object metadata
path
filename
title
extension
mtime
size
kind
root
tags projection
content text
OCR
ASR
segment locator
content identity group
ranking fields
```

文件与内容搜索不需要 SQL JOIN。

## 20.1 SearchBackend contract

```rust
pub trait SearchBackend: Send + Sync {
    fn open(...) -> Result<Self>;
    fn apply_batch(&self, ops: &[IndexOp]) -> Result<CommitToken>;
    fn search(&self, request: &LexicalRequest) -> Result<LexicalTopK>;
    fn reload(&self) -> Result<()>;
    fn compact(&self, budget: CompactBudget) -> Result<()>;
    fn stats(&self) -> Result<SearchStats>;
}
```

业务层不依赖 Tantivy/Xapian/Groonga 的私有 API。

## 20.2 Stable IDs

每个文件/内容/Segment 使用稳定 ID：

```text
ObjectId
ContentId
SegmentId
```

更新采用：

```text
delete old stable-id doc
+
add current version
```

搜索引擎内部 DocId 视为临时 segment-local ID，禁止暴露到业务层。

---

# 21. Search Engine Bake-off

## 21.1 Candidate A：Tantivy

当前综合匹配度最高的候选：

```text
Rust native
embedded
MIT
mmap
immutable segments
BM25
fast fields
compressed store
custom tokenizer
incremental indexing
merge policy
BlockWAND-capable pruning path
Windows/macOS/Linux
```

Tantivy 0.26.1 当前源码能够直接配置：

```text
index worker threads
memory budget per indexing thread
merge threads
reader doc-store cache
search executor
merge policy
```

并明确给出：

```text
minimum writer memory per thread ≈ 15 MB
maximum writer threads = 8
queue bound = 10,000 docs
```

这些是 API/源码事实，只用于证明资源可约束。

性能仍由本项目 Benchmark 决定。

### Tantivy 已知架构限制

当前多线程 search 的实现主要按 segment 分任务。

当索引已经 merge 成单一大 segment：

```text
segment-level parallelism
```

无法进一步拆分该 segment。

官方源码还提醒：给一个 query 增加线程通常降低 latency，但可能伤害总体 throughput。

因此本项目的 QueryGovernor 不会简单启用“CPU数=搜索线程数”。

## 21.2 Candidate B：Xapian

优点：

```text
成熟 C++ embedded library
GPL-2.0-or-later
BM25/BM25+
incremental database
single writer / multiple readers
长期 IR 工程经验
```

成本：

```text
C++ FFI
native runtime/package
Rust binding maintenance
```

在 GPLv3 产品下许可证可组合。

必须用相同 corpus 与 Tantivy 正面对比。

## 21.3 Candidate C：Groonga

优点：

```text
embedded C API
LGPL-2.1-or-later
inverted index
tokenizer infrastructure
```

重点验证：

```text
Chinese workload
Top-K
memory
Windows/macOS packaging
Rust FFI
```

## 21.4 Reference：Apache Lucene 10.x

Lucene 是算法与工程参考：

```text
BlockTree term dictionary
postings
Impacts
min competitive score
TopScoreDocCollector
DocValues
MMapDirectory
concurrent leaf search
TieredMergePolicy
HNSW
```

Lucene 10.5 的 `IndexSearcher` 可以将 leaves 划分成 slices 并发搜索；TopScoreDocCollectorManager 共享 minimum competitive score；ImpactsDISI 利用 impacts 跳过不具竞争力的文档。

这些机制直接影响本项目搜索内核设计。

Java/JVM 开销使 Lucene 默认只作为 reference。

如果真实测试中 Lucene 的优势足够大，再进行 JVM 总成本 ADR。

## 21.5 Reference：Bleve / Manticore / SQLite FTS5

用途：

```text
performance sanity check
ranking comparison
feature comparison
```

它们不作为默认桌面内核。

---

# 22. 搜索索引生命周期

## 22.1 Immutable Segment

正式 SearchBackend 必须具备或模拟：

```text
append/flush
immutable searchable segments
delete/tombstone
background merge
atomic commit point
reader snapshot
```

这套结构有三个直接收益：

1. 查询不与随机写锁竞争；
2. 旧 reader 可以继续安全使用旧 segment；
3. merge 可以后台生成新 segment 后再切换。

## 22.2 Generation

```text
object/
├── generation_0041/
├── generation_0042/
└── CURRENT

content/
├── generation_0015/
├── generation_0016/
└── CURRENT
```

重大：

```text
schema
codec
backend
model
tokenizer
```

升级采用：

```text
old generation serving
→ build new generation
→ validate
→ atomic switch
→ warm reader
→ release old generation
→ GC
```

避免版本升级造成长时间不可搜索。

## 22.3 Commit 频率分离

`ObjectIndex` 和 `ContentIndex` 使用不同 freshness policy。

### ObjectIndex

文件名/路径体验优先：

```text
short commit latency
small batches allowed
```

### ContentIndex

正文吞吐和 merge 成本优先：

```text
larger batch
longer commit window
```

参数全部由 benchmark 冻结。

## 22.4 Recent Overlay Gate

如果 ObjectIndex 高频 commit 导致：

```text
segment explosion
merge write amplification
```

Phase 1 可以增加 bounded `RecentObjectOverlay`：

```text
recent create/rename/delete
→ tiny in-memory overlay
→ queried in parallel with disk index
→ batch-flushed to persistent ObjectIndex
```

overlay 必须硬限制：

```text
max items
max bytes
max age
```

只有实测证明需要才实现。

# 23. 基础数据模型

搜索域核心概念：

```text
Volume
SourceRoot
Object
Content
Segment
Derivative
Fingerprint
ContentIdentity
```

业务域核心概念：

```text
Note
Bookmark
Collection
Schedule
SavedQuery
UserTag
Preference
```

两个域通过稳定 ID 关联。

---

## 23.1 Object

代表可定位的文件/网页快照/业务对象。

搜索字段：

```text
object_id
content_id
volume_id
file_identity
filename
path
extension
kind
size
mtime
root_id
manual_tag_projection
identity_group
```

搜索 index 里保留首屏所需最小字段。

---

## 23.2 Content

代表逻辑内容。

多个 Object 可以对应同一 Content：

```text
same movie in different encodes
same image in different compression
same document in PDF/EPUB/TXT
```

---

## 23.3 Segment

真正的内容检索单位。

### Document

```text
chapter
section
page
paragraph/chunk
illustration
```

### Video

```text
movie
scene
shot
time range
subtitle range
ASR range
```

### Audio

```text
track
chapter
time range
```

---

## 23.4 Derivative

```text
OCR
ASR
embedding
thumbnail
fingerprint
quality feature
```

Derivative metadata记录：

```text
producer
version
model_hash
source_version
created_at
```

具体大型向量/文本存入对应 Search Store。

---

## 23.5 Business projection

例如：

```text
SQLite Note
```

被索引时生成：

```text
Object document
+
Content/Segment documents
```

索引丢失后可从 SQLite 重建。

查询时不需要先访问 SQLite。

# 24. Progressive Compiler

整个系统按“编译个人内容”的方式工作。

```text
RAW
 ↓
Metadata
 ↓
Identity
 ↓
Cheap Parsing
 ↓
Lexical Index
 ↓
Classic Features
 ↓
Semantic Features
 ↓
Deep Features
```

每一步：

- 可恢复；
- 可暂停；
- 可版本化；
- 可单独失效；
- 可重新计算。

---

# 25. 初次扫描

初次安装时禁止立即对全盘执行：

```text
full hash
OCR
ASR
Vision
Video decode
```

第一阶段只做：

```text
path
file identity
size
mtime
type
basic metadata
```

用户应该很快获得：

```text
filename/path search
```

然后后台继续深化。

---

# 26. 一次读取原则

10TB 视频等大文件索引的核心优化：

> **一次顺序解码尽量 fan-out 生成多个派生特征。**

```text
Video file
     │
     ▼
single sequential demux/decode
     │
     ├── metadata
     ├── subtitle
     ├── audio stream
     │     ├── fingerprint
     │     ├── VAD
     │     └── ASR
     │
     └── video frames
           ├── scene detect
           ├── keyframes
           ├── perceptual hash
           ├── visual embedding
           └── OCR candidate
```

严禁因为新增一个 feature 就重新读取整部影片。

---

# 27. 文档解析路线

优先顺序：

```text
native structured extraction
→ simple parser
→ optional rendering
→ OCR
```

## 27.1 Plaintext / Markdown / HTML

Rust 原生解析。

## 27.2 DOCX / PPTX / EPUB

本质上是 ZIP + XML。

使用 Rust：

```text
zip
quick-xml
```

提取：

- paragraphs；
- headings；
- slides；
- notes；
- embedded images。

## 27.3 XLSX

采用 Rust parser（例如 calamine 类方案），正式冻结前做许可证和大文件 Benchmark。

## 27.4 Legacy Office

`.doc/.xls/.ppt` 第一版不在核心 parser 内大量自研。

可选 adapter：

- Windows IFilter；
- installed LibreOffice；
- external converter plugin。

插件失败不能影响 daemon。

---

# 28. PDF

## 28.1 第一层

`lopdf`：

- Rust；
- MIT；
- 可解析 PDF object stream。[S31]

适合：

- metadata；
- embedded text；
- embedded objects；
- 普通电子 PDF。

注意：它高层 Document 会在内存中持有文档对象，大 PDF 必须设置文件大小和内存 guard。[S31]

## 28.2 第二层

需要页面渲染时：

```text
PDFium
+
pdfium-render
```

PDFium 使用 BSD-style / bundled third-party licenses；`pdfium-render` MIT/Apache-2.0。[S32][S33]

用于：

```text
scanned page render
page image
OCR source
```

---

# 29. 图片 Pipeline

阶段 2：

```text
metadata
EXIF
dimensions
orientation normalize
thumbnail
blur
sharpness
exposure
perceptual hash
```

阶段 3：

```text
image embedding
OCR
optional face
```

## 29.1 Thumbnail

只保存有限尺寸，例如：

```text
256 / 384 px class
```

采用 compressed cache。

原图从源文件读取。

缓存：

```text
bounded LRU
```

禁止永久为数百万照片保留多个预览尺寸。

---

# 30. 音频

优先 Rust：

```text
Symphonia
```

它是 pure Rust 音频 demux/metadata/decode library，支持 AAC、ALAC、FLAC、MP3、MP4、MKV、OGG、WAV 等，许可证 MPL-2.0。[S34]

用于：

- metadata；
- PCM；
- lossless canonical hash；
- ASR input；
- fingerprint input。

---

# 31. 视频

Rust 当前缺少覆盖商业媒体格式且同样成熟的完整纯 Rust 视频解码栈。

因此定义：

```rust
trait MediaBackend
```

## 31.1 v0.x / 开发基线

动态 FFmpeg backend。

要求：

- LGPL-only build；
- 禁止无意识启用 GPL codec/library；
- THIRD_PARTY 中记录 configure flags；
- 商业发布前执行 codec patent review。

### 31.1.1 用户侧 FFmpeg 安装策略（2026-09-13 记录）

FFmpeg 是动态探测的外部能力（PATH 轻量发现 + 每能力独立子命令），**不是硬依赖**——
缺失时对应 lane 自动关闭（视频 facts / 内封字幕），其余索引照常。

安装分发要求：

- 安装器/首次运行向导应提示下载 FFmpeg（引导到官方来源或内置镜像下载到
  `PS_MODEL_DIR` 同级的受控目录），全程用户可见、用户可拒绝；
- 检测逻辑与运行时 discovery 一致（同一 probe 路径），避免"装了但没启用"；
- 下载产物归 `_tmp/downloads/` 同级策略管理（正式安装期为安装目录的自有
  `ffmpeg/` 子目录），不打入主制品（不 redistribution 绑定，license 归用户）。

### 31.1.2 License 裁定（2026-09-13，来源 ffmpeg.org/legal + LICENSE.md）

- 许可分界在 configure 标志：默认 LGPL-2.1+；`--enable-gpl`（x264/x265/
  libpostproc/GPL filters）或 `--enable-nonfree` 才改变整体许可。
- 本项目功能集（h264/aac 解码、mjpeg 编码、ffprobe facts、srt/f32le/
  image2pipe mux）全部为内置 LGPL 组件；生产路径**不含** x264
  （`libx264` 仅存在于测试 fixture 的合成编码中）。
- 集成形态 = **子进程 spawn 独立 exe**：分发法上是聚合独立程序，不构成
  LGPL 意义上的 linking；若随安装器分发二进制，必须选 **LGPL build**
  （BtbN `win64-lgpl-shared` 一类；gyan essentials 含 libx264 为 GPL，
  禁止进制品或安装器下载链）。
- 进程隔离是正确性边界（§23：损坏文件不得杀 daemon）：**不接受**
  in-process 替代（libav FFI 直接链接）。唯一重开条件是 §72 一次
  demux fan-out 出现实测性能压力——届时按 §29 FFI 规范立专项、
  重做 license 检查（届时才需要完整 LGPL linking checklist）。

### 31.1.3 视频文本路由终审（用户裁定 2026-09-13）

视频的**屏幕文本**按「有无独立字幕」二分路由，抽帧 OCR 弃用：

1. **有独立字幕**（内封字幕轨或 sidecar 文件）→ 索引字幕
   （4B-1 lane，免费读取），并且**跳过**音频 ASR（4B-4 track
   demux 代价不值得为已有文本运行）；字幕 lane engage 但产出为空
   （无轨）时 ASR 兜底。
2. **无独立字幕** → 音轨 ASR（4B-4 bounded demux → 共享 VAD/ASR
   尾巴）。
3. **抽帧 OCR 永久弃用**（不划算：硬字幕在低分辨率关键帧上识别
   不了；屏幕文本属 1/2 两路管辖）。关键帧 lane 只保留 L1 概念 +
   L2 caption 的视觉语义贡献（场景理解），并作为未来 4B-3 pHash
   去重的底座。
4. 音频文件不经由此路由（3E symphonia 原路不变）。

## 31.2 未来发行优化

可以增加平台 backend：

```text
Windows Media Foundation
macOS AVFoundation
Linux FFmpeg
```

只有本项目 Benchmark 证明：

```text
启动
吞吐
功耗
部署
许可
```

存在明确综合收益后实施。

---

# 32. 内容身份与去重

用户前台只需要轻量提示：

```text
“另有 3 个相似版本”
```

内部保存更详细 evidence。

## 32.1 第一级：物理同一文件

文件 ID 相同：

```text
hard link
rename
```

直接归一。

## 32.2 第二级：精确内容

候选生成：

```text
same size
+
partial blocks
```

候选确认：

```text
BLAKE3 full hash
```

BLAKE3 官方实现提供 CC0 OR Apache-2.0 许可。[S35]

禁止首次扫描就给 10TB 全盘做 full hash。

## 32.3 图片近重复

采用：

```text
normalized pixel hash
+
pHash/PDQ
```

Meta ThreatExchange/PDQ 采用 BSD license。[S36]

语义 embedding 只作为困难样本辅助。

## 32.4 Lossless 音频

```text
decode
→ canonical PCM
→ hash
```

WAV / FLAC / ALAC 可以由解码后内容确认。

## 32.5 有损音频

第一阶段：

```text
duration
metadata
PCM feature/fingerprint candidate
```

Chromaprint 可作为后续候选。其代码/依赖许可组合需要在商业构建前单独审计，因此不作为 v0 核心硬依赖。

## 32.6 视频

```text
duration
+
audio fingerprint
+
scene keyframe perceptual hashes
+
timeline alignment
```

可以识别：

- re-encode；
- resize；
- 去片头；
- 加字幕；
- 黑边；
- 部分剪裁；
- 大比例相同内容。

不同剪辑版保存 overlap metadata，不自动执行删除。

---

# 33. ContentIdentity 对搜索和索引的价值

用途：

```text
1. 搜索结果折叠
2. 避免深索引重复计算
3. 不同格式共享语义
4. 识别版本关系
```

例如：

```text
4K REMUX
H265
720p
```

确认高度相同后：

```text
ASR / semantic / scene features
```

可从 canonical content 继承。

只对差异片段补算。

---

# 34. 极低延迟 Query Architecture

目标：

> **搜索引擎式 Top-K 检索，GUI 只等待有竞争力的前几个结果。**

Search hot path 完全避开业务 SQLite。

```text
GUI keystroke
      │
      ▼
IPC query generation
      │
      ▼
QueryCoordinator
      │
      ├──────────────┬──────────────────┐
      ▼              ▼                  ▼
 Object lexical   Content lexical   Semantic/vector
      │              │                  │
 postings         postings            ANN/exact
 prefix terms     BM25/pruning          │
 fast filters     phrase/filter         │
      │              │                  │
      └─────── bounded Top-K channels ──┘
                     │
                     ▼
                  Fusion
                     │
             ContentIdentity fold
                     │
                     ▼
                FIRST BATCH
                     │
          ┌──────────┴──────────┐
          ▼                     ▼
       snippets           query-specific
       Top-N only          refinement
          │                     │
          └──────────┬──────────┘
                     ▼
                update batch
```

---

## 34.1 Query generation

每次用户输入变化产生：

```text
generation_id
```

例如：

```text
Q100 "ro"
Q101 "rob"
Q102 "robot"
```

Q102到达后：

```text
Q100/Q101 results = stale
```

stale结果不再发送 GUI。

对于高成本：

```text
fuzzy
regex
semantic rerank
```

增加 cooperative deadline/candidate cap。

---

## 34.2 不计算无意义的精确总命中数

Web 搜索式交互真正需要：

```text
Top 20 / Top 50
```

Lucene 当前 Collector API 明确允许设置 `totalHitsThreshold`；精确统计更大的 hit count 会增加处理成本。

因此 UI 默认：

```text
不展示精确 total count
```

或只展示：

```text
1000+
```

后台不为了一个显示数字遍历全部 matches。

---

# 35. Search Index Design

## 35.1 ObjectIndex

目标：

> **文件/对象级极高速 launcher 搜索。**

一条 document 对应一个 searchable Object。

字段分层：

### Postings fields

```text
filename_exact
filename_terms
filename_prefix
title_terms
title_prefix
path_tokens
manual_tags_projection
```

### Fast/column fields

```text
kind
extension
mtime
size
root_id
volume_id
favorite_projection
content_id
```

### Minimal stored fields

```text
object_id
content_id
display_name
display_path
kind
mtime
preview_key
```

首屏不访问 SQLite。

---

## 35.2 ContentIndex

一条 document 对应一个 Segment：

```text
segment_id
content_id
object_id
title
heading
body
OCR
ASR
kind
page
timestamp
root
mtime
```

正文主要：

```text
INDEXED
```

避免把大文本重复 STORED。

---

## 35.3 TextStore

snippet / preview正文独立保存：

```text
textstore/
```

设计：

```text
append-only compressed blocks
segment_id → block/offset
bounded block cache
```

候选压缩：

```text
LZ4
Zstd low level
```

选择依据：

```text
snippet latency
disk bytes
CPU
```

只读取：

```text
Top 10–20
```

---

# 36. Lucene/Solr 可吸收的核心检索算法

## 36.1 Inverted Index

每个 term 对应 postings：

```text
term
→ doc ids
→ term freq
→ positions when needed
```

避免扫描全部 documents。

---

## 36.2 BM25

正文与标题 lexical rank 使用 BM25 基线。

字段权重由独立字段 query 组合：

```text
filename
title
heading
body
OCR
ASR
```

具体 boost 由 benchmark 学习/调参。

---

## 36.3 Dynamic pruning / Block-Max family

Lucene 的 `Impacts` / `ImpactsDISI` 允许 scorer 根据：

```text
max possible score
+
current min competitive score
```

跳过不可能进入 Top-K 的 docs。

Tantivy 的 `Weight::for_each_pruning` 明确预留 BlockWAND 等 pruning 优化路径。

本项目只要求：

> production backend 必须在常见 OR/多 term Top-K 查询中具备可验证的动态 pruning 或提供同级性能。

具体算法实现由 backend 决定。

---

## 36.4 Top-K priority collection

各通道只返回：

```text
K
```

个候选。

默认不建立：

```text
all hits Vec
```

Fusion 也使用 bounded heap / fixed candidate vector。

---

## 36.5 Rare-term / conjunction planning

AND query：

```text
rare postings
→ drive intersection
```

由 backend query optimizer处理。

自定义 QueryAnalyzer 只负责识别：

```text
exact
prefix
phrase
fuzzy fallback
media semantic
filters
```

不复制 Lucene 内部成熟 postings planner。

---

# 37. Prefix、Fuzzy、Phrase 与路径

## 37.1 Prefix

即时 Launcher 最重要的优化：

```text
index-time prefix terms
```

例如：

```text
photoshop
→ ph
→ pho
→ phot
→ photo
...
```

Tantivy提供 `NgramTokenizer::prefix_only()` 这一能力。

这样大量 prefix 输入可以转换成普通 posting term query，避免在 query time 做大范围 automaton expansion。

### 控制索引膨胀

只对：

```text
filename
title
```

建立 prefix field。

最大 prefix长度有限制。

长 query 直接走 normal term/exact。

---

## 37.2 Substring path

路径 substring 可以用专门：

```text
path ngram
```

字段。

范围必须控制，例如：

```text
3-gram
```

只对 normalized path 建立。

是否启用全 path trigram，依据：

```text
index size
p95
real usage
```

Benchmark Gate。

---

## 37.3 Fuzzy

只作为 fallback：

```text
normal search
→ weak/zero result
→ fuzzy
```

硬限制：

```text
edit distance
expanded terms
candidate docs
fields
deadline
```

---

## 37.4 Phrase

有明确：

```text
quote
or
high-confidence phrase intent
```

时启用 positions。

正文是否保存 term positions 按 field 决定：

```text
body      yes if phrase value proven
filename  unnecessary
```

降低 postings size。

---

# 38. 资源约束下的并行检索

多线程用于降低单用户 latency。

线程数由统一 `QueryGovernor` 分配。

## 38.1 并行层次

优先顺序：

### Level 1 — Channel Parallelism

```text
ObjectIndex
ContentIndex
VectorIndex
```

不同通道并行。

这是默认优先策略，因为：

- 通道数据结构独立；
- 几乎没有共享 mutable state；
- 能让 lexical/vector 同时推进；
- 便于硬限制总线程。

### Level 2 — Segment Parallelism

如果当前只运行一个大型 lexical channel，且有足够 CPU budget：

```text
one index
→ multiple immutable segments
→ parallel segment search
→ merge Top-K
```

Lucene 当前按 leaf slices 支持并发。

Tantivy当前 multithread search主要按 segment拆分。

### Level 3 — Intra-segment

首版不自研。

production backend自身支持时使用其实现。

---

## 38.2 禁止嵌套无限并发

禁止：

```text
3 outer channels
×
4 segment threads
+
4 vector threads
=
20 runnable workers
```

QueryCoordinator使用：

```text
SearchThreadBudget
```

所有通道领取 token。

---

## 38.3 初始 CPU policy

以下是工程初始 profile，需要 `ps-bench` 冻结：

```text
physical cores <= 4
→ query budget 2

physical cores 5–8
→ query budget 3–4

physical cores > 8
→ desktop default still cap around 4
```

搜索属于单用户交互任务。

超过一定线程数通常产生：

```text
cache contention
scheduler overhead
lower system responsiveness
```

因此默认不会“有多少核开多少”。

---

## 38.4 Adaptive plan examples

### Filename/path query

```text
ObjectIndex = 1 thread
other channels = not started
```

### Normal document query

```text
ObjectIndex  = 1
ContentIndex = 1–2
```

### Semantic query

```text
Object lexical = 1
Content lexical = 1
Vector          = 1
```

### Pure deep content query

如果只运行 Content：

```text
Content segment search = available query budget
```

---

## 38.5 Background work yields to query

Query开始：

```text
ResourceGovernor
→ stop dispatching new background CPU tasks
→ reduce parser/model concurrency
→ block large merge start
```

当前小任务允许完成。

索引/模型线程不使用 QueryPool。

---

# 38A. Search Memory Architecture

核心原则：

> **heap有硬上限；大索引通过 mmap/OS page cache；cache均按 bytes 管理。**

## 38A.1 mmap

Tantivy 的 `MmapDirectory` 直接基于文件 mmap。

Unix还可以设置：

```text
MADV_NORMAL
MADV_RANDOM
MADV_SEQUENTIAL
MADV_WILLNEED
```

查询索引一般先测试：

```text
Normal vs Random
```

merge/顺序扫描类 workload 可以测试：

```text
Sequential
```

结果由 Linux/macOS实际 page-fault benchmark 决定。

禁止全索引主动 `WillNeed`，避免一次性推高 resident pages。

---

## 38A.2 Reader cache

Tantivy reader 的 doc-store cache block数量可配置，默认当前为 100 blocks。

由于本项目把大正文放独立 TextStore：

```text
search stored fields very small
```

release profile从较小 cache开始 benchmark。

---

## 38A.3 Heap hard limits

每类 cache必须：

```text
max_bytes
```

包括：

```text
snippet
thumbnail
query result
prefix/fuzzy expansion
identity lookup cache
model sessions
```

初始阶段不启用大 query cache。

先依赖：

```text
term dictionary
postings compression
OS page cache
```

只有命中率测试证明收益后再增加 query cache。

---

# 38B. Index Writer 与 Backpressure

Tantivy当前 writer API事实：

```text
minimum memory per writer thread ≈ 15MB
max worker threads = 8
pipeline queue bound = 10,000 docs
```

本项目初始设置更保守：

### Balanced

```text
writer threads = 1
writer arena   = 32–64MiB candidate
merge threads  = 1
```

### Initial bulk index

```text
writer threads <= 2
total writer arena hard cap
merge threads = 1
```

所有上游 parser queue 有界。

SearchBackend写入落后时：

```text
parser
→ backpressure
```

不会无限缓存 documents。

---

# 38C. Merge / Compaction

## 38C.1 为什么必须治理

segment search引擎依靠后台 merge：

```text
small immutable segments
→ larger segments
```

收益：

```text
减少query fanout
回收delete
提升压缩
```

成本：

```text
disk reads
disk writes
temporary free space
CPU
page cache pollution
```

---

## 38C.2 策略

桌面默认：

```text
merge concurrency = 1
```

只有：

```text
AC
idle
sufficient free disk
no foreground query pressure
```

时允许 large merge。

---

## 38C.3 merge policy benchmark

Lucene `TieredMergePolicy` 使用 segment budget 和 merge cost 来避免无意义 cascade merge。

Tantivy当前 `LogMergePolicy` 按相近 document count 的 level 选择 segments，并可配置：

```text
min segments
max docs before merge
min layer size
level factor
delete ratio
```

Phase 0 必须测试：

```text
Tantivy default Log
custom tuned Log
backend-native policy
```

不直接照搬默认值。

---

## 38C.4 Segment 数与并行的平衡

过多小 segments：

```text
query fanout↑
file handles/mmap↑
merge debt↑
```

单一巨大 segment：

```text
Tantivy segment-level query parallelism↓
```

所以目标不是“merge到1个segment”。

`ps-bench` 要在：

```text
segment count
segment size
query p95
merge write amplification
```

之间寻找最佳点。

---

## 38C.5 Windows mmap GC

Tantivy源码明确处理 Windows 的特性：

```text
mapped file cannot be deleted until mapping released
```

因此 Windows free-space guard更保守。

旧 reader释放后再执行 GC。

---

# 38D. 查询结果流与 GUI 极限速度

## 38D.1 Streaming batches

Backend Protocol：

```text
SearchStart
SearchBatch
SearchUpdate
SearchEnd
```

GUI无需等待全部 channels。

可用结果达到 minimum batch 就发送。

---

## 38D.2 Stable UI

结果使用：

```text
content_id/object_id
```

作为稳定 key。

后续 rerank：

```text
update rank/score
```

而不是销毁整个列表。

---

## 38D.3 Virtual list

搜索结果列表必须使用框架原生的 virtualized rows 或平台等价能力。

即使：

```text
1000 candidates
```

也只布局当前 viewport。

---

## 38D.4 Event-driven repaint

平台框架必须支持事件驱动 UI 更新：外部 IPC 线程可安全唤醒 UI 线程，或通过 bounded queue + dispatcher 将搜索批次投递到 UI。

正式 GUI：

```text
hidden/idle
→ no continuous redraw
```

收到：

```text
keyboard
IPC SearchBatch
animation
```

才 repaint。

目标：

```text
idle CPU ≈ scheduler noise only
```

具体数值由平台 benchmark确认。

---

## 38D.5 GUI residency

两种模式都保留 PoC：

### Fast Launcher

```text
GUI process resident
window pre-created / hidden
```

优势：

```text
hotkey→visible latency最低
```

### Eco

```text
daemon resident
GUI on-demand
```

优势：

```text
idle RAM更低
```

Phase 1 Windows/Linux/macOS分别测：

```text
cold start
hot show
idle RSS
idle CPU
```

默认模式由综合得分决定。

# 39. 模型总体策略

顺序：

```text
应用
→ 经典算法
→ 成熟开源可商用模型
→ optional high-cost model
→ self-trained only after proven gap
```

v1.0 目标：

> **0 个自研基础模型。**

---

# 40. 通用推理运行时

主候选：

> **ONNX Runtime CPU**

理由：

- MIT；
- 广泛 operator coverage；
- Windows/macOS/Linux；
- 可以 reduced-operator custom build。[S38][S39]

正式模型冻结后构建 reduced ORT。

## 40.1 推理引擎竞争规则

以下可以 Benchmark：

```text
ONNX Runtime
OpenVINO
RTen / tract
```

只有当第二 runtime 在实际模型上带来足够大的：

```text
throughput gain
latency gain
```

才加入 release。

OpenVINO Apache-2.0，可作为 Intel accelerator 候选。[S40]

---

# 41. Text Semantic Model

第一候选：

```text
BAAI bge-small-zh-v1.5
```

官方模型卡：

- 24M params；
- MIT；
- 明确允许 released models 免费商业使用。[S41]

需要本项目 Benchmark：

```text
Chinese fuzzy query Recall@20/50
short-query CPU p50/p95
memory
```

模型进入查询热路径后必须 warm。

---

# 42. OCR

第一候选：

```text
PP-OCRv5 mobile ONNX
```

官方模型 artifact 采用 Apache-2.0。[S42]

实现：

```text
Rust preprocess
→ ORT
→ Rust postprocess
```

不携带 Python/Paddle Runtime。

OCR 只属于后台索引/候选 refinement。

---

# 43. VAD

第一候选：

```text
Silero VAD ONNX
```

MIT。[S43]

用于跳过大量静音，提高 ASR 有效吞吐。

---

# 44. ASR

第一候选（2026-09-10 修订，用户定案，实测见 ADR-MODEL-004）：

```text
Dolphin-base 0.1B
  40 东部语言 + 22 中文方言
  Apache-2.0（代码+权重）
  E-Branchformer encoder + joint CTC-Attention
  内建 ASR/VAD/segmentation/LID
  word timestamps（ASR range 结构依赖）
```

运行时（定案）：

```text
sherpa-onnx（Apache-2.0，Rust/C API，Win/Linux/macOS x64+arm64）
  默认走 CTC 分支导出（.int8.onnx）
Whisper tiny（MIT）降为 fallback/reference（whisper.cpp 路线）
ORT-export 分支关闭：自回归解码在 CPU 不 viable（实测记录见 ADR-MODEL-003 §2）
```

在媒体库实测（Windows x64，2026-09-10 窗口证据）：

```text
中文说话（5.6s clip）RTF ≈ 0.025（2 线程）
歌曲+伴奏（60s 段）RTF ≈ 0.053（2 线程）
字级 timestamps 全覆盖；关键词召回可及（subtitle-grade vs search-grade 分界一致）
peak RSS 175-403MB（随片段长度）
```

证据路由（架构级）：

```text
Video → 有字幕（内嵌/.srt/.ass/.vtt）→ 直接索引字幕证据
      → 无字幕/空洞 → VAD(Silero) → speech segments → ASR 补洞
Audio → VAD → speech segments → ASR
语言路由：字幕语言/元数据/前段语言/文件名/模型自带 LID
（不默认引入独立 LID 模型；track 级语言状态缓存）
```

[S44] 保留为 Whisper fallback 的许可引证（OpenAI 官方 code + model weights = MIT；whisper.cpp/ggml = MIT）。

目标指标：

```text
Audio Search Recall@K（第一质量指标）
Keyword Recall / Named-entity Recall
Timestamp accuracy
WER/CER
RTF
CPU-seconds/speech-hour、/video-hour
peak RSS、model resident RSS
load/unload latency
index bytes/media-hour
```

模型族由本项目 Benchmark 决定退化/路由（bake-off 候选定义见 ADR-MODEL-004）。

---

# 45. Cross-modal Vision

这是 v1 最大技术 Gate。

候选：

```text
TinyCLIP
SigLIP/SigLIP2 quality reference
other clearly licensed compact CLIP family
```

TinyCLIP 项目代码 MIT，官方提供极小 8M vision + 3M text checkpoint 架构，但 checkpoint 的训练数据和再分发链仍需要模型级审计。[S45]

SigLIP2 官方模型可作为质量参考，但 base 规模较大。

正式 production vision model 必须同时满足：

```text
1. 权重允许商业使用
2. 权重允许随软件分发，或允许用户下载
3. training provenance 风险可接受
4. CPU throughput 可接受
5. 场景 Recall 达标
```

在这些条件确认前，模型包保持可替换。

---

# 46. 视频语义

默认不引入 Video Transformer。

首版使用：

```text
scene cut
keyframes
vision embedding
motion statistics
subtitle
ASR
```

查询：

```text
“摩托车飙车”
```

使用：

```text
motorcycle visual similarity
+
road visual evidence
+
motion
+
subtitle/ASR
```

融合。

只有真实 benchmark 表明高层动作 Recall 无法接受，再测试 temporal/video model。

---

# 47. 海报照片场景

查询：

```text
“适合海报的旅游生活照”
```

分解：

```text
semantic:
travel / lifestyle / photo

traditional:
resolution
aspect
sharpness
exposure
saliency
negative space
subject position

optional:
face/person
```

排序采用传统特征 + semantic score。

第一版不单独增加 aesthetic neural model。

---

# 48. Query-time 二次识别

首屏返回后，可以：

```text
Top 20–100
→ query-specific analysis
→ update scores
```

例如：

```text
“人物别太大”
→ only Top 100 run person bbox

“摩托车”
→ only uncertain Top 50 run detector

“右侧留白”
→ only Top 100 run saliency/layout
```

这些 feature 如果长期频繁使用：

```text
promote to persistent derivative
```

形成 adaptive indexing。

---

# 49. Resource Governor

Resource Governor 同时管理：

```text
query
index writer
merge
filesystem scan
parser
OCR
ASR
vision
thumbnail
network source
```

查询线程拥有最高资源优先级。

---

## 49.1 输入信号

```text
foreground query active
GUI interaction
CPU utilization
available memory / memory pressure
battery / AC
thermal state when available
source device type
index device type
disk busy / queue signal where available
network source status
media playback / user activity
```

---

## 49.2 四种模式

```text
Paused
Eco
Balanced
Aggressive
```

### Paused

```text
watcher active
query active
background parsing/index enhancement paused
```

### Eco

```text
metadata incremental only
small commits
no heavy OCR/ASR/Vision
large merge postponed
```

### Balanced

默认。

```text
bounded parse
bounded writer
one merge
semantic when idle
```

### Aggressive

用户显式选择，适合：

```text
initial index
AC power
desktop workstation
```

仍然遵守 hard memory/thread limit。

---

## 49.3 CPU pool separation

固定逻辑池：

```text
QueryPool
IOPool
ParserPool
ModelPool
MaintenancePool
```

QueryPool：

```text
never borrowed by background tasks
```

Background pool 不可动态扩张到全 CPU。

---

## 49.4 OS 调度策略

平台 adapter 可设置后台工作优先级：

### Windows

后台线程使用低于前台 query 的 thread priority；I/O 使用可控后台优先级机制时需单独验证。

### macOS

后台 parser/model 工作映射到适当 QoS class；UI/query保持交互级别。

### Linux

后台 maintenance 可以使用：

```text
nice
ioprio where available/appropriate
```

这些平台机制只作为辅助。

真正资源上限仍由应用自身：

```text
worker count
queue length
bytes
batch
```

控制。

---

## 49.5 Query preemption policy

用户输入 query：

```text
1. stop dispatching P3/P4/P5 work
2. refuse starting new large merge
3. release available CPU tokens to QueryPool
4. lower next model batch size
```

当前已经进行的大型不可中断 I/O 应在设计上拆成小 chunk，以便快速 yield。

---

## 49.6 磁盘感知

### Search index SSD

可以执行：

```text
mmap query
small incremental writes
```

大型 merge在 idle窗口。

### Source HDD

只允许：

```text
one dominant sequential reader
```

避免 parser/vision 多线程让磁头随机寻道。

### NAS

默认：

```text
1–2 bounded readers
```

查询完全使用本地 index，不等待 NAS。

# 50. 推理线程治理

ORT/ASR 内部线程数必须由 daemon Governor 统一配置。

禁止出现：

```text
4 model workers
×
each ORT 8 threads
=
32 runnable threads
```

造成 oversubscription。

每个 model session 记录：

```text
intra_op_threads
inter_op_threads
batch_size
```

Governor 根据系统实时状态调整 worker 数量。

---

# 51. 模型加载策略

常驻：

```text
只有真正处于 query hot path 的 text encoder
```

Lazy：

```text
OCR
vision image encoder
ASR
face
optional detector
```

内存压力发生时：

```text
LRU unload model sessions
```

---

# 52. 缓存

缓存分：

```text
Query cache
Thumbnail cache
Decoded metadata cache
Model session cache
Keyframe cache
```

全部有硬预算。

## 52.1 Derived Cache

大媒体长期保留：

```text
hash
embedding
timestamps
text
small thumbnail/keyframe
```

不长期保留：

```text
decoded raw frames
PCM
full-size temporary render
```

---

# 53. 网络盘

网络源必须具备：

```text
offline state
retry backoff
budgeted reconcile
low concurrency
```

用户搜索时继续展示已经存在的 index。

结果标识：

```text
source currently offline
```

索引不会因 NAS 暂时离线而删除所有内容。

---

# 54. APFS / Btrfs Clone 与 Dedup

APFS clone 与 Btrfs reflink 都可以共享底层 extent。[S16][S46]

系统处理：

```text
Asset A != Asset B
```

直到 content fingerprint 判断内容关系。

这可以避免：

- clone 修改后错误合并；
- COW 文件版本混淆。

---

# 55. Symlink / Junction / Mount

默认：

```text
do not recursively follow arbitrary symlinks
```

用户可以显式加入目标 root。

跟随时维护：

```text
visited physical file/directory identity
```

避免 loop。

Windows junction / Unix bind mount 同样按 physical/source identity 处理。

---

# 56. 权限与隐私

默认只索引当前用户可读取内容。

错误：

```text
PermissionDenied
```

记录轻量状态，不反复高频 retry。

企业后续可以加入 ACL-aware 模式。

---

# 57. 浏览器收藏与网页

Phase 1 就提供：

```text
Native Messaging bridge
```

browser extension 负责：

```text
URL
title
selection
DOM-readable text
bookmark metadata
```

`ps-native-bridge` 是短生命周期程序，通过 IPC 发给 daemon。

网页永久 snapshot 在后续阶段加入。

---

# 58. 安全边界

任何 parser 处理不可信文件。

策略：

```text
input size limit
decompression limit
recursion depth limit
timeout
memory budget
```

高风险外部 parser 后续可以运行在独立 sandbox worker。

核心 daemon 不能因为一个损坏 PDF/媒体文件崩溃。

---

# 59. Parser Failure Model

每个 job：

```text
Pending
Running
Done
Retryable
PermanentFailure
Stale
```

保存：

```text
parser_version
error_class
retry_after
attempt_count
```

升级 parser 后可以只重试：

```text
old-version failures
```

---

# 60. 项目许可证与商业发布策略

## 60.1 收费与 GPL

GPL 本身允许收费分发。

因此：

```text
GPL
+
paid binaries
+
paid support
+
paid sync/service
+
enterprise deployment/support
```

可以共存。

GPL 对收到程序副本的用户赋予重新分发、修改等权利；发布二进制时需要按相应 GPL 条款提供对应源代码。

## 60.2 当前首选项目许可证

**首选：GPL-3.0-or-later**

最终公开发布前由专业法律审查确认。

技术理由：

1. 强 copyleft符合完整开源核心方向；
2. GPLv3允许商业收费；
3. Apache License 2.0 与 GPLv3兼容；
4. MIT/BSD/Public Domain组件可组合；
5. LGPL-2.1+组件可在遵守相应条款下组合；
6. GPLv2-or-later组件可选择 GPLv3条款进入组合。

## 60.3 GPLv2-only

GPLv2-only 不作为当前首选。

关键技术限制：

> Apache License 2.0 与 GPLv2-only 存在兼容问题，而本项目候选中存在大量 Apache-2.0 组件。

例如：

```text
OpenVINO
Lucene
Bleve
部分模型/工具
```

采用 GPLv3 可以减少这类组合限制。

## 60.4 AGPLv3

未来如果形成：

```text
network server
hosted enterprise search
multi-user remote engine
```

可以单独评估 AGPLv3。

当前产品核心首先是本地桌面 daemon + local IPC，因此 GPLv3 已提供足够强的 copyleft 基线。

## 60.5 双许可

如果未来希望：

```text
GPL community
+
proprietary OEM/commercial exception
```

需要尽早解决版权归属：

```text
CLA
copyright assignment
or
commercial-license grant
```

因为引入无法重新许可的第三方 GPL 代码以后，不能单方面把第三方部分变成专有许可。

当前商业模式不依赖闭源 enterprise core，因此双许可不是 v1 必需条件。

---

# 61. 组件许可证扩大后的候选池

GPLv3方向允许重新考虑成熟 copyleft组件。

## Search

```text
Tantivy       MIT                 candidate
Xapian        GPL-2.0-or-later   candidate
Groonga       LGPL-2.1-or-later  candidate
Lucene        Apache-2.0         reference/candidate gate
Bleve         Apache-2.0         reference
Manticore     GPL-3.0-or-later   server/reference
```

## Parser / media

可以纳入 GPL/LGPL 候选，但仍执行：

```text
performance
footprint
cross-platform
maintenance
security
```

统一 Gate。

采用 GPL 不代表优先选更重组件。

性能/复杂度收益仍是第一技术标准。

---

# 62. Release License Governance

每个 release 必须生成：

```text
SBOM
Cargo.lock
THIRD_PARTY.md
MODEL_BOM.json
native-library manifest
license texts
source-offer/source-delivery package where required
```

自动化：

```text
cargo deny
cargo audit
SBOM generator
native dependency scanner
model license scanner
```

CI 检查：

```text
denied licenses
unknown licenses
license file missing
binary native deps changed
model hash changed
```

## 62.1 模型许可证独立

项目代码采用 GPLv3不会改变第三方模型权重许可证。

每个模型必须记录：

```text
code_license
weight_license
commercial_allowed
redistribution_allowed
training_data note
source
SHA256
```

GPL compatible code ≠ model weight automatically commercial-safe。

## 62.2 Codec

媒体 codec 除版权许可证外，还可能存在：

```text
patent
royalty
territory
distribution
```

问题。

因此 FFmpeg/系统 codec 仍需单独进行商业发布审查。

# 63. Benchmark 基线

## 63.1 x86 最低高阶基线

至少固定一台：

```text
Intel 11th Gen
4C/8T or 6C/12T
16GB RAM
NVMe
No discrete GPU
```

建议长期保留：

```text
i5-1135G7 class
+
i5-11400 class
```

## 63.2 Windows/Linux

尽量在同一 x86 硬件双系统或同级机器比较：

```text
filesystem watcher
SQLite
model runtime
GUI/daemon
```

## 63.3 macOS

至少：

```text
Apple Silicon M1/M2 baseline
```

用于：

- compatibility；
- FSEvents；
- APFS；
- GUI；
- model runtime。

---

# 64. Benchmark 指标

所有组件最终只认可本项目数据。

## Query

```text
p50
p95
p99
first result
complete Top-20
```

## Quality

```text
Recall@20
Recall@50
MRR
NDCG where useful
```

## Index

```text
files/s
pages/s
photos/s
video RTF
CPU-hours/TB
GB read/TB source
```

## Runtime

```text
idle CPU
idle RSS
peak RSS
threads
disk writes
WAL size
```

## Storage

```text
index bytes/source GB
vector bytes/item
thumbnail cache
write amplification
```

---

# 65. 场景 Benchmark

## Movie-100

```text
100–300 movies
100+ fuzzy queries
```

包括：

```text
vehicle/action
robot/animation
special character
dialogue
scene
```

## Novel-10K

```text
10,000+ PDF/EPUB/TXT
100+ plot/image queries
```

## Photo-200K

```text
200,000+ photos
natural-language queries
poster suitability
near duplicates
burst sequences
```

## Identity Corpus

人工构造：

```text
same files
hard links
re-encodes
cropped images
lossless audio formats
lossy formats
video trims
different cuts
```

---

# 66. 分期与分批开发总览

整个工程严格执行：

> **Phase → Batch → Exit Gate → ADR**

复杂能力只有在上一阶段实际测出缺口后进入主线。

```text
Phase 0  Core Measurement / Storage / Search Bake-off
Phase 1  Ultra-fast File & Text Search Product
Phase 2  Classic Content Identity & Rich Parsing
Phase 3  Mature Open Semantic Models
Phase 4  TB-scale Multimedia
Phase 5  Optional High-cost Deep Index
Phase 6  Self-trained Model only if proven necessary
```

---

# 67. Phase 0 — Core Measurement / Search Kernel

目标：

> **在写大量业务功能前，冻结真正决定性能的存储、搜索、线程和恢复架构。**

## Batch 0A — Workspace / Backend Skeleton

实现：

```text
ps-engine
ps-daemon
ps-cli
ps-bench
ps-domain
ps-ipc
tracing
config
```

要求：

```text
Linux no-display build
Windows build
macOS build
```

GUI完全不是 backend依赖。

### Gate 0A

- CI 三平台；
- daemon空跑；
- IPC roundtrip benchmark；
- thread/RSS baseline。

---

## Batch 0B — Business Plane

实现：

```text
business.db
notes
bookmarks
collections
schedule
settings
source-root configuration
```

只实现业务 SQL。

### Gate 0B

- migration；
- crash recovery；
- backup/restore；
- business DB与SearchBackend零耦合。

---

## Batch 0C — EngineState Bake-off

实现统一：

```rust
trait EngineStateStore
```

比较：

```text
redb
append-only journal + snapshot
```

数据：

```text
1M identity/cursor records
10M synthetic identity records where needed
```

测试：

```text
point read
batch write
range scan
startup
RSS
disk bytes
kill -9 recovery
Windows/Linux
```

输出：

```text
ADR-STATE-001
```

---

## Batch 0D — SearchBackend Contract

实现：

```text
Object schema
Content schema
stable IDs
Top-K result types
SearchBackend trait
generation directory
textstore interface
```

禁止业务层直接引用具体 engine types。

---

## Batch 0E — Search Engine Bake-off

正式比较：

```text
Tantivy
Xapian
Groonga
```

Reference：

```text
Lucene 10.x
Bleve
SQLite FTS5
Manticore where useful
```

Corpus：

```text
Object-1M
Content-10M
```

Query mix：

```text
exact filename
prefix
path
Chinese terms
common term
rare term
AND
OR
phrase
field boost
filter
fuzzy fallback
Top20
Top100
```

系统指标：

```text
warm p50/p95/p99
cold query
CPU/query
private RSS
mapped resident
page faults
index size
writer throughput
commit
reload
segment count
merge bytes
merge CPU
peak free-space need
kill/recovery
```

### Gate 0E

输出：

```text
ADR-SEARCH-001
```

冻结 production SearchBackend。

当前集成首选仍是 Tantivy；这个优先级来自 Rust-native/embedded/可控资源和功能匹配，性能排名只认 Bake-off。

---

## Batch 0F — Query Parallelism Bake-off

固定同一 production candidate，测试：

```text
single-thread lexical
channel-parallel
segment-parallel
channel + bounded segment parallel
```

CPU：

```text
4C
6C
8C+
```

输出：

```text
ADR-QUERY-001
```

冻结 QueryGovernor 默认策略。

---

# 68. Phase 1 — Ultra-fast File & Text Search Product

目标：

> **先形成一款纯本地、无AI依赖、搜索体验达到专业桌面搜索引擎级别的产品。**

## Batch 1A — Native Fast Scanner

Windows：

```text
FSCTL_ENUM_USN_DATA Fast Path
FindFirstFileExW fallback
```

macOS：

```text
getattrlistbulk candidate
fallback directory APIs
```

Linux：

```text
readdir/getdents semantics
statx minimal metadata
```

### Gate

在：

```text
100k
1M
```

文件树测试：

```text
files/s
CPU
metadata syscalls/file
RSS
```

---

## Batch 1B — Watcher + Reconcile

实现：

```text
Windows USN / ReadDirectoryChangesW
macOS FSEvents
Linux inotify
network periodic reconcile
```

模拟：

```text
queue overflow
journal reset
daemon offline 24h
root rename
mount/unmount
100k event storm
```

---

## Batch 1C — ObjectIndex

完成：

```text
filename
path
prefix
type
mtime
size
root
Top-K
filters
```

要求首屏数据全部来自 index stored fields。

---

## Batch 1D — ContentIndex

先做成熟结构化 parser：

```text
txt
md
html
docx
pptx
xlsx
epub
born-digital PDF
```

正文：

```text
inverted index
+
textstore
```

---

## Batch 1E — QueryCoordinator

实现：

```text
query generation
channel fanout
bounded Top-K
fusion
cancellation/stale discard
deadline
```

---

## Batch 1F — CLI Product

Linux无桌面环境此时已经能够完整运行：

```text
scan
watch
index
search
recovery
benchmark
```

---

## Batch 1G — Cross-platform GUI

GUI 按 ADR 分平台选型：

```text
Windows: WinUI 3 / Windows App SDK
Linux:   ADR pending
macOS:   ADR pending
```

不再要求共享同一 Rust UI crate；三平台共享同一 IPC 协议、结果模型、Action 模型和设置语义。

### GUI Gate

三平台测：

```text
resident idle RSS
idle CPU
cold start
hotkey→visible p95
query→first paint p95
1000 result virtual list
rapid typing
resize
DPI
Chinese IME
```

输出：

```text
ADR-GUI-001
```

---

## Phase 1 Exit Gate

必须形成可发布的：

```text
File Search
Full-text Search
Notes/Bookmarks Search
Incremental Index
Cross-platform GUI
CLI
```

且满足正式性能门槛。

---

# 69. Phase 2 — Classic Content Identity & Rich Parsing

目标：

> 使用传统算法降低重复索引成本，扩展内容格式。

## Batch 2A

```text
physical file identity
rename/hardlink
BLAKE3 candidate confirmation
```

## Batch 2B

```text
text normalization
shingle
MinHash/SimHash
```

## Batch 2C

```text
image EXIF
pHash/PDQ
thumbnail
sharpness/exposure
```

## Batch 2D

```text
audio metadata
Symphonia
lossless PCM identity
```

## Batch 2E

```text
video metadata
subtitle
scene cut
keyframe
motion
audio fingerprint candidate
timeline alignment
```

## Batch 2F

```text
ContentIdentity
variant collapse
derived feature reuse
```

### Exit

- identity precision/recall corpus；
- duplicate-aware search；
- no automatic destructive delete；
- CPU-hours saved measured。

---

# 70. Phase 3 — Mature Open Semantic Models

目标：

> 现成、可商用、CPU可运行模型补语义 Recall。

## Batch 3A — Runtime Bake-off

实际模型比较：

```text
ONNX Runtime
OpenVINO
tract/RTen when viable
```

冻结：

```text
generic runtime
thread profile
model-session cache
```

## Batch 3B — Text Semantic

首选 PoC：

```text
BGE-small-zh-v1.5
```

## Batch 3C — Vector Backend

先：

```text
FlatExact
```

建立 ground truth。

再比较：

```text
HNSW candidates
SQLite Vec1
USearch
```

只认本项目 Recall/latency/RSS。

## Batch 3D

```text
PP-OCR candidate
```

## Batch 3E

```text
Silero VAD（已落地 runtime，见 ADR-MODEL-003）
Dolphin-base ASR（sherpa-onnx c-api，2026-09-10 进产品线，见 ADR-MODEL-004）
```

## Batch 3F

Cross-modal vision：

```text
licensed compact CLIP-family
TinyCLIP research candidate
SigLIP quality reference
```

> 2026-09-11 用户裁决：Batch 3F 由「图片视觉理解与渐进式深度索引」四层
> 架构（见下章）接管，本节候选名单降为该章 Embedding A/B 的候选源。

### Exit

所有默认 model：

```text
code license
weight license
redistribution
CPU benchmark
Recall benchmark
Model BOM
```

完整。

---

# 70A. 图片视觉理解与渐进式深度索引

> 2026-09-11 用户裁决并全文收录：Batch 3F 起按本章四层架构开发；
> 模型 A/B Test 结果（速度/资源/效果）须给出数据，由用户判定产品线模型。

## 1. 设计目标

图片索引采用四级渐进式结构：

```text
L0  Classic / Metadata
L1  Lightweight Object Detection
L2  Deep Multilingual Vision
L3  Query-time Refinement
```

核心目标：

```text
低 CPU 常态运行
低 RAM 常态驻留
快速获得基础图片检索能力
重模型不阻塞初始索引
重模型按计算收益调度
支持多语言搜索
模型可替换
所有后台计算受 Resource Governor 控制
```

默认运行状态只要求：

```text
L0 + L1
```

L2 可以数小时、数天甚至数周逐步补齐。

## 2. 总体流水线

```text
                         Image
                           │
                           ▼
                 ┌─────────────────┐
                 │ L0 Classic      │
                 │ Metadata        │
                 │ EXIF / pHash    │
                 │ quality / OCR   │
                 └────────┬────────┘
                          │
                          ▼
               ┌──────────────────────┐
               │ L1 Lightweight DET   │
               │ ~1M parameter class  │
               └──────────┬───────────┘
                          │
         ┌────────────────┼─────────────────┐
         ▼                ▼                 ▼
   ObjectConcepts     Geometry          DET Statistics
   motorcycle        bbox/count        confidence
   dog               area/location     complexity
   car                                  information
         │                │                 │
         └────────────────┼─────────────────┘
                          │
                         ▼
                    SearchIndex L1
                          │
                          ▼
                DeepVisionScheduler
         ┌───────────────┼────────────────┐
         ▼               ▼                ▼
      Easy Lane      Complex Lane    Exploration Lane
          │               │                │
          └───────────────┼────────────────┘
                          │
                          ▼
                 L2 Deep Vision Model
                    DET-conditioned
                          │
            ┌─────────────┼─────────────┐
            ▼             ▼             ▼
        Description   Dense Vector   Semantic Tags
            │             │             │
            └─────────────┼─────────────┘
                          ▼
                    SearchIndex L2
                          │
                          ▼
              Query-time Top-K Refinement
```

## 3. L0：无模型/经典视觉层

首次图片入库立即执行：

```text
format
width / height
orientation
EXIF
capture time
GPS if available
aspect ratio
sharpness
blur
exposure
pHash / PDQ
thumbnail
OCR routing decision
```

这一层必须非常廉价。

职责：

```text
基础检索
重复识别
图片质量过滤
后续模型调度依据
```

OCR只对：

```text
scan
document
screenshot
poster
slide
UI image
```

等高概率含文本图片优先执行。

## 4. L1：超轻量对象识别

L1 使用固定类别的轻量 object detector。

目标模型级别：

```text
~0.5M – 5M parameters
CPU-only
FP32 preferred
ONNX/runtime可独立替换
单 worker
bounded queue
```

现阶段不依赖大规模 open-vocabulary detector。

L1 的目标是：

> **快速获得可靠的基础实体证据、空间结构和 Deep Vision 调度特征。**

### 4.1 Canonical Object Concept

Detector 不向索引直接写：

```text
"person"
"motorcycle"
"dog"
```

而写内部稳定概念：

```text
OBJ_PERSON
OBJ_MOTORCYCLE
OBJ_DOG
OBJ_CAR
...
```

查询层维护多语言 alias：

```text
OBJ_MOTORCYCLE
├─ zh: 摩托车 / 摩托 / 机车
├─ en: motorcycle / motorbike
├─ ja: バイク / オートバイ
├─ de: Motorrad
├─ fr: moto
└─ ...
```

因此：

```text
视觉模型
→ 与语言无关

Query Analyzer
→ multilingual text
→ ConceptId
```

L1 天然提供多语言基础对象搜索，无需多语言视觉语言模型常驻。

## 5. 平凡对象不删除

例如：

```text
person
chair
table
```

不得简单丢弃。

它们的 lexical search 权重可以很低，但 geometry 必须保留。

例如：

```text
OBJ_PERSON
count = 3
max_area_ratio = 0.11
total_area_ratio = 0.22
centroid_x = 0.31
```

可以服务：

```text
没有人的照片
单人照片
多人合影
人物较小
人物位于左侧
右侧留白
```

### 5.1 Object Information Weight

对象搜索价值按 corpus 动态计算。

候选：

$$
ObjectInformation(c)
=
IDF(c)\times Confidence(c)
$$

其中：

$$
IDF(c)=
\log\frac{N+1}{df(c)+1}
$$

例如图库大量包含：

```text
person
chair
car
```

这些 concept 自动降低 lexical boost。

稀有：

```text
motorcycle
elephant
airplane
surfboard
```

获得更高信息权重。

这比维护固定 `STOP_OBJECTS` 更适合个人图库。

## 6. L1 输出数据

每张图片生成：

```text
DetectedObject {
    concept_id
    confidence
    bbox_normalized
    area_ratio
}
```

以及聚合字段：

```text
object_count
unique_concept_count
small_object_count
bbox_overlap
spatial_entropy
confidence_entropy

semantic_information_score
visual_complexity_score
```

这些数据同时用于：

```text
SearchIndex
DeepVisionScheduler
query-time filtering
composition analysis
```

## 7. Visual Complexity

Deep Vision 在运行前先由廉价数据估计图片复杂程度。

候选：

$$
C =
w_1N_{object}
+w_2N_{small}
+w_3Overlap
+w_4SpatialEntropy
+w_5ConfidenceEntropy
+w_6OCRLikelihood
$$

输出归一化：

```text
0.0 → 极简单
1.0 → 极复杂
```

例如：

```text
dog + person
主体清晰
目标较大
背景简单

C ≈ low
```

而：

```text
20 people
cars
chairs
大量小目标
遮挡严重
空间分布复杂

C ≈ high
```

权重必须通过真实照片集校准，初始公式只属于工程候选。

## 8. Deep Vision 调度

禁止简单 FIFO。

正式采用：

> **Cost-aware Priority + Quota Scheduling + Deterministic Exploration + Aging**

目标：

```text
先快速提升整体深度描述覆盖率
同时避免复杂图片长期饥饿
```

### 8.1 三路队列

初始候选比例：

```text
Easy Lane          60%
Complex Lane       25%
Exploration Lane   15%
```

这些比例进入调度器 A/B Test，不作为永久常数。

### Easy Lane

优先：

```text
低复杂度
高质量
非重复
尚无 Deep 描述
预计推理成本低
```

目的：

> 单位 CPU-hour 获得最多已描述照片。

### Complex Lane

稳定处理：

```text
多人
复杂场景
大量小物体
遮挡
街景
婚礼
聚会
市场
体育比赛
```

防止复杂数据长期积压。

### Exploration Lane

从未深度处理图片中进行加权随机选择。

目的：

> 防止调度器持续偏向某种“容易图片”。

## 9. Deterministic Exploration

随机调度必须可复现。

推荐：

```text
jitter =
hash(ContentId, scheduling_epoch)
```

例如：

```text
scheduling_epoch = day
```

得到：

```text
同一 epoch
→ 顺序稳定

下一 epoch
→ 探索顺序改变
```

这样可以：

```text
复现 bug
稳定 Benchmark
避免 daemon restart 重洗牌
长期覆盖长尾样本
```

## 10. Aging

所有未处理图片持续获得：

```text
AgeBoost
```

例如：

$$
AgeBoost=
\min\left(
\frac{wait\_days}{T},
1
\right)
$$

使长期未处理图片最终进入执行队列。

因此调度不会产生永久 starvation。

## 11. Deep Priority

最终调度可以逐步演进成：

$$
Priority =
\frac{ExpectedInformationGain}
{EstimatedComputeCost}
+
AgeBoost
+
ExplorationJitter
$$

其中信息增益可以综合：

```text
DET information deficiency
object rarity
image quality
OCR coverage
existing metadata richness
duplicate state
existing caption state
```

例如：

| 图片               | 当前证据      | Deep 预期收益 | 调度           |
| ---------------- | --------- | --------: | ------------ |
| person only      | 很低        |         高 | 高            |
| motorcycle + dog | 中         |         中 | 中            |
| OCR 已完整截图        | 很高        |         低 | 低            |
| duplicate        | 可继承       |       接近0 | Skip         |
| 复杂婚礼             | person×20 |        极高 | Complex lane |

## 12. DET 结果作为 Deep Vision 先验

L2模型允许使用 L1 检测结果作为 **hint**。

输入可以包含：

```text
Detected hints:
- 2 persons
- 1 motorcycle
- 1 traffic light
- motorcycle is near image center
```

然后要求 Deep Model重点补充：

```text
activity
relationships
scene
event
environment
fine-grained semantics
distinctive details
```

Detector结果只能作为：

```text
hint
```

不能作为 ground truth。

Deep 模型仍应允许修正：

```text
false positive
wrong class
missed object
```

避免轻模型错误被永久放大。

## 13. ROI 深化

仅 Complex Lane 可以进入 ROI enrichment。

例如：

```text
Full image
+
high-value object crop
```

Detector发现：

```text
small motorcycle
rare object
uncertain high-value class
```

时，可以补：

```text
ROI inference
```

简单图片默认只执行 whole-image inference。

所有 ROI 数量必须有硬上限。

## 14. Deep Vision Cost

调度不简单按“图片张数”计量。

定义：

```text
Base whole-image inference  = 1.0

important ROI              += cost
OCR fusion                 += cost
long description           += cost
```

Resource Governor提供：

```text
DeepVisionBudget
```

例如一个 idle window允许：

```text
100 cost units
```

调度器自行选择图片组合。

## 15. L2 模型生命周期

Deep 模型默认：

```text
不常驻
```

触发条件：

```text
system idle
AC power where applicable
memory pressure low
query inactive
Deep backlog exists
```

执行：

```text
load model
→ process bounded batch
→ persist result
→ idle timeout
→ unload
```

前台查询出现时：

```text
stop dispatching new Deep jobs
```

必要时允许当前短任务完成，然后释放模型。

## 16. 多语言策略

多语言分两层完成。

### 基础对象层

```text
ConceptId
+
multilingual dictionary
```

完全独立于视觉模型语言。

### 深层语义层

使用真正的：

```text
multilingual image-text embedding
或
multilingual VLM
```

解决：

```text
婚礼
节日
旅行
气氛
事件
动作关系
艺术风格
场景语义
```

## 17. 模型 A/B Test — L1 Lightweight Detector

正式第一轮只比较两条最有价值路线。

| Candidate | 模型                 |        参数 |     FLOPs | 代码许可       | 定位         |
| --- | ------------------ | --------: | --------: | ---------- | ---------- |
| **DET-A** | NanoDet-Plus-m 320 | **1.17M** |  **0.9G** | Apache-2.0 | Primary    |
| **DET-B** | YOLOX-Nano 416     | **0.91M** | **1.08G** | Apache-2.0 | Challenger |

NanoDet官方资料给出的 Plus-m 320 为1.17M参数、0.9G FLOPs；项目本身Apache-2.0，并支持ONNX导出。YOLOX官方仓库同样Apache-2.0，Nano版本约0.91M参数、1.08G FLOPs。这里的项目方延迟数字只作为规格信息，正式性能只认我们的 CPU Benchmark。

PicoDet和RTMDet-tiny保留第二轮候选。PaddleDetection与MMDetection代码均采用Apache-2.0，但任何预训练 checkpoint 仍必须单独进入 Model BOM 做权重与再分发许可核验。

### DET A/B 指标

固定同一真实 Photo Corpus：

```text
Object Recall
Object Precision

Rare-object Recall
small-object Recall

bbox IoU
count accuracy

image/s
CPU-ms/image
CPU time / 100k images

peak RSS
steady RSS
cold load
unload RSS recovery

ONNX model bytes
runtime working memory
```

最终产品指标额外增加：

```text
Object Search Recall@20
Object Search Recall@50
```

mAP只作为辅助指标。

### DET Gate

Production detector必须满足：

```text
1. 商用/再分发许可闭环
2. CPU background throughput可接受
3. steady RSS满足轻量级目标
4. 稀有对象 Recall不发生明显崩塌
5. Object Search Recall达到业务要求
6. Windows/macOS/Linux运行稳定
```

## 18. 模型 A/B Test — Multilingual Dense Vision

Dense image-text embedding属于 Deep Index。

### EMB-A：Google SigLIP multilingual

```text
google/siglip-base-patch16-256-multilingual
```

官方模型卡标记 Apache-2.0、约0.4B参数，并明确用于 image-text retrieval / zero-shot classification；训练数据没有做 language filter。它资源占用较高，因此定位为 Deep-only quality candidate。

### EMB-B：Multilingual CLIP

```text
sentence-transformers/
clip-ViT-B-32-multilingual-v1
```

其 multilingual text encoder支持50+种语言，模型卡标记Apache-2.0，文本塔约0.1B参数；图片编码仍使用原始 CLIP image encoder。正式打包前必须把 image encoder 的权重许可链单独审计。

### Embedding A/B 指标

必须采用真正多语言查询：

```text
Chinese
English
Japanese
Korean
German
French
Spanish
mixed-language
```

同一意图应设计多语言等义 query。

指标：

```text
Recall@10
Recall@20
Recall@50
MRR
cross-language rank consistency

image-ms
images/s
text-query p50/p95

peak RSS
model resident RSS
load time
unload release

embedding dimensions
VectorStore bytes/image
```

### Embedding Gate

质量以：

```text
真实 Personal Photo Search Recall
```

为第一标准。

模型参数量、ImageNet成绩、公开benchmark都不能替代真实查询集。

## 19. 模型 A/B Test — Deep Image Description

Deep Caption/VLM用于生成：

```text
caption
semantic tags
activity
relationships
scene/event
```

首轮建议：

| Candidate | 模型                   |    规模 | 多语言状态             | 许可         | 定位                       |
| --- | -------------------- | ----: | ----------------- | ---------- | ---------- |
| **VLM-A** | InternVL3.5-1B       | ~1.1B | 官方标记 multilingual | Apache-2.0 | **Light Deep candidate** |
| **VLM-B** | Qwen3-VL-2B-Instruct |   ~2B | 必须在本项目多语言集实测      | Apache-2.0 | Quality challenger       |

InternVL3.5官方模型卡给出约0.3B视觉参数+0.8B语言参数，总量约1.1B，并标记multilingual和Apache-2.0。Qwen3-VL-2B官方checkpoint也采用Apache-2.0，并提供标准 image-text-to-text 推理路径。

### VLM A/B 测试

不能主要测试问答 benchmark。

我们的任务是：

> **生成适合后续搜索的稳定描述。**

Corpus至少覆盖：

```text
single object
portrait
family
travel
landscape
street
wedding/event
sports
dense crowd
indoor clutter
screenshots
documents
rare objects
night/blurred photos
```

语言至少：

```text
zh
en
ja
de
es
```

测：

```text
Search Recall@20 after caption indexing
keyword/entity recall
action recall
scene/event recall
hallucinated concept rate

DET conflict rate
DET correction rate

caption stability
tokens/image

CPU seconds/image
peak RSS
cold load
batch throughput
```

最终存入索引的 caption 可以统一规范化成一种 canonical indexing language，同时保留结构化 concept/entity；用户查询仍然允许多语言。

## 20. 调度策略 A/B Test

模型之外，`DeepVisionScheduler` 本身也必须测试。

### Scheduler-A

```text
Easy-first
+
Aging
```

### Scheduler-B

```text
Easy-first
+
Complex quota
+
Deterministic Exploration
+
Aging
```

初始 Scheduler-B 配额：

```text
60% Easy
25% Complex
15% Exploration
```

比较：

```text
Deep coverage after 1 CPU-hour
Search Recall gain / CPU-hour
simple-photo coverage
complex-photo coverage
long-tail coverage

median waiting time
p95 waiting time
max waiting time

CPU-hours / 100k photos
```

预期 Production 基线倾向 **Scheduler-B**，但必须由真实图库证明它在接近 Easy-first 吞吐的同时，显著降低复杂图片和长尾图片的 starvation。

## 21. 最终冻结条件

这套视觉架构允许模型持续替换，但四层职责保持稳定：

```text
L0
Classic / metadata

L1
Lightweight Object Detection
→ always available

L2
Multilingual Deep Vision
→ background enrichment

L3
Query-specific Top-K Refinement
→ only candidates
```

最终 Production Stack 只有通过以下全部 Gate 后才能冻结：

```text
License Gate
Search Recall Gate
CPU Gate
RAM Gate
Cross-platform Gate
Background Throughput Gate
Model Load/Unload Gate
Scheduler Fairness Gate
```

其中最高优先级仍然是：

> **真实搜索 Recall / CPU-hour。**

模型公开 benchmark 主要用于筛选候选；最终选择由我们自己的多语言图片检索、对象检索和 Deep Description 场景测试决定。

---

# 71. Phase 4 — TB-scale Multimedia

## Batch 4A — Photo scale

**实现状态（v1.4）：已进入 heavy lane（ADR-HEAVY-001 异步、有界）。**
photo 的 OCR / L1 / CLIP / VLM 分析已从 light upsert 移入共享有界 heavy queue
（`HeavyKind::PhotoAnalyze`），一次读 → fan-out，重头可暂停/恢复、队列有界。

```text
100k→1M→multi-million photo
vision batching
vector index
dedupe
poster features
```

## Batch 4B — Video scale

**实现状态（v1.4.1）：single sequential demux/decode fan-out 已落地。** 一个 bounded
ffmpeg 子进程生成 keyframe JPEG、内嵌字幕 SRT 和 16 kHz mono f32 音频头；输出总量、
单车道容量、scratch 路径与 30 秒 wall cap 均有硬上界。VideoAnalyze heavy worker 消费该
bundle，成功路径走完整 rescan（visual/fingerprint 消费同一份 keyframes），失败路径退回
legacy per-lane extractor；并发 light upsert 由 object-scoped running gate 防止重复入队。

```text
single sequential demux/decode
scene/keyframe
subtitle
ASR
vision
fingerprint
```

严格一次读取 fan-out。

## Batch 4C — Hierarchical Search

```text
Book → Chapter → Chunk
Movie → Scene → Shot
```

降低全局细粒度索引规模。

## Batch 4D — Adaptive Refinement

```text
Top-K
→ query-specific cheap classifier/CV
→ rerank
```

高频有效特征再 materialize。

---

# 72. Phase 5 — Optional High-cost Deep Index

候选：

```text
large vision
large ASR
video temporal model
VLM
LLM
GPU
remote model
```

统一要求：

```text
optional
background
disable-able
resource-governed
same Derivative contract
```

---

# 73. Phase 6 — Self-trained Model Gate

默认：

```text
0 custom model
```

任何自研训练提案先证明：

```text
existing open commercial models fail
rules fail
fusion fail
rerank fail
business impact material
```

通过后才启动。

最可能的候选仍是：

```text
personal-memory cross-modal retrieval
```

如果 Phase 4 已满足目标，Phase 6 保持空阶段。

# 74. Windows 开发重点

Windows 是 GUI / integration 主要环境。

当前状态（v1.4）与优先顺序：

```text
已完成：MFT fast path（FSCTL_ENUM_USN_DATA 整卷枚举，A.1 经真实卷验证）
       NTFS FileId / 稳定文件身份 / ReadDirectoryChangesW（journal_watch）
       跨进程 split（indexd/queryd）+ Named Pipe IPC v0.8

当前 P0：USN 增量（FSCTL_READ_USN_JOURNAL 库已就绪 → indexd 生产 catch-up 接入）
         long path（>260 / UNC / verbatim）与 portable scanner（FindFirstFileExW）
         双进程 generation publication（IndexGenerationPublished）

进行中/后置：Windows WinUI 3 launcher + RegisterHotKey、Shell open/reveal（SHOpenFolderAndSelectItems）、
              file icon/thumbnail（IShellItemImageFactory）、Task Scheduler/logon autostart
```

原优先列表（保留为 roadmap）：

```text
Windows WinUI 3 launcher
RegisterHotKey
Named Pipe
NTFS FileId
ReadDirectoryChangesW
USN PoC
Shell open/reveal
file icon/thumbnail integration
Task Scheduler/logon autostart
```

---

# 75. Linux 开发与发布重点

Linux 同时承担两个角色：

### Backend 开发环境

大量日常开发机器可以没有 display server。

必须能够只构建和运行：

```text
ps-engine
ps-daemon
ps-cli
ps-bench
```

Backend crate graph 不得依赖：

```text
winit
X11
Wayland GUI
desktop fonts
windowing APIs
WinUI
Windows App SDK
WPF
WinForms
```

核心验证：

```text
daemon standalone
inotify
mount detection
storage class
SQLite/FTS
vector
parser
model runtime CPU
benchmark automation
IPC protocol
```

### Linux Desktop 正式产品

正式 release 的 GUI 客户端由独立 ADR 决定。Linux 后端/系统集成仍支持：

并支持：

```text
Wayland
X11
global shortcut portal/X11 adapter
open/reveal
system tray when enabled
system fonts
desktop autostart
```

Linux GUI 与 Windows/macOS GUI 共享同一 Backend protocol。

---

# 76. macOS 开发重点

在核心稳定后集中完成：

```text
FSEvents
APFS identity
LaunchAgent
native frontend ADR
global hotkey
Finder reveal/open
system font
sandbox/signing/notarization
```

---

# 77. 性能失败时的升级顺序

## FTS 慢

```text
query/schema/index tuning
→ FTS5 detail/prefix optimization
→ Tantivy Benchmark
```

## Vector 慢

```text
hierarchical filter
→ quantization
→ ANN benchmark
→ Vec1/hnsw
```

## Vision indexing 慢

```text
fewer keyframes
→ batching
→ lighter licensed model
→ OpenVINO benchmark
→ GPU optional
```

## ASR 慢

```text
subtitle first
→ VAD
→ tiny/base model choice
→ batch/runtime benchmark
→ GPU optional
```

## Disk I/O 高

```text
dedupe before deep index
→ one-pass fan-out
→ source drive governor
→ batch/sequential traversal
```

---

# 78. 禁止的早期复杂化

v1 默认禁止引入：

```text
Elasticsearch
Lucene/JVM
Redis
Neo4j
server vector DB
Python daemon
Electron
Tauri/WebView GUI
LLM required path
VLM required path
multiple generic inference runtimes
always-on GPU dependency
```

PoC 可以隔离测试，正式进入架构必须通过 ADR。

---

# 79. 核心性能哲学

```text
Search reads indexes.
Indexing reads content.
Deep analysis is optional.
Query refinement only sees Top-K.
```

TB 级内容规模主要影响后台编译时间。

查询规模取决于：

```text
index size
candidate strategy
hierarchy
ANN
```

因此查询可以保持毫秒级目标。

---

# 80. 最终唯一技术基线

架构职责已经冻结；带 `Bake-off` 的具体实现通过对应 ADR 后冻结。

| 层 | v1.3 权威基线 |
|---|---|
| Language | Rust |
| Backend Core | `ps-engine`, completely GUI-independent |
| Daemon | thin persistent per-user `personal-searchd` |
| Frontend | separate client via local IPC |
| Desktop GUI | Windows: WinUI 3 / Windows App SDK; Linux/macOS: ADR pending |
| Backend-only development | fully supported on Linux without display server |
| Business persistence | **SQLite/rusqlite only for notes/bookmarks/collections/schedule/settings/business data** |
| Engine State API | `EngineStateStore` |
| Engine State implementation | **Phase 0 bake-off: redb priority vs minimal journal+snapshot** |
| Search persistence | dedicated search-engine index files; no SQLite hot-path search |
| Lexical API | `SearchBackend` |
| Lexical production implementation | **Phase 0 bake-off: Tantivy priority; Xapian/Groonga challengers** |
| Lucene | algorithm/performance reference |
| Object Search | dedicated `ObjectIndex` |
| Content Search | dedicated `ContentIndex` |
| Search text body | inverted index + separate bounded compressed `textstore` |
| Search IDs | stable ObjectId / ContentId / SegmentId |
| Search update model | delete/upsert stable ID + immutable segments + commit point |
| Search upgrade | generation build → validate → atomic switch |
| Prefix | dedicated index-time prefix fields |
| Path substring | bounded n-gram, benchmark-gated |
| Fuzzy | fallback only with strict expansion/deadline caps |
| Phrase | intent/quoted query only where useful |
| Lexical rank | BM25 + field weighting + Top-K dynamic pruning where backend supports |
| Hit counting | approximate/lower-bound after threshold; exact global count not required for UI |
| Query concurrency | `QueryGovernor` + global `SearchThreadBudget` |
| Default parallelism priority | channel parallelism → bounded segment/leaf parallelism |
| Search result | streaming bounded Top-K batches |
| GUI list | virtualized rows + event-driven repaint |
| Vector API | independent `VectorIndex` |
| Vector ground truth | FlatExact |
| Production ANN | Phase 3 benchmark-gated |
| File scan Windows | NTFS USN/MFT fast path; `FindFirstFileExW` fallback |
| File watch Windows | USN Journal + `ReadDirectoryChangesW` + reconcile |
| File scan macOS | `getattrlistbulk` candidate fast path |
| File watch macOS | FSEvents + reconcile |
| File scan Linux | readdir/getdents semantics + selective `statx` |
| File watch Linux | inotify + reconcile |
| Network filesystems | watchers treated as hints; scheduled reconcile is correctness path |
| Source HDD | one dominant sequential reader |
| Source NAS | bounded 1–2 readers default |
| Search-index disk | local SSD/NVMe preferred |
| Index memory | bounded writer arenas, bounded queues, mmap/page cache |
| Merge | one background merge stream default + free-space/resource guard |
| Exact hash | BLAKE3 |
| Image perceptual | PDQ/pHash |
| PDF | lopdf + optional PDFium |
| Audio | Symphonia |
| Video | `MediaBackend`; controlled FFmpeg development baseline |
| Generic inference | Phase 3 bake-off; ORT priority candidate |
| Text semantic | BGE-small-zh-v1.5 PoC |
| OCR | PP-OCRv5 mobile PoC |
| VAD | Silero PoC |
| ASR | Whisper tiny/base PoC |
| Vision semantic | license + CPU + Recall gate |
| Self-trained models | zero by default |
| Project license | **GPL-3.0-or-later preferred; legal review before public release** |

## 80.1 四类持久化的职责边界

```text
business.db
→ user-created application/business data only

engine state
→ cursor / checkpoint / identity / retry / generation metadata

object.idx + content.idx + textstore
→ lexical search

vector stores
→ semantic search
```

任何新持久化组件需要证明无法由这四层之一合理承担。

## 80.2 Search hot path

正式禁止首屏执行：

```text
SQLite full-text query
SQLite LIKE path scan
large SQL JOIN
full result materialization
exact huge hit count
OCR
ASR
video decode
large model rerank
```

正式首屏：

```text
IPC
→ QueryCoordinator
→ parallel bounded indexes
→ Top-K fusion
→ stream GUI
```

## 80.3 性能优先级

```text
1. query p95/p99
2. first-paint latency
3. Recall / ranking quality
4. private RSS / resident page pressure
5. CPU/query
6. indexing throughput
7. background I/O and write amplification
8. artifact size
```

制品体积保持二线指标。

# 81. ADR 机制

以下变化必须有 ADR：

```text
ADR-STATE-001     EngineState implementation
ADR-SEARCH-001    production lexical SearchBackend
ADR-QUERY-001     query parallelism / SearchThreadBudget
ADR-IPC-WIRE-001  IPC wire format（endian / payload codec / golden wire vectors）
ADR-GUI-001       Windows native GUI runtime profile/toolkit
ADR-VECTOR-001    production VectorIndex
ADR-RUNTIME-001   generic model runtime
```

后续任何：

```text
replace SearchBackend
add second persistent search engine
add graph database
add LSM state store
add second generic inference runtime
change GUI toolkit
change IPC
add mandatory model
add privileged system service
change core license
```

都必须新增 ADR。

每份 ADR至少包含：

```text
problem
baseline
candidate
same-hardware benchmark
quality change
p50/p95/p99
CPU
private RSS
mapped/resident memory
disk footprint
write amplification
failure/recovery
cross-platform impact
license impact
maintenance impact
rollback plan
```

项目方宣传 benchmark 可以记录为背景资料，不能替代同硬件验证。

# 82. 第一批实际开发任务

唯一推荐起步顺序：

## Batch 0A — Backend skeleton

```text
workspace
ps-engine
ps-daemon
ps-cli
ps-bench
IPC
logging
CI
```

## Batch 0B — Business Plane

```text
business.db
notes/bookmarks/collections/schedule/settings
```

## Batch 0C — Engine State Bake-off

```text
EngineStateStore trait
redb adapter
journal+snapshot adapter
ADR-STATE-001
```

## Batch 0D — Search Contract

```text
ObjectId/ContentId/SegmentId
SearchBackend
ObjectIndex schema
ContentIndex schema
TextStore
generation layout
```

## Batch 0E — Search Kernel Bake-off

```text
Tantivy
Xapian
Groonga
```

reference：

```text
Lucene
Bleve
SQLite FTS5
Manticore
```

输出：

```text
ADR-SEARCH-001
```

## Batch 0F — Parallel Query Bake-off

```text
single thread
channel parallel
segment/leaf parallel
bounded combined
```

输出：

```text
ADR-QUERY-001
```

只有 Phase 0 全部完成后，才开始大量文件格式和 GUI 业务开发。

随后 Phase 1：

```text
1A Native Fast Scanner
1B Watchers/Reconcile
1C ObjectIndex
1D ContentIndex + TextStore
1E QueryCoordinator
1F CLI Product
1G Cross-platform GUI
```

这使 Linux 无桌面开发环境可以先把：

```text
filesystem
index
search
state
recovery
parallelism
benchmark
```

全部做稳，再进入 Windows 主导的 GUI/集成阶段。

# 83. v0.1 应该交付什么

v0.1 对应 Phase 1 完成。

必须具备：

```text
Windows/macOS/Linux Backend Engine
Windows/macOS/Linux GUI build
Linux backend-only development/run mode
persistent daemon
native incremental file watching
native/optimized initial scanning
real SearchBackend
ObjectIndex
ContentIndex
TextStore
filename/path search
full-text search
notes/bookmarks search projection
parallel bounded QueryCoordinator
CLI
fast launcher
crash/reconcile recovery
```

v0.1 可以完全没有：

```text
OCR
ASR
Vision semantic
LLM
VLM
custom model
```

发布价值来自：

> 高速文件 + 内容搜索本身。

---

# 84. v0.5 应该交付什么

v0.5 对应 Phase 2 + Phase 3 的成熟能力子集：

```text
ContentIdentity
exact/near duplicate
rich PDF/Office parsing
photo basic indexing
text semantic
OCR
optional ASR
initial cross-modal photo semantic if license/CPU Gate passed
Resource Governor mature profile
macOS/Linux/Windows integration parity
```

所有模型仍是可关闭模块。

---

# 85. v1.0 应该交付什么

```text
Windows/macOS/Linux stable GUI
stable daemon/backend
fast Object/Content search
notes/bookmarks/schedule business plane
browser capture
documents
PDF
photos
audio
movies
ContentIdentity
text semantic
image semantic
OCR
ASR
hierarchical multimedia retrieval
parallel bounded lexical/vector search
query refinement
generation migration
EngineState recovery
SBOM
Model BOM
GPL source-delivery compliance
commercial-clear default model pack
```

v1.0仍以：

```text
CPU-only baseline fully usable
GPU optional acceleration
```

为正式要求。

# 86. 最终验收原则

v1.0 发布前必须同时满足：

### Function

真实场景能够完成：

```text
摩托车飙车电影
机器人动画
恶魔小说/插图
海报旅游照
跨格式 duplicate
```

### Performance

在固定 baseline CPU 上满足正式 SLA 或提供明确降级策略。

### Resource

前台 query 不受后台 deep indexing 明显影响。

### Recovery

任意时刻 kill daemon 后：

```text
restart
resume
recover
```

### Commercial

所有打包组件：

```text
code license
weight license
redistribution
SBOM
Model BOM
```

通过审查。

---

# 87. 证据与参考资料

> 下列资料用于证明 API、架构事实、许可证或组件能力。任何项目方自报性能均不作为本项目最终性能承诺。正式速度由 `ps-bench` 固定硬件实测。

### 文件系统 / OS

**[S01] Microsoft — USN Journal**  
https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/fsutil-usn

**[S02] voidtools Everything — NTFS/USN options**  
https://www.voidtools.com/en-us/support/everything/options/

**[S03] Apple — Spotlight architecture**  
https://developer.apple.com/library/archive/documentation/Carbon/Conceptual/MetadataIntro/Concepts/HowDoesItWork.html

**[S04] Apple — Spotlight local index**  
https://support.apple.com/102321

**[S05] Recoll — Indexing**  
https://www.recoll.org/usermanual/webhelp/docs/RCL.INDEXING.html

**[S06] Recoll — Architecture/Xapian overview**  
https://recoll.org/usermanual/webhelp/docs/RCL.INTRODUCTION.RECOLL.html

**[S07] KDE Baloo**  
https://github.com/KDE/baloo

**[S13] Microsoft FILE_ID_INFO**  
https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info

**[S14] Linux inode(7)**  
https://man7.org/linux/man-pages/man7/inode.7.html

**[S15] Linux statx(2)**  
https://man7.org/linux/man-pages/man2/statx.2.html

**[S16] Apple — About APFS**  
https://developer.apple.com/documentation/foundation/about-apple-file-system

**[S17] Microsoft ReadDirectoryChangesW**  
https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw

**[S18] Apple FSEvents**  
https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html

**[S19] Linux inotify(7)**  
https://man7.org/linux/man-pages/man7/inotify.7.html

**[S20] Linux fanotify(7)**  
https://man7.org/linux/man-pages/man7/fanotify.7.html

**[S21] notify-rs**  
https://github.com/notify-rs/notify

**[S22] Linux block queue rotational flag**  
https://www.kernel.org/doc/html/v5.9/block/queue-sysfs.html

**[S46] Btrfs Reflink**  
https://btrfs.readthedocs.io/en/stable/Reflink.html

### GUI / IPC

**[S08] WinUI 3 — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/apps/winui/winui3/

**[S09] Windows App SDK — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/

**[S09A] Windows App SDK deployment guide for self-contained apps**
https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/self-contained-deploy/deploy-self-contained-apps

**[S09B] Distribute an unpackaged WinUI 3 app**
https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/unpackage-winui-app

**[S09C] RegisterHotKey function — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey

**[S10] XDG GlobalShortcuts Portal**  
https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html

**[S11] ashpd**  
https://github.com/bilelmoussaoui/ashpd

**[S12] interprocess**  
https://docs.rs/interprocess/latest/interprocess/

### Storage / Search

**[S23] SQLite WAL**  
https://www.sqlite.org/wal.html

**[S24] rusqlite licensing**  
https://github.com/rusqlite/rusqlite/blob/master/README.md

**[S25] SQLite FTS5**  
https://www.sqlite.org/fts5.html

**[S26] jieba-rs**  
https://github.com/messense/jieba-rs

**[S27] Tantivy**  
https://github.com/quickwit-oss/tantivy

**[S28] Xapian commercial-license FAQ**  
https://trac.xapian.org/wiki/FAQ/CommercialLicence

**[S29] Apache Lucene**  
https://github.com/apache/lucene

**[S30] Meilisearch licenses**  
https://github.com/meilisearch/meilisearch

**[S37] SQLite Vec1**  
https://sqlite.org/vec1/doc/trunk/doc/vec1.md

### Parsing / Media / Dedupe

**[S31] lopdf**  
https://github.com/J-F-Liu/lopdf

**[S32] PDFium license**  
https://github.com/chromium/pdfium/blob/main/LICENSE

**[S33] pdfium-render license**  
https://github.com/ajrcarey/pdfium-render/blob/master/LICENSE.md

**[S34] Symphonia**  
https://github.com/pdeljanov/Symphonia

**[S35] BLAKE3**  
https://github.com/BLAKE3-team/BLAKE3

**[S36] Meta ThreatExchange / PDQ**  
https://github.com/facebook/ThreatExchange

### Models / Runtime

**[S38] ONNX Runtime reduced operator build**  
https://onnxruntime.ai/docs/build/custom.html

**[S39] ONNX Runtime repository/license**  
https://github.com/microsoft/onnxruntime

**[S40] OpenVINO**  
https://github.com/openvinotoolkit/openvino

**[S41] BGE-small-zh-v1.5**  
https://huggingface.co/BAAI/bge-small-zh-v1.5

**[S42] PP-OCRv5 mobile recognition model**  
https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec

**[S43] Silero VAD**  
https://github.com/snakers4/silero-vad

**[S44] OpenAI Whisper**  
https://github.com/openai/whisper

**[S45] Microsoft TinyCLIP**  
https://github.com/microsoft/Cream/tree/main/TinyCLIP

---


## 87A. 搜索引擎与许可证参考

**[S47] GNU GPL FAQ — Charging money / commercial distribution**  
https://www.gnu.org/licenses/gpl-faq.html

**[S48] GNU GPLv3 compatibility guide — Apache License 2.0**  
https://www.gnu.org/licenses/quick-guide-gplv3.html

**[S49] GNU license compatibility**  
https://www.gnu.org/licenses/license-compatibility.html

**[S50] Tantivy**  
https://github.com/quickwit-oss/tantivy

**[S51] Xapian Project — GPL v2+ / current releases**  
https://xapian.org/

**[S52] Xapian BM25**  
https://xapian.org/docs/bm25.html

**[S53] Xapian database overview**  
https://xapian.org/docs/overview.html

**[S54] Groonga embedded C API / LGPL-2.1+**  
https://groonga.org/docs/reference/api/

**[S55] Groonga inverted index/tokenizer**  
https://groonga.org/docs/characteristic.html

**[S56] Apache Lucene**  
https://lucene.apache.org/core/

**[S57] Bleve**  
https://github.com/blevesearch/bleve

**[S58] Manticore Search — GPLv3-or-later**  
https://github.com/manticoresoftware/manticoresearch

**[S59] Sphinx licensing/current distribution**  
https://sphinxsearch.com/downloads/



## 87B. v1.3 底层搜索、状态、文件系统与 GUI 关键参考

### 搜索内核

**[S60] Tantivy 0.26.1 — IndexWriter API**  
https://docs.rs/tantivy/latest/tantivy/indexer/struct.IndexWriter.html

**[S61] Tantivy 0.26.1 — IndexWriter resource bounds/source**  
https://docs.rs/tantivy/latest/src/tantivy/indexer/index_writer.rs.html

**[S62] Tantivy — Searcher multithread implementation**  
https://docs.rs/tantivy/latest/src/tantivy/core/searcher.rs.html

**[S63] Tantivy — MmapDirectory**  
https://docs.rs/tantivy/latest/tantivy/directory/struct.MmapDirectory.html

**[S64] Tantivy — pruning query API**  
https://docs.rs/tantivy/latest/tantivy/query/trait.Weight.html

**[S65] Tantivy — NgramTokenizer**  
https://docs.rs/tantivy/latest/tantivy/tokenizer/struct.NgramTokenizer.html

**[S66] Tantivy — LogMergePolicy**  
https://docs.rs/tantivy/latest/tantivy/indexer/struct.LogMergePolicy.html

**[S67] Apache Lucene 10.5 — search package / Top-K collectors**  
https://lucene.apache.org/core/10_5_0/core/org/apache/lucene/search/package-summary.html

**[S68] Apache Lucene — IndexSearcher parallel leaf/partition model**  
https://lucene.apache.org/core/10_0_0/core/org/apache/lucene/search/IndexSearcher.html

**[S69] Apache Lucene — ImpactsDISI / minimum competitive score pruning**  
https://lucene.apache.org/core/10_3_0/core/org/apache/lucene/search/ImpactsDISI.html

**[S70] Apache Lucene 10.5 — TopFieldCollectorManager / totalHitsThreshold**  
https://lucene.apache.org/core/10_5_0/core/org/apache/lucene/search/TopFieldCollectorManager.html

**[S71] Apache Lucene — TieredMergePolicy**  
https://lucene.apache.org/core/10_5_0/core/org/apache/lucene/index/TieredMergePolicy.html

**[S72] Xapian — BM25 weighting**  
https://xapian.org/docs/bm25.html

### Engine State

**[S73] redb 4.x — status/features/license metadata**  
https://docs.rs/crate/redb/latest

**[S74] redb design — MVCC / B+tree / copy-on-write**  
https://github.com/cberner/redb/blob/master/docs/design.md

### Windows filesystem

**[S75] Microsoft — FSCTL_ENUM_USN_DATA**  
https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_enum_usn_data

**[S76] Microsoft — MFT_ENUM_DATA_V0**  
https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-mft_enum_data_v0

**[S77] Microsoft — FSCTL_READ_USN_JOURNAL**  
https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_read_usn_journal

**[S78] Microsoft — FindFirstFileExW**  
https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findfirstfileexw

### macOS filesystem

**[S79] Apple/XNU — getattrlistbulk**  
https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/getattrlistbulk.2.html

**[S80] Apple — File System Events Programming Guide**  
https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html

**[S81] Apple — Avoiding unnecessary materialization of dataless files**  
https://developer.apple.com/documentation/technotes/tn3150-getting-ready-for-dataless-files

### Linux filesystem

**[S82] Linux man-pages — getdents64(2)**  
https://man7.org/linux/man-pages/man2/getdents64.2.html

**[S83] Linux man-pages — statx(2)**  
https://man7.org/linux/man-pages/man2/statx.2.html

**[S84] Linux man-pages — inotify(7)**  
https://man7.org/linux/man-pages/man7/inotify.7.html

### GUI

**[S85] Windows app design — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/apps/design/

**[S86] Windows app silhouettes — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/apps/design/layout/page-layout

**[S87] Segoe Fluent Icons font — Microsoft Learn**
https://learn.microsoft.com/en-us/windows/apps/design/style/segoe-fluent-icons-font

### 证据解释

上述文档用于证明：

```text
API existence
algorithm/data-structure availability
resource-control knobs
platform semantics
license/status facts
```

它们不构成本项目的性能数字。

最终：

```text
query p50/p95/p99
scan files/s
writer docs/s
merge write amplification
RSS
page faults
CPU/query
```

一律由 `ps-bench` 在固定硬件上产生。

# 88. 最终一句架构定义

> **Personal Search Engine 是一个 Rust 实现的跨平台、本地优先、搜索引擎式个人语料检索系统：`ps-engine` 与 GUI 完全解耦；`personal-indexd` 常驻完成原生文件变化感知、渐进式建库和后台维护，`personal-queryd` 常驻承担搜索服务（legacy `ps-daemon` 仅作兼容/弃用路径）；SQLite 只保存 notes、schedule、bookmarks、collections、settings 等应用业务数据；轻量 EngineState 保存 watcher/scan/identity/checkpoint；专用 SearchBackend 以倒排索引、BM25、Top-K 动态剪枝、prefix/phrase/filter 和不可变 segment 承担文件与内容检索；独立 VectorIndex 承担语义检索；Object、Content、Vector 多通道在统一线程预算内并行；大索引依靠 mmap/OS page cache，heap、cache、writer、queue、merge、模型和 I/O 均有硬资源边界；Windows、macOS、Linux 共享同一后端协议和轻量 GUI。**

---

**本文 v1.4 取代 v1.3，自此作为唯一权威架构基线。v1.4 仅修订事实与状态（进程模型、§12.1 USN 状态、§71 4A/4B、§74 Windows 现状、附录 B），正文设计不重构。**

---

# 附录 A — 开发推进增补（2026-09-20）

> 本附录记录在 Phase 1–4 推进中，于真实卷 / 真实负载上发现并实现的修正与增强。
> 所有条目遵守正文 bounded 纪律（heap / cache / queue / thread / I-O 均有硬边界），
> 一经收录即与正文同等权威；与正文冲突处，以更晚日期的附录条目为准。禁止在业务
> 代码中形成平行架构。

## A.1 §12.1 NTFS Fast Volume Path — 两项修正

### A.1.1 FSCTL_ENUM_USN_DATA 的 USN 过滤上界（数据丢失级修正）

`MFT_ENUM_DATA_V0` 的 `HighUsn` 必须为 `MAXLONGLONG`（`i64::MAX`）。此前误把该字段
（连同 `LowUsn`）当作 reserved 置 0，使 FSCTL 只返回“最后 USN==0”的记录——在启用
USN journal 的真实卷上仅剩个位数条且**无错误**，`try_fast_scan` 信任后过滤产出 0
文件（静默漏报，数据丢失级）。修正为 `LowUsn=0, HighUsn=i64::MAX`，并新增**防漏守卫**：
pass-1 目录图若无法定位被扫根或根的直接子目录（枚举明显不完整）即判为不可信，回退
§12.2 Portable Folder Path；回退发生在向 visitor 喂数据之前，绝不双喂。真机验证：
D: 由 6 条 → 2,000,000+ 条。参见 [S75][S76]。

### A.1.2 Fast Volume Path 仅限卷根（性能修正）

Fast Volume Path 是 full-volume 枚举，仅当扫描根为**卷根**时派发；任何子目录改走
§12.2 Portable Folder Path。此前对任意 NTFS 本地目录都走整卷枚举，导致扫描一个小
子目录也要对整卷 MFT 做两遍枚举。真机（D:，200 万文件）：子目录扫描 87s → 714µs。
`scan_tree` 加卷根闸门；`try_fast_scan` 机制本身不变（仍可被 parity 测试直接调用）。

## A.2 索引速度 bounded 默认上调（T0）

在保持硬 RAM 边界的前提下上调若干保守默认：

- **文本 embedding 批量** `MAX_EMBED_BATCH` 16 → 32。BGE 走动态 batch/seq 轴、批内
  数值稳定性已由 PoC（`bge_batch_matches_single_run_within_tolerance`）验证；RAM 增量
  可忽略。收益：批量语义建库的模型调用次数减半。
- **Tantivy writer 堆预算** `WRITER_BUDGET` 24 → 48 MiB/线程（总 96 MiB）。收益：批量
  建库段刷写次数下降、吞吐上升。
- **`WRITER_THREADS` 保持 2（不得上调）**：这是**正确性**约束而非性能项——上游在 4–8
  线程间触发 Windows commit `PermissionDenied` 竞态（quickwit-oss/tantivy #587 / #2647 /
  #2847），2 线程在持续多提交下稳定。
- 其余（merge candidate caps、`OCR_BATCH_MIN`、`HEAVY_BATCH`、ingest chunk）经审查暂
  保留，留待各自 `ps-bench` 场景基准后再定值。

上调值仍受 `ps-bench ingest` 场景基准与 ResourceGovernor 预算约束，建议按“建库期抬高、
稳态回落”的形态使用。

## A.3 查询速度 / 精度增补（T1）

### A.3.1 查询结果缓存（§3570 升级）

正文 §3570“初始阶段不启用大 query cache”在此升级为“**bounded 结果缓存**”：LRU，键 =
(归一化 query + top_k)，并按 **plane signature** = (object generation, content generation,
vector epoch) 校验；任一平面变更即令签名不匹配、强制 miss，故命中**绝不过期**。硬**字节**
上限与硬**条数**上限双重约束。

**仅在单写者 owner 平面启用**：只读查询镜像（queryd）的 backend generation 无法感知跨进程
提交，故镜像**禁用**该缓存（且不做任何签名开销），仅 monolith / owner Engine 命中。跨进程
可靠的新鲜度令牌落地后，再将缓存扩展到镜像（后续项）。type-ahead 逐键场景命中率有限，主要
收益在分页与重复查询。

### A.3.2 向量平面 bounded 常驻 + 并行扫描（ADR-VECTOR-001 增强）

FlatExact 保持“append-only、精确、无 mmap、`#![deny(unsafe_code)]`”的既定设计；在此
之上增加两项、均有硬边界：

- **bounded 常驻行缓存**：当整个向量平面 ≤ 硬字节预算（`MAX_RESIDENT_BYTES`）时，将
  live 行惰性常驻 RAM（首个查询构建、任何写入即失效重建），查询直接扫内存，免去每查询
  `File::open` + 顺序读整文件；超预算则**优雅回退**既有流式扫描，RAM 始终有界。只读查询
  镜像（queryd）不写入，故一次构建长期服务。
- **常驻扫描仍为精确扫描**（不改召回 / 精度）；进一步的并行须经既有 QueryPool /
  ResourceGovernor 预算（AGENTS §35：ps-vectors 层不得自建线程池），列为后续接线项。

亚线性的 ANN（正文 Phase 3 benchmark-gated）仍是后续查询速度天花板项，且上线时需按
recall GT 语料重标定（属精度验收，不在本附录范围）。

## A.4 边界纪律（不变量）

结果缓存有硬字节 / 条数上限并随 generation 失效；向量常驻缓冲有硬字节上限并可回退
流式；并行扫描走既有 QueryGovernor / QueryPool 预算，不新建无界线程。任何增补不得在
业务代码中形成平行架构。

## A.5 查询精度 / 排序质量方案（Phase 1–4 排序链审查）

> 本节记录对既有排序链（object / content 双词法平面 + 向量融合 + 4D rerank）逐路径审查
> 所得发现与候选方案。除 A.5.1 为**确定性缺陷修正**外，A.5.2–A.5.4 均为 **eval-gated 候选**
> （§2.3 证据等级 C）：须经 A.5.5 评测口径证明对判定集**净收益**后方可升入正式基线。
> **收录 ≠ 冻结实现**；本节确立的唯一强约束是「任一排序改动须先有口径、后有结论」。

### A.5.1 4D rerank 旗标反转（确定性缺陷 · 已修正）

`MergedHit = (id, (score, name, path, bool))` 的第四元在 `rerank_merged` 中按 `vector_only`
语义使用——为 `true` 的行被 `continue` 跳过（语义召回行不得借 name 证据越过等强词法行）。
但融合处**词法行**（object 平面、content 平面）与**向量行**（BGE、CLIP）一律置 `true`，
致每一行都被跳过：确定性 name 证据加权（exact / prefix / CJK-substring / **扩展名意图 `.pdf`**）
**在生产查询中从未生效**。`rerank_merged` 单元测试以手构 `false = lexical` 输入通过，掩盖了
该反转；**缺 engine 级整链集成测试**是漏网主因。

- **修正（已落地）**：词法行置 `false`、向量专属行置 `true`（融合处四点），并补 engine 级整链集成
  测试 `rerank_lexical_rows_carry_false_flag_and_promote_name_exact`（`crates/ps-engine/src/lib.rs`），
  证明 name-exact 命中被提升到等强词法行之上（exact > prefix > 0 阶梯可观测）。状态：**§2.3-A**。
- **边界不破**：rerank 仅在 `fold_fetch_k` 有界窗口上运行；单行 bonus ≤ `0.08 × anchor`，
  向量专属行封顶 `similarity × anchor × 0.98 < anchor`，VECTOR_FUSE 纪律不动。
- **性质**：此为**已建成但被旁路层的接通**，非新架构；修正 + 集成测试落地后即为 §2.3-A。

### A.5.2 跨平面融合改用 RRF（候选 · §2.3-C）

object 与 content 是两套独立 tantivy 索引，BM25 的 `N / avgdl / df` 不同标度，现融合直接按
raw `score` 排序，靠手调 boost（Name×5 / Path×2）与 parent-fold `×0.99` 掩盖标度差；向量平面
再以 `similarity × anchor × VECTOR_FUSE`（`anchor = max 词法 score`）挂靠——均为随语料统计
漂移的标度 hack。

- **方案**：Reciprocal Rank Fusion，`score(d) = Σ_plane 1 / (k + rank_plane(d))`，`k ≈ 60`；
  rank-based、scale-free、免每平面标定，可移除 `×0.99` 与 `anchor` 缩放两处 hack。
- **验收**：须过 A.5.5 口径证明对判定集 P@k / nDCG 净增，方可由 C 升 B / A。
- **边界**：候选集仍受 `fold_fetch_k` 上限；`k` 为常量，无每查询新分配。

### A.5.3 多 term 查询：AND-of-terms + phrase / proximity 加权（候选 · §2.3-C）

多 term ASCII 查询在 `field_clause` 仅编译为 `PhraseQuery`（要求连续），`"annual report"`
不命中 `"annual quarterly report"`；正常道无 term 级 AND 回退，须待零结果才触发 §37.3 fuzzy
（且仅 Name / Path）。二值 phrase 缺 proximity 梯度，既伤召回、也无「越接近越高分」的精度阶梯。

- **方案**：候选集用 `Must` / term（全 term 必含）+ 叠加 `BoostQuery(PhraseQuery)` 抬高精确
  连续 / 邻近；换取平滑精度梯度并补召回。
- **注意**：改 `Must` 语义影响召回，须**可配置**且 eval-gated（不得使 §37.3 fuzzy 回退失去意义）。

### A.5.4 CJK bigram 与 ngram `min_gram`（候选 · §2.3-C · 须 reindex）

- CJK 现为 unigram token + phrase 邻接（`ListNodeTokenizer`），单字（如「的」）选择性极低；
  overlapping **bigram**（北京大学 → 北京·京大·大学）选择性远高且免分词，属 CJK IR 常规。
- `name_n / path_n` 用 `NgramTokenizer::all_ngrams(1, 8)`，`min_gram = 1` 使每单字符成 substring
  term（索引膨胀 + 短查询低精度）；`min_gram → 2 / 3` 提精度并缩索引。
- 二者均须 **reindex**，故先立 A.5.5 再评估；须与 ADR-SEARCH-001 的 CJK substring 契约一并复核。

### A.5.5 查询精度评测口径（前置基础设施 · 精度 gate）

`VECTOR_MIN_SIMILARITY = 0.60`（2026-11-07 二次校准，precision-first；BGE 带检索指令前缀实测：零字面重叠的纯改写最高 0.5887 会被拒，带词面锚点的改写 0.63–0.71 通过；CLIP 准入下限 0.30。引擎另叠加 `max(floor, 0.85 × top1)` 相对门槛，实际准入区间为 `[max(floor, 0.85·top1), 1.0]`）、平面 boost `5 / 2 / 1`、`VECTOR_FUSE = 0.99`、`fold_fetch_k = 4×`
皆为**未经判定集验证的常量**。

- **方案**：小而确定、可再生的**判定集**（fixture 语料 + `query → relevant object_ids`），计
  P@k / MRR / nDCG，落 `ps-uat`；作为 A.5.2 / A.5.3 / A.5.4 及上述全部排序常量调参的统一验收
  gate。符合正文「先测量后主张」与 §2.3 证据等级。
- **边界**：判定语料 small / deterministic / redistributable（入 `tests/fixtures` 或 `ps-testgen`
  确定性生成），大语料 / 临时索引落 `_tmp`；不得把大语料或索引入库。

### A.5.6 优先级与状态

1. **A.5.1**（缺陷修正 + 整链集成测试）——最高优先，独立于评测口径即可落地。
2. **A.5.5**（评测口径）——A.5.2 / A.5.3 / A.5.4 与全部排序常量调参的前置 gate。
3. **A.5.2 → A.5.3 → A.5.4**（末者须 reindex）——各自过 A.5.5 后按 §2.3 证据等级逐项升级。

A.5.1–A.5.5 同受 A.4 边界纪律：有界候选集与常量、不新建无界线程 / cache、不形成平行架构。

---

# 附录 B — v1.4 状态修订与 UAT 基线（2026-09-23）

> v1.4 只修订事实（文档版本已同步 §5 / §12.1 / §71 / §74 / §88）。本附录记录 B0
> merge 收口的状态与测量基线，以及检索质量冻结的候选清单。与正文冲突处以本附录
> （更晚日期）为准；纳入正文须走 ADR。

## B.1 Merge / Compaction 收口（B0，§38C 落地）

**策略**：候选生成完全委托 Tantivy `LogMergePolicy`（按 segment 文档数划 log 层，
`min_num_segments` / `level_log_size=0.75` / `min_layer_size=1` / `del_docs_ratio=0.25` /
`max_docs_before_merge`），Omni 只做硬上界：

```text
max candidate segments      = 8
max candidate docs          = 50_000（mature-segment 排除：超限永不重写）
max candidate total docs    = 100_000
delete-heavy 单段 expunge   = 0.25 阈值内允许独行重写
每次只返回一个候选          = 合并输出升级出层，防级联/防 fan-out 无界
```

**执行模型**：writer 一律 `NoMergePolicy`——tantivy 不在 ingest commit 里异步/无预算
自动 merge；所有 merge 由 `compact(budget)` 同步执行（`writer.merge().wait()` + commit），
受 caller budget 与上述硬上界约束。测量因此确定性、可复现。

**写入放大（WA）模型**：

```text
WA_total    = WA_ingest + WA_merge
WA_ingest   = ingest 写入字节 / final_live_index_bytes
merge_added_WA = merge_output_bytes / final_live_index_bytes
```

每次 merge 记录（≥ 有界环 16 条，计数器饱和钳制）：

```text
input_segment_ids（count）
output_segment_id
input_docs / output_docs
output_bytes / elapsed_ms
```

**UAT 不变量（回归测试已落地，真实 SearchBackend）**：

```text
segment_count 不长期单调增长（backlog 需 drain）
同一成熟大 segment 不连续进入多个 merge generation
ingest 停止后 merge backlog 最终归零
merge_bytes 单独计量；WA_merge 与 WA_ingest 分离
merge 后 doc 不丢（24×1doc → 3×8doc，doc=24 恒等）
```

**基线口径**：当前无 merge UAT 的 `WA ≈ 5×` 保存为基线；下一轮先不用硬阈值
（如「必须 ≤6×」），改用相对指标观察 `merge_added_WA` 是否趋稳、成熟段是否重复重写、
segment fan-out 是否有界、query p95 是否随段数恢复。

## B.2 检索质量冻结候选清单（B3，Query Quality v1）

现状：`RRF`、`AND-of-terms`、CJK bigram/ngram、`VECTOR_MIN_SIMILARITY`、field boosts、
`fold_fetch_k` 等策略已落地（doc 附录 A.5），但**均为未经判定集验证的常量**
（与 A.5.5 同口径，代码里不得再散落 magic constant）。

推进计划：

```text
1. Search Judgment Corpus v1（300–500 query）
   filename/path exact · partial · 中文 NL · 英文 · 中英混输 · 错字拼写
   body text · OCR · semantic · 图片 NL · 同文件多版本 · 短/长 query · AND intent · ambiguous
   每条约 {query, class, relevant:[{id, grade}]}
2. ps-bench query-eval 输出 Recall@20/50 · MRR@20 · nDCG@20 · p50/p95/p99
   + candidate count · lexical/vector/fusion/fetch-snippet 时间
3. 参数升级两两对比（A/B）：CJK 分析器、RRF、AND、vector threshold —— 全部以判定集决定
4. 输出 ranking-profile-v1.json，代码引用配置而非拍脑袋常量
```

## B.3 v1.4 事实修订摘要

```text
§5   进程模型 → personal-indexd + personal-queryd + ps-gui/ps-cli；legacy ps-daemon = compat/deprecation only
§12.1 FSCTL_ENUM_USN_DATA = IMPLEMENTED（A.1 真实卷验证）
      FSCTL_READ_USN_JOURNAL = IMPLEMENTED / PRODUCTION WIRING 闭环完成（v1.4.1：cursor 持久化 + 重启 catch-up）
§71  4A photo = heavy lane；4B video = 异步 heavy queue 已闭环，single-read fan-out 已实现；
     4C v1 = section 标签层（ADR-HIER-001）已实现，粗层召回/细层按需 = v2 后置；
     4D v1 = bounded deterministic rerank 已实现
§74  Windows：MFT fast path 完成；USN 增量 = v1.4.1 闭环完成；portable long-path
     扫描与 IndexGenerationPublished 已实现；macOS 原生扫描/FSEvents 仍后置
```
