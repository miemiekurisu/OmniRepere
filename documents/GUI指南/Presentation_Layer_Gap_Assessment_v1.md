# OmniRepere 展现层逐项差距评估 v1

**评估对象**：`apps/ps-gui-native`（C++/WinRT + WinUI 3, Windows App SDK 2.3.9）
**权威依据**：`documents/GUI指南/OmniRepere_GUI_Interaction_Guide_v1.4.2.md`
**外观基准**：`documents/GUI指南/screenshots/01..08*.png`（1448x1086）
**判定规则**：指南 §16 最后判定规则 —— 任何效果图与本指南矛盾，以本指南为准。
**结论**：展现层需要重新实施。几何宿主（§2.4）与数据流（§13）已达标准，可直接保留；
视觉表层（§3.3/§5/§6）、预览开关（§4.3）与键盘契约（§11）未达标准，本轮重做。

---

## 0. 平台前提（决定所有视觉手段的可用性）

| 事实 | 测量方式 | 对展现层的约束 |
|---|---|---|
| 开发机为 Windows 10 22H2 (19045)，无 Mica / 无 SystemBackdrop | API 探测 | 背景必须实色，指南 §3.3 本就禁止依赖 Mica/Acrylic |
| WinUI 3 在本机**无法**做到逐像素透明：alpha=0 的根仍整块不透明合成；DWM blur region、`DwmExtendFrameIntoClientArea(-1)` 均不改变 | 逐条实测并记录 flag 矩阵 | 圆角轮廓只能靠 1-bit `SetWindowRgn` 裁切 |
| 既然轮廓靠 region 裁切，**任何绘制在窗口内的投影都会被裁掉** | 同上 | `ThemeShadow` 在本宿主是死代码，必须移除（§3.3 的"低成本阴影"降级为 1px 描边） |

> 结论：外观必须完全靠"实色表面 + 1px 微弱描边 + 精确几何"达成，与指南 §3.3 的字面要求一致。
> 旧代码里"DWM 玻璃使未覆盖像素透出桌面"的注释是错误结论，本轮一并删除。

---

## 1. §1 冻结约束

| 需求 | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 前端 C++/WinRT + WinUI 3，前后端分离 | 是；旧 Rust/GDI 前端已入 `legacy/ps-gui`、`legacy/ps-gui-native` | OK | `legacy/` | 无 |
| 应用侧不自建 GPU context（§16） | WinUI 3 运行时必然持有合成栈 | 冲突（用户决策） | 指南 §1.2 建议 WinUI 1.x；用户明确选定 WinUI 3 | 记录为已接受偏差，不改动 |
| 不持业务 authority | GUI 只走 IPC | OK | `apps/ps-gui-native/ipc/` | 无 |

---

## 2. §2 生命周期与窗口几何

| 需求 | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 2.4.3 WindowHost 为唯一 resize 写者 | `ApplyWindowHeight` 是唯一 `SetWindowPos` 调用点 | OK | `MainWindow.cpp:3611` | 无 |
| 2.4 高度变化平滑/可打断/受 final-batch 门控 | `DecideLauncherHeight` 纯函数 + 增长立即、收拢延迟 300 ms | OK | `insights/LauncherGeometry.h` | 无 |
| 3.1 搜索框锚点全程不动 | 锚点在放置时一次性写入 `anchorCentreX/anchorTop`，之后只读 | OK（本轮修正） | `MainWindow.cpp:3636` | 无 |
| 轮廓单一描述同时驱动裁切与绘制 | `SilhouettePieces` 一处描述，region 与 paint 共用 | OK（本轮新增） | `insights/LauncherLayout.h:150` | 无 |
| 预览切换只改宽度，搜索框高度/圆角/锚点不变（T06） | 宽度常量已具备，但**没有任何代码写 `surfaceWidthDp`** —— 永远是 740 | 缺失 | `MainWindow.cpp:859` 唯一出现处 | 本轮接 `previewEnabled` |
| §16 预览开关变化后搜索栏不得跳动 | 中心锚定增长已实现，但与 mock 03（左缘固定 183→183）不一致 | 部分 | mock 03 左缘 x=183 与 mock 02 x=184 | 改为左缘锚定，§3.1"可偏向右侧扩展"允许 |

---

## 3. §3 尺寸、层级与描边

| 需求（§3.2 为唯一数值权威） | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 搜索框高 54–58 dp | 56 dp | OK | `LauncherLayout.h:31` | 无 |
| 紧凑宽 720–760 dp | 740 dp | OK | `LauncherLayout.h:35` | 无 |
| 预览开启整体宽 1050–1180 dp | 1120 dp | OK（未生效） | `LauncherLayout.h:37` | 接线 |
| 结果行高 58–62 dp | 60 dp | OK | `LauncherLayout.h:52` | 无 |
| 可见 7–8 行 | 7 | OK | `LauncherLayout.h:56` | 无 |
| Tab 行高 30–40 dp | 36 dp；但 XAML `ResultHeader Height` 仍为 38、Tab `Height=34` | 不一致 | `MainWindow.xaml:250`、`:263-268` | 统一到 36 |
| 列表/预览 55–65% / 35–45% | `PreviewColumnDp` = 40%，下限 320 dp | OK（未生效） | `LauncherLayout.h:72` | 接线 |
| 无额外外层大框（§3.2/§3.3） | 曾存在 root plate + `PillHalo` 第二窗口，已删；XAML 注释仍谎称实测 | 错误（代码已修，注释未修） | `MainWindow.xaml:137-147` | 改注释 |
| 1px 微弱描边 | 药丸 `BorderThickness=0`、`BorderBrush=Transparent` | 缺失 | `MainWindow.xaml:96-97` | 加 1px 描边 |
| 两表面自然对齐、缝隙最小 | slit 6 dp | OK | `LauncherLayout.h:41` | 无 |
| `ThemeShadow` 阴影 | 仍在给两张卡加 `Translation(z=12)` | 错误（死代码） | `MainWindow.cpp:2755-2769`、`:116` | 删除 |

**效果图与指南的数值冲突（按 §16 以指南为准，已记录不追）**

| 测量 | 值 | 指南 |
|---|---|---|
| 药丸 | 1094x63 px | 56 dp 高 |
| 行间距 | 96 px | 60 dp |
| 卡片圆角 | ≈16 px | 12 dp ✔ 一致 |
| 列表:预览 | 606:477 px = 56:44 ✔ | 60:40 ✔ |
| mock 01 药丸 1090 px 宽 vs mock 02 药丸 913 px 宽 | 同一种控件两种宽度 | §3.2"各搜索状态保持一致" |

> 效果图不是等比稿。比例与结构可信（分栏比、分隔线起点、圆角、无外框），绝对像素不可信。

---

## 4. §4 类型 Tab 与「预览」复选框

| 需求 | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 固定六项 `全部→文档→图片→视频→音频→其他→全部` | 顺序与循环正确 | OK | `StepTypeFilterIndex` | 无 |
| IME 优先，未被消费的 Tab 才切类别 | `IsImeComposing` 门控 | OK | `MainWindow.cpp:1601` | 无 |
| 复选框在 Tab 行最右，不占第七个循环位 | 位置正确，`IsTabStop=False` | OK | `MainWindow.xaml:270-279` | 无 |
| **复选框必须真正切换右栏与宽度** | XAML 绑 `OnPreviewToggleChanged`，C++ 里**该方法不存在** | 缺失（接线断裂） | `MainWindow.xaml:278` 对 `rg OnPreviewToggleChanged apps/ps-gui-native` 只命中 XAML | 本轮实现 |
| §4.3 全局保存 `preview_enabled`，记忆用户选择 | 无字段、无持久化 | 缺失 | `rg previewEnabled` 无命中 | 本轮实现 |
| 切预览不重算检索、不清输入、不重排 | 依赖上一条，未实现 | 缺失 | — | 本轮实现 |
| Tab 下划线 + 低对比选中态 | 下划线用系统 Accent 主题资源 | 部分 | `MainWindow.xaml:80` | 换设计令牌 |
| 无结果期间不绘制 Tab 行 | 正确 | OK | `SetLauncherChrome` | 无 |

