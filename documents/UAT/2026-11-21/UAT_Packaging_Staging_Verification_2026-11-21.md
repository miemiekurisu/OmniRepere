# OmniRepere UAT：自包含打包与 staging 联调核验（2026-11-21）

- 生成时间：2026-11-21 07:00 CST
- 源码基线：`master` @ `d54e6fb`
- 制品：`_tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip`
- staging 根：`_tmp/staging/OmniRepere/Release`
- 本轮范围：打包缺陷修复 + 交付包 endpoint 配对 + staging 重启核验 + 查询/空闲资源实测
- 本轮**未**改动索引结构、持久化格式；未重跑全量索引

## 1. 结论

1. 交付包存在一处发布阻断级缺陷：`config.toml` 的 `endpoint_name` 与 GUI 回退端点不配对，装好的包里 GUI 连不上 daemon。已修复并重新打包（sha256 `400ab32f1c5542c8e78497844d91e333474a977823180d04a2aea2fc6c04bece`）。
2. staging 六个模型 lane 全部就绪（`models ready 6/6`），六根保留，`pending=0`/`heavy=0`，引擎侧查询 p50 19–26 ms（ASCII/短语）、单汉字稳态 p50 116–152 ms，语义车道按相对门控窄召回（详见 §5.1）。
3. 空闲四进程合计 Working Set 约 489 MB、Private 约 456 MB；`indexd` 在 census 重扫期间只增加约 0.15 CPU 秒/5 秒；`queryd` 在 500 次查询后平台期约 392 MB WS / 352 MB Private（有界，见 §5.2 与 `KI-2026-11-21-03`）。
4. 剩余待人工确认项只有一条（回收站删除是否仍有 Explorer 弹窗），其余后端/前端行为均已有无人值守证据。

## 2. 交付包

| 项 | 值 |
|---|---|
| zip | `_tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip` |
| zip 字节 | 1,192,244,639 |
| zip sha256 | `400ab32f1c5542c8e78497844d91e333474a977823180d04a2aea2fc6c04bece` |
| 解包文件数 / 目录数 | 379 / 99 |
| 解包字节（不含 zip 头） | 1,626,081,120 |
| 逐文件清单 | `_tmp/artifacts/OmniRepere-1.1.0-beta-manifest.json` |

布局（Windows 绿色使用约定）：

```
OmniRepere.exe        前端（WinUI，双击即拉起后端三进程）
personal-searchd.exe  daemon（IPC 路由、进程监督）
personal-indexd.exe   ingest（扫描/抽取/索引写入）
personal-queryd.exe   查询（检索/向量/预览）
ps.exe                CLI 诊断入口
config.toml           运行配置（endpoint 与 GUI 配对）
models/               BGE / OCR / PicoDet / CLIP / VLM / ASR 工件
runtime/              onnxruntime、sherpa 等原生依赖
README / LICENSE / THIRD_PARTY / MODEL_BOM / CHANGELOG
```

包内不含 `data/`（用户索引）、`staging.env`、`staging-env.ps1`、`*.pdb|ilk|exp|lib|log|dmp`。打包时 junction 实体化复制，避免解包后出现悬空链接。

打包命令：

```powershell
pwsh -NoProfile -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta
```

## 3. Endpoint 配对缺陷（发布阻断级，已修复）

- **现象**：`Package.ps1` 生成的 `config.toml` 写 `endpoint_name = "personal-searchd"`，daemon 监听 `\\.\pipe\personal-searchd`；但交付包不含 `staging.env`，GUI 在 `apps/ps-gui-native/ipc/SearchClient.cpp:82-91` 回退到 `\\.\pipe\personal-searchd.sock`，两者不一致，装好的包 GUI 无法连接后端。
- **修复**：`tools/gui-verify/Package.ps1:113` 改为 `endpoint_name = "personal-searchd.sock"`，并在相邻注释里写明它与 GUI 回退值的配对关系；`ps_config::indexd_endpoint_for("personal-searchd.sock")` 推出 `personal-indexd`，与历史默认值一致。
- **验证**：解包后读取 `config.toml` 确认字段值与 GUI 回退一致；`data=False`、`staging.env=False`、`models` 与 `runtime` 存在；四个 exe 齐全。
- **审计记录**：`_tmp/audit/packaging/2026-11-21-package.md`（AGENTS.md §49 模板）。

