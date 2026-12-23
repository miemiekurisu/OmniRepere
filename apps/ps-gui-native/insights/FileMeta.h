#pragma once
// Presentation-only file metadata for the result rows and the inspector.
//
// The daemon answers with `indexedSize`/`indexedMtimeMs` only when the process that served the
// query can also read the metadata store.  It cannot (the ingest plane holds it under an
// exclusive lock), so on the launcher path those two fields are always absent while
// the reference design always draws 修改时间 and 大小.  doc §7 allows disk access from the
// GUI as long as it happens in a bounded worker, so the launcher stats the file it is about to
// draw: a backend value always wins, and only rows that are actually rendered are ever probed.
//
// Like the rest of insights/ the cache and the conversions are pure, so the native logic probe
// exercises the bounds without XAML, a window or a daemon.
#include <cstddef>
#include <cstdint>
#include <list>
#include <optional>
#include <string>
#include <unordered_map>

namespace omni::insights
{
    struct FileMeta
    {
        std::optional<std::uint64_t> sizeBytes;
        std::optional<std::uint64_t> modifiedMs;

        // A refusal is cached as well, so a deleted or offline file is not re-probed on every
        // keystroke while the user keeps typing the same query.
        bool Found() const
        {
            return sizeBytes.has_value() || modifiedMs.has_value();
        }
    };

    // Hard bound for the LRU.  Every entry belongs to a row that was on screen, so this is far
    // above the 12 visible rows and far below anything that could matter as a leak.
    inline constexpr std::size_t MaxFileMetaEntries = 4096;
    // Windows accepts paths up to the 32k long-path limit.  Anything longer is refused before it
    // reaches Win32 rather than being truncated onto a different file.
    inline constexpr std::size_t MaxStatPathChars = 32000;
    // Upper bound for a plausible modification timestamp: 2100-01-01T00:00:00Z in Unix ms.  A
    // garbage 64-bit timestamp is rejected instead of truncating into a believable date.
    inline constexpr std::uint64_t MaxPlausibleModifiedMs = 4102444800000ull;

    // Pure: is this path worth a stat?  Only absolute drive paths and UNC shares are.  Empty,
    // over-long and trailing-separator input is refused without touching the filesystem.
    bool IsStatEligiblePath(std::wstring const& path);

    // Pure: 100 ns ticks since 1601-01-01T00:00:00Z to milliseconds since the Unix epoch.
    // Refuses the pre-epoch range and implausible futures instead of wrapping.
    bool ConvertFileTimeToUnixMs(std::uint64_t fileTime, std::uint64_t& unixMs);

    // Win32 probe.  Directories, missing files and anything IsStatEligiblePath refuses produce an
    // empty FileMeta.  It never throws and never allocates.
    FileMeta QueryFileMeta(std::wstring const& path);

    // Bounded LRU keyed by the path a row already displays.  Single-threaded by contract: the
    // launcher owns it on the UI thread and the worker only returns values, which keeps the class
    // reviewable without a lock of its own.
    class FileMetaCache
    {
    public:
        explicit FileMetaCache(std::size_t capacity = MaxFileMetaEntries) : capacity{ capacity } {}

        bool Get(std::wstring const& path, FileMeta& meta);
        void Put(std::wstring const& path, FileMeta const& meta);
        std::size_t Size() const { return entries.size(); }
        std::size_t Capacity() const { return capacity; }
        void Clear();

    private:
        struct Entry
        {
            std::wstring path;
            FileMeta meta;
        };

        std::size_t capacity;
        std::list<Entry> order;
        std::unordered_map<std::wstring, std::list<Entry>::iterator> entries;
    };
}
