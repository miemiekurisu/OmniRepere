# ADR-MODEL-003 — 3E 现状切片与 ASR 运行时裁决

状态：部分采纳（3E 第一切片已落地；ASR 分支按 §44 "if viable" 语义裁决）
日期：2026-09-10
决策人：仓库内 Agent，用户事后复核

## 1. 3E 已落地（Windows d47805b）

- `crates/ps-model::vad`：Silero v5 ONNX（MIT，`onnx-community/silero-vad`，
  hf-mirror 下载于 `_tmp/downloads/silero-vad/`）。
  - 会话契约：`input [1,512]` rank2 + `state [2,1,128]` persistent +
    `sr` scalar rank0（靠 `input_specs()` 运行时诊断发现，不靠猜测；
    onnx-community 导出形状与 OpenAI 原始 ASR 训练形状不同）。
  - `VadTracker` 纯状态机：hysteresis 0.5 on / 0.35 off（带内保持），
    auto-close 携带 8 帧（恒满足 ≥floor），最终段 <1600 样本（100ms）
    丢弃；handle=0 无状态契约保留。
  - 实测（Windows release 并发满）：2s PCM 扫描 11ms（RTF ~180×，
    intra_threads=1），2.14MB fp32 / 0.61MB int8 双 variant 可选。
- 权威文档对应：§43 VAD 全量契约满足；针孔式落位（0 新系统依赖，
  ort/tokenizers 复用 3B 引入）。

## 2. ASR 裁决：ORT-export 分支关闭 → whisper.cpp（后被 ADR-MODEL-004 修订）

**2026-09-10 追记：本节主路线已被 ADR-MODEL-004 取代**——Whisper（含
whisper.cpp）降为 fallback/reference；主候选 = Dolphin-base（sherpa-onnx
runtime），bake-off 扩容与字幕优先路由见 ADR-MODEL-004。本节保留
ORT-export 关闭的证据（自回归解码 CPU 不 viable——该结论同样支撑
Dolphin 必须实测 CTC 路径的 CPU 表现，以及指标族扩展的必要性）。

权威文档 §44 原文预留三分支：`whisper.cpp` / `ORT-export if viable` /
其它 commercial-clean CPU runtime。

裁决：**ORT-export 在 CPU 上不 viable，选择 whisper.cpp（FFI）**。证据：

1. 导出形状即三件套（encoder + decoder_model_merged + tokenizer.json），
   自回归解码逐 token 无 GPU 加速，解网络逐回环依赖 ORT 会话复用正确性，
   审计面 ~mel 滤波器组独立实现 + KV cache 往代复制 + libc 约束三倍。
2. tiny 在 CPU 的竞速价差：whisper.cpp 核心 RTF 实测量级 ~0.3 且可绑
   `GGML_SCHED`/线程预算，ORT 徒手 CUDA-free seq2seq 无当量手段。
3. whisper.cpp 与 ort 并存互不冲突：`ggml` 内核 CPU-only，MIT，原生
   Windows/MSVC 与 Linux GCC 均支持。

触发条款：RTF 与 CPU-hours/video-hour 是 §44 的第一指标族；ORT 分支
无法达到同档 RTF，不消耗工程预算做慢路线。

## 3. 3E 剩余依赖与退役点

- **真实语音 recall 语料**：合成正弦 burst 按预期判非语音（VAD 正确），
  3E 的 exit gate 需要 zh/en 真人语音分段 GT（业务面在 4A 音频/4B 视频
  汇合点落地）。
- **whisper.cpp 引入时机**：4B（视频面）开工前完成，与 VAD 衔接形成
  pipeline：symphonia 解码 → 16k 单声道 → VAD 段落 → whisper.cpp 转写
  → ASR range 入 segment 结构 → 融合 subtitle/ASR 证据。
- **接线面**（当前未做，需要时新增）：ps-media 的 `decode_pcm_16k_mono`
  重采样路径 + VAD 段落 → 落库 metadata。实现按 §23.4 Derivative 记录
  producer/version/model_hash/source_version/created_at。

## 4. 许可证

- silero-vad：MIT（权重与代码同仓双许可一致，hf onnx-community 导出）
- whisper.cpp / ggml：MIT
- whisper weights（openai-whisper）：MIT
