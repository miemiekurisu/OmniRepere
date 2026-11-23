#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

namespace omni::insights
{
    // Result-row match highlighting.
    //
    // The daemon answers with ranked hits and no per-hit "why", so this module reproduces the
    // part of the engine's matching rules that decides what an ordinary reader can see on a row:
    // a term the file name or folder spells out exactly is painted red, and an ASCII word that is
    // one or two edits away from a query word is painted blue.  This is a presentation
    // approximation, not a re-run of the search: the engine only falls back to fuzzy matching
    // when the exact answer came back empty, and the wire carries no exact/fuzzy flag, so a blue
    // run here means "close enough to be the reason this row surfaced", not "the engine fuzzed".
    //
    // Every input is bounded and there is no regex: the query, the displayed text, the needle
    // list, the occurrences of one needle and the spans a row may carry all have hard caps, so a
    // pathological name costs a fixed amount of work on the UI thread.  Spans are UTF-16 code
    // unit ranges, never cut through a surrogate pair, and ASCII case folding is done by hand so
    // the result cannot drift with the process locale.
    inline constexpr std::size_t MaxHighlightQueryUnits = 4096;
    inline constexpr std::size_t MaxHighlightTextUnits = 8192;
    inline constexpr std::size_t MaxHighlightTerms = 32;
    inline constexpr std::size_t MaxHighlightExactNeedles = 64;
    inline constexpr std::size_t MaxHighlightSimilarTokens = 8;
    inline constexpr std::size_t MaxHighlightWordComparisons = 96;
    inline constexpr std::size_t MaxHighlightSpans = 64;
    inline constexpr std::size_t MaxHighlightOccurrencesPerNeedle = 16;
    inline constexpr std::size_t MaxFuzzyWordUnits = 64;
    // An exact needle is searched literally, so its cost is text_units * needle_units.  A pasted
    // sentence would otherwise make one row pay a quadratic scan; the cap keeps that product
    // bounded while still covering any file-name-sized phrase.
    inline constexpr std::size_t MaxHighlightNeedleUnits = 64;
    inline constexpr std::size_t MinHighlightNgram = 2;
    // The substring floor is per script: ASCII needs two units because a single letter paints
    // almost every word, while the engine tokenizes a CJK run as one code point per token, so a
    // single hanzi/kana/hangul syllable is the smallest query it answers. Mirrors ps-search's
    // `MIN_CJK_UNITS`; this is a script rule, not a list of special characters.
    inline constexpr std::size_t MinCjkHighlightUnits = 1;
    inline constexpr std::size_t MaxHighlightNgram = 8;
    // Two-letter ASCII query tokens never paint blue: one edit turns almost any of them into
    // almost any other ("ok"/"on", "ai"/"an"), so a two-letter query would tint half the path
    // blue and the reader would still not see why the row surfaced.  Exact spelling is matched
    // by the needle pass above, which keeps the n-gram floor and still paints red.
    inline constexpr std::size_t MinSimilarTokenUnits = 3;

    // The document inspector's BodyPrefix answer is the first N units of the file, not a passage
    // the daemon proved to contain the hit.  A query word that sits past that opening therefore
    // arrives with no mark on screen, and the reader cannot see why the row surfaced.  This window
    // keeps a bounded excerpt around the first visible hit instead.  Both numbers are small enough
    // that one crop costs a fixed scan and the painted passage keeps a stable size.
    inline constexpr std::size_t MaxPreviewCropUnits = 1200;
    inline constexpr std::size_t PreviewCropLeadUnits = 240;

    enum class MatchHighlightKind : std::uint8_t
    {
        Exact,
        Similar,
    };

    struct MatchHighlightSpan
    {
        std::int32_t start;
        std::int32_t length;
        MatchHighlightKind kind;
    };

    struct MatchCropResult
    {
        std::wstring text;
        // True when the excerpt carries an Exact or Similar span, i.e. the painter will mark it.
        bool matched{ false };
        // True when the excerpt is a sub-range of the input rather than the whole input.
        bool cropped{ false };
    };

    inline bool IsHighSurrogate(wchar_t unit) noexcept
    {
        return unit >= 0xD800 && unit <= 0xDBFF;
    }

    inline bool IsLowSurrogate(wchar_t unit) noexcept
    {
        return unit >= 0xDC00 && unit <= 0xDFFF;
    }

