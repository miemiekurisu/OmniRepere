# ADR-IPC-WIRE-006 — SearchPageOptions：分页检索携带显式 options（v22 minor bump）

状态：Accepted
日期：2026-10-29
关联：ADR-IPC-WIRE-001（帧布局冻结）；ADR-IPC-WIRE-003（additive trailing 字段规则）；
ADR-IPC-WIRE-005（SearchPageFound.total）

## Problem

GUI 的设置项 `gui.search_semantic` 允许用户关闭语义融合，以降低后台模型与查询开销。
首屏流式搜索走 `StreamSearchFilteredOptions`，options 会被引擎采纳；但滚动续页走
`Request::SearchPage`，该变体只有 `query/top_k/filters/cursor`，引擎固定使用
`SearchOptions::default()`（fuzzy=true, semantic=true）。

结果是：用户关掉语义后，第一页关闭、第二页又重新打开——同一列表内排序口径不一致，
而且深层翻页会意外触发向量检索，违背“语义开销可控”的产品目标。

## Decision

新增独立的请求变体 `Request::SearchPageOptions`，而不是给 v21 `SearchPage` 追加字段：

```text
Request::SearchPageOptions {
    query: String,
    top_k: usize,
    filters: Vec<SearchFilter>,
    cursor: u64,
    options: SearchOptions,   // fuzzy / semantic
}
```

- 帧头 message type 新增 `MSG_SEARCH_PAGE_OPTIONS = 99`。
- 响应仍复用 `Response::SearchPageFound`（`MSG_SEARCH_PAGE_FOUND = 55`），
  其字段形状不变。
- 引擎新增 `search_page_with_options`；页面切分、cursor 深度、`total` 计算与
  `search_page` 完全一致，只有排序配方不同。
- 保留 `Request::SearchPage` 原样：旧客户端继续得到历史默认行为，不因升级后端而失效。
- 不在现有变体尾部追加字段：postcard 是非自描述格式，追加必填字段会让旧客户端
  的短 payload 在解码时直接 EOF 失败，无法做到双向兼容。

## Compatibility

- `PROTOCOL_MINOR` 从 21 bump 到 22；`PROTOCOL_MAJOR` 仍为 0。
- 帧头布局不变，minor 不参与拒绝逻辑（仅 major 校验）。
- 旧客户端（minor 21）仍可连接新服务端并使用 `SearchPage`。
- 新客户端读取旧服务端时会收到 `MSG_ERROR`（未知 message type），GUI 必须把
  “续页失败”降级为“当前页为终点”，而不是清空已有结果。

## Consequences

- 分页与首屏使用同一 `fuzzy/semantic` 口径，语义关闭时深层翻页不再触发向量检索。
- 新增一个变体，variant 索引 66，只影响新客户端与服务端。
- 任何未来给分页增加字段，都应沿用“新变体 + 新 message type”的方式。

## Verification

- `ps-ipc` golden wire 常量新增 `MSG_SEARCH_PAGE_OPTIONS=99`、
  `REQUEST_VARIANT_SearchPageOptions=66`、`PROTOCOL_MINOR=22`。
- `ps-engine` 单元测试断言：`semantic=false` 时 `SearchPageOptions` 不产生语义 lane 调用，
  且分页窗口与 `total` 与默认路径一致。
- GUI LogicProbe 读取同一份常量夹具，协议漂移会直接失败。