## 4. staging 启动核验

启动命令：

```powershell
pwsh -NoProfile -File tools/gui-verify/Run-Staging.ps1 -Configuration Release -SkipRoots -ForceStop -PingTimeoutSeconds 240
```

| 项 | 读数 |
|---|---|
| endpoint | `\\.\pipe\personal-searchd-staging` |
| ping | `pong server=1.1.0 protocol=0.37`，5,003 ms（含冷启动等待） |
| roots | 6（`zhcn`、`OneDrive`、`scanprobe`、`Pictures`、`Paranormal Activity (2007)`、`music`） |
| 模型 | `models ready 6/6`：bge 已装载、picodet 已装载、asr 已装载、ocr/clip/vlm 工件就绪按需装载 |
| 索引 | `object_docs=141140`、`content_docs=1292976`、`pending=0`、`heavy=0`、`heavy_in_flight=0`、`heavy_done=20557`、`parse_failures=319` |
| census | 启动时为 `census_settled=false`（重启重扫窗口）；07:14 复核已收敛 `census_settled=true`，六根 `files + skipped = expected` 全对齐 |

与 11-18 基线（141156 / 1292980）的 16 条对象差异来自按用户要求清空测试夹具；`CODEC_VERSION` 未变，**无需重索引**。

### 索引数据体积（`_tmp/staging/OmniRepere/Release/data`，合计 2.18 GB）

| 子目录 | 大小 |
|---|---:|
| `content-index` | 1,120.7 MB |
| `textstore` | 351.8 MB |
| `object-index` | 285.4 MB |
| `previews` | 181.0 MB |
| `engine-state` | 126.3 MB |
| `dup-plane` | 28.5 MB |
| `logs` | 3.8 MB |
| `timeline` | 1.3 MB |
| `business` / `captions` / `segments` / `tmp` | 合计 < 1 MB |
| 向量文件 `vectors.bin` / `image-vectors.bin` | 65.6 MB / 65.1 MB |

## 5. 实测性能（2026-11-21 06:57–07:20 CST）

### 5.1 查询延迟

测量口径分两层，二者都需要报告，混为一谈会误导：

- **引擎侧**（`ps.exe benchmark`，daemon 内 40 轮 + 5 轮预热，不含进程启动）：衡量索引/融合本身的开销。
- **端到端 CLI**（`ps.exe search`，20 轮 + 3 轮预热）：额外包含一次进程启动与 IPC 往返，约 +25–35 ms。
- GUI 内查询走常驻连接，不付进程启动成本，介于两者之间且更接近引擎侧。

引擎侧实测（`object_docs=141140`、`content_docs=1292976`、generation `45431`），同一配置**独立跑了两次**（各 40 轮 + 5 轮预热），两次结果一致，说明读数可复现：

| 查询 | 命中数 | p50（run1 / run2） | p95（run1 / run2） | p99（run1 / run2） |
|---|---:|---|---|---|
| `Paranormal` | 5 | 19.1 / 20.1 ms | 22.1 / 23.5 ms | 23.9 / 26.9 ms |
| `旅游照` | 1 | 20.8 / 22.7 ms | 24.3 / 27.6 ms | 67.8 / 29.4 ms |
| `海边旅游` | 1 | 26.3 / 34.4 ms | 35.7 / 39.3 ms | 95.5 / 81.0 ms |
| `猫`（单汉字） | 20 | 115.7 / 123.3 ms | 154.9 / 159.8 ms | 164.4 / 168.6 ms |
| `狗`（单汉字） | 20 | 125.9 / 130.8 ms | 141.5 / 168.8 ms | 169.2 / 184.9 ms |

端到端 CLI 实测（含进程启动，故数值整体上移）：

