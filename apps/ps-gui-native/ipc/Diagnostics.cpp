#include "pch.h"
#include "Diagnostics.h"
#include <cstdio>
#include <fcntl.h>
#include <io.h>
#include <share.h>

namespace omni::diag
{
    namespace
    {
        constexpr wchar_t const* DiagnosticsVariable = L"OMNIREPERE_GUI_DIAG";
        constexpr std::size_t MaxPathLength = 4096;

        double ElapsedMs(std::chrono::steady_clock::time_point const& from,
            std::chrono::steady_clock::time_point const& to)
        {
            if (from.time_since_epoch().count() == 0 || to.time_since_epoch().count() == 0
                || to < from) {
                return -1.0;
            }
            return std::chrono::duration<double, std::milli>(to - from).count();
        }

        // Absolute offset from the recorder origin, or -1 when the mark was never taken.
        double SinceMs(std::chrono::steady_clock::time_point const& origin,
            std::chrono::steady_clock::time_point const& at)
        {
            if (at.time_since_epoch().count() == 0) {
                return -1.0;
            }
            return std::chrono::duration<double, std::milli>(at - origin).count();
        }

        bool IsUsablePath(std::wstring const& path)
        {
            // An absolute file only: no wildcards, no relative path that would depend on
            // whatever the current directory happens to be when the process starts.
            if (path.empty() || path.size() > MaxPathLength) {
                return false;
            }
            if (path.find(L'*') != std::wstring::npos || path.find(L'?') != std::wstring::npos) {
                return false;
            }
            if (path.size() >= 2 && path[1] == L':') {
                return true;
            }
            return path.rfind(L"\\\\", 0) == 0;
        }
    }

    LatencyLog::LatencyLog()
    {
        // Taken before anything else so every process shares one zero point.
        origin = std::chrono::steady_clock::now();
        wchar_t buffer[MaxPathLength + 1]{};
        const DWORD length = GetEnvironmentVariableW(DiagnosticsVariable, buffer,
            static_cast<DWORD>(MaxPathLength));
        if (length == 0 || length > MaxPathLength) {
            return;
        }
        std::wstring const candidate(buffer, length);
        if (!IsUsablePath(candidate)) {
            return;
        }
        // _SH_DENYNO, not the CRT default: a developer or the acceptance harness must be able
        // to tail the log while the launcher is still running.
        int descriptor = -1;
        if (_wsopen_s(&descriptor, candidate.c_str(),
            _O_WRONLY | _O_APPEND | _O_BINARY | _O_CREAT, _SH_DENYNO,
            _S_IREAD | _S_IWRITE) != 0 || descriptor < 0) {
            return;
        }
        FILE* stream = _fdopen(descriptor, "a");
        if (stream == nullptr) {
            // The singleton never retries the open, so leaking one descriptor here is
            // preferable to a possible double close of a descriptor the CRT may own.
            return;
        }
        setvbuf(stream, nullptr, _IONBF, 0);
        file = stream;
        enabled = true;
        // A header per process keeps every measured line attributable to one run/build.
        fprintf(static_cast<FILE*>(file), "# omnirepere-gui-latency pid=%lu\n",
            static_cast<unsigned long>(GetCurrentProcessId()));
    }

    LatencyLog& LatencyLog::Instance()
    {
        // Function-local static: the first use is in MainWindow construction, which is
        // after the CRT is fully initialised, and thread-safe by the standard.
        static LatencyLog instance;
        return instance;
    }

    bool LatencyLog::Enabled() const
    {
        return enabled;
    }

    double LatencyLog::OriginMs() const
    {
        if (origin.time_since_epoch().count() == 0) {
            return -1.0;
        }
        return std::chrono::duration<double, std::milli>(
            std::chrono::steady_clock::now() - origin).count();
    }

    std::uint64_t LatencyLog::BeginTrace(TraceKind kind)
    {
        if (!enabled) {
            return 0;
        }
        std::lock_guard lock{ mutex };
        Trace trace;
        trace.id = nextId++;
        trace.kind = kind;
        trace.submitted = std::chrono::steady_clock::now();
        if (open.size() >= MaxOpenTraces) {
            // Bounded ring: a trace whose terminal mark never arrived (cancelled
            // generation) is written once as a partial line and then dropped.
            WriteLocked(open.front(), false);
            open.pop_front();
        }
        open.push_back(trace);
        return trace.id;
    }