---

## 5. §5 纯列表结果

| 需求 | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 两行：文件名 + 目录 | 是 | OK | `MainWindow.xaml:348-411` | 无 |
| 禁止行内预览卡 / Gallery | 无 | OK | — | 无 |
| `×N` + `›`，箭头点击区 ≥28–32 dp | 箭头 `24x22` | **违规** | `MainWindow.xaml:387-389` | 改 32x32 |
| 图标可用 OS/缓存 icon | 自绘纯色圆角字形 chip | 与效果图不符 | `insights/KindGlyph.cpp`；效果图 02 为 Word/PDF/PPT/XLSX/图片/视频 真实系统图标 | 加 shell 图标 + 字形兜底 |
| 选中态轻蓝低对比圆角背景 | `#22438BEE`（13% 透明蓝），效果图实为 `#DEEEFE` 实色 | 偏差 | `MainWindow.xaml:307-310` | 换实色令牌 |
| hover 立即高亮（§5.2） | `ListViewItemBackgroundPointerOver = Transparent` —— **hover 无反馈** | 缺失 | `MainWindow.xaml:311` | 补 hover 底色 |
| 指针接管 2–3 dp 规则 | 已实现 | OK | `OnResultPointerMoved` | 无 |
| `PageUp/PageDown` 翻页且不把焦点给右栏（§5.3/§11） | 未处理 | 缺失 | `rg PageUp` 无命中 | 本轮实现 |
| 行内边距 | 效果图行底板内缩 ≈8px/侧；代码 12dp 容器边距 + 16dp 内容边距 | 偏差 | `MainWindow.xaml:322`、`:346` | 8 + 8 |

---

## 6. §6 右侧预览（唯一预览容器）

| 需求 | 现状 | 判定 | 证据 | 动作 |
|---|---|---|---|---|
| 只有勾选预览才绘制右栏 | `UpdateDetailsPanel` 无条件 `Visibility=Visible` | **违规** | `MainWindow.cpp:2792` | 门控 `previewEnabled` |
| 右栏是**同一个窗口**的第二列 | 现在 `DetailsPanel` 是 `ResultsHost` 的第 2 列，在卡片之外 | 结构错误 | `MainWindow.xaml:234`、`:459` | 移入卡片内，Tab 行之下 |
| Tab 行横跨整宽，分隔线从 Tab 行下缘开始 | 现结构分隔线只能贯穿卡片全高，且 Tab 行被限制在列表列 | 结构错误 | 实测 mock 03：y=205 无分隔线、y=262 有分隔线 x≈789 | 结构重排 |
| 右栏从上到下：图标+文件名 / 类型·大小 / 预览框 / [打开][在文件管理器中显示] / 文件信息 | 顺序一致，尺寸偏小（预览框 118 dp、按钮 34 dp、chip 30 dp） | 部分 | `MainWindow.xaml:469-575` | 按 mock 03 放大 |
| §6.2 轻元数据即时、重预览 90–120 ms、hover 300 ms | 已有去抖与 generation 绑定 | OK | `insights/Preview*` | 无 |
| §6.1 **禁止** 第三个预览浮窗 / 独立 Quick Look | `QuickLookOverlay` 存在且 `Space` 触发 | **违规** | `MainWindow.xaml:644-735`、`MainWindow.cpp:1629` | 本轮移除触发面；浮层本体列 P1 |

---

## 7-9. §7 重复项 / §8 右键菜单 / §9 托盘热键

| 需求 | 现状 | 判定 |
|---|---|---|
| hover 1000 ms 自动展开 + pinned 展开 + 取消计时 | 已实现 | OK |
| 展开后子项是**真实列行**（同一 ListView，可键盘到达、可读屏、带缩进栏与树线） | 原为父行内的装饰性绘制，无容器、无 UIA 节点 | **本轮重做** |
| 四项链菜单 + 系统 Shell 菜单分离 | 已实现（`IShellFolder→IContextMenu`） | OK |
| `Shift+F10`/菜单键在 Active Result 弹出 | 已实现（`MainWindow.cpp:1853`、`:2024`） | OK |
| 托盘 + 全局热键注册 | 已实现，`Alt+2` 可用 | OK |

---

## 10. §10 Settings

| 需求 | 现状 | 判定 | 动作 |
|---|---|---|---|
| 扫描位置显示真实目录名 | 渲染出 `OmniRepere.RootSettingItem`（未投影 DataTemplate） | **错误** | 用户已提出，本轮不扩大范围 |
| 浏览按钮回填绝对路径并生效 | 未回填、未下发 | **错误** | 同上 |
| 预览默认值 / hover 延时 / 重复延时 | 部分 | 部分 | 预览默认值随本轮接入 |

---

## 11. §11 键盘契约

| 组合 | 指南 | 现状 | 判定 | 动作 |
|---|---|---|---|---|
| `↑/↓` | 切活动结果 | ✔ | OK | — |
| `PageUp/PageDown` | 列表翻页 | 无 | 缺失 | 实现 |
| `Tab/Shift+Tab` | 六类循环，IME 优先 | ✔ 顺序正确 | OK | — |
| `Enter` | 打开活动结果 | ✔ 与双击同一 `open_target` | OK | — |
| `→/←` | 重复组展开/折叠 | ✔ | OK | — |
| `Shift+F10`/Menu | 活动结果上下文菜单 | 无 | 缺失 | 实现 |
| `Alt+P` | 切换右栏预览 | 无 | 缺失 | 实现 |
| `Ctrl+L` | 聚焦并全选 | ✔ | OK | — |
| `Ctrl+Enter` | **同一界面紧凑↔扩展** | `RevealSelectedResult()` | **错误**（§11 明令禁止双义） | 改为 compact↔expanded；Reveal 归四项菜单 |
| `Esc` | 逐层消退 | ✔ | OK | — |
| `Ctrl+1..6` | **规范中不存在** | 数字直选类型 | 多余（用户明确反对） | 删除（3 处：`cpp:1527/1658/1697`） |
| `Ctrl+T` | 规范中不存在 | `CycleTimeScope` | 多余 | 删除（3 处） |
| `Ctrl+F` | 规范中不存在；且 `ShowAdvancedSearch` 制造第二搜索面 | 违规 | 删除（3 处） |

---

## 12. §16 禁用可见模式

| 禁用项 | 现状 | 判定 | 动作 |
|---|---|---|---|
| 两套窗口/两套搜索框 | 触发面与本体均已删除，全工程 `FullSearchWindow`/`ShowAdvancedSearch` 0 引用 | OK（2026-10-18 清理收口） | — |
| 空查询只有搜索框 | ✔ | OK | — |
| Gallery/卡片/行内 preview | ✔ 无 | OK | — |
| 独立 Quick Look | 浮层本体已删除；保留的 `BuildQuickLook` 只作为**右栏**的内容构造器，不创建任何浮层 | OK（2026-10-18 清理收口） | — |
| 主界面排序控件 | ✔ 无 | OK | — |
| 无结果大面板 | `NoMatchPanel` = 标题 + 提示 + **三个按钮** | 违规（T10 要"简短无结果"） | 收敛为一行 52 dp 文本 |
| 空查询 Recent/推荐 | ✔ 无 | OK | — |
| 第三层半透明应用框 | root plate 与 halo 本体（`platform/PillHalo`）均已删除，静置轮廓只剩解析式窗口区域 + XAML | OK（2026-10-18 清理收口） | — |

