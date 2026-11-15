# UAT 附录 — 旧 OLE 文档不再请求正文预览（2026-11-15）

范围：`apps/ps-gui-native/insights/Insights.cpp`、`apps/ps-gui-native/tests/LogicProbe.cpp`。
纯 GUI 改动，`crates/` 未变，索引结构与数据格式未变，不需要重新索引。

## 1. 问题

`DocumentBodyLabel` 把 `.doc/.ppt/.xls` 与 `.docx/.pptx/.xlsx` 一并当作可解析文档：

```text
if (extension == L"doc" || extension == L"docx") { ... }
```

但 `crates/ps-engine/src/office.rs` 的 `OFFICE_FORMATS` 只注册了 `docx/pptx/xlsx`。
旧 OLE 容器走到 `crates/ps-engine/src/content.rs` 的兜底分支，被 `String::from_utf8_lossy`
当作纯文本读取，既不是真实正文，也会把二进制噪声当成片段。方案文档第 40 行明确要求
旧 OLE 为 object-only，只提供“系统打开/系统预览”，不暗示已建立内容索引。

## 2. 修复

- `DocumentBodyLabel` 仅保留 `pdf/docx/pptx/xlsx/epub/htm/html/txt/md/log/srt`；
- `.doc/.ppt/.xls` 返回 `nullptr`，因此 `KindWantsDocumentPreview` 为 false，不再发起正文预览请求；
- 证据片段保留通用标签“正文”，不会被装扮成“Word 文档正文”或“电子表格内容”；
- 扩展名仍由 `FileExtension` 统一小写化，`.DOC/.PPT/.XLS` 与混合大小写行为一致；
- 目录名以 `.doc` 结尾时仍按目录处理，不请求正文。

## 3. 验证

| 项目 | 结果 |
| --- | --- |
| `OmniRepere.exe --logic-probe --case all` | `LOGICPROBE_RESULT case=all passed=42372 failed=0`，exit 0 |
| `tools/gui-verify/Unit.ps1`（RowReconcile） | `ROW_RECONCILE passed=18181 capacity=1697`，exit 0 |
| `cargo test -p ps-exec idle_gate --release` | 4 passed，0 failed |

新增/更新的探针断言：

- `docpreview.wants_body:a.docx|a.pptx|a.xlsx|...`（正文族仍请求）；
- `docpreview.legacy_ole_wants_nothing:a.doc|a.ppt|a.xls|a.DOC|a.PPT|a.XLS`（六个大小写拼写）；
- `docevidence.legacy_doc_keeps_plain_label`、`docevidence.legacy_xls_keeps_plain_label`；
- 既有 `docpreview.uppercase_extension_wants_body`、`docpreview.folder_named_like_a_document_wants_nothing`、
  `docpreview.dot_directory_is_not_a_document` 保持不变并通过。

## 4. 制品

```text
_tmp/build/gui/olefix/Release/bin/OmniRepere.exe
```

独立 tag 构建，未覆盖 staging 当前制品；staging `data/` 与索引未触碰。

## 5. 残留说明

- 旧 OLE 文件在快速预览中显示“这个项目没有可显示的预览内容。”，符合 object-only 语义；
- 系统打开/系统预览动作沿用既有 Shell 路径，不在本轮新增；
- 协议层 `index_generation` / `request_generation` 仍为 P0 待办，未在本轮改动。
