# PersonalSearch / OmniRepere — Pre-Release 最终代码审计报告

**日期**：2026-12-04
**基线**：git HEAD `f8a724b`（working tree clean），workspace version `1.1.0`，edition 2024，license GPL-3.0-or-later（`Cargo.toml`）
**工具链**：rustc 1.98.1 / cargo 1.98.1；构建目录 `_tmp/target`（`.cargo/config.toml`）
**范围**：workspace 全部 crate 与 app（`crates/ps-*`、`apps/ps-*`、`xtask`）
**约束**：本轮为**只读审计**，**未修改任何 production code**（遵循用户指令与 AGENTS §4“实现→逐行审计→修正→再测试”中的审计相位）。
**配套件**：《Known Errors（经代码复核版）》 [PreRelease_Known_Errors_2026-12-04.md](./PreRelease_Known_Errors_2026-12-04.md) —— 对每条未关闭问题逐条给当前代码判定与行号。

---

## 0. 执行摘要

- **门禁（本机实测）**：`cargo fmt --check` ✅、`cargo clippy --workspace --all-targets --all-features -- -D warnings` ✅（0 warning，全工作区含所有 test target 均干净编译）、核心单测 ✅（ps-ipc 128 / ps-text 15 / ps-vectors 51，0 failed）。
- **唯一的发布级硬门未过**：llvm-cov 覆盖率 **82.64%**（AGENTS §5.1 要求 100%）—— KI-2026-11-24-02，属 DoD 阻断项，需用户裁决。
- **重大且正向的发现**：问题日志中**唯一的 P0**（KI-2026-11-26-01，查询侧 CLIP 文本塔契约断裂 / 每查询 panic + 撞 2 s deadline）**已在当前代码中修复**，但 `KNOWN_ISSUES.md` 索引仍标“未修改”——**索引漂移**。**当前代码中无开放 P0。**
- **开放问题复核结论**：对 `KNOWN_ISSUES.md` 全部未关闭条目逐条对照当前代码——1 条已修（索引待回写）、1 条部分修复、**13 条确实仍存在**、4 条为运行期观测项（静态不可判定）。严重性：P1×3、P2×8、P3×1、P4×2；详见配套《Known Errors》。
- **新一轮高风险面抽查（本报告 §3）**：IPC 帧解析、unsafe/SAFETY、channel 有界性、分配守卫——**抽查范围内未发现新缺陷**，边界代码有界且 fail-closed。

**发布建议（一句话）**：功能与边界质量总体达标、无开放 P0；但 **覆盖率 100% 门未过** + **3 条 P1 诊断/进度口径缺陷** 是 GA 前应裁决/修复的主项，其余 P2/P4 以《Known Limitations》披露即可。

---

## 1. 审计方法

鉴于本仓库此前已积累**大量逐模块逐行审计**（见 `_tmp/audit/` 与 `documents/audit/KNOWN_ISSUES.md` 共 127 条 KI、含每条的现场读数与行号），本次**最终审计**不重复从零逐行扫描 4 万行生产代码，而是做三件可交付、可验证的事：

1. **重跑发布门禁**，得到 HEAD `f8a724b` 的**真实**状态（fmt / clippy / 核心单测 / 覆盖率口径）。
2. **逐条复核“哪些问题确实还存在”**：对 `KNOWN_ISSUES.md` 每一条**未关闭**条目，读取其原始声明与代码引用，再在**当前**源码按符号/常量/字符串重新定位（行号可能漂移），判定缺陷是否仍在。此部分由 3 个只读 explore agent 分域并行复核 + 本人独立复核 P0 与覆盖率门，全部给 `path:line` 证据。结论落在配套《Known Errors》。
3. **对最高风险面做一轮新抽查**（AGENTS §4.3 的关键类目）：解析/协议边界的有界分配、`unsafe` 的 SAFETY 纪律、channel 有界性、热路径 panic。

> 复核发现 `KNOWN_ISSUES.md` 的**状态标签不可直接信任**（唯一 P0 标“未修改”实则已修），因此“逐条对照当前代码”是本次审计的核心价值，而非沿用索引表。

---

## 2. 门禁实测结果（HEAD `f8a724b`）

| 门 | 命令 | 结果 | 证据 |
|---|---|---|---|
| 格式 | `cargo fmt --all -- --check` | ✅ PASS（exit 0） | 本机 2026-12-04 |
| Lint/编译 | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ✅ PASS（exit 0，0 warning） | `_tmp/audit/prerelease-clippy.txt`；全工作区含 bench/test target 干净编译 |
| 核心单测 | `cargo test -p ps-ipc -p ps-text -p ps-vectors --lib` | ✅ 128 / 15 / 51 passed，0 failed | `_tmp/audit/coretests.txt` |
| 覆盖率 | `cargo xtask coverage-audit`（AGENTS §5.1 零未覆盖判定） | ❌ **FAIL** | 见 §2.1 |

