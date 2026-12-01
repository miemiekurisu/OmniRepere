#include "pch.h"
#include "CrashGuard.h"
#include "Diagnostics.h"
#include <dbghelp.h>
#include <shlobj.h>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <exception>

namespace omni::diag
{
    namespace
    {
        constexpr wchar_t const* CrashDirectoryVariable = L"OMNIREPERE_CRASH_DIR";
        constexpr wchar_t const* LogFileName = L"crash.log";
        constexpr wchar_t const* DumpPattern = L"omnirepere-*.dmp";
        constexpr unsigned long long MaxLogBytes = 1ull << 20ull;
        constexpr int MaxDumpFiles = 6;
        constexpr int MaxDumpScan = 256;
        constexpr int RecordBudget = 64;
        constexpr std::size_t MaxMessageChars = 400;
        constexpr std::size_t MaxLineChars = 640;

        // Process start, so a report lands on the same relative timeline the latency recorder
        // uses.  It is taken here rather than from LatencyLog because that recorder owns a mutex,
        // and a mutex owned by the thread that is dying is how a crash becomes a hang.
        ULONGLONG g_startedAtTick = 0;
        std::atomic<int> g_recordBudget{ RecordBudget };
        std::atomic<unsigned long long> g_suppressed{ 0 };

        // Bounded, allocation-free copy of a wide string.
        void CopyWide(wchar_t* target, std::size_t capacity, wchar_t const* source)
        {
            if (target == nullptr || capacity == 0) {
                return;
            }
            std::size_t index = 0;
            while (index + 1 < capacity && source != nullptr && source[index] != L'\0') {
                target[index] = source[index];
                ++index;
            }
            target[index] = L'\0';
        }

        // Bounded, allocation-free UTF-8 to wide conversion.  The reported strings come from
        // exceptions, which are attacker-visible text on some paths, so nothing here trusts a
        // length.
        void CopyUtf8ToWide(wchar_t* target, std::size_t capacity, char const* source)
        {
            if (target == nullptr || capacity == 0) {
                return;
            }
            if (source == nullptr) {
                target[0] = L'\0';
                return;
            }
            std::size_t bytes = 0;
            while (bytes < 4096 && source[bytes] != '\0') {
                ++bytes;
            }
            wchar_t buffer[MaxMessageChars]{};
            const int written = MultiByteToWideChar(CP_UTF8, 0, source, static_cast<int>(bytes),
                buffer, static_cast<int>(MaxMessageChars - 1));
            if (written > 0) {
                buffer[written] = L'\0';
                CopyWide(target, capacity, buffer);
            }
            else {
                // Not valid UTF-8 (a raw ANSI what() for instance).  A one-character-per-byte
                // copy still names the failure, which is the point of this path.
                std::size_t index = 0;
                while (index + 1 < capacity && source[index] != '\0') {
                    target[index] = static_cast<wchar_t>(static_cast<unsigned char>(source[index]));
                    ++index;
                }
                target[index] = L'\0';
            }
        }

        bool AbsolutePath(wchar_t const* path)
        {
            if (path == nullptr || path[0] == L'\0') {
                return false;
            }
            if (path[0] == L'\\' && path[1] == L'\\') {
                return true;
            }
            return path[1] == L':' && (path[2] == L'\\' || path[2] == L'/');
        }

        // Create every directory in a path, one separator at a time.  A single
        // CreateDirectoryW on "%LOCALAPPDATA%\OmniRepere\crash" fails when its parent is
        // missing, and a reporter that cannot write is indistinguishable from a crash that
        // left no trace -- which is exactly how the text-input crash stayed anonymous.  This
        // runs on a thread that may already be dying, so: no allocation, no CRT, bounded by
        // the buffer, and every failure ignored because the caller re-checks the result.
        void EnsureDirectoryTree(wchar_t const* path, std::size_t capacity)
        {
            wchar_t partial[MAX_PATH]{};
            for (std::size_t index = 0; index + 1 < capacity && index + 1 < MAX_PATH; ++index) {
                const wchar_t character = path[index];
                if (character == L'\0') {
                    break;
                }
                if (character != L'\\' && character != L'/') {
                    partial[index] = character;
                    continue;
                }
                // Creating "D:", "\\server" or "\\server\share" fails harmlessly; the first
                // component that can exist is the first one worth attempting.
                partial[index] = L'\0';
                CreateDirectoryW(partial, nullptr);
                partial[index] = character;
            }
            CreateDirectoryW(path, nullptr);
        }

