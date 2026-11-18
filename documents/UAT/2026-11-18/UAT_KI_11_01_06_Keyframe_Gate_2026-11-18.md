# UAT · 视频关键帧 caption 近重复门控（KI-2026-11-01-06）

日期：2026-11-18 CST
环境：Windows 11 x64，`cargo test -p ps-engine`（debug），rustc 1.98.0
范围：`crates/ps-engine/src/indexer.rs` → `video_frame_lanes`

## 1. 结论

- 已实现修复方向 1（pHASH 近重复门控），**未**实现方向 2（帧数按时长自适应）与方向 3（caption 迁移 idle backfill）。
- identity 证据（`image-vectors` 侧的 video phash tail）**零变化**：门控只影响 PicoDet + VLM，不影响哈希采集。
- 真实媒体库重扫 **未执行**：staging 索引是用户指定的相对压测基线，禁止重扫。
  因此本文**不**宣称已测到端到端收益，只给出机制与单元级证据。

## 2. 机制

| 项 | 取值 | 说明 |
|---|---|---|
| 阈值 | `KEYFRAME_CAPTION_MIN_HAMMING = 8` | 与"同一 held shot 相邻帧"实测 0–6 bits、"真实转场"≥12 bits 对齐 |
| 首帧 | 必定 caption | 保证视频不会 0 caption |
| 参考帧 | 仅被 caption 的帧 | 转场后按新场景比较，避免与陈旧帧漂移比较 |
| `phash == 0` | 放行且不替换参考 | 无法证明相似时宁可多算一次 |
| 阈值 0 | 门控关闭 | 便于 A/B 与回退 |
| 阈值 > 64 | clamp 到 64 | 64 位 pHash 域，避免"拒绝一切"的无效配置 |
| 观测 | `Indexer::frame_skips()` | `AtomicU64` `Relaxed`，与 `frame_errors()` 同口径 |
| 日志 | `tracing::debug!` | 不落 INFO，避免每帧一条刷屏 |

成本：每帧一次 XOR + `count_ones()`，无分配；pHash 每帧本来就要算（identity 证据），本次只是把计算从"cap 内才算"改为"每帧算一次"。

## 3. 测试

| 测试 | 覆盖 |
|---|---|
| `keyframe_caption_gate_collapses_near_duplicates_at_the_boundary` | MIN-1 折叠 / MIN 新场景 / MIN+1 新场景 / 参考帧前移 |
| `keyframe_caption_gate_treats_unprovable_hash_as_admit_without_reference` | `phash == 0` 放行且不顶替参考 |
| `keyframe_caption_gate_zero_threshold_disables_and_high_clamps` | 0 关闭门控；`u32::MAX` clamp 到 64（仅全反转距离 64 通过） |
| `keyframe_caption_gate_captions_one_frame_per_held_shot` | 验收形状：8 帧、两段 held shot → 2 次 caption |

回归（同一二进制，`--lib frame` 过滤）：16 passed / 0 failed，含

- `frame_lane_real_video_pipeline_structural`（真实视频管线结构）
- `video_keyframe_phashes_lands_on_identity_tail`（identity 证据不变）
- `video_keyframe_phashes_real_artifact`
- `video_heavy_async_defers_keyframe_lane_and_enqueues_video_job`

## 4. 未验证项（必须由下次允许重扫时闭环）

1. 真实视频集上的 `frame_skips()` 绝对值，以及 `lane.vlm` 次数相对 KI-2026-11-01-06 基线（每视频 8 次）的下降幅度。
2. 召回对照：视频语义查询 Recall@20 不因少 caption 而退化。门控只合并"视觉几乎相同"的帧，理论上不丢场景，但需要实测确认。
3. 短视频仍按 8 帧封顶采样（方向 2 未做）。

## 5. 已知风险

- 阈值 8 来自 2026-11-01 的采样分布（近重复 0–6 bits / 转场 ≥12 bits），中间区间（7–11）未专门采样；
  若某些素材（慢速淡入淡出、渐变色块）落在此区间，会出现"转场被判为近重复"。
  `frame_skips()` 与抽取到的 phash 序列能在下次重扫时暴露该情况。
- 门控是**顺序**比较（只与最近一次 caption 帧比较），长镜头缓慢平移可能逐步漂移而不被折叠；
  这是有意的保守取舍（宁可多 caption，不误折叠）。