    struct MatchHighlightNeedle
    {
        std::wstring text;
        // Set for a word longer than the engine's n-gram ceiling: the engine then only matches it
        // when the query term equals the whole token, so a substring inside a longer word is not
        // evidence of a match and must not be painted red.
        bool wholeWord;
    };

    struct MatchHighlightPlan
    {
        std::vector<MatchHighlightNeedle> exact;
        std::vector<std::wstring> similar;
        // `|`, `-`, `!`, quotes and `<>` turn off the engine's fuzzy fallback, so a plan built
        // from such a query never paints blue.
        bool explicitSyntax = false;

        bool Empty() const noexcept
        {
            return exact.empty() && similar.empty();
        }
    };

    inline bool IsAsciiAlnum(wchar_t c) noexcept
    {
        return (c >= L'0' && c <= L'9') || (c >= L'a' && c <= L'z') || (c >= L'A' && c <= L'Z');
    }

    inline wchar_t FoldAscii(wchar_t c) noexcept
    {
        return (c >= L'A' && c <= L'Z') ? static_cast<wchar_t>(c + (L'a' - L'A')) : c;
    }

    inline bool IsQuerySpace(wchar_t c) noexcept
    {
        return c == L' ' || c == L'\t' || c == L'\r' || c == L'\n' || c == L'\v' || c == L'\f'
            || c == 0x3000;
    }

    // A non-ASCII code unit that belongs to a word rather than to punctuation.  The excluded
    // ranges are the general-punctuation block and the CJK/fullwidth punctuation sets, which are
    // what a file name uses to separate words.
    inline bool IsNonAsciiWordUnit(wchar_t c) noexcept
    {
        const unsigned int unit = static_cast<unsigned int>(c);
        if (unit < 0x80) {
            return false;
        }
        if (unit >= 0x2000 && unit <= 0x206F) {
            return false;
        }
        if (unit >= 0x3000 && unit <= 0x303F) {
            return false;
        }
        if (unit >= 0xFF00 && unit <= 0xFF0F) {
            return false;
        }
        if (unit >= 0xFF1A && unit <= 0xFF20) {
            return false;
        }
        if (unit >= 0xFF3B && unit <= 0xFF40) {
            return false;
        }
        if (unit >= 0xFF5B && unit <= 0xFF65) {
            return false;
        }
        return true;
    }

    inline std::size_t CodePointLength(std::wstring_view text) noexcept
    {
        std::size_t points = 0;
        for (wchar_t const unit : text) {
            if (unit >= 0xDC00 && unit <= 0xDFFF) {
                continue;
            }
            ++points;
        }
        return points;
    }

    inline std::size_t MinimumNeedleUnits(bool ascii) noexcept
    {
        return ascii ? MinHighlightNgram : MinCjkHighlightUnits;
    }

    // Floor check for a whole term that may mix runs (quoted input). The first unit decides the
    // script, exactly as AddTermToPlan classifies its runs.
    inline bool MeetsNeedleFloor(std::wstring_view text) noexcept
    {
        if (text.empty()) {
            return false;
        }
        return CodePointLength(text) >= MinimumNeedleUnits(IsAsciiAlnum(text.front()));
    }

    inline bool FoldEquals(std::wstring_view left, std::wstring_view right) noexcept
    {
        if (left.size() != right.size()) {
            return false;
        }
        for (std::size_t index = 0; index < left.size(); ++index) {
            if (FoldAscii(left[index]) != FoldAscii(right[index])) {
                return false;
            }
        }
        return true;
    }

    inline std::size_t FoldFind(std::wstring_view haystack, std::wstring_view needle,
        std::size_t from) noexcept
    {
        if (needle.empty() || from > haystack.size() || needle.size() > haystack.size() - from) {
            return std::wstring_view::npos;
        }
        const std::size_t last = haystack.size() - needle.size();
        for (std::size_t start = from; start <= last; ++start) {
            std::size_t offset = 0;
            while (offset < needle.size()
                && FoldAscii(haystack[start + offset]) == FoldAscii(needle[offset])) {
                ++offset;
            }
            if (offset == needle.size()) {
                return start;
            }
        }
        return std::wstring_view::npos;
    }