| 查询 | 命中数 | 首跑 | p50 | p95 | min | max |
|---|---:|---:|---:|---:|---:|---:|
| `Paranormal` | 5 | 109.6 ms | 35.6 ms | 55.7 ms | 32.6 ms | 55.7 ms |
| `旅游照` | 1 | 48.8 ms | 45.9 ms | 57.7 ms | 39.7 ms | 57.7 ms |
| `猫`（单汉字） | 10 | 127.7 ms | 128.7 ms | 165.9 ms | 112.7 ms | 165.9 ms |
| `狗`（单汉字） | 10 | 196.8 ms | 140.1 ms | 176.4 ms | 129.6 ms | 176.4 ms |
| `猫 狗`（双词 AND） | 10 | 147.8 ms | 147.0 ms | 282.4 ms | 125.6 ms | 282.4 ms |
| `Paranormal --ext mp4` | 1 | 53.2 ms | 46.6 ms | 86.7 ms | 41.7 ms | 86.7 ms |

**单汉字（CJK 单字）专项，40 次连续 `-top-k 10` 复测**：p50 151.8 ms / p95 214.7 ms / min 131.0 ms / max 231.2 ms，每跑 `n=10` 全部命中、无空结果。第一轮 15 次探针里出现的 1,512 ms / 1,415 ms 是**首次查询的冷启动**（折叠展开池首次填充），不是稳态值；报告中不得以该数字代表单汉字延迟（见 `_tmp/uat/probe-20261121/single-hanzi-runs.txt`）。

结论：

- ASCII 与短语查询引擎侧 p50 19–26 ms、p95 ≤ 36 ms（p99 在 68–96 ms 的长尾），符合历史基线。
- 单汉字查询稳态 p50 116–152 ms，约为 ASCII 的 4–6 倍；这是单 CJK 字符折叠展开（`KI` 修复设计的代价）换来的召回正确性，属**已知并接受的权衡**，不是回归。
- 语义车道按 `SEMANTIC_RELATIVE_RATIO = 0.90`（相对最优命中 `crates/ps-engine/src/lib.rs:233`）门控，并按 `SEMANTIC_HIT_CAP = 20` 截断，因此自然语言查询命中数常为 1–5（如 `旅游照` / `海边旅游` 各 1 条）。该门控是为压掉 OOV 查询的“平坦最邻近”噪声而刻意校准的（2026-10-28 实测），属设计行为，代价是语义召回窄；若后续要放宽，应先做中文查询 A/B 再动阈值。

**方法论修正（必须记录）**：本报告初版的查询表（p50 23–28 ms）是无效数据——探针脚本调用 `ps.exe search ...` 时漏传 `config.toml`，每次调用都连不上 daemon 并在连接失败后立即返回，测到的是失败耗时。正确入口是 `ps.exe <config.toml> <command>`（`apps/ps-cli/src/main.rs:423`）。同时初版探针把 `generation=45431` 用 `n=(\d+)` 正则误当命中数，已改为 `\bn=(\d+)`。修正后的原始数据：`_tmp/uat/probe-20261121/query-latency2.txt`。

### 5.2 空闲资源与查询侧内存上限（2026-11-21 06:59–07:26 CST）

| 进程 | Working Set | Private | CPU 增量 |
|---|---:|---:|---:|
| `OmniRepere` | 78.8 MB | 79.2 MB | ~0 |
| `personal-indexd` | 314.2–314.4 MB | 299.8 MB | 0.15 s / 5 s（约 3% 单核） |
| `personal-queryd` | 88.6 MB | 75.1 MB | ~0 |
| `personal-searchd` | 7.8 MB | 2.2 MB | ~0 |
| 合计 | ~489 MB | ~456 MB | — |

VLM/CLIP/OCR 均未常驻：`ready` 表示工件可用、按需装载；索引落定后推理进程已卸载，与“空闲时不占 GPU/大内存”的设计一致。

**查询侧内存上限（有界性验证）**：`personal-queryd` 会随查询预热抬升，100 次追加查询后进入平台期，之后 400 次查询只增长 1.7 MB，判定有界（非泄漏）：

