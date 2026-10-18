# OmniRepere Windows GUI 源码审计报告

**审计基线：2026-10-15 上传 ZIP；报告级别：阻断发布（Release Blocked）**

## 1. 范围、证据等级和局限

- 文件：`OmniRepere-GUI-audit-source-20261015.zip`（SHA-256 `84805a3076a7263e314081b328803d1fd692ced7b9d69a63dca3b44d8937d434`）；压缩包 72 项、约 1.85MB 解压内容。
- 代码范围：**57 份** `.cpp/.h/.xaml/.idl`，逐行规则扫描 **34,353 行**。另审阅 GUI v1.3（3,597 行）、Windows ADR（92 行）、`.vcxproj`、manifest 和资产名。代码统计不把 Markdown 计入源码行数。
- 可复核证据：`OmniRepere_GUI_Line_Static_Scan_2026-10-15.csv` 一行一码、一行号、一行 SHA-256 前 16 位、静态检测标签；`OmniRepere_GUI_Audit_Coverage_2026-10-15.json` 保存各文件完整哈希、逐文件扫描数量、检测策略与 XML 校验结果。
- **审计深度说明**：全量代码做逐行确定性静态扫描，关键路径做人工逐语句/跨函数审阅（线程/队列、IPC 解码、Shell 文件操作、窗口生命周期、设置和文档关联）。这不是对每一行都已完成相同深度人工语义证明；无法证明不存在其他缺陷。原 ZIP **不包含 Rust daemon 的源码和协议契约**，协议镜像只检查了 GUI 侧；需取完整仓库再做双侧 ABI/wire 审计。
- 本执行环境是 Linux，不能实际编译 WinUI 3 / C++/WinRT/MSVC 或运行 `LogicProbe`、`ShellProbe`。已验证 7 个 XAML/工程/manifest XML 文件语法均可解析；**不等于 XAML 编译、MSIX 打包、Windows UI/性能验收通过**。
- 优先级：P0 = 可能未执行用户动作/未定义行为/安全生命周期缺陷，必须先修；P1 = 数据一致性、状态竞争、资源拒绝服务、产品契约冲突；P2 = 发布/可维护性/测试缺口。**已确认**表示源码能够直接证明缺陷逻辑，**需实测**表示还缺 Windows 或后端场景证据。

## 2. 阻断级缺陷（P0）

### P0-01 — IFileOperation 只声明动作，从未执行（已确认）

- **位置** `apps/ps-gui-native/platform/ShellCapabilities.cpp:1039–1126`。`RenameItem` 在 1084 行、`DeleteItems` 在 1095 行、`CopyItems/MoveItems` 在 1108–1110 行，仅登记待执行事务；接着在 **1113 行直接调用 `GetAnyOperationsAborted`** 并可在 1126 行返回成功。全文没有 `PerformOperations()`。
- **实际影响**：Rename/Copy/Move/Recycle 四类动作返回的成功表示可能是虚假的，文件并未完成操作。Shortcut 经另一路独立处理，不受这一条相同缺陷影响。
- **依据**：微软 `IFileOperation::PerformOperations` 明确要求声明完操作后最后调用，`RenameItem` 本身不会执行重命名。https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-performoperations
- **修复**：登记成功后 `result = operation->PerformOperations()`；再调用 `GetAnyOperationsAborted`，正确映射取消/部分失败，不把命令入队当完成。重新读取源/目标文件状态，再向 daemon 发索引 reconcile；在真实 Windows 临时文件目录中测试每一种动作、冲突、ACL、跨盘与用户取消。

### P0-02 — Cancel-only 唤醒导致空队列 `front()`（已确认）

- **位置** `apps/ps-gui-native/FullSearchWindow.cpp:1441–1450`。`SearchWorker` 等待条件 `exitRequested || !queue.empty() || !pendingCancels.empty()`；返回后直接 `queue.front()`。单独取消 worker 在 1406–1431 行消费 `pendingCancels`，两线程共享通知。
- **影响**：当只有取消请求、没有普通 action，或者取消 worker 抢先取走 action 之外的 cancel 任务，搜索 worker 的 `queue` 为空时 `front()` 行为未定义，可能崩溃；压力场景下更易触发。
- **修复**：搜索 worker 只以 `exitRequested || !queue.empty()` 为谓词，取消 worker 独立以 `exitRequested || !pendingCancels.empty()` 等待；队列获取前仍校验非空，取消与搜索事件应分别建队列或至少明确隔离。测试：无普通 action 连续取消、search cancel 交错、关闭窗口瞬间 cancel、快速输入 1000 次。

