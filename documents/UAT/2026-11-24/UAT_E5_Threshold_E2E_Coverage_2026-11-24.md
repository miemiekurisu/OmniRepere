# UAT — e5 阈值重标、判定集 E2E 与覆盖率实测（2026-11-24）

- 仓库 HEAD：`d7b684a`（测量时工作树含 `crates/ps-engine/src/lib.rs` 的相对门限参数化改动）
- 制品：`_tmp/target/release`（`personal-indexd.exe` / `personal-queryd.exe` / `personal-searchd.exe` / `ps.exe` / `ps-bench.exe`，2026-11-24 10:25–10:32 构建）
- 模型：`_tmp/downloads/e5small/model_quantized.onnx`（118,308,185 B）+ `tokenizer.json`（17,082,730 B），int8 ONNX，`intra=1`
- 工具链：rustc 1.98.1、cargo-llvm-cov 0.9.0、16 逻辑 CPU / Windows 11
- 原始日志（`_tmp/logs/`，按 AGENTS.md §15 不提交）：`e5-threshold-probe.log`、`eval-judgment-2026-11-24.log`、`cov-workspace-clean-2026-11-24.log`

对应交付文档：`documents/pre_release/PersonalSearch_PreRelease_检索审计修复与多语言Embedding切换_整合方案_2026-11-23.md` C2 的 208 / 210 / 215 三行，以及 `ADR/ADR-MODEL-006-multilingual-e5-small.md` 的「阈值」与「准入 Gate 现状」。

---

## 1. e5 相似度阈值重标（pre-release C2 第 208 行）

### 1.1 为什么要重标

`VECTOR_MIN_SIMILARITY = 0.60` 是从旧 BGE 车道继承的绝对下限。换模型后 e5 的余弦刻度明显更“平”——无关样本也普遍落在 0.8 附近，0.60 在下限意义上不再有区分能力。

生产门限是 `max(floor, ratio * top1)`（`ps-engine::Engine::admit_semantic_hits`），其中 `ratio` 原本与 CLIP 共用 `SEMANTIC_RELATIVE_RATIO = 0.90`，而这个 0.90 同样是在 BGE 上校准的。

### 1.2 测量语料与方法

- 判定集：`ps_eval::judgment_set_v1()`，318 条判定，133 个文档被嵌入，42,294 个 query×doc 对，其中 276 个正例。
- 查询与文档分别按 e5 的 `query:` / `passage:` 前缀嵌入（真实生产的嵌入形状）。
- 探针：`crates/ps-model/benches/e5_threshold_probe.rs`（release / int8 / intra=1，`harness = false`，零新增运行依赖）。

### 1.3 绝对下限的分布

```
positives n=276   p5=0.778  p50=0.885  p95=0.925
negatives n=42018 p50=0.804 p95=0.850  p99=0.863  max=0.914
```

| gate | TPR | FPR | 每查询平均负例数 ≥ gate |
|---|---|---|---|
| 0.50 | 1.000 | 1.000 | 132.13 |
| 0.55 | 1.000 | 1.000 | 132.13 |
| 0.58 | 1.000 | 1.000 | 132.13 |
| **0.60（当前）** | **1.000** | **1.000** | **132.13** |
| 0.65 | 1.000 | 1.000 | 132.13 |
| 0.70 | 1.000 | 1.000 | 132.10 |
| 0.75 | 1.000 | 0.953 | 125.96 |
| 0.80 | 0.819 | 0.567 | 74.91 |
| 0.85 | 0.641 | 0.050 | — |
| 0.86 | 0.623 | 0.014 | — |
| 0.87 | 0.609 | 0.005 | — |
| 0.90 | 0.228 | 0.001 | — |

结论：**0.60 在 e5 上 TPR = FPR = 1.000，完全不起过滤作用**。若只靠绝对下限，把阈值提到 0.85 才能把 FPR 压到 5%，但代价是 TPR 掉到 0.641——绝对下限不是合适的旋钮。

