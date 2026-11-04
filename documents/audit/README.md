# OmniRepere GUI v1.4 — 正式签发交付包

**2026-10-15｜状态：产品与技术设计签发；实现验收未完成。**

依据用户 2026-10-15 的明确决定，D01–D04 已全部关闭：

- D01：同一个搜索窗口内嵌 Advanced Surface，禁止第二独立搜索窗口。
- D02：packaged MSIX 唯一正式发行；unpackaged/self-contained 用于开发、调试和测试。
- D03：Windows 10 build 19041 及以后（包括 Windows 11）；19041 需实测，且该旧 OS 已停止官方维护。
- D04：GUI Private Bytes 常态 40 MB 目标、80 MB 硬上限；实测不达标时提出报告，需用户批准才能调整。

## 包内角色

- `documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md`：**唯一 GUI 权威文件（SIGNED）**。
- `guides/OmniRepere_WinUI3_设计开发指南_v1.4.md`：从属实施指南，无独立规范效力。
- `reports/OmniRepere_GUI_代码审计报告_2026-10-15.md`：原审计证据与修复事项，不作为第二设计权威。
- `evidence/`：前轮逐行规则扫描结果、文件覆盖清单、重现实用脚本。

本包**不包含**旧 v1.3、旧 ADR、或候选 rc1 文档。原仓库需要手动按路径替换唯一权威文件，再删除或归档旧权威；本次未改用户 Git 仓库。源码 P0/P1 尚未修复，未通过 Windows 10 19041 实机、MSIX 安装或内存验收。

## 后续追加报告（不属于 2026-10-15 签发包）

- `KNOWN_ISSUES.md`：长期维护的问题日志（编号 / 严重性 / 状态 / 现场读数 / 修复方向）。当前条目 KI-2026-11-01-01 … -13；01/02 由 `reports/OmniRepere_Index_Progress_Semantics_2026-11-01.md` 详述，05/12/13 由 `reports/OmniRepere_Media_Dedup_Fix_Plan_2026-11-01.md` 详述。按用户指令暂不修改代码，**方案均为"已记录、production code 未修改"**，将来统一修改。
- `reports/OmniRepere_Settings_Consistency_Audit_2026-10-20.md`：设置项与声明功能、用例的逐项勾稽审计（静态五段链路 + 运行时实测与阈值标定），含 P0-01…P0-04、P1-01…P1-10、P2-01…P2-14 与待裁决项 CR-21…CR-28。证据与结论以该文件为准；它不是第二设计权威，待裁决项进入权威文档后由其吸收。
- `reports/OmniRepere_E2E_Search_Perf_Audit_2026-10-20.md`：真实语料端到端检索/语义/性能审计（前端 WinUI 3 native GUI + 后端 daemon）。含 R1–R20 逐条判定矩阵、10 条中文自然语言图像查询的**人工目视**相关性判定、`top-k` 延迟放大曲线、GUI 端到端首行延迟与唯一权威文档性能表的对照、治理器锁屏误判的 Win32 现场复算、OneDrive 隔离复验，以及发现清单 F1–F12 与待裁决项 a–h。证据全部在 `_tmp/e2e/`（含 `_tmp/e2e/sheets/q01-q10.png` 相关性联系表），复现命令见该文件 §10。本轮**未修改任何 production code**；它不是第二设计权威，待裁决项进入权威文档后由其吸收。
  - Re-verify（三条关键）：语义 `_tmp/scratch/sem_matrix.ps1` 然后 `_tmp/scratch/sheets.ps1`；后端延迟 `& _tmp\target\release\ps.exe _tmp\gui-smoke\config-live.toml benchmark maverick --rounds 10 --top-k 50`（实测 p50 ≈777 ms，而 GUI 的 `MinTopK=50`）；治理器 `_tmp/scratch/priority_probe.ps1`（锁屏时前台是 `LockApp`/`Windows.UI.Core.CoreWindow`，`borderless_fullscreen=True` 使模式判 `Eco`、`Pool::Model=Skip`，而同一时刻 `SHQueryUserNotificationState=1 ACCEPTS_NOTIFICATIONS`）。
  - 云同步隔离本轮复验 **PASS**：`_tmp/scripts/onedrive_guard.ps1 -Action all -Census` → `GUARD: PASS`（6 根 `cloud=0`；daemon `fileHandles=3181 onedrive=0`、GUI `28/0`；全机 619 进程 handle 普查 0 命中；两处 `business.db` `onedrive_rows_total=0`）。
  - 追加 §11（同日 19:05）：F1 治理器锁屏误判与 F12 层级迁移日志已落地 production code 修复（`crates/ps-exec/src/governor.rs`、`crates/ps-engine/src/lib.rs`），正文"本轮未修改任何 production code"仅描述审计轮本身。复验：`rg -n "resource governor" _tmp/gui-smoke/daemon-logs/personal-searchd.out.log`。

