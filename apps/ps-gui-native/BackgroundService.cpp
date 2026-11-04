#include "pch.h"
#include "BackgroundService.h"
#include "StagingEnvironment.h"

#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <mutex>
#include <thread>
#include <utility>

namespace omni::gui
{
    namespace
    {
        constexpr std::size_t MaxServicePathChars = 32767;
        constexpr std::size_t MaxServiceCommandChars = 32767;
        constexpr std::size_t MaxDiagnosticChars = 512;
        wchar_t const* const DaemonExecutableVariable = L"PS_DAEMON_EXE";
        wchar_t const* const DaemonConfigVariable = L"PS_DAEMON_CONFIG";
        wchar_t const* const SupervisorExecutableName = L"personal-searchd.exe";
        wchar_t const* const DefaultConfigName = L"config.toml";

        using Clock = std::chrono::steady_clock;

        struct SupervisorProcess
        {
            HANDLE handle = nullptr;
            DWORD pid = 0;
        };

        // The GUI and its daemons are one product to the person using them.  Graceful stop is
        // the normal exit; this job object is the crash/kill backstop: when the last handle
        // (this process's) closes, the kernel terminates every process spawned into the job.
        HANDLE g_killOnCloseJob = nullptr;
        std::mutex g_jobMutex;

        HANDLE KillOnCloseJob()
        {
            std::lock_guard lock{ g_jobMutex };
            if (g_killOnCloseJob != nullptr) {
                return g_killOnCloseJob;
            }
            HANDLE job = CreateJobObjectW(nullptr, nullptr);
            if (job == nullptr) {
                return nullptr;
            }
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if (SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits,
                sizeof(limits)) == FALSE) {
                CloseHandle(job);
                return nullptr;
            }
            g_killOnCloseJob = job;
            return job;
        }

        std::wstring PidText(DWORD pid);

        // One process-wide gate.  Automatic startup and the Settings controls both go
        // through it, so a click that races the launch thread can never create two
        // supervisors and therefore two index writers.  `g_state` is the authority:
        // Starting and Stopping are the only states another caller waits on, and the
        // retained process handle is what makes a second spawn impossible after a start
        // timed out.
        std::mutex g_stateMutex;
        std::condition_variable g_stateSignal;
        ServiceState g_state = ServiceState::Stopped;
        SupervisorProcess g_supervisor;
        Clock::time_point g_failedAt{};
        std::wstring g_lastFailure;

        void CloseSupervisorLocked()
        {
            if (g_supervisor.handle != nullptr) {
                CloseHandle(g_supervisor.handle);
                g_supervisor.handle = nullptr;
            }
            g_supervisor.pid = 0;
        }

        // A retained handle is the only reliable guard against a second supervisor.
        // `GetExitCodeProcess` is non-blocking and agrees with the kernel, whereas the
        // endpoint may be red for the whole 90 s indexd start.
        bool SupervisorAliveLocked()
        {
            if (g_supervisor.handle == nullptr) {
                return false;
            }
            DWORD exitCode = 0;
            if (!GetExitCodeProcess(g_supervisor.handle, &exitCode)) {
                CloseSupervisorLocked();
                return false;
            }
            if (exitCode != STILL_ACTIVE) {
                CloseSupervisorLocked();
                return false;
            }
            return true;
        }

        // A supervisor that exits while Starting must become Failed rather than leaving the
        // gate parked forever: every later Launch/Stop waits on Starting, and a dead startup
        // is not a startup.  The launch leader may still overwrite the message with its own
        // timeout text; the state transition is what prevents the deadlock.
        void ReconcileProcessLocked()
        {
            if (g_supervisor.handle == nullptr) {
                return;
            }
            DWORD exitCode = 0;
            if (!GetExitCodeProcess(g_supervisor.handle, &exitCode) || exitCode != STILL_ACTIVE) {
                const DWORD pid = g_supervisor.pid;
                CloseSupervisorLocked();
                if (g_state == ServiceState::Running) {
                    g_state = ServiceState::Stopped;
                    g_lastFailure.clear();
                }
                else if (g_state == ServiceState::Starting) {
                    g_state = ServiceState::Failed;
                    g_failedAt = Clock::now();
                    g_lastFailure = L"后台服务进程在启动阶段退出（PID " + PidText(pid)
                        + L"）。请检查日志。";
                    g_stateSignal.notify_all();
                }
            }
        }

