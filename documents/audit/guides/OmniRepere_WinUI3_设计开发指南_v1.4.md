# OmniRepere — Windows 原生 GUI 设计与开发指南（v1.4 对齐版）

**适用代码：`apps/ps-gui-native/`｜更新日期：2026-10-15｜决策状态：D01–D04 全部确认｜规范依据：`OmniRepere_GUI_唯一权威设计文档_v1.4.md`**

> 本指南是唯一权威文档 v1.4 的**非规范性实施指南**。遇到描述冲突，以 v1.4 为准；不得从旧 v1.3、旧 ADR 或 v1.4-rc1 回引第二个权威版本。当前源码仍需实施与验收，文档签发不代表代码/发布达标。

## 0. 正式关闭的四项产品决策

| ID | 最终状态 | 开发执行要求 | 发布验证 |
|---|---|---|---|
| D01 | **单搜索窗口内嵌 Advanced 模式** | `MainWindow` 宿主 Quick/Advanced 两种内容状态；抽取 `AdvancedSurface : UserControl`，共享 `SearchSessionController`；删去第二搜索 HWND/入口 | Quick→Advanced→Quick 状态、焦点、结果连续；仅一个搜索 OS 窗口 |
| D02 | **MSIX 唯一正式发行** | 分离 packaged Release 和 unpackaged Debug/开发配置；加入可重复签名/打包/升级流程 | 真实 `*.msix` 安装、热键、托盘、后端 IPC、升级、卸载；unpackaged 不能代替 |
| D03 | **Windows 10 19041+** | `.vcxproj` 与 `Package.appxmanifest` 最低 `10.0.19041.0`；新 API 运行时保护 | Windows 10 build 19041 和 Windows 11 验收；19041 已停止 OS 安全维护，测试需隔离 |
| D04 | **≤40 MB 目标 / ≤80 MB 常态上限** | Private Bytes 统一口径测量；缓存/窗口隐藏回收；超目标优化、超上限阻断发布 | 记录隐藏/Quick/Advanced、Release MSIX、OS/硬件、Working Set 与 Private Bytes；任何放宽要新决策 |

四项均为**正式签发决定，非待讨论方案**。实现取舍只能在此边界内进行；特殊兼容性障碍按证据升级，不得默认变更用户决定。

## 1. 开发结论与实施原则

保留 Windows **WinUI 3 / Windows App SDK + C++/WinRT**、Rust daemon、现有 Insights/IPC/Shell 模块。优先修正关键正确性缺陷，然后做**唯一 Quick 入口与 Advanced Surface 整合**。先建立可复现的失败测试，功能正常后再做美术和性能优化。不要为了改善代码结构而大规模改动已完成的 XAML 与行为模型。

`MainWindow.cpp` 3,900 行、`FullSearchWindow.cpp` 7,242 行、`SettingsWindow.cpp` 2,039 行：均值得拆分，但不建议一次性将所有状态搬到新工程。按可验证的边界搬迁即可。

## 2. 当前模块现状和目标归属

