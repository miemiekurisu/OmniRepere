#pragma once

#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <vector>

namespace omni::platform::network
{
    //  A mapped network drive is a local name for a share: the user typed Z: into the settings
    //  page, the index stores whatever string the root was added with, and every path below it
    //  therefore leaves the daemon as "Z:\\...".  But Explorer's folder picker hands back the
    //  UNC target ("\\\\server\\share\\..."), so both spellings can end up in the same screen.
    //
    //  The conversion below is presentation-only.  Identity, filtering, duplicate keys, shell
    //  verbs, previews and offline checks keep the string the engine reported; only the text a
    //  person reads is rewritten.  A share the machine has no drive letter for is left exactly as
    //  it arrived, so this never invents a drive that does not exist.
    //
    //  A drive can map a sub-directory of a share ("X:" -> "\\\\server\\share\\roms").  Matching
    //  therefore takes the longest UNC prefix whose component boundary lines up, not just the
    //  server\\share root, otherwise X: would keep leaking the server address.

    //  One mapped drive: the root letter and the UNC target it stands for.  The target is
    //  canonicalised while matching (no trailing separator, '\\' separators only).
    struct MappedDrive
    {
        wchar_t letter{ L'\0' };  // upper-case A-Z
        std::wstring target;
    };

    //  Fills `out` with the machine's mapped drives.  Runs once per cache refresh; production
    //  never calls it on a repaint (see MappedDriveCache).
    using MappedDriveEnumerator = void (*)(std::vector<MappedDrive>& out);

    //  A mapping can appear or disappear while the window is open, so a snapshot is refreshed
    //  after a short TTL instead of being cached forever.  An empty result (no remote drives at
    //  all) is remembered longer because a healthy machine usually keeps it empty.
    inline constexpr std::uint64_t PositiveSnapshotTtlMs = 30'000;
    inline constexpr std::uint64_t EmptySnapshotTtlMs = 60'000;

    //  Snapshot of the mapping table, prepared once so a repaint only splits the query path.
    //  Defined in the implementation; callers treat it as opaque and pass it back to the matchers.
    struct MappedDriveTable;
    using MappedDriveTablePtr = std::shared_ptr<const MappedDriveTable>;

    //  Pure matchers.  "\\\\server\\share\\rest" -> "Z:\\rest"; the mapped root itself becomes
    //  "Z:\\".  Returns the input unchanged when it is not UNC, lies outside every mapped target,
    //  or the table is empty.  Longest prefix wins, so a sub-directory mapping beats its parent.
    std::wstring MapUncToDrive(std::wstring const& path, MappedDriveTablePtr const& table);

    //  "Z:\\rest" -> "\\\\server\\share\\rest"; "Z:\\" -> the mapped target.  A bare "Z:" is not
    //  a location yet and is left alone.  Returns the input unchanged when the drive is not mapped.
    std::wstring MapDriveToUnc(std::wstring const& path, MappedDriveTablePtr const& table);

    //  Test-facing convenience: prepare a raw table, then match.  The windows use the cache below.
    std::wstring MapUncToDrive(std::wstring const& path, std::vector<MappedDrive> const& mappings);
    std::wstring MapDriveToUnc(std::wstring const& path, std::vector<MappedDrive> const& mappings);

    //  Thread-safe snapshot cache.  A hit costs one lock and a shared_ptr copy; a miss runs the
    //  enumerator without the lock so a slow network probe cannot freeze other lookups.
    class MappedDriveCache
    {
    public:
        MappedDriveTablePtr Snapshot(MappedDriveEnumerator enumerate, std::uint64_t nowMs);
        std::size_t RefreshCount() const;
        void Reset();

    private:
        mutable std::mutex mutex_;
        MappedDriveTablePtr table_;
        std::uint64_t refreshedAtMs_{ 0 };
        std::uint64_t expiresAtMs_{ 0 };
        std::size_t refreshCount_{ 0 };
    };

    //  Display helpers used by the windows.  The Windows enumerator scans the drive letters; the
    //  answer is cached, so a repaint costs one cache hit, not a drive scan.
    std::wstring DisplayPathForUnc(std::wstring const& path);

    //  The inverse for user input: a folder chosen while the shell dialog was on a mapped drive is
    //  stored as its UNC target so exclusion matching keeps working when the drive letter changes.
    //  Already-UNC and non-drive paths pass through untouched.
    std::wstring StoragePathForMappedDrive(std::wstring const& path);

    //  Windows enumeration.  Exposed so the logic probe can exercise the same scan the UI uses.
    void QueryMappedDrives(std::vector<MappedDrive>& out);

    //  Returns the full mapped UNC for one letter (which may name a sub-directory of a share), or
    //  an empty string when the letter is not a remote drive.  Used by QueryMappedDrives and probe.
    std::wstring QueryUncForDrive(wchar_t driveLetter);
}