    Trace* LatencyLog::FindLocked(std::uint64_t id)
    {
        if (id == 0) {
            return nullptr;
        }
        for (Trace& trace : open) {
            if (trace.id == id) {
                return &trace;
            }
        }
        return nullptr;
    }

    void LatencyLog::SearchMetadata(std::uint64_t id, std::uint64_t generation,
        std::size_t queryChars, bool semantic, bool refine)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->generation = generation;
            trace->queryChars = queryChars;
            trace->semantic = semantic;
            trace->refine = refine;
        }
    }

    void LatencyLog::MarkInputAt(std::uint64_t id, std::chrono::steady_clock::time_point at)
    {
        if (!enabled || at.time_since_epoch().count() == 0) {
            return;
        }
        std::lock_guard lock{ mutex };
        // Only the first stamp counts: a burst of coalesced keystrokes is one question, and the
        // honest start of that question is its first character, not the last one before the dispatch.
        // A closed trace is not found, so a late stamp is dropped rather than written nowhere.
        if (Trace* trace = FindLocked(id)) {
            if (trace->inputAt.time_since_epoch().count() == 0) {
                trace->inputAt = at;
            }
        }
    }

    void LatencyLog::WorkerStart(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->workerStart = std::chrono::steady_clock::now();
        }
    }

    void LatencyLog::RequestSent(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->requestSent = std::chrono::steady_clock::now();
        }
    }

    void LatencyLog::FirstFrame(std::uint64_t id, std::uint32_t rows)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            if (!trace->firstFrameMarked) {
                trace->firstFrameMarked = true;
                trace->firstFrame = std::chrono::steady_clock::now();
                trace->firstRows = rows;
            }
        }
    }

    void LatencyLog::CountFrame(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            if (trace->frames < UINT32_MAX) {
                ++trace->frames;
            }
        }
    }

    void LatencyLog::MarkFailure(std::uint64_t id, std::wstring const& message)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        Trace* trace = FindLocked(id);
        if (trace == nullptr || !trace->failure.empty()) {
            return;
        }
        for (wchar_t const character : message) {
            if (trace->failure.size() >= MaxFailureTextBytes) {
                break;
            }
            if (character == L'\n' || character == L'\r') {
                trace->failure.push_back(' ');
            }
            else if (character < 0x20 || character >= 0x7f || character == L'=') {
                // A log line stays one line, and "error=" keeps parsing as a key=value pair.
                trace->failure.push_back('?');
            }
            else {
                trace->failure.push_back(static_cast<char>(character));
            }
        }
    }

    void LatencyLog::RenderStart(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->renderStart = std::chrono::steady_clock::now();
        }
    }

    void LatencyLog::RenderDone(std::uint64_t id, std::uint32_t rows, bool terminal)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        Trace* trace = FindLocked(id);
        if (trace == nullptr) {
            return;
        }
        trace->renderDone = std::chrono::steady_clock::now();
        trace->renderedRows = rows;
        if (!terminal) {
            // Every realised batch gets its own line: the first one is the section 4
            // "query to first usable result" number, uncontaminated by harness cost.
            WriteLocked(*trace, false);
            return;
        }
        WriteLocked(*trace, true);
        CompleteLocked(id);
    }

    void LatencyLog::FinalFrame(std::uint64_t id, std::uint32_t rows)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->finalFrame = std::chrono::steady_clock::now();
            trace->finalRows = rows;
        }
    }

    void LatencyLog::MarkShown(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        Trace* trace = FindLocked(id);
        if (trace == nullptr) {
            return;
        }
        trace->shown = std::chrono::steady_clock::now();
        trace->shownMarked = true;
        if (trace->kind == TraceKind::Hide) {
            CompleteLocked(id);
        }
    }


    void LatencyLog::FilterMetadata(std::uint64_t id, std::uint32_t tab,
        std::uint32_t candidates)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->tab = tab;
            trace->candidates = candidates;
        }
    }

    void LatencyLog::PreviewMetadata(std::uint64_t id, std::uint64_t generation,
        std::uint32_t kind)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (Trace* trace = FindLocked(id)) {
            trace->generation = generation;
            trace->previewKind = kind;
        }
    }

    void LatencyLog::MarkPresented(std::uint64_t id, std::uint32_t surfaceWidth)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        Trace* trace = FindLocked(id);
        if (trace == nullptr || trace->paintedMarked) {
            return;
        }
        trace->paintedMarked = true;
        trace->previewWidth = surfaceWidth;
        trace->painted = std::chrono::steady_clock::now();
        CompleteLocked(id);
    }

    void LatencyLog::AbandonTrace(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (FindLocked(id) != nullptr) {
            CompleteLocked(id);
        }
    }

    void LatencyLog::Phase(char const* name, std::chrono::steady_clock::duration cost,
        std::uint64_t detail)
    {
        if (!enabled || file == nullptr) {
            return;
        }
        std::lock_guard lock{ mutex };
        if (writtenBytes >= MaxLoggedBytes) {
            return;
        }
        const double microSeconds = std::chrono::duration<double, std::micro>(cost).count();
        const double endedAt = SinceMs(origin, std::chrono::steady_clock::now());
        const int written = fprintf(static_cast<FILE*>(file),
            "phase name=%s us=%.1f detail=%llu t=%.2f\n",
            name == nullptr ? "unnamed" : name, microSeconds,
            static_cast<unsigned long long>(detail), endedAt);
        if (written > 0) {
            const unsigned long long blocksBefore = writtenBytes / 8192ull;
            writtenBytes += static_cast<unsigned long long>(written);
            // A force-killed process keeps whatever the C runtime still holds, and on a short run
            // that is the whole measurement -- a walk that looked like it had stopped at 800 ms had
            // simply never flushed.  Pushing on every 8 KiB boundary bounds the loss to one block
            // and costs one write per block, so the numbers stay the numbers.
            if (writtenBytes / 8192ull != blocksBefore) {
                fflush(static_cast<FILE*>(file));
            }
        }
    }

    void LatencyLog::MarkPainted(std::uint64_t id)
    {
        if (!enabled) {
            return;
        }
        std::lock_guard lock{ mutex };
        Trace* trace = FindLocked(id);
        if (trace == nullptr || trace->paintedMarked) {
            return;
        }
        trace->paintedMarked = true;
        trace->painted = std::chrono::steady_clock::now();
        CompleteLocked(id);
    }

    void LatencyLog::CompleteLocked(std::uint64_t id)
    {
        for (std::size_t index = 0; index < open.size(); ++index) {
            if (open[index].id != id) {
                continue;
            }
            Trace const finished = open[index];
            open.erase(open.begin() + static_cast<std::ptrdiff_t>(index));
            // A search or filter trace already emitted its terminal line in RenderDone, so only
            // the show, hide and preview traces are written here; otherwise the final line doubled.
            if (finished.kind == TraceKind::Show || finished.kind == TraceKind::Hide
                || finished.kind == TraceKind::Preview) {
                WriteLocked(finished, true);
            }
            return;
        }
    }

    void LatencyLog::WriteLocked(Trace const& trace, bool terminal)
    {
        if (file == nullptr || writtenBytes >= MaxLoggedBytes) {
            return;
        }
        FILE* stream = static_cast<FILE*>(file);
        int written = -1;
        if (trace.kind == TraceKind::Search) {
            const double toWorker = ElapsedMs(trace.submitted, trace.workerStart);
            const double toSent = ElapsedMs(trace.workerStart, trace.requestSent);
            const double toFirstFrame = ElapsedMs(trace.requestSent, trace.firstFrame);
            const double frameToRender = ElapsedMs(trace.firstFrame, trace.renderStart);
            const double renderCost = ElapsedMs(trace.renderStart, trace.renderDone);
            const double submitToRender = ElapsedMs(trace.submitted, trace.renderDone);
            const double submitToFinal = ElapsedMs(trace.submitted, trace.finalFrame);
            // What the audit asked for: the wait in front of the trace, and the keystroke-to-painted
            // span.  Both read -1.00 whenever the caller had no honest start point, so a gap in
            // knowledge keeps the shape of a gap instead of becoming a number nobody measured.
            const double inputQueue = ElapsedMs(trace.inputAt, trace.submitted);
            const double inputToRender = ElapsedMs(trace.inputAt, trace.renderDone);
            written = fprintf(stream,
                "%s id=%llu t0=%.2f tSent=%.2f tFirst=%.2f tRender=%.2f gen=%llu chars=%llu "
                "sem=%d refine=%d inputQueueMs=%.2f toWorkerMs=%.2f toSentMs=%.2f "
                "toFirstFrameMs=%.2f frameToRenderMs=%.2f renderMs=%.2f submitToRenderMs=%.2f "
                "submitToFinalMs=%.2f inputToRenderMs=%.2f "
                "firstRows=%u finalRows=%u rows=%u frames=%u%s%s\n",
                terminal ? "search" : "batch",
                static_cast<unsigned long long>(trace.id),
                SinceMs(origin, trace.submitted), SinceMs(origin, trace.requestSent),
                SinceMs(origin, trace.firstFrame), SinceMs(origin, trace.renderDone),
                static_cast<unsigned long long>(trace.generation),
                static_cast<unsigned long long>(trace.queryChars),
                trace.semantic ? 1 : 0, trace.refine ? 1 : 0,
                inputQueue, toWorker, toSent, toFirstFrame, frameToRender, renderCost,
                submitToRender, submitToFinal, inputToRender, trace.firstRows, trace.finalRows,
                trace.renderedRows, trace.frames,
                trace.failure.empty() ? "" : " error=", trace.failure.c_str());
        }
        else if (trace.kind == TraceKind::Filter) {
            written = fprintf(stream,
                "filter id=%llu t0=%.2f tRender=%.2f tab=%u candidates=%u renderMs=%.2f "
                "submitToRenderMs=%.2f rows=%u\n",
                static_cast<unsigned long long>(trace.id),
                SinceMs(origin, trace.submitted), SinceMs(origin, trace.renderDone),
                trace.tab, trace.candidates,
                ElapsedMs(trace.renderStart, trace.renderDone),
                ElapsedMs(trace.submitted, trace.renderDone), trace.renderedRows);
        }
        else if (trace.kind == TraceKind::Preview) {
            // present=0 with presentMs=-1 is the honest shape for a row that never got a picture: the
            // elapsed helper has no end point to subtract, and an invented number there would be the
            // one lie in a file whose whole purpose is numbers.
            written = fprintf(stream,
                "preview id=%llu t0=%.2f tPresent=%.2f gen=%llu image=%d present=%d "
                "presentMs=%.2f width=%u\n",
                static_cast<unsigned long long>(trace.id),
                SinceMs(origin, trace.submitted), SinceMs(origin, trace.painted),
                static_cast<unsigned long long>(trace.generation),
                trace.previewKind, trace.paintedMarked ? 1 : 0,
                ElapsedMs(trace.submitted, trace.painted), trace.previewWidth);
        }
        else if (trace.kind == TraceKind::Show) {
            // `compositionMs` is the honest rename of `paintedMs`: the end point is this process's next
            // CompositionTarget::Rendering callback, which is a frame handed to the compositor and not
            // a panel that lit up.  The input numbers start where the show command reached its message
            // handler; the time the message spent queued before that is not observable from here and
            // is therefore not claimed by any name.
            written = fprintf(stream,
                "show id=%llu t0=%.2f tShown=%.2f shown=%d shownMs=%.2f compositionMs=%.2f "
                "inputToShownMs=%.2f inputToCompositionMs=%.2f\n",
                static_cast<unsigned long long>(trace.id),
                SinceMs(origin, trace.submitted), SinceMs(origin, trace.shown),
                trace.shownMarked ? 1 : 0,
                ElapsedMs(trace.submitted, trace.shown), ElapsedMs(trace.submitted, trace.painted),
                ElapsedMs(trace.inputAt, trace.shown), ElapsedMs(trace.inputAt, trace.painted));
        }
        else {
            written = fprintf(stream, "hide id=%llu t0=%.2f hiddenMs=%.2f\n",
                static_cast<unsigned long long>(trace.id),
                SinceMs(origin, trace.submitted), ElapsedMs(trace.submitted, trace.shown));
        }
        if (written > 0) {
            writtenBytes += static_cast<unsigned long long>(written);
        }
    }
}
