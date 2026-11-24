# ADR-MODEL-006 — 默认文本编码器切换为 multilingual-e5-small

状态：Accepted
日期：2026-11-23
关联：ADR-MODEL-001（BGE 运行时，历史设计）、ADR-VECTOR-001（补充平面纪律）

## 背景

原默认文本编码器是 `bge-small-zh-v1.5`（512 维，中文单语）。它在结构上
只服务中文，英文查询与英文正文没有可用的语义平面；BGE 的中英能力是两套
独立单语模型，不能靠调参得到多语言召回。

Pre-release 阶段允许删除旧向量并全量重嵌，因此这是切换模型的最低成本窗口。

## 决定

1. 默认文本编码器 = `Xenova/multilingual-e5-small`，ONNX int8，384 维。
2. 非对称前缀：查询加 `query: `，文档/passage 加 `passage: `；前缀由
   `BertMeanPoolEmbedder::embed_query` / `embed_passage` 内部添加，缓存键仍
   是截断后的原始用户文本。
3. `TextEmbedder` trait 不变；`ps-model` 把 BGE 专用会话泛化为
   `BertMeanPoolEmbedder`，维度与前缀参数化。
4. 工件名：`onnx_model_quantized.onnx` + `tokenizer.json`，放在模型工件根
   目录；`MODEL_FILE_CANDIDATES` 仍接受 `model_quantized.onnx` /
   `onnx_model.onnx` 以兼容手工放置的 fp32 副本。
5. 许可：权重与 ONNX 工件 MIT；`tokenizers`/`ort` 许可沿用既有复核。

## 迁移

- 文本 FlatStore 维度 512 → 384，**不做旧库迁移**：全新安装删除旧
  `vectors.bin` 后全量重嵌；开发/staging 由全新索引流程规避。
- `ps-vectors` 对维度不匹配返回 `VectorError::Corrupt`；`ps-engine` 为
  warn-and-continue（词法仍可用），这是已知缺口，不在本版做在线迁移。
- 视觉向量 `image-vectors.bin` 不受影响（vision tower 未变，按 modality 分区）。
- 旧 BGE 工件目录（`models/bge-small-zh-v1.5`）仅为历史缓存残留，不再被默认路径读取。

## 阈值

`VECTOR_MIN_SIMILARITY` 统一为 0.60（`ps-config`、`Stage.ps1`、`Package.ps1`
同一口径）。该值保留为跨模型的安全下限；e5 上真正起作用的旋钮是相对门限（见下）。

**2026-11-24 重标结论（已落地）**：在 318 条判定 × 133 个文档（42,294 对，
正例 276）上实测，e5 正例余弦 p5 = 0.778、p50 = 0.885，负例 p50 = 0.804、
p99 = 0.863、max = 0.914。也就是说 0.60 这个绝对下限在 e5 上 **形同虚设**
（0.60 floor 实测 TPR 1.000 / FPR 1.000）。真正起作用的过滤是相对门限
`max(floor, ratio * top1)`：

| ratio | floor | TPR | FPR | 每查询行数 |
|---|---|---|---|---|
| 0.90 | 0.60 | 1.000 | 0.728 | 97.1（旧值，等同于不过滤） |
| 0.95 | 0.60 | 0.982 | 0.242 | 32.8 |
| 0.97 | 0.60 | 0.946 | 0.134 | 18.6 |
| **0.98** | 0.60 | 0.909 | 0.080 | **11.4（采用）** |

落地方式：文本通道 `SEMANTIC_RELATIVE_RATIO_TEXT = 0.98`；CLIP 通道
`SEMANTIC_RELATIVE_RATIO_CLIP = 0.90` 保持不变（CLIP 余弦刻度与 e5 不同，
不共用同一 ratio）。`VECTOR_MIN_SIMILARITY = 0.60` 不改，仅作跨模型的安全下限。
证据：`crates/ps-model/benches/e5_threshold_probe.rs`，
日志 `_tmp/logs/e5-threshold-probe.log`。

## 质量与资源边界

- 中文检索（C-MTEB Ret）：e5-small 59.95 vs bge-zh 61.77（−1.8），语义只是
  补充平面，召回回退有界。
- 英文/多语：由“无”变为可用（en≈ja≈ko≈54–55 量级）。
- CPU：本机 int8 实测约 2× BGE 单文本成本；维度 384 降低 FlatExact 扫描与常驻内存约 25%。
- 语义平面仍是补充召回，不得成为唯一召回路径。

## 准入 Gate 现状

| Gate | 状态 |
|---|---|
| 1) CPU/延迟预算 | **已满足**（`crates/ps-model/benches/embed_cpu_bench.rs`，release/int8/intra=1：embed_query p95 6.13 ms、10 万×384d FlatExact 扫描 p95 130.19 ms、embed+scan p95 133.75 ms ≪ 800 ms） |
| 2) 判定集 recall | **已通过**（2026-11-24：R@5 0.997 / R@20 0.998 / MRR@20 0.812 / nDCG@20 0.860，延迟 p95 11.95 ms） |
| 3) 阈值标定 | **已完成**（见“阈值”一节：floor 0.60 保留，文本 ratio 0.98） |
| 4) RAM/存储预算 | 384 维已落地 |
| 5) 许可/SBOM | MIT 已入目录；`cargo deny`/SBOM 全量复核待发布门 |

## 明确不做

- bge-m3（568M，破 CPU/RAM 预算）。
- 中英双模型常驻。
- 非商用许可模型。
- GPU 推理或自训练。

## 回退

若 E2E 判定集显示中文召回不可接受，回退路径是 `multilingual-e5-base`
（768 维，中文≈持平）或 `bge-small-zh-v1.5`（512 维，牺牲多语言）。两者都
只改模型目录与维度常量，`TextEmbedder` trait 不变；任何回退同样要求删除
`vectors.bin` 并全量重嵌。