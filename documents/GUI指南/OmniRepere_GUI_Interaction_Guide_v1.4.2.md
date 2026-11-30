# OmniRepere GUI 统一交互实施指南

**版本：v1.4.2｜2026-10-17（Tab 筛选闪烁／高度突变修复规范）**  
**修订：2026-11-28（重复/相似组单击展开；悬停展开退役）**  
**文档性质：交互实施与验收规范（Markdown，配套效果图）**  
**适用：Windows 10 / Windows 11，兼顾 macOS / Linux 的平台行为**  
**优先级：本文件对搜索窗口的具体交互、布局、预览和快捷键定义，覆盖旧 GUI v1.3 文档中相冲突的描述。后端架构、索引能力、搜索 API、性能底座及未涉及的功能仍按现有项目权威文档执行。**

> 核心结论：**一个搜索界面、一套搜索框、一种列表结果；预览仅位于右侧，是否显示由类型 Tab 行最右侧的「预览」复选框决定。** 所谓 Quick Search 与 Full Search 只代表同一界面的紧凑与扩展状态，不再设计两套窗口/搜索体验。

---

## 0. 交付文件与阅读方法

本指南配套 `screenshots/` 中 **8 张精选效果图**（视觉设计未变化）。本次新增第 2.4.2–2.4.7 节及 T30–T42，专门处理 Tab 切换闪烁、窗口纵向跳变与 Win10/11 无 GPU 前端的低开销呈现。效果图用于确定视觉比例、内容层级、控件位置及状态，具体命中数量、示例文件路径和日期是演示数据；以本指南的交互与状态约束为准确行为规范。

**2026-11-28 修订：**重复文件与相似版本统一为“单击展开/收起”，悬停展开（含设置项与延迟计时）已退役；§2.4.1、§5.1、§7、§10.4、§11、§12、§15、§16、§17 已同步。

| 图号 | 文件 | 表达的设计状态 | 验收关键点 |
|---|---|---|---|
| 01 | `screenshots/01_idle_search_only.png` | 快捷键唤起、零输入 | 屏幕上只有一个搜索框，无外层面板 |
| 02 | `screenshots/02_results_preview_off.png` | 搜索结果、预览关闭 | 搜索框固定，Tab 行 + **纯列表**，预览复选框右对齐 |
| 03 | `screenshots/03_results_preview_on.png` | 搜索结果、预览开启 | 同一搜索框；整体变宽；预览严格在右侧 |
| 04 | `screenshots/04_context_menu.png` | 结果右键菜单 | 四个动作；悬浮菜单不改变搜索结构 |
| 05 | `screenshots/05_exact_duplicates_expanded.png` | 完全重复文件展开 | `×N`、右侧箭头、缩进的物理文件位置 |
| 06 | `screenshots/06_tray_menu.png` | 系统托盘菜单 | 常驻、可唤起搜索、可打开设置、可暂停索引 |
| 07 | `screenshots/07_settings_shortcuts.png` | 快捷键设置 | 可捕获并安全替换热键 |
| 08 | `screenshots/08_settings_index_locations.png` | 扫描与排除目录 | 添加/移除/暂停/状态显示 |

**不采用的旧方案：**独立的 Full Search 搜索栏样式、主窗口标题栏/最小化/最大化/关闭按钮、搜索外侧第二层透明大框、左侧永久筛选栏、排序下拉框、结果内卡片预览、缩略图宫格、把右侧预览替代为浮动预览窗口，以及某些旧图中不符合本规范的额外筛选 Chip。

---

## 1. 冻结的产品约束

### 1.1 界面与美术

1. 搜索只有一个 `SearchSurface`，包括 `SearchBox` 和随查询展开的 `ResultPanel`。
2. 从隐藏到有结果时，**搜索框的屏幕纵向基准位置不变**；结果区域只向下生长；不能跳到另一个窗口，也不能把搜索框塞入标题栏。
3. 没有操作系统默认的搜索主窗口标题栏、边框、最大化/最小化/关闭按钮；Settings 可使用普通系统窗口外框。
4. 搜索框本身就是可见浮层的上边界。禁止在其四周增加毛玻璃大容器、背景暗幕、侧边栏或其它空白边框。
5. Windows 11 风格的圆角、低对比度分隔线、浅色悬浮阴影和选中态；必须在 Windows 10 上提供同等布局且可读的非依赖系统特效版本。
6. 常规搜索结果永远为**列表**。一条命中在列表中显示类型图标、文件名、路径及轻量关系标识；不得在行内添加图像、文档、音视频预览卡片。
7. 任何文件内容预览只允许渲染于**右侧预览栏**；预览未开启时不构建可见预览区域。
8. 搜索结果默认按相关性排列；主搜索界面无排序选择器，不展示打分百分比。
9. 类型筛选依次为：**全部、文档、图片、视频、音频、其他**，不能因为后端结果数量变化而移动位置或改变顺序。
10. 类型行的最右侧单独放 **`□ 预览`** 复选框；不属于六个 Tab 的循环序列。

### 1.2 资源底线

- 应用前端须遵守 GPU-free 设计：不主动创建应用自有 OpenGL / Direct3D / Metal / Vulkan / WebGPU 渲染上下文；轻量窗口内容以 CPU 软件栅格或 OS-native 2D 实现。DWM/WindowServer/Wayland compositor 的系统图形处理不属于应用自建 GPU 渲染管线。
- 托盘闲置与搜索浮层隐藏期间：无帧循环、无内容预览、无主动缩略图解码、无后台 UI 轮询、无持续 UI 磁盘读写。
- 打开右侧预览后，仅当前活动结果允许加载预览，且按需、可取消、有内存上限。
- 纯结果列表默认只绘制系统文件类型图标或缓存图标，禁止首批列表遍历原始媒体产生内容预览。
- 100–140 ms 的结果区向下展开动效只持续必要帧；Reduced Motion 模式关闭非必要动画，事件完成即停止绘制。

---

## 2. 一套搜索界面：生命周期与状态

### 2.1 状态总览

```text
TrayResident
   │ Global Hotkey / Tray > 搜索
   ▼
S0 SearchOnly                 ← 零输入：只显示 SearchBox
   │ 输入有效查询
   ▼
S1 QueryPending               ← 仍只显示 SearchBox；启动异步检索
   │ 第一批结果 / 明确无结果
   ▼
S2 ResultsCompact             ← SearchBox + Tabs + 纯列表
   │ 预览复选框 ✓
   ▼
S3 ResultsWithRightPreview    ← 同一 SearchSurface 横向扩展，右栏出现
   │ 取消预览
   └──────────────→ S2

S2/S3 ─「打开完整搜索」/ 扩展指令 → S4 ResultsExpanded
S4 仍保留完全相同的 SearchBox + Tabs + 纯列表 + 可选右栏。
任意可见状态 ─ Esc（无上层弹窗）/ 失焦策略 / 热键 → TrayResident
```

`S4` 仅改变结果窗口可用高度、滚动容量和停留模式，不采用第二套搜索框、第二套 Tab 或独立“高级搜索”标题栏。开发上必须复用同一个搜索视图、查询状态与选择状态，允许不同大小参数；已完成的后台搜索逻辑保持不变。

### 2.2 S0：初始态与再次呼出

- 唤起后焦点在搜索框，光标可直接输入。
- 只显示一条圆角搜索框。禁止 Search Placeholder 背后出现未使用的结果容器。
- 搜索框包括左侧搜索图标和可编辑输入区；默认占位文案 `搜索 OmniRepere`（具体文案可本地化）。
- 再次唤起历史输入的默认策略：**保留上次查询并全选**；可在 Settings 改为清空。若保留历史查询且已存在已缓存结果，也不能在用户尚未产生新有效查询前意外闪现结果面板。
- 无 query 时按 `Esc` 隐藏；用户选择退出 GUI 与隐藏浮层须区分。

### 2.3 S1：输入、撤销与 IME

- 每个确认的有效输入产生新的 `query_generation` / `request_id`；取消或丢弃旧请求响应。
- 输入一开始即可提交 lexical/prefix/exact 检索；semantic refinement 在后端阶段性返回，不阻塞第一批。
- 中文/日文/韩文 IME 组合输入时遵守平台 composition 协议，不能误把候选词切换视为每次正式提交。
- 旧查询对应的结果在新 generation 开始时清除或明显失效；不得显示为新词的结果。
- 清空搜索词后，查询与结果状态立即失效；结果区以短时平滑收缩回到 S0。收缩途中不得显示或点击旧结果，搜索框的锚点不动。
- 超过约 100–120 ms 尚无响应时，可显示简短 `正在搜索…`，不要为这个提示展开巨大白板或全屏 Skeleton。

### 2.4 S2：结果出现与竖向展开

- 有有效结果或正式确认的无结果状态后，Tab 行和列表从搜索框底部向下出现。
- 以 clipping / 容器高度变化实现自然的卷轴展开；参考持续 **100–140 ms**，ease-out。禁止每条结果独立飞入、放缩、blur 动画。
- 当前显示 1–7 条时高度按实际列表需求增长；达到可视上限后结果区滚动。
- 空结果只显示简短 `没有找到匹配结果`；没有大插图，也没有搜索建议广告位。
- 更新结果过程中，已可交互条目不得在鼠标或键盘选择下突然位移；用户进入列表操作后锁定可视顺序，后续评分增强可延迟到下一次查询。

### 2.4.1 结果下拉面板的**双向平滑伸缩**（MUST）

这一条覆盖 **首次有结果、结果数量增加或减少、切换类型 Tab、清空查询、明确无结果、单击展开/收起重复或相似组、紧凑/扩展模式转换**。动画必须同时支持展开与收缩，不能只做首次下拉，也不能采用固定最大高度导致下部大面积空白。

