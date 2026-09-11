# ADR-MODEL-005 — Multilingual Dense Vision (Batch 3F, Embedding lane)

状态:比选数据交用户裁决(2026-09-11)
依据:权威文档 §70A「图片视觉理解与渐进式深度索引」(用户全文收录)
先行记录:中国-CLIP 导出、跨语言 A/B 证据与方法

## 1. 决策面

L2 (Deep Multilingual Vision) 的稠密图文 embedding 模型在三个候选间
选型(权威文档 §18 指标族):速度、资源、效果三面数据落地于
`_tmp/bench-results/embed-ab-3f.md`(45 真实照片 ×10 意图 ×6 语言 +
2 负意图;ORT CPU 单线程;GT-free 可比指标 + 文件名抽查)。

| 项 | EMB-A SigLIP-M | EMB-B M-CLIP | EMB-C Chinese-CLIP |
| --- | --- | --- | --- |
| img_embed p50 | 49.7 ms | **13.3 ms** | 35.6 ms |
| q_embed p50 | 16.2 ms | **7.9 ms** | 10.2 ms |
| ONNX 体积 | 1483 MB | 892 MB | 754 MB |
| RSS steady→peak | 1889→2250 MB | 1188→1359 MB | **1034→1177 MB** |
| xlang 一致性 | 0.409 | **0.700** | 0.316 |
| sharpness | 0.052 | 0.056 | 0.078 |
| negmax(噪声底,越低越好) | **0.083** | 0.246 | 0.419 |

推荐(供用户判定):**EMB-B 主力(速度/多语一致性/资源三面领先);
EMB-A 作为 quality lane 备选;EMB-C 退出 L2 多语主力**(非中文塔,
但保留为中文向 fallback/L3 候选)。

## 2. 许可核算(License Gate 预核)

- EMB-A `google/siglip-base-patch16-256-multilingual`:Apache-2.0
- EMB-B `sentence-transformers/clip-ViT-B-32-multilingual-v1`:Apache-2.0
  (文本塔 = multilingual DistilBERT,M-BERT 50+ 语言;Dense 768→512
  rebuffless linear,无 bias,identity 激活 — `2_Dense/model.safetensors`)
  + `openai/clip-vit-base-patch32`:graph/weights MIT
- EMB-C `OFA-Sys/chinese-clip-vit-base-patch16`:Apache-2.0
- 均声明可商用;正式冻结前 Model BOM + 权重 sha256 复核(§Gate)。

## 3. 工件事实(已导出至 _tmp,sha256 前缀)

- cclip vision 345d8…(先前 slice:`81d6dfa9…`)/text `ac9cba8a…`
- mclip text_tower.onnx(本次长验证,base 层 DistilBERT,M-BERT 词表 119547)
- siglip-m vision 354MB / text 1059MB(XLM-R LB 级文本器是重源)
- SigLIP preprocess 官方配置 = 256 直方 resize(无中心裁),mean/std=0.5
- 导出脚本 `_tmp/scripts/export_emb_bake.py`;基准 `_tmp/scripts/emb_ab.py`

## 4. 方法与统计校验注意

- 采样与 ps-ocr-bench 同源(确定性 stride;45 张)。
- 指标不含真人标注 GT;xlang/sharpness/negmax 为跨模型可比量;
  文件的"语义正确"最终判据 = 用户对抽查名单的人工判定。
- cclip 的 tokenizer/vocab 经与 torch 参考对齐(|Δcos|=0.0,先前 slice)。
- 单线程 batch=1 是索引 lane 的姿态;ModelPool(1 worker)下同几何。

## 4b. L1 DET A/B(2026-09-11 补,数据落档)

- COCO val2017 稀有+高频分层子集 270 图 / 2526 GT(层间严格分层,
  稀有 12 类),ORT CPU 单线程,类感知 IoU0.5,三置信档。
- **DET-B YOLOX-Nano 三面胜**:img p50 **6.5ms** vs 13.7ms;
  P@0.35 **0.720** vs 0.512;Recall 打平(0.30/0.30);稀有类召回
  **0.406** vs 0.281;RAM/体积同量级(110 vs 120MB;3.7 vs 3.8MB)。
- DET-A NanoDet 仅在小目标召回 +3pt(0.182 vs 0.149),不翻盘。
- 按 §17 Gate 候选:**DET-B 首选**;附带工程事实:YOLOX 官件 =
  BGR 0-255 letterbox(pad114)+ 图内无 decode(Rust 侧手工
  grid decode);NanoDet zoo 件 = 变形缩放 + 权重作图输入(需常量
  折叠)。完整表与 sha256:`_tmp/bench-results/det-ab-3f.md`。
- VLM(InternVL3.5-1B vs Qwen3-VL-2B)仍受 runtime 决策前置阻塞。

## 5. 后续批次

- DET-A/B(NanoDet-Plus-m-320 vs YOLOX-Nano-416)单独 ADR(pd宝库 Canon
  在 §17 指标族;需要 GT 子集时引入 _tmp 通用 COCO 验证子集,不进仓)。
- VLM(InternVL3.5-1B vs Qwen3-VL-2B)预研受阻驾驶舱:需要 LLM 解码
  runtime(llama.cpp c-api 或 ORT-GenAI),预算与跨平台策略单列评审。
- L2 store 工程:待用户裁决后按 EMB-x 选择 wiring(第二 FlatStore、
  photo 检索 lane、Governor 预算、BGE/CLIP 空间严格分离)。
