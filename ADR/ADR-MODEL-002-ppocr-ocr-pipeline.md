# ADR-MODEL-002 — Batch 3D PP-OCR (det/cls/rec) Pipeline

Status: Accepted
Date: 2026-09-10
Scope: Phase 3 Batch 3D(权威文档 §70 Batch 3D "PP-OCR candidate");无 GUI
关联:ADR-MODEL-001(ort 运行时/ModelPool),ADR-EXEC-001(Pool 边界)

## 选型
- **模型**:PP-OCR 系(SWHL/RapidOCR onnx 转换,Apache-2.0)
  - det:PP-OCRv4 mobile(`ch_PP-OCRv4_det_infer.onnx`,4.6 MB)
  - cls:PP-OCR mobile v2(`ch_ppocr_mobile_v2.0_cls.onnx`,0.57 MB)
  - rec:PP-OCRv4 mobile(`ch_PP-OCRv4_rec_infer.onnx`,10.9 MB)
  - charset:`ppocr_keys_v1.txt`(6623 行,来自 PaddleOCR 上游,MIT)
- 候选对照:RapidOCR(工程化包装,但依赖 cv2/pyclipper/shapely,生锈面和使用面偏 Python);
  PP-OCR 官方条文以 onnxruntime 完全兼容;ps-engine 当前运行时或 ort;**一致性**,全部收敛 ort 2.0.0-rc.13。

## Pipeline(Rust, crates/ps-model)
```
engine(rec-only)             det
  crop ─→ PaddleOcrRec    PaddleOcrDet ─→ [TextBox]
  glass dynamic:48×ceil(48w/h)   (736×800 优先;无 /4 缩放)
                              cls(rot180 判定)
                              PaddleOcrCls(glass 48×≤192)
                              ↑→ flip>0.9 → 转动 rec 前 180°
                              rec(逐行,动态玻璃)
```
端到端 `PaddleOcr::recognize(h, w, rgb) -> Vec<(TextBox, String)>`,
常数约束见 src/ocr.rs 顶层(DET_* / CLS_* / OCR_REC_*);单线程(glass=ModelPool pattern)。

## 预处理特征(实测契约)
- det:prob map **全输入分辨率**(非 /4):CC 在 736×800 二值 mask 上;
- rec:glass 动宽 = ceil(48·w/h),**右 padding 至 glass**;非固定 320;
- 归一:全部是 `/255 → (x-0.5)/0.5`;**通道序 BGR**(源 RGB 中文 BGR 复制链);
- 用 area average downscale(整数均值)+ upscaled nearest(NEAREST 等价);
- cls:glass 48×≤192,right-pad resize;flip 阈值 0.9,label list ['0','180']。

## Python 参考对比(同 fixture sample1.jpg, hobby ticket)
- 参考库:rapidocr-onnxruntime v1.4.x(venv, only _tmp);
- Python det boxes:11,conf>0.95;Rust det:12(±分割差异,在 8..=20 band);
- Python pipeline rec 文本:
  `人生活的真实写照:善有善报,恶有恶报 / We Chinese have a saying…`
  Rust pipeline rec 文本:
  `生活的真买与照:一有普报有恶报 / 我们中国人有一包价谨说…`
  — **语义命中,错字率 ~10%(ABB+box-resize 与 cv2.warpPerspective+CUBIC 的差异)**;
  提升路径(3D 后续 slice):polygon crop(minAreaRect/лип)与cv2-INTER_LINEAR 等价 resize。
- 端到端 release 计时(1 张 564×533):**~742 ms**(det+cls+rec,单线程);
  生产预算将被 Batch 3D exit 性能测试重新测定(§13)。

## 转接与接线
- 本 ADR 只覆盖纯模型层(`crates/ps-model::ocr`);engine 侧 photo/notes 接线
  (photo OCR 文本作为独立 lexical 平面 + 嵌入向量的 pipeline)归 **Batch 3D wiring**
  (后续 slice),不提前落地语义 assumptions。
- ModelPool 已满足:模型会话单线程,倾斜推理的调用者将来一定走 ModelPool/ParserPool。

