# OmniRepere

OmniRepere（本仓库原名 Personal Search Engine）是一个本地优先的个人全媒体搜索工具：
把散落在磁盘、网盘和移动硬盘里的文件、文档、图片、视频与音频变成可检索的统一索引，
并支持文件名、全文、语义、OCR、语音转写与图片描述等多路检索。

- 当前版本：**1.1 Beta**（Windows x64）
- 许可证：GPL-3.0-or-later
- 架构基线：`ARCHITECTURE.md`，权威设计文档见 `documents/PersonalSearch_唯一权威架构设计与分期开发路线_v1.4_2026-09-23.md`

## 功能

- **文件名 / 路径检索**：前缀、子串、模糊、多词 AND 组合，毫秒级返回。
- **全文检索**：TXT / Markdown / HTML / PDF / Office 文档文本抽取并建立倒排索引。
- **图片理解**：OCR（PP-OCRv4）、概念检测（PicoDet-S）、跨模态检索（CLIP）、可选图片描述（VLM）。
- **音频 / 视频**：VAD 切片 + 离线 ASR 转写，视频关键帧与内嵌字幕抽取。
- **结果呈现**：分页 + 下拉延迟加载、缩略图预览、命中高亮（精确命中红色、词相似命中蓝色）、
  重复文件折叠与展开、文件夹命中优先展示。
- **索引管理**：轻量索引与重型分析分离；支持“只在空闲时索引”、增量更新、
  重建、排除规则、多根目录。

## 进程架构

```text
OmniRepere.exe        GUI + 进程监督（WinUI 3 / C++）
personal-indexd.exe   索引与重型分析 authority（Rust）
personal-queryd.exe   查询 authority（Rust）
personal-searchd.exe  兼容 launcher，仅监督 split 进程
```

三进程通过命名管道 IPC 通信。GUI 不持有业务 authority；关闭 GUI 时后台随之退出。

## 运行要求

- Windows 10 1809+ / Windows 11，x64
- 无需预装 Visual C++ 运行库：MSVC C/C++ 运行库随包分发（Microsoft 可分发代码，
  声明见包内 `LICENSE-MSVC-Redistributable.txt`）
- 首次索引需要可用的磁盘空间（索引体积与文件数量相关）
- 重型分析需要模型包（见「安装」与「模型」）

## 安装（发布包）

发布包无需安装器：

- 解压 `OmniRepere-1.1.0-beta-win64.zip` 得到 `OmniRepere\`，其中包含 `OmniRepere.exe`、
  后端 `personal-*.exe`、`runtime/`（llama.cpp、sherpa-onnx、onnxruntime）与 `config.toml`。
  本包不含模型与索引；双击 `OmniRepere.exe` 即启动 GUI 并同时拉起索引与查询后端，
  `data/`（索引、状态、日志）在程序目录下首次启动时自动创建。
- 补齐模型：进入「设置 → 模型与推理」，选择 ModelScope 或 HuggingFace（可填自定义镜像站点地址），
  点击按钮下载缺失模型；支持断点续传与 SHA-256 校验，进度显示在按钮与每个模型行上。
  未下载模型时文件名 / 全文检索可用，分析车道显示「未就绪」，不会启动缺失的模型。
- 离线分发可选提供模型包，解压到同一 `OmniRepere\` 目录得到 `OmniRepere\models\`。

每个发行归档附带逐文件 SHA-256 manifest（`*-manifest.json`），`MODEL_BOM.json` 记录模型文件与许可证。
归档自身的 SHA-256 由发行方在发布说明中给出（文件内不写自身校验和，避免自引用失真）。

## 构建

前置：

- Rust stable（edition 2024，需 1.85+）
- Visual Studio 2022 + MSBuild（WinUI 3 / Windows App SDK）
- PowerShell 7 (`pwsh`)

完整构建并组装 staging：

```powershell
pwsh tools/gui-verify/Build-Staging.ps1 -Configuration Release -SelfContained
pwsh tools/gui-verify/Run-Staging.ps1 -Configuration Release
```

只构建 Rust 后端：

```powershell
cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release
```

测试：

```powershell
cargo nextest run --workspace
pwsh tools/gui-verify/Unit.ps1
```

## 模型

模型不随源码仓库分发。可由应用内下载（「设置 → 模型与推理」）或离线模型包 `OmniRepere-1.1.0-beta-models-win64.zip` 提供全部六个车道；下表为解压后的体积参考：

应用内下载按“功能包”成套提供（文本向量 / OCR / 概念检测 / CLIP / VLM / ASR），一个分析功能需要的配套模型一次补齐；单个模型也可单独下载。全新安装默认关闭所有重分析车道，开启某项分析前界面会提示并可直接下载对应功能包。

| 模型 | 分析能力 | 体积 |
|---|---|---|
| multilingual-e5-small INT8 | 文本语义检索（100 语言，384 维） | 118.3 MB |
| bge-small-zh-v1.5 INT8（已退役，可回滚） | 旧版中文文本语义 | 22.9 MB |
| silero-vad-v5 | 语音活动检测 | 2.14 MB |
| dolphin-base-ctc int8 | 语音识别 | 98.9 MB |
| PP-OCRv4 | 图片 / 文档文字识别 | 15.5 MB |
| PicoDet-S | 图片概念检测 | 4.6 MB |
| CLIP text + vision | 图片跨模态检索 | 850.8 MB |
| Qwen3.5-0.8B Q4_K_M + 视觉投影 | 图片描述（重型，出厂默认权重对） | 508 MB + 108 MB（Q8_0 投影；应用内下载为 F16 投影，约 195 MB） |

状态查看：设置 → 高级 → 诊断输出会实时列出文本向量 / OCR / PicoDet / CLIP / VLM / ASR 六个车道的就绪状态；缺失工件只影响对应车道，不影响文件名与全文检索。文本向量车道使用 multilingual-e5-small（384 维，query/passage 非对称前缀），切换到它需要重建文本向量索引。模型文件的 SHA-256 与许可证见 `MODEL_BOM.json`。

## 配置与数据

- 配置：`config.toml`（位于程序目录或 `PS_CONFIG` 指定路径）
- 数据：`data/`（索引、状态、日志），首次启动自动创建
- 环境变量：`PS_MODEL_DIR` 覆盖模型目录

## 开发规范

所有 production code 必须遵守 `AGENTS.md`：逐行审计、100% 单元测试覆盖、
真实集成与场景测试、有界资源、临时产物只进 `_tmp/`。

## 许可

本项目以 GPL-3.0-or-later 发布，见 `LICENSE`。
第三方依赖与模型许可见 `THIRD_PARTY.md` 与 `MODEL_BOM.json`。
