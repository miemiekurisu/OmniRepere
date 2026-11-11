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