## 许可证(MODEL_BOM 预记录,sha256)
| Artifact | sha256 | License |
|---|---|---|
| ch_PP-OCRv4_det_infer.onnx | d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9 | Apache-2.0(PP-OCR) |
| ch_PP-OCRv4_rec_infer.onnx | 48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b | Apache-2.0(PP-OCR) |
| ch_ppocr_mobile_v2.0_cls.onnx | 70581b300b83babd9e0dd1d7d74c5b006869e8796da277a70c2e405bf9d77c82 | Apache-2.0(PP-OCR) |
| ppocr_keys_v1.txt | a1c84d9bdb9ab29043c58896224d32941783eb821629618416dcb08f12886492 | Apache-2.0(PaddleOCR) |
| sample1.jpg(RapidOcrOnnx fixture) | f7cc21fdd43e37dd3caf3657a212830a0cfc423e11dcd5f0151dfb24d0a77304 | Repo 的 MIT(RapidOcrOnnx) |

## 后续(3D 路线,按用户流水)
1. 模型识别质量:polygon-crop + cv2-equal resize 行级校正(目标:样本 line 级 conf ≥0.95 对齐 Python 参考域);
2. OCR 输出的引擎接线(photo词条→lexical平面 + 嵌入 vector 补充);
3. 性能测试(§13):索引期 photo OCR 每张预算、查询期 rec-only 路径预算;
4. 照片翻转/EXIF 修正(与 3E 时序/perf 汇合)。

## Tests(coverage)
- unit:24(CTC/resize/cc/dilate/split/det_dims/cls contract/NoneRec)
- 集成 ocr_poc:4(det band/pipeline 语义关键词/全 utf-8/determinism;artifact-gated skip)
- workspace total:326 tests 绿;clippy -D warnings 0;fmt 一致;
- Line-level audit:_tmp/audit/ps-model/20260910-070000-3d-ppocr-det-cls-rec.md

## 校准 Slice(2026-09-10 追记,本节取代 §质量路线 1)

**结果:12/12 行 mean_conf 0.969 / min_conf 0.941**(断言 ≥0.90/≥0.85);
`rec_on_reference`(python 参考 11 框逐行)ours=0.945–0.998 vs 参考 0.957–0.999;
rec 双向 dump 校准(postcls 4 + line11)≥0.9 达标。

### 根因修正(全部带取证)
1. **det 玻璃公式**:参考 = `round(int(scaled)/32)*32` 双端(样本 = **768×736**;此前
   ceil→800×736 在玻璃右界产生 >0.3 伪影列,所有 box 右缘被拉到图像 564 界)。
2. **map→src 还原 per-axis**(`×w/iw, ×h/ih`):玻璃 resize 本身非均匀
   (564→768 = ×1.3617;y ×1.3809),统一 scale 会把所有 x 挤 −1.4%(参考的
   x1≈556 一致收敛正是该语义)。
3. **unclip 在 map 空间**:`d = w·h·ratio/perim` 对 map-space ABB 计算,±d 对称
   外扩(mask 边缘→d,clone ClipperOffset 等效),再 per-axis 还原。
4. **warp 双三次**:cv2 `INTER_CUBIC`(Catmull-Rom a=−0.5,边界 clamp)替代双线性;
   与 python 裁剪 mean|diff| 3.9→**1.34**(max 20),消除 cls 半像素敏感误判
   (底线 cls p1 0.263→0.936)。
5. **crop 尺寸 = corner bbox extent(round)**:edge-norm round 会丢一行
   (22.84→23)使临界 crop 翻 cls 判定。
6. **det dims 单元重测**:round 语义测试更新(边界 ±1 值)。

### 鲁棒兜底(资源有界)
- 低 conf(<0.6)行:180° 反向重读 + ABB 直切取高,**每行 ≤3 次 rec**;
  det/裁剪决策不被回滚状态污染。
- 边界脆性(校准观察:同内容 ±0.8px 内 cls 判定可在 0.22↔0.93 摆动)由
  兜底吸收,不再几何 pixel-hunting。

### 实测速写(单线程 release,564×533,旧测)
- 全管线 ~250–760ms/张区间级=初步;完整分阶段速度报告见
  `_tmp/bench-results/ocr-photo-3d.md`(50 张确定性采样,det/cls/rec 分解,
  p50/p95),喂给后续"模型识别取舍"决策。

## 接线 Slice(2026-09-10 追记,7e3e254,3D 路线 2/3 完成)

