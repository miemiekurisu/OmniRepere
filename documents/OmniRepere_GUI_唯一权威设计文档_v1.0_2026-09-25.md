# OmniRepere GUI 唯一权威设计文档

**文档版本：v1.0**  
**日期：2026-09-25**  
**状态：GUI 产品与交互设计唯一权威基线（Authoritative）**  
**适用范围：Windows / macOS / Linux Desktop**  
**不包含：具体 GUI 框架选型、渲染后端实现细节、业务后端算法实现**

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
5. **低 CPU / RAM / GPU / IO 占用**
6. **跨模态结果的一致体验**
7. **高级能力可发现但不干扰普通用户**
8. **视觉美观与品牌表达**

视觉效果不得以持续 GPU 合成、频繁动画、全量缩略图解码或持续轮询为代价。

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

## 3.4 高频重访必须被利用

个人文件访问具有明显重访特征。空查询状态不应显示“请输入关键词”这种无价值空白页。

空查询应优先提供：

- 最近打开；
- 最近修改；
- 高频使用；
- 已固定；
- 最近搜索。

这些数据必须来自轻量本地状态，不得触发昂贵全库扫描。

---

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
- GPU 使用必须是事件驱动式，窗口隐藏时不得持续提交帧。
- 所有缓存必须有上限和淘汰策略。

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

---

# 6. 一级窗口体系

## 6.1 Quick Search（核心入口）

用途：

> 80% 的日常检索在这个窗口完成。

默认由全局快捷键唤起。

窗口特征：

- 无传统标题栏或极弱标题栏；
- 搜索框始终聚焦；
- 一屏最多显示约 7~10 条主要结果；
- 默认无永久左侧栏；
- 默认无大型 Preview；
- 可用键盘完成全部操作；
- Esc 隐藏窗口；
- 隐藏后保留进程仅用于低延迟再次唤起（用户可配置完全退出）。

推荐逻辑尺寸：

```text
宽：720~820 dp
最大高：520~620 dp
最小高：搜索框 + 3 条结果
```

窗口位置默认居中偏上；记忆用户最近移动位置。

## 6.2 Full Search（深度检索窗口）

用途：

- 复杂查询；
- 大量结果比较；
- Preview；
- 多条件筛选；
- 图片/视频 Gallery；
- 版本/重复关系；
- 上下文定向。

推荐默认尺寸：

```text
1180 × 760 dp
最小 960 × 640 dp
```

默认布局为两栏：

```text
Results + Preview
```

Filter/Facet 左栏默认折叠；只有用户主动展开或窗口足够宽时才常驻。

## 6.3 Settings / Sources

为低频管理界面，与搜索主路径隔离。

## 6.4 Onboarding

仅首次运行或没有 Source 时出现。

---

# 7. Quick Search 详细设计

## 7.1 基本布局

```text
┌──────────────────────────────────────────────────────────────┐
│ Search  搜索电脑上的任何内容…                               ⌘K  │
├──────────────────────────────────────────────────────────────┤
│ [全部] [文档] [图片] [视频] [音频]      [筛选] [展开窗口]   │
├──────────────────────────────────────────────────────────────┤
│ ▸ Result 1                                                   │
│   evidence/snippet                                           │
│   path · metadata                              version badge │
│                                                              │
│   Result 2                                                   │
│   ...                                                        │
├──────────────────────────────────────────────────────────────┤
│ ↑↓ 选择   Enter 打开   Space 预览   Ctrl/⌘K 更多操作       │
└──────────────────────────────────────────────────────────────┘
```

## 7.2 Quick Search 必须保持单焦点心智模型

打开后用户只需要做一件事：输入。

MUST NOT：

- 首屏出现树形目录；
- 首屏出现复杂设置按钮阵列；
- 自动弹出多列统计；
- 自动打开大图 Preview；
- 显示模型、向量、OCR、ASR 等技术名词；
- 让用户先选择“文件名搜索/正文搜索/语义搜索”。

搜索方式由系统自动决定。

## 7.3 空查询状态

默认最多显示三组，每组最多 3~4 项：

1. 最近使用；
2. 高频/固定；
3. 最近搜索。

