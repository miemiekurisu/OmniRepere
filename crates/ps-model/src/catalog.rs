//! One authoritative list of the model artifacts the daemon can install.
//!
//! The catalog is pure data: the GUI, IPC validation and the downloader all
//! resolve the same `id` / `dest_rel` pair from here. Nothing in this module
//! performs I/O, so it is safe to call from any plane.
//!
//! Every artifact carries the bytes the runtime expects. A downloaded file is
//! accepted only after its size and SHA-256 match; a pre-existing file is
//! reported as installed when it has the expected size (older local exports
//! that still load are not re-downloaded merely because their hash differs).

use std::fmt;

/// Lane shown in Settings. The lane only groups rows for display; it does not
/// gate downloads (a user may install OCR without enabling the photo lane).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelLane {
    Bge,
    Ocr,
    Det,
    Clip,
    Vlm,
    Asr,
}

impl ModelLane {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bge => "bge",
            Self::Ocr => "ocr",
            Self::Det => "det",
            Self::Clip => "clip",
            Self::Vlm => "vlm",
            Self::Asr => "asr",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Bge => "文本向量（多语言）",
            Self::Ocr => "OCR",
            Self::Det => "图像识别",
            Self::Clip => "图像语义",
            Self::Vlm => "VLM 描述",
            Self::Asr => "语音识别",
        }
    }
}

/// Where one artifact lives in a model repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoFile {
    pub repo: &'static str,
    pub path: &'static str,
    pub revision: &'static str,
}

impl RepoFile {
    const fn new(repo: &'static str, path: &'static str) -> Self {
        Self {
            repo,
            path,
            revision: "main",
        }
    }
}

/// A fixed URL that is not hosted in a model repository. Both sources use the
/// same direct URL, so mirror selection does not change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Repo(RepoFile),
    Direct(&'static str),
}

/// One downloadable artifact.
#[derive(Debug, Clone, Copy)]
pub struct ModelArtifact {
    /// Stable wire id (ASCII, lowercase, underscore).
    pub id: &'static str,
    /// User-facing name.
    pub display_name: &'static str,
    pub lane: ModelLane,
    /// Path relative to the artifact root. Never absolute, never `..`.
    pub dest_rel: &'static str,
    /// Expected byte size of the file at `dest_rel`.
    pub size: u64,
    /// Lowercase hex SHA-256 of the expected bytes.
    pub sha256: &'static str,
    /// SPDX-style license label for display and THIRD_PARTY review.
    pub license: &'static str,
    /// Repository on ModelScope (preferred default source).
    pub modelscope: Option<Origin>,
    /// Repository file on the HuggingFace mirror.
    pub huggingface: Option<Origin>,
    /// Alternate file names that satisfy the same lane (older local exports).
    /// The downloader never writes these; they only suppress a redundant
    /// download when an equivalent file is already present.
    pub alternate_rel: &'static [&'static str],
}

impl ModelArtifact {
    /// Whether this artifact can be fetched from the selected source.
    #[must_use]
    pub fn origin_for(&self, source: SourceKind) -> Option<Origin> {
        match source {
            SourceKind::ModelScope => self.modelscope,
            SourceKind::HuggingFace => self.huggingface,
        }
    }

    /// Whether some file that satisfies this artifact already exists.
    #[must_use]
    pub fn installed_file_name(&self) -> &'static str {
        self.dest_rel
    }
}

/// User-selectable source. `HuggingFace` means "the configured mirror", which
/// defaults to `https://hf-mirror.com` and may be overridden per install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    ModelScope,
    HuggingFace,
}

impl SourceKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ModelScope => "modelscope",
            Self::HuggingFace => "huggingface",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "modelscope" => Some(Self::ModelScope),
            "huggingface" | "hf" => Some(Self::HuggingFace),
            _ => None,
        }
    }
}

impl fmt::Display for SourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Default HuggingFace mirror template. `{repo}`, `{revision}` and `{path}`
/// are the only placeholders the downloader expands.
pub const DEFAULT_HF_TEMPLATE: &str = "https://hf-mirror.com/{repo}/resolve/{revision}/{path}";

