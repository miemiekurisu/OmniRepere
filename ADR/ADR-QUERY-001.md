# ADR-QUERY-001 (Draft): 查询并行模型与 QueryGovernor 默认值

状态：Draft（0F 初步冻结：serial-first；曲线测试待固定硬件轮）
日期：2026-09-07

## 决策

唯一查询入口 = `QueryCoordinator`（crates/ps-search/src/coordinator.rs）：

1. **并发上限（bounded threads）**：`QueryGovernor.max_concurrent_queries`
   有界计数信号量（无队列、无外部调度依赖）；默认 `conservative() = 4`
   （业务面单查询延迟优先于吞吐；segment>1 后开启 segment-parallel 的
   曲线由 0F 固定硬件轮重排）。
2. **fan-out 范围**：本 ADR 阶段只管单 lexical backend；VectorIndex 多通
   道融合并列进 QueryGovernor 预算，但不在此 crate。
3. **代际陈旧性**：查询前后 generation 对比；收缩即标记 stale（结果仍
   返回，由上层判定丢弃）。
4. **无界禁止**：无 unbounded queue；信号量满即等待（调用方持有各自
   线程，不额外 spawn）。

## 已验证

- 并发 8 线程 × cap1 × 200 查询无死锁且恰好 200 served（contract）
- governor 越界（0 / >64）在构造期拒绝

## 固定硬件轮（待办，完成前不冻结）

- single-thread vs channel-parallel(4/8) vs segment-parallel 曲线
- Tantivy 已知限制：单 segment 无 segment-parallel（§21.1）→ 必须测
  merge 后的 ≥2-segment 场景
- 以曲线定 `max_concurrent_queries` 与 executor 类型默认值
