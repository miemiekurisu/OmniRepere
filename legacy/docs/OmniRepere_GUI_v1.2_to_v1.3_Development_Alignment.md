# OmniRepere GUI v1.2 → v1.3 开发对齐清单

**日期：2026-09-30**  
**目标：以现有约 80% 实现为基础，仅完成 GPU-free 前端修订，避免业务 GUI 重构。**

## 1. 结论

v1.3 是对 v1.2 的最小修订。产品功能、窗口体系、Quick Search、Full Search、托盘、快捷键、类型 Tab、重复聚合、右键菜单、Reveal & Select、扫描/排除目录、Inspector、Context Lens、Search Sessions、File Buffer 等设计不重新规划。

唯一集中式架构变化：

```text
Current Window / Render Host
        ↓
remove application-owned GPU renderer
        ↓
CPU software raster / OS-native 2D Host
```

OmniRepere 自身进程不创建 OpenGL / Direct3D / Vulkan / Metal / WebGPU context/device/surface，不建立 VRAM/texture 常驻预算。系统 DWM / WindowServer / compositor 自己是否使用硬件加速不属于 OmniRepere 应用依赖。

## 2. 当前源码的集中差异

2026-09-25 `ps-gui` 快照：

- `Cargo.toml` 依赖 `eframe`；
- `FRAMEWORK_NOTES.md` 明确冻结 `eframe/egui 0.36.1`；
- vendored patch 包含 `eframe-patches/native/wgpu_integration.rs`；
- `main.rs` 使用 `eframe::run_native(...)`；
- hidden-start 修复位于 wgpu integration paint 路径。

因此当前源码与 v1.3 的冲突集中在 Window/Render Host，不在搜索与交互业务层。

## 3. 强制迁移范围

```text
Window / Render Host
├─ GPU renderer initialization
├─ frame presentation
├─ GPU image/texture upload abstraction
└─ application-owned graphics resource lifecycle
```

目标：

- CPU 软件栅格或 OS-native 2D；
- event-driven repaint；
- hidden 时无绘制；
- decoded image 保存在 bounded CPU bitmap/native image cache；
- 无 app-owned GPU context/device/surface；
- 没有独立 GPU 时核心 UI 仍可运行。

## 4. 原则上不进入重写范围

```text
Query / IPC
Search state machine
Result model
QueryRunner
20 ms bounded coalescing
lexical → fused streaming
stale generation drop
visible-order freeze
selection by object ID
Tray / global hotkey
Settings data model
Duplicate hover/manual expansion state
PlatformShellAdapter
Preview settle / cancellation
Thumbnail scheduling / LRU policy
Keyboard/mouse last-input-wins semantics
Quick Search product logic
Full Search product logic
```

如果更换 Render Host 导致这些模块需要大量改写，应优先建立 adapter/compatibility layer。

## 5. v1.2 功能逐项对齐

| 功能 | v1.3 状态 | 代码策略 |
|---|---|---|
| Tray/Menu Bar 常驻 | 保留 | 不动业务逻辑 |
| Global Hotkey | 保留 | 不动注册/持久化语义 |
| 只弹搜索框 | 保留 | 不动状态机 |
| 输入后 5 类 Tab + 结果生长 | 保留 | 绘制实现迁移 |
| 7~8 条可见结果 + 滚动 | 保留 | 绘制实现迁移 |
| Active Result last-input-wins | 保留 | 不动状态逻辑 |
| Exact Duplicate ×N | 保留 | 不动数据语义 |
| Hover 1s 展开 + manual pinned | 保留 | timer/state 不动 |
| Quick Search 四项右键菜单 | 保留 | 不动动作语义 |
| Reveal & Select | 保留 | 不动 PlatformShellAdapter |
| Windows Native Context Menu | 保留 | 不动 Shell/COM 设计 |
| Open Terminal Here | 保留 | 不动平台 adapter |
| Scan/Exclude directories | 保留 | 不动 Settings 语义 |
| Match Evidence | 保留 | 不动协议语义 |
| Inspector | 保留 | 仅画面 Host 迁移 |
| Context Lens | 保留 | 不动业务模型 |
| Find Similar | 保留 | 不动业务模型 |
| Search Sessions | 保留 | 不动 session state |
| File Buffer | 保留 | 不动 ID 集合逻辑 |
| Preview lazy-load | 保留 | GPU texture → CPU bitmap/native image |
| Gallery | 保留 | viewport virtualized + CPU bitmap cache |

## 6. 资源预算对齐

v1.2 数量级不变：

```text
Base UI state                   target <= 20 MB
Search/session state            target <= 8 MB
Launcher decoded bitmap cache          <= 32 MB
Full Search decoded bitmap cache       <= 64 MB
Preview transient buffers       default <= 64 MB, reclaimable
```

新增硬条件：

```text
application-owned GPU context/device/surface = 0
application-owned VRAM budget                = 0
```

## 7. Idle 验收

隐藏 30 分钟：

```text
CPU ≈ 0
periodic high-frequency wakeup = 0
continuous disk IO = 0
preview/thumbnail task = 0
application graphics context/device = 0
memory does not grow
hotkey remains responsive
```

## 8. 动画对齐

参数保持不变：

- result panel `100~140 ms` clip/height reveal；
- hover/focus `80~120 ms`；
- duplicate group 轻量展开；
- Reduced Motion 可关闭。

实现约束变为：CPU/native 2D + bounded repaint ticks。动画结束立即停止 repaint，不为动效引入 GPU renderer。

## 9. 推荐迁移顺序

1. 抽离 App/ViewModel 与 renderer/window host 的直接依赖；
2. 保留现有输入、query、IPC、state machine 测试；
3. 建 CPU/native 2D Host 最小窗口：search box + text；
4. 接回 List/Tab/hover/keyboard；
5. 接回 CPU bitmap thumbnail/preview；
6. 接回 Full Search；
7. 移除 wgpu/glow/GPU renderer 初始化和 vendored paint patch；
8. 跑原 GUI 交互测试 + 新 GPU-free/idle 验收。

## 10. 完成定义

迁移完成需要同时满足：

- 产品行为与 v1.2 一致；
- v1.3 文档中的 90.1 冻结项无回归；
- 无应用侧 GPU context/device/surface；
- 隐藏态近 0 CPU、0 持续 IO；
- 原查询/IPC/交互测试继续通过；
- Launcher 热键、输入、首批结果 SLA 不退化。
