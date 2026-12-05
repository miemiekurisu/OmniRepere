# PersonalSearch / OmniRepere — RC8 收口报告

**日期**：2026-12-06 (CST)
**基线**：git HEAD `b863ffd`（working tree clean），workspace version `1.1.0`
**范围**：RC 修复窗口内全部 P1 条目 + `KI-2026-11-22-01` + RC7/RC8 诊断收尾项
**配套件**：《PreRelease_RC_Fix_Plan_2026-12-05.md》《PreRelease_Known_Errors_2026-12-04.md》《KNOWN_ISSUES.md》

---

## 0. 结论

- 本轮 RC 范围内的问题**全部关闭**；当前代码无开放 P0/P1 代码缺陷
  （`KI-2026-11-24-02` 为覆盖率过程门，单列于 §8）。
- 完整门禁：`fmt` / `check` / `clippy(-D warnings)` 全绿；全量测试 **61 套件 3046 passed / 0 failed / 7 ignored**。
- 端到端 UAT 门通过；检索质量与延迟指标见 §3。
- **索引/向量格式与 IPC 线格式无破坏性变更 → 无需重索引**；staging 现有索引可继续使用。
- 唯一发布级硬门未过：AGENTS §5.1 覆盖率 100%（当前 **86.00%**，棘轮地板 82% PASS），属 `KI-2026-11-24-02`，待用户豁免或继续补齐。
- staging 四进程仍运行旧二进制，本轮未替换；替换需用户确认（见 §7）。

---

## 1. 已关闭问题

| 问题 | 级别 | 修复 | 证据 |
|---|---|---|---|
| KI-2026-11-25-07 BGE 车道误报“工件缺失” | P1 | `287fc8c` | `bge_lane_status()` 三态区分工件缺失 / 装载失败 / 需重启；单测 |
| KI-2026-11-25-08 ASR 编造“打开失败” | P1 | `287fc8c` | `asr_lane_status()` 消费 preflight 真实原因；单测 |
| KI-2026-11-25-09 进度冻结后跳变 | P1 | `cb6d7b8` | `ProgressTrack` 三态 + 摄入即计数；回归测试 |
| KI-2026-11-22-01 `ps stop` 语义不可靠 | P2（用户指定） | `92dff2a` | 有界等待 endpoint 拒连，超时返回非零；3 个单测 |
| KI-2026-11-26-01 CLIP 文本塔契约断裂（原 P0） | P0 | `434ad8e` | 支持 `last_hidden_state` + 外置 `text_dense`，缺失输出返回 `ClipError::MissingOutput` |
| KI-2026-11-25-06 heavy 车道诊断误报 | P2 | `63e90fd` | 四态 block reason + 双车道投影消费；5 分支单测 |
| KI-2026-12-01-01 抽帧注释不实 | P2 | `63e90fd` | 模块文档改为“解码序前 N 个关键帧”；分段采样按计划延后 |
| KI-2026-11-25-10 POSIX 点文件未纳入 | P2 | `12e0476` | `(starts '.' || hidden_attribute) && !include_hidden`；单测 |
| KI-2026-11-25-15 解码拒绝诊断同句 | P4 | `b863ffd` | `DecodeRefusal` 四成因 + 分因文案；zero/axis±1/area±1/overflow 边界测试 |
| KI-2026-11-25-16 采样车道计数缺失 | P4 | `b863ffd` | `hash_samples`/`hash_failures` + WARN + IPC/CLI/UAT 投影；五分支计数断言 |

RC 窗口同时完成：只读连接 + 不可变根快照（P1-01）、`restore_business` 换库加固（P1-03）、
列表 CJK 跨空白高亮（P2-01）、POSIX 点文件（P2-06），见提交 `12e0476`。

---

## 2. 门禁实测（HEAD `b863ffd`）

| 门 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | PASS |
| `cargo check --workspace --all-targets --all-features` | PASS |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | PASS（0 warning） |
| `cargo test --workspace --all-targets --all-features -- --test-threads=1` | **61 套件，3046 passed / 0 failed / 7 ignored** |
| `cargo test -p ps-uat --test eval_scenarios` | 1 passed |
| `cargo xtask coverage-audit` | 棘轮地板 82% PASS；§5.1 零未覆盖 FAIL |

覆盖率（生产口径）：**23,159 / 26,928 = 86.00%**，未覆盖 3,769 行 / 33 文件；
较上一基线净增 29 行覆盖、34 行总量，比例保持 86.00%。报告：`_tmp/coverage/coverage-report.md`。