/// ModelScope's file endpoint. It is not user-configurable because the
/// official endpoint is stable and Range-capable.
pub const MODELSCOPE_TEMPLATE: &str =
    "https://modelscope.cn/api/v1/models/{repo}/repo?Revision={revision}&FilePath={path}";

/// The complete install set. Keep this ordered by lane so Settings rows stay
/// stable across releases.
pub const ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        id: "bge_model",
        display_name: "multilingual-e5-small 文本向量（100 语言）",
        lane: ModelLane::Bge,
        dest_rel: "onnx_model_quantized.onnx",
        size: 118_308_185,
        sha256: "f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193",
        license: "MIT",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "Xenova/multilingual-e5-small",
            "onnx/model_quantized.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "Xenova/multilingual-e5-small",
            "onnx/model_quantized.onnx",
        ))),
        alternate_rel: &["onnx_model.onnx"],
    },
    ModelArtifact {
        id: "bge_tokenizer",
        display_name: "multilingual-e5-small 分词器",
        lane: ModelLane::Bge,
        dest_rel: "tokenizer.json",
        size: 17_082_730,
        sha256: "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
        license: "MIT",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "Xenova/multilingual-e5-small",
            "tokenizer.json",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "Xenova/multilingual-e5-small",
            "tokenizer.json",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "ocr_det",
        display_name: "PP-OCRv4 检测",
        lane: ModelLane::Ocr,
        dest_rel: "ppocr/ch_PP-OCRv4_det_infer.onnx",
        size: 4_745_517,
        sha256: "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "RapidAI/RapidOCR",
            "onnx/PP-OCRv4/det/ch_PP-OCRv4_det_mobile.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "SWHL/RapidOCR",
            "PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "ocr_rec",
        display_name: "PP-OCRv4 识别",
        lane: ModelLane::Ocr,
        dest_rel: "ppocr/ch_PP-OCRv4_rec_infer.onnx",
        size: 10_857_958,
        sha256: "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "RapidAI/RapidOCR",
            "onnx/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "SWHL/RapidOCR",
            "PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "ocr_cls",
        display_name: "PP-OCR 方向分类",
        lane: ModelLane::Ocr,
        dest_rel: "ppocr/ch_ppocr_mobile_v2.0_cls.onnx",
        size: 585_532,
        sha256: "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "RapidAI/RapidOCR",
            "onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "SWHL/RapidOCR",
            "PP-OCRv1/ch_ppocr_mobile_v2.0_cls_infer.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "ocr_dict",
        display_name: "PP-OCR 字典",
        lane: ModelLane::Ocr,
        dest_rel: "ppocr/ppocr_keys_v1.txt",
        size: 26_250,
        sha256: "a1c84d9bdb9ab29043c58896224d32941783eb821629618416dcb08f12886492",
        license: "Apache-2.0",
        modelscope: Some(Origin::Direct(
            "https://cdn.jsdelivr.net/gh/PaddlePaddle/PaddleOCR@main/ppocr/utils/ppocr_keys_v1.txt",
        )),
        huggingface: Some(Origin::Direct(
            "https://cdn.jsdelivr.net/gh/PaddlePaddle/PaddleOCR@main/ppocr/utils/ppocr_keys_v1.txt",
        )),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "picodet",
        display_name: "PicoDet-S 概念识别",
        lane: ModelLane::Det,
        dest_rel: "picodet/picodet_s_416.onnx",
        size: 4_810_592,
        sha256: "4b717e3f68f170fafd922c3c7978e52b6ad2ab3615d26b407e7d9aba44eb790f",
        license: "Apache-2.0",
        modelscope: Some(Origin::Direct(
            "https://paddledet.bj.bcebos.com/deploy/third_engine/picodet_s_416_lcnet_postprocessed.onnx",
        )),
        huggingface: Some(Origin::Direct(
            "https://paddledet.bj.bcebos.com/deploy/third_engine/picodet_s_416_lcnet_postprocessed.onnx",
        )),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "clip_vision",
        display_name: "CLIP 图像塔",
        lane: ModelLane::Clip,
        dest_rel: "clip/vision_tower.onnx",
        size: 351_685_709,
        sha256: "fd6e1402a588279d1723c7534d4bcba5bc0b14b47dfab0e46f8c47b8270d7d40",
        license: "MIT",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "Xenova/clip-vit-base-patch32",
            "onnx/vision_model.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "Xenova/clip-vit-base-patch32",
            "onnx/vision_model.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "clip_tokenizer",
        display_name: "CLIP 多语言分词器",
        lane: ModelLane::Clip,
        dest_rel: "clip/tokenizer.json",
        size: 1_961_847,
        sha256: "5b4e1a8171c81dfd666ae40265b9530c6e0b3d53923fe8ac493dcc84229adf81",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "tokenizer.json",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "tokenizer.json",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "clip_text",
        display_name: "CLIP 多语言文本塔",
        lane: ModelLane::Clip,
        dest_rel: "clip/text_tower.onnx",
        size: 135_336_307,
        sha256: "3bed77e83926519660b5c0833cb3321cfde952331edec4f7d501c7d384b8a8a7",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "onnx/model_qint8_avx512_vnni.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "onnx/model_qint8_avx512_vnni.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "clip_text_dense",
        display_name: "CLIP 文本投影层",
        lane: ModelLane::Clip,
        dest_rel: "clip/text_dense.safetensors",
        size: 1_572_984,
        sha256: "d12568dc7300970a4d3dbb49068ad16cd89b99840b74b026f8e48071e9414f74",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "2_Dense/model.safetensors",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "sentence-transformers/clip-ViT-B-32-multilingual-v1",
            "2_Dense/model.safetensors",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "vlm_q4",
        display_name: "Qwen3.5-0.8B Q4_K_M",
        lane: ModelLane::Vlm,
        dest_rel: "vlm/Qwen3.5-0.8B-Q4_K_M.gguf",
        size: 532_517_120,
        sha256: "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "Qwen3.5-0.8B-Q4_K_M.gguf",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "Qwen3.5-0.8B-Q4_K_M.gguf",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "vlm_q8",
        display_name: "Qwen3.5-0.8B Q8_0",
        lane: ModelLane::Vlm,
        dest_rel: "vlm/Qwen3.5-0.8B-Q8_0.gguf",
        size: 811_843_840,
        sha256: "0ad885ffd4bb022fc4f0d33a3308fa108ef8613159d3b3a67e23abca056b7a6c",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "Qwen3.5-0.8B-Q8_0.gguf",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "Qwen3.5-0.8B-Q8_0.gguf",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "vlm_mmproj",
        display_name: "VLM 视觉投影 (F16)",
        lane: ModelLane::Vlm,
        dest_rel: "vlm/mmproj-F16.gguf",
        size: 204_987_232,
        sha256: "56e4c6cfe73b0c82e3e82bc518d7591997e61d81f723fc41a586f4fa69ea2453",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "mmproj-F16.gguf",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "unsloth/Qwen3.5-0.8B-GGUF",
            "mmproj-F16.gguf",
        ))),
        alternate_rel: &["vlm/mmproj-Q8_0.gguf"],
    },
    ModelArtifact {
        id: "silero",
        display_name: "Silero VAD",
        lane: ModelLane::Asr,
        dest_rel: "silero/onnx_model.onnx",
        size: 2_243_022,
        sha256: "a4a068cd6cf1ea8355b84327595838ca748ec29a25bc91fc82e6c299ccdc5808",
        license: "MIT",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "onnx-community/silero-vad",
            "onnx/model.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "onnx-community/silero-vad",
            "onnx/model.onnx",
        ))),
        alternate_rel: &["silero/onnx_model_quantized.onnx"],
    },
    ModelArtifact {
        id: "dolphin_model",
        display_name: "Dolphin 多语言语音模型",
        lane: ModelLane::Asr,
        dest_rel: "dolphin/model.int8.onnx",
        size: 103_729_802,
        sha256: "a3aa46c97f3f60f135ff949793cb05fabe7a0b3c484dc2e3cc699d354ee11b76",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "csukuangfj/sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
            "model.int8.onnx",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "csukuangfj/sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
            "model.int8.onnx",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "dolphin_tokens",
        display_name: "Dolphin 词表",
        lane: ModelLane::Asr,
        dest_rel: "dolphin/tokens.txt",
        size: 504_662,
        sha256: "c3788261a51df1899ea4b210b552cd42139204de72c0ad60f6cebb199078872e",
        license: "Apache-2.0",
        modelscope: Some(Origin::Repo(RepoFile::new(
            "csukuangfj/sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
            "tokens.txt",
        ))),
        huggingface: Some(Origin::Repo(RepoFile::new(
            "csukuangfj/sherpa-onnx-dolphin-base-ctc-multi-lang-int8-2025-04-02",
            "tokens.txt",
        ))),
        alternate_rel: &[],
    },
    ModelArtifact {
        id: "llama_cpp",
        display_name: "llama.cpp 推理运行时",
        lane: ModelLane::Vlm,
        dest_rel: "runtime/llama/llama-server.exe",
        size: 0,
        sha256: "",
        license: "MIT",
        modelscope: None,
        huggingface: None,
        alternate_rel: &[],
    },
];