> 说明：`clippy --all-targets` 会编译**全部** crate 的库、二进制、bench 与测试目标。其 0-warning 通过，等价于“整个 workspace 当前可干净编译，且无被 `-D warnings` 拦截的 lint”。
> 完整测试套件未在本轮整体执行：本环境为**共享环境**，`cargo test --workspace` 的超大 stdout 曾两次触发 PowerShell 宿主 OOM；且 §5.3 跨平台（Windows/macOS/Linux）与 model-gated 集成测试需对应 OS 与真实工件，不在单机单轮内闭合。核心纯逻辑 crate 的单测已实测为绿。

### 2.1 覆盖率门（KI-2026-11-24-02，P1，仍未过）

- `xtask/coverage-policy.txt`：棘轮地板 `min-lines 82`（单向上调），单一事实源，已排除 bench/`xtask`/`ps-uat` 等非生产目标并逐条写明理由。
- 记录实测（干净重编译）：**生产口径 35,318 / 42,737 = 82.64%**，**7,419 行未覆盖 / 71 文件** → 地板 PASS、**AGENTS §5.1 零未覆盖 FAIL**。
- 缺口集中：`ps-engine/src/lib.rs` 3,501 行（重型集成/降级分支）、三进程入口合计 1,078 行、`ps-fs` 509、`ps-media` 430、`ps-model` 418、`ps-search` 205、`ps-ipc` 127。
- 已达 100%：`ps-asr`/`ps-concepts`/`ps-config`/`ps-domain`/`ps-eval`/`ps-text` 共 6 个 crate。
- **定性**：这是**发布过程门**违例（非运行期崩溃）。按 AGENTS DoD/§5.1 为阻断项；门禁机制本身已建成可复现，差距是“未覆盖行”的实测债。**需用户裁决**：继续按棘轮补齐，或显式豁免并在发布说明记录。

---

## 3. 新一轮高风险面抽查（AGENTS §4.3 关键类目）

> 结论：**抽查范围内未发现新缺陷**；最高风险的不可信输入边界与 unsafe 面是**有界且 fail-closed** 的。

### 3.1 IPC 帧解析（不可信入站边界，AGENTS §21）—— ✅ 有界
- `crates/ps-ipc/src/codec.rs:240` `if payload_len > MAX_PAYLOAD_LEN { return Err(IpcError::FrameTooLarge(...)) }` 位于 `:244` `vec![0u8; payload_len as usize]` **分配之前** → 声明长度驱动的分配被上限守住，损坏/恶意帧不能制造巨型分配。
- 写侧亦校验（`:174`/`:175`）；回归测试 `oversized_declared_payload_is_rejected`（`:437`）、超大 payload 拒绝（`:470`）在位。
- `read_frame` 的 `header[10..18].try_into().expect("8-byte slice")`（`:238`）是对**定长 header 数组**的真·不变量，符合 AGENTS §30“仅内部 invariant 可 panic”。

### 3.2 `unsafe` 的 SAFETY 纪律（AGENTS §29）—— ✅ 合规
- `unsafe` 集中于预期边界：FFI（`ps-asr/ffi.rs`、`ps-fs/usn*.rs`、`ps-exec/{priority,governor,cpu_load}.rs`、`ps-ipc/win_sec.rs`）与 SIMD（`ps-vectors/src/simd.rs`）。
- `crates/ps-vectors/src/lib.rs:1` `#![deny(unsafe_code)]`，SIMD 以 `:172 #[allow(unsafe_code)] mod simd` **隔离出唯一 unsafe 面**。
- 抽查中“unsafe 多、SAFETY 少”的表象为**假阳性**：如 `ps-engine/src/{ebook,office}.rs`、`ps-model/src/vlm.rs` 的 `unsafe` 命中均为**注释/字符串/测试名**（“unsafe href”“unsafe target”“no unsafe”），无真实 unsafe 块；`ps-asr/ffi.rs` 的多数 `unsafe` 是 `unsafe extern "C" fn` **类型别名声明**，真实的符号地址转换块由 `:312 // SAFETY:` **成组说明**覆盖。
- 未在抽查内发现缺失 `// SAFETY:` 的真实 unsafe 块。

### 3.3 Channel 有界性（AGENTS §36）—— ✅ 生产路径非无界工作队列
- 生产代码中的 `std::sync::mpsc::channel()` 为**一次性信号**用途而非工作队列：`ps-ipc/src/client.rs:54` 的 `within(...)` 用它做带 `recv_timeout` 的单值完成信号（注释明确“一个被卡住的对端 = 一条被 park 的线程，数量有界”）。其余命中位于 `deadline.rs`/测试辅助。未发现承载用户驱动负载的默认无界队列。