### P0-03 — `CancelIoEx` 返回后过早释放 `OVERLAPPED` 的内存/事件（已确认的不安全路径）

- **位置** `apps/ps-gui-native/ipc/SearchClient.cpp:291–319, 321–349`；Read/Write 都把 `OVERLAPPED` 放在循环栈上，超时或 completion 失败后调用 `CancelIoEx`，立即 `CloseHandle(overlapped.hEvent)` 并抛异常。没有等取消请求真正完成。
- **影响**：尚未完成的 overlapped 操作仍可能访问已经离开作用域的 `OVERLAPPED`，存在内存/句柄生命周期未定义行为风险。10 秒超时可复现危险时序；不代表每次超时必然崩溃。
- **依据**：微软 `CancelIoEx` 文档明确要求在取消的 I/O **完成之前，不得释放或复用 `OVERLAPPED`**。https://learn.microsoft.com/windows/win32/fileio/cancelioex-func
- **修复**：引入 RAII operation/handle，对每个挂起 I/O：超时先发取消，再使用 `GetOverlappedResult(..., TRUE)` 或等价 completion 机制确认终结；即使取消竞争失败（`ERROR_NOT_FOUND`）也核实完成状态；最后释放 Event/OVERLAPPED。关闭管道与超时退出路径必须覆盖异常。用悬挂连接/断链/fault injection + ASan（可用时）或 Application Verifier 测试。

## 3. 高优先级问题（P1）

| 编号 | 位置 | 判断 | 影响与建议 |
|---|---|---|---|
| P1-01 | `SettingsWindow.cpp:1495–1800`，如 `1546–1556` | **设计缺陷已确认** | `implementation->pending = PendingAction{}` 为多种设置操作提供唯一待处理槽；后一动作可覆盖尚未消费的前一项。更改为有界 FIFO，允许同字段重复覆盖，但跨类型副作用写不可丢；每项提供操作 ID、提交/应答和错误状态。 |
| P1-02 | `ipc/SearchClient.cpp:511–531` | **已确认** | `sampleCount = reader.Varint()` 后未经上限检查就 `reserve(sampleCount)`，恶意/损坏 8MB 帧可声明极大数量，诱发异常/内存耗尽。定义有限 `MaxDuplicateSamplesPerHit`，拒绝超限、检测整数收窄，再分配。 |
| P1-03 | `ipc/SearchClient.cpp:545–569` | **已确认需策略评估** | `sceneCount` 无先验上限，最多渲染 16 场景，但对任意宣称的数量做循环解析。输入最多 8MB，仍可触发高成本解码；若 daemon 承诺 ≤16，则直接拒绝超限并 fail closed。 |
| P1-04 | `MainWindow.cpp:989–1010` | **已确认** | 清空 query 时仅增 generation/清 hits，未显式排队取消当前搜索；旧结果不会覆盖，但 daemon 可能继续计算到超时。调用 `RequestCancel` 同步入队并通知状态 worker；保证输入框清空触发资源取消。 |
| P1-05 | `MainWindow.cpp:2877–2904` + `FullSearchWindow.xaml:1–7` | **产品契约冲突已确认** | `winrt::make<FullSearchWindow>()` 建立独立顶层搜索窗口，违反 v1.3 顶部 2026-10-11 生效的“仅 Quick Search 入口”修订。保留已做的复杂功能，提取嵌入同一 WinUI Window 的 Advanced Surface，最后删除第二窗口入口。 |
| P1-06 | `ps-gui-native.vcxproj:24–35`（按文件开头） | **现状已确认，是否缺陷取决于发布决策** | 当前 `WindowsPackageType=None`、`WindowsAppSDKSelfContained=true` 为 unpackaged/self-contained；ADR 以 packaged/MSIX 为默认正式发布。将 Debug/Release/Packaging Profile 分离并固定验收。 |
| P1-07 | `App.cpp:19–51` 与 `MainWindow.cpp:892–912` | **潜在产品缺陷，需 Win 实测** | 入口未见 mutex/activation redirect 单实例控制。重复启动可能出现双托盘进程、热键争抢。增加 AppInstance 单实例激活/重定向，验证本机多次启动，明确多用户 Session 隔离。 |
| P1-08 | `MainWindow.cpp:1699–1821, 3179–3245` | **需压力实测** | 每次 search 同步流式调用会占用一个 worker；控制和取消依赖另一状态 worker，隐藏态有状态 generation 门控。必须验证长时间阻塞、关闭/重启 daemon、队列拥堵时后来的 query 到达延迟，不以 generation guard 代替真正取消。 |
| P1-09 | `ipc/SearchClient.cpp:15–142` | **契约缺口 → 2026-10-17 已关闭（见 §10）** | 协议消息类型/postcard discriminator 在 C++ 常量硬编码，ZIP 未含 `crates/ps-ipc`，无法做两端常量级核查。应对后端版本执行 schema 导出、golden byte fixtures、兼容性破坏 gate。 |