        // A portable install owns everything under the extracted folder, so the default
        // report directory is <install>\data\crash beside the executable.  The daemon
        // already keeps data/ there; putting crash logs elsewhere would leave files
        // behind after a user deletes the extracted folder.
        bool InstallCrashDirectory(wchar_t* target, std::size_t capacity)
        {
            wchar_t exe[MAX_PATH]{};
            DWORD length = GetModuleFileNameW(nullptr, exe, static_cast<DWORD>(MAX_PATH));
            if (length == 0 || length >= MAX_PATH) {
                return false;
            }
            while (length > 0 && exe[length - 1] != L'\\' && exe[length - 1] != L'/') {
                --length;
            }
            if (length == 0) {
                return false;
            }
            exe[length - 1] = L'\0';
            return swprintf_s(target, capacity, L"%s\\data\\crash", exe) > 0;
        }

        bool EnsureCrashDirectory(wchar_t const* path, std::size_t capacity)
        {
            // Existing is fine, and a failure to create usually means exactly that.
            CreateDirectoryW(path, nullptr);
            const DWORD attribute = GetFileAttributesW(path);
            if (attribute != INVALID_FILE_ATTRIBUTES
                && (attribute & FILE_ATTRIBUTE_DIRECTORY) != 0) {
                return true;
            }
            // The single create above fails whenever a parent is missing, which on a clean
            // machine is the normal case rather than the exception.  Only then is the walk
            // worth its extra syscalls; the common case still costs one create and one query.
            EnsureDirectoryTree(path, capacity);
            const DWORD retried = GetFileAttributesW(path);
            return retried != INVALID_FILE_ATTRIBUTES
                && (retried & FILE_ATTRIBUTE_DIRECTORY) != 0;
        }

        // Where reports go: OMNIREPERE_CRASH_DIR when it names a directory, otherwise
        // <install>\data\crash.  The per-user directory and temp remain fallbacks for the
        // one case a portable install cannot cover: a read-only extraction directory.
        bool CrashDirectory(wchar_t* target, std::size_t capacity)
        {
            wchar_t configured[MAX_PATH]{};
            const DWORD length = GetEnvironmentVariableW(CrashDirectoryVariable, configured,
                static_cast<DWORD>(MAX_PATH));
            if (length > 0 && length < MAX_PATH && AbsolutePath(configured)) {
                CopyWide(target, capacity, configured);
                return EnsureCrashDirectory(target, capacity);
            }
            if (InstallCrashDirectory(target, capacity)
                && EnsureCrashDirectory(target, capacity)) {
                return true;
            }
            wchar_t base[MAX_PATH]{};
            if (SUCCEEDED(SHGetFolderPathW(nullptr, CSIDL_LOCAL_APPDATA, nullptr, 0, base))
                && base[0] != L'\0') {
                if (swprintf_s(target, capacity, L"%s\\OmniRepere\\crash", base) <= 0) {
                    return false;
                }
                if (EnsureCrashDirectory(target, capacity)) {
                    return true;
                }
            }
            if (GetTempPathW(static_cast<DWORD>(capacity), target) == 0) {
                return false;
            }
            return EnsureCrashDirectory(target, capacity);
        }

        // One append per report and no lock.  Append opens with FILE_APPEND_DATA, which the
        // kernel serialises, and the alternative -- a critical section held across a write by a
        // thread that is already dying -- trades a lost line for a wedged process.
        void AppendLine(wchar_t const* line)
        {
            wchar_t directory[MAX_PATH]{};
            if (!CrashDirectory(directory, MAX_PATH)) {
                return;
            }
            wchar_t path[MAX_PATH]{};
            if (swprintf_s(path, MAX_PATH, L"%s\\%s", directory, LogFileName) <= 0) {
                return;
            }
            char utf8[MaxLineChars * 3 + 4]{};
            const int converted = WideCharToMultiByte(CP_UTF8, 0, line, -1, utf8,
                static_cast<int>(sizeof(utf8)), nullptr, nullptr);
            if (converted <= 0) {
                return;
            }
            HANDLE file = CreateFileW(path, FILE_APPEND_DATA,
                FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL, nullptr);
            if (file == INVALID_HANDLE_VALUE) {
                return;
            }
            LARGE_INTEGER size{};
            if (GetFileSizeEx(file, &size) && static_cast<unsigned long long>(size.QuadPart)
                < MaxLogBytes) {
                DWORD written = 0;
                WriteFile(file, utf8, static_cast<DWORD>(converted - 1), &written, nullptr);
            }
            CloseHandle(file);
        }

        void Timestamp(wchar_t* target, std::size_t capacity)
        {
            SYSTEMTIME now{};
            GetLocalTime(&now);
            if (swprintf_s(target, capacity, L"%04u%02u%02u-%02u%02u%02u", now.wYear, now.wMonth,
                now.wDay, now.wHour, now.wMinute, now.wSecond) <= 0) {
                CopyWide(target, capacity, L"00000000-000000");
            }
        }