补充：正例的排名分布为 top1 69.2% / top5 84.4% / 中位排名 1，说明 e5 的**排序**质量是好的，问题只在“有多少行被放进来”。

### 1.4 相对门限（真正起作用的旋钮）

| ratio | floor | TPR | FPR | 每查询保留行数 |
|---|---|---|---|---|
| 0.80 | 0.60 | 1.000 | 1.000 | 132.9 |
| 0.85 | 0.60 | 1.000 | 0.984 | 130.9 |
| 0.90 | 0.60 | 1.000 | 0.728 | 97.1 |
| 0.92 | 0.60 | 0.993 | 0.510 | 68.3 |
| 0.94 | 0.60 | 0.986 | 0.320 | 43.1 |
| 0.95 | 0.60 | 0.982 | 0.242 | 32.8 |
| 0.96 | 0.60 | 0.975 | 0.182 | 24.8 |
| 0.97 | 0.60 | 0.946 | 0.134 | 18.6 |
| **0.98** | 0.60 | **0.909** | **0.080** | **11.4** |

（floor 取 0.60 与取 0.00 的结果完全一致，再次证明绝对下限在 e5 上不参与决策。）

### 1.5 决定与落地

- 文本通道：`SEMANTIC_RELATIVE_RATIO_TEXT = 0.98` —— TPR 0.909 / FPR 0.080 / 每查询 11.4 行，配合 `SEMANTIC_HIT_CAP = 20` 后语义面保持“补充召回”定位，不会淹没词法车道。
- CLIP 通道：`SEMANTIC_RELATIVE_RATIO_CLIP = 0.90` 保持不变（CLIP 余弦刻度与 e5 无关，文本通道的重标不应挪动图像召回）。
- `VECTOR_MIN_SIMILARITY = 0.60` **不修改**：`ps-config/src/lib.rs`、`Stage.ps1`、`Package.ps1` 三处口径无需变动，它继续充当跨模型的安全下限。
- 代码：`crates/ps-engine/src/lib.rs` 中 `admit_semantic_hits(hits, floor, relative_ratio)` 参数化；调用点 5521（CLIP）与 5800（文本）。
- 测试：原 6 个 admit 用例更新为显式传参；新增 `admit_semantic_hits_text_ratio_cuts_the_inherited_plateau`、`admit_semantic_hits_clip_ratio_keeps_its_calibrated_plateau`，后者专门证明两个平面确实各用各的 ratio。

---

## 2. 判定集 E2E（pre-release C2 第 210 行）

命令（`PS_UAT_BIN_DIR` 必须为绝对路径，相对路径会报 missing binary）：

```powershell
$env:PS_UAT_BIN_DIR='D:\workspace\github\personal_search\_tmp\target\release'
$env:PS_MODEL_DIR='D:\workspace\github\personal_search\_tmp\downloads\e5small'
cargo test -p ps-uat --test eval_scenarios -- --test-threads=1 --nocapture
```

结果：`1 passed; 0 failed; ... finished in 25.63s`

```
avg  R@5=0.997 R@20=0.998 R@50=0.998  MRR@20=0.812 nDCG@20=0.860  MRR@5=0.812 nDCG@5=0.859
latency-all  p50=8.16ms p95=11.95ms p99=15.00ms  (2226 samples)
```

对照 2026-11-15 的 bge 基线（同语料）：R@5 0.840 / MRR@20 0.655 / nDCG@20 0.702 —— 三项全部改善。

抽检：

- 中文“北京大学” → `北京大学招生简章.txt` rank 1。
- 英文 `meeting report` → `meeting report.txt` rank 1。
- 跨语言对（`ribbon 缎带`、`theater 剧院` 等）在同文档上 R@5 = 1.000，混合脚本查询不再失败。

