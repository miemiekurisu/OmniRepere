# content-index 冗余成分与检索效果核验

- 日期：2026-12-13 14:06（Asia/Shanghai）
- 审计对象：`E:\Temp\OmniRepere\data\content-index`（运行中的 UAT 实例，只读打开）
- 对照对象：同实例 `data\object-index`
- 代码基线：`7dd1296`
- 性质：**只读审计**。未修改 production code，未重建索引，未触碰 UAT 进程
- 临时工具：`_tmp/ci-audit/`、回归测试 `crates/ps-search/tests/content_segment_cross_field_and.rs`
- 结论级别：可复现的实测 + 代码锚点；体积缩减数字为**估算**，标注为“非重建实测”

---

## 零、结论先行

1. **原分析的“体积成分”基本属实**：content-index 约 78.8% 是 `.idx` posting 数据，name/path 的 2..=8 字符 n-gram 占 posting 的 94.5%、词典项的 93.4%；每个分段文档复制整份文件名/路径，按 gram 计算重复约 41.8 倍。
2. **但原方案 P0（content 平面删除 `name`/`path`/`name_n`/`path_n`）会降低检索效果**，不是“只是省磁盘”。多词查询按**文档级 AND** 编译，分段文档必须自己同时满足所有 token；删掉分段上的文件名字段后，“文件名一个词 + 正文另一个词”的父文件会漏检。已有回归测试直接锁定该行为，本轮重跑通过。
3. **P1（把 2..=8 缩到 2..=4 或 2..=3）同样会降召回**：5–8（或 4–8）字符的文件名/路径子串将没有任何索引路径可命中；除非同时把所有超过新上限的片段改走正则，并把 `RemoveLongFilter` 上限提高（需全量重索引）。
4. **已落地且安全的只有 ngram position 移除**：`meta.json` 中 `name_n`/`path_n` 已是 `record: freq`，这 47 MB 级位置数据已经不存在，不应再重复计算。
5. **RC 前建议不动 schema、不重索引**。唯一可选的低风险改动是“单 token 查询时 content 平面只搜 Body/Ocr/Section”，但它会改变“另有 N 处匹配”的证据计数，且在 Top-K 截断下可能改变返回页组合，需要产品口径确认 + A/B。
6. **发布后的正确方向**：content 去掉 `name_n`/`path_n` 但**保留** `name`/`path` 词字段，用正则补子串（方案 B/C）；或者做父级合取（方案 D）。两者都必须配真实索引 A/B，不能以召回换体积。

| 原分析条目 | 是否属实 | 是否降低检索效果 | 本轮判定 |
|---|---|---|---|
| content-index 体积大，`.idx`/`.term` 为主 | 属实 | — | 实测：860.89 MB，`.idx` 78.8% |
| name/path ngram 占 90%+ | 属实 | — | 实测 content 94.45% posting / 93.42% terms |
| 每分段复制 name/path，重复 41.8× | 属实 | — | 1,287,464 doc、约 3.69 万父文件、平均 34.9 段 |
| P0 删除 content 的 name/path 字段 | 属实但危险 | **会** | 回归测试证明跨字段 AND 丢失 |
| P1 2..=8 → 2..=4 | 属实但危险 | **会** | 5–8 字符子串漏检，需正则兜底 |
| ngram position 冗余 | 已不存在 | — | `.pos` 45.5 MB 是 body 位置，不是 ngram |
| section/source_* 空字段 | 属实 | 不会 | 收益 < 5 MB，不值得动 |
| 正则可等价替代 ngram | 部分属实 | 召回可等价，排序有差 | 150 片段 0 mismatch；长 token 与评分需补 |
| 父级合取可根治重复 | 属实 | 设计上不降 | 需重写 Top-K/评分，不适合 RC |

---

## 一、核验方法与快照漂移

### 1.1 实测命令

