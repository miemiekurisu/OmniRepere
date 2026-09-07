# ADR-SEARCH-001 (Draft): Lexical SearchBackend 选型

状态：Draft（候选 A 初步通过 contract；冻结需 0E corpus 全量 + 0F 并行曲线）
日期：2026-09-07

## 决策方向

Candidate A = Tantivy 0.26.1（Rust-native, MIT, mmap, immutable segments,
BM25, BlockWAND-capable）。合同面已冻结（crates/ps-search/src/backend.rs），
candidate 与参考实现 MemoryBackend 在 13 项 × 全套 contract 语义一致：
exact/prefix/phrase/CJK/boost/filter/Top-K 边界/update/delete/reinsert/batch
cap/query cap/空查询。

## 已验证（Windows, tantivy 0.26.1, debug 合同）

- 语义一致性：13 套 contract × MemoryBackend + TantivyBackend 全部 26/26 绿
- phrase 连续性语义两后端一致（tenant A positions 索引启用）
- CJK 松弛规则（ADR 约束条款）：非 ASCII 查询按拼接子串在 ngram 字段命中
  （位置无关；严格 CJK phrase 语义是 Phase 1 后续）

## 规避的 0.26 API 陷阱（实现细节，写入历史）

1. TopDocs::with_limit(k) 不是 Collector → .order_by_score() 必要
2. phrase 需要 IndexRecordOption::WithFreqsAndPositions
3. Extension raw 字段不能参与 phrase —— field capability 分级

## 冻结条件（未完成）

1. ObjectIndex/ContentIndex 1M/10M corpus 写入吞吐 + warm p50/p95/p99 +
   cold query + CPU/RSS/page faults + index size + merge bytes/peaks
2. 0F：单线程 vs channel-parallel vs segment-parallel 对比曲线 →
   QueryGovernor 默认值
3. Xapian/Groonga 复测数字（如 Tantivy 全达标，可为记录性对比）
4. TextStore 文件式实现 + generation 编排（CURRENT 切换已就绪、未与
   Tantivy 目录联动）

## 底线回退

若 Tantivy 在 1M+ corpus 出现不可接受问题，同 contract 面（ps-search
backend.rs）可直接换 Xapian FFI 候选而业务层零改动 —— contract crate
即为此设计。