---

## 13. 本轮重做范围与 P1 遗留

**本轮做**：设计令牌与配色、字体层级、行/列几何、卡片结构重排（Tab 行横跨 + 预览入卡内）、
1px 描边、hover/选中实色、预览开关全链路（含持久化与左缘锚定宽度）、键盘契约（补 4 个、删 3 个）、
禁用面触发移除（Space / Ctrl+T / Ctrl+F / 数字 / 无结果三按钮 / ThemeShadow）、系统文件类型图标。
后续补充：§7 重复组改为真实子行 + 树线缩进栏，以及行级 UIA 命名（见 §15）。

**P1 遗留：已清零（2026-10-18 清理批次）**。
`QuickLookOverlay`、`OnboardingPanel`、`TimeScopeButton`/`CycleTimeScope`、`FullSearchWindow`/`ShowAdvancedSearch` 在本批次之前就已从 production 中移除；本批次把最后的残留（探针里指向已删实现的用例、`platform/PillHalo` 整模块、`LauncherLayout` 的 `SurfaceFor`/`SilhouettePieces`、`TypeFilter` 的数字直选与 `TypeFilterVisible`、`Insights` 的 `QuickLookPosition`/`QuickLookStatusLine`）一并删除。全工程重新扫描：上述符号 **0 引用**。见 §16。

---

## 14. 工程治理发现

| 发现 | 影响 | 处置 |
|---|---|---|
| 增量构建会跳过 XAML 编译：`MainWindow.xaml` 引用了不存在的 `OnPreviewToggleChanged`，而 MSBuild 判定 XAML 未变更，直接复用陈旧 `.g.hpp`，于是报"绿" | 交接时所谓 GREEN 是**假绿** | 验证一律先 touch XAML / 强制全量；已在 `_tmp/audit` 记录 |
| 生成代码在 `ps-gui-native/x64/Release/MainWindow.xaml.g.hpp`（双层目录），`Generated Files\MainWindow.g.*` 是空壳 | 排障定位困难 | 记入本文件备查 |
| 曾以物理键鼠注入验证 GUI | 违反操作边界 | 全程仅用 `PostMessage`/UIA |

---

## 15. 实施后状态（r13 · 2026-10-18）

判定证据为三套实机探针 + 逻辑探针，全部跑真实 daemon 与真实 UIA，日志见
`_tmp/pres_uat_r13.log`、`_tmp/pres_settings_r13.log`、`_tmp/logicprobe_r13.log`、
`_tmp/dup_r13_raw.log`。逐行审计：`_tmp/audit/presentation/2026-10-18T1852-duplicate-child-rows-and-row-naming.md`。

| 原判定 | 现状 | 实测证据 |
|---|---|---|
| §5 `PageUp/PageDown` 缺失 | 已实现，焦点不外泄 | `PageDown_pages_list` 0→7、`PageUp_pages_back` 7→0 |
| §5 hover 无反馈 | `LauncherRowHoverBrush` 三主题实色 | `MainWindow.xaml:37/63/86`、`:449` |
| §5 系统文件类型图标 | shell 图标 + 字形兜底 | `ShellIconVisibility`、`MainWindow.xaml:516` |
| §6 预览门控与卡内第二列 | 已实现，宽度锚定左缘 | `T06_*` 740↔1120 dp、`T06_box_anchored` 910→910 |
| §7 重复组是真实子行 | 已实现 | `pres_dup` 21/0：child_rows 5、child_indent 4/4、Down 单独可达 4 个子文件 |
| §7 行几何一致 | 行距 60 dp 全行一致 | `PITCH 60,60,60,60,60,60`、`HEIGHT 60×6,58` |
| §10 扫描位置显示真实目录名 | 已实现 | `S03`、`S04` offenders 空 |
| §10 浏览回填绝对路径并下发 daemon | 已实现 | `S05`–`S07`（daemon 回读路径与 label 一致） |
| §11 `Shift+F10`/Menu 缺失 | 已实现 | `MainWindow.cpp:1853`、`:2024` |
| §11 `Alt+P` 缺失 | 已实现 | `MainWindow.cpp:1832` |
| §11 `Ctrl+Enter` 双义 | 改为 compact↔expanded | `T18_expanded_grows` 532→1072、`Esc_folds_to_compact` |
| §11 `Ctrl+1..6`/`Ctrl+T`/`Ctrl+F` 多余 | 触发面已删 | `T04_tab_cycle` 仅 Tab 六类循环 |
| §12 无结果三按钮 | 收敛为一行 | `T10_nomatch_single_line` 164px、`strayButtons=0` |

### 15.1 §7 重复组：真实子行的实现口径

- 展开 = 向同一个 `Items()` 插入真实 `ResultItem` 行（父行下 4 子行 + 溢出尾行），不存在第二表面或嵌套列表。
- 缩进来自常量 `kDuplicateTreeGutterDp = 44`，树线长度由 `TreeStemBottomDp(rowHeightDp, nextIsCopy)` 决定，
  末端（或下一行非子行）停在小横线处，不越出行盒。
- 溢出尾行是真实行，文案 `另有 N 个位置`，键盘可达。
- 行数上限仍受 `copyGroups ≤ 2` 约束：开第三组时关最旧的一组。

### 15.2 行级 UIA 命名

- `ResultItem.AutomationName` 为派生只读成员（`ResultItem.idl:14`），拼接 `标题 · 位置 [ · N 个位置]`；
  三个来源 setter 各自 `Raise`，因此名称不可能与行内容不一致。
- 命名时机：`LayoutUpdated` 单趟 `SyncRowNames`，按 `container.Content()` 配对，集合变更时仅置脏位。
- 反模式（不要再试）：`ItemContainerStyle` 的 Setter 上挂 `{Binding AutomationName}` 会给**所有**行写入空串，
  并压掉 UIA 从行内文本自动派生名称的兜底。DataTemplate 内的 `{Binding}` 不受影响。
- 实测：7 行逐行核对 0 处不一致；折叠/展开/选中三态下名称均与可见文本一致。

---

## 16. 死代码与旧构件清理（r14 · 2026-10-18）

删除前先做全工程扫描（`apps/ps-gui-native` 下排除 `x64/`、`obj/`、`Generated Files/`、`_tmp/`），
只删 production 与探针**都**不再产生行为价值的符号；每一个候选都先确认「谁调用它」再删。