### 表面
- **引擎级 `ModelPlane`**(ps-engine/lib.rs):`{ocr: Option<Mutex<PaddleOcr>>`,
  `bge: Arc<Mutex<BgeSmallZh>>`,`vectors: Arc<FlatStore>}`;每引擎一份,
  单会话单飞(BGE 与查询通道共享同一互斥)。
- **门**:engine::open 时 `PS_OCR=0` 关闭;工件缺失/config 失败 = fail-closed
  (warn 一次 + photo 保持 metadata-only,不 panic)。工件解析优先级:
  `PS_OCR_MODEL_DIR` env > `data_dir/model/ppocr`(禁止 cwd 相对)。
  四件套(det/cls/rec/keys)全在才开 cls(质量必需,翻转行依赖)。
- **indexer photo lane**:`!ext_supported && is_photo_ext && ocr` →
  `ps_media::photo::photo_rgb_frame`(有界解码,cap 16.32M px)>recognize>
  conf-floor(默认 0.5,NaN 安全归 0;校准实读 0.945-0.998)>行=segment>
  seg docs + TextStore body + **object 级向量行**(BGE embed,≤MAX_EMBED_TEXT_BYTES)。
- **严格收敛**:向量行仅 photo lane(`vector_feed` 显式旗标);文本文件
  向量化是独立决策(经济性不同),本 slice 不放行。
- **线程面**:embed inline 于 ingest lane(≤~30ms/张,无跨池扇出);OCR
  解码+推理 inline 于该 lane,互相被 Mutex 单飞,_PENDING 有界,可恢复。
- **计数面**:`ocr_errors`(decode/session 失败计数,零读不算错)+ getter。

### Tests(物证门控,三真实:OCR 会话/BGE/FlatStore)
- `photo_ocr_text_becomes_lexical_segments_and_body`:sample1.jpg 复制入 root>
  reconcile>seg_count≥1>token(最高 conf 行)content 命中且 parent 折回照片对象。
- `photo_ocr_body_lands_object_vector_row`:同 body 自相似查询命中该 object
  行且 similarity ≥0.95。
- `photo_ocr_absent_degrades_to_metadata_only`:plane 在而 session 无 →
  seg=0/no body/no vector 行/0 ocr_errors(旧二进制语义不变)。

### 逐行审计
`_tmp/audit/ps-engine/20260910-090000-3d-photo-ocr-wiring.md`
(5 issues 修复:文本文件向量走火收口、cwd 相对路径、SearchDoc clone、
Option::zip move、NaN clamp;剩余风险:大量照片根的导入时长,速度报告定)。

### 后续(3D 路线 3/3)
完整分阶段速度报告(50 张确定性采样,det/cls/rec/decode 分解,p50/p95,
`_tmp/bench-results/ocr-photo-3d.md`)→ 交用户决定模型识别取舍矩阵。

### 线程决策(2026-09-10 用户裁决后追记)
- 用户否决降精度换速(1/4 缩解码):照片文字两极分化(截图/书页=高密度长尾,
  识别质量不可让),解码保持全精度。
- 引擎默认 ORT threads=4(`PS_OCR_THREADS` 覆盖,clamp 1..=8);实测曲线
  (28 核机)见 `_tmp/bench-results/ocr-photo-3d.md`:e2e p50 624→416→318→280ms
  (t1/2/4/8),t4 为拐点;det 423→181ms 受益最大。

### CPU 忙闲门限(2026-09-10 用户第二次裁决)
- **闲时 4 /忙时 2 /重负载 1**,判定信号 = 机器 CPU busy 采样(给其他高消耗
  应用让路;导入 backlog 不算忙)。阈值:≥70% → t1;35–70% → t2;<35% → t4;
  每张照片开始时采样一次,photo 内不变层。
- 实现:`ps-exec::cpu_load`(/proc/stat 聚合行解析 + Δbusy;Windows
  GetSystemTimes kernel 含 idle→(idle, kernel+user) 对齐语义;未知平台
  None→t4 保守)→ `engine::OcrTiers`:三层会话(t1 启动时验证性预开,
  fail-closed 门禁不变;t2/t4 惰性开);`TierSession::Dead` 缓存失效层
  (坏工件不 panic,indexer 该照片 metadata-only);tier 层失败回落 t0 实
  会话;guard 返回跨 root indexer 并发时仍单飞。
- OCR_THREADS env 随单会话设计删除;ps-ocr-bench 保留 threads 参数供曲线。

