# ADR-MODEL-004 — ASR bake-off 扩容与媒体语音证据路由

状态：采纳（候选集与路由架构定案；集成实现押 Batch 4B 窗口）
日期：2026-09-10
上位文档：§43 VAD / §44 ASR / §46 视频面；取代 ADR-MODEL-003 §2 的
"whisper.cpp 为主路线"提法（Whisper 降为 fallback/reference）
决策人：用户裁决（Dolphin 建议）+ Agent 事实核验

## 1. 事实核验记录（2026-09-10，Agent 独立验证）

- DataoceanAI/Dolphin README：base 0.1B 可用；40 东部语言 + 22 中文方言；
  代码与权重 Apache-2.0；E-Branchformer encoder + joint CTC-Attention
  （decoder = 标准 Transformer，**attention 解码仍自回归**，CPU 端速度
  优势必须实测，不采信"非自回归=快"）；内建 ASR/VAD/segmentation/LID；
  2026-05 CN-Dialect 系列更新并支持 word timestamps（ASR range 精度关键）。
- k2-fsa/sherpa-onnx README：Dolphin-base VAD+ASR WASM demo 已上线；
  Rust/C API；Windows/Linux/macOS x64+arm64；同时集成 Silero VAD、
  SenseVoice、Moonshine tiny(en)、Whisper、Zipformer/Paraformer。
  sherpa-onnx 本体 Apache-2.0。
- Moonshine streaming checkpoints（MIT，~34M/语言）：官网宣称含
  Mandarin zh-tiny，但 sherpa-onnx 侧当前仅见 en tiny——zh 路线
  进入 A/B 前须以官方下载物核实。
- SenseVoiceSmall（234M，5 语言）：参数量≠CPU 成本的例证（用户论点，
  与我方 Whisper ORT 结论一致：成本在解码结构不在参数）。

## 2. 候选集（bake-off 定案）

| 候选 | 参数 | 语言 | 解码 | 许可 | 定位 |
|---|---|---|---|---|---|
| Dolphin-base | 100M | 40 语+22 方言 | joint CTC-Attention | Apache-2.0 | **A（主候选）** |
| Moonshine Tiny Streaming | 34M/语 | 单语言 checkpoint | streaming | MIT | A/B（语言路由后 specialist） |
| SenseVoiceSmall | 234M | 中英日韩粤 | encoder 并行 | 逐卡核查 | B（CJK 质量挑战者） |
| Whisper tiny | 39M | 99+ | 自回归 seq2seq | MIT | Reference/fallback |

- Runtime 主路线：**sherpa-onnx**（Rust API 原生集成候选；其 C/C++ 库
  在 4B 引入时过 §38 依赖审查——维护活跃、Apache-2.0、无云端依赖，
  但须审计传入模型的边界与线程/内存预算面）。
- Fallback 保持 whisper.cpp（ADR-MODEL-003 §2 的 ORT-export 关闭结论
 不变，"自回归在 CPU 不 viable"的证据继续成立）。
- bake-off 指标族（取代 §44 三指标族）：
  ```text
  Audio Search Recall@K      ← 第一质量指标
  Keyword Recall / NE Recall
  Timestamp accuracy（ASR range 对齐误差）
  WER/CER
  RTF
  CPU-seconds / speech-hour、/ video-hour
  peak RSS、model resident RSS
  load/unload latency
  index bytes / media-hour
  ```
  理由：检索场景里 "I'll be back" vs "I will be back" 记 WER 差但
  检索可成；WER 不是唯一指标，NE/关键词漏检对 Personal Search 伤害更大。

## 3. 媒体语音证据路由（架构级，优先级高于模型选型）

```text
Video → 有字幕（embedded/.srt/.ass/.vtt）→ 直接索引字幕证据
        └ 无字幕/字幕空洞 → VAD(Silero) → speech segments → ASR 补洞
Audio → VAD → speech segments → ASR
```

- 字幕优先：10TB 电影库 CPU-hours 可能量级下降（幅度由真实媒体库测）；
  字幕证据与 ASR 证据共用 segment 结构（§23.2），producer 版本区分。
- 语言路由（不默认上独立 LID 模型）：
  1. subtitle language → 2. media metadata → 3. 前段语言 →
  4. 文件名/路径提示 → 5. 模型自带 LID（Dolphin 两级语言令牌）→
  6. 仅不确定时独立音频 LID（候选 speechbrain voxlingua107 ECAPA，
     84.5MB，暂不引入）。
- Track-level language state cache：音轨首 30~60s speech 定语言，
  后续 segment 直接路由；重触发条件 = ASR confidence 崩塌 / script
  令牌突变 / 显式语言切换提示。每 segment 跑 LID 的方案否决。

## 4. VAD 决议

- Silero 保留（ADR-MODEL-003 §1 契约不变），职责独立第一。
- 后续 A/B：Silero VAD vs Dolphin native segmentation；判据
  missed-speech / false-speech / CPU / 段碎化 / Audio Search Recall。
  赢者留下，输者退役——当前不做二删。

## 5. 抽象契约（4B 引入时落地）

```rust
trait AsrBackend: Send + Sync {
    fn transcribe(&self, pcm16k: &[f32], lang: Option<LanguageTag>)
        -> Vec<AsrSegmentResult>; // text + [start,end] + confidence
}
```

- backend 可插拔（sherpa-dolphin / moonshineZ / whisper.cpp），模型包
  = 模型文件 + tokenizer + 语言路由描述（§23.4 Derivative：producer、
  version、model_hash、source_version、created_at 必录）。
- 解码与调度走既有 QueryPool/ParserPool/ModelPool 预算，不新增无界
  并发；媒体索引用 MaintenancePool。

