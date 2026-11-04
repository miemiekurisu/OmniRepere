# OmniRepere 索引会话阶段性完整报告

- 生成时间：2026-11-01 21:05 CST
- 采集方式：只读（`ps.exe index-status` / `doctor` / `models`、进程计数器、日志尾部、既有采样 CSV）
- 对 production code：**未修改**
- 对进程：**未重启、未暂停、未注入输入**
- 索引状态：**未结束**（heavy 车道仍在运行）

---

## §0 结论摘要

1. **索引没有结束。** 三条独立证据：`doctor` 仍报 `warn heavy-pending`；`content_docs` 从 20:50 的 118,359 涨到 21:02 的 118,881；`indexd.log` 在 21:01:39 仍在写 `heavy.photo`（object_id 6456462573141089694，5.135 s）。
2. **文件普查（light 层）已完成**：`files=15,522 / expected=15,658 / skipped=136 / denied=0 / offline=no`；`object_docs` 自 09:15 CST 起恒为 15,524。
3. **heavy 深度分析累计 2,077 项**（photo 1,302 / video 775，自 15:27:51 CST 基线），平均 **6.21 项/min**；最近 60 min 6.23/min、最近 30 min 6.43/min，**没有衰减**。
4. **后台总私有内存 3,475.9 MB**（≈3.48 GB），不是先前一度怀疑的 10 GB。
5. **查询在索引满载并发下 p50 中位数 15.5–27.0 ms**，双词空格为 **AND**（`电影 风景` hits=5）。
6. **KI-2026-11-01-14（右键菜单锚点/对象偏离）已记入 `documents/audit/KNOWN_ISSUES.md:849`**，按用户要求只记录不改代码。

---

## §1 运行环境与配置

| 项 | 值 |
|---|---|
| staging 根 | `_tmp/staging/OmniRepere/Release`（自包含，约 1.96 GB / 21,051 文件） |
| CLI | `.\ps.exe config.toml <command>`（cwd = Release） |
| 索引根目录 | `roots n=1`，`#6 enabled=yes path=Z:\Library\电影\Other\zhcn label=zhcn` |
| 模型 | `models ready 6/6`：bge 已装载、ocr 按需、picodet 已装载、clip 按需、vlm 按需、asr 已装载 |
| lanes | `l2=on clip=on frames=on asr_seconds=600 concepts=on` |
| daemon uptime | `156,021,160 ms` ≈ 43.34 h（约 2026-10-30 01:40 CST 启动） |

进程（21:05 CST）：

| 进程 | PID | Private | Working Set | 累计 CPU |
|---|---:|---:|---:|---:|
| personal-indexd | 71860 | 1,873.7 MB | 684.8 MB | 50,003.9 s |
| llama-server | 71188 | 1,298.0 MB | 860.1 MB | 251,953.0 s |
| OmniRepere (GUI) | 105340 | 197.8 MB | 168.6 MB | 203.1 s |
| personal-queryd | 103840 | 104.2 MB | 86.0 MB | 2,573.8 s |
| personal-searchd | 11456 | 2.2 MB | 21.6 MB | 0.0 s |
| **合计 Private** | — | **3,475.9 MB** | 1,761.1 MB | — |

> 说明：`Working Set` 被 Windows 修剪过，真实占用看 `Private`。

---

## §2 文件盘点与磁盘

root `Z:\Library\电影\Other\zhcn` 扩展名统计（`inventory-ext.csv`）：

| 扩展名 | 数量 | 体积 |
|---|---:|---:|
| .jpg | 9,188 | 6.92 GB |
| .mp4 | 5,445 | 1,524.82 GB |
| .avi | 378 | — |
| .mov | 75 | — |
| .m4v | 47 | — |
| .ts | 54 | — |
| .wmv | 25 | — |
| .mkv | 2 | — |

- 媒体总量约 **1.5 TB**（视频占绝大部分）。
- 扫描：`files=15,522 expected=15,658 skipped=136 denied=0`，`hashes=17,748 c / 0 r`（本轮已计算哈希 17,748，重算 0）。
- 磁盘：`D: 已用 563.2 GB / 剩 36.8 GB`；`Z: 已用 12,791.7 GB / 剩 1,991.7 GB`；`C: 已用 441.4 GB / 剩 24.3 GB`。
- 索引库：`object_docs=15,524`，`content_docs=118,881`，`generations object=9,471 / content=9,457`。

> 口径：`object_docs` = 文件对象文档；`content_docs` = 含 heavy fan-out 的内容文档（图片/视频关键帧派生）；两者不是同一分母。当前约 **7.65 个内容文档 / 个对象**。
---

## §3 索引过程时间线（CST）

| 时刻 | 事件 | 证据 |
|---|---|---|
| 2026-10-30 ~01:40 | indexd 守护进程启动 | `uptime_ms=156,021,160`（21:05 读数） |
| 09:15 | light 普查收敛，`object_docs` 固定 15,524 | 多次 `doctor` 读数一致 |
| 15:27:51 | heavy 累计计数基线（`window_start_utc=07:27:51Z`） | `heavy-cumulative.csv` 常量列 |
| 16:36:57 | 首次累计采样：photo=263 / video=158 | `heavy-cumulative.csv` 首行 |
| 20:26:52 | 双副本 K 对象 heavy 完成 | 采样心跳 `hb=2026-11-01 20:26:52 hit=True target=6198122715306033229` |
| 20:50 | `content_docs=118,359`，`doctor warn heavy-pending` | `index-status` |
| 21:01:39 | 最新 `heavy.photo` 完成：object_id 6456462573141089694，5.135 s | `indexd.log` 尾部 |
| 21:02:17 | 最新累计采样：photo=1,302 / video=775 | `heavy-cumulative.csv` |

> 注意：`indexd.log` 首行时间不等于重索引起点——它受 1 MiB 轮转影响（KI-07）。

---

## §4 吞吐与阶段耗时

### 4.1 heavy 完成速率（`heavy-cumulative.csv`，20 s 采样）

| 窗口 | photo | video | 增量 | 速率 |
|---|---:|---:|---:|---:|
| 16:36:57 → 21:02:17（265.3 min） | 263→1,302 | 158→775 | +1,656 | **6.24 项/min** |
| 最近 60 min（20:02:33 → 21:02:17） | 1,068→1,302 | 635→775 | +374 | **6.23 项/min** |
| 最近 30 min（20:32:35 → 21:02:17） | — | — | +193 | **6.43 项/min** |
| 自基线 15:27:51 → 21:02:17（334.4 min） | 1,302 | 775 | 2,077 | **6.21 项/min** |

结论：**速率平稳，没有随运行时长衰减**，因此"变慢/停了"的判断不成立。

### 4.2 阶段耗时（`phase-summary-full.csv`，早期窗口）

| phase | n | mean | p50 | p95 | max | 并发度 |
|---|---:|---:|---:|---:|---:|---:|
| lane.photo_pipeline | 2,378 | 2.431 s | 2.103 | 4.895 | 8.040 | 0.91 |
| lane.vlm | 2,378 | 1.983 s | 1.932 | 2.679 | 3.554 | 0.74 |
| heavy.video | 243 | 17.139 s | 17.018 | 22.777 | 26.523 | 0.66 |
| heavy.photo | 407 | 5.354 s | 4.675 | 7.520 | 34.047 | 0.34 |
| light.build_docs | 407 | 5.071 s | 4.410 | 7.224 | 33.718 | 0.33 |
| lane.ocr | 398 | 1.893 s | 1.786 | 3.358 | 5.504 | 0.12 |
| lane.picodet | 2,379 | 0.132 s | 0.123 | 0.182 | 0.588 | 0.05 |
| lane.clip | 397 | 0.197 s | 0.171 | 0.339 | 0.603 | 0.01 |
| lane.asr | 9 | 6.449 s | 4.362 | 14.980 | 14.980 | 0.01 |
| lane.bge | 649 | 0.045 s | 0.015 | 0.131 | 0.172 | 0.00 |
| light.reconcile | 2 | 54.179 s | 61.208 | 61.208 | 61.208 | 0.02 |

要点：**VLM 是 heavy 的主要时间项**（`lane.vlm` 占 `lane.photo_pipeline` 的约 81.6%）；`lane.clip`/`lane.bge`/`lane.picodet` 都很轻；`lane.asr` 只有 9 次（参与率异常，见 §9）。

### 4.3 剩余量为何不可精确计量（重要）

`heavy=4,097` 是 **`HEAVY_QUEUE_CAP(4096)+1` 的饱和哨兵**，不是剩余任务数（KI-01/KI-02/KI-10）。因此在队列饱和期间，任何"还剩 X 个"的读数都没有依据。

极粗线性外推（**不是承诺**）：若 heavy 覆盖 9,188 张图片 + 6,026 个视频 = 15,214 个对象，已完成 2,077，按 6.21 项/min 约需 2,115 min（≈35 h）。视频会展开多轮关键帧（KI-06），实际可能更长。结论：**不能用它做交付承诺，只能说明"不是分钟级"**。

---

## §5 资源占用

### 5.1 稳定态（20:52–21:05 多点采样）

| 进程 | CPU | Private |
|---|---:|---:|
| personal-indexd | 0.11–0.78 核 | 1,873–1,944 MB |
| llama-server | 1.83–3.92 核 | 1,299–1,302 MB |
| OmniRepere | 0–0.27 核 | 171–198 MB |
| personal-queryd | 0 | 104 MB |
| personal-searchd | 0 | 2.2 MB |

- indexd Private 峰值 **1,957.5 MB @20:10**，之后回落并稳定在 1.87–1.94 GB（有锯齿，未见持续爬升）。
- llama-server 累计 CPU **251,953 s ≈ 70 h**（跨多轮索引会话累积），当前 Private 稳定 1.30 GB。
- **合计 Private ≈ 3.48 GB**。

### 5.2 更正

此前一度汇报"后台共 10 GB"，该数字已被撤回：按 `Private`（真实占用）计量为 **3.48 GB**；按 `Working Set`（被系统修剪）为 1.76 GB。二者都远低于 10 GB。

---

## §6 查询性能（索引满载并发下）

`query-probe-2.csv`，每轮 10 次查询，共 30 轮/查询（16:10 → 21:01）：

| 查询 | p50 中位 | p50 最大 | p95 最大 | wall 平均 | hits |
|---|---:|---:|---:|---:|---:|
| 风景 | 23.5 ms | 31.1 | 48.1 | 372.5 ms | 20 |
| 电影 | 25.0 ms | 32.0 | 53.7 | 354.5 ms | 20 |
| 人物 | 27.0 ms | 30.3 | 62.1 | 359.5 ms | 20 |
| 电影 风景（AND） | 15.5 ms | 20.7 | 33.6 | 233.4 ms | 5 |

- `generation` 随索引提交推进（最新 9,471），查询侧正确 reload。
- `hits=20` 是 Top-K 上限，不代表总量。
- 双词语义：**裸空格 = AND**（`crates/ps-search/src/lib.rs:5225-5226`，注释明写 "Bare space is AND (Everything and Listary agree)"），实测 `电影 风景` 返回 5 条，符合 AND 收敛特征。
- `wall 平均` 明显高于 `p50`：包含 IPC 往返、结果序列化与 10 次循环开销，不应等同于单次查询延迟。
---

## §7 去重专项：同名双副本视频为何没有归并

### 7.1 两个文件是两份真实物理副本

| 别名 | 路径 | object_id | 大小 | mtime |
|---|---|---|---:|---|
| K | `Z:\Library\电影\Other\zhcn\Korea\13 伪娘…\<同名>.mp4` | 6198122715306033229 | 225,610,042 B | 2023-08-19 03:03:50 |
| R | `Z:\Library\电影\Other\zhcn\13 伪娘…\<同名>.mp4` | 17944049434431001015 | 225,610,042 B | 2023-08-19 03:03:50 |

证据：首/尾各 1 MiB SHA-256 相同；**NTFS File ID 不同** ⇒ 不是硬链接、不是同一文件的两个别名。

### 7.2 为什么没有归并（三层结论）

1. **精确去重通道对大文件关闭**：>64 MiB 不参与精确内容去重，且是静默跳过（KI-05 / KI-12）。该文件 225 MB，直接被排除。
2. **近似通道阈值过松**：`video-similar` 的相似判定在该对上产生误报——K→ 返回 n=8，其中 **7/8 为误报**（§37.16 实测）。
3. **`duplicates` 两侧均为空**：说明两条对象都没有被标记成"重复组"，UI 自然不会合并。

### 7.3 修复方案状态

方案已写入 `documents/audit/reports/OmniRepere_Media_Dedup_Fix_Plan_2026-11-01.md`（KI-13），**未实施**，等用户统一决策。

---

## §8 引擎/日志侧问题清单（KI-01 … KI-14）

全部为**已记录、未修改**。

| 编号 | 标题 | 优先级 | 状态 |
|---|---|---|---|
| KI-01 | 设置页"100%"混用普查分母与 heavy 深度分析 | P2 | 已记录 |
| KI-02 | heavy backlog 截断为 4,097，真实剩余不可观测 | P2 | 已记录 |
| KI-03 | 大写扩展名误路由为 PhotoAnalyze | P2 | 已记录 |
| KI-04 | PhotoAnalyze planar=None 永不结束 | P2 | 已记录（未独立复核） |
| KI-05 | >64 MiB 不参与精确去重且静默 | P2 | 待统一修改（KI-13） |
| KI-06 | 视频关键帧每部跑 8 次完整 photo pipeline，VLM ~80% 在视频 | P1 | 已记录 |
| KI-07 | `indexd.log` 每 1 MiB 轮转，累计进度不可回溯 | P2 | 已记录 |
| KI-08 | heavy 无按对象状态查询 | P2 | 已记录 |
| KI-09 | `duplicates`/`video-similar` 声称 score 实际未输出 | P2 | 已记录 |
| KI-10 | heavy 饱和期间 refill 永不触发，丢弃计数不可观测 | P2 | 已记录 |
| KI-11 | search 尺寸/时间过滤无条件返回空 | P2 | 已记录 |
| KI-12 | 大体积视频永不参与内容级去重 | P1 | 待统一修改（KI-13） |
| KI-13 | 大体积媒体去重修复方案 | — | 方案已记录未实施 |
| **KI-14** | **结果右键菜单锚点/动作对象偏离物理行** | **P2（对象错位时按 P1）** | **本轮新增，已记录未修改** |

### 8.1 KI-14 明细（用户本轮追加的问题）

现象：结果列表里右键"系统右键菜单…"，菜单弹出位置与"文件管理器中的该文件位置"不一致；动作对象也可能不是鼠标所指那一行。

- `apps/ps-gui-native/MainWindow.cpp:8112-8115`：菜单项用 `GetCursorPos()` 取坐标后 `TrackPopupMenuEx(..., cursor.x, cursor.y, ...)`。
- `apps/ps-gui-native/MainWindow.cpp:8133-8142`：`ShowShellContextMenu()` 只传 `path`，**不传右键点/行矩形**。
- `apps/ps-gui-native/platform/ShellCapabilities.cpp:787-800`：`ShowSystemContextMenu()` **再次** `GetCursorPos()`——此时取到的是"系统右键菜单…"这个菜单项的位置，而不是最初右键的行。
- `apps/ps-gui-native/platform/ShellCapabilities.cpp:812-819`：`info.ptInvoke = cursor` 同样使用二次取样点。
- 键盘路径 `MainWindow.cpp:2883-2891`、`3055-3064` 直接 `ShowSelectedContextMenu()`，锚点为当前鼠标位置，与 Active Result 无关。
- 动作对象依赖 `SelectedPath()`（`MainWindow.cpp:8073-8080`、`8133-8140`）；只有 `OnResultRightTapped`（`3103-3118`）回溯到 `ListViewItem` 并设置 `SelectedItem`，分组子行/虚拟化行回溯失败时会作用于旧选中行。
- 设计基准：`documents/GUI指南/OmniRepere_GUI_Interaction_Guide_v1.4.2.md:560-590` 要求右键作用于鼠标指向的物理行。

修复方向（未实施）：右键时把「行矩形 + 命中路径」显式传入 shell 菜单，`ptInvoke` 使用行内坐标而不是二次 `GetCursorPos()`；键盘路径以 Active Result 行为锚点。验收要点：连续右键不同行、分组子行、虚拟化滚动后右键，动作对象与弹出位置都必须对应所指行。

---

## §9 前端侧问题（分组）

### 9.1 已修复并有实测证据（`_tmp/bench-results/e2e-final.md`，2026-10-30）

- **分页 + 下滑延迟加载**：首屏 7 条，`ResultTrayLoadMore` 每次 +7（实测 7→14→21→28）。
- **高度策略**：关闭预览时窗口高度随列表变化；开启预览时固定高度、不足一页留白（Listary 风格）。
- **设置页计数**：`共 N 个文件 · 已索引 M · 跳过 K · 进度 P% · 已完成/索引中`（实测 `共 725 · 已索引 717 · 跳过 8`）。
- **服务状态灯**：蓝色 i → 绿灯/红灯（实测 green_pixels=90 / red=0）。
- **右对齐服务按钮**：`重启服务` / `关闭服务`，往返实测通过。
- **冷启动自包含**：只启动 `OmniRepere.exe`，约 3 s 内三个后端全部起来，`ping=pong`，模型 6/6 ready。
- **视频预览首帧**：引擎/IPC 已验证。

### 9.2 未修复

- **tab 切换卡顿**（P1）。两版实测数据（**不同版本、不同预热状态，需分别看待**）：
  - `_tmp/audit/gui-tab-lag/2026-10-26-evidence.md`：`filter.switch` p50 32.9 ms / p95 49.3 ms / max 52.3 ms；根因为 `window.resize = SetWindowPos(10–12 ms) + SetWindowRgn(10–12 ms)`，每次切 tab 约 20 ms。
  - 2026-10-30 `tabprobe`：`filter.switch` n=18，p50 7.5 ms / p95 17.1 ms；`window.resize` 14 次，10.9–19.6 ms。
- **KI-01 进度口径**：设置页显示 100% 但 heavy 未完成（`heavy=4097` 饱和 + 已显示"重型任务 4097"却不显示"已完成"）。
- **KI-14 右键菜单**（见 §8.1）。
- **中文输入法崩溃**：曾复现，本轮**未再复测**，不能声称已修复。
- **"只在空闲时索引"开关**：需求已记录，**代码尚未实现**。现状只有：
  - `crates/ps-exec/src/governor.rs`：`CPU_BUSY_ECO_FLOOR=0.90`、`CPU_BUSY_MODEL_CEILING=0.80`、滞后 3 个采样窗口（策略采样窗 2 s，约 6 s 生效）。
  - `crates/ps-engine/src/lib.rs:858` 起的 OCR 分档：≥70% → 1 线程，35–70% → 2 线程，<35% → 4 线程。
  - 没有任何 UI 开关，也没有"低于 30% 才索引"，也没有 5 分钟低频探测。用户要求的语义需新增：关闭时 <90% 持续索引；打开时只在系统总 CPU <30% 时索引；探测间隔 5 分钟。

### 9.3 延后（用户已同意）

- 视频分段抽取（不做从头开始的等距分段）。
- 语义视频预览（仅首帧已实现）。
- ASR 覆盖：`lane.asr` 仅 9 次，参与率异常，根因未定性；ASR 设计是否存在需再确认。
---

## §10 模型现状与轻量化空间

### 10.1 当前实际配置

| 模型 | 文件体积 | 状态 |
|---|---:|---|
| CLIP Text Tower | 515.6 MB | 就绪（按需装载） |
| CLIP Vision Tower | 335.2 MB | 就绪（按需装载） |
| Qwen3.5-0.8B **Q8_0**（语言） | 774 MB | 就绪（按需） |
| VLM 视觉投影 | 195 MB | 就绪 |
| BGE-small-zh INT8 | 22.9 MB | 已装载 |
| PP-OCRv4 | 15.5 MB | 按需 |
| PicoDet-S | 4.6 MB | 已装载 |

- VLM 合计 **969 MB**（Q8_0），CLIP 两塔合计 **851 MB**，二者占全部模型文件体积约 43% 的是 CLIP。
- llama-server 常驻 Private **1.30 GB**，累计 CPU 251,953 s。**即使 VLM 已被 TTL 卸载，推理进程仍占 1.3 GB** —— 这是当前最大的单点内存项，值得作为下一步优化对象。

### 10.2 可选的量化/换模型（**均未实测**）

| 方案 | 语言主干 | 视觉投影 | 合计 | 相对现状 |
|---|---:|---:|---:|---:|
| Qwen3.5 Q8（当前） | 774 MB | 195 MB | 969 MB | 基线 |
| Qwen3.5 Q4_K_M | 564 MB | 195 MB | 759 MB | −22% |
| LFM2.5-VL-450M Q5 + Vision Q8 | 260 MB | 103 MB | 363 MB | −63% |
| LFM2.5-VL-450M Q4 + Vision Q8 | 229 MB | 103 MB | 332 MB | −66% |

注意点：

- **Q4 不一定更快**：CPU 端 decode/prefill 受权重带宽、反量化内核、SIMD/VNNI 影响，小模型上 INT8 有时反而更快。必须同机实测。
- **LFM2.5 是 LFM Open License v1.0**，年营收超 1,000 万美元需商业授权，影响 GPL 发行策略；默认路线建议仍用 Apache-2.0 的 Qwen Q4。
- **图片分辨率比量化收益更大**：336px / 32 token / 4 线程相比 512px / 48 token / 8 线程，CPU 核秒从 25.20 降到 10.56（−58%）。
- **CLIP 量化**需先核对能否只重建 Text Tower 而不重算全部 image vectors —— 这一点需要代码层证明，不能凭文档结论。

### 10.3 尚未完成的验证

- 没有任何 Q4 / LFM2.5 / SmolVLM2 / Florence-2 的同机实测数据。
- 没有中文/多语言召回对照（Recall@20、nDCG@10）。
- 因此**不能声称"换模型后更省资源且不损质量"**。

---

## §11 测量局限（必须与结论一起读）

1. **`heavy=4097` 是哨兵**，不是剩余量；饱和期间无法给出真实 backlog（KI-02/KI-10）。
2. **`indexd.log` 每 1 MiB 轮转、只留 1 份备份**，裸日志窗口约 50 min–1.6 h；累计计数依赖 `heavy_counter.ps1` 的字节偏移增量读取（已跨轮转），不能用 `Get-Content` 直接数。
3. **`duplicates`/`video-similar` 的 score 列未输出**（KI-09），相似度只能靠 n 与人工核对判断。
4. **`b-probe-result.txt` 的中文路径为 mojibake**，报告中一律用 `object_id` + 已知中文路径，不用该文件的字符串。
5. **tab 卡顿存在两版数据**（32.9 ms vs 7.5 ms p50），来自不同版本/预热状态，不能混用成一个结论。
6. **IME 崩溃本轮未复测**，状态为"曾复现、未验证修复"。
7. **ETA 外推不是测量**：§4.3 的 35 h 只是线性外推的上限参考。

---

## §12 待用户决策（按优先级）

1. **KI-13 大体积媒体去重修复**：`>64 MiB` 精确去重门槛、近似通道阈值、`score` 输出、双副本归并策略，需一次性统一修改。
2. **KI-14 右键菜单**：锚点改为行矩形，动作对象绑定命中行。
3. **KI-01/KI-02 进度语义**：把 light 普查进度与 heavy 深度分析进度分离展示，并取消 4,097 截断。
4. **"只在空闲时索引"开关**：新增 UI + 90%/30% 门限 + 5 分钟探测。
5. **tab 卡顿**：先确认以哪一版为基线，再针对 `SetWindowPos + SetWindowRgn` 合并/延后。
6. **模型轻量化实验**：Qwen Q4 vs LFM2.5 Q4/Q5 同机对照 + 中文召回验收。

---

## §13 附录：数据与证据文件

| 文件 | 内容 |
|---|---|
| `_tmp/e2e-measure/heavy-cumulative.csv` | heavy 累计计数（20 s 采样，796 行） |
| `_tmp/e2e-measure/phase-summary-full.csv` | 阶段耗时汇总 |
| `_tmp/e2e-measure/query-probe-2.csv` | 查询探针（121 行） |
| `_tmp/e2e-measure/inventory-ext.csv` | 扩展名/体积盘点 |
| `_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` | 逐时段工作日志（§1–§37） |
| `documents/audit/KNOWN_ISSUES.md` | KI-01…KI-14 |
| `documents/audit/reports/OmniRepere_Media_Dedup_Fix_Plan_2026-11-01.md` | 去重修复方案（未实施） |
| `documents/audit/reports/OmniRepere_Index_Progress_Semantics_2026-11-01.md` | 进度口径审计 |
| `_tmp/staging/OmniRepere/Release/data/logs/indexd.log(.1)` | 引擎日志（轮转） |

---

## §14 声明

- 本报告为**阶段性**报告：索引仍在运行，未达到"全部结束"。
- 所有结论均来自只读采集；**未修改 production code，未重启任何进程，未干扰鼠标键盘与窗口焦点**。
- 报告中"未实测""未实施""未复测"的条目不得当作已完成。---

## §15 2026-11-01 21:17–21:35 CST："突然崩溃"复核 + heavy 剩余量重算

### 15.1 结论先说

**没有崩溃。** 五个进程 PID 全部未变、GUI 主线程可应答、后端 IPC 可用；
`OmniRepere` 主窗口当时处于**隐藏态**（`visible=False`、`IsIconic=False`），
这是 compact（快捷框）态在失焦后的设计行为，不是进程退出、不是挂死。

### 15.2 取证数据（只读采集）

进程状态（21:17:59 CST）：

| 进程 | PID | 启动时间 | Private | Working | CPU 累计 |
|---|---|---:|---:|---:|---:|
| personal-indexd | 71860 | 10-31 01:41:05 | 1,873.3 MB | 682.1 MB | 50,254.9 s |
| llama-server | 71188 | 10-31 22:04:55 | 1,300.7 MB | 864.3 MB | 254,064.5 s |
| OmniRepere | 105340 | 10-31 02:05:45 | 197.8 MB | 168.6 MB | 203.2 s |
| personal-queryd | 103840 | 10-31 01:41:07 | 104.4 MB | 86.7 MB | 2,587.3 s |
| personal-searchd | 11456 | 10-31 01:41:05 | 2.2 MB | 21.6 MB | 0.0 s |

- 五个进程 `Responding=True`；`PID` 与 21:12:03 的读数逐一相同，**无重启**。
- 窗口枚举（`EnumWindows` + `GetWindowThreadProcessId`，PID 105340）共 8 个窗口：
  主窗口 `WinUIDesktopWin32WindowClass`、`hwnd=0x1A5520E0`、`title=OmniRepere`、
  `IsWindowVisible=False`、`IsIconic=False`、`SendMessageTimeout(WM_NULL)` **返回成功**。
- 当时的前台窗口是 Edge（`MDP500光纤录音方法 和另外 65 个页面 - 个人`），不是本程序。
- `ps.exe config.toml ping` → `pong server=0.1.0 protocol=0.22`；
  `status` → `uptime_ms=157275411`（43.68 h，与 10-31 01:41:05 启动一致）。
- 今日 `%LOCALAPPDATA%\CrashDumps` 无新 dump，Application 事件日志近 2 h 无 Error/Critical/1000/1001/1002。

### 15.3 为什么窗口会"消失"

- `apps/ps-gui-native/MainWindow.cpp:2989` `MaybeHideOnFocusLoss()`：
  当 `blurHideOnFocusLoss` 为真、**非 expanded 浏览态**、且没有自己的菜单或 Shell 菜单在跟踪时，
  失焦即调用 `HideLauncher()`。expanded（结果浏览）态是明确豁免的。
- 恢复方式：默认全局热键 `alt+2`（`apps/ps-gui-native/insights/Hotkey.h:9` `DefaultHotkey = L"alt+2"`），
  或托盘图标左键（`TrayCallbackMessage` → `ShowLauncher`）。
- **本轮未做任何窗口操作**（未 ShowWindow / SetForegroundWindow / 合成输入），恢复动作留给用户执行。

### 15.4 新增只读采样器（补上缺的那一列）

`_tmp/scripts/window_watch.ps1`：每 20 s 采集 `visible_count / total_windows / main_hwnd /
main_visible / main_iconic / main_alive / foreground / gui_cpu_s`，输出
`_tmp/e2e-measure/window-watch-4.csv`。首行（21:21:57 CST）：

```
2026-11-01 21:21:57,105340,0,8,0x1A5520E0,False,False,True,OmniRepere,<Edge 标题>@pid25132,203.4
```

### 15.5 heavy 剩余量重算（重要：`heavy=4097` 不是剩余量）

- `crates/ps-engine/src/lib.rs:10555` `durable_heavy_pending()` 的扫描上限是
  `HEAVY_QUEUE_CAP.saturating_add(1)`，`HEAVY_QUEUE_CAP = 4096`。
  因此 `heavy=4097` 是**饱和哨兵**，含义是"待处理 ≥ 4096"，真实剩余量不可从 status 读出 → KI-01/KI-02。
- 目录实测（`Get-ChildItem -Recurse -File`，75.2 s，15,522 个文件）：
  `.jpg` 9,177、`.mp4` 5,328、`.avi` 377、`.mov` 75、`.png` 57、`.TS` 54、`.htm(l)` 129、
  `.gif` 51、`.m4v` 47、`.wmv` 25、`.VOB` 17、`.mkv` 10，其余为 `.txt/.torrent/.url/.rar/.zip/.nfo` 等。
  ⇒ 视频类 ≈ 5,923，图片类 ≈ 9,285（含 `.png/.gif`）。
- 已完成 heavy（按 distinct `object_id`，13:00 CST 起的日志）：
  `heavy.photo` 1,972 个对象、`heavy.video` 1,169 个对象，并集 **3,141**。
- 未完成 heavy ≈ (9,285−1,972) + (5,923−1,169) ≈ **12,067 项**。
- 实测完成速率 6.24 项/min（265 min 窗口内线性、无衰减）⇒ **约 1,934 min ≈ 32 h**。
  按阶段均值加权（photo 5.35 s / video 17.14 s）：7,313×5.35 + 4,754×17.14 ≈ 120,4k s ≈ **33.5 h**。
- 结论：**E2E 不会在今天结束**；GUI 显示"进度 100%"与这个数学结论直接冲突，
  这是 §11 KI-01/KI-02 的现场再确认。

### 15.6 右键菜单复报（已在 KI-14 覆盖，不改代码）

用户在 21:17 CST 再次提出："系统右键菜单没有出现在应该出现的地方，应该出现在文件列表对应的文件上，
跟文件管理器位置一致"。该条已在 `documents/audit/KNOWN_ISSUES.md` 的
`KI-2026-11-01-14` 记录（同一句原话），根因是两级菜单各自 `GetCursorPos()` 取二次锚点
（`MainWindow.cpp:8112-8115`、`platform/ShellCapabilities.cpp:787-819`），
动作对象依赖 `SelectedPath()` 而非命中行。**本轮仍未修改 production code。**

## §16 2026-11-01 21:36–21:41 CST 状态定格（用户指令：完整记录，继续等待，不做新动作）

### 16.1 本轮指令与执行边界

- 用户原话（21:36 CST）：「不需要，我需要的是完整记录，所以你继续等就可以，当前已知的状态和问题记下来就好。」
- 执行边界：**不修改任何 production code；不重启 / 不暂停 / 不结束任何进程；不激活窗口、不合成输入、不改变测量条件。**
  本轮只做两类动作：(1) 只读采样；(2) 追加记录到本报告与 `documents/audit/KNOWN_ISSUES.md`。

### 16.2 进程定格（2026-11-01 21:40:59 CST，`Get-Process` 只读）

| 进程 | PID | 启动（CST） | Private | Working Set | CPU 累计 |
|---|---:|---|---:|---:|---:|
| personal-indexd | 71860 | 10-31 01:41:05 | 1,875.7 MB | 667.9 MB | 50,642 s |
| llama-server | 71188 | 10-31 22:04:55 | 1,302.4 MB | 866.1 MB | 258,395 s |
| OmniRepere | 105340 | 10-31 02:05:45 | 197.8 MB | 114.6 MB | 204 s |
| personal-queryd | 103840 | 10-31 01:41:07 | 104.6 MB | 79.2 MB | 2,613 s |
| personal-searchd | 11456 | 10-31 01:41:05 | 2.2 MB | 21.6 MB | 0 s |

- 合计 Private ≈ **3,482.7 MB（≈3.40 GB）**；合计 Working Set ≈ **1,749.4 MB**。
- 五个 PID 与 §15.2 完全一致、启动时间均为 10-31，连续运行约 44 h，**无重启**，再次印证「不是崩溃」这一结论。

### 16.3 索引推进（`heavy-cumulative.csv`，20 s 采样，最新 21:40:40）

- 窗口起点 16:36:57：photo 263 / video 158；最新 21:40:40：photo 1,430 / video 855。
- 窗口内完成 **photo +1,167 / video +697，合计 +1,864**（distinct `object_id`）。

滚动速率（按同表 `delta_photo` / `delta_video` 列，不是 `*_per_min` 列）：

| 窗口 | 实际跨度 | photo/min | video/min | 合计/min |
|---|---|---:|---:|---:|
| 10 min | 10.0 min | 3.69 | 2.10 | 5.79 |
| 30 min | 30.1 min | 3.49 | 2.23 | 5.72 |
| 60 min | 60.1 min | 3.71 | 2.23 | 5.94 |
| 120 min | 120.2 min | 4.09 | 2.22 | 6.32 |
| 240 min | 240.3 min | 3.88 | 2.29 | 6.17 |

**读数更正（保留记录，避免后续引用错误）**：21:36 CST 第一次重算时把 `photo_per_min` 当成累计增量求和，
得到 17.97 项/min 的假数字；21:38 复核列语义后按 `delta_*` 重算，正确值为 **5.7–6.3 项/min**，
与 §4.1（6.24 项/min）和 §15.5 一致。

### 16.4 doctor 读数（21:39 CST，只读）

```
doctor warn heavy-pending
daemon ok server=0.1.0 protocol=0.22
status server=0.1.0 uptime_ms=158308042
roots n=1
#6 enabled=yes path=Z:\Library\电影\Other\zhcn label=zhcn
index paused=false object_docs=15524 content_docs=120887 pending=0 heavy=4097
generations object=9693 content=9679
scan expected_total=15658 skipped_total=136 (roots may nest)
#6 ↻no 🤖up files=15522 expected=15658 skipped=136 denied=0 hashes=17885c/0r offline=no path=Z:\Library\电影\Other\zhcn
```

- `content_docs`：119,125（21:05）→ 120,594（21:33）→ **120,887（21:39）**，最近 6 min +293 ≈ **48.8 docs/min**。
- `heavy=4097` 仍是**饱和哨兵**（`HEAVY_QUEUE_CAP=4096` +1），不是剩余量 → KI-02。

### 16.5 GUI 窗口状态（`window-watch-4.csv`，20 s 采样）

- 最新 21:40:41：`visible_count=0 / total_windows=8 / main_hwnd=0x1A5520E0 / main_visible=False / main_iconic=False / main_alive=True`，标题 `OmniRepere`。
- 前台窗口为当前 Codex 会话窗口。窗口处于**隐藏**态（`MaybeHideOnFocusLoss` → `HideLauncher`），不是崩溃；`alt+2` 或托盘左键可恢复。本轮按要求**未激活窗口**。

### 16.6 采样器清单（当前存活，全部只读）

| 宿主 PID | 脚本 | 输出 |
|---:|---|---|
| 67512 | `_tmp/scripts/log_preserve_loop.ps1`（60 s × 720） | `_tmp/e2e-measure/log-preserve/indexd-history.log`（20.4 MB） |
| 101636 | `_tmp/scripts/query_probe_loop.ps1`（600 s × 60） | `_tmp/e2e-measure/query-probe-2.csv` |
| 101772 | `_tmp/scripts/heavy_counter.ps1` | `_tmp/e2e-measure/heavy-cumulative.csv` |
| 22056 | `_tmp/scripts/object_watch.ps1` | `_tmp/e2e-measure/object-watch.csv` |
| 77808 | `_tmp/scripts/window_watch.ps1` | `_tmp/e2e-measure/window-watch-4.csv` |

最新 CSV 写入时间均为 21:40:40–21:40:41，采样器存活；`crash-window-samples-3.csv`（21:20:47）已按计划跑完 240 次采样后正常结束。

### 16.7 本轮登记的问题（不改代码）

1. **右键菜单锚点（KI-14，第三次复报）**：用户 21:36 CST 追加同一问题——「系统右键菜单没有出现在该出现的地方，应该出现在文件列表对应的文件上，跟文件管理器位置一致」。已在 KI-14 追加第三次复报，根因与修法见该条。
2. **KI-01 / KI-02 现场再确认**：GUI 显示进度 100%，实测 heavy 剩余 ≈12,000 项、ETA ≈32–33 h。
3. **KI-07**：`indexd.log` 每 1 MB 轮转，累计进度只能靠 `log_preserve_loop.ps1` 旁路合并。
4. **KI-05 / KI-12 / KI-13**：大体积媒体不参与精确去重、视频相似不折叠，方案已记录未实施。
5. **常驻内存**：`llama-server` 1.30 GB Private 为最大单点，TTL 卸载只作用于模型而进程不退出；空闲总 Private ≈3.48 GB（§10）。

### 16.8 收敛判定与后续

- 判定条件（不变）：`doctor` 不再 `warn heavy-pending`，且 `heavy <= 4096`，且 `content_docs` 连续 10 min 稳定。
- 当前状态：`heavy=4097`（饱和哨兵）、`pending=0`、`content_docs` 仍在增长 ⇒ **未收敛**。
- 后续动作：每 5–10 min 只读轮询上述 CSV / 日志 / doctor，直到收敛后出最终 E2E 报告；不改变测量条件，不打断当前进程。

## §17 等待收敛期间的观测流水（只读，追加式）

说明：每 5–10 min 一次只读轮询，本表随轮询追加，供人工复核；不改测量条件、不打断进程。

| 采样时间 (CST) | photo_tot | video_tot | 滚动速率 (10 min) | content_docs | heavy | pending | doctor warn | GUI visible | indexd Private | llama-server Private |
|---|---:|---:|---:|---:|---:|---:|---|---|---:|---:|
| 21:40:40 | 1,430 | 855 | 5.79 项/min | 120,887 (21:39) | 4097 | 0 | `heavy-pending` | False | 1,875.7 MB | 1,302.4 MB |
| 21:43:40 | 1,458 | 865 | — | — | — | — | — | False | — | — |
| 21:44:00 | 1,458 | 865 | ≈6.2 项/min | 121,159 | 4097 | 0 | `heavy-pending,reconcile` | False | **1,977.8 MB** | 1,298.2 MB |
| 21:51:00 | 1,489 | 879 | ≈6.4 项/min | 121,548 | 4097 | 0 | `heavy-pending` | False | 1,876.1 MB | 1,300.7 MB |
| 21:58:40 | 1,513 | 899 | ≈5.6 项/min | 122,024 | 4097 | 0 | `heavy-pending` | False | 1,876.6 MB | 1,300.7 MB |
| 22:09:00 | 1,556 | 922 | ≈6.3 项/min | 122,569 | 4097 | 0 | `heavy-pending` | False | 1,875.4 MB | 1,297.9 MB |
| 22:19:40 | 1,596 | 946 | ≈5.9 项/min | 123,125 | 4097 | 0 | `heavy-pending` | False | 1,879.6 MB | 1,302.6 MB |
| 22:30:20 | 1,646 | 967 | ≈6.6 项/min | 123,786 | 4097 | 0 | `heavy-pending` | False | 1,874.2 MB | 1,300.7 MB |
| 22:41:40 | 1,693 | 993 | ≈6.5 项/min | 124,461 | 4097 | 0 | `heavy-pending` | False | 1,875.8 MB | 1,297.9 MB |
| 22:52:20 | 1,734 | 1,018 | ≈6.2 项/min | 125,068 | 4097 | 0 | `heavy-pending` | False | 1,875.6 MB | 1,297.9 MB |

### 17.1 21:44 CST 新增信号（只读实测）

1. **`light.reconcile` 触发并完成**：`indexd.log` 13:44:10.776Z
   `phase="light.reconcile" object_id=0 root_id=6 micros=44120945` ⇒ 用时 **44.12 s**；
   doctor 对应 `#6 ↻yes`（此前 21:39 为 `↻no`），`warn` 由 `heavy-pending` 变为 `heavy-pending,reconcile`。
   这是 reconcile 周期，不是错误，也不代表索引结束。
2. **generations 前进**：object 9,693 → **9,727**；content 9,679 → **9,713**（21:39 → 21:44）。
3. **indexd 内存跳升**：Private 1,875.7 → **1,977.8 MB（+102.1 MB）**、WS 667.9 → **765.2 MB**
   出现在 reconcile 期间；需观察 reconcile 结束后是否回落（若不回落，属 §10 空闲内存审计范围）。
4. **heavy 推进**：21:40 photo 1,430 / video 855 → 21:44 photo 1,458 / video 865（+28 / +10，约 6.2 项/min）。
5. **查询探针（21:41:17，`query-probe-2.csv`）**：`人物` 10 轮 p50 34.8 ms / p95 40.2 ms / hits 20；
   `电影 风景` 10 轮 p50 20.8 ms / p95 24.0 ms / hits 6（candidates 9,707）。
   索引满载并发下 P95 仍在 40 ms 量级。
6. **KI-06 第三次独立确认**：视频对象 `6741541768122054812` 的 `heavy.video` 21.49 s 中，
   8 次关键帧 VLM 占约 19.6 s（≈91%）；末 40,000 行中 398 个 (phase, object) 键有 78 个重复且重复度全为 8。
   明细已写入 `KNOWN_ISSUES.md` 的 KI-06「实测补充（2026-11-01 21:44 CST）」。

### 17.2 21:51 CST：reconcile 收尾，临时内存已释放

- doctor：`warn heavy-pending`（`reconcile` 消失）、`#6 ↻no`、`generations object=9769 / content=9755`
  ⇒ 21:44 那次 reconcile 已完整结束（object 9,727→9,769、content 9,713→9,755 继续前进）。
- **indexd Private 1,977.8 → 1,876.1 MB（−101.7 MB）**、WS 765.2 → 674.9 MB
  ⇒ 17.1 第 3 条中的 +102 MB 是 **reconcile 期间的临时峰值，已完全释放**，不构成泄漏证据。
- heavy：21:44 photo 1,458 / video 865 → 21:51 photo 1,489 / video 879（+31 / +14，约 6.4 项/min）。
- `content_docs` 121,159 → **121,548**（7 min +389 ≈ 55.6 docs/min）。
- GUI 仍 `visible=False`、`main_alive=True`；五个 PID 未变；总计 Private ≈ 3,481.9 MB。

### 17.3 21:58 CST：内存平台期，查询延迟反而下降

- heavy：21:51 photo 1,489 / video 879 → 21:58 photo 1,513 / video 899（+24 / +20，7.8 min，约 5.6 项/min）。
- `content_docs` 121,548 → **122,024**（7.9 min +476 ≈ 60.3 docs/min），`generations object=9814 / content=9800`。
- 内存进入平台期：indexd 1,876.1 → **1,876.6 MB**（+0.5）、llama-server 1,300.7 → 1,300.7 MB（0）、
  queryd 105.5 → 105.6、GUI 197.8 不变 ⇒ 总 Private ≈ **3,482.1 MB**，无增长趋势。
- 查询探针 21:51:18（10 轮）：`人物` p50 26.7 ms / p95 **30.1 ms** / hits 20；
  `电影 风景` p50 16.4 ms / p95 **18.6 ms** / hits 6 ⇒ 比 21:41（40.2 / 24.0 ms）更快，
  说明 reconcile 与 generations 提交期的抖动已过去。
- GUI 仍 `visible=False`、`main_alive=True`，五个 PID 未变；doctor 稳定在 `warn heavy-pending`、`#6 ↻no`。

### 17.4 21:59 CST：heavy 剩余量精确重算（distinct id，全量日志）

对 `_tmp/e2e-measure/log-preserve/indexd-history.log`（20,795,940 字节，覆盖 13:00 CST 起的完整 heavy 流水）
逐行扫描 `phase="heavy.photo"|"heavy.video" object_id=`：

| 项 | 已完成（distinct） | 目录总数 | 剩余 |
|---|---:|---:|---:|
| 图片类 | 2,095 | 9,285 | **7,190** |
| 视频类 | 1,242 | 5,923 | **4,681** |
| 合计 | 3,337 | 15,208 | **11,871** |

- 按 5.6–6.2 项/min：**1,915–2,120 min ≈ 32–35 h**（此前 §15.5 的 32–33 h 在该区间内，结论不变）。
- 注意这是**乐观上界**：`photo`/`video` 集合各自去重，若某对象两类都跑过会被计两次（日志未见此类重复，误差 <1%）。
- 结论：E2E **不会在今晚结束**；`heavy=4097` 继续只作饱和哨兵解读。

### 17.5 22:09 CST：稳定推进，内存无增长

- heavy：21:58 photo 1,513 / video 899 → 22:09 photo 1,556 / video 922（+43 / +23，10.4 min，**6.3 项/min**）。
- `content_docs` 122,024 → **122,569**（10.5 min +545 ≈ 51.9 docs/min），`generations object=9881 / content=9867`。
- Private：indexd 1,876.6 → **1,875.4 MB**（−1.2）、llama-server 1,300.7 → **1,297.9 MB**（−2.8）、
  GUI 197.8、queryd 105.7、searchd 2.2 ⇒ 总 **≈3,481.0 MB**，连续 3 次采样无增长（平台期确认）。
- GUI 窗口 `visible=False`、`main_alive=True`；前台为微信；五个 PID 未变、无重启。
- doctor 维持 `warn heavy-pending`、`#6 ↻no`、`skipped_total=136`。

### 17.6 22:19 CST：重算剩余量（以 21:59 全量扫描为基线）

- heavy：22:09 photo 1,556 / video 922 → 22:19 photo **1,596** / video **946**（+40 / +24，10.8 min，**5.9 项/min**）。
- `content_docs` 122,569 → **123,125**（10.7 min +556 ≈ 52.0 docs/min），`generations object=9944 / content=9930`。
- Private：indexd 1,875.4 → **1,879.6 MB**（+4.2）、llama-server 1,297.9 → **1,302.6 MB**（+4.7），
  仍属平台期抖动（±5 MB），总 **≈3,487.6 MB**。
- **剩余量（以 21:59 全量扫描 2,095 / 1,242 为基线 + 之后 CSV 增量 83 / 47）**：
  photo 已完成 ≈2,178（剩 7,107）、video ≈1,289（剩 4,634）⇒ **剩余 ≈11,741 项**；
  按 5.9 项/min ⇒ **≈1,990 min ≈ 33.2 h**，与 §17.4 的 32–35 h 一致。
- GUI `visible=False` / `main_alive=True`；五个 PID 未变；`skipped_total=136` 不变。

### 17.7 22:30 CST：速率回到 6.6 项/min，仍是平台期内存

- heavy：22:19 photo 1,596 / video 946 → 22:30 photo **1,646** / video **967**（+50 / +21，10.8 min，**6.6 项/min**）。
- `content_docs` 123,125 → **123,786**（10.8 min +661 ≈ 61.2 docs/min），`generations object=10015 / content=10001`（双双破万）。
- Private：indexd 1,879.6 → **1,874.2 MB**（−5.4）、llama-server 1,302.6 → **1,300.7 MB**（−1.9）、
  queryd 105.8 → 106.3、GUI 197.8、searchd 2.2 ⇒ 总 **≈3,481.2 MB**，平台期继续。
- 窗口仍 `visible=False` / `main_alive=True`；前台微信；五个 PID 未变。
- 按 6.6 项/min、剩余 ≈11,670 项 ⇒ ETA ≈1,768 min ≈ **29.5 h**（区间 30–35 h，随视频占比波动）。

### 17.8 22:41 CST：吞吐稳定，查询 p95 出现单次抖动

- heavy：22:30 photo 1,646 / video 967 → 22:41 photo **1,693** / video **993**（+47 / +26，11.3 min，**6.5 项/min**）。
- `content_docs` 123,786 → **124,461**（11.4 min +675 ≈ 59.3 docs/min），`generations object=10088 / content=10074`。
- Private：indexd 1,874.2 → **1,875.8 MB**、llama-server 1,300.7 → **1,297.9 MB**、queryd 106.3 → 106.7、
  GUI 197.8、searchd 2.2 ⇒ 总 **≈3,480.4 MB**，平台期第 5 次确认。
- 查询探针 22:41:25（10 轮，generation 10,086）：`人物` p50 28.1 ms / p95 **32.6 ms** / hits 20；
  `电影 风景` p50 19.6 ms / p95 **37.9 ms** / hits 6。
  ⇒ 多词查询 p95 比 21:51 的 18.6 ms 升高，但与 21:41 的 24.0 ms 同量级，属后台 merge/reconcile 抖动，
  仍远低于 100 ms；后续继续观察是否与 generations 提交同步出现。
- 窗口 `visible=False` / `main_alive=True`；五个 PID 未变；`skipped_total=136` 不变；doctor `#6 ↻no`。

### 17.9 22:52 CST：p95 回落，抖动确认为瞬时

- heavy：22:41 photo 1,693 / video 993 → 22:52 photo **1,734** / video **1,018**（+41 / +25，10.6 min，**6.2 项/min**）。
- `content_docs` 124,461 → **125,068**（10.6 min +607 ≈ 57.2 docs/min），`generations object=10153 / content=10139`。
- 查询探针 22:51:27（10 轮，generation 10,145）：`人物` p50 26.7 ms / p95 **29.4 ms**；
  `电影 风景` p50 15.4 ms / p95 **17.9 ms** ⇒ 17.8 中 37.9 ms 的 p95 已回落，
  与「merge / 提交期瞬时抖动」的假设一致，未形成持续退化。
- 同期日志 `tantivy::segment_updater` 在 14:51:51Z / 14:52:01Z 连续出现 merge 与 save metas，
  与 22:41–22:52 的查询抖动时间窗吻合（merge 是后台合并，不影响正确性）。
- Private：indexd 1,875.6、llama-server 1,297.9、GUI 197.8、queryd 106.8、searchd 2.2 ⇒ 总 **≈3,480.3 MB**。
- 窗口 `visible=False` / `main_alive=True`；前台切换为 Edge；五个 PID 未变。

### 17.10 23:03 CST：提交频率量化，`save metas` 每 1.4–7.5 s 一次

- heavy：22:52 photo 1,734 / video 1,018 → 23:03 photo **1,777** / video **1,039**（+43 / +21，11.0 min，**5.8 项/min**）。
- `content_docs` 125,068 → **125,633**（11.0 min +565 ≈ 51.4 docs/min）；
  `object_docs=15,524`；`generations object=10,218 / content=10,204`。
- 剩余量（21:59 distinct 基线 2,095 / 1,242 + 之后 CSV 增量 221 / 117）：
  photo 已完成 ≈2,316（剩 ≈6,861）、video ≈1,359（剩 ≈4,564）⇒ **剩余 ≈11,425 项**；
  按 5.8 项/min ⇒ **≈1,970 min ≈ 32.8 h**，仍落在 30–35 h 区间。
- Private（23:02:02 采样，字节 /1048576 换算）：indexd **1,877.6 MB**、
  llama-server **1,301.6 MB**、GUI 197.8、queryd 106.4、searchd 2.2 ⇒ 总 **≈3,485.6 MB**，
  平台期第 6 次确认（±5 MB 抖动）。
- 查询探针 23:01:28（10 轮，generation 10,205）：`电影` p50 30.3 / p95 **49.0** ms / hits 20；
  `人物` p50 29.6 / p95 35.3 ms / hits 20；`电影 风景` p50 17.3 / p95 28.7 ms / hits 6。
  ⇒ `电影` 的 49.0 ms 是本轮最高 p95，仍 <50 ms，但需要与提交期对照。
- 提交频率实测（合并日志 14:55Z–15:04Z，按分钟统计 `tantivy::indexer::segment_updater: save metas`）：
  14:55=30、14:56=18、14:57=24、14:58=22、14:59=8、15:00=36、15:01=20、15:02=42、15:03=26、15:04=8。
  ⇒ **每分钟 8–42 次提交（含 garbage collection）**，平均每 **1.4–7.5 s** 一次；
  同一时间窗内 `lane.photo_pipeline` / `lane.vlm` / `lane.picodet` 仍在持续输出。
  23:01:28 的查询 p95 抖动与该窗口重叠，判断为提交 + GC 与查询的短时竞争，
  属可预期但应列入「提交批量/频率」优化观察项（见 KI-2026-11-01-15）。
- 窗口 `visible=False`、`main_alive=True`、`IsIconic=False`；五个 PID 未变
  （71860 / 71188 / 105340 / 103840 / 11456）；前台 foobar2000；
  `skipped_total=136` 不变；doctor 仍 `warn heavy-pending`、`#6 ↻no`。
### 17.11 23:15 CST：`人物` 单次 p95 63.5 ms，吞吐与内存维持平台期

- heavy：23:03 photo 1,777 / video 1,039 → 23:15 photo **1,824** / video **1,065**（+47 / +26，11.8 min，**6.2 项/min**）。
- `content_docs` 125,633 → **126,257**（11.8 min +624 ≈ 52.9 docs/min）；
  `object_docs=15,524`（未变）；`generations object=10,293 / content=10,279`。
- 剩余量：photo 已完成 ≈2,363（剩 ≈6,922）、video ≈1,385（剩 ≈4,538）⇒ **剩余 ≈11,460 项**；
  按 6.2 项/min ⇒ **≈1,848 min ≈ 30.8 h**。
- Private（23:15:02）：indexd **1,877.7 MB**、llama-server **1,300.7 MB**、GUI 197.8、queryd 105.9、searchd 2.2
  ⇒ 总 **≈3,484.3 MB**，平台期第 7 次确认；indexd Working Set 697.6 MB、llama-server WS 905.5 MB。
- 查询探针 23:11:30（10 轮，generation 10,271–10,272）：
  `电影` p50 25.1 / p95 **26.4** ms / hits 20；
  `人物` p50 28.8 / p95 **63.5** ms / hits 20（**本轮最高 p95**）；
  `电影 风景` p50 16.2 / p95 **17.8** ms / hits 6。
  ⇒ 三词条里只有 `人物` 出现单次 63.5 ms，另两条反而低于 23:01；
    结合 17.10 的提交频率，判断仍为「提交/GC 与查询竞争」的间歇抖动，暂不做代码改动，继续积累样本。
- 窗口 `visible=False` / `main_alive=True`；前台 foobar2000；五个 PID 未变；`skipped_total=136`、`#6 ↻no` 不变。
- 磁盘余量（本轮新增观测，索引写在 D 盘 staging）：C 24.1 GB、D **36.8 GB**、Z 1,991.7 GB；
  D 盘余量足够本次 E2E，但若索引规模继续扩大需要监控（暂不清理）。
### 17.12 23:26 CST：抖动根因链已定位（单条 op → 每次 commit → 微型段 → 频繁同步合并）

- heavy：23:15 photo 1,824 / video 1,065 → 23:26 photo **1,861** / video **1,090**（+37 / +25，10.8 min，**5.7 项/min**）。
- `content_docs` 126,257 → **126,800**（10.8 min +543 ≈ 50.3 docs/min）；`object_docs=15,524`；`generations 10,353 / 10,339`。
- 剩余量：photo 已完成 ≈2,400（剩 ≈6,885）、video ≈1,410（剩 ≈4,513）⇒ **剩余 ≈11,398 项**；
  按 5.7 项/min ⇒ **≈2,000 min ≈ 33.3 h**。
- Private：indexd **1,875.0 MB**、llama-server **1,297.9 MB**、GUI 197.8、queryd 106.9、searchd 2.2
  ⇒ 总 **≈3,479.8 MB**，平台期第 8 次确认（llama-server 已回到 22:19 水平）。
- 查询探针 23:21:31（10 轮，generation 10,329）：`电影` p50 31.3 / p95 **41.7** ms；
  `人物` p50 29.8 / p95 **39.5** ms；`电影 风景` p50 22.6 / p95 **32.4** ms（hits 20/20/6）。
  ⇒ 三条同时抬升到 32–42 ms，与 23:11 的单条 63.5 ms 不同，更像整体负载抬升而非单点抖动。
- **只读代码定位（未修改）**：抖动链路是可解释的，不是随机现象。
  1. `crates/ps-search/src/tantivy_backend.rs:1949-1978`：`apply_batch` 对**每个批次无条件 `writer.commit()`**（1964 行）。
  2. `crates/ps-engine/src/lib.rs:9774-9789`：`apply_chunked` 只按 `MAX_BATCH_OPS` 切大块，**不合并小批次**；
     引擎内存在单条提交调用（如 `lib.rs:6998` 的 `apply_chunked(..., &[object_op], ...)`）。
  3. 结果：单条 op → 一次 commit → 一个 1 文档级小段；`NoMergePolicy`（`tantivy_backend.rs:266-273`）
     让自动合并关闭，改由有界的**同步**合并收口，于是出现每分钟 3–10 次、`max_doc` 4–87 的小段合并。
  4. 每次 commit / merge 都触发 `save metas` + `Running garbage collection`，与查询 p95 上跳同窗。
- 结论：这是**设计取舍的代价**（逐 op commit 换来最细的崩溃恢复粒度），
  优化方向见 KI-2026-11-01-15；必须先定恢复语义再动提交策略，不能只追吞吐。
- 窗口 `visible=False` / `main_alive=True`；前台 Edge；五个 PID 未变；`skipped_total=136`、`#6 ↻no` 不变。
### 17.13 23:37 CST：indexd Private 上抬 36.8 MB，索引目录 461.6 MB / 21,853 文件

- heavy：23:26 photo 1,861 / video 1,090 → 23:37 photo **1,908** / video **1,114**（+47 / +24，11.0 min，**6.5 项/min**）。
- `content_docs` 126,800 → **127,358**（11.0 min +558 ≈ 50.7 docs/min）；`object_docs=15,524`；`generations 10,425 / 10,411`。
- 剩余量：photo 已完成 ≈2,447（剩 ≈6,838）、video ≈1,434（剩 ≈4,489）⇒ **剩余 ≈11,327 项**；
  按 6.5 项/min ⇒ **≈1,743 min ≈ 29.1 h**（区间继续为 29–33 h）。
- Private：indexd **1,911.8 MB**（较 23:26 的 1,875.0 **+36.8**）、llama-server **1,300.7 MB**、GUI 197.8、
  queryd 108.8、searchd 2.2 ⇒ 总 **≈3,521.3 MB**。
  同刻 indexd Working Set 只有 **617.2 MB**（23:26 为 664.1 MB）⇒ Private 升、WS 降，
  说明新增的是「已分配但未触碰」的堆页面，暂按**观察**处理，不判定为泄漏；
  若后续连续 3 次采样单向增长再升级为问题。
- 查询探针 23:31:33（10 轮，generation 10,390）：`电影` p50 24.2 / p95 **28.5** ms；
  `人物` p50 25.7 / p95 **40.7** ms；`电影 风景` p50 16.2 / p95 **19.5** ms（hits 20/20/6）
  ⇒ 较 23:21 的 32–42 ms 整体回落，进一步支持「抖动跟随提交/合并节奏」的判断。
- 索引目录（只读统计，`_tmp/staging/OmniRepere/Release/data` 递归）：
  **483,989,413 字节 ≈ 461.6 MB，21,853 个文件**。
  按 127,358 个 content docs 计算约 **3.8 KB/文档**（含 tantivy 段、store、向量与 SQLite），
  体积本身正常，但**文件数 21,853** 明显高于文档数级别，需下次采样按子目录拆分（段文件 vs store vs 向量）。
- 稳定性：近 3 小时 `%LOCALAPPDATA%\CrashDumps` 新 dump **0 个**，
  Application 日志 Level 1–2 事件 **0 条** ⇒ 再次确认 21:20 的「崩溃」是窗口隐藏而非进程异常。
- 窗口 `visible=False` / `main_alive=True`；前台微信；五个 PID 未变；`skipped_total=136`、`#6 ↻no` 不变。
### 17.14 23:45 CST：`电影` p95 66.4 ms（当前最高），indexd Private 回落、非泄漏

- heavy：23:37 photo 1,908 / video 1,114 → 23:45 photo **1,948** / video **1,130**（+40 / +16，8.8 min，**6.4 项/min**）。
- `content_docs` 127,358 → **127,846**（8.8 min +488 ≈ 55.5 docs/min）；`object_docs=15,524`；`generations 10,481 / 10,467`。
- 剩余量：photo 已完成 ≈2,487（剩 ≈6,798）、video ≈1,450（剩 ≈4,473）⇒ **剩余 ≈11,271 项**；
  按 6.4 项/min ⇒ **≈1,761 min ≈ 29.4 h**。
- Private：indexd **1,879.4 MB**（23:37 的 1,911.8 → **回落 32.4**）、llama-server **1,297.9 MB**、GUI 197.8、
  queryd 109.8、searchd 2.2 ⇒ 总 **≈3,487.1 MB**。
  ⇒ 17.13 记录的 +36.8 MB 已被释放，确认是**临时分配而非泄漏**；本轮不再升级为问题。
- 查询探针 23:41:34（10 轮，generation 10,458）：
  `电影` p50 30.7 / p95 **66.4 ms**（**当前最高**）；`人物` p50 37.7 / p95 **45.2 ms**；
  `电影 风景` p50 20.3 / p95 **31.3 ms**。
  ⇒ 三条同时抬升且 `电影` 破 60 ms，与 23:21 的 32–42 ms、23:31 的 19–41 ms 形成明显波动带；
    仍 <100 ms，但已接近「用户可感知卡顿」的边界，需要与提交/合并窗口逐条对齐。
- 段普查（只读读取 `meta.json`，同时用于解释抖动）：
  `content-index` **21 个活段**，`max_doc` = 1,1,1,1,1,2,2,10,13,16,28,98,220,252,339,1010,4181,5417,17925,18098,80055（合计 127,671）；
  `object-index` **9 个活段**，`max_doc` = 17,17,17,18,67,70,275,276,15522（合计 16,279）。
  ⇒ **7 个段只有 1–2 篇文档**、另有 4 段 <30 篇；段总数不算失控，但微小段长期存活，
    每次查询都要跨 21 个段迭代 posting，与「1 条 op 一次 commit」互相印证（KI-2026-11-01-15）。
- 索引目录拆分（23:37 统计）：`content-index` 229.7 MB/145 文件、`previews` 98.2 MB/**12,297 文件**、
  `object-index` 49.0 MB/91、`textstore` 23.4 MB/**8,039 文件**、`engine-state` 24.0 MB/1、
  `vectors.bin` 20.4 MB、`image-vectors.bin` 12.5 MB、`timeline` 0.4 MB/1,351、`dup-plane` 1.6 MB、`logs` 1.9 MB。
  ⇒ 文件数主要来自 **previews（12,297）与 textstore（8,039）**，不是 tantivy 段；
    对 Windows 小文件 I/O 与备份/杀软扫描是主要成本来源（只记录，未清理）。
- 窗口 `visible=False` / `main_alive=True`；前台 `kurisu-nv-home`；五个 PID 未变；`skipped_total=136`、`#6 ↻no` 不变。
#### 17.14.1 提交窗口与 66.4 ms 精确对齐（23:47 CST 补充）

- 查询探针 23:41:34 共 10 轮、wall 466 ms，覆盖 23:41:34.0–23:41:34.5。
- 同一时间窗日志：`15:41:34.886421Z save metas` + `15:41:34.889023Z Running garbage collection`，
  紧接着 `15:41:34.994479Z save metas` + `15:41:34.997442Z Running garbage collection`；
  同秒还有 `light.identity`（34.834Z）、`light.build_docs`（34.799Z）、`heavy.photo`（35.011Z）在跑。
- 因此 `电影` 的 p95 = 66.4 ms **不是随机噪声，而是查询与提交/GC 时间重合**；
  这也解释了为何同一轮里 `电影 风景` 只有 31.3 ms（它的轮次未落在提交窗口内）。
- 结论：抖动可复现、可定位；优化顺序应是「先降低提交频率/合并 churn」，而不是调查询代码。

### 17.15 23:55 CST：推进 5.7 项/min，查询回落；23:59Z 同一视频对象再次出现 8 帧序列

- heavy：23:45 photo 1,948 / video 1,130 → 23:55:11 photo **1,980** / video **1,154**（+32 / +24，9.83 min，**5.7 项/min**）。
- `content_docs` 127,846 → **128,407**（9.83 min +561 ≈ **57.1 docs/min**）；`object_docs=15,524`；
  `generations object=10,536 / content=10,522`；`pending=0`、`heavy=4,097`（仍是饱和哨兵）。
- 剩余量（沿用 §17.14 的 11,271 项口径，减去本轮 56 项）：**≈11,215 项**；
  按 5.7 项/min ⇒ **≈1,968 min ≈ 32.8 h**（区间仍在 29–33 h）。
- Private（23:55:22）：indexd **1,879.9 MB**、llama-server **1,302.6 MB**、GUI 197.8、
  queryd 110.4、searchd 2.2 ⇒ 总 **≈3,492.9 MB**；indexd Working Set 610.7 MB、llama-server WS 906.5 MB。
  较 23:45 总 +5.8 MB，仍属平台期抖动，无单向增长。
- 查询探针 23:51:36（10 轮，generation 10,514）：
  `风景` p50 28.2 / p95 **38.0** ms；`电影` p50 29.0 / p95 **32.8** ms；
  `人物` p50 24.2 / p95 **31.7** ms；`电影 风景` p50 20.1 / p95 **22.2** ms（hits 20/20/20/6）。
  ⇒ 从 23:41 的 66.4 ms 高点回落，三条主查询全部在 32–38 ms 内。
- **KI-06 第四次独立复现（只读日志）**：2026-11-01T07:59:47.788Z–07:59:59.942Z，
  `object_id=4191978001519987192 root_id=0` 在可见窗口内至少出现 **7 次** `lane.photo_pipeline` + `lane.vlm`；
  VLM 单次 1.511–1.846 s，7 次合计 **11.26 s / 12.15 s ≈ 92.6%**，`lane.picodet` 7 次约 0.10–0.15 s。
  该对象仍是同一 id 的连续关键帧序列，**不是 heavy 队列重复入队**，与 KI-06 的既有结论一致。
- **KI-2026-11-01-15 再次对齐**：07:59:54.738Z 与 07:59:54.820Z 连续两次 `Starting merge`，
  `max_doc` 均为 **4**；07:59:54.790–54.876Z 内出现 **4 次 `save metas`**；
  随后 `lexical segment governance merged object_segments=10 object_merges=1 content_segments=22 content_merges=1`。
  ⇒ 微型段 → 同步合并 → 多次 GC 的链路在 23:59 再次出现，仍记录、不改代码。
- 窗口 `visible=False` / `main_alive=True`；前台微信；GUI CPU 累计 205.7 s；五个 PID 未变；
  `skipped_total=136`、`#6 ↻no` 不变。
### 17.16 00:12 CST：吞吐 5.5 项/min，查询 38–46 ms；本轮抖动与 VLM 关键帧窗口重叠

- heavy：23:55:11 photo 1,980 / video 1,154 → 00:12:32 photo **2,042** / video **1,188**
  （+62 / +34，17.35 min，**5.5 项/min**）。
- `content_docs` 128,407 → **129,299**（17.4 min +892 ≈ **51.2 docs/min**）；`object_docs=15,524`；
  `generations object=10,631 / content=10,617`（各 +95）；`pending=0`、`heavy=4,097`。
- 剩余量（沿用 §17.15 的 11,215 项口径，减去本轮 96 项）：**≈11,119 项**；
  按 5.5 项/min ⇒ **≈2,011 min ≈ 33.5 h**。
- Private（00:12:44）：indexd **1,880.7 MB**、llama-server **1,298.1 MB**、GUI 197.8、
  queryd 111.2、searchd 2.2 ⇒ 总 **≈3,490.0 MB**；indexd WS 699.0 MB、llama-server WS 902.5 MB。
  较 23:55 总 −2.9 MB，仍属平台期。
- 查询探针：00:01:37（generation 10,570）`风景` p95 31.3 / `电影` 37.4 / `人物` **46.4** /
  `电影 风景` 26.4 ms；00:11:39（generation 10,627）`风景` **45.7** / `电影` 38.0 / `人物` 39.1 /
  `电影 风景` 31.3 ms（hits 20/20/20/6）。
- **与日志对齐**：`16:11:37–16:11:41Z` 没有 `save metas` / `Starting merge`；
  但 `object_id=7873294289259223462 root_id=0` 的 `lane.vlm` 在 16:11:38.323Z、16:11:40.133Z
  各完成一次（单次 1.55–1.69 s），查询探针 00:11:39 的 429–466 ms wall 正好落在该连续关键帧处理中。
  ⇒ 本轮 p95 上跳不是提交/GC 窗口，而是 **VLM 关键帧与查询并发**；KI-15 只能解释一部分抖动。
- CPU 10 秒探针（00:13:33–00:13:43）：llama-server **1.42 核**、indexd **0.86 核**；
  GUI / queryd / searchd 均 **0.00 核**（空闲采样）。合计约 **2.28 核**，未出现满载。
- 窗口 `visible=False` / `main_alive=True`；前台 PotPlayer；五个 PID 未变；
  `skipped_total=136`、`#6 ↻no` 不变。
### 17.17 00:23 CST：吞吐 4.9–5.8 项/min；indexd 私有内存 +117 MB 三分钟内回落；`电影` 51.3 ms 与 VLM 关键帧重叠

- heavy：00:12:32 photo 2,042 / video 1,188 → 00:23:13 photo **2,078** / video **1,210**
  （+36 / +22，10.68 min，**5.4 项/min**；分段 00:12:32→00:19:13 为 **5.8/min**，00:19:13→00:23:13 为 **4.9/min**）。
- `content_docs` 129,299 → **129,832**（8.0 min +533 ≈ **66.6 docs/min**）；
  `generations object=10,677 / content=10,663`（各 +46）；`object_docs=15,524`；`pending=0`、`heavy=4,097`。
- doctor（00:20:30）：`warn heavy-pending`、`paused=false`；
  `#6 ↻no 🤖up files=15,522 expected=15,658 skipped=136 denied=0 hashes=18,514c/0r offline=no`；uptime 167,991,341 ms。
- 剩余量：沿用 §17.16 的 11,119 项口径，减去本轮 58 项 ⇒ **≈11,061 项**；
  按 5.4 项/min ⇒ **≈2,048 min ≈ 34.1 h**。
- Private（00:19:13）：indexd **1,997.5 MB**（较 00:12:44 的 1,880.7 高 **+116.8 MB**）、
  llama-server 1,300.7、GUI 197.8、queryd 111.2、searchd 2.2 ⇒ 总 **≈3,609.4 MB**；
  但 00:22:12 indexd **1,881.0 MB**、00:22:56 **1,883.9 MB** ⇒ 该 +117 MB 在 ≤3 min 内释放，
  属批次临时分配，**不是单向泄漏**。已新增 `_tmp/e2e-measure/resources.csv` 连续采样
  （`resource_loop.ps1`，PID 48268，每 60 s 一行，CPU 用 5 s 差分；只读 `Get-Process`）。
- CPU（00:22:56）：indexd **0.67 核**、llama-server **0.97 核**；GUI / queryd / searchd 均 0.00 ⇒ ≈**1.64 核**。
- 查询探针 00:21:40（generation 10,679）：`风景` p50 28.4 / p95 **34.0** ms；`电影` p50 31.4 / p95 **51.3** ms；
  `人物` 33.5 / **36.7** ms；`电影 风景` 17.5 / **20.1** ms（hits 20/20/20/6）。
- **抖动对齐**：`16:21:36–16:21:41Z` 内没有 `save metas`、没有 `Starting merge`；
  但同一 `object_id=7943475464053652964 root_id=0` 的 `lane.vlm` 在 **16:21:37.529Z（2.765 s）**
  与 **16:21:40.387Z（2.709 s）** 连续完成，`lane.picodet` 同期 0.125–0.129 s。
  查询 wall 439 ms 覆盖 00:21:40.0–40.44，正好落在第二次 VLM 完成点
  ⇒ 与 §17.16 同因：**VLM 关键帧与查询并发**，不是提交窗口。
- **KI-15 再次出现**：16:23:14.275–14.606Z 连续三次 `Starting merge`（6 段→1、4 段→1、4 段→1），
  14.328–14.579Z 至少 6 次 `save metas`；随后 `lexical segment governance ... content_segments=18 content_merges=3 object_segments=10 object_merges=0`。
- 窗口 `visible=False` / `main_alive=True`；前台 Total Commander；GUI CPU 累计 206.2 s；
  五个 PID 未变；`skipped_total=136`、`#6 ↻no` 不变。
- 已知问题状态（只记录，不改代码）：KI-12（大体积视频不参与内容级去重，与“两个同名视频未归并”直接相关）、
  KI-14（结果右键菜单锚点可能偏离鼠标所指物理行）、KI-06（视频 8 关键帧逐帧跑 photo_pipeline）。
### 17.18 00:32 CST：吞吐 4.8 项/min；`风景` p95 56.5 ms 落在 VLM 推理中段；剩余量口径出现矛盾

- heavy：00:23:13 photo 2,078 / video 1,210 → 00:32:14 photo **2,107** / video **1,224**
  （+29 / +14，9.02 min，**4.8 项/min**）。
- `content_docs` 129,832 → **130,374**（约 11 min +542 ≈ **49 docs/min**）；
  `generations object=10,726 / content=10,712`；`object_docs=15,524`；`pending=0`、`heavy=4,097`；
  doctor 仍为 `warn heavy-pending`，`#6 ↻no`、`skipped_total=136` 不变。
- **测量口径异常（新增，非产品缺陷）**：§17.14–§17.16 使用的「21:59 full distinct 基线 photo 2,095 / video 1,242」
  已被突破——本轮 `photo_total=2,107` 已超过 2,095。说明该基线**不是可耗尽的总量上限**，
  因此此前推导的「剩余 ≈11,061 项 / ETA ≈34 h」**不可作为可信结论**，只能作为同一口径下的粗略参考。
  正确做法是读取引擎内部的两类计数（heavy 分类总数 vs 已处理数），而当前 doctor 只暴露饱和哨兵 `heavy=4097`。
  该问题与「设置页进度恒显 100%」同属**进度/总量口径缺失**，一并记录，等待统一修复。
- Private（00:32:10，连续第 3 次采样）：indexd **1,881.0 MB**（1,879.6 → 1,881.0）、
  llama-server **1,297.9 MB**、GUI 197.8、queryd 111.3、searchd 2.2 ⇒ 总 **≈3,491.4 MB**；
  indexd WS 668.5 MB、llama-server WS 861.0 MB。**无连续单向增长**，00:19 的 +117 MB 已确认释放。
- CPU（00:32:10 采样）：indexd **0.11 核**、llama-server **2.69 核**、其余 0.00。
  llama-server 由 00:31:08 的 1.76 核升至 2.69 核，对应 VLM 正在解码。
- 查询探针 00:31:42（generation 10,728）：`风景` p50 31.0 / p95 **56.5** ms（本轮最高，仅次于 23:41 的 66.4）；
  `电影` 31.1 / **35.6**；`人物` 27.9 / **39.8**；`电影 风景` 20.2 / **31.9** ms（hits 20/20/20/6）。
- **抖动对齐**：`16:31:40–16:31:44Z` 无 `save metas` / `Starting merge`；
  同一 `object_id=8002824382525391073 root_id=0` 的 `lane.vlm` 在 16:31:40.442Z（2.228 s）与
  16:31:42.894Z（2.312 s）完成，`lane.picodet` 0.121 / 0.183 s。
  查询 wall 491 ms 覆盖 00:31:42.0–42.49，正处在第二次 VLM 调用的**推理中段**
  （该调用约 16:31:40.58 开始、42.894 结束）。⇒ 第三次独立确认：**VLM 并发是查询抖动主因之一**。
- 窗口 `visible=False` / `main_alive=True`；前台 PotPlayer（X-Files S01E07）；GUI CPU 累计 206.3 s；
  五个 PID 未变。
### 17.19 00:42 CST：吞吐 5.0 项/min；p95 与 VLM 核数呈正相关（1.4 核→31–46 ms，3.7 核→58 ms）

- heavy：00:32:14 photo 2,107 / video 1,224 → 00:39:35 photo **2,130** / video **1,238**
  （+23 / +14，7.35 min，**5.0 项/min**）。
- `content_docs` 130,374 → **130,669**（约 8 min +295 ≈ **36.9 docs/min**，较前两轮 49–67 明显放缓）；
  `generations object=10,769 / content=10,755`；`object_docs=15,524`；`pending=0`、`heavy=4,097`；
  `files=15,522 expected=15,658 skipped=136 hashes=18,574c/0r`；`#6 ↻no`。
- Private（00:41:26）：indexd **1,877.8 MB**（WS 仅 586.2 MB，已被系统修剪）、llama-server **1,297.3 MB**、
  GUI 197.8、queryd 111.4、searchd 2.2 ⇒ 总 **≈3,488.7 MB**。六个采样器进程均存活
  （67512 / 101636 / 101772 / 22056 / 77808 / 48268）。
- CPU：llama-server **3.62 核（00:39:21）→ 3.73 核（00:41:26）**，indexd 0.08–0.10 核，其余 0.00。
  这是本轮观察到的最高持续推理占用（早前 00:13 为 1.42 核、00:32 为 2.69 核）。
- 查询探针 00:41:43（generation 10,776/10,777）：`风景` p50 32.6 / p95 **58.0** ms；
  `电影` 34.2 / **46.7**；`人物` 34.3 / **45.0**；`电影 风景` 22.4 / **30.2** ms（hits 20/20/20/6）。
- **抖动对齐**：16:41:41.057Z 与 41.196Z 两次 `save metas` + GC（早于查询窗口约 2 s）；
  同一对象 `8073626164960186775` 的 `lane.ocr` 完成于 42.659Z、`lane.picodet` 42.784Z、
  `lane.vlm` 完成于 **45.312Z（2.528 s）**⇒ 查询窗口 00:41:43.0–43.54 **完全落在 VLM 解码中段**。
- **相关性汇总（同一测量口径，四次连续采样）**：

  | 采样 CST | llama-server 核数 | 最高 p95 | VLM 与查询是否并发 |
  | --- | --- | --- | --- |
  | 00:13 | 1.42 | 46.4 ms（00:11 轮） | 是（完成点相邻） |
  | 00:22 | 0.97 | 51.3 ms | 是（完成点重叠） |
  | 00:32 | 2.69 | 56.5 ms | 是（推理中段） |
  | 00:41 | 3.73 | 58.0 ms | 是（推理中段） |

  ⇒ 在 `skipped=136`、`pending=0`、同一 generation 前提下，**查询 p95 随 VLM 解码核数单调上升**，
  提交/GC 只能解释个别尖峰（如 23:41 的 66.4 ms）。这为 KI-06（视频关键帧逐帧 VLM）提供了量化依据，
  但本轮仍只记录、不修改 production code。
- 窗口 `visible=False` / `main_alive=True`；五个 PID 未变；GUI CPU 累计 206.5 s。
### 17.20 00:52 CST：吞吐 4.9 项/min；**修正 §17.19 假设**——3.85 核 VLM 下 p95 仍为 35 ms

- heavy：00:39:35 photo 2,130 / video 1,238 → 00:50:16 photo **2,162** / video **1,258**
  （+32 / +20，10.68 min，**4.9 项/min**）。
- `content_docs` 130,669 → **131,163**（约 10.4 min +494 ≈ **47.5 docs/min**）；
  `generations object=10,822 / content=10,808`；`pending=0`、`heavy=4,097`；
  `hashes=18,607c/0r`；`#6 ↻no`、`skipped_total=136`。
- Private（00:49:41）：indexd **1,881.8 MB**、llama-server **1,299.9 MB**、GUI 197.8、queryd 111.5、searchd 2.2
  ⇒ 总 **≈3,493.2 MB**。indexd 连续 7 次采样落在 1,877.8–1,884.2 MB 区间，**平台期确认**。
- CPU：llama-server **3.75 核（00:49:41）→ 2.43 核（00:50:42）→ 3.85 核（00:51:44）**；indexd 0.08–0.59 核。
- 查询探针 00:51:45（generation 10,830）：`风景` p50 27.4 / p95 **35.2** ms；`电影` 27.7 / **33.7**；
  `人物` 29.0 / **31.0**；`电影 风景` 19.1 / **21.8** ms（hits 20/20/20/6）。
  这是本会话至今**最低**的一轮 p95。
- **修正结论（重要）**：00:51:44 采样 llama-server **3.85 核**、同一时刻仍在跑连续 VLM（见下），
  但 p95 仅 35.2 ms。因此 §17.19 提出的「p95 随 VLM 核数单调上升」**不成立**，予以撤回；
  VLM 并发只是候选因素之一，不能单独解释抖动。
- **KI-06 又一次直接可见**：`object_id=8126949080059177018 root_id=0` 在 16:51:40.041Z、42.767Z、
  45.446Z、48.509Z 连续 **4 次** `lane.vlm`（2.645 / 2.573 / 2.522 / 2.887 s），
  每次后接 `lane.picodet` 0.135–0.155 s；这是同一视频的连续关键帧序列，8.47 s 内几乎全部花在 VLM。
  查询窗口 00:51:45.0–45.41 与第 3 次 VLM 的结束点（45.446Z）相邻，但仅 35 ms 完成。
- **测量方法缺陷（记录）**：`query_probe_loop.ps1` 只记录 10 轮聚合 p50/p95，不记录每轮起止时间，
  无法把单个慢轮与日志事件做毫秒级对齐。这是当前抖动归因不确定的根本原因；
  后续要么在探针中加入每轮时间戳，要么使用引擎内置 latency 直方图（需改 code，暂不做）。
- 窗口 `visible=False` / `main_alive=True`；前台 Edge（“古董DV推荐 和另外 66 个页面”）；GUI CPU 累计 206.7 s；
  五个 PID 未变。
### 17.21 01:01 CST：吞吐 5.4 项/min；查明 `heavy_total` 是“任务执行次数”而非文件数，剩余量口径正式作废

- heavy：00:50:16 photo 2,162 / video 1,258 → 01:00:36 photo **2,200** / video **1,276**
  （+38 / +18，10.33 min，**5.4 项/min**）。
- `content_docs` 131,163 → **131,676**（10.33 min +513 ≈ **49.6 docs/min**）；
  `generations object=10,878 / content=10,864`；`hashes=18,645c/0r`；`pending=0`、`heavy=4,097`；`#6 ↻no`。
- Private（00:59:57）：indexd **1,883.8 MB**（WS 反弹至 677.0 MB）、llama-server **1,297.9 MB**、
  GUI 197.8、queryd 112.4、searchd 2.2 ⇒ 总 **≈3,494.1 MB**；llama-server CPU **3.71 核**（连续 20 min 维持 2.4–3.9 核）。
- 查询探针 01:01:47（generation 10,885）：`风景` p50 31.3 / p95 **33.8** ms；`电影` 35.1 / **40.0**；
  `人物` 33.5 / **46.1**；`电影 风景` 20.4 / **23.0** ms（hits 20/20/20/6）。仍全部低于 50 ms。
- **口径查清（采样器缺陷，非产品缺陷）**：阅读 `_tmp/scripts/heavy_counter.ps1` 后确认，
  `photo_total` / `video_total` 是日志行 `phase="heavy.photo"` / `phase="heavy.video"` 的**出现次数**，
  即“任务执行次数”（同一视频的每个关键帧都会各计一次），**不是去重后的文件数**。
  因此：
  1. photo 2,200 > full distinct 基线 2,095、video 1,276 > 1,242 是**正常现象**，不是索引异常；
  2. §17.14–§17.18 中「剩余 11,061 项 / ETA 34 h」的减法**在算术上无效，正式作废**；
  3. 该 CSV 只能作为「吞吐速率」代理（5.4 项/min 指 heavy 阶段执行次数/分钟），不能当作完成度。
  4. `window_start_utc` 列固定为 `2026-11-01T07:27:51Z`，因为 `NoteWindowStart` 只在 state 首次创建时赋值一次；
     该列**无参考价值**，后续报告一律忽略。
- 由此也解释了 §17.18 记录的「进度口径」问题：**产品侧 doctor 只暴露饱和哨兵 `heavy=4097`，
  采样侧只统计执行次数，两侧都没有“去重后剩余待分析文件数”**。这是当前无法给出可信 ETA 的根因，
  需在统一修复时同时补：引擎内 heavy 分类总数、已完成数、剩余数、以及分阶段进度。
- 窗口 `visible=False` / `main_alive=True`；五个 PID 未变；GUI CPU 累计 207.1 s。
### §17.22 01:06 CST — 批次临时分配再现，heavy 执行速率稳定

- heavy 累计（01:06:17）：photo **2,224** / video **1,287**（+24 / +11，约 5.5 项/min，与前 30 min 一致）。
- doctor（01:06:31）：`content_docs=131,977`（+301，约 44 docs/min）；`object_docs=15,524`；
  `pending=0`；`heavy=4097`（仍是饱和哨兵，`warn heavy-pending` 持续）；`#6 ↻no 🤖up`；
  `files=15,522 expected=15,658 skipped=136 denied=0`；`hashes=18,672c/0r`；`generations object=10,916 content=10,902`。
- **indexd 私有内存出现批次临时分配再现**：`resources.csv` 01:06:07 读到 **1,981.1 MB**，
  但直接 `Get-Process` 于 01:06:31 读到 **1,890.9 MB**，24 s 内回落约 90 MB。
  这是本会话第二次观察到该模式（第一次为 00:23 的 1,997.5 → 1,881.0），进一步确认
  「>1,950 MB 单点读数 = 批次临时分配，非泄漏」，判断依据仍是「是否为单点尖峰 + 随后回落」。
- Private 合计（01:06:31）：indexd 1,890.9 + llama-server 1,300.9 + GUI 197.8 + queryd 111.7 + searchd 2.2
  ⇒ **≈3,503.5 MB**，仍在 3,488–3,506 MB 区间内。
- llama-server CPU **2.11 核**（上一轮 3.71），配合 §17.20 的 3.85 核 / p95 35.2 ms，
  进一步否定「p95 与 VLM 核数强相关」的假设；核数波动更像是关键帧批次边界造成的占空比变化。
- 查询探针下一轮为 01:11:47，本轮无新数据；窗口仍 `visible=False` / `main_alive=True`；
  GUI CPU 累计 207.2 s（+0.1 s / 5 min，空闲基线）。
- 六个采样脚本 PID 未变（67512 / 101636 / 101772 / 22056 / 77808 / 48268），五个业务 PID 未变。
### §17.23 01:13 CST — indexd 回落确认，查询全项低于 40 ms

- heavy 累计（01:12:57）：photo **2,251** / video **1,298**（+27 / +11）；速率约 5.3 项/min，未见衰减。
- doctor（01:13:09）：`content_docs=132,296`（+319 / 6.5 min ≈ 49 docs/min）；`object_docs=15,524`；
  `pending=0`；`heavy=4097`；`generations object=10,950 content=10,936`；`hashes=18,694c/0r`。
- indexd Private **1,881.6 MB**（01:12:16），确认 §17.22 的 1,981.1 MB 为临时尖峰，已完全回落；
  平台期仍为 1,877.8–1,884.2 MB。
- Private 合计 ≈ indexd 1,881.6 + llama 1,296.7 + GUI 197.8 + queryd 111.3 + searchd 2.2 = **3,489.6 MB**。
- 查询探针 01:11:48（generation 10,944）：`风景` 27.5 / **39.8** ms；`电影` 30.7 / **32.8**；
  `人物` 28.5 / **29.9**；`电影 风景` 15.0 / **16.6** ms；hits 20/20/20/6。
  本轮是迄今最整齐的一轮，所有 p95 < 40 ms；与 llama-server 3.79 核（本轮偏高）并存，
  再次说明 VLM 满载并不必然抬高查询延迟。
- 窗口 `visible=False` / `main_alive=True`；GUI CPU 累计 207.2 s（5 min 内 +0.0 s，完全空闲）。
### §17.24 01:21 CST — 日志无新告警，content_docs 突破 132,680

- heavy 累计（01:20:38）：photo **2,271** / video **1,314**；6.8 min 内 +20 / +16，速率约 5.3 项/min。
- doctor（01:21:01）：`content_docs=132,680`（+384 / 7.9 min ≈ 49 docs/min）；`object_docs=15,524`；
  `pending=0`；`heavy=4097`；`generations object=10,989 content=10,975`；`hashes=18,716c/0r`；
  `files=15,522 expected=15,658 skipped=136 denied=0`；`#6 ↻no 🤖up`。
- **日志健康检查（新增项）**：对 `indexd-history.log` 尾部 400 行做 `WARN|ERROR|panic|failed` 扫描，
  **命中 0 条**。这是本会话首次把「日志告警扫描」纳入常规轮询，后续每轮沿用同一口径。
- Private（01:20:29）：indexd **1,883.2 MB**（WS 705.6）、llama-server **1,300.7 MB**（WS 864.1）、
  GUI 197.8、queryd 111.9、searchd 2.2 ⇒ **≈3,495.8 MB**。
- llama-server CPU **3.75 核**，CPU 累计 297,741.0 s；indexd CPU 累计 54,635.4 s（本轮 +113.2 s / 7 min ≈ 0.27 核）。
- 查询探针下一轮 01:21:48，本轮快照早 62 s，未取到新值；窗口仍 `visible=False` / `main_alive=True`；
  GUI CPU 累计 207.3 s。
### §17.25 01:29 CST — 第三次临时尖峰，并与 merge 窗口精确对齐

- heavy 累计（01:28:19）：photo **2,301** / video **1,329**；7.6 min 内 +30 / +15，速率约 5.9 项/min（本轮略高）。
- doctor（01:28:32）：`content_docs=133,022`（+342 / 7.5 min ≈ 46 docs/min）；`object_docs=15,524`；
  `pending=0`；`heavy=4097`；`generations object=11,032 content=11,018`；`hashes=18,745c/0r`；`#6 ↻no 🤖up`。
- **indexd 第三次临时尖峰**：`resources.csv` 01:27:41 读到 Private **1,916.6 MB**、CPU **1.24 核**（本轮最高）；
  75 s 后（01:28:56）直接读数 **1,887.0 MB**（WS 713.8）。尖峰幅度 +33.4 MB，回落幅度 −29.6 MB。
- **首次把尖峰与 merge 窗口精确对齐**：日志在 `17:28:08.385Z–17:28:18.993Z`（= 01:28:08–01:28:19 CST）
  出现连续 5 次 `Starting merge` / `End merge`，随后
  `lexical segment governance merged object_segments=7 object_merges=2 content_segments=21 content_merges=2`。
  即：上一轮 `object_segments=12 object_merges=0 content_segments=24 content_merges=1` →
  `object 12→7`、`content 24→21`。**merge 的 CPU 与内存代价同时被采样器捕获**，这是本会话第一条
  「尖峰 ↔ merge」的直接因果证据（此前 §17.22 只有时间相关性推断）。
- llama-server Private 1,296.9 MB、CPU **0.26 核**（本轮极低）；GUI 197.8；queryd 112.5；searchd 2.2
  ⇒ 总 **≈3,496.0 MB**。
- 查询探针 01:21:50（generation 10,994）：`风景` 30.1 / **33.5**；`电影` 26.6 / **41.8**；
  `人物` 23.7 / **44.1**；`电影 风景` 18.8 / **32.3** ms；hits 20/20/20/6。
- 日志告警扫描：本轮因 `Set-Location` 改变了工作目录导致相对路径解析失败（`Get-Content` 报 path not found），
  改用绝对路径重跑后尾 600 行 `WARN|ERROR|panic|failed` **命中 0 条**。该失败是脚本问题，不影响测量数据；
  后续所有读日志命令一律使用绝对路径。
### §17.26 01:39 CST — 重大口径修正：`heavy` 首次跌破 4097，读数变为“精确去重对象数”

- heavy 累计（01:38:40）：photo **2,333** / video **1,351**（7.9 min 内 +32 / +22，约 6.8 项/min）。
- doctor（01:38:40）首次出现 **`heavy=4081`**（此前自 23:0x 起长期为 4097）。
- **只读代码核实（`crates/ps-engine/src/lib.rs:10555-10576`）**：
  `durable_heavy_pending()` 用 `scan_range(heavy_pending_*, max_items = HEAVY_QUEUE_CAP+1 = 4097)`
  统计满足 `heavy_pending_parse_key` **且** `heavy_pending_decode_path` 的行数。
  ⇒ 当真实行数 ≥ 4097 时读数被截断为 **4097（下界哨兵）**；当真实行数 < 4097 时，
  读数是**精确值**。因此 4081 **不是** 哨兵，而是真实的待办行数。
- 进一步（`state.rs:255`）：`heavy_pending_key(root_id, object_id)` ⇒ key 按 **(root_id, object_id)** 唯一，
  即**同一文件在 backlog 中最多占 1 行**。所以 4081 = **去重后的待分析对象数**（不是执行次数、不是关键帧数）。
  这修正了 §17.21 的结论：当时说「三方都没有去重后剩余量」只对 `heavy=4097` 的饱和期成立；
  一旦跌破 4097，doctor 就能给出精确去重剩余量。
- 由此可得本轮第一次**可信 ETA 区间**：01:28:32（4097，下界）→ 01:38:40（4081）意味着
  10.1 min 内至少减少 16 项 ⇒ 完成速率 ≥ 1.58 对象/min；若以该速率线性外推，
  4081 / 1.58 ≈ **2,583 min ≈ 43.1 h**。该值只是**下限速率**推出的上限估计，必须先测得稳定斜率再引用。
- 上一轮 01:37:57 采样：indexd Private **1,885.9 MB**（CPU 0.87 核）、llama-server **1,299.1 MB**（1.57 核）、
  GUI 197.8、queryd 112.3、searchd 2.2 ⇒ 总 **≈3,497.3 MB**。
- 查询探针 01:31:51（generation 11,048）：`风景` 27.3 / **41.7**；`电影` 32.0 / **36.8**；
  `人物` 28.7 / **46.6**；`电影 风景` 18.5 / **19.0** ms；hits 20/20/20/6。
- `generations object=11,086 content=11,072`；`hashes=18,777c/0r`；`pending=0`；`#6 ↻no 🤖up`；
  日志尾 600 行告警扫描 **0 命中**；磁盘 D: 剩余 **36.8 GB**（新增监控项）。
### §17.27 01:47 CST — 首次两点斜率实测：heavy 6 min 内 −39 项

- 两点同命令采样（`ps.exe config.toml doctor`，只读）：
  - T0 `01:41:04`：`heavy=4067`，`content_docs=133,675`，`object_docs=15,524`，`pending=0`。
  - T1 `01:47:04`：`heavy=4028`，`content_docs=134,023`，`object_docs=15,524`，`pending=0`。
- **heavy 衰减速率 = 39 / 6.0 min = 6.5 对象/min**（此前 01:28:32→01:38:40 只有 ≥1.58/min，
  说明该区间曾有一段停滞或 refill 延迟；两段速率差异需继续采样判定是否为周期性）。
- 若按 6.5/min 线性外推：4,028 / 6.5 ≈ **620 min ≈ 10.3 h**；若按 ≥1.58/min 则 ≈ 43 h。
  两者相差 4 倍，**本会话暂不把任何一个作为承诺 ETA**，只作为区间边界记录，待 ≥3 个稳定采样点。
- content_docs 速率 58 docs/min（348 / 6 min），高于前几轮 46–49 docs/min。
- 该轮同时确认 `pending=0` 恒定、`object_docs=15,524` 恒定 ⇒ 轻量 L0 通道已完成，
  当前 100% 增量都来自 heavy 通道向 content 索引追加。
### §17.28 01:54 CST — 第三点确认斜率稳定在 5–6.5 对象/min

- doctor（01:53:47）：`heavy=3994`；`content_docs=134,267`；`object_docs=15,524`；`pending=0`；
  `generations object=11,173 content=11,159`；`hashes=18,831c/0r`；`#6 ↻no 🤖up`。
- 三点斜率合并：
  | 区间 | 时长 | Δheavy | 速率 |
  |---|---:|---:|---:|
  | 01:41:04 → 01:47:04 | 6.0 min | −39 | 6.5/min |
  | 01:47:04 → 01:53:47 | 6.7 min | −34 | 5.1/min |
  | 01:41:04 → 01:53:47 | 12.7 min | −73 | **5.75/min** |
  ⇒ 斜率稳定在 **5–6.5 对象/min**，01:28 区间 1.58/min 的异常已不再复现。
  按 5.75/min 外推：3,994 / 5.75 ≈ **695 min ≈ 11.6 h**。仍需 ≥30 min 连续数据才能作为正式 ETA。
- heavy 累计执行（01:53:41）：photo **2,389** / video **1,383**。注意二者是**执行次数**，
  而 3,994 是**去重对象数**，两者不可相减（§17.21 口径）；累计执行数已超过 backlog+已完成 的任何朴素组合。
- Private（01:53:22）：indexd **1,883.2 MB**（WS 720.1，CPU **0.09 核**）、llama-server **1,297.0 MB**
  （CPU **3.79 核**，累计 303,580.5 s）、GUI 197.8、queryd 113.0、searchd 2.2 ⇒ **≈3,493.2 MB**。
  本轮是「indexd 几乎空闲 + llama 满载」的典型组合：主进程不再做 CPU 重活，增量压力集中在 VLM。
- 查询探针 01:51:54（generation 11,165）：`风景` 32.3 / **45.1**；`电影` 32.6 / **37.4**；
  `人物` 31.3 / **35.2**；`电影 风景` 19.2 / **22.0** ms；hits 20/20/20/6。全部 < 50 ms。
- GUI CPU 累计 207.9 s（10 min 内 +0.2 s）；窗口仍 `visible=False` / `main_alive=True`。
### §17.29 02:00 CST — 四点合并斜率 5.83/min，外推 ≈11.3 h

- doctor（02:00:26）：`heavy=3954`；`content_docs=134,605`；`object_docs=15,524`；`pending=0`；`index paused=false`。
- 四点序列：01:41:04 = 4067 → 01:47:04 = 4028 → 01:53:47 = 3994 → 02:00:26 = 3954。
  合并 19.4 min 内 −113 ⇒ **5.83 对象/min**；分段速率 6.5 / 5.1 / 6.0，波动仅 ±1.4。
  ⇒ 斜率已具备稳定性，按此速率外推 3,954 / 5.83 ≈ **678 min ≈ 11.3 h**。
  这只是「按当前 VLM 吞吐」的外推，若用户活动或电源策略导致 VLM 让出 CPU，实际会更长。
- heavy 累计执行（02:00:21）：photo **2,416** / video **1,395**（12 min 内 +27 / +12）。
- content_docs 速率 51 docs/min（+338 / 6.65 min），较 §17.28 的 58/min 略降。
- Private（01:59:32）：indexd **1,884.9 MB**（CPU 0.08 核）、llama-server **1,300.7 MB**（**3.91 核**，累计 304,699.7 s）、
  GUI 197.8、queryd 112.6、searchd 2.2 ⇒ **≈3,496.2 MB**。llama 核数再创会话新高（3.91），
  indexd 私有内存仍在 1,877–1,886 平台，无持续增长。
- 日志尾 600 行告警扫描 **0 命中**；查询探针下一轮 02:01:54，本轮快照早 88 s，未取新值。
- GUI CPU 累计 208.0 s（6.6 min 内 +0.1 s）。
### §17.30 02:07 CST — 五点序列，合并斜率 5.67/min，ETA ≈11.5 h

- doctor（02:07:08）：`heavy=3919`；`content_docs=134,932`；`pending=0`；`object_docs=15,524`；
  `generations object=11,248 content=11,234`；`hashes=18,881c/0r`；`#6 ↻no 🤖up`。
- 五点序列：4067 → 4028 → 3994 → 3954 → 3919；26.1 min 内 −148 ⇒ **5.67 对象/min**。
  分段速率 6.5 / 5.1 / 6.0 / 5.2（±0.7 极差）。按 5.67/min：3,919 / 5.67 ≈ **691 min ≈ 11.5 h**。
  ⇒ ETA 在最近 26 min 内四次测量稳定在 **11.3–11.6 h** 区间，可以认为斜率已收敛。
- content_docs 速率 48.8 docs/min（+327 / 6.7 min）。
- Private（02:06:44）：indexd **1,884.6 MB**（CPU 0.55 核）、llama-server **1,298.9 MB**（**2.05 核**）、
  GUI 197.8、queryd 112.7、searchd 2.2 ⇒ **≈3,496.2 MB**。第六次确认平台稳定。
- 查询探针 02:01:56（generation 11,219）：`风景` 32.1 / **37.9**；`电影` 29.7 / **42.8**；
  `人物` 31.5 / **33.9**；`电影 风景` 16.1 / **17.4** ms；hits 20/20/20/6。
- GUI CPU 累计 208.2 s；窗口仍 `visible=False` / `main_alive=True`。
### §17.31 02:15 CST — 第六点 3881，merge 尖峰再现，查询探针中断并已重启

- doctor（02:14:15）：`heavy=3881`；`content_docs=135,273`；`pending=0`；`object_docs=15,524`；
  `generations object=11,286 content=11,272`；`hashes=18,906c/0r`；`#6 ↻no 🤖up`。
- 六点序列：4067 → 4028 → 3994 → 3954 → 3919 → 3881；33.2 min 内 −186 ⇒ **5.60 对象/min**。
  最后一段 7.1 min −38 ⇒ 5.35/min。ETA 稳定在 **≈11.5 h**（3,881 / 5.60 ≈ 693 min）。
- **merge 尖峰第四次捕获**：02:13:50–02:14:00 日志出现 3 组 `Starting merge`
  （`content_merges=3`，`content_segments 16→13`，`object_segments=11→9`）；
  同一时刻 `resources.csv` 02:13:55 读到 indexd Private **1,917.0 MB**（WS 754.4、CPU 0.68 核），
  37 s 后（02:14:32）直接读数回落至 **1,886.7 MB**。与 §17.25 完全同构，
  merge ↔ 30 MB 级内存尖峰的因果关系已有两次独立验证。
- Private 合计（02:13:55）：indexd 1,917.0（尖峰态）+ llama 1,301.0 + GUI 197.8 + queryd 112.7 + searchd 2.2
  ⇒ **≈3,530.7 MB**（尖峰态）；平稳态仍 ≈3,496 MB。
- llama-server CPU **1.94 核**（累计 307,322.1 s）。
- **工具故障（非产品缺陷）**：`query_probe_loop.ps1`（PID 101636）在写入 02:01:57 那一轮后退出，
  导致 **02:11:56 那一轮缺失**。已用同一脚本、同一输出文件 `query-probe-2.csv`
  （`-Iterations 40 -IntervalSeconds 600`）以隐藏窗口重启，新 PID **64540**。数据缺口如实记录，不做插值。
- 重启前的最后一轮有效查询（02:01:56，generation 11,219）：`风景` p95 37.9、`电影` 42.8、
  `人物` 33.9、`电影 风景` 17.4 ms；hits 20/20/20/6。
- GUI CPU 累计 208.4 s；窗口仍 `visible=False` / `main_alive=True`；日志告警扫描 0 命中。
### §17.32 02:17 CST — 探针编码事故与修复（数据完整性记录）

- 第一次重启（PID 64540）产生 **4 行无效数据**：时间戳 `2026-11-02 02:15:15`，查询名写成
  `椋庢櫙` / `鐢靛奖` / `浜虹櫨` / `鐢靛奖 椋庢櫙`，且 `电影 风景` 的 `hits=0`。
  原因：`_tmp/scripts/query_probe_loop.ps1` 是 **UTF-8 无 BOM**，PowerShell 5.1 以 ANSI(GBK) 解析脚本字面量，
  中文查询在传给 `ps.exe benchmark` 前已被破坏。原始实例之所以正常，是因为它启动时脚本带 BOM 或走了不同宿主。
- 处理（不破坏完整性）：
  1. 4 行无效数据**不删除**，移入独立文件 `_tmp/e2e-measure/query-probe-2.invalid-rows.csv`；
     主文件 `query-probe-2.csv` 保持 241 行有效数据。
  2. 新建 `_tmp/scripts/query_probe_loop_utf8bom.ps1`（UTF-8 **带 BOM**，首字节 239,187,191），内容与原脚本一致。
  3. 以隐藏窗口重启，新 PID **99116**，`-Iterations 40 -IntervalSeconds 600`，输出同一 CSV。
- 重启后首批有效数据（02:16:51，generation 11,302）：
  `风景` 28.0 / **31.6**；`电影` 28.3 / **34.3**；`人物` 28.5 / **30.5**；`电影 风景` 18.5 / **28.0** ms；
  **hits 20/20/20/6（恢复正常）** ⇒ 编码修复有效，查询语义与结果集一致。
- 该事故属**测量工具缺陷**，不影响产品与索引进程；已在报告中单独成节，后续分析一律排除 `02:15:15` 那 4 行。
### §17.33 02:25 CST — 七点序列，斜率 5.59/min，ETA ≈11.4 h

- doctor（02:25:05）：`heavy=3821`；`content_docs=135,819`；`pending=0`；`object_docs=15,524`；
  `generations object=11,346 content=11,332`；`hashes=18,944c/0r`；`#6 ↻no 🤖up`。
- 七点序列：4067 → 4028 → 3994 → 3954 → 3919 → 3881 → 3821；**44.0 min 内 −246 ⇒ 5.59 对象/min**。
  七次分段速率最强/最弱为 6.5 / 5.1，波动 ±12%；合并斜率与单段斜率差 < 6%。
  ⇒ ETA 3,821 / 5.59 ≈ **684 min ≈ 11.4 h**，连续三点外推结果落在 11.3–11.6 h。
- content_docs 速率 50.6 docs/min（+546 / 10.8 min）；自 01:41 起累计 +2,144 docs（133,675→135,819）。
- Private（02:24:11）：indexd **1,883.7 MB**（CPU **0.08 核**）、llama-server **1,300.7 MB**
  （CPU **3.99 核**，会话新高，累计 309,160.0 s）、GUI 197.8、queryd 112.5、searchd 2.2 ⇒ **≈3,496.9 MB**。
  「indexd 近零 CPU + llama 近 4 核」持续 30 min 以上，说明当前瓶颈完全在生成式分析，不在索引写入。
- 查询探针 02:16:51 有效数据已记入 §17.32；探针 PID 99116 存活，下一轮 02:26:51。
- 日志告警扫描 0 命中；GUI CPU 累计 208.5 s；窗口 `visible=False` / `main_alive=True`。
### §17.34 02:34 CST — 八点序列，斜率 5.48/min，ETA ≈11.5 h；探针恢复后满 10 轮

- doctor（02:33:50）：`heavy=3778`；`content_docs=136,258`；`pending=0`；`object_docs=15,524`。
- 八点序列：4067 → 4028 → 3994 → 3954 → 3919 → 3881 → 3821 → 3778；
  **52.8 min 内 −289 ⇒ 5.48 对象/min**；最后一段 8.75 min −43 ⇒ 4.9/min。
  ⇒ ETA 3,778 / 5.48 ≈ **689 min ≈ 11.5 h**。八点外推收敛在 11.3–11.6 h。
- heavy 累计执行（02:33:44）：photo **2,527** / video **1,461**；content_docs 50.2 docs/min。
- 查询探针已恢复稳定输出（02:26:52，generation 11,352）：`风景` 32.6 / **42.4**；`电影` 32.7 / **40.1**；
  `人物` 31.8 / **45.3**；`电影 风景` 17.9 / **28.9** ms；hits 20/20/20/6。
  这是修复后第二轮有效数据，两轮（02:16:51 / 02:26:52）分布形状一致，说明探针口径恢复一致。
- Private（02:33:26）：indexd **1,883.3 MB**（CPU 0.11 核）、llama-server **1,300.7 MB**（**3.79 核**，
  累计 310,918.1 s）、GUI 197.8、queryd 113.8、searchd 2.2 ⇒ **≈3,497.8 MB**。
- queryd 私有内存连续小幅抬升：111.3 → 112.5 → 113.8 MB（+2.5 MB / 30 min）。
  幅度小但方向单调，列为**待观察项**（若 24 h 内 >150 MB 则需要审计查询缓存上限）。
- GUI CPU 累计 208.7 s；窗口 `visible=False` / `main_alive=True`。

### §17.35 02:50 CST — 日志守护恢复（缺口 02:21:25→02:29:12）、67.3 ms 首次归因到 merge、heavy 十点放缓至 4.6/min

- 采样器死亡原因已查明：`log_preserve_loop.ps1` PID 67512 是 `-Iterations` 跑满后**自然退出**
  （events.log 末条 `2026-11-02 02:22:25 preserve-loop end`），不是崩溃、不是被业务进程影响。
- 缺口定位：history 末行为 `18:21:24.911319Z`（=02:21:24 CST）；实时 `indexd.log` 已于 02:29:12 轮转，
  02:21:25–02:29:12 这段落在 `indexd.log.1`（1,048,547 B，覆盖 17:34:37→18:29:12Z）。
  ⇒ 数据本身**没有丢失**，只是 history 覆盖延迟 8 分钟。
- 恢复方式：定位已保存末行下一行的字节偏移 = **902,537**，新建 `_tmp/scripts/log_preserve_resume.ps1`
  （纯 ASCII，无需 BOM），以 `seed(indexd.log.1)=902537`、`seed(indexd.log)=0` 启动，
  PID **92420**，02:49:09 生效，一次补齐 **510,891 B**。
  history 从 31,130,697 → **31,641,588 B**；首条补入行 = `18:21:25.060124Z`，与末条已存行不重复、不跳行。
- **67.3 ms 首次拿到因果证据**：02:36:54 的 `电影 p95=67.3 ms` 与日志
  `18:36:54.267724Z Starting merge - [Seg("7768e5e6"), Seg("43b3d991"), Seg("a4b5969b"), Seg("37e2dc06")]`
  **同一秒**；同秒另有两次 `save metas`（18:36:54.307 / 18:36:54.313Z）。
  ⇒ 该尖峰是 tantivy segment merge 的同步代价，不是查询路径回归。
  同期 18:36–18:37 一分钟内出现 30+ 条 `Starting merge` / `save metas`，治理循环约每 10 s 触发一次，
  与 KI-15（`NoMergePolicy` + 同步合并 + 每批 commit）的描述一致。
- 新一轮快照：
  - doctor（02:49:4x）：`heavy=3698`；`content_docs=136,985`；`object_docs=15,524`；`pending=0`；
    `generations object=11,469 / content=11,455`；
    `#6 files=15,522 expected=15,658 skipped=136 denied=0 hashes=19,015c/0r offline=no`。
  - heavy 十点：4067 → 4028 → 3994 → 3954 → 3919 → 3881 → 3821 → 3778 → 3731 → **3698**；
    最后一段 7.2 min −33 ⇒ **4.6/min**，比 5.48/min 明显放缓。
    同期 heavy 累计仍在增长（photo 2,578 / video 1,489），说明是单图耗时波动，不是停摆。
  - 查询探针 02:46:56（generation 11,459）：`风景` 29.3 / **42.2**；`电影` 27.3 / **31.5**；
    `人物` 29.6 / **41.1**；`电影 风景` 19.7 / **22.2** ms；hits 20/20/20/6。
    ⇒ 67.3 ms 是 merge 单次尖峰，下一轮 `电影` 回到 31.5 ms。
  - Private（02:48:51）：indexd **1,884.7 MB**（CPU 0.12 核）、llama-server **1,300.7 MB**（**3.26 核**，
    累计 313,706.5 s）、GUI 197.8、queryd **115.0**（WS 99.0）、searchd 2.2 ⇒ **≈3,500.4 MB**。
  - heavy 累计（02:49:25）：photo **2,578** / video **1,489**。
  - 磁盘 D: 剩余 **36.8 GiB**（39,505,018,880 B，02:49:55），与 02:41 的 36.8 GiB **基本持平**。
    更正：本条最初写作“39.5 GB、回升 2.7 GB”，那是把十进制 GB(10^9) 与 GiB(2^30) 混用造成的误读；
    同一字节数的两种写法分别是 39.50 GB / 36.79 GiB，实际没有回收 2.7 GB。后续磁盘一律记 **GiB + 原始字节数**。
  - GUI CPU 累计 209.0 s；窗口 `visible=False` / `main_alive=True`（未激活、未合成输入）。
  - 本次补入的 3,773 行日志内 **WARN/ERROR = 0**。
- 采样缺口记录：`object_watch.ps1` PID 22056 仍为 DEAD（最后写入 20:26:49）。
  本轮不重启：heavy 序列已由 `doctor` + `heavy_counter` 覆盖，object-watch 只用于对象级去重观察，
  缺失区间（20:26:49 起）在最终报告中作为采样缺口声明，不用推算值填充。
### §17.36 03:08 CST — heavy 十一点/十二点；merge 稳定 4.6 次/min；查询 p95 整体抬到 32–51 ms

- heavy 序列（续 §17.35）：
  3698(02:49) → **3652(02:58:15)** → **3612(03:06:34)**；
  两段斜率分别 5.4/min、**4.8/min**，十二点平均 ≈5.2/min。
  若以 5.2/min 外推：3,612 / 5.2 ≈ **695 min ≈ 11.6 h**（仍是外推，不是承诺）。
- content_docs：136,985 → 137,434 → **137,791**；分段速率 52.8/min、**43.0/min**（有波动）。
- generations：object 11,515 → 11,555；content 11,501 → **11,541**；`object_docs=15,524`、`pending=0` 恒定。
- 扫描状态：`files=15,522 expected=15,658 skipped=136 denied=0`，hashes 19,041c → **19,060c/0r**。
- 查询探针（连续两轮，均比 02:46:56 高）：
  - 02:56:57（gen 11,509）：`风景` 28.3 / **46.6**；`电影` 28.9 / **42.5**；`人物` 33.5 / **45.1**；
    `电影 风景` 21.4 / **36.2** ms；hits 20/20/20/6。
    对应日志 18:56:53.37Z `Starting merge`、18:56:54.13/54.25Z `save metas`。
  - 03:06:59（gen 11,556）：`风景` 32.9 / **51.4**；`电影` 30.2 / **48.2**；`人物` 35.4 / **46.5**；
    `电影 风景` 21.2 / **32.5** ms；hits 20/20/20/6。
    对应日志 19:06:02.23Z、19:06:12.37Z 两次 `Starting merge`。
- **merge 频率量化（新证据）**：18:55–19:08Z 共 14 分钟，每分钟 `Starting merge` 条数 =
  4,6,5,4,6,5,2,5,1,6,5,2,7,3 ⇒ **均值 4.6 次/min**，峰值 7 次/min。
  即治理循环几乎每次扫描都在合并，查询几乎无法避开合并窗口，这是 p95 从 31 ms 抬到 46–51 ms 的直接原因。
  与 KI-15 一致：`NoMergePolicy` 关闭后台合并，改用同步治理合并，代价落在查询/写入线程上。
- Private（02:58:06 / 03:06:19）：indexd 1,884.3 → **1,883.5 MB**（CPU 0.12 → 0.08 核）；
  llama-server 1,298.5 → **1,300.3 MB**（3.82 → **3.78 核**，累计 315,505.1 → 317,119.1 s）；
  GUI 197.8 / 209.1 s；queryd 114.6 → **114.4 MB**（WS 99.0 → 99.4）；searchd 2.2。
  合计 **≈3,497.4 → 3,498.2 MB**，与 §17.35 的 3,500.4 MB 持平，无上涨趋势。
- heavy 累计（03:06:47）：photo **2,623** / video **1,532**（列序为
  `photo_total,video_total,delta_photo,delta_video,photo_per_min,video_per_min`，此前读数按列核对无误）。
- 采样器全部存活：日志守护 92420、查询探针 99116、heavy 101772、resources 48268、window 77808；
  history 31,641,588 → **31,960,217 B**，持续增长，无重复段。
- 磁盘 D: 剩余 **36.8 GiB**（39,497,486,336 B，约 03:06）= 39.50 GB(十进制)，与前一小时持平。
### §17.37 03:20 CST — heavy 3547（5.2/min），p50 首次抬到 33 ms，indexd CPU 出现 0.43 核合并脉冲

- doctor（03:19:10）：`heavy=3547`；`content_docs=138,414`；`object_docs=15,524`；`pending=0`；
  `generations object=11,620 / content=11,606`；hashes **19,107c/0r**。
  heavy：3612 → 3547，12.6 min −65 ⇒ **5.2/min**；content_docs +623 ⇒ **49.4/min**。
- 查询探针 03:17:00（gen 11,606）：`风景` 30.9 / **42.3**；`电影` **33.0** / **54.3**；
  `人物` **34.2** / **38.7**；`电影 风景` 21.7 / **29.5** ms；hits 20/20/20/6。
  **p50 从 27–29 ms 抬到 30–34 ms**，这是本会话第一次 p50 持续上移，说明合并争用已经不只在尾部。
- Private（03:18:39）：indexd **1,887.5 MB**（WS 739.6，**CPU 0.43 核**）、llama-server **1,302.0 MB**
  （WS 866.7，**2.63 核**，累计 319,110.0 s）、GUI 197.8、queryd **116.2**（WS 101.3）、searchd 2.2
  ⇒ **≈3,505.7 MB**。
  indexd 从 0.08 核跳到 **0.43 核**，与 §17.36 记录的 4.6 次/min 合并节奏吻合，属于合并脉冲而非索引写入增长。
- queryd 私有内存继续小幅单调上行：111.3 → 113.8 → 114.4 → **116.2 MB**（2 h 内 +4.9 MB）。
  仍列待观察项，尚未触及需要审计的量级。
- heavy 累计（03:19:08）：photo **2,671** / video **1,548**。
- history 31,960,217 → **32,180,859 B**；尾 600 行 WARN/ERROR = **0**。
- 采样器全部存活，业务进程 5 个均未重启。
### §17.38 03:30 CST — heavy 3497；merge 稳定 5.0 次/min；p50 稳定在 30–34 ms

- doctor（03:28:46）：`heavy=3497`；`content_docs=138,856`；`pending=0`；`object_docs=15,524`；
  `generations object=11,670 / content=11,656`；hashes **19,138c/0r**。
  heavy：3547 → 3497，9.6 min −50 ⇒ **5.2/min**；content_docs +442 ⇒ **46.0/min**。
- 查询探针 03:27:02（gen 11,661）：`风景` **30.5** / **39.4**；`电影` **31.8** / **45.8**；
  `人物` **33.7** / **49.4**；`电影 风景` 18.2 / **20.3** ms；hits 20/20/20/6。
  ⇒ 单字查询 p50 稳定在 30–34 ms，双词仍 18–22 ms；p95 随 merge 在 20–54 ms 之间摆动。
- merge 频率（19:16–19:27Z，12 分钟）：4,10,5,5,6,5,4,2,9,1,5,4 ⇒ **均值 5.0 次/min**。
  与 §17.36 的 4.6/min 一致，确认是**持续稳态**而非偶发。
- Private（03:27:55）：llama-server **1,300.7 MB**（WS 865.5，**3.52 核**，累计 320,790.2 s）、
  GUI 197.8（209.8 s）、queryd **117.5**（WS 102.5）、searchd 2.2。
  indexd 行本轮未采到（CSV 尾 4 行只含后 4 个进程），不影响结论。
- queryd 私有内存：113.8 → 114.4 → 116.2 → **117.5 MB**。仍为待观察项，2.5 h 累计 +6.2 MB。
### §17.39 03:46 CST — 第三次 merge 内存脉冲（+159 MB / 1 min）；heavy 3406（5.7/min）

- doctor（03:44:42）：`heavy=3406`；`content_docs=139,585`；`pending=0`；`object_docs=15,524`；
  `generations object=11,761 / content=11,747`；hashes **19,200c/0r**。
  heavy：3497 → 3406，15.9 min −91 ⇒ **5.7/min**；content_docs +729 ⇒ **45.8/min**。
- 查询探针 03:37:04（gen 11,725）：`风景` **33.5** / **36.9**；`电影` **31.3** / **33.6**；
  `人物` **34.6** / **38.5**；`电影 风景` 21.4 / **31.5** ms；hits 20/20/20/6。
  ⇒ 本轮 p95 反而收窄（33–38 ms），p50 仍 31–35 ms。
- **第三次 merge 内存脉冲（分钟级采样首次捕获）**：
  indexd Private 03:42:19 = **1,888.4 MB** → 03:43:21 = **2,047.7 MB** → 03:44:23 = **1,886.3 MB**；
  单分钟 **+159.3 MB**，CPU 0.12 → **0.58** → 0.09 核。
  日志对应 `19:42:43.587–19:42:44.162Z` **连续 5 条 `Starting merge` 同时发起**
  （4–7 个 segment 一组），随后 `19:42:44.28Z lexical segment governance merged object_segments=7 object_merges=3 content_segments=17 content_merges=2`。
  ⇒ 与 §17.25 / §17.31 的两次观察一致，确认 merge 是私有内存尖峰的唯一来源，
  且尖峰幅度随**并发 merge 组数**放大（1 组 ≈ +30–75 MB，5 组 ≈ +159 MB）。
- heavy 累计（03:44:30）：photo **2,766** / video **1,593**。
- 磁盘 D: 剩余 **36.78 GiB**；history **32.12 MB**。

### §17.40 04:01–04:11 CST — 根目录瞬时离线触发重建；doctor 口径塌陷；llama-server 已退出

- 04:01:11 doctor 首次报：
  `doctor warn reconcile,offline`；
  `object_docs=2`、`content_docs=71,064`、`pending=0`、`heavy=0`；
  `generations object=11,843 / content=11,829`；
  `scan expected_total=0 skipped_total=0`；
  `#6 ↻yes 🤖up files=0 expected=0 skipped=0 denied=0 hashes=19,242c/0r offline=yes`。
  同一根目录在 03:44:42 还是 `object_docs=15,524 / content_docs=139,585 / heavy=3,406`，
  因此这是一次**索引可见状态瞬间塌陷**，不是正常完成。
- 日志根因（history 第 254,792–254,793 行）：
  ```text
  2026-11-01T20:00:56.799500Z  WARN ps_engine::indexer: source scan failed with a transient I/O error; marking source offline root=6 path=Z:\Library\电影\Other\zhcn error=不能访问网络位置。有关网络排除故障的信息，请参阅 Windows 帮助。 (os error 1231)
  2026-11-01T20:00:57.021109Z  WARN ps_engine::indexer: reconcile removed nothing: scan was incomplete; retaining unvisited state rows root=6 path=Z:\Library\电影\Other\zhcn files_seen=0 truncated=false permission_denied=0
  ```
  ⇒ `os error 1231` 是 Windows 网络位置不可访问错误；系统把一次瞬时 I/O 失败标记为 source offline。
  第二行说明 reconcile 没有直接删除未访问状态，但随后的状态查询已经只剩下 `object_docs=2 / content_docs=71,064`。
- 04:05:43 与 04:10:54 两次 doctor 已不再报 `offline`：
  ```text
  doctor warn reconcile
  index paused=false object_docs=2 content_docs=71064 pending=0 heavy=0
  generations object=11843 content=11829
  scan expected_total=15658 skipped_total=136
  #6 ↻yes 🤖up files=0 expected=15658 skipped=136 denied=0 hashes=19312c/0r offline=no
  ```
  20 秒后（04:11:14）除 `hashes=19,315c/0r` 外其余字段完全不变。
  ⇒ `Z:` 已恢复可达（`Test-Path` 为 `True`，目录可枚举），但 doctor 仍显示 `files=0`，
  且 `object_docs` 仍为 **2**，说明 doctor 的扫描/对象计数口径与真实扫描进度不一致，不能据此判定“已完成”。
- `light.reconcile` 在离线后出现短时高频突发：
  - 20:01:00–20:01:09：42 次 ≈ **4.2 次/s**；
  - 20:01:10–20:01:19：39 次 ≈ **3.9 次/s**；
  - 20:01:20–20:01:29：34 次 ≈ **3.4 次/s**；
  - 20:01:30 之后突变为 0；
  - 20:01 整分钟合计 115 次，20:00 整分钟 15 次。
  ⇒ 不是持续高频，而是离线恢复后的**短时 reconcile 风暴**。
- 同一窗口视频扫描仍在继续，说明索引进程并未停摆：
  `single-pass video fan-out partially recovered` 在 20:02:29–20:02:56 出现 5 次，
  均为 `keyframes=8`、`cues=0`，错误内容为 ffmpeg “Output file does not contain any stream”；
  这与 doctor 的 `files=0` 形成直接矛盾，进一步证明 **doctor 计数不是全量扫描进度**。
- `llama-server`（PID 71188）已退出：
  - 最后一次采样 04:00:50：Private **1,301.0 MB**、WS 862.5 MB、CPU **0.00**、累计 326,219.9 s；
  - 03:59:48 与 04:00:50 CPU 均为 0.00，04:02:53 起 resources.csv 不再有该 PID；
  - 截至 04:11 进程表只有 `personal-indexd`、`OmniRepere`、`personal-queryd`、`personal-searchd`。
  - 与 60 秒空闲 TTL 卸载的时间关系吻合，但**未在保留日志中找到显式 unload/exit 生命周期日志**；
    该证据缺口单独记录，不推断退出原因，也未重启该服务。
- heavy 累计口径出现不一致：
  - 03:44:30：photo **2,766** / video **1,593**；
  - 04:01:11 起：photo **4,875** / video **2,891**；
  - CSV 第二列时间戳持续停留在 `2026-11-01T07:27:51Z`，数值在 04:02–04:06 不再变化。
  ⇒ 需核对这是计数器重置、重扫描累计口径变化，还是状态端点时间字段陈旧；本轮不改代码。
- 资源（Private / WS / CPU 核）：
  - 04:01:52 indexd **1,511.1 / 384.1 MB / 0.06**（瞬时 WS 修剪）；
  - 04:02:53 indexd **1,854.4 / 728.0 MB / 0.74**；
  - 04:08:00 indexd **1,892.6 / 766.5 MB / 0.72**；
  - 04:09:01 indexd **1,860.3 / 734.3 MB / 0.02**；
  - 同期 GUI **197.8 MB**、queryd **112.2 MB**、searchd **2.2 MB**。
  ⇒ `llama-server` 退出后 indexd 私有内存仍约 **1.86–1.89 GB**，证实此前“空闲约 1.37 GB”的审计项并未因 VLM 卸载消失。
- 磁盘与日志：
  - D: 空闲 **39,589,752,832 B = 36.87 GiB**；
  - Z: 空闲 **2,138,597,994,496 B ≈ 1.95 TiB**，目录 `Z:\Library\电影\Other\zhcn` 可访问；
  - history 当前 **34,507,309 B = 32.91 MiB**，25 分钟内增长约 0.79 MiB，主要来自视频 fan-out WARN。
- **结论与待办**：
  1. 当前处于 **transient offline 后的重建期**，不能标记为“索引完成”。
  2. 设置页 100% 进度口径问题再次暴露：doctor 的 `files=0 / expected=15,658` 与真实视频扫描日志不一致。
  3. 需要观察 `object_docs` 能否回到 15,524、`content_docs` 能否恢复到 139,585 以上，并确认是否发生实际重索引。
  4. 需要单独定位 `llama-server` 生命周期日志缺口，以及 heavy 累计计数器的时间戳/数值异常。
  5. 未重启、未暂停、未修改任何业务进程或 production code。

### §17.41 04:07 CST — 重建期查询命中数骤降；探针与采样器仍存活

- 04:07:08 查询探针（PID 99116，600 s 间隔）正常写入，说明查询链路未中断：
  - `风景`：p50 **20.9** / p95 **23.3** ms，hits **2**（此前 20，gen 11,825）；
  - `电影`：p50 **22.9** / p95 **26.9** ms，hits **8**（此前 20）；
  - `人物`：p50 **24.4** / p95 **26.9** ms，hits **11**（此前 20）；
  - `电影 风景`：p50 **14.3** / p95 **16.6** ms，hits **2**（此前 6）；
  - `generation=11,843` 与 doctor 一致。
  ⇒ 延迟下降不是查询优化，而是**重建期索引可见文档数骤减**；这一组数据不能与离线前的
    20/20/20/6 命中数做性能同比，只能作为“状态塌陷已影响召回”的证据。
- 查询探针、heavy 计数器、资源采样、窗口观测、日志守护均在进程表中：
  PID 99116 / 101772 / 48268 / 77808 / 92420。
- 窗口观测 04:13:11：OmniRepere PID 105340 存在，`visible=False`，CPU 210.7 s。
  ⇒ 仍是此前已确认的“窗口隐藏但进程存活”，不是崩溃；未改变窗口状态。
- history 与资源采样继续增长；本轮无 ERROR，只有重建扫描产生的视频 fan-out WARN。
- 结论：当前必须把查询命中数、索引文档数与延迟三者一起看。
  在 `object_docs` 恢复到离线前水平前，任何“查询更快”的结论都无效。

### §17.42 04:27 CST — object-index 物理层只剩 1 个 max_doc=2 活段；塌陷早于 offline WARN 约 18 秒

- 只读检查 `data/object-index/meta.json`（LastWriteTime 04:00:48，opstamp=116672）：
  - `segments` 仅 1 项：`2d9e0378-2315-42c2-a363-c715cebd35f2`，`max_doc=2`，`deletes=null`；
  - 旧段 `18190c44c756489fb39eaf51e3507717` 的 `.store/.term/.idx/.pos/.fast/.fieldnorm` 仍在目录（04:00:29–04:00:31），并存在
    `18190c44c756489fb39eaf51e3507717.116669.del`（346 B，04:00:42）；
  - `.managed.json` 仍同时登记两段的文件，说明旧段文件未被物理删除，但 `meta.json` 已不再引用它。
- 时间线（UTC；CST = UTC+8）：
  - 20:00:29–20:00:31 旧段 18190c44 文件最后写入；
  - 20:00:38 lexical segment governance：`object_segments=1 object_merges=1`，`content_segments=16 content_merges=2`；
  - 20:00:42 `18190c44...116669.del` 生成；同窗口 `light.reconcile micros=56,591,710`（≈56.6 s）；
  - 20:00:48 `Starting merge Seg("18190c44")` → `End merge max_doc: 2`，随后 `meta.json` 落盘；
  - 20:00:56 才出现 `WARN source scan failed with transient I/O error ... 不能访问网络位置 (os error 1231)`，`marking source offline root=6`；
  - 20:00:57 `WARN reconcile removed nothing: scan was incomplete; retaining unvisited state rows files_seen=0`。
- 因果判断：物体索引的删除标记与段合并发生在 20:00:38–20:00:48，比 offline WARN（20:00:56）早约 18 秒。
  因此 `object_docs=2` 不能简单归因于“离线后重建”，也不能只当作 doctor 显示口径问题；
  必须审计 reconcile 的删除路径与段治理（含 `NoMergePolicy` 下的显式合并）本身。
- 04:22:21 → 04:27:38 复查：`offline=no`、`pending=0`、`heavy=0`，但 `object_docs=2` 已持续 27 分钟未恢复；
  `files=0`、`expected=15658`、`skipped=136`；`hashes` 从 19,396c（04:22:21）增至 19,423c（04:27:38），
  说明 light/ASR 重建仍在推进，只是对象索引尚无新写入（`meta.json` 仍停留在 04:00:48）。
- reconcile 风暴证据：`light.reconcile` 在全日志共 159 行，其中 20:00 有 15 行、20:01 有 115 行
  （约每秒 2 次，`micros=3–6` 的近空 reconcile），20:01:26 后停止；此前每分钟仅 1–2 次。
  该风暴与 offline 判定处于同一窗口，需与 KI-16 一并审计调度节流与退避。
- 04:27:38 资源：indexd Private **1,960.9 MB** / WS 1,021.3 MB / 累计 CPU 58,062 s；
  GUI Private 207.4 MB / WS 120.3 MB；queryd Private 118.9 MB / WS 94.3 MB；searchd Private 2.2 MB。
  `llama-server` 仍不在进程表中。
- 状态判定：**重建中，未完成**。收敛条件不变：
  `object_docs` 回到约 15,524、`content_docs` 连续稳定、`heavy` 重新出现并归零、
  查询 hits 恢复到 20/20/20/6 量级、且无重复 offline WARN。### §17.43 04:52 CST — 重建停滞已超过 48 分钟；delete_all/rescan 与 reconcile 两条路径均待审计

- 04:48:43 CST doctor（只读）：
  `object_docs=2 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=19645c offline=no`；
  `paused=false`，server uptime `184055946 ms`（约 2.13 天）。
- 物理索引状态：
  - `data/object-index/meta.json`：`opstamp=116672`、`segment_count=1`、`total_max_doc=2`，LastWriteTime 仍为 **04:00:48**；
  - `data/content-index/meta.json`：`opstamp=699983`、`segment_count=16`、`total_max_doc=98032`、
    `total_deleted=26968`，LastWriteTime 仍为 **04:00:42**；
  - 以 `content_docs=71064` 与 `max_doc=98032 - deleted=26968 = 71064` 对齐，说明 content 索引当前可见文档数并未继续塌陷，
    但 object 索引仍停留在 2 个文档。
- 进程与资源（04:48:56–04:50:59 CST）：
  - `personal-indexd` PID 71860：Private **约 1,872.8 MB**、WS **约 978.7 MB**、累计 CPU **58,438.0 s**、瞬时约 0.75 核；
  - `OmniRepere` PID 105340：Private 197.8 MB、WS 114.7 MB，窗口 `visible=False`（隐藏，不是崩溃）；
  - `personal-queryd` PID 103840：Private 113.5 MB、WS 90.4 MB；
  - `personal-searchd` PID 11456：Private 2.2 MB、WS 21.7 MB；
  - `llama-server` 不在进程表中（最后已知 PID 71188 已于 04:00 后退出；日志中无显式 unload/exit 行）。
- 日志状态（UTC；CST = UTC+8）：
  - `indexd-history.log` LastWriteTime 04:48:11 CST，Length **34,751,649 B**；
  - 当前 `data/logs/indexd.log` 尾部仍是 `light.build_docs`、`light.identity`、`lane.asr` 和视频 fan-out WARN，
    最近行到 `2026-11-01T20:48:51Z`；
  - 仍无 `heavy.*`、无 `lane.vlm`；说明当前是 light + ASR 重建，不是全模型 ready；
  - `heavy-cumulative.csv` 仍停在 `2026-11-01T07:27:51Z`，累计值 4875/2891，之后 VLM/重任务计数未前进。
- 代码路径核查（未修改）：
  - `crates/ps-engine/src/lib.rs:4635` `rescan_all` 对 **object** 与 **content** 两个 lexical plane 调用
    `delete_all_documents()`；随后清理 content group state、`vectors.truncate_all()`、逐 root 删除 state rows，
    最后输出 `rescan armed; state rows cleared`。
  - `crates/ps-search/src/tantivy_backend.rs:1803` `delete_all_documents` 执行
    `writer.delete_all_documents()` + `writer.commit()`，但**没有单独的 delete_all 日志行**。
  - 因此“日志没有 rescan 行”既可能是未触发 rescan，也可能是日志轮转/保留缺口；不能单独据此排除全量重建。
- 04:00 物理轨迹的两种解释：
  1. **RescanAll/delete_all 后重建**：20:00:38 `object_segments=13 → 1`，20:00:48 合并 `18190c44 (max_doc=1944)`
     得到 `2d9e0378 (max_doc=2)`；这与先 purge、再只恢复少量对象文档的轨迹相容。
  2. **light.reconcile 批量删除**：20:00:42 的 `light.reconcile micros=56,591,710`（约 56.6 s）恰在旧段合并前，
     20:00:48 合并后对象文档只剩 2；20:00:56 才出现 `os error 1231` offline WARN。该路径同样能解释塌陷。
  - 目前保留日志和当前日志都**没有** `rescan armed; state rows cleared`，所以暂不把任一解释写成定论。
- 查询探针（04:47:13 CST；只读，不能与离线前同比）：
  - `风景` p50 16.508 ms / p95 18.668 ms / hits 2；
  - `电影` p50 20.736 ms / p95 25.420 ms / hits 8；
  - `人物` p50 21.635 ms / p95 25.030 ms / hits 11；
  - `电影 风景` p50 15.523 ms / p95 17.041 ms / hits 2。
  - hits 仍显著低于离线前 20/20/20/6；延迟下降主要反映可见文档减少，不能当作性能改善。
- 状态判定：**重建停滞，未完成**。`object_docs=2` 已持续超过 48 分钟，`meta.json` 无新写入；
  light/ASR 仍在推进（`hashes` 从 19423c 增至 19645c），但没有 heavy/VLM 恢复。
- 待审计项（未实施）：
  1. `rescan_all → delete_all_documents` 的入口、触发来源、日志和阶段进度；
  2. `delete_all_documents` 缺少显式日志导致的现场不可追溯；
  3. `light.reconcile` 在 state rows 不完整/离线边界上的批量删除与保留策略；
  4. object plane 在重建期间为何只恢复到 2 个文档并停滞；
  5. NAS `os error 1231` 与重建、重试退避、终态停滞的组合路径。
### §17.44 04:58:52 CST — 5 分钟复查仍无收敛，light/ASR 继续但 object 仍为 2

- doctor：`object_docs=2 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=19781c offline=no`；
  uptime `184664680 ms`；`paused=false`。
- `object-index/meta.json` 仍为 **04:00:48**、3,765 B；`content-index/meta.json` 仍为 **04:00:42**、6,349 B。
- `heavy-cumulative.csv` 最新仍为 04:37:14 的旧采样，累计值 4875/2891，VLM/重任务未恢复。
- 04:57:14 查询探针：
  - `风景` p50 18.782 / p95 32.412 ms / hits 2；
  - `电影` p50 19.431 / p95 35.084 ms / hits 8；
  - `人物` p50 19.947 / p95 23.867 ms / hits 11；
  - `电影 风景` p50 18.634 / p95 32.436 ms / hits 2。
  hits 仍为 2/8/11/2，未恢复到离线前 20/20/20/6。
- 资源：indexd Private 1,872.9 MB / WS 979.1 MB；GUI 197.8/114.7 MB；queryd 113.7/90.7 MB；searchd 2.2/21.7 MB。
- 判断：`hashes` 从 19645c 增至 19781c，说明 light/ASR 仍在推进；但 object 与 heavy/VLM 均未恢复。
  **仍为重建停滞，未完成；继续只读等待，不重启。**
### §17.45 05:09:50 CST — 10 分钟复查仍停滞；heavy/VLM 未恢复

- doctor：`object_docs=2 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=19928c offline=no`；
  uptime `185322783 ms`；`paused=false`；仍显示 `doctor warn reconcile`。
- `object-index/meta.json` 仍为 **04:00:48**、3,765 B；`content-index/meta.json` 仍为 **04:00:42**、6,349 B。
- `indexd-history.log` 已增至 **34,925,766 B**，LastWriteTime 05:09:12；最近检索到的 `heavy.*`、`lane.vlm`、
  `os error 1231`、offline WARN 和 reconcile 风暴仍是 20:01Z 以前的旧记录，未见新 heavy/VLM。
- 05:07:15 查询探针：
  - `风景` p50 19.277 / p95 31.376 ms / hits 2；
  - `电影` p50 23.436 / p95 26.146 ms / hits 8；
  - `人物` p50 22.959 / p95 24.943 ms / hits 11；
  - `电影 风景` p50 13.970 / p95 14.535 ms / hits 2。
- 资源：indexd Private 1,875.1 MB / WS 989.4 MB；GUI 197.8/114.7 MB；queryd 114.0/90.9 MB；searchd 2.2/21.7 MB。
- 判断：`hashes` 从 19781c 增至 19928c，light/ASR 仍推进；object plane 与 heavy/VLM 均无恢复。
  **仍为重建停滞，未完成；继续只读等待。**
### §17.46 05:25:49 CST — object plane 部分恢复：2 → 1,002，但 heavy/VLM 仍未启动

- doctor：`object_docs=1002 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=20146c offline=no`；
  uptime `186281890 ms`；`paused=false`；仍显示 `doctor warn reconcile`。
- `object-index/meta.json` 已从 04:00:48 的 3,765 B / 1 段更新为 **05:17:29** 的 3,999 B：
  `opstamp=118676`、`segment_count=3`、`total_max_doc=1002`、无 deletes。
  ⇒ 对象平面在约 05:17 重新开始写入，不再停留在 `max_doc=2`。
- `content-index/meta.json` 仍为 04:00:42、6,349 B、16 段；content_docs 仍为 71,064。
- 日志：`indexd-history.log` 增至 **35,073,409 B**，LastWriteTime 05:25:12；
  当前日志尾部到 `2026-11-01T21:26:13Z`，继续出现 `light.build_docs`、`light.identity`、`lane.asr`
  和视频 fan-out WARN；仍未见新的 `heavy.*` 或 `lane.vlm`。
- 05:17:16 查询探针：
  - `风景` p50 22.424 / p95 24.209 ms / hits 2；
  - `电影` p50 25.042 / p95 27.233 ms / hits 8；
  - `人物` p50 24.787 / p95 28.578 ms / hits 11；
  - `电影 风景` p50 14.230 / p95 16.212 ms / hits 2。
  hits 仍是 2/8/11/2，尚未反映 object_docs 的部分恢复。
- 资源：indexd Private 1,877.2 MB / WS 1,028.5 MB；GUI 197.8/114.7 MB；
  queryd 114.9/92.2 MB；searchd 2.2/21.7 MB；`llama-server` 不在进程表。
- 判断：**部分恢复，但仍未完成**。object 从 2 增至 1,002 说明写入路径恢复；
  距离约 15,524 个对象文档仍很远，heavy/VLM 尚未重新出现，查询命中仍未恢复。
### §17.47 05:37:25 CST — 查询命中回升到 10/20/19/2，但 object 仍停在 1,002、heavy 仍为 0

- doctor：`object_docs=1002 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=20298c offline=no`；
  uptime `186977745 ms`；`paused=false`；仍显示 `doctor warn reconcile`。
- `object-index/meta.json` 仍停在 **05:17:29**、3,999 B、`opstamp=118676`、3 段、`max_doc_sum=1002`；
  `content-index/meta.json` 仍为 04:00:42、6,349 B。
- 日志检索最近 heavy 仍是 20:00:02Z 的旧记录；最近 offline WARN 仍是 20:00:56Z，没有新的 heavy/VLM 或 offline 事件。
- 05:37:18 查询探针：
  - `风景` p50 18.840 / p95 22.886 ms / hits **10**；
  - `电影` p50 26.040 / p95 33.272 ms / hits **20**；
  - `人物` p50 29.291 / p95 40.121 ms / hits **19**；
  - `电影 风景` p50 13.779 / p95 17.478 ms / hits **2**。
  ⇒ 查询命中从 2/8/11/2 回升到 10/20/19/2，但仍未恢复到离线前的 20/20/20/6。
- 资源：indexd Private 1,914.0 MB / WS 1,065.4 MB（较 04:58 的 1,872.9/979.1 MB 上升）；
  GUI 197.8/114.7 MB；queryd 115.0/92.8 MB；searchd 2.2/21.7 MB；`llama-server` 不在进程表。
- 判断：**查询可见性部分恢复，object 平面仍停在 1,002，重任务仍未启动。**
  不能判定完成；继续只读等待，并关注 indexd 内存是否继续上行。
### §17.48 05:48:28 CST — 查询命中稳定，但 object 再次停滞；meta 已 31 分钟未写入

- doctor：`object_docs=1002 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=20457c offline=no`；
  uptime `187640183 ms`；`paused=false`；仍显示 `doctor warn reconcile`。
- `object-index/meta.json` 仍为 **05:17:29**、3,999 B、`opstamp=118676`、3 段、`max_doc_sum=1002`；
  `content-index/meta.json` 仍为 04:00:42、6,349 B。
- `indexd-history.log` 增至 **35,290,307 B**，LastWriteTime 05:48:13；仍以 `light.build_docs`、
  `light.identity`、`lane.asr` 为主，未见新的 heavy/VLM。
- 05:47:19 查询探针：
  - `风景` p50 21.105 / p95 23.583 ms / hits 10；
  - `电影` p50 23.589 / p95 33.586 ms / hits 20；
  - `人物` p50 27.519 / p95 38.226 ms / hits 19；
  - `电影 风景` p50 15.075 / p95 15.538 ms / hits 2。
  hits 与 05:37 持平，未继续恢复到离线前 20/20/20/6。
- 资源：indexd Private 1,877.5 MB / WS 1,071.0 MB / 累计 CPU 59,645.3 s；
  GUI 197.8/114.7 MB；queryd 115.0/92.8 MB；searchd 2.2/21.7 MB；`llama-server` 不在进程表。
  indexd 在 05:37→05:48 的累计 CPU 增加约 124.3 s，折合约 0.19 核平均，符合 light/ASR 扫描而非 heavy 推理。
- 判断：**查询可见性稳定，object 平面再次停滞，heavy/VLM 仍未启动。**
  `hashes` 仍在增长并不等于 object 已重建；object meta 已 31 分钟没有新写入。
### §17.49 06:04:30 CST — object 仍停在 1,002；light/ASR 扫描导致查询 p95 明显上升

- doctor：`object_docs=1002 content_docs=71064 pending=0 heavy=0 files=0 expected=15658 skipped=136 denied=0 hashes=20672c offline=no`；
  uptime `188603056 ms`；`paused=false`；仍显示 `doctor warn reconcile`。
- `object-index/meta.json` 仍为 **05:17:29**、3,999 B、`opstamp=118676`、3 段、`max_doc_sum=1002`；
  object meta 已约 **47 分钟**无新写入；`content-index/meta.json` 仍为 04:00:42、6,349 B。
- 05:57:21 查询探针：
  - `风景` p50 32.953 / p95 48.856 ms / hits 10；
  - `电影` p50 33.382 / p95 47.341 ms / hits 20；
  - `人物` p50 36.253 / p95 58.078 ms / hits 19；
  - `电影 风景` p50 15.453 / p95 16.029 ms / hits 2。
  hits 与 05:47 持平；但两词以上/单关键词查询 p50 从约 21–28 ms 升至 33–36 ms，
  p95 从约 23–38 ms 升至 47–58 ms。**后台 light/ASR 扫描对前台查询已有可测干扰。**
- 资源：indexd Private 1,877.8 MB / WS 1,071.9 MB / 累计 CPU 60,044.0 s；
  05:48→06:04 累计 CPU 增加约 398.7 s，折合约 **0.415 核平均**。
  GUI 197.8/114.7 MB；queryd 115.0/92.8 MB；searchd 2.2/21.7 MB；`llama-server` 不在进程表。
- `indexd-history.log` 增至 **35,444,655 B**，LastWriteTime 06:04:13；仍无新的 heavy/VLM、offline WARN。
- 判断：**object 平面持续停滞，前台查询延迟在 light/ASR 扫描期间明显退化。**
  这进一步说明“扫描/索引在跑”不等于“索引已恢复”；后台扫描与查询延迟需要一起评估。
### §17.50 06:07–06:08 CST — object 仍停 1,002，查询延迟回落，重任务未恢复

- `doctor` 06:07:44：`object_docs=1002`、`content_docs=71064`、`pending=0`、`heavy=0`、
  `files=0`、`expected=15658`、`skipped=136`、`denied=0`、`hashes=20724c/0r`、`offline=no`；
  `paused=false`；`uptime=188,797,790 ms`（约 52.4 h）；仍为 `doctor warn reconcile`。
  `generations object=11844 content=11829`。
- `object-index/meta.json` 仍为 **05:17:29**、3,999 B、`opstamp=118676`、3 段
  （513 + 487 + 2 = 1,002），无 deletes；object meta 已约 **50 分钟**无新写入。
  `content-index/meta.json` 仍为 04:00:42、6,349 B、16 段、`max_doc_sum=98032`、
  `deletes_sum=26968`，可见文档 71,064。
- 06:07:22 查询探针：
  - `风景` p50 16.381 / p95 30.339 ms / hits 10；
  - `电影` p50 19.627 / p95 23.826 ms / hits 20；
  - `人物` p50 23.560 / p95 25.002 ms / hits 19；
  - `电影 风景` p50 13.152 / p95 15.041 ms / hits 2。
  相比 05:57（p50 33–36 ms、p95 47–58 ms），本轮延迟明显回落，说明 05:57 的高延迟
  与当轮 ASR/light 扫描突发有关；hits 仍为 10/20/19/2，未达离线前 20/20/20/6。
- 资源 06:07:41：indexd Private 1,877.8 MB / WS 1,071.9 MB / 累计 CPU 60,082.8 s；
  06:04→06:07 约 +38.8 s，折合约 **0.20 核平均**。GUI 197.8/114.8 MB（CPU 212.9 s）；
  queryd 115.2/93.0 MB（CPU 3,153.8 s）；searchd 2.2/21.7 MB；`llama-server` 不在进程表。
- `indexd-history.log` 06:08:13 为 **36,521,612 B**；尾部仍以 `lane.asr`、
  `light.build_docs`、`light.identity` 和视频 fan-out WARN 为主，**无新的 heavy/VLM**、
  无新的 offline WARN。
- 新增视频 fan-out WARN 证据：两条视频均为
  `single-pass video fan-out partially recovered ... stderr="[out#0/srt] Output file does not contain any stream"`,
  `keyframes=8 cues=0 samples=9600000` / `samples=7007915`。即视频轨道被抽到关键帧，
  但字幕/ASR  cue 为 0；该路径“部分恢复”而非完整成功，需纳入后续审计。
- 判断：**object 平面仍停滞于 1,002，重任务自 04:00 后未恢复；整体未完成。**
  前台查询延迟随后台扫描波动，但本轮已回落；hits 仍低于离线前基准。
### §17.51 06:15–06:17 CST — object 由 1,002 推进到 2,002，写入速率约 18 docs/min

- `doctor` 06:15:29：`object_docs=2002`、`content_docs=71064`、`pending=0`、`heavy=0`、
  `files=0`、`expected=15658`、`skipped=136`、`hashes=20820c/0r`、`offline=no`；
  `generations object=11845 content=11829`；仍为 `doctor warn reconcile`。
- `object-index/meta.json`：**06:12:32** 写入、3,883 B、`opstamp=120683`、2 段
  （1,000 + 1,002 = 2,002）、无 deletes。
  距上一次写入 05:17:29 为 **55 分 03 秒**，期间新增 **1,000** 个 object 文档，
  折算约 **18.2 docs/min（约 1,090 docs/h）**。
- 按 `expected=15658`、当前 2,002 估算，剩余约 13,656 个 object；
  以当前速率约需 **12.4 小时**。该估算仅为现场外推，不作为 SLA。
  这说明“object 平面在推进”但吞吐极低，是当前最关键的性能异常之一。
- 06:17:23 查询探针：
  - `风景` p50 20.024 / p95 28.165 ms / hits **15**（06:07 为 10）；
  - `电影` p50 21.657 / p95 25.104 ms / hits 20；
  - `人物` p50 23.688 / p95 26.324 ms / hits **20**（06:07 为 19）；
  - `电影 风景` p50 13.615 / p95 14.836 ms / hits 2。
  随 object 文档增加，`风景`/`人物` 命中回升，延迟维持在 20–28 ms 量级。
- 资源 06:15:53：indexd Private 1,878.0 MB / WS 1,072.3 MB / 累计 CPU 60,311.1 s；
  06:07→06:15 约 +228.3 s，折合约 **0.46 核平均**。GUI 197.8/114.8 MB；
  queryd 115.3/92.9 MB；searchd 2.2/21.7 MB；`llama-server` 仍不在进程表。
- `indexd-history.log` 06:15:13 为 **36,584,966 B**；尾部仍为 `lane.asr`、
  `light.build_docs`、`light.identity`；新增视频 fan-out WARN
  （`91先生` 目录，`keyframes=8 cues=0 samples=9600000`），**无 heavy/VLM、无 offline WARN**。
- 判断：**object 平面恢复推进，但吞吐仅约 18 docs/min，且重任务未启动；整体仍远未完成。**
### §17.52 06:27–06:29 CST — object 停在 2,002；视频 fan-out 1550/1550 条均为 cues=0

- `doctor` 06:28:57：`object_docs=2002`（与 06:15 相同）、`content_docs=71064`、
  `pending=0`、`heavy=0`、`files=0`、`skipped=136`、`hashes=20999c/0r`、`offline=no`；
  `generations object=11845 content=11829`；`doctor warn reconcile` 持续。
- `object-index/meta.json` 仍为 **06:12:32**、`opstamp=120683`、2 段、`max_doc_sum=2002`；
  已约 **17 分钟**无新写入，本轮没有出现新的 1,000 文档批次。
- 06:27:24 查询探针：
  - `风景` p50 20.560 / p95 24.238 ms / hits 15；
  - `电影` p50 22.641 / p95 26.734 ms / hits 20；
  - `人物` p50 23.859 / p95 24.630 ms / hits 20；
  - `电影 风景` p50 14.000 / p95 15.139 ms / hits 2。
  查询延迟与命中和 06:17 基本持平，前台暂未继续恶化。
- 资源 06:29:10：indexd Private 1,878.0 MB / WS 1,072.5 MB / 累计 CPU 60,579.6 s；
  06:15→06:29 约 +268.5 s，折合约 **0.33 核平均**。GUI 197.8/114.8 MB；
  queryd 115.8/93.5 MB；searchd 2.2/21.7 MB；`llama-server` 仍未启动。
- **新增系统性问题（视频字幕抽取）**：`indexd-history.log` 中
  `single-pass video fan-out partially recovered` 共 **1,550** 条，其中 `cues=0` 也是 **1,550** 条，
  即当前日志中 **100% 的视频 fan-out 都是“部分恢复”且字幕 cue 为 0**。
  典型 stderr 为 `Output file does not contain any stream`（`[out#0/srt]`），
  同时 `keyframes=8` 正常，`samples` 为数百万到千万级。
  这说明关键帧抽取成功，但 SRT/字幕流输出路径系统性失败；ASR 是否因此缺失语音内容需进一步核实。
  已记录为独立缺陷候选（KI-17 待编号确认）。
- 日志 06:29:13 为 **36,719,626 B**；`lane.asr` 相关行共 1,763 条；仍无新的 heavy/VLM
  （最近 heavy 仍为 2026-11-01T20:00:02Z），无新的 offline WARN。
- 判断：**object 吞吐不稳定（可能按批次间歇提交），重任务未恢复，视频字幕抽取存在系统性失败。**
### §17.53 06:46 CST — heavy 队列恢复（2,313），但 llama-server 未启动；查询 p95 明显抬升

- `doctor` 06:46:13 变为 `doctor warn heavy-pending,reconcile`：
  - `object_docs=2378`、`content_docs=73004`、`pending=0`、**`heavy=2313`**；
  - `files=2376`（此前长期为 0）、`expected=15658`、`skipped=136`、`hashes=21267c/0r`、`offline=no`；
  - `generations object=11846 content=11830`。
- `object-index/meta.json` 06:35:01、4,117 B、`opstamp=121439`、4 段、`max_doc_sum=2378`；
  `content-index/meta.json` 06:35:03、6,583 B、18 段、`max_doc_sum=99972`
  （`deletes_sum=26968`，可见 73,004）。
  06:12→06:35 期间 content 增加 1,940，object 增加 376，说明 light 扫描重新有产出。
- 06:37:26 查询探针：
  - `风景` p50 25.582 / p95 35.745 ms / hits 17；
  - `电影` p50 27.860 / p95 45.880 ms / hits 20；
  - `人物` p50 33.769 / p95 61.739 ms / hits 20；
  - `电影 风景` p50 28.290 / p95 **102.770 ms** / hits 2。
  两词查询 p95 突破 100 ms，较 06:27（p95 14–24 ms）显著恶化；与 heavy 队列恢复同窗，
  但需注意 `llama-server` 并不在进程表，恶化可能来自扫描/排队/提交，而非推理本身。
- 资源 06:46：indexd Private 1,877.8 MB / WS 1,072.5 MB / 累计 CPU 60,990.6 s；
  06:29→06:46 约 +411.0 s，折合约 **0.40 核平均**。GUI 197.8/133.8 MB（WS 上升约 19 MB）；
  queryd 115.0/94.0 MB；searchd 2.2/21.7 MB；**`llama-server` / `llama-cli` 均未出现**。
- `heavy-cumulative.csv` 仍停在 **04:37:14**，没有反映 `heavy=2313` 的新队列状态；
  说明该采样器所依赖的日志/字段可能未更新，测量口径存在缺口。
- 磁盘：C: 已用 441.97 GiB / 剩余 **23.68 GiB**；D: 已用 563.09 GiB / 剩余 **36.91 GiB**；
  Z: 已用 12,791.71 GiB / 剩余 **1,991.72 GiB**。C 盘余量偏低，后续需持续观察。
- `indexd-history.log` 06:46:13 为 **36,891,042 B**；仍以 light/ASR 与 fan-out WARN 为主，
  无新的 heavy 阶段行、无 VLM 行、无 offline WARN。
- 判断：**扫描与重任务队列已恢复，但推理进程未启动；查询 p95 在恢复窗口内明显抬升，
  需区分是 heavy 排队/提交还是后续推理导致。**
### §17.54 06:57–06:59 CST — heavy 队列停在 2,313 不动，llama-server 与 governor 日志均缺失

- `doctor` 06:57:58：`doctor warn heavy-pending,reconcile`；
  `object_docs=2378`、`content_docs=73004`、`pending=0`、`heavy=2313`、`files=2376`、
  `expected=15658`、`skipped=136`、`hashes=21410c/0r`、`offline=no`；
  `generations object=11846 content=11830` — 与 06:46 完全一致。
- 即 **heavy=2313 已至少 12 分钟没有消化**；`object_docs`、`content_docs` 也停在同一数值。
- 进程表：仍只有 indexd / GUI / queryd / searchd；
  **`llama-server`、`llama-cli` 均不存在**，说明重任务既未推理，也未见模型进程拉起。
- 资源 06:57:58：indexd Private 1,877.9 MB / WS 1,072.8 MB / 累计 CPU 61,242.1 s；
  06:46→06:57 约 +251.5 s，折合约 **0.36 核平均** — CPU 仍在消耗，但不对应 heavy 产出。
- 06:57:28 查询探针：
  - `风景` p50 20.286 / p95 27.837 ms / hits 17；
  - `电影` p50 25.732 / p95 27.566 ms / hits 20；
  - `人物` p50 25.478 / p95 29.271 ms / hits 20；
  - `电影 风景` p50 15.263 / p95 16.602 ms / hits 2。
  06:37 的 p95 102.8 ms 尖峰未复现，延迟回到 16–29 ms 量级。
- `indexd-history.log` 06:58:14 为 **36,992,440 B**；当前 `indexd.log` 06:58:54 为 **492,743 B**；
  两者仍只有 `light.build_docs` / `light.identity` / `lane.asr` / fan-out WARN，
  **没有任何 heavy 阶段行、VLM 行、worker 启动行或模型加载行**。
- `resource governor` 日志最后一条仍为 **2026-11-01T20:05:33Z**（CST 04:05），
  即 governor 决策日志已停止约 **2 小时 53 分钟**；heavy 排队期间没有调度可见性。
- `heavy-cumulative.csv` 仍停在 04:37:14；`window-watch-4.csv` 06:58:19 显示 GUI PID 105340
  仍在刷新（CPU 214.1 s），窗口状态字段为 `False,False,True`（未据此推断用户操作）。
- 判断：**heavy 队列积压但无执行证据；需审计 heavy worker 启动条件、governor 日志缺失、
  模型进程拉起路径。当前仍未完成，不重启。**
### §17.55 07:09 CST — object 2,908 / content 76,196；heavy 队列升至 2,836；indexd WS 跳升至 1,707 MB

- `doctor` 07:09:52：`doctor warn heavy-pending,reconcile`；
  `object_docs=2908`、`content_docs=76196`、`pending=0`、**`heavy=2836`**、`files=2906`、
  `expected=15658`、`skipped=136`、`hashes=21551c/0r`、`offline=no`；
  `generations object=11847 content=11831`。
- `object-index/meta.json` 07:04:17、`opstamp=122506`、3 段、`max_doc_sum=2908`；
  `content-index/meta.json` 07:04:18、`opstamp=710258`、17 段、`max_doc_sum=103164`
  （`deletes_sum=26968`，可见 76,196）。
- heavy 队列从 06:57 的 2,313 升到 2,836（+523），**仍在增长而非消化**；
  `llama-server` / `llama-cli` 仍不存在。
- 资源 07:09：indexd Private **1,879.0 MB**、WS **1,707.2 MB**（06:57 为 1,072.8 MB，
  **+634.4 MB**）、累计 CPU 61,609.9 s；06:57→07:09 约 +367.8 s，折合约 **0.51 核平均**。
  WS 跳升但 Private 基本不变，提示工作集被重新触及（大量文件页/映射），需继续观察是否为扫描或预处理导致。
- 07:07:30 查询探针：
  - `风景` p50 33.210 / p95 58.886 ms / hits **20**；
  - `电影` p50 38.697 / p95 53.515 ms / hits 20；
  - `人物` p50 40.047 / p95 60.658 ms / hits 20；
  - `电影 风景` p50 22.400 / p95 38.226 ms / hits 3。
  命中已恢复到 20/20/20/3（离线前 20/20/20/6），但 p50 升到 33–40 ms、p95 53–61 ms，
  明显高于 06:57 的 20–29 ms。
- 当前 `indexd.log`（592,685 B）与 `indexd.log.1`（1,048,471 B）中
  **仍无 heavy/VLM/worker/模型加载行，也无 resource governor 行**；
  governor 最后一条仍是 2026-11-01T20:05:33Z（CST 04:05）。
- `indexd-history.log` 07:09:14 为 **37,094,808 B**；仍为 light/ASR/fan-out WARN。
- 判断：**light 平面继续恢复，heavy 队列积压增长但无执行证据；查询命中恢复、延迟同步上升。**
### §17.56 07:26 CST — object/content 22 分钟未提交；heavy 仍 2,836；查询延迟回落

- `doctor` 07:26:47：`doctor warn heavy-pending,reconcile`；
  `object_docs=2908`、`content_docs=76196`、`pending=0`、`heavy=2836`、`files=2906`、
  `expected=15658`、`skipped=136`、`hashes=21783c/0r`、`offline=no`；
  `generations object=11847 content=11831` — 与 07:09 完全一致。
- `object-index/meta.json` 仍为 **07:04:17**、`opstamp=122506`、3 段、2,908；
  `content-index/meta.json` 仍为 **07:04:18**、17 段、`max_doc_sum=103164`。
  即 object/content 已约 **22 分钟**无新提交，但这期间 `hashes` 从 21551c 增至 21783c，
  说明扫描仍在推进，只是索引提交停住。
- heavy=2836 保持不动；`llama-server` / `llama-cli` 仍不存在。
- 资源 07:26：indexd Private 1,879.0 MB / WS **1,707.3 MB**（与前轮持平）/
  累计 CPU 61,955.4 s；07:09→07:26 约 +345.5 s，折合约 **0.335 核平均**。
  WS 高位不回落，但未继续上涨。
- 07:17:32 查询探针：
  - `风景` p50 19.492 / p95 20.366 ms / hits 20；
  - `电影` p50 27.087 / p95 36.396 ms / hits 20；
  - `人物` p50 23.939 / p95 35.095 ms / hits 20；
  - `电影 风景` p50 13.640 / p95 15.437 ms / hits 3。
  命中稳定在 20/20/20/3，延迟较 07:07 回落（p95 20–36 ms）。
- `indexd-history.log` 07:26:14 为 **37,256,197 B**；尾部只有 light/ASR 阶段行。
- 判断：**扫描在跑、索引提交再次停住、heavy 不消费；查询性能暂时稳定。**
  该“扫描持续 + 提交停滞 + heavy 积压”的组合是目前最强的异常特征。
### §17.57 07:43 CST — 提交恢复（object 3,546 / content 78,552）；heavy 3,460，积压≈对象数

- `doctor` 07:43:08：`doctor warn heavy-pending,reconcile`；
  `object_docs=3546`、`content_docs=78552`、`pending=0`、**`heavy=3460`**、`files=3544`、
  `expected=15658`、`skipped=136`、`hashes=21981c/0r`、`offline=no`；
  `generations object=11848 content=11832`。
- `object-index/meta.json` 07:42:18、`opstamp=123786`、5 段、`max_doc_sum=3546`；
  `content-index/meta.json` 07:42:19、19 段、`max_doc_sum=105520`
  （`deletes_sum=26968`，可见 78,552）。提交恢复，此前 07:04→07:42 约 38 分钟未提交。
- **heavy 与 object 差值分析**（现场口径）：
  - 06:46：object 2,378、heavy 2,313，差 **65**；
  - 07:09：object 2,908、heavy 2,836，差 **72**；
  - 07:26：object 2,908、heavy 2,836，差 **72**；
  - 07:43：object 3,546、heavy 3,460，差 **86**。
  即 heavy 队列增量几乎与新增 object 同步（约 1:1），而差值仅从 65 增至 86。
  若 `heavy` 表示待处理重任务数，则**新增对象几乎全部进入 heavy 队列而未被执行**；
  需确认 heavy 字段语义与消费速率，当前表现符合“heavy worker 未运行”。
- 资源 07:43：indexd Private 1,879.0 MB / WS 1,708.3 MB / 累计 CPU 62,303.4 s；
  07:26→07:43 约 +348.0 s，折合约 **0.354 核平均**。`llama-server`/`llama-cli` 仍不存在。
- 07:37:34 查询探针：
  - `风景` p50 20.895 / p95 30.486 ms / hits 20；
  - `电影` p50 22.909 / p95 34.939 ms / hits 20；
  - `人物` p50 24.945 / p95 29.146 ms / hits 20；
  - `电影 风景` p50 16.049 / p95 17.939 ms / hits 3。
  查询稳定，命中维持 20/20/20/3。
- 磁盘：C 剩余 **23.55 GiB**（07:26→07:43 减少约 0.13 GiB）、D 剩余 36.88 GiB、
  Z 剩余 1,991.72 GiB（无变化）。
- 判断：**light 平面按批次间歇提交；heavy 积压随对象增长而增长，无消费证据。**
### §17.58 08:02 CST — 扫描继续、提交仍停在 07:42；heavy 3,460 不动；采样器退出

- `doctor` 08:02（uptime_ms=195667939，约 54.35 h）：
  `doctor warn heavy-pending,reconcile`；`object_docs=3546`、`content_docs=78552`、
  `pending=0`、**`heavy=3460`**、`files=3544`、`expected=15658`、`skipped=136`、
  `hashes=22194c/0r`、`offline=no`；`generations object=11848 content=11832`。
- `object-index/meta.json` 仍为 **07:42:18**、`opstamp=123786`、5 段、`max_doc_sum=3546`；
  `content-index/meta.json` 仍为 **07:42:19**、19 段、`max_doc_sum=105520`（可见 78,552）。
  即 **07:42 之后约 20 分钟无任何提交**；`object_docs`/`files` 与 07:59 完全一致。
- `hashes` 07:43 21,981 → 07:59 22,180 → 08:02 **22,194**（+14），
  说明扫描线程仍在推进，只是不再产出提交。
- heavy 队列 07:43 → 07:59 → 08:02 恒为 **3,460**，19 分钟零消费；
  `llama-server` / `llama-cli` 仍不在进程表。
  resource governor 最后一条日志仍为 **2026-11-01T20:05:33Z（CST 04:05）**，已静默约 4 小时。
- 资源 08:02:15：

  | 进程 | Private | WS | 累计 CPU |
  |---|---:|---:|---:|
  | personal-indexd (71860) | 1,879.0 MB | **1,708.4 MB** | 62,725.8 s |
  | OmniRepere GUI (105340) | **233.7 MB** | **204.1 MB** | 241.5 s |
  | personal-queryd (103840) | 116.2 MB | 114.3 MB | 3,256.9 s |
  | personal-searchd (11456) | 2.2 MB | 21.7 MB | 0.02 s |

  indexd 07:59→08:02 累计 CPU +46.2 s，约 **0.27 核平均**；
  GUI 内存较上一轮（197.8 MB Private / 114–134 MB WS）上升约 +36 MB / +70 MB，
  窗口 `visible=False` 状态下仍需观察是否为 UI 缓存或泄漏。
- 查询探针（07:47 与 07:57 两轮，hits 20/20/20/3 稳定）：
  - 07:47：p50 31.4/34.6/35.9/16.7 ms；p95 **50.4/50.7/47.6**/19.0 ms；
  - 07:57：p50 19.1/21.4/22.3/15.2 ms；p95 41.2/35.3/26.2/18.4 ms。
  p95 在 19–51 ms 区间波动，与索引写提交窗口相关（KI-15）。
- 日志：`indexd-history.log` 08:02:15 为 **37,549,016 B**；
  尾部仍在写 `lane.asr` / `light.build_docs` / `light.identity`；
  08:02:03Z、08:02:09Z、08:03:06Z 又出现新的视频 fan-out WARN（`cues=0`）。
- **KI-18 计数更新**：`single-pass video fan-out partially recovered` 累计 **2,147 条，
  全部 `cues=0`**（07:59 时为 1,550）。重扫过程中仍在持续产生，字幕/ASR 抽取系统性失败未变。
- **测量缺口**：`heavy_counter.ps1`（PID 101772）已不在进程表，
  `heavy-cumulative.csv` 最后一行为 **04:37:14**（photo_total=4875、video_total=2891）。
  该采样器未被重启（遵守只读约束），此后 heavy 队列深度仅来自 doctor 快照。
- 磁盘：C 剩余 **23.56 GiB**、D 36.89 GiB、Z 1,991.72 GiB。
- 判断：**扫描推进 + 提交停滞 20 分钟 + heavy 零消费 + 模型进程缺席**，
  与 §17.53/§17.56 描述的停滞模式一致，间隔已超过此前 38 分钟记录的一半，
  需继续观察是否再次“积压后一次性提交”。
### §17.59 08:15 CST — 提交停滞扩大到 33 分钟；indexd 内存继续爬升；查询延迟回落

- `doctor` 08:15：`object_docs=3546`、`content_docs=78552`、`pending=0`、`heavy=3460`、
  `files=3544`、`expected=15658`、`skipped=136`、`hashes=22382c/0r`、`offline=no`；
  `uptime_ms=196442964`（约 54.57 h）。
- object/content `meta.json` 仍为 **07:42:18 / 07:42:19**，长度 4,234 / 6,703 B 未变。
  自 07:42 起 **约 33 分钟无提交**，已接近此前最长停滞（07:04→07:42，38 分钟）。
- `hashes` 08:02 22,194 → 08:15 **22,382**（+188，约 14.5 hash/min），扫描持续推进。
  heavy 仍为 3,460，零消费；模型进程仍不存在。
- 资源 08:15 对比 08:02：

  | 进程 | Private | WS | 累计 CPU |
  |---|---:|---:|---:|
  | personal-indexd | 1,879.0 → **1,904.4 MB** | 1,708.4 → **1,733.4 MB** | 62,725.8 → 62,972.1 s |
  | OmniRepere GUI | 233.7 → 233.7 MB | 204.1 → 203.9 MB | 241.5 → 241.7 s |
  | personal-queryd | 116.2 → 116.2 MB | 114.3 → 114.3 MB | 3,256.9 → 3,266.1 s |
  | personal-searchd | 2.2 → 2.2 MB | 21.7 → 21.7 MB | 0.02 s |

  indexd 约 13 分钟 +246.3 s，约 **0.32 核平均**；Private/WS 各 +25 MB，
  在“扫描进行但提交停住”期间内存持续单向爬升，需与未提交批次缓冲关联分析。
  GUI 内存持平，上一轮的 +36 MB 上升暂判为一次性缓存增长，不是持续泄漏。
- 查询探针 08:07:38（延迟为近 40 分钟最好水平）：
  `风景` p50 15.979 / p95 17.638 ms；
  `电影` p50 18.093 / p95 23.178 ms；
  `人物` p50 16.349 / p95 20.549 ms；
  `电影 风景` p50 11.779 / p95 12.221 ms；hits 20/20/20/3。
  即索引写提交停住期间查询延迟反而更低，进一步支持“提交窗口造成 p95 抖动”（KI-15）。
- 日志 08:15:15 为 **37,687,377 B**，仍只有 `lane.asr` / `light.build_docs` / `light.identity`；
  00:15:06Z、00:15:11Z 继续新增 fan-out `cues=0` WARN（样例 samples=215,249 与 6,623,817）。
- 判断：**扫描与特征抽取在跑，提交管线不产出，heavy 不消费**。
  三条曲线（hashes↑、object 平坦、heavy 平坦）目前完全一致地指向提交/调度阻塞，
  而非扫描停止或源离线。
### §17.60 08:28 CST — 提交停滞 46 分钟（新纪录）；扫描约 14 hash/min；查询持续改善

- `doctor` 08:28：`object_docs=3546`、`content_docs=78552`、`pending=0`、`heavy=3460`、
  `files=3544`、`expected=15658`、`skipped=136`、`hashes=22565c/0r`、`offline=no`；
  `uptime_ms=197250295`（约 54.79 h）。
- object/content `meta.json` 仍为 **07:42:18 / 07:42:19**，长度未变。
  自 07:42 起 **约 46 分钟无提交**，超过此前 07:04→07:42 的 38 分钟，为本次会话最长停滞。
- `hashes` 08:15 22,382 → 08:28 **22,565**（+183，约 **14/min**）；
  `object_docs` / `files` / `heavy` 三项完全不动。扫描推进、提交不产出、heavy 不消费的组合持续。
- 资源（08:28:25 与 08:28:45 两次采样）：

  | 进程 | Private | WS | 累计 CPU |
  |---|---:|---:|---:|
  | personal-indexd | 1,879.0–1,915.7 MB（波动） | 1,707.4–1,744.0 MB | 63,256.7–63,258.2 s |
  | OmniRepere GUI | 233.7 MB | 203.8 MB | 242.0 s |
  | personal-queryd | 116.2 MB | 114.1 MB | 3,275.1 s |
  | personal-searchd | 2.2 MB | 21.7 MB | 0.02 s |

  08:15→08:28 indexd 累计 CPU +284.6 s，约 **0.36 核平均**；
  Private/WS 在 1,879–1,916 MB / 1,707–1,744 MB 间波动，**未见单调泄漏**，
  08:15 记录的 +25 MB 已回落，判定为分配器/页缓存波动而非增长趋势。
- 查询探针 08:27:40（本次会话最佳）：
  `风景` p50 19.981 / p95 23.462 ms；
  `电影` p50 20.078 / p95 24.401 ms；
  `人物` p50 17.512 / p95 20.510 ms；
  `电影 风景` p50 11.335 / p95 11.821 ms；hits 20/20/20/3。
  08:07→08:27 p95 稳定在 12–24 ms，无 40 ms 以上尖峰。
- 日志 08:28:15 为 **37,815,703 B**；尾部仍是 `lane.asr` / `light.build_docs` / `light.identity`。
- fan-out WARN 累计 **2,338 条，全部 `cues=0`**；08:28:13Z 出现新的 stderr 形态
  （`[h264] SEI type 5 size 634 truncated`，samples=3,948,136），
  说明部分源文件本身存在截断/损坏，但仍未产生任何字幕 cues。
- 磁盘：C 23.56 GiB、D 36.90 GiB、Z 1,991.72 GiB，基本不变。
- 判断：**object/content 提交管线已成为唯一的瓶颈环节**。
  light 阶段（含 ASR、build_docs、identity）逐对象持续完成，但结果未落到索引；
  heavy 队列在整个停滞期间无任何消费。
### §17.61 08:45 CST — 提交于 08:39 恢复，一次写入 1,000 object；content 未提交；heavy 仍不动

- 提交恢复点：`object-index/meta.json` **08:39:18**、`opstamp=125793`、**4 段**、
  `max_doc_sum=4546`（08:28 时为 5 段 / 3,546）。即一次提交新增 **1,000 个 object doc**，
  与前次 06:12（max_doc 1,002）的批量规模一致。
  `generations object` 11848 → **11849**（+1），证明这是一次真实提交事务。
- 停滞区间：07:42:18 → 08:39:18，**57 分钟**（meta 停在 3,546 的实际时长）。
  此前记录为“46 分钟”，按提交时间戳修正为 **57 分钟**，是本会话最长提交间隔。
- `doctor` 08:45：`object_docs=4546`、`content_docs=78552`、`pending=0`、
  **`heavy=3460`**、`files=3544`、`expected=15658`、`skipped=136`、`hashes=22789c/0r`、`offline=no`。
  `content-index/meta.json` 仍为 **07:42:19**、19 段、6,703 B，**content 平面本次未提交**；
  也就是说 object 与 content 的提交批次不同步，object 先落盘 1,000 条，content 仍落后。
- `hashes` 08:28 22,565 → 08:45 **22,789**（+224，约 13/min），扫描速率稳定。
- **heavy 语义存疑（新证据）**：object 由 3,546 增至 4,546（+1,000），
  heavy 仍为 **3,460 不变**。若 heavy 是“每个对象一条重任务”，本次 +1,000 应同步增加；
  实际不变，说明 heavy 要么按媒体对象（而非全部文件）计数、要么存在上限/去重。
  该点推翻“heavy≈object 差值”的简单解释，需读代码确认口径（不改代码，仅记录）。
- 资源 08:45：indexd Private **1,879.0 MB** / WS **1,707.6 MB** / CPU 63,583.6 s。
  提交后内存回到基线，08:15/08:28 的 1,904–1,916 MB 峰值确认为**未提交批次缓冲**，
  提交即释放，不是泄漏。08:28→08:45 累计 CPU +325.4 s，约 **0.32 核平均**。
- 查询探针 08:37:41：`风景` p50 17.570 / p95 29.295；`电影` p50 20.111 / p95 22.498；
  `人物` p50 20.918 / p95 31.316；`电影 风景` p50 11.449 / p95 16.868；hits 20/20/20/3。
- 日志 08:45:15 为 **37,983,534 B**；尾部 `lane.asr` 单对象耗时 3.13 s、`light.build_docs` 17.89 s
  （object_id=5459417595214230233，bytes=37,003,860），说明大视频对象仍在逐条处理。
  00:45:09Z 新增 fan-out WARN（samples=9,250,965，`cues=0`）。
- 磁盘：C 23.57 GiB、D 36.86 GiB、Z 1,991.72 GiB。
- 判断：**提交是“长时间攒批 + 1,000 条一跳”的模式**，按当前 13–14 hash/min 与
  1,000 条/57 分钟的节奏，剩余约 11,100 个对象需要数小时到十余小时；
  这也解释了设置页“100%”与实际未完成的矛盾（进度口径问题，见 KI-16）。
### §17.62 09:24 CST — object 再 +1,000（5,546）；content 冻结 1 小时 37 分；查询探针退出

- 提交：`object-index/meta.json` **09:19:04**、`opstamp=127797`、**6 段**、`max_doc_sum=5546`
  （08:39 为 4 段/4,546）。`generations object` 11849 → **11850**。
  即 08:39→09:19 约 40 分钟再次提交 1,000 条，节奏稳定为“约 40 分钟 / 1,000 object”。
- **content 平面完全冻结**：`content-index/meta.json` 仍为 **07:42:19**、19 段、
  `max_doc_sum=105520`、`deletes_sum=26968`、`opstamp=714974`（三者与 07:42 完全一致）。
  自 07:42 起 **1 小时 37 分无提交**，`content_docs` 恒为 78,552。
  后果：新扫描到的文件在 object 平面可见，但在 content（正文/OCR/ASR/语义）平面不可检索，
  这解释了查询 hits 长期停留在 20/20/20/3 且 generations 只随 object 增长。
- `doctor` 09:24：`object_docs=5546`、`content_docs=78552`、`pending=0`、`heavy=3460`、
  `files=3544`、`expected=15658`、`skipped=136`、`hashes=23608c/0r`、`offline=no`；
  `uptime_ms=200579357`（约 55.72 h）。
- `hashes` 08:45 22,789 → 09:24 **23,608**（+819，约 21/min），扫描速率较前段提升。
- 资源 09:24：indexd Private 1,897.7 MB / WS 1,726.8 MB / CPU 64,477.1 s；
  08:45→09:24 累计 +893.5 s，约 **0.38 核平均**。GUI 233.7/203.8 MB、242.6 s，仍稳定。
- 查询：`query-probe-2.csv` 最后一行 **08:47:42**
  （`风景` p50 17.374 / p95 25.829；`电影` 20.852/24.093；`人物` 23.043/29.609；
  `电影 风景` 13.274/15.096；hits 20/20/20/3）。
  **查询探针采样器 PID 99116 已退出**，08:57 之后无新数据。
  加上此前退出的 heavy 计数器（PID 101772，04:37），当前共有 **两处测量缺口**，
  均为采样器自身结束，未重启（遵守只读约束）。资源采样器（48268）与窗口观察（77808）仍在运行。
- 窗口观察 09:24：`visible=False`、窗口状态 0/8、标题 `OmniRepere`，无窗口激活或尺寸变化。
- 日志 09:24:16 为 **38,529,435 B**；尾部出现大量 `light.build_docs` 耗时 400–600 µs 的对象
  （object_id 6674…、6675…），符合目录类对象的快速处理。
- 磁盘：C 23.64 GiB（+0.07）、D **39.33 GiB（+2.47，来源未明，非本次操作所致）**、
  Z 1,991.72 GiB。
- 判断：**object 提交节奏稳定但极慢，content 提交彻底停摆**。
  若 content 停滞持续，本轮 E2E 的文本检索覆盖率将停留在 07:42 的快照上，
  后续报告需把“object 可见 / content 不可检索”作为独立的准确性缺陷评估。
### §17.63 09:41 CST — content 于 09:28:56 恢复（+1,940）；files/heavy 同步跳变；content 段合并 19→18

- 提交事件：
  - `object-index/meta.json` **09:28:52**、`opstamp=128367`、**8 段**、`max_doc_sum=5829`
    （09:19 为 6 段/5,546，本次 +283，非整 1,000，说明提交按批次大小或时间触发）；
  - `content-index/meta.json` **09:28:56**、`opstamp=718861`、**18 段**、
    `max_doc_sum=107460`、`deletes_sum=26968` → 可见 **80,492**。
    content 从 07:42:19 至 09:28:56 冻结 **1 小时 46 分**后恢复，本次内容 doc 净增 **1,940**；
  - 段数由 19 → **18**，说明本次提交伴随一次 **merge**（段数减少、`max_doc_sum` 增加），
    与 KI-15 记录的“提交/合并阻塞查询”相关。
- `doctor` 09:41：`object_docs=5829`、`content_docs=80492`、`pending=0`、
  **`heavy=4097`**、`files=5827`、`expected=15658`、`skipped=136`、`hashes=24031c/0r`、`offline=no`；
  `generations object=11851 content=11833`（content generations 首次 +1）。
- **files/heavy 的跳变解释**：08:45–09:24 期间 `files` 恒为 3,544、heavy 恒为 3,460，
  尽管 object 已提交到 5,546；09:28 提交后 `files` 一次性变为 **5,827**，
  heavy 变为 **4,097**（+637）。
  即 `files` 与 `heavy` 并非随 object 提交同步更新，而是跟随 content/文件级提交批次刷新；
  这也解释了此前“heavy 与 object 1:1 增长”在部分区间失效的现象。口径仍需代码确认。
- `hashes` 09:24 23,608 → 09:41 **24,031**（+423，约 25/min）。
- 资源 09:41：indexd Private **1,916.0 MB** / WS **1,745.3 MB** / CPU 64,854.9 s；
  09:24→09:41 累计 +377.8 s，约 **0.38 核平均**；内存随提交批次再次进入高位（1,916 MB）。
  GUI 233.7/203.8 MB、242.8 s；queryd 116.9/115.5 MB、3,322.6 s；均稳定。
- 日志 09:41:16 为 **39,845,490 B**；尾部仍是目录类对象
  （`light.build_docs` 0.4–0.6 ms、`light.identity` 31–61 ms）。
- fan-out WARN 累计 **3,796 条**（08:28 为 2,338），约 73 分钟新增 1,458 条，仍全部 `cues=0`。
- resource governor 日志仍停在 **04:05 CST**，已静默约 **5.6 小时**。
- 磁盘：本节未重取（上一轮 09:24：C 23.64、D 39.33、Z 1,991.72 GiB）。
- 判断：**object/content 提交是“长间隔 + 大批量 + 伴随 merge”的模式**，
  单轮提交间隔 40–106 分钟；扫描速率约 21–25 hash/min。
  按剩余 9,829 个对象（15,658−5,829）与当前节奏估算，首轮完成仍需 **数小时**。
### §17.64 09:58 CST — 09:28 提交后进入下一轮攒批，无新提交；扫描约 21/min

- `doctor` 09:58：`object_docs=5829`、`content_docs=80492`、`pending=0`、`heavy=4097`、
  `files=5827`、`expected=15658`、`skipped=136`、`hashes=24409c/0r`、`offline=no`；
  `uptime_ms=202666841`（约 56.3 h）。
- object/content `meta.json` 仍为 **09:28:52 / 09:28:56**，已 30 分钟无新提交；
  `generations` 保持 11851 / 11833。
- `hashes` 09:41 24,031 → 09:58 **24,409**（+378，约 21/min）。
- 资源 09:58：indexd Private **1,916.0 MB**、WS **1,765.3 MB**（较 09:41 +20 MB）、
  CPU 65,243.3 s（+388.4 s，约 **0.37 核平均**）。
  GUI 233.7/203.8 MB、242.9 s；queryd 116.9/115.6 MB、3,332.7 s。
- 日志 09:58:17 为 **40,087,920 B**；01:58:15Z 新增 fan-out WARN（samples=6,811,435，`cues=0`）。
- 磁盘：C 23.64、D 39.39、Z 1,991.72 GiB。
- 判断：稳定的“攒批期”，无异常跳变；按当前速率下一批提交预计在 10:05–10:30 之间。
### §17.65 10:16 CST — 双平面提交（object +1,336 / content +4,512）；heavy 停在 4,097（疑为队列饱和）

- 提交：`object-index/meta.json` **10:15:19**、`opstamp=131053`、**6 段**（09:28 为 8 段，
  说明发生一次 object merge）、`max_doc_sum=7165`（+1,336）；
  `content-index/meta.json` **10:15:16**、`opstamp=727889`、**20 段**、`max_doc_sum=111972`、
  `deletes_sum=26968` → 可见 **85,004**（净增 **4,512**）。
  `generations object=11853`（+2）、`content=11834`（+1）。
- `doctor` 10:16：`object_docs=7165`、`content_docs=85004`、`pending=0`、**`heavy=4097`**、
  `files=7163`、`expected=15658`、`skipped=136`、`hashes=24796c/0r`、`offline=no`。
- **heavy 饱和推断（新）**：heavy 自 09:28 起恒为 **4,097**，
  期间 `files` 由 5,827 增至 7,163（+1,336），object 由 5,829 增至 7,165。
  4,097 = **2¹² + 1**（4,096 + 1），与“队列上限 4,096 + 1 个在飞任务”的形态吻合；
  再结合 07:43→09:28 期间 3,460 长时间不消费，判断 heavy 队列很可能**已到容量上限并饱和**，
  新增媒体对象无法入队（或入队被丢弃/合并）。
  该判断需代码确认（`heavy` 字段来源、队列容量常量、满队列策略），**未改任何代码**。
- `hashes` 09:58 24,409 → 10:16 **24,796**（+387，约 22/min）。
- 资源 10:16：indexd Private **1,883.9 MB**（提交后由 1,916.0 回落）、WS **1,733.2 MB**
  （由 1,765.3 回落）、CPU 65,642.7 s（09:58→10:16 +399.4 s，约 **0.37 核平均**）。
  GUI 233.7/203.8 MB、243.2 s；queryd 114.6/113.4 MB、3,342.1 s；
  queryd 内存较 09:58 小幅下降，无异常。
- 日志 10:16:17 为 **40,360,888 B**；02:16:16Z 新增 fan-out WARN（samples=2,107,629，`cues=0`）。
- 判断：提交与 merge 均正常工作，**唯一持续异常是 heavy 队列零消费且疑似饱和**；
  content 提交恢复后 `content_docs` 已从 78,552 增至 85,004，检索覆盖率开始追上。
### §17.66 10:34 CST — 再次双平面提交；content merge 压缩（段 20→15，deletes 26,968→7,479）

- 提交：`object-index/meta.json` **10:31:48**、`opstamp=131865`、**8 段**（10:15 为 6 段）、
  `max_doc_sum=7569`（+404）；
  `content-index/meta.json` **10:31:59**、`opstamp=735559`、**15 段**（10:15 为 20 段）、
  `max_doc_sum=96313`、`deletes_sum=7479` → 可见 **88,834**（净增 3,830）。
- **merge 压缩证据**：content 段数 20→15、`max_doc_sum` 111,972→96,313、
  `deletes_sum` 26,968→**7,479**，可见 doc 数反而 +3,830。
  说明本次 merge 实际重写了段并清除了约 1.95 万条已删除记录；
  这是明确的写放大来源，也解释了提交期间（09:28、10:15、10:31）查询延迟的波动。
- `doctor` 10:34：`object_docs=7569`、`content_docs=88834`、`pending=0`、**`heavy=4097`**、
  `files=7567`、`expected=15658`、`skipped=136`、`hashes=25091c/0r`、`offline=no`；
  `generations object=11854 content=11835`。
- heavy 仍停在 4,097（自 09:28 起 1 小时以上），files 已由 5,827 增至 7,567，
  进一步支持“队列饱和/不消费”的判断。
- `hashes` 10:16 24,796 → 10:34 **25,091**（+295，约 17/min）。
- 资源 10:34：indexd Private 1,886.4 MB、WS 1,734.9 MB、CPU 66,111.8 s
  （10:16→10:34 +469.2 s，约 **0.44 核平均**，含 merge 开销）；
  GUI 233.7/203.8 MB、243.4 s；queryd 115.7/109.7 MB、3,352.0 s。
- 日志 10:33:17 为 **40,577,306 B**；fan-out WARN 累计 **4,331 条**，仍全部 `cues=0`。
- 磁盘：C 23.46 GiB（10:16→10:34 −0.18）、D 39.29、Z 1,991.72 GiB。
- 判断：**提交/合并链路健康且吞吐在提升**（content 三次提交净增 1,940 + 4,512 + 3,830）；
  剩余唯一硬阻塞仍是 **heavy 队列 4,097 零消费**，即 VLM/重分析从未启动。
### §17.67 10:52 CST — 第四轮双平面提交（object 7,909 / content 91,679）；heavy 仍 4,097

- 提交：`object-index/meta.json` **10:44:21**、`opstamp=132552`、**7 段**（10:31 为 8 段）、
  `max_doc_sum=7909`（+340）；
  `content-index/meta.json` **10:44:13**、`opstamp=741253`、**17 段**（10:31 为 15 段）、
  `max_doc_sum=99158`、`deletes_sum=7479` → 可见 **91,679**（净增 2,845）。
- `doctor` 10:52：`object_docs=7909`、`content_docs=91679`、`pending=0`、**`heavy=4097`**、
  `files=7907`、`expected=15658`、`skipped=136`、`hashes=25525c/0r`、`offline=no`；
  `generations object=11855 content=11836`。
- `hashes` 10:34 25,091 → 10:52 **25,525**（+434，约 24/min）。
- 资源 10:52：indexd Private **1,886.2 MB**、WS **1,735.0 MB**、CPU 66,467.5 s
  （10:34→10:52 +355.7 s，约 **0.34 核平均**）。GUI 233.7/203.8 MB、243.4 s；
  queryd 116.0/110.2 MB、3,361.4 s。内存与 CPU 均保持稳定，无累积增长。
- 日志 10:52:17 为 **40,864,948 B**；`lane.asr` 单对象 1.53 s、
  `light.build_docs` 3.65 s（bytes=19,486,928）。
- 磁盘：C 23.46 GiB、D 39.42 GiB（+0.13）、Z 1,991.72 GiB。
- 观察到的提交节奏（本会话 10 点后）：
  09:28 → 10:15 → 10:31 → 10:44，间隔 47 / 16 / 13 分钟，
  批量 object +283/+1,336/+404/+340，content +1,940/+4,512/+3,830/+2,845。
  提交频率明显高于 07:42–09:28 的 106 分钟停滞期。
- 判断：**索引管线已进入稳定推进状态**；object 7,909 / expected 15,658（约 50.5%），
  content 91,679。唯一未变化的是 heavy 4,097，重分析/VLM 从未消费。### §17.68 11:09 CST — 第五轮双平面提交（object 8,452 / content 94,035）；heavy 仍 4,097

- 提交：`object-index/meta.json` **11:03:30**、`opstamp=133642`、**9 段**（10:44 为 7 段）、
  `max_doc_sum=8452`（+543）；
  `content-index/meta.json` **11:03:38**、`opstamp=745972`、**16 段**（10:44 为 17 段，伴随 merge）、
  `max_doc_sum=101514`、`deletes_sum=7479` → 可见 **94,035**（净增 2,356）。
- `doctor` 11:09：`object_docs=8452`、`content_docs=94035`、`pending=0`、**`heavy=4097`**、
  `files=8450`、`expected=15658`、`skipped=136`、`hashes=25892c/0r`、`offline=no`；
  `generations object=11856 content=11837`。
- `hashes` 10:52 25,525 → 11:09 **25,892**（+367，约 21/min；其中 10:52→10:57 为 +95）。
- 资源 11:09：indexd Private **1,886.5 MB**、WS **1,735.6 MB**、CPU 66,901.7 s
  （10:57 66,591.3 → +310.4 s / 12 分钟，约 **0.43 核平均**）；内存较 10:52 回落 0.3 MB，
  无累积增长。GUI 233.7/203.8 MB、243.7 s；queryd 116.0/110.7 MB、3,369.4 s；
  `personal-searchd` 2.2/21.7 MB。`llama-server`/`llama-cli` 仍不存在。
- 日志：`indexd.log` 11:10:05 为 **441,888 B**（10:40:50 轮转后重新增长）；
  `indexd-history.log` 末行 11:09:18。`lane.asr` 单对象 0.60–1.30 s，
  `light.build_docs` 2.51–6.63 s。
- fan-out `cues=0` 累计 **4,710 条**（10:34 4,331 → 35 分钟 +379，约 10.8/min），
  仍 100% 为 `keyframes=8 cues=0`，无任何非零 cues 样本。
- 磁盘：C 23.45 GiB、D 39.39 GiB（10:52 39.42，−0.03）、Z 1,991.72 GiB。
- 提交节奏：09:28 → 10:15 → 10:31 → 10:44 → 11:03，间隔 47/16/13/**19** 分钟。
- 判断：**双平面持续稳定推进**，object 8,452 / expected 15,658（约 **54.0%**）。
  heavy 4,097 自 09:28 起持续 **1 小时 41 分** 零变化，仍为唯一硬阻塞。### §17.69 11:23 CST — 提交间歇拉长至 20 分钟，但哈希仍在推进；object 平面暂未前进

- `doctor` 11:23：`object_docs=8452`、`content_docs=94035`、`pending=0`、**`heavy=4097`**、
  `files=8450`、`expected=15658`、`skipped=136`、`hashes=26186c/0r`、`offline=no`；
  `generations object=11856 content=11837`（与 11:09 完全相同）。
- `meta.json` 仍停留在 **11:03:30 / 11:03:38**：object 9 段 `max_doc=8452`；
  content 16 段 `max_doc=101514`、`deletes=7479`、可见 94,035。距上轮已 **20 分钟未提交**，
  超过此前 13–19 分钟的间隔区间。
- `hashes` 11:09 25,892 → 11:23 **26,186**（+294，约 **21/min**），说明哈希/身份阶段仍在消费，
  只是尚未跨到提交批次边界；`files`/`object_docs` 因按提交批次刷新而保持不动。
- 资源 11:23：indexd Private **1,886.5 MB**、WS **1,735.7 MB**、CPU 67,180.4 s
  （11:09→11:23 +278.7 s，约 **0.33 核平均**）；GUI 233.7/203.8 MB、243.8 s；
  queryd 116.2/110.9 MB、3,376.7 s。内存曲线完全平坦。
- 日志末行 11:23:18；`light.build_docs` 出现单对象 **11.27 s**（bytes=0），
  `light.identity` 48–122 ms；fan-out `cues=0` 累计 **4,861 条**（11:09 4,710，+151）。
- 磁盘：C 23.52 GiB（+0.07）、D 39.40 GiB、Z 1,991.72 GiB。
- 判断：本轮为**批内累积期**而非停滞，判断依据是 `hashes` 稳定增长 + 日志持续输出；
  但 20 分钟已接近历史合并期上限，下一轮若仍无提交需升级为疑似停滞。### §17.70 11:37–11:42 CST — 34 分钟批内累积后 object 单批 +1,000（9,452）；content 平面滞后 39 分钟

- 11:23→11:37 期间 object/content **均无提交**，累计 **34 分钟**（09:28→10:15 曾出现 47 分钟，
  故未超出历史最长，但显著高于近期 13–19 分钟区间）。
- 批内证据：`hashes` 11:23 26,186 → 11:37 **26,509**（+323，约 23/min），日志持续输出；
  `light.build_docs` 在 11:36 集中出现 4.19 / 4.47 / 7.31 / 7.45 / 9.31 / 9.62 s 的长耗时对象，
  与批尾大文件集中处理吻合。
- **11:38:01 object 提交**：`opstamp=135646`、9→**11 段**、`max_doc_sum=9452`（+1,000）、
  deletes=0 → 可见 **9,452**。批量恰为 1,000，与 06:12 / 08:39 / 09:19 的 +1,000 步长一致，
  可判定 object 平面按 1,000 doc 批次提交。
- content 平面此时仍停在 **11:03:38**（`opstamp=745972`、16 段、可见 94,035），
  滞后 object 提交 **35 分钟**；11:42 复查仍未前进，滞后达 **39 分钟**。
- `doctor` 11:42：`object_docs=9452`、`content_docs=94035`、`pending=0`、**`heavy=4097`**、
  `hashes=26509`、`offline=no`；progress 9,452 / 15,658 ≈ **60.4%**。
- 资源 11:42：indexd Private **1,886.5 MB**、WS **1,736.0 MB**、CPU 67,629.7 s
  （11:23→11:42 +449.3 s / 19 分钟，约 **0.39 核平均**）；GUI 233.7 MB、244.0 s；
  queryd 116.2/111.6 MB、3,386.0 s。全程无内存增长。
- 磁盘：C 23.52 GiB、D 39.41 GiB、Z 1,991.72 GiB。fan-out `cues=0` 累计 **5,078 条**。
- 判断：object 平面健康（稳定 1,000/批）；**content 平面再次出现落后于 object 的窗口**
  （本次 39 分钟），与 KI-19 的“双平面不同步”属同一类现象，但尚未达到 07:42–09:28 的 106 分钟冻结级。### §17.71 11:55 CST — content 平面滞后扩大至 52 分钟；object 仍为 11:38 批次

- `meta.json`：object 仍 **11:38:01**（`opstamp=135646`、11 段、9,452）；
  content 仍 **11:03:38**（`opstamp=745972`、16 段、可见 94,035）。content 距上次提交已 **52 分钟**。
- `doctor` 11:55：`object_docs=9452`、`content_docs=94035`、`pending=0`、**`heavy=4097`**、
  `files=8450`、`expected=15658`、`hashes=26862c/0r`、`offline=no`；
  `generations object=11857 content=11837`（object +1，content 不变）。
- `hashes` 11:37 26,509 → 11:55 **26,862**（+353，约 **20/min**），哈希阶段持续消费。
- 资源 11:55：indexd Private **1,886.5 MB**、WS **1,736.1 MB**、CPU 67,975.8 s
  （11:42→11:55 +346.1 s / 13 分钟，约 **0.44 核平均**）；GUI 233.7 MB、244.2 s；
  queryd 116.3/111.7 MB、3,393.6 s。内存自 10:44 起稳定在 1,886±0.5 MB。
- 日志尾部仍为 `light.build_docs`/`light.identity` 与 fan-out WARN 交替，
  无 commit/merge/error 行（说明提交不写 INFO 日志，无法从日志判定提交时机，只能靠 meta.json）。
- 磁盘：C 23.54 GiB、D 39.41 GiB、Z 1,991.72 GiB。
- 判断：**content 滞后已进入需要重点观察的区间**（52 分钟，历史冻结为 106 分钟）。
  当前轻量流水线仍在推进（hashes 增长），因此尚未定性为冻结，但已满足“疑似重现 KI-19”的前置条件。### §17.72 12:08 CST — content 滞后 65 分钟；indexd 内存 +37 MB；视频处理速率跃升

- `meta.json`：object **11:38:01**（`opstamp=135646`、11 段、9,452）；content **11:03:38**
  （`opstamp=745972`、16 段、可见 94,035）。content 距上次提交 **65 分钟**，已超过本轮任何间隔。
- `doctor` 12:08：`object_docs=9452`、`content_docs=94035`、`pending=0`、**`heavy=4097`**、
  `files=8450`、`hashes=27129`、`offline=no`；`generations object=11857 content=11837`。
- `hashes` 11:55 26,862 → 12:08 **27,129**（+267，约 **20.5/min**），哈希阶段仍稳定。
- 资源 12:08：indexd Private **1,923.2 MB**、WS **1,772.8 MB**、CPU 68,261.6 s
  （11:55→12:08 +285.8 s，约 **0.37 核平均**）。**Private 较 11:55 增加 36.7 MB**，
  是 10:44 以来第一次明显上升；同期无新段文件、`.managed.json` 仍为 11:03:38，
  推测为批内缓冲/待提交数据增长，需下一轮确认是否回落。
- 视频处理速率变化：fan-out `cues=0` 11:42 5,078 → 12:08 **6,086**（+1,008 / 26 分钟，
  约 **38.8/min**），显著高于 10:34→11:09 的 10.8/min，说明当前正在集中处理视频类对象。
- 磁盘：C 23.53 GiB、D 39.41 GiB、Z 1,991.72 GiB。GUI 233.7 MB、244.3 s。
- 判断：轻量流水线吞吐处于本会话高位；**content 提交滞后 65 分钟**成为当前首要观察点。### §17.73 12:22 CST — 双平面同步提交闭合 content 滞后（object 10,443 / content 95,976）

- 提交：`object-index/meta.json` **12:15:56**、`opstamp=137638`、11→**7 段**（merge）、
  `max_doc_sum=10443`（+991）；
  `content-index/meta.json` **12:15:49**、`opstamp=749858`、16→**18 段**、
  `max_doc_sum=103455`、`deletes_sum=7479` → 可见 **95,976**（净增 1,941）。
- 结论：11:03→12:15 的 content 滞后窗口（**72 分钟**）在本次同步提交后闭合，
  与 07:42–09:28 的 106 分钟冻结属同类但更短；**两平面可以恢复同步**。
- `doctor` 12:22：`object_docs=10443`、`content_docs=95976`、`pending=0`、**`heavy=4097`**、
  `files=10441`、`expected=15658`、`hashes=27410`、`offline=no`；
  `generations object=11858 content=11838`。进度 10,443 / 15,658 ≈ **66.7%**。
- `hashes` 12:08 27,129 → 12:22 **27,410**（+281，约 20/min）。
- 资源 12:22：indexd Private **1,917.4 MB**（12:08 1,923.2，**回落 5.8 MB**）、
  WS 1,767.2 MB、CPU 68,579.9 s（+318.3 s / 14.5 分钟，约 **0.37 核**）。
  内存上升后随提交部分释放，暂不构成单调增长。
- fan-out `cues=0` 12:08 6,086 → 12:22 **6,228**（+142 / 14 分钟，约 10.1/min），
  速率回落，与 12:08 的 38.8/min 峰值对应一波视频集中处理。
- 磁盘：C 23.53 GiB、D 39.38 GiB（−0.03）、Z 1,991.72 GiB。GUI 233.7 MB、244.5 s；
  queryd 117.6/112.0 MB、3,409.0 s。
- 判断：管线恢复“双平面同步 + 合并”节奏；heavy 4,097 已持续 **2 小时 47 分**，仍零消费。### §17.74 12:36 CST — 新批次累积中；indexd 内存呈锯齿（1,886→1,923→1,917→1,923）

- `meta.json` 仍为 **12:15:56 / 12:15:49**，距本轮回读 **21 分钟**未提交；
  object 7 段 10,443；content 18 段、`max_doc=103455`、可见 95,976。
- `doctor` 12:36：`object_docs=10443`、`content_docs=95976`、`pending=0`、**`heavy=4097`**、
  `files=10441`、`hashes=27621`、`offline=no`；`generations` 与 12:22 相同。
- `hashes` 12:22 27,410 → 12:36 **27,621**（+211，约 **15/min**），较前几轮略降。
- 资源 12:36：indexd Private **1,923.2 MB**、WS 1,773.1 MB、CPU 68,873.8 s
  （+293.9 s / 14 分钟，约 **0.35 核**）。内存轨迹：
  10:44 1,886.2 → 12:08 1,923.2 → 12:22 1,917.4 → 12:36 1,923.2，
  **呈 ±6 MB 锯齿**，与 1,000 doc 批次的缓冲—提交周期吻合，未见单调增长。
- fan-out `cues=0` 12:22 6,228 → 12:36 **6,353**（+125 / 14 分钟，约 8.9/min）。
- 磁盘：C 23.54 GiB、D 39.38 GiB、Z 1,991.72 GiB。GUI 233.7 MB、244.7 s；
  queryd 116.9/111.4 MB、3,416.4 s。
- 判断：正常批内累积；heavy 4,097 已持续 **3 小时 01 分**。### §17.75 12:51 CST — 35 分钟无提交，哈希速率降至 12/min；内存回落至基线

- `meta.json` 仍为 **12:15:56 / 12:15:49**，未提交 **35 分钟**；object 10,443 / content 95,976 不变。
- `doctor` 12:51：`object_docs=10443`、`content_docs=95976`、`pending=0`、**`heavy=4097`**、
  `files=10441`、`hashes=27806`、`offline=no`。
- 哈希速率趋势（每轮增量）：11:09 +367 / 11:23 +294 / 11:37 +323 / 11:55 +353 /
  12:08 +267 / 12:22 +281 / 12:36 +211 / 12:51 **+185**（约 12.3/min），**逐轮递减**，
  符合“剩余对象体积更大、单文件哈希耗时更长”的尾部特征。
- 资源 12:51：indexd Private **1,886.5 MB**（12:36 1,923.2，**回落 36.7 MB**，
  回到 10:44 基线）、WS 1,736.5 MB、CPU 69,200.2 s（+326.4 s / 15 分钟，约 **0.36 核**）。
  内存锯齿再次确认：峰值 1,923.2 → 基线 1,886.5，落差 36.7 MB，与批次缓冲吻合。
- fan-out `cues=0` 12:36 6,353 → 12:51 **6,467**（+114 / 15 分钟，约 7.6/min）。
- 磁盘：C 23.53 GiB、D 39.38 GiB、Z 1,991.72 GiB。GUI 233.7 MB、244.8 s；
  queryd 116.7/111.3 MB、3,423.8 s。
- 判断：尾部处理阶段，提交间隔拉长属预期；heavy 4,097 已持续 **3 小时 16 分**。### §17.76 13:06 CST — object 13:01 再提交 +1,000（11,443）；content 又滞后 45 分钟

- 提交：`object-index/meta.json` **13:01:32**、`opstamp=139642`、7→**9 段**、
  `max_doc_sum=11443`（+1,000）；content 仍 **12:15:49**（`opstamp=749858`、18 段、95,976），
  距 object 提交已 **45 分钟**。
- `doctor` 13:06：`object_docs=11443`、`content_docs=95976`、`pending=0`、**`heavy=4097`**、
  `files=10441`（**未随 object 刷新**）、`hashes=28147`、`offline=no`；
  `generations object=11859 content=11838`。进度 11,443 / 15,658 ≈ **73.1%**。
- **修正 §17.75 的判断**：哈希速率并非单调下降——12:51 +185 后本轮回升 **+341 / 15.5 分钟
  （约 22/min）**。速率随批次内文件体积波动，不能据此推断尾部收敛。
- 资源 13:06：indexd Private **1,886.5 MB**、WS 1,736.5 MB、CPU 69,495.2 s
  （+295.0 s / 15.5 分钟，约 **0.32 核**）；内存保持基线，锯齿峰值仅出现在批内。
- fan-out `cues=0` 12:51 6,467 → 13:06 **6,625**（+158 / 15.5 分钟，约 10.2/min）。
- 磁盘：C 23.53 GiB、D 39.39 GiB、Z 1,991.72 GiB。GUI 233.7 MB、244.9 s；
  queryd 117.3/112.6 MB、3,432.4 s。
- 判断：object 稳定 1,000/批；`files` 字段明显滞后于 `object_docs`（10,441 vs 11,443），
  属计数器刷新口径问题（见 KI-16 关联）。heavy 已持续 **3 小时 31 分**。
### §17.77 13:22–13:25 CST — content 滞后扩大到 70 分钟；ASR 车道活跃；fan-out cues=0 累计 6,797

- 提交：object 仍 **13:01:32**（`opstamp=139642`、9 段、11,443）；content 仍 **12:15:49**
  （`opstamp=749858`、18 段、max_doc 103,455 − 删除 7,479 = 可见 95,976）。
  content 距上次提交 **66 分钟（13:22）→ 70 分钟（13:25）**，object 已提交 **21→24 分钟**。
- `doctor` 13:22：`object_docs=11443`、`content_docs=95976`、`pending=0`、**`heavy=4097`**、
  `files=10441`、`hashes=28428`、`offline=no`；13:24:36 复核 `hashes=28457`
  （**+29 / 2.6 分钟，约 11.2/min**）。进度 11,443 / 15,658 ≈ **73.1%**。
- `generations object=11859 content=11838`（13:22），两平面 generation 差 21，与可见计数差一致。
- 资源 13:22：indexd Private **1,890.2 MB**（+3.7 MB）、WS 1,740.2 MB、
  CPU 69,852.6 s（+357.4 s / 16 分钟，约 **0.37 核**）。
  13:25 复核：Private **1,923.2 MB**、WS 1,773.2 MB、CPU 69,908.6 s
  （13:06→13:25 +413.4 s / 19 分钟，约 **0.36 核**），Private 回到锯齿峰值。
- **新观测（正向）**：`lane.asr` 在 13:24–13:25 持续产出计时记录
  （`ps_index_timing phase="lane.asr"`，bytes 2.3–38.4 MB，micros 0.19–3.26 s），
  说明音频/语音车道正在实际处理对象，而非空转。
- fan-out `cues=0` 12:51 6,467 → 13:06 6,625 → 13:22 6,773 → **13:25 6,797**
  （+24 / 3 分钟）；历史日志全量统计：fan-out 行 **6,797** 条，`cues!=0` **0** 条，
  即自会话开始以来字幕抽取成功率恒为 **0%**。
- 磁盘：C **23.36 GiB**、D 39.41 GiB、Z 1,991.72 GiB。注意 C 由 13:22 的 23.53 GiB
  降至 23.36 GiB（−0.17 GiB / 3 分钟），staging 位于 D，C 侧变动来源待查（暂记为观测，不作结论）。
- GUI 233.7 MB / 245.0 s；queryd 114.9 MB / 3,442.5 s；searchd 2.2 MB / 0.0 s；
  `llama-server` / `llama-cli` 仍不存在。
- 判断：object 稳定 1,000/批；content 滞后窗口从 45 分钟继续扩大到 **70 分钟**，尚未闭合；
  `files` 仍滞后 `object_docs` **1,002**；heavy 4,097 已持续 **3 小时 57 分**（09:28→13:25）。
- 采样器：`resource_loop.ps1`(48268)、`window_watch.ps1`(77808)、
  `log_preserve_resume.ps1`(92420) 存活；`heavy_counter.ps1`(101772)、
  `query_probe_loop_utf8bom.ps1`(99116) 仍为退出状态，本轮未重启（测量缺口保留）。
### §17.78 13:41 CST — 双平面于 13:38:12 同步提交；content 一次补齐 +4,843，滞后窗口闭合（83 分钟）

- **提交事件**：`object-index/meta.json` 与 `content-index/meta.json` 同为 **13:38:12**，
  这是本会话第二次双平面同步提交（上一次 12:15:49/56）。
  - object：`opstamp=141605`、9→**10 段**、`max_doc_sum=12419`（11,443 → +976）、deletes 0。
  - content：`opstamp=759558`、18→**16 段**（merge 合并）、`max_doc_sum=108298`（103,455 → +4,843）、
    deletes 7,479、**可见 100,819**（95,976 → +4,843）。
- KI-19 窗口闭合：content 上次提交 12:15:49 → 本次 13:38:12，滞后窗口 **82.4 分钟**；
  object 13:01:32 → 13:38:12 相隔 36.7 分钟。至此“文件名可搜、正文/语义不可搜”的不一致解除。
- `doctor` 13:41:37：`object_docs=12419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=28836`、`offline=no`；
  `generations object=11861 content=11840`（16 分钟内各 +2，处理速率约 **7.5 对象/分钟**）。
- **`files` 计数器已追上**：10,441 → **12,417**，与 `object_docs=12,419` 仅差 **2**
  （此前差值 1,002）。说明该字段按批次刷新，低频观测会看到长时间滞后，属口径/刷新问题而非丢文档。
- 进度：12,419 / 15,658 ≈ **79.3%**。哈希 13:24 28,457 → 13:41 **28,836**
  （+379 / 17 分钟，约 **22.3/min**）。
- 资源 13:41：indexd Private **1,923.4 MB**（13:25 1,923.2，基本持平，仍处锯齿峰值）、
  WS 1,773.4 MB、CPU 70,266.9 s（13:25→13:41 +358.3 s / 16 分钟，约 **0.37 核**）。
  GUI 233.7 MB / 245.2 s；queryd 116.5 MB / 3,450.8 s；searchd 2.2 MB / 0.0 s。
- fan-out `cues=0` 13:25 6,797 → 13:41 **6,962**（+165 / 16 分钟，约 10.3/min）。
  **新增错误形态**（13:40:40 UTC+8）：`channel element 0.0 duplicate / Error while decoding
  stream #0:1: Invalid data`（AAC 音频解码失败），与既有 `Output file does not contain any stream`
  并存，均归入 KI-18。
- 磁盘：C 23.37 GiB、D 39.40 GiB、Z 1,991.72 GiB（C 侧止跌，与上轮 23.36 基本持平）。
- heavy 4,097 已持续 **4 小时 13 分**（09:28→13:41），仍零消费。
- 采样器：48268 / 77808 / 92420 存活，`resources.csv` 13:41:24、`window-watch-4.csv` 13:41:49
  仍在更新；99116、101772 仍退出（测量缺口，未重启）。
### §17.79 13:57 CST — 13:38 提交后进入新批次累积，19 分钟未提交；内存回落基线与批次周期一致

- 提交状态：object/content 均仍为 **13:38:12**，未推进 **19 分钟**；object 12,419、content 100,819 不变。
- `doctor` 13:57：`object_docs=12419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=29174`、`offline=no`；
  `generations object=11861 content=11840` —— 与 13:41 **完全相同**，16 分钟内无 generation 前进，
  说明处于单批次累积期而非停顿（hashes 仍在增长）。
- 哈希 13:41 28,836 → 13:57 **29,174**（+338 / 16 分钟，约 **21.1/min**）。
- 资源 13:57：indexd Private **1,886.7 MB**（13:41 1,923.4，**回落 36.7 MB 到基线**）、
  WS 1,736.9 MB、CPU 70,608.4 s（+341.5 s / 16 分钟，约 **0.36 核**）。
  这与“1,000 对象批次缓冲释放”周期再次吻合：峰值 1,923.x → 基线 1,886.x，落差固定约 36.7 MB。
- fan-out `cues=0` 13:41 6,962 → 13:57 **7,124**（+162 / 16 分钟，约 10.1/min）。
- 磁盘：C 23.38 GiB、D 39.39 GiB、Z 1,991.72 GiB。
- GUI 233.7 MB / 245.3 s；queryd 116.8 MB / 3,458.6 s；searchd 2.2 MB / 0.0 s；
  `llama-server` / `llama-cli` 不存在；`llama` 相关内存占用为 0，后台仅 4 个业务进程。
- heavy 4,097 已持续 **4 小时 29 分**（09:28→13:57）。
- 判断：正常批内累积；object 每批约 1,000，content 批量更大（约 4,800/批），
  因此 content 提交频率低但单次增量大，这是双平面错位的主要成因。
### §17.80 14:12 CST — 34 分钟未提交；hashes 仍线性增长，generations 停在批次边界

- object/content 均仍 **13:38:12**，未推进 **34 分钟**；12,419 / 100,819 静止。
- `doctor` 14:12：`object_docs=12419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=29465`、`offline=no`；
  `generations object=11861 content=11840` —— 连续三轮（13:41 / 13:57 / 14:12）完全不变。
- 哈希：13:57 29,174 → 14:12 **29,465**（+291 / 15 分钟，约 **19.4/min**），
  增速较上轮 21.1/min 略降，但保持线性，说明仍在处理对象而非死锁。
- **口径确认**：`generations` 不是按对象递增，而是按批次/代际推进——13:22→13:41 因一次提交 +2，
  之后累积期一直不变。因此不能用 generations 判断实时吞吐，只能用 hashes 与提交时间。
- 资源 14:12：indexd Private **1,886.7 MB**（与 13:57 完全相同，基线稳定）、
  WS 1,737.3 MB、CPU 70,939.1 s（+330.7 s / 15 分钟，约 **0.37 核**）。
- fan-out `cues=0` 13:57 7,124 → 14:12 **7,263**（+139 / 15 分钟，约 9.3/min）。
- 磁盘：C 23.37 GiB、D 39.40 GiB、Z 1,991.72 GiB（C 侧稳定，上轮 −0.17 GiB 未复现）。
- GUI 233.7 MB / 245.4 s；queryd 116.8 MB / 3,467.6 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **4 小时 44 分**。
- 判断：进入较大批次或大文件尾部；若 15 分钟后仍无提交，将按 KI-19 记录为“提交间隔 >50 分钟”。
### §17.81 14:27 CST — object 14:15:58 再提交 +1,000（13,419，12 段）；content 再次滞后 37 分钟

- 提交：`object-index/meta.json` **14:15:58**、`opstamp=143609`、10→**12 段**、
  `max_doc_sum=13419`（12,419 → +1,000）；content 仍 **13:38:12**（`opstamp=759558`、16 段、100,819）。
  object 距上次提交 37.8 分钟，本次批次规模恢复到标准 1,000。
- `doctor` 14:27：`object_docs=13419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=29731`、`offline=no`；
  `generations object=11862（+1）content=11840（不变）`。
- **`files` 再次滞后**：仍为 12,417，而 `object_docs=13,419`，差值又回到 **1,002**。
  与 §17.78 的“追上后又拉开”对照，确认 files 字段只在特定时机刷新，滞后恒为一个批次。
- 进度：13,419 / 15,658 ≈ **85.7%**。哈希 14:12 29,465 → 14:27 **29,731**
  （+266 / 15 分钟，约 **17.7/min**）。
- 资源 14:27：indexd Private **1,889.4 MB**（+2.7，基线附近）、WS 1,740.1 MB、
  CPU 71,278.2 s（+339.1 s / 15 分钟，约 **0.38 核**）。
- fan-out `cues=0` 14:12 7,263 → 14:27 **7,404**（+141 / 15 分钟，约 9.4/min）。
- 磁盘：C 23.37 GiB、D 39.41 GiB、Z 1,991.72 GiB。
- GUI 233.7 MB / 245.4 s；queryd 116.9 MB / 3,475.5 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **4 小时 59 分**（09:28→14:27），即将满 5 小时。
- 判断：object 提交节奏约 37–38 分钟/批（受大文件影响），content 按更大批量、更低频率提交，
  两平面错位属结构性设计现象，已稳定复现 4 次（11:03 / 12:15 / 13:38 / 当前）。
### §17.82 14:42 CST — fan-out 速率骤升至 58.9/min（视频密集批）；content 滞后扩大到 64 分钟

- 提交：object 仍 **14:15:58**（13,419、12 段），未推进 **26 分钟**；content 仍 **13:38:12**，
  至 14:42 已滞后 **64 分钟**。
- `doctor` 14:42：`object_docs=13419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=30014`、`offline=no`；
  `generations object=11862 content=11840`（均未变化）。
- 哈希：14:27 29,731 → 14:42 **30,014**（+283 / 15 分钟，约 **18.9/min**），线性、无停滞。
- **fan-out 骤升**：`cues=0` 14:27 7,404 → 14:42 **8,287**（+883 / 15 分钟，约 **58.9/min**），
  是上轮 9.4/min 的 **6.3 倍**。与 12:08 那次 +38.8/min 同类，说明当前批次以视频为主，
  每对象 8 关键帧 fan-out 触发多次字幕抽取尝试。
- 资源 14:42：indexd Private **1,886.7 MB**（回落基线，−2.7）、WS 1,737.4 MB、
  CPU 71,578.1 s（+299.9 s / 15 分钟，约 **0.33 核**，为近几轮最低）。
- 磁盘：C 23.38 GiB、D 39.40 GiB、Z 1,991.72 GiB。
- GUI 233.7 MB / 245.6 s；queryd 116.9 MB / 3,484.7 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **5 小时 14 分**。
- 判断：视频密集批同时拉高 fan-out 尝试次数与单对象耗时；CPU 0.33 核说明 pipeline 未满载，
  瓶颈更可能在 ffmpeg 子进程/IO 等待而非 Rust 主循环。
### §17.83 14:57 CST — object 14:56:46 提交至 14,419（92.1%）；content 滞后 79 分钟；剩余约 1,239 对象

- 提交：`object-index/meta.json` **14:56:46**、`opstamp=145616`、12→**11 段**（发生 merge）、
  `max_doc_sum=14419`（13,419 → +1,000）；content 仍 **13:38:12**、16 段、100,819。
  content 滞后 **79 分钟**，为本次会话第二长窗口（最长 106 分钟，07:42–09:28）。
- `doctor` 14:57：`object_docs=14419`、`content_docs=100819`、`pending=0`、**`heavy=4097`**、
  `files=12417`、`hashes=30301`、`offline=no`；
  `generations object=11863（+1）content=11840`。
- 进度：**14,419 / 15,658 ≈ 92.1%**，剩余约 **1,239** 对象（按 1,000/批约 1–2 批）。
  哈希 14:42 30,014 → 14:57 **30,301**（+287 / 15 分钟，约 **19.1/min**）。
- fan-out 速率回落：`cues=0` 14:42 8,287 → 14:57 **8,460**（+173 / 15 分钟，约 **11.5/min**），
  从 58.9/min 的峰值恢复到常规水平，视频密集子批次已处理完。
- 资源 14:57：indexd Private **1,886.7 MB**（基线与峰值持平，未漏）、WS 1,737.4 MB、
  CPU 71,890.9 s（+312.8 s / 15 分钟，约 **0.35 核**）。
- 磁盘：C 23.37 GiB、D 39.38 GiB、Z 1,991.72 GiB。
- GUI 233.7 MB / 245.8 s；queryd 115.5 MB / 3,492.4 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **5 小时 29 分**。
- 判断：object 平面临近完成，但 content 平面仍停在 13:38（差 2,781 对象未投影），
  以及 heavy 队列 4,097 从未消费，意味着“进度 92%”不代表完整索引可用。
### §17.84 15:10 CST — 双平面 15:00:35/40 同步提交；content 补齐 +1,944，滞后窗口闭合（82.4 分钟）

- **提交事件**：object **15:00:35**、`opstamp=145830`、11→**13 段**、`max_doc_sum=14524`（+105）；
  content **15:00:40**、`opstamp=763453`、16→**15 段**、`max_doc_sum=110242`（+1,944）、
  deletes 7,479、**可见 102,763**（100,819 → +1,944）。
- KI-19 窗口闭合：content 13:38:12 → 15:00:40，滞后 **82.4 分钟**；本次两平面仅差 5 秒提交，
  与 12:15、13:38 两次一致，**错位—闭合周期稳定为 ~82 分钟**。
- `doctor` 15:10：`object_docs=14524`、`content_docs=102763`、`pending=0`、**`heavy=4097`**、
  `files=14522`（**再次追上，差 2**）、`hashes=30578`、`offline=no`；
  `generations object=11864（+1）content=11841（+1）`。
- 进度：**14,524 / 15,658 ≈ 92.8%**，剩余约 **1,134** 对象。
  哈希 14:57 30,301 → 15:10 **30,578**（+277 / 13 分钟，约 **21.3/min**）。
- 资源 15:10：indexd Private **1,901.1 MB**（+14.4，处于基线与峰值之间）、WS 1,752.2 MB、
  CPU 72,176.3 s（+285.4 s / 13 分钟，约 **0.37 核**）。
- fan-out `cues=0` 14:57 8,460 → 15:10 **8,591**（+131 / 13 分钟，约 10.1/min）。
- 磁盘：C 23.37 GiB、D 39.39 GiB、Z 1,991.72 GiB。
- GUI 233.7 MB / 245.9 s；queryd 116.5 MB / 3,500.2 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **5 小时 42 分**。
- 判断：双平面同步提交后，可见内容 102,763 / 对象 14,524，平均每对象约 7.07 条内容文档
  （含片段/OCR 分块）。剩余工作量主要在 object 侧 1,134 对象，但 heavy 仍未启动。
### §17.85 15:23 CST — 15:00 提交后 23 分钟累积；哈希速率回升至 25.5/min（剩余小文件批）

- 提交：object **15:00:35**、content **15:00:40**，均未推进 **23 分钟**；14,524 / 102,763 静止。
- `doctor` 15:23：`object_docs=14524`、`content_docs=102763`、`pending=0`、**`heavy=4097`**、
  `files=14522`、`hashes=30910`、`offline=no`；`generations 11864/11841` 不变。
- 哈希：15:10 30,578 → 15:23 **30,910**（+332 / 13 分钟，约 **25.5/min**），
  较上轮 21.3/min 回升，说明剩余对象平均体积较小（多为图片/短文件）。
- 资源 15:23：indexd Private **1,901.4 MB**（与 15:10 持平，未继续上行）、WS 1,752.5 MB、
  CPU 72,469.4 s（+293.1 s / 13 分钟，约 **0.38 核**）。
- fan-out `cues=0` 15:10 8,591 → 15:23 **8,746**（+155 / 13 分钟，约 11.9/min）。
- 磁盘：C 23.37 GiB、D 39.40 GiB、Z 1,991.72 GiB（均稳定）。
- GUI 233.7 MB / 246.2 s；queryd 116.6 MB / 3,506.6 s；searchd 2.2 MB；无 llama 进程。
- heavy 4,097 已持续 **5 小时 55 分**（09:28→15:23）。
- 进度仍 14,524 / 15,658 ≈ **92.8%**，剩余约 1,134 对象未提交。

### §17.86 15:36–15:43 CST — 扫描阶段闭环（files+skipped=expected_total，↻no）；15:36:24 双平面同步提交；llama-server 首次出现（Q4_K_M + mmproj Q8_0）；heavy 哨兵语义更正

- **扫描阶段已走完**：15:36 起 `#6 ↻no`，`doctor` 的 `heavy-pending` reconcile 告警消失；
  `files 15,522 + skipped 136 = 15,658 = expected_total`，三者完全闭合。此后不再有新的 fan-out 告警。
- **15:36:24 双平面同步提交**：object `opstamp=147972`、18 段、`max_doc_sum=15,548`、deletes 24、可见 **15,524**；
  content `opstamp=766222`、14 段、`max_doc_sum=110,761`、deletes 7,118、可见 **103,643**；
  `generations 11889/11866`。
- **15:43:07 第二次提交（间隔 6 分 43 秒）**：object `opstamp=148292`、18→**17 段**（发生 merge）、
  `max_doc_sum=15,603`、deletes 79、可见 **15,524**（不变）；content `opstamp=768746`、14→**21 段**、
  `max_doc_sum=111,260`、deletes 7,438、可见 **103,822**（+179）。`generations 11941/11918`（两平面各 +52）。
- **object 的 +55 与 deletes +55 相等**：可见数不变而 `max_doc_sum` 上升，说明该阶段是**替换式更新**
  （caption/BGE 回填重写同一对象的文档），不是新增对象。object 平面在 15:36 之后已不再增长。
- **进度口径（重要）**：`doctor` 报 `object_docs=15,524`、`files=15,522`。
  - 以 `expected_total=15,658` 为分母 → **99.1%**（含 136 个 skipped，因而永远到不了 100%）；
  - 以实际需索引的 `files=15,522` 为分母 → **100.0%**，且 object 比 files 多 2 条。
  这正是 KI-16 所述口径缺陷的又一实例：**分母混入 skipped、且 object 比 files 多 2**。
  15:43 时 `doctor` 的 `content_docs=103,817` 比 `meta.json` 可见 103,822 少 5，属于状态投影瞬时滞后。
- **llama-server 首次出现**（15:33:12 启动、pid 7196）：
  `-m models\vlm\Qwen3.5-0.8B-Q4_K_M.gguf --mmproj models\vlm\mmproj-Q8_0.gguf --port 54369 --host 127.0.0.1
  -t 4 --threads-batch 4 -c 8192 --no-webui -np 1 --threads-http 1 --ctx-checkpoints 0 --cache-ram 0`。
  由此**确认量化方案 = 语言主干 Q4_K_M + 视觉投影 Q8_0**，与既有文档一致；线程上限 4、单并发、上下文 8192。
- **重模型确在工作**：15:36 `lane.vlm` 单次 **1.25–2.29 s**，同一 `object_id` 连续出现 3–5 次调用；
  同期 `heavy.video` **17.13 s**、`heavy.photo` **2.58–5.74 s**。15:43 窗口内 `lane.vlm` 278 次、
  `heavy.photo` 54 次。**同一对象重复调用 VLM** 应作为后续去重/幂等审计项。
- **ASR 与 fan-out 同时收尾**：`lane.asr` 累计 **9,064** 次，最后一次 15:33:09；
  `cues=0` 累计 **8,848**，最后一次 15:33:08，此后 10 分钟无新增，视频扇出阶段已结束。
- 资源 15:43：indexd Private **1,903.3 MB** / WS 1,753.4 MB / CPU 72,927.2 s（+154.3 s / 7 分钟 ≈ **0.37 核**）；
  **llama-server Private 1,298.8 MB / WS 1,048.2 MB / CPU 1,840.8 s**（7 分钟 +1,106.5 s ≈ **2.63 核**，逼近 −t 4 上限）；
  GUI 233.7 MB / 246.3 s；queryd 116.6 MB / 3,520.3 s；searchd 2.2 MB / 21.7 MB。
  **常驻 Private 合计约 3,555 MB（≈3.47 GiB）**，不含 OS 文件缓存。
- 磁盘：C 23.4 GiB、D 39.4 GiB、Z 1,991.7 GiB 可用（稳定）。
- 采样器：48268 / 77808 / 92420 存活；99116 / 101772 保持退出，测量缺口不变。
- 口径观察：`doctor` 报 `uptime_ms=223,311,796`（≈62.0 h），而 indexd 进程 StartTime 为今日 01:41:05（≈14.0 h），
  二者不一致，需确认 uptime 是否取自持久化基准而非本进程。
- **KI-17 更正声明（不改写 §17.77–§17.85 的历史读数）**：`heavy=4097` 是**饱和哨兵**，
  即 `HEAVY_QUEUE_CAP(4096) + 1`（`crates/ps-engine/src/lib.rs:10555` 的 `durable_heavy_pending()`；
  `ADR-HEAVY-001`、`ADR-GOV-001:294` 均明确记载）。它**不是待办数量**，也不能作为“零消费/停摆”的证据；
  上述小节的“heavy 已持续 X 小时未消费”应视为误读，原始读数保留以便对照。真实缺陷是
  **状态面无法暴露 heavy 的真实剩余量（只能给 ≥4,096 的下界）**，且 governor 决策日志自
  2026-11-01T20:05:33Z 起再无输出（已静默约 11.5 小时），调度决策不可观测。
  本轮 `heavy.video` / `heavy.photo` 计时记录实际存在，证明 heavy 车道在运行。
- 判断：**对象平面已完成**（15,524 稳定、扫描闭环、reconcile 消失），当前工作集中在 15:33 起启动的
  heavy 照片语义回填（content 平面仍在增长）。索引“完成”应以 content 平面稳定 + llama 按 TTL 卸载为判据，
  而不是 `heavy` 计数或设置页的百分比。

### §17.87 15:43–16:07 CST — object 平面静止于 15,524；content 每 ~3.5 分钟小批提交；llama-server 持续 3.0–3.3 核

- **object 平面已稳定**：15:43→16:07 共 24 分钟，`object_docs` 恒为 **15,524**，`files=15,522`、
  `hashes` 31,202→**31,336**（+134 / 23 分钟 ≈ **5.8/min**，较前期 19–25/min 明显下降，哈希接近收尾）。
  `↻no`、`offline=no`、`pending=0` 全程保持。
- **object 侧为纯替换式写入**：`max_doc_sum` 15,548→**15,806**（+258），deletes 24→**282**（+258），
  两者逐轮完全相等，可见数不变。即 heavy 回填在持续重写同一批对象文档，而非新增对象。
- **content 平面按小批推进**：15:49:02、15:52:51、15:56:37、15:59:08、16:03:05、16:06:54 六次提交，
  间隔约 **3.5 分钟**，每批 +50～+120 条；可见数 103,643→**104,341**（+698 / 24 分钟 ≈ **29/min**）。
  段数在 17–26 之间反复上升后 merge 回落（16:06:54 为 17 段），deletes 7,118→**8,445**。
- **merge/写放大仍在发生**：content 24 分钟内 deletes 增加 1,327，而可见数只增 698，
  说明大量文档被“写入—删除—重写”，与 KI-15 一致。
- **llama-server 资源轨迹**（pid 7196，15:33:12 启动）：
  - CPU：15:49 2,973.9 s → 15:52 3,667.6 → 15:56 4,375.8 → 15:59 4,819.8 → 16:03 5,579.5 → 16:06 **6,276.6 s**；
    分段速率 **3.0–3.5 核**，33.7 分钟平均约 **3.1 核**（`-t 4` 上限内）；
  - Private **1,295–1,300 MB**、WS **1,049–1,054 MB**，全程稳定，无增长趋势；
  - 截至 16:07 **未出现 TTL 卸载**（heavy 队列持续有活，符合预期）。
- **indexd**：Private **1,898.7–1,903.3 MB**、WS 1,750.8–1,754.5 MB 稳定；CPU 72,927.2→**73,418.5 s**
  （+491.3 s / 23.1 分钟 ≈ **0.35 核**）。
- **常驻 Private 合计 3,551 MB**（indexd 1,899 + llama 1,295 + GUI 233.7 + queryd 116.6 + searchd 2.2），
  GUI/queryd/searchd 全程无变化。
- **15:45–15:59 阶段耗时构成**（15 分钟窗口，各车道并行，故总和大于 wall）：
  `heavy.video` 42 次、均值 **12,712 ms**（合计 533.9 s）；`heavy.photo` 86 次、均值 **3,708 ms**（318.9 s）；
  `lane.photo_pipeline` 404 次、均值 1,960 ms（791.8 s）；`lane.vlm` 404 次、均值 **1,558 ms**（629.4 s）；
  `lane.ocr` 85 次、均值 1,413 ms（120.1 s）；`lane.clip` 85 次、均值 150 ms；
  `lane.bge` 127 次、均值 30.9 ms；`lane.picodet` 405 次、均值 104 ms；
  `light.build_docs` 86 次、均值 3,502 ms。
- **对 §17.86 “同一对象重复调用 VLM” 的限定**：本窗口 `lane.vlm=404` 而 `heavy.photo=86`，比例约 **4.7:1**，
  与 `lane.photo_pipeline` 次数完全一致。更可能是**一个相册/对象内含多张图片、每张各跑一次 VLM**，
  而非同一文件重复调用。是否属于重复计算，需按“对象内图片数”核对后才能定论，暂不作为缺陷结论。
- **可观测性缺口再次确认**：全量日志中除 `heavy.photo` / `heavy.video` 计时行外，
  **没有任何 heavy 队列诊断行**（`heavy` 相关非计时行 = 0）。`heavy=4097` 哨兵是唯一可见指标，
  无法判断剩余量或收敛时间，与 KI-17 更正一致。
- 采样瞬间未见 `ffmpeg`/`ffprobe` 进程（短视频扇出为短生命周期子进程，采样间隔可能错过）。
- 采样记录：`_tmp/e2e-measure/poll-1543.csv`（15:49–16:07，6 行；其中 15:58:09 一行 `↻` 字段因脚本编码问题为空，其余有效）。
- 判断：对象平面已完成且稳定，content 仍以约 29 docs/min 增长；当前瓶颈是 heavy 语义回填的吞吐，
  而非扫描或提交。索引何时“结束”仍无可观测判据，只能靠 content 停止增长 + llama 卸载推断。

### §17.88 16:07–16:16 CST — content 增速回落（35.7→9.7/min）；indexd 出现 +230 MB 合并瞬时峰值；单段删除集中度 21.7%

- 采样：16:08:12 content **104,378**；16:12:08 **104,518**（+140 / 3.9 分钟 ≈ **35.7/min**）；
  16:16:04 **104,556**（+38 / 3.9 分钟 ≈ **9.7/min**）。增速明显回落，object 恒为 **15,524**。
- **indexd 内存瞬时峰值**：Private 1,901.1 → **2,131.4**（+230.3 MB）→ 1,899.6 MB；
  WS 1,753.6 → **1,976.3** → 1,753.7 MB。峰值仅出现在 16:12 一次采样，随后完整回落，
  与 content 段数 21→22→30 的增长/合并节律吻合，判断为**合并（merge）临时缓冲**，非泄漏；
  但说明合并期存在约 230 MB 的额外峰值，需在资源预算中计入。
- **content 段级删除集中度**：最大段 `max_doc=39,209` 中 `num_deleted_docs=8,509`（**21.7%**），
  全局 deletes 8,493→**8,917**（24 分钟 +1,327）。删除几乎全部集中在单一段，
  意味着该段一旦重写将产生约 39k 文档的写放大（KI-15 的具体证据）。
  object 侧最大删除段为 `1,711 / 294`（17.2%）。
- **object 替换churn持续**：`max_doc_sum` 15,815→15,869（+54），deletes 291→345（+54），逐轮相等，可见数不变。
- 哈希 31,341→**31,370**（+29 / 8 分钟 ≈ **3.6/min**），已接近停滞。
- llama-server：CPU 6,531.6→7,272.8→**8,097.8 s**，分段 **3.14–3.50 核**；Private 1,298–1,300 MB、WS 1,051–1,054 MB。
- indexd CPU 73,439.9→**73,570.8 s**（+130.9 s / 7.9 分钟 ≈ **0.28 核**）。
- **08:00–08:16（16 分钟）车道计数**：`heavy.photo` 134、`heavy.video` 94、`lane.vlm` **875**、
  `lane.photo_pipeline` 875、`lane.ocr` 134、`lane.clip` 134、`lane.bge` 228、`light.build_docs` 134。
  `lane.vlm : heavy.photo ≈ 6.5:1`，进一步支持“对象内含多张图片”的解释。
- 磁盘：C 23.36 GiB、D 39.38 GiB、Z 1,991.72 GiB。queryd Private 116.8 MB（较 116.6 微增）。
- 判断：content 提交速率与 VLM 调用速率并不同步（VLM 约 55 次/分钟，content 仅 10–36 docs/分钟），
  说明 heavy 结果按批聚合后提交，单批可能累积较长时间；这解释了 content 平面“长时间不动、随后跳变”的 KI-19 现象。

### §17.89 16:16–16:30 CST — content 稳定推进（22/min）；llama 维持 3.17 核；C 盘开始以约 11 MB/min 消耗

- content 可见数：16:16:04 **104,556** → 16:17:21 104,562 → 16:21:22 104,648 → 16:25:22 104,719 → 16:29:23 **104,850**；
  13.3 分钟 +294 ≈ **22.1/min**。object 全程 **15,524**，`pending=0`、`↻no`、`offline=no`。
- object 替换churn继续：`max_doc_sum` 15,869→**15,968**（+99），deletes 345→**444**（+99），可见数不变。
- 哈希 31,370→**31,431**（+61 / 13.3 分钟 ≈ **4.6/min**）。
- indexd：Private **1,899.9–1,901.1 MB**、WS **1,754.5–1,755.5 MB**（16:12 的 2,131 MB 峰值已完全回落）；
  CPU 73,570.8→**73,819.9 s**（+249.1 s / 13.3 分钟 ≈ **0.31 核**）。
- llama-server：CPU 8,097.8→**10,623.2 s**（+2,525.4 s / 13.3 分钟 ≈ **3.17 核**）；
  Private 1,297.0–1,299.8 MB、WS 1,051.0–1,053.7 MB；仍未卸载。
- **磁盘开始消耗**：C 可用 23.36→**23.22 GiB**（−0.14 GiB / 13 分钟 ≈ **11 MB/min**），D 与 Z 基本不变。
  该增长发生在 content 索引所在卷，与 heavy 回填写入一致；按此速率 1 小时约 0.65 GiB，需持续观察。
- content 段数 21→21→32→18→23（反复 merge）；deletes 8,917→**9,511**（+594）而可见仅 +294，
  即约一半写入是重写/删除，写放大比例 ≈ **2:1**。
- **08:16–08:29（13 分钟）车道**：`heavy.photo` 61（均值 **3,971 ms**）、`heavy.video` 38（均值 **14,593 ms**）、
  `lane.vlm` 368（均值 **1,641 ms**，约 28 次/分钟）、`lane.ocr` 61（1,556 ms）、`lane.clip` 61（166 ms）、
  `lane.bge` 99（38.8 ms）、`lane.picodet` 368（108.8 ms）、`light.build_docs` 61（3,763 ms）。
  VLM 调用率较上一窗口（55/min）下降约一半，与 content 增速回落一致。
- **08:00–08:19 无任何 WARN/ERROR**（`cues=0` 类告警自 15:33 后未再出现）。
- queryd Private 116.8→**117.4 MB**（缓慢上升，13 分钟 +0.6 MB，暂不判定泄漏）；GUI 233.7 MB 不变。
- 判断：当前系统处于稳定的“VLM→BGE→提交”循环，吞吐约 2–3 个 heavy 对象/分钟，
  content 约 20 docs/分钟。索引结束仍无显式信号，只能靠 content 停止增长与 llama 卸载判定。

### §17.90 16:30–16:42 CST — object 索引整体合并（22→14 段，回收 495 删除）；合并峰值 2,269 MB

- content：16:30:31 **104,856** → 16:34:32 104,953 → 16:38:33 105,131 → 16:42:34 **105,185**；
  12 分钟 +329 ≈ **27.4/min**（其中 16:34→16:38 单段 +178，为一次聚合提交）。
- **object 索引发生整体 merge**：16:38 为 21 段、`max_doc_sum=16,044`、deletes 520、可见 15,524；
  16:42 **14 段**、`max_doc_sum=15,549`、deletes **25**、可见仍 15,524。
  `max_doc_sum` 与 deletes 均减少 **495**，即合并**回收了 495 条已删除文档**，段数 21→14。
  这是本轮第一次观察到 object 侧的实质回收（此前为 18→17、11→13 等小幅波动）。
- **合并内存峰值**：indexd Private 16:30 **2,001.6 MB** → 16:34 1,906.1 → 16:38 1,917.5 →
  16:42 **2,269.1 MB**；WS 1,772.7→**2,040.3 MB**。峰值出现在合并提交同刻，
  较常态基线 1,900 MB 高约 **370 MB**。此前 16:12 的 2,131 MB 峰值同样对应合并。
- 结论：**合并瞬时内存 = 基线 +370～430 MB**，若按 8 GB 机型预算需预留至约 2.3 GB 峰值。
- llama-server：CPU 10,856.5→**13,134.0 s**（+2,277.5 / 12 分钟 ≈ **3.16 核**）；Private 1,296.4–1,298.8 MB。
- indexd CPU 73,836.0→**74,075.8 s**（+239.8 / 12 分钟 ≈ **0.33 核**）。
- 哈希 31,433→**31,495**（+62 / 12 分钟 ≈ **5.2/min**）。
- content 段数 18→19→27→24；deletes 9,575→**10,191**（+616）而可见 +329，写放大 ≈ **1.87:1**。
- 磁盘：C 23.22 GiB（稳定）、D 39.38 GiB、Z 1,991.72 GiB。
- 索引体积：object-index **65.1 MB / 158 文件**；content-index **199.7 MB / 109 文件**；`data` 合计 **391.6 MB**。
- 判断：object 合并完成后段数降至 14，为后续查询延迟改善提供基础；content 仍持续增长且尚未合并回收。

### §17.91 16:43–16:55 CST — 合并后内存回落至基线；content 稳定 +26/min；heavy 混合吞吐 5 照片 + 3 视频/分钟

- 合并峰值在 16:43:37 已完全释放：indexd Private **2,269.1 → 1,900.7 MB**，WS 2,040.3 → 1,756.0 MB，
  随后稳定在 **1,899.5–1,912.8 MB**。确认 370 MB 峰值属于一次性合并缓冲，不是泄漏。
- content：105,217 → 105,353 → 105,473 → **105,532**；12.1 分钟 +315 ≈ **26.0/min**。
- object：全程 15,524；`max_doc_sum` 15,558→**15,655**（+97），deletes 34→**131**（+97），
  合并后继续以 1:1 比例替换（每 4 分钟约 +32 条重写）。
- llama-server：CPU 13,321.8→**15,594.0 s**（+2,272.2 / 12.1 分钟 ≈ **3.13 核**）；
  Private 1,296.1–1,299.8 MB、WS 1,049.9–1,053.9 MB；未卸载。
- indexd CPU 74,101.3→**74,345.1 s**（+243.8 / 12.1 分钟 ≈ **0.34 核**）。
- 哈希 31,502→**31,562**（+60 / 12.1 分钟 ≈ **5.0/min**）。
- content 段数 25→23→28→**16**（16:55 发生一次合并，段数减半）；deletes 10,223→**10,766**（+543），
  可见 +315，写放大约 **1.72:1**。
- **08:42–08:55（13 分钟）车道**：`heavy.photo` 67（均值 **3,984 ms**）、`heavy.video` 39（**13,417 ms**）、
  `lane.vlm` 386（**1,542 ms**，约 30 次/分钟）、`lane.ocr` 67（1,619 ms）、`lane.clip` 66（156 ms）、
  `lane.bge` 106（33.6 ms）、`lane.picodet` 387（105.8 ms）、`light.build_docs` 67（3,783 ms）。
- 吞吐折算：约 **5.2 个照片对象/分钟、3.0 个视频对象/分钟**；`lane.vlm : heavy.photo ≈ 5.8:1`。
- 磁盘：C 23.22→23.23 GiB（合并期间未明显下降）、D 39.38 GiB、Z 1,991.72 GiB。
- queryd 117.4 MB（20 分钟无变化）；GUI 233.7 MB；searchd 2.2 MB。
- 判断：索引仍在 heavy 语义回填阶段，速率稳定、无错误、无告警；object 已完成，content 尚在增长。
### §17.92 16:55–17:14 CST — object 二次合并回收 5.2 MB 磁盘；content 20.7/min；llama 持续 3.1 核 / 1.30 GB

- content：16:56:34 **105,546** → 17:08:39 105,807 → 17:11:07 **105,848** → 17:14:23 **105,888**；
  16.5 分钟 +342 ≈ **20.7/min**，末段 17:11→17:14 为 12.1/min。
- content meta：17:08 23 段 / maxdoc 117,239 / deletes 11,432 / 可见 105,807 →
  17:11 23 段 / 117,400 / 11,552 / 105,848 → 17:14 **21 段** / 117,648 / 11,760 / 105,888。
  17:08→17:14 maxdoc +409、deletes +328、可见仅 +81 ⇒ 删除/净增 ≈ **4.0:1**，四份写入换一份可见增长。
- object：17:08 18 段 / opstamp 152,237 / maxdoc 15,753 / deletes 229 →
  17:11 **17 段** / 152,350 / 15,772 / 248 → 17:14 **20 段** / 15,793 / 269；可见数始终 **15,524**。
- **object 磁盘回收可测量**：16:55 为 65.1 MB / 158 文件，17:12 降至 **59.9 MB / 122 文件**（−5.2 MB、−36 文件）；
  17:14 回升至 60.0 MB / 128 文件，说明段文件数随合并与新建波动，回收真实但会被新段部分抵消。
- **合并期临时文件**：content-index 17:12 一度出现 **187 文件**（meta 23 段），17:14 回落 **133 文件 / 21 段**；
  合并临时产物会让文件计数短时虚高约 40%–55%，盘点磁盘时应以稳定态为准。
- **合并内存峰值第三次采样**：indexd Private 16:56 1,899.6 → 17:08 **1,984.5** → 17:11 **1,900.5 MB**，
  WS 1,831.0 → 1,757.4 MB。本次仅比基线高 **85 MB**，低于 16:12 的 +230 MB 与 16:42 的 +370 MB
  ⇒ 峰值幅度随合并规模变化，区间约 **85–430 MB**。
- CPU：indexd 74,345.1 → **74,616.3 s**（+271.2 / 16.4 分钟 ≈ **0.28 核**）；
  llama-server 15,594.0 → **18,634.7 s**（+3,040.7 / 16.4 分钟 ≈ **3.09 核**）。
- llama-server Private **1,297.1 MB**、WS **1,050.7 MB**，全程常驻，未触发 60 s TTL 卸载（heavy 队列持续有任务）。
- 哈希：31,562 → **31,628**（+66 / 14.5 分钟 ≈ **4.6/min**）。
- 车道（08:50–09:11 逐分钟核对，**无空窗**）：heavy 合成事件稳定 **6–12 次/分钟**。
  09:05–09:11 细分：`heavy.photo` 27（**3,815 ms**）、`heavy.video` 21（**13,067 ms**）、
  `lane.vlm` 191（1,544.0 ms）、`lane.ocr` 27（1,471.2 ms）、`lane.clip` 27（157.5 ms）、
  `lane.bge` 48（40.5 ms）、`lane.picodet` 191（104.3 ms）、`lane.photo_pipeline` 191（**1,856.6 ms**）、
  `light.build_docs` 27（3,608.4 ms）、`light.identity` 27（51.1 ms）。
- **并行执行证据**：单对象 `lane.ocr 1,471.2 + lane.vlm 1,544.0 + lane.picodet 104.3 = 3,119.5 ms`，
  而 `lane.photo_pipeline` 仅 **1,856.6 ms** ⇒ OCR、VLM、PicoDet 确实重叠执行，fan-out 有效，
  且 `photo_pipeline` 不是三条车道耗时之和。
- 索引体积：object **60.0 MB / 128 文件**、content **208.7 MB / 133 文件**、`data` 合计 **398.9 MB**。
  明细：`previews 42.3 MB / 6,389 文件`、`textstore 22.1 MB / 2,024 文件`、`timeline 0.4 MB / 1,359 文件`、
  `engine-state 21.2 MB / 1 文件`、`logs 1.5 MB / 4 文件`。小文件总量约 1 万，
  对 NTFS、备份与后续全盘扫描的开销需纳入评估。
- 磁盘：C 23.23 → **23.22 GiB**（16 分钟净减约 10 MB）、D 39.38 → 39.37 GiB、Z 1,991.72 GiB 不变。
- 常驻 Private 合计约 **3,551 MB**：indexd 1,900.5 + llama 1,297.1 + GUI 233.7 + queryd 117.4 + searchd 2.2。
- 本窗口 **无 WARN/ERROR**；`cues=0` 累计仍为 **8,848**；`heavy=4097` 仍为饱和哨兵，不可作为待办量。
### §17.93 17:17–17:29 CST — content 24.8/min；object 段数 15–21 波动；VLM 成本 80% 来自视频关键帧

- 四轮采样（每 4 分钟）content：105,917 → 105,988 → 106,080 → **106,220**，
  17:29:40 meta 为 **106,229**；12.6 分钟 +312 ≈ **24.8/min**。
- content meta（17:17→17:29）：maxdoc 117,837 → **118,767**（+930）、deletes 11,920 → **12,538**（+618）、
  可见 +312 ⇒ maxdoc/可见 ≈ **3.0:1**，deletes/可见 ≈ **2.0:1**；段数 24→22→20→26→**27**，持续合并抖动。
- object：段数 21→15→18→15→**16**，opstamp 152,575 → **153,196**（+621）；
  maxdoc 15,811 → **15,916**（+105）、deletes 287 → **392**（+105）、可见恒为 **15,524** ⇒ 纯替换写入约 **8.3/min**。
- object 磁盘继续回收：17:14 **128 文件** → 17:29 **106 文件**（60.3 MB）；同一时段 content 133→169 文件（212.8 MB）。
- indexd：Private 1,900.2 → **1,902.9 MB**、WS 1,757.6 → 1,760.9 MB，本窗口**未出现** >1,903 MB 的合并峰值；
  CPU 74,697.5 → **74,956.7 s**（+259.2 / 12.0 分钟 ≈ **0.36 核**）。
- llama-server：CPU 19,833.1 → **22,085.0 s**（+2,251.9 / 12.0 分钟 ≈ **3.13 核**）；
  Private 1,294.9–1,298.0 MB、WS 1,049–1,052 MB，持续常驻。
- 哈希 31,647 → **31,712**（+65 / 12 分钟 ≈ **5.4/min**）。
- queryd 117.4 → **118.2 MB**（12 分钟 +0.8 MB，慢速爬升仍在，待继续观察）；GUI 233.7 MB、searchd 2.2 MB。
- 磁盘：C 23.22 → **23.23 GiB**、D 39.37 GiB、Z 1,991.72 GiB 不变。
- 车道（09:17–09:29，12 分钟）：`heavy.photo` **68**（3,965.9 ms，≈5.7/min）、`heavy.video` **36**（13,517.8 ms，≈3.0/min）、
  `lane.vlm` **342**（1,595.1 ms）、`lane.ocr` 68（1,604.7 ms）、`lane.clip` 69（156.9 ms）、
  `lane.bge` 104（35.9 ms）、`lane.picodet` **341**（105.9 ms）、`lane.photo_pipeline` **342**（2,020.5 ms）、
  `light.build_docs` 68（3,772.2 ms）、`light.identity` 68（50.5 ms）。
- **并行证据**：OCR 1,604.7 + VLM 1,595.1 + PicoDet 105.9 = **3,305.7 ms**，`photo_pipeline` 仅 **2,020.5 ms**。
- **VLM 调用来源已核实**：本窗口 38 个视频对象全部出现在 `lane.vlm`，单对象最多 **8 次**、间隔约 1.5 s、每次约 1.35–1.46 s；
  `indexer.rs:179` 明确规定关键帧硬上限 **8**，即每帧一次 caption，不是重试风暴。
  342 次 = 68 张照片 + **274 次视频关键帧 caption**（38 个视频平均 **7.2 帧**，多数打满 8 帧）。
- 成本拆分：`lane.vlm` 累计约 **545 s**（342 × 1.595 s），其中视频关键帧约 **437 s ≈ 80%**。
  这是当前最大单项 AI 成本，也是 LLM 轻量化最直接的收益点。
- `lane.picodet` 341 ≈ VLM 342，而 OCR 仅 68 ⇒ PicoDet 对照片与视频关键帧都运行，OCR 仅照片运行（门控生效）。
- 本窗口 **无 WARN/ERROR**；`cues=0` 累计 **8,848**；常驻 Private 合计约 **3,554 MB**。
### §17.94 17:45–17:58 CST — content 29.1/min 回升；object 段数 13→19 抖动；VLM 80% 成本仍在视频关键帧

- content 推进：17:45:09 **106,584** → 17:56:30 **106,914**（+330 / 11.35 分钟 ≈ **29.1/min**）→
  17:57:55 meta **106,948**（再 +32 / 1.1 分钟，约 **29/min**）。速率较 §17.93 的 24.8/min 回升。
- content meta（17:45:42→17:57:55）：`maxdoc` 119,921 → **120,792**（+871）、
  `deletes` 13,330 → **13,844**（+514）、可见 **106,591 → 106,948**（+357）；
  **增量比** maxdoc:可见 ≈ **2.44:1**、deletes:可见 ≈ **1.44:1**；段数 23→29→31，合并与追加交替。
- object：段数 **13→16→19**（11 分钟），`maxdoc` 15,836 → **15,938**、`deletes` 312 → **414**、
  可见恒为 **15,524** ⇒ 仍是纯替换写入；`opstamp` 154,470 → **154,531**（67 秒 +61，替换写入速率高于上一窗口）。
- 磁盘：object **59.7 MB / 87 文件** → **60.6 MB / 124 文件**；content **215.7 MB / 145 文件** → **218.9 MB / 193 文件**
  （小幅回升，合并尚未发生）。
- indexd：Private 1,902.2 → **1,908.4 MB**、WS 1,761.0 → **1,784.4 MB**；
  本窗口未出现 >1,910 MB 的合并峰值，但仍高于 1,900 MB 基线。
  CPU 75,291.9 → **75,538.6 s**（+246.7 / 13.0 分钟 ≈ **0.32 核**）。
- llama-server（pid 7196）：CPU 25,102.8 → **27,536.0 s**（+2,433.2 / 13.0 分钟 ≈ **3.12 核**）；
  Private **1,300.0 MB**、WS **1,054.2 MB**，持续常驻、未进入 TTL 卸载。
- queryd **117.7 MB**（17:45 为 119.0 MB，本窗口回落，不是单调爬升；继续观察）；
  GUI 233.7 MB、searchd 2.2 MB。常驻 Private 合计约 **3,562 MB**。
- 哈希 31,794 → **31,855**（+61 / 11.9 分钟 ≈ **5.1/min**）。
- doctor（17:56:30）：`object_docs=15524 content_docs=106914 pending=0 heavy=4097`；
  `generations object=12995 content=12971`；`files=15522 expected=15658 skipped=136 denied=0 ↻no offline=no`；
  仍有 `doctor warn heavy-pending`（即 `heavy=4097` 饱和哨兵，见 KI-17 更正）。
- 磁盘：C **23.24 GiB**、D **39.36 GiB**、Z **1,991.72 GiB**（与上一窗口基本持平）。
- 车道（09:45–09:56，11.9 分钟，去重口径）：`heavy.photo` **62**（3,880.8 ms，≈5.2/min）、
  `heavy.video` **34**（13,980.2 ms，≈2.9/min）、`lane.vlm` **329**（1,646.8 ms）、
  `lane.ocr` 62（1,445.7 ms）、`lane.clip` 62（161.1 ms）、`lane.bge` 96（37.1 ms）、
  `lane.picodet` **329**（108.6 ms）、`lane.photo_pipeline` **329**（2,028.4 ms）、
  `light.build_docs` 62（3,678.5 ms）、`light.identity` 62（51.9 ms）。
- **并行证据**：OCR 1,445.7 + VLM 1,646.8 + PicoDet 108.6 = **3,201.1 ms**，`photo_pipeline` 仅 **2,028.4 ms**，
  三条 lane 确实重叠执行。
- **VLM 来源**：329 次 = 62 张照片 + **267 次视频关键帧 caption**（34 个视频，平均 **7.85 帧/视频**，多数打满 8 帧上限）。
  按均值估算本窗口 VLM 累计约 **541.8 s**，其中视频关键帧约 **439.6 s ≈ 81%**，与 KI-06 一致。
- 本窗口 **无 WARN/ERROR**，无 reconcile 记录；`cues=0` 累计仍为 **8,848**（fan-out 仍无成功样本，KI-18）。

### §17.94-C 车道统计口径更正：日志留存重放导致重复与漏行

- 自查发现 `_tmp\e2e-measure\log-preserve\indexd-history.log` 存在**整文件重复**：
  总行 361,341、唯一行 209,042、重复组 152,296、多余重复行 152,299。
- 原因在测量脚本而非产品：`events.log` 记录 17:35:23 两次 `rotate-shrink`
  （`indexd.log.1` 1048528→1048484、`indexd.log` 1046661→23306），
  `log_preserve_resume.ps1` 在检测到 shrink 后会从头重放整个 `.1` 文件，导致同一批日志被再次写入留存文件。
- 叠加此前查询只取有限 `tail`，部分窗口还**漏行**。因此 §17.92、§17.93 的车道计数偏低，均值也随之偏移。
  以下为去重 + 足够大 tail 后的更正（历史小节原文保留，不改写）：

**§17.92 窗口（09:05–09:11）更正：**

| lane | 原记录 n / avg | 更正后 n / avg |
|---|---|---|
| heavy.photo | 27 / 3,815 ms | **30 / 3,786.7 ms** |
| heavy.video | 21 / 13,067 ms | **23 / 12,980.5 ms** |
| lane.vlm | 191 / 1,544.0 ms | **211 / 1,531.5 ms** |
| lane.ocr | 27 / 1,471.2 ms | **30 / 1,447.4 ms** |
| lane.clip | 27 / 157.5 ms | **30 / 155.1 ms** |
| lane.bge | 48 / 40.5 ms | **53 / 39.7 ms** |
| lane.picodet | 191 / 104.3 ms | **211 / 103.9 ms** |
| lane.photo_pipeline | 191 / 1,856.6 ms | **211 / 1,841.6 ms** |
| light.build_docs | 27 / 3,608.4 ms | **30 / 3,579.1 ms** |
| light.identity | 27 / 51.1 ms | **30 / 49.4 ms** |

**§17.93 窗口（09:17–09:29）更正：**

| lane | 原记录 n / avg | 更正后 n / avg |
|---|---|---|
| heavy.photo | 68 / 3,965.9 ms | **70 / 3,976.6 ms** |
| heavy.video | 36 / 13,517.8 ms | **38 / 13,509.9 ms** |
| lane.vlm | 342 / 1,595.1 ms | **360 / 1,590.8 ms** |
| lane.ocr | 68 / 1,604.7 ms | **70 / 1,605.8 ms** |
| lane.clip | 69 / 156.9 ms | **71 / 159.0 ms** |
| lane.bge | 104 / 35.9 ms | **108 / 36.2 ms** |
| lane.picodet | 341 / 105.9 ms | **359 / 106.3 ms** |
| lane.photo_pipeline | 342 / 2,020.5 ms | **360 / 2,009.8 ms** |
| light.build_docs | 68 / 3,772.2 ms | **70 / 3,783.1 ms** |
| light.identity | 68 / 50.5 ms | **70 / 51.0 ms** |

- 连带更正：§17.93 中“342 = 68 照片 + 274 视频关键帧”应为 **360 = 70 照片 + 290 视频关键帧**；
  38 个视频平均 **7.63 帧/视频**、单对象最多 8 次；
  `lane.vlm` 累计约 **572.7 s**，其中视频关键帧约 **461.3 s ≈ 80.5%**；
  `lane.picodet 341 vs lane.vlm 342` 应为 **359 vs 360**。
- 注意：不同窗口的重复率不一致（约 1.0–2.0），不能假设“所有历史计数都翻倍”；
  后续车道统计一律采用**去重 + 覆盖整个时间窗的大 tail**。
- 处理方式：只做事后去重，**不修改运行中的采样器、不重启任何进程**，避免干扰当前索引与测量连续性。
### §17.95 17:58–18:11 CST — content 回落至 18.3/min；object 小段合并churn（123 条/8 分钟）；单对象延迟上升

- content 推进放缓：17:57:55 **106,948** → 18:03:14 **107,028** → 18:07:15 **107,102** → 18:11:16 **107,192**；
  整窗 13.35 分钟 **+244 ≈ 18.3/min**（前 4 分钟 18.4/min、后 4 分钟 22.5/min）。
  §17.94 的 29.1/min 是 11 分钟短窗读数，本窗口已回落，**收敛判定不能依赖单窗速率**。
- content meta：段数 19→**21→26→30**（持续追加小段，未触发大合并）；
  `maxdoc` 120,792 → **121,572**（+780）、`deletes` 13,844 → **14,380**（+536）、
  可见 +244 ⇒ 增量比 maxdoc:可见 ≈ **3.2:1**、deletes:可见 ≈ **2.2:1**，写放大进一步上升。
- object：可见恒为 **15,524**；`maxdoc` 15,938 → **16,034**、`deletes` 414 → **510**（各 +96，纯替换）；
  `opstamp` 154,531 → **155,098**（+567 / 13.35 分钟 ≈ **42.5/min**）。
- **object 小段合并 churn 已可见**：10:04–10:11 UTC 窗口内 Tantivy `segment_updater`
  的 `Starting merge` / `End merge` 去重后共 **123 条**（约 15 次/分钟），
  被合并段的 `max_doc` 仅 **4–97**；10:11:18 出现治理日志
  `merged object_segments=17 object_merges=1 content_segments=23 content_merges=2`。
  ⇒ object 平面反复合并“几条到几十条文档”的极小段，是段数 13→20 抖动与写放大的直接来源（KI-15）。
- indexd：Private 1,908.4 → 1,910.8 → 1,910.7 → **1,922.6 MB**（本窗口 +14.2 MB，向合并峰值区间靠近）；
  WS 1,784.4 → **1,793.4 MB**；CPU 75,538.6 → **75,812.4 s**（+273.8 / 13.35 分钟 ≈ **0.34 核**）。
- llama-server：CPU 27,536.0 → **29,984.2 s**（+2,448.2 / 13.35 分钟 ≈ **3.06 核**）；
  Private **1,299.8 MB**、WS **1,052.9 MB**，继续常驻。
- queryd 117.7 → 117.4 → **118.2 MB**（波动区间内）；GUI 233.7 MB、searchd 2.2 MB。
  18:11 常驻 Private 合计约 **3,576.5 MB**（indexd 1,922.6 + llama 1,299.8 + GUI 233.7 + queryd 118.2 + searchd 2.2）。
- 哈希 31,855 → **31,926**（+71 / 13.4 分钟 ≈ **5.3/min**）；`files=15522` 保持不变，`↻no`、`offline=no`。
- 索引体积：object **61.3 MB / 136 文件**、content **218.8 MB / 151 文件**；
  `data` 合计 **414.4 MB / 10,653 文件**（小文件总量已过万）。
- 车道 09:56–10:03：`heavy.photo` 34（3,919.8 ms）、`heavy.video` 21（14,887.8 ms）、
  `lane.vlm` 200（1,694.7 ms）、`lane.ocr` 34（1,558.0 ms）、`lane.clip` 34（163.2 ms）、
  `lane.bge` 55（40.5 ms）、`lane.picodet` 200（109.6 ms）、`lane.photo_pipeline` 200（2,069.4 ms）、
  `light.build_docs` 34（3,713.5 ms）、`light.identity` 34（53.9 ms）；无 WARN/ERROR。
- 车道 10:04–10:11：`heavy.photo` **40（4,672.7 ms）**、`heavy.video` 17（15,098.7 ms）、
  `lane.vlm` 176（1,777.2 ms）、`lane.ocr` **40（1,791.2 ms）**、`lane.clip` 39（186.6 ms）、
  `lane.bge` 57（31.1 ms）、`lane.picodet` 177（120.2 ms）、`lane.photo_pipeline` **176（2,305.0 ms）**、
  `light.build_docs` **40（4,445.6 ms）**、`light.identity` 40（61.9 ms）；无 WARN/ERROR。
- **延迟回归观察**：与 09:56–10:03 相比，`heavy.photo` 3,919.8 → 4,672.7 ms（**+19.2%**）、
  `lane.ocr` 1,558.0 → 1,791.2 ms（**+14.9%**）、`light.build_docs` 3,713.5 → 4,445.6 ms（**+19.7%**）、
  `photo_pipeline` 2,069.4 → 2,305.0 ms（**+11.4%**）、`lane.clip` 163.2 → 186.6 ms（**+14.3%**）。
  同窗 object 合并 churn 达 123 条、indexd Private +14 MB，二者时间上重合，
  但当前证据不足以证明因果，登记为**待验证的相关性**（将与 merge 计数做逐分钟对照）。
- VLM 成本：09:56–10:03 的 200 次 = 34 照片 + **166 视频关键帧**（21 个视频，平均 7.9 帧）；
  10:04–10:11 的 176 次 = 40 照片 + **136 视频关键帧**（17 个视频，平均 8.0 帧，全部打满上限）。
  后窗按均值 1,777.2 ms 估算累计 **312.8 s**，其中视频约 **241.7 s ≈ 77%**（KI-06 结论继续成立）。
- 本窗口 **无 WARN/ERROR**，无 reconcile 记录；`cues=0` 累计仍为 **8,848**。
#### §17.95-C 更正：合并频率并未在本窗口升高

- 复核 09:45–10:11 的 `segment_updater: Starting merge` 逐分钟计数：
  09:45–09:55 为 9,4,8,7,9,4,9,7,10,4,5；09:56–10:03 为 7,6,8,2,7,8,6,8；
  10:04–10:11 为 7,7,6,5,9,6,5,7（合计 180 次，均约 **6.7 次/分钟**）。
  慢窗口（10:04–10:11）为 **6.5 次/分钟**，并未高于前一窗口的 **6.5 次/分钟**。
- 因此 §17.95 中"123 条合并与延迟回归同窗"只能视为**同期现象**，不能作为因果；
  123 条是 `Starting merge`/`End merge` 两类行之和，实际合并次数约 61 次。
- 延迟上升的更可能解释是 CPU/IO 争用（llama 仍 3.0 核、indexd 0.34 核）或大文件批次构成变化，
  需按对象类型分层后再判定；此处保留为**未解释的性能回归**，继续采样。
### §17.96 18:11–18:24 CST — content 降至 13.5/min；合并峰值 2,025 MB；尾段大视频拉高单对象耗时

- content 三连降：17:58–18:11 **18.3/min** → 18:11–18:24 **12.5/min** → 18:19–18:24 **13.5/min**；
  整窗 17:57:55→18:24:04：106,948 → **107,352**（+404 / 26.15 分钟 ≈ **15.5/min**）。
  速率单调下降，符合"剩余对象更重、单对象耗时更长"的尾段特征，暂不视为停摆。
- content meta：段数 30→**29→26→28**（18:19 发生一次合并）、`maxdoc` 121,572 → **122,212**（+640）、
  `deletes` 14,380 → **14,860**（+480）、可见 +404 ⇒ 增量比 maxdoc:可见 ≈ **3.5:1**、deletes:可见 ≈ **2.5:1**。
- object：可见恒为 **15,524**；`maxdoc` 16,034 → **16,101**、`deletes` 510 → **577**（各 +67，纯替换）；
  `opstamp` 155,098 → **155,496**（+398 / 12.8 分钟 ≈ **31.1/min**）。
- **indexd 合并峰值**：Private 1,909.4 → 1,909.1 → **2,025.4 MB**（+116 MB，WS 1,876.1 MB），
  超过 17:41 的 1,926 MB，为 16:42（2,269 MB）以来新高；随后应回落至约 1,910 MB 基线。
- CPU：indexd 0.25–0.28 核（75,854 → **76,011.5 s**，+157.5 / 10.0 分钟 ≈ **0.26 核**）；
  llama-server **3.0–3.3 核**（30,532.8 → **32,317.2 s**，+1,784.4 / 10.0 分钟 ≈ **2.97 核**），
  Private 1,296.9–1,299.7 MB、WS 1,051–1,054 MB。
- queryd 117.7 → **118.7 MB**；GUI 233.5 MB、searchd 2.2 MB；常驻 Private 合计约 **3,578.3 MB**。
- 哈希 31,926 → **31,964**（+38 / 12.8 分钟 ≈ **3.0/min**，随剩余对象减少而下降）；`files=15522`、`↻no`、`offline=no`。
- 车道（10:11–10:24，13 分钟）：`heavy.photo` **41（5,807.5 ms）**、`heavy.video` **30（18,908.9 ms）**、
  `lane.vlm` **279（2,216.9 ms）**、`lane.ocr` **41（2,182.0 ms）**、`lane.clip` 42（209.0 ms）、
  `lane.bge` 71（51.4 ms）、`lane.picodet` 278（142.8 ms）、`lane.photo_pipeline` **279（2,680.8 ms）**、
  `light.build_docs` **41（5,529.0 ms）**、`light.identity` 41（69.0 ms）；无 WARN/ERROR。
- **尾段变重的直接证据**：对象速率降至 `heavy.photo` 3.2/min、`heavy.video` **2.3/min**，
  而 `heavy.video` 均值由 15,098.7 → **18,908.9 ms（+25.2%）**、`heavy.photo` 4,672.7 → **5,807.5 ms（+24.3%）**、
  `lane.ocr` 1,791.2 → **2,182.0 ms（+21.8%）**、`light.build_docs` 4,445.6 → **5,529.0 ms（+24.4%）**。
- **合并频率反向下降**：本窗 `Starting merge` 67 次 / 14 分钟 ≈ **4.8/min**（上一窗 6.5/min），
  但单对象耗时继续上升 ⇒ 延迟回归**不是**合并频率驱动，更可能是剩余大文件与 CPU/IO 争用（KI-23）。
- VLM：279 次 = 41 照片 + **238 视频关键帧**（30 个视频，平均 **7.93 帧**）；
  按 2,216.9 ms 估算累计 **618.5 s**，其中视频约 **527.6 s ≈ 85%**。
- 本窗口 **无 WARN/ERROR**；`cues=0` 累计仍为 **8,848**；`heavy=4097` 仍为饱和哨兵。
### §17.97 18:24–18:36 CST — content 13.0/min；尾段耗时再升（photo 6.6 s / video 21.9 s）；reconcile 确认为每小时周期

- content：18:24:04 **107,352** → 18:30:53 **107,465** → 18:35:55 **107,506**；
  整窗 11.85 分钟 **+154 ≈ 13.0/min**（子窗 14.7/min 与 8.2/min），继续放缓。
- content meta：段数 28→**18**（18:25 一次大合并）→15→17；`maxdoc` 122,212 → **122,702**（+490）、
  `deletes` 14,860 → **15,196**（+336）、可见 +154 ⇒ 增量比 maxdoc:可见 ≈ **3.2:1**、deletes:可见 ≈ **2.2:1**。
- object：可见恒为 **15,524**；`maxdoc` 16,110 → **16,159**、`deletes` 586 → **635**（各 +49，纯替换）；
  `opstamp` 155,547 → **155,843**（+296 / 11.85 分钟 ≈ **25.0/min**）。
- indexd：Private 1,910.8 → 1,914.1 → **1,909.8 MB**（18:24 的 2,025.4 MB 峰值已回落）；
  WS 1,786.5 → 1,783.8 → **1,761.7 MB**（Windows 开始修剪工作集）。
  CPU 76,054.2 → **76,221.4 s**（+167.2 / 10.0 分钟 ≈ **0.28 核**）。
- llama-server：CPU 32,586.0 → **34,358.3 s**（+1,772.3 / 10.0 分钟 ≈ **2.95 核**）；
  Private 1,296.9–1,300.7 MB、WS 1,050.7–1,054.9 MB。
- queryd 118.7 → **119.5 MB**（再次抬升）；GUI 233.5 MB、searchd 2.2 MB；常驻 Private 合计约 **3,561.9 MB**。
- 哈希 31,964 → **32,001**（+37 / 11.9 分钟 ≈ **3.1/min**）；`files=15522`、`↻no`、`offline=no`。
- 磁盘：C **23.22 GiB**、D **39.35 GiB**、Z **1,991.72 GiB**（D 本窗减少约 0.01 GiB，波动级）。
- 车道（10:24–10:35，12 分钟）：`heavy.photo` **37（6,602.4 ms）**、`heavy.video` **20（21,914.8 ms）**、
  `lane.vlm` **198（2,537.2 ms）**、`lane.ocr` **37（2,776.3 ms）**、`lane.clip` 36（221.6 ms）、
  `lane.bge` 57（51.3 ms）、`lane.picodet` 199（164.6 ms）、`lane.photo_pipeline` **198（3,221.4 ms）**、
  `light.build_docs` **37（6,235.8 ms）**、`light.identity` 37（69.3 ms）、
  `light.reconcile` **1（21,365.1 ms）**；`Starting merge` 60 次 / 12 分钟 ≈ **5.0/min**；无 WARN/ERROR。
- **尾段耗时继续抬升**（相对 10:11–10:24）：`heavy.photo` 5,807.5 → **6,602.4 ms（+13.7%）**、
  `heavy.video` 18,908.9 → **21,914.8 ms（+15.9%）**、`lane.ocr` 2,182.0 → **2,776.3 ms（+27.2%）**、
  `light.build_docs` 5,529.0 → **6,235.8 ms（+12.8%）**、`photo_pipeline` 2,680.8 → **3,221.4 ms（+20.2%）**；
  对象速率 photo 3.1/min、video **1.7/min**，合并频率维持 **5.0/min** 不变。
  ⇒ 再次印证 KI-23：延迟上升与 merge 频率无关，随"剩余对象更重"单调上升。
- VLM：198 次 = 37 照片 + **约 161 次视频关键帧**（20–21 个视频，平均约 **8 帧**，基本打满上限）。
- **reconcile 周期确认**：去重后全天 `light.reconcile` 共 151 条，最近四次为
  07:33:32（19.73 s）、08:33:52（19.73 s）、09:34:17（24.48 s）、10:34:38（21.37 s），
  间隔约 **60–61 分钟**，均 `root_id=6` ⇒ 是**每小时周期校准**，不是随机故障；
  单次成本 **19.7–24.5 s**，会周期性占用该 root 的 light 车道。
- **异常值**：07:33:10 另有一条 `micros=41503033056`（**41,503 s ≈ 11.5 小时**）的 reconcile 记录，
  与夜间 source offline/塌陷时段重合；需确认是计时器跨休眠累计还是任务真实阻塞（KI-21）。
- 本窗口 **无 WARN/ERROR**；`cues=0` 累计仍为 **8,848**。
### §17.98 18:36–18:48 CST — content 降至 7.1/min；写放大升至 5.8:1；Windows 修剪工作集约 530 MB

- content：18:35:55 **107,506** → 18:37:48 107,526 → 18:42:52 107,567 → 18:47:40 **107,590**；
  整窗 11.75 分钟 **+84 ≈ 7.1/min**，末 5 分钟仅 **4.6/min**。速率继续单调下降。
- content meta：段数 17→18→17→**21**；`maxdoc` 122,702 → **123,186**（+484）、
  `deletes` 15,196 → **15,596**（+400）、可见仅 +84 ⇒ 增量比 maxdoc:可见 ≈ **5.8:1**、deletes:可见 ≈ **4.8:1**，
  为本轮索引记录到的**最高写放大**（此前的 2.2–3.5:1 已明显恶化）。
- object：可见恒为 **15,524**；`maxdoc` 16,168 → **16,209**、`deletes` 644 → **685**（各 +41，纯替换）；
  `opstamp` 155,897 → **156,141**（+244 / 11.8 分钟 ≈ **20.7/min**）。
- **工作集被 Windows 大幅修剪**：indexd WS 1,762.2 → **1,230.2 → 1,231.5 MB**（−530 MB），
  而 Private 稳定在 **1,911.4 MB** ⇒ 再次印证"空闲/低活跃时 WS 会被修剪，Private 才是真实占用"；
  llama WS 1,051.1 → **975.4 → 979.0 MB**，Private 仍 1,296.9–1,300.8 MB。
- CPU：indexd 76,251.5 → **76,394.7 s**（+143.2 / 10.0 分钟 ≈ **0.24 核**）；
  llama-server 34,712.6 → **36,591.4 s**（+1,878.8 / 10.0 分钟 ≈ **3.13 核**），推理仍在满负荷。
- queryd **119.5 MB**（持平）；GUI 233.5 MB、searchd 2.2 MB；常驻 Private 合计约 **3,567.4 MB**。
- 哈希 32,006 → **32,024**（+18 / 11.8 分钟 ≈ **1.5/min**，接近扫尾）；`files=15522`、`↻no`、`offline=no`。
- 磁盘：C **23.22 GiB**、D **39.35 GiB**、Z **1,991.72 GiB**。
- 车道（10:35–10:47，12 分钟）：`heavy.photo` **25（6,793.4 ms）**、`heavy.video` **28（20,381.2 ms）**、
  `lane.vlm` **250（2,344.4 ms）**、`lane.ocr` **25（3,115.3 ms）**、`lane.clip` 25（250.3 ms）、
  `lane.bge` 53（62.9 ms）、`lane.picodet` 250（153.3 ms）、`lane.photo_pipeline` **250（2,809.8 ms）**、
  `light.build_docs` **25（6,477.7 ms）**、`light.identity` 25（86.9 ms）；
  `Starting merge` 50 次 / 12 分钟 ≈ **4.2/min**；无 WARN/ERROR。
- **对象速率已到扫尾水位**：photo **2.1/min**、video **2.3/min**；但 `lane.vlm` 仍 250 次 / 12 分钟
  （≈20.8/min），说明剩余工作以视频关键帧为主：250 = 25 照片 + **约 225 视频关键帧**（28 个视频，平均 **8.04 帧**）。
- 单对象耗时仍在高位：photo 6,793.4 ms、`lane.ocr` 3,115.3 ms（+12.2%）、`lane.clip` 250.3 ms（+13.0%）、
  `lane.bge` 62.9 ms（+22.6%）、`light.identity` 86.9 ms（+25.4%）；`heavy.video` 20,381.2 ms 较上窗回落 7.0%，
  属大文件个体差异，不改 KI-23 的总体上升趋势。
- 本窗口 **无 WARN/ERROR**；`cues=0` 累计仍为 **8,848**；`heavy=4097` 仍为饱和哨兵。
---

## §17.99 现场记录 18:48–18:52 CST（只读轮询；content 增速回升、写放大回落）

### 采样窗口
- 起点读数：18:47:56（§17.98 结尾）
- 终点读数：18:51:51（doctor 18:51:35，meta 18:52:01/18:52:07）
- 窗口长度约 **4.3 分钟**；未启停任何进程。

### 索引计数
| 指标 | 18:47:56 | 18:51:51 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 107,590 | 107,746/107,760 | **+156～+170** |
| hashes | 32,024 | 32,043 | +19 |
| files | 15,522 | 15,522 | 0 |
| expected_total | 15,658 | 15,658 | 0 |
| skipped_total | 136 | 136 | 0 |
| pending | 0 | 0 | 0 |
| heavy | 4,097 | 4,097 | 0 |
| ↻ / offline | no / no | no / no | — |

- **content 增速并未继续单调下降**：本窗 **约 36–39/min**，显著高于 §17.98 的 7.1/min。
- 因此「content 速率单调收敛」的假设**不成立**，只能按窗口记录，不能据单窗外推结束时间。
- 哈希 19 条/4.3 min ≈ **4.4/min**，仍高于扫尾预期，说明仍有对象在收尾。
- object/`files` 再次保持常量，`↻no`、`offline=no`、`pending=0` 未变。

### 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 18:52:07 | 156,303 | 17 | 16,236 | 712 | 15,524 |
| content-index | 18:52:01 | 834,252 | 15 | 123,460 | 15,700 | 107,760 |

- object 增量：maxdoc **+27**、deletes **+27**、可见 **0** ⇒ 依旧 **100% 替换式**，无新增可见对象。
- content 增量：maxdoc **+274**、deletes **+104**、可见 **+170** ⇒ 本窗写放大 **≈1.6:1**，
  较 §17.98 的 **5.8:1** 明显回落；累计口径 `maxdoc/可见` = **1.15:1**。
- content 段数 **21 → 15**，deletes/可见 = **14.6%**；段合并仍在进行（27 次/4 min ≈ 6.8/min）。

### 进程资源（Private 为真实占用）
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,960.5 | **+49.1** | 1,282.8 | +51.3 | **0.45** |
| llama-server | 1,298.8 | −2.0 | 977.6 | −1.4 | **2.55** |
| OmniRepere GUI | 233.5 | 0 | 130.2 | 0 | 0 |
| personal-queryd | 119.5 | 0 | 84.4 | 0 | — |
| personal-searchd | 2.2 | 0 | 22.0 | 0 | 0 |

- 常驻 Private 合计 **≈3,614 MB**（indexd 1,960.5 + llama 1,298.8 + GUI 233.5 + queryd 119.5 + searchd 2.2）。
- indexd WS 从 1,231.5 → 1,282.8 MB，属修剪后重新触碰；Private 才是真实水位。
- llama 仍以 **2.55 核**持续推理，未见 TTL 卸载迹象；`heavy=4,097` 饱和哨兵不变。
- 磁盘：C **23.21 GiB**、D **39.35 GiB**、Z **1,991.72 GiB**（均无可回收写入，未清理）。

### 车道统计（10:48–10:52 UTC / 18:48–18:52 CST，已去重）
| 车道 | n | 均值 |
|---|---:|---:|
| heavy.photo | 21 | 6,444.2 ms |
| heavy.video | 7 | 21,014.5 ms |
| lane.vlm | 71 | 2,476.6 ms |
| lane.ocr | 21 | 2,806.6 ms |
| lane.clip | 21 | 216.6 ms |
| lane.bge | 28 | 44.5 ms |
| lane.picodet | 70 | 162.3 ms |
| lane.photo_pipeline | 71 | 3,469.7 ms |
| light.build_docs | 21 | 6,143.8 ms |
| light.identity | 21 | 67.6 ms |

- `lane.vlm` 71 次 − `heavy.photo` 21 = **50 次视频关键帧**，对应 7 个视频 ≈ **7.1 帧/视频**。
- `heavy.photo` 6.44 s 较 §17.98 的 6.79 s 略降；`heavy.video` 21.0 s 与 20.4 s 基本持平，
  **尾段耗时上升（KI-23）在本窗暂停，未继续恶化**。
- `Starting merge` 27 次 / 4.3 min ≈ **6.8/min**；本窗 **WARN=0、ERROR=0**。

### 测量口径问题（新增证据，归入 KI-20）
- 采样器 `poll-1543.csv` 最后一行停在 **18:47:56**，之后不再追加；
  采样进程 48268/77808/92420 仍在，但写 CSV 的采样链路已失效（与 99116/101772 退出相关）。
- 因此 18:48 以后的数据**仅来自人工只读读取**，CSV 时间序列存在缺口；
  不得用 CSV 计算 18:48 之后的均值或峰值。未重启采样器（按指令不动进程）。

### 状态
- **索引未收敛**：content 仍净增，且速率非单调；object 平面稳定。
- 只记录，未改代码、未重启、未清理、未改动设置。
---

## §17.100 现场记录 18:52–19:06 CST（只读轮询；content 稳定在 ~13/min，延迟全面下降）

### 采样窗口
- 起点：18:51:51（§17.99 终点读数：content 107,746/107,760）
- 终点：19:06:23（doctor 19:06:23，meta 19:06:40）
- 窗口 **14.8 分钟**；进程未启停、未改设置。

### 索引计数
| 指标 | 18:51:51 | 19:06:23 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 107,746/107,760 | 107,949/107,952 | **+189～+206** |
| hashes | 32,043 | 32,098 | +55 |
| files | 15,522 | 15,522 | 0 |
| expected_total | 15,658 | 15,658 | 0 |
| skipped_total | 136 | 136 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |
| ↻ / offline | no / no | no / no | — |

- content 速率 **12.8–13.9/min**，回到 §17.97 的水平；§17.99 的 36–39/min 是短窗突发，
  两个窗口合起来的 18:48–19:06（18 分钟）平均约 **18.5/min**。
- 哈希 55 条 / 14.6 min ≈ **3.8/min**，仍在收尾。
- object、`files`、`expected_total`、`skipped_total` 全部不变；`↻no`、`offline=no`。

### 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 19:06:40 | 156,787 | 24 | 16,319 | 795 | 15,524 |
| content-index | 19:06:40 | 837,832 | 22 | 124,084 | 16,132 | 107,952 |

- object：maxdoc **+83**、deletes **+83**、可见 **0** ⇒ 仍是 100% 替换，无新增对象。
- content：maxdoc **+624**、deletes **+432**、可见 **+190** ⇒ 本窗写放大 **≈3.3:1**
  （§17.99 为 1.6:1、§17.98 为 5.8:1，波动区间 1.6–5.8:1）。
- 段数 object 17→**24**、content 15→**22**，说明本窗新段写入多于合并吸收；
  content deletes/可见 = **14.9%**，与上窗 14.6% 持平。

### 进程资源
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,945.9 | **−14.6** | 649.1 | **−633.7** | **0.34** |
| llama-server | 1,298.2 | −0.6 | 856.5 | −121.1 | **2.98** |
| OmniRepere GUI | 233.5 | 0 | 115.4 | −14.8 | 0 |
| personal-queryd | 119.5 | 0 | 83.2 | −1.2 | — |
| personal-searchd | 2.2 | 0 | 21.6 | −0.4 | 0 |

- **Windows 再次大幅修剪工作集**：indexd WS 1,282.8 → 649.1 MB（−633.7 MB），llama 977.6 → 856.5 MB。
  Private 几乎不动（indexd −14.6、llama −0.6），再次证明 **WS 不反映真实占用**。
- 常驻 Private 合计 **≈3,599 MB**。
- indexd CPU 降至 **0.34 核**；llama 维持 **2.98 核**，仍未出现 TTL 卸载。
- 磁盘未变：C 23.21 GiB、D 39.35 GiB、Z 1,991.72 GiB。

### 车道统计（10:52–11:06 UTC / 18:52–19:06 CST，已去重）
| 车道 | n | 均值 | 对比 §17.99 |
|---|---:|---:|---|
| heavy.photo | 53 | **5,584.7 ms** | 6,444.2 → −13.3% |
| heavy.video | 28 | **19,811.2 ms** | 21,014.5 → −5.7% |
| lane.vlm | 283 | **2,268.0 ms** | 2,476.6 → −8.4% |
| lane.ocr | 52 | **2,294.1 ms** | 2,806.6 → −18.3% |
| lane.clip | 52 | 223.1 ms | 216.6 → 持平 |
| lane.bge | 81 | 46.6 ms | 44.5 → 持平 |
| lane.picodet | 283 | 149.6 ms | 162.3 → −7.8% |
| lane.photo_pipeline | 283 | 2,850.2 ms | 3,469.7 → −17.9% |
| light.build_docs | 53 | 5,305.1 ms | 6,143.8 → −13.6% |
| light.identity | 53 | 66.2 ms | 67.6 → 持平 |

- **KI-23 的尾段耗时上升趋势被反转**：photo、video、OCR、build_docs 全部下降。
  上窗「耗时上升」更可能是短窗样本噪声，而非系统性劣化；需继续观察是否再次抬头。
- `lane.vlm` 283 − `heavy.photo` 53 = **230 次视频关键帧**，28 个视频 ≈ **8.2 帧/视频**
  （接近每视频 8 帧上限，与 §17.98 的 8.0 帧一致）。
- `Starting merge` **72 次 / 14.2 min ≈ 5.1/min**；本窗 **WARN=0、ERROR=0**。
- 观察项：同一 `object_id` 在数秒内多次出现 `picodet`/`vlm`/`photo_pipeline`，
  经核对为**视频关键帧共享父对象 ID**，属预期行为，非重复入队。

### 状态
- **索引仍未收敛**：content 持续增长，object 稳定。
- 距预期 19:34 CST 的 `light.reconcile` 还有约 28 分钟，将在下一窗口专门记录。
- 只读；未改代码、未重启、未清理。
---

## §17.101 现场记录 19:06–19:22 CST（只读轮询；object 段压实、content 写放大回升至 3.9:1）

### 采样窗口
- 起点：19:06:23（§17.100 终点：content 107,949/107,952）
- 终点：19:22:12（doctor 19:22:12，meta 19:22:30）
- 窗口 **15.7 分钟**；未启停进程、未改设置。

### 索引计数
| 指标 | 19:06:23 | 19:22:12 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 107,949/107,952 | 108,163 | **+211～+214** |
| hashes | 32,098 | 32,152 | +54 |
| files | 15,522 | 15,522 | 0 |
| expected / skipped | 15,658 / 136 | 15,658 / 136 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |

- content 速率 **13.4/min**，与 §17.100 的 13.4/min 完全一致 ⇒ 进入相对稳定的尾段节奏。
- 哈希 **3.4/min**，仍在缓慢下降。
- 三个连续窗口速率：7.1 → 36–39（短窗突发）→ 13.4 → 13.4/min。

### 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 19:22:30 | 157,310 | 15 | **15,903** | **379** | 15,524 |
| content-index | 19:22:30 | 842,101 | 19 | 124,913 | 16,750 | 108,163 |

- **object 发生段压实（compaction）**：maxdoc 16,319 → **15,903**（−416）、deletes 795 → **379**（−416），
  可见仍 15,524 ⇒ 合并把历史删除位真正回收了，这是 object 平面首次出现负增长。
  说明 object 侧的删除标记此前累计约 416 个（2.6% 的 maxdoc），现已清理。
- content：maxdoc **+829**、deletes **+618**、可见 **+211** ⇒ 写放大 **≈3.9:1**，较上窗 3.3:1 略升。
- content 段数 22 → **19**；deletes/可见 = **15.5%**。

### 段治理（`lexical segment governance`）
- 本窗治理记录 **40 次**，object 段数在 **14–18** 之间振荡、content 在 **17–22** 之间振荡，
  每次 `object_merges` 0–2、`content_merges` 0–3。
- 说明索引已进入**稳态小段合并**：不再出现早期数十段的堆积，治理节奏约每 30–50 s 一次。

### 进程资源
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | **1,911.6** | −34.3 | 603.6 | −45.5 | **0.30** |
| llama-server | 1,297.2 | −1.0 | 860.6 | +4.1 | **3.01** |
| OmniRepere GUI | 233.5 | 0 | 113.4 | −2.0 | 0 |
| personal-queryd | 119.5 | 0 | 82.1 | −1.1 | — |
| personal-searchd | 2.2 | 0 | 21.6 | 0 | 0 |

- indexd Private 回落至 **1,911.6 MB**，接近 §17.96 的基线；峰值仍是 16:42 的 **2,269 MB**。
- 常驻 Private 合计 **≈3,564 MB**。
- llama 连续三个窗口约 **3.0 核**，累计 CPU 已 **42,648 s**（11.85 小时），仍未卸载。
- 磁盘未变。

### 车道统计（11:06–11:22 UTC / 19:06–19:22 CST，已去重）
| 车道 | n | 均值 | 对比 §17.100 |
|---|---:|---:|---|
| heavy.photo | 57 | **5,512.3 ms** | 5,584.7 → −1.3% |
| heavy.video | 33 | **20,044.5 ms** | 19,811.2 → +1.2% |
| lane.vlm | 319 | **2,315.9 ms** | 2,268.0 → +2.1% |
| lane.ocr | 56 | **2,210.2 ms** | 2,294.1 → −3.7% |
| lane.clip | 56 | 214.7 ms | 223.1 → 持平 |
| lane.bge | 90 | 48.0 ms | 46.6 → 持平 |
| lane.picodet | 319 | 152.2 ms | 149.6 → 持平 |
| lane.photo_pipeline | 319 | 2,866.7 ms | 2,850.2 → 持平 |
| light.build_docs | 57 | 5,242.5 ms | 5,305.1 → −1.2% |
| light.identity | 57 | 66.3 ms | 66.2 → 持平 |

- 所有车道在 ±4% 内波动 ⇒ **延迟已稳定**，KI-23 的上升趋势确认结束（至少暂时）。
- `lane.vlm` 319 − 57 = **262 次视频关键帧** / 33 视频 ≈ **7.9 帧/视频**，仍在 8 帧上限。
- `Starting merge` **86 次 / 15.7 min ≈ 5.5/min**；WARN=0、ERROR=0。

### 状态
- **索引未收敛**，content 以稳定 ~13.4/min 推进；object 已稳定并完成一次段压实。
- 下一次 `light.reconcile` 预计 **11:34 UTC / 19:34 CST**，将在 §17.102 专门记录。
- 只读；未改代码、未重启、未清理。
---

## §17.102 现场记录 19:22–19:37 CST（含 19:35 reconcile 实测：24.49 s，仅阻塞 light 车道）

### 采样窗口
- 起点：19:22:12（§17.101 终点：content 108,163）
- 终点：19:37:03（doctor 19:37:03，meta 19:37:28）
- 窗口 **15.3 分钟**；未启停进程、未改设置。

### 索引计数
| 指标 | 19:22:12 | 19:37:03 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 108,163 | 108,479 | **+316** |
| hashes | 32,152 | 32,199 | +47 |
| files | 15,522 | 15,522 | 0 |
| expected / skipped | 15,658 / 136 | 15,658 / 136 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |

- content 速率 **20.7/min**，比上窗 13.4/min 回升；速率序列
  **7.1 → 36–39（短窗）→ 13.4 → 13.4 → 20.7/min**，波动区间 7–39/min，**无稳定收敛斜率**。
- 哈希 47 条 / 15.3 min ≈ **3.1/min**。
- object、`files`、`expected_total`、`skipped_total`、`pending` 全部不变；`↻no`、`offline=no`。

### 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 19:37:28 | 157,764 | 19 | 15,980 | 456 | 15,524 |
| content-index | 19:37:28 | 840,025→846,025 | 23 | 125,697 | 17,218 | 108,479 |

- object：maxdoc **+77**、deletes **+77**、可见 **0** ⇒ 纯替换；段数 15→19。
- content：maxdoc **+784**、deletes **+468**、可见 **+316** ⇒ 写放大 **≈2.5:1**（上窗 3.9:1）。
- generation 计数：object 13,473→**13,550**、content 13,449→**13,526**，两者 **+77 完全同步**，
  说明每次提交同时推进两个平面，未见单侧落后。

### `light.reconcile` 实测（KI-21 第 5 次确认）
```text
2026-11-02T11:35:03.426618Z INFO ps_index_timing:
  phase="light.reconcile" object_id=0 root_id=6 bytes=0 micros=24487078
```
- 耗时 **24.49 s**，为近五次中最长（19.73 / 19.73 / 24.48 / 21.37 / **24.49 s**）。
- 与前次间隔：10:34:38 → 11:35:03 = **60 min 25 s**，周期假设继续成立。
- 对 light 车道的实际阻塞：`light.build_docs` 完成时间 **11:34:40.404 → 11:35:08.666**，
  间隔 **28.26 s**，期间无任何 light 阶段完成 ⇒ **light 车道被阻塞约 28 s**。
- **heavy 车道未被阻塞**：同区间仍有 `heavy.*` 完成于 11:34:40.591、11:35:03.430、
  11:35:08.998 ⇒ reconcile **只占用 light 车道**，不冻结整个索引。
- 该结论修正了「reconcile 会阻塞整个索引」的初步猜测：影响面是**轻量车道的小时级 20–28 s 停顿**，
  用户侧表现为「每小时约 24 秒内新文件不进入 content」，而非全索引卡死。

### 进程资源
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,914.1 | +2.5 | 609.5 | +5.9 | **0.27** |
| llama-server | 1,296.0 | −1.2 | 859.6 | −1.0 | **2.86** |
| OmniRepere GUI | 233.5 | 0 | 112.7 | −0.7 | 0 |
| personal-queryd | 118.9 | −0.6 | 80.2 | −1.9 | — |
| personal-searchd | 2.2 | 0 | 21.6 | 0 | 0 |

- indexd Private 稳定在 **1,914 MB**；峰值仍为 16:42 的 2,269 MB。
- 常驻 Private 合计 **≈3,565 MB**。
- 本窗 indexd CPU **0.27 核**（含 reconcile 的 24.5 s）；llama **2.86 核**，仍未卸载。
- 磁盘未变。

### 车道统计（11:22–11:37 UTC / 19:22–19:37 CST，已去重）
| 车道 | n | 均值 | 最大 | 对比 §17.101 |
|---|---:|---:|---:|---|
| heavy.photo | 47 | **5,868.4 ms** | 9,828.8 | 5,512.3 → +6.5% |
| heavy.video | 31 | **20,484.0 ms** | 30,074.6 | 20,044.5 → +2.2% |
| lane.vlm | 285 | **2,479.2 ms** | 4,995.1 | 2,315.9 → +7.0% |
| lane.ocr | 47 | **2,272.3 ms** | 4,513.6 | 2,210.2 → +2.8% |
| lane.clip | 47 | 218.8 ms | 463.1 | 214.7 → 持平 |
| lane.bge | 78 | 52.2 ms | 189.0 | 48.0 → 持平 |
| lane.picodet | 285 | 151.5 ms | 516.6 | 152.2 → 持平 |
| lane.photo_pipeline | 285 | 3,005.9 ms | 8,189.8 | 2,866.7 → +4.9% |
| light.build_docs | 47 | 5,571.1 ms | 9,352.9 | 5,242.5 → +6.3% |
| light.identity | 47 | 69.5 ms | 190.4 | 66.3 → 持平 |
| light.reconcile | **1** | **24,487.1 ms** | 24,487.1 | — |

- 各车道均值 +2%～+7%，但 **max 出现明显长尾**：photo 9.83 s、video 30.07 s、ocr 4.51 s、vlm 5.00 s。
  这与 reconcile 窗口内 light/heavy 并行占用 CPU 的时间点重合，属**短时争用**而非持续劣化。
- `lane.vlm` 285 − 47 = **238 次视频关键帧** / 31 视频 ≈ **7.7 帧/视频**。
- `Starting merge` **70 次 / 15.3 min ≈ 4.6/min**；WARN=0、ERROR=0。

### 状态
- **索引未收敛**：content 仍在增长且速率回升，object 稳定。
- reconcile 机制已完全量化：**每小时一次、20–25 s、只占 light 车道**。
- 只读；未改代码、未重启、未清理。
---

## §17.103 现场记录 19:37–19:52 CST（只读轮询；content 19.4/min，全车道延迟下降 14–21%）

### 采样窗口
- 起点：19:37:03（§17.102 终点：content 108,479）
- 终点：19:52:42（doctor 19:52:42，meta 19:52:59）
- 窗口 **15.7 分钟**；未启停进程、未改设置。

### 索引计数
| 指标 | 19:37:03 | 19:52:42 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 108,479 | 108,783 | **+304** |
| hashes | 32,199 | 32,268 | **+69** |
| files | 15,522 | 15,522 | 0 |
| expected / skipped | 15,658 / 136 | 15,658 / 136 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |

- content 速率 **19.4/min**；连续五窗：13.4 → 13.4 → 20.7 → **19.4** /min。
- 哈希本次 **+69（4.4/min）**，高于上两窗的 3.1–3.4/min，说明扫尾并未单调减速。
- object / `files` / `expected_total` / `skipped_total` / `pending` 全部不变。

### 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 19:52:59 | 158,377 | 22 | 16,084 | 560 | 15,524 |
| content-index | 19:52:59 | 850,573 | 18 | 126,554 | 17,771 | 108,783 |

- object：maxdoc **+104**、deletes **+104**、可见 **0** ⇒ 纯替换；段数 19→22。
- content：maxdoc **+857**、deletes **+553**、可见 **+304** ⇒ 写放大 **≈2.8:1**。
- 写放大五窗序列：5.8 → 1.6 → 3.3 → 3.9 → 2.5 → **2.8** ⇒ 稳定在 **2.5–3.9:1** 区间，
  5.8:1 是异常短窗尖峰，不构成持续劣化。

### 进程资源
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,912.8 | −1.3 | 604.2 | −5.3 | **0.33** |
| llama-server | 1,300.7 | +4.7 | 864.4 | +4.8 | **3.03** |
| OmniRepere GUI | 233.5 | 0 | 112.5 | −0.2 | 0 |
| personal-queryd | 119.5 | +0.6 | 80.4 | +0.2 | — |
| personal-searchd | 2.2 | 0 | 21.6 | 0 | 0 |

- indexd Private 已连续三窗稳定在 **1,912–1,914 MB**，无增长趋势。
- 常驻 Private 合计 **≈3,569 MB**。
- llama 仍 **3.03 核**、累计 48,110 s（13.4 小时）；Private 连续微幅回升 +4.7 MB，仍属 KV/缓冲波动。
- 磁盘未变。

### 车道统计（11:37–11:52 UTC / 19:37–19:52 CST，已去重）
| 车道 | n | 均值 | 对比 §17.102 |
|---|---:|---:|---|
| heavy.photo | 68 | **4,753.7 ms** | 5,868.4 → **−19.0%** |
| heavy.video | 35 | **17,557.4 ms** | 20,484.0 → **−14.3%** |
| lane.vlm | 334 | **2,058.0 ms** | 2,479.2 → **−17.0%** |
| lane.ocr | 67 | **1,801.9 ms** | 2,272.3 → **−20.7%** |
| lane.clip | 68 | 190.5 ms | 218.8 → −12.9% |
| lane.bge | 102 | 41.2 ms | 52.2 → −21.1% |
| lane.picodet | 333 | 136.6 ms | 151.5 → −9.8% |
| lane.photo_pipeline | 334 | 2,556.5 ms | 3,005.9 → −14.9% |
| light.build_docs | 68 | 4,507.4 ms | 5,571.1 → −19.1% |
| light.identity | 68 | 57.0 ms | 69.5 → −18.0% |

- **全车道同向下降 10–21%**，且下降幅度与上窗 reconcile 争用窗口的消失一致：
  上窗含 reconcile（24.5 s 占用 light）与并行争用，本窗无 reconcile。
- 吞吐同时上升：本窗 68 张照片（4.3 张/min）vs 上窗 47 张（3.1 张/min），
  说明「延迟下降 + 吞吐上升」不是采样偏差，而是真实的资源释放（无 hourly 校准争用）效果。
- `lane.vlm` 334 − 68 = **266 次视频关键帧** / 35 视频 ≈ **7.6 帧/视频**。
- `Starting merge` **90 次 / 15.7 min ≈ 5.7/min**；WARN=0、ERROR=0。

### 状态
- **索引未收敛**：content 与哈希仍增长。
- 结论强化：reconcile 的 24–28 s light 停顿有**可测量的吞吐代价**，
  每小时窗口吞吐约下降 25–30%，不仅是「延迟数字变大」。
- 只读；未改代码、未重启、未清理。
---

## §17.104 现场记录 19:52–20:08 CST（含"突然崩溃"排查：进程未崩溃，GUI 窗口被自身隐藏）

### A. "崩溃"排查结果（只读取证）

#### 进程层：无崩溃
| 进程 | PID | StartTime | 状态 |
|---|---:|---|---|
| personal-indexd | 71860 | 2026-10-31 01:41:05 | 存活，CPU 持续增长 |
| personal-queryd | 103840 | 2026-10-31 01:41:07 | 存活 |
| personal-searchd | 11456 | 2026-10-31 01:41:05 | 存活 |
| OmniRepere (GUI) | 105340 | 2026-10-31 02:05:45 | 存活，Handles 1466 / Threads 50 |
| llama-server | 7196 | 2026-11-02 15:33:12 | 存活 |

- **所有进程的 StartTime 均未变化** ⇒ 没有任何进程被重启或重新拉起。
- Windows Application 日志近 60 分钟**无 Error/Critical/Warning**；
  System 日志仅有与项目无关的 `Schannel 36871`（TLS）与两条 `Service Control Manager 7040`（服务配置变更）。
- `_tmp` 全盘近 6 小时**无 .dmp / .wer / .crash 文件**；`%LOCALAPPDATA%\Microsoft\Windows\WER` 同样为空。

#### 窗口层：窗口存在但不可见
```text
hwnd=441786592 cls=WinUIDesktopWin32WindowClass title=OmniRepere
IsWindowVisible = False
DwmGetWindowAttribute(DWMWA_CLOAKED) = 0   （未被 DWM 遮蔽）
IsIconic = False                            （未最小化）
GetWindowRect = (910,303)-(2030,889)        （1120×586，正常尺寸）
GetWindowLong(GWL_STYLE) = 0x04000000       （WS_VISIBLE 位已清除）
```

- 结论：**窗口对象完好、位置尺寸正常、未被 DWM cloak、未最小化，
  但 `WS_VISIBLE` 被清除** ⇒ 是应用自己调用了隐藏（`ShowWindow(SW_HIDE)`），
  之后**没有再被显示回来**。
- 因此用户看到的"突然崩溃"= **GUI 消失在桌面、且无法恢复显示**，
  而不是进程退出或渲染崩溃。进程仍在跑（CPU 250.7 s、句柄未泄漏增长）。
- `Process.Responding = True` 在此状态下不可靠：进程无可见顶层窗口时该属性近乎恒为 True，
  不能作为"GUI 健康"的证据。

#### 日志层：GUI 完全没有日志
- `_tmp/staging/OmniRepere/Release/data/logs/` 下只有 `indexd.log`、`indexd.log.1`、
  `daemon.log`、`queryd.log`；**没有任何 GUI 日志文件**。
- 近 2 小时内唯一被写入的日志文件是 `data\logs\indexd.log`（996.1 KB），
  说明 GUI 侧既不写日志、也无崩溃记录 ⇒ **无法定位隐藏发生的确切时刻与原因**。
- 已登记为 **KI-24**（GUI 无日志 + 窗口隐藏不可恢复）。

#### 未能确认的部分
- 无法确认隐藏是由(a) 失焦自动隐藏逻辑、(b) 全局热键状态机、(c) 托盘/单实例锁、
  还是(d) WinUI 窗口生命周期错误触发。
- 无法确认用户是否已尝试热键唤回；按指令未激活窗口、未发送任何输入。

### B. 索引仍在正常推进（未受影响）
| 指标 | 19:52:42 | 20:08:05 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 108,783 | **109,099** | **+316** |
| hashes | 32,268 | 32,313 | +45 |
| files / expected / skipped | 15,522 / 15,658 / 136 | 同 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |

- content 速率 **20.9/min**（19:52–20:08，15.1 分钟）。
- 连续六窗速率：13.4 → 13.4 → 20.7 → 19.4 → **20.9** /min，近三窗稳定在 ~20/min。
- **GUI 窗口消失不影响后端索引**：indexd 与 llama 全程未中断，`↻no`、`offline=no`。

### C. 段与写放大
| 平面 | lwt | opstamp | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|---:|
| object-index | 20:08:05 | 158,894 | 15 | 16,170 | 646 | 15,524 |
| content-index | 20:08:05 | 855,181 | 22 | 127,458 | 18,359 | 109,099 |

- object：maxdoc +86、deletes +86、可见 0 ⇒ 纯替换。
- content：maxdoc **+904**、deletes **+588**、可见 **+316** ⇒ 写放大 **≈2.9:1**，
  与近四窗的 2.5–3.9:1 一致。

### D. 进程资源
| 进程 | priv MB | Δ | ws MB | Δ | cpu 核（本窗） |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,919.0 | +6.2 | 613.4 | +9.2 | **0.30** |
| llama-server | 1,299.7 | −1.0 | 863.6 | −0.8 | **3.01** |
| OmniRepere GUI | 233.5 | 0 | 112.3 | −0.2 | **0.00** |
| personal-queryd | 119.5 | 0 | 81.6 | +1.2 | — |
| personal-searchd | 2.2 | 0 | 21.6 | 0 | 0 |

- 常驻 Private 合计 **≈3,574 MB**。
- **GUI 本窗 CPU 增量为 0.00 核**（250.70 → 250.70 s），进一步佐证 GUI 已完全静止：
  窗口隐藏后 UI 线程不再承担任何渲染/绘制工作，属"冻结但未崩溃"状态。
- llama 连续多窗稳定 **3.0 核**，累计 50,855 s（14.1 小时），仍未卸载。

### E. 车道统计（11:52–12:06 UTC / 19:52–20:06 CST，已去重）
| 车道 | n | 均值 | 对比 §17.103 |
|---|---:|---:|---|
| heavy.photo | 48 | 5,399.1 ms | 4,753.7 → +13.6% |
| heavy.video | 37 | 17,344.4 ms | 17,557.4 → −1.2% |
| lane.vlm | 330 | 2,062.3 ms | 2,058.0 → 持平 |
| lane.ocr | 48 | 2,207.3 ms | 1,801.9 → **+22.5%** |
| lane.clip | 48 | 210.5 ms | 190.5 → +10.5% |
| lane.bge | 85 | 50.9 ms | 41.2 → +23.5% |
| lane.picodet | 329 | 137.3 ms | 136.6 → 持平 |
| lane.photo_pipeline | 330 | 2,521.1 ms | 2,556.5 → 持平 |
| light.build_docs | 48 | 5,144.4 ms | 4,507.4 → **+14.1%** |
| light.identity | 48 | 64.4 ms | 57.0 → +13.0% |

- 主要车道（vlm / picodet / photo_pipeline / video）持平；OCR 与 bge 小幅回升，
  属正常抖动区间，未出现系统性劣化。
- `lane.vlm` 330 − 48 = **282 次视频关键帧** / 37 视频 ≈ **7.6 帧/视频**。
- `Starting merge` **78 次 / 14.2 min ≈ 5.5/min**；WARN=0、ERROR=0。

### 状态
- **索引未收敛**，但后端健康；**GUI 处于"窗口隐藏且未恢复"的冻结状态**。
- 只读；未改代码、未重启任何进程、未尝试唤回窗口。
## §17.105 现场记录 20:23–20:29 CST（重索引未结束：剩余量重算 + ETA）

### A. 直接结论

**重索引没有结束。** 本轮不是"残留重跑"，而是在继续处理**首次 heavy 通路中尚未完成的文件**：

- 窗口内 98 个 distinct heavy object，与 12:00Z 之前已完成的 10,523 个 distinct object **交集为 0** ⇒
  没有任何一个对象被重复处理。
- 剩余量按目录真实总数扣除 distinct 已完成量重算：
  | 类别 | 已完成（distinct） | 目录总数 | 剩余 |
  |---|---:|---:|---:|
  | 图片 | 6,692 | 9,285 | **2,593** |
  | 视频 | 3,989 | 5,923 | **1,934** |
  | 合计 | 10,681 | 15,208 | **4,527** |
- 按本窗口实测单件均值（photo 5.06 s / video 18.5 s）与**单车道串行**特性估算：
  `2,593×5.06 + 1,934×18.5 ≈ 48,900 s ≈ 13.6 h` ⇒ **ETA 约 2026-11-03 10:00 CST**（±1.5 h）。

### B. 读数（20:26:18 CST / 12:26:18 UTC）

| 项 | 20:23:27 | 20:26:18 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 109,349 | **109,377** | +28 |
| hashes | 32,373 | 32,382 | +9 |
| files / expected / skipped | 15,522 / 15,658 / 136 | 同 | 0 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |
| generations object / content | 13,830 / 13,805 | 13,846 / 13,821 | +16 / +16 |

- content 速率：2.85 min +28 ⇒ **9.8/min**；连续八窗：13.4 → 13.4 → 20.7 → 19.4 → 20.9 → 16.2 → **9.8** /min，
  继续呈 7–39/min 的无规律波动（KI-19 / KI-23 维持）。
- `files=15,522 + skipped=136 = 15,658 = expected_total` ⇒ **扫描平面已完成**，剩余工作全部在 heavy 内容通路。
- `heavy=4,097` 仍是 `HEAVY_QUEUE_CAP(4096)+1` 饱和哨兵，**不可作为待办量**（KI-17 维持）。

### C. 段与写放大（20:26:05 落盘）

| 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|
| object-index | 19 | 16,276 | 752 | **15,524** |
| content-index | 19 | 128,358 | 18,979 | **109,379** |

- 相对 20:23:42：object maxdoc +16 / deletes +16 / 可见 **0** ⇒ 仍为纯替换式，**object 平面稳定**。
- content maxdoc **+159**、deletes **+116**、可见 **+43** ⇒ 写放大 **≈3.7:1**（20:23 窗为 3.2:1，
  仍落在 2.5–3.9:1 稳态区间内，无异常尖峰）。

### D. 车道统计（12:11–12:26 UTC / 20:11–20:26 CST，已去重）

| 车道 | n | 均值 |
|---|---:|---:|
| heavy.photo | 57 | 5,063.1 ms |
| heavy.video | 35 | 18,495.8 ms |
| lane.vlm | 328 | 2,160.8 ms |
| lane.ocr | 57 | 1,865.8 ms |
| lane.clip | 57 | 192.5 ms |
| lane.bge | 92 | 43.6 ms |
| lane.picodet | 328 | 133.0 ms |
| lane.photo_pipeline | 328 | 2,618.6 ms |
| light.build_docs | 57 | 4,802.9 ms |
| light.identity | 57 | 61.4 ms |

- `lane.vlm 328 − heavy.photo 57 = 271` 次视频关键帧 / 35 视频 ≈ **7.7 帧/视频**，与历史 7.9 一致。
- `Starting merge` **82 次 / 15.4 min ≈ 5.3/min**；本窗 **WARN=0、ERROR=0**。
- 车道耗时相对 12:06–12:23 窗全部在 ±5% 内（photo 5,283→5,063、video 19,314→18,496、vlm 2,243→2,161）
  ⇒ KI-23 的尾段耗时上升趋势继续处于反转后的平稳状态。

### E. 资源（20:27:20 CST，来自 resources.csv）

| 进程 | Private | WS | CPU 累计 | 本窗核数 |
|---|---:|---:|---:|---:|
| personal-indexd | 1,943.5 MB | 636.0 MB | 78,236.5 s | 0.90 |
| llama-server | 1,365.4 MB（Get-Process） | 907.8 MB | 54,173.8 s | ≈3.1 |
| OmniRepere | 233.5 MB | 112.4 MB | 251.3 s | 0.00 |
| personal-queryd | 119.5 MB | 83.1 MB | 3,800.7 s | 0.00 |
| personal-searchd | 2.2 MB | 21.6 MB | 0.0 s | 0.00 |

- 常驻 Private 合计 **≈3,664 MB**；indexd 本窗核数升至 0.90（上一窗 0.26），属 batch 提交期抖动，非趋势。
- llama-server **仍未 TTL 卸载**（CPU 持续增长），符合"heavy 未完成"的判定。
- WS 被 Windows 修剪，**Private 才是真实占用**（口径维持）。

### F. GUI 状态复查（20:23:27 / 20:27 两次）

```text
hwnd=441786592 cls=WinUIDesktopWin32WindowClass title=OmniRepere
IsWindowVisible=False  cloaked=0  iconic=False  WS_VISIBLE=False
```

- 隐藏状态已持续 **≥20 分钟且未自行恢复**，UI 线程近乎静止（CPU 250.70 → 251.20 → 251.28 s）。
- 其余顶层窗口（WorkerW / GDI+ Hook / .NET BroadcastEventWindow / MSCTFIME / IME）均为常规不可见辅助窗口，
  与隐藏无因果关系。
- **KI-24 维持**：GUI 无任何日志，无法定位隐藏触发点；按指令未激活窗口、未发送输入。

### G. 下一观察点

- **12:34 UTC / 20:34 CST** 预期第 6 次 `light.reconcile`（前五次 19.7–24.5 s，仅阻塞 light 车道）——专门记录。
- 收敛判定（须全部满足）：content 连续 ≥10 min 零增长；llama-server TTL 卸载；无 offline/reconcile 告警；object 已稳定（✅）。
## §17.106 现场记录 20:34–20:36 CST（第 6 次 light.reconcile：37.41 s，新极值）

### A. reconcile 事件（root_id=6）

```text
2026-11-02T12:35:03.552Z  开始（推算）
2026-11-02T12:35:40.962Z  light.reconcile 完成  micros=37412020  (37.41 s)
```

| 次序 | 完成时刻（UTC） | 耗时 |
|---|---:|---:|
| #1 | 07:33:10 | 41,503.03 s（异常，已单列 KI-21） |
| #2 | 07:33:32 | 22.61 s |
| #3 | 08:33:52 | 19.73 s |
| #4 | 09:34:17 | 24.48 s |
| #5 | 10:34:38 | 21.37 s |
| #6 | **12:35:40** | **37.41 s** ← 正常区间新高 |

- 间隔：11:35:03 → 12:35:40 = **60 min 37 s**，周期仍为每小时一次。
- **37.41 s 超出此前 19.7–24.5 s 正常带 53%，首次出现接近翻倍的正常态耗时。**
  与 content-index 段数由 26 降至 19 同步，初步判断与 reconcile 期间并发持有 reader/writer 争用有关，
  但**未取得代码层证据，仅作观察**（记入 KI-21 观察项，不改变结论）。
- 耗时并未随索引推进单调变化（21.37 → 37.41），因此**不能用"负载下降 ⇒ reconcile 变快"外推**。

### B. 阻塞范围（本次与第 5 次不同）

| 项 | #5（11:35:03） | #6（12:35:40） |
|---|---|---|
| light 车道停顿时长 | 28.26 s | **24.0 s**（12:35:22 → 12:35:46） |
| heavy 车道 | 未停 | **未停**（heavy.photo 12:35:17 / 12:35:22，heavy.video 持续） |
| lane.vlm | 未停 | **未停**（12:35:08 / 12:35:16 / 12:35:22 / 12:35:25 连续） |

- 结论维持：**reconcile 只阻塞 light 车道**；heavy 与 VLM 通路不受影响。
- 本次 reconcile 记录本身耗时 37.4 s，但 light 实际停顿 24.0 s，差值来自末尾的管道重启（5–6 s）
  与 reconcile 起点的非阻塞准备阶段。

### C. 同步读数

| 项 | 20:26:18 | 20:35:21（reconcile 中） | 20:36:04（reconcile 后） |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 15,524 |
| content_docs | 109,377 | 109,477 | **109,481** |
| hashes | 32,382 | 32,415 | 32,416 |
| generations object / content | 13,846 / 13,821 | 13,899 / 13,874 | 13,901 / 13,876 |
| doctor 告警 | heavy-pending | **heavy-pending,reconcile** | heavy-pending |
| `↻` 标记 | no | **yes** | **no** |

- content 速率：20:26:18 → 20:36:04，9.77 min +104 ⇒ **10.6/min**（连续九窗：
  13.4 → 13.4 → 20.7 → 19.4 → 20.9 → 16.2 → 9.8 → **10.6** /min）。
- `↻yes` 在 doctor 上可见，且与 `reconcile` 告警同时出现 ⇒ **doctor 能正确暴露 reconcile 状态**，
  这是可用性上的正面发现（可作为设置页状态显示的数据源）。
- 本窗 WARN=0、ERROR=0；`offline=no` 全程不变。
## §17.107 现场记录 20:48 CST（KI-24 更正：GUI 隐藏属随需唤醒设计；索引继续推进）

### A. 重要更正：KI-24 的定性撤回

用户澄清：**quick search 的 GUI 是随需唤醒的程序，只有需要时才被唤起。**

- ⇒ 窗口 `WS_VISIBLE=False` 是**预期设计**，不是"隐藏状态卡死"，也不是崩溃。
- 本报告 §17.104 / §17.105 / §17.106 中关于"隐藏不可恢复"的**推断全部撤回**，
  但**同一小节中的进程层取证结论仍然有效且不受影响**：
  - 五个 PID 的 StartTime 均未变化 → 无进程重启；
  - 近 6 小时无 `.dmp`/`.wer`，Application/System 事件日志无本项目相关 Error/Critical/Warning。
  这两点是客观证据，与"窗口是否应可见"无关。
- 客观印证（20:47:48 采样）：

  | 时刻 | GUI Private | GUI WS | GUI CPU 累计 |
  |---|---:|---:|---:|
  | 20:36:04 | 233.5 MB | 112.4 MB | 251.3 s |
  | 20:47:48 | **235.3 MB** | **149.2–156.5 MB** | **256.5 s** |

  WS 一次性上升约 37–44 MB、CPU +5.2 s，而窗口查询结果仍为 `visible=False`
  ⇒ **GUI 在隐藏态下被调用过一次并完成了实际工作**，与"唤醒 → 工作 → 再次隐藏"一致。
  这解释了此前 `visible=False` 且 CPU 近乎静止的观测：那是两次唤醒之间的空闲态。
- **保留的问题（KI-24 缩减版）**：GUI 侧没有任何日志。
  隐藏既然属于设计行为，日志的作用从"排查崩溃"转为**运行时可诊断性**：
  需要记录唤醒时刻、触发来源（热键/点击）、查询发起、异常退出；
  否则用户报告"唤不起来"时仍无任何线索。
- **作废的建议**：强制 `ShowWindow(SW_SHOW)` 兜底、托盘 health 自检自动恢复窗口
  —— 这两条基于"窗口应常驻可见"的错误前提，不应实施。

### B. 索引读数（20:48:20 CST / 12:48:20 UTC）

| 项 | 20:36:04 | 20:48:20 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 109,481 | **109,621** | +140 |
| hashes | 32,416 | 32,449 | +33 |
| generations object / content | 13,901 / 13,876 | 13,965 / 13,940 | +64 / +64 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |
| files / expected / skipped | 15,522 / 15,658 / 136 | 同 | 0 |
| `↻` / offline | no / no | **no / no** | — |

- content 速率：12.27 min +140 ⇒ **11.4/min**（连续十窗 13.4 → 13.4 → 20.7 → 19.4 → 20.9 → 16.2 → 9.8 → 10.6 → **11.4** /min）。
- object 平面继续 **0 增长**，第三次确认替换式稳定。
- `generations` object/content 本窗同步 +64/+64（此前两窗为 +16/+16），
  提交批次密度上升约 4 倍，但可见计数只 +140 ⇒ 仍是小批量高频提交，写放大需下一窗核实。

### C. 车道统计（12:33–12:48 UTC / 20:33–20:48 CST，已去重）

| 车道 | n | 均值 |
|---|---:|---:|
| heavy.photo | 42 | 5,483.5 ms |
| heavy.video | 38 | 18,734.3 ms |
| lane.vlm | 343 | 2,091.2 ms |
| lane.ocr | 42 | 2,270.1 ms |
| lane.clip | 42 | 200.7 ms |
| lane.bge | 80 | 56.3 ms |
| lane.picodet | 343 | 136.2 ms |
| lane.photo_pipeline | 343 | 2,505.7 ms |
| light.build_docs | 42 | 5,229.1 ms |
| light.identity | 42 | 67.1 ms |
| light.reconcile | 1 | **37,412.0 ms** |

- 视频占比上升：heavy.video 38 件 / 15 min = **2.53 件/min**，高于上一窗 2.33 件/min；
  因此本窗重活时长占比更高（38×18.7 s = 712 s，占 15 min 的 79%）。
- `lane.vlm 343 − heavy.photo 42 = 301` 帧 / 38 视频 ≈ **7.9 帧/视频**。
- 全部车道均值相对上一窗在 ±8% 内波动（photo 5,063→5,484、video 18,496→18,734、vlm 2,161→2,091）
  ⇒ **无耗时劣化趋势**，KI-23 维持"反转后平稳"。

### D. 资源（20:47:48 CST）

| 进程 | Private | WS | CPU 累计 |
|---|---:|---:|---:|
| personal-indexd | 1,937.6 MB | 617.6 MB | 78,582.3 s |
| llama-server | 1,299.7 MB | 863.3 MB | 58,301.1 s |
| OmniRepere | 235.3 MB | 149.2 MB | 256.5 s |
| personal-queryd | 119.8 MB | 82.1 MB | 3,821.6 s |
| personal-searchd | 2.2 MB | 21.6 MB | 0.0 s |

- 常驻 Private 合计 **≈3,594.6 MB**（较 20:27 的 3,664 MB 下降 69 MB，主要是 llama −65.7 MB）。
- llama-server **仍未 TTL 卸载**，CPU 继续线性增长 ⇒ heavy 通路持续繁忙，符合"未完成"判定。
- indexd Private 自 1,943.5 → 1,937.6 MB，处于平台期（±10 MB），无增长趋势。

### E. 结论

- **重索引仍未结束**，剩余量估算维持 §17.105：图片 ~2,593 / 视频 ~1,934，合计 ~4,527 项。
- 本窗估算修正：视频占比升高会使单位时间产出下降，ETA 区间上移到 **13.6–15.0 h**
  ⇒ **2026-11-03 10:00–11:30 CST**。
- 下一观察点：**13:34–13:35 UTC / 21:34–21:35 CST** 第 7 次 reconcile，
  需同时记录 generations 与 content 段数，以验证"耗时与 generations/段数相关"的假设。
## §17.108 现场记录 21:01 CST（content +148；object 合并 19→18 段）

### A. 读数（21:01:28 CST / 13:01:28 UTC）

| 项 | 20:48:20 | 21:01:28 | 增量 |
|---|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 0 |
| content_docs | 109,621 | **109,769** | +148 |
| hashes | 32,449 | 32,490 | +41 |
| generations object / content | 13,965 / 13,940 | 14,037 / 14,012 | +72 / +72 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | — |
| `↻` / offline | no / no | no / no | — |

- content 速率：13.13 min +148 ⇒ **11.3/min**（第十一窗），与上一窗 11.4/min 几乎相同
  ⇒ **近三窗稳定在 10.6–11.4/min**，此前 7–39/min 的剧烈波动已连续三窗未出现。
- 哈希 +41 / 13.13 min ≈ 3.1/min，与 content 增速同步，无空转迹象。

### B. 段与写放大（21:01 落盘）

| 平面 | 20:26:05 | 21:01 | 变化 |
|---|---:|---:|---:|
| object segs / maxdoc / deletes / visible | 19 / 16,276 / 752 / 15,524 | **18 / 16,467 / 943 / 15,524** | 段 −1、maxdoc +191、deletes +191、可见 **0** |
| content segs / maxdoc / deletes / visible | 19 / 128,358 / 18,979 / 109,379 | **23 / 130,056 / 20,283 / 109,773** | 段 +4、maxdoc +1,698、deletes +1,304、可见 +394 |

- **object：段数 19 → 18，说明发生过一次合并；maxdoc 与 deletes 各 +191 且可见恒为 15,524**
  ⇒ 第四次确认纯替换式写入，**object 平面稳定**。
- **content：35.4 min 内 maxdoc +1,698 / 可见 +394 ⇒ 粗算 4.3:1**，
  高于此前 2.5–3.9:1 稳态区间。**但该口径不纯**：区间内段数 19 → 23（新增小段），
  maxdoc 增量包含新段而非仅重复写入，故 4.3:1 只能作**上界**，不能与之前窗口直接比较。
- 下一步需要改用"同段内 maxdoc vs 可见增量"或直接读段级 stats，才能得到可信写放大；
  在拿到该口径前，**不把 4.3:1 登记为回归**。

### C. 车道统计（12:48–13:01 UTC / 20:48–21:01 CST，已去重）

| 车道 | n | 均值 |
|---|---:|---:|
| heavy.photo | 41 | 5,427.5 ms |
| heavy.video | 31 | 18,697.9 ms |
| lane.vlm | 291 | 2,126.4 ms |
| lane.ocr | 41 | 1,998.1 ms |
| lane.clip | 41 | 187.9 ms |
| lane.bge | 72 | 48.4 ms |
| lane.picodet | 291 | 133.3 ms |
| lane.photo_pipeline | 291 | 2,541.6 ms |
| light.build_docs | 41 | 5,174.2 ms |
| light.identity | 41 | 62.0 ms |

- `Starting merge` **67 次 / 13.2 min ≈ 5.1/min**；**WARN=0、ERROR=0**。
- 视频速率回落：heavy.video 31 件 / 13.2 min = **2.35 件/min**（上一窗 2.53）。
- 全车道均值相对上一窗波动 ≤3%（photo 5,484→5,428、video 18,734→18,698、vlm 2,091→2,126）
  ⇒ 无劣化趋势。

### D. 资源（21:01:28 CST）

| 进程 | Private | WS | CPU 累计 |
|---|---:|---:|---:|
| personal-indexd | 1,921.3 MB | 613.1 MB | 78,791.4 s |
| llama-server | 1,299.1 MB | 862.6 MB | 60,694.2 s |
| OmniRepere | 235.3 MB | 149.2 MB | 256.9 s |
| personal-queryd | 120.8 MB | 83.9 MB | 3,837.3 s |

- 常驻 Private 合计 **≈3,576.5 MB**，连续三窗在 3,576–3,665 MB 区间，**平台期确认**。
- indexd Private 1,937.6 → **1,921.3 MB**（−16.3），为段合并后的释放，不属增长。
- llama-server 仍在线（CPU 58,301 → 60,694 s，+2,393 s / 13.13 min ≈ **3.03 核**），
  与 heavy.video 的 31 件 × 7.9 帧 VLM 调用量匹配。

### E. 结论

- 索引**仍在推进且速率稳定**，剩余量估算不变（图片 ~2,593 / 视频 ~1,934）。
- 近三窗速率稳定 10.6–11.4/min，ETA 可用该速率重算：
  `(2,593×5.43 + 1,934×18.7) ≈ 50,250 s ≈ 14.0 h` ⇒ **2026-11-03 约 11:00 CST**。
- 下一观察点：**13:34–13:35 UTC / 21:34–21:35 CST** 第 7 次 reconcile（同时记录 generations 与段数）。
### F. §17.108 更正值（同一轮内自校）

- 上文 D 节写"llama-server CPU +2,393 s / 13.13 min ≈ **3.03 核**"，**数值有误**。
  正解：20:47:48 → 21:01:28 = **820 s**，`2,393.1 / 820 = 2.92 核`。
- 同一口径补记 indexd：`78,791.4 − 78,582.3 = 209.1 s / 820 s = 0.255 核`。
- 其余读数（Private/WS/累计 CPU 绝对值）不受影响，测量来源为 `resources.csv` 与 `Get-Process`。
## §17.109 现场记录 21:36–21:43 CST（第 7 次 reconcile 25.12 s；**两项测量口径更正**）

### A. 第 7 次 light.reconcile：25.12 s，回归正常带

```text
2026-11-02T13:36:06.273058Z  light.reconcile  micros=25119009  (25.12 s)  root_id=6 bytes=0
```

| 次序 | 完成时刻（UTC） | 耗时 | 与上一次间隔 |
|---|---:|---:|---:|
| #3 | 08:33:52 | 19.73 s | 60 min 19 s |
| #4 | 09:34:17 | 24.48 s | 60 min 25 s |
| #5 | 11:35:03 | 24.49 s | — |
| #6 | 12:35:40 | **37.41 s** | 60 min 37 s |
| #7 | **13:36:06** | **25.12 s** | **60 min 25 s** |

- **#7 回到 25 s 量级** ⇒ §17.106 中"37.41 s 接近翻倍、疑似趋势"的判断**不再成立**，
  该值应视为**单次离群点**，不是劣化趋势。KI-21 的"耗时随 generations 增长"假设**未获支持**。
- 周期稳定性极好：60 min 19 s / 60 min 25 s / 60 min 37 s / 60 min 25 s（抖动 ≤18 s）。

### B. 测量口径更正一：`light.build_docs` 只对 photo 发出，不是 light 车道的通用心跳

逐条核对同一秒内的 `object_id`：

```text
13:20:01 heavy.photo       16247775989509247424
13:20:01 light.build_docs  16247775989509247424   ← 同一 object
13:20:14 heavy.video       16248623672483556816   ← 无 light.build_docs
13:20:54 heavy.video       16253807142962663850   ← 无 light.build_docs
13:21:08 heavy.video       16254425553950637546   ← 无 light.build_docs
13:21:29 heavy.photo       16257895261693154830
13:21:29 light.build_docs  16257895261693154830   ← 同一 object
```

- 统计验证：13:01–13:39 UTC 窗口内 `light.build_docs=135`、`heavy.photo=135`、`heavy.video=87`，
  **前者与 photo 计数完全相等**，且 object_id 一一对应（个别相差 1 s）。
- ⇒ **`light.build_docs` 是 photo 流水线的一个阶段，不是所有文件都会经过的心跳**。
  视频不产生该行。
- 因此 **§17.106 B 节用"light.build_docs 时间间隔"衡量车道停顿的做法无效**：
  该间隔里的"空档"其实是连续处理视频造成的，不是阻塞。

### C. 测量口径更正二：**撤回"reconcile 只阻塞 light 车道"的结论**

在每次 reconcile 的实际窗口 `[end − duration, end]` 内统计 photo / video 完成数：

| reconcile 完成 | 时长 | 窗口（UTC） | 窗口内 photo | 窗口内 video |
|---|---:|---|---:|---:|
| 08:33:52 | 19.73 s | 08:33:32–08:33:52 | 0 | 2 |
| 09:34:17 | 24.48 s | 09:33:52–09:34:17 | **3** | 1 |
| 10:34:38 | 21.37 s | 10:34:16–10:34:38 | **1** | 1 |
| 11:35:03 | 24.49 s | 11:34:38–11:35:03 | **1** | 1 |
| 12:35:40 | 37.41 s | 12:35:02–12:35:40 | **4** | 1 |
| 13:36:06 | 25.12 s | 13:35:40–13:36:06 | **3** | 1 |

- 6 次里有 5 次 reconcile 窗口内**仍有 photo 完成**（最多 4 个）。
  若 light 车道被 reconcile 阻塞，photo 不可能在窗口内完成。
- ⇒ **正确结论：reconcile 期间 light / heavy 两条流水线都继续工作，未观察到车道阻塞。**
  §17.103 / §17.106 的"仅阻塞 light、停顿 28.26 s / 24.0 s"**全部撤回**，
  那两个"停顿"实为连续视频处理造成的自然间隔。
- 仍成立的只有：**reconcile 本身耗时 19.7–25.1 s（离群 37.4 s），每小时一次**，
  以及 doctor 能正确暴露 `reconcile` 告警与 `↻yes`。
- reconcile 的真实代价（CPU/IO/查询影响）**尚无证据**，需专门的 resources 采样对齐，
  当前不得断言它影响前端查询。

### D. 索引读数

| 项 | 21:01:28 | 21:36:49 | 21:43:06 | 增量（21:01→21:43） |
|---|---:|---:|---:|---:|
| object_docs | 15,524 | 15,524 | 15,524 | 0 |
| content_docs | 109,769 | 110,405 | **110,543** | **+774** |
| hashes | 32,490 | 32,619 | — | +129 |
| generations object / content | 14,037 / 14,012 | 14,245 / 14,220 | — | +208 / +208 |
| pending / heavy | 0 / 4,097 | 0 / 4,097 | 0 / 4,097 | — |

- content 速率 21:01:28 → 21:43:06（41.6 min）：**774 / 41.6 = 18.6/min**，
  明显高于前两窗 11.3–11.4/min，第十二窗速率**上升 64%**。
- 这是连续十一窗里第二高的稳定窗（仅次于 20.7/min），**再次印证速率非单调**（KI-19 维持）。
- 哈希 129 / 35.4 min ≈ 3.6/min，与 content 增速比例协调。

### E. 段与合并（21:43 落盘）

| 平面 | 21:01 | 21:43 | 变化 |
|---|---:|---:|---:|
| object segs / maxdoc / deletes / visible | 18 / 16,467 / 943 / 15,524 | **18 / 16,094 / 570 / 15,524** | maxdoc −373、deletes −373、可见 0 |
| content segs / maxdoc / deletes / visible | 23 / 130,056 / 20,283 / 109,773 | **21 / 132,330 / 21,787 / 110,543** | 段 −2、maxdoc +2,274、deletes +1,504、可见 +770 |

- **object：maxdoc 与 deletes 同步 −373 而可见不变** ⇒ 这是**合并压实（compaction）**，
  不是删除数据。段数维持 18。**object 平面稳定，第五次确认。**
- **content：段数 23 → 21（合并）**，可见 +770；maxdoc +2,274 中包含合并后的重新计入，
  因此**仍不能用于计算写放大**。段级口径待补。
- 关键新事实：**content 可见增量 770 与 content_docs 增量 774 几乎一致**（差 4，来自采样时刻差）
  ⇒ 计数读数与索引落盘一致，**未发现计数漂移**。

### F. 资源（21:43:06 CST）

| 进程 | Private | WS | CPU 累计 |
|---|---:|---:|---:|
| personal-indexd | 1,914.8 MB | 617.3 MB | 79,558.0 s |
| llama-server | 1,298.3 MB | 862.8 MB | 68,367.3 s |
| OmniRepere | 235.3 MB | 112.0 MB | 257.9 s |
| personal-queryd | 119.8 MB | 83.5 MB | 3,879.3 s |
| personal-searchd | 2.2 MB | 21.6 MB | 0.0 s |

- 常驻 Private 合计 **≈3,570.4 MB**，连续四窗稳定在 3,570–3,665 MB，**平台期确认**。
- indexd：21:01:28 → 21:43:06（2,498 s）CPU +766.6 s ⇒ **0.31 核**。
- llama-server：同窗 CPU +7,673.1 s ⇒ **3.07 核**，与 heavy.video 87 件 × 7.9 帧的 VLM 负载一致。
- llama 仍未 TTL 卸载 ⇒ heavy 通路持续繁忙，**索引未结束**。

### G. 结论

- **重索引仍未结束**；剩余量估算维持图片 ~2,593 / 视频 ~1,934。
- 本窗速率 18.6/min 高于前期，ETA 区间相应前移。以实测单件耗时计算：
  `2,593×5.21 + 1,934×18.25 ≈ 48,800 s ≈ 13.6 h` ⇒ **2026-11-03 约 10:30–11:30 CST**。
- 下一观察点：**14:34–14:37 UTC / 22:34–22:37 CST** 第 8 次 reconcile，
  并补做 **reconcile 窗口的资源对齐采样**，以量化其真实 CPU/IO 成本。
## 17.110 只读轮询（2026-11-02 21:47–21:50 CST）— 第 13 窗，content 速率升至 39.7/min

### A. doctor（21:47:03 CST / 13:47:03 UTC）
`	ext
doctor warn heavy-pending
daemon ok server=0.1.0 protocol=0.22
status uptime_ms=245156959
index paused=false object_docs=15524 content_docs=110700 pending=0 heavy=4097
generations object=14312 content=14287
scan expected_total=15658 skipped_total=136
#6 ↻no 🤖up files=15522 expected=15658 skipped=136 denied=0 hashes=32660c/0r offline=no
`
- pending=0、iles+skipped=15,658=expected ⇒ 扫描平面依旧完成，剩余全部在 heavy 内容通路。
- heavy=4097 仍为 HEAVY_QUEUE_CAP(4096)+1 饱和哨兵，不可解读为待办量（KI-17）。
- content_docs 21:43:06 → 21:47:03 由 110,543 增至 **110,700**，本窗 **+157 / 3.95 min = 39.7/min**。
  这是本轮观测到的最高速率，也是连续第二窗加速（上一窗 18.6/min，再上一窗 11.3/min）。
  ⇒ 再次印证 KI-19 / KI-23：速率非单调，任何单窗外推都不可靠。

### B. 段与合并（meta.json，21:47 落盘）
| 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|
| object-index | 14（前 18） | 16,133（前 16,094） | 609（前 570） | **15,524（不变）** |
| content-index | 24（前 21） | 132,676（前 132,330） | 21,965（前 21,787） | **110,711（前 110,543）** |

- object 平面：段数 18 → 14 再次合并压实；maxdoc 与 deletes 同步 +39，可见文档数保持 15,524
  ⇒ 这是段替换而非新增对象，第六次确认 object 平面稳定。
- content 平面：段数 21 → 24 增加，可见增量 168 与 doctor 增量 157 同量级 ⇒ 无计数漂移。

### C. 车道统计（13:39:00–13:47:59 UTC，整行去重）
| 车道 | 行数 | 均值 |
|---|---:|---:|
| heavy.photo | 39 | 4,542.1 ms |
| heavy.video | 23 | 16,244.6 ms |
| lane.vlm | 211 | 1,944.6 ms |
| lane.ocr | 39 | 1,689.4 ms |
| lane.clip | 39 | 174.6 ms |
| lane.bge | 62 | 44.8 ms |
| lane.picodet | 211 | 127.5 ms |
| lane.photo_pipeline | 211 | 2,384.8 ms |
| light.build_docs | 39 | 4,317.1 ms |
| light.identity | 39 | 51.7 ms |

WARN=0 ERROR=0。

### D. 车道计数口径细化（首次按 object_id 去重验证）
本窗新增一项交叉验证：对同一时间窗按 phase 收集**去重 object_id 集合**：
`	ext
heavy.photo        distinct oids = 39
heavy.video        distinct oids = 23
lane.vlm           distinct oids = 62   (= 39 + 23)
lane.picodet       distinct oids = 63
lane.photo_pipeline distinct oids = 62
lane.bge           distinct oids = 62
lane.ocr           distinct oids = 39
lane.clip          distinct oids = 39
light.build_docs   distinct oids = 39
light.identity     distinct oids = 39
`
- lane.vlm / lane.picodet / lane.photo_pipeline 的 **object_id 覆盖了 photo 与 video 两类**，
  但**行数远大于对象数**：211 行 / 62 对象。
  其中 photo 39 件各占 1 行，剩余 172 行全部属于 23 个视频对象 ⇒ **本窗每视频 7.48 次 VLM 调用**，
  与 KI-06 记录的 7.9 帧/视频一致。
- 因此此前用 lane.vlm 行数除以 photo 数得出"每张图多次 VLM"的直觉是错的：
  多出来的行来自**视频关键帧**，不是重复处理同一张图片。
- lane.picodet 去重对象 63 比 62 多 1，说明有 1 个对象的 heavy 行落在窗口外、picodet 行落在窗口内，
  属于窗口边界效应，不是重复入队。
- light.build_docs / light.identity / lane.ocr / lane.clip 的对象集合恰好等于 photo 集合（39），
  再次确认：**这些车道只服务图片，视频不走 build_docs**（与 17.109 的更正一致）。

### E. 进程资源（21:43:06 → 21:47:33 对比）
| 进程 | Private | WS | CPU 累计 | 本窗核数 |
|---|---:|---:|---:|---:|
| personal-indexd | 1,913.2 MB | 610.5 MB | 79,669.9 s | **0.46** |
| llama-server | 1,300.7 MB | 864.0 MB | 69,236.2 s | **3.56** |
| OmniRepere | 235.3 MB | 112.0 MB | 258.0 s | 0.00 |
| personal-queryd | 120.9 MB | 84.8 MB | 3,884.9 s | 0.00 |
| personal-searchd | 2.2 MB | 21.6 MB | 0.0 s | 0.00 |

常驻 Private 合计 **≈3,572.3 MB**，与连续四窗的 3,570–3,665 MB 平台一致。
llama-server 3.56 核持续工作、未 TTL 卸载 ⇒ heavy 通路仍在满负荷推进，索引未结束。

### F. 新发现的测量缺陷（登记 KI-25）
在准备 reconcile 资源对齐采样时检查 _tmp/e2e-measure/resources.csv，发现两项缺陷：

1. **区域化千分位污染 CSV**：5,265 行中有 **2,737 行（52.0%）列数不等于 7**。
   例如 2026-11-02 21:49:14,71860,personal-indexd,1,911.9,609.4,79,679.3,0.10
   中的 1911.9 与 79679.3 被写成 1,911.9 / 79,679.3，直接破坏了列对齐。
   ⇒ 该文件**不能按列索引解析**，只能靠带千分位的正则拆分；此前若有人按列取值会得到错误读数。
2. **llama-server 采样中断**：esources.csv 中 llama-server 行止于 2026-11-02 05:34:56（PID 71188），
   此后 15:33:12 启动的新实例 **PID 7196 从未被写入**。
   ⇒ 采样器只跟踪了启动时捕获的 PID 列表，进程重启后没有重新发现；
   本次 llama 资源数据全部来自独立的 Get-Process 采样，不来自该 CSV。

两项都只影响**测量工具**，不影响业务进程。为完成 reconcile 的资源对齐，
下一轮改为**直接对 PID 采样**（不依赖 resources.csv），并在报告中标注该 CSV 仅作辅助。

### G. 结论
- **重索引仍未结束**；剩余量维持图片 ~2,593 / 视频 ~1,934。
- 本窗速率显著上升（photo 5.5/min、video 3.2/min），按此速率线性外推约 8–10 h；
  但速率已连续三窗大幅波动（11.3 → 18.6 → 39.7/min），**只给区间：2026-11-03 07:00–11:30 CST**。
- 下一观察点：**14:34–14:37 UTC / 22:34–22:37 CST** 第 8 次 reconcile，
  采用**直接 PID 采样**做资源对齐，量化 reconcile 的真实 CPU/IO 成本。
## 17.111 只读轮询（2026-11-02 22:00 CST）— 第 14 窗，indexd 出现 162 MB 瞬时内存尖峰

### A. doctor（22:00:24 CST / 14:00:24 UTC）
`	ext
doctor warn heavy-pending
index paused=false object_docs=15524 content_docs=110819 pending=0 heavy=4097
generations object=14382 content=14357
scan expected_total=15658 skipped_total=136
#6 ↻no 🤖up files=15522 expected=15658 skipped=136 denied=0 hashes=32696c/0r offline=no
`
- content_docs 21:55:07 → 22:00:24 由 110,780 增至 **110,819**，本窗 **+39 / 5.3 min = 7.4/min**。
- 速率序列（连续四窗）：11.3 → 18.6 → 39.7 → 9.9 → **7.4/min**。
  波动幅度近 5 倍 ⇒ KI-19 / KI-23 的"不可外推"结论再次成立。
- hashes 32,686 → 32,696（+10），offline=no、↻no，无异常告警。

### B. meta.json（22:00 落盘）
| 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|
| object-index | 16（前 12） | 16,197（前 16,172） | 673（前 648） | **15,524（不变）** |
| content-index | 20（前 19） | 133,338（前 133,033） | 22,519（前 22,253） | **110,819（+39）** |

### C. object 平面的写入模式（补充 17.110 的口径说明）
连续两次观测到同一现象：
`	ext
21:43 → 21:47 : maxdoc +39, deletes +39, visible +0
21:55 → 22:00 : maxdoc +25, deletes +25, visible +0
`
- maxdoc 与 deletes 增量**完全相同**、isible 恒定 ⇒ 这是 **delete + add 的更新写入**，
  即重分析完成后把同一文件的 object 文档删除再重新插入，而不是新增对象。
  这解释了此前 21:01 → 21:43 的 maxdoc −373 / deletes −373：那是合并把这些墓碑物理回收。
- **但不能据此推出"每次 photo 完成 = 1 次 object 更新"**：
  13:47–13:55 实测 heavy.photo=28，同期 object maxdoc 增量却是 39。
  两者差值说明 meta.json 的提交边界与自然分钟窗口并不对齐（且视频对象同样会更新 object 文档）。
  ⇒ 该数字只能用于判断"有无更新"，不能用于计数校验。
- 对审计的意义：**object 平面存在持续的 delete+add 写放大**，与 KI-15 记录的 content 写放大同源。
  若同一文件被重复重分析，会反复产生墓碑，最终由合并回收。

### D. 每分钟完成数（13:43–13:57 UTC，整行去重）
| 分钟 | heavy.photo | heavy.video | light.build_docs | lane.vlm | lane.picodet |
|---|---:|---:|---:|---:|---:|
| 43 | 3 | 3 | 3 | 22 | 22 |
| 44 | 11 | 1 | 11 | 20 | 20 |
| 45 | 6 | 3 | 6 | 22 | 22 |
| 46 | 4 | 2 | 4 | 26 | 26 |
| 47 | 4 | 3 | 4 | 22 | 22 |
| 48 | 1 | 3 | 1 | 28 | 28 |
| 49 | 1 | 3 | 1 | 24 | 24 |
| 50 | 5 | 2 | 5 | 19 | 19 |
| 51 | 4 | 2 | 5 | 21 | 20 |
| 52 | 3 | 2 | 2 | 22 | 23 |
| 53 | 5 | 3 | 5 | 25 | 25 |
| 54 | 3 | 2 | 3 | 21 | 21 |
| 55 | 2 | 2 | 2 | 21 | 21 |
| 56 | 3 | 2 | 3 | 20 | 20 |
| 57 | 1 | 4 | 1 | 20 | 20 |
| **合计** | **56** | **37** | **56** | **333** | **333** |

- light.build_docs 合计 56 = heavy.photo 合计 56（个别分钟因提交边界错位 1 条），
  **第四次确认：build_docs 只随图片产生，视频不触发**（17.109 更正口径）。
- lane.vlm 合计 333：扣除图片 56 次后剩 277 次，除以 37 个视频 = **每视频 7.49 次 VLM 调用**，
  与 17.110 的 7.48 及 KI-06 的 7.9 帧/视频一致，说明视频关键帧抽取比例稳定。
- 图片吞吐 56/15 min = **3.7/min**，视频 37/15 min = **2.5/min**。

### E. 进程资源与 162 MB 内存尖峰
22:00:24 的瞬时读数与随后 90 秒高频采样对比：

| 时刻 | indexd Private | indexd WS | indexd CPU |
|---|---:|---:|---:|
| 22:00:24（轮询） | **2,075.7 MB** | 770.3 MB | 79,846.4 s |
| 22:00:42（探针） | 1,912.8 MB | 616.1 MB | 79,851.9 s |
| 22:02:07（探针） | 1,913.8 MB | 617.1 MB | 79,867.4 s |

- 22:00:24 的 2,075.7 MB 是**瞬时尖峰**，20 秒内回落到 1,912.8 MB，回落幅度 162.9 MB。
  采样期间（22:00:42–22:02:07）Private 稳定在 1,912.8–1,920.2 MB、WS 616.1–622.8 MB，
  仅在 22:01:46 出现一次 +7.4 MB 的小幅抬升。
- 判断：这是**合并（merge）阶段的临时分配**，与段数 12 → 16 的变化时间吻合；
  峰值已接近此前记录的合并峰值 2,269 MB，说明合并的内存上界仍未收敛。
  ⇒ 保留为资源上界观察项，不视为泄漏（尖峰后完全回落）。
- 其余进程（22:00:24）：llama-server 1,296.8 MB / 860.9 MB / 71,603.1 s；
  GUI 235.3 / 112.0 / 258.1 s；queryd 121.9 / 85.7 / 3,898.3 s；searchd 2.2 / 21.6 / 0 s。
  常驻 Private 合计（按尖峰时刻）≈ 3,731.9 MB，按回落值 ≈ 3,569.2 MB。

### F. 进程累计 I/O（首次记录，探针 22:00:42–22:02:07）
| 进程 | 累计读 | 累计写 | 窗口内读 | 窗口内写 |
|---|---:|---:|---:|---:|
| personal-indexd | 407,205,097,816 B ≈ 379.2 GiB | 9,747,001,998 B ≈ 9.08 GiB | 12.7 MB / 84 s ≈ 151 KiB/s | 4.2 MB / 84 s ≈ 50 KiB/s |
| llama-server | 135,602,707 B ≈ 129.3 MiB | 12,805,166 B ≈ 12.2 MiB | 0 | 44.8 KB / 84 s |

- llama-server 累计读仅 129 MiB 且窗口内**零增长** ⇒ 权重已常驻内存，推理期间不再读盘；
  写入全部来自日志。这与"模型常驻 1.3 GB Private"一致。
- indexd 累计写 9.08 GiB 是本轮会话（2026-10-31 01:41 起）的全部写入量，
  可作为后续计算写放大基线的分母。
- CPU 本窗：indexd 0.21 核（22:00:24–22:02:07 期间降至 0.08–0.13 核，仅合并时短暂 0.73 核）；
  llama-server **3.23–3.92 核** ⇒ 瓶颈已完全落在 VLM 推理，indexd 主循环接近空闲。

### G. 结论
- **重索引仍未结束**；进度判定不变：扫描完成、heavy 通路仍在消化图片与视频。
- 当前瓶颈明确为 VLM 推理（llama 3.2–3.9 核 vs indexd 0.1–0.2 核）。
- 剩余量维持图片 ~2,593 / 视频 ~1,934；按本窗 3.7 图/min + 2.5 视频/min 计算约 10–13 h，
  与 17.110 的 8–10 h 叠加，**ETA 区间维持 2026-11-03 07:00–11:30 CST**。
- 下一观察点：**14:34–14:37 UTC / 22:34–22:37 CST** 第 8 次 reconcile，
  用 econcile-probe.ps1 做 5 分钟高频 PID 采样（含 I/O 计数），量化 reconcile 真实开销。
## 17.112 只读轮询（2026-11-02 22:11 / 22:24 CST）— 第 15–16 窗，content 写放大 3.35:1

### A. doctor 两次读数
`	ext
22:10:58  object_docs=15524 content_docs=111011 generations object=14450 content=14425 hashes=32739
22:24:13  object_docs=15524 content_docs=111259 generations object=14525 content=14500 hashes=32781
`
- content_docs 110,819（22:00）→ 111,011（22:11）→ 111,259（22:24）。
  本段 **+240 / 13.25 min = 18.1/min**，与 22:00 窗的 7.4/min 差异明显 ⇒ KI-19 再次印证。
- generations 每小时约 75–100 次提交，hashes +42，pending=0、offline=no、↻no 全程无异常。

### B. meta.json
| 时刻 | 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|---:|
| 22:11 | object | 18 | 16,265 | 741 | 15,524 |
| 22:24 | object | 18 | 16,340（+75） | 816（+75） | **15,524（+0）** |
| 22:11 | content | 21 | 133,948 | 22,937 | 111,011 |
| 22:24 | content | 21 | 134,780（+832） | 23,521（+584） | **111,259（+248）** |

**新增量化结论：content 平面写放大 = 832 / 248 = 3.35 : 1**
- 即每让 1 个文档变为可见，索引层实际写入 3.35 个文档（含被删除的旧版本）。
  这与 KI-15 记录的 5.8:1 尖峰同属 delete+add 更新语义；本次 13.25 分钟窗口为 3.35:1，可作为常态基线。
- object 平面 +75 maxdoc / +75 deletes / +0 visible ⇒ 纯更新，无新增对象，第三次确认。
- 段数稳定（object 18、content 21）⇒ 本窗没有触发合并，写放大来自更新语义本身，不是合并。

### C. 吞吐（13:58–14:24 UTC，26 min，整行去重）
`	ext
heavy.photo = 93   (3.6/min)
heavy.video = 67   (2.6/min)
light.build_docs = 93   (= photo，第五次确认)
lane.vlm = 614
vlm/video = (614 - 93) / 67 = 7.78
`
- 图片 3.6/min、视频 2.6/min，与 17.111 的 3.7 / 2.5 基本一致 ⇒ **15 分钟窗口的吞吐结论稳定**，
  波动主要出现在 content_docs 计数上，而不是对象完成数上。
  ⇒ 结论：**content_docs 增速不是可靠进度指标，对象完成数才是。**

### D. 进程资源
| 时刻 | indexd Private/WS | indexd CPU | llama Private/WS | llama CPU |
|---|---:|---:|---:|---:|
| 22:10:58 | 1,912.6 / 619.5 MB | 80,036.0 s | 1,295.6 / 859.4 MB | 73,569.8 s |
| 22:24:13 | 1,964.1 / 664.5 MB | 80,253.4 s | 1,299.8 / 864.1 MB | 76,081.3 s |

- 本段核数：indexd **0.27**、llama-server **3.16**。
- indexd Private 从 1,912.6 抬到 1,964.1（+51.5 MB）且未回落，WS 619.5 → 664.5（+45 MB）
  ⇒ 与 22:00 的瞬时尖峰不同，本次是**持续抬升**，需要观察是否随段数增长而不回落。
- llama-server Private 稳定在 1,295–1,300 MB，六窗无漂移 ⇒ 模型常驻内存无泄漏迹象。

### E. ETA 修订
按对象吞吐（93 图 + 67 视频 / 26 min）计算剩余 2,593 图 / 1,934 视频：
`	ext
2,593 / 3.6 = 720 min ≈ 12.0 h
1,934 / 2.6 = 744 min ≈ 12.4 h
`
⇒ **ETA 收敛为 2026-11-03 约 10:30–11:00 CST**，与 17.111 的区间上沿一致。
此前 17.110 的 8–10 h 偏乐观，原因是当时用了 content_docs 增速而非对象吞吐。

### F. 下一步
- 22:33:30 CST 起，econcile-probe.ps1 以 5 s 间隔采样 5 分钟，覆盖第 8 次 reconcile 窗口，
  同时采集 indexd / llama 的 Private、WS、CPU、累计读写字节，用于量化 reconcile 的真实开销。
## 17.113 只读轮询（2026-11-02 22:40 CST）— 第 8 次 reconcile 31.01 s，首次完成资源对齐

### A. reconcile 第 8 次耗时
` + '```' + `
2026-11-02T14:36:37.338080Z  light.reconcile  root_id=6 bytes=0 micros=31009498  => 31.01 s
` + '```' + `

- 8 次观测（同一进程生命周期内）：41,503.03（07:33，异常）/ 19.73 / 24.48 / 21.37 / 24.49 / 37.41 / 25.12 / 31.01 s。
- 相邻间隔全部为 60.4–60.5 min，确认是每小时一次的周期任务，未因负载变化而漂移。
- 31.01 s 是**正常态新高**（此前正常区间 19.7–25.1 s，37.41 s 单列为离群）。
- 日志中 09:34:17、10:34:38、13:36:06 三条各出现两次完全相同的行，属 KI-20 的留存重放，
  不是真的执行了两次；按时间戳去重后为 8 次独立执行。

### B. 探针与 reconcile 时间窗对齐
探针 reconcile-8.csv：22:32:58.137–22:37:55.871 CST，5 s 间隔，87 行（indexd 43 + llama 43，含表头）。
实测 reconcile 完成于 22:36:37.338 CST，按 31.01 s 反推开始于约 22:36:06.3 CST。

| 进程 | Private MB | WS MB | 核数 | 累计读 | 累计写 |
|---|---:|---:|---:|---:|---:|
| personal-indexd | 1,912.2 → 峰值 2,121.0 → 1,913.3 | 625.4 → 793.1 → 627.4 | 0.06–0.72（均 0.24） | +47.0 MB | +11.1 MB |
| llama-server | 1,294.8–1,300.7（无漂移） | 859.2–865.1 | 1.70–3.97（均 3.23） | +0 MB | +0.2 MB（日志） |

- indexd 的 4.96 min 内累计读 47 MB、写 11.1 MB，折合约 9.5 MB/min 读、2.2 MB/min 写；
  其中绝大部分与 heavy 车道的段合并相关，不是 reconcile 独占。
- indexd 峰值 Private 约为基线的 1.11 倍，但**全部在 5 s 内回落**，无阶梯式抬升。

### C. 归因更正：最高尖峰早于 reconcile
本段三个 Private 高点为：

| 时刻（CST） | Private MB | WS MB | 核数 | 与 reconcile 的关系 |
|---|---:|---:|---:|---|
| 22:33:34.281 | **2,121.0** | 793.1 | 0.36 | reconcile 尚未开始（约早 2.5 min） |
| 22:35:13.403 | 2,054.8 | 756.0 | 0.63 | 早 53 s |
| 22:36:38.649 | 2,000.1 | 711.1 | 0.55 | 完成后 1.3 s |

- 结论：indexd 的内存尖峰与 **Tantivy 段合并**对齐，而不与 reconcile 对齐。
  窗口内 10 s 桶的 merge 启动数为 14:32:30 x12、14:33:50 x8、14:34:00 x8、14:35:00 x7、14:36:10 x8、14:37:50 x8，
  并在同一时段每约 10 s 输出一次 segment governance。
- 因此**不得把 2,121 MB 记为 reconcile 开销**；reconcile 只是恰好在其自身前后也触发了合并。
  该更正同样适用于 17.111 对"162 MB 尖峰"的描述——尖峰存在的结论不变，归因由"reconcile"改为"段合并"。

### D. 段数在合并期不收敛
窗口内 governance 读数：object_segments 在 12–18 之间反复，content_segments 在 18–26 之间反复，
每次 content_merges 为 0–3、object_merges 为 0–2。

- 说明 heavy 车道持续产生新段，其速度接近或超过合并消化速度，所以段数维持在一个带宽内震荡而非单调下降。
- 这与 17.112 记录的 content 写放大 3.35:1 互为印证：**写放大来自持续的重写式更新，而不是某次大合并**。

### E. 第 8 次独立确认：reconcile 不阻塞 heavy / VLM 车道
llama-server 在整个 4.96 min 内核数最低 1.70、最高 3.97，**没有任何一个 5 s 采样接近 0**。
即使覆盖 reconcile 开始（22:36:06）、执行（22:36:06–22:36:37）与结束（22:36:37）三段，
推理进程仍在满负荷工作；indexd 同期仅 0.24 核。

- 由此维持 KI-21 的更正结论：reconcile 只消耗 indexd 自身的少量 CPU/IO，不构成 heavy 车道的停顿。
- 瓶颈定位再次得到确认：整条流水线的吞吐由 VLM 推理决定（llama-server 约 3.2–3.9 核），indexd 长期处于 0.1–0.3 核。

### F. doctor 读数（22:40:49 CST / 14:40:49 UTC）
` + '```' + `
status ok  uptime_ms=248382138  roots n=1
#6 enabled=yes path=Z:\Library\电影\Other\zhcn
index paused=false object_docs=15524 content_docs=111470 pending=0 heavy=4097
generations object=14614 content=14589
scan expected_total=15658 skipped_total=136
#6 files=15522 expected=15658 skipped=136 denied=0 hashes=32828c/0r offline=no
doctor warn heavy-pending
` + '```' + `

| 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|
| object | 20 | 16,429 | 905 | 15,524 |
| content | 23 | 135,680 | 24,210 | 111,470 |

- content 111,259（22:24）→ 111,470（22:40），**+211 / 16.6 min = 12.7/min**，
  与 17.110–17.112 的 7.4–39.7/min 波动区间一致，再次说明 content_docs 增速不可外推（KI-19 / KI-23）。
- object_docs 仍为 15,524 且 deletes 905，object 平面已完成 ✅ 的结论不变。
- object segs 18 → 20、content segs 21 → 23，仍在合并震荡带宽内，未出现段数失控。
- pending=0、offline=no、↻no、denied=0；doctor 仅报 heavy-pending，属 KI-17 的哨兵饱和现象，不视为异常。

### G. 进程现场（全部保持运行，未干预）
` + '```' + `
7196    llama-server       Private 1297.8 MB  WS 862.2 MB  CPU 79,212.3 s  启动 2026-11-02 15:33:12
71860   personal-indexd    Private 2033.4 MB  WS 745.7 MB  CPU 80,514.7 s  启动 2026-10-31 01:41:05
103840  personal-queryd    Private  122.7 MB  WS  89.1 MB  CPU  3,941.5 s
105340  OmniRepere         Private  235.3 MB  WS 112.5 MB
11456   personal-searchd   Private    2.2 MB  WS  21.6 MB
` + '```' + `

- indexd 当时 2,033.4 MB，处在 22:36 段合并后尚未完全回落的区间；对照探针末值 1,913.3 MB，
  说明回落是分阶段进行的，约 3–4 min 完成。
- llama-server Private 1,297.8 MB、CPU 79,212 s，与 22:37 末值 1,300.7 MB 一致，无泄漏迹象。

### H. 下一步
- 继续每 15 min 只读轮询，预计 22:55 CST 追加 17.114。
- 收敛判定条件不变：content 连续 ≥10 min 零增长、llama TTL 卸载（进程退出）、无 offline/reconcile 告警。
- 按当前对象吞吐（约 3.6 图/min、2.6 视频/min），ETA 仍为 2026-11-03 约 10:30–11:00 CST。
## 17.114 只读轮询（2026-11-02 22:48 CST）— 第 17 窗，改用对象集合差作为进度口径

### A. doctor 读数（22:48:15 CST / 14:48:15 UTC）
` + '```' + `
index paused=false object_docs=15524 content_docs=111541 pending=0 heavy=4097
generations object=14654 content=14629
files=15522 expected=15658 skipped=136 denied=0 hashes=32849c/0r offline=no
doctor warn heavy-pending
` + '```' + `

| 平面 | segs | maxdoc | deletes | visible |
|---|---:|---:|---:|---:|
| object | 17 | 16,469 | 945 | 15,524 |
| content | 20 | 136,063 | 24,522 | 111,541 |

- content 111,470（22:40）→ 111,541（22:48），**+71 / 7.4 min = 9.6/min**，仍在 KI-19 的波动带内。
- object segs 20 → 17、content segs 23 → 20，段数按治理策略回落，未失控。
- indexd Private 2,033.4 → **1,909.2 MB**，WS 745.7 → 626.0 MB，确认 22:36 段合并的抬升已完全释放，
  回落耗时约 11 min（此前 17.113 估计 3–4 min，实测更慢，按实测修正）。

### B. 20 分钟吞吐窗口（14:22–14:41 UTC / 22:22–22:41 CST）
| 车道 | 20 min 完成数 | 每分钟 |
|---|---:|---:|
| heavy.photo | 58 | 2.90 |
| heavy.video | 50 | 2.50 |
| 合计对象 | 108 | 5.40 |

- 紧接的 7 分钟窗口（14:41–14:47）为 15 图 + 18 视频 = 33 对象，5.4 → 4.7/min，差异在正常抖动内。
- 结论：对象吞吐约 **5.0–5.4 对象/min**，比 17.112 的 3.6 图 + 2.6 视频（6.2/min）略低，
  应把吞吐区间记为 4.7–6.2 objects/min，而不是取单点。

### C. 新口径：对象 ID 集合差（比 content_docs 可靠）
对 log-preserve 全量日志按**整行去重**后，提取各车道的 distinct object_id：

| 车道 | distinct object_id |
|---|---:|
| light.build_docs | 15,522 |
| light.identity | 15,522 |
| lane.photo_pipeline | 8,116 |
| lane.vlm | 8,116 |
| lane.bge / lane.picodet | 8,115 |
| lane.ocr / lane.clip | 4,950 |
| lane.asr | 5,907 |
| heavy.photo | 7,137 |
| heavy.video | 4,320 |

- object_id 是 u64 哈希而非自增序号，因此不能用"最大 ID"推算进度；只能用集合运算。
- 集合结果：`docs = photo ∪ video ∪ pending`，实测 **15,522 = 7,137 + 4,320 + 4,065**，
  且 `photo ∩ video = 0`（同一对象只走一条 heavy 车道）。
- **尚无 heavy 完成的对象 = 4,065**。按 inventory-ext.csv 的媒体计数
  （图片 .jpg 9,188 + .jpeg 1 + .png 64 + .gif 60 = 9,313；视频 .mp4 5,445 + .avi 378 + .mov 75 + .ts 54 + .m4v 47 + .wmv 25 + .vob 22 + .mkv 2 = 6,048，合计 15,361），
  索引内非媒体对象约 15,522 − 15,361 = 161，故**媒体剩余约 3,904**。
- 分项估算：图片 9,313 − 7,137 = **2,176**；视频 6,048 − 4,320 = **1,728**；合计 3,904 ✅ 与上式一致。
- 该口径与 17.110 的 2,593 / 1,934 差约 450 对象，原因是早期的"已完成"取自 content_docs 推导而非集合差；
  **今后以集合差为准**，17.110 的剩余量作为历史读数保留。

### D. ETA 重算
- 图片 2,176 / 2.90 = 750 min ≈ 12.5 h；视频 1,728 / 2.50 = 691 min ≈ 11.5 h。
- 两车道共用 llama-server 推理资源，实际 wall 取较长者 ⇒ **约 12.5 h**，落点 **2026-11-03 约 10:30–11:30 CST**。
- 与 17.113 的 10:30–11:00 基本一致，上沿放宽到 11:30。

### E. 遗留测量进程清单（只读核对，未干预）
` + '```' + `
77808   window_watch.ps1        创建 2026-11-01 21:21:56  写 window-watch-4.csv（20 s 间隔，GUI 窗口可见性）
48268   resource_loop.ps1       创建 2026-11-02 00:22:49  写 resources.csv（存在 KI-25 千分位与 PID 固定缺陷）
92420   log_preserve_resume.ps1 创建 2026-11-02 02:49:08  每 60 s 复制日志，Iterations 1440
` + '```' + `

- 三者均为测量工具，非业务进程；其中 log_preserve 的重复复制正是 KI-20 日志重放的来源。
- window_watch 采样 GUI 窗口可见性，因 GUI 为随需唤醒设计（见 KI-24 更正），该指标本身不构成缺陷证据。
- 资源开销未单独计量；后续如需严格对照，应在性能基准时停用它们，本次保持一致以免中途改变负载。

### F. 下一步
- 下一轮 23:03 CST 前后追加 17.115；重点观察 4,065 的 pending 集是否以 5/min 稳定收敛。
- 收敛判定补充：`pending_neither` 降到 161（仅剩非媒体）即视为 heavy 车道完成。
## 17.115 崩溃排查（2026-11-02 22:50–22:51 CST）— 应用未崩溃，属外部会话中断

### A. 触发原因
上一轮观测会话中断，用户报告"突然崩溃了"。本节记录对该报告的第一时间核查，
以区分"应用崩溃"与"观测会话中断"。

### B. 核查证据

| 检查项 | 结果 | 判读 |
|---|---|---|
| personal-indexd | PID **71860**，启动时间 2026-10-31 01:41:05 | 未重启 |
| llama-server | PID **7196**，启动时间 2026-11-02 15:33:12 | 未重启 |
| OmniRepere (GUI) | PID **105340**，启动时间 2026-10-31 02:05:45 | 未重启 |
| personal-queryd / searchd | PID 103840 / 11456，启动时间 2026-10-31 01:41 | 未重启 |
| indexd 日志 panic/ERROR/FATAL/abort | 最近 4 MB 内 **0 行** | 无崩溃日志 |
| 崩溃转储目录 | 最新 OmniRepere 转储为 **2026-10-26 13:07**，此后无新增 | 无新崩溃 |
| 探针脚本 | window_watch 77808、resource_loop 48268、log_preserve 92420 全部存活 | 测量未中断 |
| 索引推进 | content_docs 111,541（22:48）→ 111,585（22:51） | 索引持续运行 |

- indexd 自报 `uptime_ms=248,998,862` ≈ 69.2 h，与 2026-10-31 01:41 启动一致，佐证进程未重启。
- 日志在 14:49:27–14:49:29 UTC 仍有完整的 photo_pipeline / heavy.video / heavy.photo 完成记录，
  中断窗口内没有任何截断或回退。

### C. GUI 侧判读
`window-watch-4.csv` 末 200 行 `visible_count` 全部为 0，`main_alive=True`、`main_visible=False`，
`gui_cpu_s` 自 22:45 起恒为 259.2 s 未增长。

- 即 GUI 进程存活但窗口隐藏，且 CPU 完全静止 ⇒ **窗口消失不等于崩溃**，这是随需唤醒设计（KI-24 更正）。
- 若用户看到的是"输入后窗口消失"，属于唤醒/隐藏生命周期问题，需 GUI 日志才能定位；
  若看到的是"进程消失"，则与本节证据矛盾，需要用户补充当时的任务管理器截图或时间点。

### D. 结论
- 本轮**未发现任何应用崩溃证据**；所有业务进程与测量进程保持原 PID。
- 判定为观测会话（CLI/前端会话）中断，索引流水线未受影响，测量可继续。
- 崩溃转储中的 2026-10-26 OmniRepere 系列记录属于历史遗留，已存在于本报告早期小节，非本次事件。

### E. 中断后的即时读数（22:51:06 CST）
` + '```' + `
object_docs=15524 content_docs=111585 pending=0 heavy=4097
generations object=14673 content=14648
files=15522 expected=15658 skipped=136 denied=0 hashes=32860c/0r offline=no
object-index segs=17 maxdoc=16488 dels=964 visible=15524
content-index segs=25 maxdoc=136243 dels=24658 visible=111585
indexd Private 2024.2 MB / WS 734.1 MB
llama-server Private 1298.8 MB / WS 863.0 MB / CPU 81,216.0 s
` + '```' + `

- content 70 s 内 +44（15.4/min），说明中断期间吞吐未受损。
- indexd Private 1,909.2 → 2,024.2 MB，属 17.113 已归因的段合并抬升，第九次出现同型波形。
- 最近 3 分钟窗口（14:48–14:50）为 8 图 + 7 视频 = 15 对象，5.0/min，仍在 4.7–6.2 区间内。

### F. 下一步
- 恢复 15 min 轮询节奏，下一节 17.116 预计 23:06 CST。
- 若再次出现"崩溃"报告，需区分三种情形并分别取证：
  ① 进程退出（查 PID 与 WER）；② 窗口隐藏（查 window-watch 的 visible_count）；
  ③ 观测会话中断（查探针脚本存活与日志连续性）。本次属 ③。

## §17.116 现场记录 23:09 CST（第 10 次段合并；pending 3927，吞吐 6.4 对象/min）

### A. 进程与 PID（全部存活，PID 未变）

```
7196    llama-server      Private 1297.8 MB  WS 862.4 MB  CPU 84,814.9 s   启动 2026-11-02 15:33:12
71860   personal-indexd   Private 1923.6 MB  WS 674.3 MB  CPU 80,976.6 s   启动 2026-10-31 01:41:05
105340  OmniRepere        Private  235.3 MB  WS 112.5 MB  CPU    259.6 s   启动 2026-10-31 02:05:45
103840  personal-queryd   Private  122.7 MB  WS  90.8 MB  CPU  3,971.7 s   启动 2026-10-31 01:41:07
11456   personal-searchd  Private    2.2 MB  WS  21.6 MB  CPU      0.0 s   启动 2026-10-31 01:41:05
```

- llama-server 自 22:51 的 1,298.8 → 1,297.8 MB，零漂移，说明模型常驻但未泄漏。
- indexd 自 2,024.2 → 1,923.6 MB，回落 100.6 MB，是段合并完成后释放写缓冲区，与 17.113 波形一致。

### B. doctor / meta

```
index paused=false object_docs=15524 content_docs=111877 pending=0 heavy=4097
generations object=14783 content=14758
files=15522 expected=15658 skipped=136 denied=0 hashes=32924c/0r offline=no
object-index  segs=17 maxdoc=16,598 dels=1,074 visible=15,524
content-index segs=18 maxdoc=137,356 dels=25,479 visible=111,877
```

- object 段数 23 → 17、content 段数 23 → 18，本轮为第 10 次段合并，与内存回落同时发生。
- heavy=4097 仍为饱和哨兵（KI-17），不可用作积压读数。

### C. 对象集合差（唯一可靠进度口径）

object_id 是 u64 哈希非自增，按整行去重后做集合差：

```
docs(light.build_docs) = 15,522
photo(heavy.photo)     =  7,217
video(heavy.video)     =  4,378
pending                =  3,927   (photo ∩ video = 0，同一对象只走一条 heavy 车道)
媒体剩余 ≈ 3,927 − 161(非媒体) = 3,766
```

- 对比 22:48（photo 7,137 / video 4,320 / pending 4,065）：21.5 min 内 photo +80、video +58，
  pending −138 ⇒ 6.4 对象/min，略高于 17.114 的 4.7–6.2 区间上沿。
- 最近 2 分钟窗口（15:08–15:09 UTC）：6 图 + 5 视频 = 11 对象，5.5/min，仍在区间内。

### D. content 车道

- 111,585（22:51）→ 111,877（23:09）＝ +292 / 18.7 min = 15.6/min，处于 KI-19 波动带内。
- content 段合并尚未收敛（18 段，dels 25,479），后续仍会有非单调跳变，不可外推。

### E. 日志健康

- 最近 4 MB 无 ERROR / panic / FATAL / abort；末行 15:10:29Z lane.picodet，流水线在跑。
- 最近一次 reconcile：14:36:37Z（22:36 CST）31.01 s，此后无新增异常。
- 日志重复行仍在出现（KI-20），本节统计已按整行去重。

### F. ETA（修正）

按 6.1 对象/min、剩余媒体 3,766：

- 图片约 2,096 / 3.5 per min ≈ 10.0 h；视频约 1,670 / 2.6 per min ≈ 10.7 h
- ETA：2026-11-03 约 09:30–10:30 CST，比 17.115 的 10:30–11:30 提前约 1 h。

### G. 下一步

- 维持 15 min 只读轮询，下一节 17.117 预计 23:25 CST。
- 收敛判定不变：pending−161 归零、content 连续 ≥10 min 零增长、llama-server TTL 卸载、无 offline/reconcile 告警。
### H. 用户口径澄清（23:14 CST）：GUI 为随需唤醒

- Quick Search GUI 平时隐藏、CPU 静止是**设计要求**，不作为崩溃、卡死或性能缺陷记录。
- 因此 17.115 对"隐藏状态卡死"的推断撤回；仍保留的唯一子问题是 GUI 无日志（KI-24 补充）。
- 对测量的影响：E2E 与查询效率只统计唤醒后的冷/热查询，GUI 空转不计入指标；索引测量不受影响。

## §17.117 现场记录 23:35 CST（段合并继续；pending 3768，吞吐 6.7 对象/min）

### A. 读数

```
index paused=false object_docs=15524 content_docs=112282 pending=0 heavy=4097
generations object=14941 content=14916
files=15522 expected=15658 skipped=136 denied=0 hashes=33014c/0r offline=no
object-index  segs=13 maxdoc=16,697 dels=1,173 visible=15,524
content-index segs=24 maxdoc=138,833 dels=26,551 visible=112,282

7196    llama-server      Private 1296.9 MB  WS 861.6 MB  CPU 89,812.5 s
71860   personal-indexd   Private 1926.6 MB  WS 679.1 MB  CPU 81,404.0 s
105340  OmniRepere        Private  235.3 MB  WS 114.9 MB  CPU    260.2 s
103840  personal-queryd   Private  122.7 MB  WS  91.1 MB  CPU  3,997.6 s
11456   personal-searchd  Private    2.2 MB  WS  21.6 MB  CPU      0.0 s
```

### B. 对象集合差

```
docs(light.build_docs) = 15,522
photo(heavy.photo)     =  7,309
video(heavy.video)     =  4,445
pending                =  3,768
媒体剩余 ≈ 3,768 − 161     = 3,607
```

- 对比 23:22（pending 3,859 / photo 7,255 / video 4,408）：13.5 min 内 photo +54、video +37，
  pending −91 ⇒ **6.7 对象/min**，为本轮目前最高值。
- 逐分钟窗口 15:10–15:21 UTC：36 图 + 29 视频 = 65 对象 / 12 min = **5.4/min**，
  与集合差口径一致（集合差窗口更长、含合并期抖动）。

### C. content 车道

- 112,033（23:22）→ 112,282（23:35）＝ +249 / 13.4 min = **18.6/min**。
- content 段数 20 → 24、dels 25,999 → 26,551：仍在持续写入并产生新段，尚未进入收敛。

### D. 资源

- llama-server：Private 1,299.8 → 1,296.9 MB（−2.9，无漂移），CPU +2,580 s / 13.4 min ≈ **3.2 核**，
  说明 VLM 车道持续满载工作，未被 reconcile 或段合并阻塞。
- indexd：Private 1,925.1 → 1,926.6 MB（+1.5，平稳），CPU +239 s ≈ **0.30 核**。
- object 段数 15 → 13，content 20 → 24：object 侧在合并、content 侧在新增，属正常双向波动。

### E. ETA

- 剩余媒体 3,607，按 6.1–6.7 对象/min ⇒ 9.0–9.9 h。
- **ETA：2026-11-03 约 09:00–09:40 CST**。

### F. 下一步

- 下一轮 23:50 CST；若 pending 跌破 3,000 则加密到 10 min 一次，便于捕捉 tails 阶段的速率变化。

## §17.118 现场记录 23:50 CST（第 11 次段合并完成，content 删除标记 26,551 → 104）

### A. 读数

```
index paused=false object_docs=15524 content_docs=112596 pending=0 heavy=4097
generations object=15051 content=15026
files=15522 expected=15658 skipped=136 denied=0 hashes=33093c/0r offline=no
object-index  segs=9  maxdoc=16,807 dels=1,283 visible=15,524
content-index segs=17 maxdoc=112,700 dels=104   visible=112,596

7196    llama-server      Private 1300.7 MB  WS 865.5 MB  CPU 92,463.2 s
71860   personal-indexd   Private 1925.4 MB  WS 677.7 MB  CPU 81,738.2 s
105340  OmniRepere        Private  235.3 MB  WS 114.9 MB  CPU    260.5 s
103840  personal-queryd   Private  122.6 MB  WS  87.1 MB  CPU  4,011.4 s
11456   personal-searchd  Private    2.2 MB  WS  21.6 MB  CPU      0.0 s
```

### B. 关键变化：content 段合并彻底收敛

- content-index：segs 24 → 17，maxdoc 138,833 → 112,700，**dels 26,551 → 104**。
- 删除标记占比由 23.6% 降至 **0.09%**，这是本轮第 11 次、也是最彻底的一次合并。
- object-index：segs 13 → 9，dels 1,173 → 1,283（略增，因新对象仍在写入）。
- 合并未导致内存抬升：indexd Private 1,926.6 → 1,925.4 MB（−1.2），说明合并用的是既有缓冲，
  与 17.113 记录的"合并引发 100–200 MB 抬升"不同——本次为低水位合并，属健康形态。

### C. 对象集合差

```
docs(light.build_docs) = 15,522
photo(heavy.photo)     =  7,385
video(heavy.video)     =  4,475
pending                =  3,662
媒体剩余 ≈ 3,662 − 161     = 3,501
```

- 对比 23:35（pending 3,768 / photo 7,309 / video 4,445）：14.7 min 内 photo +76、video +30，
  pending −106 ⇒ **7.2 对象/min**，连续第二轮上升（6.4 → 6.7 → 7.2）。
- 速率上升与内容合并收尾同步，推测写入放大下降后 I/O 争用减少，heavy 车道获得更多带宽。

### D. content 车道

- 112,282（23:35）→ 112,596（23:50）＝ +314 / 14.7 min = **21.4/min**，本轮最高。
- dels 已清空至 104，后续 content_docs 读数将更接近真实可见文档数，非单调跳变应显著减少（KI-19 缓解）。

### E. 资源

- llama-server：Private 1,296.9 → 1,300.7 MB（+3.8），CPU +2,650.7 s / 14.7 min ≈ **3.0 核**。
- indexd：CPU +334.2 s ≈ **0.38 核**，Private 平稳。
- queryd Private 122.6 → 87.1 MB，WS 回落 4 MB，属空闲态修剪，无异常。

### F. ETA

- 剩余媒体 3,501，按 6.1–7.2 对象/min ⇒ 8.1–9.6 h。
- **ETA：2026-11-03 约 08:00–09:30 CST**。

### G. 下一步

- 23:50 已满足"pending < 3,700"，按计划把轮询间隔加密到 10 min（下一节 17.119 约 00:00 CST）。
- 加密期间重点观察：content 是否出现第二轮大合并、heavy 速率能否维持 7/min。

## §17.119 现场记录 00:01 CST（pending 3582，7.5 对象/min，速率连续第三轮上升）

```
object_docs=15524 content_docs=112820 pending=0 heavy=4097  offline=no
object-index  segs=15 maxdoc=16,888 dels=1,364 visible=15,524
content-index segs=16 maxdoc=113,300 dels=480   visible=112,820
llama   Private 1299.9 MB WS 864.3 MB CPU 94,444.9 s
indexd  Private 1932.1 MB WS 685.2 MB CPU 81,951.0 s
queryd  Private  123.3 MB WS  88.8 MB CPU  4,020.0 s
OmniRepere Private 235.3 MB WS 114.9 MB CPU 260.6 s
```

- 集合差：docs 15,522 / photo 7,438 / video 4,502 / **pending 3,582 / 媒体剩余 3,421**。
- 23:50 → 00:01（10.7 min）：photo +53、video +27，pending −80 ⇒ **7.5 对象/min**，
  连续第三轮上升（6.4 → 6.7 → 7.2 → 7.5）。
- content：112,596 → 112,820＝+224 / 10.7 min = **20.9/min**；dels 104 → 480，说明替换写入已恢复。
- object 段数 9 → 15、content 17 → 16：写入与合并同时进行，属正常双向波动。
- llama CPU +1,981.7 s / 10.7 min ≈ **3.1 核**；indexd Private +6.7 MB，平稳。
- ETA：3,421 / 7.0 ≈ 8.1 h ⇒ **2026-11-03 约 08:10 CST**。

## ---------------------------------------------------------------------------

## §17.120 现场记录 00:38 CST：停摆根因锁定为“整趟 reconcile 一次性持 upsert_lock”（推翻 heavy 持锁推断）

```
object_docs=15524 content_docs=113626 pending=0 heavy=4097  offline=no
object-index  segs=15 maxdoc=16,133 dels=609   visible=15,524
content-index segs=17 maxdoc=115,796 dels=2,170 visible=113,626
llama      Private 1296.7 MB WS 861.2 MB CPU 101,652.5 s
indexd     Private 1925.7 MB WS 680.5 MB CPU  82,626.2 s
queryd     Private  123.1 MB WS  90.0 MB CPU   4,053.7 s
OmniRepere Private  235.3 MB WS 114.9 MB CPU     261.2 s
集合差：docs 15,522 / photo 7,591 / video 4,598 / pending 3,333 / 媒体剩余 3,172
```

### A. 代码层面的锁语义（已逐行确认）

- `crates/ps-engine/src/indexer.rs:2704-2716`：`apply_upserts()` 在进入 `apply_upserts_locked()` 之前一次性获取
  `upsert_lock`，守卫 `_upsert_guard` 的作用域覆盖整个迭代器生命周期。
- `crates/ps-engine/src/indexer.rs:2718` 起：`apply_upserts_locked()` 在同一个守卫内 `for plan in upserts` 逐文件调用
  `build_file_docs()`，按 chunk 提交 Tantivy / state，但 chunk 之间不释放锁。
- 因此 `reconcile()` 中的 `apply_upserts(diff.upserts.into_iter(), upsert_total)`（`indexer.rs:1364`）是一个
  覆盖整趟 pass 的临界区，长度正比于 文件数 × 单文件抽取耗时。
- heavy 侧 `force_rescan()`（`indexer.rs:1713-1717`）与 `video_heavy_rescan()`（`indexer.rs:1750-1756`）都要先拿同一把
  `upsert_lock`，只能排队。
- `apply_heavy_job()` 的 phase timer（`indexer.rs:4685-4694`）在入口启动，包含等锁时间，因此 heavy 的 41,463 s 是
  “排队 + 执行”的总时长，不是计算时长。

### B. 11.5 h 停摆的数字对账

- `light.reconcile` span：起点 `2026-11-01T20:01:28Z`，终点 `2026-11-02T07:33:10.210853Z`，691.7 min。
- `heavy.photo` oid=722352489604415：起点 `2026-11-01T20:02:13.454Z`，终点 `2026-11-02T07:33:16.625Z`，
  micros=41,463,170,978 µs（691.1 min）。两者几乎同时开始、相隔 6.4 s 结束。
- 同一 object 在 heavy 内部的实际 lane 耗时合计约 5.8 s（clip 206,730 µs + ocr 1,806,993 + picodet 136,216 +
  vlm 3,861,292 + photo_pipeline 5,804,980 + bge 12,268），41,463 s 中绝大部分不在 lane 计算内。
- 停摆窗口（20:02:14Z→07:33:16Z）按 phase 名计数：`heavy.photo` 仅 1 条（即那条排队任务），
  `light.build_docs` 23,269 条。⇒ heavy 车道吞吐在该窗口内为 0，light 车道持续运转。
- 停摆期 `light.build_docs` 每小时产出：21Z 1,075 / 22Z 1,053 / 23Z 993 / 00Z 1,207 / 01Z 1,700 / 02Z 1,619 /
  03Z 1,702 / 04Z 1,344 / 05Z 1,612 / 06Z 1,489；06:00–07:40 最大间隔 49.8 s。
- 折算：15,522 文件 / 691.7 min ≈ 0.374 文件/s ≈ 2.67 s/文件，与 `Z:`（SMB `\\192.168.2.100\storage`）
  的单文件往返延迟量级吻合。

### C. 更正声明

- 此前 §17.118 及交接记录中“单个 heavy job 持有 `upsert_lock` 691 分钟”的推断作废。
  正确结论：heavy 是等待方，持锁方是整趟 `light.reconcile`。
- 同时作废“reconcile 不影响 heavy 车道”的旧表述。新结论：reconcile 在不释放锁的前提下持续 11.5 h，
  期间 heavy 车道吞吐为 0。
- 该结论属于长临界区，不是死锁：light 侧逐文件持续产出，只是锁粒度等同整趟 pass。

### D. 已排除的其他解释

- governor：20:01–20:05 有 eco/Skip ↔ balanced/Run 切换，20:05:33 后稳定 balanced/Run；停摆期间
  `foreground_queries=0`、`mem_available≈20 GB`、`on_battery=false`，全日志仅 60 条状态切换。不是 governor 压制。
- 重复 heavy：`heavy.photo` 全日志 7,481 条对应 7,481 个不同 object_id，重复 0。
- 内存：indexd Private 在停摆期平稳，无 OOM/回收迹象。

### E. 影响与修复方向（待决策，本轮未改 production code）

- 必修：把 `upsert_lock` 从“整趟 pass”降为“每 chunk”，或改为带租约的写锁 + per-pass 时间预算 +
  可中断可恢复进度。否则任意一次全量 reconcile 都会冻结 heavy 车道数小时。
- 必修：phase timer 拆分 `wait_lock` 与 `compute`，避免 41,463 s 这类毒值污染均值与分位数。
- 关联问题：KI-26（Critical）、KI-27、KI-29。

### F. 当前进度

- 00:01 → 00:38（37 min）：photo +153、video +96，pending −249 ⇒ 约 6.7 对象/min；
  content 112,820 → 113,626（+806，21.8/min）。
- 剩余媒体 3,172 / 6.7 ≈ 7.9 h ⇒ ETA 2026-11-03 约 08:30 CST。

## §17.121 更正 00:52 CST：去重后“重复 fan-out”不成立，VLM 多次调用是视频关键帧

### A. 去重口径

- `indexd-history.log` 存在同一条 timing 行被重复写多次的现象（KI-20）。按**整行去重**后：
  ```
  deduped timing rows = 178,466
  lane.vlm           rows=32,716  objects=8,895   max_per_obj=8   objs_gt1=3,403  sum=18.05 h
  lane.picodet       rows=32,716  objects=8,895   max_per_obj=8   objs_gt1=3,403  sum= 1.18 h
  lane.photo_pipeline rows=32,716 objects=8,895   max_per_obj=8   objs_gt1=3,403  sum=22.14 h
  lane.ocr           rows=5,432   objects=5,432   max_per_obj=1   objs_gt1=0      sum= 2.91 h
  lane.clip          rows=5,432   objects=5,432   max_per_obj=1   objs_gt1=0      sum= 0.29 h
  lane.asr           rows=6,022   objects=5,907   max_per_obj=2   objs_gt1=115    sum= 3.53 h
  heavy.photo        rows=7,618   objects=7,618   max_per_obj=1   objs_gt1=0      sum=19.69 h
  heavy.video        rows=4,616   objects=4,616   max_per_obj=1   objs_gt1=0      sum=15.98 h
  lane.bge           rows=8,895   objects=8,895   max_per_obj=1   objs_gt1=0      sum= 0.11 h
  light.reconcile    rows=157     passes=157      p95=52.7 s      max=41,503 s
  ```

### B. 结论修正

- `heavy.photo` / `heavy.video` / `lane.bge` / `lane.ocr` / `lane.clip` 均为严格 1:1，
  **不存在同一文件被重复 heavy 处理**。此前“3,908 个对象处理 2 次”是未去重造成的统计错误，作废。
- `lane.vlm` / `lane.picodet` / `lane.photo_pipeline` 的多重性是**视频关键帧**，不是重复：
  以 object_id=17703564254993605129（`bytes=1,830,848`，末尾走 `heavy.video`）为例，
  16:38:24–16:38:41 出现 7 组 `picodet → vlm → photo_pipeline`，每组约 2.1 s，最后一组后写 `lane.bge`，
  随后 `heavy.video` 17.79 s 收尾。即每个关键帧独立跑 VLM。
- ⇒ 视频的实际成本 = 关键帧数 × 单帧 VLM（约 1.9–2.2 s）。这是当前最大的单项开销来源。

### C. 成本归因（去重后，累计 CPU 秒）

- `lane.photo_pipeline` 22.14 h（含 VLM + PicoDet）。
- `lane.vlm` 18.05 h。
- `heavy.photo` 19.69 h，其中 11.5 h 是 §17.120 的排队毒值，**真实计算约 8.2 h**。
- `heavy.video` 15.98 h。
- `lane.asr` 3.53 h（p95 6.3 s，max 30 s；115 个对象出现 2 次）。
- `lane.ocr` 2.91 h；`lane.clip` 0.29 h；`lane.bge` 0.11 h（p50 15 ms）。
- `light.reconcile` 157 趟合计 11.83 h，其中单趟 691.7 min，其余 p95 仅 52.7 s。

### D. 对 KI-30 的处理

- KI-30 保留“日志重复行导致统计失真”这一条，但删除“同一 object 重复 fan-out”的定性。
- 真正可确认的重复只有 `lane.asr` 的 115 个对象各 2 次（疑似失败重试），以及 3 条
  `single-pass video fan-out degraded` 告警；`max_per_path=2`。

## §17.122 现场记录 00:54 CST：视频关键帧成本模型（实测分布）

```
object_docs=15524 content_docs=113916 pending=0 heavy=4097  offline=no
object-index  segs=7  maxdoc=15,978 dels=454   visible=15,524
content-index segs=16 maxdoc=116,694 dels=2,778 visible=113,916
llama   Private 1296.0 MB WS 860.9 MB CPU 104,633.6 s
indexd  Private 1927.1 MB WS 682.0 MB CPU  82,919.4 s
queryd  Private  123.9 MB WS  90.4 MB CPU   4,067.9 s
集合差：docs 15,522 / photo 7,658 / video 4,638 / pending 3,226 / 媒体剩余 3,065
```

### A. 关键帧分布（已完成的 4,621 个视频）

```
keyframes_per_video : video_count
0                   : 1,269
1                   :    59
8                   : 3,293
```

- 视频关键帧 VLM 累计调用 26,403 次，平均 5.71 帧/视频（有帧的视频平均 8 帧，上限固定为 8）。
- 非视频对象 VLM 调用 5,557 个：5,442 个为 1 次（照片），115 个为 8 次（疑似多帧容器格式）。
- 单帧 `lane.vlm` p50 1.94 s、p95 2.76 s ⇒ 一个 8 帧视频的视觉描述约 15.5 s，实测 `heavy.video`
  p50 15.6 s、p95 22.5 s，与帧数吻合。
- 有 1,269 个视频的关键帧数为 0：需确认是「非视频扩展名误判」「纯音频容器」还是「视觉车道被跳过」，
  这直接影响 26% 视频缺少视觉检索能力。列为待查项，本轮不动代码。

### B. 速率

- 00:38 → 00:54（16 min）：photo +67、video +40，pending −107 ⇒ 6.7 对象/min。
- 剩余媒体 3,065 / 6.7 ≈ 7.6 h ⇒ ETA 2026-11-03 约 08:30 CST，与 §17.120 一致。
- llama CPU +2,981.1 s / 16 min ≈ 3.1 核，VLM 持续满载；indexd Private 稳定在 1.93 GB。

### C. 视频抽取策略（对应此前「分段抽取」议题）

- 当前固定 8 帧、均匀抽取，成本 ≈ 8 × 1.94 s。
- 若改为「按需分段抽取」（首段 + 若干代表段），可将无字幕长视频的视觉成本压到 3–4 帧，
  但需先确认 1,269 个 0 帧视频的原因，避免在本来就跳过视觉的样本上得出错误结论。

## §17.123 现场记录 00:56 CST：会话中断审计（应用未崩溃，采样无缺口）

- 触发：外部报告“突然崩溃”。为区分“应用崩溃”与“代理会话中断”，做三项只读核查。
- 进程：`llama-server 7196`、`personal-indexd 71860`、`personal-queryd 103840`、
  `personal-searchd 11456`、`OmniRepere 105340` **全部存活**，StartTime 均未变化
  （indexd 2026-10-31 01:41:05，GUI 2026-10-31 02:05:45），无重启痕迹。
- 系统事件：`Application` 日志近 3 小时无 Id 1000/1001/1002/1026，
  无 `Application Error` / `Windows Error Reporting` / `.NET Runtime` 记录。
- 引擎日志：`indexd-history.log` 近端无 `panicked` / `FATAL` / `abort` / `OOM` / `killed`；
  最近命中项是 2026-11-02T03:44:28Z 的 `single-pass video fan-out partially recovered`（WARN，不影响进程）。
- 采样连续性：`resources.csv` 与 `probe-proc.csv` 均保持 1 min 节奏，末行 00:56:25 / 00:55:38，
  中间无缺口。四个采样器进程均存活：`window_watch.ps1`、`resource_loop.ps1`、
  `log_preserve_resume.ps1`、`probe-loop-2.ps1`。
- 结论：本次“崩溃”是代理会话中断，**不是应用或索引进程崩溃**；测量链路完整，无需重启任何进程。
- 附注：`probe-proc.csv` 显示 indexd Private 00:54:38 为 2,065 MB、00:55:38 回落到 1,937.6 MB，
  属 Tantivy 段合并的短时尖峰（与 KI-21 补注一致），非内存泄漏。

### 当前进度（00:56 CST）

```
object_docs=15524 content_docs=113923 pending=0 heavy=4097  offline=no
集合差：docs 15,522 / pending 3,226 / 媒体剩余 3,065（00:54 值）
速率 6.7–6.9 对象/min，ETA 2026-11-03 约 08:30 CST
```

§17.123 记录完毕，测量链路继续运行。

## §17.124 现场记录 01:15 CST：1,269 个 0 关键帧视频定性（空关键帧交接，非索引遗漏），视频 ASR 覆盖待专项验证

- 触发：§17.122 记录 1,269 个视频 keyframes=0，需判定是“未扫描”还是“扫描后无结果”。
- 只读统计（整行去重 `indexd-history.log`，`_tmp\scripts\zero-kf3.py`）：
  - `heavy.video` 4,655 个对象，其中 0 关键帧 1,269 个；这 1,269 个全部有 `lane.asr` 记录
    （1,268/1,269，99.9%），且 `lane.ocr`、`lane.clip`、`lane.vlm` 均为 0。
  - 0 关键帧组的 `heavy.video` micros 为 1.1–679 ms（多数 1.5–3 ms），
    与 8 帧组 p50 15.6 s 相差三个数量级。
  - `index phase timing` 的 `bytes` 字段对 `heavy.video` 恒为 0（4,655/4,655），
    不能作为文件大小证据；只有 `lane.asr` 携带实际音频字节量（0–38.6 MB）。
- 代码路径核对（只读，未改动）：
  - `indexer.rs:3180-3240`：视频 light pass 在 `video_heavy_async` 下把关键帧工作
    defer 为 `VideoAnalyze`，同一趟 ffmpeg fan-out 抽出的关键帧通过
    `set_video_keyframes` 交接给 heavy worker。
  - `indexer.rs:1746-1830`：`video_heavy_rescan` 优先消费该交接；
    交接是 `Some(vec![])`（空关键帧）时不再二次抽取，直接写入空视觉块并结束。
  - 因此 1.7 ms 的 `heavy.video` 表示“light pass 已解码、但得到 0 帧”，
    不是重扫、不是 0 字节文件、也不是索引遗漏；这批对象的音频已由 light pass 的 ASR 覆盖。
- 性质判断：这批是“有音频、无可提取视频帧”的媒体（纯音频容器伪装成视频扩展名，
  或视频流解码失败）。视觉语义缺失属于源文件事实，不是本轮索引缺陷。
  仅有一个轻微浪费：空交接仍然生成一条 heavy job，单条约 1.7 ms，1,269 条约 2 秒，可忽略。
- 新增待验证问题（不写成 bug）：8 帧组 3,293 个视频**没有一条 `lane.asr`**；
  而 `lane.asr` 总数 5,907 个对象 = 4,639 个纯音频 + 1,268 个 0 帧视频。
  代码上视频 ASR 仅在 `subtitle_won == false` 时执行（`indexer.rs:3289-3345`），
  可能是内嵌字幕路径全部命中，也可能是视频 ASR 实际未覆盖。
  需要等索引收敛后，用带/不带内嵌字幕的样本做 A/B 验证（读文件 + 查询 ASR 文本命中），
  本轮只记录，不改代码。

### 当前进度（01:07 CST）

```
object_docs=15524 content_docs=114142 pending=0 heavy=4097 offline=no
集合差：docs 15,522 / photo 7,722 / video 4,671 / pending 3,129 / 媒体剩余 2,968
object-index segs=12 maxdoc=16,075 dels=551  visible=15,524
content-index segs=19 maxdoc=117,466 dels=3,324 visible=114,142
进程 Private/WS(MB)：llama-server 1297.0/861.9；indexd 1938.2/693.6；
queryd 124.7/91.9；searchd 2.2/21.6；GUI 235.3/114.9
13 分钟净增约 97 个媒体对象（7.5/min），剩余 2,968 → ETA 约 07:45 CST
```

§17.124 记录完毕，测量链路继续运行。