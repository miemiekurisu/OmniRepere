#pragma once

// Requirement B (2026-11-08): the L2 caption prompt is operator-editable.
//
// The daemon owns the policy: crates/ps-engine/src/lib.rs stores it under
// `analysis.vlm_caption_prompt`, trims it, refuses an all-blank value and refuses anything
// above 2048 UTF-8 bytes.  This header mirrors those rules so the Advanced pane can refuse
// a draft before spending a round trip on it, and so LogicProbe can prove both sides still
// agree on the shipped default and on each side of the byte budget.
//
// Nothing here touches WinUI: the panel assigns the result to one TextBox, which keeps the
// rules executable by the probe without a window or a daemon.
#include <cstddef>
#include <cstdint>
#include <string>

namespace omni::insights
{
    // ps_model::MAX_PROMPT_BYTES.  A byte budget, not a character budget: 2048 CJK
    // characters are 6144 bytes and are refused.
    inline constexpr std::size_t MaxCaptionPromptBytes = 2048;

    // ps_engine::VLM_CAPTION_PROMPT_KEY.
    inline constexpr wchar_t CaptionPromptSetting[] = L"analysis.vlm_caption_prompt";

    // ps_model::DEFAULT_CAPTION_PROMPT, character for character.  LogicProbe re-encodes it
    // and compares it against the Rust constant, so an edit on either side that drifts the
    // other is a test failure rather than a silently different prompt.
    inline constexpr wchar_t DefaultCaptionPrompt[] =
        L"为搜索索引客观描述画面：先写可辨认的主体与动作，再补充最有区分度的2–4项细节，如环境、数量、颜色、外观、服饰、物品、背景或位置关系。用描述紧凑具体，不允许空泛概括；看不清的略过，不猜测、不转写文字、不加前缀。";

    enum class CaptionPromptDraft : std::uint8_t
    {
        // All blank: the panel sends DeleteSetting so the shipped default comes back, which
        // is the only way to undo an edit without retyping 311 bytes.
        RestoreDefault,
        Valid,
        // Over MaxCaptionPromptBytes.  Refused locally: clamping would store a prompt the
        // user never wrote, and the read-back check would then disagree with the panel.
        TooLong,
        // An unpaired surrogate: the frame encoder uses WC_ERR_INVALID_CHARS and would throw,
        // so such a draft must never reach PutSetting.
        InvalidUnicode,
    };

    // Unicode White_Space, which is exactly what Rust's str::trim removes.  Keeping the two
    // definitions identical matters: if the panel trimmed less than the daemon, the read-back
    // comparison in the worker would report a mismatch after a successful save.
    inline bool IsCaptionPromptBlank(wchar_t code)
    {
        if (code >= 0x09 && code <= 0x0D) {
            return true;
        }
        return code == 0x20 || code == 0x85 || code == 0xA0 || code == 0x1680
            || (code >= 0x2000 && code <= 0x200A) || code == 0x2028 || code == 0x2029
            || code == 0x202F || code == 0x205F || code == 0x3000;
    }

    // Neutral alias for the settings panes that trim a scalar row instead of a prompt.  It is
    // the same predicate, named for its use so a reader does not think a number box carries a
    // caption policy.
    inline bool IsSettingBlank(wchar_t code)
    {
        return IsCaptionPromptBlank(code);
    }

    // UTF-8 length without encoding.  Mirrors the frame encoder's accounting: a valid
    // surrogate pair is four bytes, an unpaired surrogate is counted as three (its Windows
    // encoding shape) and flagged.
    inline std::size_t CaptionPromptUtf8Bytes(std::wstring const& text, bool& unpaired)
    {
        std::size_t bytes = 0;
        unpaired = false;
        for (std::size_t index = 0; index < text.size(); ++index) {
            const wchar_t code = text[index];
            if (code < 0x80u) {
                bytes += 1u;
                continue;
            }
            if (code < 0x800u) {
                bytes += 2u;
                continue;
            }
            if (code >= 0xD800 && code <= 0xDBFF) {
                if (index + 1 < text.size() && text[index + 1] >= 0xDC00
                    && text[index + 1] <= 0xDFFF) {
                    bytes += 4u;
                    ++index;
                    continue;
                }
                unpaired = true;
                bytes += 3u;
                continue;
            }
            if (code >= 0xDC00 && code <= 0xDFFF) {
                unpaired = true;
                bytes += 3u;
                continue;
            }
            bytes += 3u;
        }
        return bytes;
    }

    // Trims both ends and classifies the draft.  A blank draft is not a value; it is the
    // request to restore the default, so it is reported as its own state instead of being
    // conflated with "invalid".
    inline CaptionPromptDraft NormalizeCaptionPrompt(std::wstring const& text,
        std::wstring& normalized)
    {
        normalized.clear();
        std::size_t start = 0;
        std::size_t end = text.size();
        while (start < end && IsCaptionPromptBlank(text[start])) {
            ++start;
        }
        while (end > start && IsCaptionPromptBlank(text[end - 1])) {
            --end;
        }
        if (start >= end) {
            return CaptionPromptDraft::RestoreDefault;
        }
        std::wstring const trimmed = text.substr(start, end - start);
        bool unpaired = false;
        const std::size_t bytes = CaptionPromptUtf8Bytes(trimmed, unpaired);
        if (unpaired) {
            return CaptionPromptDraft::InvalidUnicode;
        }
        if (bytes > MaxCaptionPromptBytes) {
            return CaptionPromptDraft::TooLong;
        }
        normalized = trimmed;
        return CaptionPromptDraft::Valid;
    }

    // "Restore default" is committed as DeleteSetting, and the daemon answers a delete of a
    // row that is not there with "not found" instead of success.  A blank read-back already
    // means the shipped default is in force, so the panel asks first and skips the delete;
    // without this guard, clearing an unedited prompt fails and leaves the box empty.
    inline bool CaptionPromptNeedsDelete(std::wstring const& stored)
    {
        return !stored.empty();
    }
}
