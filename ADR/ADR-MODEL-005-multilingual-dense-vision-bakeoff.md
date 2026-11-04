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

> **已被 §6g 取代(2026-10-27)。** Q8_0 + mmproj-F16 是当时的起点,不是当前
> 可发行默认;当前默认 = Q4_K_M + mmproj Q8_0 + 384px + 48 tok。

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


### 6d. 同机 CPU 实测复算(2026-10-27,用户研究结论后的实测)
> **已由 §6g 裁决(2026-10-27)。** 本节开头的「用户裁决口径」是**实测前的假设**,
> 不是当前默认。同机 114 条中立查询实测后,336px 被 384px 支配(+8.77pp,p=0.0129),
> LFM2.5 以 −21.05pp 召回败出默认档。当前默认 = Qwen3.5-0.8B Q4_K_M +
> mmproj Q8_0 @384/48,见 §6g。

- 触发(用户裁决口径):优先验证 LFM2.5-VL-450M Q4/Q5 + Vision Q8;最稳妥可发行
  基线 = Qwen3.5-0.8B Q4 + 336px + 后台低优先级调度;实际胜出者由同机 CPU 实测决定。
- 方法: `_tmp/scripts/vlm_arm_ab.py` 直连 llama-server(b11819),生产 prompt 契约
  (`enable_thinking=false`, temperature=0, JPEG q85),24 张真实照片,
  threads=4, ctx=8192;core-s 用进程 cpu_times 差分(wall 会骗人,核秒才是机器占用)。
- 矩阵(8 arm,全量落在 `_tmp/bench-results/vlm-arms-matrix/`):

| arm | side/tok | 模型 MB | wall/图 | core-s/图 | core P95 | peakRSS | 截断率 |
|---|---|---|---|---|---|---|---|
| Qwen Q8(生产基线) | 512/48 | 969.7 | 4.27s | 15.95 | 18.75 | 1256M | - |
| Qwen Q8 | 336/32 | 969.7 | 2.44s | 9.38 | 10.97 | 1230M | 20.8% |
| Qwen Q4 | 336/32 | 703.3 | 2.37s | 8.23 | 9.62 | 1126M | 33.3% |
| Qwen Q4 | 512/48 | 703.3 | 3.71s | 13.20 | 16.66 | 1154M | 16.7% |
| LFM Q5 + Vis Q8 | 336/32 | 346.4 | 1.12s | 4.21 | 4.73 | 512M | 12.5% |
| LFM Q4 + Vis Q8 | 336/32 | 316.7 | 1.01s | 3.87 | 4.27 | 616M | 37.5% |
| LFM Q4 + Vis Q8 | 512/48 | 316.7 | 1.92s | 7.11 | 8.00 | 638M | 12.5% |
| **LFM Q4 + Vis Q8(挑战者)** | 336/48 | 316.7 | 1.04s | **3.93** | 4.62 | 616M | **0%** |

- 资源结论:
  1. LFM2.5-VL-450M Q4_K_M + Vision Q8 @336/48 对生产基线:core-s/图 **−75.4%**,
     模型字节 −67%,peakRSS −51%,wall −76%,截断 0%;模型加载 1.03s vs 2.57s。
  2. Qwen Q8→Q4 只省 ~17% core-s — 证实研究判断:**量化位数不是 CPU 杠杆,
     输入分辨率才是**(同模型 512→336 单独 −41%)。
  3. `max_new_tokens=32` 截断 37.5% → 生产必须保持 48(基线本就 48)。
  4. LFM Q5 比 Q4 更慢且写得更短 → Q5 档位无意义,只留 Q4。
- 质量抽检(人工 16/24):LFM 中文流畅、标点正确,但信息量更薄(输出 token 仅为基线
  13.7%,序列相似 0.37),属性/空间关系错误更多:坐在床上→坐在桌子上;玩积木→
  绿色和黄色的桌子;几条观赏鱼→一条金色的鱼;墓碑文字代替菜品描述。
