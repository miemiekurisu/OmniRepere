# OmniRepere 已知问题日志（Known Issues）

**性质**：长期维护的问题清单。用于记录"已知、但按当前决策暂不修改"的缺陷与设计口径问题。
**创建**：2026-11-01 CST
**维护规则**：只追加、不静默删除；已修复条目保留并改为"已修复（附修复提交/日期）"；被推翻的结论改为"已作废"并说明原因。
**证据原则**：每条必须有可复现的现场读数或代码行号，禁止只写推测。

## 编号与字段约定

- 编号：`KI-YYYY-MM-DD-NN`（按发现日期分配，永久不复用）。
- 严重性：`P0` 数据损坏/崩溃；`P1` 用户可见状态误导或明显功能缺陷；`P2` 体验/性能缺陷；`P3` 清理与文案。
- 状态：`已记录（未修改）` / `待修` / `修复中` / `已修复` / `已作废`。
- 每条必须写明：现象、证据、根因、影响、修复方向、验收要点、代码参考。

## 索引

| 编号 | 标题 | 严重性 | 状态 |
|---|---|---|---|
| KI-2026-11-01-01 | 设置页"进度 100%"混用文件普查分母与 heavy 深度分析 | P1 | 已修复（2026-11-05，见同节「实施记录」） |
| KI-2026-11-01-02 | heavy backlog 深度被截断为 4097，真实剩余量不可观测 | P1 | 已修复（2026-11-05，见同节「实施记录」） |
| KI-2026-11-01-03 | 大写扩展名导致 heavy 误路由为 PhotoAnalyze | P1 | 已修复（2026-11-05，见同节「实施记录」） |
| KI-2026-11-01-04 | PhotoAnalyze 且 plane == None 时 durable 行永不结束 | P1 | 已复核并修复（2026-11-05） |
| KI-2026-11-01-05 | 超过 64 MiB 的媒体文件不参与精确内容去重且用户侧静默 | P1 | 已修复并验证（2026-11-09，a 层筛选 + b 层头/尾 64 KiB XXH3-128；真实 215 MiB 副本折叠 n=1，见 KI-13） |
| KI-2026-11-01-06 | 视频关键帧 lane 每部视频跑 8 次完整 photo pipeline，VLM 时间约 80% 落在视频上 | P2 | 部分修复（2026-11-18，pHASH 近重复门控 + `frame_skips` 观测；帧数按时长自适应未做） |
| KI-2026-11-01-07 | `indexd.log` 每 1 MB 轮转，索引累计进度无法回溯 | P2 | 已修复（2026-11-18，环形日志 8 MiB × 4，见同节「实施记录」） |
| KI-2026-11-01-08 | heavy 队列无按对象状态查询，且深度被截断，"该文件是否已分析"不可判定 | P1 | 已修复（2026-11-05，见同节「实施记录」） |
| KI-2026-11-01-09 | `duplicates` / `video-similar` 帮助文本声称输出 score 列，实际未输出 | P3 | 已修复并验证（2026-11-18，引擎携带 hamming 距离 + CLI `format_similar`） |
| KI-2026-11-01-10 | heavy 队列饱和期间 `refill_heavy_backlog` 永不触发，且丢弃计数不可观测 | P1 | 已修复（2026-11-16，见同节「修复记录」） |
| KI-2026-11-01-11 | `search` 的尺寸/时间过滤无条件返回空结果 | P1 | 已修复（2026-11-16，见同节「实施记录」） |
| KI-2026-11-01-12 | 大体积视频永不参与任何内容级去重，"同一视频合并"不可达 | P1 | 已修复并验证（2026-11-09，采样精确去重通道；UAT 215 MiB 副本折叠 n=1。近似折叠仍见 KI-13 剩余项） |
| KI-2026-11-01-13 | 大体积媒体去重修复方案（a 层三要素筛查 + b 层头/尾 64 KiB XXH3-128 判定） | P1 | 已实施并验证（2026-11-09：a/b 双层精确去重落地、新增 production 行覆盖 100%；视频近似折叠按用户指示延后） |
| KI-2026-11-01-14 | 结果右键菜单锚点与动作对象可能偏离鼠标所指物理行（系统 Shell 菜单落点为菜单项位置） | P2（对象错位时按 P1 复核） | 已修复（2026-11-05，见同节「实施记录」） |
| KI-2026-11-01-15 | 索引期 Tantivy 提交频率过高（每分钟 8–42 次 `save metas`），与查询 p95 抖动同窗 | P3 | 已结案（2026-11-21 实测 188 次 commit / 75.94 h、峰值 18 次/min → 前提不成立，无行动） |
| KI-2026-11-02-16 | 网络盘瞬时离线触发 source offline，doctor 状态塌陷且进度口径与真实扫描不一致 | P2 | 已结案（2026-11-21：归因为 rescan_all 清窗 + 双实例串写，均已消除；真实 UNC 断连复测单列） |
| KI-2026-11-02-17 | llama-server 生命周期日志缺失；heavy 累计计数器时间戳停滞 | P3 | 已结案（2026-11-21：生命周期日志全链路落盘验证，69.7 s TTL；剩余为脚本口径） |
| KI-2026-11-02-18 | 视频 fan-out 字幕抽取 100% 产出 cues=0 | P2 | 已修复（2026-11-20，见同节「结论」） |
| KI-2026-11-02-19 | content 索引平面提交停摆：object 持续增长而 content 冻结 1 小时以上 | P1 | 已复核（2026-11-20 现行构建未复现：content_docs=1,292,976、pending=0、census settled） |
| KI-2026-11-02-20 | 日志留存脚本在轮转 shrink 时整文件重放，导致测量数据重复与漏行 | P3 | 已修复（由 KI-2026-11-18-03 的 `in_window_count` 覆盖，2026-11-18） |
| KI-2026-11-02-21 | `light.reconcile` 单次 24.48 s，且无触发原因日志（观察项） | P3 | 已澄清（每小时一次周期校准，非缺陷；reconcile 状态可程序化观测，见正文结论） |
| KI-2026-11-02-22 | queryd 常驻 Private 内存在 117–119 MB 区间缓慢波动（观察项） | P3 | 已复核（非泄漏，见 KI-2026-11-16-07 的 CLIP 空闲 TTL 结论） |
| KI-2026-11-02-23 | 索引尾段单对象耗时持续上升，且与合并频率反向（观察项） | P2 | 已结案（2026-11-21，复核见正文；归因大视频+并发争用，性能优化并入 KI-01-06） |
| KI-2026-11-05-01 | staging 下 GUI 退出后 searchd/indexd/queryd 残留 | P1 | 已修复（2026-11-05；2026-11-18 强杀复验通过） |
| KI-2026-11-07-01 | 类型页签统计是“当前批次数”，不是全索引数；folder 行计入“其他” | P2 | 已修复（2026-11-08，方案 A+：批次不完整时显示下限，如文档 (12+)） |
| KI-2026-11-08-01 | 大文件采样回填没有可观测进度，去重结果在回填完成前是“部分生效” | P2 | 已修复并验收（2026-11-18，staging v36 实测输出 `sample_backfill=done`） |
| KI-2026-11-08-02 | b 层“同一文件”判定不要求文件名/SimHash 一致（语义确认） | P2 | 已定案（2026-11-09，依据本轮目标原文的 b 层条件） |
| KI-2026-11-08-03 | 第二个 daemon 实例复用首个实例的 indexd 端点，索引会串写 | P2 | 已修复（2026-11-18，双实例隔离 E2E 验证通过） |
| KI-2026-11-09-04 | 轻任务整轮持有 `upsert_lock`，重任务深度分析永远停在 0% | P1 | 已修复（`crates/ps-engine/src/indexer.rs`，未改索引结构，无需重索引） |
| KI-2026-11-09-05 | `in_flight_bytes` 从不重置，越过抽取预算后退化为每文件一次提交 | P2 | 已修复（`crates/ps-engine/src/indexer.rs`，未改索引结构，无需重索引） |
| KI-2026-11-09-06 | Windows 网络路径瞬断被映射为 NotFound，一次 reconcile 清空 root#9 约 12.5 万行 | P0 | 已修复（`crates/ps-fs/src/lib.rs`、`crates/ps-engine/src/state.rs`） |
| KI-2026-11-09-07 | 语义检索下限高于当前语料相似度分布，语义通道整批被门控（已修复 2026-11-21） | P2 | 已修复：0.60→0.55，BGE 相对门槛 0.85→0.90，BGE 行上限 20 |
| KI-2026-11-13-01 | GUI 协议契约缺少 ReanalyzeObject 驱动，--logic-probe --case all 恒有 2 项失败 | P2 | 已修复（2026-11-13） |
| KI-2026-11-13-02 | `duplicate_relation_filter_hard_cut` 并行全量测试偶发失败 | P3 | 已修复（2026-11-21：根因=IdleGate 90% ingest 地板，测试不再依赖调度 hop，新增 `force_idle_sample` 缝隙） |
| KI-2026-11-13-03 | XLSX 段落丢弃单元格坐标，证据只能到 sheet-N | P3 | 已修复并验证（2026-11-18，标签改为 SheetN!<cell>） |
| KI-2026-11-13-04 | 扫描件 PDF 的 OCR 文本按单字加空格，预览正文无法匹配连续中文查询词 | P3 | 已修复并验证（2026-11-15，见同节「实施记录」） |
| KI-2026-11-13-05 | 文档预览片段定位只认精确词，近似词命中会回退到正文开头 | P3 | 已修复（2026-11-13，见同节「实施记录」） |
| KI-2026-11-14-01 | 高级选项缺少“只在空闲时索引”开关（30%/90%/300 s 契约未落地） | P2 | 已修复（2026-11-14） |
| KI-2026-11-14-02 | 结果右键缺少“多文件操作”二级菜单（删除其他重复 / 删除全部含当前） | P1 | 已修复（2026-11-15，见同节「实施记录」） |
| KI-2026-11-14-03 | 重复列表右键缺少“删除当前文件”，无法只删除所点物理文件 | P1 | 已修复（2026-11-15，见同节「实施记录」） |
| KI-2026-11-14-04 | “另有 X 个文件”点击不能展开全部重复（只 pin 当前组，协议上限 64） | P2 | 已修复（2026-11-15，见同节「实施记录」；引擎组成员上限仍为 64） |
| KI-2026-11-14-05 | 文档预览没有取消请求，选择变化后旧预览仍占后端解析线程 | P1 | 已修复（2026-11-14） |
| KI-2026-11-14-06 | 文档预览没有墙钟超时，超大/畸形文件可长时间占用解析 | P1 | 已修复（2026-11-14） |
| KI-2026-11-14-07 | UNC 根目录的 ReadDirectoryChangesW watcher 在网络中断后不重建，静默退化到 300 s 轮询 | P2 | 已修复（2026-11-18，见同节「实施记录」） |
| KI-2026-11-14-08 | 视频预览只有首帧封面与场景字幕，没有应用内播放/分段抽帧预览 | P3 | 已记录（未修改，延后） |
| KI-2026-11-16-01 | CLI `doc-preview` 无法按路径解析折叠重复组中的非代表副本 | P3 | 已修复（2026-11-16） |
| KI-2026-11-16-02 | 超过 25 MiB 的容器文档正文索引为空，预览只回 NoText，且无“在原程序打开”降级提示 | P2 | 已修复（2026-11-16，wire v34） |
| KI-2026-11-16-03 | DocumentPreview 请求帧不含 index_generation；引擎按请求时刻活索引行逐级核验身份（设计确认，非缺陷） | P3 | 设计确认（2026-11-16） |
| KI-2026-11-16-04 | 文档解析并发闸门 MAX_CONCURRENT_PREVIEW_PARSES = 1 已存在，先前审计遗漏 | P3 | 已实现（提交 60e1bb3） |
| KI-2026-11-16-05 | `Duplicates` 的 object-only 形式被 IPC 校验一律拒绝（doc-preview 复制组回退永久失败） | P2 | 已修复（2026-11-16；不改 IPC wire，复用既有 `root_id = 0` 语义） |
| KI-2026-11-16-06 | 空闲时 `personal-indexd` 持续读盘约 1.1 MB/s、约 1.3% 单核 | P3 | 已验收（2026-11-16，提交 3333d80；18:51 重启后 562 s 空闲实测 CPU 0.003% 单核、读 9.3 KB/s） |
| KI-2026-11-16-07 | queryd 首次查询一次性装载约 +164 MB 且空闲后不回落 | P2 | 已复核（2026-11-18）：非泄漏，CLIP text tower 空闲 TTL 60 s + 5 s tick 后释放，见同节「复核记录」 |
| KI-2026-11-16-08 | 隐藏/关闭启动器后再次唤起仍保留上次查询词与结果列表 | P2 | 已修复（2026-11-16，见同节「实施记录」） |
| KI-2026-11-17-01 | 重复组批量删除在“空 census 回复”上被当作已枚举，命令被静默丢弃 | P1 | 已修复（2026-11-17，提交 37dd9ee） |
| KI-2026-11-17-02 | 批量删除确认框弹出时父窗口被失焦隐藏，确认框成为无主模态 | P2 | 已修复（2026-11-17，提交 3056190） |
| KI-2026-11-17-03 | 重复组两处交互待真实鼠标复验：“另有 X 个文件”点击疑似回到主列表；多文件操作子菜单疑似无动作 | P1 | 已修复并收口（2026-11-18 22:14 无人值守 walk 全绿，见同节「第四轮实施记录」）；真实鼠标为可选抽查 |
| KI-2026-11-18-01 | `reanalyze` 没有只读状态查询，查询动作等同重排 | P3 | 已实现（2026-11-21） |
| KI-2026-11-18-02 | ASR 歌曲切片质量门失败（60s 器乐前奏仅出 4 字符） | P2 | 已澄清并改写为质量基线（2026-11-18，见同节「结论」） |
| KI-2026-11-18-04 | 纯器乐音频按 VAD 逐窗送入仍有 6/15 窗口通过 speech_admission，幻觉文本可入索引 | P2 | **已复核（2026-11-21）：当前门控 `jazz60s` 0/16，现象不复现；剩余边界 `song60s` 1/15、`vocal05` 7/36 均属唱词，保留** |
| KI-2026-11-18-05 | PDF `/ToUnicode` CMap 名称缺少前导 `/` 导致 Identity-H 文本乱码 | P2 | 已修复（2026-11-18） |
| KI-2026-11-18-03 | staged 监控脚本把日志历史记录计入本次采样窗口 | P2 | 已修复（2026-11-18，`errors.csv` 增加 `in_window_count`，见同节「修复记录」） |
| KI-2026-11-18-06 | 超过 25 MiB 的容器文档被前缀截断后仍交给解析器，失败被误分类为 permanent | P2 | **已修复**（2026-11-18，采用方案 A，见同节） |
| KI-2026-11-18-07 | reanalyze 对「重扫成功但正文抽取仍失败」返回 done | P3 | 已修复（2026-11-21） |
| KI-2026-11-20-01 | 视频结果行“另有 N 处匹配”摘要为空（媒体分段正文为 index-only，未存储） | P1 | 已修复（2026-11-20，caption sidecar；加性存储，无需重索引） |
| KI-2026-11-20-02 | 单汉字查询（猫/狗）排序失真：ASR 正文命中压过文件名与语义图像命中 | P1 | 已修复（2026-11-20 收尾；三条根因：证据归因按请求字段收敛、行级 timed 判定、timed 容器缺 segment map 时 caption fail-closed；单测 1249/186、全量 workspace 测试与 clippy 全绿，staging E2E `狗`/`猫` 复核通过） |
| KI-2026-11-20-03 | L1 概念别名行进入可搜索正文，检测误报（hand→`dog 0.82`）直接污染单汉字检索 | P2 | 已修复（2026-11-20，commit `bfed82d`；照片父对象改走 body 探测、预算耗尽 fail-closed；staging 真实索引 `狗`/`猫` 前 12 名均为实义命中） |
| KI-2026-11-20-04 | 单汉字查询 top-K 非单调：候选池按 `top_k × 8` 抓取，K 越小返回条数越少 | P2 | **已修复（2026-11-21，共享 6400 行候选池；见本节实施记录）** |
| KI-2026-11-21-01 | 重复删除确认使用原生 MessageBox，观感不符且 UI 线程开嵌套模态循环 | P3 | 已修复（2026-11-21，WinUI ContentDialog；OMNIREPERE_GUI_DUPSELF_CONFIRM=1 无人值守 shown→close→result 全绿） |
| KI-2026-11-21-02 | 展开卡片中删除失败只写状态行，索引状态刷新会覆盖，失败原因看不到 | P2 | 已修复（2026-11-21，新增 ToastHost overlay：5 秒气泡、红/蓝强调色、不改行高与窗口高度） |
| KI-2026-11-21-03 | `queryd` 持续查询负载下驻留内存抬升到 ~390 MB WS（已观测平台期） | P3 | 已记录（未修改；500 次查询后稳定在 350–352 MB Private，判定有界非泄漏，beta 期不动作） |
| KI-2026-11-21-04 | 未启用（lane 关闭）的模型车道被显示为“未就绪/工件缺失” | P1 | 已修复（2026-11-21，wire minor 38 新增 `ModelLaneStatus.enabled`） |
| KI-2026-11-21-05 | dup plane 发布使用固定 `*.tmp` 名，并发发布时 `rename` 报 `os error 2`，指针翻转被静默丢弃 | P2 | 已修复（2026-11-21，进程唯一 temp 名 + 10 分钟 age-gated 残留回收） |
| KI-2026-11-21-06 | 查询缓存签名不含 duplicate plane revision，折叠结果可能返回陈旧列表 | P2 | 已修复（2026-11-21，签名扩为五元组含 `dup_published`） |
| KI-2026-11-21-07 | 打包布局守卫因 zip 条目反斜杠分隔符而空转，1.9 GB 错误归档未被拦截 | P2 | 已修复（2026-11-21，分隔符归一化 + 体积天花板 + `-SelfCheck` 回归，见本节实施记录） |
| KI-2026-11-21-08 | launcher 子进程死亡后不收敛：索引平面死、查询平面仍在服务 socket，GUI 绿灯但索引不动 | P2 | 已修复（2026-11-21，单一监督循环保留两个 `Child` 句柄，见本节实施记录） |
| KI-2026-11-21-09 | 应用内模型下载未实现：README 曾承诺“设置 → 模型”tab，beta 实际以独立模型包分发 | P2 | 已修复（2026-11-25：应用内下载页与站点/镜像选择见 KI-2026-11-24-01；llama.cpp 推理运行时改为随应用包装配，见 KI-2026-11-25-05；离线模型包继续保留） |
| KI-2026-11-21-10 | VLM caption 回显操作提示词的中段片段（`可辨认的主体与动作：` 等），污染内容索引 | P2 | 已修复（2026-11-21，`sanitize_caption` 边缘片段剥离 + 5 个单测） |
| KI-2026-11-22-01 | `ps stop` 返回成功但三进程未在 40 秒内退出，停止语义不可靠 | P2 | 已修复（2026-12-04，发送 Shutdown 后有界等待 40 s 直至 endpoint 不再接受连接，超时返回非零；3 个单测；零 IPC 线格式变更） |
| KI-2026-11-24-01 | 模型下载页交互不合格（未内置 ModelScope/HF 基础地址与按钮即进度条） | P1 | 已修复（2026-11-25，站点选择 + 镜像站点地址 + 按钮即进度条 + 行内进度/重试；零 IPC 线格式变更，无需重索引；见同节实现记录） |
| KI-2026-11-24-02 | llvm-cov 覆盖率未达 AGENTS.md §5.1 的 100% 发布门 | P1 | 本轮按用户决定不修（发布门度量项，非代码缺陷）；门径已建成可复现；覆盖率 **82.64%**（35,318 / 42,737；7,419 行 / 71 文件未覆盖）仍未达标；`ps-vectors` / `ps-log` / `ps-exec` / `ps-engine-state` / `ps-business` / `ps-ipc` 六个 crate 的**真实**未覆盖行已逐条闭合（`ps-business` 实测 `real=0`；`ps-ipc` 仅余 20 行无法注入的度量债，见本条"第四批"） |
| KI-2026-11-25-01 | `ps-exec` 的 Linux 测试构建无法编译，§5.3 跨平台覆盖率门在该 crate 上无法执行 | P1 | 已修复（2026-11-25，`imp::{niceness, classify_niceness}` 改 `pub(super)` + 测试显式导入） |
| KI-2026-11-25-02 | worker panic 后 pool slot 永不归还，池容量单向缩小直至 heavy 队列再也起不了 worker | P1 | 已修复（2026-11-25，`SlotLease` drop 归还 + 真实 panic 回归测试） |
| KI-2026-11-25-03 | 业务库迁移每一级都把 `user_version` 直接写成最终版本，半迁移 schema 可被静默接受 | P1 | 已修复（2026-11-25，数据驱动有界阶梯 + 逐级 `user_version` + 断链/环/过冲三条拒绝路径） |
| KI-2026-11-25-04 | staging 可装配到未带 sherpa 运行时的 ps-asr 产物，ASR 车道对新用户永久"未编译" | P1 | 已根除（2026-11-25，Build-Staging 用 cargo build-script 记录强制证明 staged 制品含 `with_sherpa`，见同节） |
| KI-2026-11-25-05 | llama.cpp 未随应用包装配、引擎也不解析 `runtime/llama`：新用户下载完全部可下载工件后 VLM 车道仍永久不可用，且诊断把缺运行时误报成缺权重 | P1 | 已修复（2026-11-25，Build-Staging 装配+硬守卫、引擎 `<exe_dir>/runtime/llama` 兜底、诊断拆成"缺运行时/缺权重"两条、MIT NOTICE 随包；零索引与线格式变更，无需重索引，见同节） |
| KI-2026-11-25-06 | 只下载 VLM 权重未下载文本向量时 VLM 车道误报"重型车道未运行（后台服务未启用）"，真实原因是 light plane 缺失 | P2 | 已修复（2026-12-06，`heavy_lane_block_reason` 显式四态：PS_HEAVY gate / 文本向量平面未就绪 / 重型工件缺失 / worker 缺失；`model_lane_status` 与 `vlm_lane_status` 消费该原因；5 分支单测 + 车道投影回归；零 IPC 线格式变更） |
| KI-2026-11-25-07 | 应用内模型下载完成后车道不热生效，且 bge 车道把"本进程从未装载"误报成"BGE工件缺失"（工件实测在位且字节数与 catalog 一致） | P1 | 已修复（2026-12-04，bge 三态诊断：工件缺失 / 工件在但装载失败（真实错误）/ 工件就绪需重启；下载后文案"重启服务后生效"；单测覆盖） |
| KI-2026-11-25-08 | ASR 诊断把"从未尝试打开"编造成 "ASR 打开失败"，真实 bail 原因只进 debug 级日志 | P1 | 已修复（2026-12-04，缓存本进程 open_speech 的真实结果；未尝试不再谎报"ASR 打开失败"，VAD/ASR 打开失败带真实原因；单测覆盖） |
| KI-2026-11-25-09 | 设置页 per-root `files` 进度计数长时间冻结后跳变，并与 `hashes` 两套口径并存互相矛盾 | P1 | 已修复（2026-12-04，ProgressTrack 三态 + 每个 plan 摄入即计数（不等 commit flush），消除冻结后跳变；defer/重试不膨胀；回归测试） |
| KI-2026-11-25-10 | 名字以 `.` 开头的文件/目录无条件跳过，点号目录内真实媒体对搜索永久不可见（实测 1.15 GB） | P2 | 已修复（2026-12-06，POSIX walker `(dot || hidden_attr) && !include_hidden`，与 Windows walker/watcher 语义对齐；`include_hidden=true` 时可索引点号目录） |
| KI-2026-11-25-11 | 单字 CJK 查询延迟约为多字/ASCII 查询 4 倍；"随文档数超线性增长"已在 11:16 复测中反证 | P3 | 已记录（性能观察，未修改 production code） |
| KI-2026-11-25-12 | GUI Private Bytes 在设置页打开期间单调线性增长（+0.185 MB/min，132/132 采样无一回落），违反有界资源原则 | P2 | 已记录（未修改 production code，机理待证） |
| KI-2026-11-25-13 | 预览缓存受 256 MiB 字节预算硬约束且不可配置，大库下早期预览被 LRU 永久逐出 | P3 | 已记录（未修改 production code） |
| KI-2026-11-25-14 | 单边 > 8192 px 的超长竖屏截图被 axis 上限整体拒绝，OCR/CLIP/PicoDet/pHash 全部永久缺失，而其面积与解码内存需求都低于策略允许值 | P2 | 已记录（待产品决策） |
| KI-2026-11-25-15 | 解码策略拒绝的诊断把 axis / 零尺寸 / 面积三种原因统一打印成 "N pixels above policy"，取证时看似自相矛盾 | P4 | 已修复（2026-12-06，`DecodeRefusal` 四成因 + 分因文案；边界/文案单测） |
| KI-2026-11-25-16 | 状态行 hashes=Xc/0r 只统计全文件 BLAKE3，超过 64 MiB 走采样车道的文件（本次 5,516 个 / 14.3%）在状态行完全无归属，「按设计采样」与「哈希静默失败」不可区分 | P4 | 已修复（2026-12-06，`hash_samples`/`hash_failures` + WARN + IPC/CLI/UAT 投影；五分支计数断言） |
| KI-2026-11-25-17 | 视频封面被预览缓存逐出后**永久空白**：查询侧只读、`ensure` 对非图片扩展名返回 `Unsupported`、GUI 对视频扩展名显式跳过兜底解码 —— 图片自愈而视频不自愈（修正 KI-13 的「每次都会现场重建」结论） | P2 | 已修复（双域缓存；历史已驱逐封面待有界回填通道，见下文「修复（2026-11-26）」） |
| KI-2026-11-26-01 | 查询侧 CLIP 文本塔契约断裂：staging `text_tower.onnx` 输出 `last_hidden_state`，代码读取 `text_embeds` → 每次查询 panic 且固定撞 2 s deadline | P0 | 已修复（2026-11-26，提交 `434ad8e`：支持 `last_hidden_state` + 外置 `text_dense`，缺失输出返回 `ClipError::MissingOutput` 不 panic） |
| KI-2026-11-30-01 | analysis-lane 持久化策略优先于 config seed：既有 data 目录上改 config 的 l2=false 不生效 | P2 | 已记录（待产品决策） |
| KI-2026-11-30-02 | queryd 空闲常驻约 512–532 MiB：一次性装载后部分归还、无上行斜率（观察项） | P3 | 已记录（观察） |
| KI-2026-12-01-01 | 视频抽帧注释声称 uniformly-sampled，实际取解码顺序前 8 个关键帧；长 GOP/片头黑场只覆盖开头 | P2 | 已部分修复（2026-12-09：头部 4 帧 + 正中 4 帧双窗口采样，帧数仍 ≤8、无 schema 变更；完整按 PTS 均匀采样仍延后）。旧索引需重索引/重扫视频才生效 |
| KI-2026-12-01-02 | 视频相似判定复用文本 SIMHASH_HAMMING_MAX=6，未按视频标定；无序 best-pair 对黑场/片头易假阳性 | P2 | 已记录（待修） |
| KI-2026-12-02-01 | 干净 Windows 无 VC++ 2015-2022 运行库时，制品 exe（含 llama.dll）无法启动 | P1 | 已修复（2026-12-02，随包分发 MSVC CRT） |

---

## KI-2026-11-01-01 — 设置页"进度 100%"混用文件普查分母与 heavy 深度分析

- 严重性：P1（用户可见状态误导）
- 发现时间：2026-11-01 10:26 CST
- 状态：**已修复（2026-11-05，见本节「实施记录」）**。
- 修复范围说明：本次实施的是**路线 A（收敛口径修正）+ 部分路线 B（暴露 in-flight 与禁用状态）**。
  真正的 S0/S1/S2/S3 独立百分比剥离仍按用户原决定延后，不在本次范围内。
- 独立报告：`documents/audit/reports/OmniRepere_Index_Progress_Semantics_2026-11-01.md`

### 用户复核（2026-11-01 11:23 CST）

用户再次确认：索引尚未结束时，设置页显示"进度 100%"，该进度的口径存在问题；并明确提出可选方向为**剥离各阶段进度**。指令为**现在不要改**，先记录到问题日志与独立报告，将来统一修改。

现场复核读数（索引持续运行，未暂停/未重启/未停止）：

| CST 时刻 | object_docs | content_docs | pending | heavy | content_gen |
|---|---:|---:|---:|---:|---:|
| 11:19:09 | 15,524 | 86,575 | 0 | 4,097 | 5,926 |
| 11:22:41 | 15,524 | 86,739 | 0 | 4,097 | 5,947 |
| 11:23:17 | 15,524 | 86,823 | 0 | 4,097 | 5,957 |

`content_docs` 在 248 秒内 +248（≈60 docs/min），`doctor` 仍报 `doctor warn heavy-pending`，`scan files=15522 expected=15658 skipped=136` 恒定。

结论：现象持续可复现，"进度 100%"与"重型任务 4,097"在同一状态行并存，不是历史偶发。

### 现象

设置页扫描位置标签页下方显示"进度 100%"，但索引实际上仍在运行：

| 字段 | 10:26:24 CST | 10:39:19 CST | 变化 |
|---|---:|---:|---|
| object_docs | 15,524 | 15,524 | 恒定（light 普查已完成） |
| content_docs | 83,880 | 84,423 | +543（仍在增长） |
| pending_changes | 0 | 0 | 无待处理变更事件 |
| heavy_pending | 4,097 | 4,097 | 饱和哨兵 |
| files / expected / skipped | 15,522 / 15,658 / 136 | 同左 | 恒定 |

同时 `doctor` 输出 `doctor warn heavy-pending`，`indexd.log` 持续输出 `lane.vlm` / `lane.photo_pipeline` / `lane.picodet` / `heavy.video` 时序。

### 根因

1. UI 百分比的分母是**文件普查数量**，不是工作总量：
   `completed = indexedFiles + skippedFiles`，`expectedFiles` 来自完整扫描的 `files_visited + files_skipped`。
   实测 15,522 + 136 = 15,658 = expected 15,658 → 比例恰好 1.0 → 显示 100%。
2. heavy（图片/视频深度分析）是独立的持久化队列，其进度完全不参与该百分比。
3. UI 只在 `heavyPending == 0 && pendingChanges == 0 && completed >= expectedFiles` 时才追加"已完成"；因此当前不会显示"已完成"，但仍显示"进度 100%"且并列"重型任务 4,097"。

### 影响

- 用户把 100% 读成"索引已结束"，从而误判可以开始正式使用或做性能对比。
- 无法分辨瓶颈在普查、light 文档、还是 heavy 阶段。
- 没有阶段 ETA，无法判断 20 分钟还是 20 小时。

### 修复方向（延后统一实施）

- **路线 A（口径修正，最小改动）**：保留单一百分比，把 heavy 工作量并入分子/分母，未收敛时封顶 99%。
- **路线 B（阶段剥离，用户倾向）**：拆分 S0 普查 / S1 light 文档 / S2 heavy fan-out / S3 收敛，各自独立百分比。
- 路线 B 的前置依赖：必须先修 KI-2026-11-01-02（`heavy=4097` 截断），否则 S2 无法计算百分比。
- 100% 只在所有阶段真正收敛后显示；"已完成"与"100%"语义必须一致。
- 显示 heavy 已完成量、剩余量、当前速率与估算 ETA（标注为估算）。
- 修复时必须同步更新已固化的测试断言（当前测试把"100% + 重型任务 2"当作正确行为）。

### 实测补充（2026-11-02 01:00 CST，只读，口径证据）

- doctor 实测：`index paused=false object_docs=15524 content_docs=131676 pending=0 heavy=4097`，
  `generations object=10878 content=10864`，`files=15522 expected=15658 skipped=136`，`#6 ↻no`，仍 `warn heavy-pending`。
- 我方采样器 `_tmp/scripts/heavy_counter.ps1` 统计的是日志行 `phase="heavy.photo"` / `phase="heavy.video"` 的**出现次数**，
  即 heavy 阶段**任务执行次数**；同一视频的每个关键帧都会各计一次（KI-2026-11-01-06）。
  实测 `photo_total` 已达 **2,200**，超过普查得到的 distinct 照片数 **2,095**；`video_total=1,276` 也超过 **1,242**。
  ⇒ 该计数**不是去重文件数**，不能用于求「剩余文件数」。
- 因此当前三方都拿不到可信的「剩余待分析文件数」：
  UI 百分比分母是普查文件数（本 KI）；doctor 只有饱和哨兵 `heavy=4097`（KI-2026-11-01-02）；
  采样器只有执行次数（本补充）。**任何基于这三者的 ETA 推导都不成立**，此前报告中的
  「剩余 ≈11,061 项 / ETA ≈34 h」已在报告 §17.21 正式作废。
- 修复建议追加：`IndexStatus` 必须同时暴露 **heavy 分类总数、去重后已完成数、去重后剩余数**，
  以及每个阶段（S0/S1/S2/S3）的独立计数；否则即使修好百分比显示，也无法验证收敛与估算 ETA。

### 实施记录（2026-11-05）

**协议层（v23，向后兼容）**

- `IndexStatus` 尾部追加三个字段：`heavy_pending_saturated`（backlog 是否为下界）、
  `heavy_in_flight`（当前在飞任务数）、`heavy_enabled`（heavy lane 是否启用）。
- postcard 非自描述，因此只能追加；GUI 解码器在 `reader.AtEnd()` 时提前返回，旧 daemon 的三字段缺失
  不影响其余状态读取。

**GUI 收敛口径（`apps/ps-gui-native/insights/ServiceStatusLine.h`）**

- `ServiceProgressLine` 增加 `heavyInFlight`、`heavyPendingSaturated`、`heavyEnabled` 三个入参。
- `converged = completed >= expectedFiles && pendingChanges == 0 && heavyPending == 0
  && heavyInFlight == 0 && !heavyPendingSaturated`。
- 未收敛且 `percent >= 100` 时百分比**封顶 99**，杜绝"100% 但仍在跑"。
- backlog 显示 `重型任务 N`；饱和时显示 `重型任务 ≥N`（下界语义）。
- `heavyInFlight > 0` 追加 `进行中 N`；`heavyEnabled == false` 追加 `（未启用）`；
  只有全部收敛才显示 `已完成`。
- 百分比分母仍是文件普查口径，本次只保证"100% 不再与未收敛并存"，并未改成 heavy 工作量分母。

**测试**

- `LogicProbe` 新增 5 个用例：`no_census_shows_backlog`、`in_flight_blocks_complete`、
  `saturated_backlog_is_lower_bound`、`heavy_disabled_with_backlog`、
  `heavy_disabled_and_idle_is_complete`。
- 全量 probe：`LOGICPROBE_RESULT case=all passed=3804 failed=0`。

### 实施记录（2026-11-09，视觉分离）

**再次上报**：用户复看设置页仍认为“轻重任务的百分比进展没有分开”。UIA 复核显示两条 lane 在数据层一直是独立的：轻任务 `100%`（`140,430 / 140,566`，跳过 136），重任务 `38%`（`7,663 / 19,863`，未完成 12,200，进行中 16），`LightProgressBar.value=100`、`HeavyProgressBar.value=38`。真正的混淆来自**视觉**：两条 4px 进度条同为默认蓝色、紧贴排列、没有 lane 标题，第二条因此被读成第一条的续段。

**GUI 版式（`apps/ps-gui-native/SettingsWindow.xaml`，提交 `76f6244`）**

- 轻任务 lane：新增标题 `轻任务（文件索引）`；进度条 4px→6px，品牌蓝 `#FF0F6CBD`。
- 重任务 lane：新增标题 `重任务（深度分析）` 与 1px 分隔线；进度条 4px→6px，琥珀 `#FFC77D0C`；文案 `SemiBold`。
- 右侧服务按钮列由垂直居中改为顶部对齐，避免被读成“第二行属于按钮”。
- 标题是静态 XAML 文本；`RenderServiceState` 与 `ServiceStatusLine.h` 的百分比算法未改动，无新增绑定。

**验证**

- `OmniRepere.exe --logic-probe --case statusline`：`LOGICPROBE_RESULT case=statusline passed=1316 failed=0`。
- `tools/gui-verify/Unit.ps1`：`ROW_RECONCILE passed=18181 capacity=1697 seed=1380931411`。
- staging 实例 UIA：`IndexLaneCaption=轻任务（文件索引）`、`HeavyLaneCaption=重任务（深度分析）`，两条 ProgressBar 位置独立（y=704 / y=769），截图 `_tmp/settings_lanes.png`。

**遗留待办（未修）**

- `ServiceDot`（`Ellipse`）不出现在 UIA 树中：读屏软件无法读取“已连接/未连接”，属可访问性缺口，需要改带 `AutomationProperties.Name` 的图元或补 `AutomationPeer`。

### 代码参考

- `apps/ps-gui-native/insights/ServiceStatusLine.h:39-51`（ProgressPercent）
- `apps/ps-gui-native/insights/ServiceStatusLine.h:58-115`（ServiceProgressLine，含"已完成"判定）
- `apps/ps-gui-native/SettingsWindow.cpp:564-592`（读取 IndexStatus 并按 root 去重汇总）
- `apps/ps-gui-native/SettingsWindow.cpp:2371-2419`（RenderServiceState 渲染）
- `apps/ps-gui-native/tests/LogicProbe.cpp:443-483`（已固化断言，含 481-483 的"100% + 重型任务 2"）
- `crates/ps-engine/src/indexer.rs:1201-1234`、`:1376-1377`、`:1495-1511`（expected/skipped 口径）
- `crates/ps-ipc/src/messages.rs`（RootStatus / IndexStatus 字段）

---

## KI-2026-11-01-02 — heavy backlog 深度被截断为 4097，真实剩余量不可观测

- 严重性：P1（无法给出可信 ETA，也无法判断收敛）
- 发现时间：2026-11-01 10:26 CST
- 状态：**已修复（2026-11-05，见本节「实施记录」）**

### 现象

`ps index-status` 与 `doctor` 长期输出 `heavy=4097`，不随处理进展下降。

### 根因

- `HEAVY_QUEUE_CAP = 4096`（`crates/ps-engine/src/lib.rs:47`）。
- `durable_heavy_pending()` 以 `max_items = HEAVY_QUEUE_CAP + 1` 调 `scan_range`（`lib.rs:10555-10576`），函数返回的 `count` 最多只能等于扫描上限，因此 4097 的含义是"**真实剩余 >= 4096，深度未知**"，不是精确计数。
- `refill_heavy_backlog()` 只在 `queue.is_empty() && in_flight_len() == 0` 时补货（`lib.rs:10586-10595`），所以 4096 是装载窗口而非总量。

### 影响

- 无法区分"剩 4,096 个"与"剩 40,000 个"。
- ETA 只能靠 docs 增速间接推算（误差 ±25%）。
- 用户看到恒定 4,097 会误以为队列卡住不动。

### 修复方向

- 维护独立的单调计数器（入队 +1，完成 -1，崩溃后按 durable 行重算一次），或对 backlog 分页累计（bounded pages）。
- 暴露 `heavy_total`、`heavy_done`、`heavy_remaining`、`last_activity_at`。
- 明确 in-flight 是否计入 remaining，并在文档中写死口径。

### 代码参考

- `crates/ps-engine/src/lib.rs:47`、`:10551-10595`、`:2861`、`:3413`
- `crates/ps-engine/src/service.rs`（refill 调用点）

### 实测补充（2026-11-01 18:45 CST，只读）

- heavy 的 object_id 处理顺序是**严格升序**（最近 60 分钟 363 个相邻 delta，363 正 / 0 负 / 0 零），
  不是随机置换；游标 `5,392,866,322,837,227,728`，占 u64 空间 29.23%。
- 用 id 密度反推 heavy 总项数：60 min → 16,835；180 min → 15,468；340 min → 15,234，
  → **H ≈ 15.2k，与 `files=15,522` 基本一致**（本 root 几乎全部文件都进 heavy）。
- 因此真实剩余 ≈ **10,790 项**；按 6.1 项/min ≈ 1,770 min ≈ **29.5 h，全量完成约 2026-11-03 00:00 CST**。
  与 KI-2026-11-01-01（进度 100% 口径）叠加后，用户会看到"100% 但还要跑一天多"。
- 该估算只对"已进入 heavy 队列的 root"成立；多 root 时需按 root 分别计时。

### 实施记录（2026-11-05）

**队列窗口与状态普查分离**

- `HEAVY_QUEUE_CAP = 4096` 仍然只表示内存队列窗口，不再作为状态查询的截断上限。
- 新增 `HEAVY_STATUS_PAGE = 1024`、`HEAVY_STATUS_MAX_PAGES = 256`，单次状态普查最多
  262,144 行，超预算时用 1 行 probe 判定是否还有剩余。
- `count_heavy_pending_paged(state, page, max_pages)`：
  - 分页 cursor 为 `last_key + 0x00`，安全跳过当前 exact key（key 后缀不会出现空字节）；
  - 损坏行不计入 count，但游标继续推进，不会 stall；
  - `page_size == 0 || max_pages == 0` 退化为单行 probe；
  - 预算耗尽后仍有剩余 → `saturated = true`。

**状态读取路径**

- `durable_heavy_pending()` 增加 2 秒单槽缓存 `HeavyPendingSnapshot { at, count, saturated }`，
  锁只包住快照读写，IO 不在锁内执行。
- `index_status()` 顺序调整为**先普查 backlog，再取 `indexers` 锁**，避免锁序反转。
- `IndexStatus.heavy_pending_saturated` 语义写死：
  - `false`：`heavy_pending` 是精确计数；
  - `true`：`heavy_pending` 是下界（≥ 262,144）。
- 同时新增 `heavy_in_flight`（live queue 在飞数）与 `heavy_enabled`（lane 是否启用）；
  ingest 侧取 `heavy_available`，query mirror 恒为 `true`。

**性能与残留**

- 状态查询上限 262,144 行 / 2 秒；缓存保证高频 GUI/doctor 轮询不会重复全量扫描。
- 尚未实现独立单调计数器，`heavy_total` / `heavy_done` / `last_activity_at` 仍缺失，
  属于路线 B 的后续工作；当前 `heavy_pending` 已可精确判定收敛，但无法直接给出 ETA。

**测试**

- `crates/ps-engine/src/heavy/tests.rs` 与 `lib.rs` 单元测试覆盖分页、饱和、缓存与损坏行。
- 后端回归：`ps-engine` 712 passed；`ps-ipc` 全套通过；`ps-queryd` 19 passed。

---

## KI-2026-11-01-03 — 大写扩展名导致 heavy 误路由为 PhotoAnalyze

- 严重性：P1（性能与正确性：视频被当作图片重扫，包含冗余 ASR upsert）
- 发现时间：2026-11-01（来源：`_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` §11.1）
- 状态：**已修复（2026-11-05，见本节「实施记录」）**

### 现象与根因

durable 队列重载时使用 `path.extension()` 未做 `to_ascii_lowercase()`（`crates/ps-engine/src/lib.rs:3438-3441`），`.MP4` / `.AVI` 被判定为 `PhotoAnalyze`，走 `force_rescan` 而不是 `video_heavy_rescan`。

### 影响

实测 `heavy.photo` 平均 24.13 s vs `heavy.video` 16.93 s；该 root 下有 341 个大写扩展名视频文件。

### 修复方向

统一使用 `indexer.rs:4920-4930` 的 `path_extension`（已小写化）口径。

### 实施记录（2026-11-05）

**根因复核**：唯一的生产侧漏点确实是 durable backlog 重载
`Engine::load_heavy_pending_with_cap`（`crates/ps-engine/src/lib.rs`）。它直接使用
`path.extension()` 并把原始大小写传给 `ps_media::video::is_video_ext`，而该函数是
小写精确匹配表，因此 `.MP4` / `.AVI` / `.MKV` 一律落到 `PhotoAnalyze` 分支，
进而 `force_rescan(&job.path)` 把整部视频当作图片重跑（OCR/L1/CLIP/VLM，含冗余 ASR upsert）。

其余生产侧调用点（`indexer.rs` 的 15 处媒体 gate、`preview.rs`、
`extension_filters`）均已走 ASCII 小写归一化，复核未发现第二个漏点。

**修改**：

- `indexer.rs::path_extension` 提升为 `pub(crate)`，作为扩展名归一化的唯一入口；
- `lib.rs::load_heavy_pending_with_cap` 改为调用 `crate::indexer::path_extension(&path)`；
- 归一化只影响 **kind 判定**，durable 行中的 `path` 原样保留，
  因此 Linux/macOS 大小写敏感卷上 `a.mp4` 与 `a.MP4` 仍是两个不同对象（身份不合并）。

**大小写与平台语义**：

| 平台 | 文件系统语义 | 分类行为 | 身份行为 |
|---|---|---|---|
| Windows | NTFS 默认不敏感、保留大小写 | `.JPG`/`.jpg` 均按图片，`.MP4` 均按视频 | 路径原始字节保留 |
| Linux | ext4 默认敏感 | 同上（分类不敏感） | `a.mp4` 与 `a.MP4` 是两条独立记录 |
| macOS | APFS 默认不敏感，可建敏感卷 | 同上 | 路径原始字节保留 |

归一化使用 `to_ascii_lowercase`（仅 ASCII），不做 Unicode 折叠：避免土耳其无点 i 等
区域差异，也避免把文件系统从未存过的扩展名“发明”出来。非 UTF-8 扩展名
（Unix）经 `to_string_lossy` 得到 U+FFFD，不 panic，仅影响分类。

**测试证据**：

- `indexer::tests::path_extension_lowercases_ascii_only`
  （`DSC00916.JPG`→`jpg`、`clip.Mp4`→`mp4`、`archive.MKV`→`mkv`、空/尾点、
  Unicode 保持原样）。
- `indexer::tests::path_extension_never_panics_on_non_utf8_bytes`（仅 Unix 编译）。
- `tests::heavy_backlog_recovery_normalizes_uppercase_extensions`
  （`CLIP.MP4`/`footage.MKV`/`clip.MoV` → VideoAnalyze；`DSC00916.JPG`/`scan.JpG`/
  `notes.TXT`/`no_extension` → PhotoAnalyze；并断言路径大小写原样保留）。
- 全量：`cargo test -p ps-engine` → 714 passed；`cargo clippy -p ps-engine --all-targets -- -D warnings` 通过；
  `cargo fmt --all -- --check` 通过。

**遗留/延后**：

- `ps-media` 的三个 gate 仍按契约只接受小写；本轮不改成大小写不敏感，以免掩盖
  未来调用方的归一化遗漏。若后续出现同类漏点，应继续修调用方而非放宽 gate。
- 修复前已入队的历史重复工作不会被回溯取消；下次重载时 durable 行会按正确 kind 路由。

---

## KI-2026-11-01-04 — PhotoAnalyze 且 plane == None 时 durable 行永不结束

- 严重性：P1（对象无限重入队，可能贡献 4097 饱和）
- 发现时间：2026-11-01（来源：`_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` §11.2）
- 状态：**已复核并修复（2026-11-05）**

### 现象与根因（2026-11-05 复核）

`apply_heavy_job` 的 `PhotoAnalyze` 分支在 `plane == None` 时提前 `return`，没有进入 `finish_heavy_job`。
worker 已经把该作业从内存队列 `pop` 出来并释放 in-flight 标记，但 durable `b'h'` 行仍然存在；
服务 tick 的 `refill_heavy_backlog` 在队列空且 in-flight 为 0 时会把同一行重新装入队列，
于是形成“取出 → 静默返回 → 下个 tick 重新装入”的循环，durable 行永远不会结束。

复核同时确认：生产路径中 `run_heavy_worker` 只有在 `HeavySessions::ensure_open()` 返回 `true` 后才读取
`plane()`，而 `HeavyPlaneHolder::ensure_open()` 返回 `true` 的所有分支都保证 `self.plane` 为 `Some`，
因此该提前返回在当前生产实现中**不可达**，属于防御性缺陷；但任何未来的 sessions 实现或测试替身都可能触发。

### 修复方向

提前 return 路径已改为调用 `finish_heavy_job(job, Err(...))`，使 durable 行进入统一的有界失败收尾：
前 `HEAVY_FAILURE_LIMIT - 1` 次保留待重试，达到上限后原子清除 pending，且**不**写 `b'D'` 完成标记。
新增回归测试 `photo_heavy_job_without_plane_reaches_the_bounded_failure_tail`，验证不残留 pending、不伪造完成标记。

---

## KI-2026-11-01-05 — 超过 64 MiB 的媒体文件不参与精确内容去重，且用户侧完全静默

- 严重性：P1（用户可见功能缺失 + 状态误导：系统"没有重复"的结论是错的）
- 发现时间：2026-11-01 11:52 CST
- 状态：**已修复并验证（2026-11-09）**。超过 64 MiB 的文件走**两层**判定：
  a 层（廉价筛选）比较文件名文本、文本 SimHash 与字节大小——大小不同立即
  否决，同名/同 SimHash **只是筛选信号，永不单独构成"同一文件"**；
  b 层（内容证明）比较**头部 64 KiB + 尾部 64 KiB** 的 **XXH3-128** 采样
  （`identity::sample_hash_into`，`SAMPLE_VERSION = 2`），大小 + 采样版本
  + digest 三者全等才判定同一内容。采样 token 作为 ContentIdentity 组键
  参与 `fold_content_hits` 折叠；重 upsert 仅在 dev/ino/路径/size/mtime
  全同时且**采样版本为 v2**才复用已存采样，旧 v1 记录会懒重算一次。
- 验证（2026-11-09）：staging 实例执行
  `ps duplicates 6 17944049434431001015 20` 返回 `duplicates n=1`，
  另一份 `obj=6198122715306033229`（Korea 子目录）被折叠；215.15 MiB 的
  真实文件由此进入精确去重，不再被静默跳过。

- 补充（2026-11-08）：旧索引**不需要重索引**。新增持久化游标
  `b'S' + u64_be(root_id)`（`identity::sample_backfill_key`，位于
  `IdentityRecord` 键空间之外）与后台 lane `run_sample_backfill_lane` 逐行补齐
  历史记录的头/尾采样；`IdentityRecord` 只增加一个**可选** tail tag 7，旧 v1 行
  仍按原格式解码。`CODEC_VERSION` 保持 `"2"`，tantivy schema 无字段增删。
- 独立报告：`documents/audit/reports/OmniRepere_Media_Dedup_Coverage_2026-11-01.md`

### 现象

用户报告以下两个路径的同名视频没有被归并为一条，询问是"没扫描完"还是"没扫描到重复"：

- A：`Z:\Library\电影\Other\zhcn\Korea\13 伪娘 小哥哥好厉害 啪啪啪攻速好快 操的小骚逼好舒服 仙女棒被操射了\13 伪娘 小哥哥好厉害 啪啪啪攻速好快 操的小骚逼好舒服 仙女棒被操射了.mp4`
- B：`Z:\Library\电影\Other\zhcn\13 伪娘 小哥哥好厉害 啪啪啪攻速好快 操的小骚逼好舒服 仙女棒被操射了\13 伪娘 小哥哥好厉害 啪啪啪攻速好快 操的小骚逼好舒服 仙女棒被操射了.mp4`

结论：**两个文件都已扫描完成并入库**（均可搜索、各有独立结果行），不是漏扫。未归并的原因是当前精确去重只对 **≤ 64 MiB** 的文件计算 BLAKE3，这两个文件 **225,610,042 B（215.15 MiB）**按设计跳过哈希，系统因此"不知道"它们内容相同，并且对此**没有任何提示**。

### 现场证据（2026-11-01 11:52–11:58 CST，全部只读）

磁盘事实：

| 项 | A（`...\Korea\...`） | B（`...\zhcn\...`） |
|---|---|---|
| 大小 | 225,610,042 B | 225,610,042 B |
| mtime（UTC） | 2023-08-18 19:03:50 | 2023-08-18 19:03:50 |
| NTFS File ID | `0xc4950ac26ec1b67c` | `0x0000000019660eba` |
| 首 1 MiB SHA-256 | `CD92094ED9A8CBDF1E97BE58B5BA0A76D4B60E85E78E2DA614074917CA40E51B` | 同左 |
| 尾 1 MiB SHA-256 | `1C20B2F1C922D768A77745FA806E4F030AC44A706B9416CF8A937BA6119A3787` | 同左 |

File ID 不同 → 两个真实物理文件，不是同一文件的硬链接（硬链接共享 File ID）。

索引侧事实（`cd _tmp\staging\OmniRepere\Release; .\ps.exe config.toml <cmd>`）：

| 命令 | A `0x560427c54018804d` | B `0xf90611e3934f11b7` |
|---|---|---|
| `duplicates 6 <id>` | `no confirmed duplicates` | `no confirmed duplicates` |
| `video-similar 6 <id>` | 无 | n=3，全部是 `91先生\…` 下无关视频，不含 A |
| `search "仙女棒被操射了"` | 独立一行，无 `duplicates=` | 独立一行，无 `duplicates=` |

对照组（证明去重机制本身在工作）：同一搜索结果里，60 MiB 的 `guochan2048.com-CD小乔 (19).mp4` 带有
`duplicates=1 group=bdf06d2ca3cba333b4ae1da610181fb690ffe7918c69731a583449444ad83199 also=…`，
即 **≤ 64 MiB 的精确去重正常**。

### 根因

判定链路（`hash` 为 `None` 时整条链路静默短路）：

1. `crates/ps-engine/src/identity.rs:44` `HASH_CAP_MAX = 2 GiB`；`:45` `HASH_CAP_DEFAULT = 64 * 1024 * 1024`（64 MiB）。
2. `crates/ps-engine/src/identity.rs:858-860` `should_hash(size, cap) = cap > 0 && size > 0 && size <= cap`。
   225,610,042 > 67,108,864 ⇒ `false`。
3. `crates/ps-engine/src/indexer.rs:2338` 取 `hash_cap_clamped(config.hash_max_file_bytes)`；
   `:2343` 记录初始化为 `hash: None`；`:2358` 只有 `should_hash` 为真才进入哈希分支。
   因此 >64 MiB 的对象 `IdentityRecord.hash` 永远为 `None`。
4. `crates/ps-engine/src/identity.rs:1069-1076` `duplicates_of` 在 `hash` 为 `None` 时直接 `return Ok(Vec::new())`
   ⇒ `duplicates=0`，且不进入 content group ⇒ 搜索结果行不会被 `fold_content_hits`
   （`crates/ps-engine/src/lib.rs:7923`）折叠。
5. 配置无法覆盖：`crates/ps-config/src/lib.rs:104-147` 的 `IndexConfig` **没有** `hash_max_file_bytes` 字段；
   `apps/ps-indexd/src/main.rs:74-83` 直接 `IndexerConfig { ..IndexerConfig::default() }`；
   `_tmp/staging/OmniRepere/Release/config.toml` 的 `[index]` 段也没有该项。
   ⇒ 用户无法通过配置提高 cap，也没有任何 UI/CLI 提示"该文件未参与精确去重"。

`identity.rs` 模块注释自身写明了该策略："oversized and zero-byte files skip hashing … oversized files keep size+mtime identity until batch 2C/2E attach cheaper media features"。

### 二次复核（2026-11-01 14:24 CST，heavy 进行中，只读）

14:24:40 `index-status`：`paused=false object_docs=15524 content_docs=96193 pending=0 heavy=4097`，
`generations object=6996 content=6982`，root `#6`：`files=15522 expected=15658 skipped=136 denied=0 hashes=16216c/0r`。
`pending=0` 说明普查与哈希阶段都已跑完；`heavy=4097` 仍是截断哨兵（见 KI-2026-11-01-02）。

| 复核项 | 结果 |
|---|---|
| head / tail 各 4 MiB SHA-256（A 与 B） | 完全一致 |
| `search "小哥哥好厉害 仙女棒"` | `generation=6997 n=2`，两行独立，无 `duplicates=`、无 `group=` |
| `duplicates 6 6198122715306033229` / `duplicates 6 17944049434431001015` | 均 `no confirmed duplicates` |
| dup plane `current.json` | `revision=30 groups=1374 metas=3013 bytes=825734 truncated=false` |
| dup plane 二进制按 LE u64 直查两个 object_id | 均未出现 |
| 两个 object_id 在 `indexd.log` / `indexd.log.1` / 保全历史中 | 均出现 0 次（A 尚未进入 heavy） |

补充结论：heavy 是否跑完与"归并"无关。折叠只走 dup plane 指针（identity 哈希）；
pHash / `video-similar` 是另一条"相似"通道，不会产生 `group=`。
完整数据见 `_tmp/e2e-measure/E2E-SUMMARY-2026-11-01.md` §30。

### 三次复核（2026-11-01 16:44 CST，heavy 仍在运行，只读）

16:43:57 `index-status`：`paused=false object_docs=15524 content_docs=104225 pending=0 heavy=4097`，
`hashes=16753c/0r`。模型 `models` 报 6/6 READY（bge/ocr/picodet/clip/vlm/asr），`lanes` 报
`l2=on clip=on frames=on asr_seconds=600 concepts=on`。

| 复核项 | A `6198122715306033229` | B `17944049434431001015` |
|---|---|---|
| `duplicates 6 <id> 6` | `no confirmed duplicates` | `no confirmed duplicates` |
| `video-similar 6 <id> 6` | `no confirmed video-similar` | `n=6`（11:52 时为 n=3，之后仍在增长），仍不含 A |

关键帧抽取能力实测（同一组 ffmpeg 参数，复现 `crates/ps-media/src/frames.rs:109-140`）：
对 A 直接执行 `ffmpeg -v error -skip_frame nokey -i <A> -map 0:v:0 -vf scale=w=512:h=-2 -frames:v 8 -c:v mjpeg -q:v 4 -f image2pipe -`，
**rc=0，耗时 2.28 s，输出 208,456 B（8 帧）**，远低于 `FRAMES_WALL = 20 s`（`frames.rs:27`）。

结论（区分两个问题）：

1. **精确归并永远不会发生**——A、B 均为 225,610,042 B > 64 MiB，`should_hash` 返回 `false`，
   `hash: None` ⇒ `duplicates_of` 直接返回空。这与 heavy 进度无关，是 KI-2026-11-01-05 的根因。
2. **"相似视频"通道此刻也对不上**——B 的 pHash 已在平面内（`video-similar n=6`），A 尚未进入
   heavy.video（两个 object_id 在 `indexd.log` / `indexd.log.1` 均 0 次命中；ffmpeg 复现证明不是解码失败，
   而是队列还没轮到）。所以 A 侧 `no confirmed video-similar` 是"还没算"，不是"算过了判定不相似"。

`index-status` 无法给出 A 在队列中的位置，因为 `heavy=4097` 是饱和哨兵（KI-2026-11-01-02），
且没有按 object_id 查询 heavy 状态的接口（KI-2026-11-01-08）。

### 覆盖影响面实测（2026-11-01 16:47 CST）

对根 `Z:\Library\电影\Other\zhcn` 全量枚举视频扩展名（mp4/mkv/avi/wmv/mov/flv/ts/m4v/rmvb/webm）：

| 指标 | 数值 |
|---|---:|
| 视频文件总数 | 5,908 |
| 大于 64 MiB（永不参与精确去重） | 3,605（61.0%） |
| 大于 64 MiB 的总字节 | 1.45 TB |
| 小于等于 64 MiB（正常去重） | 2,303，合计 45.34 GB |

即精确去重对**多数视频字节**不可见；只有 39% 的视频（按数量）能进入 BLAKE3 链路。

### 与架构设计的偏离

`documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md` 第 2797 行 §32.2 规定：

```
候选生成：same size + partial blocks
候选确认：BLAKE3 full hash
禁止首次扫描就给 10TB 全盘做 full hash
```

即架构本意是"先用 size + 局部块生成候选，只对候选做全量哈希"。当前实现缺少 partial-block 候选层，退化为"≤cap 全量哈希 / >cap 完全不哈希"，这正是本条缺陷的直接来源。

### 影响面（2026-11-01 11:57 CST，独立复测 `Z:\Library\电影\Other\zhcn`，15,750 文件）

| 大小区间 | 文件数 | 字节 | GiB | 参与精确去重 |
|---|---:|---:|---:|---|
| ≤ 64 MiB | 12,136 | 56,634,119,022 | 52.7 | 是 |
| 64–128 MiB | 784 | 76,850,696,262 | 71.6 | 否 |
| 128–256 MiB | 954 | 182,385,049,957 | 169.9 | 否 |
| 256–512 MiB | 942 | 366,760,501,040 | 341.6 | 否 |
| 512 MiB–2 GiB | 892 | 839,506,493,874 | 781.9 | 否 |
| > 2 GiB | 42 | 131,559,124,757 | 122.5 | 否（超过 `HASH_CAP_MAX`，即使提高配置也无法覆盖） |
| **合计** | **15,750** | **1,653,695,984,912** | **1,540.1** | |

**>64 MiB：3,614 个文件（22.9%）、1,487.4 GiB（96.6% 的字节）不参与精确去重。**
这不是这两个文件的个例，而是该媒体库绝大多数视频的普遍状态。

### 成本测算（提高 cap 的代价）

对同一文件在 Z: 顺序读 64 MiB 实测：**1.989 s，32.2 MiB/s**。
换算：单个 225,610,042 B 文件全量哈希约 **6.7 s**；3,614 个 >64 MiB 文件全量哈希 ≈ 1,487.4 GiB ÷ 32.2 MiB/s ≈ **13 小时**（纯 I/O 下限，未计 CPU 与并行争用）。
Z: 是慢速/网络型卷，不能按本地 NVMe 的带宽估算。

### 修复方向

| 方案 | 做法 | 成本 | 误判风险 | 复杂度 | 是否贴合架构 |
|---|---|---|---|---|---|
| A | 提高 `HASH_CAP_DEFAULT` 并把 `hash_max_file_bytes` 暴露到 `IndexConfig`/`config.toml` | 首次扫描 +数小时 I/O（见上） | 无 | 低 | 否（违背 §32.2"禁止全盘 full hash"） |
| B | 按 §32.2 实现 head/tail partial-block 预哈希生成候选，仅对候选做 BLAKE3 全量哈希 | 每文件仅读固定块（如 2×1 MiB），候选确认才全量读 | 无（候选确认仍全量哈希） | 中 | 是（架构原设计） |
| C | 对 size+mtime 相同但未确认哈希的对象，在 UI 标注"疑似重复（未确认）" | 极低 | 标注为"疑似"，不是断言 | 低 | — |

建议：**B 为正式修复路线，C 为必须同期落地的止血项**（杜绝静默），A 仅作为可选的手动暴力开关（并且 >2 GiB 对象需要同时提高 `HASH_CAP_MAX`）。

### 验收要点

- 同字节的 225 MiB 文件必须归并为一条（`duplicates >= 1`，搜索结果带 `group=`）。
- 不同内容但 size 与 mtime 相同的文件**不得**被判为确认重复。
- UI 必须区分"确认重复"与"疑似重复（未确认）"，任何未参与精确去重的对象都不能静默显示为"无重复"。
- 提高 cap 时必须验证：partial-block 候选的读取量、峰值 I/O、以及在慢速卷（Z:）上的整体耗时回归。
- 覆盖 `cap = 0`、`size = 0`、`size = cap`、`size = cap + 1`、`size > HASH_CAP_MAX` 的边界测试。

### 代码参考

- `crates/ps-engine/src/identity.rs:44-45`、`:852-860`、`:1059-1076`
- `crates/ps-engine/src/indexer.rs:359`、`:460`、`:697`、`:2338`、`:2343`、`:2358`
- `crates/ps-engine/src/lib.rs:7923`（`fold_content_hits`）
- `crates/ps-config/src/lib.rs:104-147`（`IndexConfig`，缺 `hash_max_file_bytes`）
- `apps/ps-indexd/src/main.rs:74-83`（`..IndexerConfig::default()`）
- 架构：`documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md:2797`（§32.2）

### 待复核观察（不作为本条结论）

`_tmp\staging\OmniRepere\Release\data\logs\indexd.log` 中同一 `object_id=2307846058354917119` 共出现 26 行，
其中 03:40:47–03:40:59 UTC（11:40 CST）约 10 秒内连续 6 次 `lane.vlm`（2.01–2.38 s）+ 6 次 `lane.photo_pipeline` + 6 次 `lane.picodet`。

**2026-11-01 12:35 CST 更正**：该现象**不是**重试循环，也**不是** KI-2026-11-01-04 的 plane 泄漏。实测该对象 `heavy.video` 只运行 1 次，
连续多轮 `lane.vlm` 对应的是**视频的多个关键帧**（每帧一次 picodet + VLM caption）。详见 KI-2026-11-01-06。

另：`index-status` 显示 `hashes=15,672c/0r` 而 `files=15,522`，`hash_computes` 大于文件数（会话累计，含重扫），口径需在进度报告中说明，暂不断言为缺陷。

---

## KI-2026-11-01-06 — 视频关键帧 lane 每部视频跑 8 次完整 photo pipeline，VLM 时间约 80% 落在视频上

- 严重性：P2（性能/资源；**不是**重复入队，**不是**数据错误）
- 发现时间：2026-11-01 12:35 CST
- 状态：**已记录，未修改**（用户 2026-11-01 明确要求：先查规则，先别动手）
- 前序定性作废：本轮早期把"同一 object 重复 8 次 photo_pipeline"记为"疑似 light 重复入队 / 失败重试"。
  该假设已被实测推翻，本条为其替代结论。KI-2026-11-01-04 与 KI-2026-11-01-05 的"待复核观察"同时更正。

### 现象

索引窗口 `2026-11-01 11:06:49 → 12:22:53 CST` 内，`lane.photo_pipeline` 共 **1527 次**，覆盖 **395** 个对象，
其中 **162** 个对象出现多次，最多 **8 次**。早期据此推断"重复入队浪费 78% VLM 时间"。

实测表明这 8 次是**同一部视频的 8 个关键帧**，每帧各跑一次完整 photo pipeline（PicoDet → VLM caption → 段落写回）。

### 证据（日志实测，只读）

1. **逐帧时序**：对象 `2211905391235737450` 在 03:24:45–03:25:01 UTC 出现 8 组
   `lane.picodet` → `lane.vlm` → `lane.photo_pipeline`，间隔约 2.4 s，之后单次 `heavy.video`（16.67 s）。
2. **按对象分类**（同窗口）：

| 分类 | 对象数 | pipeline 次数分布 |
|---|---:|---|
| 视频对象（有 `heavy.video`） | 154 | 153 个 = 8 次，1 个 = 1 次 |
| 非视频对象 | 241 | 232 个 = 1 次，8 个 = 8 次，1 个 = 6 次 |

3. **每个视频的 `heavy.video` 只运行 1 次**（154/154，`runs=1`）→ 排除"重复入队"。
4. **`light.identity` 在窗口内覆盖 240 个对象，每个恰好 1 次**（无任何重复）
   → 排除"light 扫描重复 upsert 触发多次 heavy 入队"。
5. **排除失败重试**：`HEAVY_FAILURE_LIMIT = 3`（`crates/ps-engine/src/indexer.rs:218`），
   且 `indexd.log` + `indexd.log.1` 中 `WARN` 计数为 **0**（无 `heavy rescan degraded/abandoned`）。
6. **`apply_heavy_job` 两条分支都调用 `finish_heavy_job`**（`indexer.rs:4710`、`:4742`）→ 排除 durable 行残留。

### 代码依据

- `crates/ps-engine/src/indexer.rs:179` — 「Hard cap on the visual block (§9.1): 8 keyframes」
- `crates/ps-engine/src/indexer.rs:4271` `video_frame_lanes` — 对每个关键帧调用
  `photo_frame_pipeline`（`:4315`），因此 `lane.picodet` / `lane.vlm` / `lane.photo_pipeline` 各触发 8 次。
- pHash 已在 `video_frame_lanes` 中**先于**模型 lane 计算（同一 decode），但**未用于帧间门控**。

### 影响

| 指标 | 数值（窗口内） |
|---|---:|
| `lane.photo_pipeline` 总调用 | 1527 |
| 视频关键帧调用 | 1225（80.2%） |
| `lane.vlm` 累计 | 3450.2 s |
| 估计落入视频关键帧的 VLM 时间 | ≈2760 s（约 80%） |
| 单视频 `heavy.video` p50 / p95 | 19.29 s / 26.08 s |

结论：**VLM 的主要成本是视频关键帧，而不是照片**。这是设计使然，但存在两个可优化点：
相邻关键帧高度相似时仍各自调用一次 VLM；短视频也被凑满 8 帧。

### 附带的真实缺陷（8 个对象，属 KI-2026-11-01-03 家族）

8 个对象呈现 `light.identity = 2`、`heavy.photo = 2`、`lane.photo_pipeline = 9`（1 次视频封面 + 8 次关键帧），
即视频被 `PhotoAnalyze` 误路由后 `force_rescan(&job.path)` 全量重跑了一遍（`indexer.rs:4703-4706`）。
这属于 KI-2026-11-01-03（大写扩展名误路由）的直接后果，修复 KI-03 后应自然消失。

### 修复方向

1. **帧内近重复门控（优先级最高）**：`video_frame_lanes` 已先算出 pHash，可直接用它做门控——
   与上一帧 hamming 距离低于阈值的关键帧不再调用 VLM，仅保留 phash 与首个 caption。
2. **帧数按时长自适应**：短视频（如 < 60 s）不必凑满 8 帧，改为按 `min(8, ceil(duration/segment))`。
3. **可选的按需降级**：把关键帧 caption 放到 idle backfill（既有 `DeepVisionScheduler` 设计），首轮索引只做 phash + CLIP。
4. 修复 KI-2026-11-01-03，消除 8 个误路由对象的二次全量重跑。

### 验收要点

- 同一部视频的 `lane.vlm` 调用次数应 ≤ 关键帧数，且近重复帧被跳过（记录 `frames_skipped`）。
- 新增回归测试：给定 8 帧中 10 帧中有 6 帧近乎相同，VLM 调用次数应显著少于帧数。
- 修复后重跑同一窗口，视频占 VLM 时间比例应下降且照片语义召回不退化（Recall@20 对照）。

### 实测补充（2026-11-01 18:45 CST，只读，窗口 10:29:09Z–10:39:09Z）

- `lane.vlm` 240 次 / 56 个 id，分布为 **26 个视频 id × 8 次 + 29 张照片 × 1 次 + 1 个在跑视频 × 3 次**；
  `heavy.video` 25 次 / 25 个 id，`heavy.photo` 30 次 / 30 个 id → 仍无重复入队。
- `lane.vlm` 累计 469.8 s / 600 s = **78% 的 heavy lane 墙钟**；`heavy.video` 平均 17.42 s
  ≈ 8 × 1.96 s(VLM) + OCR/PicoDet 余量 ≈ 3.2 × `heavy.photo`（5.34 s）。
- 同期 llama-server 实测 **3.86 核**（约 3 核持续被 caption 占用），indexd 仅 0.10 核；
  本窗口 heavy 吞吐 55 项 / 10 min，说明视频吞吐被 VLM 直接限流。

### 实测补充（2026-11-01 21:44 CST，只读，第三次独立确认）

对象 `6741541768122054812`（视频，末行为 `heavy.video micros=21485993`）：

- `lane.photo_pipeline` 在 13:44:13.909Z / 16.400Z / 19.300Z / 21.621Z / 24.250Z / 26.965Z / 29.542Z / 32.021Z
  共 **8 次**，每次 `lane.vlm` ≈ 2.20–2.76 s，合计约 **19.6 s**；
- `lane.picodet` 9 次（含封面 1 次，13:44:11.513Z）；
- `lane.bge` 1 次（1,431 bytes，104 ms）→ 8 帧 caption 只写回 1 次向量；
- `heavy.video` 合计 **21.49 s**，其中约 **91%** 是 8 帧 VLM。

同时段（`indexd.log` 末 40,000 行）统计：`lane.photo_pipeline` / `heavy.photo` / `heavy.video`
共 **398** 个 (phase, object) 键，其中 **78** 个键重复且重复度全部为 **8**（与「视频 8 关键帧」一致），
未出现 9 次以上；`heavy.photo` / `heavy.video` 均无重复入队。结论与 18:45 采样一致，KI-06 仍然成立。
### 实测补充（2026-11-01 23:59 CST，只读，第四次独立确认）

对象 `4191978001519987192`（root_id=0）在 `07:59:47.788Z–07:59:59.942Z` 的可见窗口内：

- `lane.photo_pipeline` + `lane.vlm` 至少 **7 次**；VLM 单次耗时 1.511 / 1.560 / 1.571 / 1.611 / 1.511 / 1.846 / 1.604 s，
  合计 **11.258 s**；该可见窗口为 **12.154 s**，VLM 占 **92.6%**；
- `lane.picodet` 7 次，耗时 102.8 / 113.2 / 112.8 / 116.5 / 108.1 / 154.7 / 117.3 ms；
- 同一个 `object_id` 连续出现，仍符合「视频按关键帧逐帧跑 photo_pipeline」的既有解释；
  `heavy.photo` / `heavy.video` 未见重复入队。

⇒ 这是同一对象 id 的连续关键帧序列，不是 heavy 队列重复入队；KI-06 的现象与根因结论不变。

### 实施记录（2026-11-18，修复方向 1：pHASH 近重复门控）

- 位置：`crates/ps-engine/src/indexer.rs` -> `video_frame_lanes`。
- 门控：新增 `KeyframeCaptionGate` 与常量 `KEYFRAME_CAPTION_MIN_HAMMING = 8`。
  - pHash 每帧只算一次，同时服务 identity tail（仍受 `VIDEO_PHASHES_MAX` 截断）与门控；
    identity 证据与门控前**完全一致**（`video_keyframe_phashes_lands_on_identity_tail` 回归通过）。
  - 首帧必定 caption；只有**被 caption 的帧**才成为下一次比较的参考，场景切换后不再与旧帧比较。
  - Hamming `< 8` 判为近重复，跳过 PicoDet + VLM；`>= 8` 判为新场景。
  - `phash == 0`（无法证明）一律放行，且不替换参考，宁可多算一次也不静默丢 caption。
  - 阈值 `0` 关闭门控；`> 64` clamp 到 64（64 位 pHash 域）。
- 观测：新增 `Indexer::frame_skips()`（`AtomicU64` + `Relaxed`），与相邻 `frame_errors()` 同口径的只读计数。
- 日志：跳过时写 `tracing::debug!`，不落 INFO 以免刷屏。
- 测试（4 个，全部通过）：
  `keyframe_caption_gate_collapses_near_duplicates_at_the_boundary`（MIN-1 / MIN / MIN+1 / 参考帧前移）、
  `keyframe_caption_gate_treats_unprovable_hash_as_admit_without_reference`、
  `keyframe_caption_gate_zero_threshold_disables_and_high_clamps`、
  `keyframe_caption_gate_captions_one_frame_per_held_shot`（验收形状：8 帧两段 held shot -> 2 次 caption）。
  回归：`frame` 过滤的 16 个测试全绿，含 `frame_lane_real_video_pipeline_structural` 与
  `video_heavy_async_defers_keyframe_lane_and_enqueues_video_job`。
- 未做（明确延后）：
  - 真实媒体库重扫（staging 索引是相对压测基线，用户明确禁止重扫）；
  - 修复方向 2「帧数按时长自适应」（仍按 8 帧封顶采样）；
  - 修复方向 3「caption 迁移到 idle backfill」。
- 预期量级：held shot 上 8 帧收敛为 1 次 caption。真实下降幅度需下一次允许重扫时读取
  `frame_skips()` 与 `lane.vlm` 计数确认，本条不宣称已实测收益。

---

## KI-2026-11-01-10 — heavy 队列饱和期间持久 backlog 永不回填，且丢弃计数不可观测

- 严重性：P1（用户可见"深度分析永不完成"，且无法观测）
- 发现时间：2026-11-01 16:58 CST
- 状态：**已修复（2026-11-16）**

### 现象

`index-status` 从 15:29 到 16:59 的 6 组读数中，`heavy=4097` 始终不变
（15:29:56 / 15:31:26 / 15:37:18 / 16:10:29 / 16:15:20 / 16:28:00 均为 4097）。
同期 `content_docs` 从 99,976 增长到 104,893，说明 worker 仍在推进，
但内存队列**始终处于饱和**（cap 4096 + 1 个在飞批次）。

### 证据

1. `crates/ps-engine/src/lib.rs:10586` `refill_heavy_backlog()` 的回填条件为
   `queue.is_empty() && queue.in_flight_len() == 0`；
   队列长期饱和 → 持久 backlog（`b'h'` 行）**一次都不会被回填**。
2. 回填由 `tick_step`（`crates/ps-engine/src/service.rs:713-716`）每 tick 调用，
   受同一条件门控。
3. 队列满时 `push_inner`（`crates/ps-engine/src/heavy.rs:152-203`）丢弃**最旧**的 job，
   只保留持久 `b'h'` 行，因此被丢弃的 job 必须等队列排空后回填才会重跑。
4. `dropped_oldest()` 仅在 `crates/ps-engine/src/heavy/tests.rs` 中被断言
   （40、750、759、772 行），production 侧无任何调用：
   `rg "dropped_oldest\(\)" crates/ apps/ --glob '!**/heavy.rs'` 只命中测试。
   `index-status` / `doctor` 均不暴露该计数。

### 影响

- 按实测 heavy 吞吐 ≈6.2 项/分钟（`heavy.video` 213 次 + `heavy.photo` 352 次，
  窗口 2026-11-01T07:27:51Z–08:59:30Z，共 91.65 分钟 → 565/91.65 = 6.16 项/分钟），
  排空 4096 项约需 **11.1 小时**，在此之前持久 backlog 完全停滞。
- 用户在"扫描已完成（15522 + 136 = 15658）"之后仍会长时间看到
  视频相似/分类结果缺失，且没有任何可观测信号说明"还在排队"。
- 由于丢弃计数不可见，运维侧无法区分"队列在正常推进"与"队列在持续丢弃旧任务"。

### 修复方向

1. 回填条件改为"低于低水位即回填"（如 `len() < cap/2`），而不是"完全排空"；
2. `index-status` 输出 `heavy_pending_len`、`heavy_in_flight`、`dropped_oldest`
   三个真实值（与 KI-02、KI-08 合并处理）；
3. 回填顺序需固定（按 `(root_id, object_id)` 扫描升序），避免丢弃-回填循环。

### 验收要点

- 饱和状态下持久 backlog 仍能以稳定速率被补充到队列；
- `dropped_oldest` 在状态输出中单调可读；
- 同一根目录跑完一次全量后，所有 `b'h'` 行归零。

### 代码参考

`crates/ps-engine/src/lib.rs:10586`、`crates/ps-engine/src/heavy.rs:109-203,318`、
`crates/ps-engine/src/service.rs:713-716`。

### 修复记录（2026-11-16）

- 回填改为低水位触发：`refill_heavy_backlog()` 在队列长度低于 `HEAVY_QUEUE_LOW_WATER`（`HEAVY_QUEUE_CAP / 2`）时执行一页回填；队列完全空闲（`is_empty() && in_flight_len() == 0`）仍走原有冷启动 `load_heavy_pending`，保留超容量 reconcile 兜底。
- 新增 `refill_heavy_backlog_page()`：以固定 17 字节 `b'h'` 键为游标，每页最多 `HEAVY_REFILL_PAGE = 1024` 行且不超过队列余量；只在确有进展时推进游标。in-flight 行会阻断推进（其 durable 记录尚未删除，跳过会把工作搁置到下一次冷启动）；损坏行删除后可越过。
- 大写扩展名（`.MP4` / `.MKV`）仍路由到 `VideoAnalyze`，与冷启动路径一致。
- `IndexStatus` 增加 `heavy_dropped_oldest: u64`（wire v34 → v35，additive，`#[serde(default)]`）；`index-status` 与 GUI 协议常量同步，golden wire fixtures 重新生成。
- 游标仅在冷却启动路径 `reset_heavy_refill_cursor()` 重置，避免每 tick 重扫已入队前缀。
- 新增测试：`refill_heavy_backlog_low_water_gate_skips_the_state_store`、`refill_heavy_backlog_page_resumes_after_the_last_scanned_key`、`refill_heavy_backlog_page_never_crosses_an_in_flight_row`、`refill_heavy_backlog_page_prunes_corrupt_rows`、`index_status_reports_dropped_oldest_from_the_live_queue`；连同既有 heavy backlog 8 项，定向运行 13/13 通过。
- 回归：`cargo test -p ps-engine -p ps-ipc -p ps-cli` 全通过（ps-engine 1133 单元 + 3 集成；ps-ipc 110 + 4 golden；ps-cli 51）；`cargo clippy --workspace --all-targets --all-features -D warnings` 无警告；`--logic-probe --case protocol` 901/901、`--case launchersession` 7/7。
- 索引/持久化结构未改变，不需要重索引。

---

## 追加新问题的方式

## KI-2026-11-01-07 — `indexd.log` 每 1 MB 轮转，索引累计进度无法回溯

- 严重性：P2（可观测性缺陷）
- 发现时间：2026-11-01 16:18 CST
- 状态：**已修复（2026-11-18，见本节「实施记录」）**

### 现象

`_tmp/staging/OmniRepere/Release/data/logs/` 下只有一个当前日志和一个历史文件：

| 文件 | 大小（B） | 最后写入（CST） |
|---|---:|---|
| `indexd.log.1` | 1,048,522 | 16:17:55 |
| `indexd.log` | 307,976（继续增长） | 16:31:45 |

单文件上限约 1 MB，且只保留 1 个历史文件 ⇒ 日志可回看窗口约 **50 分钟**
（07:27:51Z–08:32:07Z 一个窗口）。heavy 阶段按当前速率（约 6 个对象/分钟）需要数小时，
因此"从日志统计累计已完成 heavy 数量"必然低估。

### 影响

- 无法用日志给出真实的 heavy 剩余量与 ETA。
- 任何"重新读全量日志求和"的做法在轮转后失效，且重复读取会二次计数。

### 应对（已实施的旁路，不是修复）

`_tmp/scripts/heavy_counter.ps1`：按字节偏移增量读取，检测 `indexd.log` 长度回退（轮转）时，
先用旧偏移读完 `indexd.log.1` 的尾部再重置偏移；只提交到最后一个换行为止，保证跨轮转不丢、不重。
输出 `_tmp/e2e-measure/heavy-cumulative.csv`。

### 修复方向

1. 提高单文件上限（例如 16 MB）并保留 N 个历史文件；
2. 在 daemon 内部维护 `heavy_completed_total` / `heavy_pending_real` 计数器并通过 `index-status` 暴露；
3. 日志改为结构化统计行（每分钟一条汇总），而不是依赖逐对象行回算。

### 实施记录（2026-11-18）

- 代码：`crates/ps-log/src/lib.rs`
  - `DEFAULT_MAX_FILE_BYTES` 1 MiB → **8 MiB**；新增 `DEFAULT_MAX_BACKUPS = 4` 与
    `RollingLimits.max_backups`，轮转为 `indexd.log.1`–`.4` 的环形（最旧先删）。
  - 新增 `open_with_ring` 入口；rename 失败时丢弃该段并对 live 文件原地 truncate，
    不再出现“重命名失败即覆盖掉上一段”的静默丢日志。
  - 单条超限记录仍走截断写入路径（`oversize_file_is_truncated_not_failed` 覆盖），不报错、不阻塞写入。
- 覆盖：`cargo test -p ps-log` 16 passed；`cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过。
- 效果：日志回看窗口由约 1 MiB（实测约 50 分钟）扩大到 **8 MiB × 4 = 32 MiB**，
  单个索引会话的累计进度可完整回溯。
- 残余：修复方向 2/3（daemon 内 `heavy_completed_total`/`heavy_pending_real` 计数器与每分钟结构化汇总行）
  未实施；heavy 累计仍按日志行回算。

## KI-2026-11-01-08 — heavy 队列无按对象状态查询，深度被截断

- 严重性：P1（用户与开发者都无法判断"某文件分析完了没有"）
- 发现时间：2026-11-01 16:40 CST
- 状态：**已修复（2026-11-05，见本节「实施记录」）**

### 现象

`ps.exe index-status` 只给出 `pending=0 heavy=4097`；`heavy` 是 `HEAVY_QUEUE_CAP=4096` + 在飞任务
的饱和哨兵（KI-2026-11-01-02），不随处理进度下降。CLI 没有 `object <ID>` 之类的命令，
无法查询单个 `object_id` 的 heavy 阶段状态（photo/video/asr/vlm 是否完成、是否失败）。

### 现场证据（2026-11-01 16:40 CST）

同一份内容的两条路径（见 KI-2026-11-01-05）：

| 对象 | `duplicates` | `video-similar` | 判断 |
|---|---|---|---|
| A `6198122715306033229` | 空 | 空 | 尚未进入 heavy.video |
| B `17944049434431001015` | 空 | `n=6` | pHash 已在平面内 |

只能通过"服务端返回有没有相似命中"反推 A 未处理，属于间接证据链；若 A 处理完但 pHash 因其他原因为空，
这两种情况在现有接口下**无法区分**。

### 修复方向

1. 新增 `ps.exe object <ROOT_ID> <OBJECT_ID>`，输出每个 lane 的状态（done/pending/failed/skipped）、
   耗时、产物是否存在；
2. `index-status` 增加真实 `heavy_pending`（而不是截断值）与 `heavy_done`；
3. UI 结果行显示"深度分析中/已完成/失败"标记。

### 实施记录（2026-11-05）

**持久化完成标记（`crates/ps-engine/src/state.rs`）**

- 新增 `heavy_done_key`：18 字节（`root_id + object_id + kind`），前缀 `b'D'`（0x44）。
- 前缀 0x44 小于 backlog 扫描区间 `[b'h', b'i')` 的下界 0x68，因此完成标记不会被计入 pending 普查。
- `heavy_done_put / heavy_done_remove / heavy_done_exists`；kind 取值
  `HEAVY_DONE_KIND_PHOTO = 0`、`HEAVY_DONE_KIND_VIDEO = 1`。
- 完成路径（`indexer.rs::complete_heavy_job`）：**成功时先写 marker 再删 pending**；
  失败不写 marker，保证"marker 存在 ⇔ 至少成功完成过一次"。
- 删除/重扫路径 `apply_removes` 同步清理 pending 行、两个 done marker 以及 live queue 的两个 kind。

**内存队列按对象查询（`crates/ps-engine/src/heavy.rs`）**

- 新增 `HeavyObjectState { pending_photo, pending_video, in_flight_photo, in_flight_video }`。
- `HeavyQueue::state_for(root, object)` 在**单次加锁**内完成查询，不做全队列扫描。

**引擎 API（`crates/ps-engine/src/lib.rs`）**

- 新增 `object_status()`：不取 registry 锁，返回 `ObjectHeavyStatus` 十字段：
  `root_id`、`object_id`、`indexed`、`durable_pending`、`pending_photo`、`pending_video`、
  `in_flight_photo`、`in_flight_video`、`done_photo`、`done_video`。
- `indexed` 是权威字段（是否存在 FileRecord）。
- `durable_pending` 覆盖内存队列、饱和丢弃以及 in-flight 的全部待办；pending 行不带 kind（17 字节），
  因此 `pending_photo/video` 只能来自 live queue。
- `done_*` 缺失**不等于失败**：协议 v23 之前的对象没有 marker，调用方必须把
  "无 pending、无 marker"视为 `unknown`，而不是"从未分析"。

**线协议（v23）**

- `MSG_OBJECT_STATUS = 100`、`MSG_OBJECT_STATUS_REPLY = 101`；
  `Request::ObjectStatus` variant `67`、`Response::ObjectStatus` variant `33`。
- `object_id == 0` 在 `validate` 阶段返回 `InvalidId(0)`，避免 typo 被当作"未索引"。
- GUI 侧 `ProtocolContract.h` 同步常量与 `ProtocolMinor = 23`。

**CLI（`apps/ps-cli/src/main.rs`）**

- 新增 `ps object <ROOT_ID> <OBJECT_ID>`，object id 支持十进制、`0x…`、`#…`。
- 单行输出，便于 grep：
  `object root=… id=… indexed=… pending=… pending_photo=… pending_video=… in_flight_photo=… in_flight_video=… done_photo=… done_video=… analysis=…`
- `analysis` 取值：
  - `none`：对象未索引；
  - `pending`：任意 pending / in-flight 标志为真；
  - `done`：无待办且至少一个 done marker；
  - `unknown`：已索引、无待办、无 marker（v23 前对象，不能判定）。

**未完成项**

- GUI 结果行"深度分析中/已完成/失败"标记未做，属于 KI-01 路线 B（S2 阶段可见）的后续工作。

**测试**

- `ps-cli`：28 passed，含 `object_command_parses_root_and_object_id`、
  `format_object_status_collapses_lane_flags`（覆盖 none/pending/in-flight/done/unknown）。
- `ps-engine`：712 passed；`ps-ipc` 全套通过；`ps-queryd` 19 passed。
- GUI LogicProbe：3804 passed / 0 failed。

## KI-2026-11-01-09 — `duplicates` / `video-similar` 帮助文本声称输出 score 列，实际未输出

- 严重性：P3（文案与实现不一致）
- 发现时间：2026-11-01 16:41 CST
- 状态：**已修复（2026-11-18，见本节「实施记录」）**

### 现象

`apps/ps-cli/src/main.rs:169` 的 help 文本写明 `video-similar` 输出
"best keyframe-pair hamming distance as the score column"，`:162` 对 `photo-dupes` 也写了
"pair score as [score] column"。但 `video-similar` 与 `duplicates` 共用
`format_duplicates`（`apps/ps-cli/src/main.rs:1217`），该函数只打印
`obj=/name=/path=` 与 `duplicates=/group=/also=`，**没有 score**。

实测（16:40 CST）：`video-similar 6 17944049434431001015 6` 输出 n=6 行，全部无 score。

### 影响

用户无法判断相似度强弱，也无法区分"距离 0 的同内容"与"距离 6 的误报"。

### 修复方向

两个方案择一：`format_duplicates` 增加可选 score 输出（photo/video 通道传 `Some(hit.score)`，
duplicates 通道传 `None`）；或修正 help 文本。**推荐前者**，因为 score 是判定误报的唯一可见依据。

当 score 上线后，应同时复核 `SIMHASH_HAMMING_MAX=6` 一类阈值是否过松：
当前 B 的 6 条命中在名称上毫无关联，疑似阈值过松导致的误报（尚未量化验证）。

### 实施记录（2026-11-18）

- 根因在引擎侧而非 CLI：`photo_similar` / `similar_to` 命中时把 `score` 固定填 `0.0`，CLI 无从打印。
- 代码：`crates/ps-engine/src/lib.rs`
  - `photo_similar`：命中收集改为 `Vec<(u32, IdentityRecord)>`，携带每对 hamming 距离，
    `SearchHit.score = f64::from(distance)`。
  - `similar_to`：同样携带 probe 与候选的 hamming 距离到 `score`。
  - 新增测试 `similar_to_scores_hamming_distance_and_bounds`、`photo_similar_scores_pair_distance_and_bounds`：
    同内容 twin=0.0；边界内 near=3.0；超 `SIMHASH_HAMMING_MAX` 的 far 不出现；`top_k=1` 截断；
    无 probe hash 返回空；`refused`（phash=0）被排除；另一 root 的同名对象不串入。
- 代码：`apps/ps-cli/src/main.rs`
  - 新增 `format_similar`（输出 `score={:.0}`），`similar` / `photo-similar` / `video-similar` 改用；
    `duplicates` / `content-group` 仍用 `format_duplicates`——组语义本身不含距离，不臆造 score。
  - help 文本与实际输出对齐；新增测试 `format_similar_prints_distance_and_empty_sentence`，
    并在 `format_duplicates_lists_twin_paths` 中断言不含 `score=`。
- 验证：`cargo test -p ps-engine` 1146 passed、`cargo test -p ps-cli` 52 passed、clippy 通过。
- 关于阈值：本次未改 `SIMHASH_HAMMING_MAX = 6`（用户此前要求先不动相似合并规则）。
  score 列上线后可直接用实测分布量化误报比例，再决定阈值。

---

## KI-2026-11-01-11 — `search` 的尺寸/时间过滤无条件返回空结果

- 严重性：P1（用户可见功能完全失效）
- 发现时间：2026-11-01 17:35 CST
- 状态：**已修复（2026-11-16，见本节「实施记录」）**

### 现象

在同一个 `generation=8205`、同一查询下，只要带上任何数值过滤参数，结果就被清空：

```
search 伪娘                              -> n=3
search 伪娘 --size-min 1                 -> n=0   ← 异常
search 伪娘 --size-max 1000000000000     -> n=0   ← 异常
search 伪娘 --mtime-start 0              -> n=0   ← 异常
```

`--size-min 1` 与 `--size-max 1TB` 都是"几乎放行全部"的过滤，仍返回 0，
说明不是"无匹配"，而是过滤通道本身把候选全删了。

### 根因（2026-11-16 逐行复核确认）

1. `resolve_file_filters`（`crates/ps-engine/src/lib.rs`）只要出现任一数值过滤，
   就置 `plan.time_size_present = true`；
2. `file_filter_allowlist` 需要 per-object `FileRecord` 的 `size`/`mtime_ms`，
   而这些事实只存在于 **ingest plane** 的 EngineState；
3. `personal-queryd` 的 query mirror 由 `Engine::open_query_plane*` 打开，
   EngineState 平面是 **`EmptyState`**（只读镜像，不持 writer 数据）；
4. 因此 mirror 上 allowlist 恒为空 → `hit_passes_file_filters` 拒绝全部 file hit
   → n=0，且**不报错**。用户会误判为"没有匹配文件"。
5. 原先怀疑的 `state_get`（`o` 前缀）与 `IdentityScan`（`x` 前缀）平面不一致
   不是主因；真正主因是 query mirror 根本没有 writer 平面。
6. 次级问题（同一路径）：
   - allowlist 对每个文件做一次 `state_get` 点查，14 万对象规模下每查询 14 万次点查；
   - `FILE_FILTER_SCAN_ROWS = 100_000` 在 141k 对象规模下会把合法查询误报为"扫描超限"。

### 实施记录（修复）

- `crates/ps-ipc/src/messages.rs`
  - 新增 `SearchFilter::requires_file_metadata()`：仅 `MTimeStart` / `MTimeEnd` /
    `SizeMin` / `SizeMax` 返回 `true`；
  - 新增 `SearchFilterExpr::requires_file_metadata()`：显式栈遍历，受
    `MAX_SEARCH_FILTER_EXPR_NODES` 硬上限约束；超预算返回 `true`（保守转发），
    不会无界遍历。
- `apps/ps-queryd/src/main.rs`
  - 新增 `search_requires_ingest_state()`，覆盖 `SearchFiltered`、
    `SearchFilteredOptions`、`SearchFilteredExpr`（含 `filter_expr` 递归检测）、
    `SearchPage`、`SearchPageOptions`、`StreamSearchFilteredOptions` 六类请求；
  - `should_serve_locally` 对这六类返回 `!search_requires_ingest_state(request)`：
    带 size/mtime 过滤的搜索转发给 ingest daemon（事实所有者），其余搜索继续在
    query plane 本地应答、保持查询优先。
- `crates/ps-engine/src/lib.rs`
  - query mirror 上出现 `plan.time_size_present` 时返回 typed error
    （含 "read-only query mirror"），**绝不静默返回空集**；
  - `file_filter_allowlist` 改为 `indexer::ChunkedScan` 直接顺序扫 `b'o'`
    FileRecord 行，去掉了每文件一次 `state_get` 点查；
  - `FILE_FILTER_SCAN_ROWS`：`100_000` → `1_000_000`（仍为硬上限，
    拒绝无界状态扫描；当前 census 约 141k objects，1M 足够覆盖全语料）。

### 影响

- 修复前：设置页/高级搜索里的"按大小、按时间筛选"完全不可用且误导性返回 0；
- 修复后：数值过滤在 ingest daemon 上正确应答；mirror 遇到此类请求明确报错，
  不会再把"无法判定"伪装成"无匹配"。

### 测试

- `file_metadata_requirement_is_time_size_only_and_expr_aware`
  （4 个数值过滤为 true；11 个非数值过滤为 false；空/深嵌套/超预算表达式）
- `time_size_filters_route_to_the_ingest_plane`
  （6 类带数值过滤请求必须转发；仅 root/kind 过滤继续本地应答）
- `query_plane_refuses_time_size_filters_instead_of_answering_empty`
  （4 种数值过滤在 mirror 上均返回含 "read-only query mirror" 的错误；
  非数值过滤仍正常应答）
- `search_filtered_metadata_filters_hard_cut` 追加回归：删除 identity 行后，
  size 过滤仍必须返回该文件（防止 allowlist 退化回 identity 依赖）
- 结果：`cargo test -p ps-engine --lib` → 1123 passed / 0 failed；
  `cargo test -p ps-ipc -p ps-queryd` → 110 / 4 / 21 passed；
  `cargo clippy --workspace --all-targets --all-features -- -D warnings` → 零告警；
  `cargo fmt --all -- --check` → 通过。

### staging 实测（2026-11-16，根 12 = Paranormal Activity (2007)）

修复前同样命令均 `n=0`，修复后：

```
search "Paranormal" --root-id 12 --size-min 0                     -> n=5
search "Paranormal" --mtime-start 0                               -> n=5
search "Paranormal" --size-min 0                                  -> n=5
search "Paranormal" --size-max 18446744073709551615               -> n=3
search "Paranormal" --mtime-end 9223372036854775807               -> n=3
search "Paranormal" --mtime-start 9999999999999                   -> n=0（诚实的空结果）
search "Paranormal" --size-min 18446744073709551615               -> n=0（诚实的空结果）
```

延迟（5 次，含 CLI 进程启动开销，因此为上限估计）：

```
unfiltered            avg=17.2ms  min=14.8  max=24.0
root+size-min         avg=17.1ms  min=14.9  max=19.4
no-root size-min      avg=17.8ms  min=16.3  max=21.1
no-root mtime-start   avg=18.6ms  min=16.3  max=21.9
```

结论：过滤原语相对未过滤仅 +0～1.4 ms；顺序扫描成本可控，1M 上限未触发。

### 兼容性

- IPC wire 结构未变更（只新增了分类判断函数）；
- 索引 schema 未变更；
- **无需重索引**；staging 压测索引继续沿用。

### 代码参考

`crates/ps-ipc/src/messages.rs`（`requires_file_metadata`）、
`apps/ps-queryd/src/main.rs`（`search_requires_ingest_state`、`should_serve_locally`）、
`crates/ps-engine/src/lib.rs`（`resolve_file_filters`、`file_filter_allowlist`、
`FILE_FILTER_SCAN_ROWS`）、`crates/ps-engine/src/lib.rs` 查询平面构造（`EmptyState`）。

---

## KI-2026-11-01-12 — 大体积视频永不参与任何内容级去重，"同一视频合并"不可达

- 严重性：P1（用户可见：同一文件出现在结果里两次，且永远不会合并）
- 发现时间：2026-11-01 17:40 CST
- 状态：**已修复（2026-11-07，精确采样通道）**。采样命中只声明"内容相同"，
  不做全量二次确认；视频**近似**（非同一文件）折叠仍属于 KI-13 未实施部分。
- 验证（2026-11-09）：staging 实例对上述两副本执行
  `ps duplicates 6 17944049434431001015 20` → `duplicates n=1`，返回
  `obj=6198122715306033229`、`path=Z:\Library\电影\Other\zhcn\Korea\...`。
  该文件 225,610,042 B（215.15 MiB）大于 64 MiB，因此走 b 层采样而非全量 BLAKE3。

### 现象

`Z:\Library\电影\Other\zhcn\Korea\13 伪娘 …仙女棒被操射了\13 伪娘 …仙女棒被操射了.mp4`
与
`Z:\Library\电影\Other\zhcn\13 伪娘 …仙女棒被操射了\13 伪娘 …仙女棒被操射了.mp4`
是两份物理副本（同尺寸、同 mtime、无硬链接），在搜索结果里始终是**两行**，从不折叠。

### 证据

1. 文件系统读数（17:22 CST）：
   - A（`…\Korea\…`）：`size=225,610,042 B`，`mtime=2023-08-19T03:03:50`
   - B（`…\zhcn\…`）：`size=225,610,042 B`，`mtime=2023-08-19T03:03:50`
   - `LinkType` 为空 → 两份独立副本，非硬链接
2. 扫描已完成：`files=15522 expected=15658 skipped=136 denied=0 ↻no`，
   `pending=0`（`index-status` 17:33 CST）→ **不是没扫完**。
3. object_id 校验：对两条绝对路径本地复算 FNV-1a 64（与 `path_object_id` 逐字节一致）
   得到 `6198122715306033229`（A）与 `17944049434431001015`（B），
   与搜索结果里的 `#560427c54018804d` / `#f90611e3934f11b7` 完全吻合。
4. 精确去重不可达：`HASH_CAP_DEFAULT = 64 MiB`（`crates/ps-engine/src/identity.rs:45`），
   `should_hash(size, cap)` 要求 `size <= cap`（`identity.rs:858`）。
   两个文件都是 **215.1 MiB > 64 MiB** → `hash = None` → 没有 ContentIdentity 组 →
   搜索折叠（`fold_content_hits`，`lib.rs:7920+`，靠 `dup.view().pointer()`）永远拿不到 token。
   实测：`duplicates 6 6198122715306033229` / `duplicates 6 17944049434431001015`
   均返回 `no confirmed duplicates`。
5. 相似视频通道：`video-similar` 需要本对象有 keyframe pHash
   （`lib.rs:8327-8336`，`mine.phashes.is_empty()` 直接返回空）。
   - B 有 pHash：`video-similar 6 17944049434431001015` 返回 `n=6`，
     但 6 条全是**完全无关**的视频（名字/目录毫无关联）；
   - A 无 pHash：`video-similar 6 6198122715306033229` 返回 0。
   A 与 B 内容完全相同，若 A 已分析则 hamming 距离必然为 0、一定出现在 B 的命中里；
   A 不在其中 → **A 尚未进入 heavy 视频分析**。
6. 规模（本地枚举 `Z:\Library\电影\Other\zhcn`）：视频 6,026 个、1,532.10 GB，
   其中 **3,608 个（59.9%，1,486.54 GB）> 64 MiB**，按现行策略永久不参与精确去重。

### 根因（三层叠加）

1. **精确去重按尺寸永久排除**：64 MiB 上限对视频这类大文件基本等于关闭该通道，
   且上限只能通过 `IndexerConfig::hash_max_file_bytes`（`indexer.rs:359`）调节，
   `config.toml` 没有对应字段，用户侧完全静默（见 KI-05）；
2. **相似视频通道未覆盖**：A 仍在持久 backlog（`b'h'` 行）等待回填
   （KI-10：队列长期 4097 饱和，回填条件为"完全排空"）；
3. **即使命中也不折叠**：`video-similar` 是独立查询，不参与
   `fold_content_hits` 的行合并；GUI 侧 `SearchClient::FindVideoSimilar`
   （`apps/ps-gui-native/ipc/SearchClient.cpp:2091`）在非测试代码中**没有任何调用点**
   → 用户界面上根本不存在"相似视频"入口。

### 20:26 CST 现场更新（推翻“证据 5”的后半句）

- K（`…\Korea\…`，`6198122715306033229`）已于 **20:26:32 CST** 完成 `heavy.video`，
  单对象耗时 **17.59 s**（`indexd.log` 第 794 行，`micros=17585887`）；
  该轮 heavy 内 8 个关键帧各走一次 `lane.vlm`，VLM 累计 **14.73 s**（占 heavy 的 83.7%）。
- 再次双向探测（`video-similar 6 <id> 20`，`_tmp/e2e-measure/b-probe-result.txt`）：
  - K → n=8，包含 R `17944049434431001015`，另有 7 个无关对象；
  - R → n=8，包含 K `6198122715306033229`，另有同样的 7 个无关对象。
  ⇒ **近似通道确实覆盖了两份副本**；此前“A 不在 B 的命中里”是 A 尚未完成 heavy 的时序问题，
  不能据此判定通道失效。
- 但 `duplicates` 两侧仍返回 `no confirmed duplicates`（精确通道仍不可达，见证据 4）。
- 误报 **7/8 = 87.5%**；`video-similar` 输出无 score 列（KI-09），无法给出 hamming 分布，
  故本条数据仍不足以支撑折叠。
- 当时索引未结束：`heavy=4097` 是 `HEAVY_QUEUE_CAP(4096)+1` 的饱和哨兵，不是剩余任务数。
- **状态不变：已记录，未修改 production code。**

### 影响

- 同一文件的两份副本会长期以两行出现，且没有任何"这是副本"的提示；
- 相似视频阈值 `SIMHASH_HAMMING_MAX = 6`（`crates/ps-engine/src/text_fp.rs:20`）
  在 8×8 keyframe pHash 上过松：B 命中 6 条完全无关视频，误报率极高，
  即使将来接入 UI 也会直接污染结果。

### 修复方向

1. **精确去重**：把 `hash_max_file_bytes` 提到可配置（上限 `HASH_CAP_MAX = 2 GiB`，
   `identity.rs:44`），并先对大文件做"尺寸+mtime+前/中/尾各 1 MiB 采样哈希"预筛，
   再对候选做全量哈希，避免对 1.45 TB 全量读盘；
2. **相似视频**：把 keyframe pHash 命中也纳入折叠候选（与 ContentIdentity 组并列），
   或至少在结果行上标注"相似视频 N 个"，并给出 GUI 入口；
3. **阈值**：用真实样本标定 `SIMHASH_HAMMING_MAX`（建议对视频通道单独设阈值，
   并与"关键帧数量接近"联合判定），先量化 B 那 6 条的误报率再定值；
4. **可观测性**：`index-status` 暴露 A 这类对象的 heavy 状态（见 KI-08）。

### 验收要点

- 上述 A/B 两份在结果里折叠为一行，附带副本数；
- B 的相似视频命中里不再出现无关内容（误报率有实测基线）；
- 6,026 个视频中 > 64 MiB 的部分在配置允许时能被精确去重覆盖。

### 代码参考

`crates/ps-engine/src/identity.rs:44-45,858`、`crates/ps-engine/src/indexer.rs:359`、
`crates/ps-engine/src/lib.rs:7920,8320-8390`、`crates/ps-engine/src/text_fp.rs:20`、
`apps/ps-gui-native/ipc/SearchClient.cpp:2091`。

---

## 追加新问题的方式

1. 分配下一个 `KI-YYYY-MM-DD-NN` 编号，加入索引表。
2. 正文必须包含现场读数（时间戳 + 具体数值）或代码行号。
3. 若需要长文分析，正文只写摘要并链接到 `documents/audit/reports/` 下的独立报告。
4. 修复后不要删除条目，改为"已修复"并附验证命令。

---

## KI-2026-11-01-13 — 大体积媒体去重修复方案（精确同一文件去重已实施并验证；近似折叠延后）

- 严重性：P1（用户可见功能缺失：同一文件两份副本长期显示为两行）
- 发现时间：2026-11-01 19:20 CST
- 状态：**精确去重已实施并验证（2026-11-09）**。按本轮目标落地的范围是
  "同一文件的副本折叠"：a 层三要素筛查 + b 层 size 门禁与头/尾 64 KiB
  XXH3-128 判定。视频**近似**折叠（非同一文件）、全量二次确认 lane、
  GUI "相似 N" 入口仍未实施，且按用户指示延后（分段抽取方案另立项）。
- 覆盖缺陷：KI-05、KI-12（顺带 KI-08、KI-09）
- 完整方案：`documents/audit/reports/OmniRepere_Media_Dedup_Fix_Plan_2026-11-01.md`

### 方案摘要

| 通道 | 做法 | 关键参数 / 成本 |
|---|---|---|
| 精确（采样哈希） | L0 计算 `BLAKE3(LE64(size) ‖ 前/中/尾各 256 KiB)`，不受 64 MiB 上限影响；命中后由 MaintenancePool 低优先级流式全量 BLAKE3 二次确认，确认后写入正式 `hash`，走原有 `ContentIdentity` 组与 `fold_content_hits` | 采样 768 KiB/文件；root 6 超限部分约 2.7 GB 读取（对比全量 1.49 TB） |
| 近似（视频） | 视频专用阈值 `VIDEO_HAMMING_MAX`（初值 2）+ 关键帧数量一致性 + 首/中/尾多段关键帧；命中只标"相似"，不复用 `duplicates` token | 先用 6,026 个视频标定，要求同内容召回 100%、无关误报 < 1% |
| 界面 | `ResultDedupe` 增加 content/sim token 维度，同组折叠为一行并显示"副本 N / 相似 N"；展开走已有 `ps.exe group <token>` | 保持"关闭预览时高度随列表变化"既有行为 |
| 可观测 | `duplicates` 在未计算哈希时输出真实原因（尺寸 vs cap vs 采样关闭）；`index-status` 暴露各 lane 剩余对象数；补 KI-09 的 score 列 | — |

### 数据结构与配置（计划）

- `IdentityRecord` 增加版本化字段 `sample: Option<SampleHash { len, chunk, digest[32] }>`，旧记录默认 `None`。
- `crates/ps-config/src/lib.rs` `IndexConfig` 增加 `sample_hash_bytes`（默认 262144，0=关闭，上限 1 MiB）
  与 `verify_duplicates`；`apps/ps-indexd/src/main.rs:74-83` 需改为从配置读取（当前直接 `..Default::default()`）。
- 回填：新增幂等 `backfill.sample_hash` lane（按 `object_id` 升序、可中断续跑、仅先跑 >64 MiB），
  期间必须在 `index-status` 暴露剩余量，避免重演"进度 100% 但实际未完成"（KI-01）。

### 实施记录（2026-11-07，与上方计划不同的部分必须以此为准）

- 采样实现（2026-11-07 修订为 v2）：`crates/ps-engine/src/identity.rs` 的
  `TailSample` + `sample_hash_into`；窗口为**头 64 KiB + 尾 64 KiB**
  （`SAMPLE_WINDOW_BYTES = 64 KiB`、`SAMPLE_WINDOWS = 2`），哈希为
  **XXH3-128**（`xxhash-rust`），域字符串 `ps-sample-v2\0`，记录版本号
  `SAMPLE_VERSION = 2`。`size <= 2 × 窗口` 时退化为整文件顺序读取，否则
  seek 到 `size - 64 KiB` 只读两端。
- 语义边界：中间内容变化不影响 digest；头或尾任一端变化则改变 digest，
  落入不同组。文件名与文本 SimHash 保留为 identity 辅助信号、**不进入组键**，
  因此改名后的同内容文件仍会合并，与 ≤64 MiB 全量哈希路径一致。
- 触发条件：`should_sample(size, cap)` = `size > 64 MiB` 且未被全量哈希覆盖；
  默认 cap 为 64 MiB，因此默认对 >64 MiB 文件采样。
- 组键：`IdentityRecord::dedupe_token()` 优先使用已确认的全量 BLAKE3，
  否则使用域分离的采样 token；采样组与全量哈希组不会误合并。
- 持久化：`IdentityRecord` 新增可选 tail `TAIL_SAMPLE = 7`，固定 41 字节
  （version 1/2 + size 8 + digest 32；XXH3-128 占前 16 字节，高 16 字节为 0）。
  解码同时接受 v1 与 v2，未知版本拒绝；旧记录无该 tail，解码为 `sample = None`，
  格式向后兼容。
- 未实施：计划中的"后台全量哈希二次确认"未落地，因此采样命中属于概率性
  精确匹配（2 × 64 KiB，XXH3-128 碰撞概率可忽略）；若后续要求"确认后才折叠"，
  需补 verify lane，且必须重新评估折叠延迟。
- 未实施：`config.toml` 的 `sample_hash_bytes` / `verify_duplicates` 字段；
  当前采样窗口是编译期常量，不暴露给用户。

### 验证记录（2026-11-09）

- 单测：`cargo test -p ps-engine --lib` → **824 passed / 0 failed**（65.32 s，
  HEAD `789a3f9`）；同一套用例在 `a13db37` 上为 823 passed / 63.09 s，多出的
  一条是 `reconcile` 网络根瞬断回归用例。
- 覆盖率：`cargo llvm-cov -p ps-engine --lib`，`identity.rs` 行 **1043/1043**、
  函数 **94/94**；剩余 4 个未覆盖 region 均无缺失行，是 `assert!`/`assert_eq!`
  展开的失败分支（与 `content_group.rs`、`text_fp.rs` 等 100% 行覆盖文件同型）。
- 复核（2026-11-09 12:46 CST，HEAD `815e1ef`，crates/apps 与 `789a3f9` 逐字节相同）：
- lcov `_tmp/coverage/ps-engine-verify-2026-11-09.lcov` 对 `identity.rs` 仍为
  `LF=1043 / LH=1043 / FNF=94 / FNH=94`；1020 条 `DA` 记录中零命中数为 0。
- lcov 额外列出的 3 个 0 命中 `_RINv`/`_RNCINv` 符号是编译器内联泛型实例
  （`hash_exact_chunks::<Cursor<Vec<u8>>>`、`sample_hash_reader` 的两个实例），
  不对应任何缺失源码行，llvm-cov 汇总仍为 94/94。
- 同一次 `--lib` 运行：**824 passed / 0 failed**（62.39 s）。
- 死代码清理：零工作量采样原先借 `Cursor<Vec<u8>>` 走泛型 reader，导致
  `hash_exact_chunks` 为其死单态化并计入未覆盖行；现改用共享 header helper
  直接构造 digest（commit `a13db37`），并新增测试断言两条路径摘要逐字节相同。
- 语义不变性：`duplicates_of_requires_content_proof_for_triple_match` 断言
  文件名/SimHash/大小三要素相同但 b 层 digest 不同**不得**合并；
  `dedupe_evidence` 全量 BLAKE3 优先，其次 size + version + digest，缺证据
  返回 `NoEvidence`。
- 真实 UAT：215.15 MiB 视频两副本在 staging 索引中折叠为一行，
  `ps duplicates` 返回 `n=1`；`index-status` 为 `pending=0`、`heavy=19053`
  （深度分析仍在后台推进，与精确去重无关）。
- 兼容性：**不需要重索引**。v1 采样可解码，`TAIL_SAMPLE = 7` 为可选尾，
  `run_sample_backfill_lane` 为旧记录逐行补齐 v2 采样。

### 验证记录（2026-11-09，HEAD `e9ab003` 制品重建准备）

- `cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release -j 1`
  （Idle 优先级）在 HEAD `e9ab003` 完成，耗时 **12m34s**；产物时间戳（CST）：
  `ps.exe` 14:17:24、`personal-indexd.exe` 14:23:43、
  `personal-queryd.exe` 14:27:33、`personal-searchd.exe` 14:28:30。
- SHA-256：
  `ps.exe` `33B75B9655779275633D486FAD6B21F9C23FB24DF7F7664496DB59B1E4B63C75`
  `personal-indexd.exe` `30AB1290879E7CFA174B6E2B91F3C57779CA8C47A66627B5CE410F23AEB5D7AD`
  `personal-queryd.exe` `3AFAFB264238CFDEE18117F7260B071CE9DF88068767FA25202C1C7A7912391F`
  `personal-searchd.exe` `D70AAA22939CC7D3BB4CF5A5572848FA2843A35A5F62A04632ABD9F0904823EB`
- 用 HEAD 的 `ps.exe` 直连仍在运行的 staging 索引（服务进程仍是 `6d2692b`
  制品）执行 `duplicates 6 17944049434431001015 5` → **n=1**，说明 b 层判定
  与索引持久化格式跨版本兼容，**不需要重索引**。
- staging 制品替换（`6d2692b` → `e9ab003`）等当前压测索引收敛后执行，
  替换时 `Stage.ps1` 显式跳过 `data`，压测基线索引保留。
- a 层语义定案（与需求原文措辞的差异，显式记录）：文件名完全一致、文本
  SimHash 相同、文件大小完全一致这三项只作为**筛查信号**，不单独判定"同一
  文件"；判定权始终归 b 层（全量 BLAKE3，或 size + version + 头/尾 64 KiB
  XXH3-128）。理由：同名同大小不同内容在真实素材库中确实存在（另存副本、
  同长度转码、占位文件），若按三要素直接判同，用户在"删除其他重复"里会
  删掉真实数据；b 层每次只多读 128 KiB，成本远低于误合并的代价。
- staging 制品：已于 2026-11-09 12:33 CST 用
  `Build-Staging.ps1 -Configuration Release` 重建至 HEAD `6d2692b`。
  四个 Rust 二进制 SHA-256 与 `_tmp/target/release` 逐字节一致；GUI 为本次
  重新编译，包含 `eb511d5` 的高级设置滚动与提示词保存修复。`data/` 原样
  保留（31,342 文件 / 1.27 GB），重启后 `object_docs=63670`、
  `content_docs=579907`、`pending=0`，无需重索引。实测
  `duplicates 6 17944049434431001015 5` → `n=1`，215.15 MiB 视频仍正确折叠。
- 仍待实施：视频**近似**折叠（非同一文件）、`sample_hash_bytes` /
  `verify_duplicates` 配置项、GUI 折叠展开交互。
- 覆盖收尾复核（2026-11-09 13:34 CST，commit `1f6590c`）：为消除上一轮遗留的
  5 处未覆盖 production 行，新增两个最小可测接缝，而不是测试专用分支——
  `Indexer::abort_if_cancelled()`（`crates/ps-engine/src/indexer.rs:1129`）统一
  per-file 取消检查与 `yield_upsert_lock` 后的再次检查；
  `Engine::durable_heavy_done_with(state, cache)`（`crates/ps-engine/src/lib.rs:10936`）
  把 heavy 完成普查的 state/cache 注入出来，使 durable scan 失败分支可测。
- 覆盖率口径：`cargo llvm-cov -p ps-engine --lib`
  （`_tmp/coverage/ps-engine-verify-2026-11-09b.lcov`）→ **828 passed / 0 failed**
  （62.68 s）。以 `661c4d2` 为基线对当前工作树做新增行 diff 统计：
  `identity.rs` 新增 1686 行未覆盖 0；`indexer.rs` 新增 1566 行未覆盖 22 行、
  `lib.rs` 新增 702 行未覆盖 15 行，逐行核对后**全部位于 `#[cfg(test)]`**
  （`FailGetStore` / `FailScanStore` 等 fault-injection helper 与其断言分支），
  即**本轮新增 production 代码行覆盖 100%**。
- 口径说明（避免夸大）：上述结论只覆盖本轮新增 production 行，**不等于整个
  `ps-engine` crate 100%**。`content.rs` / `heavy.rs` / `indexer.rs` legacy 区域
  仍有约 2000+ 条零命中 `DA`，属历史代码，未纳入本轮范围；若要求 legacy 全量
  覆盖，需要单独立项。
- 覆盖终复核（2026-11-09 15:37 CST，HEAD `8415d47`，lcov
  `_tmp/coverage/ps-engine-final-2026-11-09.lcov` 为本提交后重新生成，
  **取代 13:34 的旧 `ps-engine-verify-2026-11-09b.lcov`**）：
  `cargo llvm-cov -p ps-engine --lib`（`RUST_TEST_THREADS=4`）→
  **828 passed / 0 failed**（110.79 s）；`identity.rs`
  `LF=1043 / LH=1043`、`FNF=94 / FNH=94`、零命中 `DA` = 0。
  以 HEAD 实际未覆盖行做 `git blame` 反查（不再用 diff 粗算）：8 个 KI-13
  提交中 `395bc4c` / `4f66033` / `873cca9` / `95bf194` / `a13db37`
  未覆盖行均为 0；`3205d1a` 的 19 行全部是 `indexer.rs` 的 `FailGetStore`
  测试替身委托方法，`8e57015` 的 1 行是 `lib.rs:16907` 测试闭包的
  `return false` 分支，`1f6590c` 的 13 行全部是 `FailScanStore` 测试替身与
  断言闭包；三者均位于 `#[cfg(test)]`（`indexer.rs` 5410 / `lib.rs` 11194
  之后），因此 **KI-13 新增 production 行覆盖结论维持 100%**，
  不存在新增生产逻辑漏测。
- 关键接缝命中次数已核验：`abort_if_cancelled` 233/233/2/231/231（Err 分支
  真实取消与单测各走一次）、`NotADirectory` 分支 1、per-file 取消检查 222、
  post-yield 取消检查 181、`durable_heavy_done_with` 105 且 `?` 失败传播与
  TTL 缓存命中分支均非零。
- 新增回归用例：`abort_if_cancelled_returns_the_pass_error_only_after_cancellation`、
  `apply_upserts_locked_aborts_before_reading_a_planned_file`、
  `reconcile_treats_a_local_root_replaced_by_a_file_as_missing`、
  `heavy_done_status_scan_failure_propagates_then_is_cached`。
- staging 制品状态（2026-11-09 13:50 CST）：仍在运行 `6d2692b` 构建的实例
  （GUI 67844 / indexd 113624 / searchd 82728 / queryd 29348，12:34 启动），
  大目录 UAT 正在推进（`object_docs` 86,401 → 88,229、采样哈希 26,204 → 27,630、
  heavy backlog 11,576、`pending=0`）。`1f6590c` + `61539e9` 只含测试接缝、
  等价重构与文档，二进制行为与 `6d2692b` 一致，因此**不为这批提交重启实例**，
  以免打断在做的 heavy 分析；待该轮压测结束后再重建 staging 并与
  `_tmp/target/release` 做 SHA-256 对齐核验。

### 明确不做

- 不在查询路径做任何全量哈希；
- 不把"相似"当"重复"折叠（语义必须分开）；
- 不为单个案例把 `HASH_CAP_DEFAULT` 直接调到 2 GiB（会造成 1.49 TB 额外读盘）。

### 验收要点

- 现场两副本（Korea `6198122715306033229` / zhcn 根目录 `17944049434431001015`）
  在结果里折叠为一行并显示副本数，`group` 展开可见两条路径；
- root 6 的 3,608 个 >64 MiB 视频在配置允许时全部获得采样哈希，并能在后台确认后参与折叠；
- `video-similar` 对无关视频的误报率有实测基线且 < 1%（截至 2026-11-01 20:26 CST 基线：17:xx R 侧探针 6/6 全无关；20:26 K/R 双向探针 7/8 无关）；
- 新增代码单测/边界/属性测试通过，覆盖率 100%，查询 p95 不劣化超过 10%。

### 代码参考

`crates/ps-engine/src/identity.rs:44-45,858,1059-1076`、`crates/ps-engine/src/indexer.rs:359,460,697,2338,2358`、
`crates/ps-engine/src/lib.rs:7920,8320-8390`、`crates/ps-engine/src/text_fp.rs:20`、
`crates/ps-config/src/lib.rs:104-147`、`apps/ps-indexd/src/main.rs:74-83`、
`apps/ps-gui-native/insights/ResultDedupe.h`、`apps/ps-gui-native/ipc/SearchClient.cpp:2091`

---

## KI-2026-11-01-14 — 结果右键菜单的弹出锚点与动作对象都可能偏离鼠标所指的物理行

**严重性**：P2（用户可见的交互错位；若动作对象错位则升级为 P1）
**状态**：`已修复（2026-11-05）`
**发现**：2026-11-01 20:50 CST（用户现场反馈）
**用户原话**：「系统右键菜单，没有打开在该打开的地方，应该出现在文件列表对应的文件上，也就是跟文件管理器的位置一致」
**复报**：2026-11-01 21:17 CST（同一现象再次出现，措辞一致；用户强调与文件管理器位置一致）
**复报（第三次）**：2026-11-01 21:36 CST（用户再次追加同一问题，明确要求「菜单应出现在文件列表对应的文件上，与文件管理器的右键位置一致」；属同一根因，本轮仍未修改 production code，仅记录）

### 现象

在结果列表中右键 → 弹出 OmniRepere 四项菜单 → 选择「系统右键菜单…」后，Windows Shell 菜单没有出现在
被右键的那个文件行附近，落点与文件管理器（在文件上右键）的习惯位置不一致。

### 证据（代码，当前工作树）

- `apps/ps-gui-native/MainWindow.cpp:8112-8115`：四项菜单用 `GetCursorPos(&cursor)` 后
  `TrackPopupMenuEx(..., cursor.x, cursor.y, window, nullptr)`，锚点为**当时**的光标位置。
- `apps/ps-gui-native/MainWindow.cpp:8133-8142`：`ShowShellContextMenu()` 只把 `path` 交给平台层，
  **没有把首次右键的行矩形或原始点击点传下去**。
- `apps/ps-gui-native/platform/ShellCapabilities.cpp:787-800`：`ShowSystemContextMenu()` 再次
  `GetCursorPos(&cursor)` 并以此作为 `TrackPopupMenuEx` 的锚点。
  ⇒ 第二次取样发生在四项菜单已经关闭之后，光标停留在「系统右键菜单…」这一菜单项上，
  因此 Shell 菜单的落点是**菜单项位置**，不是文件行位置。
- `info.ptInvoke = cursor`（`ShellCapabilities.cpp:812-819`）同样使用这个二次取样点，
  影响 Shell 扩展对「调用点」的判断。

### 根因（两层）

1. **锚点未持久化**：两级菜单各自调用 `GetCursorPos()`，第二次取到的是菜单项位置而非原始右键点；
   键盘路径（`Shift+F10` / Menu 键，`MainWindow.cpp:2883-2891`、`3055-3064`）更是直接用当前鼠标位置，
   与「Active Result」所在行完全无关。
2. **动作对象依赖选中态**：`ShowSelectedContextMenu()` 与 `ShowShellContextMenu()` 都用
   `SelectedPath()`（`MainWindow.cpp:8073-8080`、`8133-8140`）。右键只有在
   `OnResultRightTapped`（`MainWindow.cpp:3103-3118`）把命中元素回溯到 `ListViewItem` 容器并
   写入 `SelectedItem` 时才正确；分组子行 / 重复项子行 / 虚拟化未实例化的行若回溯失败，
   菜单会作用于**上一次选中的行**，而不是鼠标指向的行。

### 影响

- 用户看到菜单「飘」在错误位置，判断不了它作用在哪个文件；
- 若选中态未同步，可能对**另一个文件**执行打开 / 在文件管理器中显示 / 系统 Shell 动词，
  属于潜在误操作（这也是严重性需要按 P1 复核的原因）。

### 修复方向（2026-11-05 已按此实施）

1. 在 `RightTapped` 时把 `(rowRect, clickPoint, objectId/path)` 一起保存为 `menuAnchor`，
   两级菜单都使用该锚点；键盘路径使用 Active Result 所在的 `ListViewItem` 矩形
   （`ContainerFromItem` → `TransformToVisual` → 窗口坐标），而不是光标。
2. `ShowSystemContextMenu(ownerWindow, path, anchorPoint)` 增加锚点参数，
   `ptInvoke` 使用同一锚点。
3. 右键命中回溯失败时**不要**回落到旧选中态：直接忽略该次右键并保留旧选择，
   或对命中的 `ResultItem` 直接取 `path`，绕开选中态。
4. 增加 GUI 测试：鼠标右键任意行 / `Shift+F10` / Menu 键三种路径，
   验证菜单锚点位于目标行矩形内，且动作对象等于该行 `object_id`。

### 验收要点

- 在 List / Details / Gallery / Timeline 四类视图、含重复组展开态下，
  右键菜单锚点均落在被右键行内（误差不超过行高）；
- 键盘打开菜单时锚点落在 Active Result 行内，不受鼠标位置影响；
- 连续右键不同行不出现「作用于上一行」；
- 系统 Shell 菜单的 `ptInvoke` 与锚点一致。

### 实施记录（2026-11-05）

- 新增 `apps/ps-gui-native/insights/MenuAnchor.h`：`MenuAnchor`、`Validate`、`ScaleDipToPixels`、`IsCopyRowSlot`、`ShouldPinForContextMenu`；DIP→像素先做 ±1e9 与 DPI 非零校验，再校验 `int` 范围，不静默截断或夹取。
- `OnResultRightTapped` → `SlotIndexFromSource` → `MenuAnchorForSlot(slot, GetPosition(RootGrid()))`；命中失败时不修改选中态、不弹出菜单。
- 键盘路径 `Shift+F10` / Menu 键统一走 `ShowContextMenuForActiveRow()` → 行中心锚点（`ContainerFromIndex` + `TransformToVisual`；虚拟化行按 `ExtentHeight / Items.Size` 行高与 `VerticalOffset` 推算，并补列表原点 X/Y）。
- 两级菜单（四项菜单与系统 Shell 菜单）共用同一锚点；平台层同一锚点用于 `TrackPopupMenuEx` 与 `info.ptInvoke`；锚点越界或空路径返回 `InvalidInput`。
- 菜单命令按锚点携带的 `path` 执行（`OpenPath` / `RevealPath` / `OpenTerminalPath`），不再读取选中态。
- 重复组子行：`PinCopyRowForMenu` → `SetRowExpanded(parent, true, true)` → 按 path 精确优先、归一化兜底重定位；重定位失败则放弃本次菜单，不自动合拢折叠。
- 测试：`tools/gui-verify/Unit.ps1` 通过（`ROW_RECONCILE passed=18181 capacity=1697 seed=1380931411`）；`tests/ShellProbe.cpp` 新增 `guard.menu_anchor_out_of_range`。
- 构建：`tools/gui-verify/Build.ps1 -Tag ki14`，`warnings=0`，`compiled_units=32`。

### 残余风险

- staging 二进制未替换（用户要求不中断当前实例）；四类视图与重复组展开态的实机目视验收待下一次 staging 更新时执行。
- 虚拟化行锚点依赖固定行高推算；若后续引入可变行高，需要改为累积高度表。
### 代码参考

`apps/ps-gui-native/MainWindow.cpp:8073-8145`、`apps/ps-gui-native/MainWindow.cpp:3103-3118`、
`apps/ps-gui-native/platform/ShellCapabilities.cpp:773-830`、
`documents/GUI指南/OmniRepere_GUI_Interaction_Guide_v1.4.2.md:560-590`
---

## KI-2026-11-01-15 — 索引期 Tantivy 提交频率过高（每分钟 8–42 次 `save metas`），与查询 p95 抖动同窗

- 严重性：P3（性能观察，尚未确认为缺陷）
- 发现时间：2026-11-01 23:03 CST
- 状态：**已记录，未修改**

### 现象

索引进行中，`tantivy::indexer::segment_updater: save metas` 在 2026-11-01T14:55Z–15:04Z
按分钟统计为：30 / 18 / 24 / 22 / 8 / 36 / 20 / 42 / 26 / 8。
即 **每分钟 8–42 次提交（每次都伴随 `Running garbage collection`）**，
平均每 **1.4–7.5 s** 提交一次，期间 `lane.photo_pipeline` / `lane.vlm` / `lane.picodet` 仍在输出。

同一窗口内查询探针（23:01:28 CST，generation 10,205）测得：
`电影` p50 30.3 ms / p95 **49.0 ms**；`人物` p50 29.6 / p95 35.3 ms；`电影 风景` p50 17.3 / p95 28.7 ms。
作为对照，22:51 的 `电影 风景` p95 为 17.9 ms、22:41 为 37.9 ms，抖动呈间歇性。

### 影响

1. 查询 p95 出现 18→49 ms 的间歇上跳，用户可感知为偶发卡顿（当前仍 <50 ms，未突破体验红线）。
2. 高频 commit + GC 会增加写放大与磁盘 I/O，对 HDD/NAS 与低端 SSD 影响更大。
3. 现有性能基线中 p95 采样点未区分「提交高峰」与「空闲期」，后续回归比较可能被噪声掩盖。

### 是否缺陷（待决策）

已定位到来源（只读审查，未改代码）：`crates/ps-search/src/tantivy_backend.rs:1949-1978` 的 `apply_batch`
**对每个批次无条件 `writer.commit()`**（1964 行）；`MAX_BATCH_OPS` 只限制上限，不设下限与时间窗。
`crates/ps-engine/src/lib.rs:9774-9789` 的 `apply_chunked` 只按 `MAX_BATCH_OPS` 切大块，**不合并小批次**；
引擎内多处调用是单条提交（例如 `lib.rs:6998` 的 `apply_chunked(..., &[object_op], ...)`）。

因此链路是：单条 op → 一次 commit → 一个 1 文档级小段；日志里 `max_doc: 4` 的合并输入正是这类小段。

**是否算缺陷需业务取舍**：逐 op commit 提供最强崩溃恢复粒度（崩溃最多丢 1 条），
代价是段碎片与 merge/GC 抖动。修改前必须同时给出恢复语义与性能数字，不能只优化吞吐。

### 修复方向（未实施，等决策）

1. 定位 writer commit 触发点，记录每批的字节数、条数与 commit 耗时（micros）。
2. 将提交策略改为「字节阈值优先 + 时间窗兜底」（例如 ≥16 MB 或 ≥1 s，先实测标定）。
3. 对 `save metas` + GC 单独计时，量化单次提交成本与写入放大。
4. 查询侧性能测试分「commit 高峰」与「空闲」两种状态分别取 p50/p95，避免混样。
5. 任何提交策略变更必须重跑 AGENTS.md §24 的恢复测试（kill before / during / after commit）。

### 验收要点

- 同等工作量下 `save metas` 次数下降 ≥80%；
- 提交高峰期的查询 p95 不超过空闲期的 1.5 倍；
- 崩溃恢复后索引一致，无重复或漏更新；
- 写放大（写字节 / 索引字节）有前后对比数字。

### 实测补充（2026-11-01 23:15 CST，只读）

同一日志进一步显示「小段不断产生 → 不断合并」的循环：

- `Starting merge` 按分钟统计（15:05Z–15:14Z）：6 / 6 / 10 / 4 / 4 / 7 / 3 / 4 / 8 / 5 次，即**每分钟 3–10 次合并**。
- 最近 10 次 `End merge` 的输出 `max_doc` 分别为 16 / 87 / 8 / 4 / 4 / 28 / 15 / 66 / 4 / 5，
  **绝大多数是两位数甚至个位数的微型段**。例如 15:11:09Z 一次合并把 4 个段合成 `max_doc: 4`。
- 该合并窗口与查询探针 23:11:30 CST 的 `人物` p95 63.5 ms 完全重叠；同一分钟的 `电影` p95 仅 26.4 ms、
  `电影 风景` p95 17.8 ms，说明抖动集中在合并发生时，而非全局退化。

⇒ 结论（待决策，未修改）：问题更像是**写入批量过小**导致段碎片化，
而非 Tantivy merge 策略本身有缺陷；应先量化每批条数与字节数，再考虑「字节阈值 + 时间窗」提交。
### 段普查（2026-11-01 23:40 CST，只读读取 meta.json）

- `content-index/meta.json`：**21 个活段**，`max_doc` 升序为
  1,1,1,1,1,2,2,10,13,16,28,98,220,252,339,1010,4181,5417,17925,18098,80055，合计 127,671。
  其中 **7 个段只有 1–2 篇文档**，另有 10/13/16/28 四段低于 30 篇。
- `object-index/meta.json`：**9 个活段**，`max_doc` 为 17,17,17,18,67,70,275,276,15522，合计 16,279。
- 段数本身不算失控（18–21 段在常规区间），但**微小段长期存活**说明合并阈值把它们留在活集合里，
  每次查询都要跨 21 个段做 posting 迭代 ⇒ 与 p95 抖动一致，也与「1 条 op 一次 commit」吻合。
- 该测量不改动任何文件，只读取 `meta.json`。

### merge 资源代价实测（2026-11-02 01:29 CST，只读，因果证据）

首次把采样器读数与日志 merge 窗口做到秒级对齐：

- `resources.csv` 在 01:27:41 CST 采样到 `personal-indexd` Private **1,916.6 MB**、CPU **1.24 核**（当时会话最高）。
- 日志在 `17:28:08.385Z`–`17:28:18.993Z`（CST 01:28:08–01:28:19）连续输出 5 组 `Starting merge` / `End merge`，
  紧接着 `lexical segment governance merged object_segments=7 object_merges=2 content_segments=21 content_merges=2`。
- 该行同时给出前后段数变化：上一轮为 `object_segments=12 content_segments=24`，本轮降到 `object 7 / content 21`。
- 75 s 后（01:28:56）直接读数回落至 Private **1,887.0 MB**，即尖峰 +33.4 MB 在 merge 结束后释放。

⇒ 结论：merge 期间 indexd 会出现 30–120 MB 量级的瞬时私有内存与 ~1.2 核 CPU 占用，
     属「合并期峰值」而非持续泄漏；对 §17.22 / §17.25 中 >1,950 MB 的单点读数应按同一口径判读。
     若要进一步降低这一峰值，需在 §「修复方向」第 1 条之外增加「merge 期间内存峰值」的采样指标。
### 代码参考

`crates/ps-search/src/tantivy_backend.rs:1949-1978`（`apply_batch` 每批 commit）、
`:1964`（`writer.commit()`）、`:266-273`（`NoMergePolicy` + 同步合并）；
`crates/ps-engine/src/lib.rs:9774-9789`（`apply_chunked`）、`:6998`（单条提交示例）。
日志来源：`_tmp/e2e-measure/log-preserve/indexd-history.log`。
本轮为只读观测，未改 production code。
### 实测补充（2026-11-01 23:59 CST，只读）

- `07:59:54.738Z` 与 `07:59:54.820Z` 连续出现两次 `Starting merge`，两次 `End merge` 的 `max_doc` 均为 **4**。
- `07:59:54.790–54.876Z` 内出现 **4 次 `save metas`**，每次后紧跟 `Running garbage collection`。
- 同秒 `lexical segment governance merged object_segments=10 object_merges=1 content_segments=22 content_merges=1`。
- ⇒ 与 23:15 / 23:40 的观测一致：小批次持续制造微型段，同步合并与 GC 在查询窗口内造成抖动。

## KI-2026-11-02-16 — 网络盘瞬时离线触发 source offline，doctor 状态塌陷且进度口径与真实扫描不一致

- 严重性：P2（可用性与状态可信度，尚未修改）
- 发现时间：2026-11-02 04:01 CST
- 状态：**部分修复（2026-11-18）**：backoff 停放风暴与 flag 被吞已修，见本节「实施记录」；
  `object_docs` 塌陷归因、doctor `files` 口径、分阶段进度仍未关闭

### 现象

- `2026-11-01T20:00:56.799500Z` 日志：
  `source scan failed with a transient I/O error; marking source offline root=6 path=Z:\Library\电影\Other\zhcn error=不能访问网络位置。… (os error 1231)`。
- 紧随其后 `reconcile removed nothing: scan was incomplete; retaining unvisited state rows ... files_seen=0`。
- doctor 04:01:11：`object_docs=2`、`content_docs=71,064`、`heavy=0`、`files=0`、`expected=0`、`offline=yes`。
  03:44:42 的正常状态为 `object_docs=15,524`、`content_docs=139,585`、`heavy=3,406`。
- doctor 04:05:43 与 04:10:54 已恢复 `offline=no`，但仍为 `object_docs=2`、`content_docs=71,064`、`files=0`、
  `expected=15,658`；20 秒后仅 `hashes` 从 19,312c 增至 19,315c，其他字段不变。
- 同期日志仍在输出视频 fan-out 扫描与 `single-pass video fan-out partially recovered`，
  说明真实扫描并未停在 `files=0`。

### 影响

1. 用户看到的索引状态与真实扫描进度不一致，无法从 doctor / 设置页判断是否真正完成。
2. 网络盘瞬时错误会把 source 标为 offline，并伴随可见文档数骤降；是否会导致重复重索引需继续观察。
3. `light.reconcile` 在恢复后出现 3.4–4.2 次/s 的短时风暴，虽在 30 秒内归零，但会与查询/合并在同一窗口竞争。
4. 若 `object_docs` 无法恢复，搜索召回与去重结果可能暂时失真。

### 修复方向（未实施，等决策）

1. 区分“扫描失败/不完整”与“源离线”，为瞬时 I/O 错误增加有限重试与 grace period，避免单次错误触发状态塌陷。
2. 定义可对外展示的分阶段进度：扫描发现、元数据入库、轻量特征、heavy 队列、提交完成，分别给出分子/分母。
3. doctor 的 `files` 字段应来自当前扫描快照，而不是仅在 reconcile 完成时更新；无活跃扫描时明确显示 `unknown/idle`，不能显示 0。
4. reconcile 风暴需限速或合并触发，避免恢复后每秒多次启动。
5. 为重连后的状态恢复增加测试：瞬时断网、权限拒绝、目录暂时消失、恢复后索引一致性。

### 验收要点

- 单次瞬时 I/O 错误不改变已提交的 `object_docs/content_docs` 可见值；
- 恢复后 10 分钟内状态能回到离线前水平，且无重复文档；
- 进度字段与实际扫描文件数误差可解释，并且每个阶段都有独立进度；
- `light.reconcile` 恢复期触发频率有硬上限。

### 实施记录（2026-11-18，部分修复）

**根因（代码级确认）**：`reconcile()` 原先在**消费** `reconcile_requested`、清空 `pending.overflow`、
开启 `light.reconcile` 计时 span **之后**，才读取 source 行判断是否处于 offline backoff 停放窗口。
停放期间这些 flag 已被清空，但持久 `root.needs_reconcile` 仍为真、`last_reconcile` 不更新，
于是 90 ms 维护 tick 每次都重新进入 `reconcile()` 并记录一次 span —— 这正是报告里的
3.4–4.2 次/s 风暴；被吞掉的 request/overflow 也可能丢失 watcher 事件提示。

**修复**：

- 新增 `Indexer::source_parked_offline()`：一次有界 state 读；行损坏/不可读退化为“未停放”，
  让 `reconcile()` 暴露真实错误，而不是静默跳过。
- `needs_reconcile()` 在停放窗口内直接返回 `false`，且不消费任何 flag。
- `reconcile()` 把停放检查移到 timing span 与 flag 消费之前；停放 pass 返回
  `offline=true, deferred=true`，不扫描、不清 `reconcile_requested` / `pending.overflow`。
- 窗口到期后由既有 cadence 与持久 root flag 自动重试；完整且非空的扫描仍走既有
  `source_clear()` 清行逻辑。

**测试（新增 2 例，均通过）**：

- `needs_reconcile_parks_offline_source_until_backoff_elapses`：停放窗口内即使显式 request
  加 overflow 也不返回 `true`，且不消费 flag；`retry_after_ms` 到期后返回 `true`。
- `parked_reconcile_keeps_flags_and_reports_deferred`：停放 pass 返回 deferred/offline 且保留两个
  flag；窗口到期且根目录恢复内容后，pass 正常完成并 `source_clear()`。

**回归**：`cargo test -p ps-engine --lib` 1150 passed / 0 failed；
`cargo fmt --all -- --check` 通过；`cargo clippy -p ps-engine --all-targets -- -D warnings` 通过。

**仍未关闭（本条目剩余部分）**：

1. `object_docs=2` 塌陷的归因未完成。已确认 `diff_against_state(rows, collect_removes=false)` 不产生任何
   removals、瞬时错误路径不会删除已提交行，因此塌陷来源只能是提交/发布时序或 doctor 读到的实例与
   indexd 不一致；需单独排查。
2. ~~doctor `files=0` 的显示口径~~ —— **已修（2026-11-18）**：`ps-cli format_index_status`
   不再把 `expected_files == 0` 打印成数字分母。未发布完整普查的 root 显示
   `expected=unknown`，汇总行显示 `scan expected_total=unsettled unknown_roots=N`
   （离线 root 除外，仍以 `offline=yes` 表达）。`expected_files == 0` 的既有语义
   “unknown/truncated/denied/deferred” 未改变，因此不需要 IPC 改版。
3. ~~分阶段进度尚未剥离各阶段分子/分母~~ —— **已交付（KI-2026-11-08 之后）**：
   `IndexStatus.heavy_done` / `heavy_pending` / `heavy_in_flight` 提供 heavy 独立分母，
   GUI `insights/ServiceStatusLine.h` 分别渲染“轻任务进度”和 heavy 进度，任一 backlog
   不再封顶另一阶段。此处从 KI-16 移除。
4. staging 二进制尚未重建，尚未在真实 UNC 断连场景复测。

### 证据来源

`documents/audit/reports/OmniRepere_Index_Session_Report_2026-11-01.md` §17.40；
`_tmp/e2e-measure/log-preserve/indexd-history.log` 第 254,792–254,793 行。
本轮只读观测，未改 production code。

## KI-2026-11-02-17 — llama-server 生命周期日志缺失；heavy 累计计数器时间戳停滞

- 严重性：P3（可观测性/测量口径）
- 发现时间：2026-11-02 04:11 CST
- 状态：**部分修复（2026-11-21）：生命周期日志与 worker 退出原因已落地；采样脚本口径待改**

### 现象

- `llama-server` PID 71188 最后采样 04:00:50：Private 1,301.0 MB、CPU 0.00；
  04:02:53 起进程表消失。与 60 秒空闲 TTL 卸载时间吻合，但保留日志中没有显式 unload/exit 记录。
- `heavy-cumulative.csv` 第二列持续为 `2026-11-01T07:27:51Z`，数值在 04:02–04:06 保持 photo 4,875 / video 2,891；
  而 03:44:30 为 photo 2,766 / video 1,593。该变化无法从现有日志解释。
- `llama-server` 退出后 indexd Private 仍在 1.86–1.89 GB，说明 VLM 卸载并未降低该进程的常驻内存。

### 影响

1. 无法证明模型退出是正常 TTL 卸载还是异常终止，影响资源报告可信度。
2. heavy 计数与时间字段不一致，后续 E2E 统计可能误把陈旧值当作实时值。
3. 模型卸载后的内存收益被高估或误归因。

### 修复方向（未实施，等决策）

1. 为模型 worker 增加明确生命周期日志：spawn、ready、idle timer start、unload、exit code、stderr 摘要。
2. heavy 计数器输出“采样时间、更新时间、重置原因、累计起点”，避免单一时间戳歧义。
3. 资源采样记录进程是否存活，并对消失 PID 标注 `exited`，而不是静默缺行。
4. 单独审计 indexd 在模型全部退出后的常驻内存归属。

### 验收要点

- 每次模型退出都能在日志中定位原因与退出码；
- heavy 计数的时间戳与数值同步更新；
- 模型退出后 5 分钟内资源报告能区分“模型已卸载”和“进程仍驻留”。

### 证据来源

同 §17.40；`_tmp/e2e-measure/resources.csv`、`_tmp/e2e-measure/heavy-cumulative.csv`。

### KI-16 追加证据（2026-11-02 04:27 CST，只读）

- `data/object-index/meta.json`（LastWriteTime 04:00:48，opstamp=116672）只剩一个活段
  `2d9e0378-2315-42c2-a363-c715cebd35f2`，`max_doc=2`；旧段
  `18190c44c756489fb39eaf51e3507717` 留有 `...116669.del`（346 B，04:00:42）。
- 塌陷时间点 20:00:38–20:00:48Z，早于 20:00:56Z 的 `os error 1231` offline WARN 约 18 秒。
  ⇒ `object_docs=2` 既不是纯显示口径问题，也不是“离线后重建”的必然结果；
  reconcile 删除标记与显式段合并路径需要单独审计。
- 同窗口 `light.reconcile` 频次从每分钟 1–2 次升至 20:01 的 115 次（`micros=3–6`），
  20:01:26 后停止。需检查 reconcile 触发节流与失败退避。
- 04:27:38 仍未恢复：`object_docs=2`、`files=0`、`hashes=19423c`，`meta.json` 无新写入。
- 评级暂不修改；统一修复前建议按 P1 看待（用户可见数据长时间丢失）。

### 修复记录（2026-11-21，只加日志，不改索引结构与持久化）

1. `crates/ps-engine/src/lib.rs` `VlmPlane::session`：首次 spawn 成功输出
   `vlm session spawned engine=<engine> data_dir=<dir>`；spawn 失败一次性输出
   `vlm session unavailable; caption lane disabled for this engine`，随后 memo，不刷屏。
2. `VlmPlane::stop_session`：输出 `vlm session stop requested (idempotent) had_session=<bool>`，
   区分「真的停了子进程」与「空调用只重置 memo」。
3. `HeavyPlaneHolder::ensure_open`：成功输出 `heavy model plane opened l2_clip=<bool>`；
   失败从无上下文的 `eprintln!` 改为结构化 `tracing::warn!`，带 `l2_clip`。
4. `HeavyPlaneHolder::unload`：输出 `heavy model plane unloaded; releasing shared vlm session had_plane=<bool>`。
5. `crates/ps-engine/src/heavy.rs` `run_heavy_worker`：启动时记录 batch / idle_ttl_ms / tick_ms；
   四个退出点分别记录 `idle check` / `policy parked` / `queue empty` / `mid-batch` 与 pending 深度；
   idle TTL 卸载区分 `policy parked` 与 `queue empty` 两种触发原因。

验证：`cargo fmt --all -- --check` 通过；
`cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；
`cargo test -p ps-engine --lib` 1259 passed / 0 failed。

仍未关闭（剩余三项均为测量口径或独立性能审计，不是本次代码缺口）：

- 第 2 项 heavy 计数时间戳：`heavy-cumulative.csv` 由 `_tmp` 外部采样脚本生成，停滞来自脚本只写累计起点。
  引擎侧 `heavy_done` 经 `DurableCountSnapshot`（`HEAVY_DONE_STATUS_CACHE_TTL = 10 s`）返回，
  口径是「最多滞后 10 s」，不是无限陈旧，无需改 IPC。
- 第 3 项「资源采样对消失 PID 标注 exited」属外部采样脚本口径，不在 production code。
- 第 4 项 indexd 全模型退出后的常驻内存归属：已知空闲 Private ≈1.37 GB，属独立分配器级审计（性能观察项），
  与本条日志缺失无关。
### KI-16 追加证据（2026-11-02 04:48 CST，只读）

- 04:48:43 CST：`object_docs=2`、`content_docs=71064`、`pending=0`、`heavy=0`、`files=0`、
  `expected=15658`、`skipped=136`、`hashes=19645c`、`offline=no`；object 停滞已超过 48 分钟。
- `object-index/meta.json` 仍为 04:00:48、`opstamp=116672`、1 个段、`max_doc=2`；
  `content-index/meta.json` 为 04:00:42、16 个段、`max_doc=98032`、`deleted=26968`。
- 代码核查：`crates/ps-engine/src/lib.rs:4635 rescan_all` 会先对 object/content 调用
  `delete_all_documents()`；`crates/ps-search/src/tantivy_backend.rs:1803` 只 commit、不单独记录 delete_all 日志。
  保留日志与当前日志均未见 `rescan armed; state rows cleared`，因此目前只能列为“可能路径”，不能断定。
- 另一种同样成立的路径是 `light.reconcile` 批量删除：20:00:42Z reconcile 约 56.6 s，
  20:00:48Z 旧段 `18190c44 (max_doc=1944)` 合并为 `2d9e0378 (max_doc=2)`，
  20:00:56Z 才出现 NAS offline WARN。
- 待审计：全量重建入口与日志、delete_all 可追溯性、reconcile 删除/保留边界、object 重建停滞、NAS 重试退避。
- 当前仍判定为 **重建停滞，不是完成**；不重启、不暂停、不修改 production code。- 05:25:49 CST 部分恢复：`object_docs=2 → 1002`；`object-index/meta.json` 更新到 05:17:29，
  `opstamp=118676`、3 段、`max_doc=1002`、无 deletes；content 仍为 71,064，heavy 仍为 0，
  `hashes=20146c`，查询 hits 仍 2/8/11/2。结论：写入恢复，但重建未完成。
- KI-16 追加证据（2026-11-02 06:07–06:08 CST，只读）：`doctor` 为 `doctor warn reconcile`，
  `object_docs=1002`、`content_docs=71064`、`pending=0`、`heavy=0`、`files=0`、
  `expected=15658`、`skipped=136`、`hashes=20724c/0r`、`offline=no`；
  `object-index/meta.json` 仍为 05:17:29、`opstamp=118676`、3 段（513+487+2）、无 deletes，
  已约 50 分钟无新写入；content 仍 16 段、`max_doc_sum=98032`、`deletes_sum=26968`。
- 06:07:22 查询 hits 仍为 10/20/19/2（离线前基准 20/20/20/6），但 p50 回落至
  16.4/19.6/23.6/13.2 ms，p95 为 30.3/23.8/25.0/15.0 ms；说明 05:57 的高延迟与
  当轮 ASR/light 扫描突发相关，后台扫描对前台查询的干扰是波动的，而非固定退化。
- 新增视频 fan-out 证据：06:08 前后两条视频日志为
  `single-pass video fan-out partially recovered ... Output file does not contain any stream`，
  `keyframes=8 cues=0`，samples 分别为 9,600,000 与 7,007,915。视频关键帧已抽取，
  但 ASR/字幕 cue 为 0，属于“部分恢复”，需审计视频 fan-out 的成功判定与 cue 缺失处理。
- 资源：indexd Private 1,877.8 MB / WS 1,071.9 MB；06:04→06:07 累计 CPU +38.8 s，
  约 0.20 核；`llama-server` 仍未启动；`indexd-history.log` 达 36,521,612 B。
- 当前判定：**object 平面部分恢复后持续停滞；重任务未恢复；整体索引未完成。**
- KI-16 追加证据（2026-11-02 06:15–06:17 CST，只读）：object 平面从 1,002 推进到 **2,002**；
  `object-index/meta.json` 在 **06:12:32** 写入，`opstamp=120683`、2 段（1,000+1,002）、
  3,883 B、无 deletes。上一次写入为 05:17:29，间隔 **55 分 03 秒**新增 1,000 个文档，
  约 **18.2 docs/min（≈1,090 docs/h）**；按 `expected=15658` 外推剩余约 13,656 个 object，
  在当前速率下约需 **12.4 小时**。object 写入并非完全停滞，但吞吐异常低，
  需作为独立索引性能问题审计（批次提交频率、每批上限、reconcile 重扫描、NAS I/O 等待）。
- `content_docs` 仍为 71,064，`heavy=0`、`pending=0`、`files=0`、`hashes=20820c`、`offline=no`；
  仍为 `doctor warn reconcile`。`llama-server` 仍不在进程表。
- 06:17:23 查询：`风景` hits 15、p50 20.0/p95 28.2 ms；`电影` 20、21.7/25.1 ms；
  `人物` 20、23.7/26.3 ms；`电影 风景` 2、13.6/14.8 ms。命中随 object 增加而回升，
  但仍未完全达到离线前基准。
- 资源：indexd Private 1,878.0 MB / WS 1,072.3 MB；06:07→06:15 约 0.46 核平均；
  `indexd-history.log` 36,584,966 B；新增多条视频 fan-out `cues=0` WARN。
- KI-16 追加证据（2026-11-02 06:27–06:29 CST，只读）：object 仍为 2,002，
  `object-index/meta.json` 停在 06:12:32（约 17 分钟无写入），`opstamp=120683`、2 段；
  `content_docs=71064`、`pending=0`、`heavy=0`、`files=0`、`hashes=20999c`、`offline=no`。
  object 写入呈“约 1,000 文档一批”的间歇提交形态，批次间隔尚不稳定。
- 查询 06:27：hits 15/20/20/2；p50 20.6/22.6/23.9/14.0 ms；p95 24.2/26.7/24.6/15.1 ms，稳定。
- 资源：indexd Private 1,878.0 MB / WS 1,072.5 MB；06:15→06:29 约 0.33 核平均。
- **KI-18 候选（待正式编号）视频字幕抽取系统性失败**：日志中
  `single-pass video fan-out partially recovered` 共 1,550 条，`cues=0` 同为 1,550 条（100%）；
  stderr 均为 `Output file does not contain any stream`（`[out#0/srt]`），
  但 `keyframes=8` 正常、`samples` 为数百万至千万级。关键帧成功、SRT 输出失败，
  需审计 ffmpeg 命令、字幕流选择、编解码器兼容与 cues=0 的成功判定。
## KI-2026-11-02-18 — 视频 fan-out 字幕抽取 100% 产出 cues=0（已修复）

- 现场证据（2026-11-02 06:29 CST，只读）：`indexd-history.log` 中
  `single-pass video fan-out partially recovered` 共 **1,550** 条，其中 `cues=0` 同为 **1,550** 条。
- 典型日志：`stderr="[out#0/srt] Output file does not contain any stream"`，
  同时 `keyframes=8`、`samples` 为数百万至千万级。
- 影响：关键帧抽取成功，但 SRT/字幕输出系统性为空；ASR 文本是否也随之缺失需核实，
  视频语音检索可能实际不可用。
- 待审计（不改代码）：ffmpeg 参数与输出流选择、容器/编码兼容性、cues=0 是否被错误判定为“部分恢复”、
  ASR lane 与字幕 lane 的职责边界、失败重试与幂等。
- 当前仅记录，不重启、不停机、不修改 production code。
- KI-16 追加证据（2026-11-02 06:46 CST，只读）：`doctor warn heavy-pending,reconcile`；
  `object_docs=2378`、`content_docs=73004`、`pending=0`、**`heavy=2313`**、`files=2376`、
  `expected=15658`、`skipped=136`、`hashes=21267c`、`offline=no`。
  object meta 06:35:01 / `opstamp=121439` / 4 段 / 2,378；content meta 06:35:03 / 18 段 /
  `max_doc_sum=99972` / deletes 26,968 / 可见 73,004。
- heavy 队列已恢复，但 `llama-server`、`llama-cli` 均不在进程表；重任务处于排队而非推理。
  `heavy-cumulative.csv` 仍停在 04:37:14，未反映 heavy=2313，测量口径需修正。
- 06:37:26 查询：hits 17/20/20/2；p50 25.6/27.9/33.8/28.3 ms；
  p95 35.7/45.9/61.7/**102.8** ms。两词查询 p95 超过 100 ms，与 heavy 队列恢复同窗；
  尚不能归因于 VLM（进程未启动）。
- 磁盘：C 剩余 23.68 GiB、D 剩余 36.91 GiB、Z 剩余 1,991.72 GiB。
- 资源：indexd Private 1,877.8 MB / WS 1,072.5 MB；06:29→06:46 约 0.40 核平均；
  GUI WS 由 114.8 MB 升至 133.8 MB。
- KI-17 追加证据（2026-11-02 06:57–06:59 CST，只读）：`heavy=2313` 自 06:46 起至少 12 分钟
  未消化；`object_docs=2378`、`content_docs=73004`、`pending=0` 均无变化；
  `llama-server` / `llama-cli` 仍未出现在进程表。
- `indexd-history.log`（36,992,440 B）与 `indexd.log`（492,743 B）均无 heavy 阶段行、
  无 VLM 行、无 worker/模型加载行；indexd 累计 CPU 06:46→06:57 仍增加 251.5 s（约 0.36 核），
  即进程在忙，但没有可归因的 heavy 产出。
- `resource governor` 日志最后一条为 2026-11-01T20:05:33Z（CST 04:05），已约 2h53m 无输出；
  heavy 排队期间缺少调度决策可见性，无法判断是 idle 门控、队列阻塞还是 worker 未拉起。
- 06:57 查询 p50 20.3/25.7/25.5/15.3 ms，p95 27.8/27.6/29.3/16.6 ms，06:37 的 p95 102.8 ms 未复现。
- KI-16 追加证据（2026-11-02 07:09 CST，只读）：`object_docs=2908`、`content_docs=76196`、
  `pending=0`、`heavy=2836`、`files=2906`、`hashes=21551c`、`offline=no`；
  object meta 07:04:17 / `opstamp=122506` / 3 段 / 2,908；content meta 07:04:18 / 17 段 /
  `max_doc_sum=103164` / 可见 76,196。object/content 继续增长。
- KI-17 追加证据（07:09 CST）：heavy 由 2,313 升至 **2,836**，仍无 `llama-server`/`llama-cli`；
  两个日志轮转文件均无 heavy/VLM/worker/模型加载行；governor 最后一条仍为 04:05 CST。
  heavy 队列在增长，未见消费。
- 资源：indexd Private 1,879.0 MB、**WS 1,707.2 MB**（06:57→07:09 +634.4 MB），
  累计 CPU 61,609.9 s，约 0.51 核平均。
- 查询 07:07：hits 20/20/20/3（恢复至离线前水平）；p50 33.2/38.7/40.0/22.4 ms，
  p95 58.9/53.5/60.7/38.2 ms，延迟随索引负载上升。
- KI-16 追加证据（2026-11-02 07:26 CST，只读）：`object_docs=2908`、`content_docs=76196`、
  `files=2906` 连续 17 分钟不变；object meta 停在 07:04:17、content meta 停在 07:04:18，
  已约 22 分钟无提交；但 `hashes` 由 21551c 增至 **21783c**，扫描仍在推进。
- KI-17 追加证据（07:26 CST）：`heavy=2836` 保持在 06:46 恢复后的高位且不消费；
  `llama-server`/`llama-cli` 仍不存在；indexd WS 1,707.3 MB 未回落，累计 CPU 61,955.4 s，
  07:09→07:26 约 0.335 核平均。
- 查询 07:17：hits 20/20/20/3；p50 19.5/27.1/23.9/13.6 ms；p95 20.4/36.4/35.1/15.4 ms，
  延迟回落，命中维持离线前水平。
- 现场特征：**扫描持续 + object/content 提交停滞 + heavy 队列积压不消费**，需作为整体调度问题审计。
- KI-16 追加证据（2026-11-02 07:43 CST，只读）：object 3,546、content 78,552、files 3,544；
  object meta 07:42:18 / `opstamp=123786` / 5 段；content meta 07:42:19 / 19 段 /
  `max_doc_sum=105520` / 可见 78,552。07:04→07:42 约 38 分钟无提交后恢复提交。
- KI-17 追加证据（07:43 CST）：heavy 3,460；object 与 heavy 差值仅 65→86（06:46→07:43），
  heavy 增量几乎 1:1 跟随新增 object，符合“新增对象全部入队、worker 未消费”。
  仍无 `llama-server`/`llama-cli`、无 heavy/VLM 日志。
- 资源：indexd Private 1,879.0 MB / WS 1,708.3 MB；07:26→07:43 约 0.354 核平均。
- 查询 07:37：hits 20/20/20/3；p50 20.9/22.9/24.9/16.0 ms；p95 30.5/34.9/29.1/17.9 ms。
- 磁盘：C 剩余 23.55 GiB（较 07:26 减少约 0.13 GiB）；D 36.88 GiB；Z 1,991.72 GiB。
- KI-16 追加证据（2026-11-02 08:02 CST，只读）：`object_docs=3546`、`content_docs=78552`、
  `files=3544` 与 07:59 完全一致；object meta 停在 07:42:18、content meta 停在 07:42:19，
  已约 20 分钟无提交；`hashes` 由 22180c 增至 **22194c**，扫描仍在推进。
- KI-17 追加证据（08:02 CST）：`heavy=3460` 自 07:43 起 19 分钟零变化；
  `llama-server`/`llama-cli` 不存在；resource governor 日志最后一条为 04:05 CST，静默约 4 小时。
- KI-18 追加证据（08:02 CST）：`single-pass video fan-out partially recovered` 累计 **2,147 条，
  全部 `cues=0`**；重扫中仍在新增（08:02:03Z / 08:02:09Z / 08:03:06Z），
  说明字幕/ASR 输出失败不是一次性历史问题，而是当前路径持续失败。
- 测量缺口（08:02 CST，非产品缺陷）：`heavy_counter.ps1`（PID 101772）已退出，
  `_tmp/e2e-measure/heavy-cumulative.csv` 最后一行 04:37:14。
  按只读约束未重启，heavy 深度后续仅依赖 doctor 快照。
- 观察项（08:02 CST）：OmniRepere GUI（隐藏窗口）Private 197.8→233.7 MB、
  WS 114–134→204.1 MB，约 19 分钟内上升，需在下一轮确认是否为稳定缓存或泄漏。
- KI-16 追加证据（08:28 CST）：object/content meta 停在 07:42:18/07:42:19，
  **停滞 46 分钟**，超过此前 38 分钟记录；`object_docs=3546`、`files=3544` 不变，
  但 `hashes` 22,194→22,565（08:02→08:28，约 14/min），扫描仍在推进。
- KI-17 追加证据（08:28 CST）：`heavy=3460` 自 07:43 起 45 分钟零变化；
  indexd 累计 CPU 仅约 0.36 核平均，未见 heavy worker 活动；模型进程仍不存在。
- KI-18 追加证据（08:28 CST）：fan-out WARN 累计 **2,338 条，全部 `cues=0`**；
  新增 stderr 形态 `[h264] SEI type 5 size 634 truncated`（源文件截断/损坏），
  仍需区分“源文件不可解”与“抽取命令本身错误”两类成因。
- 观察项修正（08:28 CST）：indexd Private/WS 在 1,879–1,916 MB / 1,707–1,744 MB 波动，
  08:15 的 +25 MB 已回落，暂不判定为泄漏。
- KI-16 追加证据（08:45 CST）：提交于 **08:39:18** 恢复，object meta 由 07:42:18（5 段/3,546）
  变为 08:39:18（**4 段/4,546**，`opstamp=125793`，`generations` +1），一次提交 1,000 条；
  停滞时长按时间戳修正为 **57 分钟**。content meta 仍为 07:42:19，object/content 提交不同步。
- KI-17 追加证据（08:45 CST）：`heavy=3460` 在 object +1,000 后仍不变，
  推翻“heavy 随每个对象 1:1 增长”的简单解释；heavy 口径需代码确认。
- 资源（08:45 CST）：提交后 indexd Private 1,879.0 MB / WS 1,707.6 MB，
  验证 1,904–1,916 MB 峰值为未提交批次缓冲，提交即释放。

### 结论（2026-11-20）
- 根因：`extract_video_bundle` 的单进程三 lane 命令在容器缺少字幕流时被 ffmpeg 整体拒绝
  （`[out#0/srt] Output file does not contain any stream`），返回的 `Unreadable` 使
  keyframes 与音频 lane 一起丢失；`cues=0` 是“整条命令失败”的副产物，不是字幕解析器的问题。
- 修复：`crates/ps-media/src/pipeline.rs` 新增 `LaneKind` 与 `PipelineOutcome::absent_lanes`；
  `split_lanes` 在整体命令被拒后逐 lane 重试，缺失流记为 absence 并 `continue`，
  其余 lane 原样保留；`degraded` 只在真的产出部分字节时置位。
- 观测：`crates/ps-engine/src/indexer.rs::fanout_verdict` 把三种结果分开——`Degraded` 仍打
  `warn!`（带 stderr 尾部），`LanesAbsent` 降到 `debug!`（带 lane 名单），`Complete` 静默。
  缺流不再冒充“部分恢复”。
- 验收：`embedded_subtitle_stream_yields_cues`（lavfi 合成视频 + 正弦音频 + `mov_text` 字幕）
  断言 `cues.len()==2`、含“你好世界”、keyframes 与音频均在、`absent_lanes` 为空、`!degraded`；
  `subtitle_less_container_still_yields_keyframes_and_audio` 断言
  `absent_lanes == [Subtitles]`、`!degraded`。
- 2026-11-02 的 1,550 条 `cues=0` 现场读数因此解释为：该批容器无内嵌字幕流 + 旧版整体命令被拒，
  不涉及数据损坏，也不需要重索引（索引结构未变）。
## KI-2026-11-02-19 — content 索引平面提交停摆：object 持续 +1,000/批，content 冻结 1 小时以上

### 现象
- 2026-11-02 07:42:19 之后，`content-index/meta.json` 的 `LastWriteTime`、段数（19）、
  `max_doc_sum`（105,520）、`deletes_sum`（26,968）、`opstamp`（714,974）全部不再变化；
  `doctor` 的 `content_docs` 恒为 78,552。
- 同期 object 平面正常提交：08:39:18（+1,000，4 段/4,546）、09:19:04（+1,000，6 段/5,546），
  `generations object` 11848→11849→11850。
- 截至 09:24，content 已冻结 **1 小时 37 分**，期间扫描 `hashes` 由 21,981 增至 23,608。

### 影响
- 新扫描文件只进入 object（文件名/路径）平面，不进入 content（正文/OCR/ASR/语义）平面，
  文本与语义检索看不到新增内容；
- 查询命中长期停在 20/20/20/3，无法用 hits 判断索引是否真正推进；
- 若 content 提交依赖合并或预算触发，当前节奏可能导致首轮索引“看起来在跑、实际不可检索”。

### 待确认（未改代码）
- content writer 是否被 merge 阻塞、预算耗尽或批次未达提交阈值；
- object 与 content 提交是否共用同一 commit 节拍（当前明显不同步）；
- `content_docs` 是否包含 deletes 口径差异（105,520-26,968=78,552，与可见数一致）。

### 证据来源
- `doctor` 08:02 / 08:15 / 08:28 / 08:45 / 09:24 快照；
- `data/content-index/meta.json` 与 `data/object-index/meta.json` 的 `LastWriteTime`/`opstamp`；
- `_tmp/e2e-measure/log-preserve/indexd-history.log`（同期持续有 `light.build_docs`/`lane.asr`）。

### 状态
只记录，未修复，未重启进程。
- KI-19 追加证据（09:41 CST）：content 于 **09:28:56** 恢复提交，
  `opstamp=718861`、段数 19→**18**、`max_doc_sum=107460`、`deletes_sum=26968` →
  可见 80,492（净增 1,940）；冻结时长 **1 小时 46 分**。本次提交伴随 merge（段数减少）。
- KI-17 修正（09:41 CST）：`files` 3,544→**5,827**、`heavy` 3,460→**4,097** 均在 09:28 提交后跳变，
  说明两者跟随 content/文件级批次刷新，而非逐 object 提交更新；
  此前“heavy 1:1 跟随 object”的推断仅适用于部分区间，口径需代码确认。
- KI-18 追加证据（09:41 CST）：fan-out WARN 累计 **3,796 条**（08:28→09:41 新增 1,458），
  仍全部 `cues=0`。
- KI-17 追加证据（10:16 CST，heavy 饱和推断）：heavy 自 09:28 起恒为 **4,097**，
  期间 files 5,827→7,163（+1,336）、object 5,829→7,165；4,097 = 2¹²+1（4,096+1），
  形态与“队列上限 4,096 + 1 个在飞任务”吻合，疑为 heavy 队列饱和后不再增长/消费。
  需代码确认 heavy 字段来源、容量常量与满队列策略。
- KI-19 追加证据（10:16 CST）：content 第二次提交 **10:15:16**，`opstamp=727889`、
  18→**20 段**、`max_doc_sum=111972`、可见 85,004（净增 4,512）；
  object 同时提交 10:15:19（8→**6 段**，+1,336），双平面同步恢复。
- KI-17 追加证据（10:34 CST）：heavy 4,097 持续 1 小时以上不变（files 5,827→7,567，+1,740），
  饱和判断进一步加强；VLM/heavy worker 始终无进程、无日志。
- KI-15 追加证据（10:34 CST，merge 写放大）：content 段数 20→15、`max_doc_sum` 111,972→96,313、
  `deletes_sum` 26,968→**7,479**，可见 doc +3,830；本次 merge 清除约 1.95 万条删除记录，
  提交期（09:28/10:15/10:31）与查询 p95 波动同窗，写放大代价可量化。
- KI-19 追加证据（10:52 CST）：content 第四次提交 **10:44:13**，`opstamp=741253`、
  15→**17 段**、`max_doc_sum=99158`、`deletes_sum=7479` → 可见 **91,679**（净增 2,845）；
  object 同时提交 10:44:21（8→**7 段**，+340，`opstamp=132552`）。
  提交频率 09:28→10:15→10:31→10:44 为 47/16/13 分钟，已恢复稳定推进。
- KI-17 追加证据（10:52 CST）：heavy **4,097** 自 09:28 起持续 **1 小时 24 分** 不变，
  期间 files 5,827→7,907（+2,080）、object 5,829→7,909；`llama-server`/`llama-cli`
  仍不存在，resource governor 日志自 2026-11-01T20:05:33Z 起静默约 6.8 小时。
- KI-16 追加证据（10:52 CST）：object 7,909、files 7,907、expected 15,658，
  `offline=no` 已稳定约 6 小时 50 分；无新增 `os error 1231` 或 source offline WARN，
  塌陷后重建在持续进行，但尚未回到 04:00 前水位。
- KI-19 追加证据（11:09 CST）：content 第五次提交 **11:03:38**，`opstamp=745972`、
  17→**16 段**（merge）、`max_doc_sum=101514`、`deletes_sum=7479` → 可见 **94,035**（净增 2,356）；
  object 同时提交 11:03:30（7→**9 段**，+543，`opstamp=133642`）。
  提交间隔 09:28/10:15/10:31/10:44/11:03 = 47/16/13/19 分钟，节奏稳定。
- KI-17 追加证据（11:09 CST）：heavy **4,097** 已持续 **1 小时 41 分** 零变化，
  files 7,907→8,450（+543）、object 7,909→8,452；期间 `lane.asr`/`light.*` 正常推进，
  说明轻量流水线未被阻塞，仅 heavy 队列不消费。
- KI-18 追加证据（11:09 CST）：fan-out `cues=0` 累计 **4,710 条**（10:34 4,331，+379），
  全部 `keyframes=8 cues=0`；`cues != 0` 的样本数仍为 **0**。
- KI-16 追加证据（11:09 CST）：`offline=no`、无新增 offline WARN；object 8,452、
  files 8,450，距 expected 15,658 仍有 7,206 个文件未建立 object，塌陷后重建仍在进行。
- KI-19 追加证据（11:23 CST）：距 11:03 提交已 **20 分钟**无新提交（超过此前 13–19 分钟区间），
  object/content 的 `generations`、段数、`max_doc` 全部静止；但 `hashes` 25,892→26,186（+294）
  与日志持续输出表明处于批内累积期，暂不判定停滞。
- KI-17 追加证据（11:23 CST）：heavy **4,097** 已持续 **1 小时 55 分**；
  object 8,452 不变期间 hashes 仍在增长，说明轻量阶段正常、heavy 车道依旧零消费。
- KI-16 追加证据（11:23 CST）：files 8,450 / object 8,452 静止一轮，`offline=no` 稳定；
  距 expected 15,658 仍有 7,206 个文件未建立 object。
- KI-19 追加证据（11:38 CST）：content 平面停在 **11:03:38**，至 11:42 已 **39 分钟**未提交，
  而 object 于 11:38:01 提交（+1,000）。双平面再次出现“object 先行、content 滞后”的窗口；
  11:23→11:37 期间两者同时静止 34 分钟，属批内累积（hashes +323 佐证），非冻结。
- KI-17 追加证据（11:38 CST）：heavy **4,097** 已持续 **2 小时 10 分**；object 单批 +1,000
  提交后仍不下降，`llama-server` 依旧缺失，重分析车道持续零消费。
- KI-16 追加证据（11:38 CST）：object 9,452、files 8,450（files 按批刷新，滞后 object），
  `offline=no` 稳定；塌陷后重建继续。
- 新观测（11:38 CST，object 批量化口径）：object 提交步长反复出现 **+1,000**
  （06:12、08:39、09:19、11:38），说明提交按 1,000 doc 批次触发；
  该口径解释了为何 object_docs 长时间不动后突然跳变，与“停滞”需区分。
- KI-19 追加证据（11:55 CST）：content 仍停在 **11:03:38**，滞后已达 **52 分钟**，
  `generations content=11837` 不变；object 于 11:38 已推进到 9,452。
  滞后接近历史冻结值（106 分钟）的一半，需持续观察是否重现完整冻结。
- KI-17 追加证据（11:55 CST）：heavy **4,097** 已持续 **2 小时 27 分**；`llama-server` 缺失。
- 测量缺口（11:55 CST）：`indexd` 日志中**没有提交/合并的 INFO 记录**，
  提交时机只能通过 `meta.json` 的 `LastWriteTime` 观察；
  建议后续在提交路径增加结构化日志（已在报告中记录建议，未修改代码）。
- KI-19 追加证据（12:08 CST）：content 停在 **11:03:38**，滞后 **65 分钟**；
  object 停在 11:38:01，两者均无提交，但 hashes 仍在增长（+267/13 分钟），
  说明系统在批内推进而非整体卡死。
- 资源观测（12:08 CST，非缺陷候选）：indexd Private **1,886.5 → 1,923.2 MB（+36.7）**、
  WS 1,736.1 → 1,772.8 MB，为 10:44 以来首次明显上升；无新段文件，推测为批内缓冲。
  需下轮确认是否随提交回落，若持续单调增长则升级为内存累积问题。
- KI-18 速率观测（12:08 CST）：fan-out `cues=0` 11:42 5,078 → 12:08 **6,086**
  （+1,008 / 26 分钟，≈38.8/min），远高于此前 10.8/min，说明当前集中处理视频对象；
  `cues != 0` 仍为 **0**。
- KI-19 追加证据（12:22 CST）：content 与 object 于 **12:15:49 / 12:15:56** 同步提交，
  滞后窗口 **11:03→12:15（72 分钟）**闭合；content 可见 94,035→**95,976**（+1,941）、
  object 8,452→10,443（+991，含 12:15 前批次）。说明双平面不同步为“提交时机错位”，
  并非不可恢复的冻结。
- KI-17 追加证据（12:22 CST）：heavy **4,097** 已持续 **2 小时 47 分**；object 已达 10,443，
  heavy 计数仍完全不变。
- 资源观测（12:22 CST）：indexd Private 1,923.2 → **1,917.4 MB**，提交后回落 5.8 MB，
  与“批内缓冲”解释一致；暂不列为内存累积缺陷，继续观察。
- 资源观测（12:36 CST）：indexd Private 轨迹 1,886.2（10:44）→1,923.2（12:08）→
  1,917.4（12:22）→1,923.2（12:36），呈 ±6 MB 锯齿；判为批内缓冲周期，
  与 1,000 doc 批次提交对齐，未构成单调增长。
- KI-17 追加证据（12:36 CST）：heavy **4,097** 已持续 **3 小时 01 分**零变化。
- KI-19 追加证据（12:36 CST）：12:15 双平面同步后进入新批次，21 分钟未提交，属正常累积期。
- KI-19 追加证据（12:51 CST）：距 12:15 提交已 **35 分钟**未推进，object/content 均静止；
  hashes 仍 +185/15 分钟，属尾部批内累积。
- KI-17 追加证据（12:51 CST）：heavy **4,097** 已持续 **3 小时 16 分**。
- 观测（12:51 CST）：哈希速率单调下降 +367→+294→+323→+353→+267→+281→+211→**+185**，
  提示已进入大文件尾部；可作为“剩余工作量仍大”的量化依据。
- KI-19 追加证据（13:06 CST）：object 于 **13:01:32** 提交（+1,000 → 11,443，7→9 段），
  content 仍停 12:15:49，滞后 **45 分钟**；双平面错位再次出现，属周期性现象。
- 修正（13:06 CST）：上一轮“哈希速率单调下降”判断不成立——12:51 +185 后回升 **+341**，
  速率随批次文件体积波动，不作为尾部收敛依据。
- KI-16 追加证据（13:06 CST）：`files=10441` 与 `object_docs=11443` **相差 1,002**，
  files 计数器明显滞后于 object 文档数；设置页若使用 files 口径会低估进度。
- KI-17 追加证据（13:06 CST）：heavy **4,097** 已持续 **3 小时 31 分**。
- KI-19 追加证据（13:22–13:25 CST）：content 自 12:15:49 起未提交已达 **70 分钟**，
  object 于 13:01:32 提交后已过 24 分钟仍未带动 content；双平面错位窗口进一步扩大
  （45 → 66 → 70 分钟）。object 11,443 / content 95,976 均无变化。
- KI-17 追加证据（13:25 CST）：heavy **4,097** 自 09:28 起零变化，已持续 **3 小时 57 分**；
  `generations content=11838` 与 object=11859 差 21，未收敛。
- KI-18 追加证据（13:25 CST）：历史日志全量统计 fan-out 行 **6,797** 条，
  `cues=0` **6,797** 条、`cues!=0` **0** 条；13:24–13:25 仍在新增
  （12:51 6,467 → 13:06 6,625 → 13:22 6,773 → 13:25 6,797），字幕抽取成功率恒为 0%。
- KI-16 追加证据（13:22–13:25 CST）：`files=10441` 与 `object_docs=11443` 差值仍为 **1,002**，
  未随新批次提交刷新；设置页进度若取 files 口径将持续低估。
- 正向观测（13:24–13:25 CST）：`lane.asr` 持续产出 phase timing
  （bytes 2.3–38.4 MB，micros 0.19–3.26 s），音频/语音车道实际在工作；
  与 KI-18（字幕 cues=0）区分：ASR lane 活跃不代表字幕抽取成功。
- 观测（13:25 CST）：C: 剩余空间 23.53 → **23.36 GiB**（−0.17 GiB / 3 分钟）；
  staging 在 D:，C: 变动来源未定位，暂记待查，不列为缺陷。
- KI-19 追加证据（13:38–13:41 CST）：object 与 content 于 **13:38:12 同步提交**，
  滞后窗口 12:15:49→13:38:12 = **82.4 分钟**闭合；content 一次补齐 +4,843
  （95,976→100,819），object +976（11,443→12,419），content 段 18→16（发生 merge）。
  再次确认双平面错位为周期性提交时机问题，可自行恢复。
- KI-16 追加证据（13:41 CST）：`files` 由 10,441 跃至 **12,417**，与 `object_docs=12,419`
  仅差 2，差值 1,002 消失。结论：files 为批次刷新计数，滞后不代表丢文档；
  但设置页若高频读取该字段会呈现“进度停滞/跳跃”，需统一口径。
- KI-17 追加证据（13:41 CST）：heavy **4,097** 持续 **4 小时 13 分**零变化；
  16 分钟对象处理量约 120（generations +2 批），heavy 队列完全未被消费。
- KI-18 追加证据（13:41 CST）：`cues=0` 累计 **6,962**；新增错误形态
  `channel element 0.0 duplicate / Error while decoding stream #0:1: Invalid data`
  （AAC 解码失败），与 `Output file does not contain any stream` 并存；
  `cues!=0` 仍为 **0**。
- 观测（13:41 CST）：content merge 使段数 18→16、object 段 9→10，提交同时触发；
  merge 与提交的耦合可在性能报告里量化写放大。
- KI-17 追加证据（13:57 CST）：heavy **4,097** 持续 **4 小时 29 分**；同批次 objects 仍推进
  （hashes +338/16 分钟），证明对象流水线在跑、heavy 队列不被调度。
- KI-19 追加证据（13:57 CST）：13:38:12 双平面提交后 19 分钟无新提交，generations 两平面
  均未前进，属批内累积；content 单批增量约 4,800、object 约 1,000，批量差异是错位成因。
- 观测（13:57 CST）：indexd Private 1,923.4 → **1,886.7 MB**（−36.7），与批次缓冲释放
  周期稳定一致；锯齿幅度约 36.7 MB，不作为内存泄漏证据。
- KI-18 追加证据（13:57 CST）：`cues=0` 累计 **7,124**，速率约 10.1/min，仍无成功样本。
- KI-17 追加证据（14:12 CST）：heavy **4,097** 持续 **4 小时 44 分**；对象处理仍在继续
  （hashes +291/15 分钟），heavy 队列调度缺失的证据进一步强化。
- KI-19 追加证据（14:12 CST）：13:38:12 提交后 **34 分钟**未提交，object/content 均静止。
- 口径澄清（14:12 CST）：`generations` 按批次/代际推进，不随对象实时递增；
  13:41/13:57/14:12 三轮恒为 object=11861、content=11840。度量吞吐必须用 hashes 或提交时间，
  不能用 generations。
- KI-18 追加证据（14:12 CST）：`cues=0` 累计 **7,263**，速率 9.3/min，仍无成功样本。
- KI-17 追加证据（14:27 CST）：heavy **4,097** 持续 **4 小时 59 分**，逼近 5 小时；
  object 已从 9,418 增长到 13,419（+4,001），heavy 计数始终不变。
- KI-19 追加证据（14:27 CST）：object 于 14:15:58 提交（+1,000 → 13,419，10→12 段），
  content 仍 13:38:12，滞后 **37 分钟**；双平面错位第 4 次稳定复现。
- KI-16 追加证据（14:27 CST）：`files=12417` 再次落后 `object_docs=13419`，差值回到 **1,002**。
  与 13:41 的“追上到差 2”对照，确认该字段滞后恒为一个批次，属刷新时机问题。
- KI-18 追加证据（14:27 CST）：`cues=0` 累计 **7,404**，速率 9.4/min，仍无成功样本。
- 观测（14:27 CST）：object 批次提交耗时约 37.8 分钟/1,000 对象，较 13:38 前的
  36.7 分钟/976 对象略慢，符合大文件尾部趋势。
- KI-18 追加证据（14:42 CST）：`cues=0` 14:27 7,404 → 14:42 **8,287**，单轮 **+883**
  （58.9/min），为上轮 9.4/min 的 6.3 倍；视频密集批每次 fan-out 产生多路 cue 尝试，
  全部失败。`cues!=0` 仍 0。
- KI-19 追加证据（14:42 CST）：object 14:15:58 提交后 26 分钟未推进；content 仍 13:38:12，
  滞后 **64 分钟**。
- KI-17 追加证据（14:42 CST）：heavy **4,097** 持续 **5 小时 14 分**。
- 观测（14:42 CST）：indexd CPU 本轮仅 **0.33 核**（近几轮最低），而 fan-out 尝试量最大，
  提示耗时主要发生在外部 ffmpeg 子进程/IO 等待，Rust 主循环未饱和。
- KI-19 追加证据（14:57 CST）：object 14:56:46 提交（+1,000 → 14,419，12→11 段 merge），
  content 仍 13:38:12，滞后 **79 分钟**；未投影对象约 2,781。
- KI-17 追加证据（14:57 CST）：heavy **4,097** 持续 **5 小时 29 分**。
- KI-18 追加证据（14:57 CST）：`cues=0` 累计 **8,460**；速率由 58.9/min 回落至 11.5/min，
  视频密集子批次结束。
- 观测（14:57 CST）：object 达 **14,419 / 15,658 = 92.1%**，剩余约 1,239 对象；
  但 content 只到 100,819，全局可用性受 content 平面与 heavy 队列拖累。
- KI-19 追加证据（15:00–15:10 CST）：object 15:00:35 / content 15:00:40 双平面 **5 秒内同步提交**，
  滞后窗口 13:38:12→15:00:40 = **82.4 分钟**闭合；content 一次补齐 +1,944。
  三次观测（12:15 / 13:38 / 15:00）的窗口长度高度一致，可判定为固定周期行为。
- KI-17 追加证据（15:10 CST）：heavy **4,097** 持续 **5 小时 42 分**。
- KI-16 追加证据（15:10 CST）：`files=14522` 与 `object_docs=14524` 差 2，提交后再次追上；
  滞后—追上的周期与双平面提交同步。
- KI-18 追加证据（15:10 CST）：`cues=0` 累计 **8,591**，速率 10.1/min，仍无成功样本。
- 观测（15:10 CST）：content 可见 102,763 / object 14,524 ≈ 每对象 7.07 条内容文档，
  可用于校验 fan-out 分块规模是否合理。
- KI-17 追加证据（15:23 CST）：heavy **4,097** 持续 **5 小时 55 分**。
- KI-18 追加证据（15:23 CST）：`cues=0` 累计 **8,746**，速率 11.9/min。
- 观测（15:23 CST）：哈希速率回升 21.3 → **25.5/min**，剩余对象偏小；
  object/content 仍停在 15:00 提交点，剩余约 1,134 对象待并入。

### KI-17 更正（2026-11-02 15:43 CST）— `heavy=4097` 是饱和哨兵，不是待办量

- **结论更正**：`heavy=4097` 恒等于 `HEAVY_QUEUE_CAP(4096) + 1`，是**饱和哨兵值**，不是待办条数。
  依据：`crates/ps-engine/src/lib.rs:10555` 的 `durable_heavy_pending()` 使用
  `max_items = HEAVY_QUEUE_CAP.saturating_add(1)`，计数上限即 4,097；
  `ADR-HEAVY-001` 定义 `HEAVY_QUEUE_CAP = 4096`；`ADR-GOV-001:294` 明确写明
  “reads the saturated 4097 sentinel”。本文件与报告 §15.5 早已记录该语义。
- **受影响的历史记录**：KI-17 从 2026-11-02 06:46 起的多条“heavy 未消化 / 零消费 / 停摆 X 小时”
  追加证据，凡把 4,097（或 3,460 等中间值）当作剩余工作量的解读，均**视为误判**。
  原始读数保留不改，作为对照；研判结论以上述哨兵语义为准。
- **反证**：15:36–15:43 日志中存在 `heavy.video`（17.13 s）与 `heavy.photo`（2.58–5.74 s）的
  `ps_index_timing` 记录，且 `llama-server`（pid 7196，15:33:12 启动，Q4_K_M + mmproj Q8_0，-t 4）
  持续消耗 CPU 约 2.6 核。heavy 车道确实在运行。
- **真实缺陷（保留为 KI-17 的有效部分）**：
  1. 状态面只能给出 `heavy >= 4096` 的下界，**无法暴露真实剩余量**，GUI/CLI/UAT 无法判断重模型何时收敛；
  2. 缺少按对象查询 heavy 状态的能力（与 KI-8 重叠）；
  3. governor 决策日志自 **2026-11-01T20:05:33Z** 起无输出（约 11.5 小时），调度决策不可观测。
- **建议修法（未改 production code，待决策）**：`doctor`/status 增加真实 heavy 待办计数
  （不受哨兵截断），并区分“排队中 / 推理中 / 已退避”；governor 恢复周期性 INFO 采样
  （例如状态变化时输出，而非固定高频）。
- 记录方式：只读观测，不重启、不停机、不修改 production code。

- KI-15 追加证据（2026-11-02 16:30–16:42 CST，只读）：object 索引在 16:42 执行整体 merge，
  段数 21→14，`max_doc_sum` 16,044→15,549、deletes 520→25，**回收 495 条删除文档**；
  indexd Private 同步升至 **2,269.1 MB**（基线约 1,900 MB，峰值 +370 MB），WS 2,040.3 MB。
  content 侧尚未回收：deletes 10,191（最大段 39,209 中 8,509 为删除，占 21.7%），
  12 分钟写入 616 删除 vs 可见 +329，写放大约 1.87:1。
  待评估：合并触发的内存峰值是否需要限流（例如按可用内存择机合并），以及 content 大段的回收策略。
## KI-2026-11-02-20 — 日志留存脚本在轮转 shrink 时整文件重放，导致测量数据重复与漏行

### 现象
- `_tmp\e2e-measure\log-preserve\indexd-history.log` 统计为
  总行 **361,341**、唯一行 **209,042**、重复组 **152,296**、多余重复行 **152,299**。
- `_tmp\e2e-measure\log-preserve\events.log` 记录：
  `2026-11-02 17:35:23 rotate-shrink indexd.log.1 1048528->1048484`、
  `2026-11-02 17:35:23 rotate-shrink indexd.log 1046661->23306`。

### 影响
- `log_preserve_resume.ps1` 检测到 shrink 后从头重放整个 `.1` 文件，同一批日志被再次写入留存文件；
- 叠加早期查询只取有限 `tail`，部分窗口同时存在**重复与漏行**；
- 报告 §17.92、§17.93 的车道计数与均值因此偏移，已由 §17.94-C 追加更正表。

### 证据
- 去重后 §17.92 窗口 `heavy.photo` 27→30、`lane.vlm` 191→211；
  §17.93 窗口 `heavy.photo` 68→70、`lane.vlm` 342→360；
- 不同窗口重复率约 1.0–2.0，不能按固定倍数换算。

### 状态
- 属**测量脚本**问题，不是产品日志重复输出；未修改运行中的采样器，未重启进程；
- 后续统计口径：去重 + 覆盖整个时间窗的大 tail；
- 待决策：修复 `log_preserve_resume.ps1` 的重放逻辑（按 inode/offset 续读，而非整文件重放）。

## KI-2026-11-02-21 — `light.reconcile` 单次 24.48 s，且无触发原因日志（观察项）

### 现象
- 2026-11-02 17:34:17 CST，`ps_index_timing` 记录 `phase="light.reconcile"`，
  `root_id=6`，`micros=24483231`（**24.48 s**）；同期 `light.*` 其它车道均为 50 ms 量级。
- 原始日志出现两条完全相同的行（同 timestamp、同 micros），去重后为 1 条。

### 影响
- reconcile 是扫描一致性关键路径，24.48 s 会阻塞该 root 的后续 light 工作；
- 当前日志未记录触发原因（USN overflow / watcher 丢失 / 手动 reconcile / 周期校准），无法判断是否正常。

### 证据
- `_tmp\e2e-measure\log-preserve\indexd-history.log`，09:34:17 UTC 窗口；
- 该窗口无 WARN/ERROR，`doctor` 仍为 `↻no`、`offline=no`。

### 状态
- 只记录，未改代码、未重启；
- 待确认：reconcile 触发条件与耗时分解（目录遍历 / stat / 哈希），以及是否需要 INFO 记录触发原因。

## KI-2026-11-02-22 — queryd 常驻 Private 内存在 117–119 MB 区间缓慢波动（观察项）

### 现象
- 16:55 **117.4 MB** → 17:45 **119.0 MB** → 17:57 **117.7 MB**；
  同期 GUI 233.7 MB、searchd 2.2 MB 基本不变。

### 影响
- 目前波动幅度约 1.6 MB，未呈现单调增长，暂不构成泄漏证据；
- 若后续持续抬升并伴随查询延迟抖动，需要按 cache/reader 持有量排查。

### 状态
- 只记录，未改代码、未重启；继续每轮采样观察趋势。

### KI-06 追加证据（2026-11-02 17:45–17:58 CST，只读）
- 本窗口 `lane.vlm` **329** 次 = **62 张照片 + 267 次视频关键帧 caption**；
  34 个视频平均 **7.85 帧/视频**，多数打满 `indexer.rs:179` 的 8 帧上限。
- 按均值 1,646.8 ms 估算累计 **541.8 s**，其中视频关键帧约 **439.6 s ≈ 81%**。
- 结论不变：VLM 成本绝大部分来自视频关键帧，是 LLM 轻量化与降频的首要收益点。
## KI-2026-11-02-23 — 索引尾段单对象耗时持续上升，且与合并频率反向（观察项）

### 现象
- 09:56–10:03：`heavy.photo` 34（3,919.8 ms）、`heavy.video` 21（14,887.8 ms）、`lane.ocr` 34（1,558.0 ms）；
- 10:04–10:11：`heavy.photo` 40（4,672.7 ms）、`heavy.video` 17（15,098.7 ms）、`lane.ocr` 40（1,791.2 ms）；
- 10:11–10:24：`heavy.photo` 41（**5,807.5 ms**）、`heavy.video` 30（**18,908.9 ms**）、`lane.ocr` 41（**2,182.0 ms**）。
- 同期对象速率下降：photo 4.9→3.2/min、video 3.0→2.3/min；`Starting merge` 由 6.5/min 降至 **4.8/min**。

### 影响
- content 净增速率由 29.1/min 逐段降至 **13.5/min**，收敛时间被尾段拉长；
- 若尾段主要是大视频，首轮索引的总 wall 时间与 CPU 核秒会显著高于按文件数估算值。

### 研判（未证实）
- 合并频率下降而耗时上升 ⇒ 延迟回归**不是** merge churn 驱动；
- 更可能是剩余对象以大视频为主（`heavy.video` 均值 +25.2%），叠加 llama 2.97–3.3 核的持续争用与磁盘 IO；
- 需按对象类型/大小分层采样后才能定量归因。

### 状态
只记录，未改代码、未重启；继续按窗口采样，后续用"对象类型 × 耗时"矩阵验证。

### 结案（2026-11-21）

- 复核口径：以 `documents/UAT/2026-11-04/OmniRepere_UAT_Index_Query_Perf_2026-11-04.md` 的最后一轮完整重索引为准
  （8,233 对象 / 活跃 20.32 h）：照片 mean 5.05 s、p50 4.20 s、p95 8.08 s；视频 mean 15.40 s、p50 14.98 s、p95 21.51 s。
- 结论：尾段单对象耗时上升不是代码缺陷，主要归因于剩余对象以大视频为主 + llama 争用 + 磁盘 IO；该轮未出现单调恶化。
  视频帧数按时长自适应仍作为降低成本项，归入 KI-2026-11-01-06（beta 不阻断）。
- 状态更新：**已结案（2026-11-21）**，不列为 beta 发布阻断项。

### KI-15 追加证据（2026-11-02 18:24 CST，只读）
- indexd Private 在 18:24 达到 **2,025.4 MB**（基线约 1,909 MB，峰值 **+116 MB**），
  为 16:42（2,269 MB）以来新高；WS 1,876.1 MB。
- 合并后 content 段数 30→26，`maxdoc` 121,572→122,212、`deletes` 14,380→14,860，
  删除占比仍高，写放大约 **3.5:1（maxdoc 增量 / 可见增量）**。
### KI-21 追加证据（2026-11-02 18:36 CST，只读）— reconcile 是每小时周期任务，含一个 41,503 s 异常值
- 全天去重后 `light.reconcile` 共 **151** 条；最近四次：
  2026-11-02T07:33:32 **19.73 s**、08:33:52 **19.73 s**、09:34:17 **24.48 s**、10:34:38 **21.37 s**，
  间隔约 **60–61 分钟**、均为 `root_id=6`、`bytes=0`。
- 结论：**这不是随机卡顿，而是每小时一次的周期校准**；单次 19.7–24.5 s 属于该 root 的固定成本，
  会周期性阻塞 light 车道约 20 秒。
- 异常值：2026-11-02T07:33:10 记录 `micros=41503033056`（**41,503 s ≈ 11.5 小时**），
  时间点与夜间 `source offline` 塌陷区间重合。待确认是
  (a) 计时器跨进程休眠/挂起累计，还是 (b) 任务真实阻塞 11.5 小时；两种含义完全不同。
- 另：2026-11-01T20:01:25–26 有 7 条 **3–6 µs** 的 reconcile 记录，疑似空跑或状态探测，
  与小时级校准并存，说明该 phase 名称可能覆盖两类不同工作。
- 建议（未改代码）：reconcile 日志补充触发原因、扫描条目数、耗时分解，
  并把小时级校准与轻量探测区分成不同 phase 名。
### KI-19 / KI-23 追加证据（2026-11-02 18:52 CST，只读）— content 增速非单调，不能外推收敛时间
- 窗口 18:47:56→18:51:51（4.3 min）：content 107,590 → 107,746/107,760，**+156～+170**，
  折合 **36–39/min**，比 §17.98 窗口的 7.1/min 回升约 5 倍。
- 结论：content 净增速率在 29.1 → 18.3 → 15.5 → 13.0 → 7.1 → **36–39/min** 之间反复，
  **不存在单调收敛**。任何「按当前速率估算剩余时间」的做法都会严重误判。
- 同窗写放大反而改善：content maxdoc +274 / 可见 +170 ≈ **1.6:1**（上窗 5.8:1），
  段数 21 → 15；说明增速回升**不是**重复写入放大造成，更像是尾段批量提交节奏。
- 同窗 `heavy.photo` 均值 6.44 s、`heavy.video` 21.0 s，**尾段耗时未继续上升**，
  KI-23 的恶化趋势在本窗暂停。
- 建议（未改代码）：设置页与日志需要**按阶段拆分进度**并给出「最近 5 分钟净增」，
  以便用户区分「仍在推进」与「已停滞」；单一百分比无法表达该行为。

### KI-20 追加证据（2026-11-02 18:52 CST，只读）— 采样 CSV 链路失效
- `_tmp/e2e-measure/poll-1543.csv` 最后一行时间戳 **18:47:56**，文件不再增长；
  采样进程 48268/77808/92420 仍存活，但写 CSV 的链路已中断（与 99116/101772 退出相关）。
- 影响：18:48 之后的资源/计数时间序列**存在缺口**，只能用人工只读读数；
  不得用该 CSV 计算 18:48 之后的分位与峰值。
- 按指令未重启采样器；缺口已在报告 §17.99 中显式声明。
### KI-21 追加证据（2026-11-02 19:37 CST，只读）— 第 5 次确认，并定位阻塞范围仅为 light 车道
- 2026-11-02T11:35:03.426618Z `light.reconcile` `micros=24487078` = **24.49 s**，
  `object_id=0 root_id=6 bytes=0`。
- 近五次耗时：19.73 / 19.73 / 24.48 / 21.37 / **24.49 s**；周期 60–61 min，假设成立。
- **阻塞范围**：`light.build_docs` 完成于 11:34:40.404，下一条为 11:35:08.666，
  间隔 **28.26 s**，期间无 light 阶段完成；同区间 `heavy.*` 仍正常完成
  （11:34:40.591 / 11:35:03.430 / 11:35:08.998）。
  ⇒ reconcile 占用 light 车道约 24–28 s，**不冻结 heavy 车道**，
  因此不影响已进入重分析的对象，只延迟新文件进入 content。
- 用户可见影响：每小时约 24–28 秒内新文件不进入 content 检索；对象级检索不受影响。
- 建议（未改代码）：把每小时校准移到独立 `maintenance` 车道或与 light 车道错峰，
  并在日志补充扫描条目数与耗时分解。

### KI-19 追加证据（2026-11-02 19:37 CST，只读）— content 速率区间进一步确认
- 连续四个 15 分钟窗口速率：13.4 → 13.4 → **20.7** /min（另有一次短窗 36–39/min）。
- 结论：content 净增速率在 **7–39/min** 之间无规律波动，
  既不单调下降也无稳定平台；**不能由单窗速率预测结束时间**。
- 同窗写放大 2.5:1（历史区间 1.6–5.8:1），与速率无相关性，
  说明速率波动来自调度/提交节奏而非写入量本身。
- 另：generation 计数 object +77 / content +77 **完全同步**，提交链路无双平面错位。

### KI-22 追加证据（2026-11-02 19:37 CST，只读）
- queryd Private：119.5 → **118.9 MB**（−0.6），WS 80.2 MB。
- 全天区间仍为 **117–119.5 MB**，未见上升趋势；维持观察项，不升级。
### KI-24 新增（2026-11-02 20:08 CST，只读取证）— GUI 窗口消失且无法自行恢复；GUI 无任何日志
**现象**：用户报告"突然崩溃了"。桌面上的 OmniRepere 窗口消失，但进程仍存活。

**取证结论（进程未崩溃）**
- PID 105340 存活，StartTime 仍为 2026-10-31 02:05:45，**未重启**；Handles 1466、Threads 50。
- personal-indexd / queryd / searchd / llama-server 全部存活，StartTime 未变。
- Application 事件日志近 60 分钟无 Error/Critical/Warning；
  System 仅有无关的 Schannel 36871 与 SCM 7040。
- 近 6 小时无 `.dmp` / `.wer`；`%LOCALAPPDATA%\Microsoft\Windows\WER` 为空。

**取证结论（窗口被应用自己隐藏）**
```text
hwnd=441786592 cls=WinUIDesktopWin32WindowClass title=OmniRepere
IsWindowVisible           = False
DWMWA_CLOAKED             = 0      （未被 DWM 遮蔽）
IsIconic                  = False  （未最小化）
GetWindowRect             = (910,303)-(2030,889)  （1120×586，正常）
GWL_STYLE                 = 0x04000000，WS_VISIBLE 位已清除
```
- 窗口对象完整、尺寸位置正常，**仅 WS_VISIBLE 被清除** ⇒ 应用主动 `ShowWindow(SW_HIDE)`
  后未再显示回来，属**隐藏状态卡死**，不是渲染崩溃或进程退出。

**取证结论（GUI 无日志）**
- `data\logs\` 只有 `indexd.log`、`indexd.log.1`、`daemon.log`、`queryd.log`，
  **完全没有 GUI 日志**；崩溃、隐藏、热键、窗口生命周期事件均无记录。
- 因此无法定位隐藏的确切触发时刻与触发条件。

**影响**
- 用户完全无法使用 GUI，且没有任何自助恢复手段（未见可观察的托盘/热键回显）。
- 后端索引不受影响：本窗 content 仍以 20.9/min 推进，`↻no`、`offline=no`。

**待确认（不能靠猜测）**
- 触发源是失焦自动隐藏、全局热键状态机、单实例锁，还是 WinUI 窗口生命周期错误。
- `Process.Responding=True` 在该状态下不可用：无可见顶层窗口时该属性近乎恒为 True。

**建议（未改代码）**
1. GUI 必须有持久日志（窗口显示/隐藏、热键按下、单实例激活、未处理异常），带时间戳与调用来源。
2. 隐藏必须有兜底：热键唤回失败时强制 `ShowWindow(SW_SHOW)` + `SetForegroundWindow`。
3. 增加"托盘图标是否存在"的健康自检，并在窗口隐藏超过 N 秒且托盘不可见时自动恢复。
4. 安装未处理异常钩子并把 panic/exception 写入磁盘，否则此类问题无法复现定位。
### KI-21 追加证据（2026-11-02 20:36 CST，只读）— 第 6 次 reconcile 37.41 s，正常态首次接近翻倍
- 2026-11-02T12:35:40.962Z `light.reconcile` `micros=37412020` = **37.41 s**，`root_id=6 bytes=0`。
- 六次耗时：41,503.03（异常） / 22.61 / 19.73 / 24.48 / 21.37 / **37.41 s**。
- 间隔 11:35:03 → 12:35:40 = **60 min 37 s**，小时周期稳定。
- 本次 light 车道实际停顿 **24.0 s**（12:35:22 → 12:35:46），heavy 与 lane.vlm 全程未停
  ⇒ **"只阻塞 light" 的结论第二次得到验证**（第 5、6 次一致）。
- 新问题：正常态耗时从 19.7–24.5 s 跳到 37.4 s（+53%），且与 content 段数 21 → 26 → 19 的段变化同步出现。
  两种候选解释：(a) reconcile 与 merge 并发争用 reader/writer；(b) reconcile 扫描条目数随 generations 增长。
  **尚无代码或计数证据，仅登记观察**；下一次（预计 13:34–13:35 UTC）需同时记录 generations 与段数。
- 正面发现：doctor 在 reconcile 期间返回 `warn heavy-pending,reconcile` 且 `↻yes`，
  结束后自动回到单告警 + `↻no` ⇒ **reconcile 状态可被程序化观测**，设置页状态栏可直接复用该信号。
### KI-24 更正与降级（2026-11-02 20:48 CST，用户澄清后）— 隐藏是设计行为，非缺陷
- **用户澄清**：quick search 的 GUI 是**随需唤醒**的程序，"只有需要才会被唤起"。
  ⇒ 窗口在空闲/失焦时 `WS_VISIBLE=False` 是**预期设计**，
  不是"隐藏状态卡死"，也不是崩溃。**原 KI-24 的"无法自行恢复"定性作废。**
- 因此本轮"突然崩溃"复盘的正确结论是：
  - 进程层无崩溃（PID/StartTime 未变、无 dump、事件日志无 Error）——此项保留；
  - 窗口层 `visible=False` 属正常——**原结论撤回**；
  - 用户感知的"消失"= 随需唤醒窗口在不需要时处于隐藏态，
    调用方式为热键/触发源，而非常驻可见窗口。
- 客观印证：20:47:48 GUI WS 由 112.4 MB 升至 **149.2–156.5 MB**、CPU 251.3 → 256.5 s，
  而窗口仍 `visible=False` ⇒ 说明**GUI 在隐藏态下被调用过一次并发生了实际工作**，
  与"随需唤醒"模型一致（唤醒→工作→再次隐藏）。
- **仍然成立并保留的问题（KI-24 剩余部分）**：GUI 侧**完全没有日志**。
  由于窗口隐藏是设计行为，日志需求从"排查崩溃"变为"运行时可诊断性"：
  至少需要记录 唤醒时刻、热键来源、查询发起、异常退出；
  否则用户报告"唤不起来"时依旧无法定位。
- **不再需要的建议**（作废）：强制 `ShowWindow(SW_SHOW)` 兜底、托盘 health 自检自动恢复窗口。
  这两条基于错误前提（窗口应常驻可见），不应实施。
- 保留建议：① GUI 持久日志；② 未处理异常钩子写盘；
  ③ 若唤醒失败，需要有可观测的失败信号（日志或状态文件），而不是静默无响应。
KI-21 更正（2026-11-02 21:47 CST，只读）— 撤回"reconcile 只阻塞 light 车道"的结论
- 更正对象：19:37 小节"阻塞范围仅为 light 车道"、20:36 小节"只阻塞 light 的结论第二次得到验证"，
  以及 18:36 小节"会周期性阻塞 light 车道约 20 秒"。上述三处定性**全部撤回**。
- 撤回依据：按 reconcile 自己的完成时间戳开窗，统计窗口内其它车道的完成数（同秒去重）：
  08:33:52 / 19.73 s → photo 0、video 2；09:34:17 / 24.48 s → photo 3、video 1；
  10:34:38 / 21.37 s → photo 1、video 1；11:35:03 / 24.49 s → photo 1、video 1；
  12:35:40 / 37.41 s → photo 4、video 1；13:36:06 / 25.12 s → photo 3、video 1。
  6 次中有 5 次窗口内仍有 photo 与 video 完成 ⇒ **两条流水线在 reconcile 期间继续工作**。
- 原结论的错误来源：把 light.build_docs 的完成间隔当作 light 车道心跳。
  而 build_docs 只在 heavy.photo 之后触发（同秒 object_id 一一对应，135=135），
  连续处理视频时本就不会产生 build_docs ⇒ 间隔不等于停顿。该口径问题已在报告 17.109 节更正。
- 仍然成立：
  ① reconcile 为每小时一次的周期任务，间隔 60–61 min，root_id=6、bytes=0；
  ② 7 次观测耗时 19.73 / 19.73 / 24.48 / 21.37 / 24.49 / 37.41 / 25.12 s，
     其中 37.41 s 视为单次离群点，其余 19.7–25.1 s；
  ③ 07:33:10 的 41,503 s 异常值仍未解释，保留待查；
  ④ doctor 能正确在 reconcile 期间给出 warn 与 ↻yes。
- 待补证据：reconcile 的真实 CPU/IO 代价尚无对齐采样。
  下一次（预计 2026-11-02T14:35Z / 22:35 CST）将首次把 reconcile 时间窗与 resources.csv 对齐测量。
- 建议保持不变（未改代码）：把小时级校准移到独立 maintenance 车道或错峰，
  并在日志补充触发原因、扫描条目数与耗时分解，同时把小时级校准与轻量探测拆成不同 phase 名。
### KI-25（新，2026-11-02 21:50 CST，只读）— 测量工具自身缺陷：resources.csv 千分位污染 + llama-server 采样中断
- **现象一（列错位）**：_tmp/e2e-measure/resources.csv 共 5,265 行，其中 **2,737 行（52.0%）列数不为 7**。
  示例：2026-11-02 21:49:14,71860,personal-indexd,1,911.9,609.4,79,679.3,0.10
  说明采样器使用区域化数字格式化，把 1911.9 写成 1,911.9、79679.3 写成 79,679.3。
  影响：任何按列索引的解析都会读到错误字段；跨 1,000 MB 阈值后该行永久失效。
- **现象二（进程丢失）**：llama-server 行止于 2026-11-02 05:34:56（PID 71188）。
  15:33:12 重启后的 PID 7196 **从未写入该 CSV**，说明采样器只在启动时枚举一次 PID，
  不处理进程重启/新实例。
- 影响范围：仅测量工具，不影响 personal-indexd / llama-server 业务行为。
  本报告所有 llama 数据均来自独立 Get-Process 采样，未依赖该 CSV；indexd 早期读数若曾按列解析需复核。
- 修复建议（未改代码）：
  ① 采样器输出使用 invariant culture（CultureInfo.InvariantCulture）并禁用千分位；
  ② 每轮按进程名重新发现 PID，而不是固定 PID 列表；
  ③ 输出后自检列数，异常行直接报错而不是静默写入。
- 结论：Resources.csv 目前只能作辅助参考，不能作为权威资源读数来源。KI-15 / KI-21 补注（2026-11-02 22:40 CST，只读）— 内存尖峰归因更正
- 更正对象：17.111 与 17.113 初稿中把 indexd 的 Private 尖峰称为"与 reconcile 对齐"。
- 实测对齐结果（reconcile-8.csv，22:32:58–22:37:55 CST）：
  最高尖峰 2,121.0 MB 出现在 22:33:34.281，早于第 8 次 reconcile 开始（约 22:36:06.3）约 2.5 min。
  次高 2,054.8 MB 在 22:35:13.403，早于 reconcile 53 s。
  唯一贴近 reconcile 的 2,000.1 MB 出现在完成（22:36:37.338）后 1.3 s。
- 结论：尖峰由 Tantivy 段合并驱动，与小时级 reconcile 无因果关系。
  合并期每约 10 s 输出一次 segment governance，object_segments 在 12–18、content_segments 在 18–26 之间震荡，
  说明 heavy 车道产段速度接近合并消化速度。
- 影响：KI-15 的写放大结论（content 3.35:1 常态）不依赖此归因，保持不变。
  但任何"reconcile 造成内存尖峰"的表述不得再使用；reconcile 自身实测仅消耗 indexd 0.24 核平均、47 MB 读、11.1 MB 写（4.96 min 窗口内，含 heavy 车道）。
- 同时第 8 次确认：该窗口内 llama-server 核数 1.70–3.97、平均 3.23，无任何 5 s 采样接近 0，
  故 reconcile 不阻塞 heavy / VLM 车道，KI-21 的更正结论继续成立。
---

**KI-24 补充（2026-11-02 23:14 CST，用户澄清口径）**

- 用户明确：Quick Search GUI 是**随需唤醒**程序，平时隐藏属设计行为，不应按"崩溃"或"缺陷"记录。
- 由此 `IsWindowVisible=False`、`GUI CPU 恒为 259.2 s`、GUI 无采样增长，全部视为**正常空闲态**，
  17.115 中"隐藏状态卡死"的推断不成立，予以撤回。
- 仍然成立的子问题只有一个：**GUI 完全没有日志**。因此"何时被唤醒、由哪个热键唤醒、
  唤醒是否失败、为何再次隐藏"依然不可诊断，也无法验证唤醒延迟。
- 建议改为：GUI 增加轻量生命周期日志（show/hide/hotkey/query-start/exit），仅在 `_tmp` 级的环缓冲里保留最近若干条，
  不在生产环境落盘大量日志。
- 测量口径相应调整：E2E 计时与查询效率只统计**唤醒后的冷/热查询延迟**，GUI 空转不计入性能指标。

---

**KI-26（Critical，2026-11-03 00:38 CST，只读代码审查确认）— 单趟 reconcile 持 `upsert_lock` 覆盖全量文件，可冻结 heavy 车道数小时**

- 现象：2026-11-01 20:02Z 起 heavy 车道停摆 11.5 h，`heavy.photo` micros=41,463 s，而内部 lane 合计约 5.8 s。
- 代码位置：
  - `crates/ps-engine/src/indexer.rs:2704-2716`：`apply_upserts()` 在最外层一次性 `upsert_lock.lock()`，
    守卫覆盖整个迭代器。
  - `crates/ps-engine/src/indexer.rs:2718` 起：`apply_upserts_locked()` 在同一守卫内逐文件 `build_file_docs()`；
    chunk 提交只分批写 Tantivy/state，不释放锁。
  - `crates/ps-engine/src/indexer.rs:1364`：`reconcile()` 一次传入全部 upsert plan。
  - `crates/ps-engine/src/indexer.rs:1713-1717`、`1750-1756`：heavy 的 `force_rescan()` / `video_heavy_rescan()`
    必须先拿同一把锁。
- 影响：全量 reconcile 在 SMB（`Z:` → `\\192.168.2.100\storage`）上按约 2.67 s/文件推进时，
  锁持有时间 ≈ 文件数 × 单文件耗时；15,522 文件 = 11.5 h，期间 heavy 吞吐为 0。
- 缺失能力：per-pass 时间预算、写锁租约、pass 内进度持久化、锁内可中断点（当前只在文件边界检查 cancel，
  但整趟仍是一个不可让出的临界区）。
- 修复方向（未实施）：把锁粒度降到 chunk；chunk 之间释放并允许 heavy 插入；引入 pass 预算（如 60 s/次）与
  可恢复进度；heavy 采用公平排队而不是无限期等待同一互斥量。
- 关联：KI-27（计时口径）、KI-29（SMB 超时）。

**KI-27（High，2026-11-03 00:38 CST）— phase timing 把排队等锁计入 micros，产生 41,463 s 毒值**

- `apply_heavy_job()` 的 `index_timing::start("heavy.photo")` 在入口即启动（`indexer.rs:4685-4694`），
  包含 arm heavy plane 与 `force_rescan` 等 `upsert_lock` 的时间。
- 后果：phase micros 不能区分 wait-lock 与 compute，均值/分位数被单条 11.5 h 记录污染；
  任何“heavy 平均耗时”“VLM 占比”结论都应剔除或单列该类记录。
- 修复方向：拆分为 `heavy.queue_wait`、`heavy.lock_wait`、`heavy.compute` 三个 span。

**KI-28（Medium，2026-11-03 00:38 CST）— CLI `🤖up` 绑定 watcher_alive，不是推理服务健康**

- `apps/ps-cli/src/main.rs` 约 1035 行：`🤖{up|--}` 来自 `root.watcher_alive`。
- `crates/ps-model/src/vlm.rs`：`VlmPlane.session()` 的 spawn 是一次性 memo；`ready()` 只查 `/health`；
  `describe()` 失败仅 `debug!` 降级，不触发重新拉起。
- 后果：watcher 存活但 VLM/OCR/ASR 服务已退出时，状态行仍显示 up。
- 修复方向：状态行改为聚合真实推理端点健康（每模型一次轻量 health 探针，带缓存与退避）。

**KI-29（High，待验证，2026-11-03 00:38 CST）— SMB 路径在 reconcile/heavy 车道缺读超时与降级判定**

- `Z:` 实为 `\\192.168.2.100\storage`（`net use` Status OK）。
- reconcile 单文件约 2.67 s，若 SMB 卡住单次 `stat`/`read`，当前 pass 只能靠 cancellation flag 在文件边界退出，
  没有 per-file I/O deadline。
- 影响：网络抖动可把单个 pass 拉长到小时级，且持锁期间 heavy 完全停摆（见 KI-26）。
- 修复方向：为 SMB/网络卷加 per-file 读超时与离线判定；超时计入 `scan_io_failure` 并快速 defer，
  而不是让整趟 pass 变慢。

**KI-30（Medium，2026-11-03 00:38 CST）— 同一 object 在数秒内被重复 fan-out（日志实测）**

- 16:38:26Z / 16:38:28Z / 16:38:31Z 三条 `lane.photo_pipeline` 与三条 `lane.picodet` 均属同一
  object_id=17703564254993605129，同一秒内重复出现。
- 另在停摆窗口统计到 `lane.asr` 8,851 条（同一批文件反复重试的迹象），需进一步按 object 去重确认。
- 影响：重复 OCR/CLIP/VLM 调用直接放大 CPU 与 I/O，尤其在 SMB 上代价更高。
- 修复方向：lane 结果按 (object_id, content_version, model_version) 幂等落盘；重试前先查终态；
  对 `single-pass video fan-out degraded` 增加每路径次数上限与冷却。
- 说明：此前“单路径最多 1,338 次重试”的说法不成立，实测 `max_per_path=2`（`_tmp\scripts\fanout-count.py`）。

**KI-30 更正（2026-11-03 00:52 CST）— 去重后“同一 object 重复 fan-out”不成立**

- 按整行去重 `indexd-history.log`（178,466 行）后：`heavy.photo` 7,618 行 / 7,618 对象，
  `heavy.video` 4,616 / 4,616，`lane.bge` 8,895 / 8,895，`lane.ocr` 5,432 / 5,432，
  `lane.clip` 5,432 / 5,432 —— 全部严格 1:1，无重复处理。
- `lane.vlm` / `lane.picodet` / `lane.photo_pipeline` 的 8 次/对象是**视频关键帧逐帧推理**：
  object 17703564254993605129 在 16:38:24–16:38:41 连续出现 7 组 picodet→vlm→photo_pipeline，
  随后 heavy.video 17.8 s 收尾。
- 因此 KI-30 的有效部分只剩两点：
  1. 日志同一行被重复写入，导致未去重的统计严重失真（已由此前 fanout-count 的 max_per_path=2 佐证）；
  2. `lane.asr` 有 115 个对象各出现 2 次，疑似失败重试，需按 (object_id, content_version) 查终态后再重跑。
- 视频成本模型应改为：关键帧数 × 单帧 VLM（约 1.9–2.2 s）；这是当前最大单项开销。

## KI-2026-11-05-01 — staging 下 GUI 退出后 personal-searchd/indexd/queryd 残留

- 严重性：P1（用户可见：关闭前端后后台继续占用 CPU/RAM；再次启动可能 attach 到旧 daemon）
- 发现时间：2026-11-05 01:41 CST
- 状态：**已修复**（2026-11-05，随本轮提交）
- 现象：用户关闭 staging GUI 后，`personal-searchd.exe`（PID 11456，父 PID 116004 已退出）与子进程
  `personal-indexd.exe`（71860）、`personal-queryd.exe`（103840）仍在运行；三者创建时间均为 2026-10-31 01:41。
- 根因（两处）：
  1. 托盘 Exit 分支只调用 `PostQuitMessage(0)`，从未请求 supervisor 停机，indexd/queryd 变成孤儿。
  2. 窗口关闭（Alt+F4 / 系统关闭手势）此前只隐藏到托盘；用户从任务栏关闭后，GUI 仍隐藏驻留，
     三个后台继续运行。
- 修复（三条路径，含崩溃兜底）：
  - 优雅停机：`BackgroundService.h/.cpp` 新增 `OwnsBackgroundService()` 与 `StopOwnedBackgroundService()`；
    仅停止本 GUI `LaunchBackgroundService` 所 spawn 的 supervisor，启动时已存在的 attached daemon 不动。
    `MainWindow::BeginExit()` 在后台线程创建独立 `SearchClient`，调用
    `StopOwnedBackgroundService(..., ServiceStopTimeoutMs=20s)`，完成后经 `DispatcherQueue::TryEnqueue`
    在 UI 线程 `PostQuitMessage(0)`；`exitStarted` 原子布尔保证 WM_CLOSE 与托盘 Exit 并发时只退出一次。
  - 窗口关闭 = 退出程序：`ShellWindowProc` 新增 `WM_CLOSE`，移除托盘图标后调用 `BeginExit()` 并返回 0，
    Alt+F4 / 关闭窗口不再是“隐藏到托盘”。
  - 崩溃兜底：进程级 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，`KillOnCloseJob()`）；
    supervisor 以 `CREATE_SUSPENDED` 启动，`AssignProcessToJobObject` 成功后才 `ResumeThread`，
    indexd/queryd 继承该 job；GUI 最后一个句柄关闭时由内核终止全部进程，覆盖强杀/崩溃场景。
  - 托盘菜单文案按所有权区分：owned → “退出 OmniRepere（停止后台服务）”；
    attached → “退出 OmniRepere（后台服务继续运行）”。
- 代码参考：`apps/ps-gui-native/BackgroundService.cpp:41-62`、`apps/ps-gui-native/BackgroundService.cpp:343-367`、
  `apps/ps-gui-native/MainWindow.cpp:1302`、`apps/ps-gui-native/MainWindow.cpp:2492-2505`、
  `apps/ps-gui-native/MainWindow.cpp:9255-9276`。
- 验收（2026-11-05，staging，复用既有索引，三组路径各自独立实测）：
  - 托盘 Exit 等价消息（`WM_COMMAND(0x9003)`，不移动鼠标、不激活窗口）：2.4 s 内 GUI 与三个后台全部消失；
    `indexd.log` / `queryd.log` 记录 `shutdown request accepted` → `stopped`，确认优雅停机。
  - 强杀 GUI（`Stop-Process -Force`，模拟崩溃/任务管理器结束）：4 s 内三个后台全部消失（Job Object 兜底）。
  - 窗口关闭（向主窗口 `PostMessage(WM_CLOSE)`，等价 Alt+F4；不激活窗口）：0.25 s 内 GUI 与三个后台全部消失，
    日志同样为优雅停机。
  - 索引可继续复用：`object_docs=15524 content_docs=171420 pending=0 heavy=0`，模型 `ready 6/6`。
- 口径说明：关闭窗口 / 托盘 Exit / 结束 GUI 进程都属于“退出软件”，owned 后台随之停止；
  隐藏到托盘由 `HideLauncher()` / 焦点丢失逻辑负责，不触发退出。
- 复验（2026-11-18，staging，复用既有索引）：`Stop-Process -Force` 结束 GUI 后 4 s 内
  `personal-indexd` / `personal-queryd` / `personal-searchd` 全部消失（脚本输出
  `OK: no daemons left after GUI exit`）；随后用 `staging-env.ps1` 重新拉起 GUI，四进程正常复活。
- 残余风险：
  - `AssignProcessToJobObject` 在极少数权限/嵌套作业环境下失败（已写诊断日志），此时只剩优雅停机，
    GUI 被强杀仍可能留下孤儿。
  - 优雅停机 20 s 超时后 GUI 仍退出，由 Job Object 兜底强杀。
  - 启动时已存在的 attached daemon 不属于本 GUI，退出时不会停止（托盘文案已注明）。

## KI-2026-11-07-01 — 类型页签统计是“当前批次数”，不是全索引数；folder 行计入“其他”

- 严重性：P2（用户可见：文档/图片等页签数字小于实际命中量，容易被理解为漏索引）
- 发现时间：2026-11-07 CST
- 状态：**已修复（2026-11-08，方案 A+）**：批次只是答案的一部分时，页签显示下限（如文档 (12+)）；
  批次完整时仍显示精确数字（如文档 (12)）。计数口径仍是当前批次，不改后端 IPC。
- 现象：用户报告“文档的统计数字不对，txt 是不是没放进去”。
- 已核实：`.txt` 已在文档扩展名集合内（`apps/ps-gui-native/insights/TypeFilter.h:65-66`，
  共 15 项：pdf/docx/doc/txt/md/xlsx/pptx/csv/rtf/ofd/log/htm/html/srt/epub），
  后端索引的 `Extension` 字段同样按小写保存，大小写扩展名不会漏掉。
- 真实口径：
  1. `MainWindow::NoteTypeFilterCounts` 统计的是本次**未过滤批次**的 `hits`，且发生在
     GUI 侧去重之后（`MainWindow.cpp:3597`、`MainWindow.cpp:4635`）。
  2. 该批次默认 `DefaultTopK = 50`，滚动最多 `MaxTopK = 1000`（`MainWindow.cpp:275-277`）。
     因此命中量大于批次上限时，页签数字必然小于全索引真实命中量；这不是索引漏文件。
  3. `TypeFilterIndexForHit` 对 `kind != "file"` 一律归入“其他”
     （`TypeFilter.h:91`）。文件夹优先排序后，命中的 folder 行也会进入“其他”，
     进一步压低文档等命名页签的数字。
- 修复选项（未实施，需要产品确认）：
  - 方案 A：标签明确写成“本批 N”，保持零后端开销，语义诚实；
  - 方案 B：新增后端类型直方图 IPC（对查询结果在硬上限内做一次计数），
    需要评估每次键入的额外扫描成本与缓存策略；
  - folder 行若需单列，需要新增“文件夹”页签或从“其他”中剔除并调整“五类之和=全部”的不变量。
- 修复实施（2026-11-08）：
  - 新增 `TypeFilterTabLabelMore(filterIndex, count)`，输出 `(N+)`；`MainWindow::NoteTypeFilterCounts`
    增加 `more` 参数，并记录到 `typeFilterCountsMore`。
  - 仅当“批次未 final”或“final 且批次行数达到 top-K 上限”时 `more=true`；批次短于上限时保持精确计数。
    因此在无后端 total 的情况下只会少报，不会多报。
  - folder 行仍归入“其他”，未新增页签，未改变“五类之和=全部”的不变量。
  - 验证：GUI LogicProbe `--case all` 通过 3993 项、失败 0 项，其中包含 10 个 `(N+)` 标签边界用例
    （0、9、10、99、100、1000、size_t 最大值、页签索引回绕）。
- 残余风险：若直接改成全索引计数而不设上限，会在每次键入触发一次大范围扫描，
  违反本项目 bounded query 规则。

## KI-2026-11-08-01 — 大文件采样回填没有可观测进度，去重结果在回填完成前是“部分生效”

- 严重性：P2（可观测性；用户无法判断“为什么这两个大文件还没合并”）
- 发现时间：2026-11-08 CST
- 状态：**已修复并验收（2026-11-18）**，Rust 与 C++ 侧均通过测试；staging v36 实例实测输出 `sample_backfill=done`
- 现象：`IdentityRecord` 的 head/tail 采样（KI-2026-11-01-05 / -12）是新增字段；
  旧索引行没有 `sample`，由 `Indexer::backfill_samples` 每次维护 pass 最多处理
  `SAMPLE_BACKFILL_CHUNK=256` 行、最多写 `SAMPLE_BACKFILL_ROWS=32` 行，逐步补齐。
  `IndexStatus`（`crates/ps-ipc/src/messages.rs:617`）没有回填游标/剩余量字段，
  CLI 与设置页都看不到进度。
- 影响：在回填完成前，旧索引里超过采样阈值的大文件只有 a 层（文件名 + 文本 SimHash +
  文件大小）可用，b 层（size + XXH3-128(head ‖ tail)）尚未生效；这不是索引损坏，
  也不需要重索引。
- 实现（2026-11-18）：
  1. `IndexStatus` 追加 trailing additive 字段
     `sample_backfill_pending_roots` / `sample_backfill_roots_total`（协议 minor 35→36，
     遵守 ADR-IPC-WIRE-003）；状态查询对每个 enabled root 只做一次游标点读，
     不扫描 identity plane，也没有新增全表扫描。
  2. 游标缺失、损坏或 `done == false` 计为 pending；仅统计 enabled root，
     paused/offline root 不会产生假积压。`total == 0` 一律表示“unknown”，
     客户端不得解读为“已完成”。
  3. `ps doctor` 在 pending 时输出 `sample-backfill` 问题项，
     `index-status` 输出 `sample_backfill=unknown|done|pending N/M`。
  4. GUI 设置页诊断区显示“大文件采样回填: 已完成”或“N/M 个目录待回填”，
     C++ 解码器同时补齐 v35 `heavy_dropped_oldest` 尾部字段的消费，
     否则 v36 的两个字段会落在错误偏移。
- 验证：`ps-engine` 新增 6 态测试（空 root / 无游标 / 损坏游标 / 运行中 / 已完成 /
  已禁用）通过；`ps-ipc` 110 项 + wire golden 4 项通过；
  `ps-cli` 53 项通过；GUI LogicProbe `--case all` 56182 项通过、失败 0。
- 残余验收（2026-11-18 已闭合）：staging Release 实例（`protocol=0.36`）在基线索引
  （`object_docs=141155` / `content_docs=1293415`）上输出
  `sample_backfill=done`，`census_settled=true`，6 个 enabled root 全部普查完成。
  证据见 `documents/UAT/2026-11-18/UAT_Staging_v36_SampleBackfill_and_Preview_Gates_2026-11-18.md`。

## KI-2026-11-08-02 — b 层“同一文件”判定不要求文件名/SimHash 一致（已定案）

- 严重性：P2（语义确认，不是缺陷）
- 发现时间：2026-11-08 CST
- 状态：**已定案（2026-11-09）**，依据本轮目标原文的 b 层条件“a 中三项里如果
  至少命中文件大小完全一致一项，则要求提取头/尾 64 KiB、XXH3-128 完全一致
  则认为是同一文件”：大小一致是唯一硬门禁，文件名与文本 SimHash 只作筛查
  信号，不作否决。实现无需改动。
- 当前实现：b 层在 `same_size + SAMPLE_VERSION + XXH3-128(head ‖ tail)` 完全相同时判定为同一内容，
  文件名与文本 SimHash 只参与 a 层候选筛选，不作为否决条件。
- 设计理由：同一文件被重命名/移动后仍应合并为一组；若把文件名当否决条件，会漏掉移动副本。
- 需要确认：极端情况下（同大小、头尾各 64 KiB 相同、中间不同）会把两个不同文件折叠为同一组。
  采样窗口固定为头/尾各 64 KiB，中间差异不会被发现；这是成本与准确率的折中。
- 该折中的代价已量化：b 层每次只多读 128 KiB；若改为“文件名或 SimHash 至少
  一项相同”作为 b 层门槛，会漏掉改名/移动后的副本，与“同一文件合并”目标
  直接冲突，因此不采纳。仅当用户明确要求“宁可漏合并也不误合并”时再评估。

## KI-2026-11-08-03 — 第二个 daemon 实例复用首个实例的 indexd 端点，索引会串写

- 严重性：P2（多实例 / 测试隔离；正常单实例使用不受影响）
- 发现时间：2026-11-08 CST
- 状态：**已修复（2026-11-18）**，已通过双实例隔离 E2E 验证
- 现象：用独立 config（`ipc.endpoint_name = "personal-searchd-dedupe"`、独立 `data.data_dir`）
  启动第二个 `personal-searchd` 时，兼容启动器仍按 `ps_engine::indexd_endpoint()` 的默认值
  `personal-indexd` 派生子进程。首个实例的 indexd 已占用该端点，于是第二个实例的
  `wait_for_indexd` 连上的是首个实例的 indexd，索引请求被写入首个实例的数据目录。
- 证据（修复前）：2026-11-08 隔离去重 E2E 中，dedupe 实例的 `index-status` 返回
  `root #6 path=Z:\Library\电影\Other\zhcn` 与 `object_docs=15535`，即 staging 索引；
  从 staging 移除误加的 root 后恢复 `object_docs=15525`。
- 修复实现：新增 `ps_config::indexd_endpoint_for(query_endpoint)` 作为唯一派生规则，
  历史默认 `personal-searchd.sock` 仍映射为 `personal-indexd`，其他名称派生为
  `<stem>-indexd`，超长名称按 `MAX_ENDPOINT_NAME_LEN` 截断并追加 8 位稳定摘要。
  `ps_engine::indexd_endpoint_or(query_endpoint)` 统一“显式 `PS_INDEXD_ENDPOINT` 覆盖优先、
  空值忽略”的优先级，`ps-daemon` 的等待预算、`spawn_sibling` 注入的子进程环境、
  `ps-queryd` 的转发目标与 `ps-indexd` 的 bind 端点全部走同一函数，不再有编译期常量分叉。
- 证据（修复后，2026-11-18，debug 二进制双实例 E2E）：
  第二实例 `ipc.endpoint_name = "personal-searchd-iso1108"`，派生端点
  `personal-searchd-iso1108-indexd`；daemon / indexd / queryd 三条日志一致；
  第二实例 `index-status` 返回 `object_docs=0 content_docs=0`，
  staging 保持 `object_docs=141155 content_docs=1293415`，互不污染。
- 兼容性：显式设置 `PS_INDEXD_ENDPOINT` 的部署（含 staging `personal-indexd-staging`）
  行为不变，三进程均优先使用该覆盖值。
- 影响面：单实例部署无影响；影响并行测试、双实例对照实验和多用户同机场景。

## KI-2026-11-09-04 — 轻任务整轮持有 `upsert_lock`，重任务深度分析永远停在 0%

- 严重性：P1（重任务进度长期不可信；设置页显示轻任务 100% 而重任务 0%）
- 发现时间：2026-11-09 CST
- 状态：**已修复**（`crates/ps-engine/src/indexer.rs`，未改索引结构，无需重索引）
- 现象：`ps.exe index-status` 连续采样：

  ```
  heavy=10484 → 12122 → 13041 → 14156 → 14961 → 16676   (单调上涨)
  heavy_done=10                                          (恒定)
  heavy_in_flight=16                                     (恒定)
  ```

  设置页“扫描位置”tab 的重任务行因此长期 `重任务 进度 0%`，用户看到的“轻重任务百分比不对”
  就是这个读数，不是前端把两个百分比算进了同一个分母。
- 根因（两层叠加）：
  1. `apply_upserts` 在整轮 pass 只取一次 `upsert_lock`；`force_rescan` /
     `video_heavy_rescan` 都要先等同一把锁。根 #9（`z:\OneDrive\`）一次轻任务
     pass 有 124,906 个文件，锁被整轮持有，heavy worker 一直等不到。
  2. `HEAVY_BATCH=16` + 单 worker + `InFlightGuard` 整批持有 in-flight 标记：
     批次里的第一个 job 卡在 `force_rescan`，16 个 in-flight 名额就全部占住，
     `heavy_done` 无法前进。
- 影响：深度分析（VLM/ASR/概念等 heavy lane）在超大 root 下永不推进；重任务进度
  永远是 0%，且 durable `heavy` 待办只增不减。轻任务本身不受影响。
- 修法（已实施）：
  - 新增 `heavy_lock_waiters: AtomicUsize` 与 RAII 计数器 `HeavyLockWaiter`：
    heavy 侧在阻塞取锁前登记，阻塞结束后（含 panic 展开）自动注销。
  - 轻任务 pass 在**每个已提交的 chunk 边界**（`flush()` 之后，缓冲区已清空）
    调用 `yield_upsert_lock`：有 heavy 等待者时释放 `upsert_lock`，让出
    `HEAVY_LOCK_YIELD=3ms` 后重新获取；没有等待者时零开销。
  - 让锁期间不持有任何未提交状态；重新拿锁后立即重新检查取消，取消会重新
    武装 reconcile，不丢工作。
  - `force_rescan` / `video_heavy_rescan` 保持原有语义：单文件 plan 小于
    `ADAPTIVE_MIN_PASS`，内部不会让锁。
- 验证：
  - 新增单测：`HeavyLockWaiter` 计数与 panic 注销、`release_and_repark` 两个分支
    （有/无等待者时锁的真实持有状态）、`cancelled_pass`、毒化 mutex 恢复、
    带 heavy 等待者时 6 文件 mass pass 仍完整提交。
  - `cargo test -p ps-engine --lib`：823 passed / 0 failed。
  - 运行期验收（staging 重建后）：`heavy_done` 持续增长、`heavy_in_flight` 不再
    恒为 16、`heavy` 不再单调上涨，同时轻任务 files/expected 继续推进。
- 残余风险：`InFlightGuard` 仍按 16 个一批持有 in-flight 标记。若单个 heavy job
  自身卡住（模型加载、外部进程），仍会占住整批名额；建议后续改为按 job 释放。

## KI-2026-11-09-05 — `in_flight_bytes` 从不重置，越过抽取预算后退化为每文件一次提交

- 严重性：P2（索引吞吐 / 写放大；不影响正确性）
- 发现时间：2026-11-09 CST（审计 KI-2026-11-09-04 的同一热循环时发现）
- 状态：**已修复**（`crates/ps-engine/src/indexer.rs`，未改索引结构，无需重索引）
- 现象：`apply_upserts_locked` 用 `in_flight_bytes` 累计本批待写正文大小，达到
  `extract_budget_bytes` 就 flush；但 `flush()` 已经 `drain` 了 `text_ops`，
  计数器却没有归零。于是第一次越过预算后，后续每个文件都再次满足
  `in_flight_bytes >= extract_budget_bytes`，mass pass 退化成“每个文件一次提交”。
- 影响：大正文目录的索引写放大和提交次数显著上升，直接拖慢首轮索引；
  不影响索引正确性或内存上限（flush 仍然清空缓冲）。
- 修法：在每次 `flush()` 之后把 `in_flight_bytes` 归零，使预算重新表示
  “当前缓冲区里的正文字节数”。
- 验证：新增 `extract_budget_resets_after_each_flush`：预算 10 字节、6 个 8 字节
  文件，断言内容提交次数为 3（每 2 个文件一个窗口），而不是每文件一次。
- 残余风险：预算为 0 时仍等价于“每文件一次提交”，这是显式配置的下限语义，
  未改动。

## KI-2026-11-09-06 — Windows 网络路径瞬断被映射为 NotFound，一次 reconcile 清空 root#9 约 12.5 万行

- 严重性：P0（索引数据面被误清空，必须整根重建；搜索召回骤降）
- 发现时间：2026-11-09 CST
- 状态：**已修复**（`crates/ps-fs/src/lib.rs`、`crates/ps-engine/src/state.rs`、
  `crates/ps-engine/src/indexer.rs`；**未改索引结构**，已有索引可直接复用；
  修复只影响之后的 reconcile，运行中的旧 indexd 需重启才生效）
- 现象：root #9（`z:\OneDrive\`；`Z:` 是 `\\192.168.2.100\storage` 的映射盘，
  `Win32_LogicalDisk.DriveType=4` = `DRIVE_REMOTE`）在一次维护扫描后，
  运行期 `index-status` 采样从
  `object_docs≈140,434 / content_docs≈1,223,795` 掉到
  `object_docs≈15,538 / content_docs≈176,522`；root#9 随后按原根 ID 从头重建
  （修复落地时进度 `27,366 / 124,906`）。同时间线出现过
  `ReadDirectoryChangesW ... error 64`（`ERROR_NETNAME_DELETED`，网络名不再可用）。
- 根因：Windows 在网络共享瞬断时把失败映射为 `NotFound`。实测错误码映射：

  ```text
  code=   2 kind=NotFound          系统找不到指定的文件。
  code=   3 kind=NotFound          系统找不到指定的路径。
  code=  53 kind=NotFound          找不到网络路径。          (ERROR_BAD_NETPATH)
  code=  59 kind=Uncategorized     出现了意外的网络错误。    (ERROR_UNEXP_NET_ERR)
  code=  64 kind=Uncategorized     指定的网络名不再可用。    (ERROR_NETNAME_DELETED)
  code=  67 kind=NotFound          找不到网络名。            (ERROR_BAD_NET_NAME)
  code=1231 kind=NetworkUnreachable 不能访问网络位置。
  ```

  旧 `reconcile` 把根目录扫描的 `NotFound` 直接当作“真实空扫描”：不设
  `scan_io_failure`、`scan_complete=true`，merge-join 于是把全部状态行判为删除。
  一次瞬断即可墓碑化整根。`EMPTY_SCAN_CONFIRM=2` 当时也挡不住：`retry_after_ms=now`，
  两次背靠背扫描（200 ms tick）就能“确认”。
- 修法：
  - `ps-fs::is_unreachable_network_error`：Windows raw code `53/59/64/67/1231`
    判定为网络不可达。
  - `ps-fs::is_network_root`：UNC / `\\?\UNC` 前缀，或 `GetDriveTypeW` 返回
    `DRIVE_REMOTE` 的映射盘。
  - `ps-fs::root_scan_failure_is_transient`：网络错误码一律 transient；
    `NotFound` / `NotADirectory` 仅当根是网络源时 transient；其余根级 I/O
    （ACL 拒绝、`ENAMETOOLONG` 等）transient；`JournalInvalidated` / `Watcher`
    返回 false（走调用方的全量重建路径）。
  - `reconcile`：transient 根失败 → `source_mark_offline(Io)` +
    `state_mark_needs_reconcile` + `scan_io_failure=true`，**不删除任何行**。
  - 本地根真实消失（`NotFound` / `NotADirectory`）不再立即墓碑化，改为进入
    空扫描确认：至少 `EMPTY_SCAN_CONFIRM=2` 次完整观测，且距首次观测
    ≥ `EMPTY_SCAN_CONFIRM_MIN_GAP_MS=30_000` ms。
  - `source_empty_scan_step` 返回 `(count, first_ms)` 并保持 `since_ms` 为首次
    观测时间；`retry_after_ms=now+30s` 把 200 ms 维护 tick 停在该窗口之外，
    避免 30 秒内反复做全量 diff。
- 验证：
  - `ps-fs` 新增：错误码集合、跨平台仅 Windows、UNC/VerbatimUNC 识别、
    本地缺失根不算 transient、网络根失败恒 transient；`ps-fs` 单测 219 passed。
  - `ps-engine` 新增 `unreachable_network_root_is_offline_not_deleted`：真实扫描
    `\\localhost\no-such-share-psk\dir`，断言 `offline=true / deferred=true /
    deleted=0`、行保留、`OfflineClass::Io`、`needs_reconcile` 保留。
  - 更新受新语义影响的测试：本地缺失根“先延迟、窗口到期后确认”、周期扫描、
    photo heavy 删除、完成标记清理、空扫描后内容恢复。
  - `cargo test -p ps-engine --lib`：824 passed / 0 failed；
    `cargo clippy -p ps-fs -p ps-engine --all-targets --all-features -- -D warnings`
    干净；`cargo fmt --all -- --check` 干净。
- 残余风险：
  1. 映射盘被 `net use /delete` 彻底移除后 `GetDriveTypeW` 返回
     `DRIVE_NO_ROOT_DIR`，本修复无法区分“本地盘符消失”与“网络映射被删”，
     仍会在 30 s 窗口 + 两次确认后墓碑化。后续建议在 root 注册时持久化
     `remote` 标记（属 root state schema 变更，需迁移并单独验证）。
  2. 网络源永久下线时索引会永久保留（符合“离线不清空”策略），只能由用户
     显式移除 root 释放空间。
  3. 本地 root 真被删除时需 ≥30 s 且两次确认才 tombstone，期间 UI 仍显示
     旧结果，属于确认窗口的显式取舍。
  4. 修复不改变已删除的行：root#9 需要跑完当前重建；
     修复本身不需要重索引，也不需要迁移索引格式。

---

## KI-2026-11-09-07 — 语义检索下限高于当前语料相似度分布，语义通道整批被门控（已修复 2026-11-21）

- 严重性：P2（不是崩溃/错误，但用户侧表现为"语义搜索零命中"）
- 发现时间：2026-11-09 15:0x CST（staging `9abeceb` 实例，只读 probe + `PS_QUERY_TRACE`）
- 状态：**已修复（2026-11-21 CST）**，按用户拍板的方案 B 实施：
  `vector_min_similarity` 0.60 → 0.55；BGE 相对门槛 0.85 → 0.90；BGE 语义平面新增
  20 行硬上限（`SEMANTIC_HIT_CAP`）。`clip_min_similarity` 保持 0.30 不变。
- 现象：`stream`（Fused 检索）在纯语义查询下返回 0 条，而同样关键词走 `search`
  （纯词法）有命中。
- 证据（BGE 文本塔，floor=0.600）：

  ```text
  stream "日落"      raw=12 top1=0.525 top3=0.517 p50=0.506 min=0.501
  stream "海边日落"  raw=12 top1=0.538 top3=0.536 p50=0.522 min=0.513
  bge_kept kept=0 dropped=12
  ```

- 证据（CLIP 图像塔，floor=0.300，临时打开 clip lane）：

  ```text
  stream "日落"         raw=12 top1=0.274 top3=0.267 p50=0.260 min=0.255
  stream "beach sunset" raw=96 top1=0.298 / 0.282（AND 两叶）
  kept=0 dropped=12 / 96
  ```

- 判定：两条语义通道都正常召回（候选非空、模型已装载），全部丢失发生在
  相似度 gate；阈值相对本语料的相似度分布偏高。
- 影响：图片语义检索（CLIP）与文本语义扩展（BGE）在当前配置下实际不可用，
  只保留词法结果。用户会把"搜不到"理解为功能缺失。
- 决策（2026-11-21 CST，用户拍板方案 B）：两个通道不整体下调，只放宽 BGE 绝对
  下限，并把精度纪律移到相对门槛 + 行上限上：
  1. `vector_min_similarity` 0.60 → 0.55（单汉字 caption 落在 0.52–0.58 带）；
  2. `SEMANTIC_RELATIVE_RATIO` 0.85 → 0.90（相对门槛收紧，抑制低分长尾）；
  3. 新增 `SEMANTIC_HIT_CAP = 20`，BGE 平面 admission 后截断，防止平台期外扩；
  4. CLIP 保持 0.30，独立平面不受该上限约束。
- 验证（staging 压测索引，object_docs=141140 / content_docs=1292976）：
  `猫` 50→50（top1 不变）、`狗` 50→50（top1 换成 detector 命中行）、
  `海边` 29→31、`猫 视频` 22→22。单汉字召回变宽，未出现结果爆炸。
- 单测：`cargo test -p ps-engine --release --lib semantic_hits` 9 passed；
  `cargo test -p ps-config --release` 40 passed。
- 残余限制：trace 只在 probe 实例上取得，未在生产 pathway 常驻；若需要长期
  可观测，应把 gate 统计做成 `index-status` 之外的独立诊断命令。

---

## KI-2026-11-13-01 — GUI 协议契约缺少 ReanalyzeObject 驱动，全量探针恒有 2 项失败

- 严重性：P2（不是运行时缺陷，但全量探针永久红，CI 门禁失去信号价值）
- 发现时间：2026-11-13 05:26 CST（`_tmp/build/gui/current` 构建产物，`--logic-probe --case all`）
- 状态：**已修复（2026-11-13 06:50 CST）**。与结果行高亮改动无关：`git show HEAD:apps/ps-gui-native/tests/LogicProbe.cpp`
  同样没有该驱动，失败项在 HEAD 上即可复现。
- 现象：

  ```text
  FAIL row_has_a_driver_reanalyze_object
  FAIL protocol.every_row_has_a_driver rows=54 drivers=53
  LOGICPROBE_RESULT case=all passed=5994 failed=2
  ```

- 证据：
  - 后端已存在该请求：`crates/ps-ipc/src/messages.rs:169`（`MSG_REANALYZE_OBJECT=104`）、
    `crates/ps-engine/src/lib.rs:9543`（`reanalyze_object`），fixture 行在
    `crates/ps-ipc/tests/fixtures/wire/requests.txt:51`。
  - GUI 侧只固定了常量与变体下标（`ipc/ProtocolContract.h:94`、`:363`；
    `tests/LogicProbe.cpp:9648`、`:9750`），但 `ipc/SearchClient.h` 没有对应方法，
    `tests/LogicProbe.cpp` 的 `RowHandlers()`（约 9200 行）也没有 `reanalyze_object` 条目。
  - 该行的 magic / 协议版本 / message type / golden frame 断言全部通过，只有“驱动”这一项缺失，
    所以这是覆盖不到，而不是帧编码错误。
- 影响：`--logic-probe --case all` 永远返回 1；任何把全量探针当门禁的脚本都无法区分新旧回归。
- 修复方向（二选一，待决策）：
  1. 若 GUI 计划提供“重新分析该文件”，补 `SearchClient::ReanalyzeObject(root_id, object_id)`
     与 `RowHandlers()` 条目，让真实编码路径参与 golden 对比；
  2. 若该请求只由后端内部/CLI 使用，把该行显式列为“fixture-only”，
     在 `protocol.every_row_has_a_driver` 中排除并注明理由。
- 验收要点：`--logic-probe --case all` 返回 0；新增/排除理由写进本条目。
- 代码参考：`apps/ps-gui-native/tests/LogicProbe.cpp:9200`、`:10027`；`apps/ps-gui-native/ipc/SearchClient.h`。

### 实施记录（2026-11-13 06:50 CST）

- 采用方案 1：GUI 增加真实解码路径，让该请求参与 golden 帧对比，而不是把行标成 fixture-only。
- `ipc/SearchClient.h`：新增 `ReanalyzeJobState`、`ReanalyzeJobStatus` 与
  `bool ReanalyzeObject(root_id, object_id, status, error)`；字段顺序、枚举序号与
  `messages.rs` 的 `ReanalyzeJobStatus` / `Response::ReanalyzeStatus` 一一对应。
- `ipc/SearchClient.cpp`：新增 `EncodeReanalyzeObject`，把
  `ReanalyzeObjectReplyMessageType` 加入 `IsAllowedControlReply`，并按 postcard 布局解码
  `variant, root_id, object_id, queued, state, error_code, root_pending, root_done, root_failed`。
- 解码边界：`object_id == 0` 在发请求前拒绝（与 `messages.rs` 的 `InvalidId` 一致）；
  `root_id == 0` 合法（表示由对象解析 root），非零 root 要求回显一致；未知 `state` 拒绝；
  三个计数器按 `u32` 上界校验，避免静默截断；尾随字节拒绝；任何失败都清零 `status` 并把
  真实原因写入 `error`，不把半填状态交给 UI。
- `tests/LogicProbe.cpp`：`RowHandlers()` 增加 `reanalyze_object`，使用 fixture 的
  `root_id=7,object_id=1234` 走真实编码路径；mock 返回 daemon error，验证错误上报。
- 复跑证据：`_tmp/probe/all-reanalyze.txt` → `LOGICPROBE_RESULT case=all passed=6002 failed=0`
  （此前 `passed=5994 failed=2`）。
- 说明：本次只补齐客户端协议能力与契约驱动；GUI 上“重新分析该文件”的具体入口仍属于
  PR-5 的后续接线，未在本条目中新增用户可见动作。

---

## KI-2026-11-13-02 — `duplicate_relation_filter_hard_cut` 并行全量测试偶发失败

- 严重性：P3（测试稳定性；不影响 production 运行时行为）
- 发现时间：2026-11-13 15:10 CST
- 状态：**已修复（2026-11-21，测试确定性；production 语义不变）**，见本节末「实施记录」
  （2026-11-18 曾校正为“未修改”，当时根因标为“待确认”；本轮定位到 IdleGate 90% ingest 地板后关闭）
- 现象：`cargo test -p ps-engine --lib` 在全量并行执行时，`tests::duplicate_relation_filter_hard_cut` 偶发失败一次；随后整库复跑 1092 passed / 0 failed。
- 证据：
  - 失败只出现在一次全量并行运行；该次输出的具体断言文本未保留（后续复跑均通过）。
  - 隔离复跑 10 次（`--exact`）全部通过，单次耗时 0.38–0.52 s。
  - 测试本身已有 90 s 收敛 deadline 与 150 s watchdog，注释明确说明该断言是 "eventually" 语义、并行 runner 下可能被拖慢。
- 根因（2026-11-21 确认）：并行全量 runner 会让系统 CPU 采样越过 90% 的 ingest 地板，`ResourcePolicy::ingest_allowed`
  因此整段 park 索引（这是 KI-2026-11-14-01 的既定语义，不是缺陷）。duplicate plane 的发布窗口被拖到
  in-body 收敛 deadline 之外，断言失败；与 `tmp_dir` 唯一性无关。同一根因也命中
  `service::create_modify_delete_converge_through_service`（并行偶发），二者均按同一方式修复。
- 影响：全量测试偶发变红，降低门禁信号价值；不涉及用户可见功能。
- 修复方向：下次复现时保留完整失败输出与 `--test-threads` 配置；若确认为收敛 deadline，将断言改为带明确超时错误的轮询，并把该测试标记为需要较低并行度（或延长 deadline，同时保持 watchdog 严格大于 in-body deadline）。
- 验收要点：并行全量连续运行 10 次无失败；不降低断言强度；失败时能直接看到未收敛的具体 probe 内容。
- 代码参考：`crates/ps-engine/src/lib.rs:20353`；`crates/ps-engine/src/test_support.rs:223`（`timed_test!`）。

### 实施记录（2026-11-21）

- 新增 `#[cfg(test)] ResourcePolicy::force_idle_sample(sample)` 缝隙（`lib.rs:2503` 附近）：把下一次
  idle-probe 采样钉死为给定值，并把探测间隔拉到 1 小时，避免测试期间再次被真实 CPU 采样覆盖。
  这是 test-only seam，不改变 production 的 30%/90%/300 s 契约。
- `duplicate_relation_filter_hard_cut` 不再等待调度环：保留真实 root 注册、indexer、reconcile 与
  duplicate-plane 发布，只移除「等 IdleGate 放行」这一跳（注释已写明原因）。
- `service::create_modify_delete_converge_through_service` 在 `set_mode_override(Aggressive)` 后调用
  `engine.policy.force_idle_sample(0.0)`，退出时仍恢复 `set_mode_override(None)`。
- 验证：`cargo test -p ps-engine --lib` → **1268 passed / 0 failed**（94.79 s，`_tmp/uat/full_lib_run2.log`）；
  `_tmp/scripts/run_service_parallel.ps1` 8 进程 × 5 轮 = **40/40 通过**；`cargo fmt --all`、
  `cargo clippy -p ps-engine --all-targets --all-features -- -D warnings` 均通过。
- 附带修复并行脚本判定 bug：原脚本读 `$_.ExitCode`，在 `-File` 上下文恒为空，导致「8 FAILED」假报；
  现改为匹配输出文本 `test result: ok. 1 passed`。


---

## KI-2026-11-13-03 — XLSX 段落丢弃单元格坐标，证据只能到 `sheet-N`

- 严重性：P3（vNext 能力缺失；不影响 RC 的 sheet 级证据）
- 发现时间：2026-11-13 16:40 CST
- 状态：**已修复（2026-11-18）**，见本节末「落地记录」
- 现象：`scan_sheet_cells` 只把 `<c>` 内的文本追加到输出，`r="B42"` 的坐标被丢弃；预览与证据栏只能给出 `sheet-N`，不能给出 `Sheet2!B42`。
- 证据：`crates/ps-engine/src/office.rs:1327` 起的扫描器不读取 `r` 属性；表征测试 `xlsx_sheet_cells_use_shared_and_inline_text_and_skip_numbers`（`office.rs:2576`）只断言文本内容。
- 根因：PR-5.1 的最小实现只承诺 sheet 级定位；cell 级定位需要同时保存坐标并扩展证据字段。
- 影响：RC Tier 0/1 不受影响；方案文档 §7 的 PR-5（vNext）中 `Sheet2!B42` 定位不可用。
- 修复方向：在 `scan_sheet_cells` 保留 `(row, col)` 或原始 `r` 值，再评估证据字段扩展是否改变持久化结构；若改变，须先给出迁移与重索引方案并向用户报告。
- 验收要点：数字单元格不产出文本但坐标可用于定位；`sharedStrings` 与 inline string 都能定位；截断时坐标与文本保持一致。
- 代码参考：`crates/ps-engine/src/office.rs:1029`、`:1327`、`:2576`。

### 实施记录（2026-11-18）

- section 标签由 `sheet-N` 改为 `SheetN!<cell>`：`N` 仍是 manifest（播放顺序）的 1-based sheet 序号，
  `<cell>` 是该 sheet 中**第一个真正写入正文文本的单元格**的 `r` 坐标；空 sheet、chartsheet 槽位、
  全部单元格都没有 `r` 时回退 `SheetN!A1`。
- `scan_sheet_cells` 读取 `<c r="...">`；`emit_cell` 返回是否真的写入文本，布尔/错误/越界 shared index/
  预算耗尽的单元格不会被当作锚点；坐标在正文之前读取，part 在单元格中途截断时已读坐标仍有效。
- `is_cell_address` 校验 1–3 个大写列字母 + 1–7 位数字 + 行号 `1..=1_048_576`；`r` 会原样进入 UI 标签，
  所以非法值视为“没有坐标”，绝不回显原文。
- 预览重解析闸门改用 `office::is_xlsx_section_label`：同时接受新式 `SheetN!<cell>` 与旧式 `sheet-N`，
  因此旧索引行的 XLSX section 请求行为不变。
- 索引 schema、content 文本、wire 协议均未改变。旧标签重解析不到新 section 时回退 `BodyPrefix`，
  与既有“section 不存在”降级一致；已索引 XLSX 如需新标签按对象 `reanalyze` 重新抽取，不需要全库重索引。
- 设计决策变更：`documents/UAT/2026-11-11/UAT_Addendum_PR5_Evaluation_2026-11-11.md` §56 主张 section 保持
  `sheet-N` 稳定。改为 `SheetN!<cell>` 后每个 sheet 只有一个、且与命中位置无关的锚点（首个有文本的单元格），
  同一文件重复抽取结果稳定，不引入“同一 sheet 多个 section”的问题。
- 测试：`cargo test -p ps-engine --lib` 1144 passed / 0 failed（新增 6 例，包含 `A0`/`A1048577`/`AAAA1`/
  小写 `b42` 等 Boundary±1）；`cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过。
- 未验证：全仓覆盖率未重跑（上次 91.66%，未达 AGENTS.md §5 的 100%）；staging 二进制未重建，
  尚未在活索引上做 `reanalyze` 验证。详见 `documents/UAT/2026-11-18/UAT_KI13_03_XLSX_Cell_Anchor_2026-11-18.md`。

---

## KI-2026-11-13-04 — 扫描件 PDF 的 OCR 文本按单字加空格，预览正文无法匹配连续中文查询词

- 严重性：P3（高亮呈现；不影响检索召回与命中判定）
- 发现时间：2026-11-13 18:00 CST
- 状态：**已修复（2026-11-15，见本节「实施记录」）**
- 现象：查询「报告」命中扫描件 `采购验收报告.pdf` 时，结果行的文件名/路径正常显示红色命中，但预览正文显示为「采 购 验 收 报 告」，查询词不是连续子串，正文不着色，读者无法从正文判断命中了哪一处。
- 证据：`_tmp/e2e-run/preview-hl-red-1113b.png`；该文件 OCR 文本在索引中每个汉字之间带一个半角空格。
- 根因：OCR 输出按识别 token 逐字拼接并加入分隔空格；正文高亮使用 `insights::FindMatchHighlights` 的字面子串匹配（`apps/ps-gui-native/insights/SearchMatchHighlight.h`），不做空白归一化。
- 影响：仅影响扫描件/OCR 来源的预览着色；文档类型预览（DOCX/PPTX/XLSX/文本类 PDF）不受影响；列表行高亮不受影响。
- 修复方向（择一，需先确认不改变持久化结构）：
  1. 渲染侧归一化：在预览正文匹配时跳过单字之间的空白（保持原始文本展示，仅让匹配指针忽略空白），不触碰索引；
  2. 索引侧归一化：OCR 文本按 CJK 连续字符合并后再持久化，会改变 content 文本，需要重索引与结构评估，必须先向用户报告。
- 验收要点：扫描件命中中文词时正文可出现红色命中；不含空格的正常文本行为不变；英文单词之间的空格不得被跨过（避免 `foo bar` 与 `foobar` 混同）；归一化后 span 仍按 UTF-16 code unit 定位且不跨 surrogate pair。
- 代码参考：`apps/ps-gui-native/insights/SearchMatchHighlight.h:506`（`FindMatchHighlights`）、`apps/ps-gui-native/MainWindow.cpp:130`（`PaintDocumentPreview`）。

### 实施记录（2026-11-15）

- 采用修复方向 1（渲染侧），不触碰索引结构、content 文本与持久化格式，因此不需要重索引。
- `apps/ps-gui-native/insights/SearchMatchHighlight.h` 新增 OCR gap 匹配：
  - `MaxOcrGapUnits = 2`：只在两个非 ASCII 单词码元之间跳过多达 2 个查询空白；
  - `HasNonAsciiWordUnit`：gap 两端必须都是非 ASCII 单词码元，ASCII 永不跨空格
    （`foo bar` 不会匹配 `foobar`）；
  - `MatchAcrossOcrGaps` / `FindExactWithOcrGaps` /
    `FindMatchHighlights(..., allowCjkSpacing)` / `CropToFirstMatch(..., allowCjkSpacing)`。
- 默认 `allowCjkSpacing = false`，结果行、路径、文件夹行高亮行为完全不变；仅文档预览 opt-in：
  - `apps/ps-gui-native/MainWindow.cpp` 的 `PaintDocumentPreview`；
  - `apps/ps-gui-native/insights/Insights.cpp` 的 `LocateDocumentPreviewMatch`。
- 边界：`报   告`（3 个空格）不匹配；`采购\n验收` 可匹配；尾部不足 needle 长度时提前退出，
  避免最坏 O(n²) 扫描。
- 测试：
  - `--logic-probe --case searchhighlight` 881/881 通过
    （`_tmp/probe/ki1304-searchhighlight-final.txt`）；
  - `--logic-probe --case all` 44809/44809 通过（`_tmp/probe/ki1304-all-final.txt`）。
- staging 活体验证：
  `doc-preview "Z:\OneDrive\文档\Office Lens\采购验收报告.pdf" --locator page:1`
  返回 `status=Ok source=Reparse segments=1`，p50 404.784 ms；正文确为
  「采 购 验 收 报 告」单字空格形态，证明触发条件真实存在。
- 影响面：仅扫描件/OCR 来源的预览正文着色；不改索引结构，不需要重索引。
- 剩余 vNext：DOCX 页级定位、PDF 文本层 bbox。

---

## KI-2026-11-13-05 — 文档预览片段定位只认精确词，近似词命中会回退到正文开头

- 严重性：P3（呈现；不影响检索召回与命中判定）
- 发现时间：2026-11-13 21:00 CST
- 状态：**已修复（2026-11-13，见本节「实施记录」）**
- 现象：查询 `paranormal activty` 命中 `Paranormal.Activity.720p.BluRay.x264.YIFY.srt` 时，列表行的标题与路径正常显示 `Paranormal` 红、`Activity` 蓝，但右侧正文回退为「正文开头（未定位命中片段）」；正文前缀的前几行字幕不含命中词，因此正文没有蓝色高亮。
- 证据：`_tmp/e2e-run/hl-verify-srt-preview.png`；同一查询的列表行证据为 `_tmp/e2e-run/hl-verify-redblue.png`。
- 根因：预览请求的定位器只携带精确查询词；后台找不到精确词时返回 `BodyPrefix`，而 GUI 的近似词着色只作用于已返回的正文前缀（`apps/ps-gui-native/insights/Insights.cpp` 的 `FormatDocumentPreview` / `BuildDocumentPreviewView`，`DocumentPreviewSource::BodyPrefix`）。
- 影响：仅影响近似词命中的文档预览；列表行、路径、文件夹行高亮不受影响；精确词命中不受影响。
- 修复方向（择一，均不要求重索引）：
  1. 协议侧：预览请求携带 exact + similar 候选词集合，由后台定位首个候选片段；需确认协议版本兼容与上限。
  2. 呈现侧：GUI 在 `BodyPrefix` 内用同一 `MatchHighlightPlan` 定位首个近似 span，并从该位置开始裁剪展示；不触碰后台与持久化结构。
- 验收要点：近似词命中时正文出现蓝色高亮；精确词行为不变；正文确实不含任何候选词时仍明确提示「正文开头（未定位命中片段）」；裁剪后 span 仍按 UTF-16 code unit 定位且不跨 surrogate pair；不改索引结构。
- 代码参考：`apps/ps-gui-native/insights/Insights.cpp:807`、`apps/ps-gui-native/MainWindow.cpp:130`、`apps/ps-gui-native/insights/SearchMatchHighlight.h:506`。

### 实施记录（2026-11-13）

- 采用修复方向 2（呈现侧），不触碰后台协议与持久化结构，因此不需要重索引。
- `apps/ps-gui-native/insights/SearchMatchHighlight.h` 新增 `CropToFirstMatch`：在正文片段内按
  `MatchHighlightPlan` 定位首个命中 span，Exact（红）优先于 Similar（蓝），同类型取最早位置；
  无命中时返回原文。裁剪窗口受 `MaxPreviewCropUnits = 1200` 约束，保留
  `PreviewCropLeadUnits = 240` 的前导上下文；裁剪边界不切断 UTF-16 surrogate pair，
  并修剪边缘空白而不删除命中词本身。
- `apps/ps-gui-native/insights/Insights.cpp` 新增 `LocateDocumentPreviewMatch`：只处理
  `DocumentPreviewSource::BodyPrefix`（Segment 已由引擎证明位置，不裁剪），命中后把 notice
  改为「正文片段（命中词已标出，位置未验证）」，不谎称后台已验证位置。
- `apps/ps-gui-native/MainWindow.cpp` 在 `PresentDocumentPreview` 中读取查询词后，在窗口锁外
  执行裁剪扫描，避免匹配过程占用 `implementation->mutex`。
- 测试：`--logic-probe --case docpreview` 78/78 通过，`--case searchhighlight` 470/470 通过，
  `--case all` 6051/6051 通过（见 `_tmp/probe/all-ki05.txt`）。
- 影响面：仅 `BodyPrefix` 预览；列表行、路径、文件夹行高亮与精确词行为不变；不改索引结构。
- 已知限制：近似词匹配仍基于 GUI 侧同一 `MatchHighlightPlan`；PDF 文本层 bbox 与扫描件
  单字空格问题仍分别由 vNext 与 KI-2026-11-13-04 跟踪。

---

## KI-2026-11-14-01 — 高级选项缺少“只在空闲时索引”开关

- 严重性：P2（资源调度；用户无法主动让出 CPU）
- 发现时间：2026-11-14 02:20 CST
- 状态：**已修复（2026-11-15，含 GUI 开关、保存回读与状态行）**
- 现象（修复前）：设置页「高级」没有“只在空闲时索引”开关或等价配置；索引是否继续只受内置 90% 上限约束，用户无法选择更保守的“仅系统空闲时索引”。
- 证据：`rg -i "idle_only|只在空闲|空闲时索引" apps crates` 0 命中；`ADR/ADR-GOV-001-resource-governor-v1.md` 已定稿契约（开启：系统总 CPU < 30% 才索引；关闭：< 90% 持续索引、≥ 90% 自动暂停；探测间隔 300 s）；`apps/ps-gui-native/SettingsWindow.xaml` 高级页无对应控件。
- 根因：Resource Governor 契约先于 UI 与配置字段落地；当前只有全局 CPU 上限，没有“空闲门控”模式。
- 影响：用户在上网、会议、编译等场景无法让索引完全退让，只能依赖 90% 阈值，仍可能与前台争抢 CPU。
- 修复方向：新增 `idle_only` 布尔配置与高级页开关；复用 ResourceGovernor 的低频采样，探测周期不低于 300 s；状态行写明“等待系统空闲（CPU 42%）”等原因；不改索引结构。
- 验收要点：开启时 CPU ≥ 30% 不启动新批次、回落到 < 30% 后恢复；关闭时 30%–90% 持续、≥ 90% 暂停；采样间隔 ≥ 300 s 且无高频探测；切换开关不需要重启或重索引；状态文案与采样值一致。
- 代码参考：`ADR/ADR-GOV-001-resource-governor-v1.md`、`apps/ps-gui-native/SettingsWindow.xaml:553`（高级页起点）。

- 实施记录（2026-11-14）：
  - 配置：`IndexConfig` 新增 `idle_only: bool`（默认 `false`）与
    `idle_probe_interval_secs: u64`（默认 300，钳制到 `[300, 3600]`）；
    TOML `[index]` 往返测试覆盖 299/300/301/3600/3601。
  - 门控：`ps_exec::governor::{IDLE_ONLY_CPU_CEILING, idle_index_allowed, IdleProbe}`
    与 `ps-engine::ResourcePolicy`。开启时仅在缓存 CPU < 0.30 时放行
    census/pending/heavy；关闭时 < 0.90 放行；两种模式在 >= 0.90 都暂停。
    查询/IO 池从不被门控。
  - 探测：门控最多按 `idle_probe_interval_secs` 锁存一次采样；区间内复用缓存，
    不额外读取 OS；不可读样本不消耗区间。`SignalSampler` 的 2 s 窗口只服务
    模式滞回，不是空闲探测。
  - 可观测：`IndexStatus` 追加 `idle_only`、`idle_wait`、`cpu_busy_percent`
    （`Option<u8>`）、`idle_probe_interval_secs`；GUI 由 `idle_wait` +
    `cpu_busy_percent` 渲染“等待系统空闲（CPU xx%）”。
  - IPC：`Request::IndexControl { action: IndexAction::SetIdlePolicy { idle_only,
    idle_probe_interval_secs } }`（MSG 22）返回 Ack，引擎钳制后持久化并回显。
  - 持久化：状态平面 `policy/idle_only`、`policy/idle_probe_interval_secs`，
    重启后保留；不改搜索索引结构，无需重索引。
  - GUI（2026-11-15）：高级页 `AnalysisIdleOnlyToggle`；保存流程
    `SetAnalysisLanes(...)` → `SetIdlePolicy(idleOnly, 300)` → `GetIndexStatus()`
    回读校验（`stored.idleOnly == action.idleOnly`）；状态行仅在
    `connected && idleOnly` 时追加“空闲索引已启用 / 空闲索引等待（CPU xx%）/
    空闲索引等待系统空闲”。开关文案明确 CPU 口径为“不含本程序自身”，
    每 300 s 探测一次，暂停与恢复最多滞后一个周期。

## KI-2026-11-14-02 — 结果右键缺少“多文件操作”二级菜单

- 严重性：P1（用户明确要求的批量删除能力缺失）
- 发现时间：2026-11-14 02:20 CST
- 状态：**已修复（2026-11-15，见本节「实施记录」）**
- 现象：多选结果后右键，菜单只有「打开文件」「在文件管理器中显示」「系统右键菜单…」「在此处打开终端」；没有「多文件操作」二级菜单，也没有「删除其他重复」「删除全部（包括当前文件）」。
- 证据：`apps/ps-gui-native/MainWindow.cpp:10123 ShowSelectedContextMenu` 仅追加上述四项，`AppendMenuW` 无子菜单；`rg "多文件操作|删除其他重复|删除全部" apps crates` 0 命中。
- 根因：菜单能力集从未扩展批量删除命令；Shell 层也没有对应 command id。
- 影响：重复文件清理只能逐个手动处理；用户要求的“一次删除其他重复 / 删除全部”不可达。
- 修复方向：新增二级子菜单与两个 command id；删除前二次确认；动作严格按菜单语义（“删除其他重复”保留当前行，“删除全部”含当前行）；删除后刷新结果与折叠组；失败逐项报告，不静默吞错。
- 验收要点：多选 ≥ 2 时出现子菜单；单选时不出现；两个动作删除集合精确；删除失败的文件保留并提示；删除后索引与列表一致；不误删未选中文件。
- 代码参考：`apps/ps-gui-native/MainWindow.cpp:10123`、`apps/ps-gui-native/MainWindow.cpp:10059`。

- 实施记录（2026-11-15）：
  - 命令：`CommandDeleteOtherCopies = 1005`、`CommandDeleteAllCopies = 1006`；
    父行菜单追加二级子菜单「多文件操作」。子菜单创建失败时 `DestroyMenu`，
    不留下半成品菜单。
  - 目标捕获：`ShowSelectedContextMenu` 在 popup 前调用
    `CaptureDuplicateMenuState(anchor)`；菜单命令只使用捕获的 anchor/state，
    不读取 popup 期间的“当前选中”。
  - 语义：`PlanDuplicateAction` 是唯一删除目标权威；「删除其他重复」保留当前
    物理路径，「删除全部（包括当前文件）」包含当前行。`declaredTotal` 计入父行，
    路径按 `NormalizePathKey` 去重。
  - 安全：删除前二次确认（路径列表截断 4000 字符且不切断 surrogate）；
    未展开且未 saturated 时先请求展开并中文提示；组超过 64 或 census 不完整时
    拒绝批量，避免漏删；`QueueDuplicateDelete` 有界 4，后台逐项报告失败。
  - pending 等待（2026-11-15 补齐）：`insights/PendingBatchPolicy.h` 提供 5 s
    墙钟截止（钳制 `[0, 60000]`）与 pin 归属判定；`MainWindow` 用单次
    `DispatcherQueueTimer` 取消悬挂动作，超时只取消删除、不触碰文件。
    探针 `batchpending` 2,021/0，全量 `--case all` 44,398/0。未改索引/IPC/
    持久化，无需重索引。

## KI-2026-11-14-03 — 重复列表右键缺少“删除当前文件”

- 严重性：P1（无法只删除所指物理文件）
- 发现时间：2026-11-14 02:20 CST
- 状态：**已修复（2026-11-15，见本节「实施记录」）**
- 现象：在重复折叠组展开的某一物理文件行上右键，菜单仍是通用四项，没有「删除当前文件」；用户只能通过文件管理器手动定位删除。
- 证据：`rg "删除当前文件" apps crates` 0 命中；复制行右键复用 `ShowSelectedContextMenu`，未按物理文件身份生成删除项。
- 根因：复制行只被当作展示行，右键动作没有携带物理文件路径。
- 影响：清理重复文件效率低，且容易在文件管理器中删错副本。
- 修复方向：右键时读取该行的物理路径，追加「删除当前文件」；删除前确认并显示完整路径；仅删除该物理文件，不改变其他副本；删除后保持组展开（与 KI-2026-11-01-14 的 pin 行为一致）。
- 验收要点：只删除所点文件；其他副本仍可检索；组不自动合拢；路径显示完整；失败提示含路径与原因。
- 代码参考：`apps/ps-gui-native/MainWindow.cpp:10123`、`apps/ps-gui-native/MainWindow.cpp:5494`。

- 实施记录（2026-11-15）：
  - 命令：`CommandDeleteCurrent = 1007`；复制行右键追加「删除当前文件」，
    父行不出现该项。
  - 锚点：`PinCopyRowForMenu` 在 popup 前把 hover 展开固定为 pin，并按
    objectId + 物理路径把 Active Result 放回所点物理行；不自动合拢重复组。
  - 语义：只删除 `anchor.path` 指向的物理文件；其他副本与组展开状态保持不变；
    失败提示含路径与原因，逐项报告。
  - 复核记录（2026-11-16 19:46）：`PinCopyRowForMenu`（`apps/ps-gui-native/MainWindow.cpp:10472-10517`）先 `ShouldPinForContextMenu`，父行已折叠则拒绝；随后 `SetRowExpanded(parent, true, true)` 把 hover 展开升级为 pin，并按 objectId + 物理路径（先精确、后 normalize）把 Active Result 放回所点物理行；`SetRowExpanded`（`:6890-6923`）的 pin 展开只写 `pinnedObjectId`，折叠仅在 pin 匹配时清除。删除 worker（`:10937-10999`）对只读卷整批拒绝，Recycle 在 UI 线程外执行，成功后 `expansionCache.Clear()` 并在 generation 未变时重发搜索。
  - 探针：`--logic-probe --case duplicateactions` 35,296 断言 / 0 失败（`_tmp/probe/six-followups-20261116d/duplicateactions.txt`）。
  - 仍缺：真实鼠标一次人工验收（探针无法模拟指针命中物理行）。

## KI-2026-11-14-04 — “另有 X 个文件”点击不能展开全部重复

- 严重性：P2（可发现性；隐藏重复不可操作）
- 发现时间：2026-11-14 02:20 CST
- 状态：**已修复（2026-11-15，见本节「实施记录」；引擎组成员上限仍为 64）**
- 现象：折叠组下方「另有 X 个文件」行可点击，但点击只是把 hover 展开固定为 pin，并不会把隐藏的重复全部列出来；用户无法看到或操作折叠上限以外的副本。
- 证据：`apps/ps-gui-native/MainWindow.cpp:6783 PinOverflowGroup` 只设置 `pinnedObjectId` 并保持组展开；调用点 `:3692`、`:3770`；`apps/ps-gui-native/ipc/SearchClient.cpp:24 MaxInsightHits = 64` 限制单次返回条数。
- 根因：折叠组只为“预览展开”设计，没有“展开全部”状态；隐藏位置没有对应行模型。
- 影响：超过折叠上限的重复文件不可见、不可删除，与“点击后显示全部重复列表”的预期不符。
- 修复方向：为组增加 `expandedAll` 状态，点击后按分页拉取剩余重复（遵守 64 条上限的分页协议）；滚动区承载全部行；再次点击可收起；保持虚拟化与行数上限。
- 验收要点：点击后能看到全部重复（分页加载）；行数上限与分页状态可见；收起后恢复折叠；不做无界分配；不改索引结构。
- 代码参考：`apps/ps-gui-native/MainWindow.cpp:6783`、`apps/ps-gui-native/ipc/SearchClient.cpp:24`。

- 实施记录（2026-11-15）：
  - 展开：点击「另有 X 个文件」时 `SetRowExpanded(parent, true, true)`；若行携带
    `groupToken` 则 `RequestGroupExpansion(token, generation)`，通过
    `client.ExpandContentGroup(token, 64, error)` 拉取完整组并写入
    `DuplicateExpansionCache`，随后 `ApplyExpansionState / SyncRowSlots /
    UpdateResultGeometry(true)`。
  - 有界：`kMaxCachedGroups = 4`（newest wins）、`kMaxCachedGroupMembers = 64`；
    超出成员直接丢弃而不是扩容；缓存条目按 generation 失效。
  - 上限：引擎与 wire 仍只保证 64 个位置；超过 64 的组展示为 saturated，
    批量删除拒绝并提示逐项删除，不宣称“已加载全部”。
## KI-2026-11-14-05 — 文档预览没有取消请求，选择变化后旧预览仍占后端解析线程

- 严重性：P1（快速上下切换会串行排队，预览延迟叠加）
- 发现时间：2026-11-14 05:35 CST
- 状态：**已修复（2026-11-15，含 GUI 取消帧发送与 deadline timer）**
- 现象（修复前）：快速在多条文档结果间移动时，后端仍会把先前目标的 `DocumentPreview` 解析完；GUI 只靠 generation 丢弃回包，无法让后端停止工作，预览出现排队与长尾。
- 证据：`crates/ps-ipc/src/messages.rs:1103` 只有 `CancelSearch`（MSG 53 / 变体 56），没有 `CancelDocumentPreview`；`crates/ps-engine/src/lib.rs:10310 handle_with_request_id_emit` 仅对搜索类请求注册 `cancel_tokens`，`DocumentPreview` 走通用 `handle_with_cancel(other, None)`；`apps/ps-gui-native/MainWindow.cpp:7833 RequestDocumentPreview` 只做 generation 比较。
- 根因：预览通道没有请求级取消令牌；协议 minor 32 未定义取消帧。
- 影响：预览响应时间在连续切换时不可控；后台解析与用户当前意图脱节，浪费 CPU 与 I/O。
- 修复方向：新增 `CancelDocumentPreview { request_id }`（协议 minor 33，新增帧类型 106，追加变体避免索引位移）；引擎复用 `MAX_ACTIVE_SEARCHES=256` 的有界令牌表；GUI 记录在飞预览 request id，选择变化或 `ClearPreview` 时入队取消，并在 `DrainControlQueues` 与搜索取消同批发送；取消以终态 `PreviewStatus` 返回，不返回 IPC 错误。
- 验收要点：切换后旧请求 1 个控制帧内被取消；取消不破坏索引；并发预览数有上限；取消后仍能用同一 request id 语义正确回包；逻辑探针与 wire 夹具同步更新。

- 实施记录（2026-11-14）：
  - 协议：`PROTOCOL_MINOR = 33`；`MSG_CANCEL_DOCUMENT_PREVIEW = 106`；
    `Request::CancelDocumentPreview { request_id: u64 }` 追加在
    `ReanalyzeObject` 之后（postcard 索引 70，既有变体不位移），映射到
    `MSG_ACK`；`request_id == 0` 按既有 CancelSearch 规则返回 `InvalidId(0)`。
  - 引擎：独立预览取消注册表上限 64（与 256 搜索配额分离；这是对原
    “复用 256 表”方案的刻意偏离，避免预览突发挤压搜索）。达到上限时返回
    正常终态 `DocumentPreviewContent`，不 panic、不注册多余令牌。
  - 退出路径：成功、错误、取消、超时都会 `end_preview_token`，按 `Arc::ptr_eq`
    只移除本次令牌；陈旧 request id 的取消返回 Ack 且无副作用。
  - 终态：取消命中的预览仍通过正常回复帧返回 Tier 0 回退片段，不返回 IPC 错误。

## KI-2026-11-14-06 — 文档预览没有墙钟超时，超大/畸形文件可长时间占用解析

- 严重性：P1（预览可能长时间无响应）
- 发现时间：2026-11-14 05:35 CST
- 状态：**已修复（2026-11-14）**
- 现象（修复前）：`preview_reparse` 只受 `ContentLimits::default()`（25 MiB 上限）约束，没有耗时上限；损坏 PDF/超长 DOCX 解析期间无法让出，用户看不到“已超时/已取消”的终态。
- 证据：`crates/ps-engine/src/lib.rs:10076 preview_reparse` 调用 `content::extract(...)`（约 `:10158`），无 elapsed 检查；`MAX_PREVIEW_CHARS=8192`、`MAX_PREVIEW_SEGMENTS=3` 仅限制输出量。
- 根因：预览路径只按大小限流，没有时间预算。
- 影响：个别异常文件可让预览长时间 pending；与 KI-2026-11-14-05 叠加后更难恢复。
- 修复方向：为 Tier 1 重解析设置 2–3 s 软预算，在抽取前后与片段选择循环中检查截止时间与取消令牌；到期限返回“超时/已取消”终态并回退 Tier 0 片段；在 ZIP/PDF 条目循环中加协作式检查点；明确记录 OS 级单次解析不可中断的边界。
- 验收要点：超时在预算 ±20% 内返回终态；不产生 IPC 错误风暴；回退内容仍可见；重复选中不累积工作；有实测 cancel-to-stop 与超时延迟数据。

- 实施记录（2026-11-14）：
  - 预算：默认 2500 ms，钳制 `[1000, 5000]`；`Engine::set_preview_deadline_ms`
    返回生效值。
  - 检查点：抽取前、抽取后、重解析段落选择循环内及循环后；`preview_aborted`
    同时检查取消令牌与墙钟截止。
  - 终态：到期或取消返回 Tier 0 / 现有回退片段（含原有终态文案），不产生
    IPC 错误或框架错误；OS 级单次解析仍不可中断，这是已知粒度边界。
## KI-2026-11-14-07 — UNC 根目录 watcher 在网络中断后不重建

- 严重性：P2（数据不丢，但近实时性丢失且无可观测状态）
- 发现时间：2026-11-14 10:06 CST（来自 staging `data/logs/indexd.log` 与 `_tmp/monitor/2026-11-13/errors.csv`）
- 状态：**已修复（2026-11-18；根因见 2026-11-16 复核，实施见同节「2026-11-18 实施记录」）**
- 现象：03:58:27Z（= 11-14 03:58 CST）四个 UNC 根目录同时报
  `ERROR notify::windows: unknown error in ReadDirectoryChangesW for directory ...: 64`，
  之后日志再无 watcher 重建记录；`ps.exe index-status` 仍显示 `offline=no`、`census_settled=true`。
- 证据：`errors.csv` 2026-11-14 仅 4 条 ERROR，全部为同一秒、同一 `ReadDirectoryChangesW` 失败；目标根为
  `\\?\UNC\192.168.2.100\storage\OneDrive`、`...\Library\电影\Other\zhcn`、
  `...\Library\电影3\Paranormal Activity (2007)`、`...\dailyUse\data1\complete\music`。
- 根因：Windows 错误码 64 = `ERROR_NETNAME_DELETED`（网络名已不可用）。`notify` 在 SMB 断开时使 watcher 失效，
  但当前逻辑只记录错误，没有按根重建 watcher，也没有把该根标记为 `degraded`。
- 影响：NAS 短暂掉线后，新文件/改名/删除只能等 300 s 轮询 reconcile 才发现；用户看到的是"目录已就绪"，
  实际近实时监控已失效。索引完整性不受影响。
- 修复方向：watcher 失败后按根进入退避重建（上限与退避有界，例如 5 s→60 s，最多 N 次），重建期间该根
  状态显示为 `degraded`；连续失败转为纯轮询并上报 `watch_degraded_roots` 计数；网络恢复事件或下一次
  轮询成功时重置退避。不要把 64 静默吞掉。
- **根因定位（2026-11-16 补充证据，已核对源码）**：`notify 8.2.0` 的
  `src/windows.rs:357-367` 在 `ReadDirectoryChangesW` 返回未知错误时走 `_ =>` 分支，只做
  `log::error!("unknown error in ReadDirectoryChangesW for directory ...: {code}")` + `request.unwatch()`
  + `ReleaseSemaphore(...)` 后 `return`，**不会把 `Err` 交给用户事件回调**。
  因此 `crates/ps-fs/src/watcher.rs:342` 的 `start_notify` 收不到任何失败回调，
  现有“sink 返回 `Err` → reconcile/重建”的分支对该错误路径是**死代码**；
  `notify` 内部同时不再 `start_read`，该根从此既无事件也无重试。这解释了日志中只有同一秒的 4 条 ERROR、
  之后没有任何重建尝试，而 `ps.exe index-status` 仍显示 `offline=no`、`census_settled=true`。
- **修复约束（由上述根因决定）**：不能依赖 `notify` 的 `Result`。必须在 `ps-fs` 侧做有界健康探测，
  例如按根记录“最近一次收到事件/成功读取的时间戳”，超过阈值即重新 `watch()` 该根，退避 5 s→60 s 且最多 N 次；
  或由 engine 在 reconcile 中对比“watcher 事件计数未推进，但目录扫描发现变化”来触发重建。
  两条路径都必须保证：不形成忙循环、重建不重复入队、失败状态可在状态行观测为 `degraded`。
- 验收要点：断开 SMB 后状态行可见 degraded；恢复网络后 watcher 重建且 `watch_degraded_roots` 归零；
  重建退避有上限，不形成忙循环；watcher 重建不触发重复入队。
- **2026-11-16 19:32 CST 复核（按行首 level 正确分级）**：staging `indexd.log` 全量 1802 条记录中 `ERROR` 仅 12 条，全部是本条同一错误（4 个 UNC 根 × 3 天，日志时间 UTC 19:58:27 / 19:58:30 / 19:58:32，即 CST 11-14、11-15、11-16 的 03:58，呈每日固定时点断连特征）；18:51 启动后的本次运行窗口 **0 条 ERROR**。`WARN` 1265 条全部来自 `lopdf::object` 字体编码回退（`InvalidEncodingDifferenceGlyph` 与 `DictKey("ToUnicode")`），属 PDF 解析良性降级，不影响索引。结论：除本条已记录的 UNC watcher 缺陷外，日志中没有未归类的真实索引错误。分类脚本与原始输出：`_tmp/staging-logs/logscan-20261116/`。

- **2026-11-18 实施记录（已修复；未改动索引结构）**：既然 `notify 8.2.0` 在 Windows 未知错误路径不会回调 `Err`（见 2026-11-16 复核），改为在 `ps-fs` 侧主动探测根可达性，不再依赖 watcher 事件流：
  - `crates/ps-fs/src/watcher.rs`：`ChangeSource` 新增 `probe_root: PathBuf` 与 `probe_in_flight: Arc<AtomicBool>`；`spawn_reachability_probe()` 用 `swap(true)` 作单飞门闸，后台线程执行 `std::fs::metadata(&probe_root)`，失败时 `watch_lost.store(true)`；线程结束（含 spawn 失败）复位门闸并返回本次是否真正派发，因此不会产生忙循环。
  - `is_fatal_watch_error()` 保留：Portable 覆盖 `NotFound` / `NotConnected` / `ConnectionAborted` / `ConnectionReset` / `BrokenPipe`，Windows 覆盖 raw 21/53/55/59/64/1167/1231；sink 分支只作补充信号，真实信号是探测。
  - `crates/ps-engine/src/lib.rs`：`probe_live_watchers()` 只在锁内挑选 `attach == Watching` 且持有 watcher 的根并派发探测（`stat` 不在锁内执行），返回派发数；`expire_dead_watchers()` 把 `watch_lost` 的根置为 `Degraded` 并 `attach_attempts+1`，`stop()` 与 pump `join()` 均在释放 registry 锁之后执行。
  - `crates/ps-engine/src/service.rs`：`registry_step` 先调用 `expire_dead_watchers()`，随后对 `Degraded` 根按既有有界退避执行 `retry_root_attach()` + `register_root()`，即重建 watcher 并重新扫描；`WATCH_PROBE_INTERVAL_MS = 60_000`，`probe_due()` 用 `saturating_add` 处理 `u64::MAX`；探测在 `registry_step` 之后执行，使本 tick 刚 attach 的根立即被验证。
  - 测试：`windows_share_errors_are_fatal_by_raw_code`、`reachability_probe_keeps_a_live_root_watching`、`reachability_probe_marks_a_vanished_root_lost`、`probe_slot_admits_one_probe_at_a_time`、`probe_dispatches_again_after_the_previous_one_finishes`、`probe_due_fires_once_per_interval`、`probe_live_watchers_spares_a_healthy_root`；`cargo test -p ps-engine --lib` = 1136 passed，`cargo test -p ps-fs --lib watcher` 全通过。
  - 残余边界：探测只能证明根路径当前可访问，不能证明 `ReadDirectoryChangesW` 句柄本身仍有效；若 SMB 断开后 `metadata` 仍由本机缓存成功返回，会继续退化到 300 s 轮询。彻底收敛需增加“事件计数长期不推进 + 目录扫描发现变化”的对比触发，作为后续加固项，不阻塞本条结案。
## KI-2026-11-14-08 — 视频预览只有首帧封面与场景字幕，没有应用内播放/分段预览

- 严重性：P3（能力缺口，不产生误导性结论）
- 发现时间：2026-11-14 11:16 CST
- 状态：**已记录（未修改，延后）**
- 现象：视频结果在预览栏显示 ingest plane 缓存的视频首帧位图，页脚标注“视频首帧”，并按 `hit.scenes` 渲染场景字幕与“命中位置 mm:ss”；行本身可交给外部播放器打开。应用内没有播放、逐段抽帧缩略图、时间轴拖动。
- 证据：`apps/ps-gui-native/insights/Insights.cpp:713-716`（`cachedPreviewExists` 时设 `imagePath` 并标注“视频首帧”）；`apps/ps-gui-native/insights/Insights.cpp:722-736`（场景字幕渲染）；`apps/ps-gui-native/MainWindow.cpp:7662-7666`（不在 GUI 进程内解码视频源）；`git grep "VideoPreview|VideoThumb"` 在 apps/crates 下 0 命中。
- 根因：视频预览按“首帧封面 + ASR/场景字幕”设计，未引入解码器实例与时间轴组件。
- 影响：用户无法在结果预览内快速确认视频内容，只能打开外部播放器；不影响索引、检索与去重。
- 修复方向：可选引入基于 Media Foundation 的受限解码（按需、单实例、墙钟上限、低优先级），或先做 3–5 个时间点抽帧缩略图并缓存到 preview 目录；GUI 进程不得长期持有解码器。
- 验收要点：抽帧/播放不阻塞搜索输入；单次预览有墙钟上限并可取消；关闭预览立即释放解码资源；不改索引结构与持久化格式，无需重索引。
- 关联：本项是对 §26.5“视频预览未实现”表述的收窄更正，见 `documents/UAT/2026-11-13/UAT_Staging_Runtime_Monitor_2026-11-13.md` §28.4。

## KI-2026-11-16-01 — CLI `doc-preview` 无法按路径解析折叠重复组中的非代表副本

- 严重性：P3（只影响诊断 CLI；GUI 用自己那一行的 `object_id`/`path`，不受影响）
- 发现时间：2026-11-16 03:41 CST
- 状态：**已修复（2026-11-16，wire v34）**，见本节末「落地记录」
- 现象：对 `CMMI-DEV-v1.3-Simplified-Chinese.pdf`（`duplicates=5`）执行
  `ps.exe <config> doc-preview "Z:\OneDrive\Backup\tysx\Project\CMMI3\CMMI_SVN\CMM\CMMI3\组织级财富库\培训经验库\CMMI-DEV-v1.3-Simplified-Chinese.pdf" --locator page:1`，
  返回 `error: no indexed row matches ...`，尽管该路径正是 `ps.exe search CMMI` 打印的展示路径。
- 证据：
  - `ps.exe search "CMMI"` 把该行展示为 `培训经验库\...`；
  - `ps.exe search "CMMI-DEV v1.3 Simplified Chinese"` 把同一行展示为 `workspace\SVN_NEW\CMM\参考目录\...`；
  - 折叠组的代表路径随查询/排序变化。
- 根因：`apps/ps-cli/src/main.rs:find_preview_hit` 只比较 `SearchHit.path`，不检查 `SearchHit.duplicate_sample`
  （`crates/ps-ipc/src/messages.rs:586-619`、`:460-464`）。`doc-preview` 的查找查询返回的折叠行代表路径与调用者给的副本路径不同，
  因此所有候选都被 `find_preview_hit` 拒绝。
- 影响：CLI 诊断探针无法对非代表副本取预览；GUI 从结果行直接携带 `object_id`、展示路径、`indexed_size`、`indexed_mtime_ms`，
  不经过这段路径反查，未观察到同类失败。检索、索引、去重均不受影响。
- 修复方向：`find_preview_hit` 在精确/大小写折叠比较失败后，继续匹配 `duplicate_sample[].path`；命中后仍以该 `SearchHit`
  的 `object_id`/`indexed_size`/`indexed_mtime_ms` 构造 `DocumentPreview`，请求里的 `path` 使用调用者指定副本，保证打开的是所点文件。
  增加折叠重复组单测：代表路径、`duplicate_sample` 中副本、两者都不在 top-K 三种情形。
- 验收要点：`doc-preview` 能预览任意已折叠副本且返回同一 `object_id`；不扩大查找 top-K 上限；不影响代表路径的既有结果。

### 实际根因与落地（2026-11-16）

原“复用代表 hit 的 `object_id`”方向不成立：每个副本是独立物理对象，各有自己的
`object_id`，引擎 `preview_reparse`（`crates/ps-engine/src/lib.rs:10609`）会重新按
`path` 推导对象并与之比对，复用代表 id 必得 `Stale`。另外
`SEARCH_HIT_DUPLICATE_SAMPLE_MAX = 3`，一页只带 3 个样本，第 4 个及以后的副本
根本不在页面上。

已落地（`apps/ps-cli/src/main.rs`）：

- 解析顺序：精确代表路径 → 精确 `duplicate_sample`（要求 `object_id != 0`）→
  大小写折叠代表路径 → 折叠 `duplicate_sample`；样本与副本一律使用**该副本自己的**
  `object_id` 和 `path`。
- 词法查询穷尽后，优先用 `hit.group_token` 发 `Request::ContentGroup`
  （`group_lookup_tokens`，上限 `MAX_PREVIEW_GROUP_LOOKUPS = 8`，同行名优先），
  在返回的完整组内按路径取该副本自己的 `object_id`（`find_group_copy`）。
- token 缺失时退回 `Request::Duplicates`（`duplicate_lookup_candidates`，同上限）。
  引擎的 `duplicates` 优先走 group plane，`root_id=0` 只在旧行回退到同根扫描时才
  可能返回 `EmptyPath`，该错误现在作为诊断细节记录而不是直接中断。
- `indexed_size` 取自组内行或代表 `hit`（确认孪生字节相同），`indexed_mtime_ms`
  不钉住（副本 mtime 各自不同）。

验证（staging 活体，generation 45293，未重索引）：

`group cb369a9d88f52d84f9175801e5c8f4df643fe39ea286e9278bf5bccf4633ea94` 的 6 个
物理副本逐一 `doc-preview --locator page:1 --rounds 1 --warmup 0` 全部
`status=Ok source=Reparse segments=3`，p50 431.100–529.066 ms，各自返回自己的
`object_id`。代表路径 `page:3` 三次采样 p50 272.697 / p95 323.252 ms，未回归。
不存在的路径仍返回 `no indexed row matches`（`expanded` 计数受 8 封顶）。

## KI-2026-11-16-02 — 超过 25 MiB 的容器文档正文索引为空，预览只回 NoText，且无“在原程序打开”降级提示

- 严重性：P2（检索可用性缺陷 + 用户可见状态不足；不产生巨量 I/O，不崩溃）
- 发现时间：2026-11-16 05:56 CST（文档预览 §7 验收补测，见 `documents/UAT/2026-11-16/UAT_DocPreview_E2E_2026-11-16.md` §11.4）
- 状态：**已修复（2026-11-16，wire v34）**，见本节末「落地记录」
- 现象：两个已索引的超大 PDF 在搜索结果中有行、可发预览请求，但 `doc-preview` 返回
  `status=NoText`、`segments=0`；GUI 预览只显示“无文本”，既没有说明原因，也没有
  “用原程序打开”的降级入口。用户看到的是“文件在、却没有任何内容可查可看”。
- 证据（staging 活体，generation 45293，PID 122520 / 16756 / 107468，未重索引）：
  - `Z:\OneDrive\文档\书籍\C++ Primer Plus（第6版）_中文版_带书签_超清.pdf`：
    264,784,397 B，object `#eac31782fd3daa3f`，`page:1` → `NoText`，p50 3.150 ms，
    `personal-indexd` 读增量 41,288 B。
  - `Z:\OneDrive\文档\书籍\《自己动手实现Lua：虚拟机、编译器和标准库》_张秀宏_2018-9-27.pdf`：
    219,263,766 B，object `#725a945374b3d76f`，`page:1` → `NoText`，p50 7.144 ms，
    读增量 61,895 B。
  - 两次预览的读增量只有索引库几十 KB：预览在 `seg_count == 0` 处直接返回，
    **没有打开源文件**，因此不会产生巨量 I/O，也不会长时间占用解析线程。
  - 根因实测：取 Lua 书前 25 MiB + 1 B，`pypdf 6.10.2` 报
    `PdfReadError: Cannot find Root object in pdf`；完整文件解析成功（424 页，首页有文本层）。
    脚本 `_tmp/scripts/pdf_probe.py`（未提交）。
  - 规模：`Z:\OneDrive\文档` 下 1,621 个 PDF 中有 100 个 > 25 MiB（6.2 %）走这条路径；
    `Z:\OneDrive` 根另有书籍类 PDF，按根统计实际占比更高。
  - `ps.exe index-status` 累计 `parse_failures = 319`，该计数不区分文件，不能单独作为本项规模证据。
- 根因：
  1. `crates/ps-engine/src/content.rs:42` `DEFAULT_MAX_FILE_BYTES = 25 MiB`；`:141` 以
     `take(max_file_bytes + 1)` 只读前缀；`:146-148` 超限时截断字节，只置
     `Extracted.truncated = true`（`:120`、`:219`），随后仍按截断字节解析。
  2. `crates/ps-engine/src/pdf.rs:74-82` 用 `LoadOptions { strict: true, .. }` 解析；
     PDF 的根对象/xref 在文件尾部，前缀截断后**必然** `PdfError::Parse`（`:82`）。
  3. `crates/ps-engine/src/indexer.rs:3928-3947`：抽取失败时累加 `extract_errors`、
     写 `ParseFailRecord` 退避行，内容 lane 不产生任何 segment，落成 `seg_count = 0` 的
     metadata-only 内容行。
  4. `crates/ps-engine/src/lib.rs:10230-10232`：`record.seg_count == 0` 直接
     `PreviewStatus::NoText`，不打开源文件，也不携带“为什么没有文本”的信息。
  5. 截断标志 `truncated` 没有被任何用户可见路径使用：`seg_count == 0` 与“文件本来
     就没有文本层”在协议层不可区分。
- 影响：
  - 内容检索（正文关键词、页定位）对这类文件不可达；文件名/路径/元数据检索仍可用。
  - 预览无降级提示，用户无法判断是“加密/无文本”还是“超过解析上限”。
  - 同一机制按代码推断适用于其他容器类格式（DOCX/XLSX/PPTX/EPUB 的 ZIP 中央目录在尾部，
    截断后解析失败；扫描件 OCR lane `indexer.rs:4441-4455` 使用同一前缀读取）。
    该推断**未在本轮实测**，仅作风险评估。
  - 不涉及越界读取：单次读取上限仍是 25 MiB + 1 B（见 UAT §11.3 审计结论）。
- 修复方向（可分两步，均需保留 hard bound）：
  1. 预览侧降级（低风险，先做）：`NoText` 且 `indexed_size > max_file_bytes` 时返回
     可区分的终态（复用/扩展现有回退字段或 `PreviewStatus` 的语义化文案），GUI 展示
     “文件超过正文索引上限，未建立正文索引”并提供“用原程序打开”动作，与现有
     `Fallback` 路径一致。
  2. 索引侧容错（需评估）：对 PDF 采用“前缀 + 尾部预算”的双段读取（尾部 xref /
     增量对象），对 ZIP 家族先读中央目录再按需读条目；两段合计仍受
     `ContentLimits` 字节上限与墙钟预算约束，禁止无界提高 `max_file_bytes`。
  3. 若选择按格式提高上限，必须同时纳入 `extract_budget_bytes`（`indexer.rs:64`）与
     预览墙钟预算（2500 ms，钳制 `[1000, 5000]`）核算。
- 验收要点：
  - 两个实测样本预览返回明确降级终态，不再是不可解释的空白 `NoText`；GUI 有可点击的
    原程序打开动作。
  - 若实施尾部读取：`page:1` / `page:17` / `page:80` 片段与 `pdfplumber 0.11.9` 真值一致；
    单次预览读取量有实测且不超过约定预算；读放大与 CPU 有读数。
  - 单测覆盖：文件大小 = 上限 - 1 / = 上限 / = 上限 + 1；截断 PDF 返回 `Parse`；
    `seg_count == 0` 时的降级分支；GUI 提示分支。
  - 不改变索引结构时无需重索引；若改 segment 存储格式或 parser 语义，必须提升
    `PARSER_VERSION`/generation 并取得用户批准后重索引。
- 代码参考：
  - `crates/ps-engine/src/content.rs:42`、`:120`、`:141`、`:146-148`、`:219`
  - `crates/ps-engine/src/pdf.rs:74-82`
  - `crates/ps-engine/src/indexer.rs:3928-3947`、`:4441-4455`
  - `crates/ps-engine/src/lib.rs:10230-10232`、`:10690`

- 落地记录（2026-11-16）：
  - 方案选择：本轮只做「预览侧降级」（上面修复方向第 1 条），索引侧双段读取仍列为后续项，
    未改动 `content.rs` 的 25 MiB hard bound，也未改索引结构。
  - IPC：`crates/ps-ipc/src/messages.rs` 在 `PreviewStatus` 尾部追加
    `ExtractSkipped`（ordinal 5）；`crates/ps-ipc/src/codec.rs` 把 `PROTOCOL_MINOR`
    33 → 34，golden 帧向量同步再生（`tests/fixtures/wire/{constants,requests}.txt`）。
    追加在尾部是为了让旧解码不会把既有终态映射错位。
  - daemon：`crates/ps-engine/src/lib.rs` 的 `document_preview_controlled` 在
    `record.seg_count == 0` 分支改为读取持久化的 `state::parse_fail_get(owner_root, object_id)`
    （§59 `ParseFailRecord`）：存在解析失败行 → `PreviewStatus::ExtractSkipped`；
    读取错误按预览错误上抛，不再静默回答 `NoText`。`NoText` 的文档注释同步收窄为
    “解析器确实运行过、但没有文本”。
  - GUI：`apps/ps-gui-native/ipc/SearchClient.{h,cpp}` 增加
    `DocumentPreviewStatus::ExtractSkipped`，解码上界放宽到 5；
    `insights/Insights.cpp` 的 `FormatDocumentPreview` 与 `BuildDocumentPreviewView` 统一输出
    “该文件因索引限制或解析失败未能提取正文；可用原程序打开。”，与既有 `Fallback` 的
    原程序打开动作衔接。
  - 测试：`ps-engine` 新增单测
    `document_preview_reports_extract_skipped_when_the_index_recorded_a_parse_failure`
    （`forge_doc_row` + `parse_fail_put(ParseErrorClass::Config)`）；
    `apps/ps-gui-native/tests/LogicProbe.cpp` 的 `docpreview` 用例新增 4 条断言
    （formatter 文案 1 条；view 文案与“无正文”各 1 条，合计 81 → 85）。
  - 验证口径：staging 活体需 rebuild 后才能看到新终态；重编译时保留现有索引，两个样本应返回
    `status=ExtractSkipped`，且 `ps.exe doc-preview` 的索引库读增量仍保持在几十 KB 级别
    （仍不打开源文件，不产生巨量 I/O）。
  - 数据兼容：仅 wire minor + 预览终态语义变化，**无需重索引**。
  - 遗留风险：`doc-preview` 失败文本曾出现
    `4 duplicate group(s) expanded, last rejected: invalid request: EmptyPath`，
    已定位到根因并按 KI-2026-11-16-05 修复（Request::Duplicates 的 object-only 形式曾被 IPC 校验拒绝）。

## KI-2026-11-16-03 — DocumentPreview 请求帧不含 `index_generation`（设计确认）

- 严重性：P3
- 发现时间：2026-11-16（UAT §5 预览正确性保护审计）
- 状态：设计确认（2026-11-16）；不修改 IPC wire

**现象**：`Request::DocumentPreview` 的 IPC 帧只有 `root_id / object_id / path / expected_size / expected_mtime_ms / segment_id / locator / mode / max_chars`，没有 `index_generation`。引擎并非“只能靠 GUI 丢弃”：它按请求处理时刻的活索引行逐级核验身份，任一不符返回 `Stale` 或降级到 Tier 0 / 索引正文前缀。

**证据（为什么这是设计选择）**：
- `crates/ps-ipc/src/messages.rs:1221-1240`：字段列表确无 `index_generation`。
- `crates/ps-ipc/src/messages.rs:687-696`：`object_generation` / `content_generation` 只出现在 `Response::IndexStatus`，是状态播报字段，不是预览身份字段。
- 引擎逐级核验：
  - `(root_id, object_id)` 命中活索引行：`crates/ps-engine/src/lib.rs:10212`，未命中返回 `NotIndexed`。
  - size：`:10215`；mtime（在 u64 域比较，负数/越界永不匹配）：`:10219-10220`；`content_ver` / `parser_ver`：`:10225-10226`；任一不符返回 `Stale`（`:10227-10228`）。
  - path→object 身份：`path_object_id(file_path) != object_id` 返回 `Stale`（`:10609-10610`；identity 定义见 `:1525`）。
  - 词法根包含：`:10651`；解析 junction / symlink 后的真实根包含：`:10666`。
  - 重解析前重新 stat（`is_file` + `len` + `mtime`）：`:10676-10680`。
- GUI 侧另有代次保护：请求发出前 `apps/ps-gui-native/MainWindow.cpp:8178-8180` 校验 `previewGeneration`；应答落地时 `:8375-8381` 再次核对代次、objectId 与 path；`:8383-8386` 丢弃被新请求取代的 body。

**影响**：引擎在每次预览处理时都按“当前活索引行”核验真实文件身份与内容版本，因此答案不会属于另一个文件，也不会使用旧 parser 产出的正文。唯一不能从引擎侧回答的问题是“这个答案属于哪一代索引快照”，而预览语义本来就是“以当前索引为准”，GUI 代次检查负责避免旧应答覆盖新界面。

**为什么不把 generation 塞进请求帧**：连续索引时 generation 单调推进，几乎每个在途请求都会立刻变成“旧代次”，导致大量假 `Stale`，预览在索引期间持续失败；要正确处理还必须定义“可接受代次窗口”与滚动升级兼容，收益远小于现有逐级 identity 校验。当前方案把“文件是否仍是同一份、是否仍由同一 parser 版本产出”作为真正的正确性条件，比“快照代次相等”更贴近预览语义。

**残留风险**：若未来出现“预览必须严格对应某一代索引快照”的审计或回放场景，应另设显式快照令牌，而不是复用 `index_generation`。

**验收要点**：现有单测覆盖 size / mtime / parser / identity / 根包含 / 重解析前 stat 的拒绝路径；真实并发刷新与后台重启场景仍需 GUI 侧人工回归。

## KI-2026-11-16-04 — 文档预览解析并发闸门（已实现，先前审计遗漏）

- 严重性：P3
- 发现时间：2026-11-16（UAT §5 审计）
- 状态：已实现（提交 60e1bb3）；本条为审计遗漏修正
- 结论：引擎侧已有“最多 1 个 Tier-1 预览重解析”的闸门；此前“无闸门”的结论不成立。

**实现**：
- `crates/ps-engine/src/lib.rs:1822`：`MAX_CONCURRENT_PREVIEW_PARSES: usize = 1`。
- `:1798`：`preview_parse_slots: AtomicUsize`；`:1826-1831`：RAII `PreviewParseSlot`，Drop 归还槽位（命中、Stale、降级、错误、unwind 都会归还）。
- 初始化：`:3733`、`:4113`。
- `try_begin_preview_parse()`：`:11155-11162`，CAS 取槽；槽位忙返回 `None`。
- 调用点：`:10253`；`None` 时立即返回 `preview_terminal_content`（Tier 0 / 索引正文前缀），不排队、不阻塞连接线程。
- 单测：`:25912-25929`（互斥与 Drop 归还）、`:25932-25990`（争用时降级到 `BodyPrefix`、不打开文件、槽位释放后恢复 `Reparse`）。

**残留风险**：`content::extract` 是同步解析（`crates/ps-engine/src/lib.rs:10690`），在途解析不能被 deadline / cancel 中途打断；取消只在解析返回后检查（`:10687`、`:10696`）。单槽位把“并发解析风暴”降为“最多一个在途解析”，但单个超大文档仍可能占住该槽位直到解析结束。

**验收要点**：并发预览时第二个请求降级而不排队；槽位在任何退出路径都归还；`MAX_ACTIVE_PREVIEWS = 64` 语义不变（`:1815`）。

## KI-2026-11-16-05 — `Duplicates` 的 object-only 形式被 IPC 校验一律拒绝（doc-preview 复制组回退永久失败）

- 严重性：P2（预览回退路径对任何“只拿到 object_id 的调用者”永久失败；不影响主索引与搜索）
- 发现时间：2026-11-16（KI-2026-11-16-02 落地复验时，`doc-preview` 失败文本 `4 duplicate group(s) expanded, last rejected: invalid request: EmptyPath`）
- 状态：**已修复（2026-11-16）**；不改 IPC wire，复用既有 `root_id = 0` 语义

**现象**：`ps.exe doc-preview <PATH>` 在词法查询（exact / prefix / hash 等）全部失败后，会用命中的候选 `object_id` 发 `Request::Duplicates { root_id: 0, object_id, top_k }` 做“自有副本”回退。该请求被 daemon 校验层拒绝为 `invalid request: EmptyPath`，回退因此永远无效，最终报 `no indexed row matches`——文件确实在索引里，但预览解析不到它。

**根因**：
1. `crates/ps-ipc/src/messages.rs`（修复前 `:2016-2028`）：`Duplicates | SimilarTo | PhotoSimilar | PhotoDupes | VideoSimilar` 被同一 match 分支覆盖，`root_id == 0` 一律 `Err(EmptyPath)`。
2. `SearchHit`（`messages.rs:586-619`）不携带 `root_id`，搜索 wire 也没有根字段；CLI 从命中行只能拿到 `object_id`，因此只能发 `root_id = 0`。
3. 引擎 `fn duplicates`（`crates/ps-engine/src/lib.rs:8955`）在 dup plane 命中 `view.pointer(object_id)` 时本就不用 `root_id`；只有落到 identity 回退（`identity::duplicates_of`）才需要真实根。即校验层比实现更难用。

**方案对比**：
| 方案 | 做法 | 评价 |
| --- | --- | --- |
| A. CLI 侧先 `ListRoots` 再按路径前缀匹配 | 每次回退多一次 IPC + 一次前缀匹配 | 需处理 UNC / 长路径 / 大小写 / 并列根的歧义，且把根解析权威留在客户端 |
| B. 给 `SearchHit` 加 `root_id` | 改 wire | 扩大协议面；`ObjectId` 已由物理路径派生，天然唯一，收益不足 |
| C. **daemon 侧按对象反查活根（选定）** | 校验放行 `Duplicates` 的 object-only 形式；引擎按注册根顺序逐根查 identity | 与 PR-2 预览 `preview_state_row(root_id == 0)` 同构；非拥有根只做一次 key 查询，代价 O(根数) |

**收口实现**：
- `crates/ps-ipc/src/messages.rs`：`Duplicates` 单独成一支——`object_id == 0` → `InvalidId(0)`；`top_k` 仍按 `0` / `> MAX_TOP_K` 拒绝；其余四族保持 `EmptyPath`。
- `crates/ps-engine/src/lib.rs`：`duplicates()` 的 identity 回退改为 `root_id == 0 → self.live_root_ids()` 逐根调用 `identity::duplicates_of`，取第一个非空结果；所有根都为空则返回空列表（并发删除不是协议违规）。helper `preview_root_ids` 更名 `live_root_ids`（预览状态行与复制组共用），doc 注释同步。
- `apps/ps-cli/src/main.rs`：`Command::Duplicates` 的文档与预览回退点补注“`root_id: 0` 为 object-only 形式，daemon 反查活根”。

**测试**：
- `ps-ipc`：新增 `duplicates_validates_object_only_form_and_bounds_top_k`（wire id / roundtrip；`root_id=0, object>0` 通过；`object=0` → `InvalidId(0)`；`top_k` = 1 与 `MAX_TOP_K` 通过，0 与 `MAX_TOP_K+1` → `TopKTooLarge`；`SimilarTo` / `PhotoSimilar` 的 `root_id=0` 仍 `EmptyPath`）。`cargo test -p ps-ipc` → 109 + 4 passed。
- `ps-engine`：新增 `duplicate_endpoint_resolves_owning_root_from_object_only_form`（注册根 + 三条同内容 identity 行 → `duplicates(0, 30, 10)` 返回 `[31, 32]`；`top_k=1` 返回 1 条；未知 object 返回空而非错误；零根 registry 返回空）。identity 行构造收敛为 `put_identity_rows` helper，旧 fallback 用例改用同一路径。
- 回归：`cargo test -p ps-engine --lib duplicate_endpoint` → 3 passed；`--lib document_preview` → 49 passed；`cargo test -p ps-cli` → 全通过；`cargo fmt --all -- --check` 与 `cargo clippy -p ps-ipc -p ps-engine -p ps-cli --all-targets --all-features -- -D warnings` 通过。

**数据兼容**：不改 wire、不改索引结构，**无需重索引**。

**残留风险**：`root_id == 0` 时按根数量线性尝试；根数受配置上限约束（当前实例 6 个），非拥有根只做一次 identity key 查询，不扫描。若未来根数量级增长，应建立 “object → root” 直接映射。

**验收要点**：staging 重新编译后，对 KI-2026-11-16-02 的两个超大 PDF 以及 `cb369a9d88f52d84…` 组的副本执行 `doc-preview`，失败文本里不应再出现 `last rejected: invalid request: EmptyPath`；`content_group` 命中同一副本时仍返回 `status=Ok source=Reparse`。

---

## KI-2026-11-16-06 — 空闲时 `personal-indexd` 持续读盘（约 1.1 MB/s）与约 1.3% 单核 CPU

- 严重性：P3（不影响正确性；影响空闲功耗与磁盘/网络盘唤醒）
- 发现时间：2026-11-16 14:21–14:24 CST（staging 空闲采样）
- 状态：**已修复并验收（2026-11-16）**

**现象**（126 秒、11 个采样点，`_tmp/staging-logs/six-followups-confirm/monitor.csv`）：

- `personal-indexd` CPU 时间 28.05 s → 29.61 s（+1.56 s / 124 s，约 1.3% 单核）；
- `ReadTransferCount` 452.5 MB → 466.4 MB（+13.9 MB / 124 s，约 1.1 MB/s）；
- Working Set 367.5 MB 平稳、线程数 48 不变、进程未重启；
- 同期 `pending=0`、`heavy=0`、`census_settled=true`，6 个根全部 `↻no`。

**初步判断**：不是索引/重扫描（无 pending/heavy，census 已收敛），更像是
`journal-fallback-native` watcher（USN journal 读取）或普查后的维护循环在持续读盘。
`indexd.log` 在此期间无新增行（文件 677 KB，最后写入本地时间 14:08:51），
因此不是文档解析失败重试。

**影响**：

- 后台常驻约 1.3% 单核、读约 1.1 MB/s，可能阻止磁盘/网络盘休眠；
- 对 8～16 GB 普通机器属于可接受但不应长期存在的"静默活动"。

**后续**：

1. 增加低开销探针（按采样间隔读 `ReadTransferCount` 增量），判断读放大是否来自
   journal watcher 的固定节拍；
2. 若确认为 journal watcher：评估按根目录的轮询间隔与批量读取上限，或仅在文件事件后触发；
3. 验收目标：完全空闲 5 分钟，`personal-indexd` 平均 CPU < 0.5% 单核、读 < 0.2 MB/s。

**并存问题（均非本轮新增）**：同一采样中 `indexd.log ERROR notify` 4 条（4 个 UNC 根
`ReadDirectoryChangesW ... 64`，对应 KI-2026-11-14-07）；`WARN lopdf` 570 条来自日志尾部既有行
（`parse_failures=319`），采样期间无新增。

**2026-11-16 14:47–14:50 复测**（151.7 s、14 点，_tmp/staging-logs/previewperf-post-20261116/monitor.csv）：
CPU 时间 +2.31 s（约 1.5% 单核），读 +16.67 MB（约 111 KB/s），线程 48、句柄 630、重启 0。
读速率较上一窗口下降约十倍，但 CPU 份额反而略升，说明读盘与 CPU 并非同一来源；
pending=0 / heavy=0 / census_settled=true 不变。空闲 5 分钟目标（CPU < 0.5%、读 < 0.2 MB/s）
仍未达成，本项继续挂账。

**2026-11-16 15:08–15:09 复测**（47.2 s、8 点，`_tmp/staging-logs/verify6-20261116/monitor.csv`）：
CPU 时间 +0.41 s（约 0.9% 单核），读 +4.85 MB（约 100 KB/s），WS 峰值 371.08 MB、Private 峰值 348.25 MB、
线程 48、句柄 630、重启 0。`pending=0 / heavy=0 / heavy_in_flight=0`、`census_settled=true`、
`object_docs=141161`、`content_docs=1293363`。CPU 份额较 14:47 窗口回落，读速率维持约 100 KB/s；
5 分钟验收目标仍未达成，本项继续挂账。

**实施记录（2026-11-16 18:11 CST，提交 3333d80）**：

根因定位为 200 ms 常驻维护循环中的两处重复持久化读：

1. registry_step 每个 tick 都调用 list_roots()（打开并扫描 business.db），只为取得根清单；
2. heavy backlog 检查每个 tick 都扫描 heavy 状态表，即使队列已空、无 in-flight。

修复（crates/ps-engine/src/lib.rs、crates/ps-engine/src/service.rs）：

- 新增 RootRegistryCache + ROOT_REGISTRY_TTL_MS = 60_000：roots_for_registry(now_ms) 在 TTL 内返回快照，未装载或过期才读 store；invalidate_root_registry() 挂在 add_root / 实际删除的 remove_root / 变更生效的 set_root（no-op 分支不失效）/ restore_business。IPC ListRoots 仍走实时 list_roots()，不读缓存，根清单展示不受 TTL 影响。
- heavy refill 增加 HEAVY_REFILL_INTERVAL = 5 s 与 heavy_clock 门控：触发条件仍是「队列空且 in-flight=0」，只把扫描频率从 5 Hz 降到 0.2 Hz；队列暖热时不受门控影响。

测试：新增 5 个测试（冷读、TTL 59_999/60_000 ms 边界、add/remove/set(no-op)/set(changed)/restore 失效、store 错误传播、refill 门控）。cargo test -p ps-engine --lib → 1128 passed；cargo fmt --all -- --check EXIT 0。
逐行审计：_tmp/audit/ps-engine/ki-16-06-20261116-1811.md（锁序 root_maintenance → root_registry_cache 与变更路径 business_guard → root_registry_cache → root_maintenance 无环；saturating_sub 处理时钟回拨；问号早返回保留上次快照）。

**数据兼容**：不改 wire、不改索引结构，**无需重索引**。

**验收（2026-11-16 18:57–19:07 CST，562 s / 66 点，`_tmp/staging-logs/ki06-acceptance-20261116/idle-samples.csv`）**：

- CPU 均值 0.003% 单核、峰值 0.05%（66 点中 8 点非零）；
- 读盘均值 9.3 KB/s、峰值 82.8 KB/s（9/66 点非零，窗口累计约 2.94 MB，等效 5.4 KB/s）；
- Working Set 恒定 304 MB，进程未重启；
- 同时 `pending=0 heavy=0 heavy_in_flight=0 census_settled=true object_docs=141161 content_docs=1293363`，6 个根 files/expected 与重启前逐项一致（15522/15658、124906/124906、11/11、687/695、5/5、25/25）。

**结论**：达到验收目标（CPU < 0.5% 单核、读 < 0.2 MB/s），本项关闭。残余 82.8 KB/s 峰值来自 5 s heavy refill 门控与 60 s registry TTL 刷新，属预期节拍，不再视为空闲异常读盘。

---

## KI-2026-11-16-07 — queryd 首次查询一次性装载约 +164 MB，且空闲后不回落

- 严重性：P2（常驻内存；影响 8～16 GB 普通机器）
- 发现时间：2026-11-16 18:30 CST（新构建基准前后采样，同一 queryd 进程未重启）
- 状态：**已记录（未修改）**

**现象**（personal-queryd）：

| 阶段 | Working Set | Private |
| --- | ---: | ---: |
| 查询前（空闲） | 204.9 MB | 170.8 MB |
| 20 轮基准后 | 373.2 MB | 335.3 MB |
| 再 20 轮同查询 | 373.3 MB | 335.3 MB |
| 再 20 轮异查询 | 369.3 MB | 333.5 MB |

增量约 **+164 MB**；后两轮持平甚至略降，判定为**一次性按需装载，不是逐轮泄漏**。
但装载后常驻不回落，是实打实的常驻成本，并解释了 UAT §13（74.86 MB）→ §16（170.8 MB）→ §17（335.3 MB）的漂移。

**初步判断**：首轮查询把倒排/向量段映射或页缓存长期持有在进程地址空间中。
需先区分「mmap 映射（可被系统修剪）」与「真实 Private 提交」，再决定卸载方式；
仅看 Working Set 会把可回收页误判为泄漏。

**后续**：

1. 采样改用 PrivateUsage 与 WorkingSetSize 双指标，并在空闲 1/5/10 分钟各取一点；
2. 视结果引入与 VLM 同类的空闲卸载策略（TTL + 内存压力）或显式释放映射；
3. 验收目标：空闲 10 分钟后 Private 回落到启动值 ±32 MB，且下一次查询 P95 劣化不超过 10%；
4. 不影响正确性、不改索引结构，**无需重索引**。

**复核记录（2026-11-18 03:20–03:45 CST，staging generation=45318，进程 PID 114488 未重启）**：

| 时刻 | Private | Working Set | 触发 |
| --- | ---: | ---: | --- |
| 空闲基线 | 174.7 MB | 228.0 MB | 无查询 |
| 首次查询 `旅游` 后 | 326.0 MB | 383.4 MB | +151.3 MB |
| 查询后 +15 / +30 / +45 / +60 s | 326.0 MB | 383.4 MB | 保持 |
| 查询后 +75 / +90 / +105 / +120 s | 173.9 MB | 228.4 MB | 已回落 |

- 结论：**不是泄漏，也不需要改代码**。增量来自查询侧语义 lane 首次使用时的 CLIP text tower 按需装载，
  由 `L2_CLIP_TEXT_IDLE_TTL = 60 s` + `L2_CLIP_REAPER_TICK = 5 s`（`crates/ps-engine/src/lib.rs:478/481`，
  释放路径 `:4531 clip.release_text_if_idle(...)`）在最后一次查询后 60–65 s 释放，实测落在 +60～+75 s 窗口内。
- 与原始采样（+164 MB）差异：本次 +151.3 MB，量级一致；原条目“空闲后不回落”的判断源于采样窗口短于 TTL。
- 仍然成立的用户体验口径：语义查询后的 60 s 内 queryd Private 约 326 MB；如需把常驻上限压得更低，
  可下调 TTL（代价是连续查询会重复装载），这属于产品取舍而非缺陷。
- 同日对照：`doc-preview --locator page:17` 3 轮 Reparse（p50 758 ms / p95 1041 ms）前后 Private 172.6 → 169.5 MB，
  再次证明预览解析路径不持有映射。
- 语义 lane 健康检查（同实例）：`猫` n=3、`风景 照片` n=2、`sunset beach` n=1；
  `适合做海报的旅游生活照` n=0 属真实无匹配，非 lane 失效。

---

## KI-2026-11-16-08 — 隐藏/关闭启动器后再次唤起仍保留上次查询词与结果列表

- 严重性：P2（用户可见状态误导；唤起的是一次新提问，却看起来像在回答旧问题）
- 发现时间：2026-11-16 20:20 CST（用户验收反馈：查询后关闭，第二次唤起应清空搜索记录）
- 状态：**已修复（2026-11-16）**

**现象**：在启动器输入查询并拿到结果后，按 Esc/热键再次收起；下一次唤起时搜索框仍带着上次的词，结果列表也仍是上次的回答。用户要把旧词删光才相当于“新会话”，并且残留结果会被误读为本次输入的结果。

**根因**：`HideLauncher()` 只做 `ShowWindow(SW_HIDE)` 与几何复位，没有把“会话”结束掉。搜索框文本是会话状态，隐藏没有清理它；`TextChanged` 也没有被触发，于是旧查询与旧结果在两个会话之间存活。

**修复**：隐藏（无论 Esc、失焦还是热键收起，最终都走 `HideLauncher()`）在窗口隐藏之后清空搜索框；清空触发现有 blank-query 路径（`RequestCancel` + 清 pendingQuery/hits + `PostToUi ClearResults`），因此不会新发查询，也不会在不可见窗口上重绘空框。谓词提取为 `insights/LauncherSession.h::ClearQueryOnHide`，只回答“这次隐藏是否需要清空”，便于单测覆盖。

**代码参考**：
- `apps/ps-gui-native/MainWindow.cpp` `HideLauncher()`：`ShowWindow(...SW_HIDE)` 之后清空 `SearchBox().Text(L"")`。
- `apps/ps-gui-native/insights/LauncherSession.h`：`ClearQueryOnHide(std::wstring const&)`。
- `apps/ps-gui-native/MainWindow.cpp` `StartSessionSelfTest()` / `AdvanceSessionSelfTest()`：诊断用“写入→唤起→隐藏→再唤起”四步走查。

**验收要点**：

1. 输入任意查询、等结果出现，收起启动器；再次唤起，搜索框必须为空、结果列表必须为空。
2. 空框唤起时不得自动发查询（后端日志无新 query），也不得闪现上一次结果。
3. 隐藏时窗口不可见，清空动作不得产生可见重绘。

**验证证据（2026-11-16 20:52 CST，staging Release）**：

- 单元/逻辑探针：`--logic-probe --case launchersession` → `passed=7 failed=0`（空串 false；`" "`、`"   "`、`"e"`、`"report final"`、CJK、4096 长串均 true）。全量 `--case all` → `passed=55220 failed=0`。
- 集成走查：`OMNIREPERE_GUI_SESSIONSELF=2 OMNIREPERE_GUI_SESSIONSELFMS=700`，日志 `session.selftest` 两轮各四步，`detail` 低 32 位为相位、高 32 位为检查位：`1`（写入有文本）、`3`（可见+有文本）、`7`（隐藏前有文本+可见+隐藏后为空）、`3`（再次唤起可见+为空）。
- 会话边界：关闭 GUI 后 `personal-searchd`/`personal-indexd`/`personal-queryd` 全部跟随退出；重新启动时三者随前端拉起。

---

## KI-2026-11-17-01 — 重复组批量删除在“空 census 回复”上被当作已枚举，命令被静默丢弃

- 严重性：P1（用户明确要求的多文件删除能力在真实点击下无效）
- 发现时间：2026-11-17 07:40 CST（用户验收反馈：多文件时的删除“似乎只有菜单，没有功能”）
- 状态：**已修复（2026-11-17，提交 37dd9ee）**

**现象**：重复组展开后，对副本行右键，“多文件操作”子菜单可以打开，选择“删除其他重复 / 删除全部（包括当前文件）”后没有任何动作，也不出现确认框。

**根因**：`ContentGroupList` 回复帧把 32 字节的 `GroupToken` 排在 `generation` 与 `hits` 之间。旧解码路径先读 `generation`，随后把这个 32 字节 token 的前 8 字节当成第二个 generation，导致 `hits` 向量解码错位；解码失败时 `CaptureDuplicateMenuState` 返回 `nullopt`，`ShowSelectedContextMenu` 拿到空快照就静默丢弃命令，菜单看起来“只有壳”。

**修复**：拆出独立的 hit 向量读取器，按真实帧布局解码；在取走 pending verb 之前先合并缓存 census；丢弃不可用的缓存条目；只有快照确实能到达 census 时才展示批量子菜单。

**代码参考**：
- `apps/ps-gui-native/MainWindow.cpp:10618` `CaptureDuplicateMenuState`、`:11095` `ShowSelectedContextMenu`
- `apps/ps-gui-native/MainWindow.cpp:7104`（空答案不是 census）
- `apps/ps-gui-native/tests/LogicProbe.cpp:12668`（批量动词只在 census 上执行）

**验收要点**：
1. 展开含 3 个以上物理位置的重复组，副本行右键 → “多文件操作”二级菜单出现两条命令；
2. “删除其他重复”确认框列出的路径数 = 组内位置数 − 1；
3. “删除全部（包括当前文件）”确认框列出的路径数 = 组内位置数；
4. census 未返回时不得展示可执行子菜单。

---

## KI-2026-11-17-02 — 批量删除确认框弹出时父窗口被失焦隐藏

- 严重性：P2（确认框成为无主模态，用户看不到“删什么、删几个”）
- 发现时间：2026-11-17 14:10 CST（37dd9ee 之后批量动作能到达确认框，但确认框一弹出启动器即消失）
- 状态：**已修复（2026-11-17，提交 3056190）**

**现象**：点击“删除其他重复”后启动器窗口立即隐藏，确认框脱离列表上下文，父行（重复组标题行）也随之消失。

**根因**：`MessageBoxW` 是本窗口拥有的模态，模态抢焦点触发 `Guide 10.1` 的失焦隐藏路径；`ShouldHideLauncherOnFocusLoss` 只挡菜单与 pending batch verb，不挡“确认框正在显示”，隐藏把 owner 与对话框一起带走。

**修复**：
- `PendingBatchPolicy.h` 增加 `confirmationInFlight` 参数，确认框在飞时禁止失焦隐藏；
- 弹出前若窗口不可见先 `SW_SHOW` 再 `SetForegroundWindow`；
- 整个 `MessageBoxW` 调用期间置 `duplicateConfirmInFlight`；
- 确认框期间父行保持可见，不因行重建而折叠。

**代码参考**：
- `apps/ps-gui-native/insights/PendingBatchPolicy.h` `ShouldHideLauncherOnFocusLoss`
- `apps/ps-gui-native/MainWindow.cpp:1944`、`:3596`、`:10940`
- `apps/ps-gui-native/tests/LogicProbe.cpp:12960`

**验收要点**：
1. 确认框显示期间启动器可见、父行仍在列表里；
2. 取消后启动器仍在，组仍展开；
3. 确认后只剩被保留的路径，组重新收敛；
4. 没有待确认动作时，失焦隐藏行为与之前一致。

---

## KI-2026-11-17-03 — 重复组两处交互待真实鼠标复验

- 严重性：P1（用户已两次报告；代码侧已修，但缺少端到端证据）
- 发现时间：2026-11-17 15:00 CST
- 状态：**已修复并验证（2026-11-18 22:14 无人值守 walk 全绿；真实鼠标为可选抽查）**

**现象（用户口述，尚未在最新制品上复现确认）**：
1. 点击“另有 X 个文件”行，列表疑似回到主列表，而不是把全部副本展开；
2. 多文件操作菜单“只有菜单，没有功能”。

**代码侧现状**：
- `KI-2026-11-14-04` 已于 2026-11-15 实现“另有 X 个文件”请求完整 census（引擎组成员上限仍为 64）；
- `PinOverflowGroup`（`apps/ps-gui-native/MainWindow.cpp:6966`）在 `FindRenderedItem` 为 null、`DuplicateVisibility()==Collapsed`、token 缺失时存在静默早退，可能表现为“点了没反应”；
- `OnResultPointerPressed`（`:3894`）与 `OnResultPointerMoved`（`:3796`）均为先 `AbortDuplicateHover()` 再 `PinOverflowGroup(slot)`；`AbortDuplicateHover()` 只清 hover 候选与定时器，不重建 `rowSlots`，静态审计认为 slot 索引仍有效；
- 批量动作链路见 `KI-2026-11-17-01`。

**验证方法（干跑版已于 2026-11-18 执行，见下方「实施记录」）**：以 `OMNIREPERE_GUI_DIAG=_tmp\uat\gui-diag-<ts>.log` 重启 staging GUI（保留 index），搜索一个 3+ 位置的重复组，分别点击 overflow 行与副本行右键批量删除，按日志判定实际走到哪个分支。

**验收要点**：
1. “另有 X 个文件”点击后组保持展开且副本数增加（不超过引擎 64 上限）；
2. 子菜单两条批量命令各自弹出确认框并执行；
3. 组内副本行右键“删除当前文件”后组保持展开。

## 实施记录（2026-11-18）

- 新增无人值守诊断钩子（仅在环境变量启用时生效，默认只多四个字段、不建 timer）：
  `OMNIREPERE_GUI_DUPSELF=<轮询次数>`、`OMNIREPERE_GUI_DUPSELFTERM=<查询词>`、
  `OMNIREPERE_GUI_DUPSELFMS=<间隔毫秒>`。钩子在窗口构造后装一个重复 `DispatcherQueueTimer`，
  先用真实查询词驱动搜索，再从 `listedHits` 里挑一个 `duplicates > 0` 的锚点，调用与右键菜单完全相同的
  `CaptureDuplicateMenuState` + `ExecuteDuplicateAction(DeleteOtherCopies, ...)`。
- 干跑闸门：`duplicateSelfTestDryRun` 为真时，`ExecuteDuplicateAction` 在 `PlanDuplicateAction` 之后、
  确认框与 `FileOperationRequest` 之前记一行 `dupself.dryrun` 并返回；census 往返
  （`pendingBatchDuplicate`）仍照旧发生，因此被测的是真实链路而不是桩。
- 证据（`_tmp\uat\gui-diag-dupself-20261118-024719.log`，staging，复用既有索引）：
  - `dupself.fire detail=2`（declaredTotal=2，该组共 2 个位置）；
  - `dupself.plan detail=1099511627778` → bit0 allowed=1、bits8.. 为 targets=1、bit40 hasToken=1；
  - `dupself.dryrun detail=1`（干跑停在确认框前，未排队任何删除）；
  - 无 `dupself.capture_failed`，无 `worker.groupExpansion.empty`。
- 结论：菜单返回的命令确实进入了 census → plan 链，“子菜单无动作”不再成立；干跑不触碰磁盘。
  “另有 X 个文件”点击展开由 `KI-2026-11-14-04` 的 census 全量展开覆盖。
- 残余风险：诊断模式期间该 GUI 进程的批量删除动词会被闸门拦住；真实鼠标路径仍建议人工点一次。

### 第二轮实施记录（2026-11-18 21:13 CST，真实鼠标路径的代码修正）

- 现场：staging GUI 21:13:57 启动，`OMNIREPERE_GUI_DIAG=_tmp/staging-logs/dupfix-20261118-211357/gui-diag.log`；三个 daemon 自 20:01 运行；索引未动（object_docs=141156 / pending=0 / heavy=0）。
- 修正 1（“另有 X 个文件”回主列表）：`OnResultPointerPressed` 在 `PinOverflowGroup(slot)` 之后没有 `arguments.Handled(true)`，原生 ListView 把这次 press 交给“不命名任何文件”的行，随后 `OnResultSelectionChanged` → `RepairSelectionAfterNoFileRow` 把 Active Result 拖回 parent 行，列表滚回主列表。现在该分支在 pin 之后消费 press；`PinOverflowGroup` 仍会 pin 住组并 `RequestGroupExpansion` 请求完整 census。提交 `3e40665`。
- 修正 2（dry-run 闸门泄漏）：`duplicateSelfTestDryRun` 原先只在自测走完时复位，自测被隐藏/退出打断后会残留。窗口析构路径补上复位，避免后续真实菜单动词被静默拦掉。
- 诊断（仅整数打包，不含路径或文件名）：`overflow.press`（bit0 overflow、bits1.. slot、bits16.. SelectedIndex+1）、`overflow.repair`（from/target 各 16 位）、`dupself.enter`（action / allowed / needsCensus / hasToken / expansionComplete / locations / targets / declaredTotal）、`dupself.refused`（拒绝文案长度）、`dupself.queue`（是否入队）。
- 人工收口口径（点一次即可）：
  1. 点“另有 X 个文件” → 组保持展开、副本增多、列表不回到主列表；日志出现 `overflow.press`，且不应出现把 selection 拉回 parent 的 `overflow.repair`（或 `repairedFrom` 为 -1）；
  2. 右键重复组 → 多文件操作 → 删除其他重复 → 出现确认框（census 未到时先显示“正在展开重复组，随后会请求确认”）；日志出现 `dupself.enter` 且 `dupself.queue=1`，无 `dupself.refused`。
- 未收口：截至 21:22 CST 日志 643 行只有 `ui.beat`，没有 `overflow.*` / `dupself.*`，即真实鼠标路径尚未执行。因此“多文件删除只有菜单”的根因不能宣布排除：dry-run 闸门只在自测进程里为真，当前实例未设置 `OMNIREPERE_GUI_DUPSELF`，闸门不是本次现象的充分解释。

### 第三轮实施记录（2026-11-18 21:39 CST，无人值守干跑复验）

- 现场：staging GUI 以 `OMNIREPERE_GUI_DUPSELF=12`、`OMNIREPERE_GUI_DUPSELFTERM=中兴`、`OMNIREPERE_GUI_DUPSELFMS=800` 启动；日志 `_tmp/staging-logs/dupself-20261118-213950/gui-diag.log`；三个 daemon 自 20:01 运行，索引未动。
- 结果（t 为 GUI 启动后毫秒）：
  - `dupself.listed detail=7`、`dupself.candidates detail=2`：真实查询返回 7 条命中，其中 2 组带重复；
  - `dupself.fire detail=6`：被测组 declaredTotal=6；
  - t=4040 `dupself.enter`：allowed=0、needsCensus=1、hasToken=1、expansionComplete=0、locations=4，随后 `dupself.refused detail=27` —— 走的是“census 尚未到齐”的可恢复拒绝分支，并已发出 `RequestGroupExpansion`；
  - t=4231 同一动词重入：`dupself.enter` 不再要求 census，`dupself.plan` 为允许态，`dupself.dryrun detail=5` —— 规划出 5 个删除目标（组内共 6 个位置），停在确认框前，未排队、未触碰磁盘。
- 结论：菜单命令 → `ExecuteDuplicateAction` → census 往返 → 重入 → `PlanDuplicateAction` 全链路在真实索引上走通，“只有菜单没有功能”不成立。尚未验证的只剩 `MessageBoxW` 确认与 `QueueDuplicateDelete` 真正回收（需要真人点一次确认框）。
- 口径更正：本节验收要点 2 的“无 `dupself.refused`”与实现不符——`dupself.refused` 在 `plan.allowed == false` 时先于 needsCensus 分支记录（`apps/ps-gui-native/MainWindow.cpp:10881`），所以可恢复的 census 等待也会留下一行 refused（detail 为拒绝文案长度）。复验判据应为「随后出现允许态的 `dupself.plan` 且真实路径出现 `dupself.queue=1`」，而不是「无 refused」。
- 当时仍缺：“另有 X 个文件”的 `overflow.press` 没有无人值守路径；该缺口已由第四轮 walk 补齐。
### 第四轮实施记录（2026-11-18 22:14 CST，计数行 press 的无人值守复验）

- 现场：`Build-Staging.ps1 -Configuration Release` 于 22:13 重建（manifest `commit=f510849 dirty=true`，GUI sha256 `0B670CB5…F41`）；三个 daemon 仍为 20:01 启动的实例；索引未动（`object_docs=141156`）。
- 触发：`OMNIREPERE_GUI_OVERFLOWSELF=14`、`OMNIREPERE_GUI_OVERFLOWSELFTERM=中兴`、`OMNIREPERE_GUI_OVERFLOWSELFMS=700`；日志 `_tmp/staging-logs/overflowself-20261118-221431/gui-diag.log`。
- 修正：把无文件行的 press 逻辑提取为 `HandleNoFileRowPress(slot)`，鼠标路径与 walk 共用；`RepairSelectionAfterNoFileRow` 增加“计数行属于当前 pinned 组时优先回到该组 parent 行”的规则，防止原生 ListView 把选区交给标签后被拖回主列表。
- 结果：
  - `overflowself.expanded detail=38654705670` → locations=6、labelSlot=8；
  - `overflow.repair detail=327689` → from=8、target=4（组内 parent）；
  - `overflowself.repair detail=5` → 强制选中后 Active Result=slot 4（该组自身）；
  - `overflow.press detail=327697` → overflow=1、SelectedIndex+1=5；
  - `overflowself.verdict detail=31` → bit0..bit4 全置位；
  - `overflowself.done detail=0` → 全通过。
- 结论：验收要点 1（点击“另有 X 个文件”后组保持展开、列表不回主列表）已由等价证据收口；要点 2、3 见第三轮与第二轮记录。真实鼠标点击、确认框与 `QueueDuplicateDelete` 的实际回收仍建议在发布前各点一次。

## KI-2026-11-18-01 — `reanalyze` 没有只读状态查询，查询动作等同重排

- 严重性：P3（工具语义；无数据风险）
- 发现时间：2026-11-18 CST
- 状态：**已实现（2026-11-21）**

### 现象

`ps.exe reanalyze <root> <obj>` 只有一个子命令：它发送 `Request::ReanalyzeObject`，
该请求**总是**把对象重新入队（幂等，但对已完成对象再次发送等于重新 armed），
然后把回包里的 `ReanalyzeJobStatus` 打印出来。
因此不存在“只看该对象 heavy 分析到底做完了没有”的只读路径：
想读状态必然触发重新分析，观察本身改变被测状态。

### 影响

- 排查“某文件是否已分析”只能靠日志回算（受 KI-2026-11-01-07 的轮转窗口影响）。
- 自动化脚本无法安全轮询单个对象的分析状态。

### 修复方向

1. 新增 IPC `Request::ReanalyzeStatus`（或给 `ReanalyzeObject` 加 `dry_run: bool`），
   只读返回 `ReanalyzeJobStatus`，不入队；
2. CLI 增加 `reanalyze-status <root> <obj>`（或 `reanalyze --status`）；
3. 为“只读不改变队列”的语义补 IPC 校验测试与引擎侧幂等测试。

### 验收要点

- 对已完成对象连续调用只读查询 N 次，`index-status` 的 `heavy_done` / 队列深度不变化；
- 只读查询仍能返回 `state=done|failed|absent` 与 `error_code`。

### 实现（2026-11-21）

- IPC：`crates/ps-ipc/src/messages.rs` 新增 `MSG_REANALYZE_STATUS_QUERY = 109`，含
  `ReanalyzeStatusQuery` 变体与请求名映射；编解码往返用例在 `messages.rs:6193`。
- 引擎：`crates/ps-engine/src/lib.rs:11197 reanalyze_status`（`:11228` 回包）只读返回
  `ReanalyzeJobStatus`，不入队、不改 `heavy_done` 或队列深度。
- CLI：`apps/ps-cli/src/main.rs:790 reanalyze-status <root> <obj>` +
  `:1494 format_reanalyze_status`；解析用例在 `main.rs:2670`。
- 幂等证据：`reanalyze_request_reports_absent_without_a_durable_row`
  （只读查询对无行对象返回 absent，且不建行、不入队）。
- 字段语义：`queued` 只表示"持久化行存在"，终态 `done`/`failed` 的行在 prune 之前仍为
  `true`，不代表还在待处理；判断是否仍在推进应看 `state=pending` 与 `root_pending`。

## KI-2026-11-18-02 — ASR 歌曲切片质量门测试失败（60s 歌曲仅出 4 个字符）

- 严重性：P2
- 发现时间：2026-11-18 CST
- 状态：**已澄清（非切分缺陷），测试改写为音乐类质量基线（2026-11-18）**

### 结论

失败原因是 **fixture 期望错误**，不是 VAD 切分或引擎缺陷。`song60s.wav` 的前 60 s 是曲目
**器乐前奏**（RMS 到 20 s 仍低于 0.13；逐 10 s 窗口实测 0/0/0/9/0/0/4 字符），本就无可识别唱词。
产品链路也从不把整段 60 s 直接送入 ASR，而是 VAD 分段后逐窗送入并做 `speech_admission`。

### 实测（Dolphin INT8，2 线程，release，`_tmp/dolphin-test`）

| slice | chars | tokens | admission |
|---|---|---|---|
| vocal05_60s（有唱词段落） | 128 | 84 | Ok |
| vocal02_60s | 108 | 72 | Ok |
| vocal13_90s（取 60 s） | 66 | 47 | Ok |
| track13_60s | 17 | 10 | Ok |
| jazz60s（纯器乐） | 191 | 64 | Ok（幻觉英文） |
| song60s（器乐前奏） | 4 | 4 | Ok |
| speech_zh 5 s | 29 | 16 | Ok |
| silence60s / tone60s | 0 | 1 | NoLetters |

### 修复记录

- 删除临时探针用例；替换为三个不静默 skip 的质量基线：
  `transcribes_real_vocal_song_slice_60s`（有唱词片段 chars ≥ 40、tokens ≥ 20、RTF < 0.35）、
  `instrumental_intro_slice_is_bounded`（器乐前奏 chars ≤ 16、tokens ≤ 8）、
  `silence_and_pure_tone_are_refused`（静音/单音文本为空且 admission 必须 Err）。
- 实测结果：8 passed，vocal05 chars=128 rtf=0.067；song60s chars=4 rtf=0.067。

### 遗留风险

音乐类 ASR 仍未量化到“可搜索”质量，见 KI-2026-11-18-04。

## KI-2026-11-18-04 — 纯器乐仍可通过 speech_admission，幻觉文本可写入索引

- 严重性：P2（歌曲/器乐文件可能产生无关文本，污染语义检索）
- 发现时间：2026-11-18 CST
- 状态：**已复核（2026-11-21 CST）：当前门控下纯器乐 0/16 通过，原「6/15」现象不复现；代码不再修改，剩余边界见「剩余边界」**
- 失败测试基线：`crates/ps-asr/tests/integration.rs::instrumental_intro_slice_is_bounded`、`silence_and_pure_tone_are_refused`

### 现象（原始记录，2026-11-18）

`jazz60s.wav`（纯器乐）按 VAD 窗口逐窗送入后，15 个窗口中有 6 个通过 `speech_admission`：

- 11–12 s（4 字符）、17–19 s（5）、28–33 s（9）、38–42 s（27）、44–46 s（9）、55–56 s（4）；
- 其余被 `NoLetters` / `TooFewLetters` 拒绝；
- 整段 60 s 直接送入时输出 191 字符英文，明显为幻觉。

Silero VAD 对音乐同样判语音：song60s 15 段共 26.02 s、jazz60s 16 段共 38.30 s。

### 复核方法与证据（2026-11-21 CST）

复核探针：`_tmp/probe/asr-probe`（独立 workspace，直接依赖 `crates/ps-asr` 与 `ps-model`），
链路与生产一致：

```
PCM → Silero VAD（_tmp/models/silero/onnx_model.onnx）
    → speech_windows_for 同规则切窗（SPEECH_WINDOW_SAMPLES_CAP=958_000 / MIN_SPEECH_WINDOW_SAMPLES=16_000）
    → Dolphin（_tmp/models/dolphin/model.int8.onnx + tokens.txt）
    → speech_admission
```

运行时需要 `SHERPA_ONNX_DLL_DIR=_tmp/runtime/sherpa`。复现命令：

```powershell
$env:SHERPA_ONNX_DLL_DIR="D:\workspace\github\personal_search\_tmp\runtime\sherpa"
cargo run --manifest-path _tmp/probe/asr-probe/Cargo.toml --release -- _tmp/dolphin-test/jazz60s.wav
```

同一探针对照语料实测（当前生产门控，未改代码）：

| 文件 | VAD 段数 / 语音时长 | ADMITTED | 说明 |
|---|---:|---:|---|
| `jazz60s.wav`（纯器乐） | 16 / 39.46 s | **0 / 16** | 拒绝分布：`NoLetters` 10、`SparseTimeline` 5、`TooFewLetters` 2（`через` tps=0.46；泰语 4 tok tps=1.18 span=0.39；`беган` 2 tok tps=0.82；`выма` 2 tok tps=0.88；`기`、`へ`） |
| `song60s.wav`（带唱词） | 15 | **1 / 15** | 仅 win[14] 54.18–60.00 s 通过：`静けさ土やつ` 6 字 6 token span=0.95 tps=1.03；其余全为 `NoLetters`（空文本） |
| `vocal05_60s.wav` | 36 | **7 / 36** | 唱词窗口，含 `みんな一緒だ`、`you哭`、`かさびしいなぼ` 等，必须保持通过 |
| `vocal02_60s.wav` | 6 | 0 / 6 | VAD 仅找到 5.76 s；`яса` 被 `TooFewLetters` 拒 |
| `track13_60s.wav` | 9 | 1 / 9 | `思い出いてでした` 8 字 4 token span=0.78 tps=1.23 |
| `speech_zh.wav`（真实语音） | 3 | **3 / 3** | `对我做了介绍哎`、`そうだし`、`如果对我的研究感兴趣呢`；真实语音必须全通过 |

### 结论

1. 原始「6/15」读数产生于 `SparseTimeline` 门控加入之前；当前代码（`span_ratio < 0.50` **且** `tps < 1.5`）在 `jazz60s.wav` 上为 **0/16**，KI 描述的具体窗口（38–42 s / 27 字符、28–33 s / 9 字符）已不存在。
2. 因此本条不再作为「仍在污染索引的缺陷」处理，改写为「已复核：门控生效，剩余边界为 `song60s` 1 条与 `vocal05` 的 `you哭` 类极短混合串」。
3. 任何进一步收紧都必须先跑上表对照矩阵，满足：`jazz60s` 保持 0 通过；`song60s` ≤ 1；`vocal05` 7 条、`track13` 1 条、`speech_zh` 3 条不得减少。

### 影响

器乐假阳性已收敛到 0；剩余风险是**短唱词/哼唱窗口**仍可能写入少量无关字符（`song60s` 的 `静けさ土やつ`、`vocal05` 的 `you哭`），对检索的污染量级远小于原记录，且这些窗口本身确实是歌声，删掉会损失唱词召回。

### 剩余边界（未修，有意保留）

| 边界 | 实测值 | 为什么暂不动 |
|---|---|---|
| `song60s` win[14] `静けさ土やつ` | 6 字 / 6 token / span=0.95 / tps=1.03 | token 证据无法与真实短唱词区分；加规则会误伤 `track13`、`vocal05` |
| `vocal05` 的 `you哭` | 4 字 / tps=2.76 | 中英混合极短串；属唱词，删掉损失召回 |
| Silero VAD 对音乐判语音 | jazz 39.46 s / song 26.02 s | VAD 层误判是上游事实，门控只能在后端做字符证据过滤 |

### 修复方向（仍然有效，但不再是 P2 阻塞项）

1. admission 增加时间一致性/字符密度约束（短窗内极低字符密度视为噪声）；
2. 引入轻量音乐检测（能量谱/节拍特征）在 ASR 前门控；
3. 歌曲/器乐结果与语音结果分开标注质量等级，检索时降权。

### 验收要点

- 器乐 fixture 上通过 admission 的窗口数为 0（或仅保留白名单）——**已达成：`jazz60s` 0/16**；
- 真实歌曲 fixture 的唱词召回不因门控收紧而下降超过约定阈值——**当前基线：`vocal05` 7/36、`track13` 1/9、`song60s` 1/15**；
- 真实语音 fixture 全通过——**已达成：`speech_zh` 3/3**。

## KI-2026-11-18-03 — staged 监控脚本把日志历史记录计入本次采样窗口

**严重性**：P2 · **状态**：已修复（2026-11-18）

### 现象

`Monitor-Staging.ps1` 的 `errors.csv` 与 `summary.json.warn_error_records` 在新会话目录下
会把日志尾部 256 KiB 内的历史内容一并计入“本次采样”，导致 UAT 读数把旧错误当成新错误。

### 证据

会话 `_tmp/staging-logs/asr-ready-20261118-125802`（6 次采样，59.8 s）：

```
daemon.log ERROR personal_searchd, count=1   ← 日志时间 2026-11-16T12:11:58Z
indexd.log WARN  lopdf,              count=660 ← 日志时间 2026-11-17T19:24:05Z
```

两次采样窗口均为 2026-11-18 12:58–13:12（本地），上述记录都在窗口之前。

### 根因

新会话没有 `log-offsets.json` 时，脚本从 `len - 262144` 起读；
该段内容被无条件聚合成“本次”记录，没有时间戳与窗口起点的比较。

### 修复记录

`tools/gui-verify/Monitor-Staging.ps1`：

1. 记录每行时间戳，与 `$startedAtUtc` 比较，聚合 `count` 与 `inWindow` 两个计数；
2. `errors.csv` 新增 `in_window_count` 列；
3. `summary.json` 新增 `warn_error_records_in_window`；
4. 时间戳解析失败时按窗口内处理（宁可上报，不静默丢弃）；
5. 移除 `try/catch` 兜底，改用 `[datetimeoffset]::TryParse`：
   修复过程中 `$startedAtUtc` 未定义曾被 `catch` 吞成“窗口内”，
   这正是“错误分支吞掉上下文”的实例，已改为不捕获非解析错误。

### 验收要点

- 同一份历史日志：修复前 `in_window=660/1`，修复后 `in_window=0/0`；
- 会话 `asr-ready-final-20261118-131131` 的 `summary.json` 同时给出全量与窗口内计数；
- 窗口内真实错误仍必须 `in_window_count > 0`（未在当前基线触发，需在故障注入场景复验）。

## KI-2026-11-18-05 — PDF `/ToUnicode` CMap 名称缺少前导 `/` 导致 Identity-H 文本乱码

**严重性**：P2 · **状态**：已修复（2026-11-18）

### 现象

`Applied deep learning with python.pdf` 的文档预览输出偏移式乱码（如 `$SSOLHG’HHS...`），
文件本身可打开、页数正常。

### 根因

该 PDF 字体为 `/Type0` + `/Encoding /Identity-H` + `/ToUnicode`，但 CMap 写成
`/CMapName LiberationSerif-Bold-cmap def`，缺少 PDF name 必需的前导 `/`。
lopdf 0.45 的 CMap 解析器要求名字带 `/`，整段 ToUnicode 解析失败后回退
`StandardEncoding`，2 字节 CID 被按 1 字节解码，产生逐字符偏移乱码。

### 修复记录

`crates/ps-engine/src/pdf.rs` 增加有界修复 pass `repair_to_unicode_cmaps`：

1. 只处理 `Subtype` 为 Type0/Type1/TrueType/MMType1/Type3 的字体字典的 `/ToUnicode`；
2. 单流解压上限 4 MiB、全文档 32 MiB、最多 4096 个不同流；
3. 仅把 `CMapName <bare-name> def` 形态补成 `CMapName /<bare-name> def`；
4. 已带 `/` 的合规 CMap 与其它 `def` 语句不改写；patch 幂等；
5. 超预算或解压失败时保持原行为，不引入新的失败模式。

### 测试

- 5 个新增单元测试：裸名/带斜杠/非目标 def/前缀冲突/幂等/预算边界；
- 真实文件：10/459 页、405 ms，输出恢复为 `Applied Deep Learning with Python`；
- `cargo fmt`、`cargo clippy -p ps-engine -D warnings`、`cargo test -p ps-engine` 全部通过。

### 验收要点

- 目标文件预览乱码消失，首页标题与作者可读；
- 合规 ToUnicode 的既有文档输出不变；
- 预算边界下原行为不变；
- 重扫后 `Could not parse the encoding` WARN 数量应显著下降。
### staging 端到端复验（2026-11-18，未全量重扫）

- 构建：`tools/gui-verify/Build-Staging.ps1 -Configuration Release -SkipGui`，`personal-indexd.exe` 42238464 字节，HEAD `d0314b3`。
- 新会话（07:45Z 起）`indexd.log` 中 `Could not parse the encoding` 新增 **0 条**；历史累计 7629 条、今日 5365 条全部落在修复前会话（最后一条 06:51:29Z）。告警归因成立。
- `doc-preview` 同一真实文件四页（首次调用含冷启动）：

| locator | 修复前 | 修复后 | source | 内容 |
|---|---|---|---|---|
| page:1 | 2176 ms | 1198 ms | `BodyPrefix` | 正确（见下条刷新） |
| page:2 | 2176 ms | 1495 ms（p50 1390.9） | `Reparse` | `Applied Deep Learning with Python` / scikit-learn… / Alex Galea Luis Capelo |
| page:17 | 1034 ms | 755 ms（p50 581.9） | `Reparse` | `Why Do Neural Networks Work So Well? Representation Learning` |
| page:80 | 984 ms | 723 ms（p50 684.7） | `Reparse` | `We call sns.heatmap and pass the pairwise correlation matrix…` |

- 历史正文刷新：旧索引里 page:1 走 `BodyPrefix`，仍存修复前的乱码正文。对单个对象执行
  `ps.exe reanalyze 9 0x6a8d8887c0fba258`（内部走 `Indexer::force_rescan`，只版本化重解析该文件）后，
  `doc-preview --locator page:1` 返回 `source=BodyPrefix` 且文本正确：
  `Applied Deep Learning with Python Use scikit-learn, TensorFlow, and Keras … Alex Galea Luis Capelo`，
  p50 1053.6 ms。**无需全量重扫**即可修复存量索引中的该文件。
- 复验注意事项：`reanalyze` 每次调用都会把已完成的行重新 armed（幂等语义），所以连续轮询该命令
  会一直打印 `state=pending`；这不是队列停滞。判定是否完成请看 `doc-preview` 输出或下一次 drain 后的终态。
- 全量重扫未执行：staging 索引是相对压测基线（object_docs=141155 / content_docs=1292979），按约定保留。

## KI-2026-11-18-06 — 超过 25 MiB 的容器文档被前缀截断后仍交给解析器，失败被误分类为 `permanent`

- 严重性：P2（诊断语义失真 + 正文检索不可达；不崩溃、不产生巨量 I/O）
- 发现时间：2026-11-18（`parse-failures` 只读枚举）
- 状态：**已修复（2026-11-18，方案 A）**：`map_capped_parse` 把「被上限截断导致的容器解析失败」重映射为 `Config`，未截断的损坏仍归 `Permanent`；只改落库 class 语义，不改索引结构、不需重索引，详见本节「修复落地」
- 现象：`ps.exe index-status` 报 `parse_failures=319`，全部 `class=permanent`。
  枚举后发现其中 **120 条（37.6%）文件体积 > 25 MiB**，按代码推断不是文件损坏，
  而是被本地读取上限截断后仍交给容器解析器导致的解析失败。
- 证据（`documents/UAT/2026-11-18/UAT_ParseFailures_Triage_2026-11-18.md`）：
  - 319 行 = root #9 `z:\OneDrive\` 318 行 + root #10 损坏探针 1 行；
  - 扩展名：`.pdf` 275、`.xlsx` 17、`.pptx` 16、`.docx` 11；
  - 体积：> 25 MiB 120 条（103 pdf / 16 pptx / 1 xlsx）、0 字节 7 条（全部 docx）、
    其余 192 条在 25 MiB 以内；
  - `.pptx` 16 条**全部**超限（16/16），与「ZIP 中央目录在尾部」的机制一致；
  - 319 个路径当前全部存在（`present=true`、`stale=false`），`parser_ver` 均为 3。
- 根因（逐行核对）：
  1. `crates/ps-engine/src/content.rs:42` `DEFAULT_MAX_FILE_BYTES = 25 * 1024 * 1024`；
  2. `content.rs:134 extract()` 以 `take(max_file_bytes + 1)` 读取（`:141`），超限时
     在 `:146-148` 截断字节，随后仍把截断结果交给 `extract_pdf_text`（`:160`）/
     `extract_epub`（`:165`）/ `extract_office_sections`（`:172`）；
  3. `crates/ps-engine/src/pdf.rs:82-97`：只有 `budget == 0` 才返回 `PdfError::Limit`
     （`:84`），截断路径不经过该分支；`looks_like_pdf` 对前缀成立，随后
     `Document::load_mem_with_options(strict: true)` 因尾部 xref/trailer 缺失失败，
     映射为 `PdfError::Parse(_)`；
  4. `content.rs:91-109 classify_extract_error`：`PdfError::Parse(_) => Permanent`（`:96`），
     `OfficeError::Corrupt(_) => Permanent`（`:98`）；`Config` 只在真正的 limit 错误上可达；
  5. `indexer.rs:4014-4066` 失败路径**不比较** `plan.size` 与 `max_file_bytes`，只按错误分类落行。
- 影响：
  - `class` 字段失真：数据库把「读不完」写成「永久损坏」，后续自动化与人工诊断都会被误导；
  - 与 KI-2026-11-16-02 的预览侧降级叠加后不自洽：预览文案说「因索引限制或解析失败」，
    但持久化行仍记 `permanent`；
  - 正文检索对这批文件不可达（文件名/路径/元数据检索仍可用）。
- 修法候选（A/B 均**不需重索引**：只改 `ParseFailRecord.class` 的值，不改索引结构）：
  - **A（最小）**：`extract()` 在 `truncated == true` 且容器解析失败时，把容器错误重映射为
    「超限」错误（`PdfError::Limit` 或新增等价变体），使 `classify_extract_error` 归 `Config`；
  - **B**：`indexer.rs:4031` 分类前用 `plan.size > content.max_file_bytes` 直接判 `Config`；
  - **C**：索引侧双段读取（前缀 + 尾部预算；ZIP 先读中央目录），真正让这批文件可索引；
    需重新核算 `extract_budget_bytes` 与预览墙钟预算，若提升 `PARSER_VERSION` 则需重索引；
  - 已核对：`state.rs:448-456 parse_fail_backoff_ms` 对 `Permanent` 与 `Config` 都是
    7 * 86_400_000 ms，因此 A/B **不会**引发重解析风暴，只是语义修正。
- 验收要点（AGENTS.md §2/§5）：
  - 单测覆盖 `25 MiB − 1 / 25 MiB / 25 MiB + 1` × `pdf / office / epub` 三类容器；
  - 截断且解析失败的容器必须分类为 `Config`；截断但解析成功（linearized PDF）仍保留部分正文；
  - 重扫后 120 条体积超限行的 `class` 变为 `config`，其余 192 条保持 `permanent`。

### 修复落地（2026-11-18，方案 A）

- 代码：`crates/ps-engine/src/content.rs`
  - 新增 `map_capped_parse<T, E>`：当读取被 `max_file_bytes` 截断、且容器解析失败时，
    把 `PdfError` / `EbookError` / `OfficeError` 统一重映射为 `ContentError::Config`，
    错误文本保留原解析器信息与上限字节数；未截断时的失败保持原有映射，
    `classify_extract_error` 仍归 `Permanent`。
  - 三处调用点（pdf / epub / office）全部经由该 helper；office 分支同时修正了
    原先误用外层 `truncated` 作为返回值的缺陷，改为使用解析器给出的 `sections_truncated`。
- 单测（`content::tests`）：
  - `truncated_container_prefix_failure_is_a_limit_not_corruption` — 截断前缀解析失败 ⇒ `Config`；
  - `intact_container_corruption_stays_permanent` — 未截断的损坏容器仍 ⇒ `Permanent`；
  - `raising_the_cap_reads_the_whole_container` — 提高上限后完整读取且 `truncated == false`。
- 影响范围：只改变已落库 `ParseFailRecord.class` 的取值语义，不改索引结构，
  **不需要重索引**；已存量的错误分类会在下一次重扫该文件时刷新。
- 验证：`cargo test -p ps-engine --lib` 1163 通过；`cargo clippy -p ps-engine -D warnings`
  与 `cargo fmt --all -- --check` 均通过。

## KI-2026-11-18-07 — `reanalyze` 对「重扫成功但正文抽取仍失败」返回 `done`

- 严重性：P3（用户可见语义误导，不损坏数据）
- 发现时间：2026-11-18（对 root #10 `corrupt-probe.pdf` 做 reanalyze 复验时）
- 状态：**已修复（2026-11-21）**
- 现象：对故意损坏的 PDF 发起 `ps.exe reanalyze 10 0x...` 得到 `state=done`，
  但随后 `parse-failures` 仍返回该行（`attempts` 增加），正文仍搜不到。
- 根因：`crates/ps-engine/src/lib.rs:10272 execute_reanalyze`
  - `:10296` 只判断 `indexer.force_rescan(file_path)` 的 `Result`；
  - `force_rescan` 内部走 `extract()`，抽取失败时写回 `ParseFailRecord` 并降级为
    metadata-only，但**返回 `Ok`**；
  - 因此 `:10309` 无条件返回 `ReanalyzeOutcome::Done`。
- 修复方向：让成功语义区分「重扫完成且正文可用」与「重扫完成但抽取仍失败」，后者回
  `Failed(REANALYZE_ERR_EXTRACT_FAILED)` 或新增 `Partial` 终态；涉及
  `resolve_reanalyze_target` / `force_rescan` 返回抽取结果的签名变更，需同步单测与
  `ps.exe reanalyze` 输出文案。

### 真实根因（2026-11-21 复核，比原记录更深）

原记录只看到 `force_rescan` 的 `Result` 语义。真正的第一层根因在
**§59 parse-fail 门控**：`crates/ps-engine/src/indexer.rs` 的 `build_file_docs`
先算 `retry_eligible = stale(PARSER_VERSION) || changed || now >= retry_after_ms`，
不满足时**直接返回 metadata-only、从不调用 `extract()`**，且返回 `Ok`。
`Permanent` 类的回退窗口是 7 天，所以对"刚失败的坏文件"再次 `force_rescan`
实际什么都没解析，`execute_reanalyze` 自然只能看到 `Ok`。
因此只改 `execute_reanalyze` 的返回判定还不够，必须让强制重扫**真的绕过门控**。

### 修复实施（2026-11-21）

- `crates/ps-engine/src/indexer.rs`
  - 新增 `pub(crate) enum ExtractVerdict { NotAttempted, Parsed, Failed }`
    （`ExtractVerdict` 在 `PlanRemove` 前，`indexer.rs:409`）。
  - `force_rescan` 变为 `force_rescan_verdict(...).map(|_| ())`；新方法
    `force_rescan_verdict(&Path) -> Result<ExtractVerdict, String>`：取消/路径消失返回
    `NotAttempted`（不改状态、不建行），否则以 `force_extract = true` 走 upsert。
  - `apply_upserts_locked` / `build_file_docs` 增加 `force_extract: bool` +
    `verdict: &mut ExtractVerdict`；门控条件改为 `if !force_extract && !retry_eligible`；
    `Ok(extracted)` 记 `Parsed`，`Err(e)` 记 `Failed`，入口先置 `NotAttempted`。
  - 普通（非强制）pass 的门控语义**完全不变**，旧用例改为显式断言
    `verdict == NotAttempted`。
- `crates/ps-engine/src/state.rs`：新增 `REANALYZE_ERR_EXTRACT_FAILED = 6`
  （`REANALYZE_ERR_MAX` 同步），`reanalyze_error_label` 增加 `extract_failed`。
- `crates/ps-engine/src/lib.rs execute_reanalyze`：改为 `force_rescan_verdict`；
  `Ok(ExtractVerdict::Failed)` → `ReanalyzeOutcome::Failed(REANALYZE_ERR_EXTRACT_FAILED)`，
  不再报 `done`。
- 新增/改造单测：
  `forced_rescan_bypasses_parse_failure_gate`、
  `forced_rescan_verdict_reports_skips`、
  `reanalyze_drain_reports_extract_failure_not_done`；
  既有 `parse_failure_row_gates_unchanged_file_and_clears_on_fix`、
  `parse_failure_gate_drops_stale_segments_of_gated_file` 保留门控语义断言
  （前者顺带修掉本次重构引入的测试内自锁：`apply_upserts_locked` 拿到的 guard
  必须在 `force_rescan` 之前 `drop`）。
- 持久化影响：**不改变索引结构**，只新增一个 SQLite state 错误码取值，
  **不需要重索引**。

## KI-2026-11-20-01 — 视频结果行“另有 N 处匹配”摘要为空（媒体分段正文为 index-only）

- 严重性：P1（用户可见结果条目信息缺失：列表出现“另有 N 处匹配”却没有可读摘要）
- 发现时间：2026-11-20（UAT 复查视频命中行）
- 状态：**已修复（2026-11-20）**
- 现象：视频/音频结果行由多个 visual segment doc 聚合，界面显示“另有 N 处匹配”，摘要字段为空。
- 根因：visual segment doc 的 `Body` 仅用于索引（index-only，未 `set_stored()`），文档存储没有可读正文；结果摘要只能从存储字段拼装，因此这类行没有可展示文本。
- 修复方案（caption sidecar，加性）：
  - 新增 `crates/ps-engine/src/captions.rs`：以父 `ContentId` 为键保存分段 caption 文本块，`MAX_ROWS=64`、`MAX_TEXT_BYTES=2048`、`MAX_BLOCK_BYTES=128 KiB`；UTF-8 边界截断，解码损坏返回 None 不 panic。
  - indexer 在 `video_heavy_rescan` 产出分段后写入 sidecar（`store_caption_block`，`CAPTION_MEMORY_BUDGET=32 MiB`）；非视频早返回与 `apply_removes` 均删除对应键，避免陈旧数据。
  - 查询侧 `evidence_for` 在存储正文为空时回退到 `snippet_for_captions`（`CAPTION_BUDGET_BYTES=128 MiB`）。
  - 不改变既有文档 schema，**不需要重索引**；已有索引上，旧视频行在下次 heavy 重扫该文件后自动获得摘要。
- 测试证据：
  - `cargo test -p ps-engine --lib captions -- --test-threads=1` → 10 passed；
  - 新增用例：`evidence_for_falls_back_to_caption_sidecar_for_visual_only_video`、`evidence_for_missing_or_corrupt_caption_sidecar_yields_empty_snippet`、`evidence_for_prefers_stored_body_over_caption_sidecar`、`evidence_for_empty_proven_range_falls_back_to_caption_sidecar`、`store_caption_block` 的容量与边界用例、`video_heavy_rescan` 幂等用例；
  - `cargo check -p ps-engine --all-targets --all-features` 通过；全量 `ps-engine --lib` 单线程 1241 passed。
- 已知残余：sidecar 预算饱和时仅有 debug 日志，无用户可见信号（延后）。
- 代码参考：`crates/ps-engine/src/captions.rs`、`crates/ps-engine/src/indexer.rs:2211`、`crates/ps-engine/src/lib.rs:7463`。

## KI-2026-11-20-02 — 单汉字查询（猫/狗）排序失真：ASR 正文命中压过文件名与语义图像命中

- 严重性：P1（用户可见的检索质量缺陷：核心查询形态给出明显无关结果）
- 发现时间：2026-11-20（UAT 手工查询；用户原话「猫、狗，或者只有单个汉字的查询，非常不准确」）
- 状态：**已修复（2026-11-20 收尾）**。排名层先后改动 9 次（`9ddf031`、`8099d08`、`edbe72a`、`051ac45`、`b12a9f4`、`83561de`、`ef888a2` 及本轮三条根因修复），staging E2E 复核通过，见文末「收尾实施记录」。

### 现象（2026-11-20 03:3x CST，staging `ps.exe` built 03:24，HEAD `b12a9f4`）

`ps.exe config.toml search 狗 --top-k 8`：

```
[file] #2956bad000b8cd29   0.0441 20240524_095057000_iOS.MOV   [正文] 另有 7 处匹配
[file] #72bd4f75d344def1   0.0386 国产CD系列漂亮的伪娘...mp4    [正文] 另有 3 处匹配
[file] #7087ada6dfef7876   0.0361 onlyfans...480p.mp4          [正文] 另有 7 处匹配
[file] #68ceb50d40c1c135   0.0323 guochan2048.com-张思妮 (53).mp4
...（其余 4 条同为成人视频 ASR 转录命中）
```

- 前 8 名全部是 ASR 转录正文命中；`E:\Pictures\上海野生动物园\DSC00910.JPG`（真实狗照）在 `--top-k 300` 才出现，分数 0.0080。
- 这些视频的文件名/路径里确实含「狗」（如「小母狗」），但结果标注的是 `[正文]` 而非 `[名称]/[路径]`，证据归因本身也是错的。

### 根因（代码证据）

1. **三段来源标签不可读**：`crates/ps-search/src/tantivy_backend.rs:438-441` 的
   `source_tag` 没有 `set_stored()`；`collect_hits`（`:1627-1683`）只能读到 name/path/extension/parent/ocr。
   因此 `match_evidence_fields`（`:1496-1531`）在 `matched.is_empty()` 时一律 push `LexicalField::Body`，
   无法区分 ASR / OCR / 图像语义。
2. **正文层级高于路径与语义**：`crates/ps-engine/src/rerank.rs` 的 tier 顺序为
   NAME(0) → CAPTION(1) → BODY(2) → NAME_WEAK(3) → VECTOR(4) → PATH(5) → BODY_WEAK(6)。
   ASR 正文命中直接落在 BODY(2)，压过 VECTOR(4) 与 PATH(5)，即长视频转录里的任意一个「狗」字都能进前排。
3. **timed-only 判定 fail-open**：`crates/ps-engine/src/lib.rs:6271-6317`
   `content_timed_only_parents` 只依赖 timeline sidecar，缺 sidecar 时 `*state=false`；
   实测 20,557 个已分析视频只有 709 个 segment map（timeline 1.38 MB），绝大多数走 fail-open，ASR 正文不会被降权。
4. **caption 正文降权 fail-open**：`caption_body_demoted`（`:5990`）对 `len == 0 || len > 64 KiB` 一律返回 `false`，
   长视频转录永不降权。
5. **语义通道门控已放宽**：`vector_min_similarity` 已降至 0.55 并加 20 行上限（见 KI-2026-11-09-07，2026-11-21 已修复）。

### 修复方向（未落地）

- `source_asr` / `source_ocr` / `source_image_semantic` 增加 `set_stored()`，`collect_hits` 读出标签，
  `match_evidence_fields` 暴露真实证据类型，再据此分层重排。
- `content_timed_only_parents` 改为按证据判定（存在 `SourceAsr` 且无 `SourceOcr`/其它正文来源即 timed-only），
  不再依赖 timeline sidecar。
- `caption_body_demoted` 对超 64 KiB 正文改为有界首尾窗口探测（各 64 KiB），不再一刀切 fail-open。
- 语义门控阈值已于 2026-11-21 拍板并落地（KI-2026-11-09-07）。

### 风险与验收

- 风险：给既有字段加 `set_stored()` 属于 schema 属性变化。`apply_schema` 只校验槽位名、不校验 stored，
  理论上旧索引可直接打开（旧文档读出的标签为空串），**但必须先实测现有 staging 索引不报 `VersionMismatch`、
  不触发 `CODEC_VERSION` 升级、不要求重索引**；若必须升级则需用户确认。
- 验收：`狗` / `猫` 的 top-20 中出现文件名或图像语义命中且排序靠前；真实照片类命中进入前 20；
  ASR-only 命中不再占据前列；证据标签如实显示 `[名称]` / `[路径]` / `[正文(ASR)]`。
- 代码参考：`crates/ps-search/src/tantivy_backend.rs:438`、`:1496`、`:1627`；`crates/ps-engine/src/rerank.rs`；
  `crates/ps-engine/src/lib.rs:5990`、`:6271`。

### 实施记录（2026-11-20 16:05 CST）

本轮不再只改排名层权重，而是修正证据归因本身，并让单汉字查询的候选窗有界放大。

1. 证据标签可读：`LexicalHit` 新增 `extension`（投影字段，非身份），tantivy/memory 两个后端填充，
   使引擎能识别 timed media lane，而不是把所有命中一律标成 `Body`。
2. timed-only 改按证据判定：`tantivy_backend::semantic_source_ids` 用既有的
   `source_image_semantic` 索引标签做有界探针（`<= MAX_POINT_GET`），该标签本来就 indexed，
   只是未 stored，探针不改 schema、不改存储格式。视频关键帧 caption 属于视觉证据，不再被
   当作“spoken word”降权；ASR 窗口仍落在 `BODY_WEAK`。
3. alias 不再冒充正文：`ps_model::det::strip_concept_alias_triples` 在
   `MAX_ALIAS_SCAN_BYTES = 4096` 内剥离同行 detector 三元组；`classify_char_mention`
   先剥 alias 再判断「正文是否真的提到该字」。超界或无法识别一律 fail-open，按正文处理。
4. content/caption 平面互斥：单汉字查询时 content 平面附加
   `Not(Leaf(SourceImageSemantic = "1"))`（`single_cjk_content_filter`），同一 semantic 段只在
   caption 平面计一次；用户 filter 节点数不足以追加时保留用户 filter（fail-open 仅作用于互斥）。
   caption 平面中 alias-only 行不再贡献 `Body` evidence，`semantic_caption` 只在真实 caption 时置位。
5. 候选窗放大：`SINGLE_CJK_PLANE_FETCH_FACTOR = 8`，单汉字查询两个平面按
   `top_k * 8`（受 `ps_ipc::MAX_TOP_K` 上限）取候选后再折叠重排，避免一整段 ASR 转录
   打满窗口、把排在 segment 第 40 位的真实照片挤出。
6. 诊断：`PS_QUERY_TRACE` 打开时输出 tier 直方图（<= 200 行）与逐行证据标签（<= 8 行），
   默认关闭且不分配。

验证（工作区，HEAD `83561de` + 本轮改动）：

| 命令 | 结果 |
|---|---|
| `cargo test -p ps-engine single_cjk_` | 36 passed |
| `cargo test -p ps-engine -p ps-search -p ps-model` | ps-engine 1248、ps-search 183、ps-model 82 及全部集成用例均 0 failed |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 通过 |

索引影响：无 schema 字段增删，无 `CODEC_VERSION` 变更，现有 staging 索引可直接沿用，不需要重索引。
待办：重建 staging 二进制后按验收条件做 E2E 复核（`狗` / `猫` / `操` / `--ext jpg`，记录 p50/p95）。

### 收尾实施记录（2026-11-20，release gate）

首轮实施后现场仍有两类残留噪声（ASR `狗` 仍能占 caption tier、L1 概念行污染正文），
逐层排查确认还有三条独立根因，本轮全部修掉：

1. **证据归因必须与查询字段一致**（`crates/ps-search/src/tantivy_backend.rs`）。
   `match_evidence_fields` 原先无条件检查 stored 的 name/path/extension：content 平面请求只搜
   Body/Ocr/Section，但 segment 文档里带着文件名副本，于是 ASR 行被标成 `[名称]`，既误导用户，
   也让 timed 降权拿不到正确证据。现新增 `fuzzy_fields()` 作为唯一权威字段集，
   `match_evidence_fields(..., allowed)` 按 `search_fields` 逐个 gate，兜底顺序改为
   Body → Section → 空，不再无条件 push Body。
2. **timed 判定必须是行级**（`crates/ps-engine/src/lib.rs` `content_timed_only_parents`）。
   旧实现把一个 `.mp4` 的 `Name`/`Path` 兄弟行当成“非 timed”证据，直接清掉整部视频的降权证明。
   现只有命中 `Body`/`Ocr`/`Section` 的行才登记父对象；`Ocr`（内嵌帧文字）是视觉证据，直接否决；
   sidecar 逐行证明；扩展名证明只收纯文本行；一次有界 `semantic_source_ids` 探针否决关键帧 caption。
   任何不可证明的情况（sidecar 缺失/损坏、探针预算耗尽、探针失败）一律 fail-open，不猜测降权。
3. **timed 容器缺 segment map 时不得把整段正文当 caption**（`crates/ps-engine/src/lib.rs` `caption_marks`）。
   有界正文探测在旧索引（无 sidecar）上会把 ASR 里的 `狗` 读成 caption，把 caption tier 让给语音。
   现仅对 timed 容器 fail-closed，照片与非 timed 文件保留整段正文兜底（那里的正文按构造就是 caption）。

顺带修掉一处真实崩溃风险：`contains_ci` 原先用 `&haystack[..min(len, 4096)]` 硬切，4096 落在
3 字节汉字中间必然 panic（深中文目录 + OCR 文本会稳定触发）。现改为 `evidence_scan_window`
按 UTF-8 边界向下取整，窗口语义不变，另补两条边界单测。

验证：

| 命令 | 结果 |
|---|---|
| `cargo test -p ps-search --lib` | 186 passed（新增 2 条边界单测） |
| `cargo test -p ps-engine` | 1249 passed |
| `cargo test --workspace` | 全绿，日志 `_tmp/logs/workspace-test-2026-11-20.log` |
| `cargo fmt --all -- --check` / `cargo check --workspace --all-targets` | 通过 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 通过 |

staging E2E（后端 2026-11-20 18:14 构建，基线索引 object 141,140 / content 1,292,976）：

| 查询 | 结果 |
|---|---|
| `search 狗 --top-k 12` | ASR 成人视频全部消失；前 3 名为真实狗照片；证据显示为真实 caption `[正文]` |
| `search 猫 --top-k 8` | 前 2 名为真实猫照片，其余画面确有猫 |
| `search 狗 --top-k 10 --ext jpg` | 无 ASR 行，真实狗照前排 |
| trace | `ct_veto_hit=160`、`ct_veto_semantic=0`、`cap_body_probe=180` |

索引影响：**未改 schema、未改 `CODEC_VERSION`，staging 基线索引沿用，无需重索引。**
逐行审计记录：`_tmp/audit/ps-single-hanzi/2026-11-20.md`。

## KI-2026-11-20-03 — L1 概念别名行进入可搜索正文，检测误报（hand→`dog 0.82`）直接污染单汉字检索

- 严重性：P2（检索质量；与 KI-2026-11-20-02 同一查询形态下的用户可见噪声）
- 发现时间：2026-11-20 18:19 CST（staging `HEAD ef888a2` + 工作区改动，`ps.exe config.toml search 狗 --top-k 12`）
- 状态：**已修复（2026-11-20，commit `bfed82d`）**，staging 真实索引复核通过；未改索引结构，无需重索引。

### 现象

`狗` 查询第 2 名 `35-13.jpg`（游戏图标素材，重复 3 份）正文为：

```
[正文] "dog 狗 0.82 画面主体为一只佩戴着金色戒指的手，手指自然弯曲，姿态放松……"
```

图像内容与狗无关，但这一行 L1 概念别名本身命中了查询词；`--top-k 12` 里至少有 6 条属于同类：
`14.jpg`（模糊剪影）、`67-13.jpg`（持短刀人物）、`emoji_1f3ca.png`（游泳者）、
`20171125_020838676_iOS.jpg`（小男孩与白色圆环）、`20210901_074447477_iOS.png`（文档截图）、
`20190306_000533448_iOS.jpg`（聊天截图）。

真实狗照片（`Z:\OneDrive\图片\偶们家可爱的狗狗~\0710_153556.jpg`、`0728_135130.jpg`）同时也在前排，
所以这不是排序错误，而是**候选集里混入了与画面无关的概念命中**。

### 根因线索（待代码确认）

- `crates/ps-engine/src/indexer.rs:211` `photo_lane_segments` 把 L1 概念别名与 L2 caption 写进同一个可搜索 body 段；
- `crates/ps-engine/src/indexer.rs:529` 的 `det_conf` 门槛决定哪些检测结果进入可搜索概念段；
- 因此只要检测器输出 `dog 0.82`，即使画面里没有狗，该行也会让对象在 `狗` 查询下以 BODY 证据进入候选。
- 需先确认 `dog 0.82` 是 PicoDet 真实误检，还是 COCO-80 类别映射/阈值读取错误
  （一只戴戒指的手被判成 `dog 0.82` 偏高，倾向后者）。

### 待办（未实现）

1. 对上述 6 个对象复算 L1，打印检测类别与分数，确认「误检」还是「映射错误」；
2. 若为阈值过低：把「可搜索概念段门槛」与「ledger 写入门槛」分离；
3. 若为映射错误：修 `ps-model::det` 类别表；若需重跑 L1 平面（写 index），必须先向用户报告再动手。

### 修复记录（2026-11-20）

结论：`dog 0.82` 是 PicoDet 真实误检**进入可搜索正文**后的表现，不是查询侧排序错误，也不是类别表映射错误。
别名行本身无害（权重 `SEMANTIC_ALIAS_WEIGHT=0.3`），真正的问题是**单汉字请求下父对象的 caption 分档判定**：
照片父对象为了判断「有没有真实 caption」，会解码 segment map（block 上限约 1.2 MiB、4096 条线性 `find`），
`MAX_CAPTION_ALIAS_PROBES=64` 预算耗尽后采取 fail-open（保留 caption tier）。
于是 `dog 狗 0.82 <与该图无关的散文>` 这种「别名行 + 别人的 prose」被当成 caption，获得 `SEMANTIC_CAPTION_WEIGHT=1.4`，
压过真正的小狗照片。

修法（`crates/ps-engine/src/lib.rs`，`caption_marks` / `content_noise_parents` / `content_best_segments` 三处）：

1. 照片（非 timed 扩展名）不再解码 segment map，直接走 `caption_body_demoted`（一次 ≤64 KiB body 读），
   `maps[parent] = None`；时间容器（mp4/mkv/mp3 等，`.ts` 排除）仍走 map，因为其 body 同时含 ASR 文本。
2. 预算耗尽改为 **fail-closed**：map 预算耗尽 → 不进入 caption tier；read/segment 预算耗尽 → 视为噪声。
   解码与 I/O 错误仍 fail-open（保持原有「只降级可证明的噪声」语义）。
3. 新增 trace 标记 `cap_budget_map` / `cap_budget_body` / `cap_budget_seg` / `content_budget_map`，便于后续归因。

验证：

| 检查 | 结果 |
|---|---|
| 新增单测 `caption_marks_photo_body_demotes_uat_alias_plus_unrelated_prose` | 通过（噪声行不得获 caption tier，真实 caption 保留） |
| `cargo test -p ps-engine --lib -- caption content_best content_noise` | 54 passed / 0 failed |
| `cargo test -p ps-engine --lib` | 1250 passed（`duplicate_relation_filter_hard_cut` 并行负载下 1 次超时，单独重跑 0.62s 通过，认定并行 flake，另案记录） |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | 0 warning |
| `cargo test --workspace` | 全绿 |
| `cargo xtask coverage` | 通过，lines 70763/78954 = 89.63% |
| staging E2E `狗` top-12（generation 45417） | #1 为真实小狗照片（snippet 含「黑色小狗」），#2–#12 全部为真实正文提及；原噪声 `35-13.jpg`、`14.jpg` 已跌出 top-40 |
| staging E2E `猫` top-12 | 全部实义命中（汤姆猫/橘猫/黑猫等），噪声未出现 |

残留观察（非本 KI 范围）：top-40 内仍有像素风小狗游戏图标，其正文本身即「像素风格小狗」，属真实提及，
不属别名噪声；若后续需要，可在 rerank 增加素材/图标类降档规则。

索引影响：**未改 schema、未改 `CODEC_VERSION`，staging 基线索引沿用，无需重索引。**
逐行审计记录：`_tmp/audit/ps-single-hanzi/2026-11-20.md`。

## KI-2026-11-20-04 — 单汉字查询 top-K 非单调：候选池按 `top_k × 8` 抓取，K 越小返回条数越少

- 严重性：P2（一致性/可观测；GUI 默认 `topK=50` 起翻页，暂不影响分页前缀）
- 发现时间：2026-11-20 23:50 CST（staging 当前实例，generation=45417，`ps.exe config.toml search 狗 --top-k N`）
- 状态：**已修复（2026-11-21）**。方案 1（候选池与 K 解耦）已实施。

### 现象

同一查询、同一索引，`--top-k` 越小返回条数反而越少：

| `--top-k` | `n=` | 候选池（`top_k × SINGLE_CJK_PLANE_FETCH_FACTOR=8`） |
|---|---|---|
| 6 | 4 | 48 |
| 12 | 12 | 96 |
| 20 | 20 | 160 |

### 根因

- `crates/ps-engine/src/lib.rs:6674` / `:6700`：单汉字路径的 content 平面与 semantic 平面都把
  `request.top_k` 放大为 `top_k × SINGLE_CJK_PLANE_FETCH_FACTOR`（常量见 `lib.rs:261`）。
- rerank 之后再套用绝对 `SINGLE_CJK_FLOOR=0.55`（`rerank.rs:78`）等分档；候选池小的时候，
  过 floor 的条目不足 K 条，于是 `n < K`。
- 因此结果集不是「更大的 K 的结果集的前缀」：K=6 的 4 条虽被 K=20 覆盖，但 K=6 本应能给出 6 条。

### 影响

- CLI/脚本按小 K 请求会低估命中文档数；与「提示总数 + 下拉延迟加载」的设计口径不一致。
- GUI 目前 `DefaultTopK=50`、`MinTopK=50`（`apps/ps-gui-native/MainWindow.cpp:439`），翻页只增大 K，
  故排序前缀稳定，用户侧暂不可见。

### 修复方向（待决策）

1. 候选池与请求 K 解耦：`fetch = max(top_k, POOL_BASE) × factor`（例如 `POOL_BASE=200`），
   保证任何 `top_k ≤ POOL_BASE` 的请求都建立在同一候选池上，结果单调。
2. 或把 floor 改成相对 top-1 的比例，并在返回体中附带 `candidate_total`，让 GUI 的总数提示有确定口径。
3. 修复后需验证：同一查询对 K∈{6,12,20,50} 返回的集合单调递增，且 p95 延迟不回归。

### 验收要点

```text
for k1 < k2: results(k1) ⊆ results(k2) 且顺序一致（前缀性质）
n == min(k, 通过 floor 的候选数)，且该候选数与 k 无关
```

### 实施记录（2026-11-21）

**改动**：`crates/ps-engine/src/lib.rs`

- 新增 `SINGLE_CJK_POOL_BASE = 800`，语义为「默认 `fold_fetch_multiplier = 4` × 200 行用户 K」。
- 新增 `Engine::single_cjk_plane_fetch(fetch)`：
  `fetch == 0 -> 0`；否则 `max(fetch, 800) * 8`，饱和后 `.min(ps_ipc::MAX_TOP_K)`。
- content 平面与 semantic 平面的单汉字抓取都改为调用该 helper；非单汉字查询仍取原 `top_k`。
- 未修改索引结构、持久化格式与 IPC 协议，**不需要重索引**。

**边界覆盖**：`0 -> 0`；`1 -> 6400`；`800 -> 6400`；`801 -> 6408`；`MAX_TOP_K/8+1 -> MAX_TOP_K`；`usize::MAX -> MAX_TOP_K`。

**测试**：

- `single_cjk_plane_fetch_is_bounded_and_k_independent`
- `single_cjk_candidate_pool_does_not_scale_with_top_k`：12 父 x 50 段，K=2/6/12 结果必须逐级前缀扩展（旧实现 K=6 只覆盖 4 个父）。
- `cargo test -p ps-engine --lib -- single_cjk`：38 passed / 0 failed。
- `cargo test --workspace --no-fail-fast`：exit 0，全部通过。
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`：clean。

**逐行审计**：`_tmp/audit/engine/ki-04-single-cjk-pool.md`。

### Staging 验收（2026-11-21，generation=45418）

构建 `Build-Staging.ps1 -Configuration Release`，以 `Run-Staging.ps1 -SkipRoots` 启动，
沿用既有索引（object=141140，content=1292976，pending=0，heavy=0，模型 ready 6/6），**未重索引**。

| `--top-k` | `n=` | 前缀一致 |
|---|---|---|
| 6 | 6 | 基准 |
| 12 | 12 | 是 |
| 20 | 20 | 是 |
| 50 | 50 | 是 |

延迟（3 次中位，含 `ps.exe` 进程冷启动 + IPC）：

| 查询 | 中位 | 备注 |
|---|---|---|
| 狗 | 182.5 ms | 单汉字，6400 行共享池 |
| 猫 | 191.2 ms | 单汉字 |
| 狗狗 | 84.3 ms | 双汉字基准 |
| dog | 52.3 ms | ASCII 基准 |

单汉字比双汉字多约 100 ms，来自候选池扩大与 caption 探测；GUI 走常驻 `personal-queryd`，
键入延迟低于该冷启动测量。K=50 的 p95（含冷启动）为 261.6 ms。

**剩余风险**：若后续把 `fold_fetch_multiplier` 调大，`K > 800` 时池会随 K 增长但仍单调；
需要更宽共享窗口时只调 `SINGLE_CJK_POOL_BASE` 即可，无结构变更。
## KI-2026-11-21-01 — 重复删除确认框使用原生 MessageBox

- 严重性：P3（观感与 UI 线程占用；动作对象本身正确）
- 发现时间：2026-11-21 CST
- 状态：**已修复（2026-11-21，commit a65979e）**

**现象**：重复文件「删除其他副本 / 删除全部（包括当前文件）」的确认是一个原生 `MessageBoxW`。它既不符合 WinUI 视觉，又在 UI 线程上开了一层嵌套模态循环。

**修复**：

- `MainWindow::ShowDuplicateConfirmDialog`：改为 `ContentDialog`（`PrimaryButtonText=移入回收站`、`CloseButtonText=取消`、`DefaultButton=Close`）。正文包在 `ScrollViewer`（`MaxHeight=260`，纵向 Auto、横向 Disabled）；正文长度仍由 `PlanFileOperation` 与 4000 字符上限双重约束，截断时避免切断代理对。
- `MainWindow::QueueDuplicateTargets`：确认与免确认两条路径汇入唯一入队点，队列繁忙时状态条提示。
- `duplicateConfirmInFlight`：一次只允许一个确认框；`PostToUi` 回调先判 `implementation` 是否已随宿主析构清空，再复位标志。
- 确认框显示前 `ShowWindow/SetForegroundWindow` 宿主，避免失焦隐藏导致无主模态。

**无人值守验收（2026-11-21，staging Release，`-SkipRoots` 沿用既有索引，object=141140 / content=1292976）**：

`gui-latency.log` 序列：

| phase | detail | 含义 |
|---|---:|---|
| `dupself.fire` | 5 | 第一次走批量动词，census 未到 |
| `dupself.refused` | 27 | 可恢复的 census 拒绝 |
| `dupself.confirm.shown` | 4 | census 到后弹出对话框，4 个目标 |
| `dupself.confirm.close` | 0 | 1500 ms 后 `Hide()`，等价于用户取消 |
| `dupself.confirm.result` | 0 | 完成回调回到 UI 线程，`confirmed=false`，标志复位 |
| `dupself.confirm.queue` | — | 未出现：取消不入队 |

同窗口 `daemon.log` 无 `recycle`/`delete` 行，确认未触碰任何文件。

**新增诊断开关**：`OMNIREPERE_GUI_DUPSELF_CONFIRM=1`（配合 `OMNIREPERE_GUI_DUPSELF=<polls>`）。与旧 dry-run 的区别只在停止位置：旧模式停在 planner，新模式停在对话框，且 `QueueDuplicateTargets` 只记 `dupself.confirm.queue`、永不入队。

**代码参考**：`apps/ps-gui-native/MainWindow.cpp`（`ShowDuplicateConfirmDialog`、`QueueDuplicateTargets`、`StartDuplicateSelfTest`）、`apps/ps-gui-native/MainWindow.h`。

---

## KI-2026-11-21-02 — 展开卡片中的删除失败没有可见反馈

- 严重性：P2（用户可见，破坏"操作必有回应"）
- 发现时间：2026-11-21 CST
- 状态：**已修复（2026-11-21，新增 ToastHost overlay）**

**现象**：重复文件删除（以及确认框无法显示、队列繁忙、只读卷）的失败原因只写 StatusText。该行位于搜索框下方，由 RenderStatus 按后台索引状态周期性重写，因此提示常在一帧内被覆盖；展开卡片形态下用户看不到删除为什么失败。

**修复**：

- MainWindow.xaml：新增 ToastHost overlay（Border，根 RootGrid 底部居中，MaxWidth=520、Margin=0,0,0,14、CornerRadius=8、IsHitTestVisible=False），内部 ToastRail（3 px 强调条）、ToastIcon（E783 失败 / E73E 成功）、ToastText（13 px，最多 2 行，省略号截断）。不新增任何 RowDefinition，ApplyWindowBounds 的高度表不受影响。
- MainWindow.cpp：新增 ShowToast / HideToast / EnsureToastBrushes，ToastVisibleMs = 5000；新提示以 Stop()+Start() 重启倒计时（newest wins），不会出现两条重叠提示互相撤销。
- EnsureToastBrushes 与 EnsureHighlightBrushes 同源配色：红色 = 失败（#C42B1C / 深色 #FF6B6B），蓝色 = 成功（#0078D4 / 深色 #4CC2FF）。
- pill 形态没有页脚可浮动：ShowToast 回退到原有 ShowStatus（含托盘气泡）；SetLauncherChrome(false) 收起卡片时调用 HideToast()，避免提示压在搜索框上；HideLauncher 收起窗口时同样丢弃提示。
- 调用点替换：只读卷、队列繁忙、确认框四处失败路径、删除成功与失败；ShellErrorKind::Cancelled 继续静默（用户自己取消不回报为错误）。

**未采用**：把提示写进状态行并延长显示时长。状态行是索引状态的固定投影，与其争夺会让两处信息互相覆盖。

**剩余风险**：高对比度主题下代码设置的强调色不走系统色（与既有 EnsureHighlightBrushes 行为一致，未在本轮扩大改动范围）。

**代码参考**：apps/ps-gui-native/MainWindow.xaml（ToastHost）、apps/ps-gui-native/MainWindow.cpp（ShowToast、HideToast、EnsureToastBrushes、DuplicateDeleteWorker、SetLauncherChrome、HideLauncher）、apps/ps-gui-native/MainWindow.h。

---

## KI-2026-11-21-03 — `queryd` 在持续查询负载下驻留内存抬升到 ~390 MB WS（已观测到平台期）

- 严重性：P3（有界，不影响正确性；影响常驻内存预算与审计口径）
- 发现时间：2026-11-21 07:25 CST，staging Release（`object_docs=141140` / `content_docs=1292976`）
- 状态：**已记录，未改代码**

**现象**（同一进程 PID 45228，逐段采样）：

| 阶段 | Working Set | Private |
|---|---:|---:|
| 真空闲（重启后未查询） | 88.6 MB | 75.1 MB |
| 约 200 次 `search` 之后 | 226.7 MB | 190.2 MB |
| 再 100 次（累计 300） | 390.4 MB | 350.2 MB |
| 再 200 次（累计 500） | 392.2 MB | 351.9 MB |

100 次追加查询后即进入 350.1–351.9 MB 的平台期，之后 400 次查询只增长 1.7 MB，**判定为有界，不是泄漏**。

**排查结论**：三处查询侧缓存均为硬上限，未被突破——`query_cache` 256 条 / 8 MiB（`crates/ps-engine/src/query_cache.rs:22-26`）、`embed_cache` 512 / 8 MiB（`crates/ps-engine/src/embed_cache.rs:40-42`）、`decoded_meta` 512 / 8 MiB（`crates/ps-engine/src/decoded_meta.rs:30-32`）。因此抬升来自堆分配器 arena 扩张与索引 mmap 页预热，而非缓存越界。

**建议（后续批次）**：

1. 长跑 10,000 次查询确认平台期稳定，并记录 `Private` 是否随 `top_k` 上升。
2. 评估查询侧缓存预算可配置（如 `queryd.cache_mib`），使低配机器能压低驻留。
3. 若平台期仍高于 400 MB，考虑查询结束后主动归还 arena（Windows 下无 `malloc_trim` 等价物，需评估 `HeapSetInformation` 的适用性）。

**数据**：`_tmp/uat/probe-20261121/queryd-growth.txt`

---

## 2026-11-21 结案复核 — KI-2026-11-01-15 / KI-2026-11-02-16 / KI-2026-11-02-17

复核时间：2026-11-21 CST。方式：现行 staging 构建（commit `6ebcaa2`）落盘日志 + `ps.exe config.toml doctor` 只读查询；未改 production code。

### KI-2026-11-01-15 — 结案：前提不成立，无行动

实测（`data/logs/indexd.log` 全量 UTF-8 解析）：

- `save metas` 共 **188** 次，时间跨度 `2026-11-17T21:38:44Z → 2026-11-21T01:35:02Z` = **75.94 h**。
- 平均 **0.041 次/min**；按分钟聚合的峰值是 `2026-11-17T23:24` 的 **18 次**，其后 `23:19=16`、`2026-11-18T08:03=14`、`23:20=10`、`2026-11-18T10:09=7`。
- 原始记录的 8–42 次/min 只出现在 2026-11-01 首轮索引的极短窗口（23:15 / 23:40 等少数分钟），不是持续态；此后 76 小时内没有任何一分钟超过 18 次。

结论：**“索引期提交频率持续过高”的前提不成立，条目关闭，不做时间窗节流。** 实施节流只会拉长提交间隔、放大崩溃回放窗口，且无证据表明能改善 p95。若再次出现 p95 抖动，应以“当分钟提交数 + merge/GC”作为独立观察项重新取证。

### KI-2026-11-02-16 — 结案：`object_docs` 塌陷归因为 rescan 清窗 + 双实例串写（均已消除）

代码级归因：

- `crates/ps-engine/src/lib.rs:5757` `rescan_all()` 重建开始时先调用 `coordinator.backend().delete_all_documents()`（`:5764`），对 object 与 content 两个平面**原子清空**，再逐 root 清 state 行并 arm reconcile。
- 该窗口内 `doctor` / `stats()` 采样读到清空后的近 0 值（历史记录 `object_docs=2`、`files=0`），而 content 平面因批次到达先后仍保留旧值 —— 与 2026-11-02 04:01–06:08 的观测形态一致。
- 第二条同样成立的路径是 `KI-2026-11-08-03` 的**双 daemon 实例串写**（第二实例复用首实例 indexd 端点），已于 2026-11-18 修复并复验隔离。

已修项：

1. `source_parked_offline()` 停放窗口：瞬时离线不再消费 `reconcile_requested` / `pending.overflow`。
2. `needs_reconcile()` 停放期间返回 `false` 且不消费 flag；`reconcile()` 停放检查前置。
3. doctor `files` 口径：未完成普查显示 `expected=unknown`，不再打印 `files=0 / expected=0`。
4. 分阶段进度：`heavy_done` / `heavy_pending` / `heavy_in_flight` 独立分母（本条原第 3 项关闭）。

现行 staging 复核（2026-11-21，commit `6ebcaa2`）：

```
roots n=6 ... 全部 offline=no
index paused=false object_docs=141141 content_docs=1292978 pending=0 heavy=0 heavy_in_flight=0
heavy_done=20558 census_settled=true parse_failures=319 extract_errors_session=0 sample_backfill=done
scan expected_total=141280 skipped_total=144
#6 files=15500 expected=15636 | #9 124906/124906 | #10 13/13 | #11 687/695 | #12 5/5 | #13 25/25
```

状态自洽：无塌陷、无 offline、无未结 reconcile。

**仍未验证的一项**：真实 UNC 物理断连（拔线/NAS 掉电）下的停放与恢复复测未做。当前只在“路径不可访问”的既有日志形态与代码路径上完成归因；为避免破坏压测索引不做真实断连实验。该项作为独立实验单列，不计入本条缺陷。

### KI-2026-11-02-17 — 结案：生命周期日志已全链路落盘验证

原始缺口是“llama-server 进程消失但日志无 unload/exit 记录”。现行构建实测（`data/logs/indexd.log`，2026-11-21 UTC；触发：向 scanprobe 根复制一张 2,393,766 B JPG）：

```
2026-11-21T01:34:53.136380Z  INFO ps_engine: heavy model plane opened l2_clip=true
2026-11-21T01:34:59.441498Z  INFO ps_engine: vlm session spawned engine="llama-server" data_dir=.../Release/data
2026-11-21T01:36:02.831163Z  INFO ps_engine: heavy model plane unloaded; releasing shared vlm session had_plane=true
2026-11-21T01:36:02.990202Z  INFO ps_engine: vlm session stop requested (idempotent) had_session=true
2026-11-21T01:36:02.990454Z  INFO ps_engine::heavy: heavy sessions unloaded after idle ttl (queue empty)
```

- 开面 → 卸载 = **69.7 s**，与 `unload_idle_seconds=60` + tick 粒度一致；`llama-server` 子进程已退出。
- 作业落盘：`object_docs 141140→141141`、`content_docs 1292976→1292978`、`heavy_done 20557→20558`、`generations object=45436 content=44814`。
- 去重生效：`search ki17-probe` 返回 `duplicates=1 group=d9be679b…819f1f`，`also=IMG_20160404_105058337.jpg@E:\Pictures\...`。

剩余三项均为**测量口径**，不是 production code 缺口，随本条一并关闭：

1. `heavy-cumulative.csv` 时间戳停滞来自外部采样脚本只写累计起点；引擎侧 `heavy_done` 走 `DurableCountSnapshot`（TTL 10 s），口径是“最多滞后 10 s”。
2. 资源采样对消失 PID 标注 `exited` 属脚本口径。
3. indexd 全模型退出后空闲 Private ≈1.37 GB 属独立分配器级审计，见 KI-2026-11-16-06 / KI-2026-11-02-22。

### 本轮复核附带动作

- `ps-engine` 覆盖率 **92.20% 行 / 92.54% region / 83.03% 函数**，未达 AGENTS §5.1 的 100%；按 beta 豁免决定在 UAT 报告如实披露并列出低覆盖文件。
- 磁盘：删除 `_tmp/target/debug/incremental`（2.21 GB）与已通过测试的残留 `_tmp/tests/ps-engine`（1.68 GB）+ `ps-engine-dupplane`（0.19 GB）；`target/debug` 本体保留为增量编译缓存。
---

## KI-2026-11-21-04 — 未启用（lane 关闭）的模型车道被显示为“未就绪/工件缺失”

- 严重性：P1（用户可见状态误导：设置页把“按策略关闭”报成“工件缺失”）
- 发现时间：2026-11-21 10:20 CST
- 状态：**已修复（2026-11-21，wire protocol minor 38）**
- 现象：打包版 `config.toml` 默认 `l2 = false`、`l2_clip = false`；设置页与 `ps models` 把 CLIP/VLM 显示为“未就绪 / 工件缺失”，用户无法区分“模型文件不存在”和“车道按配置未启用”。
- 根因：`ModelLaneStatus` 只有 `ready: bool` + `detail: String`，协议没有承载“车道是否启用”这一维度；引擎把关闭的车道折叠成 `ready=false`，前端据此渲染成缺失。
- 影响：发布制品首次启动即显示“模型缺失”，误导读用户重新下载模型；不影响索引与查询本身。
- 修复方向：`ModelLaneStatus` 新增 `enabled: bool`，wire 顺序固定为 `ready`, `enabled`, `detail`，以 PHASE 38 作为引入版本；解码端按 minor 版本兼容（v37 及以下缺省 `enabled = true`）。
- 验收要点：
  - 打包版（`l2=false`、`l2_clip=false`）`ps models` 输出 `models ready 4/6（未启用 2）`，CLIP/VLM 行显示 `disabled … 未启用（可在设置开启）`。
  - staging 全量开启时输出 `models ready 6/6`，不出现“未启用”行。
  - v37 客户端解码不 panic，按 `enabled = true` 处理。
- 代码参考：`crates/ps-ipc/src/messages.rs`（`ModelLaneStatus.enabled`）、`crates/ps-ipc/src/codec.rs`（`PROTOCOL_MINOR = 38`）、`crates/ps-engine/src/lib.rs`（`model_lane_status` / `model_status`）、`apps/ps-cli/src/main.rs`（`format_model_status`）、`apps/ps-gui-native/ipc/SearchClient.cpp`（按 minor 解码）、`apps/ps-gui-native/SettingsWindow.cpp`（汇总行“就绪 N/M，未启用 K”）。
- 验证记录：`cargo test -p ps-cli` 54 passed；`cargo test -p ps-engine --lib model_lane_status model_status` 2 passed；`cargo test -p ps-ipc --all-targets` 111 + 4 passed（wire golden 已重生成）；`cargo clippy --workspace --all-targets --all-features -- -D warnings` 通过；staging `ps models` → `ready 6/6`；打包版 `ps models` → `ready 4/6（未启用 2）`。
- 制品说明：该修复不改索引结构，无需重索引；旧索引可直接沿用。


---

## KI-2026-11-21-05 — dup plane 固定 `*.tmp` 名导致并发发布失败

- 严重性：P2（去重镜像可能停在旧 revision，折叠结果滞后直到下一次成功发布）
- 发现时间：2026-11-21 14:05 CST
- 状态：**已修复（2026-11-21）**
- 现象：`ps-engine` 并行全量测试中出现 `dup plane rename failed: os error 2`，该次指针翻转被丢弃。
- 根因：`publish_bounded` 把临时文件名固定为 `<target>.bin.tmp` / `psdup-current.json.tmp`。10 s 维护
  tick 与显式 publish 可能同时对同一 target 写入：先完成的一侧 rename 走了文件，另一侧的 rename 找不到
  源路径，返回 `os error 2`，整次发布失败。
- 修复：`write_atomic(target, bytes)` 内部用 `temp_path_for(target)` 生成 `<target>.<seq>.tmp`，
  `seq` 来自进程内 `AtomicU64`（`TEMP_SEQ`），并发写入者不再共享 temp 路径；rename 仍是唯一共享步骤，
  仍是同目录同卷的原子替换。
- 有界性：唯一 temp 名会让崩溃残留无人复用，因此在 `prune()` 首行加入 `sweep_stale_temps(dir)`：
  只处理 `*.tmp`，mtime 年龄 ≥ `TEMP_FILE_MAX_AGE_SECS = 600` 才删除（未来时间戳不删），删除失败只记
  `tracing::debug!`。因此镜像目录的临时文件数有上界（进程内并发写入数 + 10 分钟内残留）。
- 测试（`dupplane/tests.rs`，+5）：陈旧 temp 被回收；新鲜 temp 保留；未来时间戳保留；目录缺失不报错；
  无法删除的 temp 不影响 prune。
- 代码参考：`crates/ps-engine/src/dupplane.rs`（`TEMP_SEQ`、`TEMP_FILE_MAX_AGE_SECS`、`write_atomic`、
  `temp_path_for`、`sweep_stale_temps`）、`crates/ps-engine/src/dupplane/tests.rs`。
- 制品说明：不改索引结构，不需要重索引。

---

## KI-2026-11-21-06 — 查询缓存签名未包含 duplicate plane revision

- 严重性：P2（用户可见：折叠结果可能返回陈旧列表）
- 发现时间：2026-11-21 14:05 CST
- 状态：**已修复（2026-11-21）**
- 现象：duplicate plane 发布后，同一查询在 TTL 内仍返回发布前的折叠结果（缺 `duplicates` / `also`）。
- 根因：`query_cache::Signature` 只有 `(object_generation, content_generation, bge_epoch, clip_image_epoch)`。
  折叠发生在查询路径上，dup 发布既不动 object/content 代数也不动向量 epoch，因此签名不变，缓存条目被
  错误地判为有效。
- 修复：签名扩为五元组，第五项为 `Engine::dup_published`（本进程最近一次成功发布的 revision）。
  `plane_signature()` 直接读取该原子值，任何一次成功发布都会让全部缓存条目失效。
- 测试：`query_cache` 13 例（含「dup revision 变化即 miss」）；`cargo test -p ps-engine --lib` 1268 passed。
- 代码参考：`crates/ps-engine/src/query_cache.rs`（`Signature`）、`crates/ps-engine/src/lib.rs:7962`
  （`plane_signature`）。
- 制品说明：不改索引结构，不需要重索引。

---

## KI-2026-11-21-07 — 打包布局守卫空转导致超大错误归档未拦截

- 严重性：P2（构建工具缺陷：可产出把 `data/` 索引与 `models/` 一并装入的 1.9 GB 应用包，且无人察觉）
- 发现时间：2026-11-21 17:20 CST
- 状态：**已修复（2026-11-21，commit `6908e23`）**
- 现象：用户收到 `1.9 GB` 的应用 zip，质疑模型是否被打进制品。复核后确认该体积来自旧打包方式：
  整个 staging `Release` 目录被压缩，含 `data/`（2.23 GB 压测索引）与 `models/`（junction 到 1.3 GB 模型库）。
- 根因（两个叠加）：
  1. `Assert-ZipLayout` 用 `$_ -match '(^|/)models/'` 等正斜杠模式匹配条目名，但 `Compress-Archive`
     在 Windows 上写出的是反斜杠分隔符（`OmniRepere\models\...`）。所有模式都不命中，守卫在
     每一次打包中都是空转，任何意外载荷都会被静默接受。
  2. 没有体积上限。即便布局检查修复，一个没有新增顶层目录但体积膨胀的载荷（重复 runtime 树、
     误跟 junction、混入崩溃转储）也无人拦截。
- 修复：
  - `Assert-ZipLayout` 先把条目名 `.Replace('\', '/')` 归一化，使正斜杠匹配真正生效（`Package.ps1:227`）。
  - 新增 `Assert-ZipSize`：application 变体解压上限 700 MB、压缩上限 300 MB（beta 实测 261.86 MB /
    96.21 MB）；models 与全量包豁免，其载荷以 `MODEL_BOM.json` 为准。
  - 新增 `-SelfCheck` 模式（`Assert-PackageSelfCheck`），用合成 zip 跑 6 项守卫回归：app 不含 models、
    app 含 models 被拒、app 含 data 被拒、models 根正确、models 无根被拒、超体积被拒。
- 测试：`Package.ps1 -SelfCheck` → `package selftest: 6 checks passed`（`_tmp/uat/package_selfcheck.log`）；
  完整打包 `EXIT=0`，application 96.21 MB / 261.86 MB、models 1043.77 MB / 1288.9 MB 两变体均通过
  （`_tmp/uat/package_2026-11-21.log`）。
- 制品说明：纯构建工具改动，不影响二进制与索引结构，无需重索引。

- 追加修复（2026-11-21 20:10 CST）：模型包曾把 `MODEL_BOM.json` 一并复制到 zip 根，覆盖到已有安装目录时会与其他发布文档冲突。
  现在 BOM 只随应用包发布；`Assert-ZipLayout` 的 models 变体除 `MODELS-README.txt` 外拒绝任何根级文档，
  `-SelfCheck` 增加第 7 项（模型包重复 BOM 必须被拒绝）。当前制品：
  应用包 311 文件 / 274,569,304 B（zip 103,518,382 B），模型包 70 文件 / 1,351,505,755 B（zip 1,088,722,697 B），
  逐文件 `bytes + sha256` 校验通过。
---

## KI-2026-11-21-08 — launcher 子进程死亡后不收敛，绿灯但索引已死

- 严重性：P2（用户可见：界面显示服务在线/绿灯，但索引平面已退出，进度与查询 forever 停在旧状态）
- 发现时间：2026-11-21 18:05 CST
- 状态：**已修复并验证（2026-11-21，提交 a38a412；发布包内实测杀 indexd 后 0.6 s 收敛退出）**
- 现象：干净启动 `personal-searchd.exe config.toml` 得到三元组后，`taskkill /F` 杀掉
  `personal-indexd.exe`，16 秒以上 launcher 仍存活，只剩 `personal-searchd.exe` +
  `personal-queryd.exe`；`data/logs/daemon.log` 没有任何 `background plane exited` / 退出错误行。
  由于 `personal-searchd.sock` 由 queryd 继续服务，连通性探测仍成功，索引平面却已死亡。
- 根因：`main.rs` 用 `filter_map` 把两个 `Child` 从 `ChildPair` 中 `take(kind)` 移出，交给各自
  worker 线程；`supervise_child` 在某个平面退出后调用 `pair.stop_other(kind)`，但 `stop_other`
  只能在共享 map 中找到另一个 `Child`——它早已被另一个线程 `take` 走，`remove` 返回 `None`，
  于是存活平面永远不会被 kill。随后 `main` 的 `worker.join()` 阻塞在存活平面的 `child.wait()`
  上，launcher 永不退出。
- 修复：
  - 删除「把 `Child` 移入线程」的结构；两个 `Child` 始终保留在 `ChildPair` 内，
    由单一监督循环 `supervise_pair` 以 250 ms 周期 `try_wait` 两个句柄。
  - 任一平面退出 → `stop_all()` kill + wait 另一个平面 → launcher 有界返回，并把失败写入
    `daemon.log`（`background plane exited; launcher stopping the pair`）。
  - `ChildPair` 提供 `insert` / `stop` / `stop_all`，不再暴露 `take`，结构上排除同类缺陷。
  - 删除已无用途的 `ProcessKind::other()`，避免 dead-code。
- 测试：`cargo test -p ps-daemon` 17 passed（新增 4 例：两个方向「一个平面死亡必须杀掉另一个且
  10 秒内收敛」、干净退出仍停止兄弟平面、活/缺席句柄轮询返回 `None`）；
  `cargo clippy -p ps-daemon --all-targets -D warnings` 通过；`cargo fmt -p ps-daemon --check` 通过。
- 代码参考：`apps/ps-daemon/src/main.rs`（`ChildPair`、`poll_exit`、`supervise_pair`）。
- 制品说明：仅 launcher 监督逻辑，不改索引结构，不需要重索引。GUI 侧
  `SettingsWindow::ProbeService` 本就要求 queryd 的 `Ping` 与 indexd 的 `IndexStatus` 同时成功才显示
  绿灯，launcher 收敛后 socket 关闭，灯会在下一次 1 Hz 探针变红。

### 发布包验证（2026-11-21 18:56 CST）

- 制品重建自 `24926a0`（工作树干净），包内 `personal-searchd.exe` SHA-256 与构建清单一致
  （`875ad03c…`），应用包 98.72 MB / 311 文件，压缩包内无 `models/`、`data/`。
- 干净解压应用包（不含模型）后启动 `personal-searchd.exe config.toml`：三元组齐起、`ping` 正常；
  `models` 报 `ready 0/6（未启用 2）` 并逐项给出缺失原因，不崩溃；索引 3 个夹具文件后 `doctor` 全绿
  （`object_docs=3 content_docs=3 pending=0 census_settled=true parse_failures=0`），检索 `测试`/`猫`/`冒烟` 命中 3/3。
- `Stop-Process -Force` 杀 `personal-indexd.exe` 后 0.6 s 内 launcher 与 queryd 一并退出，无残留进程；
  `data/logs/daemon.log` 记录 `background plane exited; launcher stopping the pair error=personal-indexd exited with exit code: 0xffffffff`。

---

## KI-2026-11-21-09 — 应用内模型下载未实现，文档曾承诺“设置 → 模型”tab

- 严重性：P2（文档与产品不一致；不影响已装模型包的用户）
- 发现时间：2026-11-21 19:40 CST
- 状态：**已记录（未修改）**；README 与发布方案已按 beta 实际交付形态修正，下载 UI 延后到 1.1.1。
- 现象：`README.md` 的「安装」「模型」两节原写“模型也可稍后从「设置 → 模型」按需下载，两种来源等价”
  以及“下载端点默认 hf-mirror.com，可在同一 tab 修改、支持断点续传与 SHA-256 校验”。
  实际 GUI 的 `SettingsWindow.xaml` 只有「扫描位置 / 排除位置 / 偏好 / 快捷键 / 高级」五个 PivotItem，
  没有模型 tab；代码中也不存在 `ModelDownload` IPC、`download-state.json` 或 `HF_ENDPOINT` 读取。
  模型状态只在「高级 → 诊断输出」里以六车道就绪文本出现。
- 影响：用户若只下载应用包，按 README 指引找不到下载入口；属于发布文档阻断项，已在 beta 发布前修正。
- 根因：发布方案 §5 的下载设计（IPC 契约 → indexd worker → GUI tab）未进入本轮实现，
  但 README 提前按设计稿描述了最终形态。
- 修复方向（1.1.1）：按发布方案实现 `ModelCatalog / ModelStatus / ModelDownload(Start|Cancel|Verify)`
  IPC 与 indexd 下载 worker（Range 续传、SHA-256 校验、原子 rename、bounded 单并发），
  再补 GUI 模型 tab；在此之前文档只承诺模型包。
- 验收要点：断点续传、校验失败不静默放行、并发上限 1、GUI 不持有下载 authority、
  缺失工件不影响文件名/全文检索。
- 本次文档变更：`README.md` 安装段改为“当前 beta 只通过模型包提供权重；应用内下载计划在 1.1.1 提供”；
  「模型」节改为模型包 + 诊断状态说明；删除 `HF_ENDPOINT` 等价说法（代码未读取该变量）。


---

## KI-2026-11-21-10 — VLM caption 回显操作提示词中段片段

- 严重性：P2（检索质量：提示词文本被当作画面描述写入 content body，既产生噪声，也会让「可辨认」这类提示词词命中无关图片）
- 发现时间：2026-11-21 20:05 CST
- 状态：**已修复（2026-11-21，`crates/ps-model/src/vlm.rs`）**
- 现象：真实照片的 caption 以 `可辨认的主体与动作：晾衣架上挂着多色衣物。` 开头；提示词尾部片段也会出现在描述末尾。
  已有的 `full_echo` / `label_echo` 检查只覆盖「整段提示词回显」与「标签回显」，中段短片段会穿过。
- 根因：`sanitize_caption` 只做整段/标签比对，没有把提示词按分句切分后按边缘片段匹配；
  小模型（Qwen3.5-0.8B / 450M 级）在受约束解码时倾向复述当前分句而不是完整模板。
- 修复：
  - 新增 `prompt_clauses`：按 `: ：, ，; ；。` 切分并 `trim`，上限 `MAX_PROMPT_CLAUSES = 64`。
  - 新增 `strip_prompt_clause_residue`：头部循环剥离（最多 `MAX_ECHO_STRIPS` 次，允许模型丢掉「先写」这类指令动词），
    尾部只检查最后 `RESIDUE_EDGE_CHARS = 256` 字符，片段长度 `MIN_PROMPT_RESIDUE_CHARS = 5 .. MAX_PROMPT_RESIDUE_CHARS = 24`，
    且残片超过 `MAX_TRAILING_RESIDUE_CHARS = 32` 时不当作尾部残留（保持 fail-closed 为空）。
  - `clause_boundary_before` 回退到最近分句分隔符，保留 caption 自身标点；`strip_clause_prefix_once` 负责单次匹配。
  - 5 个单测：`strips_leading_clause_fragment`、`strips_leading_clause_with_instruction_verb`、
    `truncates_trailing_clause_residue`、`keeps_short_prompt_words`、`trailing_residue_leaving_too_little_is_empty`。
- 边界设计：短于 5 字的片段（`颜色`、`数量`）视为普通描述词汇，不剥离；片段只处理文本边缘，内部出现留给既有的
  模板跑飞检查，避免误删真实描述中引用的提示词词。
- 验证：`cargo test -p ps-model --lib` = 87 passed；`cargo fmt --all -- --check` 与
  `cargo clippy -p ps-model --all-targets --all-features -- -D warnings` 干净。
- 影响：纯 caption 后处理，不改索引结构，无需重索引；已索引的旧 caption 若含片段，可在重分析该条目时自愈。
- 已 port 与实测（2026-11-21 20:37 CST）：`_tmp\staging\OmniRepere\Release` 二进制重建后，真实照片 `ps.exe reanalyze`
  产出的 caption 不再以 `可辨认的主体与动作：` 开头；staging 旧索引中仍含历史片段的 caption 属旧数据，重分析后自愈。

---

## KI-2026-11-22-01 — `ps.exe stop` 返回成功但三进程未在 40 秒内退出

- 严重性：P2（停止语义不可靠；脚本/运维无法确认后台已收敛，残留进程继续占用 CPU 与磁盘）
- 发现时间：2026-11-22 04:45 CST
- 状态：**已修复（2026-12-04）**；见本条末尾"修复记录"。
- 现象：对 staging 实例执行 `ps.exe stop`（带 staging `config.toml`）返回 `daemon stopping`；
  等待 40 秒后 `personal-searchd.exe`、`personal-indexd.exe`、`personal-queryd.exe` 三者仍存活，
  其中 `indexd` 累计 CPU 已达约 156 秒；最终只能 `Stop-Process -Force` 清理。
  正常路径的 `queryd.log` 应出现 `shutdown request accepted; draining ipc server` 与
  `personal-queryd stopped`，`daemon.log` 应出现 `background plane exited; sibling stopped`。
- 影响：用户关闭/停止后可能仍有后台索引；违反“前端关闭 → 后台跟随关闭”的产品约束。
- 初步定位（待复现确认，不作结论）：
  - CLI 的 `Stop` 只向主 IPC endpoint 发送 `Request::Shutdown`，返回 `Response::Bye` 即打印成功，
    不等待进程退出；
  - 需核对 `-c` 指向的 endpoint 是否与 staging `config.toml` 一致；
  - 需核对 `queryd` 退出后 launcher 的 `supervise_pair` 是否收敛，以及 `indexd` 的
    `IndexService::stop()` / `Engine::shutdown_indexers()` 是否在重索引/提交窗口内阻塞。
- 修复方向：`stop` 改为“发送 Shutdown + 有界等待（例如 10 s）+ 失败返回非零并给出残留 PID”；
  launcher 监督循环与 indexd drain 增加可观测日志；补真实三进程集成测试。
- 验收：`stop` 后 10 秒内三进程全部退出、socket 释放、`data` 一致；重复 `stop` 幂等；
  无残留 `llama-server` 子进程。
- 复现材料：`_tmp/staging/OmniRepere/Release/data/logs/{daemon,queryd,indexd}.log`；
  当前 staging 实例（PID 16212/136248/137708/40992）未受影响。
- 修复记录（2026-12-04）：
  - `apps/ps-cli/src/main.rs:458` Stop 分支：`Response::Bye` → `drop(conn)` → `wait_for_daemon_exit(...)` → `Ok("daemon stopped")`。
  - 常量 `STOP_TIMEOUT=40s` / `STOP_POLL=100ms` / `STOP_PROBE_TIMEOUT=500ms`（`main.rs:1141` 附近）；`daemon_accepting` 用 `ps_ipc::connect_within`（`crates/ps-ipc/src/lib.rs:8` 导出）。
  - `wait_for_daemon_exit` 泛型可注入 sleep；3 个单测：`wait_for_daemon_exit_returns_when_probe_reports_gone` / `_polls_until_gone` / `_times_out_when_still_alive`（`cargo test -p ps-cli -- wait_for_daemon_exit` → 3 passed）。
  - 超时返回非零错误（`daemon still accepting connections after N s; stop timed out`），不再谎报成功。零 IPC 线格式变更 ⇒ 无需重索引。


---

## KI-2026-11-24-01 — 模型下载页交互不合格（已修复）

- 严重性：P1（可用性；当前要求用户自选站点/自己放模型目录，与"个人应用一键可用"目标冲突）
- 发现时间：2026-11-24（用户反馈；fd55025 仅实现最小下载器）
- 状态：**已修复（2026-11-25）** —— 实现记录见本条末尾；**零 IPC 线格式变更、零索引/数据结构变更 ⇒ 无需重索引**
- 要求：
  - 内置 **ModelScope 与 HuggingFace 两套基础地址**，并预先准备好本产品全部模型在两站的下载地址（对应 `ps_model::catalog::ARTIFACTS`），用户无需手动下载或手工放置文件。
  - 设置 → 模型与推理页：站点选择（ModelScope 推荐 / HF 自定义镜像 URL），按钮即进度条，点击直接下载。
  - 交互方案须先调研 macOS 上 `omlx`/Ollama 的模型下载 UX（必须 MCP 检索，不得凭记忆臆造）。
  - 保留既有约束：模板语法与 `ps_model::catalog::validate_template` 1:1（512 字节上限、`{repo}`/`{revision}`/`{path}`）、单 worker、队列 64、3 次尝试、SHA-256、`.part` 续传；`llama_cpp` 随包分发不计入下载列表。
- 关联文档：`documents/pre_release/PersonalSearch_PreRelease_检索审计修复与多语言Embedding切换_整合方案_2026-11-23.md` §C2.1「模型下载器」
- 实现记录（2026-11-25）：
  - **要求的是站点地址，不是模板**：`apps/ps-gui-native/insights/ModelDownload.h:289` 内置 `DefaultHfMirrorBaseUrl = https://hf-mirror.com`
    与固定后缀 `HfTemplateSuffix = /{repo}/resolve/{revision}/{path}`（33 字符）；可填上限
    `MaxMirrorBaseUrlChars = MaxMirrorTemplateChars - HfTemplateSuffix.size()` **派生**（= 479，`ModelDownload.h:294`），两个上限不可能各自漂移。
    `MirrorTemplateFromBaseUrl` 去掉尾部 `/` 后拼后缀，装配结果最长 512 字节，与 `crates/ps-model/src/catalog.rs:554`（`> 512` 才拒绝）
    和 `crates/ps-ipc/src/messages.rs:1026`（`MAX_MIRROR_TEMPLATE_LEN = 512`）逐字节 1:1，无 off-by-one。
  - **输入语义三态**（`ModelDownload.h:408` `ResolveMirrorInput`）：留空 ⇒ 内置 hf-mirror；含 `{}` ⇒ 按老版面板存过的模板走原模板校验（向后兼容）；
    其余 ⇒ 站点根地址。设置项 `gui.model_download_mirror` 的语义随之改为**只保存用户真正输入的内容**（空就是空，初始化不再预填模板，
    `SettingsWindow.cpp:901` 改调 `RefreshMirrorBoxAvailability()`），消除"空框＝用了守护进程默认"这一歧义；
    ModelScope 站点下镜像被忽略但输入仍然持久化，切回 HuggingFace 时用户选的地址会回来。
  - **站点根址校验 8 态**（`ModelDownload.h:336` `ValidateMirrorBaseUrl`）：UTF-8 字节 > 479 / 非 http(s) / 含空白或控制字符（含 `0x7f`）/
    authority 为空 / 带 `?` 或 `#` / authority 含 `@`（拒绝内嵌凭据）/ 含 `{}` / Ok。花括号那一条**面板路径不可达**（`ResolveMirrorInput`
    先把花括号分流到模板分支），保留理由是它是公共入口：绕过解析器的调用方也不该拿到会污染装配模板的基址；该分支由
    `modeldownload.validator_refuses_braces_directly` 直接调用钉住。7 条拒绝各有互不相同的一句话。
  - **逐行审计中发现并根除的缺陷**：authority 起点原先按 `"http:".Length`（= 5）计算，落在第一个 `/` 上，导致
    `http://192.168.1.10:8080/mirror` 这类**明文局域网镜像全部被误判为"缺少主机名"**；现按 `https://` = 8 / `http://` = 7 计算，
    该地址已进入接受用例（`modeldownload.site_address_accepted`）。
  - **按钮即进度条**：`FormatDownloadButtonLabel`（`ModelDownload.h:730`）三态 —— 无行 ⇒ `下载/补齐全部模型`；`ready == total` ⇒
    `全部模型已就绪`；有活动行 ⇒ `下载中 NN%`。总进度按**字节**加权（`TotalDownloadBytes` / `DownloadBatchPermille`）而非按行计数：
    同批既有 4.6 MB 检测器也有 774 MB 语言模型，按行计数会在绝大部分时间显示"接近完成"然后卡死在大文件上。
    累加复用 `insights/IndexStats.h::SaturatingAdd`，对端谎报字节数时**饱和而不回绕**（AGENTS.md §3 禁止依赖 release 整数回绕）。
  - **每行独立进度条 + 行内动作**：下载行从单条文本改成四列 Grid（名称截断 / 170 px 行内 `ProgressBar` / 可换行状态文本 / 动作列），
    两个文本列按 star 均分剩余宽度，长失败信息换行而不会把按钮挤出面板；`DownloadRowSize`（`ModelDownload.h:568`）在 wire 未报 `total`
    时回退到面板 catalog 的 `expectedBytes`，因此排队行与完成行都有一条可比的条；`DownloadRowActionLabel` 只对 `Failed` / `Cancelled`
    给 `重试`，活动行保留 `取消` —— **不给排队行重试按钮**，因为没有证据表明对守护进程仍列为 queued 的行重复提交是幂等的。
  - **总进度条与控件守卫**：XAML 新增 `ModelDownloadOverallProgressBar`（默认 `Collapsed`，仅活动期显示并给值，收尾时收回）与
    `ModelDownloadMirrorHintText`（ModelScope「已内置，无需填写」/ HuggingFace「留空即使用 https://hf-mirror.com」），
    两者一起加入必需控件清单（`SettingsWindow.cpp:877`），漏接会在构造期立即失败而不是静默降级。
  - **请求出 GUI 前的校验**（`SettingsWindow.cpp:1735`）：id 必须 ⊆ 面板 catalog 且数量 ≤ 17（比线协议的 32 更严），镜像在离开 GUI 前
    就解析成模板；ModelScope 发送空镜像（守护进程内置官方接口）；无效 source 在 `*source` 解引用**之前** `break`，不存在解引用空 optional 的路径；
    `SubmitModelDownloadForIds`（`SettingsWindow.cpp:2493`，批量按钮与行内重试共用同一条提交路径）把 `missing` 上限钉在 catalog 条数 17，
    `DownloadSourceFromIndex(-1)`（组合框未选中时）返回 `nullopt` 并回落到提示，不越界。
  - **探针实测**（staging 制品 `_tmp/staging/OmniRepere/Release/OmniRepere.exe --logic-probe`）：`--case modeldownload` **310 通过 / 0 失败**，
    `--case all` **56,616 通过 / 0 失败**。钉住的边界：后缀 33、`MaxMirrorBaseUrlChars == 479`、ASCII 479 接受 / 480 拒绝、
    `https://` + 157 个 CJK 恰好 479 字节接受 / 158 个 = 482 字节拒绝（证明按 UTF-8 字节而非 UTF-16 单元度量）、
    行内进度是千分位而非百分位、`ProgressPermille(1, 1001) = 0`、`(501, 1001) = 500`。
  - **影响**：只改 GUI 与其纯逻辑头文件，**零 IPC 线格式变更、零索引/持久化数据结构变更 ⇒ 无需重索引**；唯一语义变化是
    `gui.model_download_mirror` 由"模板"变为"用户输入的站点地址"，历史值若含花括号仍按模板分支继续使用，不需要迁移。

---

## KI-2026-11-24-02 — llvm-cov 覆盖率未达 AGENTS.md §5.1 的 100% 发布门

- 严重性：P1（发布门项；§5.1 要求自有 production Rust code 行/函数/区域覆盖率均为 100%）
- 发现时间：2026-11-24 11:02 CST（全工作区干净重编译后实测）
- 状态：**本轮不修（用户决定）** —— 该条是发布门度量项，非代码缺陷；门径机制已建成并可执行（`xtask/coverage-policy.txt` + `cargo xtask coverage` /
  `cargo xtask coverage-audit`），覆盖率本身仍未达标；pre-release C2 第 215 行保持 `[~]`
- 门径机制（2026-11-24 建成；覆盖率报告按 AGENTS §42 只留在 `_tmp`，不得提交）：`xtask/coverage-policy.txt` 为单一来源
  （棘轮地板 `min-lines 82` + 逐个写明理由的非生产目标排除 + §5.4 例外清单）；`cargo xtask coverage` 以生产口径产出 lcov
  （`--tests`、`--test-threads=1`、按策略排除）；`cargo xtask coverage-audit [--from <lcov>]` 解析 lcov →
  `_tmp/coverage/coverage-report.md`，同时给出「地板」与「AGENTS §5.1 零未覆盖行」双判定，任一不满足 `exit 1`；
  排除项在 trace 中无任何记录、或 §5.4 例外匹配不到任何插桩文件，一律记为策略漂移 violation。
- 口径缺陷（**两处**，均已根除；此前引用过的任何覆盖率百分比一律作废）：
  ① 旧记录 72.96%（75,561 / 103,562）是 `--all-targets` 口径 —— 3 个 bench 二进制与 `xtask` 从未被执行却以
  「已插桩/未命中」进入分母，虚高 **18,331** 行。
  ② `#[cfg(test)]` 扫描器「遇到第一个 `{` 或 `;` 即视为定位成功」：`crates/ps-engine/src/indexer.rs:891` 是结构体字段
  `#[cfg(test)] forced: AtomicBool`（以 `,` 结尾），旧实现在任意嵌套深度一路扫到远处真正的 `;`，把 **(891, 6037)**
  整段判为测试代码移出分母 —— 单个字段藏起 **5,146 行**生产代码；同一缺陷的另一面是 40,361 行 `#[cfg(test)]` 脚手架
  （命中率 91.82%、90 个文件）被算进生产分母，分子分母同时抬高。修正后的门控项语义见
  `xtask/src/coverage.rs::gated_extent`：相对属性自身的深度 0 上出现 `;` 或 `,` 即该项结束；`}` 之后只接受 `else` 链、
  `;`、`,` 与续行字符；无法解析一律记 error 并**把整个文件留在生产范围**（解析失败只会让门更严，不会放松）。
  回归测试 `xtask/src/coverage.rs::scan_test_scope_stops_a_field_attribute_at_its_comma` 钉死该情形。
- 棘轮地板 `87 → 82`：`87` 认证的是被缺陷 ② 污染的量测，不代表代码退化；下修只为让地板重新可验证，此后只允许单向抬高。
- 实测（`_tmp/coverage/lcov-clean-2026-11-24.info`；54 个测试二进制全部 ok、0 failed；命令
  `cargo run -p xtask -- coverage-audit --from _tmp/coverage/lcov-clean-2026-11-24.info`）：**生产口径行
  35,318 / 42,737 = 82.64%**（96 个生产文件）→ 地板 **PASS**、**AGENTS §5.1 零未覆盖判定 FAIL**；
  生产范围 + 策略排除目标 35,754 / 44,870 = 79.68%。旧记录 **87.10%（72,380 / 83,098）** 与中途出现的 82.23% 一并作废。
- 缺口分布：**7,419 行未覆盖，分布在 71 个文件**。`ps-engine` 4,419 行 = 59.6%（其中 `crates/ps-engine/src/lib.rs`
  3,501 行为重型集成/降级分支、`indexer.rs` 455 行、`model_download.rs` 111 行、`office.rs` 97 行、`query_trace.rs` 65 行）；
  进程入口 `ps-cli` 805、`ps-daemon` 112、`ps-queryd` 99、`ps-indexd` 62 合计 **1,078** 行；`ps-fs` 509 行
  （`usn_journal` 126 / `journal_watch` 123 / `usn` 115 / `watcher` 94 / `portable` 31）；`ps-media` 430 行
  （`photo.rs` 201）；`ps-model` 418 行（`ocr.rs` 159）；`ps-search` 205 行（`tantivy_backend.rs` 139）；
  `ps-ipc` 127 行（`messages.rs` 100）。已达 100% 的 crate 共 6 个（`ps-asr` 316、`ps-concepts` 225、`ps-config` 235、
  `ps-domain` 9、`ps-eval` 365、`ps-text` 73）。移出生产分母的非生产目标：3 个 bench 1,409 行、`xtask` 424 行、
  `ps-uat` 300 行（AGENTS §14 / §46 / §12）。
- 符号级旁证：生产 FN 记录 5,451 / 17,231 命中（31.63%）。全 trace 23,182 条 FN 名称全部唯一（mangled，含闭包、async 块
  与泛型单态化），不能按「源码函数个数」理解，仅作旁证；§5.1 的判定以行覆盖为准，而行覆盖已经 FAIL。
- §5.4 例外核对：策略声明的 §5.4 例外为 **0 条**，且核对支持这一点 —— lcov 中 `third_party/` 的 `SF:` 记录为 0 条
  （vendored zune-jpeg 未插桩），生成型 CJK 表与 bindgen/ABI 声明均未进入统计 ⇒ 没有任何一条未覆盖行能用 §5.4 排除。
- 修复方向（按成本递增；每落地一批就抬高 `xtask/coverage-policy.txt` 的 `min-lines`，地板只允许单向移动）：
  已达 100% 的 6 个 crate 保持 → `ps-vectors` 20 → `ps-log` 34 → `ps-exec` 31 → `ps-engine-state` 56 →
  `ps-business` 92 → `ps-ipc` 127 → `ps-search` 205 → `ps-model` 418 → `ps-media` 430 → `ps-fs` 509 →
  三进程入口 1,078 → 最后 `ps-engine/src/lib.rs` 3,501 + `indexer.rs` 455；手段为 model-gated
  集成测试（真实 ONNX 工件经 `PS_MODEL_DIR`）、三进程生命周期集成测试、USN/ACL 故障注入、`query_trace` JSON 聚合用例。
- 测量命令：`cargo xtask coverage`（手工等价展开见 UAT 报告 §3.1；`--test-threads=4` 必须，默认 16 会触发
  `timed_test!` 看门狗 `abort()`，非产品缺陷）
- 关联：`documents/UAT/2026-11-24/UAT_E5_Threshold_E2E_Coverage_2026-11-24.md` §3.1（命令）与 §3.2–3.7（明细表）
- 本轮决定（2026-12-04）：按用户决定**不修**。这是一项发布门度量（指标），不是 production 缺陷；门径已可复现：
  地板 `min-lines 82` 实测 82.64% → PASS；AGENTS §5.1「零未覆盖行」仍 FAIL，作为棘轮计划保留，待后续按成本递增逐 crate 抬高地板。
  本轮未新增/修改与该条相关的 production code。
- 进度（2026-11-25）：`ps-exec` 31 行未覆盖队列已按 §3.3 逐条闭合（governor 电源/几何/Shell 三张决策表 + pool 账本 + spawn 失败与 panic 路径，
  `crates/ps-exec/src/governor.rs`），同批顺带修掉 KI-2026-11-25-01 / KI-2026-11-25-02 两个真实缺陷；
  全量 lcov 复算与 `min-lines` 抬高留到下一批一起做，避免中途重复 instrument 构建。
- 进度（2026-11-25 第二批）：`ps-engine-state` 56 行按同一方法闭合（`git show 0940064`）——有界分配器拆出可证明的
  预留失败路径、每条记录 buffer 先按可寻址空间设界、用可证明完备的记录解码替换不可达的 `ReplayStep::Cut` 分支、
  `heal_wal_files` 抽出后三种 WAL/index 长度关系（含"拒绝截断"）全部可测、索引拒绝确认时两个 journal 回滚到
  最后确认前缀。**未改持久化格式**（`state.snapshot` / `state.wal` / `state.wal.index` 布局不变，无需重索引）。
- 进度（2026-11-25 第三批）：`ps-business` 92 条零计数拆为 **54 真实 + 38 工具产物**；54 行真实缺口以 12 个新用例
  全部补齐（`get_note`/`get_bookmark` 缺失分支、`delete_scene`、`unbind_movie_file`、favorite/collected 上限拒绝与
  `i64::MAX` 越界、favorite/tag 存储灌满 4096、阶梯落点/断链/环/过冲、rung 级持久化、备份路径非 UTF-8）。
  复测：`zero=40 real=0 terminator=40 decision=0`。同批发现并修复 KI-2026-11-25-03（迁移 `user_version` 隐患）。
  审计记录 `_tmp/audit/coverage-closure/2026-11-25.md`（§49）；`cargo test -p ps-business --lib` 56/56、clippy 0 warning。
- **度量口径补充（2026-11-25）**：新增 `cargo xtask coverage-audit --from <lcov> --classify <filter>` 作为**并行第二口径**，
  把每条 `DA:x,0` 分为 `Real / Terminator / Decision`；判定条件为"同函数内已执行行夹住该行（≤8 行窗口，同行记录不算证据）"
  **且**"源码是纯标点终结符或决策头/arm"，任一不满足一律记 `Real`。strict gate（地板判定与 §5.1 零未覆盖判定）
  仍读原始 lcov，语义未放松。`Terminator + Decision` 记为**判定结局债（decision-outcome debt）**：它代表"错误/未命中分支
  未被主动触发"，与 §5.1 要求的分支结局覆盖仍有差距，必须在台账保留，不得当作已达标。
  旁证（`_tmp/coverage/biz.info`）：`DA:449,6 DA:450,0 DA:451,6`、`DA:456,11 DA:457,0 DA:458,11` —— 相邻行执行、
  中间 `)?;` 记 0，即 stable rustc 不产分支区域时 LLVM 把 `?` 的 Err region 归到该行。
- 进度（2026-11-25 第四批 `ps-ipc`）：基线 `zero=202 real=193 terminator=3 decision=6` → 现
  **`zero=24 real=20 terminator=2 decision=2`**，`client.rs` / `codec.rs` / `messages.rs` 三个文件已零未覆盖行。
  手法与前几批一致：先判"这行是不是根本不可达"，可达的就造真输入，不可达的写进台账，不为了数字造注入缝。
  - **两处真实死守卫被根除（生产代码，非测试）**：
    ① `SearchFilterExpr::validate` 先做一次 `node_count()` 预遍历再走一次带同样上限的遍历，
       预遍历使 walk 内的 `SearchFilterExprTooLarge` 守卫永远为假。删掉预遍历后单次遍历同时兜住
       "总节点数"和"pending 前沿"两个上限；可接受/拒绝结果对任意输入完全一致，仅"节点超限 **且**
       叶子本身非法"这种混合畸形输入上报的错误种类可能从 `SearchFilterExprTooLarge` 变成该叶子的错误，
       两者都是拒绝，且无调用方按具体种类分支。`node_count()` 公共 API 未改。
    ② `validate_search_filters` 的 `Kind` 臂把 `MAX_FILTER_KIND_LEN`(32) 长度守卫写在
       `SEARCH_FILTER_KINDS` 白名单**之后**，而白名单最长成员 `"collection"` 只有 10 字节 —— 该上限
       永不触发，是死界而非仅仅死覆盖。移到白名单之前后它才真正成为界，并且现在位于
       `to_ascii_lowercase()` 分配之前（`to_ascii_lowercase` 保持字节长度，因此两种口径的界等价）。
  - 可达性闭合：`fill_exact` 的 `Interrupted` 重试与硬错误传播需要一个真的会返回这两种错误的 `Read`
    （`&[u8]` 永远不返回），因此测试内加了 `InjectedRead` 适配器；"合法 header 之后一个字节 payload 都没有"
    （`CleanEof` 出现在 payload 填充里）只能靠把缓冲精确截到 `HEADER_LEN` 才造得出，已有的两条 EOF 用例都截在
    payload 中段，走的是 `filled > 0` 分支。镜像模板的悬垂花括号（三个占位符都齐了但仍以 `{x` 结尾）
    是 `let-else` 那条唯一的到达路径；GPS"点齐了但没给半径"是三条 `PhotoMetadataFilterRequired` 的最后一条。
  - **余下 20 行判定为度量债，不在本轮修复**（决定：不为安全代码硬造注入缝，以免生产逻辑为测试让路）：
    · `server.rs:238-243`（4 行）—— 跨用户连接拒绝分支，需要先让 `peer_identity_check` 返回 `Err`，
      而它读的是管道真实的对端令牌；同一用户会话内无法构造另一个用户，也不该为此在 daemon 侧加"假装拒绝"开关。
      该行是 `debug! + drop + sleep(50ms) + continue`，即拒绝路径本身没有业务后果，只有防连接风暴的 sleep。
    · `win_sec.rs` 16 行 —— 全部是 Win32 令牌/ACL FFI 的失败返回（`GetTokenInformation` /
      `ConvertSecurityDescriptorToStringSecurityDescriptorW` 等返回 0）与 `U16CString` 遇到内部 NUL。
      这些前置条件只能在别的用户上下文或真实 API 故障下出现；仅 `:51-54`（空 SID）与 `:81-85`
      （SDDL 转换错误装箱）理论上可抽成纯函数补测，收益不抵为此重构安全边界代码的风险。
      跨用户拒绝与 DACL 构造本身的**成功**路径已由 `current_user_sid_resolves_non_empty` /
      `dacl_sddl_contains_sid_and_is_protected` 覆盖。
  - 验收：`cargo test -p ps-ipc --all-features` **132 passed / 0 failed**（lib 128 + `wire_golden` 4）；
    `cargo clippy -p ps-ipc --all-targets --all-features -- -D warnings` 0 warning；`cargo fmt --all -- --check` 通过。
  - **口径声明：本批改的是 IPC 入站校验与测试，未改帧格式、消息编码、任何持久化结构或索引文件格式，
    因此现网/staging 索引与业务库无需重建、无需重索引。**
  - 审计记录：`_tmp/audit/ps-ipc-closure/2026-11-25-043216.md`（§49 模板）。全量 lcov 复算与
    `min-lines` 抬高仍按既定策略攒到下一批（避免中途重复 instrument 构建）。

- 进度（2026-12-06，RC7 复核）：按发布门口径重新实测 —— **生产范围 23,130 / 26,894 = 86.00% 行**，
  生产函数 3,407 / 6,465 = 52.69%，未覆盖 3,764 行 / 33 文件；棘轮地板 `min-lines 82` **PASS**，
  AGENTS §5.1「零未覆盖行」仍 **FAIL**。此前引用的 89.91% / 83.34% 是含 `#[cfg(test)]` 脚手架的
  原始 lcov 求和（96.37% 的测试脚手架覆盖被算进分母），**不是发布门口径**。同时修复了
  `cargo xtask coverage` 的误报：测量命令对每个 `exclude-crate` 传 `--exclude`，被排除 crate 在
  lcov 中必然无记录，原 `audit` 把「无记录」判成策略漂移，导致门径在正确策略下永远 exit 1；
  现仅对「§5.4 例外匹配不到插桩文件」记 stale exception。门径判定本身（地板 + §5.1）未放松。

---

## KI-2026-11-25-01 — `ps-exec` 的 Linux 测试构建无法编译（跨平台覆盖率门无法执行）

- 严重性：P1（AGENTS.md §5.3 要求 Windows/Linux/macOS 各自真实执行 `cfg` 代码；测试构建编译不过，等于该 crate 的
  Linux 覆盖率、Linux 单测在 CI 上**从来无法运行**，而不是"覆盖率低"）
- 发现时间：2026-11-25 01:40 CST
- 状态：**已修复（2026-11-25）**
- 现象：`cargo check -p ps-exec --tests --target x86_64-unknown-linux-gnu` 报 6 个 `E0425`
  （`cannot find function classify_niceness / niceness in this scope`）。
- 证据：`crates/ps-exec/src/priority.rs:211`、`:224` 两个函数定义在 `#[cfg(not(target_os = "windows"))] mod imp`
  内且为私有；`crates/ps-exec/src/priority.rs:318-334` 的 `#[cfg(not(target_os = "windows"))]` 测试通过
  `use super::*` 引不到 `imp` 内部符号。Windows 侧同类符号（`governor.rs` 的
  `imp::read_on_battery_from` 等）本来就是 `pub(super)` + 测试里 `use super::imp::…`，所以只在 Linux/macOS 断。
- 根因：unix 分支的纯函数可见性漏写，且该 crate 的 Linux 测试构建没有进入本地默认验证命令（此前只跑
  `cargo check -p ps-exec`，lib 能过、tests 不过）。
- 影响：`niceness` / `classify_niceness` 的 8 条断言（含 `±19`、`4`、`1` 三个边界桶判据）在 Linux/macOS 上
  从未执行过；§5.3 的三平台覆盖承诺对 `ps-exec` 不成立。
- 修复：两个函数改 `pub(super)`，测试内 `use super::imp::{classify_niceness, niceness};`（与 `governor.rs` 既有写法一致）。
- 验收：`cargo check -p ps-exec --tests --target x86_64-unknown-linux-gnu` 通过；Windows 全量测试 86 passed / 0 failed。
- 遗留：本机无 `x86_64-apple-darwin` target，macOS 侧只能做到"同一份平台中立代码在 Linux 交叉检查通过"，
  真实 macOS 执行仍须在 CI 上补（非本条修复范围）。
- 后续动作：把 `cargo check -p <crate> --tests --target x86_64-unknown-linux-gnu` 纳入每个 crate 的完成检查，
  否则同类"只断在非默认 target"的问题还会再出现。

---

## KI-2026-11-25-02 — worker panic 后 pool slot 永不归还，池容量单向缩小

- 严重性：P1（长驻后台进程的池容量单向衰减；Maintenance/Model cap 只有 1，一次 panic 就让该池**永久**起不了 worker，
  直接表现为"索引/深度分析再也不动"，而且没有任何日志说明原因）
- 发现时间：2026-11-25 01:20 CST（闭合 `ps-exec` 未覆盖行时逐行审计发现）
- 状态：**已修复（2026-11-25）**
- 现象/根因：修复前 `crates/ps-exec/src/governor.rs` 的 `spawn_background` 在**新线程体内**、
  `job()` **之后**才执行 `slot.fetch_sub(1, Ordering::SeqCst)`。Rust 的 panic 会沿闭包展开，
  `job()` 之后的语句不执行 ⇒ 账本被永久记着一次。`live_workers(pool)` 从此永远 ≥1，
  而 `max_workers(Maintenance/Model) == 1`，于是该池后续每次 `reserve` 都在 cap 处被拒。
- 触发面：任何 background job 的 panic 都会触发 —— parser 遇到畸形媒体、`ps-media` 的 FFI 包装、
  `ps-model` 的工件读取，都属于 AGENTS.md §30"外部输入错误应为 `Result`"里仍可能漏网的真实路径。
- 证据（修复前）：该释放语句位于 `job()` 之后；无任何测试覆盖 panic 路径（未覆盖行 1058-1059 即 spawn 失败分支，
  panic 分支根本没有测试）。
- 修复：
  - 引入 `struct SlotLease(&'static AtomicUsize)` + `Drop { fetch_sub }`，归还语义改由所有权系统保证：
    正常返回、panic 展开、线程创建失败三条路径都只归还一次；
  - `reserve_slot(pool)` 只做 CAS 预约（Query 池仍然直接拒绝），`spawn_background` 变为
    `spawn_background_on(&ThreadSpawner, …)` 的一行委托；
  - 租约随闭包进入新线程，线程创建被抽成 `trait Spawner`：`Err` 路径下 Box 被就地 drop，
    原先不可测的 `Err(_) => { fetch_sub; None }` 分支变成 drop 的自然结果。
- 验收：新增 `a_panicking_job_still_releases_its_slot`（真 panic → `join().is_err()` → 账本回 0 → 池仍可再用）、
  `an_os_refused_thread_returns_the_reservation`（注入 `os error 8` 的假 spawner → 返回 `None` 且账本为 0）、
  `reservation_is_refused_at_the_cap_and_reusable_after_drop`（cap 下/等于/释放后三态，§25）。
- 已知权衡：`Spawner` 为模块私有 trait，仅一个生产实现 + 一个测试实现；契约要求实现在返回 `Err` 时
  必须丢弃传入的 `Box`（std `Builder::spawn` 即如此）。若将来新增实现想"退回闭包"，须改为
  `Result<JoinHandle, (io::Error, Box<…>)>` 才能在类型层面禁止误扣。

---

## KI-2026-11-25-03 — 业务库迁移每一级都把 `user_version` 直接写成最终版本

- 严重性：P1（持久化状态可被静默接受为"已迁移"；AGENTS.md §24 修改持久化格式必须有恢复测试）
- 发现时间：2026-11-25 03:10 CST（闭合 `ps-business` 不可达分支时逐行审计发现）
- 状态：**已修复（2026-11-25）**
- 现象：`BusinessStore::open()` 对 v1/v2… 的历史库做阶梯升级时，只要中途某一级 SQL 失败或进程被杀，
  下一次打开**不会**报错，而是把库当作已经是 `SCHEMA_VERSION`（=10）正常使用。
- 证据（修复前）：`crates/ps-business/src/lib.rs` 的 10 段 `if version == N { … }` 阶梯中，**每一级**的 SQL 批量都写成
  `BEGIN; {迁移SQL} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;` —— 常量而非该级目标版本。
  因此从 v1 升级时第一级（v1→v2）提交后 `user_version` 就已经是 10；后续任意一级失败，库版本与真实 schema 不再对应。
  同一原因使该分支成为不可达死代码（"没有任何 rung 能到达"永远为假），这也是该 crate 长期挂着 54 行真实未覆盖的根源之一。
- 根因：把"最终版本"当成了"每一级的版本"，缺少 rung 级版本推进与"落点必须恰好等于目标"的收敛校验。
- 影响：半迁移 schema 上所有业务读写（notes / bookmarks / favorites / tags / scenes / movie bindings）都在错误的表结构上执行，
  可能出现列缺失、约束缺失或旧表残留；因为打开成功，用户与日志都不会看到任何异常 —— 属于 §48"修改持久化格式但没有恢复测试"。
- 修复：
  - 新增 `struct Migration { from, to, sql: &'static str }` 与 `const MIGRATIONS: &[Migration]`（0→2 用 `SCHEMA_V2`，
    1→2 用 `MIGRATE_V1_TO_V2`，…，9→`SCHEMA_VERSION` 用 `MIGRATE_V9_TO_V10`）；
  - SQL 改为 `BEGIN; {sql} PRAGMA user_version = {to}; COMMIT;`，**逐级推进**，`version = rung.to` 只在批量成功之后赋值；
  - `migrate()` 只保留"读版本 → 拒绝过新 → `apply_migrations`"；三条显式拒绝路径 = 找不到 rung /
    `steps > MAX_MIGRATION_RUNGS`(64) 防环 / 末尾 `version != SCHEMA_VERSION` 防过冲，全部可测；
  - 顺带把 v0 建库从"单个巨型 batch"变成逐级事务，崩溃后可从最后完成的 rung 续跑。
- 验收（新增 4 例 + 回归）：`the_shipped_ladder_lands_exactly_on_the_schema_version`、
  `a_ladder_that_cannot_land_on_the_target_is_refused`（空表 / 环 / 过冲三种）、
  `a_completed_rung_stays_durable_when_the_ladder_stops_short`（rung 已提交即持久，证明崩溃续跑）、
  以及原有 v1→v10 等全量升级用例；`cargo test -p ps-business --lib` **56/56 通过**，clippy `-D warnings` 0 warning。
- 口径说明：**未改任何表结构与 `SCHEMA_VERSION` 常量**（`user_version` 终态仍为 10，SQL 文本逐字未改），
  因此既有 `business.db` 无需迁移或重建，staging 现网索引与业务库**无需重索引**。
- 已知权衡：`MAX_MIGRATION_RUNGS` 检查位于该级提交之后，最坏情况多提交 1 级；每级提交都带正确的 `user_version`，
  不产生半状态。shipped ladder 为 `const` 且无环，该守卫只防未来改表失误。
- 代码参考：`crates/ps-business/src/lib.rs:388`（`migrate`）、`crates/ps-business/src/lib.rs:406`（`apply_migrations`）、
  `crates/ps-business/src/lib.rs:1575`（`Migration`）、`crates/ps-business/src/lib.rs:1638`（`MAX_MIGRATION_RUNGS`）
- 审计记录：`_tmp/audit/coverage-closure/2026-11-25.md`（§49 模板，含逐行检查与残余风险）

---

## KI-2026-11-25-04 — staging 装配到未带 sherpa 运行时的 ps-asr 产物，ASR 车道对新用户永久"未编译"

- 严重性：P1（发布阻断：下载页会把 ASR 工件全部提供给用户，但语音永远起不来，且没有任何一处报错指向真因）
- 发现时间：2026-11-25 05:20 CST（新用户态 staging 首启自检）
- 状态：**已根除（2026-11-25，构建期守卫）**
- 现象：新用户态 `_tmp/staging/OmniRepere/Release` 执行 `ps.exe <config> models` 报 `asr  ASR运行时未编译`，
  其余车道均为 `工件缺失`；即便用户把 ASR 模型全部下载完也不会改变结果。
- 根因：`crates/ps-asr/build.rs:8` 以 `SHERPA_ONNX_DLL_DIR` 门控、`:15` 打印 `cargo:rustc-cfg=with_sherpa`，
  `crates/ps-asr/src/lib.rs:848` 的 `pub const SHERPA_RUNTIME_COMPILED: bool = cfg!(with_sherpa)` 是**编译期**常量；
  当次 staged 的 Rust 二进制取自一次**没有该环境变量**的构建。更关键的是：`Build-Staging.ps1` 虽然导出了该变量，
  cargo 在自身输入未变时会**静默复用** profile 目录里的旧产物，脚本对此毫无感知，`Stage.ps1` 则装配它看到的任何东西 ——
  **"构建脚本的环境变量"不等于"构建结果"**（AGENTS.md §48 意义上的静默回退）。
- 判据陷阱：可执行文件里是否含 `'sherpa-onnx-c-api'` 字符串**不是**判据（`capi_lib_name.rs` 每次构建都 include 该名字）。
  真实判据只有运行期行为，或 `_tmp/target/<profile>/build/ps-asr-*/output` 是否写着 `cargo:rustc-cfg=with_sherpa`。
- 影响：`speech_open_plan`（`crates/ps-engine/src/lib.rs:1024`）第一道判定就是"未编译"，ASR 对最终用户永久不可用；
  而模型下载页仍提供 ASR 工件下载，属于误导性 UI；违反"低资源个人搜索引擎应当真正可用"的产品约束。
- 修复（不改 production code，改构建管线）：`tools/gui-verify/Build-Staging.ps1:67` 在 cargo 构建之后、GUI 构建之前扫描
  `_tmp/target/<profile>/build/ps-asr-*/output`，按 mtime 取**最新**记录（即当前产物所属的那次 build-script 运行），
  记录不含 `cargo:rustc-cfg=with_sherpa` 立即 `throw`，**完全没有记录同样 `throw`**（宁可失败也不放行未知产物）。
  该脚本原本就因 `_tmp/runtime/sherpa` 缺库而拒绝运行（`:44`），所以这道守卫与其既有契约一致，不存在需要绕开的正当场景；
  守卫与 `-SkipRust` 无关，只做装配的run同样会被校验。
- 隔离逻辑验证：`_tmp/scratch/ki01/guardtest.ps1` 三分支 3/3 PASS —— 最新记录含 cfg 放行 / 最新记录为 stub 时抛含 "ASR stub" /
  无记录时抛含 "no ps-asr build-script record"；`Parser::ParseFile` 对脚本 0 error。
- 复验（重跑完整 staging 管线并重启后，本人实测）：`ps.exe <config> models` 输出
  `models ready 0/6（未启用 2）` + `asr  缺少 Silero VAD 模型` —— 运行时已编译，新用户语义正确（先缺工件，而不是"永远不可编译"）。
- 影响面：只改构建脚本与验证脚本，**零 IPC 线格式变更、零索引/持久化数据结构变更 ⇒ 无需重索引**。

---

## KI-2026-11-25-05 — llama.cpp 未随应用包装配、引擎也不解析 `runtime/llama`：新用户 VLM 车道永久不可用，诊断把缺运行时误报成缺权重

- 严重性：P1（发布阻断：下载页把全部可下载工件都给到用户，VLM 仍然起不来，而唯一可见的诊断把责任指向权重）
- 发现时间：2026-11-25 07:10 CST（新用户态 staging 模型状态复查）
- 状态：**已修复（2026-11-25，构建期装配 + 运行期兜底解析 + 诊断拆分）**
- 现象：新用户态模型面板 VLM 车道显示"VLM 工件缺失"，但用户无法通过 UI 消除它 —— 面板按设计根本不列 llama.cpp。
- 根因（三段链条，逐条核对代码）：
  - `crates/ps-model/src/catalog.rs:471` 声明 `llama_cpp` 工件 `dest_rel = runtime/llama/llama-server.exe`，`:482` `BUNDLED_IDS = ["llama_cpp"]`，`:492` `is_downloadable()` 将其排除
    ⇒ 设计意图是**随应用包发布、不进下载列表**（GUI `apps/ps-gui-native/insights/ModelDownload.h:101` 正按此隐藏它）。
  - 但没有任何构建步骤真的把它放进包里：`_tmp/runtime/` 此前只有 `sherpa/`，staging 树里没有 `llama-server`。
  - 引擎也不去那里找：`open_vlm_session` 只在 `vlm_artifact_dir`（`PS_L2_MODEL_DIR` 或 `<data>/models/vlm`）根目录与其 `bin/` 下找 exe。
- 修复（三部分）：
  1. **构建期装配**：`tools/gui-verify/Build-Staging.ps1:55` 在 cargo 构建**之前**组装 `_tmp/runtime/llama` 并设硬守卫。必需集合 `llama-server.exe / llama-server-impl.dll / llama.dll / llama-common.dll / mtmd.dll / ggml.dll / ggml-base.dll / ggml-rpc.dll / libomp.dll / LICENSE-LLVM-OpenMP` 缺一不可，且必须至少存在一个 `ggml-cpu-*.dll` 分派体；缺失即 `throw` 并点名缺哪个文件（整目录缺失时给出"解压官方 win-x64 构建到 `_tmp/models/vlm/bin`"的可执行指引）。`ggml-cpu-*` 必须整套随包：装载哪一个由宿主机指令集在运行期决定，只给子集会在新旧 CPU 上加载失败。运行时本就在 `_tmp` 工作缓存里，脚本可从 `_tmp/models/vlm/bin` 或 `_tmp/models-fresh/vlm/bin` 播种，无需人工摆放（AGENTS.md §40）。
  2. **运行期兜底解析**：`crates/ps-engine/src/lib.rs` 新增 `llama_server_bundle_dir`（`<exe_dir>/runtime/llama`）、`llama_server_candidates_in`（**硬上限 4 条候选**：工件根 → 工件 `bin/` → 随包根 → 随包 `bin/`，工件目录仍优先以保持既有行为）、以及纯接缝 `resolve_llama_server_exe`（显式 `server_path` 是**唯一答案**，不可用即返回 `None`，绝不静默回退到别处 —— AGENTS.md §48 禁止的静默回退）。`open_vlm_session` 与 `heavy_vlm_exe_present` 共用同一条解析链，展示与实际装载不可能得出不同结论。
  3. **诊断拆分**：`heavy_vlm_artifacts_present` 拆为 `heavy_vlm_exe_present` ∧ `heavy_vlm_pair_present`，`model_status` 经新增 `Self::vlm_lane_status` 输出两条互斥文案 —— `缺少 llama-server 推理运行时（应用包 runtime/llama）` 与 `缺少 VLM 权重（GGUF 与 mmproj）`，不再用一句"工件缺失"混淆两种完全不同的修复动作。
- 许可证：`llama.cpp` 为 MIT。仓库新增 `third_party/llama.cpp/LICENSE`（MIT 原文，
  `Copyright (c) 2023-2026 The ggml authors`，sha256
  `94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d`），构建期总是拷成
  `runtime/llama/LICENSE-llama.cpp`；`libomp.dll` 随包同名
  `LICENSE-LLVM-OpenMP`（Apache-2.0 WITH LLVM-exception）。`THIRD_PARTY.md` 增加条目，
  `MODEL_BOM.json` 的 `llama_cpp` 条目补 `LICENSE-LLVM-OpenMP` 及其 sha256 与
  `distribution_note`（BUNDLED/装配集/junction/解析顺序/两份 NOTICE）。
  注意：预编译二进制不进 cargo deny 的 crate 依赖图，许可证合规由 BOM + NOTICE 承担。
- 测试：新增 4 条单测 —— `llama_server_bundle_dir_sits_under_the_executable_directory`
  （随包目录形状）、`resolve_llama_server_exe_honours_the_explicit_path_only`
  （显式 `server_path` 是唯一答案，不可用即 `None`，绝不静默回退）、
  `heavy_vlm_exe_present_honours_the_configured_path_only`、
  `vlm_lane_status_names_the_missing_half`（四条分支文案互斥且唯一）。
  `cargo fmt --all -- --check` 通过；`cargo clippy -p ps-engine --all-targets
  --all-features -- -D warnings` 通过；`cargo test -p ps-engine --lib` 全绿。
- 刻意权衡：不给"工件目录命中随包目录"这条分支写单测。`artifact_root()` 会被同 crate
  其他测试的 `set_model_dir_override` 钉到 `_tmp/models`，任何依赖
  `<data>/models/vlm/bin` 的断言都跨测试 flaky。改由纯接缝函数（可注入目录）+ 下面
  的端到端实测共同覆盖，不用 flaky 断言换覆盖率。
- 影响面：**零 IPC 线格式变更、零索引/持久化结构变更 ⇒ 无需重索引**。
  `models` 帧只是 `detail` 文案变化，字段与顺序不变；`lanes` 帧不变。
- 实测（2026-11-25，本机 Release staging，空索引 0 docs / 0 roots）：
  1. 装配：`Build-Staging.ps1 -Configuration Release -SkipGui
     -ModelsSource _tmp/models-fresh` 输出
     `seeded llama.cpp runtime from _tmp/models/vlm/bin` +
     `llama.cpp runtime ready`；`runtime/llama` = 25 文件 / 43.21 MB（含两份 NOTICE），
     `Finished release in 3m28s` 零 warning。
  2. 只随包运行时、无任何权重（新用户刚装完）：
     `lanes --l2 true` 后 `models` 输出 `off vlm 缺少 VLM 权重（GGUF 与 mmproj）`
     —— 修复前此处是笼统的"工件缺失"，用户会去下已经存在的运行时。
  3. 仅补两份 gguf（`Qwen3.5-0.8B-Q4_K_M.gguf` + `mmproj-Q8_0.gguf`，
     **不放 `bin/`**，即 `llama-server` 唯一来源就是 `runtime/llama`）：
     `READY vlm 工件就绪，按需装载` 且 `index` 帧 `heavy_enabled=true`
     —— 兜底解析生效的判定性证据。
  4. 中间态（只补权重、未补文本向量 light plane）：
     `off vlm 重型车道未运行（后台服务未启用）`。真实原因是
     `heavy_available` 还要求 `models.is_some()`（缺 `model_quantized.onnx`），
     文案把"基础工件缺失"说成"后台服务未启用"，属于误导 —— 另立
     KI-2026-11-25-06 记录，本轮不改 production code。
  5. 收尾：4 份副本用硬链接挂载后按 `File.Delete` 摘除，`_tmp/models` 原件字节数不变，
     `models-fresh` 回到 0 文件，`lanes --l2 false` 恢复出厂默认
     （`models ready 0/6（未启用 2）`），staging 保持可供 new-user 实测的状态。
  6. `llama-server.exe` 只有 9216 B：它是 launcher stub，实体在
     `llama-server-impl.dll`。这正是必需集必须同时包含两者的原因，缺其一即构建失败。

---

## KI-2026-11-25-06 — 只下载 VLM 权重而未下载文本向量时，VLM 车道文案误报为"后台服务未启用"

- **2026-12-06 更新：已修复。** `model_status()` 现在通过
  `Engine::heavy_lane_block_reason(worker_present, gate_enabled, light_plane_ready, artifacts_present)`
  计算真实阻断原因（`PS_HEAVY=0` / 文本向量平面未就绪 / 重型模型工件缺失 / 后台服务未启用），
  `model_lane_status` 与 `vlm_lane_status` 仅在工件就绪时消费该原因并输出
  `重型车道未运行（<真实原因>）`。回归测试：`heavy_lane_block_reason_names_the_real_blocker`
  （5 分支）与两处车道投影测试。

- 严重性：P2（新用户可遇到：下载页可以只勾 VLM 两项；文案指向错误，用户会去找"后台服务"开关）
- 发现时间：2026-11-25 22:40 CST（KI-2026-11-25-05 端到端验证过程中撞到的中间态）
- 状态：**已修复（2026-12-06）**。原先为避免 UAT 门前动状态机而延后；RC 修复窗口以纯投影 helper 落地，不触碰状态机与 IPC 线格式。
- 现象：`models-fresh` 里放 `vlm/Qwen3.5-0.8B-Q4_K_M.gguf` + `vlm/mmproj-Q8_0.gguf`、
  但不放文本向量（根目录 `model_quantized.onnx` / `onnx_model_quantized.onnx`）时，
  `lanes --l2 true` 后 `models` 显示
  `off  vlm  重型车道未运行（后台服务未启用）`，而后台服务其实活着（`ping` 正常返回 pong）。
- 根因：`crates/ps-engine/src/lib.rs:4359` 的
  `heavy_available = models.is_some() && heavy_lanes_enabled() && heavy_artifacts_present(...)`
  里 `models` 是 light plane，需要文本向量工件才能建立；文本向量缺失 ⇒ `heavy_queue = None`
  ⇒ `heavy_enabled = false`。而 `vlm_lane_status` 的分支顺序是
  `ready && !heavy_enabled` 先于 readiness，且该分支只有一句"后台服务未启用"，
  无法区分"heavy worker 因基础工件缺失而未创建"与"用户真的关了后台服务"。
- 判定性证据：同一目录树补上 `onnx_model_quantized.onnx` + `tokenizer.json` 后，
  `index` 帧 `heavy_enabled=true`，VLM 立刻变成 `READY 工件就绪，按需装载`。
- 建议修法（待批准）：把 heavy 不可用的原因做成显式枚举
  （`LightPlaneMissing` / `GateOff` / `NoArtifacts`）并由 `vlm_lane_status` 消费，
  让"缺少文本向量模型（下载页 BGE/向量项）"与"后台服务未启动"分开显示；
  需要新的纯接缝入参与 4→6 条分支单测，属可测的纯函数改造。

---

## KI-2026-11-25-07 — 应用内模型下载完成后车道不热生效，且 bge 车道把"本进程从未装载"误报成"BGE工件缺失"

- 严重性：P1（新用户主路径被误导；语义文本检索静默失效）
- 发现时间：2026-11-25 10:03 CST
- 状态：已修复（2026-12-04）—— 见本条末尾"修复记录"。
- 现场：staging 实例 `OmniRepere.exe` 88400 / `personal-indexd` 130216，2026-11-25 07:35:37 本地启动。

### 现象

`ps.exe <config> models` 在 10:03 与 10:07 两次读数一致：

```text
off      bge      BGE工件缺失
```

但工件**确实在位且完整**：

| 文件 | 实测字节 | `catalog.rs` 声明 `size` | 一致 |
|---|---|---|---|
| `models/onnx_model_quantized.onnx` | 118,308,185 | 118_308_185 | ✅ |
| `models/tokenizer.json` | 17,082,730 | 17_082_730 | ✅ |

### 证据链

1. 工件落盘时刻：`models/onnx_model_quantized.onnx` CreationTime **07:54:56**、`models/tokenizer.json` **07:55:00**；即 indexd 启动（07:35:37）**之后 19 分钟**由用户通过"设置 → 模型"下载页取得。
2. 工件根解析正确，排除"下载落点错"假设：`crates/ps-engine/src/lib.rs:380 artifact_root()` 优先级为 测试 override → `PS_MODEL_DIR` → `data_dir/model`（须为已存在目录）→ `<exe_dir>/models`。实测进程环境 `PS_MODEL_DIR` 为空；`data\model` **不存在**（`data` 下无 `model` 目录）；`<exe_dir>\models` 存在 ⇒ 解析结果就是下载落点。
3. 车道名也匹配：`crates/ps-model/src/catalog.rs:169` `dest_rel: "onnx_model_quantized.onnx"`、`:187` `dest_rel: "tokenizer.json"`，均相对同一根。
4. 真正的判据来源：`crates/ps-engine/src/lib.rs:4541`

```rust
let bge_ready = self.embedder.is_some();
...
bge: Self::model_lane_status(bge_ready, bge_ready, true, true, "BGE"),   // lib.rs:4599
```

   `model_lane_status(loaded, ready, enabled, heavy_enabled, name)` 的分支（`lib.rs:4615-4652`）在 `loaded=false, enabled=true, ready=false` 时落到最后一个 `else`，输出 `format!("{name}工件缺失")`。
5. 唯一能给 `self.embedder` 赋值的是 `open_embedder()`（`lib.rs:4975`），它只在 engine 构造时调用；构造发生在 07:35，当时工件尚不存在 ⇒ 该进程生命周期内 `embedder` 恒为 `None`。
6. 对照：其余车道在诊断时**会重新检查磁盘工件** —— `heavy_ocr_artifacts_present` / `heavy_det_artifacts_present`（`lib.rs:4603`）/ `heavy_clip_artifacts_present`（`:4554`）/ `heavy_vlm_pair_present`（`:4565`）。bge 是唯一"就绪度 = 本进程是否已装载"的车道，因此也是唯一会说出与磁盘事实相反结论的车道。

### 根因

两个独立缺陷叠加：

- **A 无热生效**：应用内下载完成后没有任何路径重新打开模型平面；必须重启后台服务才生效。
- **B 诊断编造原因**：bge 就绪度取自运行时装载状态，未与磁盘工件存在性交叉验证，导致把"本进程从未尝试装载"呈现为"工件缺失"。

### 影响

- 新用户按 README/GUI 指引"安装 → 设置 → 模型 → 下载"之后，文本语义检索仍处于关闭状态，而界面声称"工件缺失"，把用户推向"再下一遍"的死循环。
- 任何依赖文本向量的召回（含单汉字语义补强、跨语言语义）在该次会话内静默缺失，日志零 ERROR，用户无从察觉。

### 修复方向

1. 新增 `Self::heavy_bge_artifacts_present(data_dir)`（复用 `MODEL_FILE_CANDIDATES` + `tokenizer.json`，`lib.rs:350-353`），照其它车道那样把 `ready` 与 `loaded` 分开传入，使 `loaded=false && ready=true` 正确显示为"工件就绪，按需装载"。
2. 下载会话结束后提供显式生效路径：优先热挂载（重新执行 `open_embedder` 并原子替换 `self.embedder`，需与在途查询做代际隔离）；若不做热挂载，则文案必须为"下载完成，需重启后台服务后生效"，并提供一键重启。

### 验收要点

- 在**后台服务已运行**的前提下下载 bge 两个工件，`models` 页不得再出现"工件缺失"；要么车道转为就绪/已装载，要么明确提示需重启。
- 下载完成后（允许一次重启）语义检索对该会话可见：用一个只有语义命中、无词法命中的查询验证 top-K 非空。
- 单测：`loaded=false, ready(disk)=true` 必须走"工件就绪"分支；`loaded=false, ready(disk)=false` 才允许"工件缺失"。

### 代码参考

`crates/ps-engine/src/lib.rs:350-353`、`380-398`、`4541`、`4599`、`4615-4652`、`4975-4991`；`crates/ps-model/src/catalog.rs:165-200`。
- 修复记录（2026-12-04）：
  - `crates/ps-engine/src/lib.rs:2139` 新增 `embedder_open_error: Option<String>`；`open_embedder`（`:5132`）改为返回 `(Option<Embedder>, Option<String>)`：
    `(Some,None)`=装载；`(None,None)`=工件缺失（正常 lexical-only）；`(None,Some(e))`=工件齐全但 open 失败（真实错误）。
  - `bge_artifacts_present`（`:5118`）与 loader 使用同一 `artifact_root`，诊断与装载不会就"位置"分歧。
  - `model_status()` 经纯投影 `bge_lane_status`（`:4724`）输出三态："已装载" / "BGE工件存在但装载失败：{error}" / "BGE工件就绪，重启服务后生效" / "BGE工件缺失"。
  - 下载后不热挂载：文案明确"重启服务后生效"，符合验收（不要求进程内热生效）。
  - 单测：`bge_lane_status_distinguishes_missing_broken_and_restart_required`（`cargo test -p ps-engine --lib lane_status` → 4 passed）。

---

## KI-2026-11-25-08 — ASR 诊断把"从未尝试打开"编造成 "ASR 打开失败"

- 严重性：P1（诊断误导，掩盖 A 类"无热生效"缺陷）
- 发现时间：2026-11-25 10:05 CST
- 状态：已修复（2026-12-04）—— 见本条末尾"修复记录"。

### 现象

`ps.exe models` 报 `off  asr  ASR 打开失败`，暗示运行时存在但打开失败。实际从未尝试打开。

### 证据

1. `crates/ps-engine/src/lib.rs:4577-4595`：诊断在**呈现时**重新计算

```rust
let reason = speech_open_plan(
        resolve_speech_artifacts(self.data_dir.as_path()),
        asr_gate_off,
        ps_asr::SHERPA_RUNTIME_COMPILED,
    )
    .err()
    .unwrap_or("ASR 打开失败");
```

   现在工件齐全（实测 `models/silero/onnx_model.onnx` 2,243,022 B CreationTime 07:57:02；`models/dolphin/model.int8.onnx` 103,729,802 B 07:57:07；`models/dolphin/tokens.txt` 504,662 B 07:57:08），preflight 返回 `Ok` ⇒ `.err()` 为 `None` ⇒ `.unwrap_or(...)` **编造**出"ASR 打开失败"。
2. 真正的一次性打开发生在 `open_speech()`（`lib.rs:4338`），仅在 engine 构造时执行；其 bail 原因写入 `tracing::debug!`（`lib.rs:5379`），在 INFO 级 `indexd.log` 中**完全不可见**。
3. 全会话 324 行日志中 speech/VAD 相关 WARN 为 0；四个进程（OmniRepere 88400 / personal-indexd 130216 / personal-queryd 90776 / personal-searchd 88136）`Get-Process -Module` 均未加载任何 sherpa/onnx DLL。

### 根因与修复方向

与 KI-2026-11-25-07 同族：诊断重算的是"当前磁盘+编译期条件"，而不是"本进程实际发生了什么"。修复应把 `open_speech()` 的尝试结果（含未尝试、bail 原因文本）存入 engine 状态，诊断原样呈现；`Ok` 且未装载必须显示为"未尝试/需重启后台服务"，禁止 `unwrap_or` 造原因。

### 验收要点

- 无 sherpa 运行时 / 工件缺失 / 已装载 / 已尝试且真失败 四种现场各自给出不同且真实的文案。
- "从未尝试"场景下诊断字符串不得包含"失败"。

### 代码参考

`crates/ps-engine/src/lib.rs:4338`、`4577-4595`、`5379`、`1040-1070`。
- 修复记录（2026-12-04）：
  - `crates/ps-engine/src/lib.rs:2151` 新增 `speech_open_error: Option<String>`；`open_speech`（`:5541`）改为 `Result<Option<Arc<SpeechPlane>>, String>`：
    `Ok(None)`=正常（gate off / 运行时未编译 / 工件不全，未尝试）；`Err(reason)`=preflight 通过但 VAD/ASR 打开失败（真实原因，如 `Silero VAD 打开失败：{e}` / `Dolphin ASR 打开失败：{e}`）。
  - Ingest 构造缓存该结果（`:4395`）；Query mirror 不拥有 speech 平面，置 `speech_open_error: None`（`:5066`），不臆造未发生的失败。
  - `model_status()` 经纯投影 `asr_lane_status`（`:4760`）：已装载 / 装载失败带真实原因 / preflight 具名原因 / "ASR工件就绪，重启服务后生效"；删除 `unwrap_or("ASR 打开失败")`。
  - 单测：`asr_lane_status_reports_real_failure_and_preflight_reason`（`cargo test -p ps-engine --lib lane_status` → 4 passed）。

---

## KI-2026-11-25-09 — per-root `files` 进度计数长时间冻结后跳变，并与 `hashes` 口径矛盾

- 严重性：P1（用户可见进度误导，正是用户多次反馈的"进度不对/卡住"）
- 发现时间：2026-11-25 09:35 CST（10:14 复核）
- 状态：已修复（2026-12-04）—— 见本条末尾"修复记录"。

### 现象与实测读数

同一 root（Z:）在 `index-status` 中同时给出两套互不相同的进度：

| 本地时刻 | `files` | `hashes` | `expected` | 由 files 得 | 由 hashes 得 |
|---|---|---|---|---|---|
| 09:28 | 6,783 → 12,168（跳变） | ~11,300 | 36,471 | 18.6% → 33.4% | 31.0% |
| 09:59:55 | 12,168 | 12,505 | 36,471 | 33.4% | 34.3% |
| 10:13:54 | 12,168 | 14,227 | 36,471 | 33.4% | **39.0%** |

`files` 自约 09:28 起**冻结 45 分钟**一动不动，`hashes` 同期以 ~123 文件/分钟稳定增长；此前还出现过 6,783 冻结 27 分钟后一次性 +5,385 的跳变。设置页显示的是 `files`，因此界面看起来"卡死"，而 CLI 的 `hashes` 却在正常推进。

108 个采样点（08:39:47–10:29:49，59 s/点）的复核结论：`files`**不是滞后，而是只在批次边界一次性补数**，
两次补数之间增量恒为 0。全会话只出现 4 次跳变：

| 本地时刻 | `files` 跳变 | 同一采样点 `hashes` 增量 |
|---|---|---|
| 09:00:19 | +6,783 | +95 |
| 09:41:23 | +5,385 | +80 |
| 10:17:25 | +4,628 | +102 |
| 10:29:49 | +1,727 | +108 |

`hashes` 逐点增量稳定在 5～173（均值 ~112/分钟，110 分钟窗口合计 +12,245），而 `files` 相邻两次跳变间隔约 36–41 分钟，
期间**完全冻结**。两口径的大小关系还会反转：09:59:55 `hashes` 12,505 > `files` 12,168；10:29:49 `files` 18,523 >
`hashes` 15,962。⇒「冻结 + 阶跃 + 大小关系双向反转」三点同时成立，因此对外百分比无论取哪个口径，都会出现分钟级静止
或倒退，必须统一为单一权威计数点（见下）。

### 根因

`crates/ps-engine/src/indexer.rs:3728-3732` 与 `:3763-3766`：per-root `files` 计数器只在 `progress_tracking == true` 时才 `fetch_add`；该标志仅在 `scan_complete` 分支置位（`:1798-1806`），并在 `apply_upserts` 之后清零。也就是说**计数器只在"完成态批处理"窗口内累计**，窗口之外 ingest 的文件全部不计数，窗口开启时一次性补上 ⇒ 必然表现为"冻结 + 跳变"。

同时 `files`（受上述门控）与 `hashes`（每个内容哈希完成即计数）是两套独立口径，分母同为 `expected`，却在同一界面上被当作同一个进度解释。

### 影响

- 设置页"已索引 / 总数"在长时间窗口内静止，用户无法区分"卡住"与"在跑"，与 KI-2026-11-01-01（已修复的分母混用）是**不同**的缺陷。
- 任何以 `files` 为基础的 ETA/吞吐估算不可用。

### 修复方向

单一进度权威：per-root 摄入进度应以"已完成 ingest 的唯一对象数"为唯一计数点，且在提交事务外也要累计（或直接把 `hashes` 提升为对外唯一口径，`files` 退为内部诊断）。两口径若必须共存，界面上必须分别命名并禁止合成一个百分比。

### 验收要点

- 长跑期间 per-root 进度**单调、连续**（采样窗口内不得出现 > 一个提交批次的静止）。
- 同一 root 的对外百分比只能有一个来源；断言 `progress <= 100%` 且与吞吐积分一致（容差 ±1 批次）。
- 回归：跨 `scan_complete` 边界（边界前/边界点/边界后）分别采样，进度增量与真实 ingest 数一致。

### 代码参考

`crates/ps-engine/src/indexer.rs:1798-1806`、`3728-3732`、`3763-3766`。

### 复核补充（2026-11-25 12:33 CST，累计 190 个采样点）

- `files` 自 **11:53**（23,518 → 29,022，单次 +5,504 跳变）起**再次冻结约 40 分钟**；同期 `hashes` 以 ~120/分钟稳定推进（28,867 → 29,530）。
- 12:33 时 `files` 29,022（79.6%）对 `hashes` 29,530（81.0%），差 508；`files` 仍低于 `hashes`，与 09:59 观测到的大小关系反转同类。
- 同一窗口 ingest 实际持续提交（`objects` 33,273 → 36,273，+3,000，`gen` 47 → 50），证明**冻结纯属计数口径问题，与流水线是否工作无关**。
- 结论不变：对外百分比必须以单一权威计数点为准，`files` 退为内部诊断。
- 修复记录（2026-12-04）：
  - `crates/ps-engine/src/indexer.rs:743` 新增 `enum ProgressTrack { Off, Complete, PartialNewOnly }`，删除 `progress_tracking: AtomicBool`。
  - `reconcile()`（`:1813`）：完整普查 → `Complete`（先发布分母、已匹配文件计入 `already_done`）；不完整普查 → `PartialNewOnly`（不再提前 `expected_files += new_files`，删除旧的 prospective 双计）。
  - `apply_upserts` / `apply_upserts_locked`（`:3668` / `:3696`）在 `applied += 1;` 后**立即**按 plan 计数（`:3827-3835`），不再等待 commit flush —— 根源是旧 `advance_progress` 在 flush 后调用、`DEFAULT_INGEST_CHUNK_OPS=40_000` 使媒体密集批次数十分钟冻结后跳变。
  - 权重：`Off` 不计数；`Complete` 计；`PartialNewOnly` 仅 `plan.old.is_none()`，且同步 `expected_files.fetch_add(1)` 保持 `M <= N`；defer 不计数、modify 不计数、重试不膨胀。
  - 删除整个 `advance_progress` 与所有 `progress_tracking` 引用；其它调用点置 `ProgressTrack::Off`。
  - 回归测试 `progress_advances_per_plan_before_the_commit_flush`（`:7450`）：`CountingBackend` 注入 commit 失败，断言 `reconcile()` 返回 Err 但 `indexed_files()==3`、`expected_files()==3`，证明计数先于 flush；`partial_` 系 4 个测试通过。
  - 权衡：按"plan 成功构建"计数，若随后 flush 失败 `indexed_files` 会短暂高估；完整普查结束时用 `store(rows.len())` 精确覆盖。权衡已记入 `_tmp/audit/ps-engine/2026-12-04-2230.md`。

---

## KI-2026-11-25-10 — 名字以 `.` 开头的文件/目录无条件跳过，点号目录内真实媒体永久不可搜

- 严重性：P2（召回损失；同时是与 Everything/Listary 的默认行为差异点）
- 发现时间：2026-11-25 08:55 CST
- 状态：已记录（待产品决策）

### 规则位置

`crates/ps-fs/src/portable.rs:119-124`：Windows `Hidden` 属性**或**名字以 `.` 开头即跳过；目录命中则整树剪枝。watcher 采用同一规则：`crates/ps-engine/src/watcher.rs:142`。

### 实测跳过构成（census 已 `settled`，为终值）

`scan expected_total=38,745 skipped_total=252`，独立复核为 **224 文件 + 28 目录**（与后端 `25 + 227` 完全一致）：

| 类别 | 条目 | 字节 | 判定 |
|---|---|---|---|
| AppleDouble `._*` | 163 | 0.64 MB | 垃圾，应跳 |
| `.DS_Store` | 41 | 0.31 MB | 垃圾，应跳 |
| `.<40hex>.parts` | 17 | 28.32 MB | 下载器分片残留，应跳 |
| 其他点文件 | 5 | 1.35 MB | 应跳 |
| 点号目录 | 28（26 `.unwanted` + 2 `.xyz <标题>`） | — | **不应整树剪枝** |

对 28 个点号目录内的真实内容实测枚举：**179 文件 / 1,169.5 MB，其中 84 个媒体文件 / 1,153.1 MB** 因祖先目录名以 `.` 开头而被剪枝，对搜索完全不可见。

### 影响与决策点

Everything / Listary 默认索引隐藏项，本项目更保守。当前实现的问题不是"跳隐藏"，而是**仅凭名字首字符 `.` 就整树剪枝**，且对目录内媒体与元数据垃圾不加区分。

三个候选（待用户拍板，未动 production code）：

1. 保持现状（召回损失固定存在，需文档说明）。
2. 分档：已知垃圾文件名模式（`._*`、`.DS_Store`、`.*.parts`）直跳；其余按**真实 Hidden 属性**判定，不再以名字首字符作为剪枝依据。
3. 增加高级设置开关"索引隐藏文件/点号目录"，默认关闭，并在设置页标注其对去重/预览的影响。

### 验收要点

- 三种策略各需覆盖：点号目录内的媒体可/不可检索、watcher 在 `.` 目录内新建文件的行为、以及 `._*` 与 `.DS_Store` 在三种策略下均不进索引。
- 目录剪枝与文件跳过必须分别可观测（当前 `skipped=227/25` 两类混在一个计数里，无法判断剪枝规模）。

### 代码参考

`crates/ps-fs/src/portable.rs:119-124`；`crates/ps-engine/src/watcher.rs:142`。
 
---
 
## KI-2026-11-25-11 — 单字 CJK 查询延迟显著高于多字查询（"随文档数超线性增长"已反证）
 
- 严重性：P3（性能观察；绝对值仍可用，但趋势与"低资源快搜索"目标相关）
- 发现时间：2026-11-25 10:41 CST
- 状态：已记录（未修改 production code，待拍板是否立项）
 
### 实测（守护进程路径 `ps benchmark`，warmup 3 / rounds 40 / top-k 20，与 36k 文件满载 ingest 并发）
 
| 查询 | p50 | p95 | p99 |
|---|---|---|---|
| `cat` | 7.04 ms | 8.97 ms | 9.79 ms |
| `mp4` | 11.74 ms | 14.01 ms | 14.86 ms |
| `高跟鞋` | 10.60 ms | 12.64 ms | 24.47 ms |
| `狗` | 32.56 ms | 36.43 ms | 39.65 ms |
| `猫` | 34.02 ms | 55.83 ms | 71.65 ms |
 
同口径 CLI 端到端净耗时（基线 = `index-status` 往返）在 16 分钟内：`猫` +17.2 → +22.7 ms（+32%）、
`狗` +20.9 → +30.3 ms（+45%），同期 object_docs 仅 +9%（19,047 → 20,774）；多字与扩展名查询同期仅 +4~5 ms。
 
### 待验证假设（尚未证明，禁止当作结论）
 
1. 单字 CJK 命中的是最高频词项，posting list 最长，展开与打分代价随文档数增长。
2. 单字 CJK 可能走与多字不同的展开分支（前缀/通配展开），其 expansion cap 与 deadline 是否真正生效未经审计。
3. 语义/向量车道在单字查询上是否被触发（本轮 `heavy_enabled=false`，embedding 未装载，需接入模型后复测）。
 
### 影响
 
- 稳定事实只有"单字 CJK 绝对延迟约为多字/ASCII 的 4 倍"；"随索引规模恶化"未复现（见 11:16 复测节），不得据此预估 100 ms+。用户已反馈"单个汉字查询不准确"，准确性问题独立于延迟，另案跟踪。
- 与 AGENTS.md 33/1 的"热路径必须有 candidate hard cap 与 deadline"要求相比，当前**未证明** cap 作用于该分支。
 
### 修复方向（未实施）
 
先加可观测性：查询规划器输出 term 数、展开 term 数、被 cap 截断的 term 数、扫描 posting 数、是否触发 deadline；
再决定收紧单字展开上限、提高单字 BM25 门槛，或把单字查询改为"文件名子串匹配优先 + 词项匹配限流"。
 
### 验收要点
 
- 36k 文档下单字 CJK p95 不超过多字查询 p95 的 2 倍。
- 文档数 20k → 40k 时单字 CJK p99 增长不超过 1.5 倍（11:16 复测：文档数 +28.9% 时 p99 反而下降 51.7%，见复测节）。
- 展开与打分受显式 cap + deadline 约束，并有指标证明 cap 生效。
 
### 11:16 复测 —— "随文档数超线性增长"假设被反证（2026-11-25 11:16 CST，同实例同进程）
 
同机同实例、同 `ps benchmark` 守护进程口径（本轮 rounds 20 / warmup 2，为降低对用户实测的干扰而减少轮次），
与 ingest 并发：Z: hashes 21,164 / 36,471 = 58.0%，object_docs 26,769。
 
| 查询 | p50 | p95 | p99 | 10:41 同口径 p99 |
|---|---|---|---|---|
| `cat` | 6.58 ms | 8.14 ms | 8.60 ms | 9.79 ms |
| `高跟鞋` | 9.01 ms | 10.59 ms | 15.55 ms | 24.47 ms |
| `狗` | 27.71 ms | 28.83 ms | 29.13 ms | 39.65 ms |
| `猫` | 25.15 ms | 29.47 ms | 29.63 ms | 71.65 ms |
 
同期 object_docs 20,774 → 26,769（+28.9%），四条查询 p50/p95/p99 **全部下降**，单字 CJK 降幅最大
（`猫` p99 −51.7%）。CLI 端到端净耗时同向：`猫` +22.7 → +18.8 ms、`狗` +30.3 → +24.0 ms。
 
结论修正：
 
- 站得住的事实：单字 CJK p50 约为 ASCII/多字查询的 **3.8~4.2 倍**（25~28 ms vs 6.6~9.0 ms），在 46% 与 58% 两个进度点稳定复现。
- **不成立**："随文档数超线性增长"。文档数更多的采样点延迟反而更低；此前 +32%/+45% 落在并发负载（NAS ingest 抖动、GUI 活动）噪声带内，不构成趋势证据。
- 本 KI 的立项理由因此收敛为"单字 CJK 绝对延迟偏高 + 用户反馈准确性差"，**不再包含**恶化趋势预期，严重性维持 P3。
- 方法学教训（写入 MONITOR 口径）：单点前后对比无法区分"索引规模效应"与"并发负载效应"。后续延迟趋势判定须在相近 ingest 速率下取 ≥5 个点，或等 ingest 结束后取静止基线复测。

---
 
## KI-2026-11-25-12 — GUI Private Bytes 在设置页打开期间单调线性增长（+0.185 MB/min，132/132 无一回落）
 
- 严重性：P2（违反 AGENTS.md 1/37 的 bounded RAM / bounded cache 原则；设置页是每个新用户必经路径）
- 发现时间：2026-11-25 10:29 CST 起疑，11:20 CST 完成统计确认
- 状态：已记录（未修改 production code；机理未证明，禁止当作已定位泄漏）
- 观测对象：用户 staging 实机实例 `OmniRepere.exe` pid 88400（会话 07:35:36 启动，未重启）
 
### 实测（133 个采样点，08:39:47 - 11:04:59，61.5 s 间隔，`Get-Counter`/Process 私有字节）
 
| 指标 | 值 |
|---|---|
| guiPriv 首/末 | 129.6 MB / 154.8 MB |
| 线性回归斜率 | **+0.185 MB/min**（约 11.1 MB/小时） |
| 单调性 | 132/132 相邻步非下降（0.1 MB 分辨率） |
| 更早窗口（08:05:47-08:32:25，另一采样器） | 124.0 → 128.3 MB，+0.162 MB/min（同量级，跨采样器一致） |
| 同期 indexd | Private 57.1-118.2 MB，均值 84.5 MB，**无单调趋势** |
| 同期四进程 Private 合计 | 190.5 → 262.1 MB，末值 261.5 MB |
 
关键判别：增长曲线**平滑**，而 `object_docs` 以 1000 为阶跃进（6251→7251→8251…），
`hashes` 才是平滑增长量。因此增长源与"已提交文档数"无关，与 1 Hz 时钟源吻合；
同时 132/132 非下降排除了"随机堆碎片"能解释的形态（碎片应出现平台期与回落）。
 
### 与历史基线的差距
 
11 月的静止基线采样（`_tmp/bench-results/resource-idle-*`，1-2 分钟窗口）GUI 私有提交为 **79.7 MB 且斜率≈0**。
本轮为 129.6 → 154.8 MB。旧基线窗口太短，不能据此判定"新回归"，只能确认"本轮观测到的水位与增长速率在历史上没有对应记录"。
 
### 未证明的候选机理（仅代码线索，未取证）
 
1. `apps/ps-gui-native/SettingsWindow.cpp:924` 设置页存活期间每 1000 ms 触发 `SubmitServiceProbe`；
   `SettingsWindow.cpp:630` `ProbeService` 每秒 `Ping()` + `GetIndexStatus()` 并复制 root 路径/计数向量。
2. `SettingsWindow.cpp:3405-3407` 每秒重新 `box_value` 一个 tooltip 并 `ToolTipService::SetToolTip` 覆盖本地值——
   每秒一次的 XAML 本地值替换是否按预期释放旧值，未经取证。
3. 每秒 `RenderServiceState` 重建状态字符串 / `Text` 与按钮 `Content`；若存在未 revoke 的事件或容器复用问题，会表现为等速泄漏。
4. `SettingsWindow.cpp:3238` `RenderRoots` 每次重建 `RootSettingsItem` 集合，但有 `lastRootSignature` 门（`SettingsWindow.cpp:3416`），
   非每秒路径，优先级低。
 
### 决定性复测方案（不改动 production code 即可执行）
 
- A：ingest 结束后保持设置页打开 30 min 采样。若斜率仍 ≈+0.185 MB/min → 驱动是设置页 1 Hz 探测，与 ingest 无关。
- B：关闭设置页 30 min 采样。若斜率归零 → 驱动确认在设置页存活期路径；若非零 → 转查 `MainWindow::StatusWorker`（`MainWindow.cpp:11849`，可见时每 5 s 一次）或托盘/通知路径。
- C：确认分配形态：对 pid 88400 取两次 heap 快照对比（`Get-Process -Module`/PerfView/`VMMap` 均可），
  区分"真实存活对象增长"与"高水位不回落"。
 
### 影响
 
- 8 GB 机器上，用户若长期停留在设置页观察索引，12 小时约 +133 MB 不可归还；与"后台几乎感觉不到存在"的产品目标冲突。
- 不是崩溃级问题，也不影响检索正确性；本轮 ERROR=0，功能无异常。
 
### 验收要点
 
- 设置页连续打开 2 h，GUI Private Bytes 漂移不超过 +10 MB，且允许回落。
- 若根因是每秒本地值/字符串 churn，修复后应给出 A/B 两条斜率曲线证明（不允许只靠"降低刷新频率"掩盖分配问题）。
 
### 12:06 加固：201 点全窗回归（同实例，扫描 72.6% 时）
 
- 全窗 08:39:47-12:06:00（201 点）GUI Private：min 129.6 / mean 148.68 / max **167.7** / last **167.7**（max == last，仍在创新高）。
- 167 点子窗线性回归 **斜率 +0.1844 MB/min，R^2 = 0.99985**；166 个相邻步中 162 步有变化、**0 步回落**。
- 同窗 indexd Private 57.1-118.2 MB（mean 88.87）**无单调趋势**；四进程合计 190.5-271.5 MB，末值 271.5 亦为新高。
  => 分配源仅在 GUI 侧，且与 ingest 的 +1000 阶跃形态完全不同形，继续指向 **1 Hz 时钟驱动的每帧分配**。
- 判据不变：A/B/C 三个复测在扫描结束后立即执行（A/B 各 30 min，C 取两次 heap 快照）。

---

## KI-2026-11-25-13 — 预览缓存受 256 MiB 字节预算硬约束且不可配置，大库下早期预览被 LRU 永久逐出

状态：已确认（P3，可配置性 / 文档） 发现：2026-11-25 全新安装实机压测 负责人：待定  
关联：压测资产索引（`_tmp/staging/OmniRepere/Release/data/previews`）长期保留

### 现象

实机扫描 3.6 万媒体文件期间，预览缓存增长到 **256 MiB 后立即停止**，之后条目数不增反降：

| 本地时刻 | 条目数 | 字节 | 距 256 MiB 余量 |
|---|---|---|---|
| 11:36:30 | 25,251 | 268,427,810 | 7,646 B |
| 11:39:21 | 25,228 | 268,432,172 | 3,284 B |
| 12:01 | 25,053 | 268,432,290 | 3,166 B |

170 s 精确差分：**删 413 / 增 390**；被删的 413 个条目 mtime **100% 落在最旧时间桶（08:10-08:19）**，
即严格按最旧端逐出、无乱序。**LRU 机制本身正确**，问题在预算大小与不可配置。

### 根因（代码取证，未改动）

`crates/ps-engine/src/preview.rs:24` `PREVIEW_CACHE_BYTES = 256 * 1024 * 1024`；:25 `PREVIEW_MAX_ENTRIES = 32_768`。
`over_limits`（:432-435）判定 `entries + 1 > MAX_ENTRIES` **或** `bytes + reserve > MAX_BYTES`，任一命中即由 LRU 从队头逐出（:406-430）；
冷启动按 mtime 升序播种（:291-315），因此重启后也会把最旧一批先读回并再次撞上限。

在当前平均 10.7 KB/条 下，条目上限需要约 3.4 GiB 才会先触发，**因此字节预算永远是实际约束**；
此前把 32,768 当作绑定上限的推断作废。

### 影响

- 媒体库达到数万规模后，预览只覆盖"最近生成的约 2.5 万条"，更早的文件每次都要**现场重新生成**（NAS 场景即重新读取原文件）。
- 表现为"预览越用越慢/越新的文件越快"，用户无法理解也无法调整——预算既不在配置文件中，也不在设置页。
- 与 KI-2026-11-25-12 叠加时更明显：GUI 侧增长 + 预览侧反复重建。
- 正确性无损，检索不受影响；属体验与可配置性缺口。

### 修复方向（未实施）

1. 预算进配置/高级设置（如 `preview_cache_mb`，建议默认 256，范围 64-2048，**必须有上限**以符合有界资源要求）。
2. 或按库规模/可用内存自适应，但仍需保留硬上限与显式覆盖。
3. 设置页明示当前预览覆盖条数与预算占用，避免"预览消失"被读成索引故障。
4. 若考虑逐出策略改进：优先保留**用户实际查看过**的条目（frequency 参与 LRU 打分），而非纯 mtime。

### 验收要点

- 预算可配置且改动后无需重建索引即生效；越界输入（0 / 负数 / > 上限）被拒绝而非吞掉。
- 给定预算下 `bytes <= budget` 恒成立（property test：随机插入/逐出序列不变量检查）。
- 差分证据：构造 N+1 个条目，最旧一条被逐出、其余顺序不变。
## KI-2026-11-25-14 — 单边超过 8192 px 的长截图被整体拒绝解码，OCR/CLIP/PicoDet/pHash 四条像素车道全部丢失

状态：已确认（P2，召回损失） 发现：2026-11-25 全新安装实机压测 负责人：待定
关联：KI-2026-11-25-15（同一批日志的文案缺陷）；AGENTS.md §4「Allocation」/§26「OOM 防护」

### 现象

本会话日志出现 2 条 `photo decode declined by policy; pixel lanes and metrics skipped`。这 2 个文件**只留下 header 级 L0 元数据**，
OCR、CLIP 向量、PicoDet 概念、pHash 相似度四条车道同时静默跳过，UI 侧无任何提示（仅 INFO 日志）。

### 取证（只读文件头，不打印路径）

| 探针 | 编码 | 宽 | 高 | 像素总数 | 违反的上限 |
|---|---|---|---|---|---|
| A | JPEG | 504 | 17,700 | 8,920,800 | `PHOTO_DECODE_MAX_AXIS`=8,192（height） |
| B | JPEG | 505 | 20,552 | 10,378,760 | `PHOTO_DECODE_MAX_AXIS`=8,192（height） |

两者面积**都远小于** `PHOTO_DECODE_MAX_PIXELS`=24,000,000（分别只有其 37.2% 与 43.2%）。
因此拒绝原因是**单边轴长**，不是面积，与日志文案（见 KI-15）不一致。

内存反证：`PHOTO_DECODE_WORST_BYTES_PER_PIXEL`=12（`crates/ps-media/src/photo.rs:62`），
两个被拒文件的最坏瞬时解码占用分别约 **107 MB / 125 MB**，
而策略明确允许的 24 Mpx 对应 **288 MB**。也就是说，被拒的两个文件比被放行的一类文件**更省内存**。
**axis 上限在这里不构成内存保护**，它只是把一个高价值类别挡在门外。

### 影响

- 长截图（聊天记录、网页整页、代码长卷、订单/账单流）是**文字密度最高、最应该可搜**的一类图像，恰好是被整条拒收的类别。
- 用户视角：文件出现在结果里（L0 有路径命中），但内容永远搜不到、无预览图、不参与相似分组，且没有任何可解释的提示。
- 计数不可观测：该拒绝只有 INFO 日志，没有独立计数器，无法回答「本库有多少图片因为轴长被跳过」。

### 根因（代码取证，未改动 production code）

- 常量：`PHOTO_DECODE_MAX_AXIS`=8,192 / `PHOTO_DECODE_MAX_PIXELS`=24,000,000（`photo.rs:32` / `:35`）。
- 调用链唯一：`crates/ps-engine/src/indexer.rs:3945-3971` → `PhotoFrame::decode`（全局 caps）→ `note_photo_decode_failure`（`indexer.rs:1245-1264`）。
- 轴长检查点：`photo.rs:775-783`（header 预检）、`:917-928`（decoder 复查）、`:1676-1682` / `:1803-1809`（两条 header 解析路径）。
- 轴长检查发生在面积闸门**之前**，因此「面积优先 + 降采样」这条自然路径没有机会执行。

### 修复方向（未实施，供拍板）

1. 首选：**面积为主闸门**，轴长降级为解码降采样目标——面积 <= 24 Mpx 即放行，按 `min(1, 8192/max(w,h))` 缩放后再解码，
   最坏瞬时占用仍受 24 Mpx × 12 B = 288 MB 约束，符合有界资源要求，且不损失文字车道。
2. 配套：长图**分段切片 OCR**（按 8192 高切块，逐块 OCR 后拼接文本），避免降采样后小字号文字不可识别——
   降采样与切片不是二选一：缩略图/CLIP 用降采样，OCR 用切片。
3. 备选：轴长放宽到 32,768 并把内存判定完全交给 `decode_admission`（改动更小，但保留 24 Mpx 面积闸门的前提下收益不如方案 1）。
4. 无论采用哪种，都需要新增可观测计数（`photo_decode_axis_declined` 等），并让 UI 在预览处显示「图片过大，仅建立文件名索引」级别的提示。

### 验收要点

- 同型 fixture（等价的 504×17,700、505×20,552 合成图，不含真实素材）必须**解码成功并产出 OCR 文本**。
- 边界：axis 8,191 / 8,192 / 8,193，面积 24,000,000−1 / = / +1，各自行为与错误类型一一对应。
- 峰值内存：长图降采样路径的瞬时解码缓冲不超过 `area_after_scale × 12 B`（property test + 峰值采样）。
- 长图分段 OCR 的分段数必须有上限（例如 <= 16 段），超限降级为降采样单图，符合有界队列/有界 I/O 要求。

---

## KI-2026-11-25-15 — `MediaError::TooLarge` 三种成因共用一句文案，长图被拒时被报成「像素数超策略」，直接误导取证

状态：已确认（P4，可诊断性） 发现：2026-11-25 全新安装实机压测 负责人：待定
关联：KI-2026-11-25-14（本缺陷正是其归因困难的直接原因）；AGENTS.md §31「Error Type」/§32「日志」

> RC8（2026-12-06）已修复：`DecodeRefusal` 区分零尺寸/轴超限/面积超限/平面溢出，Display 按成因输出；
> 边界与文案测试覆盖。以下为原始取证记录。

### 现象与误导性

日志 `photo decode declined by policy; pixel lanes and metrics skipped` 的下一句语义是「N pixels above policy」，
但 KI-14 已实测证明这两个文件是**轴长**越界、面积合规。文案与实际命中的上限不符。

实际后果（本轮真实发生，非假设）：该文案把取证方向引向「制品与源码不一致 / 二进制里是旧的阈值」，
按此错误假设核对了 git 历史与制品构建时间戳之后才被排除，**浪费一整轮排查**。
AGENTS.md §31 明确禁止依赖错误字符串承载业务语义，这里的文案正是反面案例。

### 根因（代码取证，未改动）

`MediaError::TooLarge` 在 4 个语义不同的位置被构造，却共用一个 Display：

| 构造点 | 真实含义 |
|---|---|
| `photo.rs:1806-1808` | header 尺寸为 0 或单边轴长超限 |
| `photo.rs:1679-1681` | 同上（另一条 header 解析路径） |
| `photo.rs:919-921` | decoder 阶段单边轴长超限 |
| `photo.rs:926-927` | 总面积超限 |

Display 只有一句（`photo.rs:215-217`），既不带 `w/h`，也不带「违反的是哪一个上限」。
零尺寸（w=0 或 h=0，通常是损坏文件）会打印成「0 pixels above policy」——语义完全错误。

### 修复方向（未实施）

1. 拆分变体：`AxisExceeded { w, h, axis_cap }`、`AreaExceeded { w, h, area_cap }`、`ZeroDimensions { w, h }`；
   保留 `TooLarge` 作为兼容别名或直接替换（内部错误类型，无外部契约）。
2. 日志追加 `w`、`h`、`reason`、`limit` 四个字段；**默认级别不写完整路径**（§32）。
3. 零尺寸不得再输出「N pixels above policy」，应输出「dimensions missing/zero」。
4. 与 KI-14 的计数器合并：拒绝原因分布可直接从该日志聚合，无需再手工解析文件头。

### 验收要点

- 三类原因各有独立断言：轴超限 / 面积超限 / 零尺寸，Display 文本互不相同且各自含正确数值。
- 边界：axis cap / cap+1，area cap / cap+1，w=0、h=0、w=0 且 h=0。
- 日志回归：给定损坏 header，输出中不得出现「0 pixels」。
- 属性测试：对任意 (w,h) 输入，错误变体与「实际被违反的上限」集合一致（无越界、无错标）。

---


## KI-2026-11-25-16 — 状态行 `hashes=Xc/0r` 漏算采样车道：14.3% 的文件"无归属"，「按设计采样」与「哈希静默失败」不可区分



**优先级 P4（可观测性 / 计数口径）** ｜ **状态：已记录，未修改 production code** ｜ 发现方式：2026-11-25 新用户全新安装 staging 实机压测（5 h 10 m 首扫）+ 只读枚举独立对账。

> RC8（2026-12-06）已修复：新增 `hash_samples`/`hash_failures` 会话计数，全量与采样读失败均 WARN，
> 状态行扩展为 `hashes=Xc/Yr/Zs/Wf`，IPC/UAT 同步；以下为原始取证记录。



### 现象



`ps-cli` 状态行按 root 打印 `hashes={computes}c/{reuses}r`。本次实机终值：



```
root #1  files=2,249   hashes=1,773c/0r
root #2  files=36,244  hashes=31,204c/0r
合计      files=38,493  computes=32,977  reuses=0
差额      38,493 - 32,977 = 5,516 （14.3%）
```


读者看到"文件数 38,493 但只有 32,977 次哈希"时，无法判断这 5,516 个文件是：



1. 按设计走了采样车道（正常），还是

2. 哈希读取失败被吞掉（异常，且去重/相似分组对这些文件永久失效）。



两者在状态行上完全同形，而失败路径只写 `tracing::debug!`，默认 INFO 级别下**一行都看不到**。



### 证据：差额 5,516 与「> 64 MiB 文件数」逐位相同



- 用只读枚举复刻扫描器策略（Hidden/点号整树剪枝、不跟随 reparse；`enumErr=0`、`denied=0`），实测可见文件中 `size > 64 MiB` 者 **n = 5,516**，与差额**完全一致**。

- 因此本次运行 **哈希成功率 100%**：32,977 次全量 BLAKE3 + 5,516 个按设计采样 = 38,493，**不存在任何静默哈希失败**。

- 也就是说：**结果是好的，但可观测性不足以证明它是好的** —— 这个结论此前只能靠外部枚举反推，属于典型的"审计成本被转嫁给读者"。



### 代码定位



| 位置 | 事实 |

| --- | --- |

| `crates/ps-engine/src/identity.rs:50,76` | `HASH_CAP_DEFAULT = SAMPLE_DEDUPE_MIN_BYTES = 64 MiB` |

| `crates/ps-engine/src/identity.rs:1137-1139` | `should_sample(size, cap) = cap > 0 && size > SAMPLE_DEDUPE_MIN_BYTES && !should_hash(size, cap)`，在默认 cap 下等价于 `size > 64 MiB` |

| `crates/ps-engine/src/indexer.rs:3164-3184` | 全量哈希车道：成功 `hash_computes += 1`（3177），stat-identical 复用 `hash_reuses += 1`（3170），失败仅 `debug!(path, error, "hash skipped")`（3181） |

| `crates/ps-engine/src/indexer.rs:3185-3225` | 采样车道：`sample_hash_into()` 成功/失败**都不触碰任何计数器**，失败同样只是 `debug!(..., "sample skipped")`（3221） |

| `crates/ps-ipc/src/messages.rs:728-730` | `RootStatus` 只有 `hash_reuses` / `hash_computes` 两个字段，没有 sampled / failed 位置 |

| `apps/ps-cli/src/main.rs:1253` | 状态行格式 `hashes={}c/{}r`，因此缺的字段在 UI/CLI 上不可能补齐 |



### 影响



- **取证成本**：本次为判定"有没有静默失败"，额外做了 38k 条目的全树独立枚举（含 NAS 往返），若没有独立枚举手段就只能保守报成"疑似丢哈希"。

- **同族缺陷已成模式**：KI-2026-11-25-01（进度 100% 混用普查分母与 heavy 深度分析）、KI-2026-11-25-15（三种拒绝成因共用一句文案）、本条（三条车道两条不计数）—— 共同根因是**状态行按实现内部结构命名，而不是按用户可判定的语义命名**。建议整改时统一按"每个被摄入的文件必须在某一车道有且仅有一个归属"作为设计约束。



### 建议修法（不改语义，仅补观测）



1. `RootStatus` 追加 `hash_samples: u64` 与 `hash_failures: u64`（wire 只在尾部追加字段，向后兼容）。

2. `indexer.rs` 采样车道成功处 `hash_samples += 1`；两条失败路径统一 `hash_failures += 1`，并把 `hash skipped` / `sample skipped` 从 `debug` 升为 `warn`（带 `path`、`size`、`reason`、`error`），使"哈希失败"成为可被告警的事件。

3. 状态行改为 `hashes={c}c/{r}r/{s}s/{f}f`，并保证不变量 `files == computes + reuses + samples + failures + below_min_unhashed`（把"既不哈希也不采样"的极小文件也显式化），不变量不成立时打印 `⚠ hashes accounting mismatch`。

4. 设置页高级项暴露 `hash_cap_bytes`（当前 64 MiB 为常量），与"采样窗口 64 KiB 首/尾"一起展示，便于解释为什么大文件没有全量哈希。



### 验收



- 单测：`size = 64 MiB`（哈希车道，computes+1）/ `64 MiB + 1`（采样车道，samples+1）/ 注入读失败（failures+1 且出现 WARN）。

- 不变量测试：任意混合语料摄入完成后，状态行满足上述等式；人为使 `samples` 不计数时不变量检查必须失败。

- 实机回归：全新首扫后 `computes + reuses + samples + failures == files`；`hash_failures == 0` 时日志不得出现 hash/sample skipped WARN。



### 附带 UAT 缺口（同次实机发现，非缺陷）



- `hash_reuses` **全程为 0**：stat-identical 复用优化在 5 h 真实运行中从未触发（新用户全新首扫，没有旧 identity 可复用）。该分支目前只有单元测试证据，缺少真实集成证据。

- 建议补一条增量 UAT：首扫完成 -> 触碰/重命名少量文件 -> 触发 watcher 增量重扫 -> 断言 `hash_reuses` 显著大于 0 且 `hash_computes` 增量远小于文件数。



---


## KI-2026-11-25-17 — 视频封面被预览缓存逐出后永久空白：查询侧只读、`ensure` 拒绝非图片扩展名、GUI 对视频跳过兜底解码

状态：已确认（P2，用户可见功能缺陷） 发现：2026-11-25 staging 实机（沿用压测索引，未重建） 负责人：待定
关联：KI-2026-11-25-13（本条**修正**其「影响」一节对视频的结论）；AGENTS.md §37「Cache」/§12「业务场景测试」/§13「性能测试」

### 现象

用户报告「有些视频的缩略图没有」。同一列表中图片行看起来完全正常，因此缺陷只在视频上暴露。

### 现场读数（当前 staging 实例，压测索引原样沿用）

`ps index-status`：`object_docs=38495 content_docs=43101 pending=0 heavy=0 heavy_enabled=true census_settled=true`
两个启用根目录均已完成摄入（`#1 files=2249 expected=2274 skipped=25`，`#2 files=36244 expected=36471 skipped=227`），`skipped` 合计 252，**远小于**下面缺失的规模。

对两个根目录做独立全树枚举（`_tmp/scratch/probe_thumb2.py`，按 `path_object_id` 的 FNV-1a over `lexical_normalize` OsStr 逐字节复刻，拼写以照片命中率 198/300 校准为原始盘符形式）：

| 根目录 | 图片数 | 有封面 | 覆盖率 | 视频数 | 有封面 | 覆盖率 |
|---|---|---|---|---|---|---|
| #1 `W:\downloads\complete\other` | 1,434 | 0 | **0.0%** | 766 | 0 | **0.0%** |
| #2 `Z:\Library\电影\Other` | 26,885 | 19,658 | 73.1% | 7,522 | 5,253 | 69.8% |

`data/previews` 实际状态：**24,911 条目 / 268,423,617 B = 256.00 MiB，正好钉在 `PREVIEW_CACHE_BYTES` 上限**，平均 10,775 B/条。

三条互相咬合的算术，排除了「从未生成」以外的解释：

1. `19,658 + 5,253 = 24,911`，**恰好等于目录里的全部条目数** → 缓存 100% 被后摄入的 #2 独占，#1 一条不剩。
2. 请求写入的媒体条目 = `2,200 (#1) + 34,407 (#2) = 36,607`；保留 24,911 → **逐出 11,696**，#1 的 2,200 条必然全部落在其中。
3. 幸存条目 mtime 全部落在 **09:22:15–12:46:15** 单一窗口（小时桶 4576 / 7562 / 6838 / 5935），即只留下摄入末尾的一段连续时间，与 KI-13 已验证的「严格按最旧端逐出、无乱序」一致。

**反证实验（证明写入链路对 #1 正常）**：`ps reanalyze 1 0xe585d9fa4b805dc6`（#1 内一张普通 137 KB 图片）→ `state=done error_code=0`，
对应 `e585d9fa4b805dc6.jpg` 由 `不存在` 变为 `存在`；同时条目总数仍为 24,911、字节仍为 256 MiB，即**新 admit 立刻逐出了一条最旧条目**。
故 #1 的封面在首扫时确实写入过，缺失只能来自逐出。

### 根因（代码取证，未改动 production code）

预览条目只有两个生产者，且**都只在摄入侧**：

- 图片：`crates/ps-engine/src/indexer.rs:3250` `cache.insert_frame(...)`（共享解码路径），无帧时回退 `cache.ensure(...)`。
- 视频封面：`crates/ps-engine/src/indexer.rs:2276` `store_video_cover()`，取 ffmpeg 首关键帧后 `insert_frame`；调用点 `:2450`（heavy `VideoAnalyze`）、`:4205`、`:4221`（light 单次 fan-out）。

读取侧无法自愈，是三重叠加：

1. `crates/ps-engine/src/lib.rs:4934`：查询进程 `preview: PreviewCache::open_read_only(data_dir)` —— 边界本身正确（写入权归摄入面）。
2. `crates/ps-engine/src/preview.rs:183-189`：`ReadOnly` 下条目缺失直接 `Err(NotFound)`，永不生成。
3. `crates/ps-engine/src/preview.rs:191-193`：**即便在 `Generate` 模式**，`!is_photo_ext(ext)` 直接 `Err(Unsupported)` —— 所以连摄入面的 `ensure` 也无法回填视频封面，视频封面唯一来源是再跑一次关键帧抽取。
4. `apps/ps-gui-native/MainWindow.cpp:8449-8460`：GUI 的 WIC 兜底解码被 `sourceIsVideo` 显式跳过，注释即写明「the ingest plane's cached first keyframe is the only bitmap a video row ever shows. A miss therefore stays blank」。

图片之所以看起来正常：同一处 `!sourceIsVideo && declared <= MaxPreviewFallbackSourceBytes` 分支会由显示层自己解码原文件（不回写缓存）。
**同一份缓存预算、同一次逐出，图片有兜底、视频没有** —— 这就是「只有视频掉缩略图」的不对称来源。

预算侧根因沿用 KI-13：`crates/ps-engine/src/preview.rs:24` `PREVIEW_CACHE_BYTES = 256 MiB` 为编译期常量、不可配置；
在 10.8 KB/条均值下 :25 `PREVIEW_MAX_ENTRIES = 32_768` 需约 3.4 GiB 才会先触发，**字节预算永远是实际约束**，
而 `preview.rs:21-23` 注释断言该预算「sized to outlive the corpus」在 ~3.6 万媒体文件处已被现场数据证伪。

### 对 KI-2026-11-25-13 的修正

KI-13「影响」一节写的「更早的文件每次都要**现场重新生成**」**只对图片成立**。对视频，重新生成在查询面根本不存在（根因 2/3/4），
因此 KI-13 把本缺陷误判为纯「体验/可配置性缺口（P3）」：实际是**不可恢复的用户可见功能缺陷**，本条按 P2 单列，KI-13 的预算与可配置性结论仍然有效。

### 影响

- 媒体库超过约 2.5 万条预览后，**较早的视频行永久无缩略图**，重启、刷新、重新打开设置页都不会恢复；唯一恢复手段是重跑抽取（`reanalyze` / `reindex`）。
- 多根目录场景下呈「整根目录全空」的观感（本例 #1 的 2,200 个媒体文件 0% 覆盖），用户极易读成「这个盘没索引上」，而 `index-status` 明确显示该根 2,249 个文件已摄入。
- 检索、去重、相似度、正确性均无损；缺的只是展示层位图。
- 违反 AGENTS.md §12 业务场景测试精神：真实多媒体目录 + 数万文件的展示面回归从未覆盖「缓存被逐出之后」这一状态。

### 修复（2026-11-26 实施，未改 index / IPC 结构）

采用方向 1 的独立域方案，不改索引格式与 IPC 协议，**既有 staging 索引无需重建**：

- `crates/ps-engine/src/preview.rs`：新增 `COVER_DIR_NAME = "covers"`、`COVER_CACHE_BYTES = 128 MiB`、`COVER_MAX_ENTRIES = 65_536`；`PreviewCache` 的字节/条目上限从编译期常量改为实例字段（`budget_bytes` / `max_entries`，`with_dir` → `with_domain`），LRU 账本、扫描重建与逐出全部按所在域计算。
- 新增 `Previews` 聚合：照片预览沿用 `data/previews`（256 MiB），视频封面写入 `data/covers`；`insert_cover()` 只进封面域，`ensure(video)` 先查封面域、再回退照片域以兼容旧库中尚未被逐出的封面；`remove()` / `clear()` 覆盖两域。
- `indexer.rs store_video_cover()` 改写 `insert_cover()`；查询面 `open_read_only()` 在封面域不存在时返回可服务的只读实例，但不创建目录（目录由下一次摄入写入时创建）。
- 域隔离的直接回归：`photo_traffic_cannot_evict_a_video_cover`。照片洪峰造成的 11,696 次逐出不再触及封面域。

验证：`cargo fmt --check`、`cargo clippy -p ps-engine --all-targets --all-features -- -D warnings` 通过；`preview::tests` 39 项全通过；`preview.rs` 行覆盖 1050/1050（`cargo llvm-cov`，报告 `_tmp/coverage/preview.lcov`）。逐行审计记录见 `_tmp/audit/preview/`。

未完成（需产品决策 / 涉及 IPC）：`data/covers` 只能由摄入面写入，**本次修复前已被逐出的约 3,000 个历史封面**不会自行恢复。要补回它们需要方向 3 的「有界空闲回填通道」：新增幂等 IPC 命令 + MaintenancePool 预算，单请求、带 deadline，不在搜索热路径同步等待；该通道会改动 `ps-ipc`，需与相关模块负责人协调后再实施。预算配置化（方向 2，`preview_cache_mb`）一并延后。

### 后续方向（部分未实施，待批准）

1. **封面脱离图片字节预算**：视频封面尺寸固定（256 px q75，实测约 10 KB），给独立目录/独立 LRU 域与独立预算。按本例 8,288 个视频约 85 MB 即可**全覆盖**，不必与照片争抢同一 256 MiB。
2. **预算进配置**（承接 KI-13 方向 1，`preview_cache_mb`，默认 256、范围 64–2048，必须保留硬上限以符合有界资源要求），并让注释与实测一致。
3. **有界按需回填通道**：保持查询面 `ReadOnly` 边界不动，新增低优先级封面回填（复用 `reanalyze` 的单对象幂等语义，或由 GUI 兜底改走 ffmpeg 首关键帧并经摄入面写回）。必须单请求、带 wall/deadline 上界、走 MaintenancePool 预算，**不得在搜索/滚动热路径上同步等待**。
4. **可观测性**：`PreviewCache` 暴露按类别逐出计数与「视频封面覆盖率 = 有封面视频数 / 视频对象数」，进 `doctor` / `index-status`，使缩略图缺失成为可判定读数而非靠肉眼发现（同族问题见 KI-2026-11-25-16「状态行按实现内部命名」）。
5. **逐出打分改进**（KI-13 方向 4）：frequency 参与打分，用户实际查看过的条目优先保留。

### 验收要点

- 单测：`Generate` 模式对 `.mp4` 调 `ensure` 仍返回 `Unsupported`（不放宽既有边界）；新增回填入口对 `.mp4` 成功、对不可解码容器返回可判定错误且不 panic。
- 边界测试：预算 = N 条封面时插入第 N+1 条，按所选策略（封面豁免 / 封面独立预算）断言保留对象与逐出顺序；`Boundary-1 / Boundary / Boundary+1` 三档。
- 集成：把预算压到低于语料规模 → 触发逐出 → 再次查询同一视频必须拿到封面（自愈或回填后命中），且 `bytes <= budget` 恒成立（property test：随机插入/逐出序列不变量）。
- 实机回归：staging 压测索引上「视频封面覆盖率」> 99%，且 #1 根目录不再为 0%。
- 资源有界：并发搜索下回填使前台 p95 恶化 ≤ 10%，回填内存增量有硬上限，空闲时不驻留。

### 代码参考

`crates/ps-engine/src/preview.rs:24`（预算常量）/ `:163`（`entry_path`）/ `:167`（`ensure`）/ `:183-189`（ReadOnly 缺失即 NotFound）/
`:191-193`（非图片扩展名 Unsupported）/ `:230`（`insert_frame`）；
`crates/ps-engine/src/lib.rs:4934`（查询面 open_read_only）；
`crates/ps-engine/src/indexer.rs:2276`（`store_video_cover`）/ `:2450`、`:4205`、`:4221`（视频封面调用点）/ `:3250`（图片预览写入）；
`apps/ps-gui-native/MainWindow.cpp:8449-8460`（视频跳过兜底解码）；
复现脚本 `_tmp/scratch/probe_thumb.py`、`_tmp/scratch/probe_thumb2.py`、`_tmp/scratch/pick_w2.py`（`_tmp` 可整体删除）。

---

## KI-2026-11-26-01 查询侧 CLIP 文本塔契约断裂（P0）

> 已修复（提交 `434ad8e`）：`clip.rs` 同时接受烘焙 `text_embeds` 与上游 `last_hidden_state` + `text_dense.safetensors`；
> 输出名缺失走 `ClipError::MissingOutput`，不再 panic。以下为原始取证记录。

**发现**：2026-11-26 20:25 CST，staging 压测实例（启动 07:06:37，HEAD `9db2a3c`）。

**现象**：用户首次查询后，`data\logs\personal-queryd.stderr.log` 反复出现：

```
thread 'ps-exec-model-0' (12644) panicked at ...ort-2.0.0-rc.13\src\session\output.rs:192:41:
no output named `text_embeds`
warn: image vector plane deadline: timeout: lexical query exceeded 2000ms deadline
```

截至 20:25 累计 109 块，与查询次数一一对应；首次出现紧跟 11-25T23:06:37Z（07:06:37 CST）启动后的第一次查询。

**证据**：

- `models/clip/text_tower.onnx`（135,336,307 B）用 onnxruntime 检查：INPUTS `input_ids`/`attention_mask`，OUTPUTS 仅 **`last_hidden_state` [batch, seq, 768]**。
- 同目录 `vision_tower.onnx` OUTPUTS `image_embeds` [batch, 512]；`data/image-vectors.bin` 24,077,832 B 且 20:25:15 仍在增长 → 摄入面正常。
- `models/clip/text_dense.safetensors` 仅含 `linear.weight` [512, 768]（1,572,984 B），Dense 未烘焙进图。
- `crates/ps-model/src/clip.rs:212` 用 `outputs["text_embeds"]`（Index 访问，缺失即 panic）；`:6`、`:122` 注释假定 pooling+Dense 已烘焙。
- `text_dense` 全仓仅 `crates/ps-model/src/catalog.rs:342`（下载声明）与 `:345`（dest_rel）两处，**无加载/应用实现**。

**根因**：预发布多语言 Embedding 切换采用上游 M-CLIP ONNX 导出（仅 `last_hidden_state` + 外置 Dense），而 Rust 契约仍要求烘焙后的 `text_embeds`；输出名缺失走 Index 访问 panic，而不是返回可判定错误。

**影响**：

- 查询侧图文语义平面本会话 100% 不可用（与 KI-26-01 session 内「image-vectors.bin 启动未加载」叠加）。
- 每次查询固定撞 `lexical query exceeded 2000ms deadline`，前台查询延迟被拉满 2 s。
- 索引侧不受影响（vision 塔/OCR/BGE/caption 正常）。

**修复方向**：

1. （推荐）`clip.rs` 支持 `last_hidden_state`：CLS pooling `[batch, 0, :]` × `linear.weight` [512,768] → L2 归一化；加载 safetensors；`outputs.get(name).ok_or(ClipError::MissingOutput)` 替代 Index。
2. 或重新导出烘焙 pooling+Dense 的 `text_tower.onnx`，恢复 `text_embeds` 契约。

**验收要点**：

- 单测覆盖两种输出名契约；缺失输出名返回 `ClipError`，不 panic。
- 实机中文查询（"高跟鞋"等）图像语义召回生效，queryd stderr 增量 panic = 0。
- 语义平面不再固定撞 2 s deadline，查询 p95 恢复基线；向量 L2 范数=1、维度 512。

**代码参考**：`crates/ps-model/src/clip.rs:212`、`:262`、`crates/ps-model/src/catalog.rs:327`/`:342`；UAT 报告 `documents/UAT/2026-11-26/UAT_LIVE_MONITOR_2026-11-26.md` §33。

---

## KI-2026-11-26-02 heavy 缺少分类型完成计数与耗时直方图（P2）

**发现**：2026-11-26 21:41 CST，staging 压测实例（HEAD `cc84a4a`）。

**现象**：`ps index-status` 只暴露聚合 `heavy_done`（`HEAVY_DONE_KIND_PHOTO` + `HEAVY_DONE_KIND_VIDEO` 之和），没有任何 per-kind 完成数、排队深度、单任务耗时的可观测指标；日志中 `PS_INDEX_TIMING` 未启用（0 行），因此 photo/video 的平均速度只能靠 caption 侧车 mtime 间接推导（见 UAT §37.3）。

**影响**：无法直接回答"每类任务速度多少"，也无法在索引过程中定位是 photo 还是 video 拖慢进度；性能回归缺少分类型基线。

**修复方向**：

1. 在 index-status 增加 `heavy_done_photo` / `heavy_done_video`、`heavy_pending_photo` / `heavy_pending_video`（来自已有 state 键，`state.rs:702-703`）。
2. 默认开启轻量直方图：每类任务耗时分桶计数（如 0.5s/1s/2s/5s/10s/30s/60s+），bounded 固定数组，无需日志。
3. 可选 `PS_INDEX_TIMING=1` 时落 `target=ps_index_timing` tracing 行（探针已存在，`indexer.rs:6195-6210`）。

**验收**：新增字段有单测（0/最大桶/溢出钳制）；索引跑 100 个任务后两类计数与直方图单调一致；`index-status` 输出向后兼容。

---

## KI-2026-11-26-03 heavy backlog 是移动分母，进度口径会漂移（P2）

**发现**：2026-11-26 21:41 CST，staging 压测实例。

**现象**：`heavy` 值随新文件发现与完成同时变化（07:42 为 34,295，21:41 为 19,645），但 census 总量约 36,572（image 28,319 + video 8,253）。若设置页以 `heavy_done / heavy` 显示百分比，分母变化会导致"进度倒退"或"提前 100%"。

**影响**：与 KI-2026-11-01-01（进度混用普查分母与 heavy 深度）、KI-2026-11-01-02（深度截断）同源；用户已多次反馈进度显示不可信，本次明确记录 heavy 侧的移动分母属性。

**修复方向**：进度模型改为"已发现总量（census settled 后固定）+ 已完成 + 当前排队 + in-flight"，并明确标注 heavy 百分比只在该 census 版本内有效；或在 UI 中展示"已完成 16,426 / 已发现媒体 36,572（44.9%）"而非 backlog 百分比。

**验收**：UI 数字与 `index-status` 一致；新增目录或 census 重算后分母变化有提示；不出现 100% 后继续增长。

---

---

## KI-2026-11-26-04 heavy 流水线提交粒度过细，写入放大明显（P2）

**发现**：2026-11-26 22:25 CST，staging 压测实例（索引进行中，未重启）。

**现象**：indexd.log 近 30 min 统计 `save metas` = 1,478 次、`Running garbage collection` = 1,478 次、`Starting merge` = 319 次（约 49 次提交/min、10.6 次合并/min），而 heavy 完成只有 13.6 个/min。即平均每个 heavy 任务触发约 3.6 次提交，且每次提交都伴随一次 metas 写入与垃圾回收；merge 的目标段 `max_doc` 多为 6-8，属典型"小段反复合并"。

**影响**：object-index 105 个文件/119.4 MB、content-index 198 个文件/222.1 MB，磁盘写入量远高于有效新增数据；indexd 常驻约 0.5-0.6 核中有相当比例花在 commit/merge/GC 上，而非解码或特征计算。长跑时也会加剧磁盘磨损与 I/O 争抢（Z: 盘本身已慢）。

**修复方向**：

1. 将 heavy 的多个 segment 写入（OCR、CLIP、caption、video block）合并为同一提交，或按"每 N 个任务/每 2-5 s"做提交合并。
2. 评估 tantivy writer 的 `commit` 频率与 merge 策略，避免每次提交触发 GC；可设最小段大小阈值。
3. 保持崩溃可恢复性：合并提交需配合已存在的 WAL/engine-state 幂等语义，确保重复回放不产生重复段。

**验收**：同等任务量下提交次数降低 3-10 倍；indexd CPU 与磁盘写放大下降；索引结果、可恢复性与现有 contract test 全部保持通过；重索引对比基线（本次 staging 索引）速度不下降。

---
---

## KI-2026-11-26-05 personal-indexd Private 内存缓慢线性上升（P3，观察项）

**发现**：2026-11-26 23:24 CST，staging 压测实例（连续运行 16 h 以上，无重启）。

**现象**：`_tmp/monitor/watch.csv` 934 个采样（07:42-23:24）按小时平均的 personal-indexd Private：

| 小时 | Private 均值 |
|---|---|
| 07 | 1,076 MB |
| 08 | 1,131 MB |
| 09 | 1,157 MB |
| 10 | 1,169 MB |
| 12 | 1,183 MB |
| 14 | 1,205 MB |
| 16 | 1,220 MB |
| 18 | 1,232 MB |
| 20 | 1,248 MB |
| 22 | 1,261 MB |
| 23 | 1,270 MB |

- 08 时后稳定在约 +9-12 MB/h，斜率逐小时略降；07→08 的 +55 MB 属启动预热，不计入趋势。
- 同期 llama-server Private 全程 1,295-1,304 MB，几乎不动；Working Set 的 748-1,348 MB 波动属 Windows 修剪，不代表真实占用。

**影响**：按当前斜率 24 h 约 +220 MB，暂不构成 OOM 风险，但与"低资源常驻"目标相悖；若斜率不随时间衰减，长跑数日会累积。方向与索引段数量增长一致（KI-2026-11-26-04），倾向为段元数据/索引缓存增长，尚未定性为泄漏。

**修复/验证方向**：

1. 索引结束（heavy backlog=0）后观察 60 min：若 Private 不回落且继续增长，定性为泄漏。
2. 对照段数量与 `segment_metadata` 内存；确认 tantivy reader/writer 缓存是否按 bytes 有硬上限（AGENTS.md §37 要求缓存必须声明 max bytes）。
3. 若为缓存增长，改为按 bytes 上限 + LRU；若为段元数据，随 compaction 收敛。
4. 补一个长跑内存回归测试：固定任务流 2 h，Private 斜率 < 5 MB/h 或呈平台期。

**验收**：空闲 60 min 后 Private 稳定或回落；24 h 长跑斜率 < 5 MB/h；无 OOM、无强制 GC 抖动。

---
## KI-2026-11-27-01 heavy 流水线单线程串行，VLM 仅 56% 忙，索引吞吐被锁在约 11 张/min（P2，待决策）

**首次观测**：2026-11-27 00:11 CST，staging 压测实例（PID 21916 / llama-server 4004）。

**证据**：

- `crates/ps-engine/src/lib.rs:4410` 只 spawn 一个 `ps-heavy-worker` 线程；`crates/ps-engine/src/heavy.rs:526-536` 在批次内 `for job in jobs.jobs() { sink.apply(job, plane) }` 顺序执行，`HEAVY_BATCH = 16` 仅摊薄会话打开成本，不提供并发。
- 120 s /slots 轮询：完成 31 个 VLM 请求（15.5/min），占用区间 median 2.2 s、p90 2.5 s、max 3.5 s，slot 忙碌比 56%。
- 同期总 CPU 2.91 核 / 16 逻辑核（llama 235.6%、indexd 55.2%），算力余量充足。
- photo 墙钟 5.4-6.1 s ≈ VLM 等待 2.2 s + OCR/PicoDet/CLIP/解码/提交约 2.5-3 s + SMB 读等待；单线程吞吐 60/5.5 ≈ 10.9/min，与实测 9.9-11.4/min 一致。

**影响**：剩余 17.5k heavy 需 24-29 h；即便模型与算力空转，吞吐也无法提升。这不是故障，而是当前"低资源常驻"取向下的设计结果。

**可选方案（均未实施，等用户决策）**：

1. 流水化：单个 worker 内让 VLM 等待与下一张的解码/OCR/CLIP 重叠，预计 1.5-1.7x，内存不增。
2. 双 slot（`-np 2`）+ ≥2 个 heavy worker，需 OCR/CLIP 会话各自独立避免 mutex 串行，预计 2-3x，内存 +0.3-0.6 GiB、CPU 上升。
3. 保持现状，仅补充分类型耗时直方图（与 KI-2026-11-26-02 合并）。

**验收**：任一方案实施后，需给出 photo/video 单任务墙钟、VLM busy ratio、CPU 核数、Private 增量四项前后对照，且不破坏 bounded 资源约束。---
## KI-2026-11-27-02 similar 组无树状展开、无右键多文件操作（P2，本轮修复）

**发现**：2026-11-27 01:40 CST，staging 验收实例。

**现象**：结果行存在两种组徽标：

- duplicate（同内容重复）：带 chevron，可 hover 展开 / 点击 pin，子行可打开、预览、右键「删除当前文件」，父行右键有「多文件操作 → 删除其他重复 / 删除全部」。
- similar（相似）：`另有 N 个相似版本` 为纯 TextBlock，无箭头、不可点击、无子行、无菜单项；`SearchHit.similar` 只有 u16 计数，`similarGroupToken/sample` 不存在。

**影响**：用户能看到"有相似版本"却无法查看、无法对相似集合做操作，功能不闭环；与 duplicate 的交互模型不一致。

**根因**：

1. GUI 侧 `CopyGroup`/`RowSlot`/badge 渲染只覆盖 duplicate；`ApplyExpansionState` 只消费 `expansionCache`（duplicate token）。
2. IPC 侧 `SearchHit.similar` 只有计数；`Request::SimilarTo{root_id,object_id,top_k}` 已存在，但 GUI 未调用 `SearchClient::FindSimilar`。
3. `ps-engine::similar_to()` 在 `root_id==0` 时不做 root 解析（直接 `identity_get(state, 0, object_id)`），因此"跨 root 按 object 查相似"会返回空——GUI 无法用文档化的 root=0 形式。

**语义约束（设计）**：duplicate 子行是同一 objectId 的不同路径；similar 子行是不同 objectId 的独立文件。

**修复**：

1. 引擎：`similar_to` 对 `root_id==0` 走 `live_root_ids()` 有界解析（照 `duplicates_of`），命中即停；无 simhash / 未命中返回 `(0, [])`。
2. GUI：引入 `GroupKind{None,Duplicate,Similar}`，贯穿 `CopyGroup`/`RowSlot`/hover-pin/菜单；新增 `SimilarExpansionCache`（键 objectId+generation，4 组 × 128 成员上限）与 `RequestSimilarExpansion` worker（`FindSimilar(0, objectId, min(similar,128))`，generation=0 或空答案视为失败且不缓存）。
3. 相似子行复用 `FindSimilar` 的 hit，但清空其 duplicates/similar/samples/token，避免递归徽标；父行定位统一改走 `rowSlots` + `OwningParentRowForSlot`（对 duplicate 亦更稳）。
4. 菜单：父行「删除其他相似版本」/「删除全部（包括当前文件）」，子行「删除当前文件」；确认框标题「移到回收站（相似版本）」，正文逐条路径且明写「相似（非同一文件）」，仍走 4000 字符上限。
5. 溢出行「另有 N 个相似版本」可点击，pin 并请求更大 top_k（上限 128，超出提示上限）。

**不改承诺**：不改 index 结构，不需重索引；重启仅损失 session 计数与 ≤16 个 in-flight heavy 项的重跑（幂等）。

**验收**：

- 相似徽标可展开、pin、点击子行打开/预览/右键；父行多文件操作菜单结构与 duplicate 同构。
- 相似批量删除逐条列路径并写「相似（非同一文件）」；回收站操作后可搜索验删。
- root=0 的 FindSimilar 命中/未命中/无 simhash/top_k 边界单测通过。
- 同一 objectId 不会同时出现 duplicate 与 similar 两套子行重复渲染。
---

## KI-2026-11-30-01 analysis-lane 持久化策略优先于 config seed（P2，待产品决策）

**发现**：2026-11-30 14:35 CST，staging 重启普查实例。

**现象**：`config.toml` 明确写 `l2 = false`、`l2_clip = false`，但重启后 queryd 日志为：

```text
2026-11-30T06:35:54.101277Z  INFO personal_queryd: analysis lanes adopted from indexd l2=true l2_clip=true video_frames=true video_asr_seconds=600 concepts=true
```

即运行时实际启用了 L2（生成式图片分析）与 CLIP 分析车道。本次 `heavy_done=36,030`、`heavy=0`，重任务已在窗口前完成，无额外算力发生；但“改 config 不生效”本身违反用户直觉。

**证据**：

1. `_tmp\staging\OmniRepere\Release\config.toml` 第 10–11 行：`l2 = false` / `l2_clip = false`。
2. queryd 启动日志（`data\logs\queryd.log`，14:35:54 CST）显示 `l2=true l2_clip=true`。
3. 根因代码：`crates/ps-engine/src/lib.rs:3924 load_analysis_lanes` —— 已保存策略优先，config 仅作首次 seed。
4. 既有单测 `saved_analysis_lanes_win_over_config_seed`（`crates/ps-engine/src/lib.rs:16476`）固化该行为。

**根因**：analysis lane 策略持久化在 engine-state 中，加载顺序为“saved policy → config seed”，config 不构成显式覆盖。staging 复用旧 `data` 目录时，旧 engine-state 的 `l2=true` 持续生效。

**影响**：

- 在已有 data 目录上重建/升级 staging 时，用户改 `config.toml` 关闭 L2 不会生效；
- 新用户首次安装（无 engine-state）默认 off 正常；
- 升级用户可能持续承担 L2 的后台算力与内存占用，且难以从 config 判断；
- 与“CPU/RAM 可控、用户可预期”的产品原则冲突。

**修复方向（择一或组合）**：

1. config 提供显式覆盖语义（如 `analysis_policy = "config" | "saved"`），默认 saved 以保持兼容；
2. 设置页/CLI `lanes` 展示当前生效策略及来源（config / saved），并在 config 与 saved 冲突时给出告警；
3. 卸载/升级流程在检测到 config 与 saved 冲突时提示，或提供“重置分析策略”按钮。

**验收要点**：

- `config l2=false` + 旧 engine-state `l2=true` → 二选一：实际关闭，或启动时明确告警并展示来源；
- 无 config 字段 + 旧 state → 维持 saved（不回归）；
- 全新 data（无 state）→ 使用 config seed；
- 单测覆盖上述三态与冲突告警；
- 不改变索引结构，不强制重索引。

**代码参考**：`crates/ps-engine/src/lib.rs:3924`、`crates/ps-engine/src/lib.rs:16476`；staging `config.toml`。

---

## KI-2026-11-30-02 queryd 空闲常驻约 512–532 MiB（P3，观察）

**发现**：2026-11-30 14:37–14:52 CST，staging 重启普查窗口（83 采样 × 10 s）。

**现象与证据**：

| 时间 | WS MiB | Priv MiB | 累计读 MB |
|---|---|---|---|
| 14:37:21–14:37:55 | 405.14 | 396.95 | 250.0 |
| 14:38:06 | 685.21 | 670.62 | 503.65 |
| 14:39:12 | 525.98 | 512.43 | 503.65 |
| 14:40:52 | 526.02 | 512.49 | 503.65 |
| 撰写时复采 | 532.4 | 520.0 | — |

- 14:38:06 出现一次性 +273.7 MiB Priv 与 +253.6 MB 读；
- 14:39:12 归还约 158.2 MiB；
- 之后 800+ s 平稳，无上行斜率；撰写时复采仅 +7.6 MiB，属噪声量级。

**根因**：尚未定位。疑似查询侧向量库/文本存储的一次性 mmap 或分配器保留；当前证据不支持内存泄漏判定。

**影响**：空闲常驻约 0.5 GiB，叠加 indexd 约 0.58 GiB 后 baseline 约 1.2 GiB；对 8 GB 机器偏重，但不属于增长型缺陷。

**修复方向**：

1. 定位 14:38:06 的 253 MiB 装载对象（image/text vector store、mmap、arena）；
2. 若为 mmap，评估按需映射或空闲区间释放策略；
3. 若为分配器保留，评估 Windows 下安全的工作集修剪时机（避免高频 `EmptyWorkingSet`）；
4. 与 KI-2026-11-21-03 的 queryd 常驻结论合并跟踪。

**验收要点**：

- 空闲 10 分钟内 Priv 无单调增长；
- 查询后回落至 ≤ 约 520 MiB；
- 8 GB 机器 baseline 实测（GUI + indexd + queryd + searchd）记录四项峰值与稳态；
- 不引入查询 p95 回归（对比本次 42–114 ms 基线）。

**代码参考**：`personal-queryd` 启动装载路径（向量库/文本存储 open），待定位到具体模块后补充行号。

---

## KI-2026-12-01-01 — 视频抽帧注释声称均匀采样，实际按解码顺序取前 8 个关键帧（P2，双窗口已实现，完整均匀采样延后）

**发现**：2026-12-01，回答「视频关键帧抽取细节」时核对代码。

**2026-12-06 更新**：模块注释已改为诚实描述（"first N keyframes in decode order"，并显式指向本条）；
抽帧行为未改，分段均匀采样仍按既定计划延后，发布说明以 Known Limitations 披露。

**2026-12-09 更新（双窗口采样）**：用户实测反馈"相似视频只有前后一段判定有问题，缺少中段对比"。
已实现头部 + 正中双窗口，并接入视频身份 pHash 与 VLM 描述两条 lane：

1. `ps_media::frames::keyframes_at(video, n, Some(start_ms))` 用 pre-input `-ss` 定位窗口；
   正中窗口**不**使用 `-skip_frame nokey`，否则单关键帧的粗 GOP 视频会返回空窗口。
2. 头部窗口固定 `VIDEO_FRAME_HEAD=4`，正中窗口 `VIDEO_FRAME_MID=4`，合并去重后硬上限
   `VIDEO_FRAMES_MAX=8`（`merge_mid_window`，字节级去重并重编号）。
3. 正中偏移 = `duration_ms / 2`，时长 < `VIDEO_MID_MIN_DURATION_MS=2000` 的短视频跳过，
   避免仅重复头部帧；探测失败/无时长/无 ffprobe 后端时静默降级为头部样本。
4. 接线：非延迟 light pass 在头部 bundle 后追加；延迟 heavy pass 由 `video_heavy_rescan`
   追加（light pass 抽取成本不变）；fallback 采样已含正中窗口，不会二次 seek。
5. 未改 tail 存储格式（`VIDEO_PHASHES_MAX=8` 不变），不需要迁移/重索引结构；
   但既有索引中的视频 pHash 是旧头部样本，需重索引或触发 heavy 重扫才体现中段证据。

完整 PTS 均匀采样（多窗口 / 时间轴对齐）仍按既定计划延后，列入 Known Limitations。

**现象**：`crates/ps-media/src/frames.rs:2` 的模块注释写 `uniformly-sampled keyframes`，但 `crates/ps-media/src/pipeline.rs:283` 实际传入 ffmpeg `-skip_frame nokey -frames:v 8`，即按解码顺序取前 8 个关键帧，并非按时间轴均匀采样。`FrameJpeg.index` 也明确为 decode order, not pts（`frames.rs:32-33`）。

**证据**：

1. 注释与实现不一致：`crates/ps-media/src/frames.rs:2` vs `crates/ps-media/src/pipeline.rs:283`。
2. ffmpeg 参数：`-skip_frame nokey`、`scale=w=512:h=-2:force_original_aspect_ratio=decrease`、`-frames:v 8`、`mjpeg -q:v 4`（`pipeline.rs:283-302`），输出流上限 `FRAMES_OUTPUT_CAP = 4 MiB`。
3. 帧结构与注释：`frames.rs:32` `pub index: usize` + “Decode order (not pts): caller treats lanes as frame-agnostic.”
4. 边界常量：`VIDEO_FRAMES_MAX=8`（`frames.rs:18`）、`PIPELINE_WALL=30 s`（`pipeline.rs:29`）、`PIPELINE_HARD_MAX=300 s`（`pipeline.rs:32`）、`PIPELINE_STALL=20 s`（`pipeline.rs:37`）。
5. 使用方：`crates/ps-engine/src/indexer.rs:5677-5683` 直接对返回帧序做 phash 与 caption 门控，不读取时间戳。

**根因**：v1 为压低解码成本选择了 keyframe-only 顺序抽取；注释沿用了“均匀采样”的表述，实现从未按 PTS 做 `fps=`/`select` 均匀 seek。

**影响**：

- 长 GOP（关键帧稀疏）视频只覆盖开头若干秒，中后段场景不进入 phash / caption，检索与相似判定均受影响；
- 片头黑场或台标占满 8 帧时，相似判定与语义描述质量进一步下降；
- 与 vLLM/Qwen 侧“全时长均匀 + 带 PTS”的行为不一致，跨工具对照产生口径差；
- 修正需改变帧选择并扩展 tail 存储（PTS），属索引结构变更，必须重索引。

**修复方向**：

1. 按 PTS 均匀采样：已知总时长时用均匀 `-ss` seek，或用 `-vf fps=N` / `select='not(mod(n,k))'` 配合 `-vsync 0`；
2. `FrameJpeg` 增加 `pts_ms: Option<u64>`（从 `showinfo`/`-progress` 解析），tail 版本递增并增列；
3. 相似判定改为同区间容忍（±1 帧或容差 window）；
4. 保留现有全部上限（8 帧、4 MiB、30 s/300 s/20 s），只替换采样策略。

**验收要点**：

- 30 min 与 2 h 样本的抽取时间戳覆盖 [0, duration]，间隔近似均匀；
- 长 GOP 样本不再只命中片头；
- 无 PTS 的容器降级为顺序抽取，并记录一次可观测日志；
- tail 版本号递增，旧索引启动时明确提示需重索引；
- 单测覆盖 1 帧 / 8 帧 / 超 8 帧 / 损坏容器 / 无 ffmpeg。

**代码参考**：`crates/ps-media/src/frames.rs:2/18/32`、`crates/ps-media/src/pipeline.rs:29/32/37/283-302`、`crates/ps-engine/src/indexer.rs:5677-5683`。

---

## KI-2026-12-01-02 — 视频相似阈值未按视频标定，且无序 best-pair 对黑场/片头易假阳性（P2，待修）

**发现**：2026-12-01，核对视频相似判定阈值与扫描范围。

**现象**：`video_similar` 对探针与候选的 phash tail 做 8×8 最小 Hamming 距离，命中条件为 `best <= crate::text_fp::SIMHASH_HAMMING_MAX`（当前 6）。该常量是文本 SimHash 的阈值，未针对视频 phash 单独标定；配对也无时间轴约束。

**证据**：

1. 阈值定义：`crates/ps-engine/src/text_fp.rs:20` `SIMHASH_HAMMING_MAX: u32 = 6`。
2. 判定：`crates/ps-engine/src/lib.rs:11189-11190` `if let Some(best) = best && best <= crate::text_fp::SIMHASH_HAMMING_MAX`。
3. 无序 best-pair：`crates/ps-engine/src/lib.rs:11179-11188`，A 的任一帧可与 B 的任一帧配对。
4. 扫描范围：`crates/ps-engine/src/lib.rs:11141` `video_similar()` 仅同 `root_id`、`IdentityScan` 线性扫描、凑满 `top_k` 提前退出。
5. 帧上限：`crates/ps-engine/src/identity.rs:917` `VIDEO_PHASHES_MAX = 8`。
6. caption 门控另用 `KEYFRAME_CAPTION_MIN_HAMMING=8`（`crates/ps-engine/src/indexer.rs:281`），与相似判定阈值不一致。

**根因**：视频相似沿用文本近重复常量；best-pair 允许 A 的第 1 帧匹配 B 的第 8 帧；黑场、片头台标、纯色帧的 phash 彼此极近，造成跨内容假阳性。

**影响**：

- 不同视频因片头/黑场被判为相似，用户侧出现无关“相似版本”；
- 视频没有 `photo_dupes` 那类后台两两任务，只能查询时按 root 扫描，跨磁盘同一视频不可见；
- 阈值与 caption 门控（8）口径不一致，难以解释与调参。

**修复方向**：

1. 新增视频专用常量（如 `VIDEO_PHASH_HAMMING_MAX`），用分层样本标定（同源转码 / 裁剪 / 仅片头相同 / 无关内容），不以文本阈值代替；
2. 配对改为时间轴对齐：要求 `|pts_a - pts_b| <= tolerance`，或按分位帧索引对齐；
3. 参与匹配前过滤黑场/纯色帧（熵或方差阈值）；
4. 评估跨 root 的全局视频相似任务，与 `photo_dupes` 的资源预算模型对齐。

**验收要点**：

- 标注集上同源视频召回不降、无关视频假阳性显著下降；
- 黑白片头/片尾不单独构成相似证据；
- 阈值与 caption 门控的关系有文档说明；
- 若引入 PTS/tail 版本变化，明确重索引要求；
- 性能：候选扫描保持有界（top_k、root 范围、deadline）。

**代码参考**：`crates/ps-engine/src/text_fp.rs:20`、`crates/ps-engine/src/lib.rs:11141/11179-11190`、`crates/ps-engine/src/identity.rs:917`、`crates/ps-engine/src/indexer.rs:281`。

## KI-2026-12-02-01 — 干净 Windows 无 VC++ 运行库时制品无法启动（P1，已修复）

**发现**：2026-12-02，预发布自包含验收（对应三条硬性要求：解压即自包含、模型不溢出、即开即用）。

**现象**：`OmniRepere.exe`、`personal-indexd.exe`、`personal-queryd.exe`、`personal-searchd.exe`、`ps.exe` 与 `runtime/llama/llama.dll` 均动态导入 `VCRUNTIME140.dll`、`VCRUNTIME140_1.dll`、`MSVCP140.dll`、`MSVCP140_1.dll`。未安装 VC++ 2015-2022 Redistributable 的干净 Windows 无法加载这些模块，程序在启动前即失败。此前制品从未携带这些 DLL。

**证据**：

1. 缺失导入：上述二进制依赖 `vcruntime140/msvcp140` 系列；Windows 10+ 只自带 UCRT（`api-ms-win-crt-*`），不含 MSVC C/C++ 运行库。
2. 打包修复：`tools/gui-verify/Package.ps1` 新增 `$msvcRuntimeNames`（9 个 DLL）、`Get-MsvcRuntimeDir`（vswhere + VS 路径，优先 `Microsoft.VC143.CRT`，校验完整集合）、`Add-MsvcRuntime`（复制到 exe 旁并生成 `MSVC-RUNTIME-PROVENANCE.txt`）。
3. 制品校验：`Assert-ZipLayout` 对 application/full 强制要求 `VCRUNTIME140.dll`、`VCRUNTIME140_1.dll`、`MSVCP140.dll`、`MSVCP140_1.dll`；`-SelfCheck` 扩至 8 项，全部通过。
4. 许可证：随包附 `LICENSE-MSVC-Redistributable.txt`（Microsoft 可分发代码声明，非 GPL），来源说明见 `third_party/msvc-runtime/README.md` 与 `THIRD_PARTY.md`。
5. 整包实测（2026-12-02）：`OmniRepere-1.1.0-beta-full-win64.zip`（1,222,692,573 字节，258 文件）含 9 个 CRT DLL + 声明 + provenance；解压到全新目录后启动 `personal-searchd.exe config.toml`，`ps.exe models` 输出 `ready 5/6（未启用 1）`，`ps.exe doctor` 输出 `doctor ok`。
6. 整包同时剔除非零售载荷：退役 `bge-small-zh-v1.5`、`dolphin/test_wavs`、`ppocr/sample1.jpg`、`models/vlm/bin`，`Assert-ZipLayout` 对 full 变体拒绝这些路径。

**根因**：Rust MSVC 目标与捆绑的原生库（llama.cpp、ONNX Runtime）动态链接 MSVC CRT，而 Windows 不自带；打包脚本只复制 exe/DLL，未考虑系统级前置依赖。

**影响**：违反“即开即用”；新用户双击无任何提示即失败，且系统事件日志才是唯一线索。

**验收要点**：

- 干净 Windows（无 VC++ Redist）解压整包后可启动，模型车道就绪、`doctor ok`；
- 应用包与整包都包含完整 CRT 集合与声明文件；
- 拆分包（应用 + 模型）同样自包含；
- `-SelfCheck` 覆盖缺失 CRT 的负向用例。

**代码参考**：`tools/gui-verify/Package.ps1`、`third_party/msvc-runtime/`、`THIRD_PARTY.md`、`documents/RELEASE/2026-11-18_OpenSource_Release_Plan.md`。
