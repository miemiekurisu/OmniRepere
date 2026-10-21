# OmniRepere 端到端检索与性能审计（真实语料）

**2026-10-20｜范围：前端（WinUI 3 native GUI）+ 后端（daemon/引擎/模型）在真实语料上的端到端检索、语义质量、性能与资源｜状态：审计报告；本轮未修改任何 production code**

本报告是 `documents/audit/README.md` 的追加记录，与 `reports/OmniRepere_Settings_Consistency_Audit_2026-10-20.md`（静态设置勾稽）互补：那份文件从配置声明出发，本文件从**运行时真实查询**出发。原始证据全部在仓库 `_tmp/e2e/`（删除 `_tmp` 不影响重建，见 §10 复现）。

---

## 0. 一句话结论

**语义检索的规划是四个向量平面（text / image / video scene / audio，架构 §4.1），运行时只有 image 一个平面真正在工作；而 background model 车道在"锁屏"这一最常见无人值守状态下被资源治理器永久判为 Eco 而 Skip，索引因此永远不完整——两者叠加，是"图片/视频搜不到""索引不完整""heavy 不清零"这三个现象的共同根因。**

同时，GUI `query → 首批可用结果` 实测 `2.13–3.59 s`，对唯一权威 GUI 文档 §性能表（p50 ≤30 ms / p95 ≤60 ms / p99 ≤100 ms）超标 **35–120 倍**；后端单独在 `top-k=50` 时已经 `p50 777 ms`，即超标本身**不主要来自 GUI**。

云同步（OneDrive）隔离：**PASS**（本轮再次复核，含全机 handle 普查）。

---

## 1. 范围与方法

- **前端**：`apps/ps-gui-native`（OmniRepereW，unpackaged Release，pid 70076）。
- **后端**：`personal-searchd` / `personal-indexd` / `personal-queryd`（15:03 起，经 `_tmp/scripts/start_daemons.ps1` 云同步门禁启动）。
- **语料（真实，非合成）**：
  - 图片：`E:\Pictures`（687 文件）+ `E:\Pictures\上海野生动物园`（135 文件）；
  - 视频：`Z:\Library\电影3`（2 979 文件，网络盘）+ `Z:\Library\电影3\Paranormal Activity (2007)`；
  - 音频：`Y:\data1\complete\music`（25 文件，网络盘，See-Saw FLAC/WAV + cue/jpg）；
  - 测试镜像语料：`_tmp/gui-smoke/corpus`（18 文件，含 mirror/catch-up 副本）。
- **观测手段**：CLI 走真实 daemon 路径（`_tmp\target\release\ps.exe`）、`doctor` / `index-status`、向量平面字节级解析、Win32 原生 API 复算治理器判据、UI Automation **只读**读取 GUI 树与窗口矩形、进程 handle 普查。
- **禁止项（遵守用户裁决）**：不使用任何物理或合成键盘鼠标输入（GUI 侧仅 UIA 只读 + `ValuePattern.SetValue` 程序化赋值）；不读取云同步目录；所有产物落 `_tmp`。
- **未覆盖**：MSIX Release 安装路径、Windows 11 实机、Chinese IME、1000+ 结果虚拟表压力、真实断电/杀进程恢复（属既有 GUI Gate 清单，另轮）。

---

## 2. 环境（实测，`_tmp/e2e/environment.txt`）

| 项 | 实测值 |
| --- | --- |
| OS | **Microsoft Windows 10 专业版 build 19045**（不是 Windows 11） |
| CPU | 11th Gen Intel Core i7-11800H @ 2.30 GHz，8 物理核 / **16 逻辑** |
| RAM | 63.6 GB（空闲 22.6 GB） |
| 本地盘 | C: 466 GB / 20 空闲；D: 600 GB / 38 空闲；E: 1 263 GB / 114 空闲（均 NTFS，DriveType=3） |
| 网络盘 | W:/X:/Y:/Z: DriveType=4（SMB 映射），Z: 14.7 TB / 1.6 TB 空闲 |
| 显示 | 主屏 2560x1440（100% 缩放）+ 两副屏（1707x960、1152x2048 缩放后） |
| locale | zh-CN |
| 电源 | AC-ONLINE，batteryFlag=9，77%（笔记本，外接电源） |

**环境结论对结论的影响**：本机正是唯一权威 GUI 文档 §Gate 3 的**兼容基线机型**（Windows 10 19041+），因此本轮所有延迟数字都代表"基线 OS"而非旧 OS 的悲观值；同时它是**带电池笔记本**，治理器的 `on_battery` 判据参与模式决策（本轮为 `False`，见 §7 F1）。上一轮交接记录把本机误记为 Windows 11，已按实测更正。


---

## 3. 需求逐条对照

判定口径：**PASS** = 真实语料上行为符合权威文档；**PARTIAL** = 机制存在但覆盖/条件不达标；**FAIL** = 声明的能力在真实环境不可达或数值超标；**N/M** = 本轮未测（原因见 §1）。

