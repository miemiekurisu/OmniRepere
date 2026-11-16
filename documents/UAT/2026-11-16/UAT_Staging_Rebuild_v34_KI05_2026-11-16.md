# UAT — staging 重编译并验证 wire v34 + KI-2026-11-16-05（2026-11-16 11:45 CST）

**触发**：运行中的 staging 制品早于本轮修复（GUI 08:16、后台 02:03），`ExtractSkipped` 与
KI-2026-11-16-05 无法在活体上验证。索引已稳定空闲（pending=0、heavy=0、census_settled=true），
因此停机重编译，`data` 目录原地保留。

## 1. 制品

| 项 | 值 |
| --- | --- |
| 源码 | `a8c380d`（KI-05 已提交） |
| 构建 | `tools/gui-verify/Build-Staging.ps1 -Configuration Release -Jobs 4 -AdvancedAnalysis` |
| Rust 编译 | 4m 19s（release，ps-daemon/ps-queryd/ps-indexd/ps-cli） |
| GUI 链接 | 增量，9/25430 functions 重编译 |
| `OmniRepere.exe` SHA-256 | `B4AAC46D32C24A048258B73254A0E61695EA03DFFC28F9F8F9E6C2F72C3F11AE` |
| `personal-searchd.exe` | `DD68DA9459AD2457416931C44E8DE3F20CEDEF0946997238B7B08A463568E197` |
| `personal-indexd.exe` | `E0DDA9B9AD6D7A9F608B5FC8D464411A520B325986D24FCD4ADAAEE5920996B1` |
| `personal-queryd.exe` | `6E1A94849FCEF1FE2B266DBB1BC6468A6E6A42406829522AC47B28FF90BEF9AF` |
| `ps.exe` | `B502CA38AAA8738C4345BC9BE5B5398184D2F06B1A665296F02F4396CC827EC8` |
| payload | 305 files / 259,173,643 B |
| config | 与 Stage 生成的 `-AdvancedAnalysis` 版本逐字一致（l2/l2_clip=true、watch=journal） |

## 2. 索引保留（未重索引）

停止前与启动后逐项对比，完全一致：

| 指标 | 停止前 | 重编译后 |
| --- | ---: | ---: |
| object_docs | 141161 | 141161 |
| content_docs | 1293363 | 1293363 |
| heavy_done | 20557 | 20557 |
| pending / heavy | 0 / 0 | 0 / 0 |
| parse_failures | 319 | 319 |
| extract_errors_session | 0 | 0 |
| generations | object=45294 | object=45295（启动 census 提交一次） |

启动后 census 重新跑完后 `expected_total=141300`、`skipped_total=144`、`census_settled=true`，
与重编译前口径一致；6 个根逐根 files/expected 相同。

## 3. wire v34 `ExtractSkipped` 活体验证

两个此前被判 `NoText` 的超大 PDF（>25 MiB 容器前缀截断，KI-2026-11-16-02）：

| 文件 | object | n | p50 ms | p95 ms | status | segments | more |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: |
| `C++ Primer Plus（第6版）_中文版_带书签_超清.pdf` | `#eac31782fd3daa3f` | 2 | 2.401 | 2.635 | **ExtractSkipped** | 0 | 0 |
| `《自己动手实现Lua：虚拟机、编译器和标准库》_张秀宏_2018-9-27.pdf` | `#725a945374b3d76f` | 2 | 2.454 | 2.561 | **ExtractSkipped** | 0 | 0 |

结论：终态不再伪装成 `NoText`，且 2.4 ms 内返回、不做任何提取，符合“如实告知被跳过”的设计。

## 4. KI-2026-11-16-05 活体验证

对折叠重复组的**非代表副本**直接 `doc-preview`（这正是旧版触发
`last rejected: invalid request: EmptyPath` 的路径）：

```
doc-preview path="Z:\OneDrive\文档\大地\Project\健康险行业竞品图谱项目\项目上线\性能测试报告-健康险行业竞品图谱.docx"
object=#1d9904a7656f241b n=2 p50_ms=3.705 p95_ms=5.535 p99_ms=5.535 status=Ok source=BodyPrefix segments=1 more=0
```

- 返回的 object（`#1d9904a7656f241b`）是该副本自身的 id，不是代表行（`#ad9360cbc7dbf40a`），
  说明 daemon 用 object-only 形式反查到所属活根后成功解析。
- 9 个探针输出文件中检索 `EmptyPath`：**0 处命中**。

## 5. 探针回归（新制品，9 个 case）

| case | 断言 | 失败 |
| --- | ---: | ---: |
| preferences | 112 | 0 |
| resultmenu | 10401 | 0 |
| resultmenu-native（`--shell-probe`） | 27 | 0 |
| duplicateactions | 35296 | 0 |
| expcache | 1019 | 0 |
| docpreview | **84** | 0 |
| rownavigation | 67 | 0 |
| duplicate | 256 | 0 |
| statusline | 1316 | 0 |
| **合计** | **48578** | **0** |

`docpreview` 由 81 → 84：新增 3 条 `ExtractSkipped` 终态断言。原始输出
`_tmp/probe/sixcheck-<case>-recheck3-20261116.txt`。

## 6. 运行态资源（启动后 30 s 稳态）

| 进程 | PID | WS MB | Private MB |
| --- | ---: | ---: | ---: |
| OmniRepere | 109072 | 78.90 | 79.60 |
| personal-indexd | 59956 | 322.40 | 306.50 |
| personal-queryd | 84060 | 239.60 | 176.10 |
| personal-searchd | 118760 | 7.70 | 2.10 |

可用物理内存 18.88 GB；模型 `ready 6/6`。与重编译前同量级，无资源回归。

## 7. 结论

- staging 制品现已包含 v34 `ExtractSkipped` 与 KI-2026-11-16-05，`data` 索引原地保留。
- 6 项后补要求在新制品上再次全量通过（48578 断言 0 失败）。
- 仍需人工 30 秒验收：重复组内右键副本 → 删除当前文件 → 组保持展开（不操作真实键鼠的约束不变）。