| 文件/模块 | 已有功能 | 目标定位 | 修改程度 |
|---|---|---|---|
| `App.cpp/.h` | 启动及测试 probe 入口 | WinUI 生命周期、单实例激活 | 小 |
| `MainWindow.cpp/.xaml` | Hotkey、Tray、Launcher、增量搜索、类型 Tab、Quick Look、Onboarding | 唯一顶层搜索窗口和轻量 Launcher UI | 中 |
| `FullSearchWindow.cpp/.xaml` | 复杂搜索、Sessions、Facets、Inspector、Action Panel、文件操作 | 提取为 `AdvancedSurface` 嵌入单窗口；保留完整功能 | **中到大，但渐进** |
| `SettingsWindow.cpp/.xaml` | 扫描/排除、快捷键、历史、索引控制、外观 | 独立设置窗口 + 严格串行写队列 | 小到中 |
| `ipc/SearchClient.*`, `WireFormat.h` | 8MB framing、postcard 编解码、各种 IPC 访问 | GUI 唯一传输 adapter；修复异常安全 | 小到中 |
| `platform/ShellCapabilities.*` | 文件打开、Reveal、终端、Shell 原生菜单、IFileOperation | Windows 平台动作唯一实现 | **小但关键** |
| `insights/*` | 纯 C++ 展示/交互模型及状态计算 | WinUI/Backend 之间可测的 presenter/models | 尽量不改 |
| `tests/LogicProbe.cpp`, `ShellProbe.cpp` | 可执行无需 XAML/daemon 的逻辑和 Shell probe | 回归测试入口；增加真实副作用断言 | 小 |
| `ps-gui-native.vcxproj` | WinAppSDK 2.5.1、CppWinRT、x64 unpackaged self-contained | unpackaged Debug/开发保留；**新增可实际生成 MSIX 的 Release 打包项目/配置** | 中 |

建议抽出的边界：`SearchSessionController`（唯一 query/filters/generation/request state）、`AdvancedSurface`（单窗口二级 UI）、`SettingsTaskQueue`（有序后台修改）、`SafePipeOperation`（生命周期受控的 `OVERLAPPED`）。先将新控制器作为薄 facade 引入，逐步减少两个 Window 类对搜索的重复掌控。

## 3. Gate A：必须先修的三项代码缺陷

### A1. 实际执行 Windows Shell 文件操作

修改 `platform/ShellCapabilities.cpp:1112` 之前位置，使任何非 Shortcut IFileOperation 在参数绑定成功后调用执行阶段：

```cpp
// 仅为必要语义顺序示例，实际应复用本项目的 MapOperationFailure / Failure。
if (SUCCEEDED(result)) {
    result = operation->PerformOperations();
}
BOOL aborted = FALSE;
const bool abortKnown = SUCCEEDED(operation->GetAnyOperationsAborted(&aborted));
if (FAILED(result)) {
    return MapOperationFailure(result);
}
if (abortKnown && aborted) {
    return Failure(ShellErrorKind::Cancelled, 0);
}
return ShellOutcome{};
```

必须检测 `SetOperationFlags`、`RenameItem` 等前置方法各自 HRESULT；**先 Perform，再查询 aborted**。如果执行返回 S_OK 但文件最终状态未确认，界面只能称“操作已提交/执行返回成功”，文件业务真正完成后才提示成功。真实盘面检查需在异步 FileOperation 线程中进行；复制/移动后触发索引 reconcile，注意新的与旧的文件路径。

必要用例：正常重命名，大小写变化，目标文件已存在，跨卷 move，权限失败，取消对话框，回收站恢复可能性，不可移动网络根。`ShellProbe` 目前只验证纯逻辑不足以证明事务完成，新增 temp-dir Integration Test。

### A2. 隔离 FullSearch 搜索队列和取消队列

修复 `FullSearchWindow::SearchWorker` 的 wait：

```cpp
implementation->signal.wait(lock, [this] {
    return implementation->exitRequested || !implementation->queue.empty();
});
if (implementation->exitRequested) return;
if (implementation->queue.empty()) continue; // 额外安全阀
PendingAction action = std::move(implementation->queue.front());
implementation->queue.pop_front();
```

`CancelWorker` 保持自己的 `!pendingCancels.empty()` 谓词；任何线程消费前都必须先检查本队列的状态。建议后续分别使用 `searchCv` / `cancelCv`，便于维护和避免无关唤醒。多线程测试应覆盖 cancel-only、close+cancel、search+cancel 同时入队、worker 抢队列和 1000 次快速查询切换。

### A3. `OVERLAPPED` 取消必须等待 completion

现有 `ipc/SearchClient.cpp:306–310/337–341` 在取消后立即关闭 event 并退出函数，不能保留。重构 `Read`/`Write` 的每一段 I/O：

