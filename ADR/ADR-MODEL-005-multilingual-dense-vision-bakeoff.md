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

## 1a. EMB-B(M-CLIP) Windows 真库试跑(2026-09-11,用户裁决后)

- 用户裁决:EMB-B = M-CLIP(sentence-transformers
  `clip-ViT-B-32-multilingual-v1`,即 M-CLIP/M-BERT-Base-ViT-B 全
  管线 540MB onnx;图塔 = CLIP ViT-B/32)。
- 工件落位(Windows `_tmp/downloads/emb-b/`):
  - `mclip_text_st.onnx`(sentence-transformers 官方导出,仅 BERT
    last_hidden_state;**导出缺口:Pooling + Dense 未 bake**,Rust 侧
    补 mean-pool(mask)+ Dense 768→512(2_Dense/model.safetensors
    linear.weight,no bias,Identity act))+ tokenizer.json。
  - `clip_vision.onnx`(Xenova CLIP ViT-B/32 vision,契约 = shortest
    224 resize + center crop + /255 + CLIP mean/std,输入
    pixel_values[1,3,224,224] → 512)。
- 真库连读验证(上海野生动物园 7 张,与 §4c-w2 同景):
  - **L1 闭合类错标被 M-CLIP 拉回**:camel 图(top 骆驼 0.301,L1
    horse 0.86)、leopard 豹(top 豹 0.275,L1 giraffe 0.76)——
    §4c-w2 cross-check 假设正面命中 2/3。
  - 风景照(L1 无概念)被 房子 0.225 补回语义。
  - bird 图 top 鸟 0.266 ✓。
  - zebra 图 top 长颈鹿 0.262 与 gemma 判官相左(zebra 0.247 第 3);
    判别力弱点暴露。
- 观察结论(product shaping,不改裁决):M-CLIP 中文词检索可用,
  词间 cos 差 ~1-4pt、前 2-3 名常有换序;适合作为「模糊召回层」,
  精确类确信不达 stereotype 级;L2 FlatStore wiring 后仍需
  top-k→重排/门槛设计(ADR §18 xlang 0.700 对应的瓶颈)。
- 缺口(3F-L2 wiring 时处理):
  1. sentence-transformers onnx 官方导出不含 pooling+Dense——
     生产 Rust runtime 要么手写 mean-pool+Dense(已实证),要么把
     Dense 常量折叠进 onnx(导出脚本处理)。
  2. 图塔输入尺寸/mean-std 与 M-CLIP 对齐验证(官方 preprocess =
     224 shortest + center crop,已按此实现)。


## 2. 许可核算(License Gate 预核;2026-09-11 按卡片+源仓复核,用户要求)
| 件 | Code | Weights | 商用/再分发 | 来源核验点 |
| --- | --- | --- | --- | --- |
| EMB-A SigLIP-M (HF 卡) | Apache-2.0 | Apache-2.0 | 允 | HF cardData.license=apache-2.0 |
| EMB-B 文本塔 (sentence-transformers) | Apache-2.0 | Apache-2.0 | 允 | HF card;Dense(768→512,无bias)附 `2_Dense` |
| EMB-B 图像塔 (openai/clip-vit-b-32) | MIT | MIT(随仓) | 允 | GitHub repo license=MIT;HF 卡未标 license → 依仓 MIT-LICENSE 覆盖,冻结前按 OpenAI 发布条款终核 |
| EMB-C Chinese-CLIP | **MIT**(源仓 GitHub license + MIT-LICENSE.txt,含 open_clip 段) | 与仓同族 | 允 | **纠正:此前误记 Apache-2.0** |
| DET-B YOLOX(代码+官方 ckpt) | Apache-2.0 | Apache-2.0 | 允 | repo license=Apache-2.0(官方 release 权重;第三方归类一致),冻结前按 release 页终核 |
| DET-A NanoDet(opencv zoo) | Apache-2.0(源仓 RangiLyu/nanodet) | Apache-2.0(zoo) | 允 | repo license=Apache-2.0 |
| VLM-A InternVL3.5-1B | HF 卡 Apache-2.0(源仓显示 MIT — 以主发布卡为准,冻结时打 BOM 双注) | Apache-2.0 | 允 | HF cardData.license=apache-2.0 |
| VLM-B Qwen3-VL-2B | Apache-2.0 | Apache-2.0 | 允 | HF card |

