#include "pch.h"
#include "SearchClient.h"
#include "ipc/WireFormat.h"
#include "ipc/ProtocolContract.h"
#include "../StagingEnvironment.h"
#include <algorithm>
#include <chrono>
#include <cstring>
#include <limits>
#include <stdexcept>

namespace omni::ipc
{
    // Named (rather than anonymous) so tests/LogicProbe.cpp can drive the codec with
    // synthetic frames: truncation, lying counts, wrong variant, trailing bytes and
    // zigzag extremes are all reachable without a daemon (repo rules 6.6 / 8).  The
    // numbers themselves are in ipc/ProtocolContract.h so the same probe can compare
    // them against the golden table generated from crates/ps-ipc (P1-09).
    namespace wire
    {

        // Decode-side hard bounds.  The Inspector renders far fewer rows, so these
        // only exist to stop a corrupt or newer peer from driving allocation.
        inline constexpr std::size_t MaxInsightHits = 64;

        inline constexpr std::size_t MaxHierarchyRows = 64;

        inline constexpr std::size_t MaxTags = 64;

        // messages.rs MAX_DOWNLOAD_IDS / MAX_MIRROR_TEMPLATE_LEN. The daemon
        // re-checks both; the duplicate copies here are so a request that could
        // never be accepted is refused before the pipe is opened. Bounds shared
        // with the protocol probe (rows / id length / message length) live in
        // ipc/ProtocolContract.h so there is exactly one definition.
        inline constexpr std::size_t MaxDownloadIds = 32;
        inline constexpr std::size_t MaxMirrorTemplateBytes = 512;

        // A file note is user prose, so it is allowed to be larger than a search
        // term, but it is still bounded well below the frame limit.
        inline constexpr std::uint64_t MaxNoteBodyBytes = 1u << 20;

        inline constexpr std::uint32_t PipeTimeoutMs = 10000;

        // interprocess keeps exactly one listening pipe instance and creates the
        // replacement only after the previous accept() has returned, so CreateFileW
        // can transiently answer ERROR_PIPE_BUSY / ERROR_FILE_NOT_FOUND.  A small
        // bounded budget absorbs that window; the worst case stall is
        // PipeConnectAttempts * PipeConnectStepMs, far below PipeTimeoutMs
        // (AGENTS.md 1: bounded retries).
        inline constexpr std::uint32_t PipeConnectAttempts = 16;

        inline constexpr std::uint32_t PipeConnectStepMs = 8;

        using Clock = std::chrono::steady_clock;
        using Deadline = Clock::time_point;

        Deadline DeadlineAfter(std::chrono::milliseconds timeout)
        {
            const Clock::time_point now = Clock::now();
            return timeout.count() <= 0 ? now : now + timeout;
        }

        // Absolute millisecond budget left for one WaitForSingleObject.  Zero means the
        // request is already late and no further blocking I/O may start.
        DWORD RemainingMillis(Deadline deadline)
        {
            const Clock::time_point now = Clock::now();
            if (now >= deadline) {
                return 0;
            }
            const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
                deadline - now).count();
            if (remaining <= 0) {
                return 1;
            }
            constexpr auto limit = static_cast<std::chrono::milliseconds::rep>(
                std::numeric_limits<DWORD>::max() - 1);
            return static_cast<DWORD>(remaining > limit ? limit : remaining);
        }

        bool IsTransientConnectError(DWORD error)
        {
            // ERROR_ACCESS_DENIED or a malformed name are permanent: retrying those
            // would only hide a real configuration fault behind a delay.
            return error == ERROR_PIPE_BUSY
                || error == ERROR_FILE_NOT_FOUND
                || error == ERROR_SHARING_VIOLATION;
        }

        std::wstring Endpoint()
        {
            // The process environment wins; a staged install also has staging.env beside
            // the executable, so a direct double-click still reaches the staged pipe even
            // when the launcher was not started through staging-env.ps1.
            std::wstring endpoint = omni::gui::StagingValue(L"PS_GUI_ENDPOINT");
            if (endpoint.empty()) {
                return L"\\\\.\\pipe\\personal-searchd.sock";
            }
            return endpoint;
        }

