# UAT — Tab 切换帧时间基准（staging Release 22b82d8）

- 日期：2026-11-18（本地 06:03Z 采样，约 76 s）
- 实例：`_tmp\staging\OmniRepere\Release`，commit `22b82d8`，后端 4 进程同目录
- 触发方式：`OMNIREPERE_GUI_TABSELF=6`、`OMNIREPERE_GUI_TABSELFTERM=e`、`OMNIREPERE_GUI_TABSELFMS=2000`，走 `AdvanceTabSelfTest → ApplyTypeFilter` 与真实点击同一入口
- 日志：`_tmp/bench-results/tabwalk/20261118T060304Z/gui.log`（不提交）

## 环境状态

- `index-status`：object_docs=141155，content_docs=1293339，pending=0，heavy=0；重启后 census 重扫中（expected 16388 为本次扫描窗口）
- `models`：ready 6/6（bge/picodet/asr 已装载；ocr/clip/vlm 工件就绪按需装载）
- 采样时 GUI Private ≈ 92 MB；indexd 303 MB；queryd 330 MB（首次查询后 CLIP 文本塔装载）

## 结果（单位 ms；`us=` 字段为微秒，已换算）

| 阶段 | n | p50 | p95 | max |
|---|---|---|---|---|
| filter.switch（用户感知的整次切 tab） | 36 | 4.89 | 6.50 | 6.56 |
| filter.paint（重绘投影） | 36 | 3.84 | 5.04 | 5.28 |
| filter.tabs（IsChecked 写） | 36 | 0.27 | 0.37 | 0.52 |
| filter.dispatch（发请求） | 36 | 0.05 | 0.36 | 0.36 |
| filter.labels（标签文字） | 36 | 0.01 | 0.02 | 0.02 |

- 批次规模：candidates=50，一页 rows=7（文档/图片/视频/音频 tab 过滤后 0–7 行）。
- 单次 filter trace：`renderMs` 2.9–4.4 ms，`submitToRenderMs` 4.0–5.4 ms。

## 结论

- XAML 侧的 tab 切换成本已降到 5–7 ms，和 2026-10-26 的 32.9 ms、2026-10-30 的 7.5 ms 相比不再是指标瓶颈。
- 因此用户仍感知到的“卡”不来自 `SelectFilter`/投影重绘本身，最可能来自点击后 `DispatchSearch` 开启新 generation 的整链：防抖/稳定期（约 300 ms）+ 语义 refine 往返（实测首帧 34–66 ms）+ 卡片几何 refit（约 80 ms），以及预览/缩略图在真实素材上的解码。
- 下一步若要闭环，需在“预览面板开启 + 整页 50 行真实缩略图”的条件下重复本走查，并单独记录 `geom.card`/`rows.realized`/缩略图解码耗时。

## 复现命令（概要）

```powershell
# 1) 关闭 GUI（staging 后端随 GUI 退出，索引数据保留）
pwsh -NoProfile -File _tmp\close-omnirepere.ps1 <OmniRepere pid>
# 2) 带诊断环境变量启动同一 staging GUI，后端由 GUI 自动拉起
#    PS_GUI_ENDPOINT/PS_DAEMON_CONFIG 等来自 staging-env.ps1
# 3) 采样后关闭诊断实例，去掉环境变量重新启动正常实例
```