- 许可闸门(已核 `_tmp/models-bench/lfm-q4/LICENSE`,"LFM Open License v1.0"):
  L33 Threshold = 年营收 ≥ $10,000,000;L53/L55 超阈值主体的 Commercial Use
  **不在授权范围**;L57 合格非营利/研究豁免;L39-L49 允许再分发(须附许可副本+声明);
  L61 不含商标授权。→ **Qwen3.5(Apache-2.0)保持默认可发行权重,LFM 只能作为
  实验性/可选单独下载**,同时避开 GPL-3.0 §10 对捆绑权重的"进一步限制"问题。
- 计量更正:研究文档中"CLIP 文本塔 INT8 可省 620MB"与事实不符(该文件全长 515.6MB),
  已按实测口径记录。
- 遗留:检索质量 A/B(每 arm 冷跑一遍真实 lane → 双向 query)见 §6e。

### 6e. 检索质量 A/B(同机 CPU,2026-10-27,冷跑真实 lane)

- 目的:补 §6d 的遗留——§6d 只证明"更便宜",本节证明"是否以检索质量为代价"。
- 方法:
  - 每个 arm 独立数据目录 + 独立管道名(带 run stamp),冷跑一遍真实索引 lane,
    24 张 fixture 照片(与 §6d 同一集合);arm 之间不共享 caption,不存在增量污染。
    arm 跑完后再用 CLI 对同一索引查询。
  - 查询集双向构造,每向 24 条:`baseline` = 取自 Qwen-Q8@512(生产配置)的 caption 子句;
    `challenger` = 取自 LFM-Q4@336 的 caption 子句。
  - 判定:按 caption 中出现的预期文件 basename 算 Recall@20 / MRR / rank_p95。
  - threads=4、ctx=8192、max_new_tokens=48 恒定,只有权重与 image_side 变化。
  - 原始数据:`_tmp/bench-results/vlm-retrieval-20261027-005020/`(4 arm)、
    `_tmp/bench-results/vlm-retrieval-20261027-010456/`(Qwen-Q4@336 + LFM 复核)。

**成本(真实 lane,24 张,含 OCR/CLIP/commit,不是单模型探针)**

| arm | 模型MB | wall | vlm_wall | ocr_wall | core-s/图 | Δcore-s | 查询 p50/p95 |
|---|---|---|---|---|---|---|---|
| qwen-q8 @512/48(生产) | 969.7 | 211.6s | 108.9s | 76.1s | 22.30 | 基线 | 49/59 ms |
| qwen-q4 @512/48 | 703.3 | 171.3s | 76.6s | 67.6s | 17.13 | −23.2% | 46/62 ms |
| qwen-q4 @336/48 | 703.3 | 135.2s | 49.0s | 62.7s | 13.07 | −41.4% | 57/78 ms |
| lfm-q4 @336/48 | 316.7 | 102.3s | 24.2s | 55.9s | 8.96 | −59.8% | 40/52 ms |
| lfm-q4 @512/48 | 316.7 | 115.8s | 39.9s | 54.6s | 11.38 | −49.0% | 42/45 ms |

- lane 级 core-s/图 与 §6d 探针不同,因为前者含 OCR/CLIP/commit 与 VLM 争用;
  所以 LFM 的 lane 降幅(−60%)小于纯 VLM 降幅(−75%)。
- OCR 自身随 VLM 变轻而变快(76.1s → 54.6s),证实 VLM 与 OCR 在同一 CPU 上互相抢占,
  VLM 卸掉一半负载,OCR 档位就能多拿线程。

**检索质量(Recall@20 / MRR / rank_p95)**

| index arm | baseline 查询 | challenger 查询 |
|---|---|---|
| qwen-q8 @512 | 0.917 / 0.896 / 1 | 0.750 / 0.549 / 6 |
| qwen-q4 @512 | 0.917 / 0.764 / 5 | 0.875 / 0.530 / 9 |
| qwen-q4 @336 | 0.875 / 0.600 / 13 | 0.875 / 0.599 / 8 |
| lfm-q4 @336 | 0.708 / 0.482 / 4 | 0.917 / 0.833 / 3 |
| lfm-q4 @512 | 0.750 / 0.544 / 4 | 0.917 / 0.790 / 8 |