验收门槛（R@5/20/50 ≥ 0.5、MRR@20 ≥ 0.4、nDCG@20 ≥ 0.5）全部满足。

该测试自行拉起一对临时 daemon，索引落在 `_tmp/e2e/eval-a55-*`，**不触碰 staging 索引**。

---

## 3. 覆盖率实测（pre-release C2 第 215 行）

### 3.1 测量口径与命令

覆盖率必须在**全工作区重编译并重跑全部测试**后测量。只跑子集会让 profraw 与旧源码的目标文件混合，
得到不可信的并集（本次先用 4 个 crate 的部分运行测过一次，得到 55.25% 的无意义并集，已弃用）。

```powershell
# 门径单一来源：xtask/coverage-policy.txt（地板 + 逐项写明理由的非生产目标）
cargo xtask coverage            # 生产口径 -> _tmp\coverage\lcov.info + 策略地板判定
cargo xtask coverage-audit --from _tmp\coverage\lcov-clean-2026-11-24.info
# 上面 coverage 的手工等价展开（见 xtask/src/main.rs::coverage_args）
cargo llvm-cov clean --profraw-only
$env:CARGO_TARGET_DIR='C:\Users\Kurisu Chan\.cache\ps-llvmcov'
$env:CARGO_BUILD_JOBS='2'   # 16 逻辑核上 3+ 会触发 os error 1455
cargo llvm-cov --workspace --all-features --tests --no-report -- --test-threads=4
cargo llvm-cov report --lcov --output-path _tmp\coverage\lcov-clean-2026-11-24.info
```

`--test-threads=4` 是硬要求：默认 16 线程会让 `timed_test!` 看门狗误杀重型探针（见第 4 节末段）。

结果：**54 个测试二进制全部 ok、0 failed、54 个 profraw（7,427,536 B）**，
`_tmp/logs/cov-workspace-clean-2026-11-24.log` 共 3,283 行。

### 3.2 口径缺陷与可执行门（2026-11-24 复核修正）

先前记录的行 72.96%（75,561 / 103,562）不是生产口径，而是 `--all-targets` 口径：三个 bench 二进制与
`xtask` 从未被执行，却以「已插桩 / 未命中」的形式进入分母，使分母虚高 18,331 行，缺口同时被这些
永不执行的 `main` 污染。该口径缺陷已根除，并且**不再依赖任何手抄数字**：

- `xtask/coverage-policy.txt` 是门径的单一来源（`min-lines 87` + 逐个写明理由的非生产目标排除）；
- `cargo xtask coverage` 以生产口径产出 lcov（`--tests`、`--test-threads=1`）并按策略排除非生产目标；
- `cargo xtask coverage-audit` 解析 lcov 后写出 `_tmp/coverage/coverage-report.md`，同时给出
  「棘轮地板」与「AGENTS §5.1 零未覆盖行」两个判定，任一不满足即 `exit 1`（AGENTS §42 禁止提交覆盖率报告，
  故报告只存在于 `_tmp`，文档中的快照必须标注测量日期）；
- 策略漂移判失败：排除项在 trace 中没有任何记录、或 §5.4 例外匹配不到任何插桩文件，都记为 violation。

### 3.3 全局（生产口径，逐行来自生成报告）

| 指标 | 数值 |
|---|---|
| 策略地板（棘轮） | `min-lines 87` |
| 生产口径行覆盖 | 72,380 / 83,098 = **87.10%** |
| 未覆盖行 / 含未覆盖行的文件 | **10,718** 行 / 78 个文件 |
| 全 trace（含非生产目标） | 72,816 / 85,231 = 85.43%（12,415 行未覆盖） |
| 棘轮地板判定 | PASS |
| AGENTS §5.1 零未覆盖判定 | **FAIL** |

AGENTS §5.1 的口径是行 / 函数 / 区域三项均 100%；生产口径行 87.10% 已足以说明未达成。
函数级数字见生成报告 `production functions` 行（合并 trace 的 FN 记录含未展开的内联副本，仅作旁证）。

