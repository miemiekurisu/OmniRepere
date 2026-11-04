# ADR-EXEC-003 — GUI 启动时按需拉起后台 supervisor

状态：Accepted（设计已记录，代码尚未实现）  
日期：2026-10-24  
关联：`ADR-EXEC-002-query-index-process-split.md`、`ADR-DIST-001-installer-external-components.md`

## 背景

当前 `apps/ps-gui-native/App.cpp` 的主实例启动流程只创建窗口、应用偏好并注册热键，
不探测、也不启动后台服务。因此只启动前端时，搜索请求没有可用的 `personal-searchd`
端点，无法验证真实查询链路。

后台拓扑为 supervisor + 分层按需启动：

```text
personal-searchd (supervisor)
  -> personal-indexd  (索引/模型层)
  -> personal-queryd  (查询层)
```

`personal-searchd` 没有单实例锁；启动后会等待 `personal-indexd` 就绪，等待上限约
90 秒，然后启动 `personal-queryd`。GUI 不得绕过 supervisor 直接启动 indexd/queryd。

## 决定

1. **只在主实例自动启动。** 自动启动逻辑放在 `App::OnLaunched()` 的主窗口创建后；
   `LogicProbe`、`ShellProbe` 和 redirect 流程不得启动后台服务。
2. **先探测、后启动。** 后台线程独立创建 `SearchClient` 并调用 `Ping()`。在线时不做
   任何进程操作；离线时只启动同目录的 `personal-searchd.exe` supervisor。
3. **不阻塞 UI。** 探测、启动和等待都在后台线程执行；每次 GUI 生命周期最多自动
   尝试一次，重试次数、等待时长和诊断输出均有上限。失败不致命，不弹阻塞对话框。
4. **启动串行化。** 共享启动模块使用全局 `std::mutex` 保护 `CreateProcessW`，拿到锁
   后再次 `Ping()`；自动路径另用 atomic/once 标志保证单飞。Settings 的手动
   Start/Restart 不受“每生命周期一次”限制。
5. **等待预算。** supervisor 内部已有约 90 秒的 indexd 等待上限，GUI 等待连接的上限
   设为 150000 ms，避免把正常启动误报为失败；超时后保留 GUI 并输出有界诊断。
6. **恢复 UI 状态。** 连接成功后通过 dispatcher 回到 UI 线程，调用
   `ApplyPreferences()` 和 `EnsureHotkeyRegistered()`；`SearchClient` 不跨线程共享。
7. **路径解析。** 优先使用 `PS_DAEMON_EXE`；否则使用 GUI 同目录的
   `personal-searchd.exe`。`PS_DAEMON_CONFIG` 相对路径转换为绝对路径；
   `PS_GUI_ENDPOINT` 与 supervisor 的 `ipc.endpoint_name` 必须一致。

## 约束与测试

- 不改变 supervisor 的单实例语义，不新增无界队列、线程或重试。
- 自动启动与 Settings 手动启动并发时不得产生两个 supervisor。
- 服务已在线时不重启、不改变 PID。
- 服务缺失、配置错误或超时时 GUI 必须正常可用，且不崩溃、不风暴。
- LogicProbe/ShellProbe 路径不得产生后台进程。
- 集成验证使用隔离 `PS_GUI_ENDPOINT`、`PS_DAEMON_CONFIG` 和
  `PS_DAEMON_EXE`，不污染当前 E2E 索引。

## 后果

前端单独启动也能按需拉起后台，E2E 测试不再需要人工先启动 supervisor。
实现前先按 `AGENTS.md` 完成逐行审计；本 ADR 只记录决策，不包含代码改动。