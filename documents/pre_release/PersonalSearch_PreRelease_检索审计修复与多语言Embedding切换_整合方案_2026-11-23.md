# PersonalSearch Pre-Release：检索审计修复 + 多语言 Embedding 切换（整合方案）

**日期**：2026-11-23
**状态**：当前 **pre-release**。本文是**整合版**，取代并替换以下三份（已删除）：
`…中文检索审计与轻量级归一化方案…`、`…非CJK检索_Embedding_CPU评估_高亮与相似提示方案…`、`…下个版本_多语言语义Embedding_选型与迁移方案…`。全部问题与方案**在本 pre-release 内解决**。

**界限（务必先读）**：
- 原稿是只读审计；**2026-11-23 复核后，A/B 部分实现项已落地**（仓库 HEAD `aedb990` 起），本文已按代码证据更正。
- 代码结论均带 `crates/...:line` 证据；**CPU 为本机实测**（Python-onnxruntime 代理，见 B.3，权威数字仍以项目自有 `ps-model` bench 为准）；**质量为 HuggingFace 官方卡字面数字**（2026-11-22 抓取），非本会话实测。
- 唯一权威设计仍是原设计文档；模型切换决策见 `ADR/ADR-MODEL-006-multilingual-e5-small.md`。
- **复核更正**：原 F-M1 判断（"长 CJK 只能整词精确"）**不成立**，两后端均已支持任意长度子串；详见 A4。
- **设计标尺**（唯一权威文档）：本地优先、**CPU-only baseline 完全可用**（§7340）；语义向量是 lexical 之外的**补充召回平面**，任何阶段不得成为唯一召回（§7731、ADR-MODEL-001 §3C-1）；模型须"现成、可商用、CPU 可运行"（§5532）、与 **GPL-3.0 兼容**。

---

## 执行摘要（所有工作项）

| ID | 主题 | 严重性 | 处置 | 优先级 |
|---|---|---|---|---|
| **EMB** | 文本语义换多语言模型（bge-small-zh 是中文单语，结构上不能多语） | 🔴 | **✅ 已落地**：`multilingual-e5-small` 384 维、`query:`/`passage:`（`c67c439`，ADR-MODEL-006） | P0 |
| F-O2 / F-N1 | 无归一化层：繁简 / 全半角 / 拉丁变音符 | 🟡 | **✅ 已落地**：`ps-text::fold` + `FoldFilter`（`a653f95`） | P0 |
| F-A1 | 命中高亮靠 GUI 客户端近似，CJK 不准 | 🟡 | **✅ 已落地**：IPC v40 `highlight_spans`（`4309d18`） | P1 |
| F-B1 | 无行内自动"相似版本"计数 | 🟡 | **✅ 已落地**：`SearchHit.similar`（IPC v40） | P1 |
| E4 | `VECTOR_MIN_SIMILARITY` 口径不一（0.55/0.60） | 🟡 | **✅ 已统一为 0.60**（`41f265e`）；e5 重标仍待 E2E | P1 |
| F-M1 | Name/Path 的 CJK 子串 >8 字只能整词精确 | 🟡 | **复核更正：原判断有误**，两后端均支持任意长度子串（见 A4） | — |
| F-S1/F-S3 | 单汉字精度数据仅 `猫`/`狗` 硬编码 | 🟡 | **✅ 已外置 + 判定集**（`aedb990`） | P2 |
| F-N2 | 无英文词干 | 🟡 | 延后（单独 ADR + eval） | P2 |
| F-O1 | `cjk_bigram_spans` O(n²) position 扫描 | 🟢 | **✅ 已改 `.enumerate()`** | P3 |
| F-M2 | 无中文分词（逐词 IDF） | 🔴架构 | **明确不做**（非轻量，A4） | — |
| F-S2 / 测试缺口 | 繁简/全半角/假名·谚文/emoji/长CJK 无测试 | 🟡 | **✅ 已补齐**（双后端 contract + A5） | P1 |

**核心取舍（已拍板）**：默认 **e5-small**（省 CPU ~2×、384 维、中文检索 −1.8 分，语义仅为补充平面）。e5-base 保留为"中文不许回退"时的升级档，不进入本期默认。详见 B.4/B.5 与 ADR-MODEL-006。

---

# Part A — 当前 pre-release 检索审计与轻量修复

## A1. 归一化层 `ps-text::fold`（P0，解决 F-O2 + F-N1，核心修复）

### 现状/缺口（事实）
- 查询与 body 共用 `crates/ps-search/src/memory_backend.rs:114` `tokenize_spans`（ASCII run + 每 CJK 字符 unigram + bigram）；Name/Path 用 `tantivy_backend.rs:276` `ps_simple`（整段 CJK run 一 token）+ `:348` `ps_ngram(2..=8)` 侧翼。
- **F-O2**：繁简 / 全半角 / Unicode 归一在**查询与索引两侧都无**（只有 `LowerCaser` 小写）；`name_codec` 仅在文件名字节层做 GBK/Big5，不做查询期折叠。**既未测试也未在任何 ADR 记录**。后果：用户打简体搜不到繁体文件、全角数字/字母搜不到半角内容。
- **F-N1**：`café` 被切成 `["caf","é"]`（`é` 非 ASCII），`cafe` 与 `café` **互相搜不到**；带附加符拉丁词走了 CJK-ish 分支（`tantivy_backend.rs:920`）。