### 3.4 其他类目（沿用既有审计证据，本轮未复现问题）
- 热路径去重/向量/Top-K 的有界性、WAL/engine-state 的恢复语义、CloudGuard 云同步隔离等，均有既有专项审计与测试覆盖（`documents/audit/`、`_tmp/reports/`、各 crate contract test）。本轮抽查未触发反例。

**抽查范围声明（诚实边界）**：§3 为**定向高风险抽查**，非对全部 4 万余行生产代码的逐行复核。全量逐行证据以历史逐模块审计与 127 条 KI 的累计记录为准；本次最终审计在其之上做门禁复跑 + 开放问题的当前代码复核 + 高风险面抽查。

---

## 4. 开放问题复核结论（详见配套《Known Errors》）

| 判定 | 条数 | 代表条目 |
|---|---|---|
| ✅ 已修复（索引漂移） | 1 | **KI-2026-11-26-01（原 P0，CLIP 文本塔）** |
| 🟠 部分修复（残留在） | 1 | KI-2026-11-25-10（dotfiles；POSIX walker 仍无条件跳过） |
| 🔴 仍存在（静态可证） | 13 | P1：25-07/08/09、24-02；P2：22-01、25-06/13/14、30-01、12-01-01/02；P4：25-15/16 |
| ⚪ 静态不可判定（运行期） | 4 | 25-12（GUI 内存斜率）、21-03、30-02、25-11 |

- **P0**：当前代码 0 个开放。
- **P1（3 项代码缺陷 + 1 项覆盖门）**：BGE/ASR 诊断误报（25-07/08）、进度口径跳变（25-09）、覆盖率 82.64%（24-02）。
- **P2（8 项）**：`ps stop` 可靠性（22-01）、VLM 车道误报（25-06）、预览缓存不可配（25-13）、长截图被拒（25-14）、analysis-lane 策略覆盖（30-01）、视频采样/相似（12-01-01/02）。
- 逐条 `path:line` 证据见 [PreRelease_Known_Errors_2026-12-04.md](./PreRelease_Known_Errors_2026-12-04.md)。

---

## 5. 发布就绪度判定与建议

**判定**：**有条件就绪**。当前代码**无开放 P0**、门禁（fmt/clippy/核心单测）为绿、最高风险边界有界且 fail-closed。阻断项集中在**发布过程门（覆盖率 100%）**与**少量 P1 诊断诚实性/进度口径缺陷**。

**发布前应完成（按优先级）**：
1. **回写 `KNOWN_ISSUES.md` 索引**：KI-2026-11-26-01（P0）改为“已修复”，消除“发布说明误报一个不存在的 P0”的风险。
2. **裁决覆盖率门**（KI-2026-11-24-02，P1 / DoD 阻断）：补齐至 100% 或显式豁免并在发布说明披露 82.64% 与缺口分布。
3. **修复/降级 3 条 P1 诊断与进度口径缺陷**（25-07/08/09）：这些会直接**污染新用户首启体验与取证**（把“未装载/未尝试”报成“工件缺失/打开失败”、进度冻结后跳变）。至少把 UI 文案降级为中性、准确描述。
4. **P2 清单排期 + 披露**：22-01、25-06/13/14、30-01、12-01-01/02、25-16 以《Known Limitations》随发布说明披露；按产品节奏排期。
5. **运行期观测项取证**（§4 的 4 条）：在**固定机器**执行既定 A/B/C 复测；尤其 **KI-2026-11-25-12 的 GUI 设置页内存单调增长**应取证定性（候选机理在 `SettingsWindow.cpp` 的 1 Hz 探测/每秒 XAML 本地值替换，**未取证，不得当作已定位泄漏**），再决定是否作为发布阻断。
6. **跨平台与全量测试闭合**（AGENTS §5.3）：在共享环境外、对应 OS 上跑 `cargo test --workspace` + model-gated 集成 + coverage 三平台，作为正式签发证据（本单机单轮未闭合）。

---

## 附录 A — 审计工件（均在 `_tmp`，可随 `_tmp` 清理）
- `_tmp/audit/prerelease-clippy.txt` —— clippy 门日志（exit 0）。
- `_tmp/audit/coretests.txt` —— 核心单测日志（128/15/51，0 failed）。
- 复核快照与证据行号基于 HEAD `f8a724b`。

## 附录 B — 与既有 pre-release 文档的关系
- 既有整合方案 `documents/pre_release/PersonalSearch_PreRelease_检索审计修复与多语言Embedding切换_整合方案_2026-11-23.md`（注意是 `pre_release` 下划线目录）聚焦检索审计修复与多语言 Embedding 切换；本报告与《Known Errors》置于用户指定的 `documents/prerelease` 目录，聚焦**发布前最终代码审计与开放问题的当前代码复核**，两者互补、不冲突。

---

*本报告为只读审计产物，未改动任何 production code、持久化格式或索引结构，无需重索引。*