若用户关闭历史记录：

- 只显示固定项目；
- 没有固定项目时显示极简提示与快捷键。

空查询禁止触发全库检索。

## 7.4 输入替换行为

Launcher 每次被重新唤起时：

- 默认全选上次 query，直接输入即可覆盖；
- Up Arrow 可召回历史 query；
- Esc 第一次清空/关闭临时面板，第二次隐藏 Launcher；
- 用户可在设置中选择“每次打开自动清空”。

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

同一逻辑内容存在多个位置、格式或版本时，默认只占一条主结果。

示例：

```text
年度报告最终版.docx                [3 个位置] [4 个版本]
```

## 13.2 两类关系必须分开

### Exact / Same Content

```text
相同内容 · 3 个位置
```

表示内容实质相同，只是物理位置不同。

### Version / Related Content

```text
相关版本 · 4
```

表示修改稿、不同格式、局部变化版本。

禁止将“完全重复”和“历史版本”混为同一个概念。

## 13.3 展开行为

Quick Search：

- 点击 badge 或按 `Right Arrow` 展开轻量子列表；
- 默认只显示 3 项，更多进入 Full Search。

Full Search：

- Inspector 中显示完整关系图/列表；
- 支持按时间排序；
- 清楚标记当前 canonical、最新修改、当前路径。

## 13.4 删除安全

GUI 不得因为“重复”自动提供一键批量删除作为主操作。

任何删除动作必须：

- 明确显示将删除的物理对象；
- 默认进入系统回收站；
- 与 ContentIdentity 主记录分离。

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

# 20. Action Model

每个结果至少有：

### Primary Action

```text
Enter → Open
```

### Standard Actions

```text
Space            Quick Look
Ctrl/⌘ + Enter    Reveal in Explorer/Finder/File Manager
Ctrl/⌘ + K        Action Panel
Ctrl/⌘ + C        Copy item/path (依上下文)
Ctrl/⌘ + I        Details
```

Action Panel 按对象类型动态展示：

- Open；
- Reveal；
- Open with；
- Copy path；
- Copy file；
- Add favorite；
- Add to collection；
- Add note；
- Find similar；
- Show versions；
- Show duplicates；
- Exclude path/source（高级）；
- Move to trash（低优先级、带确认）。

所有鼠标右键菜单与 Action Panel 使用同一 Action Registry。

---

# 21. 键盘交互

## 21.1 Quick Search

| 键 | 行为 |
|---|---|
| Global hotkey | 显示/隐藏 Launcher |
| ↑ / ↓ | 切换结果，输入焦点不丢失 |
| Enter | 打开 |
| Space | Quick Look |
| Ctrl/⌘K | Action Panel |
| Ctrl/⌘Enter | Reveal |
| Tab | 在 filter chips / action 控件间移动 |
| Esc | 关闭临时层；再次 Esc 隐藏窗口 |
| Ctrl/⌘L | 回到搜索框并全选 |
| Ctrl/⌘1..5 | 可选快速类型过滤 |
| / | 打开筛选入口（输入为空或特定上下文） |

## 21.2 焦点原则

- Arrow 导航结果时，文本插入焦点逻辑上仍属于 search；
- 继续输入必须直接修改 query，无需手动点回输入框；
- 任何 Popup 关闭后恢复原焦点和 selection。

---

# 22. 鼠标、触控板与拖放

MUST 支持：

- 单击选中；
- 双击打开；
- 右键 actions；
- 拖动文件结果到外部应用/桌面；
- 拖动图片/文件到搜索框可作为“找相似”入口（后端能力存在时启用）。

Hover 禁止触发重 IO，仅可改变轻量视觉状态。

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

空查询不应像普通搜索网站一样空白。

优先顺序：

```text
Pinned
Recent opened
Recent modified
Frequent revisits
Recent queries
```

每项仍是标准 Result Card，减少学习成本。

用户可关闭“使用本地访问历史优化结果”；关闭后不显示由历史推断出的高频项。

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

# 26. Sources 管理

Sources 页面承担：

- 本地磁盘；
- 目录；
- 移动盘；
- NAS；
- 后续 connectors。