### 方案（轻量最佳，单一 choke point，对称 + 保 offset）
新增极小 crate **`ps-text`**（纯函数，`#![forbid(unsafe_code)]`，无 I/O）：`fold_char(char)->char` / `fold_str(&str)->String`。规则：
1. **lowercase**（已有，并入统一）。
2. **全/半角折叠（零依赖手写）**：`U+FF01..=U+FF5E` → `−0xFEE0`（全角 ASCII→半角）；`U+3000`（表意空格）→ `U+0020`。**不做**半角片假名 / NFKC 过度折叠（避免 `㎏→kg` 这类意外）。
3. **繁→简字符级折叠（单向、确定性强）**：查询与索引都折到简体；数据＝**vendored 静态字符表**（由 OpenCC `TSCharacters.txt`（Apache-2.0）vendor 时生成为 `third_party/…`，编译进 `ps-text`，**无运行时原生依赖**；不做词级 OpenCC）。
4. **拉丁变音符折叠（修 F-N1）**：Latin-1/Latin Extended 带附加符字母→基字母（`é→e`、`ñ→n`、`ü→u`）。手写小表（零依赖）或 `unicode-normalization` NFKD+去 marks（一个小依赖，MIT/Apache-2.0）。西里尔/希腊**不折**。
5. **NFC**（组合字）：CJK 场景罕见，**本期留口不做**。

### 落点（4 处对称接线 + codec bump）
- 查询/body：`tokenize_spans` **每字符循环顶部**先 `fold_char`，**保留原始 byte offset**（`(token,from,to)` 已分离；bigram 相邻 `a_to==next.from`、snippet 高亮都用原 offset，不受影响）。全角 `Ａ１` 折后并入 ASCII run `a1`（期望行为）。
- 索引：新增 `FoldFilter`（`tantivy::TokenFilter`）挂 `ps_simple`/`ps_ngram`/`ps_body`，前置于 `LowerCaser`/Ngram。
- 单汉字重排：`rerank.rs:210/340/652` 的 query char 与 name/path 字符比较**先 fold 再比**（grader 读 stored 原文，fold 仅比较期）。
- `CODEC_VERSION` `tantivy_backend.rs:569` `"2"→"3"`，沿用 `:478` `ensure_schema_matches` 的 typed 拒绝 + reindex（**不静默 wipe**；与 A.5.4 同策）。**pre-release 无真实用户索引，重建只影响 `_tmp` 开发语料。**

### 为什么轻
ROI 最高（消最常见中文/拉丁召回漏）；核心规则**零/一小依赖**；单一真相点契合"共享常量禁漂移"哲学（如 `MIN_NGRAM`/`MAX_NGRAM`）；双后端 contract 测试自证一致。

## A2. 命中/关联高亮（Feature A，P1，F-A1）

> 术语：原指令"对羽联部分高亮"全仓无此术语，按上下文解读为**关联/命中高亮**（高亮为何命中）。若另有所指请指出。

- **现状已 ~80%**：GUI 已有红/蓝 `TextHighlighter`（精确→红、ASCII 近似→蓝，`apps/ps-gui-native/insights/SearchMatchHighlight.h`、`MainWindow.cpp:1103`）；引擎有命中字段 `LexicalHit.matched`、`MatchEvidence{kind,snippet,...}`（`crates/ps-ipc/src/messages.rs`）；正文可读（`textstore_file.rs get_range`）；OCR 命中有几何框（`segmentmap.rs`）。
- **F-A1 缺口**：**无"服务端 term 字符偏移"过线**，GUI 从查询串**客户端近似**高亮 → **CJK 正文高亮不准**，无 exact/fuzzy 真值。
- **轻量方案**：引擎构建 `MatchEvidence.snippet` 时复用 `tokenize_spans` 已有 byte span，产出**落在 snippet 窗口内**的匹配 term 字节区间（每字段 ≤K 段，有界）；IPC 加 additive `#[serde(default)] highlight_spans: Vec<(u32,u32)>`（codec bump，旧端降级）；GUI 优先用服务端 spans，回退现有近似。

## A3. 相似联系提示（Feature B，P1，F-B1）

- **现状已有**：相似/去重 IPC 齐全（`MSG_SIMILAR_TO`/`PHOTO_SIMILAR`/`VIDEO_SIMILAR`/`CONTENT_GROUP`，`server.rs`）；`identity.rs DedupeEvidence`；hit 上 `SearchHit.duplicates`/`group_token`；GUI 面板/动作/透镜（"找相似"、"相似画面 CLIP"、"近似重复 simhash"）。
- **F-B1 缺口**：行内只有**精确同内容** duplicates 徽标；"相似版本"是**点击驱动**，无结果流里**自动带出**的"另有 N 个相似版本"。
- **轻量方案**：引擎搜索期算**有界**相似邻居计数，**优先用最便宜的已建 simhash/group 查表**（**不在 800ms 热路径现算 CLIP/向量邻居**；需要语义邻居则限 Top-K 内、限数量，或后台预计算 `group_token`）；IPC 加 additive `SearchHit.similar: u16`（+可选 `similar_sample`），沿用 `duplicates`/`group_token` additive 先例；GUI 在 duplicate 徽标旁渲染"另有 N 个相似版本"，复用 `FindSimilar` 展开。

## A4. 其他审计发现与处置

