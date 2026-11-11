# UAT 追加验收 — `ps doc-preview` 测量命令与预览延迟实测 2026-11-11

**性质**：对 `UAT_Addendum_DocumentPreview_PR5_Tier1_2026-11-11.md` 的追加验收记录。
本文件只记录已实测内容；临时产物位于 `_tmp/`。

**记录时间**：2026-11-11 CST（19:49）
**源码基线**：`80e0f7e` + 本轮 `apps/ps-cli/src/main.rs`（未改动引擎、未改动协议、未改动索引结构）
**被测量实例**：当前 staging 常驻进程（`OmniRepere` 109000 / `personal-indexd` 124728 /
`personal-queryd` 118804 / `personal-searchd` 104300），generation `44490`，
object docs `140436` / content docs `1289208`。**测量期间未重启、未停止任何进程。**
**索引结构**：未改动。`PARSER_VERSION` 3、`PROTOCOL_MINOR` 未变，
因此**不需要重索引**，压测基线索引继续沿用。

---

## 1. 本轮实现（仅 `apps/ps-cli/src/main.rs`）

方案 §7 要求量化 `preview_text_p95` / `pdf_page_ready_p95`，此前只能靠 GUI 手点，
没有可复现的 CLI 探针。新增：

```text
ps <config> doc-preview <PATH> [--max-chars N] [--locator none|page:N|slide:N|section:TEXT]
                               [--rounds N] [--warmup N]
```

| 项 | 行为 |
|---|---|
| 身份解析 | 先发 `Request::Search`（`top_k = 200`，查询词取自 basename 去扩展名）拿到该行的 `SearchHit`，再用 `object_id` / `indexed_size` / `indexed_mtime_ms` 构造预览请求 |
| 路径权威性 | 路径只用于**定位行**，不作为权威；身份始终是 `object_id` + size/mtime 快照，与 GUI 完全一致，因此不会出现“预览另一个同名文件” |
| `root_id` | 固定 `0`，由 daemon 从 object 解析所属根（与 GUI 请求一致，搜索线上不带 root id） |
| 匹配优先级 | 分隔符归一后的**精确相等**优先；仅在没有精确行时才做 ASCII 大小写折叠兜底，避免大小写不同的两行被静默互换 |
| 预算 | `--max-chars` 限定 `1..=MAX_PREVIEW_CHARS(8192)`；`--rounds`/`--warmup` 限定 `<=10000` 且 `rounds >= 1` |
| 输出 | 一行摘要（`p50/p95/p99`、`status`、`source`、段数、`more`）+ 每段 `[locator] N bytes "snippet"`，snippet 截断到 160 字符 |

延迟口径：`Instant::now()` 包住 **IPC 请求 + daemon 响应** 的一次往返，
warmup 轮不计入统计；百分位使用与既有 `percentile_ms` 相同的最近秩算法。

## 2. 测试结果