| # | 需求（权威出处） | 实测 | 判定 | 证据 |
| --- | --- | --- | --- | --- |
| R1 | 语义平面 `text`（架构 v1.4 §4.1 Semantic Search Plane） | BGE 平面 `vectors.bin` **234 行** vs content_docs **439 737** | **FAIL** | `_tmp/e2e/model_inventory.txt` |
| R2 | 语义平面 `image` | CLIP 平面 `image-vectors.bin` **2 427 行**，中文自然语言查询可召回真实照片 | **PASS（精度不达标，见 §4）** | `_tmp/e2e/semantic_matrix.txt`、`_tmp/e2e/sheets/q01-q10.png` |
| R3 | 语义平面 `video scene` | **无 CLIP 行**。视频 only 产 keyframe pHash + OCR 段；全仓唯一图像嵌入调用点在照片分支 | **FAIL** | `crates/ps-engine/src/indexer.rs:1411-1415`、`:2552`、`_tmp/e2e/sem/fx_query_rows.txt` |
| R4 | 语义平面 `audio` | VAD/ASR 工件缺失（`model/silero`、`model/dolphin` 不存在）→ 语音转写车道不可达；`samples=0` | **FAIL** | `_tmp/e2e/model_inventory.txt` |
| R5 | 流式：lexical → semantic merge → async refinement（架构 §7A.3；CLI `stream` 自述"first useful rows land earlier"） | 相位 `Start 835 ms / Lexical 836 ms / Fused 840 ms`：语义批次与词法批次只差 **4 ms**，"更早可用"不可观测 | **PARTIAL** | `_tmp/e2e/stream_phases.txt` |
| R6 | `Balanced` 为默认，且"semantic when idle"（架构 §49.2） | 无人值守（锁屏）期间恒定 `Eco`，`decide(Eco, Model)=Skip`，heavy 队列 `127→134` 永不归零 | **FAIL** | `_tmp/e2e/priority_probe.txt`、`_tmp/e2e/drain_sample.txt` |
| R7 | 治理器输入信号必须真实（架构 §49.1） | 锁屏 `LockApp` 前台窗口被判 `borderless_fullscreen=true` → `user_uninterruptible=true`，而 Shell 明确回答 `QUNS=1 ACCEPTS_NOTIFICATIONS` | **FAIL** | `crates/ps-exec/src/governor.rs:532-544,620-623`、`_tmp/e2e/priority_probe.txt` |
| R8 | GUI `query → 首批可用结果` p50 ≤30 ms / p95 ≤60 ms / p99 ≤100 ms（GUI 权威文档 §性能表 L168） | 首条匹配行 **2 135–3 372 ms**；含噪声查询 3 585 ms | **FAIL（超标 35–120 倍）** | `_tmp/e2e/gui_source_latency.txt`、`_tmp/e2e/gui_matrix.txt` |
| R9 | GUI `热键 → Launcher 可见` p50 ≤35 ms（同表 L166） | 锁屏期间无法安全测量，且禁止任何输入注入 | **N/M** | — |
| R10 | "subtitle first"：字幕即视频的可检索证据（架构 §72） | `盘子`/`海滩`/`鸟` 命中 `.srt` 正文并带时间码 snippet | **PASS** | `_tmp/e2e/sem/q02.txt`、`q07.txt`、`_tmp/e2e/stream_phases.txt` |
| R11 | 字幕命中应折叠到母体视频（GUI/结果的"文件级证据"语义；对照 R10 用例意图） | 命中的是**独立 `.srt` 行**，母影片 `.mkv/.mp4` 不出现在结果里 | **FAIL** | `_tmp/e2e/sem/q02.txt`、`q07.txt` |
| R12 | ADR-MODEL-005 §1a：每张**照片（及视频关键帧）**写 1 条对齐 512 维行（`indexer.rs:367-370` 文档契约） | 照片有行；视频关键帧从不写该平面 | **PARTIAL（代码与自身契约不符）** | `crates/ps-engine/src/indexer.rs:367-370` vs `:1411-1415` |
| R13 | 性能优先级 1 = query p95/p99（架构 §80.3） | top-k 线性放大：20→`p50 311 ms`；50→`777/791`；60→`892`；100→`1 508`；120→`1 930`；240→`2 394` | **FAIL** | `_tmp/e2e/topk_scaling.txt`、`_tmp/e2e/topk50.txt` |
| R14 | 排序常量必须由判定集决定，禁止拍脑袋常量（架构 §B.2） | `clip_min_similarity=0.12` 形同关闭：无意义查询仍返回 17–20 条 `[语义相关]` | **FAIL** | `crates/ps-config/src/lib.rs:154`、`crates/ps-engine/src/lib.rs:2743,2769`、`_tmp/e2e/clip_floor_probe.txt` |
| R15 | 每个根必须有 watcher 或明确降级理由（架构 §70 watcher 为 hint、reconcile 为正确性路径；`doctor` 语义） | 根 #22（2 979 文件）watcher `--`，`doctor` 永久 `warn watcher-down` 且**不给出原因/尝试次数** | **PARTIAL** | `_tmp/scratch/status_now.ps1` 输出（`index-status`）、`crates/ps-engine/src/lib.rs:8186-8197,8210-8219` |
| R16 | 同一内容跨根应识别为重复并折叠（BLAKE3 identity 平面） | `mirror-proof\DSC00946.JPG` 与 `E:\Pictures\...\DSC00946.JPG` **SHA-256 相同**，`duplicates` 仍返回 `no confirmed duplicates`；同一照片以 3 行进入同一结果列表 | **FAIL** | 本轮 `Get-FileHash` + `ps duplicates 4 #b2bbb9c9799428fa`、`_tmp/e2e/sheets/q04.png` |
| R17 | 资源有界：bounded CPU/RAM/队列（AGENTS §1） | `indexd` 稳定 974–976 MB、0.1–0.2 核；`queryd` 639–641 MB；`pending=0`；16 次采样无增长 | **PASS** | `_tmp/e2e/drain_sample.txt` |
| R18 | 用户常设裁决：任何本项目进程不得读云同步目录 | 6 个根 `cloud=0`；daemon handle 3 181 / OneDrive **0**；GUI 28 / **0**；全机 619 进程普查 **0** 命中；6 条查询探针 `onedriveHits=0`；两处 `business.db` `onedrive_rows_total=0` | **PASS** | `onedrive_guard.ps1 -Action all -Census` → `GUARD: PASS` |
| R19 | 音频业务场景（AGENTS §12）：真实音乐目录可检索 | 根 #24 注册后 `content_docs 439 725→439 737`，`search "See-Saw"` 返回 FLAC 行含中文标题（词法/元数据路径） | **PASS（词法）/ FAIL（转写）** | 本轮 `index-status` + `ps search` |
| R20 | 索引最终完整（AGENTS §12.1 增量一致性） | `heavy=127` 恒定 10 分钟，加入新根后仅 `127→134`；`pending=0` 但 heavy 永不归零 | **FAIL** | `_tmp/e2e/drain_sample.txt` |

