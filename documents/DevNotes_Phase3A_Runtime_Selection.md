# Phase 3A 运行时选型取证(2026-09-09)

Provider:websearch 取证(ort 官方 docs/lib.rs/生产案例 + ONNX vs OpenVINO 对比 + Xberg pure-Rust tract 走查)。权威文档不动;本文件为开发侧记录,3B 引入时引用。

## 候选与结论

| 维度 | ort(ONNX Runtime) | OpenVINO | tract(pure Rust) |
|---|---|---|---|
| 版本/许可 | 2.0.0-rc.13,MIT;ONNX Runtime MIT | Apache-2.0 | MIT/Apache-2.0/Zlib |
| 平台 | win/macOS/Linux 全覆盖,wasm 也内建 | Intel 主优化(通用),Rust 绑定生态较弱 | 纯 Rust 全平台(含 wasm) |
| 文本 embedding 生态 | **最强**(TEI/FastEmbed/Ahnlich 均生产使用) | 可跑但社区少 | BGE 类 transformer 通常能跑,但**覆盖缺口已实证**(Loop/量化导出/symbolic batch bug) |
| CPU 延迟 | 基线 | Intel CPU +15~20%,非 Intel 并无优势 | 结果一致承认"trade CPU latency for portability" |
| 二进制体积 | native lib 可 load-dynamic 或静态(几十 MB) | 巨大(50MB+) | 最小 |
| Maintenance | 活跃,2026 持续发版 | Intel 节奏 | Sonos 维护,模型覆盖逐版本推进 |

**决定:3A 选 ort 2.0.0-rc.13。** 论据:
1. PersonalSearch 三平台桌面应用,没有 wasm/Android 需求 — tract 的便携性收益不兑现,而其延迟与模型覆盖成本真实存在;
2. 本项目后续计划(BGE 文本语义 → CLIP/OCR/ASR)全部是 ONNX 工件分发,ort 单一 seam 即可承载,避免模型×运行时矩阵;
3. 文本 embedding 场景 ort 是生产事实标准(TEI/FastEmbed 均生产级),配套经验教训多,问题的可搜性与 roadblocks 概率最低;
4. OpenVINO 的 Intel-only 优化对本项目没有锁定价值,未来若需要可经 ONNX Runtime 的 OpenVINO EP 再评估,不需要第二个顶层接口;
5. 大体积 native 依赖用 `load-dynamic` 特性控制:把 ONNX Runtime 的动态库作为运行时可选件(下载清单即 MODEL_BOM.json 管理)。

## 落地计划(3B)
1. `crates/ps-model`:模型 runtime holder(单 session,guarded;`ModelPool` 预算下运行);
2. 首选模型文本语义:`BAAI/bge-small-zh-v1.5` ONNX(weight license 需 MIT/开源商用确认、MODEL_BOM.json 录入);
3. 下载链:`_tmp/downloads` → `_tmp/models`;HF 镜像/校验均由 ps-testgen/工具脚本承担;
4. 预算解码(embeddings):输入按 token 上限截断(≤256?3B 定),`ark/Edge tokenizers` 用官方 tokenizers crate(unsafe 面 audit);
5. 3C:FlatExact 向量后端(内存有界,norm 距离 dot-product;向量由 BGE 768/512 维定形 — bge-small-zh-v1.5 是 512 维)。

## 风险记录
- ort 还在 rc 版本号;升 stable 或变更 API 需要跟随(API surface 已较稳定,生产案例众多);
- 静态开启时需要 build 下载/编译原生库 — 首选 `load-dynamic` + 运行时自检,阻止 build 阶段网络依赖;
- tract fallback seam **不预先实现**(YAGNI;真正需要 wasm 时再加)。