| 删除项 | 判据 | 规模 |
|---|---|---|
| `platform/PillHalo.h` + `platform/PillHalo.cpp` 整模块 | `MainWindow.cpp` 对它 0 引用；它是 §16 禁用的第三层光晕本体，区域方案接管后从未接回。`IsPresented()` 甚至只有声明没有定义 | 24.3 KB |
| `insights/LauncherLayout.h` 的 `SurfaceGeometry`/`SurfaceFor`/`RoundedPiece`/`SilhouettePieces` | 只被探针引用；窗口的实际圆角区域由 `CreateRoundedRegion` 逐扫描线直接从 `kPillHeightDp`/`kSlitDp`/`kPillRadiusDp`/`kCardRadiusDp` 算出，这两个函数是同一算术的第二份描述，从来没人调用 | 55 行 |
| `insights/TypeFilter.h` 的 `IsTypeFilterShortcut`/`TypeFilterIndexFromShortcut` | 已作废的 `Ctrl+1..6` 数字直选遗留；现行键盘契约只有 Tab/Shift+Tab 切换 | 16 行 |
| `insights/TypeFilter.h` 的 `TypeFilterVisible` | 它按「查询是否为空」门控 Tab 行，正是用户报告的「过滤时有时无」的成因；`MainWindow.cpp` 已明确改为 Tab 行恒属结果表面，故该谓词是**被有意否决**而不是遗漏接线 | 11 行 |
| `insights/Insights.{h,cpp}` 的 `QuickLookPosition`/`QuickLookStatusLine` | 服务于被 §6.1 禁止的独立 Quick Look 浮层；§6.1 右栏结构里没有「第 N / M 项」这一行 | 37 行 |
| 探针中指向已删实现的用例与分发 | `RunPillEdge`（149 行）及其 `pill` 用例、`layout.surface_*`/`layout.silhouette_*`、`typefilter` 数字直选与可见性用例、`quicklook_overlay` 的 position/status 用例 | 240 项断言 |

**判为活代码、明确保留**（曾被怀疑为死代码，核实后不删）：`QuickLook` 族（`BuildQuickLook`
填 §6.1 右栏 `previewContent`，`PanelAction::QuickLook` = 「快速预览」菜单项）、`insights/Hotkey.h`
全部成员、`ipc/WireFormat.h` 的头内 helper、`TypeFilterName`/`TypeFilterExtensions`/
`NormalizeTypeFilterIndex`（内部调用链）、`KindWantsPreviewImage`/`LocalFileUri`（右栏取图与 URI）。

**工程卫生**：`apps/ps-gui-native/_tmp/` 里的 `Microsoft.Windows.AppLifecycle` projection 头是
WinAppSDK 包尚未就位时的手工兜底，`$(ProjectDir)` 与 vcxproj 均无引用；移走后强制重编 `App.cpp`
仍 0 warning 0 error，故该目录整体删除。它此前被根 `.gitignore` 的 `**/_tmp/` 忽略却是构建输入，
属于「新克隆无法构建」的隐患，现已消除。

**探针基线**（`_tmp/scripts/LogicProbe.ps1`，删用例后同步收紧为实测精确值）：

| 用例 | 旧 floor | 新 floor（= 实测） |
|---|---|---|
| `all` | 3283（实测 3375，松 92） | **3135**（实测 3135） |
| `typefilter` | 133 | **107**（−26） |
| `launcherlayout` | 126（实测 133） | **112**（−21） |
| `quicklook_overlay` | 36 | **26**（−10） |
| `pill` | 183 | 用例移除，用例总数 34 → 33 |

**回归证据**（删除后全部重跑，日志在 `_tmp/joint/**`）：Release 构建 0 warning；
`LogicProbe` 33/33 用例 `failing=0`；`pres_uat` `pass=41 fail=0`；
`pres_settings_uat -SkipPicker` `pass=11 fail=0`；`pres_dup` 21 项 CHECK `FAILS 0`
（行距 `75,75,75,75,75,75` @125 % = 60 dp、行高 `75×6,73`、child_rows 5、名称 0 处不一致、
搜索框 `-85/-1182 → -85/-1182` 不动、窗口 365↔665 px）。

### 16.1 清理事故：误删 harness 编译输入（r15 · 2026-10-18）

r14 的一次性清理脚本 `_tmp/scripts/purge_scripts.ps1` 用扩展名黑名单（含 `.cs`、`.json`）删除，
连带删掉了验收 harness 的**编译输入与数据输入**，而这些文件不在任何快照里：`probe_native.cs`、
`pres_win.cs`、`probe_capture.cs`、`query_cases.json`。受影响 harness 共 14 个（`pres_uat`、
`pres_dup`、`pres_settings_uat`、`settings_uat`、`uia_dump`、`uia_tree_probe`、`tab_probe`、
`type_probe`、`pres_diag_*`、`pres_settings_dump`、`GuiQueryProbe`）。`pres_uat` 首跑以
`Could not find file probe_native.cs` 暴露此问题——**不是产品缺陷，是清理缺陷**。

三个源码文件按调用点契约重建，并逐个用 `Add-Type -LiteralPath` 实测通过：

| 重建文件 | 恢复的契约 |
|---|---|
| `_tmp/scripts/probe_native.cs` | `OmniProbe.Native` 的 13 个成员：`WindowsFor`/`ChildWindowsFor`（EnumWindows + pid 匹配，含隐藏窗）、`ClassNameOf`、`IsShown`、`PostHotkey`（`WM_HOTKEY`，`HotkeyId = 1`，见 `apps/ps-gui-native/MainWindow.cpp:63`）、`PostKeyMessage`（`WM_KEYDOWN`/`WM_KEYUP`，第三参数为 extended 位）、`PressKey`、前台窗口与 pid helper、`AllowAnyForeground`、`ForceForeground` |
| `_tmp/scripts/pres_win.cs` | `PwWin`/`SuiWin` 的 `PostMessageW` P/Invoke 声明 |
| `_tmp/scripts/probe_capture.cs` | `OmniProbe.Capture.Ink`：`PrintWindow`(PW_RENDERFULLCONTENT) + `GetDIBits` 32bpp，统计与左上角不同的采样点；面积上限 4 000 000 px，超出按 stride 采样；GDI 对象在 `finally` 释放 |

`PressKey` 只把消息投递给 `GetForegroundWindow()`，**不做物理键鼠注入**，与全局约束一致。

`query_cases.json` **有意不伪造**：其断言依赖用例自声明的期望值，凭空构造等于制造假绿。
该覆盖面已由 `pres_uat` 的 `T02_rows`/`T02_searchbox_static`/`T10_nomatch_*` 承担，
`GuiQueryProbe` 因此保持不可运行，并在此明示而非静默留着坏引用。

根因修复：`purge_scripts.ps1` 重写为两道闸——①只删一次性产物**白名单**扩展名
（`.log`、`.tmp`、`.cache`、`.out`、`.err`、`.pyc`、`.pf`、`.b64`、`.profraw`、`.profdata`、
`.original`、`.current`、`.txt`、`.png`、`.patch`、`.diff` 及非白名单 `.py`）；
②删除前先解析全部 harness 里的 `PSScriptRoot` 引用，命中即拒删。
实测 `files_removed=11 freed_mb=0.01 protected_inputs=2`，`scripts_left=156 size_mb=0.44`。
复盘中又发现第 2 道闸本身有漏网形态：`hotkey_paint_probe.ps1` 用
`(Join-Path $PSScriptRoot "probe_capture.cs")` 双引号形式加载源文件，正则看不见。故补第 3 道兜底：
任何 `.ps1` 里以裸文件名出现的 `.cs`/`.py`/`.json` 一律视为输入，与路径拼接写法无关。
加固后复跑 `files_removed=0 protected_inputs=8`（幂等，且保护面从 2 升到 8）。

新增**输入通道回归探针** `_tmp/scripts/postkey_direct_probe.ps1`（长期保留）：
`PostKeyMessage` 连投 `0x4D`/`0x50`/`0x34` 后搜索框须为 `mp4` 且 `rows=11`，再投 `0x08` 退格须回到
`mp`。它把 harness 的键盘输入通道是否存活从 UI 断言中独立出来，下次再被误删会立刻暴露而不是
表现为疑似产品回归。