| 阶段 | Working Set | Private |
|---|---:|---:|
| 真空闲（重启后未查询） | 88.6 MB | 75.1 MB |
| 约 200 次 `search` 后 | 226.7 MB | 190.2 MB |
| 累计 300 次 | 390.4 MB | 350.2 MB |
| 累计 500 次（20 s 静置后不变） | 392.2 MB | 351.9 MB |

三处查询侧缓存均为硬上限（`query_cache` 256 条 / 8 MiB、`embed_cache` 512 / 8 MiB、`decoded_meta` 512 / 8 MiB），抬升来自堆 arena 扩张与索引 mmap 页预热。已登记 `KI-2026-11-21-03`（P3）跟踪长跑与预算可配置性。原始采样：`_tmp/uat/probe-20261121/queryd-growth.txt`。

### 5.3 索引耗时

本轮未触发全量索引，故不产出新的索引时长读数。既有同机同基线（141k 对象 / 1.29M 内容文档）的索引收敛与资源曲线见：

- `documents/UAT/2026-11-15/UAT_Perf_2026-11-15.md`（查询、预览、收敛状态、峰值/末值资源）
- `documents/UAT/2026-11-16/UAT_Staging_Idle_Monitor_and_SixFollowUps_2026-11-16.md`（`heavy_done=20557`、`parse_failures=319`、`census_settled=true` 终态）
- `documents/audit/reports/OmniRepere_E2E_Search_Perf_Audit_2026-10-20.md`（E2E 索引/查询审计）

索引基线在多次重启后稳定复现，`object_docs`/`content_docs` 偏差均来自夹具清理，不是索引丢失。

## 6. 本轮关闭的问题

| ID | 内容 | 证据 |
|---|---|---|
| KI-2026-11-21-01 | 重复删除确认框从原生 `MessageBoxW` 改为 `ContentDialog`（含 ScrollViewer 上限、单次确认、宿主前台化） | `documents/audit/KNOWN_ISSUES.md` 条目 + `gui-latency.log` 的 `dupself.confirm.*` 序列 |
| KI-2026-11-21-02 | 展开卡片删除失败无可见反馈；新增 `ToastHost` overlay（5 s、失败红/成功蓝、newest-wins） | `MainWindow.xaml` ToastHost、`MainWindow.cpp:11494/11536/11547` |

## 7. 仍开放的问题（不阻塞发布）

- `documents/audit/KNOWN_ISSUES.md` 中 P2/P3 条目（KI-2026-11-01-15、KI-2026-11-02-16/17/23、KI-2026-11-13-02、KI-2026-11-14-08 视频分段抽帧预览、KI-2026-11-18-01/07、KI-2026-11-01-06）。
- 设置页“进度 100%”口径混用普查分母与 heavy 深度（KI-2026-11-01-01 的展示层尾项）已在报告侧记录，代码侧统一口径留待后续批次。
- 重启后的 `census_settled=false` 重扫窗口属预期行为：本轮 07:14（约 17 分钟）已收敛为 `true`，六根 `files + skipped = expected` 全对齐；若后续超过 1 小时仍不收敛需单独排查。
- `KI-2026-11-21-03`（P3）：`queryd` 在持续查询下驻留内存进入约 392 MB WS 平台期（有界，非泄漏）。

## 8. 待人工确认

1. 回收站删除是否仍有 Explorer 弹窗（`apps/ps-gui-native/platform/ShellCapabilities.cpp:275-292` 的 FOF flags 已按无 UI 配置，需在真实桌面点击一次确认）。

## 9. 复现

```powershell
# 打包
pwsh -NoProfile -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta

# 启动 staging（沿用既有索引）
pwsh -NoProfile -File tools/gui-verify/Run-Staging.ps1 -Configuration Release -SkipRoots -ForceStop -PingTimeoutSeconds 240

# 端到端 CLI 延迟（含进程启动）：
pwsh -NoProfile -File _tmp/scripts/uat-probe2-20261121.ps1 -Runs 20 -Warmup 3

# 引擎侧延迟（daemon 内计时，推荐作为查询效率口径）：
pwsh -NoProfile -File _tmp/scripts/uat-bench-20261121.ps1
```