```powershell
# 文件成分
Get-ChildItem E:\Temp\OmniRepere\data\content-index -File |
  Group-Object Extension |
  ForEach-Object { "$($_.Name) $($_.Count) $((($_.Group|Measure-Object Length -Sum).Sum/1MB))" }

# 字段 term/posting（参数为 segment 序号）
cargo run --release --bin fieldstats --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index" 0
cargo run --release --bin fieldstats --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\object-index" 1

# ngram 与正则的命中集合对照（150 个真实片段）
cargo run --release --bin equiv --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index"

# ≥64 字节长 token 盘点
cargo run --release --bin longtok --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index"

# 跨字段 AND 回归
cargo test -p ps-search --test content_segment_cross_field_and --release
```

### 1.2 漂移说明

索引在核验期间**仍在写入并合并**。同一时段观察到：

- content 文档数：1,286,525 → 1,286,895 → 1,287,464（本轮工具读到的 max_doc 合计）
- content segment：meta 中 46 个，reader 看到 42 个（merge 在途）
- object 文档：max_doc 合计 65,767，live 45,058（约 2.07 万待合并删除文档）

因此本文比例均为“同一时段近似快照”，波动 < 0.5%。体积缩减目标是估算，**不是**重建后的实测值。

---

## 二、当前索引快照

### 2.1 content-index 文件成分

总计 **860.89 MB / 296 个文件 / 42 个 live segment**。

| 扩展名 | 文件数 | 大小 | 占比 | 说明 |
|---|---:|---:|---:|---|
| `.idx` | 42 | 677.92 MB | 78.75% | posting list |
| `.term` | 42 | 84.87 MB | 9.86% | 每 segment 独立词典（FST） |
| `.pos` | 42 | 45.50 MB | 5.29% | **body/OCR/section 的位置数据**，phrase/snippet 用 |
| `.store` | 42 | 37.86 MB | 4.40% | 压缩存储字段（section/ocr/name/path 展示） |
| `.fieldnorm` | 42 | 14.74 MB | 1.71% | 字段长度归一化 |
| 其他（`.fast`/`.del`/meta/lock） | 剩余 | < 0.05 MB | — | 元数据 |

对照 object-index：**140.82 MB / 105 文件**，其中 `.idx` 86.40 MB、`.term` 46.30 MB、`.store` 6.42 MB、`.pos` 0.94 MB、`.fieldnorm` 0.76 MB。

> 注意：object-index 当前约 31% 文档处于 deleted 待 merge 状态（45,058 live / 65,767 max），140.82 MB 中含可回收空间；merge 完成后会明显缩小。此项与 schema 优化无关，属正常回收。

### 2.2 一个容易误判的点

`meta.json` 的 schema 显示：

```json
{"name":"name_n","indexing":{"record":"freq","fieldnorms":true,"tokenizer":"ps_ngram"}}
{"name":"path_n","indexing":{"record":"freq","fieldnorms":true,"tokenizer":"ps_ngram"}}
```

即 ngram 位置数据**已经移除**（早期 `WithFreqsAndPositions` 的问题已修）。`.pos` 的 45.50 MB 属于 body/ocr/section 的位置数据，用于短语与 snippet，**不能**当作 ngram 冗余删除。

---

## 三、成分统计：钱花在哪里

### 3.1 最大 content segment 的字段实测

segment 0：82,091 个文档（单段即占全索引约 6.4%）。

| 字段 | 唯一 term | posting | 耗时 |
|---|---:|---:|---:|
| `name` | 11,168 | 463,512 | 12 ms |
| `name_n` | 642,195 | 15,391,464 | 508 ms |
| `path` | 12,951 | 1,273,763 | 15 ms |
| `path_n` | 883,399 | 52,843,898 | 682 ms |
| `extension` | 13 | 82,091 | 0 ms |
| `body` | 39,583 | 1,883,742 | 30 ms |
| `section` | 20 | 100 | 0 ms |
| `ocr` | 28,586 | 150,130 | 19 ms |
| `source_ocr` | 1 | 40,502 | 0 ms |
| `source_asr` | 0 | 0 | 0 ms |
| `source_image_semantic` | 1 | 38,300 | 0 ms |
| `path_raw` | 15,122 | 82,091 | 46 ms |
| **合计** | **1,633,039** | **72,249,593** | — |