- 复现性控制:lfm-q4@336 两次独立冷跑的逐条 rank 向量完全相同(MRR 0.4816 / 0.8333 一致);
  wall 波动 −18%(102.3→121.4s),core-s +8%(8.96→9.68),OCR +25%(55.9→70.0s)。
  → 检索指标可复现;资源数字带 ±20% 的机器噪声,结论应以 core-s 为准。
- **n_eff = 23 而非 24**:`屏幕截图(3).png` 为 6560×2560 = 16.79MP,超过
  `PHOTO_DECODE_MAX_PIXELS = 16_320_000` 被解码策略拒绝(详见
  `_tmp/audit/ps-vlm-arms/2026-10-27-arm-ab-harness.md`),所有 arm 都没有它的 caption,
  对应查询在任何 arm 都不可能命中。24 条里有 1 条结构性不可答。
  → 1 条查询 = 4.2pp,`≤1pp` 门槛在此样本量下算术上无法判定。

  > **Amend 2026-10-27(解码上限已修订)。** 上面的 16.32MP 拒绝是历史证据。
  > 实测 `屏幕截图(3).png` 为 6560×2560 = 16.79MP(此前一处记录误写为
  > 4096×4096,像素数差 0.1%,结论相同)。`PHOTO_DECODE_MAX_PIXELS` 已升到
  > 24MP,该文件现在走完整 photo lane。本段 A/B 数字保持原样,但"1 条结构性
  > 不可答"不再成立;后续 neutral-114 计分必须使用 114 条分母。

**配对显著性(同一 24 条查询,精确 McNemar / bootstrap)**

| arm | 召回不一致对(基线独有/arm 独有) | 精确 McNemar p | MRR 差 95% CI |
|---|---|---|---|
| qwen-q4 @512 | 0 / 0 | 1.000 | **−0.131 [−0.259, −0.016]** |
| qwen-q4 @336 | 2 / 1 | 1.000 | **−0.298 [−0.464, −0.143]** |
| lfm-q4 @336 | 6 / 1 | 0.125 | **−0.414 [−0.610, −0.199]** |
| lfm-q4 @512 | 4 / 0 | 0.125 | **−0.350 [−0.513, −0.195]** |

- 召回差异在 n=24 下全部不显著(连 LFM 的 −21pp 也只有 p=0.125);
  但 **MRR 差 95% CI 全部排除 0**。"换 caption 会掉排序质量"有统计证据,
  只是幅度区间还很宽。

**结论**

1. **量化比分辨率便宜。** Qwen Q8→Q4@512 只掉 −0.131 MRR 且召回持平;
   同模型 Q4 512→336 掉 −0.298。**降分辨率比降量化位数伤得更狠**——这与 §6d
   "分辨率是 CPU 杠杆"互补:分辨率也是最贵的质量杠杆。
   → 用户研究稿拟定的"Qwen3.5-0.8B Q4 + 336px 最稳妥基线"**不成立**;
   Qwen 家族里唯一召回持平的档位是 **Q4@512**,336px 不应配给 Qwen。
2. **LFM 是"便宜但薄",而且不稳定。** −60% lane core-s、−67% 模型字节,
   但 −0.35…−0.41 MRR。逐条看它不是一致更差而是不稳定:lfm@336 相对基线
   6 条变好 / 9 条变差(符号检验 p=0.607);`一个穿着黄色马甲的小男孩` 从 rank 1→4,
   `一个穿着牛仔外套的小男孩` 从 rank 1→未命中。这是极简 caption 的典型失效:
   省掉属性细节后,查询命中的是**别的照片**。
3. **双向查询都被词表污染,不能当公平排名。** challenger 查询天然偏向 LFM 词表;
   反过来 Qwen 索引在 challenger 查询下 MRR 也只有 0.55——两边都吃亏。
   所以 0.71 vs 0.92 是 **下界**,不是 LFM 的真实质量。裁决需要**中立的人工查询集**,
   研究稿自身也要求 ≥100 条。
4. **成本/质量比。** LFM@336 相对 Qwen-Q4@512:再省 5.9 core-s/图,代价 −0.28 MRR。
   作"默认 captioner"不划算;作"空闲回填 + 省电优先"的可选档才有意义。