1. 创建独占的 `OVERLAPPED` + manual reset event；挂起操作标志 `pending=true`。
2. `ReadFile/WriteFile` 非挂起错误 → 无 I/O 在飞 → 正常释放。
3. 等待事件或超时。成功 → `GetOverlappedResult(..., FALSE)` 取得实际字节数；做短读/短写处理。
4. 超时且仍 pending → `CancelIoEx(handle, &ov)`；**继续等待直至该 I/O 已完成或已作为取消完成**；从 `GetOverlappedResult` 判定结果；随后才能释放 event/ov。`ERROR_NOT_FOUND` 是竞争完成可能状态，不能代替 completion。
5. 取消等待不得造成窗口析构永久挂起；如果设备行为恶劣，保留 operation 内存/handle 直至 kernel completion，使用受控后台 completion worker，不得通过“提前销毁”换取快速关闭。

请采用 RAII 对象封装 event/pipe handle；确保所有异常路径释放句柄且无悬挂异步操作。建议加入故障注入测试（server 停止读、停止写、断开 pipe、终端退出、超时完成竞态）及 Application Verifier / page heap。

## 4. Gate B：任务、取消与 IPC 的补丁

### B1. Settings 不允许无声覆盖跨类型写入

当前 `SettingsWindow::Implementation::pending` 是单槽，每个 `SubmitX` 前都 `pending = PendingAction{}`。替换为受 mutex 保护的**有界队列**，建议常量 `MaxPendingSettingsActions=16`。

- 相同设置键的新值可合并为最新值（如 Theme 2 次切换）；**AddRoot/RemoveRoot/ExcludeRules/RebuildIndex/ClearHistory 等有副作用动作不得被不同任务丢弃**。
- 队列满时保留已有动作、拒绝新动作并立即反馈；用户触发后显示 `Queued → Running → Applied / Failed`，成功必须由 daemon 回读确认。
- Settings 隐藏或关闭时已提交的持久化动作不能默默取消，除非界面明确提示并由用户确认。
- `SetBusy` 只是一道 UI 门禁，不能作为后台竞态正确性的保证。

### B2. 限制 wire 内每层 Vec 的数量

`SearchClient.cpp:525` 在 `reserve()` 前验证 `sampleCount` 是否在后端协议上限内。`sceneCount` 超过后端允许上限就拒绝，避免恶意声明让线程长期消耗 CPU。统一为固定 wire schema 常量（以 Rust 定义为准），而非随意猜测阈值。

- `ByteReader::Varint` 应检查第 10 个字节的溢出位，必要时拒绝非规范编码；任何 `uint64_t → uint16_t/uint32_t` 缩窄都需检查。
- 一个帧内最大 8MB 仅限制总体 bytes，不等于嵌套 vector reserve 安全。
- golden fixtures 用 Rust daemon 同版消息生成，作为 C++ 解码和反向编码的互通测试。未来优先考虑 build-time 自动导出 discriminators，减少硬编码漂移。

### B3. 清 query / 隐藏 / 重新输入的取消

清空时调用统一 `CancelActiveQuery`（在上锁范围登记取消 ID，锁外 `signal.notify_all`），同时 bump generation 和清掉 UI rows；取消失败仍靠 generation guard 隔离结果。不要只清 UI，避免 backend 无用工作。

- Phase 1 lexical 首屏与 Phase 2 semantic refine 使用统一 request generation，但须能辨别语义批次，不让早到的空 batch 清掉词法结果。
- `requestId` 在首帧到达前未知时，取消申请可标记 pending，待服务端 requestId 发布后立即发取消。
- 隐藏窗口、输入框清空、Alt+Tab、daemon restart、Advanced 模式关闭分别有独立回归断言。

### B4. 单实例与异步回调

