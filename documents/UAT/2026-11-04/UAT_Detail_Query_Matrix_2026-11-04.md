# OmniRepere 查询矩阵实测

生成时间：2026-11-04 06:19:36 (Asia/Shanghai)

执行方式：staging `ps.exe`，经 daemon 完整查询路径；后台 1 分钟只读采样继续运行。

## 1. 查询延迟矩阵（top-k 20，30 rounds + 5 warmup）

| query | result |
|---|---|
| `1080` | benchmark query="1080" n=30 p50_ms=17.133 p95_ms=18.653 p99_ms=18.697 generation=27008 last_hits=20 |
| `mp4` | benchmark query="mp4" n=30 p50_ms=22.431 p95_ms=31.888 p99_ms=32.971 generation=27008 last_hits=20 |
| `视频` | benchmark query="视频" n=30 p50_ms=26.840 p95_ms=32.694 p99_ms=33.576 generation=27008 last_hits=20 |
| `视频 mp4` | benchmark query="视频 mp4" n=30 p50_ms=19.427 p95_ms=22.081 p99_ms=25.166 generation=27008 last_hits=20 |
| `mp4 视频` | benchmark query="mp4 视频" n=30 p50_ms=16.716 p95_ms=20.268 p99_ms=20.359 generation=27008 last_hits=20 |
| `韩国 制服` | benchmark query="韩国 制服" n=30 p50_ms=12.141 p95_ms=15.367 p99_ms=15.502 generation=27008 last_hits=20 |
| `韩国` | benchmark query="韩国" n=30 p50_ms=17.439 p95_ms=21.143 p99_ms=26.426 generation=27008 last_hits=20 |
| `制服` | benchmark query="制服" n=30 p50_ms=17.982 p95_ms=23.831 p99_ms=29.755 generation=27008 last_hits=20 |
| `zhcn` | benchmark query="zhcn" n=30 p50_ms=18.428 p95_ms=25.277 p99_ms=35.765 generation=27008 last_hits=20 |
| `2024` | benchmark query="2024" n=30 p50_ms=18.928 p95_ms=22.048 p99_ms=22.483 generation=27008 last_hits=20 |
| `解说` | benchmark query="解说" n=30 p50_ms=23.906 p95_ms=27.403 p99_ms=27.438 generation=27008 last_hits=20 |

## 2. top-k 扩展（query=1080，30 rounds + 5 warmup）

| top_k | result |
|---|---|
| 1 | benchmark query="1080" n=30 p50_ms=13.551 p95_ms=15.953 p99_ms=18.520 generation=27008 last_hits=1 |
| 5 | benchmark query="1080" n=30 p50_ms=13.073 p95_ms=20.024 p99_ms=20.650 generation=27008 last_hits=5 |
| 20 | benchmark query="1080" n=30 p50_ms=15.498 p95_ms=17.054 p99_ms=24.821 generation=27008 last_hits=20 |
| 50 | benchmark query="1080" n=30 p50_ms=18.535 p95_ms=21.151 p99_ms=21.290 generation=27008 last_hits=50 |
| 100 | benchmark query="1080" n=30 p50_ms=23.907 p95_ms=33.092 p99_ms=34.705 generation=27008 last_hits=100 |

## 3. 分页深度（query=视频，page size 20，单次冷调用计时）

| cursor | elapsed_ms | header | rows |
|---:|---:|---|---:|
| 0 | 41.822 | generation=27008 n=20 total=65 next_cursor=20 | 20 |
| 20 | 42.624 | generation=27008 n=20 total=65 next_cursor=40 | 20 |
| 40 | 42.792 | generation=27008 n=20 total=65 next_cursor=60 | 20 |
| 60 | 41.705 | generation=27008 n=5 total=65 next_cursor=- | 5 |
| 80 | 55.986 | generation=27008 n=0 total=65 next_cursor=- | 0 |
| 100 | 42.585 | generation=27008 n=0 total=65 next_cursor=- | 0 |
| 200 | 57.423 | generation=27008 n=0 total=65 next_cursor=- | 0 |

## 4. AND / OR 语义探测（top-k 200）

| query | header | rows |
|---|---|---:|
| `视频` | generation=27008 n=200 | 200 |
| `mp4` | generation=27008 n=200 | 200 |
| `视频 mp4` | generation=27008 n=200 | 200 |
| `韩国` | generation=27008 n=200 | 200 |
| `制服` | generation=27008 n=200 | 200 |
| `韩国 制服` | generation=27008 n=200 | 200 |
| `视频 zzqqxxnotfound` | generation=27008 n=0 | 0 |

## 5. 单查询 CPU 成本（query=视频，500 rounds + 10 warmup）

- benchmark: benchmark query="视频" n=500 p50_ms=23.663 p95_ms=29.602 p99_ms=36.423 generation=27008 last_hits=20
- queryd CPU delta: 14437.5 ms over 510 queries
- queryd CPU per query: 28.309 ms
- queryd Private delta: -0.6 MB (153 -> 152.4 MB)