### 遗留验证两连(2026-09-10,第三轮)
- **sqlite-vec 0.1.9 runtime 验证:FAIL,不引入**。同一 GT(FlatExact top-10)
  下 recall@10 = 0.48(brute force 本应为 1.0);probe 显示 top-1 id 与 GT
  一致但 distance 语义错乱(cos 0.83 → 返回 16.4,L2² 应 0.34)。FlatExact
  无准确率缺陷且 p50 17ms vs 15ms 无显著差距 → 决议维持单一 FlatExact。
  证据:ps-vectors-bench probe 行 runs(写入向量 bake-off 记录)。
- **VECTOR_MIN_SIMILARITY 照片频带校准:召回面不可分**。16 张有字照片
  query-doc(self=带 BGE 检索指令前缀的自然语言 query,same corpus 引擎
  语义):pos min=0.411(median=0.498),neg max=0.559(p95=0.478),
  separable=false。解释(证据落档后再看):照片集 = iOS 截图类超短 OCR 文本
  (1-339 字;首行单字符如「8」「头」「甲方!」),BGE 对几字符的字符串
  基本是噪声段 — 单字 query 把 cross 带拖到 0.45-0.56;大文本块照片
  (252-339 字截图)则成命中磁石(8 个他人 query 落其上)。此前
  "数字扫描页"表述不准,以文件名/文本清单为准。此测量也受 query 模板
  (首行截 12 字)影响,真实用户整句查询的行为待 GUI 上线实测。→
  取舍交用户;倾向 C(照片仅 lexical)。证据:`_tmp/bench-results/
  ocr-photo-3d-similarity.md`(含 16 张照片名/首行/字数与 ≥0.45 交叉对表)。
  注:电报件截图(91-339 字)有真实语义内容,若用户裁决照片不进向量面,
  语义检索可由 GUI 半径再评估。

### 超短文本过滤(2026-09-10 用户第三次裁决,同日落地)
- **整图有效文本 < 15 字符 → 保持 metadata-only**(lexical 段与向量行都
  不产生);判定在 conf-floor(0.5)之上的纯函数
  `indexer::ocr_body_admitted`(15 在样本空带:≤7 字 = UI 痕迹,≥19 字 =
  真实短字幕,config `ocr_min_body_chars` 可调,0 = 关闭)。
- 边界套测(14/15/跨行合计/conf 包含边界/NaN/0 关闭)全过;45 张采样
  复跑校准:进入向量校准的照片 = 16 张全真内容截图,交叉误配对从 12+
  降到 **3 对(~1.2%/查询对)** — 但 query-doc 带仍不可分(pos min 0.411
  vs neg max 0.565;剩余误配 = 模板 query 边角,如锁屏时间照片 vs
  「长按识别」query)。
- 向量面最终形态仍由用户在 A(0.45 保留,~1% 噪声)/ B(~0.52 折中)/
  C(照片仅 lexical)三点裁决。

#### 追记(2026-10-29):短文本高价值标识例外
- E2E 夹具 `_tmp/e2e-fixtures/ocr/ocr-probe-card.png`(仅 `QZP8842` +
  `白鹭酒店`,有效 9 字)在 15 字门槛下**整图不入索引**:`QZP8842`/`QZP`/
  `8842` 全部 0 命中,而 4 行长样本(含同一 `QZP8842`)命中正常 —
  证明模型与分词无问题,是准入规则造成的检索缺口。
- 裁决:保留 15 字门槛,新增纯函数
  `indexer::has_high_value_ascii_id`——conf-floor 之上任一行若含**连续
  ASCII 字母数字串 ≥4 且同时含字母与数字**(`QZP8842`、`A1B2`)则整图放行。
  纯数字(`2026`、`163804026`)、纯字母、被标点切开的日期/时刻
  (`2026-10-29`、`10:29:07`)与全角字符都不满足,2026-09-10 的锁屏
  时间戳裁决不受影响。
- 测试:14/15/16 字边界、3/4 字符 run 边界、`QZP8842`/`A1B2`/`R2D2`、
  纯数字/纯字母/日期时刻/全角、低 conf 标识不予放行、NaN floor、空输入;
  另加 4 组 proptest(混合 run 必放行、单一字符类必不放行、门槛契约、
  任意 Unicode 不 panic)。