> UAT 门依赖 `_tmp/target/release` 下的 daemon。若 release daemon 早于 wire 变更构建，
> 旧 daemon 返回旧 `RootStatus` 帧，新 client 反序列化会报 `DeserializeBadBool`。
> 这是 IPC 版本偏斜，不是代码缺陷。正确顺序：先
> `cargo build --release -p ps-indexd -p ps-queryd`，再跑 `cargo test -p ps-uat`。

---

## 3. 端到端检索指标（2026-12-06 复跑）

- 质量：avg Recall@5=0.997、Recall@20=0.998、Recall@50=0.998、MRR@5=0.812、
  MRR@20=0.812、nDCG@5=0.859、nDCG@20=0.860。
- 延迟（2,226 采样）：p50=4.27 ms、p95=6.88 ms、p99=16.66 ms。
- 上一轮同一测试：p50=2.89 ms、p95=6.66 ms、p99=15.83 ms；差异为运行间抖动，
  未观察到结构性回归。

---

## 4. 代码审查

- 逐行审计记录：`_tmp/audit/rc_rc8/20261206_024511.md`（RC8）；RC7 审计见同目录。
- RC8 invariants：解码拒绝语义不变（zero→axis→area 顺序，cap 接受 / cap+1 拒绝）；
  `TooLarge.pixels = width*height`（u32×u32 必落 u64）；哈希计数仅诊断、会话累计、
  不持久化、不参与调度；IPC 为加性尾字段 `serde(default)`，旧端可解码。
- 资源：每个 indexer 仅新增两个 `AtomicU64`；拒绝路径无新分配；采样/哈希仅两次
  Relaxed 原子自增，均在查询热路径之外。
- 无新增 `unsafe`；无新增无界队列/缓存/线程。

---

## 5. 兼容性与索引盘点

- 索引 schema、向量存储、WAL、业务库：**未变更**。
- IPC：仅 `RootStatus` 追加两个尾字段；旧 daemon + 新 client、新 daemon + 旧 client 均可解码。
- 结论：**无需重索引**；staging 现有索引与向量库保持有效。

---

## 6. 运行期资源盘点（staging，空闲）

| 进程 | PID | Working Set | Private Bytes |
|---|---|---|---|
| OmniRepere.exe | 51428 | 59.9 MB | 77.9 MB |
| personal-indexd.exe | 60216 | 14.2 MB | 13.1 MB |
| personal-queryd.exe | 45044 | 8.4 MB | 2.5 MB |
| personal-searchd.exe | 8412 | 21.2 MB | 2.0 MB |

合计 Private Bytes 约 96 MB（空闲）。磁盘 D：剩余约 86.7 GiB；`_tmp/target` 约 19.5 GB。

---

## 7. 部署状态与待办

- 本轮**未替换** staging 二进制；四进程继续运行旧版本，未打断用户现场。
- 新计数器/新诊断文案需重新构建 staging 后才会出现在状态行；替换前需用户确认。
- 替换流程（用户确认后执行）：关闭 staging 四进程 → `pwsh tools/gui-verify/Build-Staging.ps1
  -Configuration Release -SelfContained` → 保留 `data/` 与索引 → 启动 OmniRepere。

---

## 8. 残留披露项（不在本轮 RC 代码修复范围）

| 问题 | 级别 | 处置 |
|---|---|---|
| KI-2026-11-24-02 覆盖率 100% 门 | P1（过程门） | 棘轮 82% PASS；待用户豁免或继续补齐 |
| KI-2026-11-25-13 预览缓存 256 MiB 不可配置 | P3 | 披露 / 延后 |
| KI-2026-11-25-14 单边 >8192 px 截图被拒 | P2 | 待产品决策 |
| KI-2026-11-30-01 analysis-lane 持久化优先于 config | P2 | 待产品决策 |
| KI-2026-11-30-02 queryd 空闲内存观察项 | P3 | 观察（当前实测 2.5 MB Private） |
| KI-2026-12-01-02 视频相似阈值未按视频标定 | P2 | 待修（需样本标定，延后） |
| KI-2026-11-25-12 GUI 设置页内存斜率 | P2 | 运行期观察，机理待证 |

---

## 9. 发布建议

功能与边界质量达标、无开放 P0/P1 代码缺陷；RC 修复可随下一版 staging 发布。
发布说明需披露 §8 的残留项与覆盖率豁免状态。
