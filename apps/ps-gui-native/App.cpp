#include "pch.h"
#include "App.h"
#include "MainWindow.h"
#include "XamlMetaDataProvider.g.cpp"
#include "tests/LogicProbe.h"
#include "tests/ShellProbe.h"
#include "BackgroundService.h"
#include "StagingEnvironment.h"
#include "insights/Onboarding.h"
#include "ipc/CrashGuard.h"
#include <winrt/Microsoft.Windows.AppLifecycle.h>
#include <thread>
#include <iterator>
#include <string>
#include <vector>
#include <winrt/Microsoft.UI.Xaml.Settings.h>

using namespace winrt::OmniRepere;
using namespace winrt;
using namespace Microsoft::UI::Xaml;
using namespace winrt::Microsoft::Windows::AppLifecycle;

namespace
{
    // P1-07: one launcher per user session.  AppInstance keys are session-scoped, so a
    // second desktop does not fight this process for the hotkey or the tray icon.
    constexpr wchar_t const* InstanceKey = L"OmniRepere.Main";
    constexpr wchar_t const* RedirectEventName = L"Local\\OmniRepere.InstanceActivated";
    // Cap for the out-of-process single-instance redirect hand-off.  Bounded so a wedged
    // primary instance can never wedge a later launch indefinitely.
    constexpr DWORD RedirectWaitTimeoutMs = 2000;

    HANDLE g_redirectEvent = nullptr;
    // One automatic launch per GUI process.  A failed attempt leaves the lamp red and the
    // Settings controls available; it must not turn into a retry storm while the user keeps
    // typing.  Settings manual Start/Restart share the same process-wide gate in
    // BackgroundService.cpp, so this flag only bounds the automatic path.
    std::atomic<bool> g_autoStartAttempted{ false };

    bool HasCommandLineArgument(wchar_t const* expected)
    {
        int argumentCount = 0;
        LPWSTR* arguments = CommandLineToArgvW(GetCommandLineW(), &argumentCount);
        if (arguments == nullptr) {
            return false;
        }
        bool found = false;
        for (int index = 1; index < argumentCount; ++index) {
            if (wcscmp(arguments[index], expected) == 0) {
                found = true;
                break;
            }
        }
        LocalFree(arguments);
        return found;
    }

    void OnInstanceActivated(winrt::Windows::Foundation::IInspectable const&,
        AppActivationArguments const&)
    {
        if (g_redirectEvent != nullptr) {
            SetEvent(g_redirectEvent);
        }
    }
}

namespace winrt::OmniRepere::implementation
{
    App::App()
    {
        InitializeComponent();
        // XAML catches what escapes one of our event handlers and hands it here.  Without this
        // subscription the projection turns it into an HRESULT, the engine stores it as a stowed
        // exception and the next frame fail-fasts (STATUS_STOWED_EXCEPTION) -- the launcher dies
        // with nothing written anywhere, which is exactly what a text-input or a list-realization
        // throw used to do.  Recording it and claiming it is handled costs a possibly stale visual
        // and buys a live tray plus one line that names the failure.
        unhandledExceptionToken = Microsoft::UI::Xaml::Application::Current()
            .UnhandledException({ this, &App::OnUnhandledException });
    }

    void App::OnUnhandledException(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::UnhandledExceptionEventArgs const& args)
    {
        omni::diag::RecordBoundaryFailure("xaml.application",
            static_cast<unsigned long>(args.Exception().value), args.Message().c_str());
        args.Handled(true);
    }

