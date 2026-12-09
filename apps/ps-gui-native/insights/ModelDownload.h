#pragma once

// In-app model download plane (Settings > Models).
//
// The daemon owns the destination directory and the transport; this header
// owns only what the panel must agree with before a request leaves the GUI:
//
//   * the catalog of downloadable artifact ids (crates/ps-model/src/catalog.rs
//     ARTIFACTS minus the bundled llama.cpp runtime),
//   * the download source spelling ("modelscope" / "huggingface"),
//   * the mirror template grammar, mirrored 1:1 from
//     ps_model::catalog::validate_template so a template the GUI accepts is a
//     template the daemon accepts,
//   * row and summary text for the progress list.
//
// Nothing here touches WinUI or IPC, so LogicProbe exercises every boundary
// without a window or a daemon.

#include "insights/IndexStats.h"

#include <cstddef>
#include <cstdint>
#include <limits>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace omni::insights
{
    // Keys the panel persists its own choices under.  The daemon never reads
    // them: they are GUI preferences, like gui.theme.
    inline constexpr wchar_t ModelDownloadSourceSetting[] = L"gui.model_download_source";
    inline constexpr wchar_t ModelDownloadMirrorSetting[] = L"gui.model_download_mirror";

    // ps_model::catalog::DEFAULT_HF_TEMPLATE / MODELSCOPE_TEMPLATE.
    inline constexpr wchar_t DefaultHfMirrorTemplate[] =
        L"https://hf-mirror.com/{repo}/resolve/{revision}/{path}";
    inline constexpr wchar_t ModelScopeTemplate[] =
        L"https://modelscope.cn/api/v1/models/{repo}/repo?Revision={revision}&FilePath={path}";

    // ps_model::catalog::validate_template.
    inline constexpr std::size_t MaxMirrorTemplateChars = 512;

    enum class DownloadSource
    {
        ModelScope,
        HuggingFace,
    };

    // ModelScope's endpoint is stable, so its template is not user-editable;
    // only HuggingFace gets a configurable mirror.
    inline constexpr wchar_t const* DownloadSourceKey(DownloadSource source) noexcept
    {
        return source == DownloadSource::ModelScope ? L"modelscope" : L"huggingface";
    }

    inline constexpr wchar_t const* DownloadSourceLabel(DownloadSource source) noexcept
    {
        return source == DownloadSource::ModelScope ? L"ModelScope（推荐）" : L"HuggingFace 镜像";
    }

    inline constexpr std::size_t DownloadSourceCount = 2;

    inline constexpr std::optional<DownloadSource> DownloadSourceFromIndex(int index) noexcept
    {
        if (index == 0) {
            return DownloadSource::ModelScope;
        }
        if (index == 1) {
            return DownloadSource::HuggingFace;
        }
        return std::nullopt;
    }

    inline constexpr int DownloadSourceIndex(DownloadSource source) noexcept
    {
        return source == DownloadSource::ModelScope ? 0 : 1;
    }

    inline constexpr std::optional<DownloadSource> DownloadSourceFromKey(
        std::wstring_view key) noexcept
    {
        if (key == L"modelscope") {
            return DownloadSource::ModelScope;
        }
        if (key == L"huggingface" || key == L"hf") {
            return DownloadSource::HuggingFace;
        }
        return std::nullopt;
    }

    struct ModelDownloadArtifact
    {
        wchar_t const* id;
        wchar_t const* display;
        wchar_t const* lane;
        std::uint64_t expectedBytes;
    };

    // ps_model::catalog::ARTIFACTS, same order, same ids.  llama_cpp is absent
    // because it ships with the product (BUNDLED_IDS) and is deliberately not
    // downloadable.
    inline constexpr ModelDownloadArtifact ModelDownloadArtifacts[] = {
        { L"bge_model", L"multilingual-e5-small 文本向量（100 语言）", L"文本向量", 118'308'185 },
        { L"bge_tokenizer", L"multilingual-e5-small 分词器", L"文本向量", 17'082'730 },
        { L"ocr_det", L"PP-OCRv4 检测", L"OCR", 4'745'517 },
        { L"ocr_rec", L"PP-OCRv4 识别", L"OCR", 10'857'958 },
        { L"ocr_cls", L"PP-OCR 方向分类", L"OCR", 585'532 },
        { L"ocr_dict", L"PP-OCR 字典", L"OCR", 26'250 },
        { L"picodet", L"PicoDet-S 概念识别", L"目标检测", 4'810'592 },
        { L"clip_vision", L"CLIP 图像塔", L"CLIP 语义", 351'685'709 },
        { L"clip_tokenizer", L"CLIP 多语言分词器", L"CLIP 语义", 1'961'847 },
        { L"clip_text", L"CLIP 多语言文本塔", L"CLIP 语义", 135'336'307 },
        { L"clip_text_dense", L"CLIP 文本投影层", L"CLIP 语义", 1'572'984 },
        { L"vlm_q4", L"Qwen3.5-0.8B Q4_K_M", L"图片/视频描述", 532'517'120 },
        { L"vlm_mmproj", L"VLM 视觉投影 (F16)", L"图片/视频描述", 204'987'232 },
        { L"silero", L"Silero VAD", L"语音识别", 2'243'022 },
        { L"dolphin_model", L"Dolphin 多语言语音模型", L"语音识别", 103'729'802 },
        { L"dolphin_tokens", L"Dolphin 词表", L"语音识别", 504'662 },
    };

    inline constexpr std::size_t ModelDownloadArtifactCount =
        sizeof(ModelDownloadArtifacts) / sizeof(ModelDownloadArtifacts[0]);

    inline constexpr ModelDownloadArtifact const* FindDownloadArtifact(
        std::wstring_view id) noexcept
    {
        // Bounded: the catalog is a fixed array, so this loop cannot grow with
        // user input.
        for (std::size_t index = 0; index < ModelDownloadArtifactCount; ++index) {
            if (id == ModelDownloadArtifacts[index].id) {
                return &ModelDownloadArtifacts[index];
            }
        }
        return nullptr;
    }

    inline std::wstring DownloadArtifactName(std::wstring_view id)
    {
        if (ModelDownloadArtifact const* artifact = FindDownloadArtifact(id); artifact != nullptr) {
            return artifact->display;
        }
        // An id this build does not know is still shown verbatim: the daemon is
        // allowed to add a catalog entry before the GUI catches up, and a blank
        // row would look like a download that silently vanished.
        return std::wstring{ id };
    }

    // ASCII-space trim.  The template grammar is ASCII; non-ASCII whitespace is
    // left untouched rather than guessed at.
    inline std::wstring TrimAsciiSpace(std::wstring_view value)
    {
        std::size_t begin = 0;
        while (begin < value.size() && (value[begin] == L' ' || value[begin] == L'\t'
            || value[begin] == L'\r' || value[begin] == L'\n')) {
            ++begin;
        }
        std::size_t end = value.size();
        while (end > begin && (value[end - 1] == L' ' || value[end - 1] == L'\t'
            || value[end - 1] == L'\r' || value[end - 1] == L'\n')) {
            --end;
        }
        return std::wstring{ value.substr(begin, end - begin) };
    }

    enum class MirrorTemplateVerdict
    {
        Ok,
        TooLong,
        NotHttp,
        MissingPlaceholder,
        DuplicatePlaceholder,
        UnclosedPlaceholder,
        UnknownPlaceholder,
    };

    inline std::size_t CountOccurrences(std::wstring_view haystack, std::wstring_view needle) noexcept
    {
        if (needle.empty() || needle.size() > haystack.size()) {
            return 0;
        }
        std::size_t count = 0;
        std::size_t position = 0;
        while ((position = haystack.find(needle, position)) != std::wstring_view::npos) {
            ++count;
            position += needle.size();
        }
        return count;
    }

    // ps_model::catalog::validate_template measures str::len(), which is UTF-8 bytes.
    // A wide string is not that, so count bytes here: the panel must accept exactly the
    // templates the daemon accepts, including the 512 limit for non-ASCII text.
    inline std::size_t Utf8ByteLength(std::wstring_view text) noexcept
    {
        std::size_t bytes = 0;
        for (std::size_t index = 0; index < text.size(); ++index) {
            const std::uint32_t unit = static_cast<std::uint32_t>(text[index]);
            if (unit < 0x80u) {
                ++bytes;
            }
            else if (unit < 0x800u) {
                bytes += 2;
            }
            else if (unit >= 0xD800u && unit <= 0xDBFFu && index + 1 < text.size()
                && text[index + 1] >= 0xDC00 && text[index + 1] <= 0xDFFF) {
                // A UTF-16 surrogate pair encodes one four-byte code point.
                bytes += 4;
                ++index;
            }
            else {
                bytes += 3;
            }
        }
        return bytes;
    }

    // Mirrors ps_model::catalog::validate_template exactly (same checks, same
    // order) so the GUI cannot accept a template the daemon rejects.
    inline MirrorTemplateVerdict ValidateMirrorTemplate(std::wstring_view templateText) noexcept
    {
        if (Utf8ByteLength(templateText) > MaxMirrorTemplateChars) {
            return MirrorTemplateVerdict::TooLong;
        }
        const bool http = templateText.starts_with(L"https://")
            || templateText.starts_with(L"http://");
        if (!http) {
            return MirrorTemplateVerdict::NotHttp;
        }
        constexpr std::wstring_view placeholders[] = { L"{repo}", L"{revision}", L"{path}" };
        for (std::wstring_view placeholder : placeholders) {
            const std::size_t count = CountOccurrences(templateText, placeholder);
            if (count == 0) {
                return MirrorTemplateVerdict::MissingPlaceholder;
            }
            if (count > 1) {
                return MirrorTemplateVerdict::DuplicatePlaceholder;
            }
        }
        // Walk every brace pair.  The three required placeholders are already
        // known present exactly once, so anything left is either unknown or
        // unterminated.
        std::size_t position = 0;
        while (true) {
            const std::size_t start = templateText.find(L'{', position);
            if (start == std::wstring_view::npos) {
                break;
            }
            const std::size_t end = templateText.find(L'}', start + 1);
            if (end == std::wstring_view::npos) {
                return MirrorTemplateVerdict::UnclosedPlaceholder;
            }
            const std::wstring_view name = templateText.substr(start + 1, end - start - 1);
            if (name != L"repo" && name != L"revision" && name != L"path") {
                return MirrorTemplateVerdict::UnknownPlaceholder;
            }
            position = end + 1;
        }
        return MirrorTemplateVerdict::Ok;
    }

    inline wchar_t const* MirrorTemplateMessage(MirrorTemplateVerdict verdict) noexcept
    {
        switch (verdict) {
        case MirrorTemplateVerdict::Ok:
            return L"";
        case MirrorTemplateVerdict::TooLong:
            return L"镜像模板超过 512 个字符，没有保存。";
        case MirrorTemplateVerdict::NotHttp:
            return L"镜像模板必须以 http:// 或 https:// 开头。";
        case MirrorTemplateVerdict::MissingPlaceholder:
            return L"镜像模板必须包含 {repo}、{revision}、{path} 三个占位符。";
        case MirrorTemplateVerdict::DuplicatePlaceholder:
            return L"镜像模板的占位符不能重复。";
        case MirrorTemplateVerdict::UnclosedPlaceholder:
            return L"镜像模板的占位符未闭合。";
        case MirrorTemplateVerdict::UnknownPlaceholder:
            return L"镜像模板包含未知占位符。";
        }
        return L"镜像模板无效。";
    }

    // The panel asks for a site address, not a template: the placeholder grammar
    // is an implementation detail of the transport.  A user types
    // "https://hf-mirror.com", the panel appends the fixed suffix, and whatever
    // sits in the text box stays readable when it is read back later.
    inline constexpr std::wstring_view DefaultHfMirrorBaseUrl = L"https://hf-mirror.com";
    inline constexpr std::wstring_view HfTemplateSuffix = L"/{repo}/resolve/{revision}/{path}";

    // The daemon caps the assembled template, so the base URL has to leave room
    // for the suffix.  Derived, so the two limits cannot drift apart.
    inline constexpr std::size_t MaxMirrorBaseUrlChars =
        MaxMirrorTemplateChars - HfTemplateSuffix.size();

    enum class MirrorBaseUrlVerdict
    {
        Ok,
        TooLong,
        NotHttp,
        HasWhitespace,
        EmptyAuthority,
        HasQueryOrFragment,
        HasUserInfo,
        HasPlaceholder,
    };

    inline std::wstring MirrorBaseUrlMessage(MirrorBaseUrlVerdict verdict)
    {
        switch (verdict) {
        case MirrorBaseUrlVerdict::Ok:
            return std::wstring();
        case MirrorBaseUrlVerdict::TooLong:
            return L"镜像站点地址过长，展开后超过 " + std::to_wstring(MaxMirrorTemplateChars)
                + L" 个字符，没有提交。";
        case MirrorBaseUrlVerdict::NotHttp:
            return L"镜像站点地址必须以 http:// 或 https:// 开头。";
        case MirrorBaseUrlVerdict::HasWhitespace:
            return L"镜像站点地址不能包含空格或控制字符。";
        case MirrorBaseUrlVerdict::EmptyAuthority:
            return L"镜像站点地址缺少主机名，例如 https://hf-mirror.com。";
        case MirrorBaseUrlVerdict::HasQueryOrFragment:
            return L"镜像站点地址只填站点根地址，不要带查询参数或锚点。";
        case MirrorBaseUrlVerdict::HasUserInfo:
            return L"镜像站点地址不能包含用户名和密码。";
        case MirrorBaseUrlVerdict::HasPlaceholder:
            return L"镜像站点地址不需要占位符，只填站点根地址即可。";
        }
        return L"镜像站点地址无效。";
    }

    // Scheme + authority + optional path prefix, no placeholders.  Everything the
    // suffix would turn into a malformed URL is rejected here instead of being
    // discovered by the daemon after the request has left the GUI.
    inline MirrorBaseUrlVerdict ValidateMirrorBaseUrl(std::wstring_view baseUrl) noexcept
    {
        if (Utf8ByteLength(baseUrl) > MaxMirrorBaseUrlChars) {
            return MirrorBaseUrlVerdict::TooLong;
        }
        const bool https = baseUrl.starts_with(L"https://");
        if (!https && !baseUrl.starts_with(L"http://")) {
            return MirrorBaseUrlVerdict::NotHttp;
        }
        for (wchar_t unit : baseUrl) {
            if (unit <= L' ' || unit == L'\x7f') {
                return MirrorBaseUrlVerdict::HasWhitespace;
            }
        }
        // The authority starts after the "//" as well, so the whole prefix counts:
        // "https://" is 8 units and "http://" is 7.  Counting "http:" alone would
        // land on the first slash and report every plain-HTTP LAN mirror as
        // missing a host.
        const std::size_t schemeLength = https ? 8u : 7u;
        const std::size_t pathStart = baseUrl.find(L'/', schemeLength);
        const std::wstring_view authority = pathStart == std::wstring_view::npos
            ? baseUrl.substr(schemeLength)
            : baseUrl.substr(schemeLength, pathStart - schemeLength);
        if (authority.empty()) {
            return MirrorBaseUrlVerdict::EmptyAuthority;
        }
        if (baseUrl.find_first_of(L"?#") != std::wstring_view::npos) {
            return MirrorBaseUrlVerdict::HasQueryOrFragment;
        }
        if (authority.find(L'@') != std::wstring_view::npos) {
            return MirrorBaseUrlVerdict::HasUserInfo;
        }
        // ResolveMirrorInput routes anything containing braces to the template
        // grammar before it ever calls this function, so the panel cannot reach
        // this branch.  It stays because this is a public entry point: a caller
        // that skips ResolveMirrorInput must still not hand back a base URL
        // whose braces would survive into the assembled template.
        if (baseUrl.find_first_of(L"{}") != std::wstring_view::npos) {
            return MirrorBaseUrlVerdict::HasPlaceholder;
        }
        return MirrorBaseUrlVerdict::Ok;
    }

    inline std::wstring MirrorTemplateFromBaseUrl(std::wstring_view baseUrl)
    {
        std::wstring base{ baseUrl };
        while (!base.empty() && base.back() == L'/') {
            base.pop_back();
        }
        base.append(HfTemplateSuffix);
        return base;
    }

    enum class MirrorInputKind
    {
        Default,
        BaseUrl,
        Template,
    };

    struct MirrorResolution
    {
        MirrorInputKind kind{ MirrorInputKind::Default };
        std::wstring mirrorTemplate;
        std::wstring rejection;
    };

    // Decide what the user actually typed: nothing means the built-in mirror,
    // braces mean a template saved by an earlier build of the panel, and
    // anything else is a site address.  On success the template is always one
    // ps_model::catalog::validate_template accepts, so nothing validates it a
    // second time on the way to the daemon.
    inline MirrorResolution ResolveMirrorInput(std::wstring_view input)
    {
        const std::wstring trimmed = TrimAsciiSpace(input);

        MirrorResolution resolution;
        if (trimmed.empty()) {
            resolution.kind = MirrorInputKind::Default;
            resolution.mirrorTemplate = MirrorTemplateFromBaseUrl(DefaultHfMirrorBaseUrl);
            return resolution;
        }
        if (trimmed.find_first_of(L"{}") != std::wstring_view::npos) {
            resolution.kind = MirrorInputKind::Template;
            const MirrorTemplateVerdict verdict = ValidateMirrorTemplate(trimmed);
            if (verdict != MirrorTemplateVerdict::Ok) {
                resolution.rejection = MirrorTemplateMessage(verdict);
                return resolution;
            }
            resolution.mirrorTemplate = trimmed;
            return resolution;
        }
        resolution.kind = MirrorInputKind::BaseUrl;
        const MirrorBaseUrlVerdict verdict = ValidateMirrorBaseUrl(trimmed);
        if (verdict != MirrorBaseUrlVerdict::Ok) {
            resolution.rejection = MirrorBaseUrlMessage(verdict);
            return resolution;
        }
        resolution.mirrorTemplate = MirrorTemplateFromBaseUrl(trimmed);
        return resolution;
    }

    inline wchar_t const* MirrorBoxHint(DownloadSource source) noexcept
    {
        if (source == DownloadSource::ModelScope) {
            return L"ModelScope 官方接口地址已内置，无需填写。";
        }
        return L"留空即使用 https://hf-mirror.com，也可以填写你自己的镜像站点地址。";
    }

    // messages.rs ModelDownloadState, declaration order preserved because the
    // wire carries the postcard ordinal rather than a name.
    enum class DownloadState
    {
        Queued,
        Downloading,
        Verifying,
        Done,
        Failed,
        Cancelled,
        Missing,
    };

    inline constexpr std::optional<DownloadState> DownloadStateFromOrdinal(
        std::uint8_t ordinal) noexcept
    {
        switch (ordinal) {
        case 0:
            return DownloadState::Queued;
        case 1:
            return DownloadState::Downloading;
        case 2:
            return DownloadState::Verifying;
        case 3:
            return DownloadState::Done;
        case 4:
            return DownloadState::Failed;
        case 5:
            return DownloadState::Cancelled;
        case 6:
            return DownloadState::Missing;
        default:
            return std::nullopt;
        }
    }

    inline constexpr bool IsDownloadActive(DownloadState state) noexcept
    {
        return state == DownloadState::Queued || state == DownloadState::Downloading
            || state == DownloadState::Verifying;
    }

    inline constexpr wchar_t const* DownloadStateText(DownloadState state) noexcept
    {
        switch (state) {
        case DownloadState::Queued:
            return L"排队";
        case DownloadState::Downloading:
            return L"下载中";
        case DownloadState::Verifying:
            return L"校验中";
        case DownloadState::Done:
            return L"已就绪";
        case DownloadState::Failed:
            return L"失败";
        case DownloadState::Cancelled:
            return L"已取消";
        case DownloadState::Missing:
            return L"未下载";
        }
        return L"未知";
    }

    // One row as the panel needs it, independent of the IPC projection so
    // LogicProbe can build rows without a client.
    struct ModelDownloadRow
    {
        std::wstring id;
        DownloadState state{ DownloadState::Queued };
        std::uint64_t done{};
        std::uint64_t total{};
        std::uint64_t resumeBytes{};
        std::wstring message;
    };

    // Permille rather than percent keeps the arithmetic integer-only and
    // bounded; callers that want percent divide by 10.
    inline constexpr std::uint32_t ProgressPermille(std::uint64_t done,
        std::uint64_t total) noexcept
    {
        if (total == 0) {
            return 0;
        }
        if (done >= total) {
            return 1000;
        }
        // `(done % total) * 1000` only fits while total <= u64::MAX / 1000.  Rows
        // arrive over IPC, so an oversized total must not wrap the product; fold both
        // operands into the safe range.  Relative error is below 2^-32, far inside
        // what a progress display can show.
        if (total > (std::numeric_limits<std::uint64_t>::max)() / 1000u) {
            return ProgressPermille(done >> 32u, total >> 32u);
        }
        // done < total, and done < 2^64; the split keeps the product in range.
        const std::uint64_t whole = (done / total) * 1000;
        const std::uint64_t remainder = ((done % total) * 1000) / total;
        const std::uint64_t permille = whole + remainder;
        return static_cast<std::uint32_t>(permille > 1000 ? 1000 : permille);
    }

    inline std::wstring FormatBytes(std::uint64_t bytes)
    {
        constexpr std::uint64_t KiB = 1024;
        constexpr std::uint64_t MiB = KiB * 1024;
        constexpr std::uint64_t GiB = MiB * 1024;
        auto tenths = [](std::uint64_t value, std::uint64_t unit) -> std::wstring
        {
            const std::uint64_t whole = value / unit;
            const std::uint64_t tenth = ((value % unit) * 10) / unit;
            return std::to_wstring(whole) + L"." + std::to_wstring(tenth);
        };
        if (bytes >= GiB) {
            return tenths(bytes, GiB) + L" GB";
        }
        if (bytes >= MiB) {
            return tenths(bytes, MiB) + L" MB";
        }
        if (bytes >= KiB) {
            return tenths(bytes, KiB) + L" KB";
        }
        return std::to_wstring(bytes) + L" B";
    }

    // A row splits into a stable identity (name, lane, size) and a changing
    // status so the panel can put the number in a ProgressBar and the words in a
    // TextBlock without either one re-deriving the other.  Joining the two with
    // " · " reproduces the single-line text the panel showed before.
    inline std::uint64_t DownloadRowSize(ModelDownloadRow const& row) noexcept
    {
        if (row.total != 0) {
            return row.total;
        }
        if (ModelDownloadArtifact const* artifact = FindDownloadArtifact(row.id);
            artifact != nullptr) {
            return artifact->expectedBytes;
        }
        return 0;
    }

    // Permille driving the row's ProgressBar.  A finished row reads full even
    // when no size was ever declared, which is how a verified artifact looks
    // once the transport is done with it.
    inline std::uint32_t DownloadRowPermille(ModelDownloadRow const& row) noexcept
    {
        const std::uint64_t size = DownloadRowSize(row);
        if (size == 0) {
            return 0;
        }
        if (row.state == DownloadState::Done) {
            return 1000;
        }
        return ProgressPermille(row.done, size);
    }

    inline std::wstring DownloadRowTitle(ModelDownloadRow const& row)
    {
        std::wstring text = DownloadArtifactName(row.id);
        if (ModelDownloadArtifact const* artifact = FindDownloadArtifact(row.id);
            artifact != nullptr) {
            text += L" · ";
            text += artifact->lane;
        }
        const std::uint64_t size = DownloadRowSize(row);
        if (size != 0) {
            text += L" · ";
            text += FormatBytes(size);
        }
        return text;
    }

    inline std::wstring DownloadRowStatus(ModelDownloadRow const& row)
    {
        std::wstring text;
        if (row.state == DownloadState::Downloading || row.state == DownloadState::Verifying) {
            text += std::to_wstring(ProgressPermille(row.done, DownloadRowSize(row)) / 10);
            text += L"% · ";
        }
        text += DownloadStateText(row.state);
        if (row.resumeBytes != 0
            && (IsDownloadActive(row.state) || row.state == DownloadState::Missing)) {
            text += L" · 复用 ";
            text += FormatBytes(row.resumeBytes);
        }
        if (!row.message.empty()) {
            text += L" · ";
            text += row.message;
        }
        return text;
    }

    inline std::wstring FormatDownloadRow(ModelDownloadRow const& row)
    {
        return DownloadRowTitle(row) + L" · " + DownloadRowStatus(row);
    }

    // Only a terminal state gets a button.  A queued row advances on its own,
    // and nothing here proves that re-submitting a row the daemon still lists as
    // queued is idempotent, so the panel does not offer that.
    inline wchar_t const* DownloadRowActionLabel(DownloadState state) noexcept
    {
        if (state == DownloadState::Failed || state == DownloadState::Cancelled) {
            return L"重试";
        }
        if (state == DownloadState::Missing) {
            return L"下载";
        }
        return L"";
    }

    struct DownloadSummary
    {
        std::size_t total{};
        std::size_t ready{};
        std::size_t active{};
        std::size_t failed{};
    };

    inline DownloadSummary SummariseDownloads(std::vector<ModelDownloadRow> const& rows) noexcept
    {
        DownloadSummary summary;
        summary.total = rows.size();
        for (ModelDownloadRow const& row : rows) {
            if (row.state == DownloadState::Done) {
                ++summary.ready;
            }
            else if (IsDownloadActive(row.state)) {
                ++summary.active;
            }
            else if (row.state == DownloadState::Failed) {
                ++summary.failed;
            }
        }
        return summary;
    }

    inline std::wstring FormatDownloadSummary(std::vector<ModelDownloadRow> const& rows)
    {
        if (rows.empty()) {
            return L"尚未读取下载状态";
        }
        const DownloadSummary summary = SummariseDownloads(rows);
        std::wstring text = L"已就绪 " + std::to_wstring(summary.ready) + L"/"
            + std::to_wstring(summary.total);
        if (summary.active != 0) {
            text += L" · 进行中 " + std::to_wstring(summary.active);
        }
        if (summary.failed != 0) {
            text += L" · 失败 " + std::to_wstring(summary.failed);
        }
        return text;
    }

    struct DownloadByteProgress
    {
        std::uint64_t done{};
        std::uint64_t total{};
    };

    // Batch progress weighs bytes, not rows.  The catalog pairs a 4.6 MB
    // detector with a 774 MB language model, so a row counter would sit close to
    // complete for most of a download and then appear to stall on the big file.
    // SaturatingAdd comes from insights/IndexStats.h: a peer that lies about byte
    // counts must saturate rather than wrap into a smaller total (repo rule: never
    // rely on release-mode wrap).
    inline DownloadByteProgress TotalDownloadBytes(
        std::vector<ModelDownloadRow> const& rows) noexcept
    {
        DownloadByteProgress progress;
        for (ModelDownloadRow const& row : rows) {
            const std::uint64_t size = DownloadRowSize(row);
            if (size == 0) {
                continue;
            }
            progress.total = SaturatingAdd(progress.total, size);
            const std::uint64_t done = row.state == DownloadState::Done
                ? size
                : (row.done > size ? size : row.done);
            progress.done = SaturatingAdd(progress.done, done);
        }
        return progress;
    }

    inline std::uint32_t DownloadBatchPermille(
        std::vector<ModelDownloadRow> const& rows) noexcept
    {
        const DownloadByteProgress progress = TotalDownloadBytes(rows);
        return ProgressPermille(progress.done, progress.total);
    }

    inline constexpr wchar_t ModelDownloadAllLabel[] = L"下载/补齐全部模型";

    // The button carries the batch readout as well: it states what pressing it
    // would do now, and what is already finished.
    inline std::wstring FormatDownloadButtonLabel(std::vector<ModelDownloadRow> const& rows)
    {
        if (rows.empty()) {
            return ModelDownloadAllLabel;
        }
        const DownloadSummary summary = SummariseDownloads(rows);
        if (summary.ready == summary.total) {
            return L"全部模型已就绪";
        }
        if (summary.active != 0) {
            return L"下载中 " + std::to_wstring(DownloadBatchPermille(rows) / 10) + L"%";
        }
        return ModelDownloadAllLabel;
    }

    // ---- feature packs -------------------------------------------------
    //
    // One analysis feature is rarely one file.  OCR needs detection +
    // recognition + direction + dictionary; CLIP needs both towers, the
    // tokenizer and the projection layer; VLM needs the language weights and
    // the vision projection; ASR needs VAD + model + vocabulary.  Downloading
    // a member on its own leaves the runtime unable to open the lane, so the
    // panel offers a pack button that submits the whole set.  A single
    // artifact row keeps its own download action for a deliberate manual
    // install.
    struct ModelPackEntry
    {
        wchar_t const* id;
    };

    struct ModelPack
    {
        // Stable key used by LogicProbe and dialog routing.
        wchar_t const* id;
        // Matches omni::ipc::ModelLane.name so prompts can read lane enabledness.
        wchar_t const* lane;
        // Panel heading.
        wchar_t const* display;
        // Settings-lane wording used inside dependency prompts.
        wchar_t const* feature;
        ModelPackEntry const* members;
        std::size_t memberCount;
    };

    inline constexpr ModelPackEntry PackBgeMembers[] = {
        { L"bge_model" },
        { L"bge_tokenizer" },
    };
    inline constexpr ModelPackEntry PackOcrMembers[] = {
        { L"ocr_det" },
        { L"ocr_rec" },
        { L"ocr_cls" },
        { L"ocr_dict" },
    };
    inline constexpr ModelPackEntry PackDetMembers[] = {
        { L"picodet" },
    };
    inline constexpr ModelPackEntry PackClipMembers[] = {
        { L"clip_vision" },
        { L"clip_tokenizer" },
        { L"clip_text" },
        { L"clip_text_dense" },
    };
    inline constexpr ModelPackEntry PackVlmMembers[] = {
        { L"vlm_q4" },
        { L"vlm_mmproj" },
    };
    inline constexpr ModelPackEntry PackAsrMembers[] = {
        { L"silero" },
        { L"dolphin_model" },
        { L"dolphin_tokens" },
    };

    // Ordered like the artifact catalog so the panel does not reshuffle
    // between releases.
    inline constexpr ModelPack ModelDownloadPacks[] = {
        { L"pack_bge", L"bge", L"文本向量（多语言）", L"文本语义检索",
            PackBgeMembers, 2 },
        { L"pack_ocr", L"ocr", L"OCR 文字识别", L"OCR 文字识别",
            PackOcrMembers, 4 },
        { L"pack_det", L"det", L"图像概念识别", L"概念库写入",
            PackDetMembers, 1 },
        { L"pack_clip", L"clip", L"CLIP 图像语义", L"CLIP 视觉语义分析",
            PackClipMembers, 4 },
        { L"pack_vlm", L"vlm", L"图片/视频描述（VLM）", L"媒体 LLM/VLM 深度语义",
            PackVlmMembers, 2 },
        { L"pack_asr", L"asr", L"语音识别（ASR）", L"视频语音识别",
            PackAsrMembers, 3 },
    };

    inline constexpr std::size_t ModelPackCount =
        sizeof(ModelDownloadPacks) / sizeof(ModelDownloadPacks[0]);

    inline constexpr ModelPack const* FindPack(std::wstring_view id) noexcept
    {
        for (std::size_t index = 0; index < ModelPackCount; ++index) {
            if (id == ModelDownloadPacks[index].id) {
                return &ModelDownloadPacks[index];
            }
        }
        return nullptr;
    }

    inline constexpr ModelPack const* PackForArtifact(std::wstring_view artifactId) noexcept
    {
        for (std::size_t packIndex = 0; packIndex < ModelPackCount; ++packIndex) {
            const ModelPack& pack = ModelDownloadPacks[packIndex];
            for (std::size_t member = 0; member < pack.memberCount; ++member) {
                if (artifactId == pack.members[member].id) {
                    return &pack;
                }
            }
        }
        return nullptr;
    }

    inline std::vector<std::wstring> PackMemberIds(ModelPack const& pack)
    {
        std::vector<std::wstring> ids;
        ids.reserve(pack.memberCount);
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            ids.emplace_back(pack.members[member].id);
        }
        return ids;
    }

    inline bool PackContains(ModelPack const& pack, std::wstring_view artifactId) noexcept
    {
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            if (artifactId == pack.members[member].id) {
                return true;
            }
        }
        return false;
    }

    inline std::uint64_t PackExpectedBytes(ModelPack const& pack) noexcept
    {
        std::uint64_t bytes = 0;
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            if (ModelDownloadArtifact const* artifact =
                    FindDownloadArtifact(pack.members[member].id);
                artifact != nullptr)
            {
                bytes = SaturatingAdd(bytes, artifact->expectedBytes);
            }
        }
        return bytes;
    }

    inline ModelDownloadRow const* FindDownloadRow(
        std::vector<ModelDownloadRow> const& rows, std::wstring_view id) noexcept
    {
        for (ModelDownloadRow const& row : rows) {
            if (row.id == id) {
                return &row;
            }
        }
        return nullptr;
    }

    struct PackStatus
    {
        std::size_t ready{};
        std::size_t total{};
        std::uint64_t missingBytes{};
        bool active{};
        bool complete{};
    };

    inline PackStatus SummarisePack(ModelPack const& pack,
        std::vector<ModelDownloadRow> const& rows) noexcept
    {
        PackStatus status;
        status.total = pack.memberCount;
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            ModelDownloadRow const* row = FindDownloadRow(rows, pack.members[member].id);
            if (row != nullptr && row->state == DownloadState::Done) {
                ++status.ready;
                continue;
            }
            if (row != nullptr && IsDownloadActive(row->state)) {
                status.active = true;
            }
            if (ModelDownloadArtifact const* artifact =
                    FindDownloadArtifact(pack.members[member].id);
                artifact != nullptr)
            {
                status.missingBytes = SaturatingAdd(status.missingBytes,
                    artifact->expectedBytes);
            }
        }
        status.complete = status.total != 0 && status.ready == status.total;
        return status;
    }

    // Members a fresh download must still fetch.  A member already in an
    // active state is excluded: it is coming, and naming it again would queue
    // the same file twice.
    inline std::vector<std::wstring> PackMissingIds(ModelPack const& pack,
        std::vector<ModelDownloadRow> const& rows)
    {
        std::vector<std::wstring> missing;
        missing.reserve(pack.memberCount);
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            ModelDownloadRow const* row = FindDownloadRow(rows, pack.members[member].id);
            if (row != nullptr
                && (row->state == DownloadState::Done || IsDownloadActive(row->state))) {
                continue;
            }
            missing.emplace_back(pack.members[member].id);
        }
        return missing;
    }

    inline std::uint32_t PackProgressPermille(ModelPack const& pack,
        std::vector<ModelDownloadRow> const& rows) noexcept
    {
        std::uint64_t done = 0;
        std::uint64_t total = 0;
        for (std::size_t member = 0; member < pack.memberCount; ++member) {
            ModelDownloadArtifact const* artifact =
                FindDownloadArtifact(pack.members[member].id);
            if (artifact == nullptr || artifact->expectedBytes == 0) {
                continue;
            }
            total = SaturatingAdd(total, artifact->expectedBytes);
            ModelDownloadRow const* row = FindDownloadRow(rows, pack.members[member].id);
            if (row == nullptr) {
                continue;
            }
            const std::uint64_t part = row->state == DownloadState::Done
                ? artifact->expectedBytes
                : (row->done > artifact->expectedBytes ? artifact->expectedBytes : row->done);
            done = SaturatingAdd(done, part);
        }
        return ProgressPermille(done, total);
    }

    inline std::wstring FormatPackTitle(ModelPack const& pack,
        std::vector<ModelDownloadRow> const& rows)
    {
        const PackStatus status = SummarisePack(pack, rows);
        std::wstring text{ pack.display };
        text += L" · 已就绪 " + std::to_wstring(status.ready) + L"/"
            + std::to_wstring(status.total);
        if (status.active && !status.complete) {
            text += L" · 下载中 " + std::to_wstring(PackProgressPermille(pack, rows) / 10)
                + L"%";
        }
        return text;
    }

    // Pack button.  The label states what pressing it will do now: fetch the
    // whole set with its file count and size, report in-flight progress, or
    // confirm the set is complete.
    inline std::wstring FormatPackButtonLabel(ModelPack const& pack,
        std::vector<ModelDownloadRow> const& rows)
    {
        const PackStatus status = SummarisePack(pack, rows);
        if (status.complete) {
            return L"功能包已就绪";
        }
        if (status.active) {
            return L"下载中 " + std::to_wstring(PackProgressPermille(pack, rows) / 10) + L"%";
        }
        const std::size_t missing = PackMissingIds(pack, rows).size();
        return L"下载功能包（" + std::to_wstring(missing) + L" 个文件 · "
            + FormatBytes(status.missingBytes) + L"）";
    }

    // ---- batch completion ----------------------------------------------
    struct DownloadBatchSnapshot
    {
        bool active{};
        bool anyDone{};
        bool anyFailed{};
    };

    inline DownloadBatchSnapshot SnapshotDownloadBatch(
        std::vector<ModelDownloadRow> const& rows) noexcept
    {
        DownloadBatchSnapshot snapshot;
        for (ModelDownloadRow const& row : rows) {
            if (IsDownloadActive(row.state)) {
                snapshot.active = true;
            }
            else if (row.state == DownloadState::Done) {
                snapshot.anyDone = true;
            }
            else if (row.state == DownloadState::Failed) {
                snapshot.anyFailed = true;
            }
        }
        return snapshot;
    }

    // A batch that was observed running and has now settled with at least one
    // installed artifact needs exactly one daemon restart: the downloader only
    // writes files, while model lanes are opened when the process starts.
    inline bool ShouldRestartAfterDownloadBatch(bool previouslyActive,
        DownloadBatchSnapshot const& snapshot) noexcept
    {
        return previouslyActive && !snapshot.active && snapshot.anyDone;
    }
}