5. LFM 的 self-recall 0.917 不能当质量证据:查询本身就是它自己的 caption 子句,
   只说明 caption→向量自洽。

**裁决(待用户确认;不擅自改默认值)**

- 可发行默认:**保持 Qwen3.5-0.8B Q8_0 @512/48**。若接受 −0.131 MRR(CI 排除 0)
  换 −23% core-s,可切 **Q4_K_M @512/48**;这是唯一召回持平的优化档。
- **不发行**:Qwen @336(排序掉得更狠)、LFM(质量与许可双闸门)。
- LFM2.5-VL-450M Q4 + Vision Q8:仅作**可选/实验下载**(LFM Open License v1.0,
  $10M 营收门槛),只在用户显式选"省电优先"时启用。
- 裁决前置条件:≥100 条人工中立查询 + 384px 补测(512→336 的断崖提示 384 可能是拐点)。

> **已废止(2026-10-27)。** 本裁决块被 §6g 取代:`Qwen3.5-0.8B Q4_K_M +
> mmproj Q8_0 + 384px + 48tok + 4 threads + idle unload` 已 ratified;
> 336px 被同批次数据支配(+8.77pp, McNemar p=0.0129),仅保留为
> `PS_VLM_IMAGE_SIDE=336` 运行时回退。上面 512/48 与 Q8_0 默认值只作为历史
> A/B 基线,不得再作为发行默认。
- 未决:是否对文本密集截图做"跳过 VLM"的类型门控。§6d 质量抽检显示文档类退化最明显,
  但需与 OCR 覆盖度联合评估。

### 6f. LFM2.5-VL-450M Q4 vs Q5 补测(2026-10-27,用户指定优先验证的臂)

用户研究稿把 "LFM2.5-VL-450M Q4/Q5 + Vision Q8" 列为首个优先验证对象。Q4 已在 6e
测过;本节补齐 Q5,并在 **同 side / 同 tokens** 下与 Q4 直接对照(同家族、同词表,
跨臂污染最小,这是最干净的一组 A/B)。

**单图成本(llama-server,线程 4,ctx 8192,生产 prompt)**

| arm | 文件 MB | side/ tok | core-s/图 | wall/图 | 峰值 RSS | 自查询 Recall@20 / MRR |
|---|---|---|---|---|---|---|
| lfm-q4 @336/48 | 316.7 | 336 / 48 | 3.93 | 1.04 | 616 MB | 0.917 / 0.833 |
| lfm-q5 @336/48 | 346.4 | 336 / 48 | 3.61 | 0.92 | 511 MB | 0.917 / 0.766 |
| lfm-q4 @512/48 | 316.7 | 512 / 48 | 7.11 | 1.92 | 638 MB | 0.917 / 0.790 |
| lfm-q5 @512/48 | 346.4 | 512 / 48 | 6.17 | 1.56 | 534 MB | 0.917 / 0.883 |

**走完整 index lane(24 张照片,含 OCR/CLIP/BGE)**

| 臂 | 模型 MB | 索引 wall_s | vlm_wall_s | core-s/图 |
|---|---|---|---|---|
| qwen-q4 @512/48 | 703.3 | 145.2 | 70.21 | 15.94 |
| lfm-q5 @512/48 | 346.4 | 115.3 | 40.03 | 11.24 |
| lfm-q4 @336/48 | 316.7 | 103.5 | 24.24 | 8.79 |
| lfm-q5 @336/48 | 346.4 | 96.3 | 23.69 | 8.56 |

**结论**

1. **Q5 在同分辨率下不带来召回增益**:@336 两臂都是 0.917(22/24)。
2. **@336 的 Q5 反而排序更差**:MRR 0.833 → 0.766(-0.067),baseline/challenger
   双向一致(0.84 → 0.77),同词表条件下这不是跨臂噪声。代价只省 0.2 core-s/图
   (-2.6%),不足以换排序质量。
3. **@512 的 Q5 排序更好**(MRR 0.883 vs 0.790),但两臂查询都取自对方 caption,
   仍只是下界;且 Q5 仅比 Q4 多 30 MB / +2~3% core-s。
