# UAT Reports

本目录归档人工验收（UAT）报告与可公开的查询明细。原则：

- 只提交汇总报告、明细表和制品哈希；原始采样、日志全文、临时索引与模型不提交（见 AGENTS.md §15）。
- 每个 UAT 报告对应一个日期目录，命名 `YYYY-MM-DD`。
- 报告必须写明被测制品路径与构建时间、仓库 HEAD、测试环境、数据规模与测量方法。
- 开发期滚动记录作为附录保留，但验收结论以主报告为准。

## 2026-11-04 — 重索引与查询性能

- 主报告：`2026-11-04/OmniRepere_UAT_Index_Query_Perf_2026-11-04.md`
- 查询明细：`2026-11-04/UAT_Detail_Query_Matrix_2026-11-04.md`、`2026-11-04/UAT_Detail_Query_Concurrency_2026-11-04.md`
- 过程附录：`2026-11-04/UAT_Appendix_Dev_Session_Log_2026-11-03.md`
- 制品哈希：`2026-11-04/BINARIES.sha256`

要点：被测制品为 staging Release（2026-10-30 构建，`ps 0.1.0`，protocol `0.22`），仓库 HEAD `fbd8027`；单目录 `Z:\Library\电影\Other\zhcn` 完整重索引 8,233 个对象，wall 21.66 h，405 对象/h；查询 top-k 20 单路 p50 约 17 ms（`1080`）、4 路并发 p50 约 34 ms；多词查询为 AND。未修复问题与缺口见主报告第 7 节。
## 2026-11-08 — 检索阈值校准与 64 MiB 大文件去重分层

- 明细报告：`2026-11-08/UAT_Detail_Dedupe_Threshold_2026-11-08.md`

要点：仓库 HEAD `4f66033`；staging Release（built_at 2026-11-08T02:15:59Z，303 files / 250.59 MB）替换完成；
BGE 下限 0.60、CLIP 下限 0.30 已固化到 staging `config.toml`；64 MiB 以上大文件按 a 层三要素筛查 +
b 层头/尾 64 KiB XXH3-128 判定，≤64 MiB 走 BLAKE3；去重隔离 E2E 10 个夹具得到 groups=2 / metas=7，
与预期一致；索引 `CODEC_VERSION=2` 未变，保留 `object_docs=15525 / content_docs=171420`，无需重索引。
