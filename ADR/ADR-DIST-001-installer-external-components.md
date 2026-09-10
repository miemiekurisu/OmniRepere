# ADR-DIST-001 — 可安装制品的外部组件与首次运行 bootstrap

状态：采纳（记录 + 约束定案；实现挂 Phase 4 前置任务，具体 crate 由实施批次开窗）
日期：2026-09-10
不改动：唯一权威文档（本 ADR 为其安装/分发侧补充记录，冲突时以权威文档为准）
决策人：用户裁决（2026-09-10 窗口）

## 1. 问题

唯一权威文档以"运行时架构"为主体：代码 + 模型 + 索引分层清楚，但
**最终可安装制品不含以下外部组件**，运行时却依赖它们：

| 组件 | 用途 | 许可 | 属制品内？ |
|---|---|---|---|
| ffmpeg / ffprobe | 音频转码（flac→16k mono wav）、Batch 4B 视频 demux/解码 | GPL 或 LGPL 构建（按所选构建定） | 否 |
| sherpa-onnx c-api runtime（dll/so + onnxruntime.dll） | Dolphin-CTC ASR 面承载 | Apache-2.0 | 否 |
| 模型工件（dolphin onnx+tokens、silero VAD、bge embedder，后续 OCR/CLIP 家族） | 模型层 | Apache-2.0 / MIT | 否（data 侧） |

开发期这些落 `_tmp/downloads`（AGENTS §40）；**制品/安装态无对应机制**
——安装后首次运行必须能把上述组件取得、校验、落位，否则产品不可用。

## 2. 定案（约束）

1. **Bootstrap manifest**（随主制品分发，版本 pin）：
   ```text
   组件条目 = { name, version, files[], sha256[], license, size,
                mirrors[] (官方源 + CDN 镜像), install_dir }
   ```
   manifest 本体有签名/哈希（防投毒）；条目 sha256 与 MODEL_BOM.json /
   组件许可行保持一致（§39 的分发镜像）。
2. **下载器**（后台/首启）：
   - bounded：并发≤2、进度可取消、失败重试有上限 + 退避；
   - 校验 sha256 后才落正式目录（.part 临时 + 原子 rename）；
   - 落位 `data_dir/external/`（运行时只读）；
   - 多镜像 fallback（本会话实证：hf-mirror 可用而 huggingface.co
     直连超时；github 经代理可达）——镜像枚举进 manifest。
3. **ffmpeg 采用外部进程调用（CLI 子进程）+ LGPL 构建**：不在本产品
   进程内链接 ffmpeg，规避 GPL 传染面；调用协议 = 我们定义的参数
   白名单（禁任意用户参数注入）。ffmpeg 升版本 = manifest 升版 +
   子进程契约测试（ps-media 现有解析面适配）。
4. **离线安装**：提供"带组件的完整安装包"（用户无法联网时的唯一
   路径）；在线精简包 = 主程序 + manifest。两包都过 sha256。
5. **首次运行 UX**：组件缺失 → 精确到条目的下载提示（含许可展示 +
   用户同意）；下载失败 → 明确错误定位（哪个组件、哪个镜像尝试过），
   不静默降级（模型缺席可运行的功能才允许继续启动——沿用引擎
   "缺模型 warn + 降级"契约）。
6. **卸载/升级**：组件目录与用户数据目录分离；升级 = manifest 版本
   对比 + 增量文件替换（原子 rename），失败回滚。

## 3. 许可/合规随附

- 第三方组件随分发或下载时必须带各自 LICENSE/NOTICE（sherpa-onnx、
  onnxruntime、ffmpeg 构建的 LICENSE）；进 THIRD_PARTY.md 索引。
- ffmpeg 若使用 GPL 构建则整体分发的许可边界须在正式发布法律审查
  （§39 既定 gate）中复核——默认选 LGPL 构建。

## 4. 分期落位（不进权威文档，引用即可）