    // KI-2026-11-13-04: the OCR lane joins every recognised glyph with a separator, so the body
    // of a scanned page reads as one CJK unit, one space, one CJK unit.  A two-character query
    // is then not a literal substring, the excerpt arrives with no mark, and a row that did
    // match looks unrelated to the query.  A gap is allowed only between two non-ASCII word
    // units, which is exactly the shape OCR produces; an ASCII pair may never bridge one, so
    // "foo bar" still cannot satisfy "foobar".
    inline constexpr std::size_t MaxOcrGapUnits = 2;

    inline bool HasNonAsciiWordUnit(std::wstring_view text) noexcept
    {
        for (wchar_t const unit : text) {
            if (IsNonAsciiWordUnit(unit)) {
                return true;
            }
        }
        return false;
    }

    // Matches `needle` at `start`, permitting up to `MaxOcrGapUnits` query-space units between
    // two CJK needles only.  `end` receives the haystack position just past the match, so the
    // caller can paint the whole run (separators included) without cutting it in two.
    inline bool MatchAcrossOcrGaps(std::wstring_view haystack, std::size_t start,
        std::wstring_view needle, std::size_t& end) noexcept
    {
        std::size_t cursor = start;
        std::size_t offset = 0;
        while (offset < needle.size()) {
            if (cursor < haystack.size()
                && FoldAscii(haystack[cursor]) == FoldAscii(needle[offset])) {
                ++cursor;
                ++offset;
                continue;
            }
            if (offset == 0 || !IsNonAsciiWordUnit(needle[offset - 1])
                || !IsNonAsciiWordUnit(needle[offset])) {
                return false;
            }
            std::size_t gap = 0;
            while (gap < MaxOcrGapUnits && cursor < haystack.size()
                && IsQuerySpace(haystack[cursor])) {
                ++cursor;
                ++gap;
            }
            // A single boundary must not be paid for in several short gaps: without this
            // check three separators are consumed as two gaps on one pass and one on the next.
            if (gap == 0 || (cursor < haystack.size() && IsQuerySpace(haystack[cursor]))) {
                return false;
            }
        }
        end = cursor;
        return true;
    }

    // Left-to-right scan, so a literal occurrence always wins when it sits at the earliest
    // position.  Callers use this only for a needle that spells CJK; every other needle keeps
    // the cheaper FoldFind path.
    inline std::size_t FindExactWithOcrGaps(std::wstring_view haystack, std::wstring_view needle,
        std::size_t from, std::size_t& matchedLength) noexcept
    {
        matchedLength = 0u;
        if (needle.empty() || from >= haystack.size()) {
            return std::wstring_view::npos;
        }
        for (std::size_t start = from; start < haystack.size(); ++start) {
            // Gaps only add units, so a match can never be shorter than the needle.  Stopping
            // once the tail is shorter turns the failed scan from quadratic into linear; without
            // it every trailing start retries the same too-short tail.
            if (haystack.size() - start < needle.size()) {
                break;
            }
            std::size_t end = 0u;
            if (MatchAcrossOcrGaps(haystack, start, needle, end)) {
                matchedLength = end - start;
                return start;
            }
        }
        return std::wstring_view::npos;
    }

    inline bool WholeWordAt(std::wstring_view text, std::size_t start, std::size_t length) noexcept
    {
        if (start > 0 && IsAsciiAlnum(text[start - 1])) {
            return false;
        }
        const std::size_t end = start + length;
        if (end < text.size() && IsAsciiAlnum(text[end])) {
            return false;
        }
        return true;
    }

    inline void AddExactNeedle(MatchHighlightPlan& plan, std::wstring_view text, bool wholeWord)
    {
        if (text.empty() || text.size() > MaxHighlightNeedleUnits
            || plan.exact.size() >= MaxHighlightExactNeedles) {
            return;
        }
        for (auto& existing : plan.exact) {
            if (FoldEquals(existing.text, text)) {
                // The stricter reading wins: if any producer of the same spelling demands a
                // word boundary (a token past the n-gram ceiling, including a quoted one),
                // the merged needle keeps that demand.  Interior boundaries of a multi-token
                // phrase are supplied by its own separators, so this only tightens the outer
                // edges, which is where a token match is actually decided.
                existing.wholeWord = existing.wholeWord || wholeWord;
                return;
            }
        }
        plan.exact.push_back(MatchHighlightNeedle{ std::wstring{ text }, wholeWord });
    }

    struct HighlightRun
    {
        std::size_t start;
        std::size_t length;
        bool ascii;
    };

