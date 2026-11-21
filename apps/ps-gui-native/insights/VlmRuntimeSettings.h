#pragma once

// llama-server sizing levers (2026-11-22).
//
// The Model tab edits five business settings the daemon applies to the live
// llama.cpp child: `analysis.vlm_threads`, `analysis.vlm_ctx_tokens`,
// `analysis.vlm_max_new_tokens`, `analysis.vlm_image_side` and
// `analysis.vlm_server_path`.  The daemon validates every row at the edge
// (crates/ps-engine/src/lib.rs: parse_vlm_u32 / parse_vlm_server_path) and
// refuses an out-of-range value instead of clamping it, so the panel must
// refuse the same drafts locally; otherwise a save would come back changed and
// look like a typo was silently rewritten.
//
// These rows are runtime sizing, not index structure: a save retires the old
// child and the next request spawns a new one.  No reindex is involved.
//
// Nothing here touches WinUI, so LogicProbe exercises every boundary without a
// window or a daemon.
#include "AnalysisPrompt.h"

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <optional>
#include <string>
#include <system_error>

namespace omni::insights
{
    // ps_engine::VLM_*_KEY, character for character.
    inline constexpr wchar_t VlmThreadsSetting[] = L"analysis.vlm_threads";
    inline constexpr wchar_t VlmCtxTokensSetting[] = L"analysis.vlm_ctx_tokens";
    inline constexpr wchar_t VlmMaxNewTokensSetting[] = L"analysis.vlm_max_new_tokens";
    inline constexpr wchar_t VlmImageSideSetting[] = L"analysis.vlm_image_side";
    inline constexpr wchar_t VlmServerPathSetting[] = L"analysis.vlm_server_path";

    // ps_model::vlm::MAX_SERVER_THREADS and LlamaServerConfig::default().
    inline constexpr std::uint32_t MinVlmThreads = 1;
    inline constexpr std::uint32_t MaxVlmThreads = 8;
    inline constexpr std::uint32_t DefaultVlmThreads = 4;

    // ps_model::vlm::MIN_CTX_TOKENS / MAX_CTX_TOKENS and the shipped default.
    inline constexpr std::uint32_t MinVlmCtxTokens = 1024;
    inline constexpr std::uint32_t MaxVlmCtxTokens = 32768;
    inline constexpr std::uint32_t DefaultVlmCtxTokens = 8192;

    // ps_model::vlm::MAX_NEW_TOKENS_CAP (1 is the smallest useful caption).
    inline constexpr std::uint32_t MinVlmMaxNewTokens = 1;
    inline constexpr std::uint32_t MaxVlmMaxNewTokens = 128;
    inline constexpr std::uint32_t DefaultVlmMaxNewTokens = 48;

    // ps_engine::MIN_CAPTION_INPUT_SIDE / MAX_CAPTION_INPUT_SIDE.  The
    // default is indexer::L2_JPEG_MAX_SIDE.
    inline constexpr std::uint32_t MinVlmImageSide = 128;
    inline constexpr std::uint32_t MaxVlmImageSide = 1024;
    inline constexpr std::uint32_t DefaultVlmImageSide = 384;

    // Extended-length Windows paths top out at 32,767 wide characters.  The
    // daemon has no separate cap (the existence check is the real gate), so
    // this bound only keeps a pasted document from being framed as a path.
    inline constexpr std::size_t MaxVlmServerPathChars = 32767;

    enum class VlmServerPathDraft : std::uint8_t
    {
        // Blank: automatic probe of model/vlm/llama-server.exe, exactly like an
        // absent row.  Committed as DeleteSetting so the stock search order wins.
        AutoProbe,
        Valid,
        TooLong,
        // The daemon refuses a path that is not an existing regular file, so the
        // panel preflights with the same rule and never stores a broken path.
        MissingFile,
    };

    // Unicode White_Space at both ends, matching Rust's str::trim.  The daemon
    // stores the trimmed value and the worker compares the read-back against the
    // draft, so the panel has to trim identically or a successful save would
    // read as a mismatch.
    inline std::wstring TrimSettingText(std::wstring const& text)
    {
        std::size_t start = 0;
        std::size_t end = text.size();
        while (start < end && IsSettingBlank(text[start])) {
            ++start;
        }
        while (end > start && IsSettingBlank(text[end - 1])) {
            --end;
        }
        return text.substr(start, end - start);
    }

    // Mirrors parse_vlm_u32: trim, an optional leading '+', ASCII digits only,
    // then the inclusive range.  Rust's u32::from_str accepts "+5" and rejects
    // "-1", "4.0", "1e3", "0x10" and "1_000"; this parser makes the same
    // decisions.  An out-of-range number is nullopt, never a clamped value:
    // storing 8 because the user typed 80 would be a lie about the panel.
    inline std::optional<std::uint32_t> ParseVlmInteger(std::wstring const& text,
        std::uint32_t minimum, std::uint32_t maximum)
    {
        std::wstring const trimmed = TrimSettingText(text);
        if (trimmed.empty()) {
            return std::nullopt;
        }
        std::size_t index = 0;
        if (trimmed[0] == L'+') {
            index = 1;
        }
        if (index >= trimmed.size()) {
            return std::nullopt;
        }
        std::uint64_t value = 0;
        for (; index < trimmed.size(); ++index) {
            wchar_t const code = trimmed[index];
            if (code < L'0' || code > L'9') {
                return std::nullopt;
            }
            value = value * 10u + static_cast<std::uint64_t>(code - L'0');
            if (value > maximum) {
                // Bounded while accumulating: a 32-digit paste cannot wrap u64.
                return std::nullopt;
            }
        }
        if (value < minimum) {
            return std::nullopt;
        }
        return static_cast<std::uint32_t>(value);
    }

    // Mirrors parse_vlm_server_path: trim, blank means auto-probe, anything
    // else must be an existing regular file.  The error_code overload does not
    // throw on a malformed or missing path, so a bad paste is a status sentence
    // rather than a crash.
    inline VlmServerPathDraft NormalizeVlmServerPath(std::wstring const& text,
        std::wstring& normalized)
    {
        normalized = TrimSettingText(text);
        if (normalized.empty()) {
            return VlmServerPathDraft::AutoProbe;
        }
        if (normalized.size() > MaxVlmServerPathChars) {
            return VlmServerPathDraft::TooLong;
        }
        std::error_code error;
        if (!std::filesystem::is_regular_file(std::filesystem::path{ normalized }, error)) {
            return VlmServerPathDraft::MissingFile;
        }
        return VlmServerPathDraft::Valid;
    }
}
