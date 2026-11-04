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
        Filter,
        // The preview column answers a different question from the list: not "how long until the rows
        // changed" but "how long from the arrow key until the picture is on screen".  Those two end at
        // different moments, so they cannot share one trace without one of them being timed against
        // the wrong start.
        Preview,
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
        std::uint32_t tab{};
        std::uint32_t candidates{};
        bool firstFrameMarked{};
        bool paintedMarked{};
        // How many stream frames the reply callback actually saw, plus the bounded ASCII text of the
        // failure that ended the burst, if there was one.  Without them a line reading "rows=0" cannot
        // say whether the daemon answered with nothing, answered with something undecodable, or was
        // never reached at all -- three very different bugs that look identical here.
        std::uint32_t frames{};
        std::string failure{};
        // Preview traces only: 1 when the row asked for a picture and 0 when it settled on text, and
        // the width of the surface that finally arrived.  `painted` carries the present moment, which
        // for a preview is the frame the surface enters the visual tree -- the last moment this plane
        // can name.  The image element's Opened event used to be claimed instead, but it does not fire
        // for an already-decoded WriteableBitmap, which is the only way this column paints.
        std::uint32_t previewKind{};
        std::uint32_t previewWidth{};
        // When the person asked.  Every other mark on a trace is taken inside this process's own code,
        // so a trace opened after the input could never report the wait in front of it.  This is the
        // earliest moment the GUI is able to name -- the keystroke handler, or the moment the show
        // message reached its handler -- and it deliberately does not claim to be the moment the input
        // was queued by the OS, which this plane cannot observe.
        std::chrono::steady_clock::time_point inputAt{};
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

        // Every line the recorder writes carries a millisecond offset from one shared origin (the
        // moment the recorder opened the file).  Durations alone cannot answer "how long did the UI
        // sit idle between the lexical answer and the semantic dispatch" because the two events live
        // in different traces; absolute offsets let a log be sorted and joined after the fact.
        double OriginMs() const;

        std::uint64_t BeginTrace(TraceKind kind);
        void SearchMetadata(std::uint64_t id, std::uint64_t generation,
            std::size_t queryChars, bool semantic, bool refine);
        // Stamps the moment of the input onto a trace that is already open, so the line can report the
        // wait in front of the trace as well as the work inside it.  The first call wins; a trace that
        // has already closed is left alone, because an invented start point is worse than a -1.
        void MarkInputAt(std::uint64_t id, std::chrono::steady_clock::time_point at);
        void WorkerStart(std::uint64_t id);
        void RequestSent(std::uint64_t id);
        void FirstFrame(std::uint64_t id, std::uint32_t rows);
        // Counts one stream frame reaching the caller. A burst that opened, then failed or was cut
        // short, has to be tellable apart from a burst that never opened.
        void CountFrame(std::uint64_t id);
        // Records why an answer came back empty. The text is this program's own (never query text,
        // section 32), it is flattened to one ASCII line and capped, and only the first one sticks.
        void MarkFailure(std::uint64_t id, std::wstring const& message);
        void RenderStart(std::uint64_t id);
        void RenderDone(std::uint64_t id, std::uint32_t rows, bool terminal);
        void FinalFrame(std::uint64_t id, std::uint32_t rows);
        void MarkShown(std::uint64_t id);
        void MarkPainted(std::uint64_t id);
        // A type-filter switch is measured the way an answer is: one line per switch carrying the
        // tab that was asked for, how many rows it was chosen out of and what the repaint cost.
        // The daemon round trip keeps its own search trace, so a switch and its answer never
        // double count each other.
        void FilterMetadata(std::uint64_t id, std::uint32_t tab, std::uint32_t candidates);
        // Preview traces.  The metadata call records what the Active Result asked for; the present mark
        // is the only moment the UI thread can honestly call visible; abandoning closes a trace whose
        // picture never arrived, which reads as presentMs=-1 rather than as a missing row.
        void PreviewMetadata(std::uint64_t id, std::uint64_t generation, std::uint32_t kind);
        void MarkPresented(std::uint64_t id, std::uint32_t surfaceWidth);
        void AbandonTrace(std::uint64_t id);
        // Phase timings are the only way to answer "which part of a repaint costs the frame".  They
        // are opt-in for the same reason the rest of the recorder is: with the environment variable
        // absent, Enabled() is false, no clock is read and nothing is written.
        void Phase(char const* name, std::chrono::steady_clock::duration cost,
            std::uint64_t detail);

    // RAII span over one named phase.  The disabled path costs one bool read and one clock read,
    // which is what lets a phase sit in the paint path of a shipping build.
    class ScopedPhase
    {
    public:
        explicit ScopedPhase(char const* name, std::uint64_t detail = 0)
            : name_(name),
              detail_(detail),
              active_(LatencyLog::Instance().Enabled()),
              start_(std::chrono::steady_clock::now())
        {
        }
        ScopedPhase(ScopedPhase const&) = delete;
        ScopedPhase& operator=(ScopedPhase const&) = delete;
        ~ScopedPhase()
        {
            if (active_) {
                LatencyLog::Instance().Phase(name_, std::chrono::steady_clock::now() - start_,
                    detail_);
            }
        }
        void Detail(std::uint64_t value)
        {
            detail_ = value;
        }

    private:
        char const* name_;
        std::uint64_t detail_;
        bool active_;
        std::chrono::steady_clock::time_point start_;
    };

    // RAII span that reports only when the scope cost reached the declared threshold.  Naming a
    // stall that no phase covers means watching every window message and every dispatcher
    // callback, and an unthresholded span on WM_MOUSEMOVE would write the log full of nothing.
    class ScopedSlowPhase
    {
    public:
        explicit ScopedSlowPhase(char const* name, std::uint32_t thresholdMicroseconds,
            std::uint64_t detail = 0)
            : name_(name),
              threshold_(thresholdMicroseconds),
              detail_(detail),
              active_(LatencyLog::Instance().Enabled()),
              start_(std::chrono::steady_clock::now())
        {
        }
        ScopedSlowPhase(ScopedSlowPhase const&) = delete;
        ScopedSlowPhase& operator=(ScopedSlowPhase const&) = delete;
        ~ScopedSlowPhase()
        {
            if (!active_) {
                return;
            }
            const auto cost = std::chrono::steady_clock::now() - start_;
            if (static_cast<std::uint64_t>(
                    std::chrono::duration_cast<std::chrono::microseconds>(cost).count())
                >= threshold_) {
                LatencyLog::Instance().Phase(name_, cost, detail_);
            }
        }
        void Detail(std::uint64_t value)
        {
            detail_ = value;
        }

    private:
        char const* name_;
        std::uint32_t threshold_;
        std::uint64_t detail_;
        bool active_;
        std::chrono::steady_clock::time_point start_;
    };

    private:
        LatencyLog();
        LatencyLog(LatencyLog const&) = delete;
        LatencyLog& operator=(LatencyLog const&) = delete;

        static constexpr std::size_t MaxOpenTraces = 32;
        static constexpr std::size_t MaxFailureTextBytes = 120;
        static constexpr unsigned long long MaxLoggedBytes = 8ull * 1024ull * 1024ull;

        Trace* FindLocked(std::uint64_t id);
        void WriteLocked(Trace const& trace, bool terminal);
        void CompleteLocked(std::uint64_t id);

        bool enabled{};
        std::chrono::steady_clock::time_point origin{};
        void* file{};
        unsigned long long writtenBytes{};
        std::uint64_t nextId{ 1 };
        std::deque<Trace> open;
        std::mutex mutex;
    };

    // Callers think in phases rather than in singletons, so this keeps a call site no longer than
    // the thing it names.
    using ScopedPhase = LatencyLog::ScopedPhase;
    using ScopedSlowPhase = LatencyLog::ScopedSlowPhase;
}
