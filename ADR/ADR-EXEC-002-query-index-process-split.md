# ADR-EXEC-002 — 查询/索引进程拆分 + 脏读容忍 + 查询无条件最高优先级

状态：Accepted
日期：2026-09-12
授权文档：AGENTS §1 优先级表（查询速度前列）、§35-36（池与队列）；用户裁决链
（2026-09-12）：查询无条件最高；单进程拆分合理，索引资源不得核算到查询侧；
脏读/幻读容忍（非数据库、非强交易场景）。

## 背景

现行架构：单 `personal-searchd` 进程同时承载查询面（IPC worker 线程 +
tantivy/SQLite 读路径）与后台索引面（maintenance tick 单线程 +
OCR/L1/BGE/tantivy writer）。三点失效：

1. **崩溃耦合**：索引侧模型/解析栈的进程级故障（abort、OOM、第三方
   库崩溃）会把查询一并带走——违反本项目的第一目的（随时高速可查）。
2. **资源核算耦合**：索引忙闲 tier 把整台机器的 CPU 视为竞争资源，
   查询首批时延被后台的吞批节奏间接放大；用户诉求是查询开销与索引
   预算**分账**。
3. **调度缺失**（bug #4 的根因之一）：整个索引面是一根 while 循环，
   无阶段并行；OCR/L1 两个独立会话被顺序调用闸死。

外部证据（2026-09-12 查证）：

- ort rust 绑定 `2.0.0-rc.10+` 起 `Session::run` 为 `&mut self`
  （issue pykeio/ort#402；docs.rs Session 官方说明：EP allocator/
  统计器非线程安全，曾致 crash/内存损坏）→ **rust 层单 session
  并发不可行，K 独立 session 为绑定官方推荐并发路径**；版本升级
  不会回退（#511：待 ORT 文档层面保证线程安全才考虑）。
- ORT C API 层 session 线程安全升本（#15300）仅对 C API 直接用户
  成立，rust 绑定不继承。
- CPU-bound 多阶段摄取的标准形态=阶段式 pipeline+有界队列+背压；
  actor（thread+mailbox）消除共享锁为 Rust 社区常规做法（多来源
  crossevidence，见 pipeline.rs 实施时的引用）。

## 决定

### 1. 双进程拓扑

```
ps-gui / ps-cli → 只连 searchd
searchd（查询+业务门面；无模型，常驻瘦进程）
  QueryPool：IPC worker ×N 读路径（ps-exec 池沿用）
  业务 SQLite（notes CRUD，唯一写者；WAL）
  tantivy object/content 两面只读 mmap（OnDemand reload）
  ← 内部 IPC（Named Pipe/UDS）→ indexd
indexd（后台摄取专用）
  maintenance tick + actor 流水线（ADR 下文 §管道；实施于
  ps-engine/intro pipeline.rs）
  OCR/L1/BGE 会话；K-session 槽位（§4）
  EngineState 单写者；tantivy writer 唯一持锁人
```

- GUI/CLI 客户端零改动：mutation（roots/reindex/pause）由 searchd
  转发 indexd，对外仍单端点。
- 索引文件落 `<data_dir>` 同址；searchd 从只读段 mmap 读。

### 2. 一致性模型：最终一致 + 脏读/幻读显式容忍

- 无 read-your-writes 承诺；commit 后 searchd 可见延迟 = tantivy
  reload 节拍（秒级）。
- 允许：结果含已删除文件、已修改未重索引的旧正文、以及「刚放进去
  立查查不到」。用户显式裁决：最差后果=没查到，可接受。
- **禁止**：两进程同时持 tantivy writer；indexd 目录 swap 期间
  searchd 读到撕裂段——沿用现有原子段替换 + 代际号(meta)校验。

### 3. 查询无条件最高优先级

- searchd 与 indexd 资源预算独立核算；indexd 的忙闲 tier 表达的是
  **它自己**的 CPU，任何情况下不得让查询为索引让路以外的方向。
- indexd 在 searchd 报告查询活跃（QueryPool in_flight > 0，经内部
  IPC 心跳捎带）时自动降到最低 ingest 档。
- CI 锁公民权检查：query 代码路径出现任何跨进程强等待/长锁 = fail。

### 4. 模型并发：K-session（用户可调）

- OCR/L1 各持 K 个独立 session（CPU EP），K = ResourceGovernor
  配置项（默认闲 band: OCR K=2 / intra=2，忙 band: K=1 / intra=1~2；
  上限 clamp=物理核数）。RAM 每槽 ~15-20MB 封顶。
- 4 线程等值不再是 hard constant：成品暴露用户可调档（低/中/高/
  自由），默认值仅是适中缺省。查询并发档同理在 searchd 侧独立配置。

### 5. 失败与升级语义

- indexd 崩溃：searchd 持续服务（stale index + 提示「索引后台
  暂不可用」），GUI/CLI 监督拉活 indexd；重启后以现有 reconcile
  恢复（KMILL 模拟已有测试）。
- 双进程版本必须同 schema/protocol 版本部署（停双起双）；版本错配
  启动即拒绝（沿用 PROTOCOL_MAJOR 门）。

## 已知风险

- 两进程段可见性延迟与「刚建即查」的 staleness 需 GUI 文案配合。
- Windows 下 mmap 被写进程持有时 swap 目录的文件锁交互：依赖现有
  原子段替换实测覆盖（indexd kill→searchd 读 alive 用例）。
- 双进程部署矩阵（服务安装/日志双文件）→ ADR-DIST-001 增补。
- BGE 查询向量化进程（searchd 内，~5ms/查询，轻）不算索引资源；
  若未来查询侧引入重模型须再立 ADR。

## 关联

- ADR-EXEC-001（池家族/查询 deadline）继续有效；Pool 归属按本 ADR
  拆分：QueryPool→searchd；IOPool/ParserPool/ModelPool/Maintenance
  → indexd。
- bug #4（root tick 预算公平性）归 pipeline.rs 实施项解决。
