# Windows 必做项:权限不足时的用户体验(Phase 2 收口追加)

日期:2026-09-09
来源:真实库冒烟(`_tmp/phase2-real`,只读挂载 `/mnt/library/**`)中 cp 注入失败暴露的写路径拒绝场景。

## 规范

1. **明确跳过,不静默,不重试风暴**
   - walk / watcher / reconcile 对 `PermissionDenied`(Linux/macOS:`EACCES`/`EPERM`,Windows:`ERROR_ACCESS_DENIED`(5)/`ERROR_SHARING_VIOLATION`(32))的 entry 必须直接跳过,该 entry 记入 `skipped_permission_denied` 计数器。
   - 禁止将其当成 `Retry`/`TransientIo` 反复重试。

2. **向用户提示赋权**
   - daemon status 与 CLI(`index-status`)聚合展示:`skipped_permission_denied = N`,>0 时附提示语。
   - Windows 下提示语必须引导用户**提升进程权限**(以管理员身份重新运行 daemon),或由用户对目标目录授予读/写 ACL。
   - Linux/macOS 提示语引导 `chmod`/`sudo chown` 重新挂载可写。

3. **Windows 实现要点(必做项清单)**
   - [ ] `std::io::ErrorKind::PermissionDenied` 映射:Windows 上注意 `os error 5` 与 32/71(sharing/encoding)差异,不能把 sharing violation 混入权限类。
   - [ ] 提权提示文案明确:`personal-searchd 需要管理员权限才能访问 <path>;请以管理员身份运行,或在资源管理器中为该目录授予权限`。
   - [ ] 计数器落盘(daemon 重启不清零前先向用户明示"本次会话计数")。
   - [ ] Windows 长路径(`\\?\` 前缀下的 ACL 读取失败)仍归入 PermissionDenied。
