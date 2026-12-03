#include "pch.h"
#include "platform/NetworkPath.h"

#include <winnetwk.h>

#include <algorithm>
#include <chrono>
#include <limits>
#include <memory>
#include <utility>
#include <vector>

namespace omni::platform::network
{
    struct MappedDriveTable
    {
        struct Entry
        {
            wchar_t letter{ L'\0' };
            std::wstring display;     //  \\server\share\sub  (original case)
            std::wstring comparison;  //  server\share\sub    (lower-case, no leading separators)
        };

        //  Longest comparison first, so the first prefix hit is the most specific mapping.  This
        //  is what lets X: -> \\batocera\share\roms win over a share-level mapping of the parent.
        std::vector<Entry> entries;
    };

    namespace
    {
        constexpr DWORD MaxUncChars = 32768;

        bool IsSeparator(wchar_t character)
        {
            return character == L'\\' || character == L'/';
        }

        wchar_t UpperAscii(wchar_t character)
        {
            return character >= L'a' && character <= L'z'
                ? static_cast<wchar_t>(character - L'a' + L'A') : character;
        }

        wchar_t LowerAscii(wchar_t character)
        {
            return character >= L'A' && character <= L'Z'
                ? static_cast<wchar_t>(character - L'A' + L'a') : character;
        }

        bool IsAsciiAlpha(wchar_t character)
        {
            return (character >= L'A' && character <= L'Z')
                || (character >= L'a' && character <= L'z');
        }

        //  "\\?\UNC\" (either separator style): 8 characters before the server name.  The
        //  extension is accepted before the plain "\\" form because "\\?\..." also starts with
        //  two separators, and only the extended spelling names a share.
        bool StartsWithExtendedUnc(std::wstring const& path, std::size_t& index)
        {
            if (path.size() < 8) {
                return false;
            }
            if (!IsSeparator(path[0]) || !IsSeparator(path[1]) || path[2] != L'?'
                || !IsSeparator(path[3])) {
                return false;
            }
            if (UpperAscii(path[4]) != L'U' || UpperAscii(path[5]) != L'N'
                || UpperAscii(path[6]) != L'C' || !IsSeparator(path[7])) {
                return false;
            }
            index = 8;
            return true;
        }

        std::uint64_t NowMilliseconds()
        {
            return static_cast<std::uint64_t>(
                std::chrono::duration_cast<std::chrono::milliseconds>(
                    std::chrono::steady_clock::now().time_since_epoch()).count());
        }

        //  \\server\share..., \\?\UNC\server\share..., either separator style.  On success
        //  `index` points at the first character of the server name.  Device namespaces that are
        //  not UNC (\\?\C:\, \\.\pipe\) are rejected: they are not shares and must never be
        //  rewritten into a drive letter.
        bool UncServerStart(std::wstring const& path, std::size_t& index)
        {
            if (StartsWithExtendedUnc(path, index)) {
                index = 8;
            }
            else if (path.size() >= 2 && IsSeparator(path[0]) && IsSeparator(path[1])) {
                if (path.size() >= 3 && (path[2] == L'?' || path[2] == L'.')) {
                    return false;
                }
                index = 2;
            }
            else {
                return false;
            }
            while (index < path.size() && IsSeparator(path[index])) {
                ++index;
            }
            return index < path.size();
        }

        //  Canonical "\\server\share[\rest]" from whatever WNetGetConnection returned (it can
        //  name a sub-directory, carry a trailing separator or use '/' separators).  Separator
        //  runs are folded and trailing separators dropped so prefix matching sees one shape.
        bool CanonicalTarget(std::wstring const& raw, std::wstring& display,
            std::wstring& comparison)
        {
            std::size_t index = 0;
            if (!UncServerStart(raw, index)) {
                return false;
            }

            const std::size_t serverStart = index;
            while (index < raw.size() && !IsSeparator(raw[index])) {
                ++index;
            }
            if (index == serverStart) {
                return false;
            }
            const std::size_t serverEnd = index;

            while (index < raw.size() && IsSeparator(raw[index])) {
                ++index;
            }
            const std::size_t shareStart = index;
            while (index < raw.size() && !IsSeparator(raw[index])) {
                ++index;
            }
            if (index == shareStart) {
                return false;
            }
            const std::size_t shareEnd = index;

            display.clear();
            display.reserve(raw.size());
            display.append(2, L'\\');
            display.append(raw, serverStart, serverEnd - serverStart);
            display.push_back(L'\\');
            display.append(raw, shareStart, shareEnd - shareStart);

            comparison.clear();
            comparison.reserve(raw.size() - serverStart);
            for (std::size_t pos = serverStart; pos < serverEnd; ++pos) {
                comparison.push_back(LowerAscii(raw[pos]));
            }
            comparison.push_back(L'\\');
            for (std::size_t pos = shareStart; pos < shareEnd; ++pos) {
                comparison.push_back(LowerAscii(raw[pos]));
            }

            while (index < raw.size()) {
                if (IsSeparator(raw[index])) {
                    while (index < raw.size() && IsSeparator(raw[index])) {
                        ++index;
                    }
                    if (index < raw.size()) {
                        display.push_back(L'\\');
                        comparison.push_back(L'\\');
                    }
                    continue;
                }
                display.push_back(raw[index]);
                comparison.push_back(LowerAscii(raw[index]));
                ++index;
            }
            return true;
        }

