#pragma once

#include "ipc/SearchClient.h"
#include <chrono>
#include <string>

// GUI-side supervisor lifecycle.  personal-searchd owns indexd/queryd, so this module
// only ever spawns the supervisor: starting a plane directly would double the writer.
namespace omni::gui
{
    // personal-searchd waits about 90 s for indexd before it starts queryd.  The GUI budget
    // is deliberately larger so a normal cold start is never reported as a timeout.
    inline constexpr int ServiceStartTimeoutMs = 150000;
    inline constexpr int ServiceStopTimeoutMs = 20000;
    inline constexpr int ServicePollIntervalMs = 250;
    inline constexpr int ServiceProbeTimeoutMs = 750;
    inline constexpr int ServiceFailureCooldownMs = 3000;

    enum class ServiceState
    {
        Stopped,
        Starting,
        Running,
        Stopping,
        Failed,
    };

    // Snapshot of the GUI-owned supervisor lifecycle.  This reconciles the retained
    // process handle with the OS and never talks to the endpoint, so it is safe to call
    // from the Settings worker while a probe is in flight.
    ServiceState QueryBackgroundServiceState();

    // Bounded diagnostic for the most recent failed start/stop.  Empty when the last
    // operation succeeded.
    std::wstring LastServiceFailure();

    bool ProbeAlive(omni::ipc::SearchClient& client,
        std::chrono::milliseconds timeout = std::chrono::milliseconds{ ServiceProbeTimeoutMs });

    std::wstring EnvironmentValue(wchar_t const* name);
    std::wstring ExecutableDirectory();

    // Polls the real endpoint until Ping agrees with `expected` or the bounded wait expires.
    bool WaitForConnection(omni::ipc::SearchClient& client, bool expected,
        std::chrono::milliseconds timeout);

    // Serializes launches process-wide.  Callers sharing this module (automatic startup and
    // the Settings controls) cannot produce two supervisors.  `alreadyRunning` is true when
    // the service answered before this call spawned anything; it is false when the call
    // actually spawned a supervisor.  On spawn failure `failure` carries a bounded message.
    bool LaunchBackgroundService(omni::ipc::SearchClient& client, bool& alreadyRunning,
        std::wstring& failure);

    // Stop then start, under the same process-wide gate as Start/Stop.  A restart
    // can never race a launch and produce two supervisors.
    bool RestartBackgroundService(omni::ipc::SearchClient& client, std::wstring& failure);

    // Asks the supervisor to leave and waits until the endpoint stops answering.  The reply
    // is not the evidence: the listener drain and a pipe dying under the reply are both
    // success as long as Ping goes offline inside `timeout`.
    bool StopBackgroundService(omni::ipc::SearchClient& client,
        std::chrono::milliseconds timeout);

    // True when this GUI process spawned the supervisor it is tracking.  A GUI that attached
    // to a daemon somebody else started must never shut that daemon down.
    bool OwnsBackgroundService();

    // Stops the supervisor only when this GUI spawned it.  Leaving the launcher therefore leaves
    // no orphaned index/query planes behind, while a pre-existing daemon keeps running.  Answers
    // true when no owned supervisor remains, including the "never owned one" case.
    bool StopOwnedBackgroundService(omni::ipc::SearchClient& client,
        std::chrono::milliseconds timeout);
}