- Phase 1 收尾（安装制品/GUI exit）需要 manifest 骨架 + bge/silero 两
  工件走通 bootstrap（当前均无 ffmpeg 依赖，风险最低）。
- Phase 3 → 4 之间（音频/视频面）：ffmpeg + dolphin + sherpa runtime
  加入 manifest；ps-media 子进程契约测试上线。
- 与 ADR-MODEL-004 §sherpa 集成约束同一保管链：sha256 双写
  （MODEL_BOM ⇄ manifest），CI 校验一致性。

## 5. 本日证据（2026-09-10 窗口实测）

- sherpa-onnx 1.13.7 win 包内 dll 在 `lib/` 而非 `bin/`（目录布局
  ≠ 常规假定，manifest 必须记录 files 路径，不能只记目录）。
- ffmpeg 从系统 PATH 命中（d:\bin\ffmpeg.exe，用户自装）——开发侧
  无 bootstrap；证明"缺 ffmpeg 即功能断"不是理论缺口。
- 中文路径在 Windows 子进程参数面多次受 codepage 折磨（ASCII staging
  才稳）：bootstrap 下载路径必须 ASCII-safe + Unicode 兼容双轨。
## 6. "不在安装包内、安装时下载"的许可判定（2026-09-10 追记，用户问题）

初次判断**部分成立但不完整**：不把工件物理打进安装包 ≠ 免除全部
许可义务；义务的实质取决于"由谁向用户提供那份拷贝"。

```text
 GPL 触发义务的对象是 conveying / distribution。
 a) 工件物理在安装包里 → 我们 = 分发者，义务最重（源码随附/offer）。
 b) 安装器代用户从我们掌控的服务器/镜像拉取 → 我们仍是 conveying
    agent（把拷贝送进用户机器的是我们），/GPL 义务依然触发。
 c) 安装器默认只给官方上游下载入口（用户浏览器自行取得）或按
    GPLv3 §6 允许的第三方 source-URL offer → 义务降到最轻档。
 现行 LAW 楼：sherpa-onnx/onnxruntime/dolphin/silero/bge 均 Apache-2.0/MIT =
 无 copyleft，任何路径都自由，仅 NOTICE 随走；唯一有义务的是
 ffmpeg（若选 GPL 构建）。规避路径两条，可叠加：
   1) 选 LGPL 构建（libav* non-x264 官方构建）：义务 = NOTICE +
      LGPL 库的可替换性（我们用外部进程调用，天然满足）；
   2) manifest 对 ffmpeg 使用官方 source-URL offer（GPLv3
      §6(3)(d) 允许第三方服务器存源码）。
 结论：不自分发 ffmpeg 二进制走 b) 的风险面 → 必须落 a)+(b)之一，
       默认 LGPL 构建 + source-URL offer 双保险。
 注意：本产品 GPL-3.0-or-later 方向与外部下载组件之间不存在
 传染交互（外部组件不是本产品的衍生作品）。

 真实动机记录（用户裁决 2026-09-10）：**不是规避 GPL**，而是把
 未来商业化路径的合规纠纷面压小——可能的商业版、软件被收购、
 授权方对 GPL 拷贝责任商务审议等场景里，义务清单越短越安全。
 因此上面的 a)+(b) 组合是"义务最小化"设计而不是许可豁免设计；
 正式发布前仍走 §39 法律审查 gate，由该审查确认组件齐备。

 补充裁决（2026-09-10）：**产品自身最终许可未定案**，候选集
 = {GPL, LGPL, Apache-2.0} 三选一待定。本 ADR 的"外部下载 +
 子进程调用"策略对三条候选**全部零冲突**（不建立 combined work，
 无传染交互），即 license-agnostic——换许可不需要重构分发层。
 当前 Cargo workspace 里的 GPL-3.0-or-later 只是开发期占位
 （AGENTS.md 方向声明），正式定案前以法律审查 gate 为准。


