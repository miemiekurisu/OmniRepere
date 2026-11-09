# OmniRepere UAT 运行状态 — 2026-11-09（真实大目录压测索引进行中）

本文件记录本轮压测的阶段性实测读数与观察项。索引仍在推进，最终 UAT 报告在
收敛后另行汇总；此处只记录已核实的数据，不做推测性结论。

## 1. 制品与源码状态

| 项 | 值 |
|---|---|
| 源码 HEAD | `e9ab003`（文档提交 `0956350` 之后无未推送提交） |
| 运行中的 staging 制品 | `6d2692b`（`_tmp/staging/OmniRepere/Release`，`data/` 为压测基线索引） |
| HEAD release 构建 | `cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release -j 1`，Idle 优先级，**12m34s** |
| 构建产物时间（CST） | `ps.exe` 14:17:24、`personal-indexd.exe` 14:23:43、`personal-queryd.exe` 14:27:33、`personal-searchd.exe` 14:28:30 |

SHA-256（HEAD `e9ab003` 构建）：

```text
ps.exe                33B75B9655779275633D486FAD6B21F9C23FB24DF7F7664496DB59B1E4B63C75
personal-indexd.exe   30AB1290879E7CFA174B6E2B91F3C57779CA8C47A66627B5CE410F23AEB5D7AD
personal-queryd.exe   3AFAFB264238CFDEE18117F7260B071CE9DF88068767FA25202C1C7A7912391F
personal-searchd.exe  D70AAA22939CC7D3BB4CF5A5572848FA2843A35A5F62A04632ABD9F0904823EB
```

## 2. 索引快照

固定配置：`vector_min_similarity=0.6`、`clip_min_similarity=0.3`；roots 共 3 个
（`Z:\Library\电影\Other\zhcn`、`z:\OneDrive\`、`_tmp\uat\scanprobe`）。

| 时间 (CST) | object_docs | content_docs | pending | heavy | heavy_in_flight | heavy_done | census_settled | OneDrive files |
|---|---:|---:|---:|---:|---:|---:|---|---:|
| 14:22 | 98,899 | 870,518 | 0 | 13,243 | 16 | 128 | true | 83,396 / 124,906 |
| 14:29 | 103,189 | 915,201 | 0 | 13,726 | 16 | 132 | true | 86,690 / 124,906 |
| 14:39 | 107,720 | 957,466 | 0 | 14,599 | 16 | 136 | true | 92,225 / 124,906 |

派生速率（14:29 → 14:39 窗口）：

- OneDrive 普查：**1,535 files / 10 min ≈ 154 files/min**；剩余 22,681 文件，
  按此速率约 **2.5 h** 收敛（不含后续高位分析）。
- content 平面：**42,265 docs / 10 min ≈ 4,227 docs/min**。
- heavy 完成：**4 / 17 min ≈ 0.24 /min**。

进程内存（同一时点采样，Private Bytes）：

| 进程 | Working Set | Private |
|---|---:|---:|
| `personal-indexd` | 1,540 MB | 2,013 MB |
| `llama-server` | 1,046 MB | 1,292 MB |
| `personal-queryd` | 119 MB | 102 MB |
| `OmniRepere` (GUI) | 79 MB | 79 MB |
| `personal-searchd` | 8 MB | 2 MB |

合计 Private ≈ **3.49 GB**（含 VLM 进程；VLM 空闲 TTL 到期后应回落）。

## 3. 观察项（待定性，不阻塞当前压测）

1. **heavy lane 吞吐异常低**：`heavy_in_flight=16` 恒定、`heavy_saturated=false`，
   但 `heavy_done` 从 128（14:22）只涨到 136（14:39）。按 0.24/min 推算，
   当前 14,599 条待处理是数十天量级。需在压测结论前定性：是长时 ASR/视频任务
   占满 16 个槽位、模型 session 串行、还是调度饥饿。
2. **heavy 积压随普查增长**（13,243 → 14,599）：符合"深度分析不阻塞首轮索引"
   的设计，但意味着"索引完成"必须区分 L0/L1 提交与 L2 深度分析两个口径。
3. **content_docs 曾短暂冻结**在 850,383（约 14:0x），随后恢复增长（现 957,466）。
   需在最终报告中复核是否存在停滞窗口及其原因。
4. **日志噪声**：symphonia mp3 `malformed bitstream` 以 INFO 级别大量输出；
   `single-pass video fan-out partially recovered` WARN（keyframes=8、samples 有值）。
   两者都不导致崩溃，但会掩盖真实告警，建议后续降级/聚合。
5. **偶发 IPC 连接失败**：14:04 左右 `ps.exe index-status` 报
   `connect to daemon at 'personal-searchd.sock'` 失败，同目录重试成功。
6. **跨版本兼容已核实**：用 HEAD `e9ab003` 的 `ps.exe` 直连仍在运行的
   `6d2692b` 服务执行 `duplicates 6 17944049434431001015 5` → `n=1`，
   证明 b 层去重判定与索引持久化格式兼容，**不需要重索引**。

## 4. 后续步骤

- 普查收敛后重建 staging 制品（`Stage.ps1` 跳过 `data/`，压测基线索引保留），
  启动前后端，确认 `models ready 6/6`、索引计数未归零、抽样查询可用。
- 索引完全收敛后汇总完整 UAT 报告（索引时长、各平面进度、资源曲线、问题清单）。
