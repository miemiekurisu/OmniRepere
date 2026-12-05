# PersonalSearch / OmniRepere — Pre-Release Known Errors（经代码复核版）

**日期**：2026-12-04
**基线**：git HEAD `f8a724b`，workspace version `1.1.0`（`Cargo.toml`）
**性质**：本文是 **pre-release 最终代码审计** 的配套《Known Errors》。它把长期问题日志
`documents/audit/KNOWN_ISSUES.md` 中**所有仍标为未关闭**的条目，逐条对照**当前**生产代码复核，
给出「确实还存在 / 已修但索引未更新 / 部分修复 / 静态不可判定」的结论与**当前行号证据**。
**不改任何 production code。**

> 为什么需要本文：`KNOWN_ISSUES.md` 的索引表存在**漂移**——唯一的 P0（KI-2026-11-26-01）在索引中仍写
> 「已记录（未修改 production code）」，但其生产代码**已经修复**（见下文 §1）。因此发布前不能直接信任状态标签，
> 必须对照当前代码重新判定“哪些问题确实还存在”。

复核方法：对每条问题读取其 `KNOWN_ISSUES.md` 原始声明与代码引用 → 在当前源码中按符号/常量/字符串重新定位
（行号可能已漂移）→ 判定缺陷是否仍在。证据一律给 `path:line`。

---

## 结论总览

| 判定 | 条数 | 说明 |
|---|---|---|
| ✅ 已修复（索引漂移，应更新状态） | 1 | 唯一 P0 已在代码中解决 |
| 🟠 部分修复（残留缺陷仍在） | 1 | dotfiles 跳过 |
| 🔴 确实仍存在（静态可证） | 13 | 行为/口径缺陷，当前代码仍如描述 |
| ⚪ 静态不可判定（运行期观测项） | 4 | 内存/延迟水位，需运行期取证 |

**严重性分布（仍存在+部分修复，共 15 条）**：P1 × 3、P2 × 8、P3 × 1、P4 × 2。
**当前代码中无开放 P0。**

---

## §1. ✅ 已修复但索引未更新（必须回写 KNOWN_ISSUES 索引）

### KI-2026-11-26-01 — 查询侧 CLIP 文本塔契约断裂（原 P0）
- **索引状态**：`已记录（未修改 production code）`
- **复核判定**：**已修复**（本会话独立逐行复核）。
- **当前证据**：
  - `crates/ps-model/src/clip.rs:487` `if let Some(out) = outputs.get("text_embeds")` —— 用 `.get()`，**不再是 Index 访问**，缺失输出名不会 panic。
  - `crates/ps-model/src/clip.rs:514` `else if let Some(out) = outputs.get("last_hidden_state")` —— 支持上游 M-CLIP 的 `last_hidden_state` 契约；`:293` `cls_slice` 做有界 CLS pooling，`:75` `ClipTextDense` 严格解析外置 `text_dense.safetensors` 并投影。
  - `crates/ps-model/src/clip.rs:539` `return Err(ClipError::MissingOutput(...))` —— 两种输出名都没有时**返回可判定错误**，不 panic。
  - `crates/ps-engine/src/lib.rs:765` `ClipTextTower::open_with_dense(..., self.text_dense.as_deref(), ...)`；`:5322` `let dense_path = dir.join(L2_CLIP_DENSE_FILE)`、`:5323` `dense_path.exists().then_some(dense_path)`、`:5362` `ClipPlane::new(..., dense_weights, ...)` —— daemon 在工件存在时**自动接线** dense。
  - `crates/ps-engine/src/lib.rs` `embed_text_gated` 在 open 失败时 `text_open_failed.store(true)` 且**终态化**，不再每次查询重试 → 不再固定撞 2 s deadline。
- **残留风险**：语义图像召回要真正生效，仍依赖打包随附 `text_dense.safetensors`（已由 KI-2026-11-25-05 的 Build-Staging 装配守卫保证）。工件缺失时为**优雅失败**（本进程禁用图像召回），非崩溃。
- **动作**：把 `KNOWN_ISSUES.md` 该条状态改为「已修复（代码已落地，索引此前漂移）」。

---

## §2. 🟠 部分修复（残留缺陷仍在）

### KI-2026-11-25-10 — 名字以 `.` 开头的文件/目录被跳过（P2）
- **索引状态**：`已记录（待产品决策）`
- **复核判定**：**部分修复**。
- **当前证据**：
  - 已新增 `include_hidden` 策略/IPC（`SetIncludeHidden`、`INCLUDE_HIDDEN_KEY`），Windows 侧 walker 与 watcher 受其门控：`crates/ps-fs/src/portable.rs:120` `let hidden = hidden && !limits.include_hidden;`、`crates/ps-fs/src/watcher.rs:151` `if dot_hidden && !include_hidden { return true; }`。
  - **残留**：`crates/ps-fs/src/lib.rs:380` `file_name.starts_with('.') || (!limits.include_hidden && hidden_attribute(&path))` —— POSIX walker 对 `.` 前缀名**仍无条件跳过**，即使 `include_hidden=true`；且默认仍整树剪除点号目录。