- **固定锚点**：`SearchBox` 的屏幕顶边、纵向位置和输入焦点始终保持稳定；`ResultPanel` 沿其下缘伸缩。结果数量变化时不得让整个浮层居中重排或向上跳动。
- **几何计算**：`target_height = TabHeight + min(VisibleRowsHeight + ExpandedDuplicateRowsHeight + Padding, AvailableViewportHeight)`；最小行数按真实结果计算，没有填充的空行。超过可视高度时列表内部滚动，外层高度封顶。
- **伸展与收缩**：首次展开与普通高度变化均以 `100–140 ms`、**ease-out** 为基准；减少结果、取消筛选、折叠重复组时沿相同边界**平滑收起**。动画只作用于容器 `height/clip`；列表本身不逐条位移、缩放或渐隐。Windows 10/11 效果一致。
- **连续更新**：流式批次或用户快速连续操作期间，从**当前实际可见高度**过渡到**已提交且稳定的最新目标高度**；Tab 切换的 geometry hold/stability gate 以 2.4.4–2.4.5 为准。不得先弹回零高度再重新展开。仅对已经许可的几何目标做短暂合并（建议最多 16–32 ms），**不得延迟结果文本首批渲染**；新的 target 到达可打断旧动画，不产生拉扯和振荡。
- **内容与命中测试**：绘制和鼠标命中区域始终裁剪到**当前动画高度**，未展开到可见区的条目不可点击。滚动、键盘 Active Result、右侧 Preview selection 均按稳定 `result_id` 保存；不因动画清空选中项。
- **重复/相似组**：单击主行右侧箭头或计数徽章后，子列表的容器高度平滑增加；再次单击箭头或徽章收起。鼠标悬停不再展开组，已展开的组也不因鼠标离开而收起；可视结果超限时保持外层高度，内部滚动容纳子项。
- **清空/失效**：逻辑上立即撤销旧查询结果的可交互性，视觉收起可完成剩余 `100–140 ms`；结果内容清空后只对空面板几何收缩，禁止陈旧结果在收缩期间残留。
- **Reduced Motion / 低性能**：启用减少动画时立即切换目标几何；其他情况下仅在短时过渡窗口内请求必要的绘制 tick，结束后立刻停止，无固定 60 FPS 闲置循环，GUI 不初始化应用侧 GPU context。
- **横向预览**：勾选/取消 `预览` 时宽度切换也应平滑（建议 `120–180 ms`）；保持搜索框的纵向锚点及列表 `result_id` 不变。窄屏可直接切换避免越界；同步约束窗口工作区与 DPI。

**验收重点**：在 `8 → 2 → 6 → 0` 条结果的连续变化、六类 Tab 连续切换、重复项展开/收起时，观察面板高度自然追随目标、不闪回、不忽大忽小，搜索框保持静止；同时监控动画结束后 GUI 不再持续重绘。

### 2.4.2 v1.4.2 核心修复：内容切换与窗口伸缩分离（MUST）

> **设计决策：Tab 切换优先“内容瞬时切换、容器尺寸暂稳”，待新结果稳定后再进行必要的一次受控几何过渡。** 任何筛选请求的中间零结果、Lexical/Fused 批次交替、预览更新，均不得直接驱动操作系统窗口反复收缩/展开。

#### 症状与推断边界

| 肉眼现象 | 优先核查的原因 | 需要记录的证据 |
|---|---|---|
| Tab 切换时白闪/背景色闪一下 | Win32 resize 与绘制未同步；重复背景擦除；中间清空内容后直接绘制 | `WM_SIZE/WM_ERASEBKGND/WM_PAINT` 时间线及截图 |
| 切换文档→图片时窗口先缩短再变长 | 新 filter 触发数据清空，`len=0` 被误当成最终结果数量 | 查询 generation、`data_status`、target height |
| 多次按 Tab 后窗口“抽动” | 同时有多个 animation owner 或旧 generation 仍能发布尺寸 | 最近 10 次 height commit、来源、generation |
| 输入中搜索框上下位移 | 以窗口中心定位，或尺寸变化后再次居中；DPI 取整反复 | 屏幕坐标 `search_top_y`、`window_top`、DPI |
| 尺寸到达目标后闪回 | 每帧从 `ui.used_size()/available_height()` 反推原生尺寸，形成反馈回路 | 目标尺寸序列以及 `WM_SIZE` 反写日志 |
| 窗口只在切换到无结果时收得很小 | 把“过滤查询等待中”判定成“过滤确实无结果” | 明确区分 Pending / EmptyConfirmed |

**证据范围：**此前提供的 `ps-gui-frontend-src_2026-09-25.zip` 是历史快照，能看到类型点击触发新的查询、查询时清理结果，以及调用 `ViewportCommand::InnerSize` 的独立工作区尺寸路径；**不能据此断言你当前约 80% 完成的最新源码仍然完全相同**。以下要求可在现有 Render Host 上局部实施，不能以此为由重写搜索后端。

#### 两个明确禁令

1. `on_filter_change()` **MUST NOT** 同时执行 `visual_panel_height = 0` / `close_result_panel()` / `resize_to_search_only()`。可以使旧结果在逻辑上立即失效，但窗口必须保留已显示的面板高度。
2. `ResultPanel` **MUST NOT** 在 `paint()` / `ui()` 渲染过程中读取其内容的 `used_size`、`available_height` 或当前原生窗口高度，再将计算值作为新窗口高度写回，避免 **layout → resize → layout** 正反馈循环。高度仅由独立的 `PanelGeometryController` 发布。

### 2.4.3 单一几何控制器与查询提交事务

将**数据状态、呈现状态、窗口尺寸**拆开：

```text
Search/Filter intent ──→ QueryRunner / IPC ──→ CandidateBatch
        │                        │                    │
        ▼                        ▼                    ▼
 ActiveTabState             Generation Guard      ResultCommitGate
        │                                             │
        └────────────→ ViewSnapshot (一次替换) ←───────┘
                                      │
                                      ▼
                              GeometryController
                       [target height / width / anchor]
                                      │
                                      ▼
                            WindowHost (唯一写者)
                                      │
                                      ▼
                            Paint / Input Hit Test
```

- `ActiveTabState`：Tab 选中立刻变化，不等查询返回。
- `ResultCommitGate`：等待**属于最新 `query_generation` 且匹配当前 filter** 的一批可用结果；把新列表快照原子替换（单次状态提交）。
- `GeometryController`：接受**已提交、可呈现的 ViewSnapshot**，不读取临时清空的 ResultVec，也不接受后端每个 `SearchBatch` 直接设置尺寸。
- `WindowHost`：是 `SetWindowPos`、winit `request_inner_size` 或同等 native resize 的**唯一调用方**。任何控件、Tab 回调、Preview、Duplicate 组件均不得直接调用 OS resize。
- `Renderer`：从同一个 `ViewSnapshot` 绘制 Tab、列表、当前可见区域和可选的右栏，避免跨帧出现 Tab 属于新 filter、列表属于旧 filter 且仍可点击的状态。

**重要细分：**Tab 选中态可以先更新；列表若未就绪，立即将旧行标记为 `not_interactable`，在**原面板高度**内显示稳定、低对比的等待状态。不得把旧文件伪装成新类别的可用结果。新数据到达时以单帧事务更新内容并恢复交互。

建议最小状态定义（示意，可映射现有 Rust 类型）：

```rust
struct PanelGeometry {
    anchor_top_px: i32,      // 搜索框屏幕顶边，始终不随结果量改变
    display_height_dp: f32,  // 目前屏幕实际高度
    target_height_dp: f32,
    stable_width_dp: f32,
    generation: u64,
    phase: GeometryPhase,
}

enum DataStatus {
    Idle,
    Pending { generation: u64, filter: FileKind },
    Ready  { generation: u64, filter: FileKind, rows: usize },
    EmptyConfirmed { generation: u64, filter: FileKind },
}

enum GeometryPhase {
    SearchOnly, Open, FilterHold, Settling, Resize, Close,
}
```

**唯一允许压缩到搜索框高度的事件：**用户清空了 query、显式关闭 SearchSurface、明确退出搜索语义。选择一个没有匹配文件的 Tab，仍应保留 Tab + “没有匹配结果”的结果面板，其高度按“1 条消息行”计算。

### 2.4.4 Tab 快速切换的确定性流程（MUST）

将 Tab 的变化分成 **立即反馈、数据提交、几何稳定** 三步：

| 时刻 | 动作 | 外层高度 | 内容呈现 |
|---|---|---|---|
| `t=0` 单击/Tab | `active_filter` 立即更新；`query_generation++`；取消旧请求 | **保持当前高度** | 旧行不可操作；若有匹配的有效缓存可直接显示 |
| `t=0~70ms` | 等待最新 filter 的 first usable batch | **保持当前高度** | 无有效缓存时显示低对比待更新态；不绘制大 Skeleton |
| first batch 到达 | `ViewSnapshot` 原子替换；立即绘制可用结果 | **仍保持当前高度** | 新行可上下选择/鼠标交互；可以滚动 |
| 最后一次 Tab 输入后约 `160~220ms` | 布局稳定期到达；检查当前 generation/过滤器；计算一次目标高度 | 开始**有条件**过渡 | 数据内容持续可操作，不为动画等待 |
| `100~140ms` 受控过渡 | 仅 geometry owner 发布去重后的有效尺寸 | 若确需改变则平滑变化 | 内容 clip/hit-test 同步；搜索框 y 不动 |
| 后续 semantic refine | 更新证据/排名（遵守 freeze） | **不缩窗** | 默认维持当前窗口 envelope |