---
## 4. 语义检索（真实语料逐查询判定）

**方法**：10 条中文自然语言查询走真实 daemon 查询路径（`ps <config> stream <query> --top-k 12`，脚本 `_tmp/scratch/sem_matrix.ps1`），每条查询的命中文件渲染成缩略图联系表（`_tmp/scratch/sheets.ps1` → `_tmp/e2e/sheets/q01–q10.png`），**相关性由人工逐图目视判定，不采信任何模型分数**。语料为 `E:\Pictures`（含 `上海野生动物园` 子根）、`Z:\Library\电影3` 的影片/字幕/剧照、`_tmp/gui-smoke/corpus` 镜像副本。

| # | 查询 | 行(图/视频) | ms | 目视相关 | 判定要点 |
| --- | --- | --- | --- | --- | --- |
| q01 | 长颈鹿 | 12 / 12 / 0 | 323 | **2**（rank 2、8） | 10 行无关；长颈鹿照片确实存在于语料 |
| q02 | 老虎 | 13 / 11 / **2** | 346 | **3**（rank 5、9、10）+ `Chi.srt` | 2 条"视频"行其实是 `.srt`；顶部被字幕占据 |
| q03 | 大象 | 12 / 12 / 0 | 286 | **4**（rank 1、2、3、5） | 唯一把真命中排到 rank 1 的查询 |
| q04 | 海鸥 | 12 / 12 / 0 | 260 | **0**（严格）/ 4（宽口径鸟类） | 命中的是鹈鹕(1、2)与白鹭(3、4)；**同一张照片以 3 行进入同一列表** |
| q05 | 乌龟 | 12 / 12 / 0 | 268 | **1**（rank 1） | 语料内乌龟照片仅 1 张，召回正确 |
| q06 | 夜景 | 9 / 9 / 0 | 305 | **3–5**（4、6、9 明确） | 4、5 名其实是电影剧照 PNG，不是用户照片 |
| q07 | 海滩 | 6 / 2 / 4 | 245 | 图片 **2/2** 全对（rank 3、4） | 前 2 名是 `.srt`，母影片缺席（R11） |
| q08 | 一群人了 | 12 / 12 / 0 | 303 | **3–4**（3、4、9、7） | 含电影剧照 PNG |
| q09 | 雪景 | 12 / 12 / 0 | 300 | **不可判定** | 语料内**没有雪景**；返回了"冬日/阴天"主题，不能算错也不能算对 |
| q10 | 水中的鱼 | 12 / 12 / 0 | 296 | **5，且 top-5 全对**（水族馆鱼群） | 本轮唯一 top-5 纯度 100% 的查询 |

**结论 4.1 — 精度不足以支撑"文本搜图"这个卖点**：10 条查询里 top-5 全对只有 1 条（q10）；6 条查询的首屏（前 5 行）里混入无关照片、电影剧照 PNG 或重复副本。

**结论 4.2 — 分数平面没有可用的分离度（架构 §B.2 要求阈值由判定集决定）**：对 40 张真实照片做的成对标定（`_tmp/scratch/clip_pair_report.json`，CLIP text/vision 双塔 ONNX 直接推理）显示，同一张照片上"正确动物词"与"错误动物词"的 cosine 落在几乎同一区间：

- 正确词通常 `0.24–0.272`（例：`鸟` → `DSC00946.JPG` = **0.272**、`DSC00948.JPG` = 0.2676）；
- 同图错误词通常 `0.20–0.24`（例：`DSC00946.JPG` 上 `斑马` 0.245、`风景` 0.2368；`DSC00939.JPG` 上 `斑马` 0.2142）；
- **正负样本 margin ≈ 0.03**，不存在能把两类分开的干净阈值。因此"把 `clip_min_similarity` 从 0.12 提到 0.23–0.24"只能削掉噪声尾部，**不能把精度提到可用**——真正的杠杆是换/加更强的图文对齐模型或用判定集重训阈值，这是待裁决项（§9 b）。
- 现状 `clip_min_similarity=0.12`（`crates/ps-config/src/lib.rs:154`，消费者 `crates/ps-engine/src/lib.rs:2743,2769`）等于**没有门槛**：`_tmp/e2e/clip_floor_probe.txt` 中 `zzzqqqxx`、`qqzvwxktplmnb` 两条无意义查询仍各返回 17 / 20 条被标为 `[语义相关]` 的行。