`App.cpp` 启动前检查实例标识并重定向后来激活，避免第二进程常驻托盘或热键冲突；对同一用户 session 与不同用户 session 分别测试。`[this]` dispatcher lambda 按窗口弱引用重构高风险者，确认所有 worker 死亡早于 owning window 销毁；析构 wait 需要实际测试超时与重启。

## 5. Gate C：唯一搜索入口设计迁移（最大改动项）

**D01 最终形态**：恰好一个可搜索的顶层 WinUI Window / HWND。默认紧凑 Quick Launcher，在**原窗口内切换并扩容**为 Advanced Surface；回到 Quick 时恢复紧凑尺寸/焦点/会话。Settings 可以独立。不得引入独立 Full Search 窗口、独立附属搜索窗口、第二搜索会话控制器，原功能范围必须保留。

推荐迁移顺序：

1. **冻结现有功能截图与行为**：记录 Quick 零输入/有结果、List/Details/Gallery/Timeline、Inspector 四 Tab、Sessions、Saved Search、Action Panel、右键菜单等屏幕行为与快捷键。
2. 新建 `AdvancedSurface.xaml` / `.h/.cpp` (`UserControl` 或页面内容)，先原样复用 FullSearch XAML 的内部 `<Grid>`，把 XAML 根从 `<Window>` 变成可宿主 `<UserControl>`；不要将另一个 Window 强塞进视觉树。
3. 引入同窗口 `SearchHost` 控制显示 Quick/Advanced 模式、大小和焦点。原 `FullSearchWindow::ShowWithQuery/BeginSearch` 拆为内部接口 `AdvancedSurface::ActivateWithSession(...)`。
4. 搜索 session 状态先通过小 facade 共用：Quick 文字/筛选/结果 ID 与 Advanced 互传，禁止切换时自动执行第二份相同 query；合并为单一 `SearchSessionController` 可放到第二个 PR。
5. 改写 `MainWindow::ShowAdvancedSearch`：仅切换模式和 UI 视图，不再 `winrt::make<FullSearchWindow>()`、`Activate` 第二窗口或 `AttachOwner`。
6. 设置保存成功、历史/主题变化、文件操作完成分别向同一控制器或通用消息总线发事件；用 `generation` 屏蔽过期事件。
7. 测试无数据损失/无额外数据库、从多选/上下文导航返回 Quick、关闭 Advanced 后 bitmap 缓存释放、同一显示器 DPI/工作区边界。
8. 迁移通过后移除旧 `FullSearchWindow` 编译项；实现逻辑仍可按 `insights` 原模块保留。禁止一次改动 7,000 行同时重写业务算法。

### 建议最小架构

```text
App (single-instance activation, tray lifetime)
 └─ MainWindow [ONE top-level search HWND]
     ├─ QuickSurface (search entry, query TextBox, Top-K, Quick Look)
     ├─ AdvancedSurface (facets, sessions, views, inspector, action panel)
     └─ SearchSessionController
          ├─ SearchClient (bounded IPC)
          ├─ SearchCancellation / generation
          ├─ Shared result ordering & selection model
          └─ Status + errors
SettingsWindow ────► SettingsTaskQueue ──► SearchClient
WindowsShellAdapter ──► ShellCapabilities (Win32/COM)
```

## 6. Fluent UI 与最低干预的视觉规范

| 构件 | 优先使用 | 避免 |
|---|---|---|
| Launcher | 无标题栏 WinUI Window、TextBox、圆角系统 brush，搜索框保持 `54–58 DIP` | 自研 GPU/DirectX 绘制器、WebView |
| Search rows | `ListView` + 虚拟化 + DataTemplate + text trimming | 一条记录一个独立 HWND，整表重绘 |
| Filters | ToggleButton/Pill 式 Tab，少量级联 chip | 输入前展示全套分类和导航 |
| Advanced | **单 HWND 内嵌 `UserControl`** 内容切换及自适应扩容；原位承载 List/Details/Gallery/Timeline、Inspector | 第二个搜索顶层或附属 HWND |
| Preview | 延迟解码 + 小 bitmap + `BitmapImage`/系统适配器 | 提前解码所有缩略图 |
| Tooltip/Toast | InfoBar、ToolTip、System Tray 适量反馈 | 每击键显示微动画或 Spinner |
| Accessibility | AutomationProperties、原生焦点、键盘手势、IME、High Contrast | 仅依赖颜色区分错误/成功 |

