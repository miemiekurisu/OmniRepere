# OmniRepere GUI 唯一权威设计文档

**文档版本：v1.3**  
**日期：2026-09-30**  
**状态：GUI 产品与交互设计唯一权威基线（Authoritative，替代 v1.0 / v1.1 / v1.2）**  
**适用范围：Windows / macOS / Linux Desktop**  
**不包含：具体 GUI 框架选型、具体 CPU/原生 2D 绘制后端选型细节、业务后端算法实现**


> **v1.3 核心修订：** 本版严格以 v1.2 为底稿做最小变更，仅修正前端渲染/资源模型：OmniRepere GUI 冻结为 **GPU-free application frontend**，应用自身不创建或持有 GPU 图形上下文、Device、Surface、VRAM 资源，也不以 OpenGL / Direct3D / Vulkan / Metal / WebGPU 等 GPU API 作为 GUI 运行前提。操作系统桌面合成器是否使用硬件加速属于系统行为，不计入 OmniRepere 前端依赖。除与该约束直接冲突的术语和验收项外，v1.2 的功能、布局、交互、跨平台动作、快捷键、托盘、重复聚合、Settings 与 Full Search 设计全部保持不变。

> **2026-10-11 架构修正（当前实现权威）：** 产品不再提供独立 Full Search OS 窗口作为第二个搜索入口。Quick Search 是唯一用户入口；深度/高级检索能力归入 Quick Search 的可热键唤起高级模式或附属面板。本文后文将 Full Search 描述为独立窗口的历史段落，凡与本修正冲突时，以本修正为准。

---

## 0. 文档地位与规范词

本文档定义 OmniRepere 桌面 GUI 的产品功能、信息架构、交互行为、视觉层级、性能体验、资源约束和验收标准。

后续任何原型、GUI 代码、交互改动、视觉稿、前后端协议字段，如与本文档冲突，以本文档为准；确需修改时，先更新本文档并记录版本变更。

规范词：

- **MUST / 必须**：发布版本必须满足。
- **MUST NOT / 禁止**：发布版本不得出现。
- **SHOULD / 应当**：默认实现，只有明确证据时才允许偏离。
- **MAY / 可选**：允许实现，不构成核心验收条件。

本文档继承后端 v1.3 的既有约束：GUI 与 Backend 分离；GUI 可随时退出/重启；搜索结果以流式 Top-K 返回；首屏结果不得依赖 SQLite 复杂 enrich；ContentIdentity 用于结果折叠；OCR、视频解码、ASR、重视觉模型不得阻塞第一屏。

---

# 1. 产品定位

OmniRepere 的 GUI 不是传统文件管理器，也不是聊天机器人界面。

它的核心任务是：

> **让用户在忘记文件名、路径、格式、时间，甚至只记得内容片段或视觉语义时，仍能以接近“想到即得到”的速度找到个人电脑上的信息。**

它搜索的对象包括：

- 文件名、路径、标题、元数据；
- 文档正文、表格、幻灯片、PDF/OFD；
- OCR 文本；
- 图片语义与视觉对象；
- 视频场景、字幕、ASR；
- 音频 ASR；
- 网页、书签、笔记；
- 收藏、标签、集合；
- 重复内容、相近版本、跨格式内容关系。

因此 GUI 必须同时支持两类行为：

1. **直接检索（Search）**：知道一些关键字或语义，直接命中目标。
2. **上下文定向（Orienteering）**：只记得大概位置、时间、项目、相关文件或相邻内容，通过小步缩小范围找到目标。

默认入口永远优先直接检索；上下文定向从搜索结果自然展开，禁止把主界面退化成传统文件树。

---

# 2. 设计目标优先级

产品设计优先级严格如下：

1. **瞬时响应感**
2. **搜索质量与目标可识别性**
3. **最少操作步骤**
4. **低认知负担**
5. **低 CPU / RAM / IO 占用，应用自身无 GPU 依赖**
6. **跨模态结果的一致体验**
7. **高级能力可发现但不干扰普通用户**
8. **视觉美观与品牌表达**

视觉效果不得以额外图形运行时、频繁动画、全量缩略图解码或持续轮询为代价。圆角、阴影、Tab、Hover 和短时展开动效必须能由轻量 CPU/原生 2D 绘制完成。

---

# 3. UX 研究结论转化为产品原则

## 3.1 响应时间是交互质量的一部分

OmniRepere 将 100 ms 以内视为“用户主观上的直接操控区间”。所有主路径必须围绕这一目标设计。

因此：

- 热键后必须立即出现可输入窗口；
- 输入后先返回可用结果，再补充高成本信息；
- 用户不能为了“等语义模型完成”而看空白界面；
- Loading 指示不得比结果更早、更显眼；
- 若操作可在 100~120 ms 内完成，原则上不显示 Spinner。

## 3.2 增量搜索是默认交互

用户每次输入都应得到反馈，使其能够：

- 少打字；
- 观察结果是否已出现；
- 根据结果调整词语；
- 及时发现拼写错误；
- 用最少信息逐步收敛。

OmniRepere MUST 支持 search-as-you-type。

## 3.3 个人文件检索需要“上下文”

个人文件检索中，用户经常只记得：

- 大概在哪个目录；
- 和哪个文件一起出现；
- 最近是否打开过；
- 大概是哪一周/哪一年；
- 属于哪个项目；
- 看起来和哪张图/哪份报告相似。

因此每个结果 MUST 可自然进入局部上下文，而无需重新打开独立的文件管理器进行长路径导航。

## 3.4 Quick Search 的零输入必须绝对克制

全局快捷键唤起 Quick Search 时，用户的唯一意图应被视为“准备输入”。因此 Quick Search 的零输入状态 **MUST 只显示搜索框**：

- 不显示 Recent；
- 不显示 Frequent；
- 不显示推荐文件；
- 不显示最近查询；
- 不显示索引进度；
- 不提前显示类型 Tab；
- 不创建结果列表空壳。

Recent / Frequent / Pinned / Continue 仍可作为 Full Search / Library 的重访能力，但不得进入 Launcher 的零输入首屏。

这样可以同时获得：

1. 最低视觉噪声；
2. 最短键盘路径；
3. 最低首帧布局和绘制成本；
4. 明确的“快捷键 → 输入”心智模型。

# 4. GUI 硬性能与资源预算

以下为产品目标，最终以固定硬件 Benchmark 验收。

| 指标 | 目标 | 硬性要求 |
|---|---:|---:|
| 热键 → Launcher 可见 | p50 ≤ 35 ms | p95 ≤ 80 ms |
| 输入按键 → UI 接收并重绘输入 | ≤ 16 ms | p95 ≤ 33 ms |
| query → 第一批可用结果 | p50 ≤ 30 ms | p95 ≤ 60 ms，p99 ≤ 100 ms |
| 第一批 → 首条 evidence/snippet 可见 | ≤ 80 ms 目标 | 不得阻塞第一批 |
| 选中结果 → 轻量 Preview | ≤ 100 ms 目标 | 慢时异步，不阻塞键盘 |
| 隐藏/空闲 GUI CPU | 接近 0% | 禁止固定帧率重绘 |
| 隐藏 GUI 持续磁盘 IO | 0 | 状态事件除外 |
| GUI 私有内存 | 目标 ≤ 40 MB | 常态应 ≤ 80 MB，不含后端索引 mmap |
| Launcher decoded thumbnail cache | ≤ 32 MB | LRU、有上限 |
| Full Search decoded thumbnail cache | ≤ 64 MB | LRU、有上限 |

说明：

- GUI 内存预算指 GUI 自身，不包括 daemon、搜索索引 mmap、模型权重。
- UI 禁止用 60 FPS 常驻动画维持“现代感”。
- GUI 应用进程 MUST NOT 初始化或持有应用侧 GPU 图形上下文、Device、Surface 或显存缓存；系统桌面合成器的硬件加速不属于 OmniRepere 前端依赖。
- 所有缓存必须有上限和淘汰策略。

## 4.1 GPU-free 应用前端硬约束

该约束用于定义 **OmniRepere 自身进程** 的实现边界，不试图控制 Windows DWM、macOS WindowServer、Wayland/X11 compositor 等操作系统桌面合成行为。

发布版 GUI MUST：

- 使用 CPU 软件栅格或操作系统原生 2D 绘制路径完成搜索框、文字、图标、圆角、边框、阴影、列表、Tab、Hover 与短时 clip/height 展开；
- 在没有可用独立 GPU、GPU 驱动异常或图形加速被系统禁用时，核心 Launcher / Full Search 仍可正常启动和使用；
- 将图片、关键帧、PDF 页等预览视为 **CPU 内存中的 bounded decoded bitmap / preview buffer**，继续遵守本章既有缓存预算；
- 保持事件驱动绘制：静止时无 repaint loop，隐藏时不执行 UI 绘制；
- 将所有图形资源生命周期限制在 UI 可见/需要范围内，关闭 Preview、Gallery 或窗口后可回收对应位图和解码缓存。

发布版 GUI MUST NOT：

- 创建 OpenGL / Direct3D / Vulkan / Metal / WebGPU 图形上下文、Device、Queue、SwapChain/Surface 作为 OmniRepere GUI 的绘制路径；
- 依赖 `wgpu`、`glow` 或等价 GPU renderer 才能启动主界面；
- 为 Launcher/Full Search 建立应用侧 VRAM 预算或纹理常驻策略；
- 因为圆角、阴影、简单过渡动画而引入独立 GPU 渲染运行时。

允许：操作系统自己的窗口合成器、字体系统、系统文件预览组件或外部默认播放器在系统内部使用硬件加速。该行为由操作系统/外部程序管理，不改变 OmniRepere GUI 的 GPU-free 应用架构。

---

# 5. 总体产品结构

OmniRepere 采用 **双入口、单搜索模型**：

```text
Global Hotkey
    │
    ▼
Quick Search / Launcher
    │
    ├── Enter / Open
    ├── Space / Quick Preview
    ├── Action Panel
    └── Expand → Full Search
                    │
                    ├── Filter / Facet
                    ├── Full Preview / Inspector
                    ├── Context navigation
                    ├── Version / Duplicate details
                    └── Library / Sources / Settings
```

两个窗口共享：

- 同一查询语义；
- 同一结果 ID；
- 同一排序；
- 同一 ContentIdentity；
- 同一 Action 模型；
- 同一 Preview API。

禁止维护两套搜索逻辑。

## 5.1 四层能力模型

OmniRepere 的完整功能不平铺在主界面，而按用户意图逐层展开：

```text
L0  Instant Search
    输入 → 第一批结果 → 打开

L1  Inspect / Act
    Quick Look / Matches / Info / Action Panel

L2  Refine / Explore
    Facets / Advanced Builder / Context Lens / Related / Versions / Timeline

L3  Organize / Reuse
    Saved Search / Smart Collection / File Buffer / Tags / Notes / Search Sessions
```

强制原则：

- L0 MUST 永远最轻，功能扩展不得增加其同步依赖。
- L1 仅对当前选择加载。
- L2 仅在用户显式打开面板、切换视图或执行探索动作后加载。
- L3 使用持久化轻量状态；不得在每次 Launcher 唤起时全量加载。
- 任何 L2/L3 功能关闭后，其解码器、位图/预览缓存、大对象和查询任务 MUST 可释放。

这套分层用于解决“功能丰富”和“极低资源”之间的冲突：**功能数量可以很多，常驻活动能力必须很少。**

---

# 6. 一级窗口体系

## 6.1 Quick Search / Launcher（核心入口）

Quick Search 是 OmniRepere 最重要的产品表面。

正常状态下它完全隐藏。用户按下全局快捷键后，只出现一个圆角搜索框；输入形成有效 query 后，类型 Tab 与结果区域才从搜索框底部向下展开。

```text
Hidden
  ↓ Global Hotkey
Search Box Only
  ↓ query != empty
Searching
  ↓ FIRST BATCH / no-result state
Tabs + Scrollable Results
```

推荐逻辑尺寸：

```text
搜索框宽度         720~760 dp
搜索框高度          54~58 dp
外层圆角             16 dp
结果行高             58~62 dp
最多可见结果           7~8 行
最大整体高度        550~620 dp
```

窗口默认位于当前主显示器水平居中、垂直约 20%~25% 位置；多显示器下优先出现在当前活动窗口所在显示器。

Quick Search MUST：

- 没有传统标题栏；
- 搜索框始终为主焦点；
- Esc 隐藏；
- 可全键盘操作；
- 不显示永久 Preview、Sidebar、复杂 toolbar；
- 不预先申请/绘制最大结果面板；
- 不因功能扩展引入额外常驻轮询。