**重建后等价性验证**（同一个 exe 全部实跑）：`LogicProbe` 33/33 `failing=0`、
`pres_uat` `pass=41 fail=0`（`T02_rows rows=17`）、`pres_settings_uat -SkipPicker` `pass=11 fail=0`、
`pres_dup` 21 项 CHECK `FAILS 0`。后端无罪：`ps.exe search mp4` 命中 17 条，`index-status` 为
`object_docs=708 content_docs=17 pending=0`。首跑 `rows=0` 是那次 UIA 树整体不可读的瞬时状态。

逐行审计记录见 `_tmp/audit/presentation/2026-10-18-dead-code-and-artifact-cleanup.md`。
结构性风险留档：验收 harness 位于 gitignored 的 `_tmp/scripts`，本质上是**未受版本控制的构建输入**，
正解是按 AGENTS.md §41 提升到 `tools/`（见 §17 待裁决项）。

**临时文件**：`_tmp` 由 50 171 MB / 111 151 文件降到 45 560 MB / 63 260 文件（r15 复测 45 541 MB / 63 144 文件，见 §17.1），
回收 4 611 MB / 47 891 文件（陈旧 IntDir 备份 1 885 MB、测试运行目录 2 400 MB、符号下载 180 MB、
一次性 mock/e2e/uat/stage/baseline 与 1 421 个一次性脚本产物）。保留 `_tmp/target`（45 425 MB，
运行中的 daemon 与 `ps.exe` 在其中）、`_tmp/gui-smoke`（daemon 的 config/data/业务库/语料）、
`_tmp/audit`。`_tmp/smoke/audit_20261011` 被进程句柄占用，未强行解除。

## 17. 进度总览与待裁决项（r15 · 2026-10-18）

### 17.1 本轮之后已闭环

| 范畴 | 状态 | 证据 |
|---|---|---|
| 展现层 CR-13…CR-20 | 已实施并全绿 | `LogicProbe` 33/33 `failing=0`、`pres_uat` `pass=41 fail=0`、`pres_settings_uat -SkipPicker` `pass=11 fail=0`、`pres_dup` 21 项 CHECK `FAILS 0` |
| Release 构建 | 0 warning 0 error（唯一输出行是 exe 路径） | `_tmp/scripts/build.ps1` |
| 死代码 | PillHalo 整模块、SurfaceGeometry 族、数字直选谓词、`TypeFilterVisible`、Quick Look 浮层几何共 4 处符号 + 240 项断言删除 | §16 |
| 旧构件归档 | `apps/ps-gui`(42 文件) 与 Rust 版 `apps/ps-gui-native`(6 文件) 已 rename 进 `legacy/`，只读存档，`legacy/README.md` 声明禁止在其上继续开发 | `git status --porcelain` 共 86 条，其中 staged `R` 49、`D` 13 |
| 跟踪卫生 | 7 个 `log/*.log` 退出跟踪；`.gitignore` 增补 `/.vs/`、`/log/`、`*.log`、`*.user`、`*.suo`、`*.aps`、`*.VC.db`、`*.VC.opendb` | `git diff -- .gitignore` |
| 临时文件 | `_tmp` 50 171 MB / 111 151 文件 → 45 541 MB / 63 144 文件；清理脚本改为白名单 + 引用保护双闸 | §16、§16.1 |
| 文档完整性 | `documents/GUI指南/SHA256SUMS.txt` 12 条全部复算通过；此前 `README.md` 因新增活文档条目而未重算哈希，已修正并在 README 声明活文档不纳入冻结清单 | `documents/GUI指南/SHA256SUMS.txt:3` |
| 后端 | 本轮清理与文档动作未触碰 `crates/` 的检索/索引语义 | `git status` 中 `crates/` 改动均来自更早轮次 |

### 17.2 已知缺口（未修，非本轮范围）

- **展现层源码**：已关闭。commit `ec90973` 收进 76 个源/资源/工程文件（不含构建产物），目录自带 `.gitignore` 屏蔽 `**/x64/`、`**/obj/`、`Generated Files/`。详见 §18。
- **验收 harness 是未受版本控制的构建输入**：`_tmp/scripts` 现有 156 个文件（0.4 MB：148 `.ps1`、5 `.py`、3 `.cs`），其中
  `.ps1` + `.cs` 是 harness 的编译输入，却落在被忽略的 `_tmp` 下。正解是 AGENTS.md §41：
  长期有用即重构进 `tools/` 并补测试。
- **CR-18 遗留**：§3 行几何的 dp/px 口径仍混用未裁决；GUI Private Bytes ≈ 106 MB，高于 §10 的
  40 MB（稳态）/ 80 MB（峰值）Gate。
- **发行与实机**：MSIX packaged 发行未做；Win10 19041 未实机验收，目前只在 Win11 开发机上验证过
  自包含 unpackaged 路径。
- **跨平台**：macOS/Linux 原生前端未开始，而 AGENTS.md §22 要求三平台都交付 GUI。
- **探针 floor 偏松**：`duplicate` floor 169 vs 实测 248、`wire` floor 41 vs 实测 47，回归灵敏度不足。
- **DoD 覆盖缺口**：C++ 展现层不在 `cargo llvm-cov` 口径内（`LogicProbe` 是自建探针，非行覆盖率）；
  Rust workspace 的 100% 覆盖 Gate 与 §13 性能集成测试本轮未重跑。
- **可回收空间**：`_tmp/target` 45 425 MB（代价 = 整个 workspace 重编 + daemon 重启）、
  `apps/ps-gui-native/ps-gui-native/x64` 1 994 MB（MSBuild IntDir，VS 习惯位置，与 §15「一切可再生
  产物入 `_tmp`」相悖但已被 gitignore）。

### 17.3 下一步待裁决

| 选项 | 内容 | 代价 | 建议 |
|---|---|---|---|
| A | 提交当前工作树：`legacy/` 归档 rename、Rust 前端删除、76 个展现层源文件、文档 | 需一次人工过目的 `git add -A` 清单与 commit 授权 | **已执行**，7 段提交见 §18 |
| B | harness 提升 `_tmp/scripts/**.ps1`+`.cs` → `tools/gui-verify/` | 需修 `PSScriptRoot` 引用与一次全 harness 复跑 | 紧随 A，根治 §16.1 类事故 |
| C | 内存 Gate 专项：Private Bytes 106 MB → ≤ 80 MB | 需要 paint buffer/位图缓存生命周期排查 | 功能冻结后做 |
| D | MSIX packaged 打包 + Win10 19041 实机验收 | 需证书/安装环境与另一台机器 | 交付前必须 |
| E | Rust workspace 覆盖率与性能集成回归（AGENTS.md §5、§13） | 一次完整 `cargo llvm-cov` + 固定机性能跑 | 与 C 并行排期 |
| F | 回收 `_tmp/target` 与 IntDir 共约 47 GB | 全量重编 + daemon 重启 | 磁盘吃紧时再做 |

---

## 18. 提交序列（r16 · 2026-10-18）

用户批准「先整理提交代码」后，工作树按 7 段本地提交落盘；未 push、未新建分支。

