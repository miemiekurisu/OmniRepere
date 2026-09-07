# ADR-STATE-001: EngineStateStore 生产选型 — redb

状态：Accepted　日期：2026-09-07　Batch：0C bake-off

## 决策

`StateBackend::Redb`（crates/ps-engine-state/src/redb_backend.rs）为 EngineState
生产后端。journal（crates/ps-engine-state/src/journal.rs）保留为 cargo 内
备份实现与合同对照物，不接生产路径。

## 依据（Windows, rustc 1.98.1, release; 1M 条 u64 BE key + 24B value;
每条均为"子进程写 50 万条后 `std::process::exit(3)`，父进程重开校验 50 万条
全在 + 内容抽查 0 mismatch"为 kill -9 等效证据；其间 full write 的
crash-recovery 同样 0 丢失）

| 指标 | redb | journal |
|---|---|---|
| crash-recovery | 500k/500k ✓ | 500k/500k ✓ |
| write docs/s | 1,015,353 | 335,990 |
| 重开 startup | 2 ms | 544 ms |
| point p50 | 900 ns | 400 ns |
| point p95 | 1.5 µs | 500 ns |
| point p99 | 2.3 µs | 1.1 µs |
| range-scan rows/s | 3.40 M | 5.02 M |
| RSS（写完 1M 后） | 56.4 MB（→ 重开后 6.9 MB） | 145 MB 常驻 |
| 崩溃子进程 RSS | 6.4 MB | 77.5 MB |
| 磁盘 | 67.4 MB | 44.0 MB |

决定因素（按架构优先级）：

1. **bounded RAM（优先级 6）**：journal 把全量 map 常驻进程内存（145 MB 且
   随条目线性增长）；redb 把数据留在存储、进程 RSS ~7 MB 稳态。
2. **查询速度（优先级 3）**：journal 点读快约 2.3×（400 ns vs 900 ns），
   但 redb sub-µs 已满足 EngineState 业务位；ratio 不足以换来线性内存。
3. **可恢复性（优先级 8）**：redb 单文件 + 自身事务恢复；journal 需
   snapshot+replay 两阶段（重开 544 ms，1M 条时已可感知且随规模恶化）。
4. **写放大**：journal 每 batch fsync（30 ms 级延迟计入），redb 批更快。

失败模式保留：journal 得到完整 contract 测试与 1M 实测波形，若未来
EngineState 需要纯内存形态（如缓存平面），实现已就绪且接口相同。

## 条款

1. `open_state_store(StateBackend::Redb, dir)` 生产；journal 仅测试/对照。
2. EngineState 目录内单进程独占（redb 报 lock 错误即拒绝第二实例，语义
   正确）；daemon 生命周期内持有 Database。
3. key 语义：`u64_key`（BE）保持冻结；值上限受 redb 自身限制约束。
4. 变更须修改本 ADR 附决策表复测（同基准命令，见下）。
5. 稳态验证命令：
   ```text
   cargo run -r -p ps-bench -- state --backend redb --records 1000000
   cargo run -r -p ps-bench -- state --backend journal --records 1000000
   ```

## 后继

- Batch 0D：SearchBackend contract 定义（Tantivy 0.26.x 优先）。
- 若 redb 出现上游维护风险（cargo deny），以本 ADR 表格重新评估 journal。
