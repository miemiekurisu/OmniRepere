# OmniRepere GUI 交互指南与效果图 v1.4.2

**2026-10-17 · 本次重点：切换类型过滤导致闪烁、窗口高度突变的低资源修复方案。**

**2026-11-28 修订：** 重复/相似版本改为单击展开、悬停展开退役；指南 §7、§10.4、§11、§12、§15、§16、§17 已同步，详见正文修订说明。

**2026-12-21 修订：** 移除“扩展浏览 / 完整搜索”双形态，只保留单一搜索界面；托盘菜单仅保留搜索、设置、暂停索引、退出，快捷键表移除 Ctrl+Enter。

## 内容

- `OmniRepere_GUI_Interaction_Guide_v1.4.2.md`：完整统一交互规范（替代 v1.4.1），新增 2.4.2–2.4.7 修复章节及 T30–T42。
- `Animation_Flicker_Fix_Checklist.md`：一页实施与排障清单，优先用于代码审查。
- `screenshots/01_...png` 到 `screenshots/08_...png`：保留此前确认的 8 张 UI 设计图；其中 06 托盘菜单已按“仅搜索”更新，其余图片内容未重新设计。
- `settings/README.md`：设置页六个页签与底部状态栏的逐项图解，含脱敏截图。
- `SCREENSHOT_INDEX.jpg`：效果图总览。
- `SHA256SUMS.txt`：各文件 SHA-256，用于完整性校验。
- `Presentation_Layer_Gap_Assessment_v1.md`：展现层逐项差距评估与实施后状态，从属于 `documents/audit/documents/OmniRepere_GUI_唯一权威设计文档_v1.4.md`，记录每条判定的实测证据与已作废方案，不是第二设计权威。

## 阅读顺序

1. v1.4.2 §2.4.2–2.4.5：Tab 筛选几何冻结、异步结果原子提交、时间参数。
2. v1.4.2 §2.4.6–2.4.7：Windows 去闪烁、Rust 伪代码。
3. 验收 T30–T42；其余规范及效果图继续有效。

注意：v1.4.2 只修改交互/Window Host 指导，不要求后端/IPC/查询模块重写。工程参数为建议初值，未经你的最新 Windows GUI 实测。

`SHA256SUMS.txt` 冻结的是 v1.4.2 规范正文与本目录 8 张效果图；`Presentation_Layer_Gap_Assessment_v1.md` 是每轮更新的活文档，有意不纳入校验清单。