- **动作**：若 Linux/macOS 为正式目标平台，需对齐 POSIX walker 的 `include_hidden` 语义；否则在《Known Limitations》明确“默认不索引点号目录，且 POSIX 下不可开启”。

---

## §3. 🔴 确实仍存在（静态可证）

### P1

#### KI-2026-11-25-07 — 应用内模型下载不热生效；BGE 车道把“本进程未装载”误报为“BGE 工件缺失”
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/lib.rs:4641` `bge: Self::model_lane_status(bge_ready, bge_ready, true, true, "BGE")`，`loaded` 与 `ready` 同喂运行期 `embedder.is_some()`（`:4583`），**无磁盘工件旁证**；最终 else 走 `:4690` `format!("{name}工件缺失")`。`open_embedder` 仅在构造期调用（`:4331`/`:4838`），**无重载路径** → 下载完成不热生效。

#### KI-2026-11-25-08 — ASR 诊断把“从未尝试打开”编造成“ASR 打开失败”
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/lib.rs:4626-4632` `speech_open_plan(...).err().unwrap_or("ASR 打开失败")` —— 工件齐全时 preflight 返回 `Ok`，`.err()` 为 `None`，`unwrap_or` **捏造**一个从未发生的失败。真实 `open_speech`（`:5417`，仅构造期一次）的 bail 原因未存入状态供诊断读取。

#### KI-2026-11-25-09 — per-root `files` 进度计数冻结后跳变，与 `hashes` 口径矛盾
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/indexer.rs:1819` `progress_tracking.store(true, ...)` 仅在 `scan_complete` 分支置位，`:1825` 于 `apply_upserts` 后清零；`:3883`/`:3917` 仅在 `progress_tracking==true` 时 `indexed_files.fetch_add`。窗口外的 ingest 被攒成一次跳变；`hashes` 为独立 per-content 计数 → 两套口径并存矛盾。

#### KI-2026-11-24-02 — llvm-cov 覆盖率未达 AGENTS §5.1 的 100% 发布门
- **判定**：仍存在（**发布门未过**）。
- **证据**：`xtask/coverage-policy.txt` `min-lines 82`；记录实测 **35,318 / 42,737 = 82.64%**，**7,419 行未覆盖 / 71 文件**；`ps-engine/src/lib.rs` 3,501 行、三进程入口合计 1,078 行为主要缺口。6 个 crate（ps-asr/ps-concepts/ps-config/ps-domain/ps-eval/ps-text）已达 100%。
- **说明**：这是**过程/发布门**违例（§5.1 要求行/函数/区域 100%），非运行期崩溃。按 DoD 它是发布阻断项，需用户裁决（补齐 or 显式豁免并记录）。

### P2

#### KI-2026-11-22-01 — `ps stop` 返回成功但三进程未必在 40 s 内退出
- **判定**：仍存在。
- **证据**：`apps/ps-cli/src/main.rs:458` `Command::Stop => match conn.request(Request::Shutdown)?`、`:459` `Response::Bye => Ok("daemon stopping".into())` —— 发一帧 `Shutdown` 即报成功，**不等待退出、无超时、无升级 kill**。

#### KI-2026-11-25-06 — VLM 车道状态误报“后台服务未启用”
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/lib.rs:4651` `vlm_lane_status(...)`、`:4714-4720` `} else if ready && !heavy_enabled { ... "重型车道未运行（后台服务未启用）" }`；缺文本向量时 light plane 失败 → `heavy_enabled=false`（`:4582`）而 `vlm_ready=true`，落入该分支。未区分“缺文本向量”与“服务关闭”。

#### KI-2026-11-25-13 — 预览缓存 256 MiB 硬编码、不可配置
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/preview.rs:31` `pub const PREVIEW_CACHE_BYTES: u64 = 256 * 1024 * 1024;`，`:131` `open_generate(...)` 直接传入，无 `preview_cache_mb` 配置项。大库下早期预览被 LRU 永久逐出。

#### KI-2026-11-25-14 — 单边 > 8192 px 的长截图被 axis 上限整体拒绝
- **判定**：仍存在。
- **证据**：`crates/ps-media/src/photo.rs:35` `pub const PHOTO_DECODE_MAX_AXIS: u32 = 8_192`，`:917` `width > max_axis || height > max_axis` 在面积检查（`:926`）之前即返回 `TooLarge`，无降采样路径。OCR/CLIP/PicoDet/pHash 四条像素车道全部丢失。

#### KI-2026-11-30-01 — analysis-lane 持久化策略优先于 config seed
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/lib.rs:3943` `fn load_analysis_lanes`、`:3975` `l2_stored.unwrap_or_else(|| lane_env_override(...).unwrap_or(defaults.l2))` —— 既有 data 目录上改 `config.toml` 的 `l2=false` 不生效；回归测试 `lib.rs:16561 saved_analysis_lanes_win_over_config_seed()` 固化此行为。无 `analysis_policy = "config"|"saved"` 覆盖开关。