4. **跨词表仍是主要噪声源**:qwen-q4 的 caption 查询打在 lfm-q5 索引上只有
   0.62 / 0.47(Recall@20 / MRR),反向 lfm 查询打在 qwen 索引上 0.88 / 0.55。
   这说明两家族在描述同一张照片时用词差异很大,**不能据此判定 LFM 质量差**,也
   不能用自查询 0.917 当质量证据(只是 caption→向量自洽)。
5. 若仍要走 LFM 实验档:**336 选 Q4,512 才考虑 Q5**;两者都不改变可发行默认
   (可发行默认见 §6g)。
6. 与 6e 一致:裁决门槛仍是 **≥100 条中立人工查询**;n=24 下 1 条查询 = 4.2pp,
   ≤1pp 的召回门槛在算术上无法判定。

产物:`_tmp/bench-results/vlm-retrieval-20261027-020700/`(qwen-q4 vs lfm-q5 @512)、
`_tmp/bench-results/vlm-retrieval-20261027-021149/`(lfm-q4 vs lfm-q5 @336)、
`_tmp/bench-results/vlm-arms-matrix/summary.json`(成本面板)。

#### §6f-bis. LFM @384/48 补测(2026-10-27 同批次三臂,闭环 6e/6f 的最后缺口)

6e 留了"512→336 的断崖提示 384 可能是拐点"这一悬案。若 336 只是把 LFM 饿着了,
384 应当缩小差距。实测同批次三臂(qwen-q4 / lfm-q4 / lfm-q5 @384/48、threads 4、
ctx 8192、生产 prompt、24 张照片、114 条中立查询)结论相反:

| arm | MB | 384/48 单图 core-s | 索引 wall_s | R@20 | MRR | nDCG@10 |
|---|---:|---:|---:|---|---|---|
| qwen-q4 | 616.2 | 11.63 | 110.4 | **101/114 .8860** | .5576 | .6110 |
| lfm-q4 | 316.7 | 8.43 | 91.1 | 77/114 .6754 | .4502 | .4778 |
| lfm-q5 | 346.4 | 8.40 | 90.7 | 72/114 .6316 | .4047 | .4340 |

- **384 没有救回 LFM,反而拉大差距**:lfm-q4 对 qwen-q4 召回 **−21.05pp**
  (paired CI −0.3070..−0.1140),McNemar 6 vs 30,**p=0.0001**;lfm-q5 **−25.44pp**
  (CI −0.3509..−0.1579),5 vs 34,p<0.0001。336 时差距是 −14.9pp,384 变成 −21.1pp。
- **类别结构**:object 19/21 vs 11/21 vs 8/21;scene 35/37 vs 25/37 vs 22/37。
  两处塌陷与 336 同型,不是分辨率饥饿。
- **Q4 vs Q5 在 384 仍不显著**(召回 −4.39pp,p=0.4244),所以 6f 的"336 选 Q4、
  512 才考虑 Q5"简化为 **LFM 只留 Q4 实验档**,没有任何分辨率下 Q5 值得默认。
- 成本确实低:core-s/图 −27.5%、模型 −48.6%;但 −21pp 召回不在可接受交换区间。
- 证据:`_tmp/bench-results/neutral-114-s384-20261027-1135/`(index-arms.json /
  per-query.json / recall.json),重算入口 `_tmp/scripts/neutral114_stats.py`。

### 6g. **最终裁决:Qwen3.5-0.8B Q4_K_M + mmproj Q8_0 @384/48(2026-10-27,114 条中立查询)**

§6e/§6f 的裁决门槛是「≥100 条人工中立查询 + 384px 补测」。本节完成这两项,
并给出可发行默认。所有数字由 `_tmp/scripts/neutral114_aggregate.py` 从原始
per-query rank 重算,统计量由 `neutral114_stats.py` 计算,不手填。

**方法**:114 条人工中立查询(q001–q114)、24 张真实照片、同一台 i7-11800H、
threads=4、ctx 8192、生产 prompt 契约(thinking 关闭, temperature=0, JPEG q85);
按 (dir, arm) 分组,Wilson CI + 配对 bootstrap(按照片 cluster)+ McNemar。

