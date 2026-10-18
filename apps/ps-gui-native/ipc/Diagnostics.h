#pragma once
#include <chrono>
#include <cstdint>
#include <deque>
#include <mutex>
#include <string>

namespace omni::diag
{
    enum class TraceKind : std::uint8_t
    {
        Search,
        Show,
        Hide,
    };

    struct Trace
    {
        std::uint64_t id{};
        TraceKind kind{ TraceKind::Search };
        std::uint64_t generation{};
        std::size_t queryChars{};
        std::uint32_t firstRows{};
        std::uint32_t renderedRows{};
        std::uint32_t finalRows{};
        bool semantic{};
        bool refine{};
        bool shownMarked{};
        bool firstFrameMarked{};
        bool paintedMarked{};
        std::chrono::steady_clock::time_point submitted{};
        std::chrono::steady_clock::time_point workerStart{};
        std::chrono::steady_clock::time_point requestSent{};
        std::chrono::steady_clock::time_point firstFrame{};
        std::chrono::steady_clock::time_point renderStart{};
        std::chrono::steady_clock::time_point renderDone{};
        std::chrono::steady_clock::time_point finalFrame{};
        std::chrono::steady_clock::time_point shown{};
        std::chrono::steady_clock::time_point painted{};
    };

    // Bounded opt-in latency recorder for the section 4 hot paths. Disabled unless the
    // OMNIREPERE_GUI_DIAG environment variable names an absolute log file, so a normal
    // session performs no diagnostics work and writes no diagnostics IO. Section 32:
    // only durations, row counts and query lengths are recorded, never query text.
    class LatencyLog
    {
    public:
        static LatencyLog& Instance();

        bool Enabled() const;

        std::uint64_t BeginTrace(TraceKind kind);
        void SearchMetadata(std::uint64_t id, std::uint64_t generation,
            std::size_t queryChars, bool semantic, bool refine);
        void WorkerStart(std::uint64_t id);
        void RequestSent(std::uint64_t id);
        void FirstFrame(std::uint64_t id, std::uint32_t rows);
        void RenderStart(std::uint64_t id);
        void RenderDone(std::uint64_t id, std::uint32_t rows, bool terminal);
        void FinalFrame(std::uint64_t id, std::uint32_t rows);
        void MarkShown(std::uint64_t id);
        void MarkPainted(std::uint64_t id);

    private:
        LatencyLog();
        LatencyLog(LatencyLog const&) = delete;
        LatencyLog& operator=(LatencyLog const&) = delete;

        static constexpr std::size_t MaxOpenTraces = 32;
        static constexpr unsigned long long MaxLoggedBytes = 8ull * 1024ull * 1024ull;

        Trace* FindLocked(std::uint64_t id);
        void WriteLocked(Trace const& trace, bool terminal);
        void CompleteLocked(std::uint64_t id);

        bool enabled{};
        void* file{};
        unsigned long long writtenBytes{};
        std::uint64_t nextId{ 1 };
        std::deque<Trace> open;
        std::mutex mutex;
    };
}