## 4. 一般级与设计漂移（P2）

| 编号 | 证据 | 建议 |
|---|---|---|
| P2-01 | `MainWindow.cpp:3718–3899`，`SettingsWindow.cpp:456–481`，`FullSearchWindow.cpp:1294–1325` | 手工 `InitializeComponent/Connect` 与 `FindName` 补偿依赖 XAML 运行时行为，版本升级需 XAML 编译器/事件绑定/页面构造 UI 自动化测试；短期避免重构所有控件。 |
| P2-02 | `MainWindow.cpp:1781,1813,2526,3012,3231` | 多处 UI Dispatch Lambda 捕获 `[this]`；需要验证 closing/in-flight 时 UI 任务执行顺序并统一 weak-ref，避免回调生存期比 Window 长。当前未在 Windows 复现 UAF，归类待测。 |
| P2-03 | `ps-gui-native.vcxproj`、`Package.appxmanifest` | 工程只有 `Debug|x64` 与 `Release|x64` 配置，尚无 ARM64 打包及 Win10/Win11 支持矩阵证据；正式发布能力不能从 manifest 推断。 |
| P2-04 | GUI v1.3 `:1–17,188–220,292–305,2339–3045`，ADR `:1–92` | 旧权威顶层冲突：单入口 vs FullSearch 双窗口、GPU-free 的历史措辞与 Windows 选型、性能预算 vs WinUI 实测。以新 v1.4 单文档取代，旧文件归档为 non-authoritative。 |
| P2-05 | GUI v1.3 `:141–184` | 原目标 40/80MB 私有内存、热键 p95 80ms、首批 p99 100ms 保留为 gate，但压缩包无 Windows 基准日志，实际满足程度未知。 |
| P2-06 | `tests/LogicProbe.cpp` 5,869 行，`tests/ShellProbe.cpp` 510 行 | 有良好可执行测试缝隙，但本轮没有 exe、日志或 CI 结果。应补 IFileOperation 实际落盘及异常状态测试，避免只验证计划而未验证副作用。 |

## 5. 审计肯定项（源码证据，不等于整体验收）

- 框架与约束基本一致：C++/WinRT、WinUI 3、原生 XAML、Win32 热键/托盘，未在此源码包看到 `.NET`、Qt 或自研 Direct3D 通用渲染器。
- `MainWindow.cpp:1576–1624` 将词法首批与语义 refine 分开；`1626–1697` 的 generation / visible-order 管理总体符合 last-input-wins 与稳定列表的方向。
- `ipc/WireFormat.h:93–186` 对基础 varint/string 使用有限读取和 UTF-8 校验；`SearchClient.cpp:406–427` 对帧长度设定 8MB 最大值。这些基础防线存在，仍需修复 per-hit 集合计数。
- 有类型过滤、Rich result、Quick Look、Settings、Shell adapter、Insights、Workspace、History 等完整模块化分工；人工走查未发现需要推倒重做的前端技术栈问题。
- 7 份 XML 结构文件解析通过；这仅是可机器复验的最小静态检查。

## 6. 建议修复次序与验收映射