| 命令 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy -p ps-cli --all-targets --all-features -- -D warnings` | 通过，无 warning |
| `cargo test -p ps-cli` | **37 passed / 0 failed** |
| `cargo build -p ps-cli --release` | 通过（唯一 warning 为 MSVC linker 的“正在创建库 ps.lib”，既有噪声） |

本轮新增 8 个单元测试，全部为纯逻辑（不 mock 传输层；传输路径由下面第 3 节真实进程实测覆盖）：

| 测试 | 覆盖 |
|---|---|
| `parse_preview_locator_accepts_every_wire_form_and_rejects_bad_ones` | `none`/空白/大小写、`page:1`、`slide:2`、`section:中文`、0 索引、负数、非数字、空值、未知 kind、`MAX_PREVIEW_SECTION_LEN` 与 +1 |
| `preview_lookup_query_keeps_the_stem_and_leading_dot_names` | 反斜杠/斜杠、中文、`.gitignore` 保留前导点、多点、无扩展名、尾分隔符、纯分隔符、空串 |
| `preview_paths_normalize_separators_and_trim_trailing_ones` | 分隔符归一、尾分隔符裁剪、大小写折叠、前缀不误判、空路径不匹配 |
| `find_preview_hit_prefers_exact_then_case_folded` | 精确优先于折叠、分隔符无关、折叠兜底、空路径、空列表 |
| `format_preview_locator_spells_each_variant` | `body` / `page-N` / `slide-N` / `section:X` |
| `format_doc_preview_renders_percentiles_and_clips_the_snippet` | p50/p95/p99、status/source、段计数、`more`、495 字节段被截断到 160 字符、换行被压平 |
| `format_doc_preview_handles_missing_samples_and_source` | 0 样本、`source=None`、非 Ok 状态、单行输出 |
| `doc_preview_command_parses_defaults_and_overrides` | clap 默认值与全部 flag |

## 3. 真实进程实测

Release 二进制 `_tmp/target/release/ps.exe`，配置 `_tmp/staging/OmniRepere/Release/config.toml`，
连接上文 live daemon（未重启，索引仍在服务查询）。

| 目标 | locator | rounds/warmup | p50 | p95 | p99 | source | 段 |
|---|---|---|---|---|---|---|---|
| `group_reports.txt`（Z:\OneDrive\文档\大地\...\协方差分析_WOE，8180 B） | none | 20/3 | **4.299 ms** | **10.686 ms** | **14.964 ms** | BodyPrefix | 1 |
| `女士品茶.pdf`（Z:\OneDrive\文档\书籍） | none | 10/2 | **3.008 ms** | **3.318 ms** | **3.318 ms** | BodyPrefix | 1 |
| `女士品茶.pdf` | `page:3` | 10/2 | **846.661 ms** | **1119.919 ms** | **1119.919 ms** | Reparse | 1（1266 B） |
| `第二次验收合格报告.docx` | none | 10/2 | **3.587 ms** | **4.422 ms** | **4.422 ms** | BodyPrefix | 1（963 B） |
| `第二次验收合格报告.docx` | `section:验收` | 3/1 | 50.003 ms | 74.066 ms | 74.066 ms | BodyPrefix | 1 |
| `女士品茶.pdf` | none，`--max-chars 64` | 3/0 | 4.834 ms | 4.898 ms | 4.898 ms | BodyPrefix | 1（64 B） |
| `Z:\does\not\exist.txt` | none | 1/0 | — | — | — | 拒绝 | `error: no indexed row matches ...` |

### 结论

1. **正文预览（Tier 1 的主要路径）已经是 3–11 ms 级别**，远低于方案 §7 的
   `preview_text_p95` 目标，GUI 侧再加渲染开销也仍在“瞬时”区间。
   `BodyPrefix` 走 TextStore，不重新解析文件，因此与文件体积基本无关。
2. **PDF 单页重解析 p95 ≈ 1.12 s**（144 页书籍，需要重新打开并解析整份 PDF）。
   这验证了 PR-5 方案中“段→字节区间映射”（避免整份重解析）的必要性；
   当前数值可作为 PR-5.2 的 before 基线。
3. `section:` 定位在 DOCX 上未命中标签时诚实回落 `BodyPrefix`（50–74 ms），
   没有谎报段名；`Page` 请求也遵守“非 PDF/越界不重解析”的门禁。
4. 大小写/分隔符无关的路径匹配与 `object_id` 身份守卫在真实 daemon 上工作正常：
   7 次调用全部命中正确 object（`#844bbce050d104d`、`#a9538bfd508f63f1`、`#7fb93be350641205`）。

## 4. 已知边界与后续

- `--locator slide:N` 当前由引擎回落 `BodyPrefix`（PR-4 未实现，需要 `presentation.xml` 真顺序 + `PARSER_VERSION` 提升 → 需重索引，未获授权前不做）。
- `section:` 是精确标签匹配，不做模糊匹配；未命中时回落，不报错。
- 探针本身不做并发压测；并发下的查询抢占由 `ps-bench` 负责。
- 本命令不写索引、不写任何状态，可随时重复执行。

---

## 5. 追加实现（2026-11-11 20:15，提交 `fd905cf` + `51aa923`）

对照第 3 节的实测暴露出两个真实缺陷，本轮分别修复：

### 5.1 `fd905cf` — 标点词干导致探针 `n=0`