## 6.2 Full Search（深度检索窗口）

用于复杂查询、大量结果比较、Preview、Advanced Refine、Gallery、Timeline、Search Sessions、Context Lens、版本关系与批处理。

推荐默认尺寸：

```text
1180 × 760 dp
最小 960 × 640 dp
```

Full Search 承担复杂功能，不得反向污染 Quick Search。

## 6.3 Settings

Settings 是低频管理界面，负责：

- 全局快捷键；
- 搜索行为；
- Duplicate hover 行为；
- 扫描目录；
- 排除目录；
- 索引/性能；
- 终端偏好；
- 外观；
- 隐私与诊断。

## 6.4 Onboarding

仅首次运行或没有扫描位置时出现。

## 6.5 Tray / Menu Bar 常驻入口

桌面版正式产品 MUST 常驻轻量托盘/菜单栏入口：

```text
personal-searchd   常驻 Backend
ps-gui             轻量 Desktop Host
  ├─ Tray / Menu Bar item
  ├─ Global hotkey listener
  └─ Hidden Launcher window
```

Launcher 隐藏时：

```text
no repaint
no query
no preview
no thumbnail decode
no animation
no periodic disk IO
```

托盘只允许静态状态图标，禁止常驻旋转/呼吸动画。

---

# 7. Quick Search 详细设计

## 7.1 零输入：只有搜索框

快捷键唤起：

```text
              ╭──────────────────────────────────────────╮
              │ 🔎  搜索电脑上的任何内容…               │
              ╰──────────────────────────────────────────╯
```

此时不显示 Tab、结果区、Recent、状态栏或快捷键提示。

## 7.2 输入后“卷轴式生长”

用户输入第一个有效字符后立即发起查询，但窗口仍不创建空白大面板。

FIRST BATCH 到达后：

```text
              ╭──────────────────────────────────────────╮
              │ 🔎  年度风险报告                         │
              ├──────────────────────────────────────────┤
              │  全部   文档   图片   视频   音频        │
              ├──────────────────────────────────────────┤
              │  Result 1                                │
              │  Result 2                                │
              │  Result 3                                │
              ╰──────────────────────────────────────────╯
```

结果区域从搜索框底部向下 clip-reveal，窗口高度按当前可见结果数增长；达到最大高度后改为结果区滚动。

动画基线：

```text
100~140 ms
ease-out
只动画 container height / clip
```

禁止逐条飞入、scale、blur、弹簧动画。Reduced Motion 下直接展开。

## 7.3 类型过滤 Tab

结果出现后，在搜索框下显示固定五项：

```text
全部   文档   图片   视频   音频
```

设计要求：

- Tab 高约 30 dp；
- 圆角约 8 dp；
- 选中底色低对比；
- 不显示精确结果数量；
- 不因 streaming result 动态增删 Tab；
- 鼠标单击与 `Ctrl/⌘+1..5` 均可切换。

## 7.4 单焦点心智模型

用户打开 Launcher 后只需要做一件事：输入。

MUST NOT：

- 首屏出现目录树；
- 首屏出现复杂按钮；
- 自动打开大 Preview；
- 显示 OCR / ASR / vector 等技术名词；
- 让用户先选择搜索模式。

## 7.5 输入替换行为

默认：

- 每次快捷键唤起后 query 全选，直接打字覆盖；
- Settings 可改成“每次唤起自动清空”；
- Esc 关闭临时层；无临时层时隐藏 Launcher；
- 继续输入永远回到 query，而无需手工重新点击搜索框。

---

# 8. 搜索输入设计

## 8.1 统一输入框

用户不需要区分：

- keyword；
- filename；
- natural language；
- path；
- semantic query。

Query Analyzer 决定后端路径。

## 8.2 支持的表达方式

### 普通输入

```text
宠物险 欺诈
```

### 自然语言

```text
去年上海拍的猫
包含摩托车追逐场景的电影
我去年做的宠物险汇报
```

### 高级语法

高级用户 MAY 使用：

```text
kind:pdf
path:research
after:2026-01-01
before:2026-06-30
tag:work
ext:pptx
```

高级语法不能成为普通用户必须学习的能力。

## 8.3 Filter Chips

系统识别出明确结构化条件后，在输入框下方形成 Chips：

```text
[图片 ×] [2025 ×] [上海 ×]
```

Chip：

- 单击可编辑；
- × 可移除；
- 删除 query 中对应条件后同步消失；
- 不改变原始用户文本的可读性。

## 8.4 IME / CJK

必须正确处理中文、日文、韩文输入法：

- IME composition 未提交时，不得对每个候选变化触发重语义查询；
- 可对已提交部分执行 lexical；
- composition commit 后立即创建新 query generation；
- UI 不得因候选窗口变化而丢焦点。

## 8.5 Search-as-you-type 策略

分层触发：

```text
每次有效字符变化
    → 立即 lexical / prefix / exact query
    → cancel stale request

query 稳定短暂停顿 / analyzer 判定需要
    → semantic ANN
    → async refinement
```

语义阶段不允许拖慢 lexical 第一批。

---

# 9. 结果流与稳定性

这是 OmniRepere 商业体验的关键规则。

## 9.1 流式阶段

GUI 必须理解至少四类状态：

```text
A. first_batch
B. evidence/snippet enrich
C. semantic merge
D. refinement complete
```

用户只看到“结果逐渐完善”，无需理解阶段名。

## 9.2 禁止跳动式排序

语义精排产生新分数时：

- 用户尚未与结果区交互：允许短时间内有限重排；
- 用户已经移动键盘选择、滚动或把鼠标移入结果区：**锁定当前可视区域顺序**；
- 选中的 `result_id` 必须保持选中；
- 不允许用户准备点击时结果突然移动到另一位置。

推荐策略：

```text
first batch 出现
→ 150 ms 内允许最多有限重排
→ 一旦发生用户 interaction，visible-order freeze
→ 新 query generation 才解除
```

后台新 ranking 仍可保存，用于后续分页或下一次打开。

## 9.3 行高必须稳定

List View 结果行采用固定或有限几档高度。

Snippet 晚到时：

- 初始即预留 snippet 行；
- 文本补入时禁止导致整页高度变化；
- 版本 badge 晚到也不得改变主要布局。

## 9.4 旧请求禁止覆盖新请求

每个 query generation 都有唯一 request_id。

GUI MUST 丢弃：

- 旧 query 的 SearchBatch；
- 旧 query 的 Preview；
- 旧 query 的 semantic refine；
- 旧选中项的 thumbnail decode。

---

# 10. 统一结果流

默认结果列表混合展示：

- 文档；
- PDF；
- 图片；
- 视频；
- 音频；
- 网页；
- Notes / Bookmarks；
- 文件夹。

用户不需要预先知道目标类型。

类型按钮是过滤器，默认状态为“全部”。

MUST NOT 把不同类型强制分成多个固定分区，避免用户为了找一个未知格式的内容在多个区域间扫描。

---

# 11. Result Card 标准结构

每条结果由以下层级组成：

```text
[Identity]  Primary title
            Match Evidence / Snippet
            Location / Source
            Metadata + Relationship badges
```

## 11.1 第一行：身份

必须包括：

- 类型图标或缩略图；
- 主标题/文件名；
- 必要时显示扩展名。

标题优先：

```text
文档内部标题 > 有意义 display title > filename
```

但若内部标题与文件名差异很大，副信息中保留文件名。

## 11.2 第二行：Match Evidence

这是 OmniRepere 区别于普通文件搜索的核心 UI。

用户应该立即知道：

> “为什么这个结果会出现？”

证据类型包括：

- 文件名；
- 路径；
- 标题；
- 正文；
- OCR；
- 字幕 / ASR；
- 图片内容；
- 视频画面；
- 标签；
- 笔记；
- 收藏/使用关系；
- 语义相关。

显示示例：

```text
正文 · “…年度项目超过 250 个，追回金额……”
```

```text
图片内容 · 海边 / 摩托车 / 黄昏
```

```text
视频字幕 · 18:42 “…下面介绍宠物险反欺诈模型…”
```

## 11.3 第三行：位置和元数据

优先显示有助于识别目标的信息：

```text
路径 / Source · 修改时间 · 大小
```

路径需做中间省略：

```text
D:\Work\…\Gartner\Submission
```

鼠标悬停或详情中显示完整路径。

## 11.4 数值相关度

普通 GUI MUST NOT 显示：

- BM25 数值；
- cosine；
- RRF；
- embedding similarity percentage；
- “92% AI confidence”一类容易误导的数字。

仅 Diagnostics/Developer Mode 可显示内部 score。

---

# 12. 各内容类型结果卡片

## 12.1 普通文件/文档

```text
[DOC] Gartner参赛材料最终版.docx
   正文 · “…年度项目超过250个……”
   Work / Gartner / Submission · 2.8 MB · 2026-05-17
   4 个相关版本
```

## 12.2 PDF / OFD

需优先显示命中页：

```text
[PDF] 监管处罚案例汇编.pdf
   第 17 页 · “…保险中介机构……”
   Research / Regulation · 12.4 MB
```

## 12.3 图片

List View 使用小型缓存缩略图；Gallery View 使用较大缩略图。

```text
[thumb] IMG_8842.JPG
        图片内容 · 海边 / 夕阳 / 摩托车
        Photos / 2025 / Thailand · 4032×3024
```

OCR 命中优先于泛化视觉标签时：

```text
图片文字 · “Annual Review 2026”
```

## 12.4 视频

首屏禁止解码视频。

使用离线关键帧/缓存缩略图：

```text
[frame 18:42] project_review.mp4
              字幕 · “…宠物险反欺诈模型…”
              1080p · 42:18
```

若命中来自视觉场景：

```text
画面 · 摩托车 / 夜间街道 / 追逐
```

## 12.5 音频

首屏不生成波形。

```text
[AUD] meeting.m4a
   转写 · 12:08 “…风险规则下一版……”
   48:22 · 2026-08-11
```

## 12.6 网页/书签/笔记

展示：

- 标题；
- 域名/来源；
- snippet；
- 保存时间/修改时间。

---

# 13. ContentIdentity、重复与版本

## 13.1 默认聚合

同一逻辑内容存在多个物理位置时，主结果默认只占一条；Exact duplicate 和 Version family 必须分开。

```text
📄 report.docx                                  ×4  ›
```

其中 `×4` 表示相同内容存在 4 个物理位置；右侧 `›` 为聚合展开箭头。

## 13.2 Hover 自动展开只适用于 Exact Duplicate

鼠标稳定悬停在有 Exact Duplicate 的主结果上达到阈值后，可以自动展开物理位置子列表：

```text
📄 report.docx                                  ×4  ⌄
   ├─ D:\Work\report.docx
   ├─ D:\Backup\report.docx
   ├─ E:\Archive\report.docx
   └─ NAS:\Backup\report.docx
```

历史版本、语义相似文件、跨格式相关内容 **MUST NOT** 因 hover 自动展开。

默认阈值：`1000 ms`。

Settings → Search → Duplicate results 提供：

```text
关闭
0.5 秒
1.0 秒（默认）
1.5 秒
2.0 秒
自定义 500~3000 ms
```

## 13.3 Hover 与 Manual 两种状态

`HoverExpanded`：临时状态；鼠标离开整个主行 + 子列表约 300 ms 后折叠。

`PinnedExpanded`：用户点击右侧箭头或按 `Right Arrow` 后进入；鼠标离开不折叠，再次点击或 `Left Arrow` 才关闭。

手动箭头永远可用，即使自动展开设置为关闭。

## 13.4 防误触条件

Hover timer 只有同时满足以下条件才继续：

```text
pointer remains inside row
query_generation unchanged
result list not scrolling
no mouse button pressed
window focused
result identity unchanged
```

滚轮、拖动、query 变化、窗口失焦立即取消 timer。

## 13.5 Version / Related Content

版本关系只显示为轻量 badge：

```text
4 个版本
```

点击进入 Full Search / Inspector 的 Related/Versions；Quick Search 不自动摊开复杂版本族。

## 13.6 删除安全

GUI 不得因为“重复”自动提供一键删除主动作。任何删除必须针对明确的物理对象，并默认进入系统回收站/Trash。

---

# 14. Full Search 信息架构

默认：

```text
┌──────────────────────────────────────────────────────────────────┐
│ Search                                                            │
│ chips / view / sort / filter                                      │
├──────────────────────────────────┬───────────────────────────────┤
│ Results                          │ Preview / Inspector           │
│                                  │                               │
│ virtualized list / gallery       │ selected item                 │
│                                  │ evidence                      │
│                                  │ context                       │
│                                  │ actions                       │
└──────────────────────────────────┴───────────────────────────────┘
```