保持透明度与阴影简洁；减少空背景但通过对齐、间距、面板层级和证据强调体现金融类应用般的精致感。遵循 WinUI 主题 token 与 `ReducedMotion`，不要定期绘制虚假进度。WinUI 内部图形合成允许使用 GPU，但 GUI 应用不得自建设备或渲染循环。

## 7. D02 / D03：MSIX 正式发行与 Windows 10 19041 兼容实施

### 7.1 源码事实和发布目标

现有 `ps-gui-native.vcxproj` 使用 `Microsoft.WindowsAppSDK 2.5.1`、`Microsoft.Windows.CppWinRT 3.0.260818.1`，已有 `Package.appxmanifest`，项目实际仍是 `WindowsPackageType=None`、`WindowsAppSDKSelfContained=true`；Debug/Release 都只有 x64。`WindowsTargetPlatformMinVersion` 和现有清单 `MinVersion` 是 `10.0.19041.0`。**存在 manifest 不代表项目能够生成 MSIX。**

已确认发布形态：

| 配置轨道 | 目的 | 成功产物 | 规范地位 |
|---|---|---|---|
| `Dev-Unpackaged`（现有 `.vcxproj`） | Debug 与本地集成测试、性能对照 | unpackaged EXE + 运行时依赖 | **开发专用** |
| `Release-MSIX`（需新增打包项目或明确的官方 MSIX 配置） | 分发、升级、卸载、安装环境验收 | 签名可安装的 `*.msix` / `*.msixbundle` | **唯一正式发行路径** |

落地次序：

1. 保留当前 `.vcxproj` 的可构建开发轨道，在仓库引入解决方案与**Windows Application Packaging Project (`.wapproj`)**，或等效、经 WinUI 3 官方支持且可复现的 MSIX 构建方案；不要仅把 `WindowsPackageType=None` 改成一个未验证的猜测值。记录安装的 VS/MSVC、Windows App SDK 与 Windows SDK 实际版本。
2. 让 `Package.appxmanifest` 由正式发行项目纳入构建；校准 `Identity Name`、`Publisher`（必须与签名证书匹配）、版本递增、可执行入口、应用图标、权限/能力及依赖，确保最终包中确实包含 GUI 二进制与必要 runtime。
3. 以 `Release-MSIX|x64` 构建、签名、产物校验、干净机器安装、启动与诊断，并检查升级同一 Package Identity、卸载、设置/数据持久性。证书/密钥由构建机保管，不写入仓库或脚本明文。
4. 在 packaged 身份下单独验证 Windows App SDK 初始化、`RegisterHotKey`、Shell 通知区托盘、`IFileOperation`、Explorer 跳转、单实例激活、命名管道到 Rust daemon、进程退出和异常恢复；功能在 unpackaged 路线通过不足以证明 packaged 通过。
5. 最低版本保持 `.vcxproj` `WindowsTargetPlatformMinVersion=10.0.19041.0`、所有正式 MSIX manifest `TargetDeviceFamily MinVersion=10.0.19041.0`。使用较高 Windows SDK 编译时对新 API 添加 OS 版本检测和降级。**必须在原生 Windows 10 build 19041 环境安装真正的 MSIX 并完成全套核心验收**；另有 Windows 11 对照矩阵。
6. Windows 10 version 2004 (build 19041) 于 2021-12-14 结束官方维护；保持产品最低兼容目标，但把其测试环境隔离。若当前所选 Windows App SDK/依赖事实上无法覆盖 19041，**发布阻断**并提供完整证据，供用户另行决策；不得私下将最低版本提高为 19044 / Windows 11。