        std::chrono::milliseconds MillisecondsLeft(Clock::time_point deadline)
        {
            const Clock::time_point now = Clock::now();
            if (now >= deadline) {
                return std::chrono::milliseconds{ 0 };
            }
            return std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now);
        }

        DWORD WaitBudget(Clock::time_point deadline)
        {
            const auto left = MillisecondsLeft(deadline);
            if (left.count() <= 0) {
                return 0;
            }
            constexpr long long MaxWait = static_cast<long long>(std::numeric_limits<DWORD>::max() - 1);
            if (left.count() >= MaxWait) {
                return std::numeric_limits<DWORD>::max() - 1;
            }
            return static_cast<DWORD>(left.count());
        }

        std::wstring ResolveFullPath(std::wstring const& raw, bool& ok)
        {
            ok = false;
            if (raw.empty() || raw.size() > MaxServicePathChars) {
                return L"";
            }
            const DWORD required = GetFullPathNameW(raw.c_str(), 0, nullptr, nullptr);
            if (required == 0 || static_cast<std::size_t>(required) > MaxServicePathChars) {
                return L"";
            }
            std::wstring resolved(static_cast<std::size_t>(required), L'\0');
            const DWORD written = GetFullPathNameW(raw.c_str(),
                static_cast<DWORD>(resolved.size()), resolved.data(), nullptr);
            if (written == 0 || written >= resolved.size()) {
                return L"";
            }
            resolved.resize(written);
            ok = true;
            return resolved;
        }

        std::wstring ParentDirectory(std::wstring const& path)
        {
            const std::size_t separator = path.find_last_of(L"\\/");
            if (separator == std::wstring::npos) {
                return L"";
            }
            // Keep the root ("C:\") intact rather than returning an empty directory.
            return separator == 0 ? path.substr(0, 1) : path.substr(0, separator);
        }

        bool IsRegularFile(std::wstring const& path)
        {
            const DWORD attributes = GetFileAttributesW(path.c_str());
            if (attributes == INVALID_FILE_ATTRIBUTES) {
                return false;
            }
            return (attributes & FILE_ATTRIBUTE_DIRECTORY) == 0;
        }

        // CreateProcessW parses one mutable command line with the same quoting rules a C
        // library would use to split it, so an argument that contains a quote or a trailing
        // backslash must be escaped or it turns into a different program/config.  Bounded
        // by the caller's command length check; this only ever builds one argument.
        void AppendQuotedArgument(std::wstring& line, std::wstring const& argument)
        {
            const bool needsQuotes = argument.empty()
                || argument.find_first_of(L" \t\"") != std::wstring::npos;
            if (!needsQuotes) {
                line += argument;
                return;
            }
            line += L'"';
            std::size_t backslashes = 0;
            for (wchar_t const character : argument) {
                if (character == L'\\') {
                    ++backslashes;
                    continue;
                }
                if (character == L'"') {
                    // 2n+1 backslashes before a quote: the quote is literal and preceded by
                    // half of them.  Everything else is flushed as-is.
                    line.append(backslashes * 2 + 1, L'\\');
                    line += L'"';
                    backslashes = 0;
                    continue;
                }
                line.append(backslashes, L'\\');
                backslashes = 0;
                line += character;
            }
            // Trailing backslashes must be doubled so the closing quote is not escaped.
            line.append(backslashes * 2, L'\\');
            line += L'"';
        }

        void ReportDiagnostic(std::wstring const& message)
        {
            std::wstring bounded = message.substr(0, MaxDiagnosticChars);
            bounded += L"\n";
            OutputDebugStringW(bounded.c_str());
        }

        std::wstring PidText(DWORD pid)
        {
            return std::to_wstring(static_cast<unsigned long long>(pid));
        }

        std::wstring WidenNarrow(std::string const& text)
        {
            if (text.empty()
                || text.size() > static_cast<std::size_t>(std::numeric_limits<int>::max())) {
                return L"";
            }
            const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                text.data(), static_cast<int>(text.size()), nullptr, 0);
            if (length <= 0) {
                return L"";
            }
            std::wstring wide(static_cast<std::size_t>(length), L'\0');
            const int written = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                text.data(), static_cast<int>(text.size()), wide.data(), length);
            if (written != length) {
                return L"";
            }
            return wide;
        }

        // Creates exactly one supervisor and hands its process handle to the caller.
        // personal-searchd owns indexd/queryd, so spawning a plane directly would double
        // the IndexWriter and the daemon would refuse it.
        bool SpawnSupervisor(HANDLE& processHandle, DWORD& processId, std::wstring& failure)
        {
            processHandle = nullptr;
            processId = 0;

            std::wstring executable = EnvironmentValue(DaemonExecutableVariable);
            if (!executable.empty()) {
                bool resolved = false;
                executable = ResolveFullPath(executable, resolved);
                if (!resolved) {
                    failure = L"后台服务程序路径无法解析，请检查 PS_DAEMON_EXE。";
                    return false;
                }
            }
            else {
                const std::wstring directory = ExecutableDirectory();
                if (directory.empty()) {
                    failure = L"找不到后台服务程序，请设置环境变量 PS_DAEMON_EXE 指向 personal-searchd.exe。";
                    return false;
                }
                executable = directory + L'\\' + SupervisorExecutableName;
            }
            if (!IsRegularFile(executable)) {
                failure = L"后台服务程序不存在：" + executable;
                return false;
            }
            const std::wstring daemonDirectory = ParentDirectory(executable);

            std::wstring config;
            const std::wstring rawConfig = EnvironmentValue(DaemonConfigVariable);
            if (!rawConfig.empty()) {
                bool resolved = false;
                config = ResolveFullPath(rawConfig, resolved);
                if (!resolved) {
                    failure = L"后台服务配置路径无法解析：" + rawConfig;
                    return false;
                }
                if (!IsRegularFile(config)) {
                    failure = L"后台服务配置文件不存在：" + config;
                    return false;
                }
            }
            else {
                // Only an existing sibling config is handed over.  Passing a path that does
                // not exist would make the daemon fail on a config the user never wrote.
                const std::wstring candidate = daemonDirectory + L'\\' + DefaultConfigName;
                if (IsRegularFile(candidate)) {
                    config = candidate;
                }
            }

            std::wstring line;
            AppendQuotedArgument(line, executable);
            if (!config.empty()) {
                line += L' ';
                AppendQuotedArgument(line, config);
            }
            // CreateProcessW appends a NUL; a line sized exactly to the cap would truncate.
            if (line.size() >= MaxServiceCommandChars) {
                failure = L"后台服务启动命令过长，已拒绝。";
                return false;
            }

            std::wstring workingDirectory = config.empty()
                ? daemonDirectory : ParentDirectory(config);
            if (workingDirectory.empty()) {
                workingDirectory = daemonDirectory;
            }

            STARTUPINFOW startup{};
            startup.cb = sizeof(startup);
            PROCESS_INFORMATION process{};
            // DETACHED_PROCESS so the service inherits no console; CREATE_NEW_PROCESS_GROUP so
            // a Ctrl+C aimed at a parent console cannot reach the indexer mid-batch.  The
            // process starts suspended so it cannot spawn indexd/queryd before the job object
            // owns it: those children inherit the job and therefore die with the GUI.
            // lpCurrentDirectory is explicit because an inherited cwd makes a relative
            // data/log path mean something different to the daemon than to the GUI that just
            // promised to start it.
            if (!CreateProcessW(executable.c_str(), line.data(), nullptr, nullptr, FALSE,
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED, nullptr,
                workingDirectory.empty() ? nullptr : workingDirectory.c_str(),
                &startup, &process)) {
                const DWORD error = GetLastError();
                failure = L"启动后台服务失败（Win32 错误 "
                    + std::to_wstring(static_cast<unsigned long long>(error)) + L"）。";
                return false;
            }
            // A job assignment failure is reported but not fatal: the graceful stop path is
            // still available, and refusing to start the daemon would be worse than losing
            // only the crash backstop.
            if (HANDLE const job = KillOnCloseJob(); job != nullptr) {
                if (AssignProcessToJobObject(job, process.hProcess) == FALSE) {
                    ReportDiagnostic(L"[OmniRepere] 后台服务未能加入随 GUI 退出的作业对象（Win32 错误 "
                        + std::to_wstring(static_cast<unsigned long long>(GetLastError())) + L"）。");
                }
            }
            if (ResumeThread(process.hThread) == static_cast<DWORD>(-1)) {
                const DWORD error = GetLastError();
                TerminateProcess(process.hProcess, 1);
                CloseHandle(process.hThread);
                CloseHandle(process.hProcess);
                failure = L"启动后台服务失败（无法恢复挂起的进程，Win32 错误 "
                    + std::to_wstring(static_cast<unsigned long long>(error)) + L"）。";
                return false;
            }
            // The thread handle is only needed to start the process; the process handle is
            // retained until the supervisor exits so a second spawn is impossible.
            CloseHandle(process.hThread);
            processHandle = process.hProcess;
            processId = process.dwProcessId;
            return true;
        }
    }

    bool ProbeAlive(omni::ipc::SearchClient& client, std::chrono::milliseconds timeout)
    {
        if (timeout.count() <= 0) {
            timeout = std::chrono::milliseconds{ 1 };
        }
        try {
            (void)client.Ping(timeout);
            return true;
        }
        catch (...) {
            return false;
        }
    }

    std::wstring EnvironmentValue(wchar_t const* name)
    {
        // Staging entries are validated once and are authoritative; fall back
        // to the process environment only when no staging file was applied.
        return omni::gui::StagingValue(name);
    }

    std::wstring ExecutableDirectory()
    {
        std::wstring buffer(MaxServicePathChars, L'\0');
        const DWORD length = GetModuleFileNameW(nullptr, buffer.data(),
            static_cast<DWORD>(buffer.size()));
        if (length == 0 || static_cast<std::size_t>(length) >= buffer.size()) {
            return L"";
        }
        buffer.resize(length);
        return ParentDirectory(buffer);
    }

    bool WaitForConnection(omni::ipc::SearchClient& client, bool expected,
        std::chrono::milliseconds timeout)
    {
        const Clock::time_point deadline = Clock::now() + timeout;
        while (true) {
            std::chrono::milliseconds left = MillisecondsLeft(deadline);
            if (left.count() <= 0) {
                return false;
            }
            std::chrono::milliseconds probeBudget = std::min(
                left, std::chrono::milliseconds{ ServiceProbeTimeoutMs });
            if (probeBudget.count() <= 0) {
                probeBudget = std::chrono::milliseconds{ 1 };
            }
            if (ProbeAlive(client, probeBudget) == expected) {
                return true;
            }
            // A launch that spawned a supervisor which has already died cannot recover by
            // waiting the full start budget.  Reconcile is non-blocking and cheap enough for
            // a 250 ms poll; Stop (expected == false) must not consult it, because no waiter
            // owns a process during shutdown.
            if (expected && QueryBackgroundServiceState() == ServiceState::Failed) {
                return false;
            }
            left = MillisecondsLeft(deadline);
            if (left.count() <= 0) {
                return false;
            }
            std::this_thread::sleep_for(std::min(left,
                std::chrono::milliseconds{ ServicePollIntervalMs }));
        }
    }

    ServiceState QueryBackgroundServiceState()
    {
        std::lock_guard lock{ g_stateMutex };
        ReconcileProcessLocked();
        return g_state;
    }

    std::wstring LastServiceFailure()
    {
        std::lock_guard lock{ g_stateMutex };
        return g_lastFailure.substr(0, MaxDiagnosticChars);
    }

    namespace
    {
        // Manual restart bypasses the automatic start cooldown once the previous
        // supervisor is gone.  The cooldown exists to stop a broken automatic path from
        // spawning in a loop, not to make the explicit Settings action inert.
        void ClearCooldownForManualRestart()
        {
            std::lock_guard lock{ g_stateMutex };
            if (g_supervisor.handle == nullptr && g_state == ServiceState::Failed) {
                g_state = ServiceState::Stopped;
                g_failedAt = Clock::time_point{};
                g_lastFailure.clear();
            }
        }
    }

    bool LaunchBackgroundService(omni::ipc::SearchClient& client, bool& alreadyRunning,
        std::wstring& failure)
    {
        alreadyRunning = false;
        failure.clear();

        std::unique_lock lock{ g_stateMutex };
        while (g_state == ServiceState::Starting || g_state == ServiceState::Stopping) {
            g_stateSignal.wait(lock);
        }
        ReconcileProcessLocked();

        // A probe while the gate is held is bounded (750 ms).  It is the only moment a
        // start can observe another daemon, and holding the gate here prevents a follower
        // from spawning while this thread is still deciding.
        if (ProbeAlive(client, std::chrono::milliseconds{ ServiceProbeTimeoutMs })) {
            g_state = ServiceState::Running;
            g_lastFailure.clear();
            alreadyRunning = true;
            return true;
        }

        if (SupervisorAliveLocked()) {
            g_state = ServiceState::Failed;
            failure = L"后台服务进程仍在启动或未应答（PID "
                + PidText(g_supervisor.pid)
                + L"）。请使用重启服务；不会再次启动第二个进程。";
            g_lastFailure = failure;
            g_failedAt = Clock::now();
            return false;
        }

        if (g_state == ServiceState::Failed) {
            const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
                Clock::now() - g_failedAt);
            if (elapsed.count() < ServiceFailureCooldownMs) {
                const long long remainingMs = ServiceFailureCooldownMs - elapsed.count();
                failure = L"上次启动失败，请在 "
                    + std::to_wstring(static_cast<unsigned long long>(remainingMs / 1000 + 1))
                    + L" 秒内重试。";
                if (!g_lastFailure.empty()) {
                    failure += L" ";
                    failure += g_lastFailure;
                }
                return false;
            }
            g_state = ServiceState::Stopped;
        }

        g_state = ServiceState::Starting;
        g_stateSignal.notify_all();
        lock.unlock();

        HANDLE handle = nullptr;
        DWORD pid = 0;
        bool spawned = false;
        std::wstring localFailure;
        try {
            spawned = SpawnSupervisor(handle, pid, localFailure);
        }
        catch (std::exception const& error) {
            spawned = false;
            localFailure = L"启动后台服务时发生异常：";
            localFailure += WidenNarrow(error.what());
        }
        catch (...) {
            spawned = false;
            localFailure = L"启动后台服务时发生未知异常。";
        }

        if (!spawned) {
            lock.lock();
            g_state = ServiceState::Failed;
            g_failedAt = Clock::now();
            g_lastFailure = localFailure.empty() ? L"启动后台服务失败。" : localFailure;
            failure = g_lastFailure;
            ReportDiagnostic(L"[OmniRepere] " + failure);
            g_stateSignal.notify_all();
            lock.unlock();
            return false;
        }

        // Retain the handle before the connect wait so a status query can see that a
        // supervisor exists, and so a failed wait cannot be turned into a second spawn.
        {
            lock.lock();
            CloseSupervisorLocked();
            g_supervisor.handle = handle;
            g_supervisor.pid = pid;
            lock.unlock();
        }

        bool connected = false;
        try {
            connected = WaitForConnection(client, true,
                std::chrono::milliseconds(ServiceStartTimeoutMs));
        }
        catch (std::exception const& error) {
            connected = false;
            localFailure = WidenNarrow(error.what());
        }
        catch (...) {
            connected = false;
        }

        lock.lock();
        if (connected) {
            g_state = ServiceState::Running;
            g_lastFailure.clear();
            g_stateSignal.notify_all();
            lock.unlock();
            return true;
        }

        const bool alive = SupervisorAliveLocked();
        if (!alive) {
            CloseSupervisorLocked();
        }
        std::wstring message = L"已启动后台服务进程（PID " + PidText(pid) + L"），但它在 "
            + std::to_wstring(ServiceStartTimeoutMs / 1000) + L" 秒内没有应答。";
        if (!alive) {
            message += L" 进程已退出，请检查日志。";
        }
        else {
            message += L" 进程仍在运行但未连接；请重启服务或检查模型加载日志。";
        }
        if (!localFailure.empty()) {
            message += L" " + localFailure;
        }
        g_state = ServiceState::Failed;
        g_failedAt = Clock::now();
        g_lastFailure = message;
        failure = message;
        ReportDiagnostic(L"[OmniRepere] " + message);
        g_stateSignal.notify_all();
        lock.unlock();
        return false;
    }

    bool StopBackgroundService(omni::ipc::SearchClient& client,
        std::chrono::milliseconds timeout)
    {
        const Clock::time_point deadline = Clock::now() + timeout;
        std::unique_lock lock{ g_stateMutex };
        while (g_state == ServiceState::Starting || g_state == ServiceState::Stopping) {
            if (g_stateSignal.wait_until(lock, deadline) == std::cv_status::timeout) {
                g_lastFailure = L"后台服务仍在启动，停止请求已超时。";
                return false;
            }
        }
        ReconcileProcessLocked();
        g_state = ServiceState::Stopping;
        g_stateSignal.notify_all();
        lock.unlock();

        // Bye is not the evidence on its own: the query plane emits it and only then drains
        // its listener, and a pipe that dies underneath the reply is the same outcome seen
        // from the other side.  The endpoint going quiet is the primary proof.
        std::chrono::milliseconds left = MillisecondsLeft(deadline);
        const bool wasAlive = left.count() > 0
            && ProbeAlive(client, std::min(left,
                std::chrono::milliseconds{ ServiceProbeTimeoutMs }));
        if (wasAlive) {
            left = MillisecondsLeft(deadline);
            if (left.count() > 0) {
                try {
                    client.ShutdownDaemon(left);
                }
                catch (...) {
                    // A dead pipe under the reply is the success case; the wait below decides.
                }
            }
        }

        left = MillisecondsLeft(deadline);
        const bool offline = left.count() > 0
            ? WaitForConnection(client, false, left)
            : !ProbeAlive(client, std::chrono::milliseconds{ 1 });

        lock.lock();
        bool exited = true;
        if (g_supervisor.handle != nullptr) {
            DWORD const waitMs = WaitBudget(deadline);
            if (waitMs == 0) {
                exited = false;
            }
            else {
                exited = WaitForSingleObject(g_supervisor.handle, waitMs) == WAIT_OBJECT_0;
            }
            if (exited) {
                CloseSupervisorLocked();
            }
        }

        if (offline && g_supervisor.handle == nullptr) {
            g_state = ServiceState::Stopped;
            g_lastFailure.clear();
        }
        else if (offline) {
            g_state = ServiceState::Failed;
            g_failedAt = Clock::now();
            g_lastFailure = L"停止请求已送达，但服务进程尚未退出（PID "
                + PidText(g_supervisor.pid) + L"）。";
        }
        else {
            g_state = ServiceState::Failed;
            g_failedAt = Clock::now();
            g_lastFailure = L"停止请求已发送，但后台服务仍在应答。";
        }
        const bool stopped = offline && g_supervisor.handle == nullptr;
        if (!stopped) {
            ReportDiagnostic(L"[OmniRepere] " + g_lastFailure);
        }
        g_stateSignal.notify_all();
        lock.unlock();
        return stopped;
    }

    bool RestartBackgroundService(omni::ipc::SearchClient& client, std::wstring& failure)
    {
        failure.clear();
        ClearCooldownForManualRestart();

        const bool alive = ProbeAlive(client,
            std::chrono::milliseconds{ ServiceProbeTimeoutMs });
        const ServiceState state = QueryBackgroundServiceState();
        if (alive || state == ServiceState::Running || state == ServiceState::Starting) {
            if (!StopBackgroundService(client,
                std::chrono::milliseconds{ ServiceStopTimeoutMs })) {
                failure = LastServiceFailure();
                if (failure.empty()) {
                    failure = L"旧的服务进程没有应答停止请求，重启已中止。";
                }
                return false;
            }
        }

        bool alreadyRunning = false;
        return LaunchBackgroundService(client, alreadyRunning, failure);
    }

    bool OwnsBackgroundService()
    {
        std::lock_guard lock{ g_stateMutex };
        ReconcileProcessLocked();
        return g_supervisor.handle != nullptr;
    }

    bool StopOwnedBackgroundService(omni::ipc::SearchClient& client,
        std::chrono::milliseconds timeout)
    {
        {
            std::lock_guard lock{ g_stateMutex };
            ReconcileProcessLocked();
            // Nothing spawned by this process: an attached daemon is not ours to stop.
            if (g_supervisor.handle == nullptr) {
                return true;
            }
        }
        // The ownership check and the stop are deliberately not one lock: StopBackgroundService
        // owns the gate for its whole bounded wait, and a second owner cannot appear because
        // launching is serialized by the same gate and only happens on the UI or Settings thread.
        return StopBackgroundService(client, timeout);
    }
}