        //  Prefix match on a component boundary: "nas\media" matches "nas\media" and
        //  "nas\media\film" but never "nas\median".  `restStart` is where the unmatched
        //  remainder begins (a separator or the end of the string).
        bool MatchEntry(std::wstring const& path, std::size_t index,
            MappedDriveTable::Entry const& entry, std::size_t& restStart)
        {
            std::size_t pos = index;
            for (const wchar_t want : entry.comparison) {
                if (want == L'\\') {
                    if (pos >= path.size() || !IsSeparator(path[pos])) {
                        return false;
                    }
                    while (pos < path.size() && IsSeparator(path[pos])) {
                        ++pos;
                    }
                }
                else {
                    if (pos >= path.size() || IsSeparator(path[pos])) {
                        return false;
                    }
                    if (LowerAscii(path[pos]) != want) {
                        return false;
                    }
                    ++pos;
                }
            }
            if (pos < path.size() && !IsSeparator(path[pos])) {
                return false;
            }
            restStart = pos;
            return true;
        }

        MappedDriveTablePtr BuildTable(std::vector<MappedDrive> const& mappings)
        {
            auto table = std::make_shared<MappedDriveTable>();
            table->entries.reserve(mappings.size());
            for (const MappedDrive& mapping : mappings) {
                if (!IsAsciiAlpha(mapping.letter)) {
                    continue;
                }
                MappedDriveTable::Entry entry;
                entry.letter = UpperAscii(mapping.letter);
                if (!CanonicalTarget(mapping.target, entry.display, entry.comparison)) {
                    continue;
                }
                auto existing = table->entries.end();
                for (auto it = table->entries.begin(); it != table->entries.end(); ++it) {
                    if (it->letter == entry.letter) {
                        existing = it;
                        break;
                    }
                }
                if (existing != table->entries.end()) {
                    *existing = std::move(entry);
                }
                else {
                    table->entries.push_back(std::move(entry));
                }
            }
            std::sort(table->entries.begin(), table->entries.end(),
                [](MappedDriveTable::Entry const& left, MappedDriveTable::Entry const& right) {
                    if (left.comparison.size() != right.comparison.size()) {
                        return left.comparison.size() > right.comparison.size();
                    }
                    return left.letter < right.letter;
                });
            return table;
        }
    }

    std::wstring MapUncToDrive(std::wstring const& path, MappedDriveTablePtr const& table)
    {
        if (!table || table->entries.empty()) {
            return path;
        }
        std::size_t index = 0;
        if (!UncServerStart(path, index)) {
            return path;
        }
        for (const MappedDriveTable::Entry& entry : table->entries) {
            std::size_t restStart = 0;
            if (!MatchEntry(path, index, entry, restStart)) {
                continue;
            }
            while (restStart < path.size() && IsSeparator(path[restStart])) {
                ++restStart;
            }
            const std::size_t restLength = path.size() - restStart;
            std::wstring mapped;
            mapped.reserve(restLength + 3);
            mapped.push_back(entry.letter);
            mapped.push_back(L':');
            mapped.push_back(L'\\');
            mapped.append(path, restStart, restLength);
            return mapped;
        }
        return path;
    }

    std::wstring MapDriveToUnc(std::wstring const& path, MappedDriveTablePtr const& table)
    {
        if (!table || path.size() < 3) {
            return path;
        }
        if (!IsAsciiAlpha(path[0]) || path[1] != L':' || !IsSeparator(path[2])) {
            return path;
        }
        const wchar_t letter = UpperAscii(path[0]);
        for (const MappedDriveTable::Entry& entry : table->entries) {
            if (entry.letter != letter) {
                continue;
            }
            std::size_t end = path.size();
            while (end > 2 && IsSeparator(path[end - 1])) {
                --end;
            }
            if (end <= 2) {
                return entry.display;
            }
            std::size_t first = 2;
            while (first < end && IsSeparator(path[first])) {
                ++first;
            }
            std::wstring unc = entry.display;
            unc.push_back(L'\\');
            unc.reserve(entry.display.size() + (end - first) + 2);
            bool lastSeparator = false;
            for (std::size_t pos = first; pos < end; ++pos) {
                if (IsSeparator(path[pos])) {
                    if (!lastSeparator) {
                        unc.push_back(L'\\');
                    }
                    lastSeparator = true;
                }
                else {
                    unc.push_back(path[pos]);
                    lastSeparator = false;
                }
            }
            return unc;
        }
        return path;
    }

    std::wstring MapUncToDrive(std::wstring const& path, std::vector<MappedDrive> const& mappings)
    {
        return MapUncToDrive(path, BuildTable(mappings));
    }