#### KI-2026-12-01-01 — 视频抽帧注释称“均匀采样”，实际取解码顺序前 8 个关键帧
- **判定**：仍存在。
- **证据**：`crates/ps-media/src/frames.rs:2` `uniformly-sampled keyframes`（注释）与 `crates/ps-media/src/pipeline.rs:283-296` `-skip_frame nokey ... -frames:v`（解码序前 N 关键帧，8 clamp）不一致；长 GOP/片头黑场只覆盖开头。

#### KI-2026-12-01-02 — 视频相似判定复用文本 `SIMHASH_HAMMING_MAX=6`，未按视频标定
- **判定**：仍存在。
- **证据**：`crates/ps-engine/src/text_fp.rs:20` `SIMHASH_HAMMING_MAX: u32 = 6`；`crates/ps-engine/src/lib.rs:11238-11249` 无序 best-pair（任一探针帧 × 任一候选帧取 `min`）后 `best <= SIMHASH_HAMMING_MAX`。无视频专用阈值、无时间轴对齐、无黑场过滤 → 黑场/片头易假阳性。

### P4

#### KI-2026-11-25-15 — 解码拒绝诊断把 axis/零尺寸/面积三种原因统一打印为 “N pixels above policy”
- **判定**：✅ 已修复（RC8，2026-12-06）。
- **证据**：`DecodeRefusal::{ZeroDimension,AxisExceeded,AreaExceeded,PlaneOverflow}` + 分因 Display；`decode_refusal_for()` 边界单测覆盖 zero / axis±1 / area±1 / overflow / 文案。

#### KI-2026-11-25-16 — 状态行 `hashes=Xc/0r` 漏算采样车道
- **判定**：✅ 已修复（RC8，2026-12-06）。
- **证据**：`RootStatus` 追加 `hash_samples/hash_failures`（serde default 兼容旧端）；indexer 两条车道读失败均计数并 WARN；CLI 状态行 `hashes=Xc/Yr/Zs/Wf`；UAT 收敛比较纳入两计数；五分支测试断言。

---

## §4. ⚪ 静态不可判定（运行期观测项，需运行期取证）

这些是内存/延迟水位观测，静态代码无法判“是否仍存在”；其是否构成缺陷取决于运行期曲线。
发布前若要关闭，需按各条给出的复测方案在**固定机器**取证（AGENTS §13.1）。

| 编号 | 严重性 | 观测 | 复测要点 |
|---|---|---|---|
| KI-2026-11-25-12 | P2 | GUI 设置页打开期 Private Bytes 单调线性增长（记录 +0.185 MB/min，201 点 R²≈0.9998） | 设置页开/关各 30 min 采样 A/B 曲线；候选机理在 `apps/ps-gui-native/SettingsWindow.cpp:924/630/3405`（1 Hz 探测与每秒 XAML 本地值替换），**未取证，禁止当作已定位泄漏** |
| KI-2026-11-21-03 | P3 | queryd 持续查询下驻留 ~390 MB WS | 记录判定有界非泄漏（500 次查询后稳定 350–352 MB Private）；beta 不动作 |
| KI-2026-11-30-02 | P3 | queryd 空闲常驻 ~512–532 MiB | 一次性装载后部分归还、无上行斜率 |
| KI-2026-11-25-11 | P3 | 单字 CJK 查询延迟约为多字/ASCII 的 4 倍 | “随文档数超线性增长”已被反证；属固定倍率，非泄漏 |

> 另有 **KI-2026-11-14-08（P3）**：视频预览只有首帧封面+场景字幕，**无应用内播放/分段预览**——属**延后的功能缺口**（非缺陷），当前仍未实现，列入《Known Limitations》。

---

## §5. 发布前建议动作（按优先级）

