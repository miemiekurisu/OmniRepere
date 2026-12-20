# OmniRepere

[简体中文](README.md) | English

How long does it take to find a video casually shot years ago, an unnamed screenshot, a voice recording, or a PDF/Office document buried deep in a folder?

To put an end to the "folder-hunting nightmare," I built OmniRepere from scratch: a multimodal search engine powered by local large models that anyone can use. Invoke it at any time with the search hotkey. Whether files are scattered across a local disk, an external drive, or a NAS share, documents, images, videos, and audio all go into one unified index, enabling millisecond-level text-to-image and text-to-video search, spoken-content search, and direct full-text hits.

Many people assume that running multimodal large models locally requires an expensive GPU and that the computer will slow to a crawl. To remove that barrier, I designed OmniRepere around a "small and large models working together + light and heavy indexing" architecture:

• **Available to everyone, CPU-only, no discrete GPU required**: It does not demand a high-end configuration. Mainstream x86 computers such as 10th- and 11th-generation Intel Core machines can run it entirely on the CPU, bringing multimodal AI search to ordinary laptops.

• **Small and large models working together for both speed and depth**: Small models (OCR, concept detection, and CLIP vectors) extract features quickly, while quantized large models (VLM visual understanding + ASR speech transcription) understand images and spoken content in depth. Multiple retrieval paths are fused seamlessly, so results are both accurate and comprehensive.

• **Light and heavy indexing for very low resource use**: Lightweight filename and full-text indexes are built first and respond in milliseconds. Deep large-model understanding runs in a separate heavy-task queue, is enabled on demand, and unloads when idle. Background resident memory is only about 90 MB, so the application does not stutter or compete for resources.

• **100% private, fully offline local inference**: All indexing, vectors, and model inference run on the local machine. It works without a network connection and never uploads private files or search records.

> The current UAT GUI is in Simplified Chinese. This English README is a complete documentation translation. UI labels and sample output that appear in the application are retained in their original form where useful, often with an English explanation.