- **E4 ✅ 阈值口径已统一为 0.60**（`41f265e`：`ps-config/src/lib.rs:263`、`tools/gui-verify/Stage.ps1:265`、`tools/gui-verify/Package.ps1:150`）；引擎内 0.45/0.75 仅作为测试路径保留。**换模型后的 0.60 重标仍待 E2E 判定集确认**（见 B6/B7）。
- **F-M1 🟡 长 CJK(>8) Name/Path 子串天花板**：`memory_backend.rs:696` `name_path_term_match_with_terms` 的 `cjk_multi` 分支——`concat` 长度 >`MAX_NGRAM=8` 的 CJK 查询在文件名/路径**只能整词精确相等**（例：12 字中文片段搜不到更长文件名）。两后端一致（契约一致、非 bug）。→ **后置可选**：仿 `single_cjk_substring_query` 对 `concat>8` 加一条词字段 `RegexQuery` 回退（代价：一次全词典正则，~12–22ms/字段）；否则加边界测试钉死。
- **F-S1/F-S3 🟡 单汉字精度数据硬编码**：`rerank.rs:231` `SINGLE_CJK_COMPOUND_DENYLIST` 只覆盖 `猫`/`狗`；`SINGLE_CJK_STRONG_NAME_LIMIT=12`、营销词表对特定内容域过拟合。机制通用、数据专用。→ **后置**：把复合词/别名/营销词表**外置为数据文件 + ps-eval 判定集回归**，使其它高频单字可增量覆盖而不改代码。
- **F-N2 🟡 无英文词干**：三套 tokenizer 无 stemmer（`running`↛`run`）。→ **后置可选**：`rust-stemmers`（Snowball，MIT）**仅英文、只作 `Should` 召回扩展**（不改 AND、不进 Name/Path），eval-gated，单独 ADR。
- **F-O1 🟢 索引热路径微优化**：`cjk_bigram_spans`（`memory_backend.rs:64`）的 `position()` 扫描是 O(n²)（值恒等于 `windows(2)` 下标），被 chunk 大小（~4096）有界。→ 可选顺手改 `.enumerate()`。
- **F-M2 🔴 无中文分词（逐词 IDF）**：`北京大学` 的 bigram 含跨词界 `京大`，且无逐中文词 IDF。→ **明确不做**（引入 jieba/FST=显著依赖/体积/维护，违背轻量）；现有 unigram+bigram + 连续短语必选 + bigram 加权已是该路线良好实践；若将来做，须在判定集给出量化收益后另立 ADR。
- **F-M3 🟢**：语义 Sets 多 leaf 不走 BGE（`SEMANTIC_SET_MAX_LEAVES`/`MAX_DEPTH`）——记录即可。

## A5. 测试缺口（P1，均为"通过查询"的空白）
繁简等价 / NFC-NFD / 全半角折叠 / 假名·谚文单字与多词（F-S2，`single_cjk_char` 的 `0x2E80` 下界套汉字表却无测试）/ emoji 与 4 字节字符作查询词 / 长 CJK(>8) Name·Path 子串边界（F-M1）——**均无测试**。单字 grader 仅以 `猫`/`狗`/`斑马` 测过。→ 随 A1/A4 按最小/最大/边界±1 补齐，并上双后端 contract。

---

# Part B — 文本语义切换为多语言模型（P0，pre-release 窗口最省）

## B1. 为什么现在（pre-release）切

- **现状 bge-small-zh-v1.5 是中文单语模型**（BGE 把中英拆成两个单语模型；language=zh、中文检索指令）。它**结构上不能做多语言**——要英文得换成 bge-small-**en**。所以"多语言语义"**必须换模型**，不是调参能解决。
- **pre-release 是最便宜的切换窗口**：**没有真实用户的 `text-vectors.bin` 要迁移**，dim 变更只重建 `_tmp` 开发语料；**现在换可避免 GA 后强制用户后台全量重嵌**。
- **影响面有界**：换 embedding 只影响**语义/向量这一个补充召回平面**；中文的 **lexical 检索（精确/前缀/子串/bigram/单汉字分层重排 + A1 的 fold）完全不受影响**。

## B2. 候选评估（HuggingFace 官方卡，2026-11-22 抓取）

| # | 模型 | 参数 | 维度 | 语言 | 许可 | ONNX | prefix | 定位 |
|---|---|---:|---:|---|---|---|---|---|
| 现状 | BAAI/bge-small-zh-v1.5 | 小(512隐藏) | 512 | **仅中文** | MIT | 已用 | query 单指令 | 中文专家、无多语 |
| **A ★** | **intfloat/multilingual-e5-small** | **0.1B** | **384** | 100 | MIT | 官方+Xenova | `query:`/`passage:` | **最省多语、近 drop-in** |
| **A' ☆** | **intfloat/multilingual-e5-base** | **0.3B(278M)** | 768 | 100 | MIT | 有 | `query:`/`passage:` | **中文不回退的多语** |
| C | Alibaba-NLP/gte-multilingual-base | 0.3B(305M) | 768(MRL128–768) | 70+ | Apache-2.0 | 有 | 无 | 质量档、中文强 |
| D ☆ | Snowflake/arctic-embed-m-v2.0 | 0.3B(305M) | 768(MRL→256) | 多语+英强 | Apache-2.0 | 有 | query 前缀 | 多语+英检索最强 |
| — | BAAI/bge-m3 | 568M | 1024 | 100+ | MIT | — | — | **太重，排除** |
| F | minishlab/potion-multilingual-128M | 128M(静态) | 256 | 101 | MIT | 有 | 无 | 极速/低功耗档、质量最弱 |

## B3. CPU 实测对照（本机，同一进程，ONNX Runtime 1.30，`intra_op=1`，int8）