    // One query term, split into the same runs the engine's tokenizer produces: an ASCII alnum
    // run is one token, and every non-ASCII word unit is its own token.  The n-gram ceiling then
    // decides what can be painted red.
    inline void AddTermToPlan(MatchHighlightPlan& plan, std::wstring_view body)
    {
        if (body.empty()) {
            return;
        }
        std::vector<HighlightRun> runs;
        runs.reserve(4);
        std::size_t index = 0;
        while (index < body.size() && runs.size() < MaxHighlightExactNeedles) {
            const wchar_t unit = body[index];
            if (IsAsciiAlnum(unit)) {
                std::size_t end = index;
                while (end < body.size() && IsAsciiAlnum(body[end])) {
                    ++end;
                }
                runs.push_back(HighlightRun{ index, end - index, true });
                index = end;
                continue;
            }
            if (IsNonAsciiWordUnit(unit)) {
                std::size_t end = index;
                while (end < body.size() && IsNonAsciiWordUnit(body[end])) {
                    ++end;
                }
                runs.push_back(HighlightRun{ index, end - index, false });
                index = end;
                continue;
            }
            ++index;
        }
        if (runs.empty()) {
            return;
        }

        bool hasNonAscii = false;
        for (auto const& run : runs) {
            if (!run.ascii) {
                hasNonAscii = true;
            }
        }

        if (runs.size() == 1) {
            const HighlightRun& run = runs.front();
            const std::size_t points = CodePointLength(body.substr(run.start, run.length));
            if (points < MinimumNeedleUnits(run.ascii)) {
                return;
            }
            if (points > MaxHighlightNgram) {
                // Past the n-gram ceiling the engine only reaches an ASCII token through the exact
                // word field, so the needle keeps the word boundary.  A CJK run has no word field:
                // its full literal spelling is still a 100% hit when the displayed text contains
                // it, and that is exactly the case the reader must see painted red.
                AddExactNeedle(plan, body.substr(run.start, run.length), run.ascii);
                return;
            }
            AddExactNeedle(plan, body.substr(run.start, run.length), false);
            return;
        }

        if (hasNonAscii) {
            // A multi-token term that contains CJK is matched by the engine as the concatenation
            // of its tokens, not as each token on its own.
            std::wstring joined;
            joined.reserve(body.size());
            for (auto const& run : runs) {
                joined.append(body.substr(run.start, run.length));
            }
            const std::size_t points = CodePointLength(joined);
            if (points >= MinimumNeedleUnits(runs.front().ascii) && points <= MaxHighlightNgram) {
                AddExactNeedle(plan, joined, false);
                return;
            }
            // Past the ceiling the concatenation is not an indexed unit.  Fall through to the
            // per-run pass: a query such as `中兴人物报告4097` still spells out `中兴人物报告`
            // and `4097` in a name, and leaving those unpainted is what makes a matched row look
            // unrelated to the query.
        }

        for (auto const& run : runs) {
            const std::size_t points = CodePointLength(body.substr(run.start, run.length));
            if (points < MinimumNeedleUnits(run.ascii)) {
                continue;
            }
            if (points > MaxHighlightNgram) {
                // Only an ASCII token needs the engine's exact word field; a CJK run is painted
                // by literal spelling, exactly as in the single-run branch above.
                AddExactNeedle(plan, body.substr(run.start, run.length), run.ascii);
                continue;
            }
            AddExactNeedle(plan, body.substr(run.start, run.length), false);
        }
    }

    inline void AddSimilarTokens(MatchHighlightPlan& plan, std::wstring_view body)
    {
        if (plan.similar.size() >= MaxHighlightSimilarTokens) {
            return;
        }
        std::size_t index = 0;
        while (index < body.size() && plan.similar.size() < MaxHighlightSimilarTokens) {
            if (!IsAsciiAlnum(body[index])) {
                ++index;
                continue;
            }
            std::size_t end = index;
            while (end < body.size() && IsAsciiAlnum(body[end])) {
                ++end;
            }
            const std::size_t length = end - index;
            if (length >= MinSimilarTokenUnits && length <= MaxFuzzyWordUnits) {
                const std::wstring_view token = body.substr(index, length);
                bool duplicate = false;
                for (auto const& existing : plan.similar) {
                    if (FoldEquals(existing, token)) {
                        duplicate = true;
                        break;
                    }
                }
                if (!duplicate) {
                    plan.similar.emplace_back(token);
                }
            }
            index = end;
        }
    }