1. **回写索引**：把 KI-2026-11-26-01（P0）状态改为“已修复”，消除索引漂移（否则发布说明会错报一个不存在的 P0）。
2. **裁决覆盖率门**（KI-2026-11-24-02，P1）：按 DoD §5.1 它是发布阻断项。要么继续按 `coverage-policy.txt` 的棘轮计划补齐，要么由用户**显式豁免**并在发布说明记录当前 82.64% 与缺口分布。
3. **诊断诚实性三连**（KI-2026-11-25-07/08/06，P1/P2）：BGE/ASR/VLM 车道状态会对新用户**误报**（“工件缺失/打开失败/后台服务未启用”）。这类误报会直接污染首启体验与取证，建议发布前修复或在 UI 文案降级为中性描述。
4. **进度口径**（KI-2026-11-25-09，P1）：`files` 冻结后跳变是用户多次反馈的进度不可信来源，建议纳入发布前修复窗口。
5. **其余 P2/P4**：媒体解码上限（14）、视频采样与相似（12-01-02）、预览缓存可配（13）、`ps stop` 可靠性（22-01）、analysis-lane 策略覆盖（30-01）——按产品节奏排期，发布说明以《Known Limitations》披露。（15/16 已在 RC8 修复，移出本条。）
6. **运行期观测项**（§4）：在固定机器执行既定 A/B/C 复测再决定是否作为发布阻断；尤其 KI-2026-11-25-12 的 GUI 内存斜率应取证定性。

---

## §6. RC 修复复核更新（2026-12-06）

> 本文正文是 HEAD `f8a724b` 时的只读审计快照。下述条目在 RC 修复窗口（`92dff2a` →
> 本轮）已落地；正文中的“仍存在/待修”判定以本节为准。门禁：`fmt --check` / `check` /
> `clippy -D warnings` 全绿；workspace `--all-targets --all-features` 全量测试 3043 passed / 0 failed。

| KI | 原判定 | 2026-12-06 状态 | 证据 |
|---|---|---|---|
| KI-2026-11-25-07 BGE 误报 | P1 | ✅ 已修复 | `bge_lane_status()`（`crates/ps-engine/src/lib.rs`）区分 loaded / 装载失败(真实错误) / 重启生效 / 工件缺失；提交 `287fc8c` |
| KI-2026-11-25-08 ASR 捏造打开失败 | P1 | ✅ 已修复 | `asr_lane_status()` 消费 preflight 原因与 `speech_open_error`；提交 `287fc8c` |
| KI-2026-11-25-09 进度冻结跳变 | P1 | ✅ 已修复 | `ProgressTrack::Complete/PartialNewOnly` + 摄入即计数；提交 `cb6d7b8` |
| KI-2026-11-22-01 `ps stop` 假成功 | P2 | ✅ 已修复 | `wait_for_daemon_exit(..., STOP_TIMEOUT, STOP_POLL)`（`apps/ps-cli/src/main.rs`）；提交 `92dff2a` |
| KI-2026-11-25-10 POSIX 点文件 | P2 | ✅ 已修复 | `(starts '.' \|\| hidden_attribute) && !include_hidden`（`crates/ps-fs/src/lib.rs:380`）；提交 `12e0476` |
| KI-2026-11-25-06 heavy 车道误报 | P2 | ✅ 已修复（本轮） | `heavy_lane_block_reason()` 四态原因 + 两个车道投影消费；5 分支单测 |
| KI-2026-12-01-01 抽帧注释不实 | P2 | ✅ 注释已修复（本轮） | `crates/ps-media/src/frames.rs` 模块文档改为“解码序前 N 个关键帧”；分段均匀采样按计划延后并披露 |
| KI-2026-11-25-15 解码拒绝诊断同句 | P4 | ✅ 已修复（本轮） | `DecodeRefusal` 四成因 + 分因文案；边界/文案单测 |
| KI-2026-11-25-16 采样车道计数缺失 | P4 | ✅ 已修复（本轮） | `hash_samples/hash_failures` + WARN + IPC/CLI/UAT 投影；五分支计数断言 |

### 仍开放（披露 / 延后，不改 RC 代码）

- KI-2026-11-25-13 预览缓存 256 MiB 硬编码；KI-2026-11-25-14 单边 >8192 px 拒绝；
  KI-2026-11-30-01 analysis-lane 持久化优先于 config；KI-2026-12-01-02 视频相似复用文本 Hamming 阈值。
- KI-2026-11-24-02 覆盖率门（生产口径 **86.00% 行**，23,130 / 26,894；函数 3,407 / 6,465 = 52.69%；
  AGENTS §5.1「零未覆盖行」判定 FAIL）仍待用户显式豁免或棘轮补齐。89.91% 是含 `#[cfg(test)]`
  脚手架的原始 lcov 求和，不是发布门口径；发布门口径只统计生产范围。

---

*本文正文仅为只读审计结论（基于 HEAD `f8a724b`）。§6 由 RC 修复窗口回写；证据行号随代码演进可能漂移。复核记录见 `_tmp/audit/rc_rc7/`（可随 `_tmp` 清理）。*