        // Remove the oldest dumps so the directory cannot grow with the number of crashes.
        void PruneDumps(wchar_t const* directory)
        {
            wchar_t pattern[MAX_PATH]{};
            if (swprintf_s(pattern, MAX_PATH, L"%s\\%s", directory, DumpPattern) <= 0) {
                return;
            }
            WIN32_FIND_DATAW found{};
            HANDLE search = FindFirstFileW(pattern, &found);
            if (search == INVALID_HANDLE_VALUE) {
                return;
            }
            struct Entry
            {
                wchar_t name[MAX_PATH]{};
                FILETIME written{};
            };
            Entry oldest{};
            bool haveOldest = false;
            int seen = 0;
            do {
                if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
                    continue;
                }
                ++seen;
                if (!haveOldest || CompareFileTime(&found.ftLastWriteTime, &oldest.written) < 0) {
                    oldest.written = found.ftLastWriteTime;
                    CopyWide(oldest.name, MAX_PATH, found.cFileName);
                    haveOldest = true;
                }
            }
            while (seen < MaxDumpScan && FindNextFileW(search, &found));
            FindClose(search);
            if (haveOldest && seen > MaxDumpFiles) {
                wchar_t victim[MAX_PATH]{};
                if (swprintf_s(victim, MAX_PATH, L"%s\\%s", directory, oldest.name) > 0) {
                    DeleteFileW(victim);
                }
            }
        }

        using MiniDumpWriteDumpFn = BOOL(WINAPI*)(HANDLE, DWORD, HANDLE, MINIDUMP_TYPE,
            PMINIDUMP_EXCEPTION_INFORMATION, PMINIDUMP_USER_STREAM_INFORMATION,
            PMINIDUMP_CALLBACK_INFORMATION);

        // Stacks and loaded modules are what names the thrower of a stowed exception, and they are
        // also the cheap parts of a dump: no heap scan, so one dump is tens of megabytes rather
        // than the resident set.  dbghelp is resolved on demand so the shipped binary keeps no
        // extra import.
        void WriteMinidump(_EXCEPTION_POINTERS* pointers)
        {
            wchar_t directory[MAX_PATH]{};
            if (!CrashDirectory(directory, MAX_PATH)) {
                return;
            }
            HMODULE module = GetModuleHandleW(L"dbghelp.dll");
            if (module == nullptr) {
                module = LoadLibraryExW(L"dbghelp.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
            }
            if (module == nullptr) {
                return;
            }
            auto writer = reinterpret_cast<MiniDumpWriteDumpFn>(
                GetProcAddress(module, "MiniDumpWriteDump"));
            if (writer == nullptr) {
                return;
            }
            wchar_t stamp[32]{};
            Timestamp(stamp, 32);
            wchar_t path[MAX_PATH]{};
            if (swprintf_s(path, MAX_PATH, L"%s\\omnirepere-%s-%lu.dmp", directory, stamp,
                static_cast<unsigned long>(GetCurrentProcessId())) <= 0) {
                return;
            }
            HANDLE file = CreateFileW(path, GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                FILE_ATTRIBUTE_NORMAL, nullptr);
            if (file == INVALID_HANDLE_VALUE) {
                return;
            }
            MINIDUMP_EXCEPTION_INFORMATION information{};
            information.ThreadId = GetCurrentThreadId();
            information.ExceptionPointers = pointers;
            information.ClientPointers = FALSE;
            // SAFETY: MiniDumpWriteDump is called with this process's own handle, a file handle
            // this call owns, and exception pointers that belong to the calling thread's own
            // unhandled-exception filter or terminate handler.  Nothing else in the process runs
            // afterwards on this thread, which is the state the API documents as expected.
            writer(GetCurrentProcess(), GetCurrentProcessId(), file,
                static_cast<MINIDUMP_TYPE>(MiniDumpWithHandleData
                    | MiniDumpWithIndirectlyReferencedMemory),
                pointers != nullptr ? &information : nullptr, nullptr, nullptr);
            CloseHandle(file);
            PruneDumps(directory);
        }

        struct Detail
        {
            wchar_t kind[32]{ L"foreign" };
            unsigned long code{};
            bool hasCode{};
            wchar_t message[MaxMessageChars]{};
        };

        void Describe(std::exception_ptr error, Detail& detail)
        {
            if (!error) {
                CopyWide(detail.kind, 32, L"empty");
                return;
            }
            try {
                std::rethrow_exception(error);
            }
            catch (winrt::hresult_error const& failure) {
                CopyWide(detail.kind, 32, L"winrt");
                detail.code = static_cast<unsigned long>(failure.code().value);
                detail.hasCode = true;
                CopyWide(detail.message, MaxMessageChars, failure.message().c_str());
            }
            catch (std::exception const& failure) {
                CopyWide(detail.kind, 32, L"std");
                CopyUtf8ToWide(detail.message, MaxMessageChars, failure.what());
            }
            catch (...) {
                CopyWide(detail.kind, 32, L"foreign");
            }
        }
    }