| arm | MB | side/tok | R@20 | MRR | nDCG@10 | core-s/图 | wall s |
|---|---:|---:|---|---|---|---:|---:|
| qwen-q4 | 616.2 | 336/32 | 91/114 .7982 | .4797 | .5287 | 12.13 | 126.3 |
| qwen-q4 | 616.2 | 336/48 | 90/114 .7895 | .4689 | .5205 | 10.79 | 105.2 |
| qwen-q4 | 616.2 | 384/48 | **100/114 .8772** | .5591 | .6126 | 11.73 | 110.6 |
| qwen-q4 | 616.2 | 384/48 重跑 | 100/114 .8772 | .5588 | .6127 | 11.88 | 112.1 |
| qwen-q8 | 882.5 | 384/48 | 95/114 .8333 | .6072 | .6360 | 13.76 | 124.2 |
| qwen-q8 | 882.5 | 512/32 | 98/114 .8596 | .6115 | .6410 | 20.44 | 188.4 |
| lfm-q4 | 316.7 | 336/48 | 73/114 .6404 | .4163 | .4393 | 9.37 | 108.4 |
| lfm-q5 | 346.4 | 336/48 | 67/114 .5877 | .3516 | .3775 | 9.63 | 112.5 |
| qwen-q4 | 616.2 | 384/48 b2 | **101/114 .8860** | .5576 | .6110 | 11.63 | 110.4 |
| lfm-q4 | 316.7 | 384/48 | 77/114 .6754 | .4502 | .4778 | 8.43 | 91.1 |
| lfm-q5 | 346.4 | 384/48 | 72/114 .6316 | .4047 | .4340 | 8.40 | 90.7 |

1. **384 vs 336(48 tok,同批次单变量)**:R@20 **+8.77pp**(Wilson CI
   +2.63..+14.91)、MRR +9.02pp、nDCG@10 +9.21pp,McNemar **p=0.0129**
   (12 vs 2)。三个 CI 都排除 0 → **384 是真实提升,不是噪声**。
2. **384/48 同时支配 336/32**:召回更高,core-s/图更低(11.73 vs 12.13),
   wall 更低(110.6 vs 126.3)。336/32 不是「更省的保守档」。
3. **Q8 vs Q4 @384/48**:召回 −4.39pp(Q4 好)、MRR +4.84pp、nDCG +2.32pp
   (Q8 好),所有 CI 跨 0,McNemar p=0.2266 → **无显著差异**。Q4 按成本当选
   (小 266 MB、省 ~15% core-s/图),不再宣称 Q8 质量更好。
4. **LFM 出局(含 384 补测)**:336/48 为 73/67 vs Qwen 90;384/48 补测为
   77/72 vs Qwen 101,召回差 **−21.05pp(p=0.0001)/ −25.44pp(p<0.0001)**,
   object 11/21、8/21 vs 19/21,scene 25/37、22/37 vs 35/37,Wilson 区间不重叠。
   384 是 6e 留下的最后一根稻草,现已排除:差距随分辨率上升而非缩小。另有
   LFM Open License v1.0(≥$10M 年营收需商业授权)。仅保留 Q4 实验档。
5. **跨批次噪声下限**:同一配置两次重跑只翻转 5 条(q027/q057/q079/q081/q083),
   → 跨批次 <5pp 的差异一律视为噪声,不得作为裁决依据。

**ratified default**:Qwen3.5-0.8B **Q4_K_M + mmproj Q8_0 + 384px + 48 tok +
4 threads + idle unload**。

- 用户 2026-10-27 口径点名的 336px 被同批次数据支配(+8.77pp, p=0.0129),
  因此默认改 384;`PS_VLM_IMAGE_SIDE=336` 仍是运行时回退,无需重建二进制。
- L2 生成式分析从首轮索引关键路径移出,走低优先级 idle backfill(见 §7 调度项)。

**结构性失败(不是模型质量问题)**:q109–q114 全部指向 4096×4096 的
`屏幕截图(3).png`(16.78 Mpx,超过 `PHOTO_DECODE_MAX_PIXELS = 16_320_000`
约 2.9%),被 `decode_policy_refused()` 拒为 header-only,OCR/CLIP/PicoDet/VLM
全部不执行 → 6 条 text 类用例必为 0 分,有效分母是 **108/114**。修复方向是
「超限时有界降采样后交给 OCR」,不是抬高全局解码上限。