    void App::OnLaunched(LaunchActivatedEventArgs const&)
    {
        // A staged install is self-contained: staging.env beside OmniRepere.exe names the
        // staging pipe endpoints plus the models/runtime inside this tree.  Apply it before
        // MainWindow exists, because the window's first SearchClient/Ping and the auto-start
        // thread both resolve PS_GUI_ENDPOINT.  LogicProbe/ShellProbe return from wWinMain
        // before any XAML, so a verification run never consumes staging configuration.
        const int stagingApplied = omni::gui::ApplyStagingEnvironment();
        if (stagingApplied < 0) {
            const std::wstring diagnostic =
                L"OmniRepere: staging.env was not applied (status "
                + std::to_wstring(stagingApplied) + L").\n";
            OutputDebugStringW(diagnostic.c_str());
        }

        bool openSettings = false;
        bool autoStart = false;
        int argumentCount = 0;
        LPWSTR* arguments = CommandLineToArgvW(GetCommandLineW(), &argumentCount);
        if (arguments != nullptr) {
            for (int index = 1; index < argumentCount; ++index) {
                if (wcscmp(arguments[index], L"--settings") == 0) {
                    openSettings = true;
                }
                else if (wcscmp(arguments[index], L"--autostart") == 0) {
                    autoStart = true;
                }
            }
            LocalFree(arguments);
        }

        auto mainWindow = winrt::make_self<implementation::MainWindow>();
        window = mainWindow.as<Microsoft::UI::Xaml::Window>();
        //  A login launch must not steal focus from the desktop.  The window is created hidden by
        //  its constructor, so skipping Activate leaves the tray, hotkey and daemon auto-start in
        //  place without a visible surface.  A manual launch keeps the original show-then-hide
        //  behaviour so first paint and window creation happen through the normal path.
        if (!autoStart) {
            mainWindow->Activate();
        }
        mainWindow->HideLauncher();
        // Preferences are daemon-owned state.  Load them before registering the global
        // hotkey so a persisted chord is authoritative from process startup, not only
        // after the user has opened and saved Settings once.
        mainWindow->ApplyPreferences();
        mainWindow->EnsureHotkeyRegistered();

        // Auto-start belongs to the main instance only.  LogicProbe/ShellProbe and the
        // single-instance redirect return before App::OnLaunched and therefore never reach
        // this code, which is what keeps a test or a redirected launch from creating a
        // second daemon.  The thread owns its own SearchClient (the client is non-copyable
        // and a pipe handle belongs to one thread), probes before doing anything, and holds
        // only a weak window reference so closing the API never strands a strong cycle.
        // A manual first launch has no scan root and no visible launcher, so the only
        // discoverable next step is Settings.  Offer the first-run card only after the
        // daemon answers; login launches (--autostart) must never steal focus, and an
        // explicit --settings already opens the same page.
        const bool offerOnboarding = !autoStart && !openSettings;
        if (!g_autoStartAttempted.exchange(true)) {
            winrt::weak_ref<implementation::MainWindow> weak{ mainWindow };
            auto dispatcher = mainWindow->DispatcherQueue();
            std::thread{ [weak, dispatcher, offerOnboarding]
            {
                omni::ipc::SearchClient client;
                auto offerFirstRun = [&]
                {
                    if (!offerOnboarding) {
                        return;
                    }
                    try {
                        const std::wstring state =
                            client.GetSetting(omni::insights::OnboardingSettingKey);
                        if (omni::insights::IsOnboardingDone(state)) {
                            return;
                        }
                        const std::vector<omni::ipc::RootInfo> roots = client.ListRoots();
                        if (!omni::insights::ShouldOfferOnboarding(state, roots.size())) {
                            return;
                        }
                        dispatcher.TryEnqueue([weak]
                        {
                            if (auto window = weak.get()) {
                                window->ShowSettings();
                            }
                        });
                    }
                    catch (std::exception const& error) {
                        OutputDebugStringW(
                            L"OmniRepere: first-run onboarding probe failed: ");
                        std::string message = error.what();
                        if (message.size() > 400) {
                            message.resize(400);
                        }
                        OutputDebugStringA(message.c_str());
                        OutputDebugStringA("\n");
                    }
                    catch (...) {
                        OutputDebugStringW(
                            L"OmniRepere: first-run onboarding probe failed.\n");
                    }
                };
                if (omni::gui::ProbeAlive(client)) {
                    offerFirstRun();
                    return;
                }
                bool alreadyRunning = false;
                std::wstring failure;
                if (!omni::gui::LaunchBackgroundService(client, alreadyRunning, failure)) {
                    std::wstring diagnostic = L"OmniRepere: background service auto-start failed: ";
                    diagnostic.append(failure.substr(0, 400));
                    diagnostic.append(L"\n");
                    OutputDebugStringW(diagnostic.c_str());
                    return;
                }
                if (alreadyRunning) {
                    offerFirstRun();
                    return;
                }
                dispatcher.TryEnqueue([weak]
                {
                    if (auto window = weak.get()) {
                        window->ApplyPreferences();
                        window->EnsureHotkeyRegistered();
                    }
                });
                offerFirstRun();
            } }.detach();
        }

        if (openSettings) {
            auto settingsWindow = mainWindow;
            mainWindow->DispatcherQueue().TryEnqueue([settingsWindow]
            {
                settingsWindow->ShowSettings();
            });
        }

        // Redirected activations are raised on the AppInstance Activated event; one waiter thread
        // forwards each signal to the UI dispatcher so a second launch surfaces the existing
        // launcher instead of creating a second tray process.  It is detached and it waits on
        // g_redirectEvent, which is exactly why that handle is never closed on this path: a thread
        // blocked in WaitForSingleObject on a handle that another thread closes can be woken by an
        // unrelated handle that the kernel hands out with the same value.  The thread itself holds
        // only a weak reference to the window and a copied dispatcher queue, so once the UI thread
        // is gone its enqueue simply fails.
        if (g_redirectEvent != nullptr) {
            winrt::weak_ref<implementation::MainWindow> weak{ mainWindow };
            auto dispatcher = mainWindow->DispatcherQueue();
            std::thread{ [weak, dispatcher]
            {
                while (g_redirectEvent != nullptr
                    && WaitForSingleObject(g_redirectEvent, INFINITE) == WAIT_OBJECT_0)
                {
                    dispatcher.TryEnqueue([weak]
                    {
                        if (auto window = weak.get()) {
                            window->ShowLauncher();
                        }
                    });
                }
            } }.detach();
        }
    }

}

