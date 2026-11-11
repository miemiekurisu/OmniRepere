# UAT 追加验收 — 命中 PDF 单页原版面渲染（PR-3）2026-11-11

**性质**：验收记录。未改 production code，未重启 staging 守护进程，未重索引。
**记录时间**：2026-11-11 14:30 CST
**源码基线**：`f991a4f`（含 `c87a908` PR-3），HEAD 验收时为 `f7f8d9d`
**被验收制品**：`_tmp/staging/OmniRepere/Release/OmniRepere.exe`
（2026-11-11 13:36:10，2,747,392 B）
**索引结构**：未改动。本轮为 GUI 呈现层功能，不涉及 index/DB schema。

---

## 1. 制品与源码一致性

staging 二进制内可直接检出 PR-3 的 WinRT 依赖与单元名：

| 探测串 | 命中 |
|---|---|
| `Windows.Data.Pdf` | 是 |
| `PdfPageRender` | 是 |

因此 staging 的 `OmniRepere.exe` 确实包含 `c87a908` 的 PDF 页渲染实现，不是旧制品。

## 2. LogicProbe 验收

探针在 XAML 初始化之前执行，不创建窗口、不连接 daemon，可直接对 staging 二进制运行：

```powershell
$r = '_tmp\staging\OmniRepere\Release'
Start-Process -FilePath (Join-Path $r 'OmniRepere.exe') `
  -ArgumentList @('--logic-probe','--case','pdfpage','--out',$out) `
  -WorkingDirectory $r -Wait -PassThru
```

### 2.1 `case=pdfpage`

```text
LOGICPROBE_RESULT case=pdfpage passed=49 failed=0
```

关键实测项：

| 断言 | 结果 |
|---|---|
| 真实 PDF fixture（`apps/ps-gui-native/tests/fixtures/pdf/one-page.pdf`）可达 | ok |
| 第 1 页渲染成功，`step == 0`（无失败步骤） | ok |
| 宽度保持请求值 768 px | ok |
| 高度非零且 <= 预览边长上限 | ok |
| 步长为 4 字节/像素，像素缓冲为单块有界缓冲 | ok |
| 画面非全白（文本与方框被解码保留） | ok |
| 第 2 页（越界）被文档自身页数拒绝，`step == 3` | ok |
| 预置取消令牌 → 立即放弃而非等到超时 | ok |
| 缺失源文件在 open 步骤失败（不抛穿调用） | ok |
| 页号合法性：0、1、内部页、末页、越界、未解析文档 | ok |
| 尺寸下限/上限/超限钳制、NaN/Inf/负宽高拒绝 | ok |
| 截止时间边界：未到期、早 1 ms、恰好到期、过期、时钟回退、零超时 | ok |

### 2.2 全量回归 `case=all`

```text
LOGICPROBE_RESULT case=all passed=5514 failed=0
```

全量 5,514 项无失败，PR-3 未回退既有呈现层逻辑（含 `previewcache`、
`docevidence`、`docpreview`、`resultdedupe`、`rownavigation`）。

## 3. 现场索引与模型状态（同一时刻）

```text
pong server=0.1.0 protocol=0.29
index paused=false object_docs=140436 content_docs=1289208 pending=0 heavy=0
heavy_in_flight=0 heavy_done=19865 census_settled=true
parse_failures=318 parse_failures_saturated=false extract_errors_session=0
models ready 6/6   (bge 已装载 / ocr 按需 / picodet 已装载 / clip 按需 / vlm 按需 / asr 已装载)
```

`data/` 合计 **2,209.2 MiB**：`content-index` 1,114.9、`textstore` 351.3、
`object-index` 283.3、`previews` 173.8、`engine-state` 126.3、`vectors.bin` 63.0、
`image-vectors.bin` 63.8、`dup-plane` 28.5 MB。

## 4. 文档索引报错复核

`data/logs/indexd.log` 全量扫描（6,922 行）：`ERROR` 8 条、`WARN` 7 条，
全部为网络盘 watcher 与瞬断路径：

- `notify::windows: unknown error in ReadDirectoryChangesW`（`\\?\UNC\...`，error 64）
- `source scan failed with a transient unreachable-root error`（`z:\OneDrive\`）
- `reconcile removed nothing: scan was incomplete`

无 docx/pptx/xlsx/pdf 解析失败。`extract_errors_session=0`。
`parse_failures=318` 为旧二进制遗留行，`parse_failures_saturated=false`，本轮未新增。

## 5. 资源读数（监控 PID 19856，`duration` 连续采样）

| 项 | 值 |
|---|---|
| 采样行数 | 765（4 进程 × 191 tick） |
| 合计 WorkingSet | 135.1 MiB |
| 合计 Private Commit | 532.2 MiB |
| `personal-indexd` | WS 36.4 MiB / Commit 303.0 MiB / 31 线程 / 531 句柄 |
| `personal-queryd` | WS 35.8 MiB / Commit 170.0 MiB / 13 线程 / 491 句柄 |
| `OmniRepere` | WS 56.4 MiB / Commit ~83 MiB / 39 线程 |
| `personal-searchd` | WS 6.6 MiB / Commit 2.3 MiB |

空闲窗口 CPU 增量：`personal-indexd` 约 44 s 累计（含本轮 census 收尾），其余进程接近 0。

## 6. 未闭环项

| 项 | 状态 |
|---|---|
| GUI 内实际肉眼确认 PDF 页图像出现在预览栏 | 需人工确认；渲染路径已由夹具验证 |
| `parse_failures=318` 旧残留 | 等新一轮 sweep 清理，不阻塞 |
| KI-CAP-1（47 个 caption 提示词污染） | 已修，见 `UAT_Addendum_KICAP1_2026-11-11.md`；存量 47 对象待定点重算 |
| PR-5 vNext（DOCX 页级 / XLSX sheet-cell / PDF bbox） | 未做，属后续增量 |
| `ps-engine` 单元测试行覆盖 | 约 90%，未达 100% |