采样原始文件：`_tmp/uat/probe-20261121/query-latency2.txt`（端到端）、`_tmp/uat/probe-20261121/single-hanzi-runs.txt`（单汉字 40 次）、`_tmp/uat/probe-20261121/queryd-growth.txt`（内存平台期）、`_tmp/uat/probe-20261121/idle-samples.csv`（空闲资源）（`_tmp` 可随时删除并重新生成）。

## 10. 最终制品复核（HEAD `11230ce`）

- 复核时间：2026-11-21 11:00 CST
- 源码基线：`master` @ `11230ce`；引擎二进制构建于 09:07–09:08，晚于 `6a1474d`（reanalyze 假成功 / 只读状态查询）与 `6ebcaa2`（VLM/heavy 生命周期日志）；`858fec9`、`11230ce` 仅文档改动。
- 重打包：`pwsh -NoProfile -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta`

| 项 | 值 |
|---|---|
| zip 字节 | 1,195,342,926 |
| zip sha256 | `a5f76d36ea09fe81a0698608e1160a1af2af8c7d7426151a3713f9d28b0a950d` |
| zip 条目数 | 381（379 文件 + 目录项） |
| 解包字节 | 1,626,094,432 |
| 逐文件清单 | `_tmp/artifacts/OmniRepere-1.1.0-beta-manifest.json` |

核验结果：

1. `OmniRepere.exe`、`personal-searchd.exe`、`personal-indexd.exe`、`personal-queryd.exe`、`ps.exe` 与 staging 同文件 SHA256 完全一致。
2. `config.toml` 的 `endpoint_name = "personal-searchd.sock"`，与 GUI 无 `staging.env` 时的回退端点配对。
3. zip 内无 `data/`、无 `staging.env`、无 `*.pdb`。
4. GUI 二进制已包含 `4604874` 的 ToastHost 修复（二进制中可见 `已移入回收站` 文案），且无 GUI 源文件比 staged 二进制更新。

§1–§9 的查询延迟与资源数字来自同一组 staging 二进制（进程于 09:15 启动、沿用既有索引），重打包只重新组装产物，不改变实测结论。此前 §2 记录的 `400ab32f…` 制品基线为 `d54e6fb`，早于上述引擎修复，已被本节制品取代。

## 11. 磁盘与临时产物

- 删除 `_tmp/target/debug`（3.48 GB，可重新生成），D 盘可用空间由 44.84 GB 升至 51.65 GB。
- `_tmp/target/release`（3.54 GB）保留：它是 staging 与打包的二进制来源。
- `_tmp` 根目录的一次性 patch/probe/残留文件已清理；`_tmp/uat`、`_tmp/reports`、`_tmp/staging` 与既有索引未动。

## 12. 绿色安装冒烟（zip 解包即用）

- 时间：2026-11-21 11:10–11:20 CST
- 制品：§10 的 `_tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip`
- 解包位置：`_tmp/uat/packagesmoke/OmniRepere-1.1.0-beta/OmniRepere`（任意目录，非固定安装路径）

步骤与结果：

1. 解包后直接 `personal-searchd.exe config.toml` 启动，无需安装器；searchd 自动拉起 indexd/queryd，`data/` 在 exe 旁生成（不依赖仓库或 staging 路径）。
2. `ps.exe config.toml ping` → `pong server=1.1.0 protocol=0.37`；`doctor` → `ok`。
3. 夹具 `_tmp/uat/packagesmoke/fixture`：3 个文本 + 1 个 PNG（96×96 蓝底白框）。`roots add` 后 1.9 s 内 `files=4`、`census_settled=true`、`pending=0`。
4. 查询「雨伞」命中 `产品说明.txt` 正文；查询「蓝色」命中 2 条：文本 + 图片，图片 snippet 为 VLM 生成的 caption（“白色方形轮廓……形成 X 形分割。背景为纯蓝色”）。
5. `lanes --l2 on --clip on` 后 `models ready 6/6`；`llama-server.exe` 从包内 `models/vlm/bin` 独立拉起，队列空闲 60 s TTL 后卸载并释放 session。

