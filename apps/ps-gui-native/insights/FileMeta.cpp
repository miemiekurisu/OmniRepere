#include "pch.h"
#include "insights/FileMeta.h"

namespace omni::insights
{
    namespace
    {
        // 100 ns ticks between 1601-01-01T00:00:00Z and 1970-01-01T00:00:00Z.
        constexpr std::uint64_t UnixEpochTicks = 116444736000000000ull;
        constexpr std::uint64_t TicksPerMillisecond = 10000ull;

        bool IsPathSeparator(wchar_t character)
        {
            return character == L'\\' || character == L'/';
        }

        bool IsDriveLetter(wchar_t character)
        {
            return (character >= L'A' && character <= L'Z')
                || (character >= L'a' && character <= L'z');
        }
    }

    bool IsStatEligiblePath(std::wstring const& path)
    {
        if (path.size() < 3 || path.size() > MaxStatPathChars) {
            return false;
        }
        // A trailing separator names a directory root rather than a file, and the columns would
        // render a meaningless 0 B for it.
        if (IsPathSeparator(path.back())) {
            return false;
        }
        if (IsDriveLetter(path[0]) && path[1] == L':' && IsPathSeparator(path[2])) {
            return true;
        }
        // \\server\share\name, which also covers the \\?\ extended-length prefixes the OS
        // resolves literally.  A relative path is never eligible: it would resolve against the
        // launcher working directory rather than the indexed root.
        return path.size() >= 5 && path[0] == L'\\' && path[1] == L'\\'
            && !IsPathSeparator(path[2]) && IsPathSeparator(path[3]);
    }

    bool ConvertFileTimeToUnixMs(std::uint64_t fileTime, std::uint64_t& unixMs)
    {
        unixMs = 0;
        if (fileTime < UnixEpochTicks) {
            return false;
        }
        const std::uint64_t elapsed = fileTime - UnixEpochTicks;
        // Divide before comparing so the worst case cannot overflow.
        if (elapsed / TicksPerMillisecond > MaxPlausibleModifiedMs) {
            return false;
        }
        unixMs = elapsed / TicksPerMillisecond;
        return true;
    }

    FileMeta QueryFileMeta(std::wstring const& path)
    {
        FileMeta meta;
        if (!IsStatEligiblePath(path)) {
            return meta;
        }
        WIN32_FILE_ATTRIBUTE_DATA data{};
        if (!GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data)) {
            return meta;
        }
        if ((data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            return meta;
        }
        meta.sizeBytes = (static_cast<std::uint64_t>(data.nFileSizeHigh) << 32)
            | static_cast<std::uint64_t>(data.nFileSizeLow);
        const std::uint64_t fileTime =
            (static_cast<std::uint64_t>(data.ftLastWriteTime.dwHighDateTime) << 32)
            | static_cast<std::uint64_t>(data.ftLastWriteTime.dwLowDateTime);
        std::uint64_t unixMs = 0;
        if (ConvertFileTimeToUnixMs(fileTime, unixMs)) {
            meta.modifiedMs = unixMs;
        }
        return meta;
    }

    bool FileMetaCache::Get(std::wstring const& path, FileMeta& meta)
    {
        const auto found = entries.find(path);
        if (found == entries.end()) {
            return false;
        }
        order.splice(order.begin(), order, found->second);
        meta = found->second->meta;
        return true;
    }

    void FileMetaCache::Put(std::wstring const& path, FileMeta const& meta)
    {
        if (capacity == 0 || path.empty()) {
            return;
        }
        const auto found = entries.find(path);
        if (found != entries.end()) {
            found->second->meta = meta;
            order.splice(order.begin(), order, found->second);
            return;
        }
        order.push_front(Entry{ path, meta });
        entries[path] = order.begin();
        while (entries.size() > capacity) {
            entries.erase(order.back().path);
            order.pop_back();
        }
    }

    void FileMetaCache::Clear()
    {
        entries.clear();
        order.clear();
    }
}