可选展开 Filters 后：

```text
Filters | Results | Preview
```

左栏禁止默认永久占据 25% 窗口。

---

# 15. Filters / Facets

## 15.1 常用筛选

顶部快捷 chips：

- 类型；
- 时间；
- 位置/Source；
- 收藏；
- 标签。

## 15.2 完整筛选面板

按需展开：

```text
类型
  文档 / 图片 / 视频 / 音频 / 网页 / 文件夹

时间
  今天 / 本周 / 本月 / 今年 / 自定义

位置
  Source / Root / 当前磁盘 / NAS

文件属性
  扩展名 / 大小范围

内容来源
  OCR / ASR / image semantic / note

关系
  有重复 / 有版本 / 收藏 / 有笔记
```

## 15.3 Facet 计算原则

Facet 不得为了显示精确数字而扫描全部结果。

允许：

```text
文档 100+
图片 50+
视频 12
```

精确数量只在成本可忽略时显示。

---

# 16. 排序

默认永远是：

```text
Relevance
```

Full Search 可切换：

- Relevance；
- Modified time；
- Created/taken time；
- Name；
- Size。

当用户选择非 Relevance 排序时：

- semantic score 仍影响是否进入候选；
- 但 UI 顺序必须服从用户选择，不得被后续 refine 打乱。

Quick Search 不提供复杂 Sort 控件。

---

# 17. 上下文定向（Context / Orienteering）

这是 OmniRepere 完整 GUI 的必备能力。

用户选中一个结果后，可以进入“上下文”视图：

```text
所在位置
相关版本
相同内容位置
同目录附近
同时间附近
同项目/集合
相似内容
```

## 17.1 所在位置

显示轻量 Breadcrumb：

```text
Work > Insurance > Pet > 2026
```

点击任一级：

- 将该位置转成 Search filter；
- 仍然留在 OmniRepere；
- 不立即跳 Finder/Explorer。

另提供明确动作：

```text
在系统文件管理器中显示
```

## 17.2 同目录附近

展示该文件所在目录的少量邻居：

- 同级最近修改；
- 文件名前后项；
- 常一起打开的文件（如果本地历史启用）。

不构建完整树。

## 17.3 同时间附近

针对照片、视频、项目文件提供：

```text
±1 小时 / 当天 / 本周
```

用于“我记得当时还拍了/做了另一个东西”的场景。

## 17.4 相似内容

可用于：

- 相似图片；
- 相似文档；
- 视频相似片段；
- duplicate/version。

默认作为 Inspector 的次级区域，不能抢占主搜索排名。

---

# 18. Preview / Inspector

## 18.1 Preview 分层加载

严格执行：

```text
Tier 0: index metadata immediately
Tier 1: stored snippet / cached thumbnail
Tier 2: selected-item rich preview
Tier 3: explicit playback/full render
```

## 18.2 选中稳定后再加载

用户用 ↑↓ 快速扫结果时，GUI MUST NOT 对每一项启动昂贵 Preview。

推荐：

- 选择变化后立即更新纯文本元数据；
- 80~120 ms 稳定后请求轻量 Preview；
- 继续移动则取消旧 Preview；
- 视频播放、高清图片、完整 PDF 渲染必须由用户明确动作触发。

## 18.3 文档/PDF Preview

显示：

- 命中页/段；
- 高亮 query；
- 上下文前后内容；
- 上一个/下一个 match；
- 页码；
- Open / Reveal。

禁止初次选中就把整份 PDF 全页渲染到内存。

## 18.4 图片 Preview

显示：

- 缓存预览图；
- OCR 文本（如果有）；
- 图像描述；
- 分辨率、拍摄时间；
- 相似图片入口。

只有用户缩放/打开时才加载全分辨率。

## 18.5 视频 Preview

默认：

- 命中关键帧；
- 时间点；
- 字幕/ASR；
- 前后场景。

Space 或点击播放后才创建播放器/decoder。

## 18.6 音频 Preview

默认：

- 封面或图标；
- 命中时间点；
- ASR snippet；
- 时长。

不默认生成整轨波形。

---

# 19. Quick Look

Quick Search 中按 Space：

- 显示临时大 Preview；
- 搜索框和当前选择保持不变；
- Space/Esc 关闭；
- 关闭后键盘继续从原结果位置操作。

Quick Look 必须能用于：

- 图片；
- PDF/文档；
- 视频关键帧；
- 音频 metadata/transcript；
- 网页 snapshot/摘要（若已索引）。

---

# 20. Quick Search 结果动作与右键菜单

Quick Search 只保留极少量高频动作。

### Primary Action

```text
Enter / Double Click → Open
```

### 右键菜单

逻辑菜单固定为四个动作槽位：

```text
╭──────────────────────────╮
│ 打开文件                 │
│ 在文件管理器中显示       │
├──────────────────────────┤
│ 系统右键菜单…            │
│ 在此处打开终端           │
╰──────────────────────────╯
```

规则：

- “打开文件”调用系统默认 handler；
- “在文件管理器中显示”必须尽量做到打开父目录并选中目标；
- “系统右键菜单”是 capability-conditioned：Windows 原生支持；无可靠公共 API 的平台不显示该项，禁止用假的自绘菜单冒充系统菜单；
- “在此处打开终端”以目标目录为 CWD；文件使用父目录，目录使用自身；
- Quick Search 不加入收藏、标签、删除、重命名、找相似等长菜单；这些属于 Full Search / Action Panel。

Full Search 仍保留 Unified Action Panel 作为完整动作入口。

---

# 21. 键盘交互

## 21.1 Quick Search

| 键 | 行为 |
|---|---|
| Global hotkey | 显示/隐藏 Launcher |
| `↑ / ↓` | 选择上一/下一结果；搜索框仍保持文本输入语义 |
| `Enter` | 打开当前 Active Result |
| `Right Arrow` | 有 Exact Duplicate 时手动固定展开 |
| `Left Arrow` | 折叠已固定的 duplicate group |
| `Ctrl/⌘+Enter` | 在文件管理器中显示并选中 |
| `Ctrl/⌘+1..5` | 全部/文档/图片/视频/音频 |
| `Esc` | 关闭临时层/折叠；否则隐藏 Launcher |
| `Ctrl/⌘+L` | 聚焦并全选 query |

Quick Search 不要求用户记忆大量动作快捷键。

## 21.2 Active Result：键盘与鼠标统一

采用 `last-input-wins`：

- 键盘按 `↑/↓` 后，Active Result 由键盘决定；
- 鼠标没有显著移动时，即使指针位于另一行上，也不能立即抢走键盘选择；
- 鼠标移动超过约 2~3 logical px 后，Active Result 转为当前 hover 行；
- 右键始终作用于鼠标所在行；
- popup 关闭后恢复原 query focus 和 Active Result。

## 21.3 焦点原则

结果导航不把文本编辑焦点永久移出搜索框。用户按 `↓ ↓` 后继续输入字符，字符仍直接修改 query。

---

# 22. 鼠标、Hover 与滚动

MUST 支持：

- 单击选中；
- 双击打开；
- 右键打开 OmniRepere 四项上下文菜单；
- hover 高亮；
- Exact Duplicate 的受控 hover-expand；
- 滚轮/触控板滚动。

Hover 高亮是纯视觉状态，不触发 Preview、视频解码、PDF 渲染或任何 R2+ 重任务。唯一允许的 hover 延迟动作是读取**已经存在于结果/ContentIdentity 轻量状态中的 duplicate location 列表**；如果需要额外磁盘/模型工作，则必须取消自动展开。

---

# 23. List View 与 Gallery View

## 23.1 List View

默认视图。

适合：

- 文档；
- PDF；
- 混合结果；
- 文件名搜索；
- 内容搜索。

特征：

- 虚拟化；
- 固定行高；
- 信息密度高；
- 键盘效率高。

## 23.2 Gallery View

适合：

- 图片；
- 视频；
- 海报/扫描件。

采用**规则网格**，默认禁止瀑布流。

原因：

- 便于虚拟化；
- 位置稳定；
- 更少 layout 计算；
- 键盘上下左右行为明确。

缩略图只加载：

```text
visible cells + 约 1 屏 overscan
```

离屏立即进入淘汰候选。

---

# 24. Zero-query / Recent Experience

Quick Search 的 zero-query 状态固定为空白搜索框，不显示任何 Recent/推荐内容。

重访能力保留在 Full Search / Library：

```text
Continue
Recent opened
Recent modified
Frequent
Pinned
Recent queries
```

这样既保留长期工作流能力，又不增加 Launcher 首帧视觉和资源成本。

---

# 25. Notes / Bookmarks / Collections

这些能力是搜索辅助，不应把产品变成知识库编辑器。

## 25.1 Favorite

一键固定结果，用于：

- zero-query；
- ranking prior；
- 快速筛选。

## 25.2 Collection

用户主动创建的轻量集合。

Collection 不复制文件，只保存逻辑引用。

## 25.3 Note

允许给文件/内容附加短备注。

Note：

- 可搜索；
- 在 Inspector 中编辑；
- 不占据主结果大面积空间。

---

# 26. 扫描目录与排除目录

Settings 中必须直接提供用户可理解的“扫描位置 / 排除位置”，不要求用户理解内部 Source/Root 数据结构。

```text
索引位置

扫描位置
────────────────────────────────
✓ C:\Users\User\Documents
✓ D:\Work
✓ E:\Photos
                         [+ 添加]

排除位置
────────────────────────────────
  D:\Work\target
  D:\Work\.git
  E:\Photos\cache
                         [+ 添加]
```

基本规则：

- 添加目录使用系统原生 folder picker；
- 可启用/暂停单个扫描根；
- 可移除扫描根但不删除原文件；
- 排除规则优先级高于扫描规则；
- 路径必须 canonicalize 后再比较；
- 大小写语义遵守对应文件系统/平台；
- 重叠扫描根在 Backend 归一化，GUI 不重复显示相同有效范围；
- 排除目录可显示命中上级扫描根关系。

高级模式 MAY 支持“被排除父目录中的重新包含例外”，但普通模式不强迫用户理解规则树。

NAS、移动盘、外接卷仍作为扫描位置呈现，并附加在线/离线状态。

---

# 27. Indexing 状态设计

主搜索界面只出现极轻状态：

```text
● 已就绪
◔ 正在完善搜索结果
! 某来源离线
```

用户点击后才展开：

```text
Documents     Ready
Photos        82%
Videos        31%
NAS           Offline
```

Advanced Diagnostics 才显示：

- queue；
- parser；
- OCR；
- ASR；
- vision；
- merge；
- errors；
- model status。

禁止普通用户面对“向量库构建 41%”之类底层概念。

---

# 28. First-run Onboarding

原则：

> 用户应在几十秒内开始搜索，而不是等待完整深索引。

流程：

```text
1. 欢迎
2. 选择搜索位置
3. 隐私与本地处理说明
4. 开始
```

默认建议：

```text
Documents ✓
Desktop ✓
Downloads ✓
Pictures ✓
Videos optional
```

启动后显示：

```text
文件名搜索已可用
正在后台加入文档内容…
图片和视频理解稍后逐步完善
```

如果 Filename/Object Index 已建立，立即允许搜索。

---

# 29. Settings 信息架构

Settings 固定分组：

## General

- 开机启动；
- 托盘/菜单栏常驻；
- Launcher 每次唤起：全选上次 query / 自动清空；
- 语言；
- 默认打开方式。

## Search

- 默认范围；
- fuzzy；
- semantic；
- hidden files；
- Duplicate hover 展开：关闭 / 0.5 / 1.0 / 1.5 / 2.0 / 自定义；
- Exact duplicate 是否默认显示数量 badge。

## Index Locations

- 扫描位置；
- 排除位置；
- 暂停/恢复单根；
- Re-scan；
- NAS/移动盘状态。

## Indexing & Performance

```text
Adaptive（默认）
Quiet
Fast indexing
```

并提供：

- 电池供电时暂停深索引；
- 全屏/游戏时降低后台活动；
- 手动 Pause。

## Shortcuts

Global Hotkey 必须可视化捕获和修改。

修改流程：

```text
capture new chord
→ 尝试注册
→ 注册成功后取消旧快捷键
→ 持久化
```

若新组合冲突，旧快捷键继续有效，不得先失效再提示错误。

## Terminal

