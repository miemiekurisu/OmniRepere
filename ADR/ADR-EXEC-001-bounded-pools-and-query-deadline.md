# ADR-EXEC-001 — 有界执行池家族 + 查询 deadline + CI 供给链

状态：Accepted
日期：2026-09-09
关联：权威文档 §35(线程池)/§36(队列)/§27(timeout)/§39(许可证与供应链)

## 背景
AGENTS 强制“线程池统一通过 governor/逻辑池（QueryPool/IOPool/ParserPool/ModelPool）”与
“查询路径 deadline”，Phase 3B（模型推理 CPU 大户）落地前必须就位；同时 CI 缺失把
覆盖率/供应链红线全部压在开发者本地自觉上（问题清单 #4/#5/#9）。

## 决定
1. **crates/ps-exec**：零依赖有界执行池。
   - `BoundedPool`：固定 worker 数 + 有界队列（cap 越界→ `try_submit` 立即拒绝
     `Full`，`submit` 阻塞背压）；shutdown 语义 = 关队列后 full drain（§36 双约束：
     不半途、不丢失）；worker panic 被捕获并由其余 worker 继续服务（§30）。
   - 命名池单例（每进程固定线程数）：QueryPool(8/256)、IOPool(6/512)、
     ParserPool(2/64)、ModelPool(1/16)。模型线程预算为 Phase 3B 预留，
     当前只有 parser/render 类后续接入。
   - worker 名字 `ps-exec-<pool>-<n>`，stats(): pending/in_flight/closed/rejects。
2. **查询 deadline**（ps-search::deadline）：
   - 每平面 lexical 查询经 QueryPool 以 800ms 挂钟预算执行；超时返回
     `timeout: lexical query exceeded 800ms deadline`，队满返回
     `busy: query queue full, retry with backoff`。
   - 底层任务不取消（继续在池线程跑完），线程总量由池上限兜底 —— 这是
     “宁可让失控查询占尽池槽也不能让 daemon 记忆膨胀”的有界取舍。
   - Engine 的 object/content 双平面各自独立通过 `run_with_deadline`。
3. **线程白名单（本次审计后允许存活的散装 spawn）**：
   - ps-ipc server：per-connection accept/handler 线程 —— 已由
     MAX_CONNECTIONS 连接帽约束（若命中上限则 reject，不是无界）。
   - IndexService：每实例 1 个维护循环线程（daemon 单实例）。
   - ps-gui：1 个响应泵线程；ps-bench：1 个压测编排线程。
   - 其余模块**禁止** `thread::spawn`；新的并发单位必须走 ps-exec。
   - engine attach 保留 gate 机制（MAX_ATTACH_THREADS=4），因为 attach
     在 tick 路径排队而非常驻线程。
4. **CI（.gitea/workflows/ci.yml）**：fmt+clippy(-D warnings)+test 双平台
   （linux/windows runner 标签按本机 Gitea runner 实际 label 调整）+
   supply-chain job（cargo-deny + cargo-audit，deny.toml 收录
   vendored MIT tantivy）。

## 后果
- 进程内线程总量上限 = query8 + io6 + parser2 + model1 + ipc 连接帽内
  + service1 + gui1 ≈ 固定基数，与 roots/clients 解耦。
- 慢查询退出是“立即失败 + 后台完成”，与 OS 取消语义的差距记录在案；
  Phase 3B 引入 ort 后 ModelPool 独立预算使推理永不挤占 QueryPool。
- CI label 若与 runner 不匹配，workflow 保持红 —— 属于部署配置而非代码问题。

## 已验证
- ps-exec 单测 8 项（含 reject-on-full 确定性、panic 存活、drain 语义、
  背压阻塞、命名池配额断言）。
- ps-search deadline 单测 5 项（fast/slow/零预算下限/后台完成可观测/
  面向用户的错误文案）。
- 全仓 fmt/clippy/test 绿（Windows 实测）。