> **Amend 2026-10-27(已修复,结论修正)。** 这句"修复方向"是当时的判断,
> 现已按证据推翻。16.79MP 是普通全屏截图,不是病态输入;拒绝它是策略阈值
> 定得太紧,而不是输入超界。实际修复:
> `PHOTO_DECODE_MAX_PIXELS` 16.32MP → 24MP(仍覆盖 6000×4000 全画幅),
> 轴上限 8192 不变且先于面积乘法判定,解码改用 `into_rgb8()` 消除一次整平面
> clone(JPEG 24MP 峰值 ≈72 MiB,PNG RGBA8 ≈168 MiB,逐图串行)。
> 8K 截图/超大全景(7680×4320 = 33MP、8192² = 67MP)仍被拒绝,降采样 lane
> 仍是后续项。分母已回到 **114/114**:**2026-10-27 重测**(证据
> `_tmp/bench-results/neutral-114-deccap-20261027-1015`)两臂都索引 24/24、
> 24 次 caption、0 次 decode 拒绝;qwen-q4 384/48 = **101/114 (88.60%)**,
> 336/48 = 90/114 (78.95%),配对 McNemar 13 胜 2 负(exact p = 0.0037),
> 与上一批 12 胜 2 负一致,384 仍当选。6 条 text 类用例仍只有 1/6 命中:
> 截图已被解码并 caption,但"中文描述屏幕 UI"检索不到,属 caption/OCR
> 质量缺口,不再是结构性不可答。

**证据**:`_tmp/reports/2026-10-27-neutral-114-vlm-ab.md`(含复现命令与证据目录清单);384 三臂批次 `_tmp/bench-results/neutral-114-s384-20261027-1135/`。

### 6h. CLIP 文本塔 INT8 量化(2026-10-27,同机 live A/B,PASS)

**动机**:`text_tower.onnx` 曾是全项目最大的未量化工件(fp32 515.56 MiB)。查询侧
文本塔只影响 query embedding,不影响已落库的图片向量。

**变更**:`text_tower.onnx` **540,559,xxx B(fp32, 515.56 MiB) → 137,363,656 B
(INT8, 131.03 MiB)**,**−74.6%**;`tokenizer.json` 不变。当前部署位置
`_tmp/models/clip/text_tower.onnx`,sha256
`538f3ba81bd04e3d204edfa16900e5a04e48a38b12a857c223512b07a982019f`。

**方法**:两个独立 daemon(仅文本塔不同),同一份 687-object 真实索引
(E:\Pictures),118 条查询(114 条可评分),top_k=20,同一进程内交替计时。

| 指标 | fp32 | int8 | Δ |
|---|---:|---:|---:|
| hits@20 | 68 | 67 | −0.88pp |
| recall@20 | 59.65% | 58.77% | −0.88pp |
| MRR | 0.2295 | 0.2299 | +0.0004 |
| p50 / p95 | 42.65 / 58.97 ms | 43.52 / 60.73 ms | +2% |
| 权重 | 515.56 MiB | 131.03 MiB | −74.6% |

配对结果 **2 胜 / 3 负 / 109 平**;top-1 一致率 **91.53%**,平均 top-k 重叠
**94.66%**。差异落在 6g 第 5 条定义的跨批次噪声下限之内。

**结论**:**PASS,默认启用 INT8 文本塔**。回退门槛:R@20 下降 >2pp 或 top-1
一致率 <85%。

**不需要重建 `image-vectors.bin`**:图片向量由 vision tower 生成,与文本塔
量化无关;A/B 两臂共用同一份 665 行向量文件且都能正常打分,直接证明这一点。

**证据**:`_tmp/bench-results/clip-text-ab/20261027-160947/`(`rows.json`
per-query rank、`summary.json`、`config-fp32.toml`/`config-int8.toml`)。
BOM `entries[6]` 已同步 sha256/dtype/quant/size_mb 与 measured 字段。
注意:fp32 原件已不在工作缓存中,需回退时按 BOM source 重新导出。