### 3.4 按 crate（生产口径，逐行复制自 `_tmp/coverage/coverage-report.md`）

| crate | files | files with uncovered lines | lines | covered | % | uncovered |
|---|---|---|---|---|---|---|
| `ps-engine` | 29 | 21 | 43643 | 36452 | 83.52% | 7191 |
| `ps-cli` | 1 | 1 | 2628 | 1812 | 68.94% | 816 |
| `ps-fs` | 11 | 11 | 4924 | 4357 | 88.48% | 567 |
| `ps-media` | 7 | 7 | 5245 | 4683 | 89.28% | 562 |
| `ps-model` | 8 | 8 | 3880 | 3401 | 87.65% | 479 |
| `ps-ipc` | 5 | 5 | 5295 | 5005 | 94.52% | 290 |
| `ps-search` | 12 | 8 | 6743 | 6493 | 96.29% | 250 |
| `ps-daemon` | 1 | 1 | 451 | 335 | 74.27% | 116 |
| `ps-queryd` | 1 | 1 | 965 | 859 | 89.01% | 106 |
| `ps-business` | 1 | 1 | 1880 | 1786 | 95.00% | 94 |
| `ps-engine-state` | 3 | 3 | 1161 | 1084 | 93.36% | 77 |
| `ps-indexd` | 1 | 1 | 237 | 175 | 73.83% | 62 |
| `ps-exec` | 4 | 4 | 1659 | 1615 | 97.34% | 44 |
| `ps-log` | 1 | 1 | 422 | 383 | 90.75% | 39 |
| `ps-vectors` | 2 | 2 | 1264 | 1242 | 98.25% | 22 |
| `ps-config` | 1 | 1 | 558 | 557 | 99.82% | 1 |
| `ps-eval` | 1 | 1 | 702 | 701 | 99.85% | 1 |
| `ps-text` | 1 | 1 | 156 | 155 | 99.35% | 1 |
| `ps-asr` | 4 | 0 | 725 | 725 | 100.00% | 0 |
| `ps-concepts` | 1 | 0 | 522 | 522 | 100.00% | 0 |
| `ps-domain` | 1 | 0 | 38 | 38 | 100.00% | 0 |

排除口径（`xtask/coverage-policy.txt` 逐项写明理由；依据 AGENTS §14 benchmark、§46 xtask、§12 发布 E2E）：

| target | files | lines | covered | % | written reason |
|---|---|---|---|---|---|
| `ps-bench` | 1 | 717 | 0 | 0.00% | benchmark harness (AGENTS 14), behaviour gated by xtask perf-smoke |
| `ps-ocr-bench` | 1 | 446 | 0 | 0.00% | OCR benchmark harness (AGENTS 14), not shipped in any artifact |
| `ps-vectors-bench` | 1 | 246 | 0 | 0.00% | vector scan benchmark harness (AGENTS 14), not shipped |
| `ps-uat` | 1 | 300 | 240 | 80.00% | release E2E driver, exercised by xtask e2e and eval_scenarios |
| `xtask` | 1 | 424 | 196 | 46.22% | build automation (AGENTS 46), runs at development time only |

### 3.5 最大单文件缺口（生成报告 worst 表前 12 行；另有 18 个文件未列出）