### 7.2 开发轨道已有构建命令（不等同于发行验证）

在 Windows 的 Developer PowerShell for Visual Studio 中：

```powershell
msbuild apps\ps-gui-native\ps-gui-native.vcxproj /t:Restore /p:Configuration=Debug /p:Platform=x64
msbuild apps\ps-gui-native\ps-gui-native.vcxproj /t:Build /p:Configuration=Debug /p:Platform=x64 /m /v:minimal
msbuild apps\ps-gui-native\ps-gui-native.vcxproj /t:Build /p:Configuration=Release /p:Platform=x64 /m /v:minimal
```

以上最后一条仍是**现行 unpackaged 项目的 Release 编译**，不生成正式 MSIX。完成 `.wapproj` 集成后，把实际解决方案/打包项目路径和经验证的 MSBuild 指令补充到仓库 CI；当前不可杜撰不存在的 `.wapproj` 名称或宣称打包成功。

现有探针需检测真实生成目录后执行：

```powershell
.\OmniRepere.exe --logic-probe
.\OmniRepere.exe --shell-probe --case pure --out .\shell-probe.txt
```

探针参数、额外 `--case` 用例依源码定义；另外增加真实 temp-dir 文件动作测试，不把纯逻辑探针当成文件系统副作用证明。

### 7.3 MSIX 发布 Gate

- [ ] Release-MSIX 产物真实生成，签名校验通过、Publisher 匹配、版本递增；能安装、覆盖升级、卸载。
- [ ] 真正 Windows 10 build 19041 的最低系统 MSIX 安装/启动/热键/托盘/文件动作/IPC/多显示器与 IME 测试全部通过。
- [ ] Windows 11 上执行同套回归；未使用超过 19041 且无保护的系统 API。
- [ ] 发布环境下执行功能/性能测量；**unpackaged 测试仅用于诊断比较**。
- [ ] 与 daemon 进程和文件/索引数据的更新/卸载边界明确，不能因包升级丢失用户业务数据。

Microsoft 官方参考：
- https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/packaging/
- https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/publish-first-app
- https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/support
- https://learn.microsoft.com/en-us/windows/msix/supported-platforms
- https://learn.microsoft.com/en-us/lifecycle/announcements/windows-10-version-2004-end-of-servicing

### 7.4 D04：GUI 内存测量与优化方法

- **目标**：GUI 进程 Private Bytes 常态 `≤40 MB`；**发行硬上限**常态 `≤80 MB`；超 40 MB 先归因/优化并报告，超 80 MB 不得宣称通过。
- **统一口径**：测 `OmniRepere.exe` 的 Private Bytes（含 WinUI/运行时与 decoded cache，Rust daemon 进程独立统计），另列 Working Set；验收比较按 1 MB = 1,000,000 bytes，并附原始 bytes，避免 MB/MiB 混用。覆盖 (a) 托盘隐藏且空闲，(b) Quick 稳态，(c) Advanced 稳态；附 OS build、硬件、Release-MSIX、索引规模、会话时长、采样频率及窗口预热方式。
- **设计约束**：decoded-cache Quick 上界 `32 MB`、Advanced `64 MB` 只是**可占用的最高容量**；按总私有提交内存余量动态收紧，不预分配上界，也不要求保留离开视图的位图。窗口缩小/隐藏必须释放高成本缓存、取消无关预览并停止动画。
- **验证顺序**：空启动基线→仅 Query→加入列表→预览→Advanced 四视图→多 Session→24h 保持→反复唤起/收起。逐阶段记录稳定增量，定位 XAML/WinUI/bitmap/IPC cache 中的真实成本。
- **例外程序**：如经充分优化后仍超 80 MB，提交可复现样本及优化代价评估，等待用户批准下一版权威文档调整；当前 v1.4 的 80 MB 门禁不自动失效。