| # | commit | 内容 |
|---|---|---|
| 1 | `4330a7d` | `refactor(frontend)!`：egui 与 GDI Rust 前端 rename 进 `legacy/`，两份旧 GUI 文档进 `legacy/docs/`，workspace 摘掉 egui/egui-winit/winit/softbuffer（`Cargo.lock` −2849 行），`.gitignore` 增补 VS 与日志条目 |
| 2 | `75bc4b7` | `chore(repo)`：7 个 `log/*.log` 退出跟踪（`git rm --cached`，本地文件保留） |
| 3 | `60a77a1` | `chore(license)`：`deny.toml` 删 2 条失效 advisory ignore 与 3 条 unmatched allow；`THIRD_PARTY.md` 重算成 428 crate / 18 个 license 组并新增 WinUI NuGet 章节 |
| 4 | `4000c66` | `feat(query-plane)`：ps-queryd 用 `should_serve_locally` 穷举路由，ps-ipc 协议 17→19，ps-engine 只读平面补 `StreamSearchFilteredOptions`/`GetSetting`，新增 wire golden 测试与 `.gitattributes` |
| 5 | `672bce9` | `fix(search)`：AND 要求全部 term、空白或标点 query 不匹配、连续短语优于一词多现；`reload_reader` 让 live mirror 推进 generation |
| 6 | `48462d3` | `test(model)`：模型加载基准改为逐 artifact 门禁，`_tmp` 被删时跳过而不是失败 |
| 7 | `ec90973` | `feat(gui-native)`：C++/WinRT + WinUI 3 展现层 76 文件 33 972 行入库 |

第 8 段是本文档与 `documents/audit/` 的归档提交。

### 18.1 提交过程中新发现的问题

- **wire golden 本来只在本机绿**：`crates/ps-ipc/tests/wire_golden.rs:56` 用整文件
  `assert_eq!(committed, generated)` 比较，而本仓库 `core.autocrlf=true` 且原先没有
  `.gitattributes`，新克隆会把 fixture 签成 CRLF，契约测试在 fresh clone 上必挂。
  commit 4 加了一条只作用于这两个 fixture 的 `-text` 规则；实测
  `git -c core.autocrlf=true checkout-index` 得到 6 734 字节、CR=0。全库
  `.gitattributes` 仍然缺，代价是一次全库 renormalization，留待裁决。
- **满载下 `tests::duplicate_relation_filter_hard_cut` 假失败**：541 个 lib 测试并发跑时
  duplicate 平面在 60 s 预算内没收敛（探针返回 `duplicates: 0`、`group_token: None`）；
  隔离跑 0.61 s 通过，整包复跑 22.85 s 全绿。这是 §9/§25 意义上的预算脆弱，
  不是本轮改动引入的语义回归，未修。
- **`Microsoft.WindowsAppSDK 2.5.1` 是专有 EULA**（包内 `license.txt`），与
  GPL-3.0-or-later 方向冲突，已作为 open legal item 写进 `THIRD_PARTY.md`：
  阻塞发布审查，不阻塞开发。

### 18.2 撤销方式

7 段提交只在本地 `master` 上，`git reset --soft HEAD~7` 即可回到提交前（改动留在暂存区）。

### 18.3 §17.2 之后仍然开着的口子

- 验收 harness 的 `.ps1`/`.cs` 驱动还在被忽略的 `_tmp/scripts` 下（选项 B 未做）。
- `MainWindow.cpp` 265 KB、`tests/LogicProbe.cpp` 465 KB，单文件规模是本树最大结构债。
- §17.2 其余项不变：内存 Gate、MSIX packaged、Win10 实机、macOS/Linux 原生前端、
  探针 floor 偏松、C++ 层不在 `cargo llvm-cov` 口径。

---

## 19. 预览接线与卡片高度策略（r17–r25 · 2026-10-19）

### 19.1 本轮闭环

| 项 | 症状 | 根因 | 修法 | 证据 |
|---|---|---|---|---|
| 图片预览从未显示 | 选中 `.png` 右栏只有文本，从不出现位图 | daemon 对多数图片返回 `kind=file`，预览判据 `IsImageKind(kind)` 永不成立；列表图标却按**扩展名**分类，两套判据打架 | `KindGlyph::HasImageExtension` 成为唯一扩展名表，`Classify`/类型行/预览三处共用；`KindWantsPreviewImage(kind, path)` 取并集 | `insights/KindGlyph.cpp:109`、`insights/Insights.cpp:66`、`:522`、`:562`、`MainWindow.cpp:3836` |
| 缓存位图取不到 | 判据修好后仍不显示 | 预览 API 返回 `D:/data/previews/<hash>.jpg` 正斜杠路径，`LocalFileUri` 只认反斜杠，静默退回文本 | `LocalFileUri` 接受正斜杠与 UNC，保留百分号编码 | `MainWindow.cpp:3878`、`tests/LogicProbe.cpp:1730` |
| 关闭预览不回缩 | 关掉预览后卡片一直停在 717 dp | 折叠量 25 dp 落在一行高的 `GeometryRefitSlackDp=60` 里，而 `DecideLauncherHeight` 在 `finalBatch` **之前**先判 slack | `RestoreFlag` + `releasingPreviewBody`：仅「用户撤回预览需求」这一类以 slack=0 重排，普通快照长度变化仍受 slack 抑制 | `MainWindow.cpp:827`、`:1038`、`:4490`、`:5435` |
| 预览打开时列表被拉伸 | 位图/文本被卡片高度反向挤压 | 卡片高度只按行数算（指南 §2.4.5 公式），未纳入右栏需求 | `bodyHeightDp = max(listHeightDp, previewBodyDp)`：卡片由右栏需求驱动，**左栏列表下方留白**，`ResultList.MaxHeight` 保持 `listHeightDp` | `MainWindow.cpp:UpdateResultGeometry`、`insights/LauncherLayout.h:186` |

### 19.2 预览驱动高度的实现口径（对指南 §2.4.5 公式的扩展）

```text
listBodyDp    = tab + listRows * rowHeight                      # 指南 §2.4.5 原式
previewBodyDp = panelChromeDp + clamp(previewBoxWanted, 120, 340)   # 预览关闭时为 0
bodyHeightDp  = max(listBodyDp, previewBodyDp)
windowHeight  = searchPill + gap + bodyHeightDp  ->  ClampHeightToWorkAreaDp
```

- `previewBodyDp` 是**需求**不是承诺：工作区高度拥有最终裁剪权（`PreviewSurfaceCeilingDp`/`ClampHeightToWorkAreaDp`）。
- 位图取 band 顶（`kPreviewBoxMaxDp=340`），文本按 `ScrollViewer.ExtentHeight` 精确请求，因此位图不会把预览框撑出屏幕，文本不会虚占高度。
- `PreviewPanelChromeDp` 只依赖右栏内容，不依赖卡片当前高度——这是消除多级台阶的前提。
- 实测：卡片 472→497→717 dp **两步到位**，`boxDp=338`、`imageDp=314`、左下留白 251 dp、子元素最低点 = 窗口底缘（无内容悬垂）；关闭预览约 200 ms 回到 472 dp。

### 19.3 待裁决：是否升格指南正文

指南 §6.1 只规定右栏**内容顺序**，§2.4.5 的高度公式**未包含右栏需求项**，也未规定「预览高于列表时左栏留白」。本节 19.2 是实现口径的**扩展**而非违背，但 `SHA256SUMS.txt` 有意冻结 v1.4.2 正文，因此未擅自改动指南。建议：下一版把 19.2 的公式、band 120–340 dp、撤回预览立即回缩、左栏允许留白四条写入 §6.1 并 bump 到 v1.4.3 + 重新计算校验和；待用户批准。

### 19.4 本轮实测数据

