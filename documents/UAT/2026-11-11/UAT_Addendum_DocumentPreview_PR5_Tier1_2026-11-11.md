# UAT 追加验收 — 文档预览 Tier 1（按需重解析）2026-11-11

**性质**：对 `documents/UAT/2026-11-10/UAT_Addendum_DocumentPreview_PR2_2026-11-10.md` 的追加验收记录。
本文件只记录已实测的内容；临时产物位于 `_tmp/`。

**记录时间**：2026-11-11 CST
**源码基线**：`ae7fb8c` + 本轮未提交改动（3 个 Rust 文件）
**索引结构**：未改动。`PARSER_VERSION` 仍为 3，`PROTOCOL_MINOR` 仍为 28，
`PreviewSource::Reparse` 与 `PreviewLocator::{Page,Slide,Section}` 早已在协议中定义。
**结论：不需要重索引，staging 现有索引可直接沿用。**

---

## 1. 本轮实现

| 项 | 行为 |
|---|---|
| `Page(n)` | 仅 PDF、n >= 1；重新打开该单个文件并用与索引完全相同的 `content::extract` 读取第 n 页（`page-N` 段） |
| `Section(label)` | 任意受支持格式，标签精确匹配；返回该标签下的段 |
| `Slide(n)` | **未实现**，直接回落 `BodyPrefix`；真实放映顺序需要 PR-4（`presentation.xml` + rels）并提升 `PARSER_VERSION` → 需重索引，需用户授权后再做 |
| `None` / 普通正文请求 | 完全不触发重解析，行为与 PR-2 完全一致 |
| 失败语义 | 文件不可读/损坏 → 回落 `BodyPrefix`（诚实语义，不谎报页号）；路径或 size/mtime 不匹配 → `Stale` |
| 资源上限 | 单次读取 <= 25 MiB（`DEFAULT_MAX_FILE_BYTES`）、回复 <= 8192 字节、最多 3 段（`MAX_PREVIEW_SEGMENTS`）、UTF-8 安全截断 |

新增共享常量，避免索引与预览的读取上限漂移：

- `content::DEFAULT_MAX_FILE_BYTES = 25 MiB`
- `content::DEFAULT_CHUNK_CHARS = 1_200`
- `impl Default for ContentLimits`，`IndexerConfig::default()` 改为复用它

## 2. 安全/正确性门禁（按顺序）

1. `Slide` / `None` → 不重解析
2. `Page(0)` → 不重解析
3. `path_object_id(path) != object_id` → `Stale`
4. `Page` 请求且扩展名不是 `pdf` → 不重解析（省一次完整解析）
5. 扩展名不受支持 → 不重解析
6. 注册根取不到 → 不重解析
7. 路径不在所属根内（规范化投影 + 分隔符边界）→ `Stale`
8. 磁盘 `metadata` 失败/非文件 → 不重解析；size 或 mtime 漂移 → `Stale`
9. 云占位文件 → 不重解析（`refuse_cloud_path`）
10. `content::extract` 失败 → 不重解析
11. 无匹配段（空页、未知标签）→ 不重解析
12. 预算为 0 → 不重解析

## 3. 测试结果

| 命令 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy -p ps-engine --all-targets -- -D warnings` | 通过，无 warning |
| `cargo test -p ps-engine` | **871 passed / 0 failed**（lib），另有 `content_identity` 1、`dup_plane` 2 集成测试全部通过 |

本轮新增 8 个针对性测试（真实 PDF / Markdown fixture，非 mock）：

| 测试 | 覆盖 |
|---|---|
| `document_preview_reparses_the_requested_pdf_page` | 两页 PDF，`Page(2)` 只返回第 2 页文本，`source=Reparse` |
| `document_preview_reparse_falls_back_when_the_page_does_not_exist` | 不存在的页回落 `BodyPrefix` |
| `document_preview_reparse_falls_back_for_a_non_pdf_page_request` | 非 PDF 的 Page 请求不解析 |
| `document_preview_reparse_reports_stale_when_the_file_moved_on_disk` | 磁盘文件缺失 → `Stale` |
| `document_preview_reparse_reports_stale_when_the_path_is_not_the_object` | path 与 object_id 不一致 → `Stale` |
| `document_preview_reparse_reports_stale_outside_the_owning_root` | 根外路径 → `Stale` |
| `document_preview_reparse_clamps_to_the_byte_budget` | 字节预算截断 + `more_segments` |
| `document_preview_reparse_answers_an_exact_section_label` | Markdown `chapter-2:Second` 精确匹配 |

已有 `document_preview*` 26 个测试全部保持通过，前缀 lane 语义未变。

## 4. 客户端接线现状

- GUI（`apps/ps-gui-native/MainWindow.cpp:7512`）目前只发送 `Page` locator；`Section` 是 daemon 已具备、后续客户端可直接使用的能力。
- C++ 解码（`SearchClient.h:343-349`）已支持 `Reparse`；`Insights.cpp:783-856` 已渲染 locator。
- 因此本轮前端无需改动，也无需重新构建 GUI。

## 5. staging 生效说明（未重启）

- 当前 staging 三进程仍在运行（`personal-indexd` 23152、`personal-queryd` 25636、`personal-searchd` 61768），二进制早于本轮提交，**尚未包含 Tier 1 重解析**。
- 重启 indexd/queryd 才会生效；重启会触发 `z:\OneDrive\` 根 census（约 124,906 文件），属于已知行为。
- 因索引结构未变，重启不需要重索引，长期压测基线索引原样保留。
- 重启需用户确认后再执行。

## 6. 未完成/待授权

| 项 | 状态 |
|---|---|
| `Slide(n)` 真实放映顺序 | 需 PR-4 + `PARSER_VERSION` 升版 + 重索引，等待授权 |
| PR-5 持久化 segment map | 未做；当前 PDF 每次页请求都要一次完整解析（受 25 MiB 上限约束） |
| GUI 发送 `Section` | 未接线；daemon 能力已就绪 |
