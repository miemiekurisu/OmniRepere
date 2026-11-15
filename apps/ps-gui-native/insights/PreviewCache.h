#pragma once

#include <cstddef>
#include <cstdint>
#include <limits>
#include <list>
#include <string>
#include <utility>
#include <vector>

namespace omni::insights
{
    // Guide 73 asked the preview to hand its decoded bitmap back the moment the column closed.
    // Doing that literally makes every reopen pay for the file again -- open, WIC decode of a
    // multi-megapixel photo, then the card grows a second time -- which is the stutter people
    // feel when they toggle the column on the same row.  The answer is not to leak the bitmap
    // onto the visual tree; it is a cache with a declared budget: purpose (replay a reopened
    // preview without a decode), key (the SOURCE file identity plus the decode width it was made
    // for), max bytes, MRU eviction, and invalidation by the SOURCE files mtime and size.
    //
    // The ledger below is deliberately free of any UI type: it stores the decoded size next to an
    // opaque value, so the policy is testable without a window, and the owner keeps whatever it
    // caches (a BitmapImage, nothing else) inside the value.

    // 256 px at the worst plausible aspect ratio is a quarter of a megabyte decoded, so a few
    // dozen bitmaps plus the neighbourhood prefetch is the whole budget.  Both numbers are hard
    // bounds: the cache declines an entry that cannot fit rather than growing.
    inline constexpr std::size_t MaxPreviewCacheEntries = 48;
    inline constexpr std::size_t MaxPreviewCacheBytes = 128ull * 1024ull * 1024ull;
    // A decode that has not finished has no reported dimensions, so it is charged this
    // reservation until the real size is known and reconciled.
    inline constexpr std::size_t PreviewCacheReservationBytes = 4ull * 1024ull * 1024ull;
    inline constexpr std::size_t PreviewCacheBytesPerPixel = 4;

    // The key is an internal identity, not a display string: volume-independent prefixes are
    // folded away and ASCII case is dropped because NTFS lookups are case-insensitive.  Non-ASCII
    // segments are left exactly as they are -- case folding them is not what the filesystem does.
    inline std::wstring PreviewCachePathKey(std::wstring const& path)
    {
        static constexpr wchar_t const* ExtendedPrefix = L"\\\\?\\";
        static constexpr wchar_t const* NtPrefix = L"\\??\\";
        std::wstring key = path;
        if (key.rfind(ExtendedPrefix, 0) == 0 || key.rfind(NtPrefix, 0) == 0) {
            key.erase(0, 4);
        }
        for (wchar_t& character : key) {
            if (character >= L'A' && character <= L'Z') {
                character = static_cast<wchar_t>(character - L'A' + L'a');
            }
        }
        return key;
    }

    // (size, mtime) is the invalidation stamp: a preview of a file that has been rewritten must
    // not survive as the old picture, and both fields come from one directory lookup.
    inline std::uint64_t PreviewCacheStamp(std::uint64_t size, std::uint64_t modifiedLow,
        std::uint64_t modifiedHigh)
    {
        std::uint64_t stamp = size;
        stamp = stamp * 1000003ull + modifiedLow;
        stamp = stamp * 1000003ull + modifiedHigh;
        return stamp;
    }

    // The charge for a decoded BGRA surface.  Multiplication happens before any allocation
    // decision, so it is checked; a size that cannot be represented charges zero and is declined
    // by the caller rather than silently under-counted.
    inline std::size_t PreviewDecodedBytes(std::uint32_t width, std::uint32_t height)
    {
        std::uint64_t pixels = static_cast<std::uint64_t>(width);
        pixels = pixels * static_cast<std::uint64_t>(height);
        std::uint64_t bytes = 0;
        if (pixels > (std::numeric_limits<std::size_t>::max)() / PreviewCacheBytesPerPixel) {
            return 0;
        }
        bytes = pixels * PreviewCacheBytesPerPixel;
        if (bytes > (std::numeric_limits<std::size_t>::max)()) {
            return 0;
        }
        return static_cast<std::size_t>(bytes);
    }

    struct PreviewCacheKey
    {
        // The index object the surface belongs to.  A rebuild can hand one path a new object while
        // its size and mtime are unchanged (a repair, a re-parse, a re-rooted volume), and pixels
        // decoded for the old object must not survive that.  Zero is the "identity unknown" form
        // the ledger tests build directly; production callers always pass the hit's objectId.
        std::uint64_t objectId{};
        std::wstring path;
        std::uint64_t stamp{};
        std::uint32_t decodeWidth{};
        // 0 means an image decode; a 1-based page number means a rasterised document page.  Two
        // entries for the same file therefore cannot collide on the same width, which is the
        // exact bug this field exists to prevent: page 2 reopened must not draw page 1's pixels.
        std::uint32_t page{};
        // 0 for the image decoder, PdfRendererVersion for the PDF rasteriser.  Bumping the
        // renderer invalidates every cached page without touching the file's stamp.
        std::uint32_t rendererVersion{};

