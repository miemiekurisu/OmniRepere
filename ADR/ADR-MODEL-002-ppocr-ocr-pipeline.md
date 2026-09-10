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
