# UAT — 解析失败（parse-failures）定性分析

- 日期：2026-11-18（CST）
- 仓库 HEAD：`f648150`
- 被测制品：`_tmp/staging/OmniRepere/Release`（Release，staging 实例，PID 见下）
- 实例 PID：`personal-indexd 9852` / `personal-queryd 95800` / `personal-searchd 109696`
- 数据来源：`ps.exe <config> parse-failures`（只读分页，KI-2026-11-18-01 交付的新接口）
- 索引 generation：`object=45379 content=44811`
- 索引终态：`object_docs=141156 / content_docs=1292980 / pending=0 / heavy=0 / census_settled=true`
- 原始枚举（未提交）：`_tmp/uat/parsefail/2026-11-18/{root9-p1,root9-p2,root10}.txt`

## 1. 结论摘要

1. 持久化解析失败行共 **319** 条，全部 `class=permanent`，`stale=false`、`present=true`
   （文件仍在、解析器版本已是最新 `parser_ver=3`），因此它们不会被退避窗口重新排入，
   属于**长期不可解析集合**，不是"暂时没轮到"。
2. 其中 **120 条（37.6%）文件体积 > 25 MiB**，命中 `content.rs` 的 25 MiB 单次读取上限。
   它们的失败原因是**前缀截断后仍交给容器解析器**，而不是文件本身损坏；当前被分类为
   `Permanent`，**语义失真**（应为 `Config`，见 §4）。
3. 7 条 0 字节 `.docx`（正常应为损坏 ZIP）分类为 `Permanent` 是**正确**的。
4. 1 条来自 `_tmp/uat/scanprobe` 的故意损坏探针，分类正确。
5. 剩余 192 条（192 = 172 pdf + 16 xlsx + 4 docx，均在 25 MiB 内）为真实的损坏/不支持内容，
   `Permanent` 正确。
6. 另发现一处**语义不一致**：`reanalyze` 对"重扫成功但正文抽取仍失败"回答 `done`
   （§5），会让用户误以为该文件已修复。

## 2. 数据来源与方法

`parse-failures` 按 `(root_id, object_id)` 升序分页返回，单页上限 256，游标 17 字节。
枚举过程：

```
ps.exe <cfg> parse-failures                 # 第 1 页
ps.exe <cfg> parse-failures --cursor <c>    # 后续页
```

得到：`root9-p1.txt`（256 行）、`root9-p2.txt`（62 行，cursor=`15154350840032778536`）、
`root10.txt`（1 行）。合计 319 行，与 `ps.exe index-status` 的 `parse_failures=319` 一致。

文件体积由 `System.IO.FileInfo` 对 `path=` 字段直接 stat（只读元数据，不打开内容）。
`missing_or_err=0`，即 319 个路径当前全部存在。

## 3. 分布

### 3.1 按 root

| root | 路径 | 条数 |
|---|---|---|
| #9 | `z:\OneDrive\` | 318 |
| #10 | `_tmp\uat\scanprobe`（故意损坏探针） | 1 |

### 3.2 按扩展名

| 扩展名 | 条数 |
|---|---|
| `.pdf` | 275 |
| `.xlsx` | 17 |
| `.pptx` | 16 |
| `.docx` | 11 |

### 3.3 按文件体积

| 区间 | 条数 | 说明 |
|---|---|---|
| 0 字节 | 7 | 全部 `.docx` |
| 0 < size ≤ 25 MiB | 192 | 172 pdf / 16 xlsx / 4 docx |
| > 25 MiB | **120** | 103 pdf / 16 pptx / 1 xlsx |

> 注：`DEFAULT_MAX_FILE_BYTES = 25 * 1024 * 1024 = 26,214,400 B`，判定按字节数严格比较。

### 3.4 按尝试次数

| attempts | 条数 |
|---|---|
| 1 | 1（scanprobe 探针） |
| 3 | 300 |
| 4 | 18 |

`attempts` 相同说明重扫次数一致；`retry_after_ms` 全部落在 7 天窗口
（`parse_fail_backoff_ms(Permanent|Config, n) = 7 * 86_400_000`）。

## 4. 核心缺陷：120 条超大容器被误判为 `Permanent`

### 4.1 代码事实（逐行核对）

- `crates/ps-engine/src/content.rs:42`
  `DEFAULT_MAX_FILE_BYTES = 25 * 1024 * 1024`。
- `content.rs:134` `extract()`：
  - `:141` 以 `take(max_file_bytes + 1)` 读取，`:143-145` 判定 `truncated`；
  - `:146-148` **截断**后把字节继续交给解析器：
    - `:160` `extract_pdf_text(&bytes, budget)`
    - `:165` `extract_epub(&bytes, budget)`
    - `:172` `extract_office_sections(&bytes, &lowered, budget)`
  - 即"截断"只置 `Extracted.truncated` 标志，不改变失败语义。
- `crates/ps-engine/src/pdf.rs:82-97`：`budget == 0` 才返回 `PdfError::Limit`（`:84`），
  否则 `looks_like_pdf` 通过（前缀确有 `%PDF`）→ `Document::load_mem_with_options(strict: true)`
  因尾部 xref/trailer 缺失失败 → `PdfError::Parse(_)`（`:97`）。