- 全部候选许可栈与本项目 GPL-3.0-or-later 单向兼容(Apache-2.0/MIT
  均可入 GPL 工程;权重作为独立许可数据携带,不被 GPL 传染)。

## 2b. 维护活跃度(用户要求;冻结前持续的维护债评估)

| 仓 | 最后 push | 状态判读 |
| --- | --- | --- |
| Megvii YOLOX (DET-B) | 2025-06 | ~15 个月无提交 — 成熟冻结型;架构稳定,演进停步(接受:换型即重走 A+B) |
| RangiLyu nanodet (DET-A) | 2024-08 | ~2 年无更新 — 同为冻结型 |
| OFA-Sys Chinese-CLIP (EMB-C) | 2026-03 | 活跃(2022 合入 HF transformers,随 HF 生态维护) |
| openai/CLIP (EMB-B 图塔) | 2026-03 | 仓活着,但权重自 2021 冻结 — 无演进预期 |
| HF transformers(SigLIP/ChineseCLIP/M-CLIP日常载装) | 持续 | 生产维护真正在后端 runtime 依赖 tfm/ORT — 高活跃 |
| OpenGVLab InternVL / Qwen3-VL | 2025-09 / 2026-01 | 双都活跃 |

- 属实风险:**DET 两条线演进已停**(好:无 breaking;坏:无改进)。
  缓解 = 70A §4 的"runtime 可独立替换"约束(检测器仅接
  CanonicalObjectConcept 接口);EMB 三条线依赖 HF 生态(活跃),
  占位维护债低。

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



## 4c. Look-once 终选面板(2026-09-11;应用户要求扩至 8 候选并给出终选)

用户候选:D-FINE-S(权重齐备)+ 追加 RTMDet-S/Tiny、D-FINE-N/M、
PicoDet-S-416(YOLOX-Nano 作速度锚,NanoDet 退为参考)。

契约(全部经原生管线对拍核证):
- D-FINE:RGB squash 640 双线性,/255 + ImageNet mean/std;300 定长 query
  每 query 取最佳类;无 NMS。
- RTMDet(meshonnx mmdeploy):BGR letterbox pad114 640,(x-mean)/std
  (mmdet mean/std);图内 NMS 0.65+top100。
- PicoDet-S-416(官方 inference tar + paddle2onnx):RGB squash 416
  CUBIC,/255 + ImageNet mean/std;scale_factor 输入=[416/H,416/W]
  (图内除法);图内 MultiClassNMS 0.5,score>=0.3,top100。

结果(270 图,COCO val 子集,同上协议;两锚点 YOLOX/NanoDet 复跑一致):

| 模型 | P@0.35 | R@0.35 | R@0.25 | P@0.50 | rare | small | ms/img | MB | RSS |
|---|---|---|---|---|---|---|---|---|---|
| YOLOX-Nano | 0.720 | 0.298 | 0.344 | 0.821 | 0.406 | 0.149 | 6.6 | 3.7 | 110 |
| RTMDet-S | 0.600 | 0.483 | 0.577 | 0.817 | 0.500 | 0.337 | 55.1 | 40.3 | 225 |
| RTMDet-Tiny | 0.593 | 0.435 | 0.542 | 0.845 | 0.531 | 0.285 | 44.2 | 22.3 | 180 |
| PicoDet-S-416 | 0.581 | 0.395 | 0.482 | 0.795 | 0.500 | 0.229 | 13.1 | 5.0 | 128 |
| NanoDet(参考) | 0.512 | 0.302 | 0.395 | 0.787 | 0.281 | 0.182 | 14.0 | 3.8 | 121 |
| D-FINE-M | 0.399 | 0.287 | 0.330 | 0.599 | 0.375 | 0.224 | 83.5 | 78.9 | 417 |
| D-FINE-S | 0.384 | 0.430 | 0.501 | 0.609 | 0.469 | 0.345 | 53.1 | 41.5 | 339 |
| D-FINE-N | 0.339 | 0.355 | 0.412 | 0.584 | 0.500 | 0.256 | 30.1 | 15.5 | 179 |

