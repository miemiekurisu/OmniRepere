# OmniRepere GUI 唯一权威设计文档 v1.4

**签发日期：2026-10-15｜版本：v1.4 正式版｜状态：已签发 / 生效｜签发依据：用户确认 D01–D04**

**适用范围：Windows GUI 及跨平台共用产品交互契约。Windows 专有实现规则只对 Windows 前端生效；macOS / Linux 的技术框架由其各自平台设计决定。**

**规范效力**：本文件是 OmniRepere GUI 产品、交互、Windows 原生 UI 技术边界及验收条件的**唯一权威文件**；自签发日起，全面取代 `OmniRepere_GUI_v1.3.md`、`ADR-GUI-001-Windows-Native-Frontend.md` 在 GUI 范围内的规范地位。旧文件可移入 `legacy/docs/` 只读归档；不得与本文并列用作开发依据。Rust 后端架构和 IPC 协议仍由其各自的后端权威定义，本文不覆盖后端协议事实。审计报告和 WinUI 开发指南是从属于本文件的实施材料。

## 0. 已正式签发的设计决策

| ID | 正式决定 | 状态 | 实施含义 |
|---|---|---|---|
| F01 | 一个 Quick Search 搜索入口；不提供第二独立搜索窗口 | **已生效** | `FullSearchWindow` 不再作为顶层入口 |
| F02 | Windows 原生 C++20 + C++/WinRT + WinUI 3 / Windows App SDK / XAML | **已生效** | 排除 .NET、Qt、WebView、egui、Rust GUI 和 GDI 自绘 |
| F03 | Rust `personal-queryd`、`personal-indexd` 为后端唯一业务权威 | **已生效** | GUI 通过 bounded named-pipe IPC 调用后端 |
| F04 | 不自研 GPU 渲染器；允许 WinUI/DWM 内部图形合成 | **已生效** | 不引入第二套渲染管线 |
| F05 | 热键唤起时零输入仅显示搜索框；输入后展开类别和结果 | **已生效** | 维护托盘常驻、流式结果和键盘主导交互 |
| D01 | **同一搜索 Window 内嵌 Advanced Surface**，由 Quick 模式原位扩容并切换内容 | **用户已确认** | **不使用独立顶层 Full Search 窗口，也不采用独立附属搜索窗口**；Quick 与 Advanced 共享 query、generation、selection 和结果会话 |
| D02 | **正式发行唯一默认路线为 packaged MSIX**；**unpackaged/self-contained 仅开发、调试和自动化测试** | **用户已确认** | 正式发行需真实生成、签名、安装与升级 MSIX；当前 unpackaged `.vcxproj` 不能直接作为发行结果 |
| D03 | **最低兼容目标 Windows 10 version 2004 / build 19041（`10.0.19041.0`）及更新版本，包括 Windows 11** | **用户已确认** | 19041 必须真实安装运行回归；任何较新 OS API 需降级分支，不得悄悄提升 `MinVersion` |
| D04 | **GUI 常态 Private Bytes 目标 ≤40 MB，发布常态上限 ≤80 MB** | **用户已确认；指标等待实测** | 按统一测量口径验证；超过 40 MB 需优化与记录，超过 80 MB 阻断发行，除非用户基于数据另行批准修订 |

**决策关闭**：D01–D04 均已确认，v1.4 不再存在等待用户选择的发行路线或界面路线。未来指标修订、兼容性调整与功能范围变化需显式提出变更并升版，**不得根据实施难度擅自修改决策**。