> 方法：合成 token（算力与 id 无关）在匹配序列长度下测 `session.run` p50；是 **Python-onnxruntime 代理**（与项目 Rust `ort` 同 ORT 内核）。**校准**：本 harness 的 BGE `batch1@20tok=3.64ms` 与 ADR-MODEL-001 的 5.5ms 同量级、`batch4@10tok ÷4≈2.2ms/text` 对齐 ADR 的 3.2ms/text → 方法可信；长序列本机偏慢属机器/ORT 差异，**看比值不看绝对**。脚本 `_tmp/scripts/embed_cpu_bench.py`。

**交互查询档（batch=1，p50 ms）——查询期真正相关：**

| 序列 | BGE-zh 现状(512d) | e5-small(384d) | 倍数 |
|---:|---:|---:|---:|
| 10 tok | 2.37 | 4.61 | 1.95× |
| 20 tok | 3.64 | 7.13 | 1.96× |
| 100 tok | 14.53 | 31.75 | 2.19× |
| 300 tok | 50.38 | 118.03 | 2.34× |
| 512 tok | 109.32 | 248.40 | 2.27× |

- **e5-small ≈ 现状 2×**（算力）；但**交互查询 batch=1、短序列**：一次向量化仅 **~5–7ms**（现状 ~2.4–3.6ms），多 ~3–4ms，**相对 800ms SLA 可忽略**；叠加 warm session + `embed_cache` 重复查询≈0。
- **384 维 < 512** → FlatExact 扫描/RAM 省 ~25%，部分找补 embed 的 2×。
- 参考：仓库已有的多语 **M-CLIP text tower** 更重（~3× BGE），印证 e5-small 是更轻的多语选择。
- **e5-base（未实测）** 估 ~2× e5-small ≈ **~4× 现状**；可按需补测。

## B4. 官方质量字面量对比（CJK vs 非CJK）

### CJK（中文，C-MTEB，**同一基准**，来源 BAAI/bge-small-zh-v1.5 官方卡）

| 模型 | 维度 | C-MTEB Avg | **Retrieval（检索，最相关）** |
|---|---:|---:|---:|
| **bge-small-zh-v1.5（现状）** | 512 | 57.82 | **61.77** |
| multilingual-e5-small | 384 | 55.38 | **59.95（−1.82）** |
| multilingual-e5-base | 768 | 55.48 | **61.63（≈持平）** |
| multilingual-e5-large | 1024 | 58.79 | 63.66（+1.89） |

e5-small 在中文**分类/聚类**反而略高（Class 65.85 vs 63.96、Cluster 45.26 vs 44.18），**只有检索/STS 略降**。

### 非CJK（英文/多语）——现状模型"根本没有"

| 模型 | 官方数字 | 来源 |
|---|---|---|
| **bge-small-zh-v1.5（现状）** | **无英文/多语**（要英文须换 bge-small-en＝MTEB 62.17） | BGE 卡 |
| multilingual-e5-small | Mr.TyDi MRR@10：**en 54.5 / ja 55.4 / ko 54.3**（avg 64.4，11 语言）；100 语言 | e5 卡 |
| arctic-embed-m-v2.0 | **BEIR(英) 55.4 / MIRACL(多语) 55.2 / CLEF 51.7** | arctic 卡 |
| gte-multilingual-base | BEIR 51.1 / MIRACL 52.3 / CLEF 47.7 | arctic 卡 |
| potion-multilingual-128M | MTEB mean 47.31 / Ret 37.86（最弱） | potion 卡 |

**官方"活证据"**：arctic-embed-**m-v1**（单语英）MIRACL 仅 **24.9**，到 **v2.0 多语**跳到 **55.2**——字面说明"单语模型跨语会崩"，正是现状 bge-small-zh 对非中文的处境。

## B5. 决策（已拍板：e5-small）

| 轴 | 现状 bge-zh | **e5-small** | **e5-base** | arctic-m-v2.0 |
|---|---|---|---|---|
| 中文检索(C-MTEB Ret) | 61.77 | 59.95（−1.8） | **61.63（≈平）** | 强(MIRACL/BEIR 口径) |
| 英文/多语 | **无** | 均衡(en≈ja≈ko≈54-55) | 更强 | **最强** |
| CPU(本机) | 1× | **~2×（实测）** | ~4×（估） | ~3-4×（估，305M） |
| 维度 | 512 | **384** | 768 | 768(MRL→256) |
| 许可 | MIT | MIT | MIT | Apache-2.0 |

**已决策（2026-11-23）**：默认 **multilingual-e5-small（384 维、`query:`/`passage:`）**，见 `ADR/ADR-MODEL-006-multilingual-e5-small.md`。

- 理由：语义只是**补充召回平面**（相对门槛 0.90×top1 + 精度闸），中文 lexical 完全不受影响，−1.8 分检索回退有界；384 维同时降低 FlatExact 扫描与常驻内存约 25%。
- e5-base 保留为"中文检索不许回退"时的升级档，不进入本期默认；切换仅需改模型目录与维度常量，`TextEmbedder` trait 不变。

**可选档**：质量优先且 CPU 有余量→ **arctic-embed-m-v2.0 @ MRL 256d int8**（多语+英最强，256 维比现状 512 还小）；低功耗/超大语料→ **potion-multilingual**（静态、CPU 近免费、质量最弱、不做唯一精排）。

**明确不做**：bge-m3（568M 破 CPU 预算）；双模型常驻（中英各一，破 RAM 预算）；jina-v3 等非商用许可（GPL/商用冲突）；GPU / 自训练。

