# UAT — 截断容器误分类修复 + 会话自测复验（2026-11-18 20:00）

## 制品

| 项 | 值 |
|---|---|
| staging 根 | `_tmp/staging/OmniRepere/Release` |
| 构建命令 | `pwsh tools/gui-verify/Build-Staging.ps1 -Configuration Release`（未加 `-SkipGui`，ASR 为真实编译） |
| 构建时间 | 2026-11-18 19:54:54 → 19:58:35 |
| 提交基线 | `ec087ab`（构建时工作区含本次两处修改，`dirty = true`） |
| OmniRepere.exe | 2,990,080 B，sha256 `399D3C39…F64B` |
| personal-indexd.exe | 42,253,824 B，sha256 `13AEDDEB…7121` |
| models | `ready 6/6`（bge / ocr / picodet / clip / vlm / asr） |

## 启动

- `Run-Staging.ps1 -Configuration Release -SkipRoots`：ping 2,227–8,539 ms，protocol 0.37。
- 重启后 6 个根目录保持不变（`zhcn`、`OneDrive`、`scanprobe`、`Pictures`、
  `Paranormal Activity (2007)`、`music`），未追加默认根。
- 重启触发一次重新普查（`census_settled=false`），索引文档量不变：
  `object_docs=141156`、`content_docs=1292980`、`pending=0`、`heavy=0`、`parse_failures=319`。

## 会话自测（OMNIREPERE_GUI_SESSIONSELF）

日志：`_tmp/staging-logs/sessionself-20261118-200133/gui-diag.log`

```
session.selftest          detail=4294967296    phase=0 checks=1  (已输入)
session.selftest          detail=4294967297    phase=1 checks=1  (可见 + 默认清空模式)
session.selftest          detail=25769803778   phase=2 checks=6  (可见 + 隐藏后已清空)
session.selftest          detail=12884901891   phase=3 checks=3  (第二次唤起可见 + 空)
session.selftest.verdict  detail=1             ← 四步全部符合所运行设置
```

P2-07（第二次唤起清空查询）在新默认下成立；自测探针不再把「清空」误报为失败。

## 索引与查询

- `ps.exe search 中兴 --top-k 5`：n=5，含进程启动与 IPC，wall 168 ms。
- `ps.exe search 钱穆 中兴 --top-k 5`：n=1（AND 共显语义保持），wall 534 ms。
- GUI 内查询延迟沿用 `UAT_Staging_QueryLoad_And_Resource_2026-11-18.md` 的实测
  （单词 p95 16–31 ms、双词 p50 42 ms）。

## 常驻资源（重启后 20:03 快照）

| 进程 | Working Set | Private | CPU 累计 |
|---|---|---|---|
| personal-indexd | 322 MB | 306 MB | 9.1 s |
| personal-queryd | 185 MB | 162 MB | 1.1 s |
| OmniRepere | 101 MB | 94 MB | 2.1 s |
| personal-searchd | 8 MB | 2 MB | 0 s |

## 本轮代码修改

1. `crates/ps-engine/src/content.rs` — KI-2026-11-18-06 方案 A：`map_capped_parse<T, E>`
   把「截断读取 + 容器解析失败」统一映射为 `ContentError::Config`；office 分支同时修正
   返回标志误用外层 `truncated` 的问题。新增 3 个单测。
2. `apps/ps-gui-native/MainWindow.cpp` — 会话自测按实际设置断言（keep/clear 两种模式），
   并输出聚合 `session.selftest.verdict`。

## 验证

- `cargo test -p ps-engine --lib`：1163 passed / 0 failed。
- `cargo clippy -p ps-engine --all-targets --all-features -D warnings`：通过。
- `cargo fmt --all -- --check`：通过。
- 索引结构未变，**不需要重索引**；已落库的 `parse_failures` 分类在该文件下次重扫时刷新。

## 仍未完成 / 待决策

- KI-2026-11-18-07：`reanalyze` 在「重扫成功但抽取失败」时仍返回 `done`（未修）。
- KI-2026-11-18-04：纯器乐 VAD 幻觉文本（ASR 质量门）仍开放。
- KI-2026-11-13-02：`duplicate_relation_filter_hard_cut` 并行全量测试偶发失败仍开放。
- 覆盖率门槛：`xtask/src/main.rs` 写死 `72`，与 AGENTS.md 的 100% 要求冲突，需人工决定。
- 「另有 X 个文件」展开、多文件删除需真实鼠标复验（代码链已在 `ec087ab` 前审查通过）。
- 视频分段抽取预览：按用户决定延后。
