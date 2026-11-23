# Batch 3B 第一步 — BGE-small-zh-v1.5 运行时（crates/ps-model）

状态：Accepted
日期：2026-09-10
关联：ADR-EXEC-001（ModelPool=1 worker）、权威文档 §70 Batch 3A/3B

> **迁移（2026-11-23，ADR-MODEL-006）**：默认文本编码器已由
> bge-small-zh-v1.5（512 维）切换为 multilingual-e5-small（384 维，int8，
> query/passage 非对称前缀）。本 ADR 保留 BGE 运行时设计的历史依据；
> 维度、前缀、`VECTOR_MIN_SIMILARITY` 与重索引要求以 ADR-MODEL-006 为准。

## 决定
1. 运行时 = ort（=2.0.0-rc.13, download-binaries, intra_threads=1）；
   模型工件不进仓库，运行时从 `_tmp/downloads/...` 加载（无网络依赖）。
2. ps-model 提供 `TextEmbedder` trait + `BgeSmallZh` 会话：BERT 三输入
   （input_ids/attention_mask/token_type_ids）→ last_hidden_state
   mean pooling（mask 行）+ L2。仓库内纯逻辑全单测；
   会话路径用 `_tmp` 工件 gated PoC（模型缺失时 skip，不阻断 CI）。
3. 常量边界：BGE_SMALL_ZH_V15_EMBED_DIM=512（zh 版非 384），批 ≤16，
   文本 ≤4096B，序列 ≤512。工件许可（MIT weights / Apache-2.0 ort、
   tokenizers）在 Batch 3B exit 与 MODEL_BOM.json 一并复核。

## 已验证（Windows MSVC debug）
- ps-model 单测 6 项 + PoC 6 项全绿；
- 语义排序 sim 0.5023 vs 0.3324、padding 稳定性 <0.01 漂移、
  int8 ≈5.3ms/文本（smoke 量级）。
- 全仓 fmt/clippy(-D warnings)/tests 绿。

## 遗留（显式记录）
- Recall benchmark 与 fp32/int8 对照：见下方实测节（工程量级已定）；Benchmark 与向量后端选型归 Batch 3C。
- 平台 CI 矩阵验证 —— Batch 3B exit 前完成。

## 3C 前置约束（用户裁决：RAG 分片召回疑虑）
1. 向量召回是 lexical+fingerprint 之外的**补充平面**，任何阶段不得
   使分片召回成为唯一召回路径（双平面融合已由架构保证）。
2. **分片按标题/段落等结构边界切**，不使用固定长度滑动窗口；长文同时
   携带"整文向量 + 段落向量"两层投影。
3. Batch 3C 必须先建 ground truth recall 语料，用实测 Recall 评级，
   未达标即调整分片策略或降级为整文向量 —— 禁止拍脑袋上分片。

## 实测（Windows MSVC release, intra_threads=1, int8）
- 短查询文本（~10 tok, batch4）：3.2 ms/文本
- 长度分级 int8：20tok≈5.5ms(182docs/s) / 100tok≈18.2ms(55/s) /
  300tok≈57ms(18/s) / 500tok≈107ms(9/s) —— 顺序推理单线程
- fp32 对照（120tok,batch8）：58.7 vs 25.1 ms/文本（int8 快 ~2.3x）
- 结论：按 ModelPool 单线程串行,1M 短文 ~2.3h / 1M 满长文 ~30h ——
  索引期成本必须走 ContentIdentity 指纹复用与增量路径；查询期
  1 次 ~3-20ms 无感。长度分级数据打馅于 _tmp/bench-results。