- ngram posting 占比：68,235,362 / 72,249,593 = **94.45%**
- ngram term 占比：1,525,594 / 1,633,039 = **93.42%**

### 3.2 object-index 抽样

segment 1：18,172 个文档。

| 字段 | 唯一 term | posting |
|---|---:|---:|
| `name` | 11,414 | 79,834 |
| `name_n` | 646,982 | 2,605,193 |
| `path` | 12,913 | 263,291 |
| `path_n` | 862,235 | 10,891,428 |
| `extension` | 12 | 18,172 |
| `source_ocr` | 1 | 5,004 |
| `source_image_semantic` | 1 | 18,156 |
| `path_raw` | 18,172 | 18,172 |

- ngram posting 占比：13,496,621 / 13,899,250 = **97.10%**
- ngram term 占比：1,509,217 / 1,551,730 = **97.26%**

### 3.3 分段复制放大

- content 文档：**约 1,287,464**；父文件：**约 36,850**（核验期统计）
- 平均 **34.9 段/文件**；p50 = 3，p90 = 25，p99 = 1201，max = 4096（`MAX_SEGMENTS_PER_FILE`）
- 分段高度集中：474 个“>1000 段”的文件贡献约 55% 文档；再加 460 个 “201–1000 段”的文件，共约 2.5% 文件贡献约 80% 文档。头部是 `.srt` 字幕与下载站 `.html`
- 全部 2..=8 gram 计数约 **12.78 亿**；每父文件只保留一份约 **3,056 万**；重复倍数约 **41.8×**

按 posting 估算，content 的 `.idx + .term` 约 762.8 MB，其中约 **719 MB** 归因于 name/path ngram；object 的 `.idx + .term` 约 132.7 MB，其中约 **129 MB** 归因于 ngram。合计约 **848 MB / 1,001.7 MB ≈ 85%** 的词法索引空间用于 name/path 的 ngram 展开。

> 这 848 MB 的“唯一信息”其实很小：按 41.8× 摊薄，posting 量级只相当于约 20 MB。但注意词典是**每 segment 一份**，不能简单按 41.8 除；真正的冗余主要在 posting。

### 3.4 冗余判定

| 成分 | 体量（估算） | 业务作用 | 能否直接删 |
|---|---:|---|---|
| `name_n`/`path_n` 分段复制 | ~848 MB（含 object） | 文件名/路径子串、跨字段 AND、文件夹名命中 | **不能**，需替代实现 |
| `extension` 分段复制 | < 1 MB | `txt report` 这类“扩展名 + 正文”AND | 不能，收益可忽略 |
| `section` 空值 | < 1 MB | 标题/章节证据 | 无意义 |
| `source_ocr/asr/semantic` | < 1 MB | 平面互斥、计数口径 | 不能 |
| `body` 位置数据 `.pos` | 45.5 MB | phrase、snippet、预览 | 不能 |
| `.store` | 37.9 MB | 名称/路径/OCR/section 展示 | 不能 |
| 每 segment 独立词典 `.term` | 84.9 MB | tantivy 结构决定 | 只能靠 merge 减少段数 |
| 待 merge 删除文档（object） | ~31% | — | 等 merge 自动回收 |

**结论：content-index 已经没有“纯冗余、删了不掉能力”的大头。** 剩下的 94% 是 name/path 的 ngram 展开，它是“用空间换子串与跨字段能力”的结构性成本，只能换实现，不能直接删。
---

## 四、为什么“直接删除 content 的 name/path 字段”会掉召回

### 4.1 查询编译链路

- `crates/ps-engine/src/lib.rs:7618`：content 平面 `and_terms: true`、`search_fields: None`
- `crates/ps-engine/src/lib.rs:7590`：object 平面同样 `and_terms: true`
- `crates/ps-search/src/tantivy_backend.rs:1334`（`compile_term`）：单 token 在同字段内展开为 name/path/body 的 OR；多 token 在 `root_query_expr` 中编译为 `QueryExpr::And`，子项 `Occur::Must`
- 因此：**每个 token 必须在同一个文档（同一个 object doc 或同一个 segment doc）内同时满足**