### Standing test-environment ruling: no cloud-sync (OneDrive) access
**2026-10-20 (user ruling, standing).** No process in this project - daemons, CLI, GUI, tests or dev scripts - may read a cloud-sync folder. Corpora for live testing are `E:\Pictures` (photos, natural-language / CLIP lane) and `Z:\Library\<movie dir>` (video lane); every index, database, log and model stays under the repo `_tmp`. The two OneDrive photo roots that an earlier session registered (id 17/18) were unregistered with `roots remove`, which purges the artifacts of a root.

- Re-verify: `_tmp/scripts/onedrive_guard.ps1 -Action config|roots|refuse|probe|census|all` (offline durable state, registered roots, live refusal of a named protected path, junction/reparse escape, dev-tool references, query-plane residual rows, and - on `-Census` - live handle census). Exit 0 clean / 1 violation / 2 not verified.
- Enforced: `_tmp/scripts/start_daemons.ps1` runs the OFFLINE gate (`-Action config`) before launching and aborts on any non-zero exit, then runs the LIVE gate (`-Action refuse`) against the process it just started and warns on any non-zero exit. `-SkipGuard` bypasses both. The pre-launch gate is offline on purpose: while the daemon is down `roots list` can only answer UNKNOWN, so an online pre-launch gate was always bypassed.
- Full audit record: `reports/CloudSync_Guard_Audit_2026-10-20.md` (defence layers L1-L5, the `..` bypass and its fix, the stale-binary incident, the refuse-without-resolve fix, tests, live evidence, residual risks R1-R6).

Re-verified 2026-10-20 after the release rebuild (15:03): the running binary now refuses out loud - `preview` and `roots add` on a path under the sync root both return `cloud-sync location is protected and never read|indexed ... (protected root: E:\OneDrive)` with exit 1, logged as `WARN request refused`; `-Action all` PASS (5 roots / cloud=0, no reparse escape, refs clean, 6 query probes `onedriveHits=0`, both `business.db` `onedrive_rows_total=0`); handle census on the new daemons `fileHandles=2998 onedrive=0`, GUI `16/0`, and a whole-machine census over 627 processes found **0** handles inside the tree.
- Evidence 2026-10-20: 5 registered roots, none cloud-sync; `E:\Pictures` and its children carry no reparse point, so the photo walk cannot reach `E:\OneDrive`; handle census over indexd+queryd+searchd `fileHandles=2582 onedrive=0` and GUI `fileHandles=16 onedrive=0` (census cross-checked against `Get-Process` counts); `business.db` OneDrive rows 0; lexical and fused-semantic probes returned 0 OneDrive paths; `indexd.log` only keeps the 2026-10-19 registration records, nothing after the removal.
- Production code is clean: the string appears in `crates/ps-fs/src/lib.rs` (online-only placeholder refusal), `crates/ps-fs/src/cloud.rs` (`CloudGuard`, which resolves the sync folders from `OneDrive`/`OneDriveConsumer`/`OneDriveCommercial` plus the profile folder and prunes them out of every tree walk) and the `ps-engine` exclusion tests, i.e. only where the tree is refused; `ps-ocr-bench` no longer defaults to a personal cloud library. The gate's `$codeAllow` list names exactly those three files, and `gate_selftest.ps1` keeps the gate itself honest.
- Re-verified 2026-10-20 after `CloudGuard` landed: `-Action all` PASS (5 roots / `onedrive=0`, no reparse escape from either corpus while `E:\OneDrive` itself is a reparse point, refs scan clean); `-Action census` PASS with daemons `fileHandles=2865 onedrive=0` and GUI `fileHandles=16 onedrive=0`; `-Action probe` PASS with 6 lexical/fused-semantic probes at `onedriveHits=0` and `onedrive_rows_total=0` in both live `business.db` files; `gate_selftest.ps1` exit 0.