    std::wstring MapDriveToUnc(std::wstring const& path, std::vector<MappedDrive> const& mappings)
    {
        return MapDriveToUnc(path, BuildTable(mappings));
    }

    MappedDriveTablePtr MappedDriveCache::Snapshot(MappedDriveEnumerator enumerate,
        std::uint64_t nowMs)
    {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            //  A backwards clock step is treated as an expired snapshot: otherwise the old
            //  answer would survive until wall time caught up.
            if (table_ != nullptr && nowMs >= refreshedAtMs_ && nowMs < expiresAtMs_) {
                return table_;
            }
        }

        //  The enumerator walks drive letters and can block on a dead network; it must run
        //  without the lock so a stalled probe cannot freeze other lookups.  Two misses may
        //  enumerate twice; the later store wins with an equally valid answer.
        std::vector<MappedDrive> drives;
        if (enumerate != nullptr) {
            enumerate(drives);
        }
        MappedDriveTablePtr fresh = BuildTable(drives);
        const std::uint64_t ttl = fresh->entries.empty()
            ? EmptySnapshotTtlMs : PositiveSnapshotTtlMs;

        std::lock_guard<std::mutex> lock(mutex_);
        ++refreshCount_;
        table_ = std::move(fresh);
        refreshedAtMs_ = nowMs;
        expiresAtMs_ = nowMs > std::numeric_limits<std::uint64_t>::max() - ttl
            ? std::numeric_limits<std::uint64_t>::max() : nowMs + ttl;
        return table_;
    }

    std::size_t MappedDriveCache::RefreshCount() const
    {
        std::lock_guard<std::mutex> lock(mutex_);
        return refreshCount_;
    }

    void MappedDriveCache::Reset()
    {
        std::lock_guard<std::mutex> lock(mutex_);
        table_.reset();
        refreshedAtMs_ = 0;
        expiresAtMs_ = 0;
        refreshCount_ = 0;
    }

    std::wstring DisplayPathForUnc(std::wstring const& path)
    {
        std::size_t index = 0;
        if (!UncServerStart(path, index)) {
            return path;
        }
        static MappedDriveCache cache;
        return MapUncToDrive(path, cache.Snapshot(&QueryMappedDrives, NowMilliseconds()));
    }

    std::wstring StoragePathForMappedDrive(std::wstring const& path)
    {
        if (path.size() < 3 || !IsAsciiAlpha(path[0]) || path[1] != L':'
            || !IsSeparator(path[2])) {
            return path;
        }
        static MappedDriveCache cache;
        return MapDriveToUnc(path, cache.Snapshot(&QueryMappedDrives, NowMilliseconds()));
    }

    std::wstring QueryUncForDrive(wchar_t driveLetter)
    {
        const wchar_t letter = UpperAscii(driveLetter);
        if (!IsAsciiAlpha(letter)) {
            return std::wstring{};
        }
        const wchar_t root[4] = { letter, L':', L'\\', L'\0' };
        if (GetDriveTypeW(root) != DRIVE_REMOTE) {
            return std::wstring{};
        }
        std::wstring localName;
        localName.push_back(letter);
        localName.push_back(L':');

        DWORD capacity = 512;
        for (int attempt = 0; attempt < 2; ++attempt) {
            //  One spare character keeps the trimming below in bounds even when the API reports
            //  the full capacity as the written length.
            std::vector<wchar_t> buffer(static_cast<std::size_t>(capacity) + 1u, L'\0');
            DWORD written = capacity;
            const DWORD result = WNetGetConnectionW(localName.c_str(), buffer.data(), &written);
            if (result == NO_ERROR) {
                const std::size_t limit = static_cast<std::size_t>(capacity);
                std::size_t length = written < limit ? static_cast<std::size_t>(written) : limit;
                while (length > 0 && (buffer[length - 1] == L'\0' || IsSeparator(buffer[length - 1]))) {
                    --length;
                }
                if (length < 2 || buffer[0] != L'\\' || buffer[1] != L'\\') {
                    return std::wstring{};
                }
                return std::wstring{ buffer.data(), length };
            }
            if (result != ERROR_MORE_DATA || written <= capacity || written > MaxUncChars) {
                return std::wstring{};
            }
            capacity = written;
        }
        return std::wstring{};
    }

    void QueryMappedDrives(std::vector<MappedDrive>& out)
    {
        out.clear();
        const DWORD present = GetLogicalDrives();
        if (present == 0) {
            return;
        }
        out.reserve(26);
        for (int index = 0; index < 26; ++index) {
            if ((present & (1ul << index)) == 0ul) {
                continue;
            }
            const wchar_t letter = static_cast<wchar_t>(L'A' + index);
            const wchar_t root[4] = { letter, L':', L'\\', L'\0' };
            if (GetDriveTypeW(root) != DRIVE_REMOTE) {
                continue;
            }
            std::wstring target = QueryUncForDrive(letter);
            if (target.empty()) {
                continue;
            }
            MappedDrive drive;
            drive.letter = letter;
            drive.target = std::move(target);
            out.push_back(std::move(drive));
        }
    }
}