`and_terms` 的实际语义是“同一文档内 AND”，不是“同一父文件内 AND”。

### 4.2 反例（回归测试）

文件 `annualsummary.txt`：

- 段 0 body：`Q3 numbers only`
- 段 1 body：`the report covers Q3`
- 查询：`annual report`

当前行为：

1. token `annual` 只能通过 `name_n` 的 6-gram 命中（`name` 词字段里是整词 `annualsummary`）
2. token `report` 命中段 1 的 body
3. 段 1 复制了父文件的 `name`/`name_n`，所以两个 token 都落在**段 1 这一个文档**里 → 文档级 AND 成功 → 父文件命中

删除 content 的 name/path（或其 ngram）后：

1. object 平面：`annual` 命中 name，但 `report` 不在 name/path → AND 失败
2. content 段 1：`report` 命中 body，但 `annual` 不在 body → AND 失败
3. 两个平面各自都凑不齐 → **父文件整体漏检**

这不是理论推演：`crates/ps-search/tests/content_segment_cross_field_and.rs` 就是为此写的锁。本轮重跑：

```text
running 1 test
test content_segment_name_ngram_is_required_for_cross_field_and ... ok
test result: ok. 1 passed
```

测试文件头部的注释明确写着：它是阻止“one n-gram copy per parent”和“remove content name_n/path_n”在没有父级合取重设计时上线的反例。

### 4.3 影响面

无法用静态统计精确算出“有多少父文件依赖跨字段 AND”，因为依赖的是**查询**而不是索引。但结构上，以下常见查询都会触发：

- 文件名一个词 + 正文另一个词（最常见）
- 文件名一个词 + OCR 一个词（截图/扫描件）
- 文件夹名一个词 + 正文一个词
- 路径片段 + 扩展名
- 5–8 字符的文件名片段（依赖 ngram，见第五节）

这属于桌面搜索的核心用法，不能用“大多数查询是单词”来抵消。必须用真实查询集 A/B 判定。

### 4.4 关键区分：删“字段”与删“ngram 字段”是两件事

| 变体 | 改动 | 跨字段 AND | 结论 |
|---|---|---|---|
| P0-A（原方案） | content 删除 `name`/`path`/`name_n`/`path_n` | 丢失 | **不可接受** |
| P0-B | content 只删 `name_n`/`path_n`，保留 `name`/`path` 词字段，子串改正则 | 保留（同一 segment 的词字段仍在） | 可行，需 A/B |
| P1 | 2..=8 → 2..=4 | 保留但 5–8 字符子串漏检 | 需正则兜底 |

**P0-A 与 P0-B 的召回结论完全不同。** 原分析把两者混在一起，是本轮最需要纠正的地方。

---

## 五、缩减 ngram 范围（2..=8 → 2..=4 / 2..=3）的风险

当前 `crates/ps-search/src/memory_backend.rs:46/52`：

```rust
pub const MIN_NGRAM: usize = 2;
pub const MAX_NGRAM: usize = 8;
```

查询侧：

- `single_cjk_substring_query`（`tantivy_backend.rs:942`）只处理**单个非 ASCII 字符**
- `long_substring_query`（`tantivy_backend.rs:963`）只处理**长度 > MAX_NGRAM** 的 token

如果把 `MAX_NGRAM` 改成 4：

- 5–8 字符的查询片段（例如 `kuomcau`、`annual`、`照片集` 以外的 5+ 片段）既不在 ngram 覆盖范围，也不满足 `> MAX_NGRAM` 的正则兜底（除非把阈值改成 `> 4`）
- 如果只改常量、不改 `long_substring_query` 的条件，**直接漏检**
- 如果同时把阈值改成 `> 4`，则 5 字符以上全部走正则，等价性回到第六节的结论；但仍然要处理 `RemoveLongFilter(64)` 与排序问题

另外，2 字符 CJK 的文件名子串目前**只靠 ngram**：`ps_simple` 把整个 CJK run 当一个 token，1 字符有正则兜底，2 字符没有。缩到 `MIN_NGRAM = 3` 会直接砍掉 2 字中文文件名搜索，这在本项目的中文场景里不可接受。