**结论 4.3 — 可观测性缺口：分数不可审计**。CLI/流式输出打印的是 **RRF 融合值**（`0.0164`、`0.0161`…），而不是 CLIP 原始 cosine。用户与测试都无法从结果判断"语义置信度到底多少"，也无法为 §B.2 收集判定集。代码里分数是存在的（`ps_vectors::VectorHit.similarity`，`crates/ps-engine/src/lib.rs:2769` 用它做 retain），只是没有在界面上暴露。

**结论 4.4 — 其余三个平面为什么是空的（机制定位，非猜测）**：

- `text`（BGE）：`crates/ps-engine/src/indexer.rs:3120-3138` 明确注释"file-text vectors 是另一个决定，全文经济性不同"，向量投影**只跟随照片 OCR 文本**。所以 `vectors.bin` 只有 **234 行**，与 `content_docs=439 737` 差 3 个数量级——这是**有意的未决策**，不是 bug，但架构 §4.1 把 text 平面列为已交付能力，二者必须二选一（§9 a）。
- `video scene`：`crates/ps-engine/src/indexer.rs:1411-1415` 视频重车道只做 `video_keyframe_sample` → OCR 文本段 + pHash，**从不调用 CLIP 嵌入**；全仓唯一图像嵌入调用点在照片分支 `:2552`（函数 `embed_photo_clip` 定义 `:3745`，写入 `:3767`）。这与该结构体自己的文档契约 `:367-370`（"every photo **(and video keyframe)** writes ONE aligned 512-dim row"）直接矛盾（F4）。行为验证：`飞船`/`爆炸`/`太空` 三条查询共 33 条命中路径，**视频行 0 条**——只有 Kodi 剧照 PNG、用户照片与 `.srt` 字幕行（`_tmp/e2e/sem/fx_query_rows.txt`，本轮带查询标签重新生成）；而 `video-similar 22 "#85ede22fe02e739" 8` 能返回 8 个真实 `.mkv/.mp4`，说明 pHash 相似车道是好的——缺的只是 CLIP 平面。
- `audio`：模型工件根本不在盘上（`_tmp/e2e/model_inventory.txt`：`model/silero`、`model/dolphin` + `sherpa-onnx-c-api.dll`、PP-OCR、PicoDet、DeepVision VLM 全部缺失；已就位的是 BGE 22.9 MB、CLIP text 515.6 MB / vision 335.2 MB）。因此 `Y:\data1\complete\music` 只有词法/元数据命中（FLAC 标签、中文标题），**转写检索不可达**，`samples=0`。
- 静默降级：`open_clip` 的任何缺文件路径都返回 `None` 且**不打日志**（`crates/ps-engine/src/lib.rs:2592-2596,2600-2612`）——"模型没装"与"模型被关"在外部完全不可区分（F11）。
---

## 5. 性能（真实 daemon 路径，非 mock）

### 5.1 top-k 线性放大（R13，架构 §80.3 把 query p95/p99 列为性能优先级 1）

`ps <config> benchmark maverick --rounds 10 --top-k N`（`_tmp/e2e/topk_scaling.txt`、`_tmp/e2e/topk50.txt`，generation 967）：

| top-k | p50 ms | p95 ms | 命中 |
| --- | --- | --- | --- |
| 20 | 311 | 366 | 20 |
| 50（**GUI 默认与下限**） | **777 / 791** | 835 / 854 | 50 |
| 60 | 892 | 973 | 60 |
| 100 | 1 508 | 1 687 | 100 |
| 120 | 1 930 | 1 983 | 120 |
| 240 | 2 394 | 2 687 | 240 |

每 +10 行约 +150–180 ms，**近似线性**：说明成本随候选/证据行数放大（每行 stored-field 载入、snippet 生成、跨平面融合后的对象折叠），属于 AGENTS §33 热路径审计未落实的典型形状。**关键事实：GUI 在 `apps/ps-gui-native/MainWindow.cpp:185-186` 把 `DefaultTopK` 与 `MinTopK` 同时设为 50**，也就是每一次按键都直接落在 `p50 777 ms` 那一档，预算（p95 ≤60 ms）在后端就已经差 14 倍。

### 5.2 GUI 端到端（R8）

`_tmp/scratch/gui_lat2.ps1` 用 UIA `ValuePattern.SetValue` **程序化**写入搜索框（不使用任何键盘鼠标注入），从写入瞬间轮询到"第一条匹配行出现"：

| 场景 | 查询 | 首条匹配行 ms（3 次） |
| --- | --- | --- |
| 网络盘字幕 | `maverick` | 2 212 / 2 199 / 2 184 |
| 本地照片 | `DSC009` | 2 135 / 2 145 / 2 142 |
| 本地镜像语料 | `mirror` | 2 325 / 2 262 / 2 224 |
| 网络盘中文正文 | `盘子` | 3 372 / 3 367 / 3 365 |

同轮 `_tmp/e2e/gui_matrix.txt` 的另一组（含噪声查询）：first_row `2 287–3 585 ms`，settle `3 670–4 557 ms`。**超标 35–120 倍**（p50 ≤30 / p95 ≤60 / p99 ≤100 ms）。

**归因**：同期 daemon 直连同一查询 `search` 4 次 `344 / 421 / 518 / 553 ms`、`benchmark` 包裹 7 637–8 151 ms ÷ 10 ≈ **764 ms/查询**；GUI 首行 2.2 s。所以 **≈0.8 s 是后端，剩余 ≈1.4 s 是 GUI 侧**（`CoalesceInputDelayMs=24` + `QuerySettleDelayMs=260` + `RenderCoalesceMs=33` + `RevealTickMs=16` 的 reveal 循环 等。注意 UIA 轮询本身 52–97 ms 落在计时窗口内，所以 2.2 s 是**上界**，相应地 ≈1.4 s 是 GUI 侧开销的上界而非下界）。**即：修 GUI 不能单独达标，后端 top-k=50 那条路径必须先瘦。**

