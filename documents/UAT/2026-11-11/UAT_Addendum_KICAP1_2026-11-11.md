# UAT 追加验收 — caption 提示词回显与退化重复修复（KI-CAP-1）2026-11-11

**性质**：修复验收记录。改了 production code；未重启 staging 守护进程，未删索引，未全量重索引。
**记录时间**：2026-11-11 15:20 CST
**源码基线**：`153b82d` + 本轮工作区改动
**索引结构**：未改动（无 schema / segment 布局变更），**不需要全量重索引**。

---

## 1. 问题回顾

`UAT_Staging_Runtime_Monitor_2026-11-11.md` §6.5 记录：部分 VLM caption 把提示词前缀
「为搜索索引客观描述画面：」原样回显（甚至重复多次），另有部分进入退化重复循环
（`搜索索引的搜索索引的…`）。这些文本已写入 content 索引，污染正文召回与正文证据展示。

量化（generation=44487）：回显 45 个对象 + 退化重复 7 个对象，按 `object_id` 去重 **47 个**。

## 2. 修复设计

修复点选在**入库前的唯一汇聚点**：`Indexer::l2_caption`。照片与视频关键帧都经
`photo_frame_pipeline → l2_caption` 走这里，`describer.describe()` 在 production 也只有这一个
调用点，因此一处清理覆盖全部 caption 写入路径。

新增 `ps_model::vlm::sanitize_caption(raw, prompt)`，规则如下：

| 规则 | 行为 |
|---|---|
| 空/纯空白 | 返回空串 |
| 提示词整体回显 | 剥离（含 `: ：, ，. 。、; ；- —` 前导分隔符） |
| 提示词标签回显（首个 `:` / `：` 之前的部分，≥4 字符） | 剥离 |
| 连续回显超过 8 次 | 判为失控模板，返回空串 |
| 剥离后文本中仍含整体提示词，或含 `标签：`/`标签:` | 判为模板循环，返回空串 |
| 剥离后不足 4 字符 | 返回空串（贪心停摆只吐表头） |
| 退化重复 | 返回空串 |

退化重复判定：字符窗口中短单元（2–24 字符）连续重复 **≥6 次**且覆盖 **≥64 字符**。
两个阈值必须同时满足，所以真实文本里刻意的短语重复（如「一杯水是热的…另一杯水是冷的」）
不会被误杀。扫描上限 8192 字符，保证线性；超过该长度仍未触发说明不是该病理形态。

拒绝入库不是故障：`l2_errors` 不增加，只打 `tracing::debug!`，与既有
「empty answer ⇒ 无 caption 段」的语义一致。生成侧 `max_new_tokens` 仍为 48，
该上限本身不足以阻止 48 token 内的重复循环，所以入库侧判定不可省。

## 3. 逐行审计要点

| 检查项 | 结论 |
|---|---|
| 字符串切片边界 | 仅在 `starts_with` 成立后按 `len()` 切片，前缀必为字符边界，无 panic 路径 |
| 整数溢出 | 唯一乘法 `count * unit` 用 `saturating_mul`；循环上界 `(n-start)/2` 防越界 |
| 分配 | `chars: Vec<char>` 上限 8192 字符；`colonized` 复用单一缓冲，无循环内增长 |
| 循环终止 | echo 剥离有 `MAX_ECHO_STRIPS` 上限；n-gram 扫描为有限三重循环 |
| Unicode | 全部按 `chars()` 计数，emoji/组合字符不被切断；`\u{FF1A}`（全角冒号）显式处理 |
| 平台 | 纯字符串逻辑，无 `cfg`、无平台假设 |
| unsafe | 无 |

## 4. 测试证据（本轮实测）

| 命令 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | 通过 |
| `cargo test -p ps-model --lib caption` | 15 passed / 0 failed（62 filtered） |
| `cargo test -p ps-engine --lib l2_caption_lane_gates_flows_and_degrades` | 1 passed / 0 failed（894 filtered，4.32s） |
| `cargo clippy -p ps-model -p ps-engine --all-targets -- -D warnings` | 通过 |

`ps-model` 覆盖的用例：整体回显、标签回显、重复回显、纯回显、退化 n-gram（含前置正文 + 循环尾部）、
普通重复短语保留、双阈值边界（5 次保留 / 6 次拒绝）、句中回显、无冒号自定义提示词、
空与短输入、Unicode 不增长。

`ps-engine` 用例新增两阶段：

- Phase 2c：`FakeVlm` 返回 `为搜索索引客观描述画面：一张桌子，桌上有两只杯子。`，断言入库段只有
  `一张桌子，桌上有两只杯子。`（回显被剥离而非丢弃整条描述）。
- Phase 2d：`FakeVlm` 返回 `搜索索引的` × 20，断言 caption 段为空（退化循环永不进 content 索引）。

测试未创建窗口、未模拟鼠标键盘、未连接 daemon；staging 实例与压测索引全程未受影响。

## 5. 存量污染：47 个对象的处理方案

**现状**：清洗只作用于新写入。已入库的 47 个对象仍带旧污染文本，需要定点重算。

**约束**：当前 IPC `Request` 枚举没有单对象重分析命令，只有：

| 命令 | 代价 | 是否适用 |
|---|---|---|
| `IndexAction::RescanAll` | 全量重提取 | 否，小时级，且丢弃全部压测基线 |
| `IndexAction::RescanRoot(id)` | 整根丢弃重建（#6 15,522 文件 / #9 124,906 文件） | 否，代价与收益不匹配 |
| `IndexAction::ReconcileRoot(id)` | 仅变更文件重提取；静态媒体 mtime 不变 ⇒ 不重算 | 否，治不了存量 |
| 自然文件变更 | 文件改动后自动重提取 | 仅覆盖未来变动 |

**建议（待批准）**：新增 `Request::ReanalyzeObject { root_id, object_id }`，语义为
「只重跑该对象的 L2 caption 段并原子替换，其余 lane（OCR/L1/CLIP/正文）不动」。它同时是
`PhotoAnalyze → force_rescan` 重复扫描问题的正解，属 ADR 层面的增量而非临时补丁。
落地后按 §6.5 的 47 个 `object_id` 逐个调用，预计分钟级完成，且不动压测基线其余部分。

在获得批准前，本轮**不执行**任何存量重算；47 个对象维持现状，如实记录为未闭环项。

## 6. 未闭环项

| 项 | 状态 |
|---|---|
| 47 个存量污染对象的 caption 重算 | 未执行，等待 `ReanalyzeObject` 设计批准 |
| staging 二进制是否包含本修复 | 未重新编译 staging；本轮只验证源码与测试，制品仍是旧版 |
| `ps-engine` 单元测试行覆盖 | 约 90%，未达 AGENTS.md 100% 硬性要求 |
| `parse_failures=318` 旧残留 | 待重启后首趟 sweep 收敛，不阻塞 |