    // One report, whatever produced it.  Allocation-free, and every failure to write is ignored:
    // a reporter that can fail turns a crash into a hang.
    void WriteBoundary(char const* site, Detail const& detail)
    {
        char const* const siteName = site == nullptr ? "unnamed" : site;

        // A timer whose action throws would otherwise write a report every tick for as long as the
        // process lives, so recording is capped; the suppression count is what says how many.
        const int remaining = g_recordBudget.fetch_sub(1, std::memory_order_relaxed) - 1;
        if (remaining < 0) {
            const unsigned long long dropped = g_suppressed.fetch_add(1, std::memory_order_relaxed)
                + 1;
            if (dropped != 100 && dropped != 10000) {
                return;
            }
        }

        wchar_t siteWide[64]{};
        CopyUtf8ToWide(siteWide, 64, siteName);
        wchar_t line[MaxLineChars]{};
        if (swprintf_s(line, MaxLineChars,
            L"boundary site=%s kind=%s code=0x%08lX uptimeMs=%llu suppressed=%llu message=%s\n",
            siteWide, detail.kind, detail.hasCode ? detail.code : 0ul,
            g_startedAtTick == 0 ? 0ull : GetTickCount64() - g_startedAtTick,
            static_cast<unsigned long long>(g_suppressed.load(std::memory_order_relaxed)),
            detail.message) <= 0) {
            return;
        }
        AppendLine(line);
        OutputDebugStringW(line);

        // Correlate with the latency trace when one is open.  The prefix keeps a recorded throw out
        // of the phase names the timing analyzers read, and a boundary throw runs on a live thread,
        // so taking the recorder's lock here is safe in a way it is not on the crash path.
        char phaseName[96]{};
        if (sprintf_s(phaseName, "throw.%s", siteName) > 0) {
            LatencyLog::Instance().Phase(phaseName, std::chrono::steady_clock::duration::zero(),
                detail.hasCode ? static_cast<std::uint64_t>(detail.code) : 0);
        }
    }

    void RecordBoundaryThrow(char const* site, std::exception_ptr error)
    {
        Detail detail{};
        // Describing the exception happens outside the budget: a storm still has to be countable,
        // and this part allocates nothing.
        Describe(error, detail);
        WriteBoundary(site, detail);
    }

    void RecordBoundaryFailure(char const* site, unsigned long code, wchar_t const* message)
    {
        // XAML reduces an exception to a code plus a string before it hands it over, so there is no
        // exception_ptr left to describe -- the pair arrives ready to write.
        Detail detail{};
        CopyWide(detail.kind, 32, L"xaml");
        detail.code = code;
        detail.hasCode = true;
        CopyWide(detail.message, MaxMessageChars, message);
        WriteBoundary(site, detail);
    }

    namespace
    {
        void RecordProcessCrash(wchar_t const* kind, unsigned long code,
            _EXCEPTION_POINTERS* pointers)
        {
            wchar_t line[MaxLineChars]{};
            if (swprintf_s(line, MaxLineChars,
                L"process kind=%s code=0x%08lX uptimeMs=%llu suppressed=%llu\n", kind, code,
                g_startedAtTick == 0 ? 0ull : GetTickCount64() - g_startedAtTick,
                static_cast<unsigned long long>(g_suppressed.load(std::memory_order_relaxed)))
                <= 0) {
                return;
            }
            AppendLine(line);
            WriteMinidump(pointers);
        }

        LONG WINAPI UnhandledExceptionFilter(_EXCEPTION_POINTERS* pointers)
        {
            const unsigned long code = pointers != nullptr && pointers->ExceptionRecord != nullptr
                ? static_cast<unsigned long>(pointers->ExceptionRecord->ExceptionCode)
                : 0;
            wchar_t codeText[16]{};
            if (swprintf_s(codeText, 16, L"0x%08lX", code) <= 0) {
                CopyWide(codeText, 16, L"0");
            }
            wchar_t kind[64]{};
            if (swprintf_s(kind, 64, L"unhandled %s", codeText) <= 0) {
                CopyWide(kind, 64, L"unhandled");
            }
            RecordProcessCrash(kind, code, pointers);
            // Nothing can be continued from here; the filter exists to leave an artefact, not to
            // change the outcome.
            return EXCEPTION_EXECUTE_HANDLER;
        }

        void TerminateHandler()
        {
            RecordBoundaryThrow("std.terminate", std::current_exception());
            RecordProcessCrash(L"terminate", 0, nullptr);
            std::abort();
        }
    }

    void InstallProcessGuard()
    {
        g_startedAtTick = GetTickCount64();
        SetUnhandledExceptionFilter(&UnhandledExceptionFilter);
        std::set_terminate(&TerminateHandler);
    }
}