- System Default；
- 平台已识别终端（若可枚举）；
- Custom command；
- 测试“在此处打开终端”。

## Appearance

- System / Light / Dark；
- 标准/紧凑密度；
- Reduced motion。

## Privacy

- 本地历史；
- Notes/Bookmarks；
- 清理搜索历史；
- 清理 Preview cache。

## Advanced / Diagnostics

- Index details；
- Logs；
- Model status；
- Rebuild；
- Export diagnostics；
- Platform capability 状态。

---

# 30. 资源治理在 GUI 中的具体规则

## 30.1 禁止持续重绘

窗口静止时：

```text
no repaint
no polling animation
no background timer frame
```

只有：

- 输入；
- 鼠标；
- Backend event；
- 必要 animation tick；

才触发绘制。

## 30.2 缩略图策略

MUST：

- 只解码可视区域；
- overscan 最大约 1 屏；
- 优先使用后端缓存缩略图；
- 禁止 GUI 直接扫描原图批量生成 thumbnails；
- decoded bitmap cache 有硬上限；
- selection 变化快速时取消旧 decode。

## 30.3 Preview 策略

MUST：

- 先 metadata，再 rich preview；
- 非选中项不加载 Rich Preview；
- 视频 decoder 按需创建并及时释放；
- PDF 只渲染当前命中页/邻近页；
- 文档 preview 不把整份文档 DOM 化。

## 30.4 列表策略

- List virtualized；
- Gallery virtualized；
- 不构建不可见结果的 widget tree；
- 第一批最多创建可视区和小量 overscan；
- 滚动时优先保持 60/120 Hz 输入流畅，缩略图可降级。

## 30.5 动画策略

允许：

- 80~120 ms hover/focus fade；
- 极轻 panel transition；
- selection highlight。

禁止：

- 常驻渐变动画；
- 呼吸光；
- 无限 Spinner；
- 每条结果独立入场动画；
- 大范围背景 blur 动画。

Low power / Reduced motion 模式：所有非必要动画关闭。

---

# 31. 视觉设计系统

## 31.1 总体风格

关键词：

```text
Minimal
Rounded
Quiet
Precise
Floating
Fast
```

产品必须“极简但不简陋”。高级感来自比例、间距、字体、阴影和动效节奏，不来自大量装饰。

禁止：

- 大面积毛玻璃/Acrylic 持续合成；
- 高饱和霓虹；
- 每条结果独立大卡片；
- 巨型留白；
- 聊天气泡；
- 视觉复杂度高于信息本身。

## 31.2 Launcher Token

```text
Launcher outer radius      16 dp
Search height              56 dp
Result hover radius         9~10 dp
Type tab height             30 dp
Type tab radius              8 dp
Context menu radius         10 dp
Result row                  58~62 dp
Horizontal inner padding   10~12 dp
Shadow blur                18~24 dp
Border                      1 px / very low contrast
```

外层圆角明显，内部不反复嵌套大圆角面板。

## 31.3 Result Row

正常状态没有独立边框；Hover / Active 时才出现低对比圆角背景。

```text
📄  Gartner参赛材料最终版.docx                    ×3  ›
    ……追回金额超过65万元，年度项目超过250个……
    Work/Gartner · 2026-05-17
```

标题 > Match Evidence > 路径/元数据形成三层视觉权重。

## 31.4 字体

系统字体优先：

```text
Title      14~15 sp medium
Evidence   12~13 sp
Metadata   11~12 sp muted
```

## 31.5 动效

允许：

- Launcher 结果区 100~140 ms 高度/clip 展开；
- 80~120 ms hover/focus fade；
- duplicate 子列表极轻展开。

禁止：

- 列表逐条入场；
- scale/bounce；
- blur 动画；
- 常驻 spinner；
- 只为“现代感”维持固定帧率。

## 31.6 颜色

跟随系统 Light/Dark；Accent 仅用于 focus、Active Result、当前 Tab 与关键 Match。状态含义必须同时有文字/图标，不只依赖颜色。

---

# 32. Search Evidence 视觉规则

Match Evidence 必须比路径更醒目，但弱于标题。

推荐：

```text
[正文] “…风险规则下一版将在……”
```

类型标签小型、低噪音。

多 evidence 时只显示最有解释力的一项：

```text
primary evidence
+ “另有 2 处匹配”
```

用户展开后再看全部匹配。

---

# 33. Loading / Skeleton / Progress

## 33.1 搜索

搜索正常路径禁止使用占满结果区的大 Skeleton。

规则：

- 100~120 ms 内结果返回：无 Loading；
- 超过阈值且当前没有旧结果：显示极轻 “Searching…”；
- 有旧 query 结果时，立即清理或淡化，避免用户误认旧结果属于新 query。

## 33.2 Preview

Preview 可用固定布局 skeleton，但必须保持尺寸不跳动。

## 33.3 Indexing

后台索引的 progress 只在用户主动查看时显示详细百分比。

---

# 34. Empty / Error States

必须区分：

## No Match

```text
没有找到匹配内容
```

提供：

- 清除 Filter；
- 放宽时间；
- 查看未完成索引状态。

## Index Incomplete

```text
当前索引仍在完善，文档内容/图片理解尚未全部完成
```

保留当前已有结果。

## Source Offline

```text
NAS “Archive” 当前离线
```

可显示已缓存 metadata 结果，但清楚标记无法打开。

## Backend Restarting

Launcher 保持可见，短暂显示：

```text
正在重新连接索引服务…
```

GUI 不崩溃。

---

# 35. 离线 Source 与可用性

对于移动盘/NAS：

- 结果仍可显示已索引 metadata；
- 卡片显示 `Offline`；
- Open 动作明确提示需要连接 Source；
- 不因为 Source 离线就把历史结果从索引 UI 完全消失；
- 用户可选择“不显示离线来源”。

---

# 36. 隐私体验

OmniRepere 的 GUI 必须明确传达：

```text
Your data stays local by default.
```

但不在每个页面重复宣传。

首次启用可能读取：

- 文件内容；
- OCR；
- 图片理解；
- ASR；
- 使用历史；

应在首次设置和 Privacy 页面提供清晰控制。

任何未来云连接器必须单独标记数据边界。

---

# 37. Accessibility

MUST：

- 完整键盘操作；
- 可见 Focus ring；
- 高对比模式；
- Reduced motion；
- Screen reader 可读取标题、类型、证据、位置、选中状态；
- 动态搜索结果通知必须节流，禁止每次按键朗读整页；
- 字体缩放不造成核心控件截断；
- 颜色不得作为唯一状态信号。

屏幕阅读器建议：

- query 稳定约 300 ms 后再播报“找到 N+ 个结果”；
- Arrow 选择时只播报当前结果核心信息。

---

# 38. 跨平台一致性

产品语义统一，平台集成允许能力差异。

统一用户语义：

```text
Open
Reveal & Select
System Context Menu
Open Terminal Here
Tray/Menu Bar
Global Hotkey
```

平台适配矩阵：

| 能力 | Windows | macOS | Linux Desktop |
|---|---|---|---|
| Open 默认应用 | Shell | NSWorkspace | desktop/GIO/xdg-open |
| Reveal & Select | `SHOpenFolderAndSelectItems` | `NSWorkspace.activateFileViewerSelectingURLs` | `org.freedesktop.FileManager1.ShowItems` + fallback |
| 完整原生文件右键菜单 | 支持 | 无等价公开通用 API | 无跨文件管理器通用 API |
| Open Terminal Here | System default / configured | Terminal / configured | `xdg-terminal-exec` 优先 + fallback |
| Tray/Menu Bar | Notification Area | NSStatusItem | StatusNotifierItem/DE fallback |

原则：

- 能力不存在时隐藏动作，不用虚假跨平台一致性；
- Linux `ShowItems` 失败时 silent fallback 到打开父目录；
- 平台差异不得影响搜索、排序和结果模型。

---

# 39. Full Search 的“深度搜索”流程

典型路径：

```text
输入 query
→ unified results
→ 用户发现方向正确但结果太多
→ 添加 type/time/source chip
→ 选中某结果
→ Inspector 查看 evidence
→ Context 查看同目录/版本/相似项
→ Open
```

整个过程始终保持原 query 可见，用户不会“迷路”。

任何 Context 操作都应该可转换为可撤销 Filter，显示在 chips 中。

---

# 40. 图片与视频的特别体验

复杂媒体是 OmniRepere 区别于传统桌面搜索的重要部分，因此 GUI 需要更强视觉识别，但必须保持资源纪律。

## 40.1 图片查询

文本查询：

```text
海边夕阳骑摩托
```

Gallery 中：

- 图为主；
- evidence 极短；
- 时间/路径弱化；
- Hover 只显示 metadata，不加载原图。

## 40.2 视频查询

每个视频可以出现多个命中 Segment，但默认聚合为：

```text
Movie.mkv
3 个相关场景
最佳命中 01:18:42
```

展开后才列出场景。

避免同一个两小时电影因为十个匹配场景占十条主结果。

## 40.3 Segment Jump

Open 视频时应支持直接跳到命中 timestamp（平台播放器支持时）。

---

# 41. 多语言体验

GUI 全链路 Unicode。

搜索结果应允许：

- 中文 query 命中英文内容；
- 英文 query 命中中文标签/语义；
- 路径、标题和 snippet 混合语言显示。

UI 不展示“翻译查询”技术细节。

若跨语言语义属于 refine 阶段，则仍遵守 lexical first 原则。

---

# 42. 搜索历史与个性化

默认只使用本地历史。

可记录：

- query；
- open；
- favorite；
- result chosen；
- re-query；
- dwell（如后端策略需要）。

GUI 原则：

- 个性化用于让目标更容易出现；
- 不制造“推荐信息流”；
- 用户可以完全关闭和清空；
- 禁止为个性化增加常驻高频计算。

---

# 43. 商业产品级细节

## 43.1 可恢复状态

Full Search 记忆：

- 窗口尺寸；
- Preview 开关；
- View mode；
- Filter panel 宽度；
- 最近 query（可配置）。

Quick Search 默认不恢复滚动位置。

## 43.2 多显示器

Launcher 出现在：

- 当前鼠标所在显示器，或
- 当前活动窗口所在显示器。

用户可配置固定显示器。

## 43.3 DPI

所有尺寸按逻辑 dp；高 DPI 缩放不得重新解码超出实际需要的巨大缩略图。

## 43.4 快捷键冲突与自定义注册

Global Hotkey 是正式用户配置，不再只是环境变量/调试配置。新快捷键必须先试注册，成功后再替换旧快捷键；冲突时显示简短错误并保留原快捷键。

安装/首次启动检测常见系统冲突，允许一键重新绑定。

---

# 44. 明确禁止的设计

以下方案不得进入正式主界面：

1. 首屏三栏永久常驻（Filter/Results/Preview 全开）；
2. 搜索前必须选“文件名/全文/AI”；
3. 搜索结果按类型固定分块；
4. 每次按键都清空再重新构建整页 widget；
5. semantic refine 导致鼠标下结果持续跳动；
6. 结果默认展示相关度百分比；
7. 全量计算精确结果总数后再显示首屏；
8. 自动加载所有图片缩略图；
9. Arrow 扫视频时自动启动视频 decoder；
10. 搜索窗口常驻 60 FPS；
11. 默认大面积毛玻璃/动态背景；
12. 主界面放索引内部技术指标；
13. 把 OmniRepere 做成完整 Finder/Explorer 替代品；
14. 把自然语言搜索做成聊天对话；
15. 搜索无结果时自动联网搜索而不明确提示数据边界。

---

新增禁止项：

- Quick Search 零输入展示 Recent/Frequent/推荐；
- Launcher 唤起时预先展开空白结果大面板；
- Hover 自动播放视频或触发重 Preview；
- macOS/Linux 用模拟鼠标/Accessibility/xdotool 冒充“系统右键菜单”；
- 为了系统菜单视觉一致而重画假的 Windows Shell 菜单；
- 托盘图标持续动画显示普通索引进度；
- 新快捷键注册失败后丢失旧快捷键。

---

# 45. 前后端协议对 GUI 的最小要求

为了实现本文档体验，Backend SearchResult 第一批至少需要：

```text
result_id
content_id
asset_id? 
display_title
filename?
kind
primary_path/source_key
mtime
size?
segment_locator?
preview_key?
primary_match_type?
relationship_summary?
```

后续 enrich：

```text
snippet
highlight ranges
page/timestamp
secondary evidence
favorite
note presence
collection membership
exact duplicate count
version count
source online state
```

Preview 必须可取消，返回必须带 request_id/result_id，防止旧 Preview 覆盖当前选择。