1. **连续 Tab 按键属于同一过滤手势（Filter Burst）**：相邻切换间隔建议 `≤200ms` 时，几何保持；只处理最终 active filter 的新数据与目标。不能播放 `文档高度→图片高度→视频高度` 三段串联动画。
2. 目标 filter **已有有效缓存**时，可以立即交换行内容，但仍建议至少等待约 `160ms` 用户静止后才改变原生窗高；不得让缓存计数驱动每次 Tab 的即时窗口缩放。
3. filter **无缓存**时，面板内仅显示稳定的等待/结果区域；保持当前外框和 Tab 位置。即使 `results.clear()` 已执行，也不能把这视作 `EmptyConfirmed`。
4. **收缩必须经过查询阶段完成闸门**：`SearchFound` / final `Fused` / 对应 API 定义的完整结束事件已经确认，且随后稳定期已满足，才允许向更小尺寸调整。只有 `Lexical` 2 条、仍等待 `Fused` 时不能先收窄到 2 条；若协议无法可靠标记完成，保留当前几何，先以滚动容纳，不通过任意短超时臆测“已最终完成”。
5. query 异步响应迟到：只有 `(query_generation, filter)` **均匹配** 才能提交内容。过期 batch 既不能覆盖列表，**更不能写入 geometry target**。
6. 如果最终筛选结果为零，确认新查询完成后在原面板内显示空结果，并在几何稳定期后缩到 `Tab + 1 message row`；禁止收回至只有搜索框。
7. 切换 Tab 时重置/保留滚动位置应确定：默认重置新过滤结果到首条；若 filter 缓存允许恢复锚点可恢复，但结果绘制前不得先展示旧滚动位置对应的空洞。
8. Tab 计数变动、Preview 数据就绪、路径文字换行均**不改变外层目标高度**；标准行高固定，信息多则截断，完整信息在右栏展示。

### 2.4.5 抖动抑制与高度策略：建议的默认值

**优先级：内容响应速度 > 视觉稳定性 > 容器大小完全贴合结果数。** 下列数字是初始工程参数，需在 Windows 10/11 上用实际计时验证，并不代表已有实测性能。

| 参数 | 初始建议 | 用途 |
|---|---:|---|
| `type_burst_gap_ms` | 200 ms | 合并用户快速循环 Tab 的几何动作 |
| `height_shrink_stability_ms` | 220 ms | 新尺寸稳定前不收缩；大幅减少“忽短忽长” |
| `height_grow_stability_ms` | 60 ms（非 Tab 流）/ 160ms（Tab 流） | 适量早扩展，Tab 流保守处理 |
| `first_open_duration_ms` | 120 ms | 首次搜索有结果后向下展开 |
| `height_change_duration_ms` | 120–140 ms | 单次必要高度变化 |
| `geometry_sample_ms` | 16–24 ms（只在动画中） | 最大约 6–9 次有效 resize，闲置时为零 |
| `native_height_min_delta_px` | 1–2 physical px | 忽略舍入后的重复 resize |
| `animation_cancel_policy` | **从当前可见高度重新定目标** | 旧动画中断不跳到旧目标 |
| `max_visible_rows` | 7–8 行 | 超出时内部滚动，外框封顶 |
| `row_height_dp` | 当前已冻结行高（约 58–62dp） | 不得根据文件类型或 snippet 修改 |
| `native_resize_rate_limit` | 同一动画 tick 最多 1 次 | 全 UI 只存在一个尺寸写者 |

**非对称伸缩规则：**新增行时允许略快地扩展；减少行时更审慎收缩。连续 streaming refine 阶段不根据 `TopK len` 向下收缩，防止 `8→2→6→0` 这种中间态反复驱动窗口。对一个筛选手势，**最多一次收缩过渡**；新手势开始才重新仲裁。重复组由用户显式操作，允许单独受控动画。

**窗口高度真正的输入变量：**

```text
panel_target_height_dp = tab_height_dp + panel_padding_top_bottom
                       + min(
                           committed_visible_rows * row_height_dp
                             + expanded_duplicate_children_height_dp,
                           max_result_viewport_height_dp
                         )

window_target_height_dp = search_height_dp + search_to_panel_gap_dp
                        + panel_target_height_dp
```

不得用 `ui.available_height() / row_height` 计算“当前需要的窗口高度”，因为 `available_height` 本身受窗口 resize 影响。它只允许用于**列表虚拟化和滚动 viewport**。

如果当前结果超过行数封顶：外层高度 **稳定不变**，通过内部虚拟滚动容纳新结果；不要因为加载了第 9 条、第 20 条就反复扩大窗口。

### 2.4.6 Win10/Win11 Window Host 及绘制去闪烁要求

#### 优先方案：Tab 期间“稳定原生窗口 + 内容更新”

- Tab 筛选切换时尽量**不调用 native resize**。先更新同一原生窗口里的内容，再经稳定期决定是否调整最终高度。
- UI 采用 CPU back-buffer / OS-native 2D 原生双缓冲，在完成一帧内容以后一次提交。禁止“先用默认白背景擦除，再画圆角面板”的两个可见阶段。
- 对于独立 Win32 自绘窗口，`WM_ERASEBKGND` 只有在**自己的绘制路径必定完全覆盖失效区域**时才能认领处理；禁止盲目返回非零却漏画底色，否则产生透明/残影。
- 若自定义注册 `WNDCLASS`，核查是否意外开启 `CS_HREDRAW/CS_VREDRAW`：这会导致每次窗口尺寸变化都使整个客户区无效，不宜在高频伸缩控件上使用。
- 使用 `SetWindowPos` 的 Windows 实现应遵循“**一处调用、同一 UI 线程、同一个几何快照、数值去重、同一 tick 最多一次**”；维持窗口顶边锚点与 Z-order/激活状态；禁止同时从 `WM_SIZE` 回调、Tab handler、render layout 三处写大小。
- **不要机械添加 `SWP_NOREDRAW`**：Microsoft 明确规定这个标志会抑制所有重绘，使用后必须由应用自己对受到影响的区域显式执行有效重绘。`SWP_NOCOPYBITS` 会丢弃原客户区像素，默认不推荐用于平滑伸缩。
- 在不改变窗口位置时避免不必要的 `SetWindowPos`；若确需同时移动与缩放（横向预览）、一次性提交新的 `(x,y,w,h)`，避免分别移动、再缩放造成两次合成。
- Windows 11 可按实际可用性设置 `DWMWA_WINDOW_CORNER_PREFERENCE`；此偏好 API 需要 Windows 11 Build 22000 起，Windows 10 使用现有 CPU 绘制圆角/平台兼容方案。**禁止为了圆角或动画引入应用自己的 GPU context。**

#### 如果原生尺寸逐帧改变仍闪烁：降级到“内部平滑，窗口少变”

依次尝试下列低风险策略：

1. **优先保留 Tab 切换期间窗口高度**；只切换内容，在切换停止后一次改变至目标高度。
2. 若第 1 条仍出现明显闪白，将 Tab 场景的 native resize 改为**一次最终尺寸提交**；让内部选中背景和内容更新保持流畅，避免为追求外框逐帧动画反复给系统发送窗口尺寸。
3. 首次下拉、明确清空 query、显式展开/折叠重复组仍可采用 100–140ms clip/height 动画；若该平台实测不稳定，则按 `ReducedMotion` 同等级的**一次安全尺寸提交**降级。稳定性优先。
4. 禁止使用大范围毛玻璃/Acrylic/Mica/每帧重建 `WS_EX_LAYERED` 全窗透明像素作为掩盖闪烁的方法；这些会引入资源代价或新的窗口系统兼容风险。

**特别注意：**“内部裁剪动画”和“原生窗口缩放动画”是两个独立决策；实现可在单一原生窗口内对布局 clip 动画，在稳定后少量/一次提交外窗尺寸，且不会改变用户最终看到的设计尺寸。窗口物理伸缩是否逐帧平滑属于需实测验证的 backend-specific 选择。

#### egui / winit 接入时的具体排查（仅现有实现仍采用这些组件时适用）

- 查找所有 `ViewportCommand::InnerSize`、`request_inner_size`、`SetWindowPos`、`WM_SIZE`，确认**唯一几何写入路径**。
- 如果仍使用 egui：禁止每帧 `ctx.used_size()` 后再无条件 `send_viewport_cmd(InnerSize(...))`。egui 社区出现过类似“窗口在多个尺寸之间闪烁”的案例，这是需要重点排除的模式。
- 如果仍使用 winit：OS `Resized/ScaleFactorChanged` 是窗口的**事实回执**，不得直接把其新的 `available_height` 重新当作 desired height 写回；使用 `request_redraw`（或软件栅格器等价事件）按需绘制，动画停了不再请求绘制。
- 不依赖 `run_native` 或 GPU renderer 的具体类型来实现这一规则；Render Host 可以迁移，但禁止将动画修复扩大成 QueryRunner/IPC 业务重构。

### 2.4.7 Rust 风格伪代码：可以直接转为当前状态机

> 以下为**实施参考伪代码**，字段名/API 需适配你最新的 `ps-gui`；不是已经在 Windows 运行验证的补丁，数字以 2.4.5 为初始值。

