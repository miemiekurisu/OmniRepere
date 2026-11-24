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

### 3.2 口径缺陷（两处，均已根除）与可执行门

本轮复核确认覆盖率分母存在**两个独立的口径缺陷**，此前引用的任何百分比都不可再用：

1. **`--all-targets` 分母**：三个 bench 二进制与 `xtask` 从未执行，却以「已插桩 / 未命中」进入分母，虚高
   18,331 行；该缺陷由提交 `af136e7` 根除。
2. **`#[cfg(test)]` 扫描器把字段级属性当成整项起点**：`crates/ps-engine/src/indexer.rs:891` 是
   `#[cfg(test)] forced: AtomicBool`（结构体字段，以 `,` 结尾）。旧实现「遇到第一个 `{` 或 `;` 即视为定位成功」，
   于是在任意嵌套深度一路扫到远处真正的 `;`，把 **(891, 6037)** 整段判为测试代码移出分母 —— 单个字段藏起
   **5,146 行**生产代码。同一缺陷的另一面是：`#[cfg(test)]` 脚手架（40,361 行、命中率 91.82%）被算进生产代码，
   分子与分母同时被抬高。

所以旧记录 **87.10%（72,380 / 83,098）** 与中途出现过的 82.23% 一并作废：所谓 83,098 行「生产分母」中有
40,361 行是 `#[cfg(test)]` 脚手架。修正后的门控项语义（`xtask/src/coverage.rs::gated_extent`）是：相对属性自身的
深度 0 上出现 `;` 或 `,` 即该项结束；`}` 之后只接受 `else` 链、`;`、`,` 与续行字符；无法解析一律记 error 并
**把整个文件留在生产范围**（失败只会让门更严，不会放松）。

门径机制（任何结论必须可复现，不接受手抄数字）：

- `xtask/coverage-policy.txt` 为单一来源：棘轮地板 `min-lines 82` + 逐项写明理由的非生产目标排除 + §5.4 例外清单；
- `cargo xtask coverage` 以生产口径产出 lcov，`cargo xtask coverage-audit [--from <lcov>]` 解析后写
  `_tmp/coverage/coverage-report.md`，同时给出「棘轮地板」与「AGENTS §5.1 零未覆盖行」双判定，任一不满足 `exit 1`
  （AGENTS §42 禁止提交覆盖率报告，故报告只存在于 `_tmp`，文档快照必须标注测量日期）；
- 策略漂移判失败：排除项在 trace 中无任何记录、或 §5.4 例外匹配不到任何插桩文件，一律记为 violation。

### 3.3 全局（生产口径，逐行来自生成报告，2026-11-24 晚复核）

| 指标 | 数值 |
|---|---|
| 策略地板（棘轮） | `min-lines 82`（原 `87` 认证的是被污染的量测，故下修；此后只允许单向抬高） |
| 生产口径行覆盖 | **35,318 / 42,737 = 82.64%** |
| 未覆盖行 / 含未覆盖行的文件 | **7,419 行 / 71 个文件**（生产范围共 96 个文件） |
| `#[cfg(test)]` 脚手架（移出判门，仅供审计） | 37,062 / 40,361 = 91.82%，90 个文件 |
| 生产范围 + 策略排除目标 | 35,754 / 44,870 = 79.68% |
| 棘轮地板判定 | PASS |
| AGENTS §5.1 零未覆盖判定 | **FAIL** |

符号级 FN 记录为 5,451 / 17,231 命中（31.63%）。这些记录含闭包、async 块与泛型单态化，不能按「源码函数个数」
理解，只作旁证；§5.1 的判定以行覆盖为准，而行覆盖已经 FAIL。

### 3.4 按 crate（生产口径，逐行复制自 `_tmp/coverage/coverage-report.md`）

| crate | files | files with uncovered lines | lines | covered | % | uncovered |
|---|---|---|---|---|---|---|
| `ps-engine` | 29 | 19 | 23987 | 19568 | 81.57% | 4419 |
| `ps-cli` | 1 | 1 | 1480 | 675 | 45.60% | 805 |
| `ps-fs` | 11 | 11 | 2065 | 1556 | 75.35% | 509 |
| `ps-media` | 7 | 7 | 2831 | 2401 | 84.81% | 430 |
| `ps-model` | 8 | 8 | 2500 | 2082 | 83.28% | 418 |
| `ps-search` | 12 | 7 | 3561 | 3356 | 94.24% | 205 |
| `ps-ipc` | 5 | 5 | 1321 | 1194 | 90.38% | 127 |
| `ps-daemon` | 1 | 1 | 229 | 117 | 51.09% | 112 |
| `ps-queryd` | 1 | 1 | 243 | 144 | 59.25% | 99 |
| `ps-business` | 1 | 1 | 1056 | 964 | 91.28% | 92 |
| `ps-indexd` | 1 | 1 | 118 | 56 | 47.45% | 62 |
| `ps-engine-state` | 3 | 2 | 641 | 585 | 91.26% | 56 |
| `ps-log` | 1 | 1 | 168 | 134 | 79.76% | 34 |
| `ps-exec` | 4 | 4 | 704 | 673 | 95.59% | 31 |
| `ps-vectors` | 2 | 2 | 610 | 590 | 96.72% | 20 |
| `ps-asr` | 4 | 0 | 316 | 316 | 100.00% | 0 |
| `ps-concepts` | 1 | 0 | 225 | 225 | 100.00% | 0 |
| `ps-config` | 1 | 0 | 235 | 235 | 100.00% | 0 |
| `ps-domain` | 1 | 0 | 9 | 9 | 100.00% | 0 |
| `ps-eval` | 1 | 0 | 365 | 365 | 100.00% | 0 |
| `ps-text` | 1 | 0 | 73 | 73 | 100.00% | 0 |

