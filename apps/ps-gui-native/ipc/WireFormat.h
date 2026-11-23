#pragma once
// The untrusted half of the IPC codec (ADR-IPC-WIRE-002).
//
// Everything declared here parses bytes that came off the pipe, so it is the one place
// where a corrupt or newer peer can reach the GUI.  It lives in a header instead of
// inside SearchClient.cpp for a single reason: tests/LogicProbe.cpp drives it with
// synthetic frames -- truncated payloads, lying counts, wrong variant, trailing bytes,
// zigzag extremes -- which is the only way to execute those branches without a daemon
// and without a window (repo rules 6.6, 8, 11).  Like the rest of the project it
// expects pch.h, and therefore windows.h, to come first.
#include "ipc/SearchClient.h"

#include <cstdint>
#include <cstring>
#include <stdexcept>
#include <string>
#include <vector>

namespace omni::ipc::wire
{
    // One postcard string is a varint length plus UTF-8 bytes.  The decoder refuses
    // anything longer, so a lying 4 GB length can never become an allocation.
    inline constexpr std::uint64_t MaxWireStringBytes = 32767;

    // A saved-search reply is a bounded list.  The store itself refuses more rows than
    // ps_business::MAX_SMART_COLLECTIONS, so the client has to accept that many or a
    // legitimate list would be rejected outright; a peer naming more is malformed
    // rather than merely large.  The REFINE column renders far fewer either way.
    inline constexpr std::uint64_t MaxSavedSearches = 64;

    class ByteWriter
    {
    public:
        void Varint(std::uint64_t value)
        {
            while (value >= 0x80) {
                bytes.push_back(static_cast<std::uint8_t>((value & 0x7F) | 0x80));
                value >>= 7;
            }
            bytes.push_back(static_cast<std::uint8_t>(value));
        }

        void Byte(std::uint8_t value)
        {
            bytes.push_back(value);
        }

        void String(std::wstring const& value)
        {
            std::string utf8 = Utf8(value);
            if (utf8.size() > 32767) {
                throw std::invalid_argument{ "IPC string is too long" };
            }
            Varint(utf8.size());
            bytes.insert(bytes.end(), utf8.begin(), utf8.end());
        }

        void SignedVarint(std::int64_t value)
        {
            const std::uint64_t zigzag = value < 0
                ? (static_cast<std::uint64_t>(-(value + 1)) << 1) | 1
                : static_cast<std::uint64_t>(value) << 1;
            Varint(zigzag);
        }

        void Raw(std::uint8_t const* data, std::size_t count)
        {
            bytes.insert(bytes.end(), data, data + count);
        }

        std::vector<std::uint8_t> const& Bytes() const
        {
            return bytes;
        }