- 用户排行 claim 核验:RTMDet-S=质量王 ✓;D-FINE-S/N/M=CPU 不友好 ✗
  (精度平台整体低于 RTMDet/PicoDet 族,且 CPU 耗时/RSS 高出 2-9 倍);
  YOLOX=速度锚 ✓;RTMDet-Tiny 全面压制 D-FINE-N ✓;新增 PicoDet
  = 效率之星(13ms/5MB,R@0.35 较 YOLOX +32pt)。
- 提案(待用户裁决):质量锚=RTMDet-S;均衡/默认=RTMDet-Tiny;
  速度优先=YOLOX-Nano 或 PicoDet-S-416;淘汰=D-FINE 全系与 NanoDet。

**用户裁决(2026-09-11):L1 检测器 = PicoDet-S-416(效率优先:5.0MB/13.1ms,
R@0.35 较 YOLOX +32pt,rare 0.5 同档,图内含完整 NMS — Rust 侧契约最简:
image[1,3,416,416] + scale_factor[1,2] → [100,6]+[1])。
质量锚(RTMDet-S)与均衡档(RTMDet-Tiny)作为后续升级候选封存。

### §4c-w1. L1 wiring 落地(2026-09-11,Batch 3F)

- `ps_model::det::PicoDet`:elected-artifact runtime(契约见上,
  RGB squash 416 CatmullRom + /255 + ImageNet mean/std;scale_factor
  [416/H,416/W] 图内除法;edge/NaN/label 全 guard;min_score 每调用
  clamped,无共享状态)。
- engine:`PS_L1=0` 门 + `PS_L1_MODEL_DIR` 覆盖;工件位
  data_dir/model/picodet/picodet_s_416.onnx;ModelPlane.det
  (Mutex,单线程 ModelPool 语义)。
- photo lane 重构 photo_segments():** 单次解码 → OCR 与 L1 双读**
  (fan-out per 70A §18);OCR 失败不阻断 L1,反之亦然;concept 段
  `en zh score`(canonical label + 中文 alias + 分数),每类一条
  最高分,进 lexical seg-doc/textstore;**向量平面语义零漂移**
  (embedded bytes = OCR slice only,cap parity)。
- config:`l1: bool` + `l1_min_score: f32`(NaN-safe clamp);status
  计数器 `l1_errors()`。
- 契约测试:ps-model 10 项(含真工件 smoke:0.903/0.690/0.684 与
  native 基线 Δ<5%)+ engine 双分支 photo_lanes 测试(det live →
  concept 段落地,无向量行,det absent → 3F 前语义不变)。
- 后续(§5):concept 独立店(ObjectInformation/IDF)→ L2 深度视觉
  (D-FINE/RTMDet-S/EMB lane)→ 校准与 Sternberg 门槛。

### §4c-w2. L1 真库盘检与闭合类缺口(2026-09-11,Windows 真件实录)

- 环境:Windows 真照片库抽检 8 张(4608×3456 相机 JPEG);PicoDet
  release/2 线程(含 ORT 初始化摊销)~270ms/张,在 70A §18 预算内;
  gemma4:12b(chrismac-mini:11434,ollama)作外部视觉判官。
- 结果:6/8 命中合理(zebra 0.94、bird 0.83/0.67、person 0.79、
  horse 0.86≈camel;风景照无误报);性能与等产品级可用。
- **缺口(记录在案,不改本 ADR 既有裁决)**:COCO-80 闭合类导致
  「最近类错标」——camel→horse(0.86)、leopard→giraffe(0.76);
  gemma 两轮独立确认 leopard 纹样。判据:高置信≠类正确;L1 分数
  表达的是「80 类里最像的那类」,不是开放词表语义正确性。