| 阶段 | 范围 | 完成判据 | 是否允许继续增功能 |
|---|---|---|---|
| **Gate A — 安全修复** | P0-01/02/03 | 文件操作真实执行+取消/部分失败；cancel-only 队列不崩溃；所有 I/O 超时不使用已释放 OVERLAPPED | **否** |
| **Gate B — 数据/任务正确性** | P1-01/02/03/04/07 | 设置并发写不丢，损坏 IPC 直接拒绝，清 query 取消重活，单实例行为确定 | 限制非关键变更 |
| **Gate C — 产品对齐** | P1-05/06/09 | 一个搜索窗口，Advanced 内嵌，MSIX 决策落入 build profiles，协议 fixture 通过 | 是 |
| **Gate D — 发布验证** | P1-08 + 全 P2 | Win11/约定最低 Win、UI Automation/IME、DPI、托盘、内存/延迟 p50/95/99、长时稳定、MSIX 签名/安装/卸载 | 通过后发布 |

### 可复现的最小回归用例

1. **Shell**：临时目录写 2 个有内容文件 → rename/copy/move/recycle → 观察实际盘面状态与 HRESULT；再测试只读、冲突、取消、跨盘；不能只断言 `ShellOutcome::Succeeded()`。
2. **队列**：仅填 cancel 队列并 `notify_all`，query 队列为空，`SearchWorker` 保持等待；重复和并发 1,000 次。
3. **PIPE**：测试 server 悬挂超出 `PipeTimeoutMs=10000`，分别触发 Read/Write 挂起，然后取消并等待 completion；在 Application Verifier 下重复运行。
4. **设置**：并发提交 root add + exclude save + history disable + hotkey change，确认每项都有 accepted/applied/failed 与回读，不能悄悄丢失。
5. **IPC**：构造极大 `sampleCount`、`sceneCount`、非法 varint、截断 8MB、错 variant/错 request ID、UTF-8 错误；有界失败，无内存暴涨。
6. **GUI**：中文 IME 高频切词，快速输入又清空、daemon 在任意阶段退出，用户打开/关闭 Advanced 与 Settings，测试流式列表与焦点位置不抖动。

## 7. 单一权威文档的发布流程

1. 用户确认候选 v1.4 的 D01–D04，形成 `documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md`。
2. 原 `documents/OmniRepere_GUI_v1.3.md` 和 ADR 的规范地位废止：删除或移入 `archive/non-authoritative/`，在主仓库 `README` 只链接新文件。
3. 审计报告置于 `reports/`；WinUI 开发指南置于 `guides/`；不得各自定义覆盖新权威的规范。
4. CI 增加“唯一权威文件路径存在，旧路径不参与规范引用”的 lint；所有未来修改先更新 v1.4 版本记录，再变更代码。

## 8. 外部依据（查核日期 2026-10-15）

- 微软 IFileOperation::PerformOperations：https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-performoperations
- 微软 CancelIoEx：https://learn.microsoft.com/windows/win32/fileio/cancelioex-func
- 微软 Windows App SDK 2.5.1 正式发布：https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads
- 微软 packaged/unpackaged：https://learn.microsoft.com/windows/apps/package-and-deploy/packaging/ 及 https://learn.microsoft.com/windows/apps/package-and-deploy/unpackage-winui-app


## 9. 追加关闭证据（2026-10-17 · 静置胶囊边缘）

用户质询：快速查询栏边缘粗糙，官方手册是否用贴图实现。结论与处置记录在权威文档 CR-12，此处只登记验证事实。