---

# 46. GUI 状态机

顶层状态：

```text
Hidden
VisibleEmpty
Searching
Results
Previewing
ActionPanel
Disconnected
```

Search 每次产生：

```text
query_generation += 1
```

与 generation 不匹配的所有异步结果立即丢弃。

用户 selection 独立记录：

```text
selected_result_id
```

列表重排时以 ID 恢复，而不是以 row index 恢复。

---

# 47. GUI 性能验收测试

## 47.1 Launcher

测量：

- cold start；
- warm hotkey；
- 10 次连续开关；
- 1 字符到 20 字符连续输入；
- CJK IME；
- 10 万 / 100 万 / 1000 万逻辑条目后端数据集。

## 47.2 Result Rendering

- 20 / 100 / 1000 / 10000 results；
- List 快速滚动；
- Gallery 快速滚动；
- thumbnail cache cold/warm；
- semantic refine 连续更新。

## 47.3 Preview

- 图片 50MB；
- PDF 1000 页；
- 4K 视频；
- 大型 Office；
- NAS offline；
- Source latency。

检查：

- UI thread 是否卡顿；
- 旧任务是否取消；
- RSS 是否回落；
- decoder 是否释放。

## 47.4 Idle

窗口隐藏 30 分钟：

- CPU；
- wakeups；
- disk IO；
- 应用侧图形上下文/设备数量（必须为 0）；
- memory growth。

**任何持续增长或周期性高频 wakeup 都视为缺陷。**

---

# 48. UX 验收场景

正式 GUI 必须通过以下用户场景：

### 场景 A：记得文件名

```text
输入“gartner final”
→ 30~60ms 内出现主结果
→ Enter 打开
```

### 场景 B：忘记文件名，只记得正文

```text
输入“追回金额65万”
→ 显示正文 evidence
→ 用户无需打开多个文件逐个确认
```

### 场景 C：只记得图片内容

```text
输入“海边夕阳摩托车”
→ 图片结果
→ Gallery
→ Space 大图预览
```

### 场景 D：只记得视频场景

```text
输入“机器人离开实验室”
→ 视频主结果
→ evidence 显示 scene + timestamp
→ 打开直接跳相关位置
```

### 场景 E：多个版本

```text
输入报告主题
→ 只显示一个主结果
→ “4 个版本”
→ 展开按时间判断最终稿
```

### 场景 F：只记得上下文

```text
找到一份相近文件
→ Context
→ 同目录/同时间附近
→ 找到目标
```

### 场景 G：索引未完成

```text
新安装后立即搜索
→ filename/path 已可用
→ content/semantic 后续自动补强
→ 用户始终能操作
```

---

# 49. 版本功能边界

## v0.1 GUI — Minimal Launcher Foundation

必须：

- Tray/Menu Bar 常驻轻量 Host；
- 可配置 Global Hotkey；
- 快捷键只弹出搜索框；
- 输入后卷轴式展开固定类型 Tab + 结果列表；
- keyboard / hover Active Result；
- exact duplicate badge + manual expand；
- configurable duplicate hover expand；
- Open；
- Reveal & Select；
- Windows native Shell Context Menu；
- Open Terminal Here；
- Settings 中扫描/排除目录；
- streaming results / stale generation drop / visible-order freeze；
- hidden idle 近零 CPU、零持续 IO。

## v0.5 GUI — Evidence & Inspection

增加 Match Evidence、Inspector、Quick Look、ContentIdentity 完整关系、Gallery 和 richer Preview。

## v0.8 GUI — Power Search

增加 Search Sessions、Advanced Builder、Timeline、File Buffer、Saved Search、Find Similar、Smart Collections、Tags/Notes。

## v1.0 GUI — Commercial Complete

Windows/macOS/Linux 全平台完成搜索、Preview、Context、版本/重复、媒体检索、Accessibility、Onboarding 和商业级 Settings；所有高级能力继续遵守 lazy-load 与资源预算。

## v1.x 可选增强

第三方 Connector、扩展 Action、Quick Switch、更多 Context Lens、Query Macro 等不得进入 L0 同步热路径。

---

# 50. 冻结决策清单

以下决策在 v1.3 冻结：

1. **桌面版 Tray/Menu Bar 常驻；Launcher 平时完全隐藏。**
2. **Global Hotkey 只弹出单一圆角搜索框。**
3. **Quick Search 零输入不显示 Recent、推荐、Tab 或结果空壳。**
4. **有效输入后才出现固定五类 Tab 与结果区。**
5. **结果区域采用 100~140 ms clip/height 卷轴式展开，Reduced Motion 可关闭。**
6. **Quick Search 最大可见约 7~8 条，超出后内部滚动。**
7. **默认统一 relevance 结果流；类型仅作为过滤 Tab。**
8. **结果行无常驻大卡片边框，仅 Hover/Active 有低对比圆角背景。**
9. **键盘与鼠标采用 last-input-wins 的 Active Result。**
10. **Exact Duplicate 默认折叠，可手动箭头展开。**
11. **Exact Duplicate 可配置 hover 自动展开，默认 1000 ms；版本/相似内容不自动展开。**
12. **Quick Search 右键菜单逻辑固定为 Open / Reveal & Select / System Context Menu / Open Terminal Here。**
13. **System Context Menu 按 capability 显示：Windows 原生支持；无可靠公开 API 的平台不伪造。**
14. **Reveal 必须优先实现“打开父目录并选中目标”。**
15. **扫描目录和排除目录必须可在 Settings 中直接维护。**
16. **全局快捷键必须可自定义；新快捷键注册成功后才替换旧快捷键。**
17. **托盘正常状态使用静态图标，不以动画表示普通索引进度。**
18. **Full Search 承担复杂功能；Quick Search 不发展成大号工作台。**
19. **Match Evidence、ContentIdentity、Context Lens、Inspector 等 v1.1 强能力继续保留。**
20. **所有高级功能 lazy-load；Hidden 状态无重绘、无 query、无 preview、无持续磁盘 IO。**
21. **Lexical first，semantic refine；用户交互后可视顺序不得跳动。**
22. **视频/大图/完整 PDF 禁止由 hover 触发重处理。**
23. **GUI 不展示内部 ranking score，不为精确总命中数阻塞第一屏。**
24. **系统平台能力由统一 capability layer 暴露，UI 不直接拼接平台命令。**

---

# 51. 参考线框

## 51.1 Launcher：未输入

```text
              ╭──────────────────────────────────────────╮
              │ 🔎  搜索电脑上的任何内容…               │
              ╰──────────────────────────────────────────╯
```

## 51.2 Launcher：有结果

```text
              ╭──────────────────────────────────────────╮
              │ 🔎  宠物险欺诈                           │
              ├──────────────────────────────────────────┤
              │  全部   文档   图片   视频   音频        │
              ├──────────────────────────────────────────┤
              │ 📄 宠物险欺诈分析报告.docx          ×3 › │
              │    …重复理赔、虚假诊疗、高风险医院…     │
              │    Work / Pet · 2026-06-11              │
              │                                          │
              │ 📊 宠物医院异常明细.xlsx                 │
              │    Sheet2 · 医院风险评分                 │
              │    Work / Pet / Data                     │
              ╰──────────────────────────────────────────╯
```

## 51.3 Duplicate hover / manual expand

```text
              │ 📄 宠物险欺诈分析报告.docx          ×3 ⌄ │
              │    …重复理赔、虚假诊疗…                 │
              │    Work / Pet                            │
              │                                          │
              │    ├ D:\Work\...\报告.docx           │
              │    ├ D:\Backup\...\报告.docx         │
              │    └ NAS:\2026\...\报告.docx         │
```

## 51.4 Quick Search 右键菜单

```text
                         ╭────────────────────────╮
                         │ 打开文件               │
                         │ 在文件管理器中显示     │
                         ├────────────────────────┤
                         │ 系统右键菜单…          │
                         │ 在此处打开终端         │
                         ╰────────────────────────╯
```

`系统右键菜单…` 仅在 `NativeFileContextMenu=true` 时出现。

---

# 52. 商业产品级功能完整性总图

完整 GUI 由以下能力域组成。它们在产品上属于一体，但运行时按需激活。

| 能力域 | 用户价值 | 默认常驻 | 触发方式 |
|---|---|---:|---|
| Instant Search | 最短路径找到目标 | 是，极轻 | 全局热键/输入 |
| Result Evidence | 判断“是不是它” | 首屏轻量 | Top-K enrich |
| Inspector | 不打开原应用即可确认 | 否 | 选择稳定后 |
| Action Panel | 统一操作入口 | 否 | Ctrl/⌘K |
| Context Lens | 沿位置/时间/版本/关系找 | 否 | 显式进入 |
| Advanced Refine | 精确缩小结果 | 否 | Filter/Builder |
| Search Sessions | 保留多条检索思路 | 轻量状态 | Full Search |
| Saved Search | 复用复杂条件 | 轻量状态 | Save |
| Smart Collection | 动态组织内容 | Backend 持久化 | Library |
| File Buffer | 跨结果批量操作 | 小型 ID 集合 | 快捷键/多选 |
| Find Similar | 从一个例子继续找 | 否 | Action/Related |
| Gallery/Timeline | 视觉与时间型浏览 | 否 | View switch |
| History/Revisit | 快速找最近/常用内容 | 轻量本地 | Zero-query |

产品完整性以这张表为基线。只有 Search + Preview + Filters 的实现视为测试 GUI，不视为完整商业 GUI。

---

# 53. Full Search：工作台而非“大号 Launcher”

Full Search 必须承载复杂搜索的持续工作，而不是简单把 Launcher 拉宽。

推荐结构：

```text
┌────────────────────────────────────────────────────────────────────────────┐
│ [←][→]  Search query...                     [Session tabs]       [Actions] │
│ chips / scope / saved-search / view / sort                                │
├───────────────┬─────────────────────────────────┬──────────────────────────┤
│ Refine        │ Results                         │ Inspector                │
│ (按需)        │ List/Details/Gallery/Timeline   │ Preview/Matches/Info/Rel │
│               │                                 │                          │
├───────────────┴─────────────────────────────────┴──────────────────────────┤
│ status / indexing / selection count / keyboard hints                     │
└────────────────────────────────────────────────────────────────────────────┘
```

布局规则：

- 窗口宽度不足时先收起 Refine，再收起 Inspector。
- 用户关闭的辅助面板不应在下次查询中自动弹回。
- 面板关闭意味着相关昂贵数据停止加载。
- Search Session 只保存 query/filter/view/selection 等轻量状态；非活动 session 不保留大缩略图和完整 preview。

---

# 54. Search Sessions / Tabs

复杂个人搜索经常需要同时保留多个思路，例如：

```text
“年度报告”
“去年 6 月修改的 pptx”
“和这张图相似的照片”
```

Full Search MUST 支持 Search Session。

每个 Session 保存：

- query；
- filter chips / scope；
- sort / view / group；
- selected result ID；
- 可选 scroll anchor；
- 可选是否 pinned。

资源要求：

- 非活动 session 只保留轻量查询状态和有限 Top-K ID；
- 缩略图沿用全局 bounded LRU；
- 不保留独立 renderer / decoder；
- 不在后台持续刷新 inactive session。

交互：

- `Ctrl/⌘+T` 新建搜索 Session；
- `Ctrl/⌘+W` 关闭当前 Session；
- 中键关闭可选；
- 将当前 Session “固定”后可跨重启恢复；
- Quick Search 默认不显示 tabs。

---

# 55. Advanced Query Builder / Assisted Search

高级搜索不能退化成几十个输入框永久占屏。使用右侧/左侧可折叠 Builder。

Builder 提供：

```text
[字段] [操作符] [值]
Name       contains       report
Modified   within         last 30 days
Type       is             PDF
Path       under          Research
Size       >              10 MB
```

支持条件组：

```text
ALL of
  Type = PDF
  Modified > 2026-01-01
ANY of
  Body contains fraud
  OCR contains fraud
NOT
  Path under Archive
```

设计规则：

- Builder 与搜索框生成同一 Query AST；没有第二套查询引擎。
- 条件改动立即反映为 chips。
- 用户可临时 disable 一个条件，而无需删除。
- 最近使用字段和值可置顶；不用每次浏览长列表。
- 元数据来自当前结果/索引 schema；不得为弹出字段菜单扫描全库。
- Builder 可“保存为模板/Smart Collection”。

---

# 56. Saved Search、Templates、Query Snippets 与 Smart Collections

四者必须区分：

### Saved Search
保存一条完整 query + filters + scope + view。重新打开时执行最新结果。

