# ADR-SEARCH-002: Windows 上 tantivy commit 间歇性 PermissionDenied

状态：接受（带缓解） / 日期：2026-09-09

## 背景

e:\Downloads（约 11.6 万文件） sustained scan/index 时，IndexWriter commit 随机失败：

```
Failed to open file for write: IoError { code: 5, PermissionDenied,
filepath: "<random>.term|.pos|.fieldnorm..." }
```

失败后 writer 的 worker 线程被 kill，后续 `add_document` **静默丢弃**（commit 仍
返回 Ok），generation 继续前进但 doc_count 冻结——曾造成 89k 文档无声丢失。

## 根因（不是 Defender）

排除了 Defender（事件日志无 1116/1117 检测；原生随机文件 churn 3000 次零失败）。
确认为 tantivy 上游已知缺陷：

- #587 Intermittent PermissionDenied on commit (Windows/NTFS)
- #2647 PermissionDenied committing large batches
- #2847 ManagedDirectory 内部 merge 线程与 commit 并发原子写 `.managed.json`
  （ 两线程同目标 MoveFileExW → ERROR_ACCESS_DENIED ），且错误被包装成
  随机段文件路径（误导性强）。

线程数 1/2/8 与缓解无关；进程内完整自愈（重建 writer/即便是逐出式复活）
也无法彻底恢复（旧 merge 线程持续拖死新 writer）；RAM 目录绿、mmap 目录红。

## 决议

1. behavior contract：commit 失败必须上冒，绝不允许静默丢单。
2. backend（ps-search）：
   - poisoned 标志 + 延迟重建；重建用 RAM 占位 writer 逐出死 writer，
     8 次指数退避（250ms*2^k ≈ 64s 上界）后上冒错误。
   - writer 线程 2（无害，保留）。
3. ingest（ps-engine）：批失败 → `warn!` + 跳过该批（skip_pending）继续扫描；
   记 skipped_files；缺口由下一次 rescan 自愈（1B watcher 落地后由
   reconcile 自动触发）。
4. IPC：`MSG_ERROR` 允许作为任意请求的回复类型；CLI 打印真实错误文案。
5. 已知残留：poisoning 后进程内恢复不保证；病重情形（连续多批失败）由
   daemon 重启恢复（后续批次：Engine 级 backend 热替换 / 叉 tantivy 修复）。

## 后续

- 跟踪 upstreham #2847（RwLock scope 修复方案待上游合入）。
- Engine→backend 热替换或 daemon 自恢复后重新评估。

## 2026-09-09 增补：vendored persist-retry patch（决定性补强）

### 上游新证据（2026-07-28 调查评论）
- 在 0.26.0-dev 上 14 轮 280 commits 复现失败 0 次；且源码审计表明
  `register_file_as_managed` 的 `meta_wlock` 实际持锁跨越
  `save_managed_paths`，且所有 `Index` clone 共享同一 `RwLock`——
  #2847 原始"锁外保存"机制描述在现行 main 上不成立。
- 结论：上游短期无修复（issue Open、无 assignee、无关联 PR），
  根因窗口极窄且与该描述不符，等待无意义。

### 补强活动（本仓库）
1. **vendored patch**：third_party/tantivy-0.26.1（registry 原样拷贝 +
   单点补丁）。`mmap_directory::atomic_write` 是盘上一切原子写
   （.managed.json / .meta.json / GC 更新）的合流点：
   `NamedTempFile::persist` = MoveFileExW 对同一目录并发 rename 可返回
   ERROR_ACCESS_DENIED。补丁对 PermissionDenied 有界重试 3 次 ×40ms
   指数退避，其余错误原样透传；RAM 路径无 rename，不受影响。
2. **workspace 接线**：`[patch.crates-io] tantivy = { path = ... }`；
   Cargo.lock 已指本地（无 checksum）。升级 tantivy 必须同步重证该
   patch（ADR-SEARCH-002 本节为一个 commit 内的 re-audit 提醒）。
3. **回归测试**：patch 内单元测试
   `atomic_write_retries_persist_while_target_denied`——windows
   share_mode(0) 独占持锁制造 deny 窗口，持锁释放后 retry 必须推出。
4. **错误**：vendored crate 自带测试 gc_while_mmapped 在 Windows 失败，
   未 patch 原版同样失败（上游既有问题，与本 patch 无关，已对照验证）。

### 后果
- commit 竞争失败率 ~1/20 → 目标 ~0（重试窗口覆盖冲突窗 ~120ms）；
  即便超出窗口仍有第一层 bounded-retry/skip + reconcile re-arm 兜底。
- RAM 面偶发失败（本机 workspace test 偶发面向 note_lifecycle 等非
  commit 错误面孔）与该 patch 无关，继续以 observation + 上游跟踪处理。