int APIENTRY wWinMain(HINSTANCE, HINSTANCE, PWSTR, int)
{
    // The shell capability probe is a verification seam, not a product mode: it drives the real
    // platform layer against the real shell and exits before any XAML exists, so a test never
    // competes with the launcher and the launcher carries no test branching of its own.
    if (omni::diagnostics::LogicProbeRequested()) {
        return omni::diagnostics::RunLogicProbe();
    }
    if (omni::diagnostics::ShellProbeRequested()) {
        return omni::diagnostics::RunShellProbe();
    }

    // Before any XAML exists: the guard has to own the failure modes of starting the runtime, and a
    // probe run must not leave a dump behind, so it is installed after the probes have returned.
    omni::diag::InstallProcessGuard();

    const bool autoStartLaunch = HasCommandLineArgument(L"--autostart");
    g_redirectEvent = CreateEventW(nullptr, FALSE, FALSE, RedirectEventName);
    auto activatedArgs = AppInstance::GetCurrent().GetActivatedEventArgs();
    auto instance = AppInstance::FindOrRegisterForKey(InstanceKey);
    if (!instance.IsCurrent()) {
        //  A login launch that races an already running instance must exit silently.  Redirecting
        //  would pop the launcher at login, which is the one behaviour --autostart exists to avoid.
        if (autoStartLaunch) {
            CloseHandle(g_redirectEvent);
            g_redirectEvent = nullptr;
            return 0;
        }
        // The redirect crosses into the primary instance.  An unbounded wait here wedges this
        // process forever whenever that instance is wedged or already dying, so the wait is
        // capped: a later launch gives up and exits instead of lingering without a window.
        auto redirect = instance.RedirectActivationToAsync(activatedArgs);
        HANDLE const completed = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (completed != nullptr) {
            redirect.Completed([completed](winrt::Windows::Foundation::IAsyncAction const&,
                                           winrt::Windows::Foundation::AsyncStatus) {
                SetEvent(completed);
            });
            WaitForSingleObject(completed, RedirectWaitTimeoutMs);
            // Deliberately not closed: the completion callback can still fire while this frame
            // unwinds, and the process returns immediately afterwards.
        }
        CloseHandle(g_redirectEvent);
        g_redirectEvent = nullptr;
        return 0;
    }
    instance.Activated(&OnInstanceActivated);

    // The WinUI default-style optimizations (WinUI3 gh-11096) are deliberately NOT enabled.  The
    // switch is process-wide, must run before the XAML core exists, and redirects every control
    // default style to generic_perf2026.xaml / themeresources_perf2026.xaml.  The WinUI build we
    // stage does not ship those dictionaries, so the first style realized after the launcher window
    // is sized throws 0x802B000A ("Cannot locate resource from
    // 'ms-appx:///Microsoft.UI.Xaml/Themes/themeresources_perf2026.xaml'") and then 0x800F1001
    // ("'Unknown' is not a valid value for property 'FontFamily'").  XAML stows either one and
    // fail-fasts the process on the next frame, which is exactly what looked like a tab-switch or
    // IME crash; the stock dictionaries are the only set this runtime can realize.  Re-enable only
    // against a WinUI build that ships perf2026, and re-verify with _tmp/scripts/Run-TabWalk.ps1.
    // _tmp/audit/gui/20261026-1405-styleopt-ab.md.

    Application::Start([](auto&&)
    {
        winrt::make<implementation::App>();
    });
    if (g_redirectEvent != nullptr) {
        // Deliberately not closed.  The activation callback and the redirect waiter above both use
        // this handle, the process returns immediately afterwards, and the leak is exactly one
        // kernel object for the lifetime of a process that is already leaving.
    }
    return 0;
}

