# macOS 条线开发记录(2026-09-17)

环境:macOS 26.6.2 / Apple Silicon(arm64)/ rustc 1.95.0(Homebrew)/ ffmpeg 8.1.1(Homebrew)。
开发代理:`http://127.0.0.1:18001`(cargo/curl env 注入,不入库)。
本文件为开发侧记录;唯一权威架构文档不动。

## 已打通(mac 实测)

- workspace `cargo check/test --all-targets` 全绿;`cargo clippy -D warnings` 全绿(rustc/clippy 1.95)。
- 真实模型 lane:
  - BGE(ONNX 量化)、PP-OCRv4(det/rec/cls + keys)、silero-VAD:全过(sha256 与 ADR-MODEL-002 一致)。
  - ASR:sherpa-onnx v1.13.7 **osx-arm64** c-api(dlopen `.dylib`)+ dolphin int8:6/6 集成测试过(真实中文 60s、FLAC 24/48k、corrupt-onnx 进程隔离)。
  - VLM:llama.cpp b11010 **bin-macos-arm64** + Qwen3.5-0.8B-Q8_0 + mmproj-F16:`e2e_l2_caption_pipeline` 过(llama-server 真 spawn、caption 落库)。
- UAT(真实进程对 + 真 IPC,6 场景)mac 全绿:`#![cfg(windows)]` 门撤除,POSIX 进程组树杀(process-wrap ProcessGroup)真实生效。
- GUI:`ps-gui` release 可启动、pong、干净退出。

## 本轮修复(含跨平台缺陷)

1. **CPU 采样永不更新**(`ps-exec::cpu_load`,Win/Linux 同有):首次调用提前 `?` 退出导致 snapshot 永远为空 → OCR tier/Governor CPU 信号恒 None。已修:首次播种、二次出数。
2. **UAT 端点 ID 碰撞**(clock subsec_nanos → pid<<32|AtomicU64):mac 并行 spawn 实测撞名 EADDRINUSE。
3. **macOS stale UDS**:daemon 被 SIGKILL 后 socket 文件残留,重启 bind 失败(Windows 管道/Linux abstract 无此问题)。`ps-ipc::bind_checked` 加 connect 探针 + 仅删 socket inode + 一次重试;活监听绝不抢绑。
4. **ffmpeg 8** 拒绝输出侧 `-skip_frame`(`ps-media::frames`)→ 移入输入侧(语义本就是解码器选项,旧版宽容)。
5. **ps-gui** 缺 `Response::StreamBatch` match 臂(ADR-IPC-WIRE-002 引入的 --all-targets 编译错)。
6. rustc/clippy **1.95 新 lint**(collapsible_match/nonminimal_bool/large_enum_variant):audio/office/lib/vad_poc 清理,行为不变。
7. **ps-engine test_support `_tmp` mkdir race**:并行 run-dir 创建/plate prune 曾出现 `create_dir_all` `InvalidInput` 与 abort 噪声。已修:run-dir 名称 sanitize + pid/counter/nanos 唯一化 + 短重试;创建持进程内 `TMP_DIR_LOCK`,run-dir 删除不持锁,plate prune 只 `try_lock` 后短 `remove_dir`,避免大目录清理拖住 5s timed_test。
8. **ps-media track 测试 `_tmp` 路径错误**:`crates/ps-media/_tmp` 违反仓库 `_tmp` 规则且残留。已修:改为仓库根 `_tmp/tests/ps-media`,测试成功后通过 guard 清理 run dir。
9. **ps-uat scenario warning**:未使用 `create_dir_all` Result,补齐 expect,消除 `--all-targets -D warnings` warning。
10. **模型 runtime 实测**:运行时存在且可用:`libsherpa-onnx-c-api.dylib`、Dolphin int8、llama-server + Qwen3.5 + mmproj、PP-OCRv4、BGE int8、Silero VAD。已实测 `cargo test -p ps-asr --all-targets`、`cargo test -p ps-model --all-targets`、`cargo test -p ps-uat --test scenarios`；带 `SHERPA_ONNX_DLL_DIR` / `PS_ASR_DOLPHIN_DIR` / `PS_UAT_MODEL_DIR=_tmp/model-root` / `PS_UAT_L2_DIR` 后 VLM/ASR/OCR/BGE 均不 skip-clean。
11. **UAT L2 作用域污染**:此前只要设 `PS_UAT_L2_DIR`，所有 UAT children 都被注入 `PS_L2=1`，导致 baseline 两图 4 docs 变成 6 docs。已修:default `spawn_pair` 强制 `PS_L2=0`，只有 `spawn_pair_l2` 显式开启 L2。

## 真实 Downloads smoke(2026-09-17,23G / 37k files)

