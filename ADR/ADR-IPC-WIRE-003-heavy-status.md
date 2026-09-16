# ADR-IPC-WIRE-003 — 索引状态增加重负载队列计数（v3 minor bump）

状态：Accepted
日期：2026-09-16
关联：ADR-IPC-WIRE-001（帧布局冻结）；ADR-IPC-WIRE-002（既有 minor bump 规则）；ADR-HEAVY-001

## Problem

`IndexStatus` 只能展示普通待处理索引任务，无法向 CLI/GUI 暴露 photo-heavy worker
的有界积压。运维/测试需要区分“解析队列积压”和“重模型队列积压”。

## Decision

`Response::IndexInfo.status` 的 `IndexStatus` 增加 additive 字段：

```text
heavy_pending: u64
```

含义：EngineState 中 photo-heavy durable backlog 的 capped count，最多返回
`HEAVY_QUEUE_CAP + 1`。它是 convergence-facing 计数，重启后仍有效；有界内存队列长度
仍由 `Engine::pending_heavy()` 单独诊断。

兼容性：

- `PROTOCOL_MINOR` 从 2 bump 到 3；帧布局、message codec、请求族均不变。
- 字段使用 `#[serde(default)]`，新客户端读取旧服务端响应时得到 `0`。
- 旧客户端忽略未知字段（现有 serde struct 行为）。
- golden wire 测试的 minor 字节同步更新。

## Consequences

- CLI 索引状态行增加 `heavy=N`。
- 该字段是 durable backlog 的 capped count，不是内存 queue 长度；持久 backlog
  通过 `EngineState` 的 `b'h'` pending key 和 refill/reconcile 保证不丢失
  （ADR-HEAVY-001）。
- UAT 可把 `heavy_pending > 0` 作为“重模型收敛中”的诊断信号。
