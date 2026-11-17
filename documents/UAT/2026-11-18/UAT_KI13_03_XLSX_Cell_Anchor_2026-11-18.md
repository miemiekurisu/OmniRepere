# UAT — KI-2026-11-13-03 XLSX 段落定位到单元格坐标（2026-11-18）

## 结论

XLSX 有序车道（`extract_xlsx_sections`）的 section 标签由 `sheet-N` 改为
`SheetN!<cell>`：`N` 仍是 manifest（播放顺序）里的 1-based sheet 序号，
`<cell>` 是该 sheet 里**第一个真正写入正文文本的单元格**的 `r` 坐标。
空 sheet、chartsheet 槽位、以及所有单元格都没有 `r` 的文件回退到 `SheetN!A1`。

索引 schema、content 文本、wire 协议均未改变；改变的是 section 标签的取值。

## 改动

| 文件 | 内容 |
|---|---|
| `crates/ps-engine/src/office.rs` | `scan_sheet_cells` 读取 `<c r="...">`，`emit_cell` 返回是否真的写入文本，`record_first_cell` 记录首个有文本的坐标；新增 `is_cell_address` / `cell_address` / `is_xlsx_section_label` |
| `crates/ps-engine/src/lib.rs` | 预览重解析闸门不再用 `starts_with("sheet-")`，改用 `office::is_xlsx_section_label`（同时接受新式与旧式标签） |
| `crates/ps-engine/src/content.rs` | 注释同步；XLSX 车道断言改为 `SheetN!A1` |

## 锚点语义（逐行审计要点）

- 只有**真的产出文本**的单元格才能成为锚点：布尔值（`t="b"`）、错误值（`t="e"`）、
  越界或不可解析的 shared index、以及字符预算已经耗尽而什么都没写入的单元格都返回
  `false`，不会把读者送到一个空位置。
- `r` 属性先于单元格正文读取，因此 part 在单元格中途被截断时，已读到的坐标仍然有效。
- `r` 会被原样复制进 UI 展示的标签，所以必须先校验：1–3 个大写列字母 + 1–7 位数字 +
  行号在 `1..=1_048_576`；不符合的值视为"没有坐标"，绝不把原文写进标签。
- 纯分隔符（预算刚好用尽时留下的空格）不算文本，不会产生锚点。
- `first_cell` 只记录一次（`is_none` 才写），后续单元格不会覆盖。

## 兼容与索引影响

- **旧索引兼容**：旧行里的 `sheet-N` 仍被 `is_xlsx_section_label` 识别为 XLSX 车道，
  闸门行为不变。
- **旧标签不再能重新解析出定位**：重解析时按新标签匹配 `SheetN!<cell>`，旧 `sheet-N`
  找不到匹配会回退到正文前缀（`PreviewSource::BodyPrefix`），与"section 不存在"的既有
  降级路径一致。
- **不需要全库重索引**：section 只是 content 文档的展示/定位投影。要对已索引的 XLSX
  拿到新标签，按对象 `reanalyze` 重新抽取即可，索引 schema 未变。
- **设计决策变更**：`documents/UAT/2026-11-11/UAT_Addendum_PR5_Evaluation_2026-11-11.md`
  §56 曾主张 section 保持 `sheet-N` 稳定、坐标放证据字段，理由是"每个命中都不同的
  section 会破坏 Section 精确匹配语义"。本轮改用 `SheetN!<cell>`：每个 sheet 只取
  **首个有文本的单元格**作为锚点，对同一文件是稳定的（与命中位置无关），因此不引入
  "同一 sheet 多个 section" 的问题。

## 测试

新增（`office.rs`）：

- `xlsx_section_names_the_first_text_bearing_cell` — 前导布尔单元格被跳过，锚点为 `Sheet1!B42`。
- `xlsx_section_skips_a_cell_that_contributes_no_text` — 越界 shared index 不作锚点，锚点为 `Sheet1!C1`。
- `xlsx_invalid_cell_reference_falls_back_to_a1_without_echoing_raw_attributes` —
  `b42` / `A0` / `A1048577` / `A1 extra` / `AAAA1` 全部回退 `Sheet1!A1`，且不泄漏原文。
- `xlsx_cells_without_a_reference_anchor_at_a1` — 无 `r` 属性回退 A1。
- `cell_address_accepts_the_full_excel_grid_and_nothing_else` — 边界：
  `A1`、`B42`、`ZZ1`、`AAA1048576` 接受；`""`、`A`、`1`、`A0`、`A1048577`、`AAAA1`、
  `XFE1x`、`a1`、`A 1`、`A1\n` 拒绝。
- `xlsx_section_label_predicate_accepts_current_and_legacy_forms` — 旧式 `sheet-1`/`sheet-12`
  与新式 `Sheet1!A1`/`Sheet12!B42` 接受；`Sheet1!b42`、`Sheet1!A0`、`Sheet!A1`、
  `Sheet01!A1`、`Sheet1A1`、`Sheet1!A1x`、`sheet`、`slide-1`、`""` 拒绝。

更新：`xlsx_sheet_cells_follow_manifest_order_and_keep_numeric_cells`、
`xlsx_sheet_numbering_follows_manifest_not_member_names`、
`xlsx_chartsheet_keeps_its_slot_without_text`、`content::xlsx_*` 三例、
`document_preview_reparses_the_requested_sheet_in_manifest_order`、
`document_preview_reparse_falls_back_when_the_sheet_does_not_exist`。
`write_xlsx_fixture` 的单元格现在带 `r="A1"`，测试走真实坐标路径。

执行结果：

```
cargo fmt --all -- --check                     通过
cargo test -p ps-engine --lib                  1144 passed; 0 failed
cargo test -p ps-engine --lib xlsx             36 passed
cargo test -p ps-engine --lib document_preview_reparse  17 passed
cargo clippy --workspace --all-targets --all-features -- -D warnings   通过
```

## 未验证项（诚实声明）

- 覆盖率未重跑：上一次全仓 lcov 为 91.66%，本次未达到 AGENTS.md §5 的 100%。
  新增分支（`is_cell_address` 的每一位数字、`cell_address` 的无 `r`/非法 `r`、
  `record_first_cell` 的已记录路径）已有用例，但 `is_cell_address` 的
  `saturating_mul` 溢出路径与 `len == 11` 等边界没有单独用例。
- staging 二进制尚未重建，尚未在活索引上做 `reanalyze` 验证。