结论：P1 不能作为“只改一个常量”的优化；它必然连带查询编译与 tokenizer 过滤器改动，并需要全量重索引。

---

## 六、正则替代：等价性与代价（本轮实测）

前提：只删除 `name_n`/`path_n`，**保留** `name`/`path` 词字段；子串查询改为对词字段做 `.*needle.*` 正则。

### 6.1 命中集合等价性

- 定向对照：`ab`、`img`、`2016`、`annual`、`report`、`季度报告`、`照片`、`kuomcau`、`pdf`、`docx` 等，除单汉字（本来就走正则）外，命中数 delta **全部为 0**
- 随机真实片段：**150 个，0 mismatch**（本轮重跑，条件：真实 name/path 片段、长度 3–8、字节长度 < 64）
- 对照口径：`term(name) OR term(name_n)` vs `regex(name)`，在 content-index 全库 count

这说明：在长 token 被过滤之前，正则对词字段的匹配集合与 ngram 一致。原因很直接——`ps_simple` 的 token 是完整 alphanumeric run / CJK run，`.*needle.*` 能覆盖其中的任意子串。

### 6.2 长 token：必须同时提高 RemoveLongFilter

`crates/ps-search/src/tantivy_backend.rs:339`：

```rust
TextAnalyzer::builder(SimpleTokenizer::default())
    .filter(RemoveLongFilter::limit(64))
    .filter(FoldFilter)
    .build()
```

`ps_body` 也在第 484 行使用 `RemoveLongFilter::limit(64)`。

本轮 `longtok` 实测：

```text
docs=1287464 long_docs=4912 long_parents=912 max_component_bytes=162
```

- 912 个父文件（约 2.5%）含 ≥64 字节的连续 alphanumeric 组件，最长 162 字节
- 这些组件当前**被词字段丢弃**，但仍被 ngram 覆盖（gram 本身 ≤8 字符）
- 一旦改成正则，这些文件的子串查询会漏；必须把 limit 提高到 ≥1024 字节并全量重索引，同时评估词典增长（很小）与查询正则扫描成本

这也是“随机 150 片段 0 mismatch”的前提：工具刻意排除了 ≥64B 组件。包含长组件时，实测 80 个片段中 4 个 mismatch。

### 6.3 延迟

在真实索引上做单字段 count（毫秒，热/冷不定，取区间）：

| 字段 | ngram term | 正则 |
|---|---|---|
| content `name` | 0–25 | 20–55 |
| content `path` | 1–23 | 31–64 |
| object `name` | 0–5 | 18–23 |
| object `path` | 1–3 | 23–35 |

- 方案 B（两平面都改正则）：最坏约 **+80–150 ms/查询**
- 方案 C（只改 content，object 保留 ngram）：约 **+30–60 ms/查询**

对启动器类搜索，这段延迟是可感知的；必须与“省 800 MB”一起评估，不能只看磁盘。

### 6.4 排序：命中集合等价 ≠ 排序等价

- `RegexQuery` 对命中文档给常量分；ngram 的 term 频次分消失
- `crates/ps-engine/src/rerank.rs` 目前只有 **CJK 连续子串**信号（`cjk_substrings`），没有 ASCII 词中间子串信号
- 因此 `nnu`（`annualsummary` 的中间片段）这类查询：命中文件不变，但“谁排第一”可能变
- 若采用正则方案，需要补一个 ASCII 词中间子串 rerank 信号，并用真实查询集验证 Top-10

### 6.5 其他语义差异

- ngram 覆盖的是**整串**（含分隔符）的连续 gram；正则只覆盖单个 token。跨分隔符的连续片段（如 `ual-sum`）在 ngram 可命中，正则会拆成两个 token 的 AND。多数查询不受影响，但短语类查询的 precision 会变
- ngram 已经在索引侧做 `fold`（大小写/全半角/重音/繁简）；`ps_simple` 也加了 `FoldFilter`，所以正则可以保持折叠等价
- 正则模式由 token 拼成，目前 token 只含 alphanumeric，不会有元字符注入问题；但新增“任意片段正则”路径时必须保持这个不变量，并加 fuzz