```rust
fn on_type_tab_selected(&mut self, next: FileKind, now: Instant) {
    if next == self.ui.active_filter { return; }
    self.ui.active_filter = next;        // 立即高亮
    self.ui.generation += 1;
    let g = self.ui.generation;
    self.ui.data = DataStatus::Pending { generation: g, filter: next };
    self.ui.visible_rows_interactable = false;
    self.geometry.freeze_at_current_height(); // 核心：绝不缩回 0
    self.geometry.last_filter_input_at = now;
    self.geometry.phase = GeometryPhase::FilterHold;
    self.requests.cancel_older_than(g);
    if let Some(cached) = self.cache.get_valid(self.ui.query(), next) {
        self.commit_rows_atomically(g, next, cached); // 仅当前 filter 的缓存
    } else {
        self.view.show_stable_pending_surface();     // 原尺寸、无旧行误点击
    }
    self.requests.search(g, next);
}

fn on_batch(&mut self, g: u64, filter: FileKind, batch: Batch, now: Instant) {
    if (g, filter) != (self.ui.generation, self.ui.active_filter) { return; }
    if batch.is_intermediate_empty() { return; }  // Start / 尚未确认的空批次不改变可见内容
    self.view.merge_and_commit_rows(batch);         // 复用现有 lexical→fused merge
    self.ui.visible_rows_interactable = true;
    // 不调用 set_window_size；仅记录稳定、已提交行数
    self.geometry.note_committed_content(now, self.view.committed_row_count());
}

fn on_geometry_tick(&mut self, now: Instant) {
    if self.geometry.phase == GeometryPhase::FilterHold {
        if now.duration_since(self.geometry.last_filter_input_at).as_millis() < 200 {
            return; // 快速 Tab burst 期间完全不伸缩
        }
        if !self.view.latest_filter_has_usable_data() { return; }
        // 收缩必须等完整查询完成；尚未 final 只保留现有高度
        if self.layout.compute_target_height_from_committed_snapshot()
            < self.geometry.display_height_dp && !self.view.filter_query_finished() { return; }
        if !self.geometry.stability_elapsed(now) { return; }
        let target = self.layout.compute_target_height_from_committed_snapshot();
        self.geometry.begin_resize_from_current(target, now);
    }
    if let Some(h_dp) = self.geometry.sample_next_height(now) {
        let px = self.layout.dp_to_physical_px(h_dp);
        if (px - self.geometry.last_os_height_px).abs() >= 1 {
            self.window_host.resize_once_at_fixed_anchor(px);
            self.geometry.last_os_height_px = px;
        }
        self.window_host.request_redraw_once();
    }
    // settle => 请求下一次动画 tick 的条件结束，返回 event wait
}
```

需修正实现时的具体边界：`EmptyConfirmed` 与 `Ready(rows=0)` 需明确区分；`commit_new_rows(batch)` 必须保留 Lexical/Fused 的既有 merge 语义，不能直接用后到的部分批次清空前一阶段的完整结果；`stability_elapsed()` 判断当前 filter 的可用数据是否稳定，不能单靠最后一次 Tab 时间判定。若 `generation` 在动画途中更改，则 `begin_resize_from_current` 使用当前实际显示尺寸作为新起点。

**请勿逐帧执行** `ctx.send_viewport_cmd(InnerSize(ctx.used_size()))`，也不要把 `clear_results()` 与 `geometry.close_panel()` 绑定在一起。

### 2.5 S3：右侧预览开启与关闭

- 六个类型 Tab 位于左侧；`□ 预览` 永远在该行最右侧。
- 勾选后，**同一个 SearchSurface 水平变宽**，腾出右侧栏；窗口顶部搜索框的 **y 坐标与中心对齐基线不变**。宽度变化允许搜索框变长，但字体、圆角、高度、内边距和视觉样式与原状态完全一致。
- 结果仍保持左侧的**纯列表**，列表和右栏之间用低对比分隔线隔开。
- 右侧预览栏显示当前活动条目的预览/元信息，第一次启用时默认使用第一条有效结果或当前保留的活动结果。
- 取消勾选时立即停止新的预览任务，取消过时请求，释放可释放的解码资源；右栏隐藏后整个 SearchSurface 平滑回到紧凑宽度，活动 `result_id` 与列表滚动锚点保持不变。
- 首次默认关闭，以减少启动与低频使用开销；之后记住用户最后一次切换的值，并允许 Settings 配置默认值。快捷键唤起的 S0 永远只有搜索框，和预览默认值无关。
- 预览内容首次就绪前可出现等大小轻占位；不要把加载状态插到列表行内。

### 2.6 S4：扩展搜索（原 Full Search）

- “打开完整搜索”只能令当前 `SearchSurface` **进入更大结果浏览模式**：显示更多纯列表行，内部滚动容量扩大；仍是无传统标题栏、无独立外壳的同一窗口。
- 输入框始终位于顶部；其外观、输入逻辑、六个类型 Tab 与右对齐预览开关都不变。
- 高级检索能力可通过显式命令或低频设置接入已有后端，但本界面**不常驻**独立左侧筛选列、分组图库、排序菜单或“Advanced Search”字样。
- 扩展与紧凑间切换时保留 query、类别、勾选的预览、选中 `result_id`、展开的手动重复组和合理的列表滚动锚点。
- 如果扩展态来自紧凑态，`Esc` 先关闭最上层弹窗，下一次返回紧凑态，再次 `Esc` 隐藏；从托盘直接进入扩展态时 `Esc` 可直接隐藏，避免产生不可见的父窗口。

---

## 3. 搜索框、位置与窗口几何

### 3.1 单一锚点

- 所有状态中 `SearchBox` 的基准锚点固定在当前活动显示器水平中心、垂直上方约 20%–25% 位置；用户自定义位置优先。
- 结果出现时只向**下方**延伸。屏幕剩余高度不足时缩短结果可视区并滚动，严禁因结果变多而整体上移，导致输入框跳动。
- 切换预览时宽度以同一个中心 x 锚点增长/收缩；可以对右侧作偏向扩展，但不能让搜索框跳到屏幕的其他位置。
- 多显示器默认定位：当前活动窗口所在显示器，无法判断时鼠标所在显示器；禁止跨显示器分裂搜索框和结果区。

### 3.2 逻辑尺寸（设计基准，非像素硬编码）

| 对象 | 建议值 | 行为限制 |
|---|---|---|
| 搜索框高 | 54–58 dp | 各搜索状态保持一致 |
| 紧凑搜索宽 | 720–760 dp | 适配低分辨率可缩窄 |
| 预览开启整体宽 | 1050–1180 dp | 以屏幕工作区宽度为上限 |
| 顶部搜索框圆角 | 约 16 dp 或圆润胶囊形 | 无额外外层大框 |
| 结果行高 | 默认约 58–62 dp | 可选紧凑行高，列表行本身不承载预览 |
| 结果可见数 | 约 7–8 行 | 超出由列表滚动 |
| Tab 行高 | 约 30–40 dp | 六个类别左对齐；复选框右对齐 |
| 列表与预览比例 | 左 55%–65% / 右 35%–45% | 预览开启且宽度允许时 |
| Preview 最小可用宽 | 约 300–340 dp | 窄屏时以滑入/可收起右栏降级 |
| 结果展开/收缩及高度变化 | 100–140 ms，ease-out | 双向平滑、可打断；Reduced Motion 直接切换 |

位置与布局必须按 DPI-scaled 逻辑坐标处理；不要把演示图的 1408px 图片尺寸当成实际窗口固定分辨率。

### 3.3 窗口层级和阴影

- 搜索框与结果区是两个视觉上自然对齐的圆角表面；不允许再套一个覆盖它们的第三层半透明应用框。
- 搜索框始终独立保持相同视觉；结果区从其下缘浮现，最小化分隔缝隙。
- 使用实色或低透明度静态背景、1px 微弱描边、低成本阴影；不依赖 Windows 11 Mica/Acrylic，确保 Windows 10 观感一致。
- 搜索浮层不会改变系统任务栏、不使用独占式焦点、不强行置顶覆盖系统安全对话框。

---

## 4. 类型 Tab 和「预览」复选框

### 4.1 顺序和范围

唯一类型序列：`全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部`。

- 文档：常见文本、Office、PDF/OFD、表格、演示文档等，精确映射由 Backend 维护。
- 图片、视频、音频：按照索引的媒体 kind 过滤。
- 其他：其余已索引对象，如目录、网页/书签、无法归入前几类的文件。
- “全部”显示当前查询所有类型的统一相关性结果。
- Tab 标签显示的 `(N)` **只能是已有数据支持的已知/阶段性计数**。不得强制计算全库精确数量才渲染第一屏；未知计数可以隐藏或以近似语义展示。

### 4.2 键鼠行为

- **几何约束：**任何 Tab 交互均按第 2.4.2–2.4.7 节实行高度锁定、最新 generation 原子提交和稳定后调整；结果文本及时显示，旧数据临时失效不触发收窗。
- `Tab`：在六个**类型 Tab**中正向循环。`Shift+Tab`：逆向循环。启动新类型查询后结果列表更新，但 SearchBox 仍保留编辑输入焦点。
- 点击 Tab：立即切换 filter，同步更新下划线/低对比选中背景。
- 复选框放在 Tab 行的最右侧，不能占用第七个 Tab 的循环位置；鼠标点击或专用快捷键（建议 `Alt+P`，若与平台/IME 冲突则以设置显示值为准）切换。
- 当输入法正在占用 `Tab` 进行候选转换，平台 IME 优先处理该键；只有应用实际收到未被消费的 Tab 事件才切换类别。
- 无可见结果期间不绘制 Tab 行，但内部可保留上次类别状态（默认“全部”）。

### 4.3 预览状态持久化

- 单实例 GUI 全局保存 `preview_enabled`；从紧凑态扩展为 S4 时状态自动携带。
- Settings 可设置启动默认值；用户在结果行临时切换的值应保留至下次唤起，除非使用者明确选择“每次都使用默认值”。
- 切换预览不重新计算整个检索结果，也不清空输入，不重排列表。

---

## 5. 纯列表结果、选择与滚动

### 5.1 结果行唯一模型

```text
┌────────────────────────────────────────────────────────────────┐
│ [类型图标]  OmniRepere Project Plan v1.4.docx            ×4 ›  │
│             D:\Projects\OmniRepere\                          │
└────────────────────────────────────────────────────────────────┘
```

- 默认采用两行：文件名（主文字）、中间省略的目录路径（副文字）。
- 后端可返回命中页/时间戳/正文证据供右侧预览读取，但**不能自动将正文节选渲染成列表内预览卡**。
- `×N` 表示 Exact Duplicate 物理副本数量；`另有 N 个相似版本` 是相似内容徽章；有可展开成员时显示 chevron，折叠时指向右（›），展开时指向下（⌄）。箭头、`×N` 与相似徽章都是可点击的展开/收起目标，点击区域不小于约 28–32dp。
- 文件类型图标可以使用 OS/缓存 icon；图片也保留列表行，不允许图片类自动切换 Gallery 卡片/瀑布流。
- 文件名路径缩略不能破坏 Enter/Open 所绑定的真实对象 identity。