## B6. 迁移方案（轻量集成，复用既有）

- **ps-model**：把 `BgeSmallZh` **泛化**为 `BertMeanPoolEmbedder`（`TextEmbedder` trait 不变），参数化**维度常量 / 前缀策略**（e5＝`query:`/`passage:` 非对称；arctic＝query 前缀；gte/potion＝无）/ tokenizer 路径；新增 `catalog.rs` 条目（下载源+sha256，int8→fp32 回退沿用）；ONNX int8 工件进 `_tmp/models`（不进仓库）；更新 `MODEL_BOM.json`/`THIRD_PARTY.md`/SBOM，`cargo deny` 审许可（weights+code）。
- **ps-vectors/ps-engine**：文本 FlatStore **dim 变更（512→384）→ 不迁移**；全新安装/开发环境直接删除旧 `vectors.bin` 后全量重嵌，沿用既有 reindex/HeavyQueue 编排；**image-vectors.bin 不动**（vision tower 未变，modality 分区）。代码现状：`ps-vectors/src/lib.rs:233-236/302-305` 把 dim 不匹配报为 `VectorError::Corrupt`，而 `ps-engine/src/lib.rs:4172-4179/4629-4636` 是 warn-and-continue——旧库不会崩溃，但会静默退回词法检索；这是**已知缺口**，本版通过"删除旧向量文件 + 全新启动"规避，不做旧库迁移。
- **阈值重标**：`VECTOR_MIN_SIMILARITY`（E4）用新模型正/负样本对重标并统一口径；单汉字语义平面权重同查。
- **不变**：ModelPool=1、warm session、`embed_cache`、2048B 查询截断、SIMD 扫描、RRF 融合、补充平面纪律、GUI/IPC——模型在 trait 之后可替换，这是现有设计的红利。

## B7. 准入 Gate（达标才切默认，对齐 ADR-VECTOR-001）
```
候选可成为默认 ⇔
  1) ps-model 自有 CPU benchmark（release/int8/intra=1）：query p50/p95 + FlatExact 扫描 端到端 << 800ms；
  AND 2) 真实判定集（中/英/中英混输 + MIRACL/CLEF 子集 + 项目既有查询面）recall@k ≥ 现状，且英文语义显著改善、**中文回退在可接受范围**；
  AND 3) RAM / 向量存储预算可接受（384/256 维优先）；
  AND 4) 许可（weights+code）可商用 + GPL-3.0 兼容，SBOM/deny 通过。
```

**当前状态（2026-11-24 复核）**：1) **已满足**——项目自有 release/int8/intra=1 bench 实测 e2e p95 133.75 ms ≪ 800 ms（C2 / C4）；3) 384 维已落地；4) **MIT weights+code 已入目录，SBOM 365 组件 0 无许可、deny 全绿**；**2) 判定集 E2E 已通过 2026-11-24**（R@5 0.997 / R@20 0.998 / MRR@20 0.812 / nDCG@20 0.860，延迟 p95 11.95 ms；见 C2 第 210 行）；剩余“全新安装 + 真实索引”的完整链路验收在 staging 全新启动时复核。

---

# Part C — 优先级 / DoD / 复查 / 证据来源

## C1. 建议落地顺序
1. **A1 归一化 `ps-text::fold`**（繁简+全半角+拉丁变音符）——与换模型并行，零/一小依赖。
2. **EMB 换模型**（B：已决策 e5-small，见 `ADR-MODEL-006`；Gate 1)/2)/3)/4) 已满足，5) 许可/SBOM 待发布门）。
3. **A2 命中高亮 term spans** → **A3 相似计数** → **A5 测试缺口** → **E4 阈值统一**。
4. 后置：F-M1 / F-S1·S3 / F-N2 / F-O1。

