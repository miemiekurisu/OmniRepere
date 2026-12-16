# OmniRepere README 性能探针（2026-12-16）

## 1. 被测实例

| 项 | 值 |
|---|---|
| 实例目录 | `E:\Temp\OmniRepere` |
| 版本 | `ps 1.1.0` |
| 进程启动 | 2026-12-16 20:10:34 CST |
| 索引状态 | `object_docs=44,931`、`content_docs=1,337,019`、`pending=0`、`heavy=0`、`census_settled=true` |
| 扫描根 | 5 个：`Z:\Library\电影`、`Z:\Library\电影2`、`Z:\Library\电影3`、`W:\downloads\complete\movie`、`W:\downloads\complete\other` |
| 模型 | 无 `llama-server` 常驻；重任务队列为 0 |

本探针只执行只读查询与目录统计，没有执行重索引、删除、移动或右键菜单操作，也没有修改该实例的索引、模型或配置。

## 2. 查询方法

每条查询使用同一实例、同一 generation（`41411`）、top-k 20：

```powershell
ps.exe benchmark "<QUERY>" --warmup 3 --rounds 20 --top-k 20
```

`benchmark` 走运行中的 queryd 查询路径；数字是 queryd 处理延迟，不含 GUI 绘制和 `ps.exe` 进程启动开销。

## 3. 查询分档原始输出

```text
benchmark query="POC" n=20 p50_ms=19.989 p95_ms=23.579 p99_ms=26.733 generation=41411 last_hits=20
benchmark query="前后" n=20 p50_ms=23.602 p95_ms=28.541 p99_ms=29.835 generation=41411 last_hits=20
benchmark query="空间 产品" n=20 p50_ms=25.855 p95_ms=29.604 p99_ms=29.840 generation=41411 last_hits=2
benchmark query="空间产品" n=20 p50_ms=31.085 p95_ms=39.075 p99_ms=40.820 generation=41411 last_hits=19
benchmark query="<空间 产品> 产品" n=20 p50_ms=32.891 p95_ms=36.409 p99_ms=36.688 generation=41411 last_hits=2
benchmark query="空间 | 产品" n=20 p50_ms=71.806 p95_ms=89.518 p99_ms=96.066 generation=41411 last_hits=20
benchmark query="猫" n=20 p50_ms=132.213 p95_ms=166.614 p99_ms=175.329 generation=41411 last_hits=20
```

## 4. 解读

| 查询形态 | 观察 |
|---|---|
| ASCII / 双字 / 四字 | 约 20–31 ms p50，均低于 41 ms p99 |
| 多词 AND | `空间 产品` 约 25.9 ms p50，命中 2 条 |
| 分组嵌套 | `<空间 产品> 产品` 约 32.9 ms p50 |
| OR 并集 | `空间 \| 产品` 约 71.8 ms p50；需要合并两路候选，显著慢于 AND，但仍低于 100 ms p99 |
| 单汉字 | `猫` 约 132 ms p50、175 ms p99；单字候选空间最大，是当前查询分档中最慢的一类 |

结论：当前 4.5 万对象 / 134 万内容块规模下，常见双字、多词、ASCII 和嵌套查询均在几十毫秒内；单汉字和 OR 明显更重，但仍低于 0.2 秒。该结论只对应本机、本索引和无模型常驻窗口。

## 5. 当前数据目录快照

读取时间：2026-12-16 21:11 CST。`data\` 合计 **1,767.2 MB / 112,046 个文件**。

| 目录或文件 | 大小 |
|---|---:|
| content-index | 930.3 MB |
| previews | 256.0 MB |
| textstore | 139.9 MB |
| object-index | 98.8 MB |
| vectors.bin | 59.7 MB |
| image-vectors.bin | 56.8 MB |
| covers | 54.2 MB |
| engine-state | 54.0 MB |
| logs | 37.6 MB |
| segments | 36.4 MB |
| timeline | 33.0 MB |
| captions | 5.7 MB |
| dup-plane | 2.3 MB |
| concepts.sqlite | 2.3 MB |
| business | 0.2 MB |

核心搜索索引约 **1.34 GB**；分析产物约 **134 MB**；可重建预览缓存 256 MB、日志 37.6 MB。

## 6. 进程资源（查询后瞬时值）

| 进程 | Private | Working Set | 线程 | 句柄 |
|---|---:|---:|---:|---:|
| OmniRepere.exe | 97.9 MB | 69.8 MB | 38 | 973 |
| personal-indexd.exe | 596.4 MB | 52.9 MB | 38 | 601 |
| personal-queryd.exe | 533.8 MB | 223.0 MB | 13 | 547 |
| personal-searchd.exe | 2.1 MB | 21.2 MB | 1 | 82 |

`queryd` 的 Private 是刚完成 161 次 benchmark 查询后的瞬时值，不能直接当作长期空闲基线；2026-11-30 的空闲观测与 500 次查询平台期见 `documents/UAT/2026-11-30/UAT_LIVE_MONITOR_2026-11-30.md`。

## 7. 日志观察

`data\logs\` 当前包含 `daemon.log`、`indexd.log`、轮转的 `indexd.log.1` 至 `.4`、`queryd.log` 及子进程 stderr。当前文件窗口内未观察到 new panic 或 OOM；`indexd.log` 中的 9 条字面 `ERROR` 均为 2026-12-13 的 UNC `ReadDirectoryChangesW error 64` 历史记录，当前实例启动后重任务队列为 0、无 llama 常驻。