## 6. 分期落位

- Batch 3E（本窗口）：VAD runtime（已完成 d47805b）+ 本 ADR 定案；
  Dolphin/Moonshine/SenseVoice 工件暂不引入。
- Batch 4B（视频面）：sherpa-onnx 依赖审查 → Dolphin-base 工件下载
  （_tmp/downloads）→ AsrBackend trait + bake-off（含 4B exit gate：
  Audio Search Recall@K）。
- 字幕面：依赖 4B 的 mkv/容器字幕抽取；外挂 .srt/.ass 文件面可先行
  （文件 kind 归 subtitle → 直接入 content 索引，无模型依赖）。

## 7. 许可证状态

- Dolphin：代码+权重 Apache-2.0（MODEL_BOM 记 weights sha256）
- sherpa-onnx：Apache-2.0
- Moonshine streaming：MIT（官方 docs 口径；引入前以工件 LICENSE 复核）
- SenseVoice：模型逐卡核查（未过前不进 BOM）
- whisper：MIT（沿用）
- speechbrain voxlingua107：Apache-2.0（暂不引入）

## 8. 进入产品线（2026-09-10 追记，用户裁决）

- **裁决**：Dolphin-base + sherpa-onnx CTC 分支正式进产品线；权威文档
  §44 / Batch 3E 已按本 ADR 修订（Whisper 降 fallback）。
- **Windows 实测（sherpa-onnx-offline CLI，2026-09-10）**：
  - 中文说话 5.6s clip：RTF ≈ 0.025（2 线程）；模型载入 0.43s；
    16 token timestamps 全覆盖；peak RSS 182MB。
  - 歌声+伴奏 60s 段（张信哲《一个人沉默》24bit flac→16k mono）：
    RTF ≈ 0.053；89 字级 timestamps 覆盖全时轴；peak RSS 403MB
    （60s 特征驻留明显）；检索级关键词（眼泪/寂寞/遗憾/画面/触动）
    全部在场，唱歌场景存在可预料 CER 混淆（subtitle-grade vs
    search-grade 分界与 §2 指标族一致）。
  - 线程缩放饱和快（1→2 线程最优，4 线程持平）→ 索引配置 2 线程。
- **Crate 落地**：`crates/ps-asr`（本批提交）：
  - runtime LoadLibraryExW(BIN 特搜索)/dlopen 加载器，无 import-lib
    绑定；缺失/损坏 runtime = 结构化 `AsrError::{NotFound, Corrupt}`。
  - 输入面 bounded：validate（文件存在/线程≤4）+ check_bounds
    （[1600, 960_000] 样本、采样率 [8000,96000]、有限值）先进后出
    FFI；wav 解析器纯 std、逐字节 bounds-check。
  - sherpa 侧对 corrupt ONNX 抛 C++ 异常 abort 宿主——按
    shipped-artifact 契约约束（模型包 sha256=MODEL_BOM 校验，用户
    媒体永不直接进 c-api）；integration 用子进程隔离验证。
  - 集成 5/5 绿（0.wav 中文参考 + 60s 真歌 + 结构化错误 + 子进程
    边界）；单测 7/7 绿（config bands / utterance bounds / wav 解析
    边界）。工程审计 `_tmp/audit/ps-asr/20260910.md`。

## 9. Batch 3E exit 证据（2026-09-10 追记，工程完成时写入）

- **切片落位**：
  - 3E-3a：`ps-media::audio::decode_to_mono_f32`（symphonia 流式解码
    → 单声道均值 → 线性 16k 重采样 → cap 60s；等率精确直通、末帧
    hold、坏包预算 64 连发、中途变速停止）。commit `eee2e8d`。
  - 3E-3b：engine speech lane —— `VadBackend` 门面（平台门面规则）+
    `SpeechPlane { vad Mutex, asr Arc }` + `open_speech` 装载
    （PS_ASR=0 门 / 工件缺席 = lane 关，零会话成本）+ content 检索
    segment docs。commit `69bffc0`。
- **性能（doc §13，固定机 Windows x64）**：
  - 批量 10 × 60s 真歌片 RL: wall 19.39s / 600s 音频 → **lane RTF
    0.0323**（完全链路 decode+VAD+ASR，139 segment docs；单模型
    front-end 证据 0.053 之上提速来自 warm cache）。
  - 并发：2 root indexer × 2 线程共享一 plane，8/8 窗口恰一次，0
    fault，join 边界证明无死锁（fake-plane contension 注入 8ms）。
  - 检索：真歌 slice 经全链路后歌词关键词（沉默/寂寞/眼泪/彼此
    union ≥1）内容索引可达；spoken 参考件 ≥1 均成功；30s 数字静音
    保持 metadata-only 且 0 故障（负样本）。
- **测试落幅**：ps-engine 117 lib tests + 2 真件 scenario +
  rtf-smoke（10×60s）；ps-asr 集成 6/6；ps-media 24/24。
- **track 级语言缓存评估（§5 A/B，3E 内处置）**：Dolphin c-api 每
  窗自带 LID（AsrText.lang）；3E 窗口粒度小（VAD 段），跨窗抖动未
  实测出影响（ song/spoken 语料 lang 均 zh）；track 级缓存权益留
  4B bake-off 窗口再议（Moonshine/SenseVoice 对比时统一评估）。
- **已知限额（非 solving gap）**：opus 解码缺席（symphonia 特性集）
  → Unreadable 降级；ffmpeg bootstrap = ADR-DIST-001；线性重采样
  非整数比混叠为 ASR/VAD 特征级可接受（文档化）。
