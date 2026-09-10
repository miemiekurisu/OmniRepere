# ADR-VECTOR-001 — FlatExact 向量投影平面（Batch 3B→3C 第一切片）

状态：Accepted
日期：2026-09-10
关联：ADR-MODEL-001（BGE 运行时/3C 前置约束）、ADR-EXEC-001（ModelPool=1 worker）

## 决定
1. **crates/ps-vectors** = Batch 3C 首选 FlatExact 真值后端：
   - 追加式磁盘文件（header PSVEC01\0|dim|reserved + 行 id+f32×dim），
     写路径 L2 归一化并拒绝零向量/零 id；
   - RAM 仅持 `id → 最新行偏移` 映射（~24B/唯一 id）；
   - 查询 = 全序流式扫描（顺序 IO，HDD/NAS 友好）+ Top-K 有界堆，
     陈旧行按偏移校验跳过（墓碑/crash 撕裂尾行截断恢复）；
   - `vacuum()` 原子 rename 重写仅存活行。
2. **Engine 接线**（`crates/ps-engine`）：
   - 模型工件解析顺序：`MODEL_DIR_OVERRIDE`（进程级 OnceLock，测试）→
     `$PS_MODEL_DIR` → `data_dir/mmodel`；文件候选 int8→fp32；
     任一失败 → **warn + 纯 lexical 模式**（零行为漂移）。
   - 写路径：put/update/delete note、put/delete bookmark 同步嵌入/墓碑
     （单条，ModelPool + 2s deadline）；重启时 reload_notes 批量窗口
     （≤16 条/窗）重建投影。
   - 查询：query 侧加 BGE 检索指令前缀 → 嵌入（~~20ms）→ FlatExact
     Top-K → 相似度 ≥ 0.45（噪声基线 ~0.40 / 相关 ~0.50 的 PoC 窗口内
     取中，3C GT 语料再校准）→ 融合 `score = sim × anchor × 0.99`
     （vector 永不越权同级 lexical 证据，与 parent-fold 0.99 同构）；
     向量-only 命中按 business 真值回填 name/path，回填失败占位
     "(undisplayable)" 不显示崩溃。
   - 全部向量路径失败策略：warn + 跳过，绝不推翻 lexical 结果
     （ADR-MODEL-001 §3C 约束 1 的工程化落实）。
3. **显示分量名**：ps-business 增加 `get_note(get_bookmark)(id)`（向量
     回填未来增量用；当前回填走 list 扫描，改动向后兼容）。

## 已验证（Windows）
- ps-vectors 13 单测（打开/重开/坏头/坏 dim/撕裂尾/最新行/墓碑/
  vacuum/Top-K tie-break/NotFound 上界）全绿；
- ps-engine 93 测试全绿，其中向量面用例：语义命中 + vectors.bin 持久化
  + 重启后仍命中 + 删除即消失；无模型路径 lexical 照常；
  并行竞态曾暴露噪声基线进入结果 → 阈值闸修复后复绿；
- workspace fmt/clippy(-D warnings)/tests 绿（推送前总验证）。

## 显式取舍
- 纯 std 流式扫描（无 mmap/memmap2 依赖）：1M×512d 全扫 cold ~秒级、
  page-cache 温热 ~百 ms 量级 512 维 dot（无 SIMD）—— 3C 后半段对
  HNSW/USearch/SQLite-vec 的对比基准会换掉扫描核，存储格式不变。
- 墓碑行物理留存至 vacuum； Engine 目前不在写路径自动 vacuum
  （工程后续：按 tombstone 水位触发）。
- reload 全量重嵌与既有 lexical reload 同样是启动路径成本；索引 TB 级
  场景的照片/视频向量不在本 ADR 范围（Batch 4A）。

## Batch 3C bake-off 实测（Linux, 50k×512f32, 20q, K=10, seed 固定）
同语料对照（`ps-vectors-bench`,特征门独立跑）：

| backend | build_s | p50_ms | recall@10 | 备注 |
|---|---|---|---|---|
| FlatExact | 0.12（warm）/ ~9.5（cold build 含 98MB 写） | 35.2 | GT | 流式扫描 |
| hnsw_rs 0.3.4(M32/efc200/ef512) | 327–445 | 14.9 | 0.83–0.86 | build 5–7 分钟 |
| usearch 2.26.2(Cos/F32,M32,eadd320/es512) | 197 | 5.4 | 0.81 | cxx/cmake 链路 |
| sqlite-vec 0.1.9 | 未跑通 0.1.10-alpha 的磁盘打包，0.1.9 FFI 装配后待复跑 | — | — | — |

**决定**：
1. **FlatExact 保留为 Batch 3C/3D 生产后端**。业务向量实体是 note/bookmark
   （本期规模千级），35ms p50 的查询延迟完全在 800ms query deadline 内；
   ANN 候选的构建成本（分钟级/5 万条）在 daemon 的 ModelPool 单写入下
   不可承受，且 recall@10 不达 0.95（lattice：512d 随机语料本身是 ANN
   困难面；1M+ 实体量级到达前不换）。
2. bench 候选代码**保留在 `ps-vectors-bench`（feature 门）**，作为升级
   泵（后续如果规模到 10⁵+ 实体且 FlatExact p50 越阈值，先复跑本基准）。
3. 阈值 0.45 仍待 GT 校准（见 follow-up）。

## Follow-ups
- [ ] sqlite-vec 把 0.1.9 初始化跑通后补测（打包问题已记录）；
- [ ] `VECTOR_MIN_SIMILARITY` 用真实 BGE 向量正/负样本对重校（当前 0.45 是
      无 GT 窗口中值，PoC 数据 ~0.40 无关/~0.50 相关）；
- [ ] tombstone 水位触发 auto-vacuum。