## C2. DoD（合并）
```
[x] ps-text::fold：lowercase+全半角+繁→简+拉丁变音符；纯函数/无 unsafe/保 offset；NFC 留口（`a653f95`）
[x] 4 处对称接线（tokenize_spans / FoldFilter / 单字重排 / CODEC_VERSION v3）；双后端 contract fold_equivalence 一致（`a653f95`）
[x] 文本 embedder 选定 e5-small（384 维），ONNX int8 接入；`TextEmbedder` trait 不变（`c67c439`）
[x] 文本 FlatStore dim 512→384：不迁移，删除旧 `vectors.bin` 后全量重嵌；image 向量不动；旧库 warn-and-continue 已记录（C2.1）
[x] VECTOR_MIN_SIMILARITY 统一为 0.60（`41f265e`）；e5 重标完成 2026-11-24：floor 0.60 保留为跨模型安全下限，真正过滤由相对门限 `max(floor, ratio·top1)` 承担 —— 文本通道 `SEMANTIC_RELATIVE_RATIO_TEXT = 0.98`（TPR 0.909 / FPR 0.080 / 11.4 行每查询），CLIP 通道 `SEMANTIC_RELATIVE_RATIO_CLIP = 0.90`（刻度不同，不共用）；证据 `crates/ps-model/benches/e5_threshold_probe.rs` + `_tmp/logs/e5-threshold-probe.log`（318 判定 × 133 文档 = 42,294 对；正例 p5 0.778 / 负例 p99 0.863，说明 0.60 floor 单独使用时 TPR=FPR=1.000）
[x] ps-model CPU benchmark：`crates/ps-model/benches/embed_cpu_bench.rs`（release / int8 / `intra=1`，`harness = false`，零新增依赖，扫描走真实 `ps_vectors::FlatStore` 流式路径）实测 2026-11-24 本机：`embed_query` p50 **4.76** / p95 **6.13** ms；FlatExact 10 万×384d 扫描 p50 **116.15** / p95 **130.19** ms；**embed+scan 端到端 p50 115.83 / p95 133.75 ms ≪ 800 ms 预算**（命令见 C4）
[x] 判定集 E2E 通过 2026-11-24（`cargo test -p ps-uat --test eval_scenarios -- --test-threads=1 --nocapture`，日志 `_tmp/logs/eval-judgment-2026-11-24.log`）：avg R@5 0.997 / R@20 0.998 / R@50 0.998，MRR@20 0.812，nDCG@20 0.860；延迟 p50 8.16 / p95 11.95 / p99 15.00 ms（2226 样本）；spot check 中文“北京大学”→ `北京大学招生简章.txt` rank 1、英文 `meeting report` rank 1；对比 2026-11-15 bge 基线（R@5 0.840 / MRR@20 0.655 / nDCG@20 0.702）三指标均改善
[x] MatchEvidence.highlight_spans additive（IPC v40）+ GUI 优先用服务端 spans（`4309d18`）
[x] SearchHit.similar additive（IPC v40；simhash 查表，不进 800ms 热路径）
[x] A5 测试缺口补齐（繁简/全半角/假名·谚文恒等/长CJK 边界/emoji；双后端 contract）
[x] MODEL_BOM/THIRD_PARTY/SBOM/deny：e5-small 条目已加（MIT）；`cargo deny --offline check` advisories/bans/licenses/sources 全绿；SBOM 已生成 `_tmp/sbom/omni-daemon-sbom.json`（CycloneDX 1.3，365 组件，**0 个无许可**；生成命令见 C4）
[~] ps-text/ps-search/ps-engine/ps-ipc：模块测试已绿；`cargo fmt --all -- --check` 通过、`cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过（2026-11-24 复核）；**覆盖率门径已建成且可复现**：`xtask/coverage-policy.txt` 为单一来源（棘轮地板 `min-lines 82` + 逐项写明理由的非生产目标排除 + §5.4 例外清单），`cargo xtask coverage` 以生产口径产出 lcov，`cargo xtask coverage-audit [--from <lcov>]` 解析后写 `_tmp/coverage/coverage-report.md` 并给出「地板」与「AGENTS §5.1 零未覆盖行」双判定，任一不满足即 `exit 1`。**两个口径缺陷已根除，此前引用过的百分比全部作废**：① `--all-targets` 口径下 3 个 bench 二进制与 `xtask` 永不执行却虚高分母 18,331 行（72.96% 由此而来）；② `#[cfg(test)]` 扫描器「遇到第一个 `{` 或 `;` 即定位成功」，把 `crates/ps-engine/src/indexer.rs:891` 的字段级属性当成整项起点，一处即误移出 **5,146 行生产代码**，同时把 40,361 行 `#[cfg(test)]` 脚手架算进生产分母（故 87.10% 与 82.23% 一并作废；回归测试 `scan_test_scope_stops_a_field_attribute_at_its_comma` 钉死）。**2026-11-24 晚诚实实测：生产口径行 82.64%（35,318 / 42,737，共 96 个生产文件），7,419 行未覆盖、分布在 71 个文件**，其中 `ps-engine` 4,419 行（`lib.rs` 3,501 行重型集成/降级分支 + `indexer.rs` 455）、三进程入口 1,078 行、`ps-fs` Windows 内核路径 509 行、`ps-media` 430、`ps-model` 418；已达 100% 的 crate 6 个（`ps-asr`/`ps-concepts`/`ps-config`/`ps-domain`/`ps-eval`/`ps-text`）；bench 1,409 行、`xtask` 424 行、`ps-uat` 300 行按理由移出生产分母；AGENTS §5.4 例外声明 0 条；棘轮地板由被污染的 `87` 诚实下修为 `82`，此后单向抬高。任何结论必须由 `cargo xtask coverage-audit` 复现，不接受手抄数字；明细与修复方向见 `documents/UAT/2026-11-24/UAT_E5_Threshold_E2E_Coverage_2026-11-24.md` §3.2–3.7；**AGENTS §5.1 零未覆盖判定仍 FAIL ⇒ 覆盖率发布门未达成，不得判定发布**（`KI-2026-11-24-02`）
[x] 语义仍为补充平面；GUI/IPC 零回归；_tmp 之外无临时产物，删 _tmp 可重建
```

## C2.1 实现状态与已知缺口（2026-11-23 复核）

| 审计项 | 复核结论 | 证据 |
|---|---|---|
| F-M1 长 CJK 子串 | **原判断不成立**，两后端均支持任意长度子串 | `memory_backend.rs:722-746/:1227`；`tantivy_backend.rs:950-955`（>8 字走 RegexQuery），本轮补真实索引 9/10 字测试 |
| 单汉字“猫/狗” | 非硬编码：复合词/别名/营销词表已外置 | `rerank.rs:232/1739` + `data/single_cjk_*.txt`（`aedb990`） |
| 阈值 0.60 | 三处口径已统一 | `ps-config/src/lib.rs:263`、`Stage.ps1:265`、`Package.ps1:150`（`41f265e`） |

**向量口径（必须写进测试报告）**：

- `indexer.rs:4459 embed_file_body` 仅服务**视觉 lane**（OCR + caption）；普通文件全文向量是独立决策项，尚未默认开启。
- 因此“3168 个 content docs”**不等于**“3168 条全文向量”。当前 `vectors.bin` ≈ 129,712 B ≈ 84 行（384 维 f32），只能表述为“84 条文本向量”。
- dim 不匹配行为：`ps-vectors` 返回 `VectorError::Corrupt`，`ps-engine` 为 warn-and-continue；全新安装必须删除旧 `vectors.bin`（512 维），已在 staging 全新启动流程中执行。

**模型下载器（设置 → 模型与推理）**：

- 站点选择 ModelScope（推荐）或 HuggingFace 自定义镜像模板；模板语法与 `ps_model::catalog::validate_template` 1:1 一致（UTF-8 字节上限 512，占位符 `{repo}`/`{revision}`/`{path}`）。
- 单 worker、队列上限 64、最多 3 次尝试、SHA-256 + 尺寸校验、`.part` 续传；已安装 artifact 直接 Done。
- 17 个可下载 artifact 与 `catalog.rs::ARTIFACTS` 同序；`llama_cpp` 作为随包运行时不计入下载列表，MIT 版权声明随制品分发。
- **交互待改（仅记录，未实现）**：下载页须内置 ModelScope/HuggingFace 基础地址、站点选择 + 自定义镜像 URL、按钮即进度条；先按 macOS `omlx`/Ollama 的下载交互取经再改。见 `documents/audit/KNOWN_ISSUES.md` **KI-2026-11-24-01**。

## C3. 复查锚点（只读）
- 词法/归一化：`crates/ps-search/src/memory_backend.rs:46/52/64/114/696`、`tantivy_backend.rs:276/335/348/478/569/784/801`、`backend.rs`(`fuzzy_eligible`)。
- 单汉字：`crates/ps-engine/src/rerank.rs:210/231/340/368/652`。
- 模型/向量：`crates/ps-model/src/lib.rs`+`catalog.rs`+`Cargo.toml`、`crates/ps-vectors/src/lib.rs`+`simd.rs`、`crates/ps-engine/src/lib.rs`(vector_search/embed_cache/deadline)、`MODEL_BOM.json`、`ADR/ADR-MODEL-001`、`ADR/ADR-VECTOR-001`、`ADR/ADR-MODEL-005`。
- 高亮/相似：`apps/ps-gui-native/insights/SearchMatchHighlight.h`、`MainWindow.cpp:1103`、`crates/ps-ipc/src/messages.rs`、`crates/ps-engine/src/identity.rs`、`segmentmap.rs`。

## C4. 证据来源
- **项目自有 bench**（本机，2026-11-24，release/int8/intra=1）：
  `PS_BENCH_RUN=1 cargo bench -p ps-model --bench embed_cpu_bench`（`PS_BENCH_VECTORS` 默认 100000；输出 p50/p95，超过 `PS_BENCH_MAX_P95_MS`(800) 即非零退出）。
- **CPU 实测**（本机，2026-11-23，Python 代理）：`_tmp/scripts/embed_cpu_bench.py`；模型 `_tmp/models/onnx_model_quantized.onnx`(现状 BGE int8)、`_tmp/downloads/e5small/model_quantized.onnx`(e5-small int8)。
- **质量官方卡**（2026-11-22 抓取）：`huggingface.co/BAAI/bge-small-zh-v1.5`（C-MTEB 表 + MTEB 英文表）、`huggingface.co/intfloat/multilingual-e5-small`（Mr.TyDi 表）、`huggingface.co/Alibaba-NLP/gte-multilingual-base`、`huggingface.co/Snowflake/snowflake-arctic-embed-m-v2.0`（对照表）、`huggingface.co/minishlab/potion-multilingual-128M`。

**落地复验**：`cargo test -p ps-search -p ps-engine -p ps-ipc`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo fmt --all -- --check`、`cargo llvm-cov … --fail-under-lines 100`；生成数据→`_tmp/`。