### 5.2 Active Result

- 默认选中第一条可操作结果，选中态为轻蓝或主题 Accent 的低对比圆角背景。
- `↑/↓` 切换活动结果，当前结果离开可视区时列表滚动至合理位置。
- 鼠标进入行立即 hover 高亮；鼠标有明显位移（约 2–3dp）后由 hover 取得活动结果控制权；键盘导航后静止鼠标不得抢回选择。
- 单击设置活动行，双击使用 OS 默认关联程序打开；Enter 与双击调用同一个 `open_target`。
- 右键总是操作**鼠标指向的物理行/组行**，不会误操作键盘停留在另一行的对象。
- 操作结果后，可配置隐藏搜索界面或保持；默认打开成功时隐藏紧凑态，扩展态可保留以便继续查找。

### 5.3 滚动、重排和网络盘

- 支持滚轮、触控板惯性、`PageUp/PageDown`、自动滚动至活动项；末尾不产生不必要的画布空区。
- 搜索结果来自 streaming Top-K；结果被选中或鼠标进入列表后，当前可见条目次序冻结，避免用户点击位置被精排换掉。
- 对非本地/离线结果，仍显示可用索引元信息。打开/定位操作必须检测目标存在/在线并做简短反馈，不得 UI 主线程同步等待远程磁盘。

---

## 6. 右侧预览：唯一预览容器

### 6.1 显示条件和总体结构

只有勾选 `预览` 后才绘制右栏。右栏从上到下：

```text
┌──────────────────────────────┐
│ 图标  文件名                  │
│       类型 · 大小             │
│ ┌──────────────────────────┐ │
│ │ 文件预览/命中局部        │ │
│ │                         │ │
│ └──────────────────────────┘ │
│ [打开] [在文件管理器中显示]   │
│ 文件信息                      │
│ 位置 / 修改日期 / 大小 / 类型 │
│ （文件专属元数据，按需）      │
└──────────────────────────────┘
```

**禁止：**右栏预览随列表每一行创建一份；列表行展开为正文页；悬停时在列表旁冒出第三个预览浮窗；结果内 Gallery；用系统 Quick Look 新窗口替代右栏。

### 6.2 预览触发和节流

- 方向键选择：立即更新右栏文件名/路径等轻元数据；活动项稳定约 **90–120 ms** 后请求较重预览。
- 鼠标 hover：可以立即高亮；右栏内容刷新在 hover 稳定一个可配置阈值后进行（建议默认约 **300 ms**）；用户快速扫过时不连续创建 decoder。
- 单击结果：立即确定选中对象和轻信息，取消上一对象预览任务，安排新对象预览。
- 预览请求必须绑定 `query_generation + result_id + preview_request_id`；旧响应一律丢弃。
- 关闭复选框、切换查询、收起界面、切换文件时取消不再必要的预览。
- 同一个结果类型缺少预览可用内容时，显示占位图标和现成文件信息，不启动推理模型强行生成。

### 6.3 文件类型和资源等级

| 文件类型 | 默认右栏内容 | 用户明确触发的增强 | 不允许自动触发 |
|---|---|---|---|
| TXT/代码/HTML | 索引文本的局部内容或轻量内容预览 | 命中上下文导航 | 自动加载巨大全文 |
| DOCX/PDF/OFD/PPTX | 已有封面/页缓存，或命中页/页码、提取文本 | 切换页/打开原应用 | 快速扫列表时整份解析/所有页渲染 |
| XLSX/CSV | 命中 sheet/单元格信息，小规模局部表格 | 展开命中附近区域 | 全工作簿物化 |
| 图片 | 后端生成/缓存的缩略图与 EXIF | 查看更大版本 | 每次 hover 解码原始超大图 |
| 视频 | 已索引关键帧、命中时间、字幕/ASR 文本 | 明确播放/跳转命中时间 | hover 自动播放/创建 decoder |
| 音频 | 封面/基础属性、ASR 命中和时间点 | 明确播放 | 默认生成完整波形/自动解码 |
| 目录/其他 | 文件信息及必要系统图标 | Reveal/Open | 制作虚拟文件夹内容缩略图 |

- 所有媒体结果仍仅在左侧列表显示一行或固定两行；以上类型专用内容全部属于右侧。
- 右栏可以在内部显示页面导航/命中导航，但不能把这些控件放进左侧列表行。
- 图片缩略图和文档页缓存由已有索引/Preview API 提供。GUI 只负责显示和有限缓存，不承担媒体深索引与推理。

### 6.4 操作按钮

- **打开**：调用系统默认应用；文件夹调用默认管理器打开该文件夹。
- **在文件管理器中显示**：打开父目录并尽可能选中这个文件，行为与右键菜单的同名动作完全一致。
- 右栏文件信息标签无需冗余“…”；操作失败时在栏内非阻断反馈。

---

## 7. 重复与相似版本聚合

### 7.1 语义

- **Exact Duplicate / Same Content** 合并物理副本位置；检索层给出的相似版本并入同一展开列表，相似子行右侧显示 `相似文件` 徽章。无关结果不得因为目录名或标题相似而并入；任何组都不得因鼠标悬停自动展开。
- 主行代表一个逻辑内容，`×4` 表示该内容有 4 个物理位置；展开后列出全部四个位置，主行不重复算第五个副本。
- 每个子行都以物理文件 ID/path 为动作目标，右键和 Enter 可以精准操作对应副本。

### 7.2 单击展开与收起

| 触发 | 结果 | 退出条件 |
|---|---|---|
| 单击主行右侧 chevron（折叠时指向右，展开时指向下） | 展开整组（同一文件副本 + 相似版本） | 再次单击同一箭头 |
| 单击 `×N` 或 `另有 N 个相似版本` 计数徽章 | 与单击箭头相同，展开整组 | 再次单击箭头或任一徽章 |
| 单击子行（副本/相似版本）的箭头或徽章 | 收起整组，回到主结果列表 | —— |
| 单击 `点击展开更多（另有 N 个文件）` 行 | 展开整组全部物理位置，不回到主列表 | 再次单击箭头收起 |
| 活动主行按 `→` | 展开整组 | 活动主行按 `←` |

- **悬停展开已退役**：鼠标停留在主行不再计时、不再展开，也不再发起任何后端轻量查询。
- 展开只读取搜索结果已知的轻量副本位置列表/后端轻量查询；不能发起大量磁盘读、预览或模型工作。
- 展开状态只在 query generation 改变、切换类型 Tab、主动收起或列表重建时结束；鼠标离开不改变展开状态。
- 单击父行本身只改变选择和预览；点击箭头或徽章只展开/收起，不执行 Open。
- 子项出现时使用固定高度行，与普通结果相同的点击/右键语义，不把子项当文件预览；右键子项不会自动收起整组。
- 同一文件副本子行不显示徽章；相似版本子行显示 `相似文件` 徽章。两者处于同一展开列表，右键菜单与动作完全一致，不区分“相同”或“相似”。
- 超过可视高度时由结果区内部滚动，禁止整体抬高搜索框。

### 7.3 Settings

Settings → 搜索/结果行为：不再提供“重复文件悬停展开”与“副本悬停展开延迟”选项。展开/收起一律由单击箭头、计数徽章或“点击展开更多”行触发；`PreviewHoverDelayMs`（预览悬停更新延迟）仍保留。

---

## 8. 搜索结果右键菜单（固定动作）

### 8.1 展示和键盘

Windows 上逻辑菜单固定为：

```text
┌───────────────────────────┐
│ 打开文件                  │
│ 在文件管理器中显示        │
├───────────────────────────┤
│ 系统右键菜单…             │
│ 在此处打开终端            │
└───────────────────────────┘
```

- 鼠标右键在目标行弹出；`Shift+F10` / 菜单键在当前 Active Result 上弹出。
- 菜单不改变 SearchBox 锚点、列表宽度、右栏预览勾选状态。
- 关闭菜单（Esc/点击菜单外）恢复原有结果选择与输入焦点。
- macOS/Linux 缺少可靠完整系统文件管理器原生菜单接口时，隐藏“系统右键菜单…”这一项，其他项保留；不显示假的系统菜单。
- “系统右键菜单…”必须是**左键点击此菜单项**后调出真正的系统菜单，交给系统 Shell 后续处理；不能与 OmniRepere 自有四项菜单混淆。

### 8.2 四个动作的平台适配

| 动作 | Windows | macOS | Linux |
|---|---|---|---|
| 打开文件 | ShellExecuteEx / 系统默认关联 | NSWorkspace.open | GIO / xdg-open 等桌面默认实现 |
| 定位并选中 | **SHOpenFolderAndSelectItems**（Explorer） | **NSWorkspace.activateFileViewerSelectingURLs**（Finder） | **org.freedesktop.FileManager1.ShowItems** 优先 |
| 系统右键菜单 | Shell `IShellFolder → IContextMenu(3/2) → QueryContextMenu → TrackPopupMenuEx → InvokeCommand` | 无等价通用公开 API，隐藏 | 无跨管理器统一 API，隐藏 |
| 在此处打开终端 | 系统 shell 按 CWD 启动；可配置 Windows Terminal | Terminal.app / 用户选择 | `xdg-terminal-exec` 可用时优先，附带 fallback/custom |

跨平台细节：