实测：`doc-preview "…\三化子项目-XX项目进展模板.pptx"` 返回 `n=0`，
而 `search 三化子项目` 能命中。原因是 `doc-preview` 把 basename 去扩展名后
（`三化子项目-XX项目进展模板`）整串当作一个查询词，查询语法把 `-` / `--`
当作特殊 token，索引里不存在那样的整串词。

修复（`apps/ps-cli/src/main.rs`）：

| 项 | 内容 |
|---|---|
| `MAX_PREVIEW_LOOKUP_TOKENS` | 8——诊断探针不得把病态文件名变成无界查询 |
| `preview_lookup_tokens` | 按非字母数字切分（CJK 视为字母数字），去重，截断到 8 |
| `preview_lookup_queries` | 有序阶梯：原始词干 → token 空格连接（AND 语义）→ 最长单 token |
| `resolve_preview_hit` | 依次尝试，首个**路径精确匹配**的 hit 胜出；失败时报告全部尝试过的 query |

身份判定不变：仍然只认 `object_id` + size/mtime，路径只用于定位行，
因此多级回退不会把预览指到另一个同名文件。

### 5.2 `51aa923` — PDF 单页重解析选段质量

实测 `知识图谱深度调研报告.pdf --locator page:2`：返回 3 段，全是页脚样板
（“请仔细阅读在本报告尾部的重要声明” / `2` / “建投研究院”），`more=33`，
正文没有进入预算。旧实现按匹配出现顺序取前 N 段，页脚天然排在正文前面。

修复（`crates/ps-engine/src/lib.rs`）：

| 项 | 内容 |
|---|---|
| `select_preview_segments(segments, matches, cap)` | 按 `trim()` 后字符数降序选段，同长保持原序；截断到 `cap`；再按原序还原阅读顺序 |
| 边界 | `cap=0` 或空 `matches` 返回空；越界索引按 0 长度处理，不 panic |
| `omitted` | `matches.len() - segments.len() + truncated_segments`，全用饱和运算，`u32::try_from` 溢出退化为 `u32::MAX` |

代价是 O(n log n) 排序（n = 单页匹配段数，已受既有上限约束），
相对 PDF 重新解析本身的开销可忽略。

### 5.3 质量门

| 门 | 结果 |
|---|---|
| `cargo fmt --all` + `--check` | 通过 |
| `cargo test -p ps-cli` | **39 passed**（+2：token 切分/截断、query 阶梯） |
| `cargo test -p ps-engine --lib preview` | **65 passed**（+2：按长度选段且还原顺序、`cap`/并列确定性） |
| `cargo clippy -p ps-cli -p ps-engine --all-targets --all-features -- -D warnings` | clean |
| `cargo build --release -p ps-cli` | 通过 |

## 6. 追加实测（同一 live daemon，未重启，generation 44490）

### 6.1 变更 A 修复验证（只需替换 `ps.exe`，daemon 不用动）

| 目标 | locator | 结果 |
|---|---|---|
| `三化子项目-XX项目进展模板.pptx` | `slide:1` | **n=1，416.098 ms，Reparse，1 段** → `"三化项目 落地成果展示 2019年10月"`（此前 `n=0`） |
| `…\商务合同\合同--续保模型.docx` | none | **n=1，14.642 ms，BodyPrefix** → 正文首段“合同编号：…中国大地保险续保数据模型研发项目…”（此前 `n=0`） |