### 5.3 GUI 与 daemon 的行集合不一致（F10）

`_tmp/e2e/gui_matrix.txt` 5 条查询全部 `overlap=0`：GUI 显示 33–41 行、daemon `search` 同查询 20 行，**两个集合没有一条相同的路径**（GUI 首行与 CLI 首行不同）。同一时刻同一进程内的同一查询，UI 与 CLI 给出不同答案，这本身违反"GUI 不持有业务 authority"（AGENTS §22）之外的最小一致性预期，需专项定位（默认 top-k 不同 50 vs 20 可解释行数不同，**但解释不了首行不同与 overlap=0**）。另：Launcher 折叠态下 UIA 树里 **`ResultList` 不存在**（`_tmp/e2e/gui_e2e.txt` `RESULT FAIL SearchBox=True ResultList=False`），自动化验收在收起状态下无法读取结果，属 GUI 测试可测性缺口。

### 5.4 流式（R5，架构 §7A.3 "first useful rows land earlier"）

`ps <config> stream 鸟 --top-k 50` 的相位时间戳（`_tmp/e2e/stream_phases.txt`）：

```text
t=835ms phase Start  seq=0 n=0
t=836ms phase Lexical seq=1 n=2
t=840ms phase Fused   seq=2 n=50
```

词法批次与融合批次只差 **4 ms**：三段式协议在协议层存在，但**用户感知上等价于一次性返回**，"更早可用"的收益未实现。835 ms 的固定前缀出现在任何相位之前，说明首字节延迟在协议之前（连接/generation 快照/模型镜像刷新），需要分段埋点才能定位。

### 5.5 资源与索引收敛（R17 PASS / R20 FAIL）

14 次采样、16 分钟窗口（`_tmp/e2e/drain_sample.txt`）：`personal-indexd` 974→976 MB、0.1–0.2 核；`personal-queryd` 639→641 MB；`pending=0` 全程为 0，**无任何无界增长**（AGENTS §1 有界性 PASS）。但 `heavy` 队列恒定 **127**，16:47 注册音频根 #24 后仅 `127→134` 并再次恒定；`object_docs 3 697→3 722`、`content_docs 439 725→439 737` 说明轻车道在推进，**重车道（模型）整段窗口一次都没消费**。原因见 §7 F1。

---

## 6. 云同步（OneDrive）隔离 — **PASS**（本轮复验）

用户常设裁决：本项目任何进程不得读云同步目录。本轮 `_tmp/scripts/onedrive_guard.ps1 -Action all -Census` → **`GUARD: PASS`**：

- 注册根 6 个，`cloud=0`；
- daemon handle 普查 `fileHandles=3 181 / onedrive=0`，GUI `28 / 0`；
- 6 条查询探针（`phuket`、`dogs`、`dsc`、`img`、`stream-phuket`、`stream-dogs`）全部 `onedriveHits=0`；
- 两处 `business.db` `onedrive_rows_total=0`；对受保护路径的 `preview` / `roots add` 拒绝探针 PASS；
- **全机普查**（`_tmp/scratch/system_census.ps1`）：`processesScanned=619 onedriveHandleLines=0` —— 除用户自己的同步客户端外，全机没有任何进程在云目录内持有 handle。

完整分层防御与历史（L1–L5、`..` 绕过及其修复、stale binary 事件、refuse-without-resolve 修复）见 `reports/CloudSync_Guard_Audit_2026-10-20.md`。
---

## 7. 发现清单

级别口径：**P0** = 声明的能力不可达，或预算超标 >10 倍；**P1** = 能力可用但明显偏离权威文档；**P2** = 可观测性/一致性缺陷。本轮**未修改任何 production code**，"建议"仅为待实施方案。