1. **Reveal 必须追求“选中目标”**。在 Windows 上以 `SHOpenFolderAndSelectItems` 为主，不能用 `explorer.exe /select,...` 作为唯一主实现；Windows 对替换的第三方“默认文件管理器”不保证同等选中能力。macOS 激活 Finder；Linux 通过 D-Bus 请求当前文件管理器选中；不支持时降级为打开父目录并在诊断中记录。
2. **Windows 原生菜单**必须符合 Shell COM apartment 与菜单消息传递要求；动态子菜单/第三方 Shell Extension 的执行交给 Shell。不得在检索 UI 主线程中长时间等待第三方扩展初始化。
3. **终端 CWD**：目标是文件时设为父目录；目标是目录时设为该目录。传结构化 argv/工作目录，严禁未经转义的 shell 字符串拼接；只打开终端，不运行选中的文件。
4. 离线/缺失/无访问权限目标需要明确反馈，但 GUI 不能死等网络路径、网络权限弹窗或无响应 Shell Extension。

---

## 9. 系统托盘、启动退出与全局快捷键

### 9.1 生命周期

- 用户登录后轻量启动 `ps-gui` UI Host；后台 index/query daemon 独立运行。
- 托盘静态图标常驻，右键提供搜索、扩展搜索、设置、暂停/恢复索引、退出 GUI；仅在有待处理的错误时允许切换为静态警示图标。
- 点击“退出 GUI”仅退出 UI Host，**不得默默停止独立 daemon**。
- 隐藏搜索窗与退出程序是不同操作；隐藏态不应有持续重绘和预览 IO。

### 9.2 托盘动作

| 事件 | 行为 |
|---|---|
| 托盘主激活/左键 | 展示或收起同一个 SearchSurface 的紧凑态 |
| 托盘右键 | 打开托盘菜单 |
| 搜索 | 唤起 S0 或用户上次查询准备状态 |
| 打开完整搜索 | 同一 SearchSurface 进入 S4 扩展浏览状态 |
| 设置 | 打开 Settings 独立普通配置窗，不改变搜索行为定义 |
| 暂停/恢复索引 | 调用 daemon API，显示已确认状态 |
| 退出 OmniRepere GUI | 关闭 GUI，后台服务继续运行 |

### 9.3 热键自定义

- 默认示例 `Ctrl+Alt+Space`，如与系统冲突，必须允许用户重新绑定；默认组合不是硬编码依赖。
- Settings 采用快捷键捕获控件，显示当前组合，检测非法/保留冲突。
- 更换快捷键采用事务顺序：**先尝试注册新键 → 成功后注销旧键 → 保存配置**；失败保留旧键并提示。
- Windows 可使用 `RegisterHotKey`。macOS 遵守系统授权/键盘事件权限模型。Wayland 视实际 Portal/桌面支持情况进行注册与用户授权，不能假装所有环境完全等价。

---

## 10. Settings：统一设置逻辑

Settings 是低频管理窗口，允许沿用现有正常桌面窗口外框和左侧导航。**搜索界面禁止据此引入普通应用窗口外框。** 配置保存后对搜索浮层即时生效；Backend 相关设置通过现有 Config/Source/Index API 生效。

### 10.1 常规

- 登录时运行 GUI Host；托盘常驻。
- 唤起时：全选上次查询 / 清空查询。
- 搜索窗口失焦是否自动隐藏；默认紧凑态开启，扩展浏览态可关闭。
- 窗口主题：System / Light / Dark；Reduced Motion。
- 预览栏默认启用状态（首次默认关闭，之后记忆用户选择）。

### 10.2 快捷键

- 全局热键捕获、冲突检测、恢复默认。
- 屏幕提示当前组合及注册成功/失败状态。
- 不能因为设置页面关闭或配置保存失败失去现有注册。

### 10.3 扫描与排除目录

- 两个清晰区块：**扫描位置**、**排除位置**；系统原生 folder picker 添加路径。
- 扫描根支持启用/禁用、查看在线状态/索引阶段、移除索引来源（不删除磁盘原文件）、按需重扫。
- 排除目录支持添加/移除。基本规则 `Exclude > Include`，路径 canonicalization 与大小写遵守各自文件系统语义。
- 若用户添加的扫描子路径处于排除父路径之内，明确提示当前规则冲突；只有后端确实支持重新包含例外时才展示例外编辑，不得 UI 自行虚构能力。
- 可展示 NAS/移动卷在线状态；任何涉及远程位置的验证不得冻结 Settings UI。

### 10.4 搜索结果与预览

- `PreviewEnabledDefault`：开/关、是否记忆最后选择。
- `PreviewHoverDelayMs`：关闭 hover 更新/可调延迟；建议默认 300 ms。
- `ResultDensity`：标准或紧凑（可选，不能改成卡片/网格）。
- 预览窗口显示模式始终右栏；允许设置合理宽度范围，不能切换成列表内预览。
- 文件在系统中的打开/定位/终端偏好只在 Settings 配置，不在结果行铺满按钮。

### 10.5 索引与高级诊断

- 暂停/恢复、重扫、查看扫描/后端状态；不要把模型推理调试指标出现在主搜索浮层。
- 诊断可显示平台 capability：Reveal 选中支持情况、Native Context Menu、Terminal、Tray、Global Hotkey。
- 用户修改目录和性能策略由 daemon 按现有权限、安全约束执行，GUI 只是配置客户端。
- Settings → 高级提供“高级分析（重资源）”开关：LLM 深度语义（`l2`）、CLIP 视觉语义（`l2_clip`）、视频关键帧（`video_frames`）、concept-store（`concepts`）以及每视频 ASR 秒数（`0..3600`，0 表示关闭）。保存后必须从 `IndexStatus` 回读五项，不得只显示本地成功。
- 同一区域顶部提供“启用高级分析（总开关）”。总开关是这五项 lane 的 UI 投影：任一 lane 开启时显示为开；关闭并保存时一次性提交 `l2=false, l2_clip=false, video_frames=false, video_asr_seconds=0, concepts=false`，并停止常驻 `llama-server`。总开关关闭时逐项控件禁用，避免旧值被误认为仍会生效；重新打开后仍需再次保存才会启用。
- 高级分析只影响之后索引的文件；已有文件需要对该扫描位置执行重新扫描才会进入相应 lane。LLM/VLM lane 首次命中图片或视频关键帧时会启动本地 `llama-server` 推理进程。
- Settings → 高级新增“只在空闲时索引”开关（需求 2026-11-01 记录，契约已于同日第三次重申后定稿，**尚未实现**；实现契约见 `ADR/ADR-GOV-001-resource-governor-v1.md`）。开启：仅当“系统总 CPU”（不含 OmniRepere 自身进程树）低于 30% 时推进索引，达到或高于 30% 暂停，下一次 5 分钟探测时恢复；关闭（默认）：低于 90% 时持续索引，达到 90% 后约 6 秒内暂停。开关旁说明文字必须写明“关闭后仍会在 90% 自动暂停”，避免用户误以为关闭即无条件满载索引。
- “空闲”只按 CPU 负载判定，不引入“无键鼠输入 N 分钟”这类 OS 空闲条件；因此不需要额外的输入空闲探测。
- 该开关的 CPU 读数每 5 分钟（300 s）探测一次，禁止按维护 tick、按文件或按图片采样，以免探测本身与索引争抢 CPU；探测实现为按间隔读取一次系统累计计数器求差值，不得忙等或多点采样。现行 2 s `SignalSampler` 只用于档位切换与 ≥90% 快速暂停，单窗口两个系统调用，不属于本探测。前台查询让路与“用户操作即暂停”仍即时生效，不受该探测周期影响。保存后必须从 `IndexStatus` 回读生效值。
- 恢复判定已定稿（2026-11-01 第三次重申，Round 45）：采用“快停慢起”——停止侧保留 2 s 采样，≥90% 连续 3 个窗口（约 6 秒）后暂停；恢复侧由 300 s 探测判定，第一个读数低于 90% 即恢复。UI 文案必须写“下一次 5 分钟检测低于 90% 时恢复”，不得写“立即恢复”。原 80% 恢复带作废。
- 当前 LLM/VLM 基线为 **Qwen3.5-0.8B Q4_K_M**（`Qwen3.5-0.8B-Q4_K_M.gguf` 约 508 MB）加 `mmproj-Q8_0.gguf`（约 108 MB），合计约 616 MB 模型文件；caption 输入长边 384px、48 token、4 线程。量化档已按 ADR-MODEL-005 §6g 的同机 114 条中立查询裁决切换（Q8 与 Q4 的召回/MRR 差异均不显著，Q4 更省）。峰值 RSS 仍可能达到数百 MB 至 1 GB 量级，故默认关闭。

---

## 11. 完整键盘规范

| 键/组合 | 搜索态行为 | 约束/优先级 |
|---|---|---|
| 用户自定义 Global Hotkey | 唤起/隐藏 SearchSurface | 设置冲突时保持旧组合 |
| 普通字符 / Backspace | 直接编辑 query | 结果方向键导航后仍可输入 |
| `Ctrl/Cmd+A,C,V,X,Z` | 输入框常规编辑 | 当文本编辑焦点激活时遵守 OS 语义 |
| `↑ / ↓` | 列表上一/下一活动结果 | 活动行滚动可见；不丢搜索输入语义 |
| `PageUp / PageDown` | 结果列表翻页 | 不随便把焦点给右栏 |
| `Tab / Shift+Tab` | 六个类型依次循环/逆循环 | IME 优先；预览 checkbox 不加入类别循环 |
| `Enter` | 系统默认方式打开活动结果 | 菜单显示时 Enter 先执行菜单选中项 |
| `→ / ←` | 重复/相似组主行展开/收起 | 文本插入光标正在编辑时，先服从文本编辑；可由显式结果导航态判定 |
| `Shift+F10` / Menu | 活动结果上下文菜单 | 菜单目标明确，不误用 hover 残留 |
| `Alt+P`（建议） | 切换右侧预览 | 平台冲突时可重绑定；设置中显示实际组合 |
| `Ctrl/Cmd+L` | 搜索框聚焦并全选 query | 不改变类别与结果 |
| `Ctrl/Cmd+Enter`（建议） | 同一界面紧凑↔扩展 | 不另外创建 Full Search 窗口；实际绑定显示在 Settings |
| `Esc` | 关闭菜单/弹窗 → 返回紧凑（若从紧凑扩展）→ 隐藏 | 一次只消退一个层级 |