### Template
保存查询结构，但允许用户每次填入不同值。示例：

```text
最近 [30天] 修改的 [PPT/PDF]，位于 [工作目录]
```

### Query Snippet
可复用的一小组过滤条件，例如：

```text
“工作文档” = source:Work + exclude:Archive + kind:document
“手机照片” = source:Photos + camera:*
```

### Smart Collection
持续以查询定义成员关系的动态集合；打开时执行或读取后端维护的轻量投影。

用户还能建立普通 Collection（手动成员）。

UI 中 Saved Search / Template / Smart Collection 放在 Library 区，Quick Search 中可直接按名称搜索并执行。

---

# 57. Result View 系统

正式版本提供四个主视图：

## 57.1 List

默认视图。强调标题、Evidence、路径和关键元数据。

## 57.2 Details / Table

面向大量结果比较和高级用户。

可选列：

- Name；
- Kind；
- Path；
- Modified / Created；
- Size；
- Source；
- Duration；
- Dimensions；
- Version count；
- Duplicate count；
- User tags；
- Last opened / Open count（用户启用历史时）。

规则：

- 列表必须虚拟化；
- 列宽/顺序可记忆；
- 排序只允许后端可高效支持的字段进入“即时排序”；
- 慢属性不默认计算。

## 57.3 Gallery

图片和视频为主；文档可显示封面/第一页缩略图。

## 57.4 Timeline

用于“我记得大概时间”的检索。

时间轴默认使用已有索引字段聚合，不做全量复杂统计。支持：

- Modified；
- Created；
- Captured（照片）；
- Imported/Indexed（可选）。

Timeline 是结果呈现方式，不是单独数据库。

---

# 58. Result Grouping 与动态列

用户可临时按以下维度分组：

- Kind；
- Date（Today / This Week / Month / Year）；
- Source；
- Parent Folder；
- ContentIdentity / Version family；
- User tag。

默认仍为统一 relevance list。Grouping 只在用户主动选择时启用。

分组原则：

- 分组 header 由当前 Top-N/游标结果渐进生成；
- 不为显示“精确每组总数”阻塞查询；
- 可显示 `20+`、`100+` 或省略计数；
- Collapse 状态按 Session 保存。

---

# 59. Inspector：Preview / Matches / Info / Related

Inspector 是商业版功能密度的核心。统一四个逻辑页签：

```text
Preview   看内容
Matches   看为什么命中、在哪命中
Info      看元数据并可直接形成筛选
Related   看版本、重复、相似、上下文
```

四个页签共享同一选中对象，但独立按需请求数据。

## 59.1 Preview

显示视觉/文档预览。

## 59.2 Matches

按命中位置列出：

```text
正文  p.17   “…高风险医院……”
正文  p.31   “…重复理赔……”
OCR   p.42   “…发票编号……”
```

点击直接跳转 Preview 对应位置。

## 59.3 Info

只显示与类型相关的高价值元数据；“所有元数据”放在展开区。

字段值可执行 `Filter by this value`，例如：

```text
Camera = iPhone 16 Pro → “只看同设备拍摄”
Modified = 2026-09-20 → “只看同一天修改”
Folder = .../ProjectA → “限定到此目录”
```

## 59.4 Related

聚合：

- exact duplicates；
- versions；
- similar content；
- same folder；
- same time neighborhood；
- same collection/tag；
- linked note/bookmark（若有）。

Related 不应使用难以恢复的隐藏分隔栏；当内容为空时显式显示原因。

---

# 60. 文档内命中导航与 Folding Preview

对于正文类搜索，“打开文件前就确认命中”是高价值能力。

Text Preview SHOULD 提供 Folding 模式：只显示每个命中附近有限上下文，例如前后 2~5 行。

```text
Match 1 / 7
…上文…
【命中词】
…下文…
────────
Match 2 / 7
…
```

功能：

- Next/Previous Match；
- `Ctrl/⌘+F` 在当前 Preview 二次查找；
- “展开本段 / 展开全文”；
- Copy matched passage；
- Open at page/slide/sheet when host application permits。

资源规则：

- 默认只取命中附近文本块；
- 大文件不默认加载完整提取文本；
- 全文视图由用户显式触发。

---

# 61. 类型专用 Inspector

## 61.1 PDF / OFD

- 命中页列表；
- 当前页预览；
- 页码跳转；
- OCR / native text evidence 区分但用用户语言描述；
- 不默认渲染全部页面缩略图。

## 61.2 DOCX / ODT / TXT / HTML

- Folding text；
- heading breadcrumb；
- 命中段落跳转。

## 61.3 XLSX / ODS / CSV

- 命中 sheet 名；
- 命中 cell / row / column；
- 仅渲染命中附近小表格窗口；
- 可复制单元格/行。

## 61.4 PPTX / ODP

- 命中 slide；
- 当前 slide preview；
- 前后各 1~2 张 slide 缩略图按需加载。

## 61.5 图片

- 图像预览；
- OCR text；
- capture date/location（存在时）；
- image dimensions / camera；
- similar / near-duplicate。

## 61.6 视频

- best-hit keyframe；
- hit timestamp；
- transcript / subtitle around timestamp；
- 前后有限 keyframe strip；
- “从此处播放”；
- 同视频多个 segment 聚合。

## 61.7 音频

- transcript hit；
- timestamp；
- 从命中位置播放；
- 波形只在用户打开音频 Preview 后按需生成/读取缓存。

---

# 62. Context Lens：五种定向方式

对任意选中结果，提供五个 Context Lens：

```text
Location   所在位置 / 父目录 / 邻近文件
Time       同时间附近
Versions   版本族
Similar    语义/视觉相似
Usage      最近一起打开/同一工作集（用户启用历史时）
```

Lens 打开后，原始 query 仍保留在顶部，并出现 breadcrumb：

```text
Search: 宠物险  >  Similar to “风险分析报告.docx”
```

Back 可恢复原结果和选择。

Lens 默认只是一个“临时派生搜索”，除非用户 Save。

---

# 63. Find Similar / Find by Example

这是 OmniRepere 复杂内容能力应重点突出的正式功能。

用户可以：

- 选择一份文档 → Find Similar Documents；
- 选择图片 → Find Visually Similar / Semantically Similar；
- 选择视频片段 → Find Similar Scenes；
- 选择一个目录/集合 → Find More Like This；
- 拖入一个文件作为临时 example（不强制加入索引）。

结果界面必须说明比较维度：

```text
相似内容
相似画面
相似文本
近似重复
```

禁止把不同相似性概念混成一个百分比。

计算策略：优先复用已存在 embedding/hash/index；若 example 需要临时特征提取，显示明确一次性任务且可取消。

---

# 64. File Buffer / Multi-select

复杂搜索经常需要“先挑几项，再一起处理”。正式 GUI MUST 支持多选和 File Buffer。

两种机制：

### 普通多选
当前结果列表内 `Shift/Ctrl/⌘` 选择。

### File Buffer
跨查询、跨 Session 暂存一组对象 ID。

Buffer UI 只显示轻量条：

```text
Buffer · 5 items     [Review] [Actions] [Clear]
```

默认批量动作：

- Open；
- Reveal；
- Copy paths；
- Copy names；
- Add to Collection；
- Add/remove tag；
- Export result list；
- Drag to another application。

Move / Delete 等破坏性或高风险操作放在次级菜单并明确确认。

Buffer 只保存 ID/path reference，不复制文件内容。

---

# 65. Unified Action Panel

`Ctrl/⌘+K` 打开 Action Panel。所有对象动作都通过同一机制发现。

Action Panel 支持输入筛选动作名称，避免长菜单。

通用动作优先级：

```text
Open
Open With…
Reveal / Open Containing Folder
Quick Look
Copy Path
Copy Name
Copy Match
Favorite / Pin
Add to Collection
Tag
Find Similar
Search This Folder
Search Same Date
Versions / Duplicates
Properties
```

按类型追加：

- 视频/音频：Play from hit；
- PDF/Office：Open at page/slide if supported；
- 图片：Find visually similar；
- 文件夹：Search within / Pin scope；
- Bookmark：Open URL / Copy URL。

低频动作不能在每条结果行上铺按钮。

---

# 66. File Operations 与安全边界

商业产品需要足够便利的文件动作，但 OmniRepere 不承担完整文件管理器职责。

允许：

- Rename；
- Copy / Move；
- Delete to Recycle Bin/Trash；
- Create shortcut/alias（平台允许时）；
- Open with；
- Share via system（可选）。

规则：

- 文件操作通过平台层/Backend 执行并返回稳定结果；
- 操作后立即更新/失效对应索引对象；
- destructive action 必须显示实际物理路径，不以 ContentIdentity 名称代替；
- exact duplicate 群组批量删除必须逐物理对象确认；
- 永久删除不作为默认动作；
- 网络盘离线/只读时动作禁用并说明原因。

---

# 67. History / Revisit / Working Set

Zero-query 不应只有“最近文件”列表，而应服务于重新进入正在做的工作。

建议四个轻量区：

```text
Continue       上次未结束的 Search Session / Saved Search
Recent         最近从 OmniRepere 打开的项目
Frequent       高频打开且近期仍活跃
Pinned         用户固定的文件、目录、搜索、集合
```

可选 Working Set：最近一段时间连续打开的一组文件，仅由轻量事件日志推断，不运行常驻模型。

History 数据：

- 全部本地；
- 可关闭；
- 可清空；
- 可设置保留周期；
- 禁止用于未经用户同意的云端同步。

---

# 68. Favorites、Tags、Notes、Collections

四个概念职责明确：

- **Favorite/Pin**：快速重访。
- **Tag**：用户定义可搜索属性。
- **Note**：附着于对象/内容的用户文本。
- **Collection**：手动组织一组项目。

普通用户可以只用 Favorite；高级组织能力逐步发现。

所有用户元数据进入业务持久层，不写回原文件，除非用户明确执行“同步标签到文件元数据”。

搜索时这些字段参与低成本 lexical/filter；不得要求额外大模型。

---

# 69. Query Suggestions、Correction 与 Macro

输入辅助按成本分级：

### 即时、零模型

- query history；
- saved searches；
- pinned scopes；
- known tags；
- field/operator completion；
- path completion；
- extension/type completion。

### 低成本可选

- typo correction；
- pinyin/initial matching；
- query alias。

### 禁止阻塞

- 任何 LLM query rewriting；
- 远端补全；
- 需要等待的大模型意图解释。

用户可定义 macro：

```text
work:  → source:Work -path:Archive
photo: → kind:image source:Photos
```

Macro 是纯本地文本/AST 展开。

---

# 70. Search Scope 与快速缩小范围

Scope 是比永久侧边栏更轻的上下文机制。

快速 scope：

```text
Everywhere
This Source
This Folder
This Collection
Current Context
```

Scope 以 chip 显示，可一键清除。

右箭头进入目录时可临时切换到 Folder Scope，Back 恢复原搜索。

常用目录可 Pin 为 Scope shortcut。

---

# 71. Back/Forward、Breadcrumb 与可撤销探索

复杂搜索必须让用户敢于继续探索。Full Search 提供轻量导航历史：

- query changes；
- filter changes；
- Context Lens；
- scope changes；
- Find Similar；
- version family drill-down。

`Back` 恢复：query、filters、view、selected_result_id 和近似 scroll anchor。

历史仅保存结构状态，不保存完整结果快照和大位图缓存。

---

# 72. Preview 与 Action 的资源等级

| 等级 | 触发 | 允许资源 | 示例 |
|---|---|---|---|
| R0 | Tray / Launcher hidden-visible | 极低 | hotkey、search box、文本状态 |
| R1 | 结果可见 / hover | 低 | stored metadata、snippet、已缓存 duplicate locations、visible thumbnail |
| R2 | 用户显式选择/Quick Look | 中低 | metadata preview、hit list、256px preview |
| R3 | 用户显式打开 Full Preview | 中 | PDF page、Office slide、video keyframe strip |
| R4 | 用户显式重任务 | 有上限、可取消 | 临时 example embedding、完整大预览 |

硬规则：

- Hover 最高只能到 R1；
- Duplicate hover-expand 若需要 R2+ 数据则不得自动触发；
- R2+ 任务必须由明确选择/动作启动；
- 旧 selection/query 的任务可取消；
- Hidden 只允许系统事件等待；
- Tray 图标本身不驱动周期性 repaint。

---

# 73. GUI 内存预算分解

为了防止“功能越来越多，GUI 越来越重”，预算按类别冻结：