| ID | 级别 | 现象 | 根因位置 | 证据 |
| --- | --- | --- | --- | --- |
| **F1** | **P0** | 锁屏（无人值守）时模型重车道永久 Skip，heavy 队列 16 分钟不归零 → 索引永不完整 | `crates/ps-exec/src/governor.rs:532-544` 几何判据；`:620-623` `geometry OR shell`；`:129-140` → Eco；`:167` `decide(Eco, Model)=Skip`；停车点 `crates/ps-engine/src/heavy.rs:339-356` | `_tmp/e2e/priority_probe.txt`、`_tmp/e2e/drain_sample.txt` |
| **F2** | **P0** | 架构 §4.1 的四个语义平面只有 image 存在 | `crates/ps-engine/src/indexer.rs:3120-3138`（text 有意不做）、`:1411-1415`（视频不写 CLIP）、模型缺失（audio） | §4.4 |
| **F3** | **P0** | GUI `query→首批可用` 2.13–3.59 s，对 p95 ≤60 ms 超标 35–120 倍 | 后端 top-k 线性：`apps/ps-gui-native/MainWindow.cpp:185-186` `DefaultTopK=MinTopK=50` 落在 777 ms 档；GUI 另有 ≈1.4 s | §5.1、§5.2 |
| **F4** | P1 | 视频关键帧不写 CLIP 平面，与自身文档契约矛盾 | `indexer.rs:367-370`（契约）vs `:1411-1415`（实现），唯一嵌入点 `:2552` | §4.4 |
| **F5** | P1 | 字幕命中以独立 `.srt` 行呈现，母影片不出现在结果中 | 折叠缺失（`q02`/`q07` 首行为 `.srt`） | `_tmp/e2e/sem/q02.txt`、`q07.txt` |
| **F6** | P1 | `clip_min_similarity=0.12` 形同关闭；且正负样本 margin 仅 ~0.03，无干净阈值 | `crates/ps-config/src/lib.rs:154`；消费 `crates/ps-engine/src/lib.rs:2743,2769`；架构 §B.2 | `_tmp/e2e/clip_floor_probe.txt`、`_tmp/scratch/clip_pair_report.json` |
| **F7** | P1 | 同一内容跨根未识别为重复：同一照片以 3 行进入同一结果列表 | hash 车道 `hashes=0c/0r`（旧根未回填），`duplicates` 判"无重复" | 本轮 `Get-FileHash` + `ps duplicates 4 "#b2bbb9c9799428fa"` |
| **F8** | P1 | 根 #22 watcher 降级为 `--`，`doctor` 永久 `warn watcher-down` 但不给原因/尝试次数 | `crates/ps-engine/src/lib.rs:8186-8197`（`attach_attempts` 递增但从不外显）、`:8210-8219`；`apps/ps-cli/src/main.rs:928,964-967` | 本轮 `index-status` |
| **F9** | P2 | 流式三段在用户侧不可区分（Lexical→Fused 只差 4 ms） | `crates/ps-engine/src/lib.rs:5000` 起 `stream_burst_*` 在 `lexical_stage()` 之后才 emit | `_tmp/e2e/stream_phases.txt` |
| **F10** | P2 | GUI 与 CLI 结果集 `overlap=0`；收起态 UIA 无 `ResultList`，自动化不可测 | GUI 渲染路径 / top-k 差异 | `_tmp/e2e/gui_matrix.txt`、`gui_e2e.txt` |
| **F11** | P2 | 模型平面缺失时静默 `None`，"没装"与"被关"外部不可区分 | `crates/ps-engine/src/lib.rs:2592-2596,2600-2612` | §4.4 |
| **F12** | P2 | 治理器/重车道**完全没有日志**：模式、决策、Defer/Skip 次数一律不可见 | `governor.rs`、`heavy.rs` 全文件 0 处 `tracing::`（本轮 grep 确认） | 见本节 |

### F1 细节（唯一能解释"索引不完整"的根因）

`borderless_fullscreen()` 只看两件事：窗口**未加 WS_CAPTION|WS_THICKFRAME** 且**矩形等于所在显示器矩形**。锁屏界面恰好两条都满足：

```text
foreground pid=90988 proc=[LockApp] class=[Windows.UI.Core.CoreWindow]
style=0x94000000 decorated=False  win=0,0,2560,1440 mon=0,0,2560,1440
-> borderless_fullscreen=True -> user_uninterruptible=True -> Eco -> Model=Skip
而同一时刻 SHQueryUserNotificationState = 1 (QUNS_ACCEPTS_NOTIFICATIONS)
AC-ONLINE，batteryFlag=9，pct=77，logical_cpus=16
```

也就是说：**Shell 明确回答"可以打扰"，几何启发式否决了它**（`||` 短路，`governor.rs:620-623`）。`LockApp` / `LogonUI` 的窗口类是 `Windows.UI.Core.CoreWindow`，全屏无边框是 Shell 实现细节，与"用户正在忙"无关。讽刺的是该函数自己的文档注释（`:546-550`）写着"只在**确有**人坐在控制台时为真"。

**为什么现有测试没抓到**：回归测试 `absent_user_keeps_model_lanes_running`（`governor.rs:778-805`）只断言手搓的 `Signals{...}`，从不经过 `read_user_uninterruptible()` 的真实 Win32 路径——正是 AGENTS §11 禁止的"用 mock 冒充真实边界"。锁屏这个真实场景因此完全在测试盲区。

**为什么照片嵌入看起来是好的**：`embed_photo_clip` 挂在**轻车道**上（`indexer.rs:2545-2552`），不受 `Pool::Model` 的 Skip 影响。这掩盖了重车道全停的事实，使现象表现为"图片能搜到、视频/文本搜不到、heavy 不清零"。

**建议（待裁决，§9 d）**：(i) 几何回退排除 Shell 窗口类（`LockApp`、`LogonUI`、`Windows.UI.Core.CoreWindow`）；或 (ii) 几何判据必须与 `QUNS` 相互印证（`QUNS_ACCEPTS_NOTIFICATIONS` 时几何不得单独否决）；并补真实 API 测试 + 治理器决策日志（顺带关闭 F12）。

### 本轮顺带发现（与本次范围无关，不修，仅报告）

- **production 代码里有调试输出**：`eprintln!("DBG upsert ...")` `crates/ps-engine/src/indexer.rs:2733-2740`、`eprintln!("DBG apply ...")` `:4037`、`eprintln!("DBG s1/s2 ...")` `crates/ps-engine/src/text_fp.rs:220-221`。实测污染 `personal-searchd.err.log`：1 319 B 中 **24 行是 `DBG `**。违反 AGENTS §3（production build 无杂输出）。
- `cargo fmt --all -- --check` 仅 `crates/ps-media/src/pipeline.rs` 不合格。
- `ps-engine` 有 2 个**确定性**失败（与本轮改动无关）：`video_heavy_keyframe_updater_completes_phashes_without_rerunning_subtitle`（断言在 `indexer.rs:9358`）、`video_heavy_rescan_forwards_identity_corruption_to_worker`（`indexer.rs:9667`）。
- GUI 构建产物落在源码树内 `apps/ps-gui-native/x64/Release/OmniRepereW.exe`，已被 `apps/ps-gui-native/.gitignore:9`（`**/x64/`）忽略，未污染版本库；仅目录卫生问题。

