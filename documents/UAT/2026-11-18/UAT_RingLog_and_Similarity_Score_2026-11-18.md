# UAT — 环形日志窗口与相似度 score 列实测（2026-11-18 08:40 CST）

**性质**：在 staging 实例上做只读验证；不重索引、不改索引结构、不操作真实鼠标键盘、不激活窗口。
**结论**：score 列已实测通过；环形日志实现通过 16 项 `ps-log` 单元测试，但 live 文件尚未越过 8 MiB，因此真实进程轮转本轮未触发，属于“实现已验证、实测待触发”。

## 1. 环境

| 项 | 值 |
| --- | --- |
| 仓库 HEAD | `a5090b3`（`fix(ps-engine,ps-cli): surface similarity distance as the score column`） |
| staging 清单 | `_tmp/build/staging-manifest-release.json`，`commit=a5090b330090aa141d33b250c296471c59b6e8bc`，`dirty=true` |
| `dirty=true` 解释 | 构建过程会重写 `apps/ps-gui-native/XamlMetaDataProvider.cpp/.idl`；两文件仅换行差异，已用 `git checkout --` 还原，工作树现为干净 |
| 制品目录 | `_tmp/staging/OmniRepere/Release/` |
| 进程启动 | 2026-11-18 08:33:51–08:33:54 CST，GUI 拉起后 searchd/indexd/queryd 自动跟随 |
| 数据目录 | `_tmp/staging/OmniRepere/Release/data`（压测基线，保留） |
| 配置 | `config.toml`：`l2=true`、`l2_clip=true`、`video_frames=true`、`video_asr_seconds=600`、`concepts=true`、`watch=journal`、`vector_min_similarity=0.6`、`clip_min_similarity=0.3` |

## 2. 索引终态

启动后普查短暂为 `census_settled=false`、`#9 files=0`；约 45 s 后收敛：

```text
index paused=false object_docs=141155 content_docs=1293415 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=20557 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=319 parse_failures_saturated=false
extract_errors_session=0 heavy_dropped_oldest=0
generations object=45352 content=44798
scan expected_total=141294 skipped_total=144 (roots may nest)
#6 ↻no 🤖up files=15516 expected=15652 skipped=136 denied=0 offline=no
#9 ↻no 🤖up files=124906 expected=124906 skipped=0 denied=0 offline=no
#10 ↻no 🤖up files=11 expected=11 skipped=0 denied=0 offline=no
#11 ↻no 🤖up files=687 expected=695 skipped=8 denied=0 offline=no
#12 ↻no 🤖up files=5 expected=5 skipped=0 denied=0 offline=no
#13 ↻no 🤖up files=25 expected=25 skipped=0 denied=0 offline=no
```

与 2026-11-18 01:16 基线对比：`object_docs` 不变（141155），`content_docs` +76（1293339 → 1293415），`generations object` +37、`content` +28。启动普查与 duplicate plane 发布（`revision=549 groups=29332 metas=89601`）产生了提交；对象总数未变化，未发现丢行。

## 3. 模型状态

```text
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

## 4. 相似度 score 列实测

`score` 为 64-bit SimHash/pHash 的 hamming 距离，`0` 表示相同。

文本近似（`similar-to`）：

```text
similar n=1
score=0 obj=5298659659548027836 name=socket.txt path=Z:\OneDrive\...\S6\Data\socket.txt
```

图片近似（`photo-similar`）：

```text
photo-similar n=1
score=0 obj=4731202101176817203 name=14-194.png path=Z:\OneDrive\...\12.0.1.0\zMuTools\IGC.EssentialTool\Data\imgs\14-194.png
```

精确重复（`duplicates`）按设计不输出 `score=`：

```text
duplicates n=2
obj=12523197780209784820 name=14-194.png path=Z:\OneDrive\...\Evi.Network.IGC.Server Suite.x6.0.0.1\...
obj=4731202101176817203 name=14-194.png path=Z:\OneDrive\...\12.0.1.0\...
```

`video-similar` 与 `similar-to` 共用 `format_similar`；本轮测试对象无 confirmed 视频近似行，视频路径由 CLI 单元测试覆盖，未取得 live 非空样本。

## 5. 环形日志

实现参数：`DEFAULT_MAX_FILE_BYTES = 8 MiB`、`DEFAULT_MAX_BACKUPS = 4`，窗口 40 MiB；轮转时 `.1`–`.4` 环形移位，rename 失败丢弃该旧段，live 文件无法 rename 时原地 truncate。

本轮实测状态：

| 文件 | 大小 | 时间 |
| --- | ---: | --- |
| `indexd.log` | 769,887 B | 2026-11-18 08:34 |
| `indexd.log.1` | 1,048,397 B | 2026-11-18 03:24（旧 1 MiB 版本遗留） |

- 新会话日志仅约 0.77 MiB，未越过 8 MiB 阈值，**真实进程轮转尚未发生**。
- `cargo test -p ps-log`：**16 passed, 0 failed**，覆盖填满环形、丢最旧段、rename 失败丢段、live truncate 回退。
- 待办：让索引/查询日志累计超过 8 MiB 后复核 `.1`–`.4`；旧 `.1` 会在下一次轮转时进入 `.2` 并最终老化。

## 6. 空闲资源与查询

采样时刻 08:40 CST，索引已终态、无前台查询：

| 进程 | PID | Working Set | Private |
| --- | ---: | ---: | ---: |
| OmniRepere | 127932 | 79.0 MB | 79.4 MB |
| personal-searchd | 25052 | 7.8 MB | 2.2 MB |
| personal-indexd | 108408 | 305.4 MB | 292.3 MB |
| personal-queryd | 126276 | 163.1 MB | 119.8 MB |

查询基准（`benchmark CMMI`，n=20）：

```text
benchmark query="CMMI" n=20 p50_ms=17.367 p95_ms=21.217 p99_ms=22.374 generation=45352 last_hits=20
```

日志（今日 00:33 起）：`indexd.log` 14 行、`queryd.log` 4 行、`daemon.log` 2 行；**ERROR=0、WARN=0**。

## 7. 仍未闭环

- **覆盖率**：最近一次全仓 `cargo llvm-cov` 为 91.66%，未达 `AGENTS.md` §5 的 100%；缺口集中在 `query_trace.rs`、`usn*.rs`、`service.rs` 与 `is_cell_address` 溢出分支。
- **未修改 KI**：`KI-2026-11-01-06`（视频关键帧 8 次 photo pipeline，用户要求先别动）、`KI-2026-11-02-16`（网络盘瞬断）、`KI-2026-11-02-17`（llama-server 生命周期日志）、`KI-2026-11-08-01`（采样回填进度）、`KI-2026-11-08-03`（第二 daemon 复用端点）、`KI-2026-11-09-07`（`vector_min_similarity=0.6` 整批门控，待用户决策）、`KI-2026-11-14-08`（视频分段预览，延后）、`KI-2026-11-18-01`（`reanalyze` 只读状态查询）、`KI-2026-11-13-02`（并行偶发失败）。
- **环形日志**：live 轮转未触发，见 §5。
- **GUI 右键真实鼠标路径**：`KI-2026-11-17-03` 已有干跑证据，仍建议人工点一次。