---

## 七、方案对比

当前词法索引合计：**content 860.89 MB + object 140.82 MB = 1,001.71 MB**。
以下体积为按 posting/term 占比推算的**估算值（非重建实测）**。

| 方案 | 改动 | 估算体积 | 召回 | 延迟 | 重索引 | RC 适用 |
|---|---|---:|---|---|---|---|
| **A** 现状 | 不动 schema | 1,001.7 MB | 不变 | 不变 | 否 | ✅ |
| **A+** 单 token 收紧 | content 单 token 只搜 Body/Ocr/Section | 1,001.7 MB | 文件集合在未截断时不变；证据计数变化 | 略降 | 否 | 需产品确认 |
| **B** 两平面去 ngram + 正则 | 删 `name_n`/`path_n`，正则补子串，limit→1024 | **150–200 MB** | 可等价（需过滤器+rerank） | +80–150 ms | 是 | ❌ 发布后 |
| **C** 仅 content 去 ngram + 正则 | object 保留 ngram | **280–340 MB** | 可等价 | +30–60 ms | 是 | ❌ 发布后 |
| **D** 父级合取 | 各平面按 token 求父候选再交集；content 去复制 | **280–340 MB** | 设计上不降 | 需实测，可能优于 C | 是 | ❌ 发布后 |
| **E** 调 chunk/段上限 | 调大 `DEFAULT_CHUNK_CHARS` 或降 `MAX_SEGMENTS_PER_FILE` | 视参数 | 改变预览/分段语义 | 可能改善 | 是 | ❌ 单独 A/B |

### 7.1 体积估算依据

- content 去 ngram 后：`.idx` 677.92 × 5.55% ≈ 37.6 MB；`.term` 84.87 × 6.58% ≈ 5.6 MB；`.pos` 45.5 + `.store` 37.9 + `.fieldnorm` 14.7 ≈ 141 MB
- object 去 ngram 后：`.idx` 86.40 × 2.9% ≈ 2.5 MB；`.term` 46.30 × 2.74% ≈ 1.3 MB；其余 8.1 MB ≈ 11.9 MB
- B ≈ 153 MB；C/D ≈ 141 + 140.8 ≈ 282 MB
- 磁盘大小与 posting 数不是严格线性，merge 粒度也会影响，因此给出区间

### 7.2 为什么 D 是“正确方向”但不适合 RC

D 不依赖“同一文档内凑齐 token”，而是：

1. 每个 token 分别在 object 平面和 content 平面求出父候选
2. 在父级做交集
3. 再按父级评分与 Top-K 截断

这能真正去掉 41.8× 的分段复制，同时不改变“文件名 + 正文”的语义。但它需要重写：

- 跨平面候选合并（当前是平面各自 Top-K 后融合）
- 父级评分（当前 rerank 依赖 segment 级 evidence）
- Top-K 截断语义（父级候选可能很大，必须有界）
- 取消/超时/预算路径

这属于搜索引擎内核改造，不是 RC 期的小修。
---

## 八、建议

### 8.1 RC 前（不改变检索能力）

1. **不执行原 P0**：content 的 `name`/`path`/`name_n`/`path_n` 一个都不删。
2. **不执行 P1**：不改 `MIN_NGRAM`/`MAX_NGRAM`。
3. 保留当前 860.89 MB；如果磁盘告急，优先靠 object-index merge 回收（约 31% deleted）与临时文件清理，而不是动 schema。
4. 可选 A+：单 token 查询时 content 平面限制为 `Body/Ocr/Section`。
   - 好处：减少“另有 N 处匹配”的重复证据，降低单 token 查询的 content 平面开销
   - 风险：证据计数口径变化；Top-K 截断时返回页组合可能变化
   - 必须：产品确认 UI 口径 + 真实查询集 A/B；不要直接上线
5. 把本报告第七节的 B/C/D 列为发布后专项，不混入 RC 分支。

### 8.2 发布后的推荐顺序