---

# Part D — OOM / 内存边界证据（2026-11-24 逐行复核）

> 强制原则（用户指令）：**不是"拦住 OOM"，而是不允许 OOM 存在。** 每一项分配必须能证明有界——常量上限、受限输入、或可失败预留（`try_reserve*` 且映射为 `ResourceLimit`）。仅"准入检查"不算证明。

## D1. 已修复的真实 OOM 路径

| 路径 | 缺陷（根因） | 修复 | 证据 |
|---|---|---|---|
| JPEG 整图解码 | `DynamicImage::from_decoder` 内 `vec![0; total]` 不可失败；2448×2448×3 = 17,978,112 B 处 abort `0xc0000409` | 解码前准入 + 进程级 `DECODE_INFLIGHT` 预算账本（`ps-exec`）；JPEG `read_to_end` 的 `OutOfMemory` 归类为可重试 `ResourceLimit` | `crates/ps-media/src/photo.rs`、`crates/ps-exec/src/governor.rs`；测试 `payload_read_out_of_memory_is_a_retryable_resource_limit` |
| 扩展 XMP APP1 | 声明 `total_size = u32::MAX` 诱导二次整段缓冲复制（重复计入解码预算） | vendored `zune-jpeg` 补丁：仅 `peek` 16 B 头后 `skip(length)`，零分配；`reassemble_extended_xmp()` 提前返回 | `third_party/zune-jpeg-0.5.15/src/headers.rs`、`OMNIREPERE_PATCH.md`；测试 `extended_xmp_declared_size_cannot_drive_the_decode_budget` |
| OCR det 预处理 | 2000 px 上限 → 97 MiB 卷积缓冲 | `DET_MAX_SIDE = 1280`（≈39 MiB） | `crates/ps-model/src/ocr.rs:663` |
| 视频关键帧 / 扫描 PDF | 无上限整帧解码 | `FRAME_JPEG_MAX_BYTES=512 KiB`、`FRAME_JPEG_MAX_SIDE=1024`、`FRAMES_OUTPUT_CAP=4 MiB`、`VIDEO_FRAMES_MAX=8`、`PDF_MAX_PAGES=512`、`PDF_IMAGE_BUDGET_BYTES=16 MiB` | `crates/ps-media/src/frames.rs:17/20/23`、PDF 适配器 |
| engine-state 重放 | `read_to_end` 无界 | 流式 `PUMP_CHUNK=64 KiB` + `MAX_RECORD_BYTES=16 MiB` 格式上限 | `crates/ps-engine-state/src/journal.rs:35/176/237` |
| embed / CLIP / OCR 批缓冲 | `vec![0f32; ...]` 不可失败 | 全部 `try_reserve_exact` / `try_zeroed_f32`，失败返回 `ResourceLimit` | `ps-model/src/lib.rs:41/48`、`clip.rs`、`resample.rs:72/109`、`ocr.rs:245-315` |
| `OCR_BATCH_MODE` | 绕过 `ResourceGovernor` | 通道删除 | engine/daemon 配置 |
| 整图 OCR 通道复制 | 多份 RGB→CHW 副本 | 合并为 `rgb_to_chw_bgr` 单次转换 | `ps-model/src/ocr.rs` |

