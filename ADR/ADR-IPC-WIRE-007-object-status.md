# ADR-IPC-WIRE-007 — 按对象查询 heavy lane 状态（v23 minor bump）

状态：Accepted
日期：2026-11-05
关联：ADR-IPC-WIRE-001（帧布局冻结）；ADR-IPC-WIRE-003（additive trailing 字段规则）；
KI-2026-11-01-02（backlog 深度截断）；KI-2026-11-01-08（按对象状态不可判定）

## Problem

`IndexStatus.heavy_pending` 只回答“还有多少工作”，不回答“**这个文件**分析完了没有”。
用户与开发者只能通过 `duplicates` / `video-similar` 是否有命中反推某对象是否已进入
heavy lane；若对象已处理但产物为空（例如 pHash 提取失败或图片无特征），该反推失效。

同时，heavy 队列本身是内存有界队列（`HEAVY_QUEUE_CAP = 4096`），状态查询若只读队列长度
既看不到饱和丢弃的项，也看不到已经排队但尚未 pop 的项。

## Decision

新增一对请求/响应，按 `(root_id, object_id)` 返回 heavy lane 的点时状态：

```text
Request::ObjectStatus  { root_id: u64, object_id: u64 }   // variant 67, MSG 100
Response::ObjectStatus { status: ObjectHeavyStatus }      // variant 33, MSG 101

ObjectHeavyStatus {
    root_id: u64,
    object_id: u64,
    indexed: bool,             // FileRecord 是否存在（权威字段）
    durable_pending: bool,     // b'h' backlog 行是否存在
    pending_photo: bool,       // live queue 中
    pending_video: bool,       // live queue 中
    in_flight_photo: bool,
    in_flight_video: bool,
    done_photo: bool,          // durable marker
    done_video: bool,          // durable marker
}
```

- `object_id == 0` 在 `validate` 阶段返回 `InvalidId(0)`：0 不是合法身份，否则 typo 会被
  当成“未索引”的合法回答。
- `Request::ObjectStatus` 由 **ingest** 侧处理：durable pending 行与完成标记都位于 writer
  的 state store，只读 mirror 不携带这些数据。

## Semantics

1. `indexed == false` 表示该对象不在索引平面；其余 heavy 标志没有意义。
2. `durable_pending == true` 表示存在 `b'h'` 待办行。它覆盖三种情况：
   - 已写 durable 行但尚未进入内存队列（refill 等待）；
   - 内存队列已满、任务被丢弃但 durable 行保留；
   - 任务正在 in-flight。
   durable 行只有 17 字节（`root_id + object_id`），**不携带 photo/video kind**，
   因此 `pending_photo` / `pending_video` 只能来自 live queue。
3. `done_*` 是 durable 完成标记，**只在成功时写入**。缺失不是失败证据：
   协议 v23 之前的对象没有 marker，调用方必须把“无 pending、无 marker”读作
   `unknown`，而不是“从未分析”。CLI 的 `analysis=unknown` 就是这个语义。
4. 完成顺序是：`done marker put → pending row remove`。崩溃窗口内可能同时存在两者；
   读取方应按“任一 done 为真 ⇒ 至少完成过一次”处理。

## Persistence layout

```text
pending row    17 B  b'h' + root_id(8) + object_id(8)          // 无 kind
done marker    18 B  b'D' + root_id(8) + object_id(8) + kind(1)
                     kind: 0 = photo, 1 = video
```

`b'D'` 是 0x44，小于 backlog 扫描区间 `[b'h'(0x68), b'i'(0x69))`，因此完成标记不会
污染 pending 普查。删除/重扫路径（`apply_removes`）同时清理 pending 行、两个 done marker
以及 live queue 的两个 kind。

## Compatibility

- `PROTOCOL_MINOR` 从 22 bump 到 23；`PROTOCOL_MAJOR` 仍为 0。
- 新 message code 100/101 与新的 enum variant 都追加在末尾；postcard 非自描述，
  旧客户端不会发送它们，新客户端对旧 daemon 收到的是 `Error`（unknown message），
  不影响既有请求族。
- `LogicProbe` 的 `ProtocolContract.h` 与 wire fixtures 同步 pin 住 message code、
  variant 号与 minor 版本。

## Consequences

- `ps object <ROOT_ID> <OBJECT_ID>` 提供单行可 grep 的诊断输出，含 `analysis` 汇总字段
  （`none` / `pending` / `done` / `unknown`）。
- `IndexStatus` 侧仍只有聚合计数；按对象查询不参与收敛判断，也不改变队列调度。
- 查询成本为 O(1)：state store 两次点查 + live queue 单次加锁，不做全队列扫描。

## Alternatives considered

- **只在 `IndexStatus` 增加 done 计数**：无法回答“哪一个对象”，不满足 KI-08。
- **让 pending 行携带 kind**：会改变既有 17 字节 key 形状，需要迁移全部未完成 backlog，
  且旧 daemon 无法读取；收益仅是省一次 live queue 查询，不值得破坏兼容性。
- **通过产物平面反推**：失败/空产物与未处理不可区分，正是本 ADR 要消除的歧义。
