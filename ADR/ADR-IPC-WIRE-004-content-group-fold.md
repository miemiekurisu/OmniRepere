# ADR-IPC-WIRE-004 — ContentIdentity 折叠搜索结果与完整组展开（v9 minor bump）

状态：Accepted
日期：2026-09-18
关联：ADR-IPC-WIRE-001（帧布局冻结）；ADR-IPC-WIRE-002/003（additive minor bump 规则）

## Problem

Batch 2F ContentIdentity 可以把跨 root 的相同 BLAKE3 内容聚合成一个 ContentGroup。若搜索
结果仍返回每一个重复文件，首屏会被同一内容占满；但只返回 canonical 文件又会让调用方失去
“还有哪些副本”的二次浏览入口。需要同时满足：

- 默认结果按 ContentIdentity 折叠为一个代表项。
- 首屏可看到有限 duplicate sample，而不是静默隐藏重复内容。
- 调用方无需知道 hidden member 的 root/object coordinates 即可展开完整组。
- wire 变更保持 additive，不破坏既有搜索客户端。

## Decision

`SearchHit` 增加 additive 字段：

```text
duplicates: u16
group_token: Option<[u8; 32]>
duplicate_sample: Vec<GroupSample>
```

含义：

- `duplicates`：代表项之外至少还有多少同内容成员；溢出时为诚实的 capped count。
- `group_token`：ContentIdentity BLAKE3 digest；仅文件且存在 group evidence 时返回。
- `duplicate_sample`：最多 `SEARCH_HIT_DUPLICATE_SAMPLE_MAX = 3` 个副本样本；完整成员仍通过
  ContentGroup endpoint 获取。

新增请求族：

```text
Request::ContentGroup { token: [u8; 32], top_k: usize }
Response::ContentGroupList { generation: u64, token: [u8; 32], hits: Vec<SearchHit> }
```

该 endpoint 只按 token 读取 bounded ContentGroup row，返回 canonical ordered members；token
不存在或并发失效时返回空列表，而不是错误。

兼容性：

- `PROTOCOL_MINOR` 从 8 bump 到 9。
- 新字段和新消息族追加在现有 enum/struct 末尾；帧布局与既有 message codec 不变。
- `SearchHit` 新字段使用 `#[serde(default)]`，新客户端读取旧服务端响应时得到 zero/None/empty。
- 新 message types 使用 `MSG_CONTENT_GROUP = 56`、`MSG_CONTENT_GROUP_LIST = 57`。
- golden wire 测试的 minor 字节同步更新。

## Consequences

- 搜索默认返回折叠后的 ContentIdentity 行，但不会做自动删除或 canonical 落盘。
- CLI 搜索行可显示 `duplicates=N group=<64-hex>` 以及最多三个 sample；完整组使用
  `ps group <token> [top_k]`。
- `Request::Duplicates` 继续作为 object-addressed 兼容入口；新 GUI 优先使用 token-addressed
  ContentGroup endpoint。
