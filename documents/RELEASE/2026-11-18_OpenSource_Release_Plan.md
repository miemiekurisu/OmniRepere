# OmniRepere 1.1 Beta 开源发布准备方案（2026-11-18）

本文件记录开源发布前的调研结论、仓库整理目标、交付物形态与模型下载设计。
它是 beta 发布的工作基线，后续实现以本文件为准；与 `ARCHITECTURE.md` 冲突时以架构文档为准。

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
  但模型落到应用自己的 `staging/models/<lane>` 目录（与当前 loader 的候选文件约定一致）。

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

目标：解压 → 双击 `OmniRepere.exe` → indexd/queryd/searchd 自动拉起 → 设置目录后立即索引。

zip 布局（`OmniRepere/` 为根目录）：

```text
OmniRepere/
  OmniRepere.exe            # 主程序（GUI + supervisor）
  personal-indexd.exe
  personal-queryd.exe
  personal-searchd.exe
  ps.exe                    # CLI（可选，便于诊断）
  onnxruntime.dll
  runtime/                  # ffmpeg 等外部组件（按 ADR-DIST-001）
  models/                   # 由模型包提供（可缺省；缺失走下载 tab）
    bge/ silero/ dolphin/ ppocr/ picodet/ clip/ vlm/
  data/                     # 首次运行生成（索引、状态）
  README.txt / LICENSE / THIRD_PARTY.md / MODEL_BOM.json
```

- `tools/gui-verify/Package.ps1` 负责把 staging 树实体化为可交付目录：`models`/`runtime`
  的目录联接（junction）复制为实体目录，排除 `data/`、`staging.env`、`staging-env.ps1`
  与调试符号，并在包根写入自包含 `config.toml`（`endpoint_name = "personal-searchd.sock"`、
  `data_dir = "data"`）。GUI 启动时把同目录的 `config.toml` 交给 `personal-searchd.exe`，
  后者把工作目录固定到安装目录，因此 `data/` 永远落在安装目录内。

  生成命令与产物（默认拆包）：

  ```text
  pwsh -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta
    _tmp/artifacts/OmniRepere-1.1.0-beta/OmniRepere/          # 应用可交付目录树
    _tmp/artifacts/OmniRepere-1.1.0-beta-win64.zip            # 应用包（不含 models/，约 99 MB）
    _tmp/artifacts/OmniRepere-1.1.0-beta-manifest.json        # 应用包逐文件 bytes + sha256
    _tmp/artifacts/OmniRepere-1.1.0-beta-models-win64.zip     # 模型包（zip 根为 models/，约 1.04 GB）
    _tmp/artifacts/OmniRepere-1.1.0-beta-models-manifest.json # 模型包逐文件 bytes + sha256
  ```

  模型包解压到 `OmniRepere.exe` 所在目录即得到 `OmniRepere\models\...`，supervisor 按自身可执行文件
  解析 `models/`，无需改配置。`models/` 占交付体积 83%，拆包后模型与二进制可以各自独立升级：
  换一个权重重下 1 GB，换一个二进制不用重下 1 GB。

  需要单文件离线整包（U 盘分发）时用：

  ```text
  pwsh -File tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta -WithModels
    _tmp/artifacts/OmniRepere-1.1.0-beta-full-win64.zip       # 应用 + models 单包（约 1.11 GB）
  ```

- `data/` 不进入 zip；首次启动创建并写入。
- 缺失模型时的行为：轻量索引（元数据/文本）照常工作；开启重型分析时提示“缺少模型”，
  引导到“设置 → 模型”tab 下载，不阻塞前台搜索。

## 5. 模型下载设计

> **实施状态（2026-11-21）**：本节为设计稿，beta 未实现应用内下载。1.1 beta 以独立
> 模型包（`OmniRepere-1.1.0-beta-models-win64.zip`）分发；下载 tab 延后到 1.1.1，
> 见 `KI-2026-11-21-09`。

### 5.1 交互

“设置 → 模型”tab：

- 顶部：HF 端点输入框（默认 `https://hf-mirror.com`，可改为 `https://huggingface.co` 或自建镜像），
  保存后所有下载立即生效。
- 模型卡片列表：名称 / 用途（文本语义、OCR、概念、跨模态、图片描述、语音识别）/ 体积 / 许可 /
  当前状态（未安装、下载中 x%、已校验、校验失败）/ 下载、暂停、校验按钮。
- 许可提示：非商用或需授权模型（如 LFM 系）必须在卡片上标注，默认不勾选。

### 5.2 实现分层

```text
GUI（SettingsWindow 模型 tab）
  └─ IPC: ModelCatalog / ModelStatus / ModelDownload(Start|Cancel|Verify)
       └─ personal-indexd：下载 worker（单并发、bounded 队列）
            ├─ URL 组装：{endpoint}/{repo}/resolve/{revision}/{file}
            ├─ HTTP Range 续传至 models/<lane>/<file>.incomplete
            ├─ 完成后 SHA-256 校验 → 原子 rename
            └─ 状态持久化 models/download-state.json（可恢复）
```

- GUI 不直接持有下载 authority；progress 通过 IPC 查询（或订阅事件），避免 GUI 侧网络逻辑。
- 并发上限：1 个活跃下载 + 1 个排队；单文件 4 连接以内；写盘顺序流式（不整文件入内存）。
- 资源边界：下载限速可配置（默认不限），仅在前台空闲时启动（复用“只在空闲时索引”语义）。
- 校验：以 `MODEL_BOM.json` 的 `sha256` 为准；BOM 缺失哈希的文件标记“无法校验”，不静默放行。

### 5.3 模型 → 分析能力映射（用于卡片说明）

| 模型 | 分析能力 | 体积 | 许可 |
|---|---|---|---|
| bge-small-zh-v1.5 INT8 | 文本语义检索 | 22.9 MB | MIT |
| silero-vad-v5 | 语音活动检测（切片） | 2.14 MB | MIT |
| dolphin-base-ctc int8 | 语音识别（ASR） | 98.9 MB | Apache-2.0 |
| PP-OCRv4 | 图片/文档文字识别 | 15.5 MB | Apache-2.0 |
| PicoDet-S | 图片概念检测 | 4.6 MB | Apache-2.0 |
| CLIP text + vision | 图片跨模态检索 | 850.8 MB | 见 MODEL_BOM |
| Qwen3.5-0.8B Q8（VLM） | 图片描述（重型） | ~970 MB | 见 MODEL_BOM |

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