**避免冲突规则：**已有代码若将 `Ctrl/Cmd+Enter` 绑定到 `Reveal`，本次只需统一变更可见帮助与映射，不允许在不同搜索模式赋予它两种含义。推荐 `Reveal` 主要通过四项菜单调用；快捷键若保留旧映射必须在 Settings 清楚展示，并保证所有窗口状态一致。

- 搜索框输入焦点和结果 `active_result_id` 是两种逻辑状态；键盘上下导航不需要主动 `focus()` 到列表控件，避免用户还要再点击搜索框才能输入。
- 右栏文件预览的可访问焦点可以由 `F6` / 控件导航进入（如实现）；进入右栏以后 Tab 是控件焦点导航，返回 SearchBox 后 Tab 恢复类型切换。无障碍模式必须给用户明确可感知的焦点。

---

## 12. 鼠标、拖拽和焦点丢失

- 鼠标悬停：低对比圆角行背景高亮；不应启动全媒体解码。
- 只有 pointer 发生明显移动后 hover 才覆盖最近的键盘 Active Result。
- 单击：选中；双击：打开；右键：四项菜单；点击 chevron 或计数徽章：展开/收起重复或相似组。
- 点击 Tab：筛选；点击右侧预览复选框：横向展开/收起右栏。
- 点击窗口外：紧凑态可按设置自动隐藏；**系统右键菜单 / native Shell menu 打开期间不得因为失焦抢先销毁宿主窗口**。
- 如果实现拖拽文件到外部应用，应按 OS 平台能力提供；它属于低优先级增强，不得导致列表渲染/事件处理重写。
- 预览窗中的“打开/显示位置”按钮操作当前右栏 `result_id`，不可因 pointer 正好停在左侧别的行上而误操作。

---

## 13. 搜索任务、缓存和错误恢复

### 13.1 查询与 UI 数据流

```text
SearchBox input
  → query_generation++
  → asynchronous SearchRequest
  → first_batch (small Top-K)
  → ResultPanel pure rows
  → incremental result/refinement update
  → active_result_id + preview_enabled?
       └─ PreviewRequest(selected id, generation) → right pane only
```

- 首屏只要求轻量字段：`result_id/content_id`, `kind`, `display_name`, `path/source`, 可用时的 duplicate summary。
- “列表行只显示两行”是 UI 约束；后端更丰富的 evidence、page/slide/timestamp、EXIF 等可在右栏加载。
- 事件驱动刷新；限制内存里的结果行、预览缓存，关闭搜索界面后释放非必要大型图像/文档缓冲。

### 13.2 失败和边界

- Backend 重启：搜索框仍可输入，延迟显示 `正在连接索引服务…`，恢复后只执行最新 generation。
- Source 离线：行可显示命中元信息；Open/Reveal 明确失败原因，不阻塞整个列表。
- 用户连续打字并快速切换类型：旧响应丢弃，无旧结果闪现，无焦点丢失。
- 文件在搜索后被移动/删除：按物理目标失败处理，不默认执行任何删除或替换操作。
- 预览无法解析：右栏显示通用文件信息/失败提示，保留 Open/Reveal。
- 系统原生菜单未实现：隐藏该项；不以普通 UI 模拟其命令集。
- 高 DPI/Windows 10/11/窄屏：可以减少可见行数/右栏宽度；不能让搜索框换位置或出现 OS 标题栏。

---

## 14. 开发落地边界：已有约 80% 代码优先保留

本指南只冻结**用户可见交互**和必要的窗口宿主规则。除确认存在冲突外，原则上保留现有：

- Backend daemon、索引、查询 IPC/API、ContentIdentity 算法。
- QueryRunner、流式 Top-K、取消与 stale generation drop、visible-order freeze。
- 事件驱动循环、bounded search batch、系统热键/托盘适配、文件 Shell adapter。
- 右栏 Preview 的数据 API、解码调度、只处理当前选中的取消逻辑。
- Settings 的持久化和扫描/排除目录后台服务。

优先需要确认/修改的区域：

1. 搜索状态从两个独立页面收敛为一个 `SearchSurface` + `compact/expanded` 大小模式。
2. SearchBox 成为固定视觉锚点；清除窗口外层半透明空面板和主搜索 OS chrome。
3. ResultPanel 只保留列表渲染，不允许行内预览、Gallery 切换或局部卡片化。
3a. **新增 v1.4.2 高优先级修复：**对既有 UI 增加 `PanelGeometryController` / `FilterHold` / `ResultCommitGate`；Tab 切换时冻结当前窗口高度，异步结果更新完成再依据稳定快照算一次高度；Window Host 是唯一 resize 写者。
4. 类型行固定六项、Tab 循环，并把预览 checkbox 固定到最右侧。
5. 预览 checkbox 控制**同一窗口横向扩展及右栏**；从另一个搜索模式切换时不得丢状态。
6. 重复/相似组：单一单击展开状态与收起规则（悬停展开已退役）。
7. 搜索项右键只有四项平台化动作；Windows Shell menu 与自有四项菜单区分。
8. Window/Render Host 不自行创建 GPU context，尽可能不触碰成熟的搜索/IPC/状态机代码。

---

## 15. 验收场景与 DoD（逐项必须过）

| 编号 | 场景 | 验证步骤 | 必须观察到 |
|---|---|---|---|
| T01 | 纯搜索框 | 隐藏状态按全局热键 | 只显示 SearchBox；无背景大面板/结果空壳/系统标题栏 |
| T02 | 输入后展开 | 输入可命中的词 | 搜索框 y 不动；Tab + 列表向下出现 |
| T03 | 空查询复位 | 已有结果后 `Ctrl+A, Backspace` | 结果收起，只剩原位置搜索框 |
| T04 | Tab 类别 | 连续 8 次 Tab | 按六类循环，不误跳到复选框；IME 组合态正常 |
| T05 | 列表恒定 | 选图片、视频、文档结果 | 左侧都为图标/文件名/路径纯列表，无嵌入预览 |
| T06 | 开启预览 | 勾选右上复选框 | 整体变宽；右栏出现；顶部搜索框保持同样高度/圆角和锚点 |
| T07 | 关闭预览 | 取消勾选 | 右栏消失；窗口收窄；当前选中行和 query 不变 |
| T08 | 预览切换 | 键盘快速上下扫 20 条 | 右栏只对应最后有效活动项，过期请求不覆盖 |
| T09 | 键鼠抢焦点 | 用下键选第 3 行且鼠标静止第 1 行 | 第 3 行仍为活动项；鼠标真正移动后才切换 |
| T10 | 空命中 | 输入不存在的关键词 | 简短“无结果”，无巨大空白面板 |
| T11 | 重复组单击展开 | 单击含 ×4 主行的箭头或 ×4 徽章 | 展开全部物理副本；鼠标移开仍保持展开 |
| T12 | 单击收起 | 展开后再单击箭头或徽章 | 整组收起；选中项与 query 不变 |
| T13 | 悬停不展开 | 鼠标悬停在 ×4 主行超过 2 秒 | 不展开；无延迟计时、无后台查询 |
| T13a | 展开更多行 | 单击“点击展开更多（另有 N 个文件）” | 整组全部位置展开，不回到主列表 |
| T13b | 相似版本组 | 单击含重复与相似成员的组箭头 | 同一列表展示全部；相似子行带 `相似文件` 徽章；右键动作与副本一致 |
| T14 | 右键 | 任一有本地文件的结果上右键 | Win 四项菜单；macOS/Linux 按 capability 隐藏系统菜单项 |
| T15 | Reveal Select | Win/mac/Linux 执行定位 | 优先打开默认/系统文件管理器并选中目标；Linux 不支持时打开父目录 |
| T16 | System Menu | Windows 点击“系统右键菜单…” | 系统 Shell 菜单接管交互，第三方扩展不阻塞搜索主线程 |
| T17 | Terminal | 文件或目录上执行该动作 | 打开可用终端，CWD 正确，路径空格/特殊字符安全 |
| T18 | 紧凑/扩展一致 | 从托盘进入扩展、从紧凑进入扩展 | 同一搜索框/同一列表/同一 Tab/同一预览开关；不切成另一套 GUI |
| T19 | Settings 热键 | 尝试绑定冲突组合 | 旧热键仍可用，配置不损坏 |
| T20 | Settings 索引 | 添加扫描根和排除目录 | Backend 接收配置；不删除原文件；UI 不冻结 |
| T21 | Hidden idle | 隐藏 30 分钟后复测 | 无持续 UI 绘制/IO/视频预览；热键仍及时响应 |
| T22 | Win10/11 | 双系统比较结果 | 圆角/阴影按平台降级；没有额外应用外框；全部功能可用 |
| T23 | 多显示器 | 切活动屏、缩放 DPI | SearchBox 与 ResultPanel 位于同一屏且不跳动 |
| T24 | 无障碍 | 键盘全程与 Screen Reader | 控件语义明确、焦点可恢复、动态结果公告节流 |
| T25 | 首次平滑下拉 | 输入有 3 条结果的 query | 结果区自搜索框下缘 100–140ms 逐渐生长；无突现空白大框 |
| T26 | 双向高度变化 | 结果分别变为 8→2→6→0 条 | 始终平滑伸缩；`0` 条显示明确无结果态，清空 query 则只剩搜索框 |
| T27 | 高频流式更新 | 连续多个 SearchBatch 改变数量 | 从当前高度趋近最新目标，不闪回、不反复弹跳；首批文本不延迟 |
| T28 | Tab 与重复组伸缩 | 连续 Tab 筛选，展开/折叠 ×4 组 | 外层有空间则平滑伸缩；达高度上限后内部滚动，输入框不移动 |
| T29 | Reduced Motion / idle | 打开减少动画后重复 T25–T28，再隐藏 30 分钟 | 直接切换无过渡；动画完成后无持续 repaint、无应用侧 GPU context |
| T30 | Tab 切换不闪零高度 | 已有 7 条，快速切文档→图片（新结果尚未返回） | Tab 高亮先变；旧行立即不可点击；**面板高度保持不变**；不显示单搜索框 |
| T31 | 快速 Tab Burst | 150ms 内连续切六类，最后停在音频 | 只请求/提交最新有效 filter；原生窗口无来回伸缩；稳定后最多一次收缩 |
| T32 | Pending 与 EmptyConfirmed | 切到新类型，模拟 250ms 延迟后返回 0 条 | 250ms 内维持稳定等待区；明确无结果后显示 1 行消息，再受控收缩；从不缩成只有搜索框 |
| T33 | 流式 Lexical→Fused | 首批 2 条，后续 8 条，最后 4 条 | 文字与排名可更新（遵守冻结规则）；窗口不随每批 2→8→4 抽动 |
| T34 | 旧响应覆盖 | 切图片→文档，图片的旧 batch 后到 | 旧批次既不能覆盖行、不能改选中、也不能改几何尺寸 |
| T35 | 几何反馈循环 | 记录 UI layout 尺寸、OS resize 及 WindowHost 命令 | `layout→resize→layout` 不形成循环；相同物理高度不得重复发送 |
| T36 | 绘制无白闪 | 录制 Tab 切换的窗口帧并跟踪 Win32 消息 | 无全窗白色背景帧或未完成渲染的底色；WM_ERASEBKGND/WM_PAINT 协调正常 |
| T37 | DPI 与尺寸舍入 | Win10/Win11 100%/125%/150% 缩放、两屏往返 | 搜索框 top-y 不漂移，几何无相邻 ±1px 无限振荡 |
| T38 | 窗口 resize 降级 | 模拟低性能 CPU、远程桌面、基础渲染回退 | Tab 切换时必要的一次 resize 可替代逐帧 resize，结果仍稳定、无闪烁 |
| T39 | 列表命中测试 | 面板增高/缩低过程中鼠标点底部 | 被裁剪未显示的结果不可点击；可见结果定位准确 |
| T40 | 预览异步不影响高度 | 连续按 ↑↓ 切 20 个不同类型对象 | Preview 的加载/失败不能触发列表外窗高度或搜索框跳动 |
| T41 | 明确清空仍能收起 | 非空 query 切 Tab 后立即全选清空 | 搜索结果不可交互，平滑收回单搜索框；旧 filter 请求不得重新展开 |
| T42 | 持续资源与频率 | 完成动画后空闲 1min、隐藏 30min，跟踪 CPU/repaint/native resize | 完成后 0 动画 tick、0 无意义窗口尺寸提交；隐藏时无持续绘制与 IO |


