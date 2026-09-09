# Batch 3B 第一步 — BGE-small-zh-v1.5 运行时（crates/ps-model）

状态：Accepted
日期：2026-09-10
关联：ADR-EXEC-001（ModelPool=1 worker）、权威文档 §70 Batch 3A/3B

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
- Recall benchmark 与 fp32/int8 对照、daemon 接线与 ModelPool 调度、
  平台 CI 矩阵验证 —— Batch 3B exit 前完成。