每个 Source 显示：

```text
名称
路径/类型
在线状态
索引级别
最近同步/扫描
排除规则
```

常见操作：

- Add；
- Pause indexing；
- Re-scan；
- Exclude；
- Remove source；
- Open location。

删除 Source 默认只删除 OmniRepere 索引，不删除原文件。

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

设置页面固定分组：

## General

- 开机启动；
- Launcher 行为；
- 语言；
- 默认打开方式。

## Search

- 默认范围；
- 历史；
- fuzzy；
- semantic；
- hidden files；
- default filters。

## Sources

跳转 Source 管理。

## Indexing & Performance

默认只暴露三档：

```text
Adaptive（默认）
Quiet
Fast indexing
```

并提供：

- 电池供电时暂停深索引；
- 全屏/游戏时降低后台活动；
- 手动 Pause。

## Appearance

- System / Light / Dark；
- 紧凑/标准密度；
- Preview 默认状态；
- Reduced motion。

## Privacy

- 本地历史；
- Notes/Bookmarks；
- 排除目录；
- 清理搜索历史；
- 清理 Preview cache。

## Shortcuts

- Global Hotkey；
- Quick Search actions。

## Advanced / Diagnostics

- Index details；
- Logs；
- Model status；
- Rebuild；
- Export diagnostics。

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
Fast
Calm
Dense
Precise
Native-feeling
```

不采用：

- 大面积毛玻璃；
- 高饱和霓虹；
- 巨大卡片；
- 手机 App 式留白；
- 每个结果都带圆角大卡；
- AI 产品常见聊天气泡风格。

## 31.2 信息密度

桌面端以效率优先：

- 标准结果行 60~72 dp；
- Compact 可降到约 48~56 dp；
- Gallery cell 160~220 dp 自适应。

## 31.3 Spacing Token

```text
4 / 8 / 12 / 16 / 24 / 32
```

## 31.4 圆角

```text
small control: 6~8
search surface: 10~12
large panel: 10~14
```

不要所有元素都圆成胶囊。

## 31.5 字体

必须使用系统字体优先。

标题、正文、metadata 形成三层：

```text
Title      14~15 sp medium
Body       12~13 sp
Metadata   11~12 sp muted
```

## 31.6 颜色

- 主题跟随系统；
- Accent 用于 selection、focus、核心 evidence；
- Match highlight 使用低饱和背景或字重，不使用刺眼黄色整段涂抹；
- 状态颜色必须同时有图标/文字，不能只依赖色彩。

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

产品逻辑一致，快捷键和系统动作适配平台。

## Windows

- Reveal → Explorer；
- 默认 `Alt+Space` 不强占系统/PowerToys 冲突，安装时检测并建议快捷键；
- 支持 Windows 原生拖放。

## macOS

- Reveal → Finder；
- 默认使用 Command 系快捷键；
- Quick Look 交互习惯保持 Space；
- 尊重系统 Accent / Reduce Motion。

## Linux

- Reveal → 默认 File Manager；
- Wayland/X11 快捷键差异由平台适配层解决；
- GUI 功能不得因为无 GNOME/KDE 专属 API 而被裁剪核心搜索体验。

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

## 43.4 快捷键冲突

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
- GPU；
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

## v0.1 GUI

必须：

- Quick Search；
- filename/path/content list；
- streaming results；
- keyboard navigation；
- basic preview；
- open/reveal；
- basic filters；
- indexing status；
- settings/sources；
- exact duplicate badge。

## v0.5 GUI

增加：

- semantic evidence；
- OCR；
- photo Gallery；
- ContentIdentity 完整聚合；
- version UI；
- Context view；
- richer preview。

## v1.0 GUI

完整：

- Windows/macOS/Linux 一致产品；
- document/photo/audio/video unified results；
- ASR/video timestamps；
- semantic refinement；
- full Context / versions / duplicates；
- commercial-quality onboarding、settings、error recovery、accessibility。

---

# 50. 冻结决策清单

以下决策在 v1.0 作为权威基线冻结：

1. **Quick Search + Full Search 双界面。**
2. **默认统一结果流。**
3. **Match Evidence 是一等 UI。**
4. **ContentIdentity 默认折叠。**
5. **Exact duplicate 与 Version 分开展示。**
6. **Search-as-you-type。**
7. **Lexical first，semantic refine。**
8. **用户交互后禁止可视结果跳动。**
9. **Full Search 默认 Results + Preview 两栏，Filter 按需展开。**
10. **List 默认，视觉内容可切 Gallery。**
11. **Context / Orienteering 是正式产品能力。**
12. **Preview 分层、可取消、按需加载。**
13. **视频/大图/完整 PDF 禁止在扫结果时自动重处理。**
14. **空查询展示 recent/frequent/pinned。**
15. **GUI 静止时事件驱动，不持续重绘。**
16. **禁止默认显示内部 ranking 分数。**
17. **禁止用精确总命中数阻塞第一屏。**
18. **主搜索路径禁止暴露 OCR/ASR/vector 等技术概念。**
19. **主界面不采用聊天式交互。**
20. **GUI 设计必须同时满足搜索体验和资源预算。**

---

# 51. 参考线框

## 51.1 Launcher

```text
┌────────────────────────────────────────────────────────────────┐
│ Search  去年做的宠物险欺诈报告                                ×   │
├────────────────────────────────────────────────────────────────┤
│ [全部] [文档] [图片] [视频] [音频]         [筛选]   [↗ 展开] │
├────────────────────────────────────────────────────────────────┤
│ [DOC] 宠物险欺诈风险分析报告.docx                                │
│    正文 · “…高风险医院存在重复理赔、虚假诊疗…”                │
│    Work/Insurance/Pet · 2025-11-18          [3 个相关版本]     │
│                                                                │
│ [PPT] 宠物险反欺诈专项汇报.pptx                                  │
│    正文 · “…宠物医院异常网络及高频理赔关系…”                  │
│    Presentation/2025                                           │
│                                                                │
│ [IMG]  pet_hospital_network.png                                   │
│    图片内容 · 关系网络 / 医院 / 异常节点                      │
│    Work/Insurance/Pet/Images                                   │
├────────────────────────────────────────────────────────────────┤
│ ↑↓ 选择   Enter 打开   Space 预览   Ctrl/⌘K 更多             │
└────────────────────────────────────────────────────────────────┘
```

## 51.2 Full Search

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ Search 摩托车追逐                                      [类型] [时间] [来源]    │
│ [全部] [文档] [图片] [视频] [音频]        List ▾      Relevance ▾           │
├────────────────────────────────────────┬─────────────────────────────────────┤
│ [VID] Movie A.mkv                         │ Movie A.mkv                         │
│   画面 · 夜间道路 / 摩托车 / 追逐       │ ┌────────────────────────────────┐ │
│   01:42:16 · 3 个相关场景               │ │          key frame             │ │
│                                        │ └────────────────────────────────┘ │
│ [VID] Movie B.mp4                         │ Best match 01:42:16               │
│   字幕 · “…追上那辆摩托…”              │                                    │
│                                        │ Evidence                           │
│ [IMG] frame_export.jpg                    │ 画面：摩托车 / 夜间街道           │
│   图片内容 · 摩托车 / 夜景              │                                    │
│                                        │ Context                            │
│                                        │ [同目录] [相似场景] [同时间]      │
│                                        │                                    │
│                                        │ [Open] [Reveal] [More…]           │
└────────────────────────────────────────┴─────────────────────────────────────┘
```

---

# 52. 研究与竞品设计依据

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

# 53. 最终产品判断标准

当用户评价 OmniRepere 时，目标体验应是：

> **“我只要记得一点点线索，按下快捷键开始打字，它马上就把最可能的东西摆在面前；如果第一下没找到，我可以沿着文件的时间、位置、版本和相似内容继续缩小范围，而且电脑几乎感觉不到它在后台工作。”**

如果某项 GUI 功能增加了视觉复杂度、持续资源占用或操作步骤，却没有明显提高“找到正确内容”的速度与确定性，应当删除或降级为次级功能。

这条原则高于装饰性视觉、功能数量和技术展示。