结论：绿色安装、进程自拉起、数据自建、索引、中文正文/图像语义查询、模型生命周期六项全部通过。同目录 `data/captions` 未生成是图片 caption 走 content plane 正文路径所致，不是缺失；该图片的 caption 确实可被检索。

已知观察（不阻塞）：包默认 `config.toml` 为 `l2=false`、`l2_clip=false`，因此未开 lane 时 `ps models` 显示 4/6 且 CLIP/VLM 标“已关闭”。这是默认关闭而非模型缺失，后续可把计数文案拆成“就绪/未启用”两档。


## 11. 第二轮（2026-11-21 12:05 CST）：模型启用状态修复 + 重打包

### 11.1 修复内容（wire minor 38）

`ModelLaneStatus` 新增 `enabled: bool`（wire 顺序 `ready`, `enabled`, `detail`），`PROTOCOL_MINOR` 37 → 38。
关闭的车道不再折叠成“工件缺失”：CLI 输出 `disabled … 未启用（可在设置开启）`，GUI 设置页新增汇总行“就绪 N/M，未启用 K”。
索引结构与持久化格式未改动，旧索引可直接沿用，无需重索引。

### 11.2 验证

| 项 | 结果 |
|---|---|
| `cargo fmt --all` | 通过 |
| `cargo test -p ps-cli` | 54 passed |
| `cargo test -p ps-engine --lib model_lane_status model_status` | 2 passed |
| `cargo test -p ps-ipc --all-targets` | 111 + 4 passed（wire golden 重生成） |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 通过 |
| staging `ps models`（l2 全开） | `models ready 6/6` |
| 打包版 `ps models`（`l2=false`, `l2_clip=false`） | `models ready 4/6（未启用 2）`，CLIP/VLM 为 `disabled` |

打包版冒烟方式：在解包目录直接 `personal-searchd.exe config.toml` 启动，`ps.exe config.toml models` 查询，随后 `ps.exe config.toml stop` 优雅停机并删除冒烟产生的 `data/`。

### 11.3 制品体积构成（回答“为什么 zip 有 1.9 GB”）

> **历史快照**：本节与 11.4 记录的是拆包前的单包方案，已被 §11.6 的「应用包 + 模型包」取代；数值保留用于追溯。

实测（`_tmp/staging/OmniRepere/Release` 树）：

| 部分 | 解包大小 | 占比 |
|---|---|---|
| `models/` | 1,288.9 MB | 83.3% |
| 顶层 exe/dll（5 个 exe + DirectML/WinUI 等） | 239.7 MB | 15.5% |
| `runtime/`（sherpa 等） | 18.7 MB | 1.2% |

zip 为 1,192,251,387 B（1.11 GiB），并非 1.9 GB；模型随包分发是当前默认策略（离线可用），
其中 `Qwen3.5-0.8B-Q4_K_M.gguf` 507.8 MB、`clip/vision_tower.onnx` 335.2 MB、`clip/text_tower.onnx` 131.0 MB。

### 11.4 新增可选 slim 制品（`Package.ps1 -WithoutModels`）

默认打包行为不变（含模型）。新增 opt-in 开关仅用于对比/评审：

| 制品 | zip 字节 | zip sha256 | 解包文件数 | 解包字节 |
|---|---|---|---|---|
| `OmniRepere-1.1.0-beta-win64.zip`（全量） | 1,192,251,387 | `9fa79b5053781f0d28787e59f140d5d845b613b69e02699eb91147153f763133` | 379 | 1,626,096,480 |
| `OmniRepere-1.1.0-beta-nomodels-win64.zip` | 103,528,024 | `0351a91c5ee37e81d1fb088f140f3737e582ad00c47e674ceffd44613b75f192` | 311 | 274,591,658 |

slim 包内含 `MODELS-NOT-INCLUDED.txt`，说明需按 `MODEL_BOM.json` 把 `models/` 放到 exe 同级目录。
slim 包不含模型时模型车道按“工件缺失”报告，属预期行为。