**兼容性注意**：Windows 10 build 19041 对应 2004 版本，该系统版本已于 2021-12-14 结束官方维护。这里冻结的是 OmniRepere 的**技术兼容目标**，不代表微软仍为该系统提供安全更新。Windows App SDK 具体版本、原生 Shell/COM 功能以及 MSIX 的实际可用性必须在 19041 上验证；某版本依赖不能运行时应列为发布阻断与升级决策，不得静默降低兼容范围。[微软版本生命周期](https://learn.microsoft.com/en-us/lifecycle/announcements/windows-10-version-2004-end-of-servicing) · [Windows App SDK 支持矩阵](https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/support)

## 1. 产品边界与优先级

**目标**：像网页搜索一样在个人机器的文件名、路径、文档正文、OCR、图片、视频场景、音频转写、书签、笔记与相关内容之间找回信息，即使用户只记得内容、场景或上下文。

**优先级**：输入即响应 → 找得准 → 操作少 → 认知负担低 → 空闲 CPU/RAM/IO 极低 → 多模态一致 → 高级能力可发现 → 视觉质感。安装体积属于次要约束；允许为了稳定与检索质量采用足够完整的原生运行时。

- GUI 只管理展示、局部视图状态、交互和 Shell 操作；不能在 GUI 中实现索引、模型推理、搜索排名或独立业务数据库。
- Core search、ContentIdentity、权限、离线根目录和设置状态来自 daemon，GUI 不以预加载的 SQLite 查询作为首屏前置条件。
- 所有昂贵能力按需开启；从 L0 Launcher 唤起到首屏可用结果不能依赖 OCR、ASR、视频解码、远端服务、长生命周期模型或画廊预览。
- 用户信息默认本地处理，展示与动作严格遵循当前权限与隐私设置。是否记录搜索历史是明确的用户设置。

## 2. 统一界面体系

```text
System tray + Global Hotkey
             │
             ▼
       ONE Search Window / ONE Session Authority
             │
       ┌─────┴──────────────────┐
       │ L0 Quick Surface       │  热键唤起 / 零输入 / 增量输入 / Top-K
       │ L1 Inspect Overlay     │  Quick Look / 显示证据 / 操作菜单
       │ L2 Advanced Surface    │  Facets / 多视图 / Inspector / Lens
       │ L3 Workspace           │  Sessions / Saved Search / Buffer / Collection
       └────────────────────────┘
             │ bounded local IPC
       personal-queryd (Rust) ↔ personal-indexd (Rust)
```

- 只存在一个可由全局热键进入的搜索入口。高级模式与普通模式共享 query、generation、selection、result IDs、排序基础规则、动作模型和缓存；切换模式不重复发起内容相同的查询。
- **Settings** 可以使用独立原生设置窗口，因为它不是第二搜索入口；Onboarding 仅在首次运行或无扫描位置时出现。Tray 菜单属于 Shell 宿主。
- **D01 的具体模式已冻结**：Quick 和 Advanced 是**同一搜索 HWND 的两个嵌入式内容状态**。从 Quick 升级至 Advanced 时扩展宿主宽高、显示高级布局；退回 Quick 时收拢布局并恢复焦点。高级搜索功能不得形成新顶层 OS 窗口或附属搜索 OS 窗口。Quick Look 可作为同一窗口内部 overlay。
- 高级功能保持原 v1.3 的功能范围，迁移形态优先于重写算法或 UI；不得为统一窗口而删除 Finder/Filter/Inspector/Workspace 已完成能力。
- 高级模式经用户明确操作/快捷键从 Quick 进入；全局热键默认唤起并聚焦唯一搜索窗口。退出高级模式回到同一窗口的 Quick 状态。隐藏 Launcher 不关闭 daemon。

## 3. Quick Surface（L0）

**默认视觉**：Windows Fluent 风格、边界清晰；无标题栏。静置外观的**唯一权威**是 `documents/效果图/蓝色流韵中的极简搜索栏.png`：空查询时 Launcher 只有搜索胶囊本身，实测比例 `1179×78 px`，按 100% DPI 折算 `738×49 dp`（长宽比约 15:1），胶囊是完整 stadium，圆角半径 = 高度 / 2（`24.5 dp`），**无投影**。

带查询时同一个窗口成为结果卡片：内容宽 `738 dp`，卡片左右各内缩 `25 dp`（窗口宽 `788 dp`）、顶部内缩 `32 dp`。结果行 `58–62 dp`，最多可见 `7–8` 行，窗口最大高约 `550–620 dp`。Windows 显示器适配以 DIP、工作区边界及每显示器 DPI 实测为准。

> **CR-19（2026-10-18）作废本段与 CR-10 / CR-11 / CR-12 / CR-15 的附属分层光晕窗口**：现行静置轮廓只用「解析式逐扫描线窗口区域 + XAML 自绘」两件事，`platform/PillHalo` 模块与 `HaloMarginPixels`/`RingCoverage` 一并删除；下面的文字保留为实测事实与已排除方案的历史记录，不再是实现要求。

**效果图四角透出桌面，而 WinUI 3 窗口没有每像素 alpha**（实现取舍见 CR-09 / CR-10 / CR-11 / CR-12）：根背景设为 `alpha=0` 时客户区每个像素实测仍合成为不透明 `#FFFFFF`，in-app acrylic 也不采样桌面（黑色桌面上 `TintOpacity=0.25` 实测 `#FBFBFB`）；官方 *Apply rounded corners in desktop apps* 只把系统圆角作用于矩形窗口，并把“每像素 alpha 分层”与“窗口区域”明确列入“即使调用 opt-in API 也永不圆角”一类，`DWMWA_WINDOW_CORNER_PREFERENCE` 在本机（Windows 10 22H2 / 19045）返回 `E_INVALIDARG`。因此静置轮廓由**两个官方手段组合**，二者都是纯几何，**不使用任何贴图，也不做 GDI 自绘**：(1) 按理想 stadium 逐扫描线生成的窗口区域 + `SetWindowRgn` 把四角留给桌面；(2) 附属的每像素 alpha 分层窗口（`WS_EX_LAYERED` + `UpdateLayeredWindow(ULW_ALPHA)` + `AC_SRC_ALPHA`）承担边缘抗锯齿，它按胶囊的解析距离场（点到水平线段的距离减半径）逐像素求覆盖率，`ramp = 1 逻辑像素`、环宽 `3 · ramp`，像素由公式生成而不是任何图像资源。区域向内收缩 `ClipInsetPixels(dpi)`，使 1-bit 切口落在光晕的不透明核心之下，于是肉眼看到的边界是合成器 alpha 混合的结果；胶囊本体与文字仍由 XAML 绘制并由合成器抗锯齿。实测（窗口 `744×55`、客户区 `738×49`、桌面 `#0d1117`、`100 %` DPI）：胶囊四向极值与理想 stadium 完全重合，左半弧 `49` 行的逐行边界对理想圆的偏差最大 `0.081 px`，弧段上出现 `26` 级不同覆盖率（`0.16 … 0.96`），不再是 1-bit 阶梯；直线段因边界恰与像素网格对齐而是真实的硬边，与 XAML 自绘直线一致，不是缺陷。

状态：`Hidden → SearchBoxOnly → Typing → FirstResults → StreamUpdate → IdleVisible`；无结果、daemon 离线与索引未完成是可解释的并列视图状态。

- 热键唤起：焦点必须给 SearchBox；**有效输入前不显示** Recent、Frequent、Pinned、历史、类型 Tab、结果空壳或进度。仅首次引导/无根目录的明确 Onboarding 允许代替正常态。
- **窗口只有两种形态，且由查询决定**：空（有效）查询 = 胶囊 `738×49 dp`，客户区严格等于胶囊（`738×49 dp`），边缘由 CR-19 的解析式窗口区域提供（附属分层光晕窗口已作废），不带结果卡片正文、不带类型 Tab、不带结果空壳、不带进度行；有效查询 = 结果卡片，并同时清除窗口区域。形态切换保持窗口水平中心与顶边，只向下生长；Onboarding 是唯一允许替代正常态的第三种内容状态。
- **轮廓几何不变量**（静置形态，实现级）：WinUI 3 桌面 HWND 在 `SetBorderAndTitleBar(false, false)` 之后客户区仍四周内缩 `3 px`（实测窗口 `744×55` ⇄ 客户区 `738×49`）；`SetWindowRgn` 裁剪的是整个窗口，所以区域矩形必须由 `GetClientRect` + `ClientToScreen` − `GetWindowRect` 换算到窗口坐标，提交给 `SetWindowPos` 的尺寸必须把这段边框加回（否则胶囊按客户区缩水）。区域向内收缩 `ClipInsetPixels(dpi) = round(2 · dpi/96)`，实现须满足 `ramp ≤ inset ≤ 2.5 · ramp`（`ramp = dpi/96`，钳位 `96…384`），以保证 1-bit 切口始终藏在光晕的不透明核心之下；光晕表面 = 客户区四周各外扩 `HaloMarginPixels(dpi) = ceil(ramp/2) + 1`。`HRGN` 仍是 1-bit 掩码，但它不再是肉眼看到的边界，因此不得用贴图或 GDI 自绘去掩盖阶梯，也不得改用矩形窗口的 DWM 系统圆角（既不是 stadium，也只有 Windows 11 支持）。区域必须是上下、左右都镜像对称的真 stadium：`CreateRoundRectRgn` 的弧段不按圆心取点，实测上下不对称且半径残差约 `1.5 px`，已作废（CR-11）。XAML 侧 `SearchPillStyle` 的 `CornerRadius` 取 `24.5 dp`，与光晕半径同心，避免两套曲率互相显形。 **CR-19 收紧**：现行实现只保留向内收缩 `inset = (dpi ≥ 192 ? 2 : 1) px` 与逐扫描线 stadium 区域（像素中心判定、上下左右共用同一表达式，故两顶帽必然镜像）；「光晕表面 = 客户区四周各外扩 `HaloMarginPixels(dpi)`」与 `ramp ≤ inset ≤ 2.5·ramp` 这条约束随附属分层窗口一起作废，不再是实现要求。
- 空查询形态没有承载正文的空间，因此该状态下产生的错误/提示改由**托盘通知**（`NIM_MODIFY` + `NIF_INFO`）呈现，同时文本保留在状态行，待下一次卡片形态出现；不得因为窗口收拢而丢弃失败信息。
- 每个有效字符都可触发即时词法/前缀/精确检索；语义 refine 可以等待短暂输入稳定，**不得拖延第一批结果**；中文 IME 合成中不误触普通快捷键。
- 用户输入后结果面板从框下逐步生长。固定六个基础类别过滤：全部 / 文档 / 图片 / 视频 / 音频 / 其他；不能把书签/笔记错误地标为某个文件类别。
- 结果卡最多三个信息层：**名称与图标/类型**、**命中证据**（高亮片段、页码、时间戳、OCR/场景/正文来源）、**位置与时间/大小**。缺失证据时不伪造；数值相关度默认不占据主视觉。
- 列表使用 WinUI 虚拟化控件；固定主要行高，异步 evidence/snippet 不引发整页大幅抖动；默认按后端综合相关度，用户交互之后可见排序冻结。
- 结果从同一个 `request_generation` 进入视图，过时 generation 必须丢弃；键盘与鼠标共享 Active Result；`Esc` 优先关闭临时层/展开组，其次隐藏窗口。
- Exact Duplicate 显示 ×N，受设置控制的 hover 展开和用户手动 pinned 展开彼此独立；相近版本不能误作为完全重复项合并。

## 4. Advanced Surface（L2）与 Workspace（L3）

**层级定位（D01 已冻结）**：在**当前搜索 Window 内原位切换为 Advanced Surface**，同时调整宿主窗口尺寸，提供多条件检索与多结果比较；不得使用第二个搜索 HWND。以下功能维持 v1.3 既有设计与已实现模型：

| 面向用户的能力 | 交互契约 | 加载策略 |
|---|---|---|
| Refine / Facets | 类型、路径、扫描根、扩展名、时间、大小、来源；可移除 chips | 显式打开时查询；选择影响搜索 generation |
| Advanced Builder | 高级语法、组合条件、模板/片段与反馈 | 可折叠、可追溯原始 query；不自动替用户改变语义 |
| List / Details / Gallery / Timeline | 相同结果集四种视图；Details 可选列及排序，Gallery 仅可视项解码，Timeline 时间轴 | 单实例视图渲染；切换仅重投影或必须时查询 |
| Inspector | Preview / Matches / Info / Related 四 Tab；内容片段可定位页/段/时间戳 | 选中稳定后再请求；选中变化取消旧任务 |
| Context Lens | 位置、时间、版本、相似、使用关系 | 明示当前范围与退出路径；Back/Forward 可恢复 |
| Search Sessions | 有限并行保存检索状态，提供新建、切换、关闭、固定与恢复 | 不复制完整结果/缩略图缓存；统一活动渲染器 |
| Saved Search / Smart Collections | 查询条件保存与重新执行；区分静态定义与当下结果 | 后端持久化；UI 必须读回确认 |
| Favorite / Tag / Note / Collection | 结果级个人组织、选择缓冲、多选、批处理 | 所有业务写入经 daemon；失败必须可见 |
| Unified Action Panel | 依据选中结果与权限展示可执行动作；文件动作逐步确认 | 延迟构建；不会因面板关闭留后台任务 |
| History / Revisit | Recent、Frequent、Pinned、Continue 仅高级模式/工作区展示 | 遵循显式关闭、保留周期和清除历史设置 |

**单窗口迁移限制**：复用已有 `insights` 的 `Workspace/Actions/History/Appearance` 和已有 XAML 的命中展示/列配置，提取 `FullSearchWindow` 的业务交互控制器，改作同一个窗口内的 `AdvancedSurface`/`UserControl`；不得将原顶层 Window 直接当作嵌入面板。先阻断第二入口，再逐步消除代码里的独立 Window 依赖。WinUI 主题与密度设置跨两模式一致。

## 5. 预览、证据和多模态

- 第一批 result hits 先显示身份与已有证据；随后可异步丰富 snippet、图片 thumbnail、PDF 页面、视频场景、音频转写及全文局部导航。
- 图片预览从低成本、低分辨率开始；Quick Look 不解码视频或音频全媒体；媒体通过时间戳定位外部播放器或在后续资源等级下打开系统预览。
- 所有 decoded bitmaps 有缓存上限、LRU 和可回收时机；Quick decoded-thumbnail cache `≤32 MB`、Advanced 同类 cache `≤64 MB` 是**缓存容量上界，绝非应当预分配或长期占用的额度**。**D04 总进程常态内存预算优先于缓存上界**；按实时余量动态缩小缓存，离开高级视图及时释放。
- 错误与证据来源必须如实呈现；后端没有可用 OCR、VLM、ASR 时 GUI 不宣称已经完成识别。
- 路径、预览内容、标签、摘要、模型输出均视作不可信内容，必须限定长度和编码，不执行其中命令。

## 6. 文件动作与 Windows Shell

- **Open**：调用系统关联程序；**Reveal & Select**：Explorer 选中条目；**Open Terminal Here**：在结构化工作目录启动用户选定终端。
- 原生右键菜单遵循 Windows Shell Context Menu；菜单与操作属于 Windows platform adapter。用户选中的真实路径和当前 generation 作为动作主体，禁止拿过时的选择执行动作。
- Rename/Copy/Move/Recycle 使用 `IFileOperation`，Shortcut 使用原生 ShellLink。**必须真正执行 `PerformOperations()`，检查 HRESULT、aborted、结果及后续索引对账**；不能在仅成功入队或构建操作时显示“已完成”。危险/不可逆操作要明确预览、确认与取消。
- 不接受来自文件名、路径、标签、模型输出或历史记录的 shell 命令拼接，进程 executable、args、workingDirectory 分离。
- 不在 GUI 侧重写文件系统事务、绕过 ACL/权限验证或直接修改后端业务存储。

## 7. Windows 实现、线程与 IPC

**技术冻结**：`apps/ps-gui-native`，`OmniRepere` namespace，C++20 C++/WinRT / WinUI 3 / Windows App SDK；平台 Shell adapter 使用 Win32/COM；`.NET`、Qt、WebView、egui、GDI/GDIPlus 自绘路线废弃。

- WinUI Dispatcher/UI 线程只处理输入、绑定、列表局部变更及轻量布局；所有 IPC、磁盘访问、预览 I/O、文件操作、索引控制在有界 worker 中完成。任何窗口析构等待必须经取消与超时路径验证，避免 UI 卡死。
- `SearchSessionController` 统一管理 query、filters、sorting、view、generation、request ID、取消任务、结果快照。Quick/Advanced 只消费同一模型，不分别维护搜索生命周期。
- named-pipe 协议的 frame type、postcard discriminator、CRC/版本约束（以当前 daemon 源码为准）、消息体长度、集合数量、字符串长度必须两侧协商/测试。收到畸形数据直接拒绝并报告错误，不放大分配或阻塞 GUI。
- 异步 Win32 `OVERLAPPED`：超时后 `CancelIoEx` 并等待 I/O 终止确认，才能释放 event 与 `OVERLAPPED` 存储；必须覆盖取消与竞争完成路径。
- 信号量/条件变量的 wait 谓词必须与随后读取的队列一一对应；取 `front()` 前断言/验证非空。控制类有副作用请求不得被 last-write-wins 丢弃。
- GUI 不依赖固定 60fps 渲染；隐藏后所有 Launcher 动画、轮询、bitmap decode 停止；托盘事件驱动；daemon 的实际索引/查询任务不受 GUI 隐藏影响。
- **单实例与热键**：Win32 `RegisterHotKey`/`WM_HOTKEY`；热键冲突可被发现，可回退旧热键并提示；托盘负责显示、打开设置、索引控制和明确退出。

## 7.1 Windows 正式发行、调试配置与最低系统（D02 / D03）

- **Release/MSIX**：必须生成具有稳定 Package Identity 的、可安装的签名 MSIX（或适配交付渠道的 msixbundle），由正式包启动 OmniRepere GUI；证书、Publisher、版本号及升级路径一致。托盘、全局热键、进程激活、Shell COM、用户数据位置和后端 IPC 在**包身份环境**内单独验证。
- **Debug/unpackaged**：允许保留当前 `.vcxproj` 的 `WindowsPackageType=None` / `WindowsAppSDKSelfContained=true` 进行快速开发与测试；不得将该模式的启动成功计作 MSIX 发布验证。避免在同一构建目录混淆不同身份的部署产物。
- 当前仓库虽已有 `Package.appxmanifest`（其 `MinVersion` 为 `10.0.19041.0`），但还没有经 Windows 实机证实的 MSIX 发行闭环。可以新增专用 Windows Application Packaging Project 或官方支持的 WinUI 3 MSIX 工程配置；**保留已有 unpackaged 开发路径，发行产物以实际 `*.msix` 为准**。
- **最低系统兼容**：工程 `WindowsTargetPlatformMinVersion`、MSIX 清单 TargetDeviceFamily `MinVersion` 与安装测试矩阵一致为 `10.0.19041.0`。高于 19041 的 API 必须运行时检测并提供功能降级。覆盖 Windows 10 build 19041 的装包/启动/搜索/热键/托盘/文件操作/卸载与 Windows 11 对照组；多架构不超出实际已支持的构建目标（当前 x64）。
- Windows 10 19041 的兼容测试须在隔离环境进行；旧 OS 结束维护不改变 D03。微软官方平台文档：[MSIX 支持](https://learn.microsoft.com/en-us/windows/msix/supported-platforms)、[WinUI 3](https://learn.microsoft.com/en-us/windows/apps/winui)、[Windows App SDK OS 支持](https://learn.microsoft.com/en-us/windows/apps/windows-app-sdk/support)。

## 8. 设置、Onboarding、可访问性与国际化

- Settings：General、Search、Index Locations、Indexing & Performance、Shortcuts、Terminal、Appearance、Privacy、Advanced/Diagnostics。扫描与排除路径可选择/删除/启停并显示权限、离线与重建状态。
- 设置写入必须具备顺序确定性、结果回读和失败反馈。独立操作不能无提示覆盖；危险的 Reset/Clear/Rebuild 需要确认、进度与撤销/无法撤销告知。
- Onboarding 仅在首次运行或无有效根目录时出现，提供文档、桌面、下载、图片、视频等扫描位置选择，首批内容可用后才逐步扩展。
- 中文 IME（含候选词）、CJK 光标行为、Windows UI Automation（可读名称/角色/实时通知）、键盘导航、缩放字体、高对比、深浅色、Reduced Motion、多显示器与不同 DPI 都是发布验收范围。
- 国际化基础：Unicode query、路径和证据，CJK 分词交由后端；UI 文案本地化与右至左文本按平台能力验证。多国语言检索策略遵循后端模型与索引契约。

## 9. 操作键位和鼠标语义

| 场景 | 默认行为 |
|---|---|
| Global Hotkey | 显示/隐藏 Launcher，焦点进入 SearchBox；可在设置中修改 |
| 输入框文字变更 | last-input-wins，立即检索；IME 合成中不执行非文本动作 |
| `↑ / ↓` | 活动结果导航；输入框位置与选区优先尊重编辑行为 |
| `Enter` | 打开当前选择的结果 |
| `Space` | 光标在结果列表时 Quick Look；输入框内永远输入空格 |
| `Esc` | 临时面板 → 手动展开行 → Launcher 隐藏；高级模式先退出附属界面 |
| `Tab` / `Shift+Tab` | **切换类型过滤**（不是控件焦点轮询）：一次按键前进一个类别，固定顺序 `全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部`，`Shift+Tab` 以完全相反的顺序退一步，两个方向都循环。整窗只在根元素认领该键一次，故焦点在输入框、类别条或结果列表都只前进/后退一步；屏幕上没有可切换类别时不吞键，保留原生焦点语义 |
| 右键 / 长驻 Hover | 原生上下文菜单或按配置展开 Exact Duplicate；不误触近似版本 |
| 高级快捷键 | 沿用现有键位设定（详细为代码与 UX 回归项），必须提供用户可查帮助与冲突检测 |

## 10. 时间预算、资源预算与验收 Gate

| 项目 | 目标 | Gate |
|---|---:|---|
| 热键到 Launcher 可见 | p50 `≤35ms` | p95 `≤80ms` |
| 按键到 UI 文字重绘 | 常态 `≤16ms` | p95 `≤33ms` |
| query 到首批可用结果 | p50 `≤30ms` | p95 `≤60ms`，p99 `≤100ms` |
| 首批结果到首条 evidence | `≤80ms` 目标 | 不阻塞第一批 |
| 选中到轻量 Preview | `≤100ms` 目标 | 高成本预览异步 |
| Launcher 隐藏 CPU/IO | CPU 接近零、持续 IO 零 | 事件驱动，不驻留定时 repaint |
| GUI `Private Bytes`（GUI 进程，不含 daemon） | 常态目标 `≤40 MB` | 常态发布上限 `≤80 MB`；超过上限 Gate 3 不通过，待新决策 |
| 图片缓存容量上界 | Quick `≤32 MB` / Advanced `≤64 MB` | 按全局内存余量动态收缩、LRU/离开即回收 |

**Gate 0 构建**：MSVC x64 Release/Debug 编译、XAML 编译、IDL 生成、链接、部署与启动；NuGet 版本锁定。

**Gate 1 功能**：hotkey、tray、空输入、中文 IME、快速打字、重复/版本、Tab、旧结果丢弃、流式稳定、排序冻结、来源离线、daemon 崩溃/重启、Scanner 路径编辑、原生动作、可访问性。

**Gate 2 稳定**：恶意/损坏 IPC 帧 fuzz、OVERLAPPED timeout/cancel、条件变量空队列、窗口频繁创建/关闭、操作队列压力、WinUI 无效句柄、资源释放、断电/异常退出重启。

**Gate 3 性能与发布**：Windows 10 build **19041**（兼容基线）与 Windows 11 实机/虚拟机，x64 发行目标、低端 CPU，p50/p95/p99、空闲 CPU/IO、Working Set、Private Bytes、DPI/远程桌面；分别记录 unpackaged 调试与 **MSIX Release 正式安装** 的结果，**只有 MSIX Release 满足要求才能签发发行产物**。不包含尚未实现的 ARM64 发布承诺。

**D04 测量契约**：`Private Bytes` 指 OmniRepere GUI 进程私有提交内存（含 WinUI 与运行时、GUI 自有 bitmap cache，独立后端进程另计）；并附报 Working Set。保留 v1.3 所写的 MB 单位，验收比较按 1 MB = 1,000,000 bytes，并同时报告 Private Bytes 原始字节数，不得利用 MB/MiB 口径混用调整门槛。常态分别取隐藏托盘驻留、Quick 显示且稳定、Advanced 稳定三种状态，注明首启/预热、样本数、时长、预览缓存占用以及 Windows 版本；峰值、临时工作集、内存映射另报，不得拿 Task Manager 的混合口径替代。`≤40 MB` 是优化目标，`≤80 MB` 是**常态发行硬门禁**；如实测不满足，提供归因/优化/复测，确需变更时提交证据等待用户新决策，不自动放宽。

所有性能值必须给出硬件、OS、构建类型、窗口冷/热状态、索引规模、实际端到端计时点。未经测量不可宣称达标。

## 11. 已实现功能保护与迁移次序

| 优先级 | 需要保留的源码能力 | 迁移方式 |
|---|---|---|
| P0 保留 | `insights/Workspace.*`, `Actions.*`, `History.*`, `Appearance.*`, `TypeFilter.h`, `SearchClient.*`, `ShellCapabilities.*` | 先修 P0 行为，再抽取服务，保持 API 语义/测试 |
| P0 修复 | `platform/ShellCapabilities.cpp` 的文件事务、`FullSearchWindow.cpp` 的队列唤醒、`ipc/SearchClient.cpp` 的 OVERLAPPED | 用回归测试先固定正确行为 |
| P1 保留 | `MainWindow.xaml` 的 SearchBox/Tab/结果模板/Quick Look，`SettingsWindow` 全套设置 | 最小 UI/状态修改，持续回归 |
| P1 迁移 | `FullSearchWindow` 现有 7k 行中 session/facets/inspector/views/action 逻辑 | 提取 `AdvancedSurface`，去掉 `Window` 生命周期依赖 |
| P1 修复 | `SettingsWindow` 的单槽 `PendingAction`、IPC 数量边界、取消时序 | 同种设置可覆盖，不同副作用操作必须排队/拒绝并提示 |
| P2 验收 | 手工 `Connect`/`InitializeComponent` 对 XAML 生成路径的依赖、虚拟化/IME/DPI | 增加编译与 UI Automation 回归，不盲目整体重写 |

不要新增独立渲染引擎、第二套搜索控制器、GUI 内本地索引、常驻 GPU 预算或每帧驱动的 UI 管线。

## 12. 设计可追溯索引（保证 v1.3 没有静默丢失能力）

| v1.3 章节 | v1.4 唯一归属 |
|---|---|
| 0–4、31–38、47–49、87–90 | 本文 0–1、3、8、10，保留低资源与 Fluent 体验基线 |
| 5–10、14、21–24、39、50–54、74–77、84–86 | 本文 2–4、9：**单搜索入口**，旧独立 Full Search 形态删除 |
| 11–13、17–20、40–41、59–63 | 本文 3–5：结果证据、重复/版本、上下文导航、分层预览、国际化 |
| 15–16、25–30、42–46、55–58、64–73、78–83 | 本文 4、6–10：filters、组织、设置、动作、安全、资源、状态机 |
| `ADR-GUI-001` 所有有效条款 | 本文 0、2、6–8、10–11：Windows 原生栈与框架资源边界 |

本文保留 v1.3 的功能范围及强约束，正式冻结 **Advanced 单窗口嵌入、MSIX 发行、Windows 10 19041 最低兼容与 40/80 MB 内存门禁**。原 90 章节和旧 ADR 均不再作为并行规范引用；其余内容变更须逐条记录。

## 13. 签发记录、版本管理与实施状态

- **v1.4-rc1（历史候选）**：基于 v1.3 与 ADR-GUI-001 合并有效条款，识别第二搜索窗口与唯一入口矛盾，列明需决策的 D01–D04。
- **v1.4（2026-10-15 正式签发）**：依据用户明确回复关闭 D01–D04：D01 单窗口内嵌高级模式；D02 MSIX 正式发行、unpackaged 开发调试；D03 兼容 Windows 10 build 19041 及以后；D04 常态 40 MB 目标、80 MB 上限，实测后方可提议调整。
- **签发的含义**：产品规范已批准。**不表示代码已完成修复、MSIX 已构建、Windows 10 已通过实测或内存已达标**。审计报告中 P0/P1 和 Gate 仍须逐项关闭。
- **仓库归档执行**：主仓库只保留 `documents/audit/documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md` 这一份 GUI 权威文件。旧文档和候选 rc1 移入 `legacy/` 或删除；报告在 `documents/audit/reports/`、开发指南在 `documents/audit/guides/`，均声明从属关系，不得各自定义规范。
- **今后变更**：记录变更编号、影响面、版本和用户批准状态；任何未签发的新草案不得替代本 v1.4。

### 13.1 签发后变更记录（v1.4 之内的实现级修订）

| 编号 | 日期 | 影响面 | 内容与依据 | 批准 |
|---|---|---|---|---|
| CR-01 | 2026-10-17 | §3 默认视觉 | 胶囊几何改为效果图实测值 `738×49 dp`、半径 = 高度 / 2、无投影；原 `54–58 dp / 720–760 dp / 外圆角 16 dp` 与唯一外观权威冲突，作废。 | 用户指定效果图为唯一外观权威 |
| CR-02 | 2026-10-17 | §9 键盘 | `Tab`/`Shift+Tab` 在输入框内切换类型过滤，不做控件焦点轮询；原"原生焦点循环"表述作废（与用户明确裁决一致）。 | 用户裁决 |
| CR-03 | 2026-10-17 | §3 形态 | 明确两种窗口形态由查询决定，空查询不得保留 90 dp 结果 chrome；修复隐藏态窗口长成空卡片、类型过滤行闪烁。 | 对齐 §3"有效输入前不显示结果空壳" |
| CR-04 | 2026-10-17 | §3 通知 | 空查询状态下的错误/提示经托盘通知呈现，文本保留到下一次卡片形态，失败信息不得被吞。 | 对齐 AGENTS 错误处理规则 |
| CR-05 | 2026-10-17 | 静置轮廓实现 | 胶囊圆角用 `SetWindowRgn` 裁剪 HWND 实现；`DwmExtendFrameIntoClientArea(-1)` 与透明 XAML 背景实测不能产生圆角透明，已否决。 | 实测（截图像素核验） |
| CR-06 | 2026-10-17 | 生命周期 | 所有 UI 续作统一经 `MainWindow::PostToUi` 的 weak-ref 解析（P2-02）；单实例事件句柄在进程退出路径**故意不关闭**，避免等待线程被复用句柄唤醒（附边界：常量 1 个句柄）。 | 审计 P2-02 |
| CR-07 | 2026-10-17 | D01 落地形态 | Advanced Surface 是 `FullSearchWindow` 作为 `UserControl` 嵌入唯一搜索 HWND，由 `AppWindow().ResizeClient` 扩缩宿主；不存在第二个搜索窗口。 | 对齐 D01（P1-05） |
| CR-08 | 2026-10-17 | §3 取消 | 清空输入框显式排队取消在途查询（P1-04），不以 generation guard 代替真正取消。 | 审计 P1-04 |
| CR-09 | 2026-10-17 | §3 静置轮廓实现 | 实现结论已由 CR-10 取代，仅实测事实保留：窗口表面没有每像素 alpha，`DwmEnableBlurBehindWindow`、`DwmExtendFrameIntoClientArea(-1)`、透明根背景三项实测均不产生透明；官方 Apply rounded corners in desktop apps 把窗口区域与分层窗口排除在系统圆角之外；`DWMWA_WINDOW_CORNER_PREFERENCE` 在本机（Windows 10 19045）返回 `E_INVALIDARG`。据此改用的 `10 dp` 亚克力托板（窗口 `758×69 dp`）把矩形四角重新暴露给桌面，违反唯一外观权威，作废。 | 用户要求对齐官方 GUI 指导；实测（截图像素核验） |
| CR-10 | 2026-10-17 | §3 静置轮廓实现 | **取代 CR-09 的托板方案，恢复并修正 CR-05 的方向**：静置窗口 = 胶囊 `738×49 dp` + `1 dp` 同色系描边，客户区 `740×51 dp`；轮廓用窗口坐标下的 `CreateRoundRectRgn`/`SetWindowRgn`（椭圆直径 = 客户区高度）裁剪，卡片形态传 `NULL` 清除区域。尺寸统一按客户区计算，再经 `ClientSizeToWindowSize` 加回实测的 `3 px` 窗口边框；区域坐标经 `ClientRectInWindowCoords` 换算。无贴图、无 GDI 自绘，XAML 仍负责胶囊与文字的抗锯齿。已声明偏差：`1 px` 同色中间调描边为效果图所无（黑色桌面上呈发丝线，可调），弧段仍存留 1-bit 阶梯；`DWMWCP_ROUND` 只在启动时尽力调用、结果按平台差异忽略且未在 Windows 11 实测。 | 用户要求边缘对齐效果图；实测（窗口/客户区矩形与逐像素核验） |
| CR-11 | 2026-10-17 | §3 静置轮廓实现 | 边缘粗糙度整改，定位到两个真实缺陷：(1) 轮廓用 `CreateRoundRectRgn`，弧段不做圆心对齐，实测上下镜像不对称且半径残差约 `−1.5 px`；(2) `1 dp` 描边用固定 `#C4CBD5`，在深色桌面上呈不自然的硬边。改法：`CreateStadiumRegion` 逐扫描线用像素中心对理想圆做包含判定（`width ≤ height` 时退化为 `CreateEllipticRgn`），先按客户区原点构建再 `OffsetRgn` 到窗口坐标；`SampleBackdropColour` 仅在窗口隐藏态、`SetWindowPos` 之前一次性 `BitBlt(SRCCOPY|CAPTUREBLT)` 抓取窗口矩形外扩 `4 px`，上下各 6 个加两顶各 1 个共 14 个探针求均值，虚拟屏幕越界或接受探针不足 `4` 个即回退；描边 = `RestingPillColour` 按 `LauncherIdleRimBlendPercent = 36` 叠加采样桌面色。整改后实测（窗口 `746×57`、客户区 `740×51`、桌面 `#202020`）：上下镜像不对称 `0`；半径残差 `min −0.80 / mean −0.33 / max 0.00 px`；边缘渐变 `#202020 → #70757a → #93989c/#d1d5d9 → #f7fafe`，与效果图“壁纸 → `1 px` 混合 → 胶囊色”一致，且胶囊侧的抗锯齿弧重新可见。**平台事实（官方文档核实）**：WinUI 3 桌面顶层窗口没有每像素 alpha（microsoft-ui-xaml #1247，#7276 作为重复关闭），官方 *Apply rounded corners in desktop apps* 把“每像素 alpha 分层”与“窗口区域”明确列入“即使调用 opt-in API 也永不圆角”一类，官方唯一手段 `DWMWCP_ROUND` 只能按系统选定半径圆整矩形窗口，做不出 stadium；因此 Windows 10 上的 stadium 轮廓只能由窗口区域实现，**本项目不使用任何贴图，也不做 GDI 自绘**。已知残留：弧段切线附近 `2–3 px` 平坦描边（常数径向带的 1-bit 裁剪无法逐像素改变覆盖率）；Windows 11 上若换取完美边缘可改用官方 `DWMWCP_ROUND` + 系统 backdrop + DWM 投影，但轮廓退化为圆角矩形，与唯一外观权威冲突，暂不采用。 | 用户要求边缘同时对齐效果图与官方手册；实测（截图像素核验） |
| CR-12 | 2026-10-17 | §3 静置轮廓实现 | **取代 CR-10 / CR-11 的“`1 dp` 采样描边”方案**：`SampleBackdropColour` / `RestingRimColor` / `ApplyRestingRim` 与窗口唤起前的一次性桌面截图全部删除（那是在胶囊外面贴一条自算颜色，效果图本来没有这条描边），改用 `omni::platform::PillHalo`：一个被 Launcher 拥有的 click-through 分层窗口（`WS_EX_LAYERED|TRANSPARENT|TOOLWINDOW|NOACTIVATE|TOPMOST`、`WS_POPUP`、无框样式因而不带 DWM 投影），以 top-down 32bpp DIB + `UpdateLayeredWindow(ULW_ALPHA)` 提交由胶囊 SDF 解析出的预乘覆盖率环；根网格与 SearchBox 改为同一支平涂 `RestingPillColour`，客户区严格等于胶囊，窗口区域按 `ClipInsetPixels` 内收以隐藏 1-bit 切口。**实现期间由逐像素测量定位到一个真实缺陷**：32bpp BI_RGB DIB 在内存中是 BGRA，`PremultipliedPixel` 先前按 `(a<<24)|(B<<16)|(G<<8)|R` 组装，光晕带实测 `#FEFAF7` 而胶囊为 `#F7FAFE`（红蓝恰好互换），已修正并加回归断言。生命周期按 AGENTS §4 逐行审计后另修正 surface 销毁顺序（先 `SelectObject` 还原，再 `DeleteDC` / `DeleteObject`）；实测 GDI 对象在 `10` 次尺寸重建后保持 `48` 不变，故该项属规范符合性修正而非已证实的在线泄漏。验证：`--logic-probe --case pill` `183/183`、`--case all` `2155/2155`；shell probe `pure/terminal/open/reveal/menu/fileops` 全通过（`menu-track` 按既定禁令不运行）；Release 构建 `0 warning / 0 error`；静置截图与逐行边缘核验见 `_tmp/visual/halo3-*`、`_tmp/visual/halo2-cap-verify.txt`。已声明偏差：`100 %` DPI 下直线段是真实的硬边（像素对齐所致）；Windows 11 可改用官方 `DWMWCP_ROUND` + 系统 backdrop，但轮廓退化为圆角矩形，与唯一外观权威冲突，暂不采用。 | 用户质疑边缘是否按官方手册实现、是否用贴图；官方文档核实 + 实测（截图像素核验 / 探针） |

| CR-13 | 2026-10-17 | §9 键盘 | `Tab` 循环顺序整改，定位为**修饰键状态来源错误**而不是顺序表错误：类别名表与双向回绕一直正确（`insights/TypeFilter.h`），XAML 里六个按钮的次序也正是 `全部/文档/图片/视频/音频/其他`。真实缺陷是方向判定读了每线程消息队列态：`GetKeyStateForCurrentThread` 的结果 bit0 是 toggle（Locked）位、bit1 才是按下位，先前 `!= None` 把 toggle 当按下——本机空闲实测 `GetKeyState(VK_SHIFT)=0x0001`、`GetAsyncKeyState(VK_SHIFT)=0x0000`（中文输入法把 Shift 绑到中/英切换，Shift 因而带 toggle 态）。即使只取 bit1，未激活的 Launcher 线程态仍实测把 Shift 报成按下，UIA 复现的循环仍是 `全部 → 其他 → 音频 → 视频 → 图片 → 文档`。改法：Shift/Ctrl/Alt 一律改读硬件态 `GetAsyncKeyState` 的 `0x8000` 位（`insights/KeyState.h` 提供可测掩码），并把 Launcher 内五处 `Tab` 处理收拢到根元素 `PreviewKeyDown` 唯一入口，消除同一次按键被两条路由各步进一次的隐患。**整改后实测**（UIA 读 `ToggleState`，并向 `InputSiteWindowClass` 单目标投递 `WM_KEYDOWN/WM_KEYUP`；不使用任何物理或合成键盘鼠标）：`全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部 → 文档`，一次按键恰好一步。`--logic-probe --case all` `2925/2925`（新增 7 条：正反完整循环顺序 + 掩码 5 条边界），Release 构建 `0 warning / 0 error`。已声明偏差与残留：`Shift+Tab` 反向与 Ctrl 组合键在本机不能在不注入物理输入的前提下实测，模型侧由探针断言；硬件态意味着极快松开 Shift 的竞态会退化为正向一步。 | 用户指出 Tab 循环顺序反了；实测（UIA 循环核验 + 键态位测量） |

| CR-14 | 2026-10-17 | §3 形态切换与高度生长 | 下拉“不流畅、反复展开收起”整改，定位为**流式批次每次改变行数都同步 resize HWND**：`UpdateResultGeometry` 原先把批次算出的行数直接送到 `AdjustWindowBounds`，而 WinUI 3 桌面窗口的 `SetWindowPos` 是同步调用、会重排整棹 XAML 树。三字符查询实测 `14` 次高度变化、`6` 次方向反转（`53→521→586→369→585→586→175→251→175→341→435→556→584→586`），窗口肉眼可见地泵动，这就是“不流畅”的实体。**改法**：新增纯函数 `insights/LauncherGeometry.h::DecideLauncherHeight(policy{idle,max,slack}, requested, committed, finalBatch)`，规则次序为钳位 → `≤ idle` 立即折叠为胶囊（形态变化，不延迟）→ 尚无卡片则立即开卡 → `≥ committed` 立即生长（卡片绝不能遮住自己已有的行）→ `committed − requested ≤ slack`（`slack = ResultRowHeightDp = 32 dp`：一行以内是状态行出现或批次算术抖动，不是尺寸变化）不动 → 批次未 final 不动（更大批次可能马上到达）→ 否则 `Defer`，等 `GeometrySettleDelayMs = 300 ms` 输入静止后再折叠，于是一段输入内高度单调。唯一状态是“窗口已经承诺过的高度”，直接取 `targetHeightDp`（`AdjustWindowBounds` 是唯一写入者）；另存一份 `sessionFloorDp` 会与屏幕矩形失步（`SetOnboardingVisible(false)` 与新 generation 的 `AdjustWindowBounds` 绕过策略），导致第一批结果被延迟 300 ms 且裁剪看不见，已在逐行审计中删除。配套三处：`AdjustWindowBounds` 在缓动进行中且目标更高时**只改目标不重启时钟**（重启等于可见的再加速）；`ApplyWindowHeight` 在像素矩形（含位置）未变时直接早退（无变化的 `SetWindowPos` 仍会重排树并重新呈现）；card 形态的窗口区域是 `NULL`，属形态属性而非矩形属性，故按 `regionExpandedApplied` 每形态只提交一次。缓动步长 `RevealTickMs` 由 `8 ms` 改为 `16 ms`：8 ms 快于合成器呈现节奏，多出的每一步都是白费的同步 resize。**整改后实测**（UIA `ValuePattern.SetValue` 逐字符 + `GetWindowRect` 采样；不使用任何物理或合成输入）：`STEPS=6 REVERSALS=0 WIDTHFLIPS=1`，序列 `55→177→426→539→582→588` 严格单调；细采样（`-Every 3`）`STEPS=5 REVERSALS=0` 且可见中间缓动帧。验证：`--logic-probe --case geometry` `25/25`（全部规则 + `slack±1` + 钳位 + 3 种 policy 修复）、`--case all` `2950/2950`；Release 构建 `0 warning / 0 error`。已声明偏差：重复项 hover 引起的收起会延迟 `300 ms`；慢于 `300 ms` 的输入节奏会在每次停顿处出现一次安静折叠（那是 §3「形态由查询决定」本身要求的折叠，不再抖动）。 | 用户指出下拉不流畅且反复展开收起、要求对标 Everything；实测（窗口矩形采样 + 探针） |

| CR-15 | 2026-10-17 | §3 静置轮廓实现（多显示器缩放） | 「快速查询栏边缘粗糙」的第二半实体，定位为**隐藏窗口测不到自己所在的缩放**：本机三屏实测 `2560×1440@96`（主）/ `1440×2560@120`（竖）/ `2560×1440@144`，而 `ShowLauncher` 在窗口仍**隐藏**时读 `GetDpiForWindow` 并用同一个 `SetWindowPos` 一次完成移动＋定尺寸＋显示，官方 High DPI 文档明确 `WM_DPICHANGED` 只发给可见窗口，于是隐藏窗口永远不知道自己到了哪块屏，读到的是上次隐藏处的 `96`。实测落到竖屏时客户区是 `738×48` 物理像素而 `GetDpiForWindow=120`：XAML 按 125% 重排文字，窗口矩形/窗口区域裁剪/halo 三者按 96 计算，两条互相矛盾的曲率正是肉眼的「粗糙边缘」。**改法**：新增 `platform/MonitorDpi.h/.cpp`（`FallbackDpi/MinimumDpi=96`、`MaximumDpi=480`（Windows 缩放上限 500 %）、`ClampDpi`、`ChooseMonitorDpi`、`QueryMonitorDpi`（`shcore` 的 `MDT_EFFECTIVE_DPI`）、`DpiForPlacement`；查询失败报 0 与越界值一并钳位，杜绝 0 高度窗口与 halo 曲面的无界分配），`ShowLauncher` 改用 `MonitorFromPoint(光标)` 的目标屏 dpi 定尺寸，并在 `ShowWindow`＋`SetForegroundWindow` 之后无条件再调一次 `ApplyWindowHeight(initialContentDp)`，按 Windows 真正上报的 dpi 从 dp 重建矩形——两侧 dpi 一致时同像素矩形早退，主屏零额外开销；`WM_DPICHANGED` 不再直接采用建议矩形作为最终尺寸，而是先应用它保住位置、再对启动器两种形态用 `targetHeightDp` 从 dp 重建（建议矩形只搬运旧物理像素，对隐藏期定过尺寸的窗口等于把另一块屏的尺寸搬过来）。逐行审计另发现真实缺陷：`WM_DPICHANGED` 无条件重建会把高级搜索页（同一 HWND，`fullSearchWindow != nullptr`）缩回启动器尺寸，已加守卫让该页保留建议矩形、只重做裁剪。**整改后实测**（探针先 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)` 再枚举；把**可见**启动器依次移到竖屏与 150 % 屏——移动可见窗口跨屏正是 `WM_DPICHANGED` 的触发条件；不使用任何物理或合成输入）：客户区 `738×49 → 923×61 → 1107×74 → 回主屏 738×49`，与 `MulDiv(dp,dpi,96)` 逐值相符且往返无漂移，窗口矩形相应 `744×55 → 929×67 → 1113×80`。顺带纠正一条工具侧错误结论：此前 Windows PowerShell 5.1 自报「三屏全是 96 dpi」并截取到非主屏全黑，都是 DPI-unaware 桌面虚拟化的假象。验证：`--logic-probe --case dpi` `18/18`（`0/95/96/97/120/480/481/UINT_MAX` + 选择优先级 + null handle + `MulDiv` 比值）、`--case all` `2968/2968`；Release 构建 `0 warning / 0 error`。已声明偏差：不允许移动物理光标，故未能以「光标停在竖屏按 `Alt+2`」的自然路径复现唤起，改以上述跨屏移动复现同一条 `WM_DPICHANGED` 路径；`ExitAdvancedSearch` 仍走 `AppWindow().ResizeClient` + `GetDpiForWindow`，未统一到 `ApplyWindowHeight`，其退出时的中心/顶边规则与 DPI 语义待统一。 | 用户指出快速查询栏边缘粗糙并质疑是否用贴图；实测（PMv2 三屏枚举 + 跨屏移动 + `GetClientRect`/`GetDpiForWindow`） |

| CR-16 | 2026-10-17 | §9 键盘 | **复核，无代码变更**：再次报告「`Tab` 循环顺序不对，应为 全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部」，对 CR-13 的整改结论做三方核验，确认当前源码与当前构建的顺序正是此序。证据：(1) `--logic-probe --case all` `2968/2968`，其中 `typefilter.forward_cycle_matches_the_mock_order` 直接断言完整正向循环字符串 `全部文档图片视频音频其他`、`backward_cycle_is_the_reverse_order` 断言反向序列，顺序回退会先在这里失败；(2) 真机 UIA 探针在焦点位于搜索框时实测 `全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部 → 文档`，一次按键恰好一步、无跳档；(3) 空闲硬件键态实测 `GetAsyncKeyState(VK_SHIFT)=0x0000`（同期 `GetKeyState(VK_CONTROL)=0x0001`，正是 CR-13 把 toggle 位当成按下的那一类值），方向判定不会误读为反向。报告时看到旧顺序的原因：单实例 `AppInstance::FindOrRegisterForKey` 加运行中的 exe 无法被覆盖，探针只能在无实例存活时刷新 `OmniRepereQ.exe`，故当时屏幕上是 CR-13 修复之前启动的进程；本轮已重新构建、刷新副本并重启。附带发现（登记，不属本条整改）：六个过滤按钮 `IsTabStop="False"`，UIA `SetFocus` 实测返回 `Target element cannot receive focus.`，因此 `Tab` 的真实焦点面只有搜索框与结果列表两处，`OnFilterKeyDown` 中为「焦点留在被点标签」准备的分支实际不可达，与 P2-01 一并清理。 | 用户再次指出 Tab 循环顺序；实测（LogicProbe 循环断言 + UIA 循环核验 + 键态位测量） |

| CR-17 | 2026-10-17 | §7 平台能力 / §8 动作模型（P2-06 收口） | IFileOperation 的**真实落盘证据**补齐并实测通过：`--shell-probe --case fileops` 由 10 条扩到 **30 条断言，passed=30 failed=0**，临时根在 `_tmp/tests/gui-native/shellprobe/<run-id>/fileops-<pid>`（AGENTS 15：不落系统 TEMP，运行末 `remove_all` 并断言根目录已消失）。新增的都是会伤害磁盘的那一半：空批 `InvalidInput`；**边界** 64 条接受 / 65 条 `ResourceLimit`；Rename 名称含 `\`、名称为 `..`、一次改多个对象、Move 无目标目录一律 `InvalidInput` 且**盘上无残留**（`rename_traversal_wrote_nothing`）；改名一个已消失的对象 `NotFound native=-2147024894`（`0x80070002`）；回收一个已消失的对象 `NotFound native=2` 且**不得报成功**。三条此前只靠标志推断的语义改为量磁盘真值：`FOF_RENAMEONCOLLISION` 实测冲突复制**不覆盖**幸存文件（仍 10 字节）、源保留、目标目录条目 `+1`；`permanentDelete` 实测源真的消失；**批量事务性实测**：含一个缺失对象的批量返回 `NotFound` 且两个在盘对象**都没被删除**，代码里「DeleteItems 对整个数组是事务性的」这条注释由此从断言变成证据。顺带补 `KindName` 缺失的 `Cancelled` 分支。 | `_tmp/tests/gui-native/shellprobe/20261017-111919/case-fileops.txt`、`apps/ps-gui-native/tests/ShellProbe.cpp:453` |
| CR-18 | 2026-10-17 | §10 性能 Gate / §3 卡片几何 | **句柄增长疑点结案为测量伪影，不是泄漏**：全新进程基线 `892 handles / 86 MB private`，用**单个常驻 UIA 客户端**跑 8 轮 set-query/clear 后 `988 / 106 MB`，逐轮 `988,989,991,989,989,992,990,988` 平坦，GDI 对象恒定 `46`；此前记录的 `890 → 1242` 持续增长来自探针**每轮 spawn 一个新 powershell UIA 客户端**——每条 UIA 连接都会在目标进程里分配代理句柄。第一步 `+96` 是首查询预热（结果列表实体化、命名管道、STA/shell 初始化）后进入平台期，符合 AGENTS 1 的有界要求。两条如实记录的残留：Private Bytes `106 MB` **高于** §10 目标 `40 MB` / 上限 `80 MB`，未达标，门槛是否随 unpackaged WindowsAppSDK 现实调整属产品决策；每轮约 `+0.7 MB` 的缓慢爬升继续观察。**另发现 §3 的行几何数字与实现互不一致**，实测三张效果图：静置胶囊 `78 px`；`windows_11_风格项目文件搜索界面.png` 搜索框 `58 px`、行距 `53.4 px`、可见 `12` 行；`windows_11_风格路线图搜索界面.png` 搜索框 `52 px`、行距 `61–62 px`、可见 `4` 行。§3 的「行 `58–62 dp` / 最多 `7–8` 行」正是路线图 mock 的**像素**数字（该 mock 自身约 `1.06 px/dp`，其 52 px 搜索框被记成 `49 dp`，像素与 dp 混用）；实现的 `32 dp` 行 / `12` 行按静置胶囊导出的 `1.5918 px/dp` 折算 `53.4 px ≈ 33.5 dp`，与承载六个类别 Tab 的那张 mock 一致。两套 mock 不能同时成立，**本次不擅自改写 §3 数字**，等产品的卡片几何权威裁决。 | `_tmp/scripts/handle_cycle_probe.ps1`、`_tmp/scripts/mock_icon_pitch.py`、`documents/audit/documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md:62` |
| CR-19 | 2026-10-18 | §3 静置轮廓实现 | **作废 CR-10/CR-11/CR-12/CR-15 的附属分层光晕窗口**：该层在区域方案接管后已经断开接线，`platform/PillHalo.{h,cpp}` 对 `MainWindow.cpp` 是 0 引用（`IsPresented()` 只有声明没有定义），却仍是 §16「第三层半透明应用框」的本体。本轮整模块删除，静置与卡片轮廓统一由 `MainWindow.cpp` 的 `CreateRoundedRegion` 承担：按解析距离（像素中心判定，上下左右共用同一 `edge` 表达式）逐扫描线生成 stadium，pill 与 card 两段 `CombineRgn(RGN_OR)`，向内收缩 `inset = (dpi ≥ 192 ? 2 : 1) px`，尺寸过小时直接 `SetWindowRgn(NULL)` 保完整客户区。仍**不使用贴图、不做 GDI 自绘、不用 `CreateRoundRectRgn`、不用矩形窗口的 DWM 圆角**。 | 用户裁决：快速栏边缘按官方手段实现，不得贴图；第三层框不得存在 |
| CR-20 | 2026-10-18 | §11 保护清单 / 展现层死代码 | 展现层 P1 遗留清零并收紧探针基线：`QuickLookOverlay`/`OnboardingPanel`/`TimeScopeButton`/`FullSearchWindow` 的 production 本体此前已删，本轮清掉最后的残留 —— `platform/PillHalo` 整模块、`LauncherLayout` 的 `SurfaceFor`/`SilhouettePieces`（窗口区域另算，无人调用）、`TypeFilter` 的 `IsTypeFilterShortcut`/`TypeFilterIndexFromShortcut`（`Ctrl+1..6` 作废）与 `TypeFilterVisible`（其「按查询门控 Tab」正是「过滤时有时无」的成因，已被有意否决）、`Insights` 的 `QuickLookPosition`/`QuickLookStatusLine`（§6.1 右栏无此行）。`apps/ps-gui-native/_tmp/`（手工 AppLifecycle projection，被 `**/_tmp/` 忽略却是构建输入）整体删除，移走后强制重编 `App.cpp` 仍 0 warning。探针用例 34→33，`all` floor 由松散的 3283 收紧为实测 **3135**，`typefilter` 133→107、`launcherlayout` 126→112、`quicklook_overlay` 36→26、`pill` 移除。回归：构建 0 warning、`LogicProbe` 33/33 `failing=0`、`pres_uat` 41/0、`pres_settings_uat` 11/0、`pres_dup` 21 CHECK/`FAILS 0`。 | 用户指示：清理确认用不到的死代码与旧构件，并对齐文档 |