---

## 8. 风险与影响面

- **R-A 数据可信度**：只要 `user_uninterruptible` 被 Shell 窗口误触发，模型平面就**静默**落后，而 GUI 状态栏只显示"正在后台索引 · 文件 N · 内容 M"（`gui_matrix.txt` 里可见），用户无从知道语义索引已停摆。这是最容易造成"索引看起来完成了"误判的一类缺陷。
- **R-B 语义质量的错误改进路径**：margin ~0.03 意味着**调阈值无法提升召回质量**。若按直觉把 floor 提到 0.24，`q01`/`q04` 这类查询会直接返回 0 行——表现为"搜不到了"，比现在更糟。
- **R-C 延迟预算与产品卖点冲突**：`MinTopK=50` 使"降低 top-k"这条最便宜的杠杆不可用（下限即等于默认）。要达到 p95 ≤60 ms，需要在 50 行的前提下把每行成本降一个数量级，属结构性改造（批量 stored-field 读取、snippet 延迟生成、ANN/词法候选上限与 deadline）。
- **R-D GUI 与 CLI 双实现漂移**：`overlap=0` 说明同一查询在两条路径上产生不同答案。GUI 测试若只测 UI、CLI 测试只测引擎，这类漂移无人拦截（AGENTS §22 GUI 不持有 authority）。
- **R-E 网络盘放大一切**：视频/音频根在 SMB 上（Z:/Y:），关键帧抽取与 hash 回填的耗时和 `watcher` 退化（F8）都与网络盘相关，本地盘语料的结论不能外推到网络盘。

---

## 9. 待用户裁决（本轮不擅自改动）

| # | 事项 | 现状 | 选项 |
| --- | --- | --- | --- |
| a | **文件正文 BGE 向量经济性** | 234 / 439 737，代码注释明确留作独立决策（`indexer.rs:3120-3138`） | ①按架构 §4.1 全量建 text 平面（估 RAM/IO/时间需先测）；②改架构文档，把 text 平面降级为"OCR 文本 + 未来决策"，并从验收口径移除 |
| b | **CLIP 准入阈值** | `0.12`（形同关闭），实测正负 margin ~0.03 | ①提高到 ~0.235 并接受精度上限；②保持 0.12 但改用"排名截断 + 分数可见"；③立项更强图文模型/阈值标定切片 |
| c | **语义质量判定标准 A/B/C** | 仍开放（Settings 审计 §13.2 挂起） | 需先定级（例：A=top-5 至少 1 条相关；B=top-5 相关 ≥3；C=top-5 全相关），否则 R2 无法客观验收 |
| d | **治理器锁屏误判** | F1 | 见 F1 建议 (i)/(ii)，二者都需真实 API 测试 + 决策日志 |
| e | **视频关键帧是否进 CLIP 平面** | 契约说有、实现没有（F4） | ①补实现（成本：每视频 N 帧 × vision tower）；②改契约，视频只保留 pHash+OCR |
| f | **字幕命中折叠到母影片** | 不折叠（F5） | ①结果按父对象折叠、字幕行降为 snippet；②保持独立行并在 UI 标注"来自字幕" |
| g | **watcher 降级原因外显** | 无原因、无尝试次数（F8） | 建议把 `attach_attempts` + 最后一次 OS 错误映射进 `index-status`/`doctor` |
| h | **hash 车道 0c/0r 的旧根** | 跨根重复未折叠（F7） | 是否安排一次性 hash 回填（网络盘 I/O 成本需预估） |

---

## 10. 复现（全部产物在 `_tmp`，删除 `_tmp` 可重建）

```powershell
# 0) 起后端（先过云同步门禁）
_tmp/scripts/start_daemons.ps1 -Action start          # 停止：-Action stop

# 1) 统一 CLI 入口（真实 daemon 路径）
$ps  = '_tmp\target\release\ps.exe'
$cfg = '_tmp\gui-smoke\config-live.toml'
& $ps $cfg doctor            # 根/watcher/hash/索引计数
& $ps $cfg index-status
& $ps $cfg search  鸟 --top-k 20
& $ps $cfg duplicates 4 "#b2bbb9c9799428fa"

# 2) 语义矩阵 + 缩略图联系表（相关性人工目视）
_tmp/scratch/sem_matrix.ps1        # -> _tmp/e2e/semantic_matrix.txt, _tmp/e2e/sem/qNN.txt
_tmp/scratch/sheets.ps1            # -> _tmp/e2e/sheets/qNN.png
_tmp/scratch/stream_phases.ps1 -Query 鸟 -TopK 50   # -> _tmp/e2e/stream_phases.txt

# 3) 性能
& $ps $cfg benchmark maverick --rounds 10 --top-k 50
& $ps $cfg benchmark maverick --rounds 10 --top-k 100

# 4) 治理器真实判据复算（锁屏时可见 LockApp 触发几何判据）
_tmp/scratch/priority_probe.ps1    # -> _tmp/e2e/priority_probe.txt

# 5) 索引收敛与资源采样（14 次 / 16 分钟）
_tmp/scratch/drain_sample.ps1      # -> _tmp/e2e/drain_sample.txt

# 6) GUI 端到端延迟：UIA ValuePattern 程序化赋值，禁止键盘鼠标注入
_tmp/scratch/gui_lat2.ps1          # -> _tmp/e2e/gui_source_latency.txt

# 7) 云同步守卫（退出码 0 干净 / 1 违规 / 2 未验证）
_tmp/scripts/onedrive_guard.ps1 -Action all -Census
_tmp/scratch/system_census.ps1     # 全机 handle 普查
```

