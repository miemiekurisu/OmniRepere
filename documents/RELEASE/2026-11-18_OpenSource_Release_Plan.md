# OmniRepere 1.1 Beta 开源发布准备方案（2026-11-18）

本文件记录开源发布前的调研结论、仓库整理目标、交付物形态与模型下载设计。
它是 beta 发布的工作基线，后续实现以本文件为准；与 `ARCHITECTURE.md` 冲突时以架构文档为准。

## 0. 预发布硬性要求（2026-12-01 更新，最高优先级）

beta 制品必须同时满足以下三条，任何一条不满足即不得发布：

1. **前后端打包，解压后自包含。** GUI（`OmniRepere.exe`）、`personal-searchd.exe` /
   `personal-indexd.exe` / `personal-queryd.exe`、`ps.exe`、`onnxruntime.dll`、
   `runtime/`（llama.cpp、sherpa）全部位于同一个 `OmniRepere\` 目录，解压即可运行。
2. **模型只在解压文件夹内下载和管理。** 模型根目录由 `artifact_root` 解析为
   `<OmniRepere.exe 所在目录>\models`；应用内下载、`download-state.json`、`.incomplete`
   临时文件、模型包解压结果都落在该目录，不写入 `%APPDATA%`、`%LOCALAPPDATA%`、
   系统 temp 或仓库目录。崩溃转储默认落 `<install>\data\crash`（可用
   `OMNIREPERE_CRASH_DIR` 覆盖），也不扩散到安装目录之外。
3. **即开即用，无需额外配置。** 包内含 `config.toml`（`endpoint_name =
   "personal-searchd.sock"`、`data_dir = "data"`），GUI 首次启动自动拉起后台服务，
   `data/` 与 `models/` 均相对安装目录解析；用户只需解压、双击、在设置里添加目录。

## 1. 外部调研结论（MCP，2026-11-18）

### 1.1 Hugging Face 镜像

- `hf-mirror.com` 是 `huggingface.co` 的**域名级镜像**：同一仓库、同一路径可直接替换域名，
  `https://hf-mirror.com/<repo>/resolve/<revision>/<file>` 与官方 URL 结构完全一致。
- 官方工具链约定使用环境变量 `HF_ENDPOINT` 指定端点，默认 `https://huggingface.co`。
- 官方 `huggingface_hub` 的下载实现支持 HTTP Range 断点续传、`.incomplete` 临时文件、
  传输后校验；`hf_hub_download` 只下载单个文件，`snapshot_download` 下载整仓快照。
- 结论：项目不需要引入 Python 依赖，也不需要嵌入 HF SDK。**按“端点 + 仓库 + 文件”构造 URL，
  自行实现 HTTP Range 续传 + SHA-256 校验**即可覆盖镜像切换、断点续传与完整性校验。

参考：
- https://hf-mirror.com/ （网页下载 / hf-cli / HF_ENDPOINT）
- https://huggingface.co/docs/huggingface_hub/guides/download
- https://hf-mirror.net/en/docs/quick-start

### 1.2 oMLX 的模型管理做法（对标）

- 模型目录遵循 HF 缓存约定（`~/.cache/huggingface/hub`），可复用用户已下载的权重。
- 管理面板内置 HuggingFace 下载器；镜像端点在“设置 → 高级 → HuggingFace Mirror Endpoint”单点配置。
- 结论：我们的“设置 → 模型”tab 采用同样的心智模型：**一个端点输入框全局生效 + 每个模型一行下载按钮**，
  但模型落到应用自己的 `<exe_dir>/models/<lane>` 目录（与当前 loader 的候选文件约定一致），不扩散到用户主目录。

## 2. 版本号

- 对外展示：`OmniRepere 1.1 Beta`。
- 包版本（Cargo / manifest / 安装器）：`1.1.0`，预发布标识 `beta.1` 仅出现在展示文本与 release tag。
- 需同步的位置：
  - `Cargo.toml` `[workspace.package].version`
  - GUI 资源版本（`app.rc` / About）
  - staging manifest 与 zip 文件名：`OmniRepere-1.1.0-beta-win64.zip`（应用包）与 `OmniRepere-1.1.0-beta-models-win64.zip`（模型包）
  - `CHANGELOG.md` 新增 `1.1.0-beta` 段

## 3. 仓库整理目标（GitHub 开源）

根目录最终包含：

| 文件 | 作用 | 状态 |
|---|---|---|
| `README.md` | 项目简介、功能、架构、构建/运行、模型下载、许可 | 待新增 |
| `LICENSE` | GPL-3.0-or-later 全文 | 待新增 |
| `CHANGELOG.md` | 版本记录（Keep a Changelog 风格） | 待新增 |
| `CONTRIBUTING.md` | 开发规范入口，指向 `AGENTS.md` + `ARCHITECTURE.md` | 待新增 |
| `SECURITY.md` | 漏洞报告渠道与支持范围 | 待新增 |
| `.github/ISSUE_TEMPLATE/*` | bug / feature 模板 | 待新增 |
| `THIRD_PARTY.md` / `MODEL_BOM.json` / `deny.toml` | 依赖与模型许可审计 | 已有 |