- 直接 `ps index /Users/kurisu/Downloads` 完成 36705 可见文件;ping/status/index-status/search(`pdf`、`png`、`mp4`、中文 `报告`)均通过;隐藏 dotfile 不计入。
- 重启恢复:重新打开后对象数与检索仍在;`report` 命中恢复。
- macOS native watcher 在 `Downloads` 子目录通过 create/rename/modify/delete,收敛时间 < 5s。
- 直接 `ps index` 删除后 stale hit 会等待后台 reconcile/full pipeline 收敛;小型子树实测最终收敛,`pending` 大时不会瞬时清除。
- 大 Downloads root 下 `stop` 可能等待当前 reconcile/content 后台处理,小 root graceful stop 约 1s;未判为 macOS 专属缺陷。

## macOS 平台实现(原 “mac pending” 补全)

- `ps-exec::governor`(imp,mac):
  - 电量:IOKit IOPS(自建 "PowerSourceState"/"Discharging" CFString 值比较;SDK IOKit.tbd 不导出 kIOPS*Key 常量符号);
  - 可回收内存:`host_statistics64(HOST_VM_INFO64)` free+inactive+speculative(比 Linux MemAvailable 保守,注释);
  - 辅助线程降优先级:`pthread_set_qos_class_self_np(QOS_CLASS_UTILITY)`(mac 上 setpriority 会命中全进程,禁用)。
- `ps-exec::cpu_load`(imp,mac):`host_statistics(HOST_CPU_LOAD_INFO)`,idle=IDLE(nice 记 busy,与 Linux /proc/stat 语义对齐)。
- `ps-bench` RSS:`task_info(MACH_TASK_BASIC_INFO).resident_size`。
- `ps-asr`:c-api 库名 dll/dylib/so 三态单一来源(`crates/ps-asr/capi_lib_name.rs`,build.rs 与 platform.rs 共享 include)。
- CI:`.gitea/workflows/ci.yml` 新增 `test-macos` job(需带 `macos-latest` 标签的 runner 才能真正跑起来)。

## 未跑/待办(mac 条线)

- `non_utf8_filename_chinese_recall` 门改为 linux-only(APFS 在 syscall 层拒绝非 UTF-8 文件名 EILSEQ,fixture 在 mac 物理不存在)。
- 工件缺口(需要一次性导出,均 skip-clean,不挡 CI):
  - `det-bench/picodet_s_416.onnx`:官方仅有 .pdparams,需 paddle+paddle2onnx 导出;
  - `emb-bench/{text_tower,vision_tower}.onnx`:M-CLIP 文本塔 pooling+Dense 折叠导出(原脚本 `_tmp/scripts/export_emb_bake.py` 在 Windows 开发机);
  - COCO val2017 全集(仅 det bench;单图 000000000139.jpg 已就位)。
  - `det-bench/thumbs`(个人照片)不可复现 → `ps-model` 的 vlm_poc 照片用例 skip;但 `ps-uat` 的 `e2e_l2_caption_pipeline` 已用生成 fixture + llama-server 真实跑过。
- UAT fixture:`_tmp/scripts/gen_uat_fixture.sh`(PIL 白底大字,≥15 字满足 `ocr_body_admission min_chars=15`;短文本会被 UI 噪声保护门按设计拒绝——第一轮 UAT 失败即此因,非缺陷)。
- debounce 用例 50ms 静默窗在全量高并发下有 flake 记录(quiet 复跑过);后续可 FakeClock 化。
- coverage(llvm-cov 100% gate)与 fuzz 预算未在本轮执行。
- GUI 仅存活 smoke;macOS 托盘/热键/IME 等 §22 清单未做。

## 资产清单(_tmp/downloads,删除可重建)

| 目录 | 来源 | 备注 |
| --- | --- | --- |
| bge-small-zh-v1.5 | Xenova HF onnx 导出 | sha 对齐 MODEL_BOM |
| silero-vad | onnx-community(model/model_int8 → 重命名) | |
| ppocrv4 | SWHL/RapidOCR HF + modelscope v3.5.0(cls)+ PaddleOCR(dict)+ RapidOcrOnnx(sample1.jpg sha=f7cc21fd…) | det/rec sha 与 ADR-MODEL-002 一致 |
| dolphin-sherpa | k2-fsa asr-models 2025-04-02 tarball | |
| sherpa-osx | k2-fsa v1.13.7 **osx-arm64-shared-no-tts** | SHERPA_ONNX_DLL_DIR 指向其 lib/ |
| vlm-lamacpp | llama.cpp b11010 bin-macos-arm64(bin/llama-server)+ unsloth Qwen3.5-0.8B-Q8_0 + mmproj-F16 | |
| det-bench | COCO CDN 单帧 | picodet 待导出 |