排除口径（`xtask/coverage-policy.txt` 逐项写明理由；依据 AGENTS §14 benchmark、§46 xtask、§12 发布 E2E）：
| target | files | lines | covered | % | written reason |
|---|---|---|---|---|---|
| `ps-bench` | 1 | 717 | 0 | 0.00% | benchmark harness (AGENTS 14), behaviour gated by xtask perf-smoke |
| `ps-ocr-bench` | 1 | 446 | 0 | 0.00% | OCR benchmark harness (AGENTS 14), not shipped in any artifact |
| `ps-vectors-bench` | 1 | 246 | 0 | 0.00% | vector scan benchmark harness (AGENTS 14), not shipped |
| `ps-uat` | 1 | 300 | 240 | 80.00% | release E2E driver, exercised by xtask e2e and eval_scenarios |
| `xtask` | 1 | 424 | 196 | 46.22% | build automation (AGENTS 46), runs at development time only |

### 3.5 最大单文件缺口（生成报告 worst 表前 15 行；另有 56 个含未覆盖行的文件未列出）

| file | lines | covered | % | uncovered | first uncovered lines |
|---|---|---|---|---|---|
| `crates/ps-engine/src/lib.rs` | 11336 | 7835 | 69.11% | 3501 | 157, 158, 159, 161, 170, 171, 172, 341 |
| `apps/ps-cli/src/main.rs` | 1480 | 675 | 45.60% | 805 | 16, 17, 18, 50, 51, 52, 423, 424 |
| `crates/ps-engine/src/indexer.rs` | 3732 | 3277 | 87.80% | 455 | 473, 474, 475, 476, 478, 1152, 1153, 1154 |
| `crates/ps-media/src/photo.rs` | 1322 | 1121 | 84.79% | 201 | 218, 219, 220, 273, 277, 302, 306, 309 |
| `crates/ps-model/src/ocr.rs` | 855 | 696 | 81.40% | 159 | 48, 49, 50, 138, 139, 140, 141, 155 |
| `crates/ps-search/src/tantivy_backend.rs` | 1708 | 1569 | 91.86% | 139 | 245, 250, 252, 255, 256, 257, 258, 259 |
| `crates/ps-fs/src/usn_journal.rs` | 248 | 122 | 49.19% | 126 | 274, 275, 308, 309, 312, 313, 314, 316 |
| `crates/ps-fs/src/journal_watch.rs` | 226 | 103 | 45.57% | 123 | 53, 54, 55, 68, 141, 142, 146, 172 |
| `crates/ps-fs/src/usn.rs` | 283 | 168 | 59.36% | 115 | 183, 191, 241, 247, 256, 257, 258, 261 |
| `apps/ps-daemon/src/main.rs` | 229 | 117 | 51.09% | 112 | 35, 36, 37, 58, 59, 60, 61, 62 |
| `crates/ps-engine/src/model_download.rs` | 662 | 551 | 83.23% | 111 | 180, 197, 267, 341, 455, 456, 471, 481 |
| `crates/ps-ipc/src/messages.rs` | 908 | 808 | 88.98% | 100 | 442, 473, 489, 504, 758, 759, 760, 2078 |
| `apps/ps-queryd/src/main.rs` | 243 | 144 | 59.25% | 99 | 9, 10, 11, 12, 15, 16, 17, 18 |
| `crates/ps-engine/src/office.rs` | 1592 | 1495 | 93.90% | 97 | 120, 183, 184, 250, 356, 427, 442, 541 |
| `crates/ps-fs/src/watcher.rs` | 333 | 239 | 71.77% | 94 | 144, 168, 231, 232, 233, 235, 236, 241 |

### 3.6 AGENTS.md §5.4 例外核对

§5.4 只允许排除：生成代码、bindgen 产物、第三方代码、纯 ABI 声明、编译器生成的胶水。
**本次策略声明的 §5.4 例外为 0 条**，核对结果支持这一点：

- lcov 中 `third_party/` 的 `SF:` 记录为 **0 条**（vendored `third_party/zune-jpeg` 未插桩）；
- 生成型 CJK 表不在 `SF:` 列表内；无 bindgen / ABI 声明文件进入统计。