注意：本仓库当前托管在自建 Gitea；`.github/` 模板对 GitHub 镜像生效，不影响 Gitea CI（`.gitea/workflows`）。

## 4. 交付物：应用包 + 模型包（默认拆包）

目标：解压应用包 → 解压模型包到同一目录 → 双击 `OmniRepere.exe` →
indexd/queryd/searchd 自动拉起 → 设置里添加目录即索引。

zip 布局（`OmniRepere/` 为根目录）：

```text
OmniRepere/
  OmniRepere.exe            # 主程序（GUI + supervisor）
  personal-indexd.exe
  personal-queryd.exe
  personal-searchd.exe
  ps.exe                    # CLI（可选，便于诊断）
  onnxruntime.dll
  directml / WinUI / WinAppRuntime 运行时 DLL
  runtime/                  # llama.cpp（llama-server、ggml 变体）与 sherpa-onnx（ADR-DIST-001）
  models/                   # 由模型包提供（可缺省；缺失走设置 → 模型下载）
    onnx_model_quantized.onnx    # multilingual-e5-small 文本向量
    tokenizer.json               # 多语言分词器
    clip/ dolphin/ picodet/ ppocr/ silero/ vlm/
  data/                     # 首次运行生成（索引、向量、预览、日志、崩溃转储）
  config.toml               # 包内自包含配置，无需用户编写
  README.md / LICENSE / THIRD_PARTY.md / MODEL_BOM.json / MODELS-README.txt
```

- `tools/gui-verify/Package.ps1` 负责把 staging 树实体化为可交付目录：`models`/`runtime`
  的目录联接（junction）复制为实体目录，排除 `data/`、`staging.env`、`staging-env.ps1`、
  调试符号与测试夹具，并在包根写入自包含 `config.toml`。GUI 启动时把同目录的
  `config.toml` 交给 `personal-searchd.exe`，后者把工作目录固定到安装目录，因此
  `data/` 永远落在安装目录内。`models/vlm/bin` 不再重复打包 llama.cpp。

  生成命令与产物（默认拆包）：

  ```text
  pwsh -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta -SelfCheck
    _tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip            # 应用包（不含 models/ 与 data/）
    _tmp/artifacts/OmniRepere-1.1.0-beta-manifest.json        # 应用包逐文件 bytes + sha256
    _tmp/artifacts/OmniRepere-1.1.0-beta-models-win64.zip     # 模型包（zip 根为 models/）
    _tmp/artifacts/OmniRepere-1.1.0-beta-models-manifest.json # 模型包逐文件 bytes + sha256
  pwsh -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta -Source <app+models tree> -WithModels
    _tmp/artifacts/OmniRepere-1.1.0-beta-full-win64.zip        # 单 zip 整包（应用 + models/）
    _tmp/artifacts/OmniRepere-1.1.0-beta-full-manifest.json    # 整包逐文件 bytes + sha256
  ```

- **当前 beta 制品（2026-12-02 重新打包，旧哈希作废）**：

  | 包 | zip 字节 | zip 大小 | 解压字节 | 文件数 | SHA-256 |
  |---|---|---|---|---|---|
  | `OmniRepere-1.1.0-beta-win64.zip` | 121,419,907 | 115.80 MiB（121.42 MB） | 316,658,249 | 243 | `d8cabcff98dc56436aa8437b5a4d32bfcac7624951fa9cc0221b6bb08fa41615` |
  | `OmniRepere-1.1.0-beta-models-win64.zip` | 1,101,273,306 | 1050.26 MiB（1.03 GiB / 1.10 GB） | 1,399,533,570 | 17 | `a08c6790917af3ad83d9bae573f789566ae39b587abd63ad93a27e7d88b57437` |
  | `OmniRepere-1.1.0-beta-full-win64.zip` | 1,222,692,573 | 1166.05 MiB（1.14 GiB / 1.22 GB） | 1,716,190,597 | 258 | `75c37093ea11b69b485d633d266a762e9460a343c82250ae19da2c0e32f3b870` |

  应用包已做 banned 扫描：不含 `models/`、`data/`、`staging.env`、`manifest.json`、
  `OmniRepereNoHeap*`；模型包不含退役 Q8 权重与测试夹具。应用包与整包另含
  MSVC C/C++ 运行库（9 个 DLL + `LICENSE-MSVC-Redistributable.txt` +
  `MSVC-RUNTIME-PROVENANCE.txt`），干净 Windows 无需预装 VC++ 即可启动。