## 8. WinUI 门禁测试清单

- [ ] 运行 `LogicProbe`、`ShellProbe` 全部测试，附带 `exit code`、日志、构建 SHA、WinSDK 版本。
- [ ] Shell 文件动作真的改了磁盘；执行取消/失败时不虚报成功。
- [ ] cancel-only 唤醒与 `OVERLAPPED` 超时无崩溃/资源泄漏。
- [ ] 逐字输入 / 拼音 IME / 复制粘贴超长 query / 清空 query / stale results / daemon restart。
- [ ] 零输入仅搜索框；输入后六类 Tab、流式结果与稳定行高；Quick/Advanced 共用 session。
- [ ] 键盘 `Enter/Esc/↑/↓/Space`；右键 Shell Context Menu、Tab 可达、屏幕阅读器可报出命中信息。
- [ ] 2 个显示器、100/125/150/200% DPI、窗口休眠与恢复、远程桌面及 Windows High Contrast。
- [ ] Tray 显示/隐藏/退出、hotkey 更新/冲突回退、App 双开重定向、daemon 关停独立性。
- [ ] 隐藏态 CPU/IO 接近零；WinUI `Private Bytes` 实测，首屏/p95/p99 延迟记录机器环境和索引规模。
- [ ] UI 长期运行 24h 并经历 Settings 开闭、1000 次查询更替、Advanced 多 Session 切换，无持续内存增长。
- [ ] `Release-MSIX` 已真实安装、升级、卸载，并在 Windows 10 build 19041 / Windows 11 两条路径通过；unpackaged 仅作开发测试。
- [ ] 发布版 GUI 进程 `Private Bytes`：常态 40 MB 优化目标已报告，80 MB 硬上限通过（隐藏/Quick/Advanced 三类样本）。
- [ ] `D01–D04` 对照表全部关闭，无第二个搜索 OS Window、无仅凭 manifest 宣称已发布的假阳性。

## 9. PR 拆分建议（降低回归面）

| PR | 内容 | 禁止夹带 | 验收 |
|---|---|---|---|
| `fix/shell-execution` | P0-01 + Shell 实际副作用测试 | UI 重布局 | 文件真实变更与异常反馈 |
| `fix/async-pipe` | P0-03 + timeout/cancel tests | IPC 协议大改 | 无悬挂 OVERLAPPED |
| `fix/full-queue` | P0-02 + 并发测试 | Advanced 视觉改版 | 无空队列 front |
| `fix/settings-queue` | 设置 FIFO、结果回读 | 添加 Settings 新功能 | 写入不丢 |
| `fix/wire-bounds` | sample/scene 上限、golden tests | 改 Rust ranking | 恶意帧拒绝 |
| `feat/single-search-host` | 一顶层窗口 + Advanced 嵌入 | 删除已实现高级功能 | 功能与键盘行为等价 |
| `build/release-profile` | **MSIX 唯一发行配置**、Win10 19041 兼容、单实例、Private Bytes 40/80 MB 门禁 | 修改模型推理引擎、提高 MinVersion、静默放宽内存限制 | Windows 10 19041 + Windows 11 真实 MSIX 发布回归合格 |

最后对照新版权威文档逐项关闭条目。任何功能因迁移变更超过已冻结 UX 行为，先提出文档差异，再修改源码。

## 10. 版本与状态说明

- 此指南版本对应已正式签发的 `OmniRepere_GUI_唯一权威设计文档_v1.4.md`；旧指南和 rc1 仅作为非权威历史。
- **D01–D04 已全部确认**，不再提供供用户选择的替代方案；修复任务 P0/P1 与发布 Gate **仍未完成**。
- 此交付只修改文档及其分发包，**没有修改源码、创建 `.wapproj` 或执行 Windows 实机编译/测试**。