## D2. 复核结论：已有界，不改代码（含"Superseded"更正）

| 位置 | 分配 | 上界 | 结论 |
|---|---|---|---|
| `ps-model/src/resample.rs:218` | `with_capacity(w*h*3)` | 仅测试用 `fn frame`（`#[cfg(test)]`） | 非生产路径 |
| `ps-model/src/resample.rs:246` | `vec![0f32; 3*plane]` | **测试数值 oracle** `legacy_chw`，`#[cfg(test)]` | **原"生产路径需改"的注记已被本复核取代（Superseded）** |
| `ps-model/src/resample.rs:381` | `vec![0u8]` | 测试用 | 非生产路径 |
| `ps-model/src/clip.rs:186` / `:222` | `with_capacity(texts.len())` / `(bs)` | ≤ `MAX_CLIP_TEXT_BATCH = 16`（`clip.rs:32`） | 有界 |
| `ps-model/src/clip.rs:299/356` | `with_capacity`/`vec!` | 测试模块内 | 非生产路径 |
| `ps-model/src/lib.rs:306` | `with_capacity(bs)` | ≤ `MAX_EMBED_BATCH = 32`（`lib.rs:61`） | 有界 |
| `ps-model/src/lib.rs:311` | 逐行 mask `collect` | 单行 ≤ `MAX_SEQ_LEN = 512` | 有界 |
| `ps-media/src/photo.rs:237` | `vec![0u8; IMAGE_HEAD_BYTES]` | 固定 256 KiB | 常量 |
| `ps-media/src/photo.rs:572` | `with_capacity(count)` | ≤ `EXIF_IFD_MAX_ENTRIES = 1024`（`photo.rs:268`） | 有界 |
| `ps-media/src/frames.rs:150-151` | `with_capacity(64 KiB)` / `vec![0u8; 64 KiB]` | 常量 | 常量 |
| `image 0.25.10` `JpegDecoder::new` | `read_to_end` | Rust 1.98 下**可失败**；已映射为 `ResourceLimit` | 已闭环（新测试覆盖） |
| `zune-jpeg` `mcu.rs:164/183`、`mcu_prog.rs:105/530` | 内部 MCU 缓冲 | 无 OOM 错误变体 → 由**准入**保证（12 B/px 最坏模型 + 512 MiB 提交预留） | 有界（记录为设计约束） |

**禁止事项**：不得调用 `zune_jpeg::JpegDecoder::decode()`（`decoder.rs:218` `vec![0; size]` 不可失败）；全仓当前 **0 处调用点**。

## D3. 解码预算模型（准入参数）

```
need = pixels × PHOTO_DECODE_WORST_BYTES_PER_PIXEL(12) + PHOTO_DECODE_FIXED_OVERHEAD(8 MiB)
admit ⇔ available_commit ≥ need + PHOTO_DECODE_COMMIT_RESERVE(512 MiB)
```

外加 `PHOTO_DECODE_MAX_PIXELS = 24,000,000`、`PHOTO_DECODE_MAX_AXIS = 8,192`、`PHOTO_DECODE_MAX_JPEG_BYTES = 64 MiB`；多平面并发由 `DECODE_INFLIGHT` 账本聚合限流（单次准入 ≠ 总量有界，故必须有账本）。

## D4. 结论

主进程与子平面的所有解码/缓冲入口均有明确上界或可失败预留；崩溃链（commit 耗尽 → ORT bad allocation ×25 → `DynamicImage` 不可失败分配 → `0xc0000409`）已从结构上关闭。剩余未闭环项：`PhotoAnalyze → force_rescan` 的语义段解耦（功能项，见 KNOWN_ISSUES）、以及 E2E 判定集。

**结束。审计项已核实并按上表落地；e5-small 已切换，当前进入 staging 全新安装 + E2E 验证阶段。**