- 处置方向(供 §5 L2 wiring 时裁决,不动 70A 单价):L1 分数与类
  id 分离存证(concept 行携带 raw score,不做类级折叠硬承诺);L2
  embedding lane(EMB-B)做 cross-check 第二读(五点:camel/leopard
  类内高频误标应被 L2 相似度拉平);L3 VLM 抽检作为纠偏后台任务
  (非索引主路径, trusting 211s/张 的实测预算);harm band:错标
  concept 行进 lexical store 属检索噪声(词形存在但语义漂移),
  不产生假阳性正文行——70A「渐进式深化」框架容忍。
- 工件与现场:_tmp/downloads/det-bench/picodet_s_416.onnx(BOS
  third_engine w/后处理版,与 ADR-MODEL-002 sample1.jpg fixture
  sha256=f7cc21fd… 对拍),判官对话记录 _tmp/bench-results/l1-shanghai-zoo-20260911.md。

## 5. 后续批次

- DET-A/B(NanoDet-Plus-m-320 vs YOLOX-Nano-416)单独 ADR(pd宝库 Canon
  在 §17 指标族;需要 GT 子集时引入 _tmp 通用 COCO 验证子集,不进仓)。
- VLM(InternVL3.5-1B vs Qwen3-VL-2B)预研受阻驾驶舱:需要 LLM 解码
  runtime(llama.cpp c-api 或 ORT-GenAI),预算与跨平台策略单列评审。
- L2 store 工程:待用户裁决后按 EMB-x 选择 wiring(第二 FlatStore、
  photo 检索 lane、Governor 预算、BGE/CLIP 空间严格分离)。

## 6. VLM runtime A/B(2026-09-11 实测,用户要求的 2 栈比选)

候选模型 = Qwen3-VL-2B(HF 卡 Apache-2.0,gguf 与 official onnx
双生态)。同一张 zoo 图(DSC01003 zebra thumb)+ 同一 prompt 两条
栈均在 Windows x64 CPU 实跑。

### 栈 A — llama.cpp(mtmd c-api)

- 件:官方 release `llama-b10909-bin-win-cpu-x64.zip`(**17.6MB 自
  包含**,无外部 dll 链)+ `ggml-org/Qwen3-VL-2B-Instruct-GGUF`
  Q8_0(1.75GB)+ mmproj Q8(424MB);总 ~2.24GB。
- 实测:mtmd 图编码 4.7-5.5s/图;单图 cold 进程 wall 21-43s(含
  load);热进程下 prompt 处理与解码同量级;`n_threads=8` 默认(产
  品侧需锁 2 thread budget)。
- 正确性:raising leopard 图答 "A cheetah lying on the ground."
  (猎豹/花豹同族,与 gemma 判官 leopar d一致)、camel 图 "A group
  of camels..."、bird 图 "A white crane with black wings..." —
  三方(stack A/B/gemma)全部闭环。
- 工程:MIT;c-api = llama.h + mtmd.h(主干持续演进);Rust FFI 与
  ps-asr 平台门面同构(LoadLibrary + 手写 extern,无 bindgen 硬
  依赖);模型生态 = GGUF 单文件化;InternVL/Qwen 全系覆盖。

### 栈 B — ORT-GenAI(ort_genai_c)

- 件:官方 release `onnxruntime-genai-0.15.2-win-x64.zip`(**3.1MB
  仅 genai.dll+头,不捆绑 onnxruntime.dll**)+ onnxruntime
  1.30.0 wheel 级匹配(版本精确绑定)+ `onnx-community/
  Qwen3-VL-2B-Instruct-ONNX` cpu-int4-rtn-block-32 bundle
  (~1.36GB;embedding/text/vision 三 onnx + genai_config)。
- 实测:load 3.6-4.6s + prompt(vision)6.1-12.3s + 解码 12-20
  tok/s(0.8-1.5s/答案);热进程比 A 轻得多。