    inline MatchHighlightPlan BuildMatchHighlightPlan(std::wstring_view query)
    {
        MatchHighlightPlan plan;
        if (query.empty() || query.size() > MaxHighlightQueryUnits) {
            return plan;
        }
        std::size_t terms = 0;
        std::size_t index = 0;
        while (index < query.size() && terms < MaxHighlightTerms) {
            const wchar_t unit = query[index];
            if (IsQuerySpace(unit)) {
                ++index;
                continue;
            }
            if (unit == L'|' || unit == L'<' || unit == L'>') {
                plan.explicitSyntax = true;
                ++index;
                continue;
            }
            if (unit == L'"') {
                // A quoted phrase is one term to the lexer.  Highlighting the whole phrase and
                // its runs is the same answer under either reading: overlaps merge.
                plan.explicitSyntax = true;
                const std::size_t close = query.find(L'"', index + 1);
                const std::size_t end = close == std::wstring_view::npos ? query.size() : close;
                std::wstring_view inner = query.substr(index + 1, end - (index + 1));
                index = close == std::wstring_view::npos ? query.size() : close + 1;
                ++terms;
                while (!inner.empty() && IsQuerySpace(inner.front())) {
                    inner.remove_prefix(1);
                }
                while (!inner.empty() && IsQuerySpace(inner.back())) {
                    inner.remove_suffix(1);
                }
                if (MeetsNeedleFloor(inner) && inner.size() <= MaxFuzzyWordUnits) {
                    AddExactNeedle(plan, inner, false);
                }
                AddTermToPlan(plan, inner);
                AddSimilarTokens(plan, inner);
                continue;
            }

            std::size_t end = index;
            while (end < query.size()) {
                const wchar_t next = query[end];
                if (IsQuerySpace(next) || next == L'|' || next == L'<' || next == L'>'
                    || next == L'"') {
                    break;
                }
                ++end;
            }
            std::wstring_view term = query.substr(index, end - index);
            index = end;
            if (term.empty()) {
                continue;
            }
            ++terms;

            std::size_t lead = 0;
            while (lead < term.size() && (term[lead] == L'-' || term[lead] == L'!')) {
                ++lead;
            }
            if (lead > 0) {
                plan.explicitSyntax = true;
                // One leading sign negates the term, two cancel out.  A negated term is never a
                // reason a row is on screen, so it never becomes a needle.
                if ((lead % 2) == 1) {
                    continue;
                }
                term.remove_prefix(lead);
                if (term.empty()) {
                    continue;
                }
            }
            AddTermToPlan(plan, term);
            AddSimilarTokens(plan, term);
        }
        return plan;
    }

    // Plain Levenshtein distance, early-exit above `limit`.  Both sides are at most
    // MaxFuzzyWordUnits, so the two DP rows are stack arrays and nothing is allocated.
    inline bool WithinEditDistance(std::wstring_view left, std::wstring_view right, int limit) noexcept
    {
        const int leftSize = static_cast<int>(left.size());
        const int rightSize = static_cast<int>(right.size());
        if (leftSize > static_cast<int>(MaxFuzzyWordUnits)
            || rightSize > static_cast<int>(MaxFuzzyWordUnits)) {
            return false;
        }
        const int difference = leftSize > rightSize ? leftSize - rightSize : rightSize - leftSize;
        if (difference > limit) {
            return false;
        }
        std::array<int, MaxFuzzyWordUnits + 1> previous{};
        std::array<int, MaxFuzzyWordUnits + 1> current{};
        for (int column = 0; column <= rightSize; ++column) {
            previous[static_cast<std::size_t>(column)] = column;
        }
        for (int row = 1; row <= leftSize; ++row) {
            current[0] = row;
            int rowMinimum = current[0];
            for (int column = 1; column <= rightSize; ++column) {
                const int cost = FoldAscii(left[static_cast<std::size_t>(row - 1)])
                        == FoldAscii(right[static_cast<std::size_t>(column - 1)])
                    ? 0
                    : 1;
                int best = previous[static_cast<std::size_t>(column)] + 1;
                best = std::min(best, current[static_cast<std::size_t>(column - 1)] + 1);
                best = std::min(best, previous[static_cast<std::size_t>(column - 1)] + cost);
                current[static_cast<std::size_t>(column)] = best;
                rowMinimum = std::min(rowMinimum, best);
            }
            if (rowMinimum > limit) {
                return false;
            }
            previous = current;
        }
        return previous[static_cast<std::size_t>(rightSize)] <= limit;
    }