注：早先一次 `合同--续保模型.docx` 失败是**路径写错**（实际文件在 `商务合同\` 子目录，
`工作汇报\` 下不存在），不是探针缺陷；试过 `工作汇报` 的那条路径给出
`error: no indexed row matches …`，这是正确行为。

### 6.2 正文预览批量采样（10 rounds / 2 warmup，BodyPrefix）

| 文件 | p50 | p95 |
|---|---|---|
| `知识图谱深度调研报告.pdf` | 3.039 ms | 3.735 ms |
| `反舞弊模型建模报告.pdf` | 2.950 ms | 3.405 ms |
| `中金研究A股业绩报告透露的十大信息.pdf` | 2.956 ms | 3.489 ms |
| `监管投诉模型EDA及模型效果报告.pdf` | 2.981 ms | 4.292 ms |

四种独立 PDF 的正文预览都落在 3–4 ms，复现了第 3 节的结论。

### 6.3 PDF 单页重解析（3 rounds，冷启动）

| 目标 | p50 | p95 | 备注 |
|---|---|---|---|
| `知识图谱深度调研报告.pdf` `page:2` | 102.492 ms | 579.044 ms | 旧选段策略：3 段全是页脚样板 → 5.2 的直接动机 |
| 同上 `page:10` | 109.347 ms | 134.244 ms | `more=8` |
| 同上 `page:30` / `page:60` | — | — | 页不存在或为空，诚实回落 BodyPrefix |

### 6.4 daemon 侧验证（20:27–21:05，三次重启）

`ps-engine` 的改动必须重启 daemon 才生效。每次重启前先确认
`pending=0 heavy=0`（索引已收敛），因此重启只是重新打开索引，**没有触发任何重扫描**；
重启后 `object_docs=140436 content_docs=1289208` 立即恢复，只有 `census_settled`
由 false 再走一次普查。重启前后资源快照均写入 `_tmp/e2e-measure/staging-watch.csv`
（标记 `restart-pre` / `restart-round2-pre` / `restart-round3-pre`）。

同时观察到：关闭 `OmniRepere` 后 3 个 daemon 在 3–4 秒内自动退出，
符合“前端关闭后台跟随关闭”的产品要求。

**第二次重启后（只按段长排序）**：`page:2` 从“3 段页脚样板”变成
“3 段目录点引导线”（122 字符全为 `.`），仍未命中正文 → 说明单纯按长度排序不够。

**第三次重启后（按有效字符数 + 跨页重复降权，提交 `209f967`）**：

| 目标 | 结果 |
|---|---|
| `知识图谱深度调研报告.pdf` `page:2` | **`一、知识图谱概述` / `（二）图谱分类与技术应用` / `（一）行业发展趋势`**，p50 117.3 ms / p95 538.1 ms，`more=33` |
| 同上 `page:10` | 3 段真实正文（249 / 360 / 590 字节），p50 108.7 ms / p95 164.4 ms，`more=8` |
| `合同--续保模型.docx`（body） | p50 2.94 ms / p95 3.31 ms，BodyPrefix，无回归 |

### 6.5 第三处修复：跨页重复文本降权（提交 `209f967`）

`page:2` 的页脚 `请仔细阅读在本报告尾部的重要声明` 含 17 个汉字，比目录行“字母更多”，
因此按有效字符数排序仍会把它排在第一。这类文本的特征是**在多页重复出现**，
可以机械识别，不需要硬编码词表：

| 项 | 内容 |
|---|---|
| `repeated_section_texts(sections, segments)` | 逐段统计 trim 后精确文本出现的**不同 section 数**；`>= REPEATED_SECTION_TEXT_MIN(3)` 视为页面装饰 |
| 排序键 | `(是否重复, 有效字符数, trim 后字符数, 原序)` 降序 → 重复文本永远排在唯一内容之后，同分保持原序 |
| 上界 | `MAX_REPEATED_TEXT_TRACKED = 262_144` 个不同文本；超出后不再登记，只影响降权覆盖率，不影响正确性 |
| 代价 | 一次 O(n) 扫描 + HashMap，n = 全书分段数，本次重解析本身已经是整份文档解析，相对开销可忽略 |
| 新增测试 | `repeated_section_texts_finds_furniture_and_ignores_body`、`repeated_section_texts_needs_distinct_sections_and_is_bounded`、`select_preview_segments_demotes_repeated_furniture` |

质量门：`cargo test -p ps-engine --lib` **907 passed**、`cargo clippy -p ps-engine --all-targets
--all-features -- -D warnings` clean、`cargo fmt --all -- --check` 通过。

## 7. 变更边界声明

- 未改动 `PARSER_VERSION`、`PROTOCOL_MINOR`、索引结构、数据库 schema。
- **不需要重索引**，压测基线索引（generation 44490 / 44490）继续沿用。
- `documents/UAT/2026-11-11/UAT_Addendum_DocPreviewProbe_2026-11-11.md` 为过程记录，
  临时产物仍全部位于 `_tmp/`。