- 正确性:同一三图与栈 A 逐字对齐(cheetah/camels/crane)。
- 工程:MIT;c-api surface 完整但**版本漂移大**(0.13→0.15 API 断
  两次,python binding 连续改 factory);**InternVL 不在
  supported-now 矩阵**(Qwen language+vision 在列);模型 bundle
  必须官方 builder 产出(转换需 torch 依赖);Windows 侧还需随包
  携带精确版本的 onnxruntime.dll(运行时绑定成本)。

### 结论(建议,待用户裁决)

- **栈 A(llama.cpp mtmd c-api)优先**:自包含 17.6MB、无 dll 版
  本地狱、GGUF 模型面覆盖 Qwen3-VL + InternVL 双候选、c-api 稳
  定性与 ps-asr 门面模式同构、MIT。
- 栈 B 收录为后备:热进程吞吐占优(int4 lighter + 更快 decode)、
  但版本绑定/官方 builder 依赖/InternVL 缺席三项使其不适合作为
  主 lane;若产品走 Qwen-only 且静态 Windows ML 集成路线,再复评。
- 共同注意:两栈模型剂量 ≥1.3GB,80A「重模型不阻塞初始索引/按
  计算收益调度」必须落实为 DeepVisionScheduler 冷加载/卸载 + RSS
  目标;L3 抽检 lane 全部走 MaintenancePool,不与索引主路径争核。

### 6b. SmolVLM2-256M(OpenVINO INT8 WOQ)实测(2026-09-11 用户指定)

- 工件:`echarlaix/SmolVLM2-256M-Video-Instruct-openvino
  -8bit-woq-data-free`(optimum-intel/NNCF 导出,252.3MB 总量,
  WOQ data-free int8;Apache-2.0 系)。同 4 图 zebra 栈对齐测试。
- **运行时事实(判定性)**:openvino-genai **2025.4→2026.3.1 全系
  VLMPipeline 注册表不含 smolvlm 类型**(直接 Unsupport)——
  openvino-genai C 核路径(自家表 0.482s E2E/63.9 tok/s 的口径)
  目前跑不起来;唯一可跑路径 = optimum-intel
  (OVModelForVisualCausalLM,transformers v5 驱动,还需
  torchvision+num2words,且 repo 预处理 config 与 v5.5.4 存在
  image_processor_type 解析兼容点)。
- Windows x64 CPU 实测(transformers/optimum 驱动,4 图同一栈):
  - load 4.35s;**prompt(视觉预处理)0.40-0.55s**(用户表 TTFT
    0.247s 同量级×2,含 transformers 层开销)
  - **decode 0.5-1.1 tok/s**(vs 用户表 63.9 tok/s —— 口径差 =
    genai C 核不可跑,实际只能走 python 驱动)
  - 每 token 8-9 张答案 3-9 tokens 即 EOS:答案全部正确
    (zebra/camels/bird/cheetah)但**无细节深度**(1 句 ~4-9 词)
- 结构对比(同 4 图;2B 栈答案质量显著更深——
  「crane with black wings on brick path」级 vs SmolVLM
  「A bird」级)。

| 栈 | 模型 | bundle | load | TTFT(prompt) | decode tok/s | 质量档 |
|---|---|---|---|---|---|---|
| OpenVINO optimum | SmolVLM2-256M int8-wOQ | 252MB | 4.4s | 0.40-0.55s | **0.5-1.1** | 单句正确无细节 |
| llama.cpp | Qwen3-VL-2B Q8 | 2.24GB | ~2s+mtmd 4.7-5.5s | — | ~21-43s/答 cold | 深,细节齐 |
| ORT-GenAI | Qwen3-VL-2B int4 | 1.38GB | 4s | 6.1-12.3s | 12-20 | 深,细节齐 |
| genai C 核 | SmolVLM2-256M | — | — | — | — | **不可跑** |

