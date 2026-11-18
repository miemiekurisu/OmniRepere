# UAT · ASR 音乐类质量基线（KI-2026-11-18-02 收尾）

日期：2026-11-18 CST
环境：Windows 11 x64，release 构建，`crates/ps-asr/tests/integration.rs`
模型：Dolphin INT8（`PS_ASR_DOLPHIN_DIR=_tmp/models/dolphin`，`SHERPA_ONNX_DLL_DIR=_tmp/runtime/sherpa`）
线程：2

## 1. 结论

- 原测试失败 **不是** VAD 切分缺陷，而是 fixture 期望错误：`song60s.wav` 前 60 s 为器乐前奏，无唱词。
- 有唱词片段（vocal05_60s）输出 128 字符，admission Ok，RTF 0.067（约为实时速度的 15 倍）。
- 静音/单音被正确拒绝（`NoLetters`）。
- 遗留问题：纯器乐仍可能通过 admission 并写入幻觉文本 → 已记 `KI-2026-11-18-04`（P2，未修）。

## 2. 逐 fixture 实测

| fixture | 时长送入 | chars | tokens | admission | RTF |
|---|---|---|---|---|---|
| vocal05_60s（唱词段落） | 60 s | 128 | 84 | Ok | 0.067 |
| vocal02_60s | 60 s | 108 | 72 | Ok | 0.067 |
| vocal13_90s（切片） | 60 s | 66 | 47 | Ok | 0.067 |
| track13_60s | 60 s | 17 | 10 | Ok | 0.067 |
| song60s（器乐前奏） | 60 s | 4 | 4 | Ok | 0.067 |
| jazz60s（纯器乐） | 60 s | 191 | 64 | Ok（英文幻觉，错误） | — |
| speech_zh | 5 s | 29 | 16 | Ok | — |
| silence60s | 60 s | 0 | 1 | NoLetters | — |
| tone60s | 60 s | 0 | 1 | NoLetters | — |

`song60s.wav` 逐 10 s 窗口字符数：0、0、0、9、0、0、4（前 20 s 为器乐，RMS < 0.13）。

## 3. VAD 行为

| fixture | 语音段数 | 语音合计 | 说明 |
|---|---|---|---|
| song60s | 15 | 26.02 s | 音乐被判语音 |
| jazz60s | 16 | 38.30 s | 音乐被判语音 |

jazz60s 逐窗 admission：15 窗中 6 窗通过（11–12 s/4c、17–19 s/5c、28–33 s/9c、38–42 s/27c、44–46 s/9c、55–56 s/4c），其余被 `NoLetters` / `TooFewLetters` 拒绝。

## 4. 测试用例变更

| 用例 | 断言 |
|---|---|
| `transcribes_real_vocal_song_slice_60s` | chars ≥ 40、tokens ≥ 20、admission Ok、RTF < 0.35 |
| `instrumental_intro_slice_is_bounded` | chars ≤ 16、tokens ≤ 8、RTF < 0.35 |
| `silence_and_pure_tone_are_refused` | 文本为空且 admission 必须 Err |

三个用例在 fixture 缺失时显式 `eprintln!` 跳过理由，不做静默 skip；结果：`8 passed; 0 failed`。

## 5. 质量边界（对用户的含义）

- 语音内容：ASR 可用，RTF 0.067，适合索引期跑。
- 有唱词歌曲：可用，字符量正常。
- 器乐/前奏：不应产生文本；当前仍有部分窗口漏过（KI-2026-11-18-04）。
- 检索侧建议：对音乐类文件的 ASR 片段降权，直到 18-04 修复完成。