- **安装顺序（重要）**：先解压应用包得到 `OmniRepere\`，再把模型包解压进同一个
  `OmniRepere\` 目录，得到 `OmniRepere\models\...`。模型包根是 `models\`，不要解压成
  `OmniRepere\models\models\`。
- 单文件离线整包（U 盘分发 / 新用户即开即用）：`OmniRepere-1.1.0-beta-full-win64.zip`
  （1,222,692,573 字节，SHA-256 `75c37093ea11b69b485d633d266a762e9460a343c82250ae19da2c0e32f3b870`，
  解压 1,716,190,597 字节 / 258 个文件）由上述 `-WithModels` 命令生成；解压一次即含应用与模型。
- `data/` 不进入 zip；首次启动创建并写入。缺失模型时的行为：轻量索引（元数据/文本）照常
  工作；开启重型分析时提示“缺少模型”，引导到“设置 → 模型”下载，不阻塞前台搜索。
- **运行时不写安装目录之外**：模型下载根为 `<exe_dir>/models`；崩溃转储默认
  `<install>\data\crash`；日志在 `<install>\data\logs`。只有只读安装（无法创建目录）时
  才回退到 `%LOCALAPPDATA%`/系统 temp，并记录诊断。

## 5. 模型下载设计（已实现）

> **实施状态（2026-12-01）**：应用内下载已实现。“设置 → 模型与推理”页提供下载源选择
> （默认 ModelScope，可切换 HuggingFace 镜像）、镜像 URL 输入框、每个模型一行进度条按钮；
> 下载由 `personal-indexd` 的单线程 worker 执行，支持 HTTP Range 续传、SHA-256 校验、
> 原子 rename，以及 `.part` 续传文件恢复。1.1 beta 同时也提供独立模型包用于离线安装。

### 5.1 交互

“设置 → 模型与推理”tab：

- 顶部：下载源下拉（ModelScope / HuggingFace 镜像）+ 镜像 URL 输入框（HF 默认
  `https://hf-mirror.com`，可改为 `https://huggingface.co` 或自建镜像），保存后所有下载立即生效。
- 模型卡片列表：名称 / 用途（文本语义、OCR、概念、跨模态、图片描述、语音识别）/ 体积 / 许可 /
  当前状态（未安装、下载中 x%、已校验、校验失败）/ 进度条按钮。
- 下载按钮本身是进度条：点击开始，显示百分比，可取消；完成后变为“已安装/已校验”。
- 许可提示：非商用或需授权模型必须在卡片上标注，默认不勾选。

### 5.2 实现分层

```text
GUI（SettingsWindow 模型 tab）
  └─ IPC: ModelCatalog / ModelStatus / ModelDownload(Start|Cancel|Verify)
       └─ personal-indexd：下载 worker（单并发、bounded 队列）
            ├─ URL 组装：ModelScope 官方文件端点 / HF 镜像模板
            ├─ HTTP Range 续传至 models/<lane>/<file>.incomplete
            ├─ 完成后 SHA-256 校验 → 原子 rename
            └─ 中断保留 .part，下次启动按 Range 续传
```

- GUI 不直接持有下载 authority；progress 通过 IPC 查询，避免 GUI 侧网络逻辑。
- 并发上限：1 个活跃下载 + 1 个排队；写盘顺序流式（不整文件入内存）。
- 校验：以 `MODEL_BOM.json` 的 `sha256` 为准；BOM 缺失哈希的文件标记“无法校验”，不静默放行。
- 模型根目录：`<exe_dir>/models`（`PS_MODEL_DIR` 可覆盖，仅用于测试）；模型包与下载使用同一棵树。

### 5.3 模型 → 分析能力映射（当前 catalog）

| 模型 | 分析能力 | 体积 | 许可 | 默认 |
|---|---|---|---|---|
| multilingual-e5-small INT8（100 语言） | 文本语义检索 | ~135 MB | MIT | 启用 |
| Silero VAD v5 | 语音活动检测（切片） | 2.24 MB | MIT | 启用 |
| Dolphin base CTC int8 | 语音识别（ASR） | ~104 MB | Apache-2.0 | 启用 |
| PP-OCRv4 det/rec/cls + 字典 | 图片/文档文字识别 | ~16 MB | Apache-2.0 | 启用 |
| PicoDet-S | 图片概念检测 | 4.81 MB | Apache-2.0 | 启用 |
| CLIP 多语言 text + vision + 投影层 | 图片跨模态检索 | ~491 MB | 见 MODEL_BOM | 启用（`l2_clip=true`） |
| Qwen3.5-0.8B-Q4_K_M + mmproj Q8_0 | 图片描述（重型 VLM） | ~646 MB | 见 MODEL_BOM | **关闭**（`l2=false`，可在设置开启） |
| llama.cpp 运行时 | VLM/ASR 推理引擎 | 随包 | MIT/LLVM | 随包 |