/// Bundled artifacts are shipped with the app, never downloaded.
pub const BUNDLED_IDS: &[&str] = &["llama_cpp"];

/// Look up one artifact by its stable id.
#[must_use]
pub fn artifact(id: &str) -> Option<&'static ModelArtifact> {
    ARTIFACTS.iter().find(|artifact| artifact.id == id)
}

/// Whether this id is downloadable (bundled ids are excluded).
#[must_use]
pub fn is_downloadable(id: &str) -> bool {
    artifact(id).is_some_and(|artifact| !BUNDLED_IDS.contains(&artifact.id))
}

/// Build the URL for one artifact from the selected source.
///
/// `hf_template` is only used for `SourceKind::HuggingFace`; it must contain
/// exactly one of each supported placeholder, and is validated by
/// [`validate_template`] before this function is called.
#[must_use]
pub fn artifact_url(
    artifact: &ModelArtifact,
    source: SourceKind,
    hf_template: &str,
) -> Option<String> {
    let origin = artifact.origin_for(source)?;
    match origin {
        Origin::Direct(url) => Some(url.to_owned()),
        Origin::Repo(file) => {
            // ModelScope's file endpoint only serves the master revision; the
            // HuggingFace mirror uses `main`. The revision is public data, not
            // a user setting, so it is chosen per source here.
            let (template, revision) = match source {
                SourceKind::ModelScope => (MODELSCOPE_TEMPLATE, "master"),
                SourceKind::HuggingFace => (hf_template, file.revision),
            };
            Some(expand_template(template, &file, revision))
        }
    }
}