1. **先做 D 的设计评审**：父级合取是唯一能同时保住召回、去掉 41.8× 复制的方向。
2. 如果 D 的工期不可接受，再做 C：只改 content，object 保留 ngram，正则兜底。它保住 object 的名字/路径子串速度，content 只承担正文与跨字段 AND。
3. B（两平面都去 ngram）最后考虑：体积最小，但查询延迟与排序风险最大。
4. 无论哪条路线，`RemoveLongFilter` 都必须先提到 ≥1024，并补 ASCII 词中间子串 rerank。
5. E（chunk/段上限）单独评估，它改变的是预览与分段语义，不是纯索引优化。

### 8.3 A/B 验收门槛

查询集（真实索引、人工标注父文件）：

| 类别 | 组数 | 说明 |
|---|---:|---|
| 单汉字 | 30 | 猫/狗/鞋 等，验证 content 平面收紧不影响 |
| 2 汉字 | 30 | 前后/照片/报告，验证 ngram 下限 |
| 3–4 汉字 | 30 | 短词与文件名片段 |
| 5–8 字符 ASCII 子串 | 30 | 词中间片段（nnu、kuomcau） |
| 9+ 字符长片段 | 20 | `long_substring_query` 路径 |
| 跨字段 AND | 40 | 文件名 + 正文/OCR/文件夹名 |
| 扩展名 + 正文 | 20 | `txt report` |
| 路径/文件夹名 | 20 | 目录命中与文件夹图标 |
| 大小写/全半角/繁简/重音 | 20 | fold 等价 |
| ≥64B 长组件文件名 | 10 | 长 token 回归 |

指标门槛：

- 父文件集合 Recall@20：不得低于基线（允许 0 下降；若必须放宽，需逐条人工判定）
- Top-10：位置变化逐条审查，不接受系统性下降
- 单次查询 P95：新增延迟 ≤ 50 ms（方案 C）；方案 B 需单独评审
- 索引体积：达到方案目标区间
- 索引时间/CPU/磁盘写入：不得因新方案显著恶化
- 内存：mmap/page cache 压力不得上升
- 崩溃/取消/重启：恢复路径必须覆盖

> 原则：**不能用召回换体积**。体积收益再大，只要 Recall 下降，就不能进入默认配置。

---

## 九、复现与限制

### 9.1 复现

```powershell
# 1) 体积成分
Get-ChildItem E:\Temp\OmniRepere\data\content-index -File |
  Group-Object Extension |
  ForEach-Object { "{0} {1} {2:N2} MB" -f $_.Name,$_.Count,(($_.Group|Measure-Object Length -Sum).Sum/1MB) }

# 2) 字段占比
cargo run --release --bin fieldstats --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index" 0

# 3) 正则等价性
cargo run --release --bin equiv --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index"

# 4) 长 token
cargo run --release --bin longtok --manifest-path _tmp\ci-audit\Cargo.toml -- "E:\Temp\OmniRepere\data\content-index"

# 5) 跨字段 AND 回归
cargo test -p ps-search --test content_segment_cross_field_and --release
```

### 9.2 限制

- 索引仍在写入/合并，所有数字为同一时段快照；重建后的体积会不同。
- 体积缩减为按 posting/term 占比推算，**未做真实重建**。
- 延迟为单字段 count 测量，不是端到端查询 P95；冷缓存、并发查询、Top-K 截断都会放大。
- 等价性测试覆盖 3–8 字符片段与定向 2 字符片段；9+ 与 ≥64B 的结论来自代码路径与长 token 盘点，需在方案实现后补完整回归。
- 未测试父级合取方案（D）的实现成本与 Top-K 语义，需单独设计评审。
- 本轮未改动任何 production code，未提交 `_tmp/ci-audit`。

---

## 十、最终判定

**这份分析对“体积成分”的判断是对的，对“删除后不影响检索”的判断是错的。**

- 可以安全保留现状；RC 不需要为 content-index 体积做 schema 变更。
- 若必须缩小，正确路径是“保留词字段 + 正则/父级合取”，而不是“删字段”。
- 任何方案上线前，必须用真实索引跑第八节的 A/B；先保召回，再谈体积。