- **不是贴图，也不需要贴图**。官方 *Apply rounded corners in desktop apps* 把“每像素 alpha 分层”与“窗口区域”明确列入“即使调用 opt-in API 也永不圆角”一类；WinUI 3 桌面 HWND 又拿不到每像素 alpha。因此轮廓由两件官方几何手段组成：`SetWindowRgn` 的 stadium 区域负责把四角留给桌面，一条 `UpdateLayeredWindow(ULW_ALPHA)` 分层窗口负责边缘抗锯齿，像素由胶囊距离场解析生成。仓库内不含任何边缘贴图，唤起前的桌面截图采样代码已删除。
- **实测**（Windows 10 22H2 / 19045，`100 %` DPI，桌面 `#0d1117`，窗口 `744×55`、客户区 `738×49`）：胶囊四向极值与理想 stadium 重合；左半弧 `49` 行逐行边界对理想圆最大偏差 `0.081 px`；弧段出现 `26` 级不同覆盖率（`0.16 … 0.96`），1-bit 阶梯消失。直线段仍是真实硬边（边界与像素网格对齐，无部分覆盖可画）。
- **探针**：`--logic-probe --case pill` `183/183`，`--case all` `2155/2155`；shell probe `pure 42 / terminal 4 / open 4 / reveal 3 / menu 3 / fileops 10` 全通过，`menu-track` 按既定禁令不运行。Release 构建 `0 warning / 0 error`。
- **逐行审计**：见 `_tmp/audit/gui/2026-10-17T0828-pill-halo-edge.md`。发现并修正 `PremultipliedPixel` 的 BGRA 字节序（红蓝互换，实测 `#FEFAF7` vs `#F7FAFE`，已加回归断言）与 surface 销毁顺序（先 deselect 再 `DeleteDC`/`DeleteObject`；实测 GDI 对象 `10` 次尺寸重建后恒为 `48`，属规范符合性修正）。
- **测试工装缺陷**：`_tmp/scripts/run-shellprobe.ps1` 未传 `--custom/--marker` 且以 `-NoNewWindow -Wait` 继承管道，导致 `terminal` 用例假失败、整轮不返回；改用既有 `_tmp/scripts/ShellCapabilityProbe.ps1`（用例白名单 + 单用例 20 s 上限）。
- **未关闭项（与本项无关）**：进程句柄数在 `5` 轮展开/收起后由 `895` 增至 `970`，修复前后同样出现，属既有现象，未定位。当轮记为未接的 P1-09 协议 fixture 已于同日关闭，见 §10。

## 10. 追加关闭证据（2026-10-17 · P1-09 两端协议契约）

质询：协议常量与 postcard discriminator 只在 C++ 侧硬编码，审计时无从核查，属契约缺口。现按“后端导出 → golden 字节 → 破坏即失败”闭环，两端各留一个可执行 gate。

- **后端侧导出**：`crates/ps-ipc/tests/wire_golden.rs` 由后端源码自身产出两份 golden。`tests/fixtures/wire/constants.txt` 收录 `247` 个协议常量（`HEADER_LEN`、`MAGIC`、`PROTOCOL_MINOR`、全部 `MAX_*`、`98` 个 `MSG_*`、`66` 个 `REQUEST_VARIANT_*`、`33` 个 `RESPONSE_VARIANT_*`、`INDEX_ACTION_*`、`SEARCH_FILTER_*` 等），variant 序号由 postcard 实测编码而非抄写；`tests/fixtures/wire/requests.txt` 为每个 GUI 会发的请求产出 `1` 帧字节级 golden（真实 `write_frame` + 真实序列化器，`49` 行，request id `8` 字节按列置零，因为该字段归客户端）。再生命令：`PS_IPC_GOLDEN=write cargo test -p ps-ipc --test wire_golden`。
- **GUI 侧核查**：`apps/ps-gui-native/tests/LogicProbe.cpp` 新增用例 `protocol`（进程内命名管道对端 `ErrorPeer`，逐行驱动生产 `SearchClient` 公开方法）。核查面四层：
  1. 常量层：`ipc/ProtocolContract.h` 的每个数字与后端表逐一配对，含 `63` 组 `MSG_*`、`39` 个 `Request` 变体、`23` 个 `Response` 变体、`7` 个 `IndexAction`、`6` 个 `SearchFilter`；`MSG_*` 之外的键（`SCENES_PER_EVIDENCE_MAX`、`MAX_FILTER_KIND_LEN` 等）记为未配对，不假装核查过；实际配对 `158` 个键。
  2. 字节层：把 GUI 真正写进管道的整帧与后端 golden 逐字节比较（只掩 request id `8` 字节，并另断言 id 非零，防止“掩码遮住一个从不赋 id 的客户端”）。比较整帧而非仅 payload，才能证明“方法 → 路由类型 → 变体 → 字段序”这条接线，payload 级比较在方法选错 `MSG_*` 时仍会假通过。
  3. 错误通道层：对端一律回 `Response::Error`，`49` 行统一断言守护进程原文到达调用方承诺的通道（返回值、出参、`SearchReply.error` 或可捕获异常）。
  4. 负向对照层：篡改 golden payload 首字节必须被 `FirstDifference` 检出，否则“恒等”比较（掩码过宽、读短）会伪装成通过。