fn expand_template(template: &str, file: &RepoFile, revision: &str) -> String {
    template
        .replace("{repo}", &encode_path_component(file.repo))
        .replace("{revision}", &encode_path_component(revision))
        .replace("{path}", &encode_path_component(file.path))
}

/// Percent-encode everything except RFC 3986 unreserved characters and `/`.
/// Query separators are encoded so a repository path cannot inject parameters.
fn encode_path_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/');
        if keep {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[(byte >> 4) as usize]));
            out.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Template validation shared by IPC and the downloader.
///
/// Accepts `http://` or `https://` only (the GUI always writes https; tests
/// use a loopback http server). Rejects unknown placeholders so a typo cannot
/// silently produce one URL for every artifact.
pub fn validate_template(template: &str) -> Result<(), &'static str> {
    if template.len() > 512 {
        return Err("镜像模板过长");
    }
    if !(template.starts_with("https://") || template.starts_with("http://")) {
        return Err("镜像模板必须以 http:// 或 https:// 开头");
    }
    for placeholder in ["{repo}", "{revision}", "{path}"] {
        let count = template.matches(placeholder).count();
        if count == 0 {
            return Err("镜像模板缺少占位符");
        }
        if count > 1 {
            return Err("镜像模板占位符重复");
        }
    }
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('}') else {
            return Err("镜像模板占位符未闭合");
        };
        let name = &rest[..end];
        if !matches!(name, "repo" | "revision" | "path") {
            return Err("镜像模板包含未知占位符");
        }
        rest = &rest[end + 1..];
    }
    Ok(())
}