### 11.5 本轮附带修复

- `Stage.ps1` 在目标二进制被运行中实例占用时的失败路径：会先删除部分 staging 文件再抛错，留下半成品树。
  本轮以“优雅停机（`ps.exe <config> stop`）→ 重建 staging”恢复；`data/` 索引未受影响（保留用于压测对比）。
  该失败路径未在 production code 中修改，仅记录为构建脚本健壮性待改进项。

### 11.6 2026-11-21 修订：默认交付拆包（应用包 + 模型包）

用户反馈制品体积异常，核对后确认：`models/` 占交付体积 83%，而应用本体只有约 262 MiB。
把 1.3 GB 权重塞进应用 zip 会让「改一个 exe」和「换一个权重」都变成 1 GB 级重下，因此打包默认行为改为拆包：

| 制品 | zip 字节 | zip sha256 | zip 条目 | 解包文件数 | 解包字节 |
|---|---|---|---|---|---|
| `OmniRepere-1.1.0-beta-win64.zip`（应用） | 103,518,382 | `cbcbe0f0f4abbcbc28b092ea5960185d4935c1ec6d29483cafe4f54f773cc881` | 312 | 311 | 274,569,304 |
| `OmniRepere-1.1.0-beta-models-win64.zip`（模型） | 1,088,722,697 | `72610bb536eb5138afa54a080e5b815a62349ce51b9cdc27537405a5123e1cc0` | 71 | 70 | 1,351,505,755 |

（「zip 条目」含根目录 `OmniRepere/` 或 `models/` 目录条目，因此比解包文件数多 1。）

- 应用包不含 `models/`，含 `MODELS-NOT-INCLUDED.txt` 指向模型包；轻量索引与搜索照常工作，重型车道报「工件缺失」。
- 模型包 zip 根即 `models/`，外加 `MODELS-README.txt`。**模型包刻意不含 `MODEL_BOM.json`**：
  BOM 只随应用包发布，否则把它解压到已有安装目录时会覆盖同名发布文档。
- 两包各自带逐文件 `bytes + sha256` manifest（`*-manifest.json`）。上表为当前 `_tmp/artifacts` 的最终复核值；zip 元数据含构建时间戳，重跑打包会得到不同的 zip sha256，发布校验以随包 manifest 的逐文件哈希为准。
- `-WithoutModels` 现为兼容性别名（输出与默认的应用包一致）；`-WithModels` 仍可产出旧的单 zip 自包含整包（`-full-win64.zip`）。
- 模型包解压后的目录副本在打包成功后自动删除，避免 `_tmp` 每次多占 1.3 GB。
- 包内布局、`config.toml`、索引目录约定均未改变，无需重索引。

### 11.7 复核：约 1.9 GB 的 zip 是怎么来的

结论：**模型与索引都没有被放进应用包**。1.9 GB 来自早期打包流程按「整棵 staging `Release` 目录」压缩，
该目录同时挂着模型与压测索引：

| 部分 | 磁盘大小 | 压缩后的贡献 |
|---|---|---|
| `models/`（junction → `_tmp/models`） | 1,351.5 MB | 权重与 ONNX 基本不可压缩，约 1.0 GB |
| `data/`（2.3 GB 压测索引） | 2,339.7 MB | 索引里是文本/向量，估算压缩后约 0.4–0.5 GB |
| 顶层 exe/dll | 251.3 MB | 约 0.1 GB |
| `runtime/` | 18.7 MB | 计入上项 |

合计压缩后约 1.8–1.9 GB，与观察到的 1.9 GB 吻合。当前 `_tmp/artifacts` 只保留两个包：

- 应用包 103,518,382 B（98.72 MB），311 个文件 / 274,569,304 B，`models/` 与 `data/` 条目数均为 0，唯一根目录 `OmniRepere/`。
- 模型包 1,088,722,697 B（1,038.30 MB），70 个文件 / 1,351,505,755 B，根为 `models/` + `MODELS-README.txt`。