**测量注意**：① 机器处于**锁屏**时重车道不会消费（正是 F1），不要把它读成"索引已完成"；② UIA 树探测本身 52–97 ms（`gui_latency.txt` 单列 `probe_cost_ms`），因为轮询发生在计时窗口之内，首行毫秒数是**上界**，真实值最多低一个轮询间隔；③ `gui_source_latency.txt` 中中文查询以 GBK mojibake 形式落盘（控制台代码页所致），不影响计时。

---

## 附：本轮不判定项

MSIX packaged 安装路径、Windows 11 实机、Chinese IME、1000+ 行虚拟表压力、真实断电/杀进程恢复、`hotkey → Launcher 可见`（需输入注入或人工按键，本轮被禁止）——均属既有 GUI Gate 清单，另轮执行。

---

## 11. 追加（同日 19:05）：F1 已修复、F12 已闭合

**口径更正**：正文"本轮未修改任何 production code"只描述审计轮本身；审计之后 F1/F12 已按 §7 F1 建议 (ii) 落地。正文的历史数字保持原样，不回改。

**决策（Shell 双向权威）**：`SHQueryUserNotificationState` 一旦给出答案即为真值，几何判据只在 Shell 沉默（调用失败 / 前台 hwnd 为空 / 窗口矩形或显示器信息不可读）时兜底。

- 不采纳 (i) 类名白名单：`LockApp` / `LogonUI` / `Windows.UI.Core.CoreWindow` 是随 OS 版本漂移的枚举，而 Shell 通知状态是文档化的唯一权威。
- 不采纳"输入桌面 != Default"门：实测 Windows 10 19045 锁屏时 `OpenInputDesktop` + `UOI_NAME` 仍返回 `Default`（`_tmp/scratch/desktop_cs.txt`），该判据在本机无效，未实现。
- 接受的代价：从不写 Shell 通知状态的无边框全屏应用，只有 Shell 同样沉默时才被抓到；这类应用要么 CPU 高（`CPU_BUSY_ECO_FLOOR` = 0.90 兜住），要么是前台交互（`decide` 的前台查询 Defer 兜住）。

| 位置 | 改动 |
| --- | --- |
| `crates/ps-exec/src/governor.rs:682` | 新增纯函数 `uninterruptible_from_signals(shell, geometry)`：Shell 优先，几何以闭包形式仅在 `None` 分支求值；纯逻辑，Linux CI 同样覆盖 |
| `crates/ps-exec/src/governor.rs:562` | 拆出 `borderless_fullscreen_foreground()`：`None` = 不可测；`hwnd == GetShellWindow()`（前台就是桌面本身）→ `Some(false)` |
| `crates/ps-exec/src/governor.rs:626,643` | 拆出 `shell_uninterruptible()`；`read_user_uninterruptible()` 改为 Shell 优先，不再有 `geometry OR shell` |
| `crates/ps-engine/src/lib.rs:1222,1239` | `ResourcePolicy.logged_mode` 迁移账本（0 = 尚未记录） |
| `crates/ps-engine/src/lib.rs:1273,1298,1311` | `refresh()` 末尾调用 `log_governor_state()`：仅层级迁移时输出一条 INFO，携带全部信号 + `model_lane` 判定；`set_mode_override` 与账本共用 `mode_code`（关闭 F12） |

**测试**：ps-exec 新增 4 个（Shell/几何四种组合 + 闭包未被调用 + 组合信号端到端 `decide` + 真实 API `live_shell_answer_survives_the_geometry_probe` + 真实桌面几何确定性），ps-engine 新增 1 个（日志账本只跟迁移、四个层级编码互不相同）。
`cargo fmt --check` 干净；`cargo clippy -p ps-exec -p ps-engine --all-targets -- -D warnings` 干净；`cargo test -p ps-exec governor` = 23 passed；`governor_log_ledger_tracks_tier_transitions_only` = 1 passed。

**现场证据**（新二进制 18:49 重启，`_tmp/gui-smoke/daemon-logs/personal-searchd.out.log:23`）：

```
2026-10-20T10:49:14Z INFO ps_engine: resource governor mode=balanced override_mode=None
  cpu_busy=None on_battery=Some(false) mem_available=Some(25456050176)
  user_uninterruptible=Some(false) foreground_queries=0 model_lane=Run
```

修复前同一台机器上该信号是 `Some(true)`（锁屏无边框窗口覆盖整个显示器）→ Eco → `decide(Eco, Model)=Skip`，重车道无限停车。

**效果**（重启后同一窗口，`ps index-status`）：`heavy 134 -> 66 -> 57 -> 29`、`content_docs 439 737 -> 439 799`、`object 968 -> 1 074`、`content 代 150 -> 175`、根 #22 哈希 `7c -> 24c`。§5.5 的"heavy 恒定 16 分钟"现象消失，索引首次开始真正收敛。

**仍未闭合**：F8（根 #22 `🤖--` 监视器未起）与 F4（视频关键帧不进 CLIP 平面）不受本修复影响；`pending` 全程 0，无界性仍 PASS。§9 d 由"待裁决"转为"已实施 (ii) 强化版"。