/// A destination path is safe when it is relative and has no `..` component.
#[must_use]
pub fn safe_dest_rel(dest_rel: &str) -> bool {
    !dest_rel.is_empty()
        && !dest_rel.starts_with('/')
        && !dest_rel.starts_with('\\')
        && !dest_rel.contains('\0')
        && !dest_rel.split(['/', '\\']).any(|part| part == "..")
        && !dest_rel.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_ascii() {
        let mut seen = std::collections::HashSet::new();
        for artifact in ARTIFACTS {
            assert!(seen.insert(artifact.id), "duplicate id {}", artifact.id);
            assert!(artifact.id.is_ascii());
            assert!(
                artifact
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            );
        }
    }

    #[test]
    fn destinations_are_relative_and_safe() {
        for artifact in ARTIFACTS {
            assert!(safe_dest_rel(artifact.dest_rel), "{}", artifact.dest_rel);
            assert!(safe_dest_rel(artifact.dest_rel));
        }
    }

    #[test]
    fn bundled_artifact_is_not_downloadable() {
        assert!(!is_downloadable("llama_cpp"));
        assert!(is_downloadable("bge_model"));
        assert!(!is_downloadable("unknown"));
    }

    #[test]
    fn every_downloadable_artifact_has_both_sources() {
        for artifact in ARTIFACTS {
            if BUNDLED_IDS.contains(&artifact.id) {
                continue;
            }
            assert!(artifact.size > 0, "{}", artifact.id);
            assert_eq!(artifact.sha256.len(), 64, "{}", artifact.id);
            assert!(artifact.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(artifact.modelscope.is_some(), "{}", artifact.id);
            assert!(artifact.huggingface.is_some(), "{}", artifact.id);
            assert!(!artifact.display_name.is_empty());
            assert!(!artifact.license.is_empty());
        }
    }

    #[test]
    fn direct_origins_use_https() {
        for artifact in ARTIFACTS {
            for origin in [artifact.modelscope, artifact.huggingface]
                .into_iter()
                .flatten()
            {
                if let Origin::Direct(url) = origin {
                    assert!(url.starts_with("https://"), "{}", artifact.id);
                }
            }
        }
    }

    #[test]
    fn every_artifact_url_is_https_and_distinct() {
        let mut urls = std::collections::HashSet::new();
        for artifact in ARTIFACTS {
            if BUNDLED_IDS.contains(&artifact.id) {
                continue;
            }
            let url = artifact_url(artifact, SourceKind::ModelScope, DEFAULT_HF_TEMPLATE)
                .unwrap_or_else(|| panic!("missing modelscope url for {}", artifact.id));
            assert!(url.starts_with("https://"), "{url}");
            assert!(urls.insert(url), "duplicate url for {}", artifact.id);
            let hf = artifact_url(artifact, SourceKind::HuggingFace, DEFAULT_HF_TEMPLATE)
                .unwrap_or_else(|| panic!("missing hf url for {}", artifact.id));
            assert!(hf.starts_with("https://"), "{hf}");
        }
    }

    #[test]
    fn modelscope_url_expands_query_parameters() {
        let artifact = artifact("bge_model").expect("bge");
        let url = artifact_url(artifact, SourceKind::ModelScope, DEFAULT_HF_TEMPLATE).unwrap();
        assert!(url.contains("FilePath=onnx/model_quantized.onnx"));
        assert!(url.contains("Revision=master"), "{url}");
        assert!(
            url.starts_with("https://modelscope.cn/api/v1/models/Xenova/multilingual-e5-small/")
        );
    }

    #[test]
    fn hf_url_uses_template_and_encodes_path() {
        let artifact = artifact("bge_tokenizer").expect("bge tokenizer");
        let url = artifact_url(artifact, SourceKind::HuggingFace, DEFAULT_HF_TEMPLATE).unwrap();
        assert_eq!(
            url,
            "https://hf-mirror.com/Xenova/multilingual-e5-small/resolve/main/tokenizer.json"
        );
        let url = artifact_url(
            artifact,
            SourceKind::HuggingFace,
            "http://127.0.0.1:9/{repo}/{revision}/{path}",
        )
        .unwrap();
        assert!(url.starts_with("http://127.0.0.1:9/"));
    }

    #[test]
    fn encoding_keeps_slashes_and_escapes_query_separators() {
        assert_eq!(encode_path_component("a b/c?d&e"), "a%20b/c%3Fd%26e");
        assert_eq!(encode_path_component("中文"), "%E4%B8%AD%E6%96%87");
    }

    #[test]
    fn template_validation_accepts_defaults() {
        assert!(validate_template(DEFAULT_HF_TEMPLATE).is_ok());
        assert!(validate_template("https://x/{repo}/{revision}/{path}").is_ok());
        assert!(validate_template("http://127.0.0.1:8080/{repo}/{revision}/{path}").is_ok());
    }

    #[test]
    fn template_validation_rejects_bad_inputs() {
        assert!(validate_template("").is_err());
        assert!(validate_template("ftp://x/{repo}/{revision}/{path}").is_err());
        assert!(validate_template("https://x/{repo}/{revision}").is_err());
        assert!(validate_template("https://x/{repo}/{repo}/{revision}/{path}").is_err());
        assert!(validate_template("https://x/{repo}/{revision}/{path}/{other}").is_err());
        assert!(validate_template("https://x/{repo}/{revision}/{path").is_err());
        assert!(
            validate_template(&format!(
                "https://x/{}/{}/{}",
                "{repo}", "{revision}", "{path}"
            ))
            .is_ok()
        );
    }

    #[test]
    fn template_validation_rejects_oversize() {
        let mut template = "https://x/{repo}/{revision}/{path}".to_owned();
        while template.len() <= 512 {
            template.push('a');
        }
        assert!(validate_template(&template).is_err());
    }

    #[test]
    fn safe_dest_rejects_escapes() {
        assert!(safe_dest_rel("vlm/a.gguf"));
        assert!(!safe_dest_rel("../x"));
        assert!(!safe_dest_rel("a/../../b"));
        assert!(!safe_dest_rel("/abs"));
        assert!(!safe_dest_rel("C:x"));
        assert!(!safe_dest_rel(""));
        assert!(!safe_dest_rel("a\0b"));
    }

    #[test]
    fn lookup_and_source_parse() {
        assert!(artifact("ocr_det").is_some());
        assert!(artifact("nope").is_none());
        assert_eq!(
            SourceKind::parse("modelscope"),
            Some(SourceKind::ModelScope)
        );
        assert_eq!(SourceKind::parse("hf"), Some(SourceKind::HuggingFace));
        assert_eq!(
            SourceKind::parse("huggingface"),
            Some(SourceKind::HuggingFace)
        );
        assert_eq!(SourceKind::parse("x"), None);
        assert_eq!(ModelLane::Bge.as_str(), "bge");
        assert_eq!(ModelLane::Vlm.display_name(), "VLM 描述");
    }

    #[test]
    fn alternate_names_are_relative() {
        for artifact in ARTIFACTS {
            for alt in artifact.alternate_rel {
                assert!(safe_dest_rel(alt), "{}", alt);
            }
        }
    }
}