```text
Base UI state                目标 <= 20 MB
Search/session state         目标 <= 8 MB
Launcher decoded bitmap cache <= 32 MB
Full Search decoded bitmap cache <= 64 MB
Preview transient buffers    默认 <= 64 MB，可按任务临时提高后回落
History/saved-query state    MB 级以内
```

这些数值是产品预算，不要求内存分配器逐字节匹配；Benchmark 以 RSS 和稳态回落为准。

禁止：

- 每个 Search Session 建独立缩略图缓存；
- 保存完整 result objects 的无限历史；
- 把所有 metadata 预加载到 GUI；
- 为不可见 Gallery item 解码大缩略图；
- Preview 关闭后继续保留全分辨率图像。

---

# 74. 当前 ps-gui 源码与 v1.3 目标差距

基于 2026-09-25 提供的前端源码，以下性能骨架应保留：

- Quick Search / Full Search；
- 单一 QueryRunner；
- 20 ms bounded coalescing；
- lexical → fused streaming；
- stale generation drop；
- visible-order freeze；
- selection 按 object ID 恢复；
- Preview settle gate；
- bounded IPC；
- async thumbnail cache；
- event-driven repaint；
- hidden-to-tray idle 近 0 CPU 方向。

### v1.3 唯一新增架构差异：渲染 Host 去 GPU 化

2026-09-25 源码快照中的业务 UI 状态机、查询、IPC、托盘、热键、Preview gate、缩略图任务、Shell adapter 与结果交互逻辑继续保留。GPU-free 修订只要求替换/隔离当前应用侧 GPU renderer/window render host。

当前源码快照包含 `eframe`，并带有针对 `wgpu_integration.rs` 的 vendored patch；该路径与 v1.3 的 GPU-free 硬约束冲突。迁移时 SHOULD：

1. 保持 `App`/ViewModel、`QueryRunner`、IPC、filter、active-result、duplicate hover 状态机、tray/hotkey/shell 逻辑的数据结构和行为不变；
2. 把窗口生命周期、输入事件、CPU/原生 2D painter 做成可替换 Host 层；
3. 逐步替换 `eframe::run_native` / wgpu paint path，而不是重写搜索与交互业务；
4. 图片/Preview 缓存沿用现有 bounded 异步机制，只把 GPU texture 表达改成 CPU decoded bitmap/native image handle；
5. 迁移完成的验收条件是：进程不创建应用侧 GPU context/device/surface，现有功能和性能 SLA 不退化。

这项差异属于 **集中式渲染层调整**，不改变 v1.2 已冻结的产品功能和用户交互。

### v1.3 P0：先完成极简 Launcher 产品化

1. Tray/Menu Bar 正式常驻生命周期。
2. Hotkey 唤起时只显示 search box。
3. Result panel 动态高度 + clip reveal。
4. 固定五类 Tab。
5. Result row 新视觉与 last-input-wins Active Result。
6. Exact Duplicate `×N + chevron`。
7. configurable hover expand + manual pinned expand。
8. 四项 Quick Search context menu。
9. Windows/macOS/Linux Reveal & Select adapter。
10. Windows native Shell context menu host。
11. Open Terminal Here adapter + Settings terminal preference。
12. Global Hotkey capture/register/persist。
13. Settings 中 Scan / Exclude directories。

### P1：复杂搜索价值

Match Evidence、四层 Inspector、Context Lens、List/Gallery/Details、Saved Search、Find Similar。

### P2：工作台能力

Search Sessions、Advanced Builder、Timeline、File Buffer、Smart Collections、Tags/Notes、文档类型专用 Preview。

原则：先把每天几十次使用的 Launcher 做到顺滑、稳定和漂亮，再扩展低频工作台功能。

---

# 75. 新版 Full Search 参考线框

```text
┌────────────────────────────────────────────────────────────────────────────────────┐
│ ← →  🔎 去年宠物险欺诈报告                         ☆ Save   Session 2   Ctrl+K   │
│ [文档 ×] [2025 ×] [Work ×]          + Refine       List ▾  Relevance ▾            │
├───────────────┬───────────────────────────────────────┬────────────────────────────┤
│ REFINE        │ RESULTS                               │ INSPECTOR                  │
│               │                                       │ Preview Matches Info Rel   │
│ Type          │ ▣ 宠物险欺诈风险分析报告.docx         │                            │
│ ☑ Document    │   正文 · “…高风险医院存在…”          │ 宠物险欺诈风险分析报告     │
│ □ PDF         │   Work/Insurance · 2025-11-18        │                            │
│               │   [4 versions] [2 locations]          │ Match 1 / 6                │
│ Date          │                                       │ “…重复理赔、虚假诊疗…”     │
│ ● 2025        │ ▣ 宠物险反欺诈专项汇报.pptx           │                            │
│               │   Slide 18 · “…异常网络…”             │ [Prev] [Next]              │
│ Source        │                                       │                            │
│ ☑ Work        │ ▣ hospital_network.png                │ Related                    │
│               │   图片内容 · 医院 / 网络 / 异常节点  │ Similar 12                 │
│ Saved         │                                       │ Versions 4                 │
│ ▸ Work Docs   │                                       │ Same folder 7              │
├───────────────┴───────────────────────────────────────┴────────────────────────────┤
│ Buffer 3    28+ results · semantic refined                 Index ready · 42 ms      │
└────────────────────────────────────────────────────────────────────────────────────┘
```

这里的功能密度来自面板和层级，不来自首屏堆满按钮。

---

# 76. Action Panel 参考线框

```text
┌──────────────────────────────────────────────┐
│ Actions for “报告最终版.docx”               │
│ 🔎 type to filter actions…                  │
├──────────────────────────────────────────────┤
│ ↵  Open                                     │
│    Quick Look                               │
│    Reveal in Explorer/Finder                │
│    Copy Path                                │
│ ─────────────────────────────────────────── │
│    Find Similar                             │
│    Search This Folder                       │
│    Show Versions (4)                        │
│    Show Duplicates (2)                      │
│ ─────────────────────────────────────────── │
│    Favorite                                 │
│    Add to Collection…                       │
│    Add Tag…                                 │
│ ─────────────────────────────────────────── │
│    Open With…                               │
│    Rename                                   │
│    Move…                                    │
│    Move to Trash…                           │
└──────────────────────────────────────────────┘
```

动作列表按对象类型和可用 capability 动态生成；不可用动作不占位置。

---

# 77. 快捷键基线

Quick Search 的快捷键面保持极小：

| 快捷键 | 动作 |
|---|---|
| 用户自定义 Global Hotkey | 显示/隐藏 Quick Search |
| `↑ / ↓` | Active Result |
| `Enter` | 打开 |
| `Ctrl/⌘+Enter` | Reveal & Select |
| `Right / Left` | Duplicate group 展开/折叠 |
| `Ctrl/⌘+1..5` | 类型 Tab |
| `Ctrl/⌘+L` | 聚焦 query |
| `Esc` | 关闭临时层/隐藏 |

Full Search 可继续使用：

- `Ctrl/⌘+K` Action Panel；
- `Space` Quick Look；
- `Ctrl/⌘+T/W` Session；
- `Alt/Option+Left/Right` Back/Forward；
- `Ctrl/⌘+1..4` View mode。

Global Hotkey 与其他可配置快捷键必须在 Settings 中显示当前值、冲突状态与恢复默认。

---

# 78. 商业 GUI 验收新增场景

除原有场景外，必须增加：

### 场景 H：从一个文件继续找

```text
找到旧版报告
→ Related / Find Similar
→ 看到新版、同项目材料和版本族
→ 无需重新猜关键词
```

### 场景 I：复杂条件复用

```text
建立“最近30天 Work 下的大型 PDF/PPT”
→ Save Search
→ 下次直接打开最新结果
```

### 场景 J：一次挑选多个结果

```text
多个查询中加入 Buffer
→ 一次 Copy Paths / Add to Collection
→ 不需要先打开 Explorer/Finder 收集
```

### 场景 K：正文中多个命中

```text
搜索一段术语
→ Matches 显示 7 处命中
→ Preview Folding 直接比较上下文
→ 只打开真正需要的文件
```

### 场景 L：只记得大概日期

```text
搜索主题
→ Timeline
→ 定位到 2025 年 11 月附近
→ 再用同时间 Context 找到伴随文件
```

### 场景 M：多任务并行

```text
Session A 找合同
Session B 找图片
Session C 比较版本
→ 切换时不重新输入、不重新加载所有缩略图
```

### 场景 N：功能丰富但空闲无代价

```text
开启过 Gallery / PDF preview / Find Similar
→ 全部关闭并隐藏窗口
→ CPU≈0，持续磁盘 IO=0，RSS 回落到预算内
```

---

# 79. 功能价值与资源代价决策矩阵

新功能进入正式产品前必须回答两件事：提升了哪类“找到目标”的概率/速度，以及关闭后是否仍有资源成本。

| 功能 | 用户价值 | 常态资源代价 | 决策 |
|---|---|---:|---|
| Match Evidence | 极高 | 低 | 必须 |
| Matches/Folding Preview | 极高 | 按需 | 必须 |
| Context Lens | 极高 | 按需 | 必须 |
| Find Similar | 高 | 按需 | 必须 |
| Saved Search | 高 | 极低 | 必须 |
| Search Sessions | 高 | 低 | 必须 |
| File Buffer | 高 | 极低 | 必须 |
| Timeline | 中高 | 按需 | 应当 |
| Custom columns | 中高 | 低 | 应当 |
| Animated transitions | 低 | 持续 repaint / wakeup 风险 | 默认禁用/极少 |
| Live waveform for every audio row | 低 | 高 | 禁止 |
| Auto video preview on hover | 低 | 高 | 禁止 |
| Always-on AI assistant panel | 低/偏离目标 | 高 | 禁止 |

---

# 80. Platform Shell Adapter 权威接口

GUI 只调用抽象动作：

```text
open_target(target)
reveal_and_select(target)
show_native_context_menu(target, screen_pos)
open_terminal_here(target)
```

平台细节集中在 `PlatformShellAdapter`；UI 禁止自行拼接 `explorer.exe`、`open`、`xdg-open` 等命令作为主实现。

Capability：

```text
OpenTarget
RevealAndSelect
NativeFileContextMenu
OpenTerminalHere
Tray
GlobalHotkey
```

UI 只展示当前平台确实支持的 capability。

---

# 81. Reveal & Select 跨平台规范

## 81.1 Windows

主实现：`SHOpenFolderAndSelectItems`。

语义：打开 Explorer 父目录并选中指定 item。目录结果执行 Reveal 时同样优先在父目录中选中该目录；Open 则直接打开目录。

禁止把 `explorer.exe /select,...` 作为主实现；只可作为最后兼容 fallback。

## 81.2 macOS

主实现：`NSWorkspace.activateFileViewerSelectingURLs`。

Finder 被激活后打开相应窗口并选中目标。

## 81.3 Linux Desktop

首选：D-Bus `org.freedesktop.FileManager1.ShowItems`，传入 `file://` URI。

失败降级：

```text
ShowItems failed / service unavailable
→ open parent directory with desktop default handler
```

降级后允许无法保证 selection，但必须完成“打开所在目录”。平台诊断页可显示 fallback 原因；普通用户不弹技术错误。

---

# 82. Windows Native Shell Context Menu

Windows 的“系统右键菜单…”必须调用 Shell 的真实对象菜单，而不是复制外观。

实现链：

```text
target path
→ PIDL / parent IShellFolder
→ GetUIObjectOf(IContextMenu)
→ QueryContextMenu
→ TrackPopupMenuEx
→ InvokeCommand
```

优先获取：

```text
IContextMenu3
→ IContextMenu2
→ IContextMenu
```

并转发菜单相关消息，使 owner-draw / dynamic submenu / 第三方 Shell Extension 正常工作。

执行命令后行为完全交给 Shell/扩展；OmniRepere 不重新解释系统 verb。

线程模型必须满足 Windows Shell/COM 要求，建议由专用 STA + message pump 承载；不得在搜索热路径同步等待第三方 Shell extension 初始化。

Windows 11 说明：该能力保证 Shell 功能兼容，不承诺复制 Explorer 顶层现代右键菜单的视觉容器。

macOS/Linux 当前没有与 Windows `IContextMenu` 同等级的公开通用接口，因此 `NativeFileContextMenu=false`，UI 不显示该动作；禁止模拟鼠标或要求高权限辅助功能来伪造。

---

# 83. Open Terminal Here

目标目录规则：

```text
if target is directory:
    cwd = target
else:
    cwd = parent(target)
```

## Windows