    private:
        static std::string Utf8(std::wstring const& value)
        {
            if (value.empty()) {
                return {};
            }
            const int length = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, value.c_str(),
                static_cast<int>(value.size()), nullptr, 0, nullptr, nullptr);
            if (length <= 0) {
                throw std::invalid_argument{ "IPC string is not valid Unicode" };
            }
            std::string utf8(static_cast<std::size_t>(length), '\0');
            if (WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, value.c_str(),
                static_cast<int>(value.size()), utf8.data(), length, nullptr, nullptr) != length) {
                throw std::invalid_argument{ "Unicode conversion failed" };
            }
            return utf8;
        }

        std::vector<std::uint8_t> bytes;
    };

    class ByteReader
    {
    public:
        explicit ByteReader(std::vector<std::uint8_t> const& input) : input{ input } {}
        // The reader borrows, so it must not be handed a temporary: "ByteReader reader{ Probe(n) }"
        // would compile, outlive the buffer, and read freed memory.  Deleted rather than taken by
        // value, because the whole point of the reader is that decoding adds no copy of the frame.
        ByteReader(std::vector<std::uint8_t>&&) = delete;

        std::uint8_t Byte()
        {
            Require(1);
            return input[offset++];
        }

        std::uint64_t Varint()
        {
            std::uint64_t value = 0;
            for (unsigned shift = 0; shift < 64; shift += 7) {
                std::uint8_t byte = Byte();
                value |= static_cast<std::uint64_t>(byte & 0x7F) << shift;
                if ((byte & 0x80) == 0) {
                    return value;
                }
            }
            throw std::invalid_argument{ "invalid IPC varint" };
        }

        std::int64_t SignedVarint()
        {
            // postcard zigzag: 0 -> 0, -1 -> 1, 1 -> 2, -2 -> 3 ...
            const std::uint64_t zigzag = Varint();
            return static_cast<std::int64_t>((zigzag >> 1) ^ (~(zigzag & 1) + 1));
        }

        double Float()
        {
            Require(8);
            double value = 0;
            std::memcpy(&value, input.data() + offset, sizeof(value));
            offset += 8;
            return value;
        }

        std::wstring String(std::uint64_t maxBytes = MaxWireStringBytes)
        {
            std::uint64_t length = Varint();
            if (length > maxBytes) {
                throw std::invalid_argument{ "IPC string is too long" };
            }
            Require(length);
            // MultiByteToWideChar reports a zero-length input the same way it reports
            // failure: it returns 0. An empty postcard string therefore has to be
            // answered before the conversion is attempted, otherwise every empty
            // field (for example a name-only evidence snippet) throws.
            if (length == 0) {
                return {};
            }
            const int characterCount = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                reinterpret_cast<const char*>(input.data() + offset), static_cast<int>(length),
                nullptr, 0);
            if (characterCount <= 0) {
                throw std::invalid_argument{ "IPC string is not valid UTF-8" };
            }
            std::wstring value(static_cast<std::size_t>(characterCount), L'\0');
            if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                reinterpret_cast<const char*>(input.data() + offset), static_cast<int>(length),
                value.data(), characterCount) != characterCount) {
                throw std::invalid_argument{ "UTF-8 conversion failed" };
            }
            offset += length;
            return value;
        }

        std::uint8_t const* Bytes(std::size_t count)
        {
            Require(count);
            std::uint8_t const* data = input.data() + offset;
            offset += count;
            return data;
        }

        std::size_t Offset() const
        {
            return offset;
        }

        // Additive-trailing decoding (ADR-IPC-WIRE-003): a shorter frame from an
        // older daemon ends cleanly at a known field boundary, while a frame that
        // stops halfway through a field still has to be rejected as truncated.
        std::size_t Remaining() const
        {
            return input.size() - offset;
        }

        bool AtEnd() const
        {
            return offset == input.size();
        }

    private:
        void Require(std::uint64_t count)
        {
            if (count > input.size() - offset) {
                throw std::invalid_argument{ "truncated IPC payload" };
            }
        }

        std::vector<std::uint8_t> const& input;
        std::size_t offset = 0;
    };

    // One messages.rs SearchHit.  Callers must bound the count themselves; the hit
    // itself carries no allocation limit beyond the string bound above.
    // `protocolMinor` gates the v40 trailing `similar` counter.
    SearchResult DecodeHit(ByteReader& reader, std::uint16_t protocolMinor);

    // One messages.rs MatchEvidence after a hit.  Pipe-free so the probe can drive
    // the hard caps without a daemon.  `protocolMinor` is the frame header value
    // that decides whether the v30 trailing section field exists.
    void DecodeEvidence(ByteReader& reader, SearchResult& result, std::uint16_t protocolMinor);

    // Bounded Vec<SearchHit> with no leading generation: the declared count is rejected
    // before the first hit is decoded, so the vector can never grow past maxHits.
    std::vector<SearchResult> DecodeHitVector(
        ByteReader& reader, std::size_t maxHits, wchar_t const* label,
        std::uint16_t protocolMinor);

    // Bounded Vec<SearchHit> read after an already-consumed `generation`.
    std::vector<SearchResult> DecodeHitList(
        ByteReader& reader, std::size_t maxHits, wchar_t const* label,
        std::uint16_t protocolMinor);

    // The reply body shared by every hit-list message: variant index, generation and
    // then a bounded hit list, with no trailing data allowed.  Pipe-free by design so
    // the probe can feed it a byte vector directly.
    std::vector<SearchResult> DecodeHitListPayload(
        std::vector<std::uint8_t> const& payload,
        std::uint64_t expectedVariant,
        std::size_t maxHits,
        wchar_t const* label,
        std::uint16_t protocolMinor);
    // Response::ContentGroupList body, byte for byte: variant index, generation, the
    // echoed 32-byte token, then a bounded hit vector and no trailing data.  The token
    // sits between the generation and the hits, so this payload cannot reuse
    // DecodeHitListPayload.  Pipe-free so the probe can pin the real layout.
    std::vector<SearchResult> DecodeContentGroupPayload(
        std::vector<std::uint8_t> const& payload,
        std::array<std::uint8_t, 32> const& token,
        std::size_t maxHits,
        std::uint16_t protocolMinor);

    // Response::SmartCollectionList body: the variant tag and then a bounded list of
    // persisted query definitions, newest update first, with no trailing data.  The
    // variant and the bound are fixed here rather than passed in, because there is
    // exactly one message with this shape.  Pipe-free by design so the probe can hand
    // it a byte vector directly (repo rules 6.6, 8, 11).
    std::vector<SavedSearch> DecodeSavedSearches(std::vector<std::uint8_t> const& payload);

    // Request::DeleteSmartCollection { id } payload, byte for byte: the variant tag the
    // daemon's postcard mirror assigns to that variant (23) followed by the i64 in postcard
    // signed LEB128.  The server compares the frame type against message_type_of_request, so
    // the tag and the frame type are one contract and both are pinned here.  Encoder only, no
    // pipe, so the probe can assert the bytes without a daemon (repo rules 11, 21).
    std::vector<std::uint8_t> EncodeDeleteSmartCollection(std::int64_t id);

    // The personal-plane write requests (doc 25.1 one-click favourite, doc 25.3 edit the
    // note inside the Inspector).  Like DeleteSmartCollection these pin the postcard variant
    // index and the frame type together: the server refuses a frame whose type does not
    // match message_type_of_request, so a half-updated pair is a hard protocol error rather
    // than a typo.  Encoder only, no pipe, so the probe asserts the bytes without a daemon
    // and without writing anything to a user store (repo rules 11, 21).
    std::vector<std::uint8_t> EncodePutFileFavorite(std::wstring const& path, bool favorite);
    std::vector<std::uint8_t> EncodePutFileNote(std::wstring const& path,
        std::wstring const& title, std::wstring const& body);
    std::vector<std::uint8_t> EncodeDeleteFileNote(std::wstring const& path);    // ---- one request, one encoder (audit P1-09) -----------------------------------
    //
    // EncodeRequestFrameDecls is the marker that lets the probe harness tell this
    // block apart from the decoders above.  Everything declared here is the complete
    // wire shape of one crates/ps-ipc `Request` variant: the postcard variant tag
    // followed by the fields in the order messages.rs declares them.  Like the four
    // encoders above they are declared in this header, not hidden inside
    // SearchClient.cpp, so tests/LogicProbe.cpp case `protocol` can compare every
    // byte with crates/ps-ipc/tests/fixtures/wire/requests.txt -- frames the Rust
    // test wire_golden.rs produced with the real postcard serializer.  SearchClient
    // calls exactly these functions, so the GUI cannot send a frame the probe has
    // not compared with the backend (repo rules 11, 21).

    // The 22-byte PSIP frame: magic, protocol version, message type, request id,
    // payload length, payload.  The golden frames pin the request id column to zero
    // because the client owns that field.
    std::vector<std::uint8_t> BuildFrame(std::uint16_t messageType, std::uint64_t requestId,
        std::vector<std::uint8_t> const& payload);

    // The client_version Request::Ping carries.  A constant rather than an
    // argument: crates/ps-ipc/tests/fixtures/wire/requests.txt pins the exact
    // bytes of that frame, and tests/LogicProbe.cpp drives it through the public
    // SearchClient method, so a caller-chosen string would make the golden
    // unmatchable.
    inline constexpr wchar_t const* PingClientVersion = L"omnirepere-gui";

    // Zero-field requests: the payload is the variant tag and nothing else.
    std::vector<std::uint8_t> EncodePing();
    std::vector<std::uint8_t> EncodeShutdown();
    std::vector<std::uint8_t> EncodeListRoots();
    std::vector<std::uint8_t> EncodeIndexStatus();
    std::vector<std::uint8_t> EncodeCapabilities();
    std::vector<std::uint8_t> EncodeClearPreviewCache();
    std::vector<std::uint8_t> EncodeModelStatus();
    std::vector<std::uint8_t> EncodeListCollections();
    std::vector<std::uint8_t> EncodeListSmartCollections();

    // Settings plane.
    std::vector<std::uint8_t> EncodeGetSetting(std::wstring const& key);
    std::vector<std::uint8_t> EncodePutSetting(std::wstring const& key, std::wstring const& value);
    std::vector<std::uint8_t> EncodeDeleteSetting(std::wstring const& key);

    // Root plane.  RemoveRoot/SetRoot carry an i64 row id in postcard signed LEB128.
    std::vector<std::uint8_t> EncodeAddRoot(std::wstring const& root, std::wstring const& label);
    std::vector<std::uint8_t> EncodeRemoveRoot(std::int64_t rootId);
    std::vector<std::uint8_t> EncodeSetRoot(std::int64_t rootId, bool enabled);

    // Request::IndexControl { action } -- IndexAction is itself a postcard enum, so
    // the action tag precedes its own argument.  These spellings are the whole
    // surface this GUI uses, including the runtime analysis-lane policy that the
    // Advanced settings pane edits.
    std::vector<std::uint8_t> EncodeIndexControlAction(std::uint64_t action);
    std::vector<std::uint8_t> EncodeIndexControlRoot(std::uint64_t action, std::int64_t rootId);
    std::vector<std::uint8_t> EncodeIndexControlFlag(std::uint64_t action, bool value);
    std::vector<std::uint8_t> EncodeIndexControlMode(std::uint64_t modeTag);
    std::vector<std::uint8_t> EncodeIndexControlExcludeDirs(
        std::vector<std::wstring> const& directories);
    std::vector<std::uint8_t> EncodeIndexControlAnalysisLanes(
        bool l2, bool l2Clip, bool videoFrames,
        std::uint64_t videoAsrSeconds, bool concepts);

    // MSG_CANCEL_SEARCH is addressed by the request id of a live search.
    std::vector<std::uint8_t> EncodeCancelSearch(std::uint64_t requestId);

    // Single-path requests.
    std::vector<std::uint8_t> EncodeGetFileNote(std::wstring const& path);
    std::vector<std::uint8_t> EncodeGetFileFavorite(std::wstring const& path);
    std::vector<std::uint8_t> EncodeGetFileTags(std::wstring const& path);
    std::vector<std::uint8_t> EncodePhotoPreview(std::wstring const& path);

    // Personal plane writes (doc 25.1/25.3).
    std::vector<std::uint8_t> EncodePutFileTag(std::wstring const& path, std::wstring const& tag);
    std::vector<std::uint8_t> EncodeDeleteFileTag(std::wstring const& path, std::wstring const& tag);
    std::vector<std::uint8_t> EncodeGetFileCollections(std::wstring const& path);
    std::vector<std::uint8_t> EncodeCollectionMembership(std::uint64_t variant,
        std::int64_t collectionId, std::wstring const& path);
    std::vector<std::uint8_t> EncodeCreateCollection(std::wstring const& title,
        std::wstring const& description);

    // Saved searches.  The request carries five Option<String> tails; this GUI owns
    // filter and view, and leaves type_filter/builder/builder_expr None.
    std::vector<std::uint8_t> EncodePutSmartCollection(std::wstring const& title,
        std::wstring const& query, std::wstring const& filter, std::wstring const& view);

    // Insight queries.  Duplicates/SimilarTo/PhotoSimilar/VideoSimilar are one
    // postcard shape with four variant tags, so they share one encoder; top_k is
    // clamped inside it so the frame and the probe see the same value.
    std::vector<std::uint8_t> EncodeNeighbourRequest(std::uint64_t variant, std::uint64_t rootId,
        std::uint64_t objectId, std::size_t topK);
    std::vector<std::uint8_t> EncodeTimeNeighbors(std::uint64_t rootId, std::uint64_t objectId,
        std::int64_t windowMs, std::size_t topK);
    std::vector<std::uint8_t> EncodeContentGroup(std::array<std::uint8_t, 32> const& token,
        std::size_t topK);
    std::vector<std::uint8_t> EncodeHierarchyDirs(std::wstring const& query, std::size_t topK);

    // The two query requests.  Validation stays with SearchClient; the encoders own
    // the byte order, including the shared WriteSearchFilters plan.
    std::vector<std::uint8_t> EncodeSearchFiltered(SearchRequest const& request);
    std::vector<std::uint8_t> EncodeStreamSearchFiltered(SearchRequest const& request);
}