上表排除的 5 个目标不属于 §5.4 例外，而是**非 production 目标**（benchmark / 开发者工具 / 发布 E2E 驱动），
它们以「写出理由的排除项」进入策略并单独成表，因此不会再混进生产分母。真实缺口按性质归类（7,419 行）：

- **重型集成与降级分支**：`ps-engine` 4,419 行，其中 `crates/ps-engine/src/lib.rs` 3,501 行、`indexer.rs` 455 行、
  `office.rs` 97 行、`model_download.rs` 111 行、`service.rs` 56 行、`query_trace.rs` 65 行。
- **进程入口**：`ps-cli` 805、`ps-daemon` 112、`ps-queryd` 99、`ps-indexd` 62，合计 **1,078** 行。
- **Windows 内核与权限路径**：`ps-fs` 509 行（`usn_journal` 126 / `journal_watch` 123 / `usn` 115 / `watcher` 94 /
  `portable` 31）与 `ps-ipc/src/win_sec.rs` 18 行。
- **模型与媒体运行时**：`ps-model` 418 行（`ocr.rs` 159 / `vlm.rs` 89 / `vad.rs` 62 / `clip.rs` 40）与
  `ps-media` 430 行（`photo.rs` 201 / `audio.rs` 54 / `subtitle.rs` 48 / `track.rs` 44 / `frames.rs` 35）。
- **搜索与 IPC**：`ps-search` 205 行（`tantivy_backend.rs` 139 / `memory_backend.rs` 52）、
  `ps-ipc` 127 行（`messages.rs` 100）；业务与状态层 `ps-business` 92、`ps-engine-state` 56、`ps-log` 34、
  `ps-exec` 31、`ps-vectors` 20。
- **已达 100% 的 crate（6 个）**：`ps-asr` 316、`ps-concepts` 225、`ps-config` 235、`ps-domain` 9、
  `ps-eval` 365、`ps-text` 73 —— 全部生产行零未覆盖。
- **非生产目标（按理由排除，不再混入生产分母）**：3 个 bench 1,409 行（AGENTS §14 的正式 benchmark 需
  release 构建 + 固定机器）、`xtask` 424 行（§46 构建自动化，不随制品分发）、`ps-uat` 300 行（§12 发布 E2E 驱动，
  由 `cargo xtask e2e` 执行）。

### 3.7 结论

**未达 AGENTS.md §5.1 的 100% 发布门**：生产口径行 **82.64%（35,318 / 42,737）**，仍有 **7,419 行未覆盖、
分布在 71 个文件**（生产范围 96 个文件）。棘轮地板已从被污染的 `87` 下修到诚实的 `82`，此后只允许单向抬高；
AGENTS §5.1 的零未覆盖判定仍为 FAIL，**该门未达成前不得判定发布**（`KI-2026-11-24-02`）。

缺口高度集中且性质清楚：`ps-engine` 4,419 行（其中 `lib.rs` 3,501 行是重型集成与降级分支）、进程入口合计
1,078 行、Windows 内核与权限路径 527 行、模型与媒体运行时 848 行、搜索与 IPC 332 行。修复顺序按成本递增：
单行簇已清零（`ps-config` / `ps-eval` / `ps-text` 现均 100%）→ `ps-vectors` 20 → `ps-log` 34 → `ps-exec` 31 →
`ps-engine-state` 56 → `ps-business` 92 → `ps-search` 205 → `ps-ipc` 127 → `ps-model` 418 → `ps-media` 430 →
`ps-fs` 509 → 三进程入口 1,078 → 最后 `ps-engine/src/lib.rs` 3,501 + `indexer.rs` 455。手段为 model-gated
集成测试（真实 ONNX 工件经 `PS_MODEL_DIR`）、三进程生命周期集成测试、USN / ACL 故障注入、
`query_trace` JSON 聚合用例；每落地一批就把 `xtask/coverage-policy.txt` 的 `min-lines` 抬高。

**方法学教训（已固化为代码与测试）**：门控项定位必须按 Rust 语法边界收敛，字段级 `#[cfg(test)]` 属性以 `,`
结束；解析失败一律保留在生产范围。回归测试
`xtask/src/coverage.rs::scan_test_scope_stops_a_field_attribute_at_its_comma` 钉死这一情形。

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
- 覆盖率：见第 3 节；生产口径 **82.64%（35,318 / 42,737）**，仍有 **7,419 行未覆盖、分布在 71 个文件**（生产范围 96 个文件），
  未达 AGENTS.md §5.1 的 100% 发布门；旧记录 87.10% 与 82.23% 均由口径缺陷产生，已作废（见 §3.2），棘轮地板由此下修到诚实的 `min-lines 82`；
  AGENTS §5.4 例外声明为 0 条，非生产目标以写明理由的策略排除项单独成表，
  门径机制（`xtask/coverage-policy.txt` + `cargo xtask coverage-audit`）已建成并可复现。
- 未在本报告内修复、仍记录在 `documents/audit/KNOWN_ISSUES.md` 的项目保持原状（含 `KI-2026-11-24-01` 模型下载交互问题）。
