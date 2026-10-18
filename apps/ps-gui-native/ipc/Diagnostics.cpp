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
            // A search trace already emitted its terminal line in RenderDone, so only the
            // show and hide traces are written here; otherwise the final line doubled.
            if (finished.kind != TraceKind::Search) {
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
            written = fprintf(stream,
                "%s id=%llu gen=%llu chars=%llu sem=%d refine=%d toWorkerMs=%.2f toSentMs=%.2f "
                "toFirstFrameMs=%.2f frameToRenderMs=%.2f renderMs=%.2f submitToRenderMs=%.2f "
                "submitToFinalMs=%.2f firstRows=%u finalRows=%u rows=%u\n",
                terminal ? "search" : "batch",
                static_cast<unsigned long long>(trace.id),
                static_cast<unsigned long long>(trace.generation),
                static_cast<unsigned long long>(trace.queryChars),
                trace.semantic ? 1 : 0, trace.refine ? 1 : 0,
                toWorker, toSent, toFirstFrame, frameToRender, renderCost,
                submitToRender, submitToFinal, trace.firstRows, trace.finalRows,
                trace.renderedRows);
        }
        else if (trace.kind == TraceKind::Show) {
            written = fprintf(stream, "show id=%llu shown=%d shownMs=%.2f paintedMs=%.2f\n",
                static_cast<unsigned long long>(trace.id), trace.shownMarked ? 1 : 0,
                ElapsedMs(trace.submitted, trace.shown), ElapsedMs(trace.submitted, trace.painted));
        }
        else {
            written = fprintf(stream, "hide id=%llu hiddenMs=%.2f\n",
                static_cast<unsigned long long>(trace.id), ElapsedMs(trace.submitted, trace.shown));
        }
        if (written > 0) {
            writtenBytes += static_cast<unsigned long long>(written);
        }
    }
}