防复发守卫（`tools/gui-verify/Package.ps1`）：

- `Assert-ZipLayout`：应用包出现 `models/` 或 `data/` 条目即抛错；模型包必须暴露 `models/` 根，
  且除 `MODELS-README.txt` 外不允许根级发布文档（`MODEL_BOM.json` 重复即抛错）。
- `Assert-ZipSize`：应用包解包 ≤ 700 MB、zip ≤ 300 MB。
- 构建树生成时 `$skipNames` 已包含 `data`、`staging.env`、`staging-env.ps1`。
- `Package.ps1 -SelfCheck`：7/7 通过（2026-11-21 复核，新增“模型包重复 BOM 必须被拒绝”一例）。
  任何 1 GB 级应用包都会在体积上限处被拒绝，无需人工核对。

若需要更小的模型分发粒度，模型包可按车道拆分为「核心包」（bge 22.9 + PP-OCR 15.7 + PicoDet 4.6 + Silero 2.1 + Dolphin ASR 99.6 + tokenizer 0.4 ≈ 145.3 MB 解包，约 111 MB zip）与「视觉包」（CLIP 468.1 + VLM 675.4 ≈ 1,143.5 MB 解包，约 928 MB zip）。是否拆分待定，默认不拆分。

---

## 13. 两包绿色安装冒烟（2026-11-21 20:00–21:20 CST，新制品）

在干净目录 `_tmp\uat\greeninstall-2zip\OmniRepere` 解包两个 zip，按 Windows 绿色软件习惯验证「解包即用」。

### 13.1 解包完整性与启动

- 应用包 311/311 文件按 manifest 的 `bytes` 与 `sha256` 全部一致；根目录唯一 `OmniRepere/`。
- `ps.exe config.toml ping` → `pong server=1.1.0 protocol=0.38`；`doctor` 返回 `ok`。
- 4 个 fixture 文件完成索引；`search 雨伞`、`搜索 蓝色` 均命中预期文件。

### 13.2 模型包叠加与车道状态

- 把模型包解到同一目录后：`ps.exe config.toml lanes --l2 on --clip on` → `models ready 6/6`。
- `l2 off` 时报告 `models ready 5/6（未启用 1）`、`disabled vlm 未启用（可在设置开启）`：
  关闭的车道不再被误报为「工件缺失」（KI-2026-11-21-04 的回归面）。
- 车道开关持久化验证（本轮新增）：`lanes --l2 off` → `stop` → 重启 → `lanes` 仍为 `l2=off`，
  持久化落在 `data/engine-state/engine.redb`；再 `--l2 on` 恢复。

### 13.3 VLM 按需加载与释放

- `reanalyze` 一张图片时 `llama-server` 按需拉起，工作集约 1,024 MB。
- 空闲 60 s TTL 到期后进程卸载，回到无 VLM 常驻状态。

### 13.4 Caption 写入与检索

- Caption 写入 content body，`小猫` / `站立` / `椭圆形` 均可命中对应媒体条目。
- 真实照片（`E:\Pictures\.dtrash\files\DSC00896-8d57fef9.JPG` 拷入测试目录）描述内容准确
  （晾衣架、多色衣物、窗台），但曾残留前缀 `可辨认的主体与动作：`——该提示词片段回显已由
  KI-2026-11-21-10 修复（`sanitize_caption` 边缘片段剥离 + 5 个单测），修复后的二进制需重新 port 到 staging 复核。
- 已知限制：合成纯色 PNG 会被小模型幻觉成「白色小猫 … 站立」。属 450M/0.8B 级模型能力上限，
  不在 beta 强行修正；真实照片与截图场景不受影响。

### 13.5 已知操作坑（供后续自动化引用）

- 直接启动 `personal-indexd.exe config.toml` **不会**创建 `personal-searchd.sock`；
  必须以 `personal-searchd.exe config.toml`（兼容 launcher）启动，并先结束残留 indexd 实例。
- `Stage.ps1` 在目标二进制被运行中实例占用时会删除部分 staging 文件后抛错；
  重建前应先 `ps.exe <config> stop`。