System Default：以 `%COMSPEC%`/系统 shell 启动并设置 `cwd`，由系统默认 terminal host 接管。若用户在 Settings 显式选择 Windows Terminal，可使用 `wt -d <cwd>`。

## macOS

System Default 使用系统 Terminal 能力打开目录；Settings 可选择已知终端或 Custom command。

## Linux

优先调用 `xdg-terminal-exec --dir=<cwd>`；由于 Default Terminal Execution Specification 仍处 proposed 状态，必须保留桌面环境/常见 terminal fallback 与 Custom command。

安全：

- 路径必须作为结构化参数传递，不通过未转义 shell 拼接；
- 不自动执行文件；
- 仅设置工作目录并启动终端。

---

# 84. Tray / Menu Bar 交互规范

左键/主激活动作：显示或隐藏 Quick Search。

右键菜单：

```text
搜索
打开完整搜索
设置
────────────
暂停索引
────────────
退出 OmniRepere GUI
```

“退出 GUI”默认不停止 Backend daemon；完全停止服务属于 Settings/高级能力。

正常索引状态不改变图标动画；只有需要用户处理的错误 MAY 使用静态 attention variant。

Linux StatusNotifierItem 的最终可见位置由桌面环境 Host 决定，产品不承诺固定在某个像素位置。

---

# 85. Global Hotkey 自定义规范

Settings → Shortcuts：

```text
呼出 OmniRepere
[ Ctrl + Alt + Space ]   [重新设置]
```

点击重新设置后进入 capture mode，只接受含 modifier 的合法组合（平台允许的无 modifier 特例除外）。

提交必须采用事务式更新：

```text
try_register(new)
  success → unregister(old) → persist(new)
  failure → keep(old) → show conflict
```

用户必须能恢复默认快捷键。

Wayland 等需要 Portal/桌面授权的平台，授权失败要显示平台级说明，但不能让 GUI 崩溃或失去旧快捷键。

---

# 86. v1.2 Launcher 验收场景

### 场景 O：纯唤起

```text
hotkey
→ 只出现 search box
→ 无结果面板闪烁
→ 光标立即可输入
```

### 场景 P：输入后生长

```text
输入 2~3 个字符
→ first batch
→ tab + results 100~140 ms 向下展开
→ 超过最大高度后内部滚动
```

### 场景 Q：键鼠切换

```text
↓ ↓ 选择第 3 行
→ 鼠标静止在第 1 行也不抢焦点
→ 鼠标真正移动后切换 hover active
```

### 场景 R：重复项 hover

```text
hover exact duplicate row 1s
→ 展开物理位置
→ move away 300ms 后收起
→ click chevron 后固定展开
```

### 场景 S：Reveal

三平台优先做到打开默认文件管理器并选中指定目标；Linux provider 不支持时退化为打开父目录。

### 场景 T：隐藏态

```text
Launcher hidden 10 min
→ no repaint loop
→ continuous disk IO = 0
→ no preview/thumbnail task
→ hotkey 仍即时响应
```

---

# 87. 研究与竞品设计依据

新版除 v1.0 已采用的依据外，进一步吸收以下成熟交互：

1. **Alfred**：File Navigation、File Buffer、Recent Documents，说明“跨结果收集后统一操作”对高频文件工作流有价值。
2. **Raycast**：Root Search + richer File Search、统一 Action Panel，说明复杂动作可以隐藏在第二层而不污染主入口。
3. **Everything 1.5**：Folders、Filters、Preview、Thumbnails、Bookmarks、Run History，说明极低延迟搜索仍可拥有强筛选、重访与保存搜索能力。
4. **HoudahSpot**：可组合搜索条件、Templates、结果多视图、Info pane、Folding Text Preview、从 metadata 反向创建过滤条件，适合作为复杂个人文档检索的参考。
5. **Recoll**：Simple Search + Assisted Complex Search、保存/恢复查询、collapse duplicates、document history，说明简单入口与高级条件构造可以共用同一检索语义。
6. **PowerToys Command Palette**：Compact search box 可在需要时扩展为 richer page，验证“入口轻、深层展开”的桌面交互模式。
7. **DEVONthink**：See Also 类“从当前文档发现相关内容”的交互，支持 OmniRepere 将 Related/Find Similar 作为正式能力，但 OmniRepere 不采用其数据库式重 UI。

这些产品的功能不机械照搬。OmniRepere 的取舍标准始终是：**是否提高找到正确个人信息的速度，以及能否在未使用时接近零成本。**

平台 API 依据：

- Microsoft `SHOpenFolderAndSelectItems`: https://learn.microsoft.com/windows/win32/api/shlobj_core/nf-shlobj_core-shopenfolderandselectitems
- Microsoft `IContextMenu`: https://learn.microsoft.com/windows/win32/api/shobjidl_core/nn-shobjidl_core-icontextmenu
- Apple `NSWorkspace.activateFileViewerSelectingURLs`: https://developer.apple.com/documentation/appkit/nsworkspace/activatefileviewerselecting(_:)
- Freedesktop StatusNotifierItem: https://specifications.freedesktop.org/status-notifier-item/latest-single/
- Linux FileManager1 `ShowItems`: `org.freedesktop.FileManager1` D-Bus interface；不同文件管理器实现存在兼容差异，产品必须保留 fallback。
- `xdg-terminal-exec`: proposed Default Terminal Execution Specification/reference implementation；不可作为 Linux 唯一终端启动路径。

---

# 88. 原 v1.0 研究与竞品设计依据

本文档吸收的外部设计事实包括：

1. Nielsen Norman Group 对交互响应的经典时间尺度：约 0.1 秒具有直接响应感，约 1 秒仍可保持思路连续。
2. Apple Spotlight：全局快捷键、输入即搜、上下键导航、Space Quick Look、动态分类过滤、快速动作。
3. Raycast File Search：Root Search 与 richer File Search 双层体验；统一 Action Panel；Quick Look；详情面板。
4. Alfred File Search：关键词/文件导航、Space/Shift Quick Look、文件动作。
5. Everything：search-as-you-type、过滤器、Preview、Thumbnail/List 双视图、运行历史、文件夹上下文。
6. PowerToys Run：全局热键、键盘优先、上下文动作。
7. Personal Information Management 研究：个人文件检索长期存在较强目录导航偏好；用户经常通过小步上下文定向找到目标；文件重访具有明显集中性，因此 recent/frequent 对个人检索有价值。
8. Windows Search 的资源治理经验：后台索引应在高 CPU、高 IO、低内存、电池等条件下主动退让。

参考资料：

- Nielsen Norman Group, “Website Response Times” / “The 3 Response Time Limits in Interaction Design”.
- Apple Support, “Find what you need with Spotlight on Mac”, “Narrow your search results in Spotlight on Mac”, “Spotlight keyboard shortcuts on Mac”.
- Raycast Manual, “File Search”, “Action Panel”, “Keyboard Shortcuts”.
- Alfred Help, “File Search”, “Previews and QuickLook”.
- voidtools Everything documentation, “Using Everything”, “Searching”, “Results”, “Options”.
- Microsoft Learn, “PowerToys Run Quick Launcher for Windows”, “Windows Search overview”, “Troubleshoot Windows Search performance”.
- Bergman et al., 2008, “Improved search engines and navigation preference in personal information management”, ACM TOIS.
- Teevan et al., 2004, “The perfect search engine is not enough: a study of orienteering behavior in directed search”, CHI.
- Fitchett & Cockburn, 2015, “An empirical characterisation of file retrieval”, IJHCS.
- Chen et al., 2012, “Context-aware Search for Personal Information Management Systems”, SDM.

---

# 89. 最终产品判断标准

商业完整性至少同时满足：

- Quick Search 唤起时视觉上只有一个搜索框，功能复杂度不外泄；
- 输入后结果自然生长，键盘、鼠标、重复聚合和系统动作均无需学习复杂界面；

- 3 秒内可以完成最常见“唤起→输入→打开”；
- 复杂查询无需记忆语法也能构造；
- 找到一个接近目标的对象后可以沿上下文继续定位；
- 多结果可以收集、比较、批量处理；
- 查询可以保存、复用、组织；
- 文档/图片/视频/音频都能在打开原应用前判断命中位置；
- 上述高级能力未使用时，不显著增加空闲 CPU、IO 和内存，并保持应用侧 GPU 依赖为 0。

当用户评价 OmniRepere 时，目标体验应是：

> **“我只要记得一点点线索，按下快捷键开始打字，它马上就把最可能的东西摆在面前；如果第一下没找到，我可以沿着文件的时间、位置、版本和相似内容继续缩小范围，而且电脑几乎感觉不到它在后台工作。”**

如果某项 GUI 功能增加了视觉复杂度、持续资源占用或操作步骤，却没有明显提高“找到正确内容”的速度与确定性，应当删除或降级为次级功能。

这条原则高于装饰性视觉、功能数量和技术展示。

---

# 90. v1.2 → v1.3 最小变更对齐表

本节用于已经按 v1.2 开发的代码快速核对。除下表列出的项目外，v1.2 原有设计视为 **原样继承**。

| 范围 | v1.2 | v1.3 | 对现有业务实现影响 |
|---|---|---|---|
| 产品功能 | Quick Search / Full Search、托盘、Tab、重复聚合、右键、Settings、Inspector 等 | **不变** | 无 |
| Launcher 交互 | 快捷键只弹搜索框，输入后生长 | **不变** | 无 |
| 结果与查询状态机 | streaming、generation drop、visible-order freeze | **不变** | 无 |
| 平台 Shell | Open / Reveal / Windows native context menu / Terminal | **不变** | 无 |
| 快捷键 | 可配置、事务式替换 | **不变** | 无 |
| 扫描/排除目录 | Settings 可维护 | **不变** | 无 |
| Full Search 高级能力 | Sessions / Builder / Inspector / Context / Similar / Buffer | **不变** | 无 |
| 图片缓存术语 | texture cache | decoded bitmap cache | 类型/命名调整；预算不变 |
| 资源目标 | CPU/RAM/IO + 曾允许应用 GPU renderer | CPU/RAM/IO；**应用 GPU 依赖=0** | Render Host 需要调整 |
| Idle 验收 | CPU/wakeup/IO/GPU/memory | CPU/wakeup/IO/memory + app graphics context/device=0 | 测试项调整 |
| 动画风险 | GPU 持续提交风险 | repaint/wakeup 风险 | 动画参数不变 |
| Framework | 文档未指定，但源码使用 eframe/wgpu 路径 | 文档仍不指定框架；实现必须提供 CPU/原生 2D 路径 | 仅渲染层迁移 |

## 90.1 明确保持不变的 v1.2 冻结项

以下项目 **不因 v1.3 修订重新设计**：

1. 托盘/Menu Bar 常驻；
2. Global Hotkey 只弹单一圆角搜索框；
3. 零输入无 Recent/Tab/结果空壳；
4. 输入后固定五类 Tab + 卷轴式结果生长；
5. Quick Search 最大 7~8 个可见结果并内部滚动；
6. last-input-wins Active Result；
7. Exact Duplicate `×N + chevron`、1 秒默认 hover-expand、manual pinned expand；
8. Quick Search 四项右键菜单及平台 capability 策略；
9. Reveal & Select 三平台实现语义；
10. 扫描/排除目录设置；
11. 自定义全局快捷键；
12. Match Evidence、Inspector、Context Lens、Find Similar；
13. Search Sessions / Saved Search / File Buffer / Advanced Builder；
14. Preview 分层、可取消、不可由 hover 触发重处理；
15. Lexical first / semantic refine / visible-order freeze；
16. 内存预算的数量级和 bounded cache 原则；
17. 所有跨平台 Shell 与终端动作设计；
18. 所有既有 UX 验收场景 O~T。

## 90.2 开发迁移边界

若当前实现已经完成约 80%，本次修订建议只把以下模块列入强制迁移范围：

```text
Window / Render Host
    ├─ GPU renderer initialization
    ├─ frame presentation
    ├─ image upload/texture abstraction
    └─ application-owned graphics resource lifecycle
```

以下模块原则上 **不进入重写范围**：

```text
Query / IPC
Search state machine
Result model
Ranking/refine handling
Tray / global hotkey
Settings data model
Duplicate expansion state
PlatformShellAdapter
Preview scheduling / cancellation
Thumbnail scheduling / LRU policy
Keyboard/mouse interaction semantics
Full Search product logic
```

如果渲染 Host 更换迫使上述业务层大量重写，应优先增加 adapter/compatibility layer，而不是借 v1.3 重新设计 GUI 业务架构。

