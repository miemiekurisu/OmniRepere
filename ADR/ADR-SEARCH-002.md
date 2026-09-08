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