- **发现并修正的实质分歧（`1` 处）**：`create_collection` golden 声称 GUI 发送 `description="kept for the audit"`，而 `SearchClient::CreateCollection(title, error)` 根本没有该参数、恒发空串（`ipc/SearchClient.cpp:645–656` 已记录理由：GUI 无描述字段，伪造描述等于给用户留下需要删除的文本）。以 GUI 真实帧为准重写 golden；为不丢字段序覆盖，在 `personal` 用例内直接 `EncodeCreateCollection(title, description)` 编一帧非空描述，断言变体 → 标题 → 描述的顺序与无尾部残留。其余曾疑项（`add_root` 标签、`set_root_*`、`index_exclude_dirs` 的分号拆分与规范化、`index_mode_*`）经字节比对与 golden 完全一致，未改代码。
- **实测数字**：`--logic-probe --case protocol` `759/759`；`--case all` `2918/2918`（此前 `2155`，新增 `759 + 4`）；`cargo test -p ps-ipc` `4 passed`；`cargo fmt --all -- --check` 通过；MSVC Release `0 warning / 0 error`。fixture 目录经 `PS_GUI_FIXTURE_DIR` 覆盖或自 exe 位置向上至多 `8` 层定位，读文件按 `4 MiB` 上限拒绝，对端 I/O 全部带超时，任一环节失败记为断言失败而非挂起。
- **逐行审计**：见 `_tmp/audit/gui/2026-10-17T0859-protocol-contract.md`。新增代码全部在测试/探针内，未触碰生产路径；审计中补上 `Outcome::replied` 的可见性（原先写入但从不显示，现进入断言 detail，避免死状态）。
- **仍未关闭**：进程句柄增长（`895 → 970`）未定位；C++ 侧尚无插桩行覆盖率工具链，GUI 覆盖仍以自托管逻辑/壳层探针为主。

## 11. 追加关闭证据（2026-10-17 · P2-06 落盘动作 + 句柄增长结案）

- **P2-06 关闭**：`--shell-probe --case fileops` 从 `10` 条扩到 **`30` 条，passed=30 failed=0**，覆盖异常与边界（空批、`64/65` 条边界、含分隔符与 `..` 的改名名、多对象改名、无目标目录的移动、改名/回收已消失对象、冲突复制不覆盖、`permanentDelete`、含缺失对象的批量、整批真的成功），并在运行末删除临时根且断言其消失；临时根 `_tmp/tests/gui-native/shellprobe/<run-id>/fileops-<pid>`，不落系统 TEMP。批量事务性由注释升级为证据：含缺失对象的批量返回 `NotFound` 且盘上两个对象都未被删除。详见 CR-17。
- **句柄增长结案为探针伪影**：全新进程基线 `892 / 86 MB`，单个常驻 UIA 客户端 `8` 轮展开-收起后 `988 / 106 MB`，逐轮 `988,989,991,989,989,992,990,988` 平坦，GDI 对象恒 `46`；旧数字 `890 → 1242` 源于**每轮 spawn 一个新 powershell UIA 客户端**，每条 UIA 连接都会在目标进程内分配代理句柄。首查询 `+96` 句柄为预热后进入平台期。
- **如实保留的两条**：Private Bytes `106 MB` 高于 §10 的 `40 MB` 目标 / `80 MB` 上限，**Gate 未达标**（是否按 unpackaged WindowsAppSDK 现实修订门槛属产品决策）；每轮约 `+0.7 MB` 的缓慢爬升继续观察。§3「行 `58–62 dp` / 最多 `7–8` 行」与实现的 `32 dp / 12` 行不一致，根因是两张卡片效果图自身缩放不一致（`53.4 px` vs `61–62 px` 行距）且 mock 像素被当作 dp，见 CR-18，等几何权威裁决。
- **工装**：`_tmp/scripts/handle_cycle_probe.ps1`（常驻 UIA 客户端 + `NtQuerySystemInformation` 句柄类型分布）、`_tmp/scripts/WinProbe2.cs`（含隐藏窗口的枚举与 `SendMessageTimeout` 活性探测）、`_tmp/scripts/run-fileops-probe.ps1`。教训一条：判定「窗口消失」前必须先区分 *hidden* 与 *hung*——本例 `SendMessageTimeout(WM_NULL)` 立即应答、`44` 线程全在 `Wait`，说明只是隐藏，虚惊一场。
- **逐行审计**：见 `_tmp/audit/gui/2026-10-17T1228-shell-fileops-and-resource-boundedness.md`。本轮改动全部落在测试/探针与文档，生产路径未触碰；构建 `0 warning 0 error`。