| file | lines | covered | % | uncovered | first uncovered lines |
|---|---|---|---|---|---|
| `crates/ps-engine/src/lib.rs` | 21340 | 15322 | 71.79% | 6018 | 157, 158, 159, 161, 170, 171, 172, 341 |
| `apps/ps-cli/src/main.rs` | 2628 | 1812 | 68.94% | 816 | 16, 17, 18, 50, 51, 52, 423, 424 |
| `crates/ps-engine/src/indexer.rs` | 6924 | 6285 | 90.77% | 639 | 473, 474, 475, 476, 478, 1152, 1153, 1154 |
| `crates/ps-media/src/photo.rs` | 2351 | 2134 | 90.76% | 217 | 218, 219, 220, 273, 277, 302, 306, 309 |
| `crates/ps-ipc/src/server.rs` | 1038 | 875 | 84.29% | 163 | 238, 239, 242, 243, 256, 395, 396, 397 |
| `crates/ps-model/src/ocr.rs` | 1036 | 877 | 84.65% | 159 | 48, 49, 50, 138, 139, 140, 141, 155 |
| `crates/ps-search/src/tantivy_backend.rs` | 3002 | 2856 | 95.13% | 146 | 245, 250, 252, 255, 256, 257, 258, 259 |
| `crates/ps-fs/src/usn_journal.rs` | 427 | 296 | 69.32% | 131 | 274, 275, 308, 309, 312, 313, 314, 316 |
| `crates/ps-fs/src/usn.rs` | 469 | 339 | 72.28% | 130 | 183, 191, 241, 247, 256, 257, 258, 261 |
| `crates/ps-fs/src/journal_watch.rs` | 375 | 252 | 67.20% | 123 | 53, 54, 55, 68, 141, 142, 146, 172 |
| `apps/ps-daemon/src/main.rs` | 451 | 335 | 74.27% | 116 | 35, 36, 37, 58, 59, 60, 61, 62 |
| `crates/ps-engine/src/model_download.rs` | 814 | 700 | 85.99% | 114 | 180, 197, 267, 341, 455, 456, 471, 481 |

### 3.6 AGENTS.md §5.4 例外核对

§5.4 只允许排除：生成代码、bindgen 产物、第三方代码、纯 ABI 声明、编译器生成的胶水。
**本次策略声明的 §5.4 例外为 0 条**，核对结果支持这一点：

- lcov 中 `third_party/` 的 `SF:` 记录为 **0 条**（vendored `third_party/zune-jpeg` 未插桩）；
- 生成型 CJK 表不在 `SF:` 列表内；无 bindgen / ABI 声明文件进入统计。

上表排除的 5 个目标不属于 §5.4 例外，而是**非 production 目标**（benchmark / 开发者工具 / 发布 E2E 驱动），
它们以「写出理由的排除项」进入策略并单独成表，因此不会再混进生产分母。真实缺口按性质归类：

- **真实缺口（必须补测试）**：`ps-engine` 7,191 行未覆盖，其中 `crates/ps-engine/src/lib.rs` 6,018 行是重型
  集成与降级分支；进程入口 `ps-cli`/`ps-daemon`/`ps-queryd`/`ps-indexd` 合计 1,100 行；Windows 内核与权限路径
  `ps-fs` 567 行；模型与媒体运行时 `ps-model` 479 + `ps-media` 562 行；IPC 服务端与帧边界
  `ps-ipc` 290 行。
- **非生产目标（按理由排除，不再混入生产分母）**：benchmark 三个二进制 1,409 行（AGENTS §14 的正式 benchmark
  需 release 构建 + 固定机器，跑它们不属于单元测试覆盖）、`xtask` 228 行（§46 构建自动化，不随制品分发）、
  `ps-uat` 60 行（§12 发布 E2E 驱动，由 `cargo xtask e2e` 执行）。

### 3.7 结论

**未达 AGENTS.md §5.1 的 100% 发布门**：生产口径行 87.10%（72,380 / 83,098），
仍有 10,718 行未覆盖、分布在 78 个文件中。门径机制已建成且可执行，任何结论必须由
`cargo xtask coverage-audit` 复现，不接受手抄数字。