- `build.ps1`：warning C = 0，error = 0。
- `LogicProbe`：`cases=33 failing=0`，`all=3180`，`quicklook_overlay=46`（floor 已同步）。
- `pres_preview_uat.ps1`：12/12 PASS（P03/P04/P08 本轮首次真正生效并通过；P09–P11 打字 burst 无 pill 塌陷、行不清空、收尾保持高位）。
- `pres_uat.ps1`：41/41 PASS（Tab 循环顺序、预览增宽/还原、焦点进出右栏、无匹配单行、Esc 折叠/隐藏、扩展态）。
- `pres_dup.ps1`：FAILS 0（折叠/展开/溢出行/键盘遍历/还原，行距 75 px 稳定）。
- `perf_uia_type.ps1`（`after-preview-refit` vs `base2`）：`submitToRenderMs` p50 28.8 / p95 85.0 / max 148.5 ms（基线 13.2 / 92.4 / 102.0）；`renderMs` p50 0.8 / p95 23.3 / max 57.7 ms（基线 0.2 / 39.5 / 68.5）；后端 `submitToFinalMs` p50 13.2 / p95 26.5 ms。渲染尾部改善，唯一 148.5 ms 样本是 0→13 行增长与窗口重排同帧落地。
- 注：`pres_uat.ps1`/`pres_dup.ps1` 增加 `-Alias`，改用无 IFEO 页堆的 exe 副本，否则每次运行被页堆拖慢一个数量级且计时失真。

## 20. 打字延迟与绘制节奏（r30–r33 · 2026-10-19）

### 20.1 症状与根因

用户反馈「quick search 搜索很卡」。按 `_tmp/gui-latency/diag_*.log` 的 `search` 终止行分解（同词同窗口：`search` 前 6 键，每键都有命中，n=12）：

| 指标 | 改前 | 改后 | 含义 |
| --- | --- | --- | --- |
| `submitToFinalMs` p50 | 13.1 | 11.4 | 后端答案到达时刻（未动，证明劣化在 GUI 侧） |
| `submitToRenderMs` p50 | 46.1 | **16.2** | 答案到达到真正画上列表 |
| `frameToRenderMs` p50 | 39.1 | **11.2** | 首帧到达到渲染开始 |
| `renderMs` p50 / p95 | 1.7 / 10.0 | 1.5 / 12.0 | 渲染本体很便宜 |

两个根因，都不是后端：

1. **park 重开整个窗口**：`ScheduleRender()` 在合并时把定时器又设成 `RenderCoalesceMs`（33 ms），于是一帧最多等两个窗口。改为跑完已经打开的那个窗口，纯算术抽到 `insights/RenderPacing.h::RemainingPacingDelayMs`。
2. **终止帧被节奏窗口拖住**（主因）：合并器存在的意义是丢掉「会被下一帧取代」的那一帧。但一个 generation 的**终止帧没有下一帧**，让它等 33 ms 什么都没省下，只把唯一该画的那一帧推后。现在终止帧走 `PostRender(..., paintNow=true)`，到即画。

### 20.2 实现口径

- 窗口从上一次渲染**开始**计时；`RemainingPacingDelayMs(since, window)` 返回 0 表示立刻画，返回 `>0` 表示定时器一定落在窗口关闭之后（`+1` 是 `DispatcherQueueTimer` 的舍入保护，否则会被要求再等一次 = 第二个窗口）。
- 节奏只作用于**流式（provision）帧**：连打时它把同窗口内的多帧合成一次 pass，避免重量级 realize 叠加。
- **结束一个答案的帧**（`RenderResults(..., final=true)`，含 `daemon is unavailable` 错误帧）不受窗口约束。
- `pendingRenderNow` 与槽内动作是同一对状态：一起写、一起消费、一起回滚。
- 每 keystroke 的绘制次数不变（3 帧情形改前改后同为 2 次 pass），改善的只是落地时刻。

### 20.3 明确否决的方案

把 `keepListedRows` 的判据从 `!visibleOrder.empty()` 改成 `!hits.empty()`（让换代时的空白首帧不再清空列表）能把延迟再降一档，但**是错的**：`visibleOrder` 在换代时被重置，正因为如此它才保证保留下来的行属于当前 generation；改用 `hits` 会让「无结果的新查询」一直显示上一个查询的旧行。列表清空语义保持原样。

### 20.4 本轮实测数据

- `build.ps1`：warning C = 0，error = 0。
- `LogicProbe`：`cases=34 failing=0`，`all=3200`，新增 `renderpacing=20`（floor 已同步）。
- `pres_preview_uat.ps1 -BurstMs 40`：12/12 PASS（`pillDips=0`、`minRows=6`、收尾保持高位），节奏改动未引入高度抖动。
- `pres_uat.ps1`：41/41 PASS；`pres_dup.ps1`：FAILS 0。
- 逐行审计：`_tmp/audit/gui-render/20261019-041235-render-pacing.md`。
- 遗留：连打时 provision 帧最多被 park 一个窗口，会推迟「首屏可用结果」指标最多 34 ms（有意取舍）。


## 21. 悬停预览的视口级预取（r36–r38 · 2026-10-21）

### 21.1 归因：`ui.beat` 是上报下限，不是 UI 停顿

- `MainWindow.cpp` 的 `RecordUiBeat` 记的是**相邻两次心跳的间隔**，不是回调耗时；上报阈值 `UiBeatReportMs = 32` 使 p50 恒等于 ~36 ms，看起来像「UI 线程每帧卡 36 ms」，实际只是 floor。
- 按 detail 位拆分（bit0 前台、bit1 可见）：`detail=0`（后台不可见）n=14 max 90 ms；`detail=3`（前台可见）n=43 p50 36 ms、p95 94 ms、max 432 ms。
- 同类误读还有 `ui.pump / ui.timer / ui.run / win.msg`：它们是 `ScopedSlowPhase`，只在超过 `SlowCallbackUs = 2000` 时才落盘，统计的是「慢回调」而非全量；`list.layout` 的 38–65 ms 来自诊断专用的 `UpdateLayout()`，被 `LatencyLog::Enabled()` 门控，不在产品路径。
- 结论：预览慢不在 UI 线程，后续排查不必再进这一层。

### 21.2 链路本身已是 Listary 级，缺的只是覆盖面

| 环节 | 现状 | 证据 |
|---|---|---|
| GUI 内存缓存 | 以 path + 写戳为键的有界 LRU，字节上限按位图表面计算，命中即时重放 | `MainWindow.cpp` `CachedPreviewBitmap` / `RememberPreview` / `PreviewSurfaceBytes` / `ReuseCachedPreview` |
| 磁盘缓存 | 256 px、JPEG q75，worker 线程外生成 | `crates/ps-engine/src/preview.rs`；`_tmp/gui-smoke/data/previews` 实测 4095 条 |
| 请求车道 | active 行走前台道，邻域行走 speculative 道，队列有硬上限 | `RequestPreviewSlots` 的 `MaxPreviewNeighborhood` 上限 |
| 守护侧 | 查询到首帧 7.5 ms，`toFirstFrameMs` 不是瓶颈 | `documents/audit/reports/OmniRepere_E2E_Search_Perf_Audit_2026-10-20.md` |

真因是**覆盖面**：预取窗口只有 active 行 ±5，视口里其余行第一次被指到时要付一次完整的 daemon 往返，冷路径实测 max 302.7 ms。

### 21.3 实现口径（外观零改动）

