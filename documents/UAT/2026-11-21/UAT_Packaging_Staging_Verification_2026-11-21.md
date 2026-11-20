# OmniRepere UAT：自包含打包与 staging 联调核验（2026-11-21）

- 生成时间：2026-11-21 07:00 CST
- 源码基线：`master` @ `d54e6fb`
- 制品：`_tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip`
- staging 根：`_tmp/staging/OmniRepere/Release`
- 本轮范围：打包缺陷修复 + 交付包 endpoint 配对 + staging 重启核验 + 查询/空闲资源实测
- 本轮**未**改动索引结构、持久化格式；未重跑全量索引

## 1. 结论

1. 交付包存在一处发布阻断级缺陷：`config.toml` 的 `endpoint_name` 与 GUI 回退端点不配对，装好的包里 GUI 连不上 daemon。已修复并重新打包（sha256 `400ab32f1c5542c8e78497844d91e333474a977823180d04a2aea2fc6c04bece`）。
2. staging 六个模型 lane 全部就绪（`models ready 6/6`），六根保留，`pending=0`/`heavy=0`，CLI 查询 p50 约 24 ms（含进程启动与 IPC）。
3. 空闲四进程合计 Working Set 约 489 MB、Private 约 456 MB；`indexd` 在 census 重扫期间只增加约 0.15 CPU 秒/5 秒。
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
| census | `census_settled=false`（重启后的重扫窗口，`unknown_roots=6`；轻车道推进中，不代表索引损坏） |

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

## 5. 实测性能（2026-11-21 06:57–07:00 CST）

### 5.1 CLI 查询延迟（15 次/场景，含 `ps.exe` 进程启动与 IPC 往返）

| 查询 | p50 | p95 | min | max |
|---|---:|---:|---:|---:|
| `Paranormal` | 23.8 ms | 42.0 ms | 20.3 ms | 42.0 ms |
| `猫`（单汉字） | 23.4 ms | 30.8 ms | 21.9 ms | 30.8 ms |
| `狗`（单汉字） | 24.6 ms | 34.0 ms | 21.8 ms | 34.0 ms |
| `猫 狗`（双词 AND） | 24.5 ms | 41.7 ms | 23.1 ms | 41.7 ms |
| `旅游照` | 25.1 ms | 27.6 ms | 21.8 ms | 27.6 ms |
| `Paranormal --ext mp4` | 28.1 ms | 44.8 ms | 26.8 ms | 44.8 ms |

注：GUI 内查询不付进程启动成本，历史同基线读数 p95 16–31 ms（见 `documents/UAT/2026-11-18/UAT_RC_Final_Verification_2026-11-18.md`）。单汉字查询本次与英文查询同档，未见退化。

### 5.2 空闲资源（30 秒窗口，6 次采样，census 重扫后台运行中）

| 进程 | Working Set | Private | CPU 增量 |
|---|---:|---:|---:|
| `OmniRepere` | 78.8 MB | 79.2 MB | ~0 |
| `personal-indexd` | 314.2–314.4 MB | 299.8 MB | 0.15 s / 5 s（约 3% 单核） |
| `personal-queryd` | 88.6 MB | 75.1 MB | ~0 |
| `personal-searchd` | 7.8 MB | 2.2 MB | ~0 |
| 合计 | ~489 MB | ~456 MB | — |

VLM/CLIP/OCR 均未常驻：`ready` 表示工件可用、按需装载；索引落定后推理进程已卸载，与“空闲时不占 GPU/大内存”的设计一致。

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
- `census_settled=false` 的重扫窗口属预期行为；若长时间不收敛需单独排查。

## 8. 待人工确认

1. 回收站删除是否仍有 Explorer 弹窗（`apps/ps-gui-native/platform/ShellCapabilities.cpp:275-292` 的 FOF flags 已按无 UI 配置，需在真实桌面点击一次确认）。

## 9. 复现

```powershell
# 打包
pwsh -NoProfile -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta

# 启动 staging（沿用既有索引）
pwsh -NoProfile -File tools/gui-verify/Run-Staging.ps1 -Configuration Release -SkipRoots -ForceStop -PingTimeoutSeconds 240

# 查询延迟与空闲资源探针
pwsh -NoProfile -File _tmp/scripts/uat-probe-20261121.ps1 -Runs 15
```

采样原始文件：`_tmp/uat/probe-20261121/query-latency.txt`、`_tmp/uat/probe-20261121/idle-samples.csv`（`_tmp` 可随时删除并重新生成）。