        bool operator==(PreviewCacheKey const& other) const
        {
            return objectId == other.objectId && path == other.path && stamp == other.stamp
                && decodeWidth == other.decodeWidth && page == other.page
                && rendererVersion == other.rendererVersion;
        }
    };

    template <typename Value>
    class PreviewCache
    {
    public:
        struct Entry
        {
            PreviewCacheKey key;
            std::size_t bytes{};
            Value value{};
        };

        PreviewCache(std::size_t maxBytes, std::size_t maxEntries) :
            maxBytes_(maxBytes), maxEntries_(maxEntries)
        {
        }

        // A hit moves the entry to the front: the row the person is looking at is the row the next
        // reopen will ask for.
        Entry* Find(PreviewCacheKey const& key)
        {
            for (auto it = entries_.begin(); it != entries_.end(); ++it) {
                if (!(it->key == key)) {
                    continue;
                }
                if (it != entries_.begin()) {
                    entries_.splice(entries_.begin(), entries_, it);
                }
                return &entries_.front();
            }
            return nullptr;
        }

        bool Contains(PreviewCacheKey const& key) const
        {
            for (Entry const& entry : entries_) {
                if (entry.key == key) {
                    return true;
                }
            }
            return false;
        }

        // Returns false -- caching nothing -- when the entry alone is over the declared budget.
        // Declining is the honest answer: the caller still displays the bitmap, it just cannot
        // promise to remember it.
        bool Insert(PreviewCacheKey const& key, std::size_t bytes, Value value,
            std::vector<Entry>& evicted)
        {
            if (bytes == 0 || bytes > maxBytes_ || maxEntries_ == 0) {
                return false;
            }
            for (auto it = entries_.begin(); it != entries_.end(); ++it) {
                if (it->key == key) {
                    bytes_ -= it->bytes;
                    entries_.erase(it);
                    break;
                }
            }
            entries_.push_front(Entry{ key, bytes, std::move(value) });
            bytes_ += bytes;
            Evict(evicted);
            return true;
        }

        // Drop one named entry and refund its charge.  Used when the identity a bitmap was cached
        // under turns out to describe a different file than the one being remembered now, which
        // leaves a surface in the ledger that no future lookup can legitimately want.
        bool Erase(PreviewCacheKey const& key)
        {
            for (auto it = entries_.begin(); it != entries_.end(); ++it) {
                if (!(it->key == key)) {
                    continue;
                }
                bytes_ -= it->bytes;
                entries_.erase(it);
                return true;
            }
            return false;
        }

        // Re-charges entries whose size was only a reservation when they went in.  The visitor
        // reads the real dimensions from whatever the owner stores, and answers zero for a value
        // that cannot answer yet.
        template <typename SizeOf>
        void Reconcile(SizeOf&& sizeOf, std::vector<Entry>& evicted)
        {
            for (Entry& entry : entries_) {
                const std::size_t actual = sizeOf(entry);
                if (actual == 0 || actual == entry.bytes) {
                    continue;
                }
                if (actual > entry.bytes) {
                    bytes_ += actual - entry.bytes;
                }
                else {
                    bytes_ -= entry.bytes - actual;
                }
                entry.bytes = actual;
            }
            Evict(evicted);
        }

        void Clear()
        {
            entries_.clear();
            bytes_ = 0;
        }

        std::size_t Bytes() const
        {
            return bytes_;
        }

        std::size_t Count() const
        {
            return entries_.size();
        }

        std::size_t MaxBytes() const
        {
            return maxBytes_;
        }

        std::size_t MaxEntries() const
        {
            return maxEntries_;
        }

        std::list<Entry>& Entries()
        {
            return entries_;
        }

    private:
        // The front entry is never evicted: it is what the person is looking at right now, and a
        // cache that can blank the visible row is worse than one that is a little larger.
        void Evict(std::vector<Entry>& evicted)
        {
            while (entries_.size() > 1 && (bytes_ > maxBytes_ || entries_.size() > maxEntries_)) {
                bytes_ -= entries_.back().bytes;
                evicted.push_back(std::move(entries_.back()));
                entries_.pop_back();
            }
        }

        std::list<Entry> entries_;
        std::size_t maxBytes_{};
        std::size_t maxEntries_{};
        std::size_t bytes_{};
    };
}