- Qwen3.5 Q8 为退役配置，**不再提供下载**；默认 Q4_K_M。
- 模型包内包含全部运行模型，但不会附带测试夹具；`bge-small-zh-v1.5`、`test_wavs`、`sample1.jpg`
  已从分发中剔除（运行时不再读取）。
- 视频关键帧、相似度阈值等已知限制见 `documents/audit/KNOWN_ISSUES.md`。
## 6. 仍存在的问题（beta 前处理原则）

- 不影响 beta 发布、无功能缺口、无严重崩溃、无查询不准的问题，记录到
  `documents/audit/KNOWN_ISSUES.md` 后推迟到 1.1.1。
- 当前开放项见 KNOWN_ISSUES：KI-2026-11-18-04（器乐 VAD 幻觉）、KI-2026-11-18-01/07（reanalyze
  状态与失败语义）、KI-2026-11-13-02（并行测试偶发）、PR-5（DOCX/PDF 版面）、覆盖率门槛待拍板。

## 7. 实施顺序

1. 仓库整理：README / LICENSE / CHANGELOG / CONTRIBUTING / SECURITY / issue 模板。
2. 版本号统一到 1.1.0（展示 1.1 Beta）。
3. 模型下载：IPC 契约 → indexd worker → GUI 模型 tab → 缺失模型提示。
4. `tools/gui-verify/Package.ps1` 生成自包含交付树与 zip（junction 实体化、排除 `data/` 与 staging 环境、写入包内 `config.toml`、产出 zip + 逐文件 manifest）。
5. 整体审计（AGENTS.md 逐行审计 + 真实集成/场景），记录 `_tmp/audit/`。
6. 回归：staging 启动、设置目录即索引、重型缺模型提示、下载/校验/续传链路。

## 8. 预发布自包含验收记录（2026-12-01）

验收方式：在独立目录 `_tmp/fresh-install-2026-12-01-r3/OmniRepere` 全新解压，清空全部
`PS_*` / `OMNIREPERE_CRASH_DIR` 环境变量，不触碰 `_tmp/staging` 的用户测试实例。

解压顺序：应用包 → `...\OmniRepere\`，模型包 → 同一个 `...\OmniRepere\`。

结果：

```text
ps.exe config.toml ping
  → pong server=1.1.0 protocol=0.41（首次 6657 ms，含首次启动开销）

ps.exe config.toml models
  → models ready 5/6（未启用 1）
     bge     READY（multilingual-e5-small，已装载）
     ocr     READY（按需）
     picodet READY（已装载）
     clip    READY（按需）
     vlm     disabled（l2=false，可在设置开启）
     asr     READY（已装载）

ps.exe config.toml index-status
  → paused=false object_docs=0 content_docs=0 pending=0
    heavy_enabled=true census_settled=true parse_failures=0
```

安装目录布局完整：`data models runtime config.toml MODELS-README.txt MODEL_BOM.json
OmniRepere.exe personal-searchd.exe personal-indexd.exe personal-queryd.exe ps.exe`；
`data/` 首次启动自动创建 `business captions content-index covers dup-plane engine-state
logs object-index previews segments textstore timeline concepts.sqlite vectors.bin`。

进程全部从安装目录启动（`searchd 32348`、`indexd 63660`、`queryd 55108`），
`models/` 树 16 个文件、1,399,532,729 字节；验证结束后已全部 kill，未残留进程。

三条硬性要求对应证据：

| 要求 | 证据 |
|---|---|
| 前后端自包含 | 应用包内含 GUI + 三个 daemon + CLI + runtime；全部位于 `OmniRepere\`；232 个文件、315 MB 解压后可直接运行 |
| 模型不越界 | `ModelDownloadHandle::spawn(artifact_root(data_dir))`，`artifact_root` 解析到 `<exe_dir>/models`；`data/model` 仅作为旧安装兼容；崩溃转储默认 `<install>\data\crash` |
| 即开即用 | 包内 `config.toml`；`ps.exe ping` 无任何环境变量即成功；GUI `App::OnLaunched` 首次启动自动调用 `LaunchBackgroundService()`；`data/`、`models/` 均相对安装目录 |

遗留事项（发布前需拍板）：

- 覆盖率门：当前 82.64%，`xtask/coverage-policy.txt` min-lines 82；`AGENTS.md` 要求 100%
  （KI-2026-11-24-02，P1）。
- P2 已知限制：视频关键帧抽取不均匀、相似阈值与文本共用，是否作为 beta 已知限制发布。
- 应用内下载的 ModelScope/镜像 URL 交互已实现，但尚未在真实公网环境完成一次全模型下载回归；
  离线模型包路径已完整验证。
