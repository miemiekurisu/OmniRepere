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

## 2026-11-18 — RC 阶段文档预览、模型通道与 staging 空闲基线

- 文档预览 PR 覆盖：`2026-11-18/UAT_DocPreview_Perf_and_Cancel_2026-11-18.md`
- 模型通道 6/6 与监控口径：`2026-11-18/UAT_Staging_Models_6of6_and_Monitor_Window_2026-11-18.md`
- PDF ToUnicode 修复后的空闲基线：`2026-11-18/UAT_Staging_Idle_Monitor_Post_PdfFix_2026-11-18.md`
- XLSX 单元格锚点：`2026-11-18/UAT_KI13_03_XLSX_Cell_Anchor_2026-11-18.md`
- 视频关键帧门控：`2026-11-18/UAT_KI_11_01_06_Keyframe_Gate_2026-11-18.md`
- 解析失败定性（319 条）：`2026-11-18/UAT_ParseFailures_Triage_2026-11-18.md`
- 查询负载与常驻资源窗口：`2026-11-18/UAT_Staging_QueryLoad_And_Resource_2026-11-18.md`

要点：仓库 HEAD `3d19a0d`；staging `personal-*` 构建于 11-18 15:44 CST，索引终态 `object_docs=141156 /
content_docs=1292980 / pending=0 / heavy=0 / census_settled=true`；空闲 188 s 采样中 indexd 单核 0.158%、
读盘 9.4 KB/s、Private 293.63 MB，queryd 168.26 MB，searchd 2.17 MB；窗口内新增 WARN/ERROR 为 0。

**更正**：`2026-11-16/UAT_DocPreview_PR_Coverage_2026-11-16.md` 曾把 PR-5 的 XLSX 单元格坐标列为 vNext，
该项已于 2026-11-18 交付（KI-2026-11-13-03，标签改为 `SheetN!<cell>`），以 11-18 报告为准。

解析失败定性：`parse_failures=319` 全部 `permanent`，其中 120 条体积 > 25 MiB 属于
「被 25 MiB 读取上限截断后仍交给容器解析器」的误分类（KI-2026-11-18-06），
另记录 `reanalyze` 成功语义不一致（KI-2026-11-18-07）。

**查询负载实测（2026-11-18 19:02）**：索引终态 `object_docs=141156 / content_docs=1292980 / pending=0`；模型通道 6/6；244.5 s 窗口内 indexd 单核 0.17%（CPU 增量 0.42 s）、WS 稳定 310.9–311.0 MB，queryd WS 88.5→359.8 MB 为 bge+picodet+asr 装载、窗口读 476 MB；系统 CPU min 4% / avg 11% / max 20%；窗口内新增 WARN/ERROR 为 0。CLI 直连 p95：`中兴` 30.56 ms、`重型任务` 20.29 ms、`report` 19.32 ms、`风景`（语义）30.58 ms；多词 AND `钱穆 中兴` p95 46.4 ms（含进程冷启动）。

## 2026-11-21 — 自包含交付包与 staging 联调核验

- 主报告：`2026-11-21/UAT_Packaging_Staging_Verification_2026-11-21.md`
- 打包审计：`_tmp/audit/packaging/2026-11-21-package.md`（`_tmp` 临时件，不提交）

要点：仓库 HEAD `d54e6fb`；交付 zip `OmniRepere-1.1.0-beta-win64.zip`，sha256 `400ab32f1c5542c8e78497844d91e333474a977823180d04a2aea2fc6c04bece`，379 files / 1,626,081,120 B；修复 `config.toml` endpoint 与 GUI 回退端点不配对（发布阻断级）；staging `models ready 6/6`、六根保留、`object_docs=141140 / content_docs=1292976 / pending=0`；引擎侧查询 p50 19–26 ms（ASCII/短语）、单汉字稳态 p50 116–152 ms，空闲四进程 Working Set 约 489 MB、Private 约 456 MB；`queryd` 500 次查询后进入约 392 MB WS 平台期（有界，见 KI-2026-11-21-03）。2026-11-21 起打包默认拆为「应用包 + 模型包」，上表数字对应拆包前的单 zip 全量包，修订明细见该报告 §11.6。

## 2026-11-24 — e5 阈值重标、判定集 E2E 与覆盖率实测

- 主报告：`2026-11-24/UAT_E5_Threshold_E2E_Coverage_2026-11-24.md`

要点：仓库 HEAD `af136e7`（制品 `_tmp/target/release` 2026-11-24 10:25–10:32 构建，16 逻辑 CPU / Windows 11，rustc 1.98.1）。e5-small int8 在 318 条判定 × 133 文档（42,294 对，正例 276）上重标：绝对下限 0.60 实测 TPR=FPR=1.000（形同虚设），保留为跨模型安全下限；真正过滤改为相对门限 **文本 `SEMANTIC_RELATIVE_RATIO_TEXT = 0.98`（TPR 0.909 / FPR 0.080 / 每查询 11.4 行）**，CLIP 通道 `SEMANTIC_RELATIVE_RATIO_CLIP = 0.90` 不变。判定集 E2E：R@5 0.997 / R@20 0.998 / MRR@20 0.812 / nDCG@20 0.860，延迟 p50 8.16 / p95 11.95 / p99 15.00 ms（2,226 样本），三项均优于 2026-11-15 bge 基线。

覆盖率（全工作区干净重跑，54 个二进制全绿）：**生产口径行 82.64%（35,318 / 42,737）**，**7,419 行未覆盖、分布在 71 个文件**（生产范围共 96 个文件），**未达 §5.1 的 100% 门**（`KI-2026-11-24-02`；其中 4,419 行 = 59.6% 在 `ps-engine`）。本轮又根除第二处方差来源并令所有旧百分比作废：① `--all-targets` 口径下 bench/`xtask` 虚高分母 18,331 行；② `#[cfg(test)]` 扫描器把字段级属性当成整项起点，`crates/ps-engine/src/indexer.rs:891` 一处就误移出 **5,146 行生产代码**，同时把 40,361 行测试脚手架算进生产分母。门径现由 `xtask/coverage-policy.txt`（棘轮地板从被污染的 `87` 诚实下修为 **`min-lines 82`**，此后单向抬高）+ `cargo xtask coverage-audit` 复现；解析失败一律把整个文件留在生产范围，因此量测只会偏严不会放松。同报告 §4 给出 2026-11-23 OOM 的 14 步根因链。

## 2026-12-16 — README 性能探针

- 明细报告：`2026-12-16/README_Perf_Probe_2026-12-16.md`

要点：在 `E:\Temp\OmniRepere` 的只读 UAT 实例上，以 `ps.exe benchmark` 对 44,931 个对象 / 1,337,019 个内容块做查询分档：ASCII、双字、四字、多词 AND 和嵌套查询的 p50 约 20–33 ms，OR 约 72 ms，单汉字约 132 ms；同窗口 `data\` 共 1,767.2 MB / 112,046 个文件，其中核心搜索索引约 1.34 GB、可重建预览缓存 256 MB。未执行重索引、删除或菜单操作。