- `MaxPreviewNeighborhood` 11 → 24，新增 `MaxPreviewViewportRows = 24`；邻域偏移上限仍为 5。
- `RequestPreviewNeighborhood` 重构为委托，实际入队逻辑集中到新的 `RequestPreviewSlots`（跳过已缓存与已入队、锁内校验 `previewActive` 与 generation、队列上限不变）——原行为逐字等价。
- 新增 `WarmPreviewViewport()`：锁内取 `previewGeneration`；按距 active 行由近及远排序；**active 行故意排除**，避免与前台道重复解码；视口行数由 `FindListScrollViewer` 的 `ExtentHeight / items` 反推行高（`ListView::ContainerFromIndex` 在本工程恒返回 null，不能用于取容器）。
- 触发点三处，全部是「答案稳定」或「列表现形」时刻：`RenderResults` 的 `if (!final) return;` 之后（连打过程中不产生 churn）、`SetListScrolling(false)` 的 150 ms 滚动停止定时器、`SetPreviewEnabled(true)`。
- 新诊断相位 `preview.warmvp`，`detail` = 本次入队数。
- 缓存五要素（用途 / 键 / 上限 / 淘汰 / 失效）按 AGENTS §37 写在函数注释内：队列上限 24、按 generation 失效、命中不重复入队。

### 21.4 实测（词 = 骆驼，14 步，后台窗口）

| 指标 | 改前 | 改后 |
|---|---|---|
| `preview.ipc` n / p50 / p95 / max | 22 / 798 µs / 31.7 ms / **302.7 ms** | 34 / 584 µs / **19.7 ms** / **52.4 ms** |
| `preview.paint` p50 | 105 µs | 28 µs |
| `preview.surface` p50 | 727 µs | 561 µs |
| `ui.beat` max | 432 ms | 320 ms |
| `ui.queue` p50 | 17.4 ms | 24.4 ms（略劣，未归因） |
| indexd CPU | 7.73 core-s | 7.66 core-s |

- 环境差异必须一并声明：两次采样的机器空闲率不同（52→26 vs 62→57），max 302→52 ms 里有一部分属于环境；但请求数变多的同时 p95 反而下降，方向是可信的。
- `preview.warmvp` 先后出现 `detail=24` 与 `detail=8`，说明预取按上限工作且确有界；改前日志无此相位，证明新码生效。

### 21.5 遗留

- `preview.ipc` 残余 max 52 ms 未归因。下一步：起守护前设 `PS_QUERY_TRACE=<绝对路径>`（`crates/ps-engine/src/query_trace.rs`，由 searchd 继承给 indexd/queryd，输出需按 pid 过滤），看 `cache.ensure` 的 `preview_hit` / `preview_generate` 与服务端真实耗时。
- `ui.queue` p50 变差 7 ms，怀疑是预取带来的 dispatcher 投递增加，未证实。

## 22. 逻辑探针必挂的根因与加固（r38 · 2026-10-21）

- 症状：`--logic-probe --case all` 每次都在协议契约段第 2 行（`index_status`）永久停住，CPU 停在 0.5 s 不再增长，两次运行停在同一字节偏移。输出是每条检查单独 open/append/close，因此**尾部行号是可信的**。
- 根因：`PooledPipe` 按线程缓存连接（生产语义正确：端点名不变、每线程独占），而 `Drive` 把生产调用直接跑在探针线程上。第 1 行结束后它的 `ErrorPeer` 已析构，第 2 行起的调用于是写到一条没有服务端的旧管道上；同时 `Drive` 对这个调用本身**没有任何超时**——文件里「every wait is bounded」的注释只对服务端成立，客户端一侧是无限等待。具体卡在哪个 API 未归因（本机无 cdb/procdump），但因果链由两处代码事实闭合。
- 修复：`Drive` 把调用放进一次性工作线程并做 12 s 有界 join；线程本地池因此每行拿到一条新连接，天然对上本行的端点。调用上下文由 `shared_ptr` 持有，超时后 `detach` 不会指向已释放内存；新增 `client_call_returned` 检查，把「不返回」变成一行 FAIL 而不是挂起整个探针。
- 结果：`LOGICPROBE_RESULT case=all passed=3502 failed=0`，exit=0（`_tmp/probe/logic-all.txt`）。对照 §20.4 的 `all=3200`，中间新增的是协议契约段与本轮检查，**0 失败**说明视口预取改动未触碰任何协议/几何/筛选行为。

## 23. 开窗延迟归因：预览不在开窗路径上（2026-10-21 实测）

问题：quick search 打开变慢，怀疑被预览拖累。

测量口径：进程内 `TraceKind::Show` 记录 `shownMs`（热键→IsWindowVisible）与
`paintedMs`（热键→首帧），环境变量 `OMNIREPERE_GUI_DIAG=<绝对路径>` 打开；
外部只负责 PostMessage 触发热键与轮询可见位，UI 线程零干扰。

> **2026-10-22 口径修正**（本节表格里的数字仍是旧字段名下的实测，按 §44 不重写）：
>
> - `paintedMs` 改名 `compositionMs`。它的终点是本进程的 `CompositionTarget::Rendering`
>   回调，也就是「交给合成器的一帧」，不是「屏幕亮了」；旧名字声称得太多。
> - show 行新增 `inputToShownMs` / `inputToCompositionMs`。起点是 show 命令**到达本进程消息
>   处理函数**的时刻（热键、托盘左键、托盘菜单各自取自己那条消息的到达时刻）；消息在系统
>   队列里排了多久，这个平面观测不到，所以没有任何字段声称包含它。第二次实例转发路径
>   （`App.cpp` 唤醒已有实例）拿不出时刻，因此固定报 -1。
> - search 行新增 `inputQueueMs`（输入→提交）与 `inputToRenderMs`（输入→渲染完成）。起点是
>   `OnSearchTextChanged` 入口的第一次落戳，一段被合并的连续输入共享它的首个字符；语义 refine
>   故意等一段静止时间，不算这次输入的答案，因此它的 `inputQueueMs` 也是 -1。
> - 以上字段在缺起点或起点晚于终点时一律写 -1，不会补一个没测过的数。

| 配置 | 周期 | shownMs p50/p95/max | paintedMs p50/p95/max |
| --- | --- | --- | --- |
| `gui.preview_default=0` | 8 | 15.3 / 28.2 / 37.0 | 19.4 / 35.5 / 141.1 |
| `gui.preview_default=1` | 8 | 17.5 / 23.8 / 94.7 | 23.8 / 27.8 / 128.6 |

结论：

- 预览开与关，开窗耗时差 4ms 以内，处于噪声区间——预览不在开窗路径上。
- 预览相关 UI 线程阶段全部是微秒级：`preview.warmvp` 0µs（只投递）、
  `preview.measure` 0.4µs、`preview.paint` 170µs、`preview.surface` 1.4ms；
  `preview.ipc` p50 1.1ms / p95 24ms 在 preview worker 线程，不占 UI 线程。
- 两组的唯一离群点都是**进程内第一次 show**（paintedMs 129-141ms，开机首帧另计 308ms），
  即首次 XAML 合成，与预览无关。
- 真正会压到 UI 线程的两处，都不在预览里：
  1. 启动期一次性 `rows.warm` 预热切片，单片实测 337-430ms（诊断口径），
     切片之间只有 24ms 调度间隔；热键若落在切片内就得等它——验收脚本
     `hotkeyToVisible` 的 414/255ms 尖刺与之同量级。稳态（预热完成后）开窗 p50 15-18ms。
  2. `rows.mutate` 在结果从 50 行涨到 100 行时 58.6ms（50 行 4.8ms），
     属于列表容器批量替换，是「列表出现慢」的主嫌，同样与预览无关。

遗留（下一轮候选）：预热切片按帧预算收缩（每片限时而非限行），
以及 `rows.mutate` 的 100 行差异合并成本归因。