缺口高度集中：`ps-engine` 7,191 行（其中 `crates/ps-engine/src/lib.rs` 6,018 行为重型集成分支）、
进程入口合计 1,100 行，其余为 Windows 内核路径（`ps-fs` 567）、
模型与媒体运行时（`ps-model` 479、`ps-media` 562）、IPC 服务端（`ps-ipc` 290）。
修复方向：model-gated 集成测试（真实 ONNX 工件经 `PS_MODEL_DIR`）、三进程生命周期集成测试、
USN / ACL 故障注入、`query_trace` JSON 聚合用例；每落地一批就把 `xtask/coverage-policy.txt` 的
`min-lines` 抬高，使地板只朝一个方向移动。**该门未达成前不得判定发布**（`KI-2026-11-24-02`）。

---

## 4. OOM 根因链（为什么不是“拦住”而是“不允许存在”）

2026-11-23 的 OOM 不是单一 bug，而是 14 项缺陷叠加。完整链条（详见 `_tmp/audit/oom-bounded-alloc/2026-11-24T0940.md`）：

1. 外部程序占用约 27 GB commit，`D:` 盘接近写满，进程只剩 80–560 MB 余量。
2. OCR 检测器上限 2000 px → 单次卷积分配 97 MiB（现为 `DET_MAX_SIDE = 1280`，约 39 MiB）。
3. 整图 OCR 通道冗余拷贝（已改为融合 `rgb_to_chw_bgr`）。
4. commit 耗尽 → 连续 25 次 ORT `bad allocation`，持续 92 s（19:19:43 → 19:21:16）。
5. 准入仍放行 2448² 图像；`DynamicImage::from_decoder` 内部不可失败的 `vec![0; total]` 是**真正的 abort 点** → `0xc0000409`，报错文本 `memory allocation of 17978112 bytes failed` = 2448×2448×3。
6. `OCR_BATCH_MODE` 绕过 governor（已删除）。
7. 视频关键帧 / 扫描 PDF 的无界解码（已封堵）。
8. zune-jpeg 不支持 DCT 缩放 ⇒ 上限必须前置到解码之前。
9. CLIP/PicoDet 整平面克隆 + 等比缩放网格 → `resample.rs` 重写。
10. engine-state 回放 `read_to_end` → 流式 + 上限。
11. text/office/PDF/textstore/dup-plane/journal 上限 + 可失败预留。
12. `image::Limits` 只做算术校验；JPEG `read_to_end` 可失败但被错误分类 ⇒ 现归 `ResourceLimit`。
13. 单次准入 ≠ 聚合 ⇒ 引入 `DECODE_INFLIGHT` 账本。
14. 计费顺序缺陷 + XMP 重复拷贝 + XMP 计费缺口 → 修复（vendored patch + charge-first）。

**必须区分**：覆盖率/测试运行中出现的 `0xc0000409` 是**另一类**原因——`timed_test!` 自身的看门狗 `abort()`（`crates/ps-engine/src/test_support.rs:53-98`，宏定义 `:223`），在超订的插桩 runner 上被触发。两个重型探针单独跑均通过：`perf_video_upsert_throughput_smoke` 16.1 s、`l2_caption_lane_gates_flows_and_degrades` 20.7 s。因此本次覆盖率运行统一使用 `--test-threads=4`，不与上面的第 5 项混淆。

---

## 5. 结论

- 阈值：已用同一台机器、同一模型、真实判定集重标并落地；文档、ADR、代码三处口径一致。
- 检索质量：E2E 判定集全部指标超过门槛，且优于旧 bge 基线。
- 覆盖率：见第 3 节；生产口径 87.10%（72,380 / 83,098），仍有 10,718 行未覆盖、分布在 78 个文件中，
  未达 AGENTS.md §5.1 的 100% 发布门；AGENTS §5.4 例外声明为 0 条，非生产目标以写明理由的策略排除项单独成表，
  门径机制（`xtask/coverage-policy.txt` + `cargo xtask coverage-audit`）已建成并可复现。
- 未在本报告内修复、仍记录在 `documents/audit/KNOWN_ISSUES.md` 的项目保持原状（含 `KI-2026-11-24-01` 模型下载交互问题）。
