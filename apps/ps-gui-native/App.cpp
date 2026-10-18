#include "pch.h"
#include "App.h"
#include "MainWindow.h"
#include "XamlMetaDataProvider.g.cpp"
#include "tests/LogicProbe.h"
#include "tests/ShellProbe.h"
#include <winrt/Microsoft.Windows.AppLifecycle.h>
#include <thread>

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
    }

    void App::OnLaunched(LaunchActivatedEventArgs const&)
    {
        bool openSettings = false;
        int argumentCount = 0;
        LPWSTR* arguments = CommandLineToArgvW(GetCommandLineW(), &argumentCount);
        if (arguments != nullptr) {
            for (int index = 1; index < argumentCount; ++index) {
                if (wcscmp(arguments[index], L"--settings") == 0) {
                    openSettings = true;
                    break;
                }
            }
            LocalFree(arguments);
        }

        auto mainWindow = winrt::make_self<implementation::MainWindow>();
        window = mainWindow.as<Microsoft::UI::Xaml::Window>();
        mainWindow->Activate();
        mainWindow->HideLauncher();
        // Preferences are daemon-owned state.  Load them before registering the global
        // hotkey so a persisted chord is authoritative from process startup, not only
        // after the user has opened and saved Settings once.
        mainWindow->ApplyPreferences();
        mainWindow->EnsureHotkeyRegistered();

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

    g_redirectEvent = CreateEventW(nullptr, FALSE, FALSE, RedirectEventName);
    auto activatedArgs = AppInstance::GetCurrent().GetActivatedEventArgs();
    auto instance = AppInstance::FindOrRegisterForKey(InstanceKey);
    if (!instance.IsCurrent()) {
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
