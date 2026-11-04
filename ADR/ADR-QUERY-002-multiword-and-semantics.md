# ADR-QUERY-002: 多词查询布尔语义（对齐 Everything / Listary）

状态：Accepted（空格 AND、`|` OR、`-`/`!` NOT、`"phrase"` 精确短语、
`< >` 正分组均已落地；否定分组与通配符仍为 backlog）
日期：2026-10-28（同日更新：显式语法落地）

## 决策

1. **空格 = AND**：空白分隔的多个 term 按合取匹配，顺序无关；ASCII 与 CJK 同一规则。
2. 单个连续 CJK 词（`季度报告`）仍按连续短语/子串匹配，不退化为字符集合。
3. 连续短语与 proximity **只做加权 boost**，不改变匹配集合。
4. **不做隐式 OR**：多词查询不会退化成“任一 term 命中”。
5. 显式 `|` 才是 OR；沿用 Everything 的优先级 **OR 高于 AND**：
   `a b|c` = `a AND (b OR c)`，`a|b c` = `(a OR b) AND c`。
6. `-term` / `!term` 为排除，`"exact phrase"` 为精确短语（与 Listary 同款）。
7. `< >` 分组与 Everything 一致，用于改写优先级：`<a b>|c` = `(a AND b) OR c`。
   分组可嵌套，深度上限 `MAX_GROUP_DEPTH = 8`。
8. 否定分组（`!<a b>`、`-<a b>`）**显式报 `QuerySyntax`**，不静默返回空：
   “匹配全部再减去子树”需要一个本项目没有的 match-all 通配，静默降级会误导用户。
9. `<` / `>` 只在词首/词尾作为运算符被切开；Windows 文件名不允许这两个字符，
   Linux 上作为字面量搜索会被解析为分组语法（与 Everything 行为一致）。

## 竞品核对（官方文档，2026-10-28 抓取）

**Everything** — https://voidtools.com/en-us/support/everything/search_syntax/

- `space`：官方原文 “AND search terms together”，`abc 123` = `abc AND 123`。
- `|`：官方原文 “OR search terms together”，`abc|123` = `abc OR 123`。
- `!`：NOT，排除紧随其后的 term。
- `< >`：分组；官方原文 “By default, OR is evaluated before AND”，
  `apple banana | orange` = `apple AND (banana OR orange)`。
- `*` / `?`：通配符。

**Listary v7** — https://help.listary.com/advanced-search-syntax

- 官方原文 “Different kinds of conditions are combined with AND”：
  `ext:pdf date:week report` 三者都要满足。
- 同一 `ext:` 的多值 = OR（`ext:pdf;docx` / `ext:pdf ext:docx`）
- 多个 `date:` / `size:` 条件互相收紧（AND 交集）
- **不支持**布尔 OR `|`、通配符 `foo*`、正则、`name:`、`sort:`
  （官方 “Not supported yet” 段落明确列出 Boolean OR (`|`)）。
- `-word` = 排除；`"exact phrase"` = 精确短语；未闭合引号延续到查询结尾
- 路径关键词必须按顺序出现（`windows\ note`），与普通词的条件 AND 叠加。

结论：两家的**默认**多词语义都是 AND；OR 在 Everything 是显式运算符，
在 Listary v7 根本不存在。Listary 官方文档没有为裸词单独写一句“AND”，
但其条件语义是 AND、且没有 OR 运算符，因此不存在默认 OR 的入口。
本项目选择 AND 作为默认，并把 Everything 的显式扩展做成可选语法。

## 我们的实现

- 解析器：`crates/ps-search/src/query_expr.rs`（`parse_query`，`MAX_QUERY_NODES = 64`）。
  - 语法：`and_expr := or_expr (or_expr)*`、`or_expr := unary ('|' unary)*`、
    `unary := NOT unary | '<' and_expr '>' | Term | Phrase`。
  - 未闭合/多余 `<` `>`、空分组、否定分组均为 `QuerySyntax` 错误，
    不再被当作普通字符吞掉（此前 `<a b>|c` 会静默等价于 `a b|c`）。
  - 未闭合引号按 Listary 规则延续到查询结尾；`!!a` 折叠为 `a`；
    词内连字符（`IMG-2024`）不是否定。
  - 非法语法（`a | -b`、悬空 `-`、纯否定、空引号）返回
    `LexicalError::QuerySyntax`，不静默退化成 AND。
- 引擎固定发送 `and_terms: true`（`crates/ps-engine/src/lib.rs` 的
  object/content `LexicalRequest`），因此 operator-free 查询生成隐式全局 `And`。
- tantivy：AST 编译为 `Must` / `Should` / `MustNot`。`Term` 内部 token 在同字段内 AND、
  跨字段 OR，文档级合取由父 `And` 保证；`Phrase` 使用 `PhraseQuery`
  （Name/Path/Body/Section/Ocr，Extension 不参与）。
