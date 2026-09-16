# ADR-HEAVY-001 — Photo Heavy Queue（Phase 1，photo-only）

状态：Accepted
日期：2026-09-16
关联：权威架构 §9.1（bounded queues）/ §49（Resource Governor）/ §70A（photo lanes）；ADR-IPC-WIRE-003

## Problem

照片 OCR/PicoDet/CLIP/VLM 常驻会话成本很高（实测全平面约 1.24 GiB），但用户文件到达是
随机稀疏的，用户可见的 light indexing 必须保持快且低内存。直接把重模型放进 ingest
主路径会抬高常驻 RSS，也会让文件索引被模型开放/执行阻塞。

视频 Phase 1 不能简单套用同一 forced-rescan 方案：视频已有字幕/ASR/解码阶段，重模型
任务若重跑整文件会违反 one-read 原则，并可能重复昂贵工作。

## Decision

Phase 1 只对照片启用 heavy queue：

```text
light pass: object doc + metadata + phash identity + text/lexical/segments
           -> durable heavy-pending row
           -> bounded HeavyQueue

heavy worker: governor gate -> lazy heavy ModelPlane -> force_rescan(job.path)
           -> clear durable heavy-pending row
```

关键常量：

```text
HEAVY_QUEUE_CAP = 4096
HEAVY_BATCH     = 16
HEAVY_TICK      = 500 ms
HEAVY_IDLE_TTL  = 60 s
```

关键不变量：

- queue 永远 bounded；满时 drop oldest，但 durable pending row 保留，后续 refill/reconcile/restart 可恢复。
- worker 的 force rescan 会注入 full plane，所以它自己不会再 enqueue，避免环。
- light photo pass 只 enqueue，不运行 OCR/L1/CLIP/VLM。
- video keyframe 继续使用 legacy synchronous plane；`frame_text_segments` 使用
  `video_analysis_plane_snapshot()`，不会因 photo-heavy 异步模式而跳过视频视觉 lane。
- ingest plane 保留 BGE/vector 以及视频所需 L1/lazy VLM，避免视频回归；OCR/CLIP 延后到 worker plane。
- heavy worker 复用 ingest plane 的 BGE/vector 和 L1/VLM session，只打开/持有 heavy 独有 OCR/CLIP lane。

## Persistence

`EngineState` 增加：

```text
heavy: b'h' + u64_be(root_id) + u64_be(object_id) -> path bytes
```

语义：

- photo enqueue 时写入 pending row，和 light state flush 一起提交。
- worker 成功 rescan 后删除 pending row；删除对象时同步删除内存 queue job、state row 和 pending row。
- Engine 启动时从 `b'h'` 前缀有界扫描并填回 bounded queue；cap 外的 root 标记 `needs_reconcile`。
- maintenance tick 在内存 queue 为空时调用 bounded refill。
- worker 在每个 job 前检查 stop；已 pop 未执行的 job 不重新入队，其 durable pending row
  留给 refill/reconcile/restart，避免 shutdown 时继续执行整批任务。

这保证重启或 queue drop 后 photo heavy work 不会因为 file mtime/size 未变化而永久丢失。

## Router

`HeavyRouter` 以 `Weak<dyn HeavyJobApplier>` 路由 root indexer，不绑定具体 Tantivy
backend；`Indexer<OB, CB>` 统一实现 applier。未注册 root 或 plane 缺失时 no-op，
pending row 保留给后续恢复。

## Observability

`IndexStatus.heavy_pending`（ADR-IPC-WIRE-003）暴露 durable backlog 的 capped count
（最多 `HEAVY_QUEUE_CAP + 1`），供 CLI/GUI/UAT 判断重模型收敛；`Engine::pending_heavy()`
继续暴露当前有界内存队列长度。

## Consequences

优点：

- 冷 ingest 不再常驻 OCR/CLIP。
- photo-heavy 可恢复、可取消 stale object、可被 governor gate。
- 视频保持现有语义，不需要新的 targeted keyframe updater 才能不回归。

遗留边界：

- Video heavy 仍未实现；需要 specialized keyframe updater/cache 作为后续 ADR。
- heavy worker 只在 artifacts + `PS_HEAVY_LANES` gate 开启时存在；关闭时 photo lane 保持 synchronous。
