# ADR-IPC-WIRE-002 — 流式搜索帧族（v2 minor bump）

状态：Accepted
日期：2026-09-15
关联：权威文档 §7A.3（流式搜索）/ §38D.1（Streaming batches）/ §7A.4（协议版本）；ADR-IPC-WIRE-001（帧布局冻结）

## Problem

§38D.1 要求 backend 支持流式批次（GUI 不等全部结果；首批即发）。现有 wire 是严格一请求一响应，无法表达“先发词法批、语义融合后补终批”。

## Decision

新增消息族，**minor** bump（0.2）：

```text
Request  StreamSearch { query, top_k }        MSG_STREAM_SEARCH  = 36
Response StreamBatch { seq, phase, generation, hits }   MSG_STREAM_BATCH = 37
StreamPhase: Start(0) | Lexical(1) | Fused(2)
```

- 帧布局/endian/payload codec **不变**（ADR-IPC-WIRE-001 金样仍有效，golden 中 minor 字节同步 0x02）。
- 每帧复用原 request_id；客户端读到 `Fused` 即停。
- 服务端 handler 签名 `Fn(Request) -> Vec<Response>`（有界 burst：构造上限 3 帧；客户端读到
  `MAX_STREAM_FRAMES=16` 帧仍无终帧 → `IpcError::StreamTooLong`，永不挂死）。
- 校验复用 Search 家族 caps（MAX_QUERY_LEN=4096 / 1..=MAX_TOP_K）；MSG_ERROR 允许作为任何
  request 家族的终帧（既有语义延伸到流）。
- **会话自清**：同一连接允许混用 `request`/`request_stream`——客户端读帧循环丢弃一切
  id 不属当前请求的残留帧（前一请求 burst 未被消费完的尾巴），丢弃上限
  `MAX_STREAM_FRAMES`，超出 → `IpcError::StaleResponse`（有界防御）。
- 单帧客户端对 StreamSearch 的误用：第一帧（Start）按原类型检查送达（`request()` 语义不破），
  engine 侧 `handle` 恒拒（typed Error）为内联调用兜底。

## Semantics（§7A.3 落地）

- `Lexical` 批 = 词法双平面合并排序的**最终词法榜**（含概念 boost，§70A w1）——一次词法计算喂两批。
- `Fused` 批 = 在稳定 `object_id` key 上的最终榜：BGE/CLIP 语义合并（anchor×VECTOR_FUSE 折叠）、
  语义-only 首名回填、ghost 行清除。
- GUI 更新契约：按 object_id 更新/替换，不整页重建（§38D.2）。

## Consequences

- 兼容性：existing families 的帧序不变 → 单帧客户端无感；GUI/CLI 需流式时走 `request_stream`。
- 资源：无新无界结构（burst ≤3 帧、client cap 16、query caps 原样）。
- 覆盖要求：messages/codec/client/server/engine/p-usat 全链路测试 + proptest 帧编解码。