    inline void AppendSpan(std::vector<MatchHighlightSpan>& spans, std::wstring_view text,
        std::size_t start, std::size_t length, MatchHighlightKind kind)
    {
        if (spans.size() >= MaxHighlightSpans || length == 0 || start >= text.size()) {
            return;
        }
        std::size_t end = std::min(text.size(), start + length);
        if (start > 0 && start < text.size() && text[start] >= 0xDC00 && text[start] <= 0xDFFF
            && text[start - 1] >= 0xD800 && text[start - 1] <= 0xDBFF) {
            ++start;
        }
        if (end > 0 && end < text.size() && text[end - 1] >= 0xD800 && text[end - 1] <= 0xDBFF
            && text[end] >= 0xDC00 && text[end] <= 0xDFFF) {
            --end;
        }
        if (end <= start) {
            return;
        }
        spans.push_back(MatchHighlightSpan{ static_cast<std::int32_t>(start),
            static_cast<std::int32_t>(end - start), kind });
    }

    inline bool OverlapsAny(std::vector<MatchHighlightSpan> const& spans, std::size_t start,
        std::size_t length) noexcept
    {
        for (auto const& span : spans) {
            const std::size_t spanStart = static_cast<std::size_t>(span.start);
            const std::size_t spanEnd = spanStart + static_cast<std::size_t>(span.length);
            if (start < spanEnd && spanStart < start + length) {
                return true;
            }
        }
        return false;
    }

    struct HighlightRawSpan
    {
        std::size_t start;
        std::size_t length;
    };

    inline std::vector<MatchHighlightSpan> FindMatchHighlights(std::wstring_view text,
        MatchHighlightPlan const& plan, bool allowCjkSpacing = false)
    {
        std::vector<MatchHighlightSpan> spans;
        if (text.empty() || plan.Empty()) {
            return spans;
        }
        std::wstring_view view = text;
        if (view.size() > MaxHighlightTextUnits) {
            view = view.substr(0, MaxHighlightTextUnits);
            if (!view.empty()) {
                const wchar_t last = view.back();
                if (last >= 0xDC00 && last <= 0xDFFF) {
                    view.remove_suffix(1);
                }
            }
        }

        // Exact first: red outranks blue wherever the two could meet.
        std::vector<HighlightRawSpan> raw;
        raw.reserve(16);
        for (auto const& needle : plan.exact) {
            if (needle.text.empty() || needle.text.size() > view.size()) {
                continue;
            }
            std::size_t from = 0;
            std::size_t occurrences = 0;
            const bool gapped = allowCjkSpacing && HasNonAsciiWordUnit(needle.text);
            while (occurrences < MaxHighlightOccurrencesPerNeedle) {
                std::size_t matchedLength = needle.text.size();
                const std::size_t found = gapped
                    ? FindExactWithOcrGaps(view, needle.text, from, matchedLength)
                    : FoldFind(view, needle.text, from);
                if (found == std::wstring_view::npos) {
                    break;
                }
                if (!needle.wholeWord || WholeWordAt(view, found, matchedLength)) {
                    raw.push_back(HighlightRawSpan{ found, matchedLength });
                    ++occurrences;
                }
                from = found + matchedLength;
            }
            if (raw.size() >= MaxHighlightSpans) {
                break;
            }
        }
        std::sort(raw.begin(), raw.end(), [](HighlightRawSpan const& left,
                                               HighlightRawSpan const& right)
        {
            return left.start < right.start;
        });
        std::vector<HighlightRawSpan> merged;
        merged.reserve(raw.size());
        for (auto const& span : raw) {
            if (!merged.empty()
                && span.start <= merged.back().start + merged.back().length) {
                const std::size_t end =
                    std::max(merged.back().start + merged.back().length, span.start + span.length);
                merged.back().length = end - merged.back().start;
                continue;
            }
            merged.push_back(span);
        }
        for (auto const& span : merged) {
            AppendSpan(spans, view, span.start, span.length, MatchHighlightKind::Exact);
        }

        // Then the blue near-misses, only for a plain query and only where red has not spoken.
        if (plan.explicitSyntax || plan.similar.empty() || spans.size() >= MaxHighlightSpans) {
            return spans;
        }
        std::size_t comparisons = 0;
        bool exhausted = false;
        std::size_t index = 0;
        while (index < view.size() && spans.size() < MaxHighlightSpans && !exhausted) {
            if (!IsAsciiAlnum(view[index])) {
                ++index;
                continue;
            }
            std::size_t end = index;
            while (end < view.size() && IsAsciiAlnum(view[end])) {
                ++end;
            }
            const std::size_t length = end - index;
            if (length >= MinHighlightNgram && length <= MaxFuzzyWordUnits) {
                const std::wstring_view word = view.substr(index, length);
                for (auto const& token : plan.similar) {
                    if (++comparisons > MaxHighlightWordComparisons) {
                        exhausted = true;
                        break;
                    }
                    if (FoldEquals(word, token)) {
                        // The exact fill already owns an identical spelling.
                        break;
                    }
                    const int limit = token.size() >= 6 ? 2 : 1;
                    const std::size_t difference =
                        token.size() > length ? token.size() - length : length - token.size();
                    if (difference > static_cast<std::size_t>(limit)) {
                        continue;
                    }
                    if (WithinEditDistance(word, token, limit)) {
                        if (!OverlapsAny(spans, index, length)) {
                            AppendSpan(spans, view, index, length, MatchHighlightKind::Similar);
                        }
                        break;
                    }
                }
            }
            index = end;
        }
        return spans;
    }