- 判读(不动 §6 结论):SmolVLM2-256M 优点 = 252MB + TTFT 亚秒,
  适合「超轻类跑批」或用户侧低配行情;作为 L3 主 lane 的两个硬
  阻 = ①openvino-genai C 核不支持 → Rust 集成只能背 python
  驱动或自驱 OV C++ API(工程重)②63.9 tok/s 口径未复现,实际
  python 路径 1 tok/s 单速,答案体量小。FastVLM(IMLR 许可不闭
  环)维持排除。Florence-2-base-ft(INT8 ONNX,COCO caption 口径)
  值得下一轮纳入 bake-off;工作单:导出/器面与本项目 Figments 对
  齐(caption 输出与 query 语义的 gap 需要评估)。
- **搭配问题澄清(用户质疑 2026-09-11 实锤)**:
  1. 推理核×权重格式是强绑定:OpenVINO IR(.xml/.bin)跑不了
     ORT-GenAI;反之 ONNX bundle 跑不了 OV 直接核心。SmolVLM2
     **没有官方 ONNX 转换工件**(onnx-community 无 repo)→
     ORT-GenAI 路径没有工件可拉。
  2. ORT-GenAI 架构白名单实锤(main `src/models/model_type.h`):
     IsVLM = {fara,gemma3,mistral3,phi3v,qwen2_5_vl,qwen3_vl,
     qwen3_5,qwen3_5_moe,videochat_flash_qwen} —— **无
     smolvlm/idefics3/llava**。换核不可行。
  3. openvino-genai 全系 wheel(2024.4→2026.3.1,py3.14 逐版本 +
     py3.11 旧版两个 venv 双路验证)均无 smolvlm 类型;
     2024.4 连 VLMPipeline 都没有。
  4. 结论:「OpenVINO optimum + SmolVLM2」不是凑错,是**唯一可跑
     组合**;慢的根因 = optimum-intel 的 transformers python 驱动
     per-token 循环(256M int8 解码计算量极小,~1 tok/s 必为
     harness 开销)。Intel 表 63.9 tok/s 属于某个带 smolvlm 支拲
     的内部/新 genai 版注口径,现存所有公开 wheel 都碰不到 —
     该口径与「可以出 Rust c-api 产品」的真生态不对齐,出裁
     决面。

### 6c. **裁决:DeepVision lane 基准 = Qwen3.5-0.8B Q8_0(2026-09-11 用户拍板)**

- 工件:unsloth 量化,`_tmp/downloads/vlm-lamacpp/`:
  `Qwen3.5-0.8B-Q8_0.gguf`(812MB)+ `mmproj-F16.gguf`(205MB),
  合 1.02GB;**Apache-2.0**(Qwen3.5 官方模型卡确认)。
- llama-server 热进程实测(同 4 图动物园,单句 prompt):
  - 首图(kv 预热)TTFT 2.87s/E2E 3.15s
  - 稳态:**TTFT 0.14-0.15s,E2E 0.2-0.74s/图**
  - 质量≈2B:zebra/camels/crane 全对,cheetah→leopard(豹族,
    与所有栈口径一致);输出完整句,深度同级 2B
- 横排(热进程):vs 2B Q8 快 ~25×(质量同级);vs SmolVLM2 快
  (其 prompt 0.40-0.55s + 1 tok/s 解码),且输出完整句非残句;
  SmolVLM2-256M 保留纸面候选(252MB,等 genai C 核支持)。
- **硬约束(产品路径必须执行)**:
  1. **`chat_template_kwargs.enable_thinking=false` 必须
     默认关**——Qwen3.5 默认吃思考 token,不关则输出全进
     reasoning_content 且预算被吞(max_tokens 极小时 content 空)
  2. temperature=0,max_tokens 上限按 lane 配置
- 运行时:栈 A(llama.cpp)不变——mtmd/服务器两形态都支持此
  权重;胶水层形态在 L3 wiring 时定(c-api vs llama-server 子
  进程,见 ps-vlm 工作单)。
- 残留风险:样本仅 4 图,进候选后跑大样(动物园 8 图 + 风景)
  再固化质量结论;thinking 关闭路径需在 Rust 集成测试锁定。

