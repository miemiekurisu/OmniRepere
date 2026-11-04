# ADR-IPC-WIRE-005 — SearchPageFound 返回受界排名总数（v21 minor bump）

状态：Accepted
日期：2026-10-28
关联：ADR-IPC-WIRE-001（帧布局冻结）；ADR-IPC-WIRE-003（additive trailing 字段规则）

## Problem

GUI 的延迟加载需要向用户显示“共 N 个结果”，并在滚动到底时判断是否还有更多。
此前 `Response::SearchPageFound` 只携带 `generation`、`hits`、`next_cursor`，
客户端只能把“已拿到的条数”当作总数，或者自己持续翻页直到 `next_cursor = None`。

前者会低估总数；后者在结果很多时产生不必要的 IPC 与排序开销，也无法在首屏
立即给出准确的计数。

## Decision

在 `SearchPageFound` 末尾追加 `total: u64`：

```text
generation: u64
hits: Vec<SearchHit>
next_cursor: Option<u64>
evidence: Vec<Option<MatchEvidence>>
total: u64          // v21 additive trailing field
```

语义定义：

- `total` 是当前 generation 下、在本次答案的**融合窗口**内实际排名的条数。

  融合窗口 `W = fold_fetch_k(page_size) = page_size * fold_fetch_multiplier`，
  上限为引擎硬上限 `MAX_TOP_K`。它不是全库命中数的精确统计值；超出 `W` 的部分
  不参与排名，也不会计入。
- 分页从同一份 `W` 深度的排名切片，因此 `total` 对同一 generation 稳定，
  且与 `next_cursor` 一致：`cursor + hits.len() < total` 等价于 `next_cursor = Some`。
- **首屏流式批次与分页必须同源。** 流式路径按 `fold_fetch_k(top_k)` 融合，分页
  也必须用同一个 `W` 重算，而不能在 `MAX_TOP_K` 上另算一份排名：RRF 名次和 ANN
  召回窗口都与深度相关，换深度就等于换了一份顺序。此前分页在 `MAX_TOP_K` 上重算，
  导致 GUI 把 `page(cursor=0)` 折进首屏时“新增 0 行”，表现为下滑一次没有加载。
- 空页（cursor 落在末尾或越界前的终止页）仍返回真实 `total`，不返回 0。

兼容性：

- `PROTOCOL_MINOR` 从 20 bump 到 21。
- 字段追加在 payload 末尾，旧客户端按前缀解码后忽略 trailing bytes。
- 新客户端读取旧服务端时 `total` 缺省为 0；调用方必须把 0 视为“未知”，
  回退到 `next_cursor` 驱动的行为，不能显示“共 0 个结果”。
- 本仓库 GUI 与 CLI 必须同步升级；staging 不允许混用旧 GUI 二进制。
- golden wire 测试的 minor 字节同步更新。

## Consequences

- GUI 首屏即可显示后端总数，并用 `next_cursor` 判断是否继续加载。
- 后端不需要额外计数查询；`total` 来自已计算的 bounded ranking 长度。
- 任何把 `total` 解释为“全库精确命中数”的 UI 文案都属于错误用法；
  文案应使用“共 N+ 个结果（最多显示融合窗口内排名）”，或只在 N 小于窗口时声称完整。
- 滚动深度上限等于融合窗口（默认 `page_size * fold_fetch_multiplier`，例如页大小 50、
  乘数 4 时上限 200 条）。这是有意的资源界：更深的浏览需要提高乘数或页大小，而不是
  让分页在另一份更深的排名上重算。

## Verification

- `ps-engine` 分页单元测试断言：5 条结果、页大小 2 时每页 `total == 5`。
- 终止页断言 `total` 仍等于真实排名条数。
- `search_page_first_page_is_the_streamed_ranking`：语料宽于融合窗口时，
  `page(cursor=0)` 的 id 序列与 `stream` 终态批次完全一致，且 `total == fold_fetch_k(page_size)`。
- `ps-ipc` golden wire 测试覆盖 minor=21 与新 trailing 字段。