        std::wstring Utf16(std::string const& value)
        {
            if (value.empty()) {
                return {};
            }
            if (value.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
                throw std::invalid_argument{ "IPC string is too long" };
            }
            const int characterCount = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                value.data(), static_cast<int>(value.size()), nullptr, 0);
            if (characterCount <= 0) {
                throw std::invalid_argument{ "IPC string is not valid UTF-8" };
            }
            std::wstring result(static_cast<std::size_t>(characterCount), L'\0');
            if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.data(),
                static_cast<int>(value.size()), result.data(), characterCount) != characterCount) {
                throw std::invalid_argument{ "Unicode conversion failed" };
            }
            return result;
        }

        std::string Utf8(std::wstring const& value)
        {
            if (value.empty()) {
                return {};
            }
            if (value.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
                throw std::invalid_argument{ "IPC string is too long" };
            }
            const int byteCount = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, value.data(),
                static_cast<int>(value.size()), nullptr, 0, nullptr, nullptr);
            if (byteCount <= 0) {
                throw std::invalid_argument{ "IPC string is not valid Unicode" };
            }
            std::string result(static_cast<std::size_t>(byteCount), '\0');
            if (WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, value.data(), static_cast<int>(value.size()),
                result.data(), byteCount, nullptr, nullptr) != byteCount) {
                throw std::invalid_argument{ "Unicode conversion failed" };
            }
            return result;
        }

        // Byte length of the UTF-8 projection, which is the unit the daemon measures.
        // Unpaired surrogates are rejected exactly like the frame writer rejects them, so
        // a value that could never be written is refused before a request is started.
        // Callers are the GUI edit boxes, whose own caps are far below INT_MAX code units.
        std::size_t Utf8ByteLength(std::wstring const& value)
        {
            if (value.empty()) {
                return 0;
            }
            if (value.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
                throw std::invalid_argument{ "IPC string is too long" };
            }
            const int byteCount = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS,
                value.data(), static_cast<int>(value.size()), nullptr, 0, nullptr, nullptr);
            if (byteCount <= 0) {
                throw std::invalid_argument{ "IPC string is not valid Unicode" };
            }
            return static_cast<std::size_t>(byteCount);
        }

        std::wstring FailureMessage(std::exception const& error)
        {
            const std::string raw{ error.what() };
            if (raw.empty()) {
                return L"IPC request failed";
            }
            try {
                return Utf16(raw);
            }
            catch (const std::exception&) {
                // Reporting must never fail. Returning an empty string here would turn
                // a hard decode error into a silent empty search result.
                return L"IPC response could not be decoded";
            }
        }

        std::atomic<std::uint64_t> RequestSequence{ 1 };

        class EventHandle
        {
        public:
            explicit EventHandle(HANDLE value) noexcept
                : handle{ value }
            {
            }

            ~EventHandle()
            {
                if (handle != nullptr) {
                    CloseHandle(handle);
                }
            }

            EventHandle(EventHandle const&) = delete;
            EventHandle& operator=(EventHandle const&) = delete;

        private:
            HANDLE handle = nullptr;
        };

        class Pipe
        {
        public:
            Pipe()
                : Pipe{ Endpoint(), DeadlineAfter(std::chrono::milliseconds{ PipeTimeoutMs }) }
            {
            }

            explicit Pipe(std::wstring const& endpoint, Deadline deadline)
            {
                for (std::uint32_t attempt = 0; attempt < PipeConnectAttempts; ++attempt) {
                    const DWORD remaining = RemainingMillis(deadline);
                    if (remaining == 0) {
                        break;
                    }
                    handle = CreateFileW(endpoint.c_str(), GENERIC_READ | GENERIC_WRITE,
                        0, nullptr, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, nullptr);
                    if (handle != INVALID_HANDLE_VALUE) {
                        DWORD mode = PIPE_READMODE_BYTE;
                        if (SetNamedPipeHandleState(handle, &mode, nullptr, nullptr)) {
                            return;
                        }
                        Close();
                        break;
                    }
                    const DWORD error = GetLastError();
                    if (!IsTransientConnectError(error)) {
                        break;
                    }
                    // WaitNamedPipeW returns the moment an instance is free, which is
                    // exactly the ERROR_PIPE_BUSY window.  ERROR_FILE_NOT_FOUND means
                    // no instance exists yet at all, so only a sleep helps.
                    if (error == ERROR_PIPE_BUSY) {
                        WaitNamedPipeW(endpoint.c_str(),
                            std::min<DWORD>(PipeConnectStepMs, remaining));
                    } else {
                        Sleep(std::min<DWORD>(PipeConnectStepMs, remaining));
                    }
                }
                throw std::runtime_error{ "daemon is unavailable" };
            }

            ~Pipe()
            {
                Close();
            }

            Pipe(Pipe const&) = delete;
            Pipe& operator=(Pipe const&) = delete;

            void Read(std::uint8_t* destination, std::size_t count, Deadline deadline)
            {
                while (count > 0) {
                    const DWORD remaining = RemainingMillis(deadline);
                    if (remaining == 0) {
                        throw std::runtime_error{ "IPC read timed out" };
                    }
                    HANDLE completionEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                    if (!completionEvent) {
                        throw std::runtime_error{ "IPC synchronization failed" };
                    }
                    EventHandle eventGuard{ completionEvent };
                    OVERLAPPED overlapped{};
                    overlapped.hEvent = completionEvent;
                    DWORD bytesToRead = static_cast<DWORD>(std::min<std::uint64_t>(count, 64 * 1024));
                    BOOL started = ReadFile(handle, destination, bytesToRead, nullptr, &overlapped);
                    if (!started && GetLastError() != ERROR_IO_PENDING) {
                        throw std::runtime_error{ "IPC read failed" };
                    }
                    DWORD read = 0;
                    const DWORD wait = WaitForSingleObject(overlapped.hEvent, remaining);
                    if (wait != WAIT_OBJECT_0 || !GetOverlappedResult(handle, &overlapped, &read, FALSE)) {
                        CancelIoEx(handle, &overlapped);
                        // CancelIoEx only requests cancellation.  Retrieve the terminal
                        // result while the OVERLAPPED and its event remain valid.
                        GetOverlappedResult(handle, &overlapped, &read, TRUE);
                        throw std::runtime_error{ wait == WAIT_TIMEOUT ? "IPC read timed out" : "IPC read failed" };
                    }
                    if (read == 0) {
                        throw std::runtime_error{ "daemon closed the connection" };
                    }
                    destination += read;
                    count -= read;
                }
            }

            void Write(std::vector<std::uint8_t> const& source, Deadline deadline)
            {
                std::size_t offset = 0;
                while (offset < source.size()) {
                    const DWORD remaining = RemainingMillis(deadline);
                    if (remaining == 0) {
                        throw std::runtime_error{ "IPC write timed out" };
                    }
                    HANDLE completionEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                    if (!completionEvent) {
                        throw std::runtime_error{ "IPC synchronization failed" };
                    }
                    EventHandle eventGuard{ completionEvent };
                    OVERLAPPED overlapped{};
                    overlapped.hEvent = completionEvent;
                    DWORD bytesToWrite = static_cast<DWORD>(std::min<std::uint64_t>(source.size() - offset, 64 * 1024));
                    BOOL started = WriteFile(handle, source.data() + offset, bytesToWrite, nullptr, &overlapped);
                    if (!started && GetLastError() != ERROR_IO_PENDING) {
                        throw std::runtime_error{ "IPC write failed" };
                    }
                    DWORD written = 0;
                    const DWORD wait = WaitForSingleObject(overlapped.hEvent, remaining);
                    if (wait != WAIT_OBJECT_0 || !GetOverlappedResult(handle, &overlapped, &written, FALSE)) {
                        CancelIoEx(handle, &overlapped);
                        // Cancellation is asynchronous; keep the OVERLAPPED alive until its
                        // completion has been retrieved.
                        GetOverlappedResult(handle, &overlapped, &written, TRUE);
                        throw std::runtime_error{ wait == WAIT_TIMEOUT ? "IPC write timed out" : "IPC write failed" };
                    }
                    if (written == 0) {
                        throw std::runtime_error{ "daemon did not accept the request" };
                    }
                    offset += written;
                }
            }

        private:
            void Close()
            {
                if (handle != INVALID_HANDLE_VALUE) {
                    CloseHandle(handle);
                    handle = INVALID_HANDLE_VALUE;
                }
            }

            HANDLE handle = INVALID_HANDLE_VALUE;
        };

        /// One cached connection per calling thread.
        ///
        /// The daemon serves every framed request on a single connection until the
        /// client hangs up (ps-ipc `handle_stream` loops on `read_frame`), whereas a
        /// fresh CreateFileW costs a pipe-instance handshake plus a daemon-side
        /// thread spawn - measured 1.5-2.5ms even for a reply that is one stat()
        /// plus 256 bytes.  Reusing one handle per thread turns a request back into
        /// a pure write+read, which is what makes hover preview feel instant.
        ///
        /// Correctness: each thread owns its handle exclusively and every request is
        /// strictly synchronous (write one frame, read that frame's reply, and every
        /// reply id is compared against the request id), so there is no frame
        /// interleaving to guard against.  A transport failure discards the cached
        /// handle because the stream position is then unknown; keeping it would
        /// desynchronise the next request on this thread.
        class PooledPipe
        {
        public:
            PooledPipe()
                : PooledPipe{ DeadlineAfter(std::chrono::milliseconds{ PipeTimeoutMs }) }
            {
            }

            explicit PooledPipe(Deadline deadline)
            {
                slot = &Slot();
                if (!*slot) {
                    *slot = std::make_unique<Pipe>(Endpoint(), deadline);
                }
                pipe = slot->get();
            }

            ~PooledPipe()
            {
                if (slot && *slot && !alive) {
                    slot->reset();
                }
            }

            PooledPipe(PooledPipe const&) = delete;
            PooledPipe& operator=(PooledPipe const&) = delete;

            Pipe& operator*() const { return *pipe; }

            Pipe* operator->() const { return pipe; }

            /// Drops the cached handle.  Only transport failures call this; a reply
            /// the GUI legitimately refuses still sits on a frame boundary and stays
            /// reusable.
            void Discard()
            {
                alive = false;
                pipe = nullptr;
                if (slot) {
                    slot->reset();
                }
            }

        private:
            static std::unique_ptr<Pipe>& Slot()
            {
                thread_local std::unique_ptr<Pipe> slot;
                return slot;
            }

            std::unique_ptr<Pipe>* slot = nullptr;
            Pipe* pipe = nullptr;
            bool alive = true;
        };

        // The frame codec below owns the header layout; declared here so the pooled
        // transport can validate the declared length before it allocates.
        void ReadHeader(Pipe& pipe, std::uint16_t& messageType, std::uint64_t& requestId,
            std::uint32_t& payloadLength, std::uint16_t& protocolMinor, Deadline deadline);

        void Transmit(PooledPipe& pipe, std::vector<std::uint8_t> const& frame, Deadline deadline)
        {
            try {
                pipe->Write(frame, deadline);
            }
            catch (...) {
                pipe.Discard();
                throw;
            }
        }

        /// Reads exactly one reply frame into `payload`.  Allocation stays bounded by
        /// the length check inside ReadHeader (<= MaxPayloadLength) and only a
        /// transport failure poisons the connection: protocol validation runs after
        /// the whole frame has been consumed, so refusing a bad reply costs no
        /// reconnect.
        void ReceiveFrame(PooledPipe& pipe, std::uint16_t& messageType,
            std::uint64_t& requestId, std::vector<std::uint8_t>& payload,
            std::uint16_t& protocolMinor, Deadline deadline)
        {
            try {
                std::uint32_t payloadLength = 0;
                ReadHeader(*pipe, messageType, requestId, payloadLength, protocolMinor, deadline);
                payload.resize(payloadLength);
                pipe->Read(payload.data(), payload.size(), deadline);
            }
            catch (...) {
                pipe.Discard();
                throw;
            }
        }

        std::vector<std::uint8_t> EncodeSearchFiltered(SearchRequest const& request)
        {
            if (request.query.empty() || request.query.size() > MaxQueryLength) {
                throw std::invalid_argument{ "search query length is invalid" };
            }
            if (request.topK == 0 || request.topK > MaxTopK) {
                throw std::invalid_argument{ "search result limit is invalid" };
            }
            ByteWriter writer;
            writer.Varint(RequestSearchFiltered);
            writer.String(request.query);
            writer.Varint(request.topK);
            // The shared plan replaced a hand-rolled copy that silently dropped
            // modifiedAfterMs, so the non-streaming request now carries the same filters
            // as the streaming one.
            WriteSearchFilters(writer, request.filters);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeStreamSearchFiltered(SearchRequest const& request)
        {
            if (request.query.empty() || request.query.size() > MaxQueryLength) {
                throw std::invalid_argument{ "search query length is invalid" };
            }
            if (request.topK == 0 || request.topK > MaxTopK) {
                throw std::invalid_argument{ "search result limit is invalid" };
            }

            ByteWriter writer;
            // Request::StreamSearchFilteredOptions postcard variant index (64).
            // The frame header carries MSG_STREAM_SEARCH_FILTERED_OPTIONS (96);
            // the payload starts with the enum discriminant, which lives in a
            // different numbering space (ADR-IPC-WIRE-002). Using the message
            // type here made the daemon reject every streaming query.
            writer.Varint(RequestStreamSearchFilteredOptions);
            writer.String(request.query);
            writer.Varint(request.topK);
            WriteSearchFilters(writer, request.filters);
            writer.Varint(request.options.fuzzy ? 1 : 0);
            writer.Varint(request.options.semantic ? 1 : 0);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeSearchPageOptions(SearchRequest const& request,
            std::uint64_t cursor)
        {
            if (request.query.empty() || request.query.size() > MaxQueryLength) {
                throw std::invalid_argument{ "search query length is invalid" };
            }
            if (request.topK == 0 || request.topK > MaxTopK) {
                throw std::invalid_argument{ "search result limit is invalid" };
            }
            // The backend rejects cursor >= MAX_TOP_K because the ranking it
            // slices is itself capped there; refuse it before the pipe opens.
            if (cursor >= MaxTopK) {
                throw std::invalid_argument{ "search cursor is invalid" };
            }
            ByteWriter writer;
            writer.Varint(RequestSearchPageOptions);
            writer.String(request.query);
            writer.Varint(request.topK);
            WriteSearchFilters(writer, request.filters);
            writer.Varint(cursor);
            writer.Varint(request.options.fuzzy ? 1 : 0);
            writer.Varint(request.options.semantic ? 1 : 0);
            return writer.Bytes();
        }

        void ReadHeader(Pipe& pipe, std::uint16_t& messageType, std::uint64_t& requestId,
            std::uint32_t& payloadLength, std::uint16_t& protocolMinor, Deadline deadline)
        {
            std::array<std::uint8_t, HeaderLength> header{};
            pipe.Read(header.data(), header.size(), deadline);
            if (header[0] != 'P' || header[1] != 'S' || header[2] != 'I' || header[3] != 'P') {
                throw std::runtime_error{ "invalid IPC frame" };
            }
            std::uint16_t major = static_cast<std::uint16_t>(header[4]) | static_cast<std::uint16_t>(header[5]) << 8;
            if (major != ProtocolMajor) {
                throw std::runtime_error{ "unsupported IPC protocol" };
            }
            // The minor is additive-only, so a peer may legitimately be older.
            // Payload decoders use it to decide whether a trailing field exists
            // (postcard is not self-describing); it is never used to reject.
            protocolMinor = static_cast<std::uint16_t>(header[6])
                | static_cast<std::uint16_t>(header[7]) << 8;
            messageType = static_cast<std::uint16_t>(header[8]) | static_cast<std::uint16_t>(header[9]) << 8;
            requestId = 0;
            for (unsigned index = 0; index < 8; ++index) {
                requestId |= static_cast<std::uint64_t>(header[10 + index]) << (8 * index);
            }
            payloadLength = static_cast<std::uint32_t>(header[18]) | static_cast<std::uint32_t>(header[19]) << 8
                | static_cast<std::uint32_t>(header[20]) << 16 | static_cast<std::uint32_t>(header[21]) << 24;
            if (payloadLength > MaxPayloadLength) {
                throw std::runtime_error{ "IPC payload is too large" };
            }
        }

        std::vector<std::uint8_t> BuildFrame(std::uint16_t messageType, std::uint64_t requestId,
            std::vector<std::uint8_t> const& payload)
        {
            std::vector<std::uint8_t> frame;
            frame.reserve(payload.size() + HeaderLength);
            frame.insert(frame.end(), { 'P', 'S', 'I', 'P' });
            frame.push_back(ProtocolMajor & 0xFF);
            frame.push_back((ProtocolMajor >> 8) & 0xFF);
            frame.push_back(ProtocolMinor & 0xFF);
            frame.push_back((ProtocolMinor >> 8) & 0xFF);
            frame.push_back(messageType & 0xFF);
            frame.push_back((messageType >> 8) & 0xFF);
            for (unsigned index = 0; index < 8; ++index) {
                frame.push_back((requestId >> (8 * index)) & 0xFF);
            }
            const std::uint32_t payloadLength = static_cast<std::uint32_t>(payload.size());
            frame.push_back(payloadLength & 0xFF);
            frame.push_back((payloadLength >> 8) & 0xFF);
            frame.push_back((payloadLength >> 16) & 0xFF);
            frame.push_back((payloadLength >> 24) & 0xFF);
            frame.insert(frame.end(), payload.begin(), payload.end());
            return frame;
        }

        bool IsAllowedControlReply(std::uint16_t messageType)
        {
            constexpr std::uint16_t allowed[] = {
                AckMessageType, RootListMessageType, IndexInfoMessageType, SettingMessageType,
                CapabilitiesListMessageType, DuplicateListMessageType, SimilarListMessageType,
                PhotoSimilarListMessageType, VideoSimilarListMessageType, PreviewPathMessageType,
                DocumentPreviewReplyMessageType,
                ReanalyzeObjectReplyMessageType,
                ContentGroupListMessageType, HierarchyDirListMessageType,
                NoteReplyMessageType, FileNoteReplyMessageType, ModelStatusReplyMessageType,
                ModelDownloadStatusReplyMessageType,
                FileFavoriteReplyMessageType, FileTagsReplyMessageType,
                SmartCollectionListMessageType,
                // Tag and collection replies (doc 25.2/68): the three frame types the personal
                // plane answers with besides Ack.  Without them RequestControl refuses a reply
                // the daemon produced legitimately.
                CollectionListMessageType, CollectionStoredMessageType,
                FileCollectionsListMessageType,
                // Lifecycle frames.  Pong answers the settings lamp's Ping and Bye answers
                // Shutdown; without them RequestControl rejects a reply the daemon produced
                // legitimately and the lamp would read red against a healthy service.
                PongMessageType, ByeMessageType,
            };
            for (std::uint16_t candidate : allowed) {
                if (candidate == messageType) {
                    return true;
                }
            }
            return false;
        }

        struct ControlReply
        {
            std::uint16_t messageType{};
            std::vector<std::uint8_t> payload;
            // Minor of the frame the daemon actually sent.  Decoders gate
            // additive fields on this floor rather than on ProtocolMinor, so
            // an older plane is decoded with its own contract.
            std::uint16_t protocolMinor{};
        };

        // hangUp drops the thread's pooled connection once the reply is in hand.
        // Only Shutdown sets it: the server closes its listener right after Bye, so a
        // pooled handle to a dead plane must not survive for the next request to reuse.
        ControlReply RequestControl(std::uint16_t requestType, std::vector<std::uint8_t> const& payload,
            bool hangUp = false,
            std::chrono::milliseconds timeout = std::chrono::milliseconds{ DefaultControlTimeoutMs },
            std::function<void(std::uint64_t)> const& onSent = {})
        {
            const Deadline deadline = DeadlineAfter(timeout);
            const std::uint64_t requestId = RequestSequence.fetch_add(1, std::memory_order_relaxed);
            PooledPipe pipe{ deadline };
            Transmit(pipe, BuildFrame(requestType, requestId, payload), deadline);
            // KI-2026-11-14-05: the preview deadline has to be armed from the
            // moment the frame leaves, not from the reply.  Bounding a daemon
            // that never answers is exactly the case this exists for, and the
            // request id is only knowable here.
            if (onSent) {
                onSent(requestId);
            }
            std::uint16_t messageType = 0;
            std::uint64_t replyId = 0;
            std::vector<std::uint8_t> response;
            std::uint16_t protocolMinor = 0;
            ReceiveFrame(pipe, messageType, replyId, response, protocolMinor, deadline);
            if (replyId != requestId) {
                throw std::runtime_error{ "stale IPC response" };
            }
            if (messageType == ErrorMessageType) {
                ByteReader reader{ response };
                if (reader.Varint() != ResponseError) {
                    throw std::runtime_error{ "unexpected IPC error response" };
                }
                throw std::runtime_error{ Utf8(reader.String()) };
            }
            if (!IsAllowedControlReply(messageType)) {
                throw std::runtime_error{ "unexpected IPC control response" };
            }
            if (hangUp) {
                pipe.Discard();
            }
            return ControlReply{ messageType, std::move(response), protocolMinor };
        }

        SearchResult DecodeHit(ByteReader& reader, std::uint16_t protocolMinor)
        {
            SearchResult result;
            result.objectId = reader.Varint();
            result.score = reader.Float();
            result.kind = reader.String();
            result.name = reader.String();
            result.path = reader.String();
            result.duplicates = static_cast<std::uint16_t>(reader.Varint());
            if (reader.Byte() != 0) {
                std::array<std::uint8_t, 32> token{};
                std::memcpy(token.data(), reader.Bytes(32), token.size());
                result.groupToken = token;
            }
            const std::uint64_t sampleCount = reader.Varint();
            if (sampleCount > MaxDuplicateSamplesPerHit) {
                throw std::runtime_error{ "IPC hit exceeds duplicate sample limit" };
            }
            result.duplicateSamples.reserve(static_cast<std::size_t>(sampleCount));
            for (std::uint64_t index = 0; index < sampleCount; ++index) {
                GroupSample sample;
                sample.objectId = reader.Varint();
                sample.name = reader.String();
                sample.path = reader.String();
                result.duplicateSamples.push_back(std::move(sample));
            }
            if (reader.Byte() != 0) {
                result.indexedSize = reader.Varint();
            }
            if (reader.Byte() != 0) {
                result.indexedMtimeMs = reader.Varint();
            }
            if (protocolMinor >= TextSpanEvidenceMinor) {
                const std::uint64_t similar = reader.Varint();
                if (similar > std::numeric_limits<std::uint16_t>::max()) {
                    throw std::invalid_argument{ "IPC hit similar count is invalid" };
                }
                result.similar = static_cast<std::uint16_t>(similar);
            }
            return result;
        }

        // Mirrors messages.rs SCENES_PER_EVIDENCE_MAX.  A corrupt or newer
        // peer cannot drive per-hit decoding through arbitrary scene counts.
        constexpr std::size_t MaxDecodedScenes = 16;

        // Mirrors messages.rs HIGHLIGHT_SPANS_PER_EVIDENCE_MAX.  The engine
        // already caps the vector, but a corrupt peer must not be able to grow
        // the per-hit span list without bound.
        constexpr std::size_t MaxDecodedHighlightSpans = 32;

        // protocolMinor comes from the frame header: postcard is not
        // self-describing, so only a peer that declared v30 may be asked for
        // the trailing MatchEvidence.section field. A v29 daemon's evidence
        // row ends after `slide`, and reading a presence byte past that point
        // would either throw or consume the next hit's bytes.
        void DecodeEvidence(ByteReader& reader, SearchResult& result, std::uint16_t protocolMinor)
        {
            if (reader.Byte() == 0) {
                return;
            }
            std::wstring kind = reader.String();
            result.evidenceSnippet = reader.String();
            result.extraMatches = static_cast<std::uint16_t>(reader.Varint());
            if (reader.Byte() != 0) {
                result.bestTimestampSeconds = static_cast<std::uint32_t>(reader.Varint());
            }
            // The engine caps scenes at SCENES_PER_EVIDENCE_MAX, but a corrupt or
            const std::uint64_t sceneCount = reader.Varint();
            if (sceneCount > MaxDecodedScenes) {
                throw std::runtime_error{ "IPC hit evidence exceeds scene limit" };
            }
            for (std::uint64_t index = 0; index < sceneCount; ++index) {
                SceneHit scene;
                scene.startSeconds = static_cast<std::uint32_t>(reader.Varint());
                scene.label = reader.String();
                scene.text = reader.String();
                if (result.scenes.size() < MaxDecodedScenes) {
                    result.scenes.push_back(std::move(scene));
                }
            }
            if (reader.Byte() != 0) {
                result.page = static_cast<std::uint32_t>(reader.Varint());
            }
            if (reader.Byte() != 0) {
                const std::uint64_t slide = reader.Varint();
                if (slide == 0 || slide > std::numeric_limits<std::uint32_t>::max()) {
                    throw std::invalid_argument{ "invalid IPC slide number" };
                }
                result.slide = static_cast<std::uint32_t>(slide);
            }
            if (protocolMinor >= SectionEvidenceMinor) {
                if (reader.Byte() != 0) {
                    // The label is forwarded verbatim as a PreviewLocator
                    // section, so it is held to the same byte bound the daemon
                    // enforces on the way out. An empty label would produce a
                    // locator the daemon rejects, so it is refused here.
                    std::wstring section = reader.String(MaxPreviewSectionLength);
                    if (section.empty()) {
                        throw std::invalid_argument{ "invalid IPC evidence section" };
                    }
                    result.section = std::move(section);
                }
            }
            if (protocolMinor >= TextSpanEvidenceMinor) {
                const std::uint64_t spanCount = reader.Varint();
                if (spanCount > MaxDecodedHighlightSpans) {
                    throw std::runtime_error{ "IPC hit evidence exceeds span limit" };
                }
                result.highlightSpans.reserve(static_cast<std::size_t>(spanCount));
                for (std::uint64_t index = 0; index < spanCount; ++index) {
                    const std::uint64_t start = reader.Varint();
                    const std::uint64_t end = reader.Varint();
                    if (start >= end || end > std::numeric_limits<std::uint32_t>::max()) {
                        throw std::invalid_argument{ "invalid IPC highlight span" };
                    }
                    result.highlightSpans.emplace_back(
                        static_cast<std::uint32_t>(start),
                        static_cast<std::uint32_t>(end));
                }
            }
            if (kind == L"name") result.evidenceLabel = L"文件名";
            else if (kind == L"path") result.evidenceLabel = L"路径";
            else if (kind == L"extension") result.evidenceLabel = L"扩展名";
            else if (kind == L"body") result.evidenceLabel = L"正文";
            else if (kind == L"section") result.evidenceLabel = L"章节";
            else if (kind == L"ocr") result.evidenceLabel = L"OCR";
            else if (kind == L"semantic") result.evidenceLabel = L"相关内容";
            // A folder row means the query matched an ancestor directory name, not the
            // file itself; the engine folded those rows so the list cannot be flooded by
            // descendants that only inherited the folder's name.
            else if (kind == L"folder") result.evidenceLabel = L"文件夹匹配";
            else result.evidenceLabel = std::move(kind);
        }


        std::vector<SearchResult> DecodeHitVector(ByteReader& reader, std::size_t maxHits,
            wchar_t const* label, std::uint16_t protocolMinor)
        {
            const std::uint64_t hitCount = reader.Varint();
            if (hitCount > maxHits) {
                throw std::runtime_error{ Utf8(std::wstring{ L"IPC " } + label
                    + L" row count is invalid") };
            }
            std::vector<SearchResult> hits;
            hits.reserve(static_cast<std::size_t>(hitCount));
            for (std::uint64_t index = 0; index < hitCount; ++index) {
                hits.push_back(DecodeHit(reader, protocolMinor));
            }
            return hits;
        }

        // Shared tail for the Duplicate/Similar/Photo/Video/TimeNeighbors answers:
        // `generation` then a bounded Vec<SearchHit>.
        std::vector<SearchResult> DecodeHitList(ByteReader& reader, std::size_t maxHits,
            wchar_t const* label, std::uint16_t protocolMinor)
        {
            reader.Varint(); // generation
            return DecodeHitVector(reader, maxHits, label, protocolMinor);
        }

        // Decodes a full list-response payload: variant tag, generation, the bounded
        // hit vector and the requirement that nothing follows it.  Separated from the
        // pipe so a test can hand it a byte sequence directly.
        std::vector<SearchResult> DecodeHitListPayload(std::vector<std::uint8_t> const& payload,
            std::uint64_t expectedVariant, std::size_t maxHits, wchar_t const* label,
            std::uint16_t protocolMinor)
        {
            ByteReader reader{ payload };
            if (reader.Varint() != expectedVariant) {
                throw std::runtime_error{ Utf8(std::wstring{ L"unexpected IPC " } + label
                    + L" payload") };
            }
            std::vector<SearchResult> hits =
                DecodeHitList(reader, maxHits, label, protocolMinor);
            if (reader.Offset() != payload.size()) {
                throw std::runtime_error{ Utf8(std::wstring{ L"trailing IPC " } + label
                    + L" data") };
            }
            return hits;
        }
        // Response::ContentGroupList keeps the echoed token between its generation and
        // its hit vector, so the shared generation-plus-hits tail cannot be used here.
        // Pipe-free so the probe can pin the real frame layout (variant, generation,
        // token, count, hits) without a daemon.
        std::vector<SearchResult> DecodeContentGroupPayload(
            std::vector<std::uint8_t> const& payload,
            std::array<std::uint8_t, 32> const& token, std::size_t maxHits,
            std::uint16_t protocolMinor)
        {
            ByteReader reader{ payload };
            if (reader.Varint() != ResponseContentGroupList) {
                throw std::runtime_error{ "unexpected IPC content group payload" };
            }
            reader.Varint(); // generation
            const std::uint8_t* echoed = reader.Bytes(token.size());
            if (std::memcmp(echoed, token.data(), token.size()) != 0) {
                throw std::runtime_error{ "content group token mismatch" };
            }
            std::vector<SearchResult> hits =
                DecodeHitVector(reader, maxHits, L"content group", protocolMinor);
            if (reader.Offset() != payload.size()) {
                throw std::runtime_error{ "trailing IPC content group data" };
            }
            return hits;
        }

        // postcard writes an Option as one presence byte, and the daemon rejects an empty
        // Some(""), so a snapshot the caller does not have is written as None rather than
        // as an empty string that validation would refuse.
        void WriteOptionalString(ByteWriter& writer, std::wstring const& value)
        {
            if (value.empty()) {
                writer.Varint(0);
                return;
            }
            writer.Varint(1);
            writer.String(value);
        }

        std::vector<SavedSearch> DecodeSavedSearches(std::vector<std::uint8_t> const& payload)
        {
            ByteReader reader{ payload };
            if (reader.Varint() != ResponseSmartCollectionList) {
                throw std::invalid_argument{ "unexpected IPC saved search payload" };
            }
            const std::uint64_t rowCount = reader.Varint();
            if (rowCount > MaxSavedSearches) {
                throw std::invalid_argument{ "IPC saved search count is invalid" };
            }
            // postcard Option<String> is one presence byte; the four snapshots the GUI
            // does not render are consumed and dropped, so the trailing-bytes check
            // below still proves the whole frame was understood.
            // Every field is read with the bound the daemon validated when it wrote the
            // row, so a lying peer cannot make the GUI turn a view token into a 32 KB
            // allocation (repo rules 4/Allocation).
            auto const skipOptionalString = [&reader](std::uint64_t const maxBytes)
            {
                if (reader.Byte() != 0) {
                    reader.String(maxBytes);
                }
            };
            auto const optionalString = [&reader](std::uint64_t const maxBytes)
            {
                return reader.Byte() == 0 ? std::wstring{} : reader.String(maxBytes);
            };
            std::vector<SavedSearch> saved;
            saved.reserve(static_cast<std::size_t>(rowCount));
            for (std::uint64_t index = 0; index < rowCount; ++index) {
                SavedSearch search;
                search.id = reader.SignedVarint();
                search.title = reader.String(MaxSavedTitleBytes);
                search.query = reader.String(MaxSavedQueryBytes);
                search.filter = optionalString(MaxSavedQueryBytes);
                search.view = optionalString(MaxSavedViewBytes);
                skipOptionalString(MaxSavedQueryBytes); // type_filter
                skipOptionalString(MaxSavedQueryBytes); // builder
                skipOptionalString(MaxSavedQueryBytes); // builder_expr
                reader.SignedVarint(); // created_at_ms
                reader.SignedVarint(); // updated_at_ms
                saved.push_back(std::move(search));
            }
            if (reader.Offset() != payload.size()) {
                throw std::invalid_argument{ "trailing IPC saved search data" };
            }
            return saved;
        }

        std::vector<std::uint8_t> EncodeDeleteSmartCollection(std::int64_t id)
        {
            ByteWriter writer;
            writer.Varint(RequestDeleteSmartCollection);
            writer.SignedVarint(id);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodePutFileFavorite(std::wstring const& path, bool favorite)
        {
            ByteWriter writer;
            writer.Varint(RequestPutFileFavorite);
            writer.String(path);
            // postcard writes a bool as one byte, which is exactly Varint(0) / Varint(1).
            writer.Varint(favorite ? 1 : 0);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodePutFileNote(std::wstring const& path,
            std::wstring const& title, std::wstring const& body)
        {
            ByteWriter writer;
            writer.Varint(RequestPutFileNote);
            writer.String(path);
            writer.String(title);
            writer.String(body);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeDeleteFileNote(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestDeleteFileNote);
            writer.String(path);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodePutFileTag(std::wstring const& path,
            std::wstring const& tag)
        {
            ByteWriter writer;
            writer.Varint(RequestPutFileTag);
            writer.String(path);
            writer.String(tag);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeDeleteFileTag(std::wstring const& path,
            std::wstring const& tag)
        {
            ByteWriter writer;
            writer.Varint(RequestDeleteFileTag);
            writer.String(path);
            writer.String(tag);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeGetFileCollections(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestGetFileCollections);
            writer.String(path);
            return writer.Bytes();
        }

        // A collection reference is (id, path) in both directions; the two requests are the
        // same shape with a different variant, which is why they share one encoder.
        std::vector<std::uint8_t> EncodeCollectionMembership(std::uint64_t variant,
            std::int64_t collectionId, std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(variant);
            writer.SignedVarint(collectionId);
            writer.String(path);
            return writer.Bytes();
        }

        // Request::CreateCollection { title, description }.  This GUI has no description
        // field, so callers pass the empty string: the honest value rather than a
        // placeholder the person would have to delete later.
        std::vector<std::uint8_t> EncodeCreateCollection(std::wstring const& title,
            std::wstring const& description)
        {
            ByteWriter writer;
            writer.Varint(RequestCreateCollection);
            writer.String(title);
            writer.String(description);
            return writer.Bytes();
        }

        // The one check the three write calls share.  An empty path names no file, and a path
        // the daemon would refuse (messages.rs validate_path) is reported before the pipe is
        // opened, so the status line says the same thing with or without a daemon.
        void RequireWritablePath(std::wstring const& path)
        {
            if (path.empty()) {
                throw std::invalid_argument{ "file path is empty" };
            }
            if (Utf8ByteLength(path) > MaxRequestPathBytes) {
                throw std::invalid_argument{ "file path is too long" };
            }
        }

        // messages.rs PutFileTag: EmptyTitle for an empty tag, TagTooLarge above
        // MAX_FILE_TAG_LEN.  Checked before the pipe so the message is the same with or
        // without a reachable daemon.
        void RequireWritableTag(std::wstring const& tag)
        {
            if (tag.empty()) {
                throw std::invalid_argument{ "tag is empty" };
            }
            if (Utf8ByteLength(tag) > MaxRequestTagBytes) {
                throw std::invalid_argument{ "tag is too long" };
            }
        }

        // messages.rs validate_positive_id: SQLite row ids start at one, so a non-positive id
        // is never a collection and must not spend a round trip.
        void RequireCollectionId(std::int64_t id)
        {
            if (id <= 0) {
                throw std::invalid_argument{ "collection id is invalid" };
            }
        }

        // CollectionList and FileCollections share only the leading variant: the panel view
        // carries a member count and two timestamps, the per-file view carries neither.  The
        // Vec length is bounded before anything is reserved and trailing bytes are refused, so
        // a corrupt or newer peer cannot drive allocation here (repo rules 4.3/26).
        std::vector<CollectionInfo> DecodeCollections(ControlReply const& reply,
            std::uint64_t expectedVariant, bool withCounts, wchar_t const* label)
        {
            ByteReader reader{ reply.payload };
            if (reader.Varint() != expectedVariant) {
                throw std::runtime_error{ Utf8(std::wstring{ L"unexpected IPC " } + label
                    + L" payload") };
            }
            const std::uint64_t count = reader.Varint();
            if (count > MaxCollections) {
                throw std::runtime_error{ Utf8(std::wstring{ L"IPC " } + label
                    + L" count is invalid") };
            }
            std::vector<CollectionInfo> collections;
            collections.reserve(static_cast<std::size_t>(count));
            for (std::uint64_t index = 0; index < count; ++index) {
                CollectionInfo info;
                info.id = reader.SignedVarint();
                info.title = reader.String();
                info.description = reader.String();
                if (withCounts) {
                    info.memberCount = reader.SignedVarint();
                    reader.SignedVarint(); // created_at_ms: not rendered by the panel
                    reader.SignedVarint(); // updated_at_ms: same
                }
                collections.push_back(std::move(info));
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ Utf8(std::wstring{ L"trailing IPC " } + label
                    + L" data") };
            }
            return collections;
        }

        std::vector<SearchResult> RequestHitList(std::uint16_t requestType,
            std::vector<std::uint8_t> const& payload, std::uint16_t expectedReply,
            std::uint64_t expectedVariant, std::size_t maxHits, wchar_t const* label)
        {
            ControlReply reply = RequestControl(requestType, payload);
            if (reply.messageType != expectedReply) {
                throw std::runtime_error{ Utf8(std::wstring{ L"unexpected IPC " } + label
                    + L" response") };
            }
            return DecodeHitListPayload(reply.payload, expectedVariant, maxHits, label,
                reply.protocolMinor);
        }

        // The Inspector asks for at most a screenful per section; clamping here
        // keeps the request honest even if a caller passes an unbounded top_k.
        std::uint64_t ClampedTopK(std::size_t topK)
        {
            return static_cast<std::uint64_t>(topK > MaxInsightHits ? MaxInsightHits : topK);
        }

        // ---- one request, one encoder (audit P1-09) ----------------------------------
        //
        // Each function below is the complete wire shape of one crates/ps-ipc `Request`
        // variant: the postcard variant tag, then the fields in the order messages.rs
        // declares them.  They are declared in ipc/WireFormat.h so tests/LogicProbe.cpp
        // case `protocol` can compare the bytes with
        // crates/ps-ipc/tests/fixtures/wire/requests.txt, which the Rust test
        // wire_golden.rs generates with the real postcard serializer.  SearchClient calls
        // exactly these functions, so a frame the probe has not compared is a frame the
        // GUI cannot send (repo rules 11, 21).

        std::vector<std::uint8_t> EncodePing()
        {
            ByteWriter writer;
            writer.Varint(RequestPing);
            writer.String(PingClientVersion);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeShutdown()
        {
            ByteWriter writer;
            writer.Varint(RequestShutdown);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeListRoots()
        {
            ByteWriter writer;
            writer.Varint(RequestListRoots);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexStatus()
        {
            ByteWriter writer;
            writer.Varint(RequestIndexStatus);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeCapabilities()
        {
            ByteWriter writer;
            writer.Varint(RequestCapabilities);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeClearPreviewCache()
        {
            ByteWriter writer;
            writer.Varint(RequestClearPreviewCache);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeModelStatus()
        {
            ByteWriter writer;
            writer.Varint(RequestModelStatus);
            return writer.Bytes();
        }

        void RequireDownloadIds(std::vector<std::wstring> const& ids)
        {
            if (ids.empty() || ids.size() > MaxDownloadIds) {
                throw std::invalid_argument{ "invalid IPC download id count" };
            }
            // At most 32 ids: a quadratic duplicate check is cheaper than a set.
            for (std::size_t index = 0; index < ids.size(); ++index) {
                if (ids[index].empty()) {
                    throw std::invalid_argument{ "IPC download id is empty" };
                }
                for (wchar_t const ch : ids[index]) {
                    const bool shaped = (ch >= L'a' && ch <= L'z')
                        || (ch >= L'0' && ch <= L'9') || ch == L'_';
                    if (!shaped) {
                        throw std::invalid_argument{ "IPC download id is not shaped" };
                    }
                }
                if (ids[index].size() > MaxDownloadIdBytes) {
                    throw std::invalid_argument{ "IPC download id is too long" };
                }
                for (std::size_t other = index + 1; other < ids.size(); ++other) {
                    if (ids[other] == ids[index]) {
                        throw std::invalid_argument{ "IPC download id is duplicated" };
                    }
                }
            }
        }

        // Mirrors messages.rs validate_download_source: only the fixed
        // vocabulary, and an HF template must be http(s), fit the byte bound,
        // and carry each placeholder exactly once with no other braces.
        void RequireDownloadSource(std::wstring const& kind, std::wstring const& mirror)
        {
            if (kind == L"modelscope") {
                return;
            }
            if (kind != L"huggingface") {
                throw std::invalid_argument{ "IPC download source is invalid" };
            }
            if (mirror.empty() || mirror.size() > MaxMirrorTemplateBytes
                || (mirror.compare(0, 8, L"https://") != 0
                    && mirror.compare(0, 7, L"http://") != 0)) {
                throw std::invalid_argument{ "IPC download mirror template is invalid" };
            }
            constexpr wchar_t const* placeholders[] = { L"{repo}", L"{revision}", L"{path}" };
            for (wchar_t const* placeholder : placeholders) {
                const std::wstring needle{ placeholder };
                const std::size_t first = mirror.find(needle);
                if (first == std::wstring::npos
                    || mirror.find(needle, first + needle.size()) != std::wstring::npos) {
                    throw std::invalid_argument{ "IPC download mirror template is invalid" };
                }
            }
            std::size_t cursor = 0;
            while (cursor < mirror.size()) {
                const std::size_t open = mirror.find(L'{', cursor);
                if (open == std::wstring::npos) {
                    break;
                }
                const std::size_t close = mirror.find(L'}', open + 1);
                if (close == std::wstring::npos) {
                    throw std::invalid_argument{ "IPC download mirror template is invalid" };
                }
                const std::wstring token = mirror.substr(open + 1, close - open - 1);
                if (token != L"repo" && token != L"revision" && token != L"path") {
                    throw std::invalid_argument{ "IPC download mirror template is invalid" };
                }
                cursor = close + 1;
            }
        }

        std::vector<std::uint8_t> EncodeModelDownloadStart(
            std::vector<std::wstring> const& ids, std::wstring const& kind,
            std::wstring const& mirror)
        {
            RequireDownloadIds(ids);
            RequireDownloadSource(kind, mirror);
            ByteWriter writer;
            writer.Varint(RequestModelDownloadStart);
            writer.Varint(ids.size());
            for (std::wstring const& id : ids) {
                writer.String(id);
            }
            writer.String(kind);
            writer.String(mirror);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeModelDownloadCancel(
            std::vector<std::wstring> const& ids)
        {
            RequireDownloadIds(ids);
            ByteWriter writer;
            writer.Varint(RequestModelDownloadCancel);
            writer.Varint(ids.size());
            for (std::wstring const& id : ids) {
                writer.String(id);
            }
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeModelDownloadStatus()
        {
            ByteWriter writer;
            writer.Varint(RequestModelDownloadStatus);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeListCollections()
        {
            ByteWriter writer;
            writer.Varint(RequestListCollections);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeListSmartCollections()
        {
            ByteWriter writer;
            writer.Varint(RequestListSmartCollections);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeGetSetting(std::wstring const& key)
        {
            ByteWriter writer;
            writer.Varint(RequestGetSetting);
            writer.String(key);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodePutSetting(std::wstring const& key, std::wstring const& value)
        {
            ByteWriter writer;
            writer.Varint(RequestPutSetting);
            writer.String(key);
            writer.String(value);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeDeleteSetting(std::wstring const& key)
        {
            ByteWriter writer;
            writer.Varint(RequestDeleteSetting);
            writer.String(key);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeAddRoot(std::wstring const& root, std::wstring const& label)
        {
            ByteWriter writer;
            writer.Varint(RequestAddRoot);
            writer.String(root);
            writer.String(label);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeRemoveRoot(std::int64_t rootId)
        {
            ByteWriter writer;
            writer.Varint(RequestRemoveRoot);
            writer.SignedVarint(rootId);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeSetRoot(std::int64_t rootId, bool enabled)
        {
            ByteWriter writer;
            writer.Varint(RequestSetRoot);
            writer.SignedVarint(rootId);
            // postcard writes a bool as one byte, which is exactly Varint(0) / Varint(1).
            writer.Varint(enabled ? 1 : 0);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlAction(std::uint64_t action)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(action);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlRoot(std::uint64_t action, std::int64_t rootId)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(action);
            writer.SignedVarint(rootId);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlFlag(std::uint64_t action, bool value)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(action);
            writer.Varint(value ? 1 : 0);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlMode(std::uint64_t modeTag)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(IndexActionSetIndexMode);
            writer.Varint(modeTag);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlExcludeDirs(
            std::vector<std::wstring> const& directories)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(IndexActionSetExcludeDirs);
            writer.Varint(directories.size());
            for (std::wstring const& directory : directories) {
                writer.String(directory);
            }
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeIndexControlAnalysisLanes(
            bool l2, bool l2Clip, bool videoFrames,
            std::uint64_t videoAsrSeconds, bool concepts)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(IndexActionSetAnalysisLanes);
            writer.Varint(l2 ? 1 : 0);
            writer.Varint(l2Clip ? 1 : 0);
            writer.Varint(videoFrames ? 1 : 0);
            writer.Varint(videoAsrSeconds);
            writer.Varint(concepts ? 1 : 0);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeCancelSearch(std::uint64_t requestId)
        {
            ByteWriter writer;
            writer.Varint(RequestCancelSearch);
            writer.Varint(requestId);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeCancelDocumentPreview(std::uint64_t requestId)
        {
            ByteWriter writer;
            writer.Varint(RequestCancelDocumentPreview);
            writer.Varint(requestId);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeSetIdlePolicy(bool idleOnly, std::uint64_t intervalSecs)
        {
            ByteWriter writer;
            writer.Varint(RequestIndexControl);
            writer.Varint(IndexActionSetIdlePolicy);
            writer.Varint(idleOnly ? 1 : 0);
            writer.Varint(intervalSecs);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeGetFileNote(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestGetFileNote);
            writer.String(path);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeGetFileFavorite(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestGetFileFavorite);
            writer.String(path);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeGetFileTags(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestGetFileTags);
            writer.String(path);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodePhotoPreview(std::wstring const& path)
        {
            ByteWriter writer;
            writer.Varint(RequestPhotoPreview);
            writer.String(path);
            return writer.Bytes();
        }

        // postcard Option<u64> / Option<i64>: one presence byte, then the value.
        void WriteOptionalNumber(ByteWriter& writer, std::optional<std::uint64_t> const& value)
        {
            if (!value.has_value()) {
                writer.Varint(0);
                return;
            }
            writer.Varint(1);
            writer.Varint(*value);
        }

        void WriteOptionalSigned(ByteWriter& writer, std::optional<std::int64_t> const& value)
        {
            if (!value.has_value()) {
                writer.Varint(0);
                return;
            }
            writer.Varint(1);
            writer.SignedVarint(*value);
        }

        // messages.rs PreviewLocator: Page=0, Slide=1, Section=2, None=3.
        void WritePreviewLocator(ByteWriter& writer, DocumentPreviewLocator const& locator)
        {
            switch (locator.kind) {
            case DocumentPreviewLocatorKind::Page:
                writer.Varint(0);
                writer.Varint(locator.page);
                return;
            case DocumentPreviewLocatorKind::Slide:
                writer.Varint(1);
                writer.Varint(locator.slide);
                return;
            case DocumentPreviewLocatorKind::Section:
                writer.Varint(2);
                writer.String(locator.section);
                return;
            case DocumentPreviewLocatorKind::None:
                writer.Varint(3);
                return;
            }
            throw std::invalid_argument{ "invalid document preview locator" };
        }

        std::vector<std::uint8_t> EncodeDocumentPreview(DocumentPreviewRequest const& request)
        {
            ByteWriter writer;
            writer.Varint(RequestDocumentPreview);
            writer.Varint(request.rootId);
            writer.Varint(request.objectId);
            writer.String(request.path);
            WriteOptionalNumber(writer, request.expectedSize);
            WriteOptionalSigned(writer, request.expectedMtimeMs);
            WriteOptionalNumber(writer, request.segmentId);
            WritePreviewLocator(writer, request.locator);
            writer.Varint(request.mode == DocumentPreviewMode::RenderPage ? 1 : 0);
            writer.Varint(request.maxChars);
            return writer.Bytes();
        }

        // Request::ReanalyzeObject: variant, root_id, object_id.  Both ids are
        // unsigned on the wire; root_id 0 is the documented resolve-from-object
        // form, so only object_id is validated here.
        std::vector<std::uint8_t> EncodeReanalyzeObject(std::uint64_t rootId,
            std::uint64_t objectId)
        {
            ByteWriter writer;
            writer.Varint(RequestReanalyzeObject);
            writer.Varint(rootId);
            writer.Varint(objectId);
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeNeighbourRequest(std::uint64_t variant,
            std::uint64_t rootId, std::uint64_t objectId, std::size_t topK)
        {
            ByteWriter writer;
            writer.Varint(variant);
            writer.Varint(rootId);
            writer.Varint(objectId);
            writer.Varint(ClampedTopK(topK));
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeTimeNeighbors(std::uint64_t rootId, std::uint64_t objectId,
            std::int64_t windowMs, std::size_t topK)
        {
            ByteWriter writer;
            writer.Varint(RequestTimeNeighbors);
            writer.Varint(rootId);
            writer.Varint(objectId);
            writer.SignedVarint(windowMs);
            writer.Varint(ClampedTopK(topK));
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeContentGroup(std::array<std::uint8_t, 32> const& token,
            std::size_t topK)
        {
            ByteWriter writer;
            writer.Varint(RequestContentGroup);
            writer.Raw(token.data(), token.size());
            writer.Varint(ClampedTopK(topK));
            return writer.Bytes();
        }

        std::vector<std::uint8_t> EncodeHierarchyDirs(std::wstring const& query, std::size_t topK)
        {
            ByteWriter writer;
            writer.Varint(RequestHierarchyDirs);
            writer.String(query);
            writer.Varint(topK > MaxHierarchyRows ? MaxHierarchyRows : topK);
            return writer.Bytes();
        }

        // Request::PutSmartCollection ends in five Option<String>.  This GUI persists the
        // filter snapshot and the view token; type_filter, builder and builder_expr stay
        // None, because it has no builder and the daemon rejects an empty Some("").
        std::vector<std::uint8_t> EncodePutSmartCollection(std::wstring const& title,
            std::wstring const& query, std::wstring const& filter, std::wstring const& view)
        {
            ByteWriter writer;
            writer.Varint(RequestPutSmartCollection);
            writer.String(title);
            writer.String(query);
            WriteOptionalString(writer, filter);
            WriteOptionalString(writer, view);
            writer.Varint(0);
            writer.Varint(0);
            writer.Varint(0);
            return writer.Bytes();
        }

        std::wstring ReadIndexControlAck(ControlReply reply, wchar_t const* action)
        {
            if (reply.messageType != AckMessageType) {
                throw std::runtime_error{ "unexpected IPC " + Utf8(action) + " response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseAck) {
                throw std::runtime_error{ "unexpected IPC control payload" };
            }
            const std::wstring message = reader.String();
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC control data" };
            }
            return message;
        }

        // postcard enum tag for PreviewLocator: Page=0, Slide=1, Section=2,
        // None=3.  Anything else is a corrupt frame rather than a guess; a frame
        // that ends mid-field is caught by ByteReader as truncated.
        DocumentPreviewLocator DecodePreviewLocator(ByteReader& reader)
        {
            DocumentPreviewLocator locator;
            const std::uint64_t tag = reader.Varint();
            switch (tag) {
            case 0: {
                const std::uint64_t page = reader.Varint();
                if (page == 0 || page > std::numeric_limits<std::uint32_t>::max()) {
                    throw std::invalid_argument{ "invalid IPC preview page" };
                }
                locator.kind = DocumentPreviewLocatorKind::Page;
                locator.page = static_cast<std::uint32_t>(page);
                return locator;
            }
            case 1: {
                const std::uint64_t slide = reader.Varint();
                if (slide == 0 || slide > std::numeric_limits<std::uint32_t>::max()) {
                    throw std::invalid_argument{ "invalid IPC preview slide" };
                }
                locator.kind = DocumentPreviewLocatorKind::Slide;
                locator.slide = static_cast<std::uint32_t>(slide);
                return locator;
            }
            case 2: {
                locator.section = reader.String(MaxPreviewSectionLength);
                if (locator.section.empty()) {
                    throw std::invalid_argument{ "invalid IPC preview section" };
                }
                locator.kind = DocumentPreviewLocatorKind::Section;
                return locator;
            }
            case 3:
                locator.kind = DocumentPreviewLocatorKind::None;
                return locator;
            default:
                throw std::invalid_argument{ "invalid IPC preview locator" };
            }
        }

        // Decodes one Response::DocumentPreviewContent payload.  Every field is read
        // with the bound the daemon validated on write, and the reply's own invariants
        // are re-checked: at most MaxPreviewSegments passages, at most MaxPreviewChars
        // UTF-8 bytes of text, and a source present exactly when status is Ok.
        DocumentPreviewContent DecodeDocumentPreview(std::vector<std::uint8_t> const& payload,
            std::uint16_t protocolMinor)
        {
            ByteReader reader{ payload };
            if (reader.Varint() != ResponseDocumentPreviewContent) {
                throw std::invalid_argument{ "unexpected IPC document preview payload" };
            }
            DocumentPreviewContent content;
            content.objectId = reader.Varint();
            content.path = reader.String(MaxRequestPathBytes);
            const std::uint64_t status = reader.Varint();
            // v34 appends ExtractSkipped after Unsupported; every pre-v34
            // ordinal is unchanged, and a v33 daemon never sends it.
            if (status > 5) {
                throw std::invalid_argument{ "invalid IPC document preview status" };
            }
            content.status = static_cast<DocumentPreviewStatus>(status);
            const std::uint8_t sourceTag = reader.Byte();
            if (sourceTag == 1) {
                const std::uint64_t source = reader.Varint();
                if (source > 3) {
                    throw std::invalid_argument{ "invalid IPC document preview source" };
                }
                content.source = static_cast<DocumentPreviewSource>(source);
            } else if (sourceTag != 0) {
                throw std::invalid_argument{ "invalid IPC document preview source tag" };
            }
            const bool ok = content.status == DocumentPreviewStatus::Ok;
            if (ok != content.source.has_value()) {
                throw std::invalid_argument{ "IPC document preview source does not match status" };
            }
            const std::uint64_t segmentCount = reader.Varint();
            if (segmentCount > MaxPreviewSegments) {
                throw std::invalid_argument{ "IPC document preview segment count is invalid" };
            }
            std::size_t textBudget = 0;
            content.segments.reserve(static_cast<std::size_t>(segmentCount));
            for (std::uint64_t index = 0; index < segmentCount; ++index) {
                DocumentPreviewSegment segment;
                segment.locator = DecodePreviewLocator(reader);
                segment.text = reader.String(MaxPreviewChars);
                // v32 appends the optional OCR geometry *inside* each segment
                // record.  A v31 frame has no byte here at all, so the floor is
                // the only safe discriminator -- a trailing-remainder probe
                // would misread the next segment's locator as a tag.
                if (protocolMinor >= PreviewGeometryMinor) {
                    const std::uint8_t geometryTag = reader.Byte();
                    if (geometryTag == 1) {
                        PreviewSegmentGeometry geometry;
                        const std::uint64_t imageWidth = reader.Varint();
                        const std::uint64_t imageHeight = reader.Varint();
                        if (imageWidth == 0 || imageWidth > MaxPreviewImageSide
                            || imageHeight == 0 || imageHeight > MaxPreviewImageSide) {
                            throw std::invalid_argument{ "invalid IPC preview image size" };
                        }
                        geometry.imageWidth = static_cast<std::uint32_t>(imageWidth);
                        geometry.imageHeight = static_cast<std::uint32_t>(imageHeight);
                        const std::uint64_t boxCount = reader.Varint();
                        if (boxCount > MaxPreviewSegmentBoxes) {
                            throw std::invalid_argument{ "IPC preview geometry has too many boxes" };
                        }
                        geometry.boxes.reserve(static_cast<std::size_t>(boxCount));
                        for (std::uint64_t box = 0; box < boxCount; ++box) {
                            const std::int64_t x0 = reader.SignedVarint();
                            const std::int64_t y0 = reader.SignedVarint();
                            const std::int64_t x1 = reader.SignedVarint();
                            const std::int64_t y1 = reader.SignedVarint();
                            if (x0 < 0 || y0 < 0 || x1 < x0 || y1 < y0
                                || x1 > static_cast<std::int64_t>(geometry.imageWidth)
                                || y1 > static_cast<std::int64_t>(geometry.imageHeight)) {
                                throw std::invalid_argument{ "invalid IPC preview box" };
                            }
                            geometry.boxes.push_back(PreviewSegmentBox{
                                static_cast<std::int32_t>(x0),
                                static_cast<std::int32_t>(y0),
                                static_cast<std::int32_t>(x1),
                                static_cast<std::int32_t>(y1) });
                        }
                        segment.geometry = std::move(geometry);
                    } else if (geometryTag != 0) {
                        throw std::invalid_argument{ "invalid IPC preview geometry tag" };
                    }
                }
                textBudget += Utf8ByteLength(segment.text);
                if (textBudget > MaxPreviewChars) {
                    throw std::invalid_argument{ "IPC document preview text exceeds its budget" };
                }
                content.segments.push_back(std::move(segment));
            }
            const std::uint64_t moreSegments = reader.Varint();
            if (moreSegments > std::numeric_limits<std::uint32_t>::max()) {
                throw std::invalid_argument{ "IPC document preview more_segments is invalid" };
            }
            content.moreSegments = static_cast<std::uint32_t>(moreSegments);
            if (reader.Offset() != payload.size()) {
                throw std::invalid_argument{ "trailing IPC document preview data" };
            }
            return content;
        }

        SignalTriState DecodeSignalTriState(ByteReader& reader)
        {
            const std::uint8_t tag = reader.Byte();
            if (tag == 0) {
                return SignalTriState::Unknown;
            }
            if (tag != 1) {
                throw std::invalid_argument{ "invalid IPC option tag" };
            }
            const std::uint8_t value = reader.Byte();
            if (value > 1) {
                throw std::invalid_argument{ "invalid IPC option bool" };
            }
            return value == 1 ? SignalTriState::True : SignalTriState::False;
        }
    }

    using namespace wire;

    bool IsDaemonTransportFailure(std::wstring const& message)
    {
        // Everything on this list means "the byte pipe itself broke", so the launcher
        // keeps showing the reconnect hint instead of a scary per-keystroke failure.
        // A pooled connection dies here too, which is why "daemon closed the
        // connection" and the read/write errors belong next to the old
        // connect-only text.
        static const std::wstring texts[] = {
            L"daemon is unavailable",
            L"daemon closed the connection",
            L"daemon did not accept the request",
            L"named pipe configuration failed",
            L"IPC synchronization failed",
            L"IPC read failed",
            L"IPC write failed",
            L"IPC read timed out",
            L"IPC write timed out",
        };
        for (std::wstring const& text : texts) {
            if (message == text) {
                return true;
            }
        }
        return false;
    }

    SearchClient::SearchClient() = default;
    SearchClient::~SearchClient() = default;

    std::wstring SearchClient::Ping(std::chrono::milliseconds timeout)
    {
        ControlReply reply = RequestControl(PingRequestMessageType, EncodePing(), false, timeout);
        if (reply.messageType != PongMessageType) {
            throw std::runtime_error{ "unexpected ping response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponsePong) {
            throw std::runtime_error{ "unexpected ping payload" };
        }
        // protocol_major / protocol_minor follow the version string.  The lamp only
        // needs "a Pong came back", and RequestControl already rejected a frame whose
        // id does not match, so the two numbers stay unread on purpose.
        return reader.String();
    }

    void SearchClient::ShutdownDaemon(std::chrono::milliseconds timeout)
    {
        // The query plane forwards Shutdown to the ingest plane and then drains its own
        // listener (apps/ps-queryd/src/main.rs), so Bye means "the whole background
        // stack is going away", not "one plane restarted".
        ControlReply reply = RequestControl(ShutdownRequestMessageType, EncodeShutdown(), true,
            timeout);
        if (reply.messageType != ByeMessageType) {
            throw std::runtime_error{ "unexpected shutdown response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseBye) {
            throw std::runtime_error{ "unexpected shutdown payload" };
        }
    }

    SearchReply SearchClient::SearchFiltered(SearchRequest const& request)
    {
        SearchReply reply;
        try {
            std::vector<std::uint8_t> payload = EncodeSearchFiltered(request);
            const std::uint64_t requestId = 0x8000000000000000ull
                | RequestSequence.fetch_add(1, std::memory_order_relaxed);
            const Deadline deadline = DeadlineAfter(
                std::chrono::milliseconds{ DefaultSearchTimeoutMs });
            PooledPipe pipe{ deadline };
            Transmit(pipe, BuildFrame(SearchFilteredMessageType, requestId, payload), deadline);
            std::uint16_t messageType = 0;
            std::uint64_t replyId = 0;
            std::vector<std::uint8_t> response;
            std::uint16_t protocolMinor = 0;
            ReceiveFrame(pipe, messageType, replyId, response, protocolMinor, deadline);
            if (replyId != requestId) {
                throw std::runtime_error{ "stale IPC response" };
            }
            if (messageType != SearchReplyMessageType && messageType != ErrorMessageType) {
                throw std::runtime_error{ "unexpected IPC response type" };
            }
            ByteReader reader{ response };
            if (messageType == ErrorMessageType) {
                if (reader.Varint() != ResponseError) {
                    throw std::runtime_error{ "unexpected IPC error response" };
                }
                reply.error = reader.String();
                return reply;
            }
            if (reader.Varint() != ResponseSearchFound) {
                throw std::runtime_error{ "unexpected IPC response" };
            }
            reply.requestId = requestId;
            reply.generation = reader.Varint();
            const std::uint64_t hitCount = reader.Varint();
            if (hitCount > request.topK) {
                throw std::runtime_error{ "IPC result count is invalid" };
            }
            reply.hits.reserve(static_cast<std::size_t>(hitCount));
            for (std::uint64_t index = 0; index < hitCount; ++index) {
                reply.hits.push_back(DecodeHit(reader, protocolMinor));
            }
            const std::uint64_t evidenceCount = reader.Varint();
            if (evidenceCount > hitCount) {
                throw std::runtime_error{ "IPC evidence count is invalid" };
            }
            for (std::uint64_t index = 0; index < evidenceCount; ++index) {
                if (index < reply.hits.size()) {
                    DecodeEvidence(reader, reply.hits[index], protocolMinor);
                } else {
                    SearchResult ignored;
                    DecodeEvidence(reader, ignored, protocolMinor);
                }
            }
            if (reader.Offset() != response.size()) {
                throw std::runtime_error{ "trailing IPC response data" };
            }
        }
        catch (std::exception const& error) {
            reply.hits.clear();
            reply.error = FailureMessage(error);
        }
        return reply;
    }

    SearchReply SearchClient::StreamSearchFiltered(
        SearchRequest const& request,
        std::function<void(SearchReply const&)> const& onBatch)
    {
        SearchReply reply;
        try {
            std::vector<std::uint8_t> payload = EncodeStreamSearchFiltered(request);
            const std::uint64_t requestId = 0x8000000000000000ull
                | RequestSequence.fetch_add(1, std::memory_order_relaxed);
            // MSG_CANCEL_SEARCH is addressed by this id, so callers must see it on
            // every batch and on the final reply.
            reply.requestId = requestId;
            const Deadline deadline = DeadlineAfter(
                std::chrono::milliseconds{ DefaultStreamSearchTimeoutMs });
            PooledPipe pipe{ deadline };
            Transmit(pipe, BuildFrame(StreamSearchFilteredMessageType, requestId, payload), deadline);

            // One buffer for the whole burst: every frame is decoded before the next
            // one is read, so the capacity is reused instead of re-allocated.
            std::vector<std::uint8_t> response;
            std::uint16_t protocolMinor = 0;
            for (std::size_t frameIndex = 0; frameIndex < MaxStreamFrames; ++frameIndex) {
                std::uint16_t messageType = 0;
                std::uint64_t replyId = 0;
                ReceiveFrame(pipe, messageType, replyId, response, protocolMinor, deadline);
                if (replyId != requestId) {
                    throw std::runtime_error{ "stale IPC response" };
                }
                if (messageType == ErrorMessageType) {
                    ByteReader reader{ response };
                    if (reader.Varint() != ResponseError) {
                        throw std::runtime_error{ "unexpected IPC error response" };
                    }
                    reply.error = reader.String();
                    return reply;
                }
                if (messageType != StreamBatchMessageType) {
                    throw std::runtime_error{ "unexpected IPC stream response" };
                }

                ByteReader reader{ response };
                if (reader.Byte() != 5) {
                    throw std::runtime_error{ "unexpected IPC stream payload" };
                }
                reader.Byte();
                const std::uint8_t phase = reader.Byte();
                if (phase > 2) {
                    throw std::runtime_error{ "unexpected IPC stream phase" };
                }
                reply.startFrame = phase == 0;
                reply.generation = reader.Varint();
                const std::uint64_t hitCount = reader.Varint();
                if (hitCount > request.topK) {
                    throw std::runtime_error{ "IPC result count is invalid" };
                }
                reply.hits.clear();
                reply.hits.reserve(static_cast<std::size_t>(hitCount));
                for (std::uint64_t index = 0; index < hitCount; ++index) {
                    reply.hits.push_back(DecodeHit(reader, protocolMinor));
                }
                const std::uint64_t evidenceCount = reader.Varint();
                if (evidenceCount > hitCount) {
                    throw std::runtime_error{ "IPC evidence count is invalid" };
                }
                for (std::uint64_t index = 0; index < evidenceCount; ++index) {
                    if (index < reply.hits.size()) {
                        DecodeEvidence(reader, reply.hits[index], protocolMinor);
                    } else {
                        SearchResult ignored;
                        DecodeEvidence(reader, ignored, protocolMinor);
                    }
                }
                if (reader.Offset() != response.size()) {
                    throw std::runtime_error{ "trailing IPC stream data" };
                }

                onBatch(reply);
                if (phase == 2) {
                    return reply;
                }
            }
            throw std::runtime_error{ "IPC stream did not terminate" };
        }
        catch (std::exception const& error) {
            reply.hits.clear();
            reply.error = FailureMessage(error);
        }
        return reply;
    }

    SearchReply SearchClient::SearchPage(SearchRequest const& request, std::uint64_t cursor)
    {
        SearchReply reply;
        try {
            std::vector<std::uint8_t> payload = EncodeSearchPageOptions(request, cursor);
            const std::uint64_t requestId = 0x8000000000000000ull
                | RequestSequence.fetch_add(1, std::memory_order_relaxed);
            const Deadline deadline = DeadlineAfter(
                std::chrono::milliseconds{ DefaultSearchTimeoutMs });
            PooledPipe pipe{ deadline };
            Transmit(pipe, BuildFrame(SearchPageOptionsMessageType, requestId, payload), deadline);
            std::uint16_t messageType = 0;
            std::uint64_t replyId = 0;
            std::vector<std::uint8_t> response;
            std::uint16_t protocolMinor = 0;
            ReceiveFrame(pipe, messageType, replyId, response, protocolMinor, deadline);
            if (replyId != requestId) {
                throw std::runtime_error{ "stale IPC response" };
            }
            if (messageType != SearchPageFoundMessageType && messageType != ErrorMessageType) {
                throw std::runtime_error{ "unexpected IPC response type" };
            }
            ByteReader reader{ response };
            if (messageType == ErrorMessageType) {
                if (reader.Varint() != ResponseError) {
                    throw std::runtime_error{ "unexpected IPC error response" };
                }
                reply.error = reader.String();
                return reply;
            }
            if (reader.Varint() != ResponseSearchPageFound) {
                throw std::runtime_error{ "unexpected IPC response" };
            }
            reply.requestId = requestId;
            reply.generation = reader.Varint();
            const std::uint64_t hitCount = reader.Varint();
            if (hitCount > request.topK) {
                throw std::runtime_error{ "IPC result count is invalid" };
            }
            reply.hits.reserve(static_cast<std::size_t>(hitCount));
            for (std::uint64_t index = 0; index < hitCount; ++index) {
                reply.hits.push_back(DecodeHit(reader, protocolMinor));
            }
            // postcard Option<u64>: one presence byte, then the cursor.
            if (reader.Byte() != 0) {
                reply.nextCursor = reader.Varint();
            }
            const std::uint64_t evidenceCount = reader.Varint();
            if (evidenceCount > hitCount) {
                throw std::runtime_error{ "IPC evidence count is invalid" };
            }
            for (std::uint64_t index = 0; index < evidenceCount; ++index) {
                if (index < reply.hits.size()) {
                    DecodeEvidence(reader, reply.hits[index], protocolMinor);
                } else {
                    SearchResult ignored;
                    DecodeEvidence(reader, ignored, protocolMinor);
                }
            }
            reply.total = reader.Varint();
            reply.hasTotal = true;
            if (reader.Offset() != response.size()) {
                throw std::runtime_error{ "trailing IPC response data" };
            }
        }
        catch (std::exception const& error) {
            reply.hits.clear();
            reply.nextCursor.reset();
            reply.hasTotal = false;
            reply.error = FailureMessage(error);
        }
        return reply;
    }

    std::vector<RootInfo> SearchClient::ListRoots()
    {
        ControlReply reply = RequestControl(ListRootsRequestMessageType, EncodeListRoots());
        if (reply.messageType != RootListMessageType) {
            throw std::runtime_error{ "unexpected root-list response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseRootList) {
            throw std::runtime_error{ "unexpected root-list payload" };
        }
        const std::uint64_t rootCount = reader.Varint();
        if (rootCount > MaxRoots) {
            throw std::runtime_error{ "IPC root count is invalid" };
        }
        std::vector<RootInfo> roots;
        roots.reserve(static_cast<std::size_t>(rootCount));
        for (std::uint64_t index = 0; index < rootCount; ++index) {
            RootInfo root;
            root.id = reader.SignedVarint();
            root.path = reader.String();
            root.label = reader.String();
            root.enabled = reader.Byte() != 0;
            roots.push_back(std::move(root));
        }
        if (reader.Offset() != reply.payload.size()) {
            throw std::runtime_error{ "trailing IPC root-list data" };
        }
        return roots;
    }

    IndexStatus SearchClient::GetIndexStatus()
    {
        ControlReply reply = RequestControl(IndexStatusRequestMessageType, EncodeIndexStatus());
        if (reply.messageType != IndexInfoMessageType) {
            throw std::runtime_error{ "unexpected index-status response" };
        }
        return DecodeIndexStatusPayload(reply.payload, reply.protocolMinor);
    }

    // Decodes the MSG_INDEX_STATUS payload on its own so the contract probe can
    // drive the *real* decoder with byte-exact backend frames instead of only
    // the Response::Error path every other row exercises.  Keeping the version
    // gate inside here is what pins the per-root hash tail; see
    // RootHashCountersMinor and the RC8 desync it repairs.
    IndexStatus SearchClient::DecodeIndexStatusPayload(
        std::vector<std::uint8_t> const& payload, std::uint16_t protocolMinor)
    {
        ByteReader reader{ payload };
        if (reader.Varint() != ResponseIndexInfo) {
            throw std::runtime_error{ "unexpected index-status payload" };
        }
        const std::uint64_t rootCount = reader.Varint();
        if (rootCount > MaxRoots) {
            throw std::runtime_error{ "IPC root count is invalid" };
        }
        std::vector<IndexRootStatus> rootStatuses;
        rootStatuses.reserve(static_cast<std::size_t>(rootCount));
        for (std::uint64_t index = 0; index < rootCount; ++index) {
            IndexRootStatus root;
            root.id = reader.SignedVarint();
            root.path = reader.String();
            root.enabled = reader.Byte() != 0;
            root.needsReconcile = reader.Byte() != 0;
            root.indexedFiles = reader.Varint();
            root.watcherAlive = reader.Byte() != 0;
            root.permissionDeniedSkipped = reader.Varint();
            static_cast<void>(reader.Varint());
            static_cast<void>(reader.Varint());
            root.offline = reader.Byte() != 0;
            static_cast<void>(reader.Varint());
            // Trailing v20 census fields; a shorter frame from an older daemon
            // leaves the defaults, which is exactly the documented fallback.
            root.expectedFiles = reader.Varint();
            root.skippedFiles = reader.Varint();
            // Trailing v41 hash sample/failure pair.  This lives inside the
            // RootStatus record, not at the end of the IndexStatus frame, so it
            // cannot be probed with AtEnd(): omitting it makes the next root's
            // id the first counter and the rest of the frame garbage.  Gate it
            // on the floor so a genuine pre-v41 daemon (which never wrote the
            // pair) still decodes; the released RC8 v41 daemon already did.
            if (protocolMinor >= RootHashCountersMinor) {
                root.hashSamples = reader.Varint();
                root.hashFailures = reader.Varint();
            }
            // Additive v43 exclude-rule skip subset, appended after the v41
            // hash pair so a v42 decoder can ignore it as a trailing field.
            if (protocolMinor >= RootExcludedFilesMinor) {
                root.excludedFiles = reader.Varint();
            }
            rootStatuses.push_back(std::move(root));
        }
        IndexStatus status;
        status.roots = std::move(rootStatuses);
        status.objectDocs = reader.Varint();
        status.contentDocs = reader.Varint();
        status.pendingChanges = reader.Varint();
        status.paused = reader.Byte() != 0;
        status.heavyPending = reader.Varint();
        static_cast<void>(reader.Varint());
        static_cast<void>(reader.Varint());
        status.includeHidden = reader.Byte() != 0;
        const std::uint64_t excludeCount = reader.Varint();
        if (excludeCount > MaxExcludeRules) {
            throw std::runtime_error{ "IPC exclude count is invalid" };
        }
        status.excludeDirs.reserve(static_cast<std::size_t>(excludeCount));
        for (std::uint64_t index = 0; index < excludeCount; ++index) {
            status.excludeDirs.push_back(reader.String());
        }
        const std::uint64_t modeTag = reader.Byte();
        status.indexMode = modeTag == 1 ? L"quiet" : modeTag == 2 ? L"fast" : L"auto";
        // Additive trailing fields (ADR-IPC-WIRE-003).  An older daemon that ends
        // at the mode tag leaves the defaults above; a frame that stops halfway
        // through a trailing field is still truncated, not "old".
        if (reader.AtEnd()) {
            return status;
        }
        status.onBattery = DecodeSignalTriState(reader);
        status.userUninterruptible = DecodeSignalTriState(reader);
        // Some daemons landed the governor signals before the analysis lanes.
        // A clean frame boundary right here means "lanes not reported", which is
        // the same default the older daemon produced.
        if (reader.AtEnd()) {
            return status;
        }
        status.l2 = reader.Byte() != 0;
        status.l2Clip = reader.Byte() != 0;
        status.videoFrames = reader.Byte() != 0;
        status.videoAsrSeconds = reader.Varint();
        status.concepts = reader.Byte() != 0;
        // KI-2026-11-01-02 trailing fields.  A daemon that ends at `concepts`
        // is older, not truncated; a frame that stops inside this group still
        // trips the reader's truncation check.
        if (reader.AtEnd()) {
            return status;
        }
        status.heavyPendingSaturated = reader.Byte() != 0;
        status.heavyInFlight = reader.Varint();
        status.heavyEnabled = reader.Byte() != 0;
        // KI-2026-11-08 trailing completion census.  A v23 daemon ends right
        // here; a frame that stops inside the new group still trips the
        // reader's truncation check.
        if (reader.AtEnd()) {
            return status;
        }
        status.heavyDone = reader.Varint();
        status.heavyDoneSaturated = reader.Byte() != 0;
        // KI-2026-11-08 census-settled tail. A v24 daemon ends right here and
        // leaves `censusSettledKnown` false, which is the documented fallback.
        if (reader.AtEnd()) {
            return status;
        }
        status.censusSettled = reader.Byte() != 0;
        status.censusSettledKnown = true;
        // KI-DOC-OBS-1 parse-failure tail. A v26 daemon ends right here; a
        // frame that stops inside the group trips the reader's truncation
        // check instead of being mistaken for an older peer.
        if (reader.AtEnd()) {
            return status;
        }
        status.parseFailures = reader.Varint();
        status.parseFailuresSaturated = reader.Byte() != 0;
        status.extractErrorsSession = reader.Varint();
        status.parseFailureKnown = true;
        // KI-2026-11-14-01 idle-policy tail.  A v32 daemon ends right here and
        // keeps the defaults above ("policy off, probe every 300 s"); a frame
        // that stops inside this group still trips the reader's truncation
        // check.  postcard models `Option<u8>` as one presence byte followed by
        // the value, so the presence byte is read on its own.
        if (reader.AtEnd()) {
            return status;
        }
        status.idleOnly = reader.Byte() != 0;
        status.idleWait = reader.Byte() != 0;
        if (reader.Byte() != 0) {
            const std::uint64_t raw = reader.Varint();
            if (raw > 100) {
                throw std::runtime_error{ "IPC cpu busy percent is invalid" };
            }
            status.cpuBusyPercent = static_cast<std::uint8_t>(raw);
        }
        status.idleProbeIntervalSecs = reader.Varint();
        // v35 tail: heavy-lane cap evictions.  Not surfaced in the GUI yet, but
        // it must be consumed so the v36 pair below lands on the right bytes.
        if (reader.AtEnd()) {
            return status;
        }
        static_cast<void>(reader.Varint());
        // KI-2026-11-08-01 sample-backfill tail.  A v35 daemon ends right here;
        // a frame that stops inside the pair trips the truncation check.
        if (reader.AtEnd()) {
            return status;
        }
        status.sampleBackfillPendingRoots = reader.Varint();
        status.sampleBackfillRootsTotal = reader.Varint();
        status.sampleBackfillKnown = true;
        // v41 tail: heavy-lane backfill progress pair.  A v40 daemon ends the
        // frame right here; a frame that stops inside the pair trips the
        // truncation check.
        if (reader.AtEnd()) {
            return status;
        }
        status.heavyBackfillPendingRoots = reader.Varint();
        status.heavyBackfillRootsTotal = reader.Varint();
        status.heavyBackfillKnown = true;
        // v44 media-tool tail.  A v43 daemon ends the frame right here and
        // leaves `mediaToolsKnown` false; a frame that stops inside the group
        // trips the reader's truncation check like every other trailing field.
        if (protocolMinor >= MediaToolsMinor) {
            if (reader.AtEnd()) {
                return status;
            }
            status.mediaToolsKnown = reader.Byte() != 0;
            status.ffmpegAvailable = reader.Byte() != 0;
            status.ffprobeAvailable = reader.Byte() != 0;
            if (reader.Byte() != 0) {
                status.ffmpegPath = reader.String();
            }
            if (reader.Byte() != 0) {
                status.ffprobePath = reader.String();
            }
        }
        // Every field above mirrors the Rust struct in order, so a correct peer
        // ends exactly here.  Anything left over means the per-record or
        // trailing layout drifted on one side; refusing beats returning a
        // status built from someone else's bytes.
        if (!reader.AtEnd()) {
            throw std::runtime_error{ "trailing IPC index-status data" };
        }
        return status;
    }

    void SearchClient::CancelSearch(std::uint64_t requestId)
    {
        if (requestId == 0) {
            throw std::invalid_argument{ "request id is required" };
        }
        RequestControl(CancelSearchRequestMessageType, EncodeCancelSearch(requestId));
    }

    void SearchClient::CancelDocumentPreview(std::uint64_t requestId)
    {
        if (requestId == 0) {
            throw std::invalid_argument{ "request id is required" };
        }
        RequestControl(CancelDocumentPreviewRequestMessageType,
            EncodeCancelDocumentPreview(requestId));
    }

    std::vector<std::wstring> SearchClient::Capabilities()
    {
        ControlReply reply = RequestControl(CapabilitiesRequestMessageType, EncodeCapabilities());
        if (reply.messageType != CapabilitiesListMessageType) {
            throw std::runtime_error{ "unexpected capabilities response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseCapabilitiesList) {
            throw std::runtime_error{ "unexpected capabilities payload" };
        }
        const std::uint64_t count = reader.Varint();
        if (count > 128) {
            throw std::runtime_error{ "IPC capability count is invalid" };
        }
        std::vector<std::wstring> capabilities;
        capabilities.reserve(static_cast<std::size_t>(count));
        for (std::uint64_t index = 0; index < count; ++index) {
            capabilities.push_back(reader.String());
        }
        return capabilities;
    }

    std::wstring SearchClient::ClearPreviewCache()
    {
        return ReadIndexControlAck(
            RequestControl(ClearPreviewCacheRequestMessageType, EncodeClearPreviewCache()),
            L"clear preview cache");
    }

    std::vector<std::wstring> SearchClient::GetExcludeDirs()
    {
        return GetIndexStatus().excludeDirs;
    }

    std::wstring SearchClient::GetSetting(std::wstring const& key)
    {
        if (key.empty()) {
            throw std::invalid_argument{ "setting key is required" };
        }
        ControlReply reply = RequestControl(GetSettingRequestMessageType, EncodeGetSetting(key));
        if (reply.messageType != SettingMessageType) {
            throw std::runtime_error{ "unexpected setting response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseSetting) {
            throw std::runtime_error{ "unexpected setting payload" };
        }
        if (key != reader.String()) {
            throw std::runtime_error{ "setting key mismatch" };
        }
        const std::uint8_t present = reader.Byte();
        if (present > 1) {
            throw std::runtime_error{ "setting option is invalid" };
        }
        const std::wstring value = present == 0 ? std::wstring{} : reader.String();
        if (reader.Offset() != reply.payload.size()) {
            throw std::runtime_error{ "trailing IPC setting data" };
        }
        return value;
    }

    std::wstring SearchClient::PutSetting(std::wstring const& key, std::wstring const& value)
    {
        if (key.empty()) {
            throw std::invalid_argument{ "setting key is required" };
        }
        ControlReply reply = RequestControl(PutSettingRequestMessageType,
            EncodePutSetting(key, value));
        if (reply.messageType != AckMessageType) {
            throw std::runtime_error{ "unexpected put-setting response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseAck) {
            throw std::runtime_error{ "unexpected put-setting payload" };
        }
        return reader.String();
    }

    std::wstring SearchClient::DeleteSetting(std::wstring const& key)
    {
        if (key.empty()) {
            throw std::invalid_argument{ "setting key is required" };
        }
        ControlReply reply = RequestControl(DeleteSettingRequestMessageType,
            EncodeDeleteSetting(key));
        if (reply.messageType != AckMessageType) {
            throw std::runtime_error{ "unexpected delete-setting response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseAck) {
            throw std::runtime_error{ "unexpected delete-setting payload" };
        }
        return reader.String();
    }

    std::wstring SearchClient::AddRoot(std::wstring const& root, std::wstring const& label)
    {
        if (root.empty() || label.empty()) {
            throw std::invalid_argument{ "root path and label are required" };
        }
        ControlReply reply = RequestControl(AddRootRequestMessageType, EncodeAddRoot(root, label));
        if (reply.messageType != AckMessageType) {
            throw std::runtime_error{ "unexpected add-root response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseAck) {
            throw std::runtime_error{ "unexpected add-root payload" };
        }
        const std::wstring message = reader.String();
        if (reader.Offset() != reply.payload.size()) {
            throw std::runtime_error{ "trailing IPC add-root data" };
        }
        return message;
    }

    std::wstring SearchClient::RemoveRoot(std::int64_t rootId)
    {
        if (rootId <= 0) {
            throw std::invalid_argument{ "root id is invalid" };
        }
        ControlReply reply = RequestControl(RemoveRootRequestMessageType, EncodeRemoveRoot(rootId));
        if (reply.messageType != AckMessageType) {
            throw std::runtime_error{ "unexpected remove-root response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseAck) {
            throw std::runtime_error{ "unexpected remove-root payload" };
        }
        return reader.String();
    }

    std::wstring SearchClient::SetRoot(std::int64_t rootId, bool enabled)
    {
        if (rootId <= 0) {
            throw std::invalid_argument{ "root id is invalid" };
        }
        ControlReply reply = RequestControl(SetRootRequestMessageType,
            EncodeSetRoot(rootId, enabled));
        if (reply.messageType != AckMessageType) {
            throw std::runtime_error{ "unexpected set-root response" };
        }
        ByteReader reader{ reply.payload };
        if (reader.Varint() != ResponseAck) {
            throw std::runtime_error{ "unexpected set-root payload" };
        }
        return reader.String();
    }

    std::wstring SearchClient::PauseIndexing()
    {
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType, EncodeIndexControlAction(IndexActionPause)),
            L"indexing pause");
    }

    std::wstring SearchClient::ResumeIndexing()
    {
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType, EncodeIndexControlAction(IndexActionResume)),
            L"indexing resume");
    }

    std::wstring SearchClient::ReconcileRoot(std::int64_t rootId)
    {
        if (rootId <= 0) {
            throw std::invalid_argument{ "root id is invalid" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeIndexControlRoot(IndexActionReconcileRoot, rootId)),
            L"root reconcile");
    }

    std::wstring SearchClient::RescanRoot(std::int64_t rootId)
    {
        if (rootId <= 0) {
            throw std::invalid_argument{ "root id is invalid" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeIndexControlRoot(IndexActionRescanRoot, rootId)),
            L"root rescan");
    }

    std::wstring SearchClient::SetIncludeHidden(bool includeHidden)
    {
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeIndexControlFlag(IndexActionSetIncludeHidden, includeHidden)),
            L"hidden-file policy");
    }

    std::wstring SearchClient::SetIndexMode(std::wstring const& mode)
    {
        std::wstring normalized;
        normalized.reserve(mode.size());
        for (wchar_t character : mode) {
            normalized.push_back(static_cast<wchar_t>(std::towlower(character)));
        }
        std::uint64_t modeTag = 0;
        if (normalized == L"quiet") {
            modeTag = 1;
        }
        else if (normalized == L"fast") {
            modeTag = 2;
        }
        else if (normalized != L"auto") {
            throw std::invalid_argument{ "index mode is invalid" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType, EncodeIndexControlMode(modeTag)),
            L"index mode");
    }

    std::wstring SearchClient::SetExcludeDirs(std::vector<std::wstring> const& directories)
    {
        if (directories.size() > MaxExcludeRules) {
            throw std::invalid_argument{ "too many exclude rules" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeIndexControlExcludeDirs(directories)),
            L"exclude policy");
    }

    std::wstring SearchClient::SetAnalysisLanes(bool l2, bool l2Clip, bool videoFrames,
        std::uint64_t videoAsrSeconds, bool concepts)
    {
        // The daemon clamps this too, but refusing here keeps an out-of-range value
        // from ever reaching the wire and matches the range the settings box offers.
        if (videoAsrSeconds > 3600) {
            throw std::invalid_argument{ "video ASR seconds is out of range" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeIndexControlAnalysisLanes(
                    l2, l2Clip, videoFrames, videoAsrSeconds, concepts)),
            L"analysis lanes");
    }

    std::wstring SearchClient::SetIdlePolicy(bool idleOnly, std::uint64_t intervalSecs)
    {
        // The daemon clamps this too, but refusing here keeps an out-of-range
        // value off the wire.  The GUI always sends the 300 s floor.
        if (intervalSecs < 300 || intervalSecs > 3600) {
            throw std::invalid_argument{ "idle probe interval is out of range" };
        }
        return ReadIndexControlAck(
            RequestControl(IndexControlRequestMessageType,
                EncodeSetIdlePolicy(idleOnly, intervalSecs)),
            L"idle policy");
    }

    std::optional<FileNote> SearchClient::GetFileNote(std::wstring const& path, std::wstring& error)
    {
        error.clear();
        try {
            ControlReply reply = RequestControl(GetFileNoteRequestMessageType,
                EncodeGetFileNote(path));
            if (reply.messageType != FileNoteReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC note response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseFileNote) {
                throw std::runtime_error{ "unexpected IPC note payload" };
            }
            std::optional<FileNote> note;
            if (reader.Byte() != 0) {
                FileNote value;
                value.id = reader.SignedVarint();
                value.path = reader.String();
                value.title = reader.String();
                value.body = reader.String(MaxNoteBodyBytes);
                value.createdMs = reader.SignedVarint();
                value.updatedMs = reader.SignedVarint();
                note = std::move(value);
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC note data" };
            }
            return note;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return std::nullopt;
        }
    }

    std::optional<bool> SearchClient::GetFileFavorite(std::wstring const& path, std::wstring& error)
    {
        error.clear();
        try {
            ControlReply reply = RequestControl(GetFileFavoriteRequestMessageType,
                EncodeGetFileFavorite(path));
            if (reply.messageType != FileFavoriteReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC favorite response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseFileFavorite) {
                throw std::runtime_error{ "unexpected IPC favorite payload" };
            }
            const bool favorite = reader.Byte() != 0;
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC favorite data" };
            }
            return favorite;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return std::nullopt;
        }
    }

    std::vector<std::wstring> SearchClient::GetFileTags(std::wstring const& path, std::wstring& error)
    {
        error.clear();
        std::vector<std::wstring> tags;
        try {
            ControlReply reply = RequestControl(GetFileTagsRequestMessageType,
                EncodeGetFileTags(path));
            if (reply.messageType != FileTagsReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC tags response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseFileTags) {
                throw std::runtime_error{ "unexpected IPC tags payload" };
            }
            reader.String(); // FileTagView::path, the request path echoed back
            const std::uint64_t tagCount = reader.Varint();
            if (tagCount > MaxTags) {
                throw std::runtime_error{ "IPC tag count is invalid" };
            }
            tags.reserve(static_cast<std::size_t>(tagCount));
            for (std::uint64_t index = 0; index < tagCount; ++index) {
                tags.push_back(reader.String());
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC tags data" };
            }
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            tags.clear();
        }
        return tags;
    }

    std::vector<SearchResult> SearchClient::FindDuplicates(std::uint64_t rootId,
        std::uint64_t objectId, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            return RequestHitList(DuplicatesRequestMessageType,
                EncodeNeighbourRequest(RequestDuplicates, rootId, objectId, topK),
                DuplicateListMessageType, ResponseDuplicateList, MaxInsightHits, L"duplicate");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<SearchResult> SearchClient::FindSimilar(std::uint64_t rootId,
        std::uint64_t objectId, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            return RequestHitList(SimilarToRequestMessageType,
                EncodeNeighbourRequest(RequestSimilarTo, rootId, objectId, topK),
                SimilarListMessageType, ResponseSimilarList, MaxInsightHits, L"similar");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<SearchResult> SearchClient::FindPhotoSimilar(std::uint64_t rootId,
        std::uint64_t objectId, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            return RequestHitList(PhotoSimilarRequestMessageType,
                EncodeNeighbourRequest(RequestPhotoSimilar, rootId, objectId, topK),
                PhotoSimilarListMessageType, ResponsePhotoSimilarList, MaxInsightHits,
                L"photo similarity");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<SearchResult> SearchClient::FindVideoSimilar(std::uint64_t rootId,
        std::uint64_t objectId, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            return RequestHitList(VideoSimilarRequestMessageType,
                EncodeNeighbourRequest(RequestVideoSimilar, rootId, objectId, topK),
                VideoSimilarListMessageType, ResponseVideoSimilarList, MaxInsightHits,
                L"video similarity");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<SearchResult> SearchClient::FindTimeNeighbors(std::uint64_t rootId,
        std::uint64_t objectId, std::int64_t windowMs, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            // Doc 17.3: a scope of zero means "unrestricted", which the backend
            // must never receive as a full-index scan, so it is rejected here.
            if (windowMs <= 0) {
                throw std::invalid_argument{ "time window is invalid" };
            }
            return RequestHitList(TimeNeighborsRequestMessageType,
                EncodeTimeNeighbors(rootId, objectId, windowMs, topK),
                SimilarListMessageType, ResponseSimilarList, MaxInsightHits, L"time neighbours");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<SearchResult> SearchClient::ExpandContentGroup(
        std::array<std::uint8_t, 32> const& token, std::size_t topK, std::wstring& error)
    {
        error.clear();
        try {
            ControlReply reply = RequestControl(ContentGroupRequestMessageType,
                EncodeContentGroup(token, topK));
            if (reply.messageType != ContentGroupListMessageType) {
                throw std::runtime_error{ "unexpected IPC content group response" };
            }
            return DecodeContentGroupPayload(reply.payload, token, MaxInsightHits,
                reply.protocolMinor);
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    std::vector<HierarchyRow> SearchClient::HierarchyDirs(std::wstring const& query,
        std::size_t topK, std::wstring& error)
    {
        error.clear();
        std::vector<HierarchyRow> rows;
        try {
            if (query.empty()) {
                throw std::invalid_argument{ "hierarchy query is empty" };
            }
            ControlReply reply = RequestControl(HierarchyDirsRequestMessageType,
                EncodeHierarchyDirs(query, topK));
            if (reply.messageType != HierarchyDirListMessageType) {
                throw std::runtime_error{ "unexpected IPC hierarchy response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseHierarchyDirList) {
                throw std::runtime_error{ "unexpected IPC hierarchy payload" };
            }
            reader.Varint(); // generation
            reader.String(); // query echo
            const std::uint64_t rowCount = reader.Varint();
            if (rowCount > MaxHierarchyRows) {
                throw std::runtime_error{ "IPC hierarchy row count is invalid" };
            }
            rows.reserve(static_cast<std::size_t>(rowCount));
            for (std::uint64_t index = 0; index < rowCount; ++index) {
                HierarchyRow row;
                row.path = reader.String();
                row.score = reader.Float();
                row.hits = static_cast<std::uint32_t>(reader.Varint());
                rows.push_back(std::move(row));
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC hierarchy data" };
            }
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            rows.clear();
        }
        return rows;
    }

    std::wstring SearchClient::RequestPhotoPreview(std::wstring const& path, std::wstring& error)
    {
        error.clear();
        try {
            ControlReply reply = RequestControl(PhotoPreviewRequestMessageType,
                EncodePhotoPreview(path));
            if (reply.messageType != PreviewPathMessageType) {
                throw std::runtime_error{ "unexpected IPC preview response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponsePreviewPath) {
                throw std::runtime_error{ "unexpected IPC preview payload" };
            }
            std::wstring preview = reader.String();
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC preview data" };
            }
            return preview;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return {};
        }
    }

    bool SearchClient::RequestDocumentPreview(DocumentPreviewRequest const& request,
        DocumentPreviewContent& content, std::wstring& error,
        std::function<void(std::uint64_t)> const& onSent)
    {
        error.clear();
        content = DocumentPreviewContent{};
        try {
            // rootId 0 is the documented "resolve from the object" form: the
            // search wire carries no root id and an object id names exactly
            // one physical path. Only the object is a hard identity.
            if (request.objectId == 0) {
                throw std::invalid_argument{ "document preview object id is invalid" };
            }
            if (request.path.empty() || Utf8ByteLength(request.path) > MaxRequestPathBytes) {
                throw std::invalid_argument{ "document preview path is invalid" };
            }
            if (request.maxChars == 0 || request.maxChars > MaxPreviewChars) {
                throw std::invalid_argument{ "document preview text budget is invalid" };
            }
            switch (request.locator.kind) {
            case DocumentPreviewLocatorKind::Page:
                if (request.locator.page == 0) {
                    throw std::invalid_argument{ "document preview page is invalid" };
                }
                break;
            case DocumentPreviewLocatorKind::Slide:
                if (request.locator.slide == 0) {
                    throw std::invalid_argument{ "document preview slide is invalid" };
                }
                break;
            case DocumentPreviewLocatorKind::Section:
                if (request.locator.section.empty()
                    || Utf8ByteLength(request.locator.section) > MaxPreviewSectionLength) {
                    throw std::invalid_argument{ "document preview section is invalid" };
                }
                break;
            case DocumentPreviewLocatorKind::None:
                break;
            }
            ControlReply reply = RequestControl(DocumentPreviewRequestMessageType,
                EncodeDocumentPreview(request), false,
                std::chrono::milliseconds{ DefaultControlTimeoutMs }, onSent);
            if (reply.messageType != DocumentPreviewReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC document preview response" };
            }
            content = DecodeDocumentPreview(reply.payload, reply.protocolMinor);
            // The reply echoes the object it answered for; a different id would mean
            // the preview panel shows text from a file the user did not select.
            if (content.objectId != request.objectId) {
                throw std::runtime_error{ "IPC document preview answered a different object" };
            }
            return true;
        }
        catch (std::exception const& failure) {
            content = DocumentPreviewContent{};
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::ReanalyzeObject(std::uint64_t rootId, std::uint64_t objectId,
        ReanalyzeJobStatus& status, std::wstring& error)
    {
        error.clear();
        status = ReanalyzeJobStatus{};
        try {
            // messages.rs rejects object_id 0; root_id 0 is legal because the
            // daemon resolves the root from the object itself.
            if (objectId == 0) {
                throw std::invalid_argument{ "reanalyze object id is invalid" };
            }
            ControlReply reply = RequestControl(ReanalyzeObjectRequestMessageType,
                EncodeReanalyzeObject(rootId, objectId));
            if (reply.messageType != ReanalyzeObjectReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC reanalyze response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseReanalyzeStatus) {
                throw std::runtime_error{ "unexpected IPC reanalyze payload" };
            }
            status.rootId = reader.Varint();
            status.objectId = reader.Varint();
            status.queued = reader.Byte() != 0;
            const std::uint64_t state = reader.Varint();
            // The daemon enumerates exactly Absent/Pending/Done/Failed.  Any
            // other value is a shape this client does not know, so the status
            // is refused rather than rendered as Absent.
            if (state > static_cast<std::uint64_t>(ReanalyzeJobState::Failed)) {
                throw std::runtime_error{ "unexpected IPC reanalyze state" };
            }
            status.state = static_cast<ReanalyzeJobState>(state);
            status.errorCode = reader.Byte();
            // The queue caps every per-root counter at u32, so a wider varint
            // is a frame this client cannot represent; refusing it keeps the
            // GUI from drawing a silently truncated "0 pending".
            const auto counter = [&reader]() {
                const std::uint64_t value = reader.Varint();
                if (value > std::numeric_limits<std::uint32_t>::max()) {
                    throw std::runtime_error{ "IPC reanalyze counter is out of range" };
                }
                return static_cast<std::uint32_t>(value);
            };
            status.rootPending = counter();
            status.rootDone = counter();
            status.rootFailed = counter();
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC reanalyze data" };
            }
            // The reply echoes the pair the queue acted on; a different object
            // would mean the GUI reports a job for a file the user did not pick.
            // root_id 0 asks the daemon to resolve the owner from the object,
            // so only a caller-chosen root is echoed back and checked.
            if (rootId != 0 && status.rootId != rootId) {
                throw std::runtime_error{ "IPC reanalyze answered a different root" };
            }
            if (status.objectId != objectId) {
                throw std::runtime_error{ "IPC reanalyze answered a different object" };
            }
            return true;
        }
        catch (std::exception const& failure) {
            status = ReanalyzeJobStatus{};
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::PutSmartCollection(SavedSearch const& search, std::wstring& error)
    {
        error.clear();
        try {
            const std::size_t titleBytes = Utf8ByteLength(search.title);
            const std::size_t queryBytes = Utf8ByteLength(search.query);
            const std::size_t filterBytes = Utf8ByteLength(search.filter);
            const std::size_t viewBytes = Utf8ByteLength(search.view);
            if (search.title.empty() || titleBytes > MaxSavedTitleBytes) {
                throw std::invalid_argument{ "saved search title is invalid" };
            }
            if (search.query.empty() || queryBytes > MaxSavedQueryBytes) {
                throw std::invalid_argument{ "saved search query is invalid" };
            }
            if (filterBytes > MaxSavedQueryBytes) {
                throw std::invalid_argument{ "saved search filter is invalid" };
            }
            if (viewBytes > MaxSavedViewBytes) {
                throw std::invalid_argument{ "saved search view is invalid" };
            }
            ReadIndexControlAck(RequestControl(PutSmartCollectionRequestMessageType,
                EncodePutSmartCollection(search.title, search.query, search.filter,
                    search.view)),
                L"saved search");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    std::vector<SavedSearch> SearchClient::ListSmartCollections(std::wstring& error)
    {
        error.clear();
        std::vector<SavedSearch> saved;
        try {
            ControlReply reply = RequestControl(ListSmartCollectionsRequestMessageType,
                EncodeListSmartCollections());
            if (reply.messageType != SmartCollectionListMessageType) {
                throw std::runtime_error{ "unexpected IPC saved search response" };
            }
            saved = DecodeSavedSearches(reply.payload);
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            saved.clear();
        }
        return saved;
    }

    bool SearchClient::DeleteSmartCollection(std::int64_t id, std::wstring& error)
    {
        error.clear();
        try {
            if (id <= 0) {
                // validate_positive_id rejects the same value on the daemon side.  Refusing it
                // here costs nothing and keeps a stale row from costing a round trip, so the
                // message the person reads does not depend on whether a daemon was reachable.
                throw std::invalid_argument{ "saved search id is invalid" };
            }
            ReadIndexControlAck(RequestControl(DeleteSmartCollectionRequestMessageType,
                EncodeDeleteSmartCollection(id)), L"deleted saved search");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::PutFileFavorite(std::wstring const& path, bool favorite,
        std::wstring& error)
    {
        error.clear();
        try {
            RequireWritablePath(path);
            // Both outcomes of the daemon's set_file_favorite answer Ack, so this returns
            // "the daemon accepted the request", never "the state is now X".  The caller
            // re-reads GetFileFavorite and reports the state it actually saw.
            ReadIndexControlAck(RequestControl(PutFileFavoriteRequestMessageType,
                EncodePutFileFavorite(path, favorite)), L"favorite");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::PutFileNote(std::wstring const& path, std::wstring const& title,
        std::wstring const& body, std::wstring& error)
    {
        error.clear();
        try {
            RequireWritablePath(path);
            const std::size_t titleBytes = Utf8ByteLength(title);
            if (titleBytes == 0 || titleBytes > MaxRequestTitleBytes) {
                // messages.rs EmptyTitle on the low end, the frame writer's own string cap on
                // the high end.  Checked here so the person reads one client message instead
                // of a conversion failure from halfway through the encode.
                throw std::invalid_argument{ "note title is invalid" };
            }
            if (Utf8ByteLength(body) > MaxNoteWriteBytes) {
                throw std::invalid_argument{ "note body is too large" };
            }
            ControlReply reply = RequestControl(PutFileNoteRequestMessageType,
                EncodePutFileNote(path, title, body));
            if (reply.messageType != NoteReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC note write response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseNoteStored) {
                throw std::invalid_argument{ "unexpected IPC note write payload" };
            }
            if (reader.SignedVarint() <= 0) {
                // Response::NoteStored carries the note_files row id, which SQLite numbers from
                // one.  A non-positive id is not a stored note, so the GUI must not report a
                // save it cannot point at.
                throw std::invalid_argument{ "IPC note write id is invalid" };
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::invalid_argument{ "trailing IPC note write data" };
            }
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::DeleteFileNote(std::wstring const& path, std::wstring& error)
    {
        error.clear();
        try {
            RequireWritablePath(path);
            // ps-engine answers Error ("no note attached to ...") when the binding was already
            // gone, which RequestControl turns into `error`.  That is the honest outcome of a
            // remove that raced another remove, so it is reported rather than swallowed.
            ReadIndexControlAck(RequestControl(DeleteFileNoteRequestMessageType,
                EncodeDeleteFileNote(path)), L"file note");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::PutFileTag(std::wstring const& path, std::wstring const& tag,
        std::wstring& error)
    {
        error.clear();
        try {
            RequireWritablePath(path);
            RequireWritableTag(tag);
            // ps-business add_file_tag is idempotent and both outcomes answer Ack, so this only
            // ever means "the daemon accepted the tag"; the Action Panel re-reads GetFileTags
            // and renders the state it actually saw (doc 68).
            ReadIndexControlAck(RequestControl(PutFileTagRequestMessageType,
                EncodePutFileTag(path, tag)), L"file tag");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::DeleteFileTag(std::wstring const& path, std::wstring const& tag,
        std::wstring& error)
    {
        error.clear();
        try {
            RequireWritablePath(path);
            RequireWritableTag(tag);
            ReadIndexControlAck(RequestControl(DeleteFileTagRequestMessageType,
                EncodeDeleteFileTag(path, tag)), L"file tag");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    std::vector<CollectionInfo> SearchClient::ListCollections(std::wstring& error)
    {
        error.clear();
        std::vector<CollectionInfo> collections;
        try {
            ControlReply reply = RequestControl(ListCollectionsRequestMessageType,
                EncodeListCollections());
            if (reply.messageType != CollectionListMessageType) {
                throw std::runtime_error{ "unexpected IPC collection list response" };
            }
            collections = DecodeCollections(reply, ResponseCollectionList, true, L"collection list");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            collections.clear();
        }
        return collections;
    }

    std::vector<CollectionInfo> SearchClient::GetFileCollections(std::wstring const& path,
        std::wstring& error)
    {
        error.clear();
        std::vector<CollectionInfo> collections;
        try {
            RequireWritablePath(path);
            ControlReply reply = RequestControl(GetFileCollectionsRequestMessageType,
                EncodeGetFileCollections(path));
            if (reply.messageType != FileCollectionsListMessageType) {
                throw std::runtime_error{ "unexpected IPC file collections response" };
            }
            collections = DecodeCollections(reply, ResponseFileCollections, false, L"file collections");
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            collections.clear();
        }
        return collections;
    }

    bool SearchClient::AddFileToCollection(std::int64_t collectionId, std::wstring const& path,
        std::wstring& error)
    {
        error.clear();
        try {
            RequireCollectionId(collectionId);
            RequireWritablePath(path);
            // ps-business add_file_to_collection is idempotent and refuses a collection id that
            // does not exist, so a rejected write leaves the panel rendering the state it read
            // before rather than a membership nobody confirmed (doc 25.2).
            ReadIndexControlAck(RequestControl(AddFileToCollectionRequestMessageType,
                EncodeCollectionMembership(RequestAddFileToCollection, collectionId, path)),
                L"collection membership");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::RemoveFileFromCollection(std::int64_t collectionId,
        std::wstring const& path, std::wstring& error)
    {
        error.clear();
        try {
            RequireCollectionId(collectionId);
            RequireWritablePath(path);
            ReadIndexControlAck(RequestControl(RemoveFileFromCollectionRequestMessageType,
                EncodeCollectionMembership(RequestRemoveFileFromCollection, collectionId, path)),
                L"collection membership");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    std::optional<std::int64_t> SearchClient::CreateCollection(std::wstring const& title,
        std::wstring& error)
    {
        error.clear();
        try {
            const std::size_t titleBytes = Utf8ByteLength(title);
            // messages.rs validate_short_title on the low end and MAX_LABEL_LEN on the high;
            // the frame writer's own string cap is far above both, so nothing is half written.
            if (titleBytes == 0 || titleBytes > MaxCollectionTitleBytes) {
                throw std::invalid_argument{ "collection title is invalid" };
            }
            ControlReply reply = RequestControl(CreateCollectionRequestMessageType,
                EncodeCreateCollection(title, std::wstring{}));
            if (reply.messageType != CollectionStoredMessageType) {
                throw std::runtime_error{ "unexpected IPC collection create response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseCollectionStored) {
                throw std::runtime_error{ "unexpected IPC collection create payload" };
            }
            const std::int64_t id = reader.SignedVarint();
            if (id <= 0) {
                // Response::CollectionStored carries the SQLite row id.  Anything else is not a
                // collection the caller may add a file to.
                throw std::runtime_error{ "IPC collection id is invalid" };
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC collection create data" };
            }
            return id;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return std::nullopt;
        }
    }

    std::vector<ModelLane> SearchClient::QueryModelStatus(std::wstring& error)
    {
        error.clear();
        std::vector<ModelLane> lanes;
        try {
            ControlReply reply = RequestControl(ModelStatusRequestMessageType, EncodeModelStatus());
            if (reply.messageType != ModelStatusReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC model status response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseModelStatus) {
                throw std::runtime_error{ "unexpected IPC model status payload" };
            }
            // ModelStatus is a fixed six-lane struct; the order mirrors messages.rs.
            constexpr wchar_t const* names[] = { L"bge", L"ocr", L"det", L"clip", L"vlm", L"asr" };
            for (wchar_t const* name : names) {
                ModelLane lane;
                lane.name = name;
                lane.ready = reader.Byte() != 0;
                // v38 inserts `enabled` here. A v37 daemon has no such byte,
                // so it is read as "enabled" and the old payload stays legible.
                lane.enabled = reply.protocolMinor >= ModelLaneEnabledMinor
                    ? reader.Byte() != 0
                    : true;
                lane.detail = reader.String();
                lanes.push_back(std::move(lane));
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC model status data" };
            }
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            lanes.clear();
        }
        return lanes;
    }

    bool SearchClient::StartModelDownload(std::vector<std::wstring> const& ids,
        std::wstring const& sourceKind, std::wstring const& mirrorTemplate,
        std::wstring& error)
    {
        error.clear();
        try {
            ReadIndexControlAck(RequestControl(ModelDownloadStartMessageType,
                EncodeModelDownloadStart(ids, sourceKind, mirrorTemplate)),
                L"model download start");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    bool SearchClient::CancelModelDownload(std::vector<std::wstring> const& ids,
        std::wstring& error)
    {
        error.clear();
        try {
            ReadIndexControlAck(RequestControl(ModelDownloadCancelMessageType,
                EncodeModelDownloadCancel(ids)),
                L"model download cancel");
            return true;
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            return false;
        }
    }

    std::vector<ModelDownloadRow> SearchClient::QueryModelDownloadStatus(std::wstring& error)
    {
        error.clear();
        std::vector<ModelDownloadRow> rows;
        try {
            ControlReply reply = RequestControl(ModelDownloadStatusMessageType,
                EncodeModelDownloadStatus());
            if (reply.messageType != ModelDownloadStatusReplyMessageType) {
                throw std::runtime_error{ "unexpected IPC model download response" };
            }
            ByteReader reader{ reply.payload };
            if (reader.Varint() != ResponseModelDownloadStatus) {
                throw std::runtime_error{ "unexpected IPC model download payload" };
            }
            const std::uint64_t count = reader.Varint();
            if (count > MaxDownloadRows) {
                throw std::runtime_error{ "IPC model download row count is invalid" };
            }
            rows.reserve(static_cast<std::size_t>(count));
            for (std::uint64_t index = 0; index < count; ++index) {
                ModelDownloadRow row;
                row.id = reader.String(MaxDownloadIdBytes);
                const std::uint64_t state = reader.Varint();
                if (state > 6) {
                    throw std::runtime_error{ "IPC model download state is invalid" };
                }
                row.state = static_cast<ModelDownloadState>(state);
                row.done = reader.Varint();
                row.total = reader.Varint();
                row.resumeBytes = reader.Varint();
                row.message = reader.String(MaxDownloadMessageBytes);
                rows.push_back(std::move(row));
            }
            if (reader.Offset() != reply.payload.size()) {
                throw std::runtime_error{ "trailing IPC model download data" };
            }
        }
        catch (std::exception const& failure) {
            error = FailureMessage(failure);
            rows.clear();
        }
        return rows;
    }

    namespace
    {
        // Names carry a Filter prefix because this translation unit already owns a wide
        // helpers collection at namespace scope (LowerAscii and friends live in wire).
        bool FilterTextIsBlank(std::wstring const& value)
        {
            for (wchar_t const character : value) {
                if (!iswspace(character)) {
                    return false;
                }
            }
            return true;
        }

        wchar_t FilterLowerAscii(wchar_t const character)
        {
            return (character >= L'A' && character <= L'Z')
                ? static_cast<wchar_t>(character + 32)
                : character;
        }

        std::wstring FilterLower(std::wstring const& value)
        {
            std::wstring lowered;
            lowered.reserve(value.size());
            for (wchar_t const character : value) {
                lowered.push_back(FilterLowerAscii(character));
            }
            return lowered;
        }

        // messages.rs validate_extension_filter: non-empty, no separator, no dot, no
        // whitespace or control character, at most MAX_EXTENSION_LEN bytes.
        bool ExtensionFilterIsLegal(std::wstring const& value)
        {
            if (value.empty() || value.size() > MaxExtensionFilterLen) {
                return false;
            }
            for (wchar_t const character : value) {
                if (character == L'.' || character == L'/' || character == L'\\'
                    || character < 0x20 || character == 0x7F || iswspace(character)) {
                    return false;
                }
            }
            return true;
        }

        // messages.rs SEARCH_FILTER_KINDS: the wire only accepts these six.  A search hit
        // can legitimately carry a richer kind (image, video, document), so a kind pick that
        // is outside the vocabulary is dropped instead of letting the daemon reject the
        // whole request with UnknownFilterKind.
        bool KindFilterIsKnown(std::wstring const& value)
        {
            static constexpr wchar_t const* Known[] = {
                L"file", L"note", L"bookmark", L"collection", L"schedule", L"setting"
            };
            for (wchar_t const* kind : Known) {
                if (value == kind) {
                    return true;
                }
            }
            return false;
        }

        void RequireEpochFits(std::uint64_t const value)
        {
            if (value > MaxFilterEpochMs) {
                throw std::invalid_argument{ "search time filter is out of range" };
            }
        }
    }

    std::vector<SearchFilterToken> PlanSearchFilters(SearchFilters const& filters)
    {
        std::vector<SearchFilterToken> plan;
        for (auto const& extension : filters.extensions) {
            std::wstring const lowered = FilterLower(extension);
            if (!ExtensionFilterIsLegal(lowered)) {
                continue;
            }
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::Extension, lowered, 0 });
        }
        for (auto const& kind : filters.kinds) {
            std::wstring const lowered = FilterLower(kind);
            if (!KindFilterIsKnown(lowered)) {
                continue;
            }
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::Kind, lowered, 0 });
        }
        if (filters.rootId && *filters.rootId != 0) {
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::RootId, std::wstring{}, *filters.rootId });
        }
        if (filters.modifiedAfterMs != 0) {
            RequireEpochFits(filters.modifiedAfterMs);
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::MTimeStart, std::wstring{}, filters.modifiedAfterMs });
        }
        // The daemon answers MtimeRangeReversed for a reversed window, so a window that
        // closed before it opened keeps only its start rather than failing the query.
        if (filters.modifiedBeforeMs && *filters.modifiedBeforeMs != 0
            && *filters.modifiedBeforeMs >= filters.modifiedAfterMs) {
            RequireEpochFits(*filters.modifiedBeforeMs);
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::MTimeEnd, std::wstring{}, *filters.modifiedBeforeMs });
        }
        if (!filters.pathPrefix.empty()) {
            // A blank or embedded-NUL prefix is a caller bug, not "no filter": silently
            // dropping it would widen the result set, so it surfaces as an error instead.
            if (FilterTextIsBlank(filters.pathPrefix)
                || filters.pathPrefix.find(L'\0') != std::wstring::npos
                || filters.pathPrefix.size() > MaxPathPrefixFilterChars) {
                throw std::invalid_argument{ "search path filter is invalid" };
            }
            plan.push_back(SearchFilterToken{ SearchFilterTokenKind::PathPrefix, filters.pathPrefix, 0 });
        }
        if (plan.size() > MaxSearchFilters) {
            throw std::invalid_argument{ "too many search filters" };
        }
        return plan;
    }

    void WriteSearchFilters(wire::ByteWriter& writer, SearchFilters const& filters)
    {
        // SearchFilter is serialized by postcard variant index, which is its declaration
        // order in crates/ps-ipc/src/messages.rs: Extension 0, RootId 1, Kind 2,
        // MTimeStart 3, MTimeEnd 4, SizeMin 5, SizeMax 6, PathPrefix 7.
        std::vector<SearchFilterToken> const plan = PlanSearchFilters(filters);
        writer.Varint(plan.size());
        for (auto const& token : plan) {
            switch (token.kind) {
            case SearchFilterTokenKind::Extension:
                writer.Varint(SearchFilterExtension);
                writer.String(token.text);
                break;
            case SearchFilterTokenKind::RootId:
                writer.Varint(SearchFilterRootId);
                writer.Varint(token.number);
                break;
            case SearchFilterTokenKind::Kind:
                writer.Varint(SearchFilterKind);
                writer.String(token.text);
                break;
            case SearchFilterTokenKind::MTimeStart:
                writer.Varint(SearchFilterMTimeStart);
                writer.SignedVarint(static_cast<std::int64_t>(token.number));
                break;
            case SearchFilterTokenKind::MTimeEnd:
                writer.Varint(SearchFilterMTimeEnd);
                writer.SignedVarint(static_cast<std::int64_t>(token.number));
                break;
            case SearchFilterTokenKind::PathPrefix:
                writer.Varint(SearchFilterPathPrefix);
                writer.String(token.text);
                break;
            default:
                throw std::logic_error{ "unknown search filter token" };
            }
        }
    }
}