- `crates/ps-engine/src/content.rs:91-109` `classify_extract_error`：
  `PdfError::Parse(_) => Permanent`（`:96`），`PdfError::Limit => Config`（`:97`，
  **只在 `budget == 0` 时可达**）。Office 同理：`OfficeError::Corrupt(_) => Permanent`（`:98`）。
- `crates/ps-engine/src/indexer.rs:4014-4066`：失败路径只按错误分类写
  `ParseFailRecord`，**没有在分类前比较 `plan.size` 与 `max_file_bytes`**。
- 因此 25 MiB 以上的 PDF（xref 在尾部）与 ZIP 家族（中央目录在尾部）必然落到
  `Permanent`，退避 7 天，用户侧表现为"文件在、正文搜不到、诊断说永久损坏"。

### 4.2 独立证据

- 既有实验（KI-2026-11-16-02）：`pypdf 6.10.2` 对 Lua 书前 25 MiB + 1 B 报
  `PdfReadError: Cannot find Root object in pdf`；完整文件解析成功（424 页）。
- 本次枚举中体积最大的样本仍是那两个已知 PDF
  （`C++ Primer Plus（第6版）…超清.pdf`、`《自己动手实现Lua…》.pdf`）。
- 反向校验：`.pptx` 16 条全部 > 25 MiB（16/16），`.pdf` 103/275、`.xlsx` 1/17 超限，
  与"ZIP/尾部目录被截断"的机制一致。

### 4.3 影响判定

- 不是数据损坏，不是用户文件问题，**是本地读取上限导致的解析失败**。
- 后果 1：`class` 字段失真，人工诊断与后续自动化（重试策略、UI 过滤）都会误判。
- 后果 2：正文检索对这批文件不可达（文件名/路径/元数据检索仍可用）。
- 后果 3：与 KI-2026-11-16-02 的"预览侧降级"叠加后，用户看到
  `ExtractSkipped`（"因索引限制或解析失败未能提取正文"），文案正确，但**数据库里的
  `class` 仍是 `permanent`**，两者不自洽。

### 4.4 修复候选（尚未修改 production code，等决策）

| 方案 | 做法 | 风险 | 是否需要重索引 |
|---|---|---|---|
| A（最小） | `extract()` 在 `truncated` 且解析失败时把容器错误重映射为"超限"错误，`classify` 归 `Config` | 只改分类字段；`Config` 与 `Permanent` 退避同为 7 天，**不会引发重解析风暴** | 否 |
| B | 在 `indexer.rs:4031` 分类前先看 `plan.size > max_file_bytes` 判定 `Config` | 同上，但二次 stat 可能与 plan 不一致 | 否 |
| C | 索引侧双段读取（前缀 + 尾部预算 / ZIP 中央目录优先） | 真正能索引这批文件，但需重新核算 `extract_budget_bytes`、预览墙钟预算 | 若提升 `PARSER_VERSION` 则需重索引 |

AGENTS.md 要求：无论选哪个，都必须先逐行审计，再补单测覆盖
`25 MiB − 1 / 25 MiB / 25 MiB + 1` × `pdf / office / epub` 三类容器。

## 5. `reanalyze` 语义不一致（未修改，记录）

`crates/ps-engine/src/lib.rs:10272` `execute_reanalyze`：

- `:10296` 只判断 `indexer.force_rescan(file_path)` 的 `Result`；
- `force_rescan` 内部会走 `extract()`，抽取失败时写回 `ParseFailRecord` 并降级为
  metadata-only，但**返回 `Ok`**；
- 因此 `:10309` 返回 `ReanalyzeOutcome::Done`，即使正文抽取仍然失败。

实测：对 root 10 的 `corrupt-probe.pdf` 发起 reanalyze 得到 `state=done`，
随后 `parse-failures` 仍返回该行（`attempts` 增加）。用户视角是"点了重新分析，说完成了，
但文件还是搜不到正文"。

修复方向（待决策）：`Done` 应区分"重扫完成且正文可用"与"重扫完成但抽取仍失败"，
后者应回 `Failed(REANALYZE_ERR_EXTRACT_FAILED)` 或新增 `Partial` 语义；同时需要
`resolve_reanalyze_target` 与 `force_rescan` 返回抽取结果，涉及签名变更。

## 6. 与既有 KI 的关系

- `KI-2026-11-16-02`：25 MiB 上限导致正文为空 + 预览无降级提示 —— **预览侧已修复**
  （`PreviewStatus::ExtractSkipped`，wire minor 34）；本报告的 §4 是同一根因在
  **解析失败分类侧**的遗留面，尚未修复。
- `KI-2026-11-18-01`：只读 `reanalyze` 状态 + 分页 `parse-failures` —— 本轮枚举所依赖的
  接口，已交付（HEAD `f648150`）。

## 7. 复现命令

```powershell
${ps} = '_tmp\staging\OmniRepere\Release\ps.exe'
${cfg} = '_tmp\staging\OmniRepere\Release\config.toml'
& ${ps} ${cfg} index-status
& ${ps} ${cfg} parse-failures
& ${ps} ${cfg} parse-failures --cursor <next>
```

## 8. 待决策项

1. 是否按 §4.4 方案 A 修正 120 条的分类（不改索引结构、不需重索引）。
2. 是否按 §5 修正 `reanalyze` 的成功语义（涉及函数签名，需单测）。
3. 方案 C（双段读取）是否进入本 RC，还是保持 vNext。
