# UAT 附加记录：staging 运行期资源与索引观测（2026-11-11）

- 记录对象：`_tmp\staging\OmniRepere\Release` 中的整套 staging 实例（OmniRepere + personal-daemon/indexd/queryd/searchd）
- 实例启动：2026-11-11 13:38:57 (+08:00)
- 数据来源：`ps config.toml index-status` / `doctor` / `models`、`data\logs\*.log`、`_tmp\staging-logs\resource-20261111T061057Z\samples.csv`
- 采样窗口：2026-11-11 14:10:59 → 15:49:09（本地时间，约 98 分钟，每进程 1215 个采样点）
- 重要前提：该实例的二进制**不含** KI-CAP-1 修复（提交 `e5f3a25`），重启后才生效

## 1. 索引终态

```
index paused=false object_docs=140436 content_docs=1289208 pending=0 heavy=0
heavy_in_flight=0 heavy_saturated=false heavy_done=19865 heavy_done_saturated=false
heavy_enabled=true census_settled=true parse_failures=318
parse_failures_saturated=false extract_errors_session=0
generations object=44489 content=44048
```

- `census_settled=true`、`pending=0`、`heavy=0` → 普查与重任务队列均已排空，索引可视为稳定态。
- `extract_errors_session=0` → 本次会话没有新增内容抽取失败。
- `parse_failures=318` 是历史累计值且 `saturated=false`，本次会话未增长；但 IPC 目前没有「按对象查 parse failure」的通道，无法列出这 318 个具体文件（已知缺陷，见 KI-2026-11-01-08 同类问题）。

**口径说明**：本次运行是对既有 staging 索引的 settle / reconcile，不是全量重建。因此下文 CPU 与 I/O 数据反映的是「收尾成本」，不能当作首次索引耗时基线。

## 2. 各根目录普查

| root | 路径 | files | expected | skipped | 备注 |
|---:|---|---:|---:|---:|---|
| #6 | `Z:\Library\电影\Other\zhcn` | 15522 | 15658 | 136 | 有 136 个跳过项，未到期扫描差异 |
| #9 | `z:\OneDrive\` | 124906 | 124906 | 0 | 完全一致 |
| #10 | `_tmp\uat\scanprobe` | 3 | 3 | 0 | UAT 探针目录 |

合计 `expected_total=140567`、`skipped_total=136`（roots 可能嵌套，跳过项只在 #6）。

## 3. 磁盘占用

`data\` 合计 **2,316,560,933 B ≈ 2.16 GiB**。

| 文件 | 大小 |
|---|---:|
| `engine-state\engine.redb` | 126.3 MB |
| 最大内容索引分片 `.idx` | 90.2 MB |
| 第二分片 | 80.8 MB |
| 第三分片 | 75.6 MB |
| `image-vectors.bin` | 63.8 MB |
| `vectors.bin` | 63.0 MB |

其余分片均在 30 MB 上下。D: 卷剩余约 8.9 GB。

## 4. 资源采样（98 分钟窗口）

| 进程 | WS 峰值 | WS 末值 | Peak WS | Private 峰值 | 窗口内 CPU 秒 | 窗口内读取 |
|---|---:|---:|---:|---:|---:|---:|
| OmniRepere | 60.5 MB | 56.1 MB | 79.3 MB | 78.9 MB | 0.6 s | 0 MB |
| personal-indexd | 235.6 MB | 60.4 MB | 345.3 MB | 304.5 MB | 75.6 s | 631.1 MB |
| personal-queryd | 298.9 MB | 36.7 MB | 387.3 MB | 327.8 MB | 1.2 s | 315.5 MB |
| personal-searchd | 7.2 MB | 6.6 MB | 7.8 MB | 2.2 MB | 0.0 s | 0 MB |

汇总：四进程 Working Set 合计 **166.6 MB**，Private Commit 合计 **580.2 MB**，系统可用物理内存 24.15 GB。

- indexd 窗口内 75.6 CPU 秒 / 98 分钟 ≈ 单核 1.3% —— 收尾阶段已回落到后台维护量级。
- 对比历史读数（空闲 Private ≈ 1.50 GB，其中 indexd ≈ 1.37 GB），本轮 indexd Private 峰值 304.5 MB，常驻大对象已明显回落。注意本窗口**没有**全量重建与 VLM 满载，不能据此断言满载峰值。
- queryd 的 298.9 MB WS 峰值出现在索引收尾期间（mmap 预热），随后回落到 36.7 MB；searchd 全程 < 8 MB。

## 5. 模型就绪状态

```
models ready 6/6
READY bge      已装载
READY ocr      工件就绪，按需装载
READY picodet  已装载
READY clip     工件就绪，按需装载
READY vlm      工件就绪，按需装载
READY asr      已装载
```

6 条模型通道全部 ready；OCR / CLIP / VLM 为按需装载（TTL 卸载），未常驻。

## 6. 日志情况

`data\logs\`：`daemon.log` 21 KB、`indexd.log` 762 KB（6922 行，最后写入 13:53:11）、`queryd.log` 57 KB。

- 本次会话 ERROR：**0 条**。
- 历史 ERROR：4 条 `notify::windows: unknown error in ReadDirectoryChangesW ... os error 64`（2026-11-09 与 2026-11-10 各两条），发生在 UNC 共享 `\\192.168.2.100\storage\...` 断开时。
- 历史 WARN：7 条，同源事件——网络路径不可达导致扫描中断，索引器选择「不删除未访问状态行」，即没有误删索引状态，行为符合设计。
- `photo decode declined by policy`（18.86 MP 超策略上限）属设计行为，不是缺陷。

## 7. 未闭环与风险

1. 采样只覆盖 98 分钟窗口；实例启动后的前 32 分钟没有采样数据（采样器 14:10 才启动）。
2. 未采集磁盘队列深度、页面错误、GPU/功耗；只有 CPU 秒、WS、Private、读写字节。
3. `parse_failures=318` 无法定位到具体文件路径（IPC 缺逐文件查询通道）。
4. staging 二进制落后于仓库 HEAD（不含 KI-CAP-1）；重启才会带上修复，且重启会触发 `z:\OneDrive\` 约 124,906 文件的重新普查。
5. 本窗口没有全量重建，因此「首次索引耗时 / 峰值资源」仍需一次受控的全量重索引才能定论。