    inline std::vector<MatchHighlightSpan> FindMatchHighlights(std::wstring_view text,
        std::wstring_view query, bool allowCjkSpacing = false)
    {
        return FindMatchHighlights(text, BuildMatchHighlightPlan(query), allowCjkSpacing);
    }

    // KI-2026-11-13-05: the inspector's BodyPrefix answer is the opening of the file, not a
    // passage the daemon proved contains the hit.  A query word that appears past that opening
    // therefore reaches the column with no mark at all, and the reader cannot see why the row
    // surfaced.  This keeps a bounded excerpt around the first visible hit instead.  Exact
    // outranks an earlier near-miss, mirroring the painter's red-over-blue rule, and a miss
    // returns the input untouched so the caller keeps its honest "nothing located" notice.
    inline MatchCropResult CropToFirstMatch(std::wstring_view text, std::wstring_view query,
        bool allowCjkSpacing = false)
    {
        MatchCropResult result;
        result.text.assign(text.begin(), text.end());
        if (text.empty() || query.empty()) {
            return result;
        }
        const std::vector<MatchHighlightSpan> spans =
            FindMatchHighlights(text, query, allowCjkSpacing);
        if (spans.empty()) {
            return result;
        }
        // Spans arrive grouped exact-then-similar and each group is in scan order, so the first
        // usable span of a kind is the earliest one of that kind.  text.size() is a safe "no hit"
        // sentinel: a span needs length >= 1, so it can never start at the end of the text.
        std::size_t hitStart = text.size();
        std::size_t hitLength = 0u;
        for (MatchHighlightKind kind : { MatchHighlightKind::Exact, MatchHighlightKind::Similar }) {
            for (MatchHighlightSpan const& span : spans) {
                if (span.kind != kind || span.start < 0 || span.length <= 0) {
                    continue;
                }
                hitStart = static_cast<std::size_t>(span.start);
                hitLength = static_cast<std::size_t>(span.length);
                break;
            }
            if (hitStart != text.size()) {
                break;
            }
        }
        if (hitStart == text.size() || hitLength > text.size() - hitStart) {
            return result;
        }
        const std::size_t size = text.size();
        std::size_t start = hitStart > PreviewCropLeadUnits ? hitStart - PreviewCropLeadUnits : 0u;
        std::size_t end = start + MaxPreviewCropUnits;
        if (end > size) {
            end = size;
        }
        // Never hand the painter half a surrogate pair at either edge of the window.
        if (start > 0u && start < size && IsLowSurrogate(text[start])
            && IsHighSurrogate(text[start - 1u])) {
            ++start;
        }
        if (end > start && end < size && IsLowSurrogate(text[end])
            && IsHighSurrogate(text[end - 1u])) {
            --end;
        }
        // Trim the whitespace the cut may have exposed, but never eat into the hit itself.
        while (start < hitStart && IsQuerySpace(text[start])) {
            ++start;
        }
        while (end > hitStart + hitLength && IsQuerySpace(text[end - 1u])) {
            --end;
        }
        result.matched = true;
        result.cropped = start > 0u || end < size;
        result.text.assign(text.data() + start, end - start);
        return result;
    }
}
