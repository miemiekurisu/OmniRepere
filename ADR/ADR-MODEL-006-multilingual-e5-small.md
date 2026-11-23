# ADR-MODEL-006 — 文本向量切换到 multilingual-e5-small（384 维，非对称前缀）

状态：Accepted
日期：2026-11-23
关联：ADR-MODEL-001（BGE 运行时，本 ADR 取代其默认模型部分）、
ADR-VECTOR-001（FlatStore 平面）、
`documents/pre_release/PersonalSearch_PreRelease_检索审计修复与多语言Embedding切换_整合方案_2026-11-23.md`

## 背景

审计确认：单汉字/短查询召回弱、跨语言（中英日韩）语义检索缺失、
原文与查询的归一化不一致（F-O2 / F-N1）。归一化问题已在 Commit A 用
`ps-text::fold`（繁简、全半角、拉丁变音）统一修复；跨语言语义缺口需要
更换文本编码器。

## 决定

1. 默认文本编码器由 `bge-small-zh-v1.5`（512 维，中文）切换为
   `Xenova/multilingual-e5-small`（384 维，100 语言，MIT）。
2. 量化：使用官方 `onnx/model_quantized.onnx`（int8，118.3 MB），
   tokenizer 为 `tokenizer.json`（16.3 MB）。SHA-256 见 `MODEL_BOM.json`。
3. 非对称前缀（e5 官方用法）：
   - 查询侧：`query: ` + 文本
   - 文档/内容侧：`passage: ` + 文本
   前缀计入 `MAX_EMBED_TEXT_BYTES` 预算；查询缓存 key 仍为原始（截断后）文本，
   前缀在 embed 时添加。
4. 运行时 API：`ps_model::BertMeanPoolEmbedder`（原 `BgeSmallZh` 更名），
   提供 `embed_query` / `embed_passage` / `embed_passages`；
   `TextEmbedder::embed` 保持 raw 语义（无前缀，供 PoC/bench 与超长 guard）。
5. `TEXT_EMBED_DIM = 384`；文本向量平面 dims 随之变更。
   `image-vectors.bin`（CLIP，512 维）不受影响。
6. `VECTOR_MIN_SIMILARITY` 默认 0.55 → 0.60：e5 余弦分布与 BGE-zh 不同，
   0.55 下噪声行明显增多；该值待 E2E 实测重标（见审计报告）。
7. 旧 BGE 工件退役，但保留在 `_tmp/models/bge-small-zh-v1.5/` 作为回滚；
   `MODEL_FILE_CANDIDATES` 仍接受 `onnx_model*` 文件名，便于手工回滚。

## 必须重索引（breaking）

- 文本向量 512 → 384：旧 `vectors.bin` 打开会返回 typed `Corrupt`，
  引擎降级为 lexical-only；必须删除并重建。
- `CODEC_VERSION` 已为 3（Commit A），旧 tantivy 索引同样需要重建。
- query/passage 前缀非对称：查询向量只能与 passage 向量比较；
  自相似测试必须使用同侧前缀。

## 代价与风险

- 模型体积 118.3 MB（BGE 22.9 MB）；加载时间与常驻内存随之上升，
  session 仍按 TTL 卸载/按需打开。
- 官方 C-MTEB Retrieval：e5-small 59.95 vs BGE-zh 61.77（-1.82）；
  跨语言能力与百语言覆盖是主要收益。
- 短查询 CPU 约 2x（~5-7 ms 量级），查询侧仍在 ModelPool 单线程内完成。
- 384 维使向量扫描与 RAM 约省 25%。

## 验证

- `crates/ps-model/tests/text_embed_poc.rs`：维度、批量、长度分级、
  fp32/int8 对照、跨语言检索（英文 query → 中文 passage）。
- `ps-engine` 向量平面测试改为 `embed_query` 存储查询向量。
- E2E：全新索引 + 查询 p50/p95 + 资源占用，见 UAT 报告。