- memory：`match_node` 逐节点求值，与 tantivy 对齐；Name/Path 上的单个 CJK 词
  使用连续子串/精确词，不做“字符集合”放宽。
- fuzzy fallback：显式 `|` / `-` / `!` / 引号查询不走模糊回退，避免拼写回退复活被排除的词；
  混合 CJK+ASCII 多词查询同样不走模糊回退（`fuzzy_eligible` 只覆盖 ASCII，
  否则回退会丢掉 CJK 条件、把 AND 放宽成 OR）。纯 ASCII 多词仍要求每个词命中。
- 语义 lane：`Engine::semantic_plan`（`SemanticPlan::{Whole,Sets,Blocked}`）决定
  向量通道能补哪些行：
  - `Whole`：单个词、无运算符，整句一次嵌入；BGE 重排 + CLIP 扩召回。
  - `Sets`：多 leaf 布尔树，每个 leaf 单独跑一次 CLIP 文本塔，再按 AST 做
    交集/并集。AND 仍是交集：某行必须被每个 leaf 都召回，不会被放宽成 OR。
    多 leaf 时不走 BGE（实测 OOV 词分数高于 `海边`，无法区分 in-vocab）。
  - `Blocked`：否定、引号短语、非法语法、超过 leaf/depth 上限，完全不扩召回；
    词法结果为空时直接返回空，不让语义 top-K 把 AND 变成 OR、把 `-词` 复活。
  - 显式语法是词法契约：`zzzz|qqqq` 要求两个 operand 至少一个命中，
    纯向量行证明不了任一 operand，仍返回空。普通单词 / 自然语言查询保留语义召回。

## 已知差距（backlog）

| 语法 | Everything | Listary | 本项目 |
|---|---|---|---|
| 空格 AND | 是 | 是 | 是（含 CJK 多词） |
| `\|` OR | 是 | 否 | 是 |
| `-word` / `!word` 排除 | `!` | `-` | 是 |
| `"phrase"` 精确匹配 | 是 | 是 | 是 |
| `< >` 分组 | 是 | 否 | 是（可嵌套；否定分组显式报错） |
| `*` / `?` 通配符 | 是 | 否 | 否（按普通字符处理，backlog） |

## 验证

- `cargo test -p ps-search`：全部通过（含 `multiword_query`、`fuzzy_fallback` 契约）。
- `cargo test -p ps-engine --lib`：682 passed / 0 failed（77.3 s）。
- `cargo clippy -p ps-engine -p ps-search --all-targets --all-features -- -D warnings`：干净。
- `cargo fmt --all -- --check`：通过。
- `strict_and_query_never_widens_with_vector_rows`：真实 BGE 模型下通过，
  覆盖“未知第二词不放大”与“`-holiday` 不被向量 lane 复活”。
- staging CLI 端到端（Release，advanced-analysis，717 object docs / 4061
  content docs，top-k=20；`n=20` 是截断后的返回数，不是总数）：

| 查询 | 返回数 | 语义 |
|---|---:|---|
| `paranormal` | 20 | 单词 |
| `music` | 20 | 单词 |
| `paranormal music` | 2 | 空格 AND，明显收窄 |
| `paranormal\|music` | 20 | 显式 OR，词法命中 |
| `paranormal -music` | 5 | `-` 排除 |
| `zzzz\|qqqq`（修复前） | 20 | 全是纯语义行，无词法证据；已修复 |

- 修复后复核（staging，`--top-k 200`，`--ext srt/jpg/png/txt`）：
  `paranormal activity`=4、`paranormal|activity`=36、`activity music`=1、
  `activity|music`=38、`paranormal activity|music`=4、
  `paranormal activity -music`=4、`"paranormal activity"`=4。
  AND 收窄、OR 扩大、NOT 不复活被排除词，三条语义可区分。
- 延迟基准（staging，717 object / 4064 content docs，20 轮 + 3 warmup，非百万规模）：
  `paranormal activity` p50 9.05 / p95 10.13 / p99 10.81 ms（AND）；
  `activity|music` p50 17.07 / p95 18.53 / p99 18.78 ms（OR）；
  `paranormal|activity` p50 19.15 / p95 21.85 / p99 27.00 ms（OR）。
  OR 的额外 8–10 ms 来自每个 leaf 至多 1 次的词法锚点探测加 embed/vector search。
- 注意：staging 二进制必须重建后才包含显式语法解析。旧 0:37 build 会把
  `paranormal|music` / `paranormal -music` 静默当成普通词查询并返回 0，
  这是假阴性，不是解析器失败。
- 修复后新增真实 BGE 集成断言：`zzzznonexistent|qqqqnonexistent` 在两条
  对象都持有精确查询向量的情况下仍必须返回空；`strict_and_query_never_widens_with_vector_rows` 通过。
