# OmniRepere GUI：Tab 筛选闪烁修复实施与排查清单

**版本：v1.4.2 · 2026-10-17**

此文件仅用于快速实施与排查；完整规范和伪代码见 `OmniRepere_GUI_Interaction_Guide_v1.4.2.md` §2.4.2–§2.4.7，验收为 T30–T42。

## 首选修复顺序（低风险、增量改动）

1. [ ] 追踪并列出所有 OS Window resize 调用；合并成唯一 `WindowHost` 写者。
2. [ ] Tab 切换立刻高亮，`query_generation++`，失效旧数据及交互；保留当前 `display_height`。
3. [ ] 结果缓冲区临时空不等于确认 0 条；`Pending` 与 `EmptyConfirmed` 分开。
4. [ ] 新 filter 的 first usable batch 带 `(generation,filter)` 事务提交；后续阶段融合保留旧结果，不先显示空列表。
5. [ ] 用户连续切 Tab 时冻结高度 200ms；停止后延迟缩窗约 220ms（建议参数，需实测）。
6. [ ] 目标高度仅从固定行高与**已提交**结果数计算，不回读当前 viewport 可用高。
7. [ ] 收缩等待已确认的查询完成（如 Fused 最终批次），不能让 Lexical 的临时 2 条提前缩窗；几何动画从实际可见高度重定向；OS 物理 px 去重；单 tick 最多 resize 一次。
8. [ ] 处理 Windows 原生 `WM_ERASEBKGND` / 双缓冲 / 无多次显示中间帧；不得机械强开 `SWP_NOREDRAW`。
9. [ ] 若逐帧 resize 仍闪烁，Tab 切换改为一次最终 native resize；保留内容连续显示。
10. [ ] 绘制循环/动画完成后停下，无应用自己的 GPU context 或恒定 repaint。

## 必须保留的既有实现

- Search API、QueryRunner、IPC、流式 Top-K、ContentIdentity、ranking、可见排序冻结
- 固定的搜索框锚点；搜索结果始终纯列表；Preview 只在右侧
- 六类 Tab 及右侧预览 checkbox；Exact Duplicate hover/manual；四项右键菜单
- Tray、Hotkey、设置与平台 Shell adapter

## 查问题时记录

- 触发动作的时间戳、generation、active Tab、`Pending/Ready/EmptyConfirmed`
- 已提交有效行数、当前高度、目标高度、OS 物理像素高度
- native resize 请求数量、`WM_SIZE`、`WM_ERASEBKGND`、`WM_PAINT` 次数
- 是否有以 `used_size/available_height` 反推窗口尺寸的循环
- 是否只在 Win11、仅在 Win10、125%/150% DPI、远程桌面或软件渲染时复现

## 判定标准

**用户连续切换 6 类筛选，窗口不闪白、不掉回搜索框、不出现多段上下拉扯；最终高度正确，内容及时呈现，搜索框顶边位置稳定。**

前一版 v1.4.1 的 29 项验收仍保留；本轮再执行 T30–T42，总计 42 项。
