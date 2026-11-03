# 并发查询压力测试

生成时间：2026-11-04 06:22:02

4 个独立 CLI 进程同时经 daemon 执行 query=视频（U+89C6 U+9891），每个 60 rounds + 3 warmup，top-k 20。

- worker1 benchmark query="视频" n=60 p50_ms=34.127 p95_ms=48.227 p99_ms=64.790 generation=27008 last_hits=20
- worker2 benchmark query="视频" n=60 p50_ms=33.523 p95_ms=45.075 p99_ms=60.923 generation=27008 last_hits=20
- worker3 benchmark query="视频" n=60 p50_ms=34.525 p95_ms=48.852 p99_ms=100.454 generation=27008 last_hits=20
- worker4 benchmark query="视频" n=60 p50_ms=33.603 p95_ms=52.540 p99_ms=67.235 generation=27008 last_hits=20

- queryd CPU delta: 8515.6 ms over 252 queries
- queryd CPU per query: 33.792 ms