---

## 16. 与旧设计文档的差异对齐（禁止漏改）

| 旧文档/旧效果存在的描述 | 本指南最终规范 | 开发行动 |
|---|---|---|
| Quick Search / Full Search 两套窗口与搜索框 | 单 `SearchSurface`，仅 compact/expanded 浏览态 | 合并可见交互，复用后台层 |
| Full Search 添加默认系统窗口外框 | 搜索表面始终无 OS chrome；Settings 才可有 | 移除搜索窗口外框 |
| 空查询展示 Recent/推荐 | 空查询**绝对只有搜索框** | 不渲染零输入结果面板 |
| 搜索结果可切 Gallery/卡片或行内 preview | **永远纯列表** | 关闭/移除这类可见模式 |
| 右栏预览默认常驻或由结果列表隐式选择 | 顶部最右 `预览` checkbox 显式控制 | 绑定统一布尔状态 |
| 预览开关变化后搜索栏跳动 | 搜索栏 y/中心锚点不变，只允许宽度跟随 | 改窗口 sizing / anchoring |
| 类型过滤五项 | 固定六项：包含**其他** | 统一类型映射与 Tab 循环 |
| Preview 可以弹独立 Quick Look | 内容预览只在右栏 | 移除独立预览呈现入口 |
| Query 使用排序选择器 | 始终相关性默认，不出排序控件 | 移除主界面排序 UI |
| 快捷键含混（Ctrl+Enter 的多种语义） | 一个组合只对应一个动作，全模式相同 | 在现有快捷键 registry 中统一 |
| 默认 GUI GPU context 可存在 | 应用侧 GPU-free，保留 OS compositor | 只集中修改 Render Host |
| v1.4.2 的“重复项 hover 1000 ms 自动展开” | 单击展开/收起，悬停展开退役 | 移除 hover 计时器、设置项与相关延迟读写 |

**最后判定规则：**任何效果图与本指南矛盾，以本指南为准；任何与本指南不一致的早期截图都不得作为当前开发验收依据。本次配套图片已经剔除明确不合格的旧 Full Search/混合预览版本。

---

## 17. 实现参考字段（只建议对齐，不要求重写 Backend）

```text
SearchSurfaceState {
  visible: bool,
  layout_mode: Compact | Expanded,
  query: string,
  query_generation: u64,
  active_tab: All | Document | Image | Video | Audio | Other,
  preview_enabled: bool,
  active_result_id: Option<ResultId>,
  selected_physical_location_id: Option<LocationId>,
  list_scroll_anchor: Option<ResultId>,
  duplicate_group_expansion: Map<ContentId, Collapsed | Expanded>,
  popup: None | AppContextMenu | NativeShellContextMenu,
}

Preferences {
  hotkey,
  query_reopen_policy: SelectPrevious | Clear,
  preview_enabled_default,
  remember_preview_toggle,
  preview_hover_delay_ms,
  search_hide_on_blur,
  reduce_motion,
  scan_roots,
  excluded_roots,
  terminal_preference,
}
```

上述字段是 UI state 语义合同示意，允许映射到现有 Rust/IPC 类型。Backend 已持有的配置应保留为 Backend 真相源；UI 端只存可恢复的 transient view state，不复制后端权威目录状态。

---

**修订记录：v1.4.2 补充第 2.4.2–2.4.7 节的 FilterHold/GeometryController/原子提交/Win32 去闪烁机制及 T30–T42 验收，覆盖 v1.4.1 中“结果数量变化即改变窗口尺寸”的简化解释；v1.4.1 其他交互和原 8 张效果图均保留。v1.4.1 曾新增 T25–T29，v1.4 主体交互不变。**

---


## 18. v1.4.2 的工程依据与验证范围

本节区分资料所证明的 API 行为、业界已出现的相似现象和本项目推荐的实施策略。**没有当前新版源码/Windows 实际录屏或 ETW Trace，不能认定某一条是你的实际故障根因。**

| 来源 | 可以证实的事实 | 对本项目的应用 |
|---|---|---|
| Microsoft `SetWindowPos` | 调整原生窗口会改变窗口尺寸；`SWP_NOREDRAW` 禁止系统重绘且要求应用自己重绘；`SWP_NOCOPYBITS` 会丢弃客户区旧像素 | 禁止无脑打开 NOREDRAW/NOCOPYBITS；窗口尺寸由单一 Host 且去重后提交 |
| Microsoft `Resized Windows` | 系统对 resize 失效区域进行处理；`CS_HREDRAW/CS_VREDRAW` 可导致整个 client 重绘 | 核查窗口类背景擦除与全窗 invalidation，避免每次小幅 resize 全白刷一遍 |
| Microsoft `WM_ERASEBKGND` | 窗口尺寸变化时可能先发送背景擦除消息；DefWindowProc 可用窗口类背景画刷擦除 | 只在应用确实完全绘制窗口背景时使用自绘/双缓冲，避免默认白底闪烁 |
| winit `Window::request_redraw` | 提供按需、配合系统事件的重绘队列；Windows 下与 WM_PAINT 关联 | 动画活跃时请求短时重绘，静止时不维持固定帧率 |
| egui Discussion `#4329` | 社区记录了动态按 `ctx.used_size()` 回写 `InnerSize` 导致窗口在尺寸间闪烁的现象 | 如果当前代码仍使用 egui/eframe，重点审计自适应布局反馈回路 |
| Microsoft Windows 11 Rounded Corners | Windows 11 可使用 `DWMWA_WINDOW_CORNER_PREFERENCE` 等圆角控制，兼容支持从 Build 22000 开始 | Windows 10 不假定存在同一 DWM 圆角 API，软件绘制降级保持外观 |

参考链接（权威或原始讨论）：

- https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos
- https://learn.microsoft.com/en-us/windows/win32/gdi/resized-windows
- https://learn.microsoft.com/en-us/windows/win32/winmsg/wm-erasebkgnd
- https://docs.rs/winit/latest/winit/window/struct.Window.html
- https://github.com/emilk/egui/discussions/4329
- https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-rounded-corners

建议诊断日志最小字段：

```text
monotonic_timestamp_ms, reason, query_generation, active_filter,
search_status, visible_rows, content_snapshot_id,
current_height_dp, target_height_dp, os_height_px, dpi_scale,
geometry_phase, native_resize_call_count, paint_count,
active_result_id, latest_pending_request_id
```

**交付范围声明：**本版完成文档与效果图打包，未提供已编译补丁，未对最新 Windows 10/11 当前 GUI 代码进行运行测试。所有建议参数应先做 T30–T42；必要时保留“Tab 几何冻结 + 最终一次 native resize”的安全回退。原搜索效果图画的是稳定终态，不能展示 100ms 动画帧序列，故不重新生成与现有风格不一致的截图。

---

**文档终止。**