[Features](#features) · [Quick Start](#quick-start) · [User Guide](#user-guide) · [Performance](#performance) · [Configuration and Data](#configuration-and-data) · [Build and Test](#build-and-test)

## Features

- **Filename / path search**: prefix, substring, multi-word AND, OR, exclusions, phrases, and grouping, with millisecond responses.
- **Full-text search**: text extraction and inverted indexing for TXT / Markdown / HTML / PDF / Office and other documents.
- **Image understanding**: OCR (PP-OCRv4), concept detection (PicoDet-S), cross-modal retrieval (CLIP), and optional image descriptions (VLM).
- **Audio / video**: covers and keyframes, pHash-based identical/similar grouping, and optional voice-activity detection and ASR transcription.
- **Result presentation**: type filters, paging plus delayed loading on scroll, preview pane, hit highlighting (red for exact hits, blue for fuzzy/semantic/similar hits), folder hits ranked first, and duplicate/similar files merged into groups.
- **Index management**: light and heavy task separation, incremental updates, exclusion rules, idle throttling, multiple roots, and per-root rebuild/reconcile.
- **Model management**: in-app download by feature bundle or individual model, with ModelScope / HuggingFace (custom mirror supported), resumable transfers, and SHA-256 verification; llama.cpp is bundled with the application.

## Quick Start

### 1. Unpack and run

No installer is required. The UAT validation package is named `OmniRepere-1.1.0-beta-uat-win64.zip`; the regular release package is named `OmniRepere-1.1.0-beta-win64.zip`. Both have the same directory layout and do not include model weights by default. Unpack either package into any writable directory to get:

```text
OmniRepere\
  OmniRepere.exe            GUI and process supervision
  personal-searchd.exe      Background service launcher / supervisor
  personal-indexd.exe       Indexing and heavy analysis
  personal-queryd.exe       Query service
  ps.exe                    Command-line diagnostics
  runtime\                  llama.cpp, sherpa-onnx, onnxruntime
  models\                   Models (not bundled; created when a download starts)
  data\                     Index, state, logs, preview cache (created on first launch)
  tpa\                      Optional third-party tools directory (created on first detection)
  config.toml               Configuration
```

The application is self-contained: the MSVC C/C++ runtime is bundled (see `LICENSE-MSVC-Redistributable.txt` in the package), so a separate Visual C++ runtime installation is not required. The index, models, and runtime data all stay inside the unpacked directory; only "Start with Windows" writes a registry value for the current user.

**FFmpeg exception**: The package does not include FFmpeg / FFprobe. Filename, path, and full-text search do not require FFmpeg. Video metadata, keyframes, embedded subtitles, and video audio-track ASR require a Windows build that you download yourself. Put `ffmpeg.exe` and `ffprobe.exe` directly in the application's `tpa\` directory (recommended), or make them available through the system `PATH`. You do not need to create `tpa\` manually; external-dependency detection creates it automatically. See [FFmpeg External Dependency](#ffmpeg-external-dependency).

### 2. First launch

Double-click `OmniRepere.exe`. The GUI starts the background services in the same directory automatically. The first launch creates `data\`; starting a model download creates `models\`; detecting external tools creates `tpa\`. Once the tray icon appears, the application is resident. The default hotkey **Alt+2** opens the search overlay.

On the first manual launch with no scan locations configured, the application automatically opens "Settings → Scan Locations" and shows the "Get started" card. A login launch (Start with Windows) does not open this window.

Open "Settings → Scan Locations" (「设置 → 扫描位置」), click "Add" (「添加」), and select one or more folders to index. After a new root is added, the status bar first shows "Scanning" (「正在扫描」), then displays something like this after the census completes:

```text
Light task progress 42% · 38,624 files total · 16,201 indexed · 240 skipped
```

- **Light tasks** handle file census, text extraction, full-text indexing, previews, and baseline vectors. They do not invoke generative large models.
- **Heavy tasks** are optional deep image/video analysis, disabled by default. The corresponding models must be downloaded before they are enabled.

### 3. Wait for the light task to settle

Light tasks run incrementally in the background, and already indexed files can be searched at any time. The dot on the left side of the status bar shows the background indexing service connection state: **green = connected, red = not connected**. The button on the right can start, stop, or restart the service.

When the light task finishes, the status shows "Light task completed" (「轻任务已完成」). Filename and full-text search are then available. If advanced analysis is enabled, heavy tasks continue after the light task in their own queue and display separately:

```text
Heavy task progress 18% · 6,448 / 36,081 completed · 29,633 remaining · 16 in progress
```

### 4. Search

Press **Alt+2**, then type keywords. A space between words means AND; `|` means OR; a leading `-word` or `!word` excludes a term; quotes form a phrase; and `< >` groups terms. Use ↑ / ↓ to select a result, Enter to open it with the system default action, and → / ← to expand or collapse duplicate/similar groups. **Ctrl+Enter** toggles compact/extended browsing in the same window.

### 5. Optional: models and advanced analysis

Open "Settings → Models & Inference" (「设置 → 模型与推理」):

1. Choose a download source: ModelScope (built-in official endpoint) or HuggingFace (default mirror `https://hf-mirror.com`; a custom mirror URL can be entered).
2. Download by feature bundle (recommended), or download individual models below. The button itself is the progress bar and supports resumable transfers and SHA-256 verification.
3. When a download batch finishes, the background indexing service restarts automatically and model status refreshes; no manual restart is needed.

Model downloads do not include FFmpeg / FFprobe. If you need video or audio analysis, install FFmpeg separately as described in [FFmpeg External Dependency](#ffmpeg-external-dependency).

Then open "Settings → Advanced" (「设置 → 高级」), enable "Enable advanced analysis" (the master switch), and turn on specific channels as needed. A fresh installation starts with all heavy-analysis channels disabled, so no deep background tasks run.
## Application Components and Data Locations

| File | Purpose |
|---|---|
| `OmniRepere.exe` | WinUI 3 GUI, global hotkey, tray, and process supervision |
| `personal-searchd.exe` | Compatibility launcher: supervises the lifetimes of `indexd` and `queryd` |
| `personal-indexd.exe` | Indexing and heavy-analysis authority (scanning, parsing, OCR, vectors, VLM, ASR) |
| `personal-queryd.exe` | Query authority (lexical / vector / fusion / deduplication planes) |
| `ps.exe` | CLI for diagnostics and measurement: `index-status`, `doctor`, `models`, `search`, and others |
| `runtime\` | Bundled inference runtimes (llama.cpp, sherpa-onnx, onnxruntime); FFmpeg / FFprobe are not included |
| `tpa\` | Optional third-party tools directory; only `ffmpeg.exe` and `ffprobe.exe` are recognized, and subdirectories are not scanned |
| `models\` | Model files; all remain inside the unpacked directory |
| `data\` | Index, state database, logs, preview cache, covers, subtitles / segments, and related data |
| `config.toml` | Configuration file (the `PS_CONFIG` environment variable can point to another path) |

Processes communicate over named-pipe IPC. The GUI does not hold business authority. Background services started by the GUI stop when the GUI exits. If the GUI attaches to external services that are already running, the tray clearly reports "Background service continues running" (「后台服务继续运行」) on exit.

## User Guide

Screenshots and explanations for each settings page follow. See the full [Settings Guide](documents/GUI指南/settings/README.md).

Settings navigation: [Scan Locations](#scan-locations) · [Excluded Locations](#excluded-locations) · [Preferences](#preferences) · [Keyboard Shortcuts](#keyboard-shortcuts) · [Advanced Analysis](#advanced-analysis) · [Models and Inference](#models-and-inference) · [FFmpeg External Dependency](#ffmpeg-external-dependency) · [Bottom Status Bar](#bottom-status-bar)

### Invocation and Tray

- The default global hotkey is **Alt+2**; it can be changed in "Settings → Shortcuts" (「设置 → 快捷键」).
- Tray menu: **Extended Browsing**, **Settings**, **Pause Indexing / Resume Indexing**, and **Exit**.
- Hiding the search overlay does not exit the application; background indexing continues.
- The exit label distinguishes "Exit OmniRepere (stop background services)" from "Exit OmniRepere (background services continue running)".

### Search Window

- Type tabs at the top: **All / Documents / Images / Videos / Audio / Other**. Tab / Shift+Tab cycle through them.
- The first page of results is bounded; scrolling down loads additional pages with a delay. With the preview pane enabled, the first page has the same height as the preview pane; with preview disabled, the list height follows the result count.
- The preview pane is on the right (collapsed by default; toggle with Alt+P). Documents, images, and video covers can all be previewed. Video previews use covers/keyframes generated during indexing.
- With many results, PageUp / PageDown page through the list.

### Query Syntax

- `word1 word2`: AND; both terms must be present. Example: `quarterly report`.
- `word1 | word2`: OR; either term may be present. Example: `cat | dog`.
- `-word` or `!word`: exclusion. Example: `report -draft`.
- `"phrase"`: phrase matching. Example: `"annual summary"`.
- `< >`: grouping. Example: `<cat | dog> photo`.
- OR binds more tightly than space-separated AND: `a b|c` is equivalent to `a AND (b OR c)`.
- A query may contain at most 64 syntax nodes and 8 levels of `< >` nesting. Exceeding either limit returns a syntax error instead of overloading the query service.
- Single characters (such as 「猫」 or 「狗」) and two-character Chinese words use a dedicated short-query path and do not depend on a hard-coded vocabulary.

### Matching and Ranking

- **Exact hits** (the original term in a filename / path / body) are highlighted in red; **fuzzy / semantic / similar hits** are highlighted in blue.
- Folder hits rank before files and are shown with a folder icon; the folder row itself can be opened.
- Ranking combines filename, path, body, OCR, semantic, and duplicate-group signals. Result order is stable for the same query.
### Duplicate and Similar Files

- **Identical files** (same content hash) and **similar files** (near-identical content) are **merged into one list**; the parent row appears only once.
- The parent row shows counts on the right: `N other files` and `N other similar versions`; both are shown when both kinds exist.
- **Click anywhere on the parent row** or the arrow on the right to expand. **Only the right-hand triangle collapses the group.**
- When the group is longer than the first page, one row appears inside the list: **"Click to show more, N remaining (including M similar files)"**. This row is itself a list item; clicking it appends the remaining members below. It is not a group header and never expands automatically on scroll.
- Expanded member rows are labeled **"Identical file"** or **"Similar file"**; the parent row has no such label.
- Right-clicking any member shows **"Delete this file"**. Right-clicking the parent shows the **"Multi-file operations"** submenu: **Delete other duplicates** and **Delete all (including this file)**. Identical and similar groups use the same menu and actions.

### Keyboard Shortcuts

![Shortcut settings](documents/GUI指南/settings/screenshots/04_shortcuts.png)

| Shortcut | Action |
|---|---|
| Global hotkey (default Alt+2) | Show / hide the search overlay |
| Tab / Shift+Tab | Cycle forward / backward through the six type filters |
| ↑ / ↓ | Select the previous / next active result |
| PageUp / PageDown | Page through the result list |
| Enter | Open the active result with the system default action |
| → / ← | Expand / collapse a duplicate or similar group |
| Ctrl+A / C / V / X / Z | Standard text editing in the search box |
| Ctrl+L | Focus the search box and select the query |
| Ctrl+Enter | Toggle compact ↔ extended browsing in the same window |
| Alt+P | Show / hide the right preview pane |
| F6 | Move focus into the right preview pane; press again to return to the search box |
| Esc | Close the current layer; an expanded group collapses first, and a second press hides the overlay |

### Context Menu and Deletion

Context menu for file / folder results:

- **Open file**
- **Show in File Explorer** (reveal and select the file)
- **System context menu…** (invoke the Windows Shell menu)
- **Open terminal here**

Duplicate / similar groups also have the group operations described above. Deletion flow:

1. Destructive actions show a confirmation dialog first. The default button is **Cancel**, so Enter cannot delete by accident.
2. After confirmation, control returns to the UI immediately; the actual deletion runs in a background queue and does not block search.
3. Deletion uses the **Recycle Bin** (not permanent deletion). Success shows a "Moved to Recycle Bin" toast; failure shows an error toast.
4. Read-only volumes are rejected as a whole with a message; there are no partial successes.

### Preview

- **Alt+P** shows / hides the preview pane, and **F6** moves focus into it.
- Image previews use thumbnails; document previews use extracted text; video previews use the cover / keyframe.
- "Preferences → Hover preview refresh delay" controls how long the pointer must hover before the preview refreshes (default 0.15 seconds).
- The preview cache is capped at 256 MiB, evicts by LRU, and can be rebuilt at any time without affecting the index.
### Scan Locations

![Scan locations settings](documents/GUI指南/settings/screenshots/01_scan_locations.png)

- Supports local disks, removable drives, mapped drives, and UNC network shares. Mapped drives are shown by drive letter (for example `Z:\Library`) and do not expose the server address.
- Each root's status includes indexed file count, expected count from the census, skipped count, and whether it is offline.
- Root operations:
  - **Enable / Pause**: pausing stops watching and updating that location; the existing index is retained.
  - **Reconcile**: performs a merge reconciliation with the file system without discarding existing state; changed files are re-extracted and missing files are removed.
  - **Rebuild**: discards that root's index artifacts and performs a full re-index (the slowest option).
  - **Remove**: removes the location from scan locations and clears its records from the index; **files on disk are not deleted**.
- Real-time watching on network shares may fall back to native watcher polling. This is a normal degradation, and the UI shows the actual watching method in use.

### Excluded Locations

![Excluded locations settings](documents/GUI指南/settings/screenshots/02_exclude_locations.png)

- One absolute directory path per line, up to **64 entries**, persisted to the engine state database after saving.
- Exclusion rules are **hard rules**: they take precedence over scan locations. After saving, the background converges progressively and removes already-indexed records for that directory (without deleting the original files).
- When a drive mapping changes, the alias is saved together with the rule so it remains valid on another machine.
- Cloud-sync locations such as OneDrive are always excluded so placeholder files are not treated as real content.

### Preferences

![Preferences settings](documents/GUI指南/settings/screenshots/03_preferences.png)

- **Start with Windows**: writes to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` under the value name `OmniReperePersonalSearch`, with `--autostart` in the command. Turning the switch off deletes the value.
- **Enable preview pane by default**, **Remember the last preview selection**, and **Hover preview refresh delay**.
- **Hide search overlay when focus is lost**, **Select previous query when invoked**, and **Reduce animations**.
- **Fuzzy search**, **Semantic search**, and **Index hidden files**.
- Local search history is not enabled in this Beta (the related entry points are hidden). Hiding the overlay does not retain the last query; the next invocation starts with an empty query.

### Advanced Analysis

![Advanced analysis settings](documents/GUI指南/settings/screenshots/05_advanced_analysis.png)

The "Advanced Analysis (resource-heavy)" page contains a master switch and individual channels:

| Channel | Purpose | Required feature bundle |
|---|---|---|
| Media LLM/VLM deep semantics (l2) | Objective descriptions of images and video keyframes, written to description vectors | Image/Video Descriptions (VLM) |
| CLIP visual semantic analysis (l2_clip) | Cross-modal image vectors | CLIP Image Semantics |
| Video keyframe analysis | Extract keyframes and run visual analysis | Image Concept Detection + VLM / CLIP (depending on enabled options) |
| Speech recognition (ASR) | Video / audio transcription | Speech Recognition (ASR) |
| Image concept detection | Write PicoDet concept records | Image Concept Detection |

- **When the master switch is off**, all channels stop and new requests do not start any model.
- **Index only when idle**:
  - On: indexing continues only while system CPU usage (excluding this application) is below **30%**.
  - Off: indexing continues while usage is below **90%** and pauses automatically at **90%**.
  - CPU is sampled every **5 minutes**; pause and resume can lag by up to one sampling interval.
- **Image/video analysis prompt** is editable up to 2048 bytes (UTF-8); clearing it and saving restores the default. Changes affect only files indexed afterward. The default prompt is:

```text
为搜索索引客观描述画面：先写可辨认的主体与动作，再补充最有区分度的2–4项细节，如环境、数量、颜色、外观、服饰、物品、背景或位置关系。用描述紧凑具体，不允许空泛概括；看不清的略过，不猜测、不转写文字、不加前缀。
```

(English meaning: describe the image objectively for search indexing: first state the recognizable subject and action, then add the two to four most distinguishing details such as environment, count, color, appearance, clothing, objects, background, or spatial relationships. Keep the description compact and concrete; do not use vague summaries. Omit anything unclear; do not guess, do not transcribe text, and do not add a prefix.)

![Analysis prompt and diagnostics](documents/GUI指南/settings/screenshots/05b_advanced_prompt_diagnostics.png)

- **Video frame sampling**: up to 8 frames per video (4 from the early segment and 4 from the middle segment), 512 px wide, JPEG at no more than 512 KB per frame and no more than 4 MB for the whole batch. Short videos do not sample the middle segment.
- **Video speech-recognition duration** is configurable (0 disables it; maximum 3600 seconds); disabled by default.
- Video keyframes, embedded subtitles, and video audio-track ASR depend on external FFmpeg / FFprobe. If absent, those capabilities are skipped and the rest of indexing is unaffected.
- **Diagnostic output (logs)** is collapsed by default. Expanding it shows background status lines; collapsing it does not change the width.

Settings affect only files indexed afterward. To re-analyze existing files, run "Rebuild" on the relevant scan location or rebuild the entire index.
### Models and Inference

- Download sources: **ModelScope** (official endpoint built in) or **HuggingFace** (default mirror `https://hf-mirror.com`; a custom mirror URL can be entered).
- Supports **downloading complete feature bundles** and **downloading / retrying individual models**. The button is the progress bar, and downloads support resumable transfer and SHA-256 verification.
- When a download batch finishes, the background indexing service restarts automatically and model status refreshes; no manual restart is needed.
- When enabling an analysis feature whose model is missing, the UI prompts you and offers a direct download. Downloading a model also shows the analysis feature it belongs to.
- **llama.cpp is bundled with the application** and does not need a separate download. Default inference settings are 4 threads, an 8192-token context, 48 generated tokens, a 384 px long edge for input images, and unloading after 60 seconds idle.
- All model files live in `models\` and are never written outside the unpacked directory.
- Model downloads do not include FFmpeg / FFprobe; those are separate external dependencies. See [FFmpeg External Dependency](#ffmpeg-external-dependency).

![llama-server settings](documents/GUI指南/settings/screenshots/06_models_runtime.png)

| Feature bundle | Model | Size |
|---|---|---|
| Text vectors (multilingual) | multilingual-e5-small INT8 + tokenizer (100 languages, 384 dimensions) | 129.1 MB |
| OCR text recognition | PP-OCRv4 detection / recognition / orientation / dictionary | 15.5 MB |
| Image concept detection | PicoDet-S | 4.6 MB |
| CLIP image semantics | CLIP ViT-B/32 image tower + multilingual text tower (INT8) + tokenizer + projection layer | 467.9 MB |
| Image/video descriptions (VLM) | Qwen3.5-0.8B Q4_K_M + F16 vision projection | 703.3 MB |
| Speech recognition (ASR) | Silero VAD + Dolphin multilingual CTC INT8 + vocabulary | 101.5 MB |

Notes:

- Text vectors have moved to multilingual-e5-small. The older `bge-small-zh-v1.5` is retired and no longer offered for download. Switching to multilingual vectors requires rebuilding the text-vector index.
- The VLM uses **Q4_K_M** language weights by default; the vision projection is downloaded as F16 (about 195.5 MB) by default. If a Q8_0 projection (about 108 MB) already exists locally, the runtime accepts it as an equivalent artifact, but the application no longer offers Q8 language-model downloads.
- All six feature bundles total about 1,422 MB. Models are not bundled with releases and must be downloaded on first use.
- Model SHA-256 hashes and licenses are listed in `MODEL_BOM.json` and `THIRD_PARTY.md`.

![Model downloads](documents/GUI指南/settings/screenshots/07_models_download.png)

![Model status](documents/GUI指南/settings/screenshots/08_model_status.png)

![Six-channel live status](documents/GUI指南/settings/screenshots/10_six_channel_status.png)

### FFmpeg External Dependency

OmniRepere does not distribute FFmpeg / FFprobe with the release package. They are used to read video container metadata, extract video keyframes, read embedded subtitles, and extract video audio tracks for ASR transcription.

Installation steps:

1. Choose a trusted Windows build from the [FFmpeg download page](https://ffmpeg.org/download.html). Make sure the archive contains both `ffmpeg.exe` and `ffprobe.exe`.
2. Create a `tpa\` directory in the OmniRepere application directory, and put `ffmpeg.exe` and `ffprobe.exe` directly inside it. Only this level is recognized; a `bin\` subdirectory is not required, and subdirectories are not scanned recursively.
3. Return to "Settings → Advanced → External Dependencies (third-party tools)" and click "Detect again" (「重新检测」), or open "Open tpa directory" to verify the location. The background rechecks about every 10 seconds at most, and the running indexing service enables the video-analysis channels automatically; no application restart is needed.
4. If you do not want to use `tpa\`, add the directory containing the two executables to the system `PATH`, then restart the application.
5. Open a terminal and run `ffmpeg -version` and `ffprobe -version` to confirm the build works.

Notes:

- FFmpeg is not needed for filename, path, or full-text search alone.
- After adding or removing tools in `tpa\`, the running indexing service picks up the change on the next check. Only tools supplied through the system `PATH` require an application restart, because a running process does not re-inherit environment variables.
- Without FFmpeg / FFprobe, video metadata, keyframes, embedded subtitles, and video audio-track ASR are degraded or skipped; the rest of indexing and search continue to work.
- The model-download page manages models only and does not include FFmpeg; placing FFmpeg in `models\` will not be recognized.
- For advanced debugging, the `PS_FFMPEG` / `PS_FFPROBE` environment variables can point to a specific executable or its directory. Normal users do not need to set them.
- Follow the license of the FFmpeg build you download; prefer Windows builds marked LGPL.

### Bottom Status Bar

![Bottom status bar](documents/GUI指南/settings/screenshots/09_status_bar.png)

- Service connection light: green means the query backend is connected; red means the background indexing service is not connected.
- Light tasks show total files, indexed files, and skipped files. Heavy tasks show completed / total. The two progress indicators are independent.
- "Restart service" is for the case where the backend is still running but not connected. "Stop service / Start service" toggles according to the current connection state.

For more settings, see the [Settings Guide](documents/GUI指南/settings/README.md).

### Start with Windows

Enable "Start with Windows" under "Settings → Preferences". The application writes to the current user's `Run` key and starts silently with `--autostart` at login without opening the search overlay. Turning the switch off deletes the registry entry. After moving a portable installation to another directory, toggle the switch once again to update the path.
## Performance

Test environment: **Intel i7-11800H (8 cores / 16 threads), 63.6 GiB RAM, Windows 10 Pro**. The figures below come from local log measurements; different hardware, file types, and network conditions will produce different results.

**Key figures**

- Query latency: p50 **4.27 ms**, p95 **6.88 ms**, p99 **16.66 ms** (2,226 samples).
- Light index: 38,493 files / **4 h 49 min** / **2.21 files per second**.
- Heavy tasks: images **4.9 s each**, videos **18.8 s each**, mixed workload **17.6 per minute**.
- Index size: about **368 MB** for 38,000 files (excluding the 256 MB preview cache); full data for 45,000 objects / 1.34 million content chunks is about **1.77 GB** (core search index about **1.34 GB**, plus a 256 MB rebuildable preview cache).
- Resident memory: about **90 MB** background with no models; about **1.17 GiB** idle with models ready; about **3.0–3.3 GB** while heavy tasks run.

### Retrieval Latency and Quality

About 38,000 files indexed and 2,226 query samples.

| Metric | Measured |
|---|---|
| p50 latency | **4.27 ms** |
| p95 latency | **6.88 ms** |
| p99 latency | **16.66 ms** |
| Recall@5 / @20 / @50 | 0.997 / 0.998 / 0.998 |
| MRR@5 / @20 | 0.812 / 0.812 |
| nDCG@5 / @20 | 0.859 / 0.860 |

For a larger index (44,931 files), 20 samples per query type:

| Query type | p50 | p95 | p99 |
|---|---:|---:|---:|
| ASCII substring | 20.0 ms | 23.6 ms | 26.7 ms |
| Two-character Chinese | 23.6 ms | 28.5 ms | 29.8 ms |
| Multi-word AND | 25.9 ms | 29.6 ms | 29.8 ms |
| Four-character Chinese | 31.1 ms | 39.1 ms | 40.8 ms |
| Nested grouping | 32.9 ms | 36.4 ms | 36.7 ms |
| OR union | 71.8 ms | 89.5 ms | 96.1 ms |
| Single Chinese character | 132.2 ms | 166.6 ms | 175.3 ms |

Common two-character, multi-word, ASCII, and nested queries complete within tens of milliseconds. Single-character Chinese queries are the slowest, but remain below 0.2 seconds.

### Light Index Speed

| Metric | Measured |
|---|---|
| Files | 38,493 |
| Total time | **4 h 49 min 40 s** (17,380 s) |
| Average speed | **2.21 files/s (133 files/min)** |
| Scan phase | The first ~30 min only traversed directories with no output; after that, a steady 1,200–1,500 files per 10 min |
| Data read | 97.4 GB (network share, about 5.6 MB/s) |
| Index disk usage | 457.5 MB (including 256 MB preview cache) |
| Models | 0/6 (no models downloaded; heavy analysis disabled) |

This result is dominated by small files, text, and images. Large videos, large PDFs, and archive-heavy directories will be noticeably slower than this average. Already indexed files remain searchable during light indexing.

Integrity check after restart (directory traversal only, no content re-read):

| Metric | Measured |
|---|---|
| Expected files | 38,624 |
| Check completion time | **about 113 seconds** |
| Check CPU | 3.22% of one core (peak 3.9%) |
| Idle CPU after settling | **0.171% of one core** |

### Heavy Task Speed

| Task | Speed | Time per item |
|---|---|---|
| Deep image analysis | 12.1 images/min | **about 4.9 s/image** |
| Deep video analysis | 3.2 videos/min | **about 18.8 s/video** |
| Mixed heavy workload | 17.6 items/min | — |
| Single-image description | — | **about 3.2 s** |
| Unit cost | — | **about 10.1 CPU core-seconds/object** (including the preceding light index; upper-bound basis) |

CPU and memory during deep analysis (1-minute samples):

| Process | Average CPU | Memory |
|---|---|---|
| Image-analysis model | 2.60 cores | about 1.30 GB |
| Index service | 0.61 cores | 1.07–1.35 GB |
| Query service | about 0% | 0.40–0.61 GB |
| Search UI | about 0.1% | 0.09–0.18 GB |
| **Total** | **about 3.2 cores (20% of 16 threads)** | **about 3.0–3.3 GB** |

- During heavy tasks, disk writes are about 0.12 MB/s and reads about 3.29 MB/s; net disk growth is about 1 GB/day.
- The image-analysis model unloads after **60 seconds** idle and is not resident afterward.
- The heavy-task queue can accumulate, pause, and recover across restarts. When full, the oldest task is dropped and new files are unaffected.

### Disk Usage

For about 38,000 files with heavy tasks completed:

| Purpose | Size |
|---|---|
| Full-text index | 155.5 MB |
| Filename / path index | 110.3 MB |
| State, queue, and rules | 40.0 MB |
| Body storage | 31.1 MB |
| Text vectors | 15.4 MB |
| Image vectors | 15.5 MB |
| **Index proper total** | **about 368 MB** |
| Preview cache (rebuildable) | 256 MB (hard cap) |

Larger instance (5 scan locations, **44,931 objects / 1,337,019 content chunks**, heavy tasks completed, queue empty):

| Purpose | Size |
|---|---|
| Full-text index | 930.3 MB |
| Preview cache | 256.0 MB |
| Body storage | 139.9 MB |
| Filename / path index | 98.8 MB |
| Text vectors | 59.7 MB |
| Image vectors | 56.8 MB |
| Video covers | 54.2 MB |
| State, queue, and rules | 54.0 MB |
| Logs | 37.6 MB |
| Speech segments | 36.4 MB |
| Timeline | 33.0 MB |
| Image / video descriptions | 5.7 MB |
| Duplicate / similar data | 2.3 MB |
| Concept database | 2.3 MB |
| Business data | 0.2 MB |
| **Complete data total** | **1,767.2 MB / 112,046 files (about 1.77 GB)** |

By purpose: the core search index (full-text index, filename / path index, body storage, text vectors, image vectors, and state data) is about **1.34 GB**; analysis products such as covers, speech segments, timeline, descriptions, duplicate / similar data, concepts, and business data are about **134 MB**; the rebuildable preview cache is **256 MB** and logs are **37.6 MB**. The full-text index grows with total body text and is the main consumer for document-heavy corpora. The duplicate / similar data in this instance contains 2,143 groups, 4,929 members, and 815 similar items.

### Memory Usage

| State | Background private memory | Notes |
|---|---|---|
| Fresh install, no models, light index complete | about 91 MB background | Peak about 102.5 MB during light indexing |
| Models ready, idle | about **1.17 GiB** total (peak 1.33 GiB) | Image-analysis model is not resident |
| Heavy tasks running | about **3.0–3.3 GB** total | Image-analysis model loaded |
| Larger instance idle | about **1.07 GB** total | No image-analysis model resident |

- The table reports actual background private memory. Windows may trim working sets in the background, so Task Manager may show lower numbers.
- Models, vectors, and preview caches all have hard caps; queues and caches do not grow without bound.
## Configuration and Data

### config.toml

- Location: `config.toml` in the application directory; the `PS_CONFIG` environment variable can specify another path.
- Main sections: `[index]` (scanning, exclusions, lanes, idle policy), model and inference settings, and log level.
- Settings saved in the GUI are persisted in the engine state database. For the same setting, the GUI-saved value takes precedence over the initial value in `config.toml`.

### Data Directory

`data\` contains:

| Subdirectory / file | Contents |
|---|---|
| `object-index\` | Filename / path inverted index |
| `content-index\` | Full-text inverted index |
| `textstore\` | Body storage |
| `vectors.bin` / `image-vectors.bin` | Text / image vectors |
| `engine-state\` | State database, queues, exclusion rules, lane policy |
| `previews\` | Preview cache (LRU, 256 MiB) |
| `covers\` | Video covers |
| `captions\` / `segments\` / `timeline\` | VLM descriptions, ASR segments, timeline |
| `dup-plane\` | Duplicate / similar plane |
| `business\` | Notes / bookmarks and other business data |
| `logs\` | Runtime logs |
| `tmp\` | Temporary files |

### Upgrade, Backup, and Reset

- **Upgrade the application**: exit the application and replace `OmniRepere.exe`, `personal-*.exe`, `ps.exe`, and `runtime\`, while **keeping `data\` and `models\`**. If the index format has not changed, no re-index is performed; release notes state whether a rebuild is required.
- **Backup**: the entire `OmniRepere\` directory can be copied directly; at minimum keep `data\` and `models\`.
- **Reset the index**: exit the application, delete `data\` (this also loses scan locations, exclusion rules, and business data), then restart and add folders again. Deleting only `data\previews` clears just the preview cache.
- **Move a portable directory**: after moving the whole directory, toggle "Start with Windows" again to update the registry path. If mapped-drive letters change, check the exclusion-rule aliases.

### Environment Variables

| Variable | Purpose |
|---|---|
| `PS_CONFIG` | Specify the `config.toml` path |
| `PS_MODEL_DIR` | Override the model directory |

## Privacy and Security

- Indexing, vectors, and model inference all run locally; file contents, queries, and previews are not uploaded.
- Network access is used only for model downloads (ModelScope / HuggingFace / custom mirrors).
- Logs do not record complete document bodies or search history by default, but they may still contain file paths; redact them before publishing logs.
- Deletion uses the Recycle Bin rather than permanent deletion; read-only volumes are rejected.
- This version does not enable local search history; after hiding the overlay, the next invocation starts with an empty query.

## Build and Test

Prerequisites:

- Rust stable (edition 2024, requires 1.85+)
- Visual Studio 2022 + MSBuild (WinUI 3 / Windows App SDK)
- PowerShell 7 (`pwsh`)

Build everything and assemble staging:

```powershell
pwsh tools/gui-verify/Build-Staging.ps1 -Configuration Release -SelfContained
pwsh tools/gui-verify/Run-Staging.ps1 -Configuration Release
```

Create the UAT application package (without models):

```powershell
pwsh tools/gui-verify/Package.ps1 -Configuration Release -Version 1.1.0-beta-uat -OutRoot _tmp/artifacts/uat-YYYYMMDD -WithoutModels
```

Build only the Rust backend:

```powershell
cargo build -p ps-daemon -p ps-queryd -p ps-indexd -p ps-cli --release
```

Tests:

```powershell
cargo nextest run --workspace
pwsh tools/gui-verify/Unit.ps1
```

Development rules: all production code must follow `AGENTS.md`: line-by-line audit, 100% unit-test coverage, real integration and scenario tests, bounded resources, and temporary artifacts only under `_tmp/`.

## License

This project is released under GPL-3.0-or-later; see `LICENSE`. Third-party dependency and model licenses are listed in `THIRD_PARTY.md` and `MODEL_BOM.json`. Model weights are not bundled with releases; verify each model's license and redistribution terms before use.

## Third-Party License Notices

OmniRepere is distributed under GPL-3.0-or-later and uses a number of third-party components under MIT and other permissive licenses. The MIT License requires the copyright notice and permission notice to be retained in all copies or substantial portions of the software; those notices remain in effect alongside the project's GPL-3.0-or-later license.

The principal notices retained in the repository and release package are:

- `THIRD_PARTY.md`: the complete third-party dependency inventory, license grouping, and packaging notes.
- `third_party/llama.cpp/LICENSE`: the MIT notice for llama.cpp (Copyright (c) 2023-2026 The ggml authors); the release-package copy is `runtime/llama/LICENSE-llama.cpp`.
- `third_party/tantivy-0.26.1/LICENSE`: the MIT notice for Tantivy (Copyright (c) 2018 by the project authors, as listed in the AUTHORS file).
- `third_party/zune-jpeg-0.5.15/LICENSE-MIT`: the MIT notice for zune-jpeg; the same directory also retains the Apache-2.0 and Zlib texts.
- `third_party/opencc/LICENSE`: the Apache-2.0 notice for the OpenCC `TSCharacters.txt` character table.
- `third_party/msvc-runtime/LICENSE-MSVC-Redistributable.txt`: the MSVC C/C++ runtime notice. It is Microsoft Distributable Code, not MIT and not GPL.
- `MODEL_BOM.json`: model sources, versions, checksums, and licenses.

The MIT-licensed Rust crates listed in `THIRD_PARTY.md`, as well as the Microsoft C++/WinRT and WIL build dependencies, remain subject to their respective upstream licenses. `Microsoft.WindowsAppSDK` uses the Microsoft Software License Terms rather than MIT; its redistribution terms apply separately. When redistributing this project or a modified version, retain `LICENSE`, `THIRD_PARTY.md`, `MODEL_BOM.json`, and the license files listed above.

## Acknowledgements

Thanks to the maintainers of llama.cpp / ggml, Tantivy, zune-jpeg, OpenCC, Microsoft C++/WinRT, and WIL, and to the upstream authors of all Rust crates, OCR, CLIP, VLM, and ASR models and toolchains. OmniRepere's local search capabilities build on this open work.
