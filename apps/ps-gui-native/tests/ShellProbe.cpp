#include "pch.h"
#include "tests/ShellProbe.h"
#include "platform/ShellCapabilities.h"
#include "platform/NativeResultMenu.h"
#include "platform/ShellIcons.h"
#include "ipc/CrashGuard.h"
#include <shellapi.h>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <limits>
#include <string_view>
#include <vector>

// ASCII only labels: the result file is parsed by the harness, not read by a person.
namespace
{
    using omni::platform::ParseTerminalPreference;
    using omni::platform::ShellCapabilitySet;
    using omni::platform::ShellFileOperation;
    using omni::platform::ShellFileOperationJob;
    using omni::platform::ShellErrorKind;
    using omni::platform::ShellOutcome;
    using omni::platform::ShellService;
    using omni::platform::TerminalPreference;
    using omni::platform::IsShellIconKey;
    using omni::platform::CopyShellIconFramePremultiplied;
    using omni::platform::MaxShellIconEdgePx;
    using omni::platform::MaxShellIconFrameBytes;
    using omni::platform::MaxShellIconKeyChars;
    using omni::platform::MaxShellIconPathChars;
    using omni::platform::NormalizeShellIconKey;
    using omni::platform::ShellIconDirectoryKey;
    using omni::platform::ShellIconFrame;
    using omni::platform::ShellIconFrameBytes;
    using omni::platform::ShellIconFrameHasAlpha;
    using omni::platform::TryLoadShellIcon;

    struct ProbeArguments
    {
        std::wstring caseName{ L"pure" };
        std::wstring outPath;
        std::wstring target;
        std::wstring custom;
        std::wstring marker;
    };

    ProbeArguments ParseArguments()
    {
        ProbeArguments arguments;
        int count = 0;
        LPWSTR* raw = CommandLineToArgvW(GetCommandLineW(), &count);
        if (raw == nullptr) {
            return arguments;
        }
        for (int index = 1; index < count; ++index) {
            const std::wstring argument{ raw[index] };
            if (index + 1 >= count) {
                break;
            }
            if (argument == L"--case") { arguments.caseName = raw[++index]; }
            else if (argument == L"--out") { arguments.outPath = raw[++index]; }
            else if (argument == L"--path") { arguments.target = raw[++index]; }
            else if (argument == L"--custom") { arguments.custom = raw[++index]; }
            else if (argument == L"--marker") { arguments.marker = raw[++index]; }
        }
        LocalFree(raw);
        return arguments;
    }

    std::wstring g_out;
    unsigned int g_passed = 0;
    unsigned int g_failed = 0;

    std::string ToUtf8(std::wstring const& text)
    {
        if (text.empty()) {
            return std::string{};
        }
        const int needed = WideCharToMultiByte(CP_UTF8, 0, text.c_str(),
            static_cast<int>(text.size()), nullptr, 0, nullptr, nullptr);
        if (needed <= 0) {
            return std::string{};
        }
        std::vector<char> buffer(static_cast<size_t>(needed), 0);
        WideCharToMultiByte(CP_UTF8, 0, text.c_str(), static_cast<int>(text.size()),
            buffer.data(), needed, nullptr, nullptr);
        return std::string{ buffer.data(), static_cast<size_t>(needed) };
    }

    void Line(std::wstring const& text)
    {
        if (g_out.empty()) {
            return;
        }
        std::ofstream stream{ g_out, std::ios::app | std::ios::binary };
        if (stream) {
            stream << ToUtf8(text) << "\r\n";
        }
    }

    wchar_t const* KindName(ShellErrorKind kind)
    {
        switch (kind) {
        case ShellErrorKind::None: return L"None";
        case ShellErrorKind::NotFound: return L"NotFound";
        case ShellErrorKind::PermissionDenied: return L"PermissionDenied";
        case ShellErrorKind::Unsupported: return L"Unsupported";
        case ShellErrorKind::InvalidInput: return L"InvalidInput";
        case ShellErrorKind::TransientIo: return L"TransientIo";
        case ShellErrorKind::PermanentIo: return L"PermanentIo";
        case ShellErrorKind::ResourceLimit: return L"ResourceLimit";
        case ShellErrorKind::Cancelled: return L"Cancelled";
        }
        return L"Unknown";
    }

    wchar_t const* PreferenceName(TerminalPreference preference)
    {
        switch (preference) {
        case TerminalPreference::SystemDefault: return L"SystemDefault";
        case TerminalPreference::PowerShell: return L"PowerShell";
        case TerminalPreference::CommandPrompt: return L"CommandPrompt";
        case TerminalPreference::WindowsTerminal: return L"WindowsTerminal";
        case TerminalPreference::Custom: return L"Custom";
        }
        return L"Unknown";
    }

    void Check(bool condition, wchar_t const* label, std::wstring const& detail)
    {
        if (condition) {
            ++g_passed;
            Line(std::wstring{ L"ok " } + label + (detail.empty() ? std::wstring{} : L" " + detail));
        }
        else {
            ++g_failed;
            Line(std::wstring{ L"FAIL " } + label + (detail.empty() ? std::wstring{} : L" " + detail));
        }
    }

    void CheckKind(ShellOutcome const& outcome, wchar_t const* label, ShellErrorKind expected)
    {
        Check(outcome.kind == expected, label, std::wstring{ L"kind=" } + KindName(outcome.kind)
            + L" expected=" + KindName(expected) + L" native=" + std::to_wstring(outcome.nativeCode));
    }

    // Bounded read: the probe only reads files that it created itself, and a stale marker
    // from an earlier run must never turn into an unbounded allocation.
    std::wstring ReadTextFile(std::wstring const& path)
    {
        std::ifstream stream{ path, std::ios::binary };
        if (!stream) {
            return std::wstring{};
        }
        constexpr std::streamsize MaxMarkerBytes = 4096;
        std::vector<char> buffer(static_cast<size_t>(MaxMarkerBytes), 0);
        stream.read(buffer.data(), MaxMarkerBytes);
        const std::streamsize read = stream.gcount();
        if (read <= 0) {
            return std::wstring{};
        }
        const std::string bytes{ buffer.data(), static_cast<size_t>(read) };
        const int needed = MultiByteToWideChar(CP_UTF8, 0, bytes.c_str(),
            static_cast<int>(bytes.size()), nullptr, 0);
        if (needed <= 0) {
            return std::wstring{};
        }
        std::vector<wchar_t> wide(static_cast<size_t>(needed), 0);
        MultiByteToWideChar(CP_UTF8, 0, bytes.c_str(), static_cast<int>(bytes.size()),
            wide.data(), needed);
        std::wstring text{ wide.data(), static_cast<size_t>(needed) };
        while (!text.empty() && (text.back() == wchar_t(13) || text.back() == wchar_t(10)
            || text.back() == wchar_t(32))) {
            text.pop_back();
        }
        return text;
    }

    std::wstring EnvironmentValue(wchar_t const* name)
    {
        std::vector<wchar_t> buffer(512, 0);
        const DWORD length = GetEnvironmentVariableW(name, buffer.data(),
            static_cast<DWORD>(buffer.size()));
        if (length == 0 || static_cast<size_t>(length) >= buffer.size()) {
            return std::wstring{};
        }
        return std::wstring{ buffer.data(), length };
    }

    void RunPureCase(ProbeArguments const& args)
    {
        const ShellCapabilitySet capabilities = ShellService::Current().Capabilities();
        Check(capabilities.openPath, L"capability.open_path", std::wstring{});
        Check(capabilities.revealAndSelect, L"capability.reveal_and_select", std::wstring{});
        Check(capabilities.systemContextMenu, L"capability.system_context_menu", std::wstring{});
        Check(capabilities.openTerminalHere, L"capability.open_terminal_here", std::wstring{});
        Check(capabilities.openWith, L"capability.open_with", std::wstring{});
        Check(capabilities.properties, L"capability.properties", std::wstring{});
        const std::wstring comSpecValue = EnvironmentValue(L"ComSpec");
        const std::wstring comSpec = comSpecValue.empty() ? std::wstring{ L"cmd.exe" } : comSpecValue;
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::PowerShell, std::wstring{})
            == std::wstring{ L"powershell.exe" }, L"target.powershell", std::wstring{});
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::CommandPrompt, std::wstring{})
            == comSpec, L"target.command_prompt", L"value=" + comSpec);
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::SystemDefault, std::wstring{})
            == comSpec, L"target.system_default", std::wstring{});
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::WindowsTerminal, std::wstring{})
            == std::wstring{ L"wt.exe" }, L"target.windows_terminal", std::wstring{});
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::Custom, L"D:\\Tools\\my term.exe")
            == std::wstring{ L"D:\\Tools\\my term.exe" }, L"target.custom_pass_through", std::wstring{});
        Check(ParseTerminalPreference(L"") == TerminalPreference::SystemDefault,
            L"parse.empty_is_system_default", std::wstring{});
        Check(ParseTerminalPreference(L"powershell") == TerminalPreference::PowerShell,
            L"parse.powershell", std::wstring{});
        Check(ParseTerminalPreference(L"POWERSHELL.EXE") == TerminalPreference::PowerShell,
            L"parse.powershell_upper_case", std::wstring{});
        Check(ParseTerminalPreference(L"cmd") == TerminalPreference::CommandPrompt,
            L"parse.cmd", std::wstring{});
        Check(ParseTerminalPreference(L"Cmd.exe") == TerminalPreference::CommandPrompt,
            L"parse.cmd_mixed_case", std::wstring{});
        Check(ParseTerminalPreference(L"wt") == TerminalPreference::WindowsTerminal,
            L"parse.wt", std::wstring{});
        Check(ParseTerminalPreference(L"WT.EXE") == TerminalPreference::WindowsTerminal,
            L"parse.wt_upper_case", std::wstring{});
        Check(ParseTerminalPreference(L"C:\\Tools\\my terminal.exe") == TerminalPreference::Custom,
            L"parse.explicit_path_is_custom", std::wstring{});
        Check(ParseTerminalPreference(L"terminal with a space") == TerminalPreference::Custom,
            L"parse.unknown_word_is_custom", std::wstring{});
        Check(ParseTerminalPreference(L"C\u00C7 md.exe") == TerminalPreference::Custom,
            L"parse.non_ascii_is_custom", std::wstring{});
        Check(ParseTerminalPreference(std::wstring(32767, wchar_t(120))) == TerminalPreference::Custom,
            L"parse.length_at_limit", std::wstring{});
        Check(ParseTerminalPreference(std::wstring(32768, wchar_t(120))) == TerminalPreference::Custom,
            L"parse.length_above_limit", std::wstring{});
        Check(ShellService::TerminalWorkingDirectory(std::wstring{}).empty(),
            L"workingdirectory.empty_path_is_empty", std::wstring{});
        Check(ShellService::TerminalWorkingDirectory(L"C:\\") == std::wstring{ L"C:\\" },
            L"workingdirectory.drive_root_is_itself", std::wstring{});
        Check(ShellService::TerminalWorkingDirectory(L"X:\\no\\such\\file.txt")
            == std::wstring{ L"X:\\no\\such" },
            L"workingdirectory.missing_path_uses_lexical_parent", std::wstring{});
        std::wstring existingFile = args.target;
        if (existingFile.empty()) {
            std::vector<wchar_t> buffer(4096, 0);
            const DWORD length = GetModuleFileNameW(nullptr, buffer.data(),
                static_cast<DWORD>(buffer.size()));
            if (length > 0 && length < buffer.size()) {
                existingFile.assign(buffer.data(), length);
            }
        }
        const std::wstring existingDirectory = ShellService::TerminalWorkingDirectory(existingFile);
        Check(!existingFile.empty() && !existingDirectory.empty(),
            L"workingdirectory.target_is_resolvable",
            L"file=" + existingFile + L" directory=" + existingDirectory);
        Check(ShellService::TerminalWorkingDirectory(existingDirectory) == existingDirectory,
            L"workingdirectory.existing_directory_is_itself", existingDirectory);
        Check(ShellService::TerminalWorkingDirectory(existingFile) == existingDirectory,
            L"workingdirectory.existing_file_uses_parent", existingDirectory);
        const std::wstring fallback{ L"action could not be completed" };
        ShellErrorKind const explained[] = { ShellErrorKind::Unsupported, ShellErrorKind::NotFound,
            ShellErrorKind::PermissionDenied, ShellErrorKind::InvalidInput,
            ShellErrorKind::ResourceLimit,
            ShellErrorKind::Cancelled };
        bool allExplained = true;
        for (ShellErrorKind const kind : explained) {
            ShellOutcome outcome;
            outcome.kind = kind;
            const std::wstring text = ShellService::DescribeFailure(outcome, fallback);
            if (text.empty() || text == fallback) {
                allExplained = false;
            }
        }
        Check(allExplained, L"describe.structured_kinds_have_operator_text", std::wstring{});
        ShellErrorKind const passthrough[] = { ShellErrorKind::None, ShellErrorKind::TransientIo,
            ShellErrorKind::PermanentIo };
        bool fallbackKept = true;
        for (ShellErrorKind const kind : passthrough) {
            ShellOutcome outcome;
            outcome.kind = kind;
            if (ShellService::DescribeFailure(outcome, fallback) != fallback) {
                fallbackKept = false;
            }
        }
        Check(fallbackKept, L"describe.io_kinds_keep_caller_wording", std::wstring{});
        Check(ShellService::DescribeTerminalTarget(TerminalPreference::Custom,
            std::wstring{}).empty(), L"target.custom_without_value_is_empty", std::wstring{});
        CheckKind(ShellService::Current().OpenPath(std::wstring{}), L"guard.open_empty_path",
            ShellErrorKind::InvalidInput);
        CheckKind(ShellService::Current().RevealAndSelect(std::wstring{}), L"guard.reveal_empty_path",
            ShellErrorKind::InvalidInput);
        CheckKind(ShellService::Current().OpenWithDialog(std::wstring{}, nullptr),
            L"guard.open_with_empty_path", ShellErrorKind::InvalidInput);
        CheckKind(ShellService::Current().ShowProperties(std::wstring{}, nullptr),
            L"guard.properties_empty_path", ShellErrorKind::InvalidInput);
        CheckKind(ShellService::Current().OpenTerminalHere(std::wstring{},
            TerminalPreference::SystemDefault, std::wstring{}), L"guard.terminal_empty_path",
            ShellErrorKind::NotFound);
        CheckKind(ShellService::Current().OpenTerminalHere(L"X:\\no\\such\\file.txt",
            TerminalPreference::SystemDefault, std::wstring{}),
            L"guard.terminal_missing_directory", ShellErrorKind::NotFound);
        CheckKind(ShellService::Current().ShowSystemContextMenu(nullptr, L"C:\\", 0, 0),
            L"guard.menu_without_owner_window", ShellErrorKind::InvalidInput);
        CheckKind(ShellService::Current().ShowSystemContextMenu(nullptr, L"C:\\",
            static_cast<long long>(std::numeric_limits<int>::max()) + 1, 0),
            L"guard.menu_anchor_out_of_range", ShellErrorKind::InvalidInput);
        Check(ShellService::ProbeSystemContextMenuVerbs(std::wstring{}) == 0u,
            L"guard.menu_probe_empty_path", std::wstring{});
        long long forwardingResult = 0;
        Check(!ShellService::ForwardContextMenuMessage(WM_INITMENUPOPUP, 0, 0, forwardingResult),
            L"guard.forward_without_tracking", std::wstring{});
        Check(ShellService::ForwardedContextMenuMessages() == 0u,
            L"guard.forward_counter_idle", std::wstring{});
    }

    // The marker file carries the working directory that the child process actually received. The
    // comparison ignores case and a trailing separator because that is how the system reports a
    // path, not a difference in identity.
    bool SamePathText(std::wstring left, std::wstring right)
    {
        while (left.size() > 3 && left.back() == wchar_t(92)) {
            left.pop_back();
        }
        while (right.size() > 3 && right.back() == wchar_t(92)) {
            right.pop_back();
        }
        if (left.size() != right.size()) {
            return false;
        }
        for (size_t index = 0; index < left.size(); ++index) {
            const wchar_t first = left[index] < 0x80
                ? static_cast<wchar_t>(towlower(left[index])) : left[index];
            const wchar_t second = right[index] < 0x80
                ? static_cast<wchar_t>(towlower(right[index])) : right[index];
            if (first != second) {
                return false;
            }
        }
        return true;
    }

    // 83: the terminal action is only meaningful when the process really starts inside the folder
    // of the result, so the probe launches a script that records its own working directory.
    void RunTerminalCase(ProbeArguments const& args)
    {
        const std::wstring expected = ShellService::TerminalWorkingDirectory(args.target);
        const ShellOutcome launched = ShellService::Current().OpenTerminalHere(
            args.target, TerminalPreference::Custom, args.custom);
        CheckKind(launched, L"terminal.custom_launch", ShellErrorKind::None);
        std::wstring markerText;
        const ULONGLONG deadline = GetTickCount64() + 4000;
        while (GetTickCount64() < deadline) {
            markerText = ReadTextFile(args.marker);
            if (!markerText.empty()) {
                break;
            }
            Sleep(25);
        }
        Check(SamePathText(markerText, expected), L"terminal.child_working_directory_matches",
            L"marker=" + markerText + L" expected=" + expected);
        CheckKind(ShellService::Current().OpenTerminalHere(args.target, TerminalPreference::Custom,
            L"X:\\no\\such\\terminal.exe"), L"terminal.missing_executable", ShellErrorKind::NotFound);
        CheckKind(ShellService::Current().OpenTerminalHere(args.target, TerminalPreference::Custom,
            std::wstring{ L"X:\\a\\" } + std::wstring(1, wchar_t(34)) + L"b.exe"),
            L"terminal.quoted_executable_is_rejected", ShellErrorKind::InvalidInput);
    }

    void RunOpenCase(ProbeArguments const& args)
    {
        // 31: a stale result has to fail fast with a structured kind. A modal shell dialog would
        // block here, so the elapsed time is part of the assertion, not just the error kind.
        const ULONGLONG started = GetTickCount64();
        const ShellOutcome missing = ShellService::Current().OpenPath(args.target + L".missing");
        const unsigned long long elapsed = GetTickCount64() - started;
        CheckKind(missing, L"open.missing_file", ShellErrorKind::NotFound);
        Check(elapsed < 2000u, L"open.missing_file_reports_without_dialog",
            L"elapsedMs=" + std::to_wstring(elapsed));
        CheckKind(ShellService::Current().OpenPath(args.target), L"open.existing_file",
            ShellErrorKind::None);
        CheckKind(ShellService::Current().OpenPath(std::wstring{}), L"open.empty_path",
            ShellErrorKind::InvalidInput);
    }

    void RunRevealCase(ProbeArguments const& args)
    {
        const ShellOutcome missing =
            ShellService::Current().RevealAndSelect(args.target + L".missing");
        Line(std::wstring{ L"reveal.missing_file.observed kind=" } + KindName(missing.kind)
            + L" native=" + std::to_wstring(missing.nativeCode));
        Check(missing.kind != ShellErrorKind::None, L"reveal.missing_file_reports", std::wstring{});
        CheckKind(ShellService::Current().RevealAndSelect(args.target), L"reveal.existing_file",
            ShellErrorKind::None);
        CheckKind(ShellService::Current().RevealAndSelect(std::wstring{}), L"reveal.empty_path",
            ShellErrorKind::InvalidInput);
    }

    // 50 #13: the menu entry exists only when the shell really has verbs for the item, so the
    // probe counts them through the same code path that the launcher uses.
    void RunMenuCase(ProbeArguments const& args)
    {
        const unsigned long fileVerbs = ShellService::ProbeSystemContextMenuVerbs(args.target);
        Check(fileVerbs > 0u, L"menu.file_item_offers_verbs", L"verbs=" + std::to_wstring(fileVerbs));
        const unsigned long folderVerbs = ShellService::ProbeSystemContextMenuVerbs(
            ShellService::TerminalWorkingDirectory(args.target));
        Check(folderVerbs > 0u, L"menu.folder_item_offers_verbs",
            L"verbs=" + std::to_wstring(folderVerbs));
        const unsigned long missingVerbs =
            ShellService::ProbeSystemContextMenuVerbs(args.target + L".missing");
        Line(L"menu.missing_item.observed verbs=" + std::to_wstring(missingVerbs));
        Check(ShellService::ProbeSystemContextMenuVerbs(std::wstring{}) == 0u,
            L"menu.empty_path_offers_no_verbs", std::wstring{});
    }

    unsigned long g_forwardedByWindow = 0;

    // 82: the owner window has to hand the menu messages back to the shell while the shell owns
    // the message pump. This does exactly what the launcher window procedure does, and nothing
    // more, so the probe measures the real forwarding path.
    LRESULT CALLBACK ProbeWindowProc(HWND window, unsigned int message, WPARAM wordParameter,
        LPARAM longParameter)
    {
        long long forwarded = 0;
        if (message == WM_INITMENUPOPUP || message == WM_MENUSELECT || message == WM_ENTERIDLE
            || message == WM_MEASUREITEM || message == WM_DRAWITEM || message == WM_MENUCHAR) {
            if (ShellService::ForwardContextMenuMessage(message,
                static_cast<unsigned long long>(wordParameter),
                static_cast<long long>(longParameter), forwarded)) {
                ++g_forwardedByWindow;
                return static_cast<LRESULT>(forwarded);
            }
        }
        return DefWindowProcW(window, message, wordParameter, longParameter);
    }

    // 82 end to end: a real tracking menu, a real shell popup window and a real dismiss key.
    void RunMenuTrackCase(ProbeArguments const& args)
    {
        const HINSTANCE instance = GetModuleHandleW(nullptr);
        WNDCLASSEXW windowClass{};
        windowClass.cbSize = sizeof(windowClass);
        windowClass.lpfnWndProc = ProbeWindowProc;
        windowClass.hInstance = instance;
        windowClass.lpszClassName = L"OmniRepereShellProbeWindow";
        if (RegisterClassExW(&windowClass) == 0) {
            Check(false, L"menu.track.window_class",
                L"native=" + std::to_wstring(static_cast<long>(GetLastError())));
            return;
        }
        HWND window = CreateWindowExW(0, windowClass.lpszClassName, L"OmniRepere Shell Probe",
            WS_OVERLAPPED, 0, 0, 0, 0, nullptr, nullptr, instance, nullptr);
        if (window == nullptr) {
            Check(false, L"menu.track.window",
                L"native=" + std::to_wstring(static_cast<long>(GetLastError())));
            return;
        }
        g_forwardedByWindow = 0;
        // The harness polls this line, waits for the shell popup and then posts a real ESC key.
        Line(L"menu.track.opening");
        // A real screen point: the service no longer samples the cursor, so the probe has to
        // supply the same anchor the launcher would have captured (KI-2026-11-01-14).
        const long long anchorX = static_cast<long long>(GetSystemMetrics(SM_CXSCREEN)) / 2;
        const long long anchorY = static_cast<long long>(GetSystemMetrics(SM_CYSCREEN)) / 2;
        const ShellOutcome shown =
            ShellService::Current().ShowSystemContextMenu(window, args.target, anchorX, anchorY);
        const unsigned long serviceForwarded = ShellService::ForwardedContextMenuMessages();
        CheckKind(shown, L"menu.track.dismissed", ShellErrorKind::None);
        Check(g_forwardedByWindow > 0u, L"menu.track_owner_window_forwarded_messages",
            L"count=" + std::to_wstring(g_forwardedByWindow));
        Check(serviceForwarded == g_forwardedByWindow, L"menu.track_service_counter_matches",
            L"service=" + std::to_wstring(serviceForwarded)
            + L" window=" + std::to_wstring(g_forwardedByWindow));
        DestroyWindow(window);
        UnregisterClassW(windowClass.lpszClassName, instance);
    }

    // Gate A requires evidence that shell mutations actually landed on the volume.
    // Every path is created below the probe run directory and only the Recycle step uses
    // the user's normal deletion policy.
    void RunFileOperationsCase(ProbeArguments const& args)
    {
        const std::filesystem::path targetPath{ args.target.c_str() };
        const std::filesystem::path runRoot = targetPath.parent_path()
            / (L"fileops-" + std::to_wstring(GetCurrentProcessId()));
        std::filesystem::remove_all(runRoot);
        const std::filesystem::path sourceDirectory = runRoot / L"source";
        const std::filesystem::path destinationDirectory = runRoot / L"destination";
        const bool directoriesCreated = std::filesystem::create_directories(sourceDirectory)
            && std::filesystem::create_directories(destinationDirectory);
        Check(directoriesCreated, L"fileops.real_directories_created", std::wstring{});

        const std::filesystem::path original = sourceDirectory / L"probe.txt";
        {
            std::ofstream stream{ original, std::ios::binary | std::ios::trunc };
            stream << "OmniRepere real shell probe";
        }
        Check(std::filesystem::exists(original), L"fileops.real_source_created", std::wstring{});

        const std::filesystem::path renamed = sourceDirectory / L"renamed.txt";
        ShellFileOperationJob renameJob;
        renameJob.operation = ShellFileOperation::Rename;
        renameJob.sources = { original.wstring() };
        renameJob.newName = L"renamed.txt";
        const ShellOutcome renameOutcome = ShellService::Current().RunFileOperation(renameJob, nullptr);
        CheckKind(renameOutcome, L"fileops.real_rename", ShellErrorKind::None);
        Check(std::filesystem::exists(renamed) && !std::filesystem::exists(original),
            L"fileops.rename_landed_on_volume", std::wstring{});

        ShellFileOperationJob copyJob;
        copyJob.operation = ShellFileOperation::Copy;
        copyJob.sources = { renamed.wstring() };
        copyJob.destination = destinationDirectory.wstring();
        const ShellOutcome copyOutcome = ShellService::Current().RunFileOperation(copyJob, nullptr);
        const std::filesystem::path copied = destinationDirectory / L"renamed.txt";
        CheckKind(copyOutcome, L"fileops.real_copy", ShellErrorKind::None);
        Check(std::filesystem::exists(copied) && std::filesystem::file_size(copied) > 0u,
            L"fileops.copy_landed_on_volume", std::wstring{});

        ShellFileOperationJob moveJob;
        moveJob.operation = ShellFileOperation::Move;
        moveJob.sources = { copied.wstring() };
        moveJob.destination = sourceDirectory.wstring();
        const ShellOutcome moveOutcome = ShellService::Current().RunFileOperation(moveJob, nullptr);
        CheckKind(moveOutcome, L"fileops.real_move", ShellErrorKind::None);
        Check(!std::filesystem::exists(copied) && std::filesystem::exists(renamed),
            L"fileops.move_landed_on_volume", std::wstring{});

        ShellFileOperationJob recycleJob;
        recycleJob.operation = ShellFileOperation::Recycle;
        recycleJob.sources = { renamed.wstring() };
        const ShellOutcome recycleOutcome = ShellService::Current().RunFileOperation(recycleJob, nullptr);
        CheckKind(recycleOutcome, L"fileops.real_recycle", ShellErrorKind::None);
        Check(!std::filesystem::exists(renamed),
            L"fileops.recycle_removed_source", std::wstring{});

        // Everything below is the failure half of the contract, which is the half that protects a
        // volume.  Validation is pure and runs before an apartment is entered, so its answers do not
        // depend on a shell being present (repo rules 1, 10).
        const auto writeText = [](std::filesystem::path const& path, std::string_view text)
        {
            std::ofstream stream{ path, std::ios::binary | std::ios::trunc };
            stream << text;
        };
        const auto countEntries = [](std::filesystem::path const& folder)
        {
            std::size_t entries = 0u;
            std::error_code error;
            for (std::filesystem::directory_iterator iterator{ folder,
                std::filesystem::directory_options::skip_permission_denied, error };
                !error && iterator != std::filesystem::directory_iterator(); iterator.increment(error)) {
                ++entries;
            }
            return entries;
        };

        ShellFileOperationJob emptyBatch;
        emptyBatch.operation = ShellFileOperation::Recycle;
        CheckKind(ShellService::ValidateFileOperationJob(emptyBatch),
            L"fileops.validate_empty_batch_is_invalid", ShellErrorKind::InvalidInput);

        ShellFileOperationJob overCap;
        overCap.operation = ShellFileOperation::Recycle;
        for (std::size_t index = 0u; index <= omni::platform::MaxShellOperationSources; ++index) {
            overCap.sources.push_back(runRoot.wstring());
        }
        CheckKind(ShellService::ValidateFileOperationJob(overCap),
            L"fileops.over_cap_batch_is_resource_limit", ShellErrorKind::ResourceLimit);
        // Boundary-1 of the same ceiling: the largest batch the layer promises to run is accepted.
        ShellFileOperationJob atCap = overCap;
        atCap.sources.pop_back();
        CheckKind(ShellService::ValidateFileOperationJob(atCap),
            L"fileops.at_cap_batch_is_accepted", ShellErrorKind::None);

        ShellFileOperationJob traversal;
        traversal.sources = { destinationDirectory.wstring() };
        traversal.newName = L"..\\escaped.txt";
        CheckKind(ShellService::Current().RunFileOperation(traversal, nullptr),
            L"fileops.rename_name_with_separator_is_refused", ShellErrorKind::InvalidInput);
        Check(!std::filesystem::exists(runRoot.parent_path() / L"escaped.txt"),
            L"fileops.rename_traversal_wrote_nothing", std::wstring{});

        ShellFileOperationJob traversalDot = traversal;
        traversalDot.newName = L"..";
        CheckKind(ShellService::Current().RunFileOperation(traversalDot, nullptr),
            L"fileops.rename_name_parent_directory_is_refused", ShellErrorKind::InvalidInput);

        ShellFileOperationJob twoRenames;
        twoRenames.sources = { sourceDirectory.wstring(), destinationDirectory.wstring() };
        twoRenames.newName = L"both.txt";
        CheckKind(ShellService::Current().RunFileOperation(twoRenames, nullptr),
            L"fileops.rename_of_several_objects_is_refused", ShellErrorKind::InvalidInput);

        ShellFileOperationJob nowhereToCopy;
        nowhereToCopy.operation = ShellFileOperation::Move;
        nowhereToCopy.sources = { destinationDirectory.wstring() };
        CheckKind(ShellService::Current().RunFileOperation(nowhereToCopy, nullptr),
            L"fileops.move_without_destination_is_refused", ShellErrorKind::InvalidInput);

        const std::filesystem::path vanished = runRoot / L"vanished.txt";
        ShellFileOperationJob renameMissing;
        renameMissing.sources = { vanished.wstring() };
        renameMissing.newName = L"whatever.txt";
        CheckKind(ShellService::Current().RunFileOperation(renameMissing, nullptr),
            L"fileops.rename_missing_source_is_not_found", ShellErrorKind::NotFound);

        ShellFileOperationJob recycleMissing;
        recycleMissing.operation = ShellFileOperation::Recycle;
        recycleMissing.sources = { vanished.wstring() };
        const ShellOutcome recycleMissingOutcome =
            ShellService::Current().RunFileOperation(recycleMissing, nullptr);
        Check(!recycleMissingOutcome.Succeeded(),
            L"fileops.recycle_missing_source_is_not_reported_as_success",
            std::wstring{ L"kind=" } + KindName(recycleMissingOutcome.kind)
                + L" native=" + std::to_wstring(recycleMissingOutcome.nativeCode));

        // FOF_RENAMEONCOLLISION is a safety rule rather than a convenience: the plan the user
        // confirmed never said anything would be replaced, so a copy onto an occupied name has to
        // leave both objects on the volume with the survivor byte-for-byte untouched.
        const std::filesystem::path clash = destinationDirectory / L"clash.txt";
        writeText(clash, "aaaaaaaaaa");
        const std::filesystem::path incoming = sourceDirectory / L"clash.txt";
        writeText(incoming, "bb");
        const std::size_t clashEntriesBefore = countEntries(destinationDirectory);
        ShellFileOperationJob clashJob;
        clashJob.operation = ShellFileOperation::Copy;
        clashJob.sources = { incoming.wstring() };
        clashJob.destination = destinationDirectory.wstring();
        CheckKind(ShellService::Current().RunFileOperation(clashJob, nullptr),
            L"fileops.collision_copy_is_not_an_error", ShellErrorKind::None);
        Check(std::filesystem::exists(clash) && std::filesystem::file_size(clash) == 10u,
            L"fileops.collision_survivor_is_untouched",
            L"bytes=" + std::to_wstring(std::filesystem::exists(clash)
                ? std::filesystem::file_size(clash) : 0u));
        Check(std::filesystem::exists(incoming), L"fileops.collision_source_is_kept", std::wstring{});
        Check(countEntries(destinationDirectory) == clashEntriesBefore + 1u,
            L"fileops.collision_wrote_one_renamed_copy",
            L"entries=" + std::to_wstring(countEntries(destinationDirectory)));

        // permanentDelete is the single flag that skips the Recycle Bin, and the decision model only
        // raises it behind the typed phrase (doc 66), so the volume truth is measured here rather
        // than inferred from the flag.
        const std::filesystem::path permanent = sourceDirectory / L"permanent.txt";
        writeText(permanent, "x");
        ShellFileOperationJob permanentJob;
        permanentJob.operation = ShellFileOperation::Recycle;
        permanentJob.sources = { permanent.wstring() };
        permanentJob.permanentDelete = true;
        CheckKind(ShellService::Current().RunFileOperation(permanentJob, nullptr),
            L"fileops.permanent_delete_reports_success", ShellErrorKind::None);
        Check(!std::filesystem::exists(permanent),
            L"fileops.permanent_delete_removed_source", std::wstring{});

        // A batch is one transaction, and the honest invariant is about the answer: if one of the
        // selected objects vanished while the panel was open, the request must not come back as a
        // clean success over a partially deleted selection.
        const std::filesystem::path batchFirst = sourceDirectory / L"batch-a.txt";
        const std::filesystem::path batchSecond = sourceDirectory / L"batch-b.txt";
        writeText(batchFirst, "a");
        writeText(batchSecond, "b");
        ShellFileOperationJob partialBatch;
        partialBatch.operation = ShellFileOperation::Recycle;
        partialBatch.sources = { batchFirst.wstring(), (runRoot / L"batch-c-missing.txt").wstring() };
        const ShellOutcome partialOutcome =
            ShellService::Current().RunFileOperation(partialBatch, nullptr);
        Check(!partialOutcome.Succeeded(),
            L"fileops.partially_missing_batch_is_not_reported_as_success",
            std::wstring{ L"kind=" } + KindName(partialOutcome.kind)
                + L" native=" + std::to_wstring(partialOutcome.nativeCode));
        Line(L"fileops.partially_missing_disposition firstGone="
            + std::wstring{ std::filesystem::exists(batchFirst) ? L"false" : L"true" }
            + L" secondGone="
            + std::wstring{ std::filesystem::exists(batchSecond) ? L"false" : L"true" });

        // The whole batch that is really there does land, which keeps the refusal above from being
        // indistinguishable from "batches never work".
        ShellFileOperationJob fullBatch;
        fullBatch.operation = ShellFileOperation::Recycle;
        fullBatch.sources = { batchFirst.wstring(), batchSecond.wstring() };
        CheckKind(ShellService::Current().RunFileOperation(fullBatch, nullptr),
            L"fileops.full_batch_recycle_reports_success", ShellErrorKind::None);
        Check(!std::filesystem::exists(batchFirst) && !std::filesystem::exists(batchSecond),
            L"fileops.full_batch_recycle_removed_both_sources", std::wstring{});

        std::filesystem::remove_all(runRoot);
        Check(!std::filesystem::exists(runRoot), L"fileops.run_root_cleaned_up", std::wstring{});
    }

    // A frame the UI would accept: square arithmetic, inside the cap, and carrying alpha.  The
    // loader promises all four or nothing, so the probe checks the same contract per family.
    bool FrameIsSane(ShellIconFrame const& frame)
    {
        if (frame.IsEmpty() || frame.width > MaxShellIconEdgePx || frame.height > MaxShellIconEdgePx) {
            return false;
        }
        if (frame.stride != frame.width * 4u) {
            return false;
        }
        if (ShellIconFrameBytes(frame) != std::size_t{ frame.width } * frame.height * 4u) {
            return false;
        }
        return ShellIconFrameBytes(frame) <= MaxShellIconFrameBytes && ShellIconFrameHasAlpha(frame);
    }

    ShellIconFrame MakeFrame(std::uint32_t edge, std::uint8_t alpha)
    {
        ShellIconFrame frame;
        frame.width = edge;
        frame.height = edge;
        frame.stride = edge * 4u;
        frame.pixels.assign(std::size_t{ edge } * edge * 4u, 0x40u);
        for (std::size_t offset = 3u; offset < frame.pixels.size(); offset += 4u) {
            frame.pixels[offset] = alpha;
        }
        return frame;
    }

    void RunShellIconCase()
    {
        std::wstring key;

        // -- the key is the cache identity, so it has to be stable per family and per object kind.
        Check(NormalizeShellIconKey(L"C:\\Reports\\Report.DOCX", key) && key == L".docx",
            L"shellicon.key_folds_extension_case", key);
        std::wstring other;
        Check(NormalizeShellIconKey(L"C:\\a.PDF", key) && NormalizeShellIconKey(L"C:\\b.pdf", other)
            && key == other, L"shellicon.one_key_per_family", key + L"/" + other);
        Check(NormalizeShellIconKey(L"C:\\work\\README", key) && key.empty()
            && IsShellIconKey(key), L"shellicon.extensionless_is_the_generic_bucket", key);
        Check(NormalizeShellIconKey(L"C:\\work\\.gitignore", key) && key.empty(),
            L"shellicon.dotfile_has_no_extension", key);
        Check(NormalizeShellIconKey(L"D:\\Photos\\Shanghai\\", key)
            && key == ShellIconDirectoryKey, L"shellicon.trailing_backslash_is_a_folder", key);
        Check(NormalizeShellIconKey(L"\\\\share\\media\\", key) && key == ShellIconDirectoryKey,
            L"shellicon.trailing_slash_is_a_folder", key);
        Check(NormalizeShellIconKey(L"C:\\", key) && key == ShellIconDirectoryKey,
            L"shellicon.volume_root_is_a_folder", key);
        Check(NormalizeShellIconKey(L"C:\\my.folder\\notes", key) && key.empty(),
            L"shellicon.dot_in_a_directory_name_is_not_an_extension", key);
        Check(NormalizeShellIconKey(L"C:\\a\\archive.tar.gz", key) && key == L".gz",
            L"shellicon.multi_dot_uses_the_last_extension", key);

        // -- boundaries: both limits are checked at -1, at, and +1 (repo rule 25).
        Check(!NormalizeShellIconKey(L"", key), L"shellicon.empty_path_is_refused", key);
        // Both limits at -1/+1 as well: the prefix is 5 wide and .txt is 4, so the pad fixes the
        // total exactly and the two rows differ by one character.
        const std::wstring longPath = L"C:\\a\\"
            + std::wstring(MaxShellIconPathChars - 8u, L'x') + L".txt";
        Check(!NormalizeShellIconKey(longPath, key), L"shellicon.over_long_path_is_refused",
            std::to_wstring(longPath.size()));
        const std::wstring edgePath = L"C:\\a\\"
            + std::wstring(MaxShellIconPathChars - 9u, L'x') + L".txt";
        Check(NormalizeShellIconKey(edgePath, key) && key == L".txt",
            L"shellicon.path_at_the_limit_is_accepted",
            std::to_wstring(edgePath.size()) + L" key=" + key);
        const std::wstring widest = L".txt" + std::wstring(MaxShellIconKeyChars - 4u, L'x');
        Check(NormalizeShellIconKey(L"C:\\a" + widest, key) && key == widest,
            L"shellicon.extension_at_the_limit_is_accepted", key);
        const std::wstring tooWide = L".txt" + std::wstring(MaxShellIconKeyChars - 3u, L'x');
        Check(!NormalizeShellIconKey(L"C:\\a" + tooWide, key),
            L"shellicon.over_long_extension_is_refused", std::to_wstring(tooWide.size()));
        // Built from code units rather than an escape sequence: the source file stays 7-bit and the
        // fold still has a non-ASCII extension to leave alone.
        const std::wstring cjkExtension = L"." + std::wstring(1, static_cast<wchar_t>(0x4E2D))
            + std::wstring(1, static_cast<wchar_t>(0x6587));
        Check(NormalizeShellIconKey(L"C:\\a" + cjkExtension, key) && key == cjkExtension
            && IsShellIconKey(key), L"shellicon.non_ascii_extension_is_kept_not_folded",
            std::to_wstring(key.size()));

        // -- IsShellIconKey is the last gate before a string reaches the shell.
        Check(IsShellIconKey(L""), L"shellicon.empty_key_is_a_key", std::wstring{});
        Check(IsShellIconKey(ShellIconDirectoryKey), L"shellicon.sentinel_is_a_key", std::wstring{});
        Check(IsShellIconKey(L".txt"), L"shellicon.bare_extension_is_a_key", std::wstring{});
        Check(!IsShellIconKey(L"."), L"shellicon_lone_dot_is_refused", std::wstring{});
        Check(!IsShellIconKey(L"txt"), L"shellicon_key_without_dot_is_refused", std::wstring{});
        Check(!IsShellIconKey(L".a/b") && !IsShellIconKey(L".a\\b"),
            L"shellicon_key_with_separator_is_refused", std::wstring{});
        Check(!IsShellIconKey(L".a:b") && !IsShellIconKey(L".a*b") && !IsShellIconKey(L".a?b"),
            L"shellicon_key_with_shell_characters_is_refused", std::wstring{});
        std::wstring nulKey{ L".a" };
        nulKey.push_back(static_cast<wchar_t>(0));
        nulKey.push_back(L'b');
        Check(!IsShellIconKey(nulKey), L"shellicon_key_with_nul_is_refused",
            std::to_wstring(nulKey.size()));
        Check(!IsShellIconKey(L".txt" + std::wstring(MaxShellIconKeyChars - 3u, L'x')),
            L"shellicon_over_long_key_is_refused", std::wstring{});

        // -- frame math is what bounds the UI cache, so it is reported from the buffer.
        ShellIconFrame empty;
        Check(empty.IsEmpty() && ShellIconFrameBytes(empty) == 0u
            && !ShellIconFrameHasAlpha(empty), L"shellicon_empty_frame_is_empty", std::wstring{});
        Check(ShellIconFrameBytes(MakeFrame(2u, 255u)) == 16u, L"shellicon_frame_bytes_are_pixels",
            std::wstring{});
        Check(!ShellIconFrameHasAlpha(MakeFrame(4u, 0u)), L"shellicon_colour_key_frame_has_no_alpha",
            std::wstring{});
        Check(ShellIconFrameHasAlpha(MakeFrame(4u, 255u)), L"shellicon_opaque_frame_has_alpha",
            std::wstring{});
        ShellIconFrame lastPixel = MakeFrame(3u, 0u);
        lastPixel.pixels.back() = 0x80u;
        Check(ShellIconFrameHasAlpha(lastPixel), L"shellicon_single_alpha_byte_is_enough",
            std::wstring{});
        Check(MaxShellIconFrameBytes == std::size_t{ MaxShellIconEdgePx } * MaxShellIconEdgePx * 4u,
            L"shellicon_frame_cap_matches_edge_cap", std::to_wstring(MaxShellIconFrameBytes));

        // -- the row surface is premultiplied BGRA, so the conversion is platform contract and not
        // something the window can be trusted to have got right.  A refusal must not write at all.
        {
            ShellIconFrame opaque = MakeFrame(2u, 255u);
            std::vector<std::uint8_t> surface(opaque.pixels.size(), 0u);
            Check(CopyShellIconFramePremultiplied(opaque, surface.data(), surface.size())
                && surface == opaque.pixels,
                L"shellicon_opaque_frame_copies_unchanged", std::to_wstring(surface[0]));

            ShellIconFrame half = MakeFrame(1u, 128u);
            std::vector<std::uint8_t> blended(4u, 0u);
            Check(CopyShellIconFramePremultiplied(half, blended.data(), blended.size())
                && blended[0] == static_cast<std::uint8_t>(0x40u * 128u / 255u)
                && blended[1] == blended[0] && blended[2] == blended[0] && blended[3] == 128u,
                L"shellicon_alpha_is_premultiplied", std::to_wstring(blended[0]));

            ShellIconFrame clear = MakeFrame(1u, 0u);
            std::vector<std::uint8_t> voided(4u, 0xFFu);
            Check(CopyShellIconFramePremultiplied(clear, voided.data(), voided.size())
                && voided[0] == 0u && voided[1] == 0u && voided[2] == 0u && voided[3] == 0u,
                L"shellicon_zero_alpha_blanks_colour", std::to_wstring(voided[0]));

            ShellIconFrame frame = MakeFrame(2u, 255u);
            std::vector<std::uint8_t> guard(16u, 0xA5u);
            Check(!CopyShellIconFramePremultiplied(frame, nullptr, guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_null_surface", std::wstring{});
            Check(!CopyShellIconFramePremultiplied(frame, guard.data(), guard.size() - 1u)
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_short_surface", std::to_wstring(guard[0]));
            guard.assign(20u, 0xA5u);
            Check(!CopyShellIconFramePremultiplied(frame, guard.data(), guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_long_surface", std::to_wstring(guard[0]));

            ShellIconFrame padded = MakeFrame(2u, 255u);
            padded.stride = 2u * 4u + 4u;
            guard.assign(std::size_t{ padded.height } * padded.stride, 0xA5u);
            Check(!CopyShellIconFramePremultiplied(padded, guard.data(), guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_padded_pitch", std::to_wstring(guard[0]));

            ShellIconFrame truncated = MakeFrame(2u, 255u);
            truncated.pixels.resize(12u);
            guard.assign(16u, 0xA5u);
            Check(!CopyShellIconFramePremultiplied(truncated, guard.data(), guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_truncated_pixels", std::to_wstring(guard[0]));

            ShellIconFrame huge = MakeFrame(2u, 255u);
            huge.width = MaxShellIconEdgePx + 1u;
            huge.stride = huge.width * 4u;
            huge.pixels.assign(std::size_t{ huge.width } * huge.height * 4u, 0x40u);
            guard.assign(huge.pixels.size(), 0xA5u);
            Check(!CopyShellIconFramePremultiplied(huge, guard.data(), guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_over_edge", std::to_wstring(huge.width));
            guard.assign(16u, 0xA5u);
            Check(!CopyShellIconFramePremultiplied(ShellIconFrame{}, guard.data(), guard.size())
                && guard[0] == 0xA5u,
                L"shellicon_premultiply_refuses_empty_frame", std::wstring{});
        }

        // -- the real shell, on the extensions the launcher actually renders.
        for (wchar_t const* family : { L".txt", L".pdf", L".docx", L".xlsx", L".png", L".mp4",
            L".mp3", L".zip" }) {
            ShellIconFrame frame;
            const bool loaded = TryLoadShellIcon(family, frame);
            Check(loaded && FrameIsSane(frame), L"shellicon.family_frame_is_sane",
                std::wstring{ family } + L" loaded=" + (loaded ? L"1" : L"0") + L" px="
                + std::to_wstring(frame.width) + L"x" + std::to_wstring(frame.height)
                + L" bytes=" + std::to_wstring(ShellIconFrameBytes(frame)));
        }
        ShellIconFrame folder;
        Check(TryLoadShellIcon(ShellIconDirectoryKey, folder) && FrameIsSane(folder),
            L"shellicon_folder_frame_is_sane", std::to_wstring(folder.width));
        ShellIconFrame generic;
        Check(TryLoadShellIcon(L"", generic) && FrameIsSane(generic),
            L"shellicon_generic_frame_is_sane", std::to_wstring(generic.width));

        // Two lookups for one family must agree: the UI compares sizes when it decides whether a
        // cached bitmap still fits, and a frame that changed shape per call would thrash it.
        ShellIconFrame first;
        ShellIconFrame second;
        Check(TryLoadShellIcon(L".txt", first) && TryLoadShellIcon(L".txt", second)
            && first.width == second.width && first.height == second.height,
            L"shellicon_lookup_is_deterministic", std::to_wstring(first.width));
        // 32 px is the floor: below the large system icon the row would upscale a 16 px glyph.
        Check(first.width >= 32u && first.height >= 32u, L"shellicon_frame_is_at_least_large_icon",
            std::to_wstring(first.width) + L"x" + std::to_wstring(first.height));

        // An unknown extension is the shell's own decision, not a failure the launcher argues with:
        // either nothing comes back, or a sane generic frame does.
        ShellIconFrame unknown;
        const bool unknownLoaded = TryLoadShellIcon(L".zzqqw", unknown);
        Check(!unknownLoaded || FrameIsSane(unknown), L"shellicon_unknown_family_never_yields_a_broken_frame",
            unknownLoaded ? std::to_wstring(unknown.width) : std::wstring{ L"refused" });

        // A refused key must leave no trace: the frame the caller passed in is cleared, so a stale
        // icon can never be drawn behind a row the shell declined.
        ShellIconFrame dirty = MakeFrame(8u, 255u);
        Check(!TryLoadShellIcon(L"not-an-extension", dirty) && dirty.IsEmpty(),
            L"shellicon_refused_key_clears_the_frame", std::wstring{});
        ShellIconFrame wild = MakeFrame(8u, 255u);
        Check(!TryLoadShellIcon(L".a*b", wild) && wild.IsEmpty(),
            L"shellicon_glob_key_never_reaches_the_shell", std::wstring{});

        // The reporter has to be able to reach its own file.  A line written into a path whose
        // parent does not exist is no line at all, and the default per-user target is a
        // two-level path that a clean machine has never seen -- the one shape that let a
        // text-input crash leave nothing behind.  Create the chain, then the line lands.
        {
            constexpr wchar_t const* CrashDirectoryVariable = L"OMNIREPERE_CRASH_DIR";
            wchar_t modulePath[MAX_PATH]{};
            const DWORD moduleLength = GetModuleFileNameW(nullptr, modulePath, MAX_PATH);
            std::wstring root(modulePath, moduleLength);
            const std::size_t lastSeparator = root.find_last_of(L"\\/");
            std::wstring const leaf = lastSeparator == std::wstring::npos
                ? std::wstring{}
                : root.substr(0, lastSeparator) + L"\\_probe\\crash-reporter\\deep\\nest";
            wchar_t previous[MAX_PATH]{};
            const DWORD previousLength = GetEnvironmentVariableW(CrashDirectoryVariable,
                previous, MAX_PATH);
            const bool redirected = !leaf.empty()
                && SetEnvironmentVariableW(CrashDirectoryVariable, leaf.c_str()) != 0;
            Check(redirected, L"reporter_probe_can_point_at_a_directory", leaf);
            if (redirected) {
                omni::diag::RecordBoundaryFailure("probe.reporter", 0x2E75u, L"nested-create");
                std::error_code error;
                std::filesystem::path const log = std::filesystem::path{ leaf } / L"crash.log";
                // AppendLine converts the wide line to UTF-8 before the write, so the report is a
                // narrow file: reading it as wchar_t would only ever see interleaved NULs.
                std::string content;
                if (std::filesystem::exists(log, error)) {
                    std::ifstream reader{ log, std::ios::binary };
                    content.assign(std::istreambuf_iterator<char>{ reader },
                        std::istreambuf_iterator<char>{});
                }
                Check(!content.empty(), L"reporter_creates_a_missing_parent_chain", leaf);
                Check(content.find("boundary site=probe.reporter") != std::wstring::npos
                    && content.find("code=0x00002E75") != std::wstring::npos,
                    L"reporter_line_names_site_and_code", std::to_wstring(content.size()));
                std::filesystem::remove(log, error);
                std::filesystem::path walker{ leaf };
                for (int depth = 0; depth < 4 && !walker.empty(); ++depth) {
                    std::filesystem::remove(walker, error);
                    walker = walker.parent_path();
                }
            }
            if (previousLength > 0 && previousLength < MAX_PATH) {
                SetEnvironmentVariableW(CrashDirectoryVariable, previous);
            }
            else {
                SetEnvironmentVariableW(CrashDirectoryVariable, nullptr);
            }
            wchar_t checkBack[MAX_PATH]{};
            const DWORD checkLength = GetEnvironmentVariableW(CrashDirectoryVariable,
                checkBack, MAX_PATH);
            const bool hadPrevious = previousLength > 0 && previousLength < MAX_PATH;
            Check(hadPrevious == (checkLength > 0 && checkLength < MAX_PATH),
                L"reporter_probe_restores_the_environment", std::to_wstring(checkLength));
        }
    }
    std::wstring MenuItemText(HMENU menu, int position)
    {
        wchar_t buffer[128]{};
        const int length = GetMenuStringW(menu, static_cast<UINT>(position), buffer, 128,
            MF_BYPOSITION);
        return length > 0 ? std::wstring(buffer, static_cast<size_t>(length)) : std::wstring{};
    }

    UINT MenuItemCommand(HMENU menu, int position)
    {
        return GetMenuItemID(menu, position);
    }

    bool MenuItemIsSeparator(HMENU menu, int position)
    {
        MENUITEMINFOW info{};
        info.cbSize = sizeof(info);
        info.fMask = MIIM_FTYPE;
        return GetMenuItemInfoW(menu, static_cast<UINT>(position), TRUE, &info) != FALSE
            && (info.fType & MFT_SEPARATOR) != 0;
    }

    // Real Win32 menus: the plan is pure, but the popup the user clicks is built from it, so the
    // probe reads back counts, ids, labels and the nested popup instead of trusting the plan.
    void RunResultMenuNativeCase(ProbeArguments const&)
    {
        namespace resultmenu = omni::insights::resultmenu;
        using resultmenu::EntryKind;

        resultmenu::Input parent;
        parent.openPath = true;
        parent.revealAndSelect = true;
        parent.hasDuplicateGroup = true;
        parent.systemContextMenu = true;
        parent.openTerminalHere = true;
        HMENU menu = omni::platform::BuildNativeResultMenu(
            resultmenu::BuildResultContextMenu(parent));
        Check(menu != nullptr, L"resultmenu_native.parent_builds", std::wstring{});
        if (menu != nullptr) {
            Check(GetMenuItemCount(menu) == 7, L"resultmenu_native.parent_count",
                std::to_wstring(GetMenuItemCount(menu)));
            Check(MenuItemCommand(menu, 0) == 1001, L"resultmenu_native.parent_open_id",
                std::to_wstring(MenuItemCommand(menu, 0)));
            Check(MenuItemCommand(menu, 1) == 1002, L"resultmenu_native.parent_reveal_id",
                std::to_wstring(MenuItemCommand(menu, 1)));
            Check(MenuItemIsSeparator(menu, 2), L"resultmenu_native.parent_divider_after_reveal",
                std::wstring{});
            Check(MenuItemText(menu, 3) == L"多文件操作",
                L"resultmenu_native.parent_group_label", MenuItemText(menu, 3));
            Check(MenuItemIsSeparator(menu, 4), L"resultmenu_native.parent_divider_before_shell",
                std::wstring{});
            Check(MenuItemCommand(menu, 5) == 1004, L"resultmenu_native.parent_system_id",
                std::to_wstring(MenuItemCommand(menu, 5)));
            Check(MenuItemCommand(menu, 6) == 1003, L"resultmenu_native.parent_terminal_id",
                std::to_wstring(MenuItemCommand(menu, 6)));
            HMENU submenu = GetSubMenu(menu, 3);
            Check(submenu != nullptr && GetMenuItemCount(submenu) == 2,
                L"resultmenu_native.group_has_two_verbs",
                std::to_wstring(submenu == nullptr ? -1 : GetMenuItemCount(submenu)));
            if (submenu != nullptr) {
                Check(MenuItemCommand(submenu, 0) == 1005,
                    L"resultmenu_native.group_delete_other_id",
                    std::to_wstring(MenuItemCommand(submenu, 0)));
                Check(MenuItemCommand(submenu, 1) == 1006,
                    L"resultmenu_native.group_delete_all_id",
                    std::to_wstring(MenuItemCommand(submenu, 1)));
                Check(MenuItemText(submenu, 0) == L"删除其他重复",
                    L"resultmenu_native.group_delete_other_label", MenuItemText(submenu, 0));
            }
            Check(DestroyMenu(menu) != FALSE, L"resultmenu_native.parent_destroys",
                std::wstring{});
        }

        resultmenu::Input copy = parent;
        copy.copyRow = true;
        menu = omni::platform::BuildNativeResultMenu(
            resultmenu::BuildResultContextMenu(copy));
        Check(menu != nullptr && GetMenuItemCount(menu) == 7,
            L"resultmenu_native.copy_count", std::to_wstring(menu == nullptr ? -1
                : GetMenuItemCount(menu)));
        if (menu != nullptr) {
            Check(MenuItemCommand(menu, 3) == 1007,
                L"resultmenu_native.copy_delete_current_id",
                std::to_wstring(MenuItemCommand(menu, 3)));
            Check(MenuItemText(menu, 3) == L"删除当前文件",
                L"resultmenu_native.copy_delete_current_label", MenuItemText(menu, 3));
            Check(MenuItemIsSeparator(menu, 2) && MenuItemIsSeparator(menu, 4),
                L"resultmenu_native.copy_has_both_dividers", std::wstring{});
            Check(DestroyMenu(menu) != FALSE, L"resultmenu_native.copy_destroys",
                std::wstring{});
        }

        resultmenu::Input similar = parent;
        similar.kind = omni::insights::duplicates::DuplicateGroupKind::Similar;
        menu = omni::platform::BuildNativeResultMenu(
            resultmenu::BuildResultContextMenu(similar));
        Check(menu != nullptr && GetMenuItemCount(menu) == 7,
            L"resultmenu_native.similar_parent_count", std::to_wstring(menu == nullptr
                ? -1 : GetMenuItemCount(menu)));
        if (menu != nullptr) {
            Check(MenuItemText(menu, 3) == L"多文件操作",
                L"resultmenu_native.similar_parent_group_label", MenuItemText(menu, 3));
            HMENU submenu = GetSubMenu(menu, 3);
            Check(submenu != nullptr && MenuItemText(submenu, 0) == L"删除其他重复",
                L"resultmenu_native.similar_parent_delete_other_label",
                submenu == nullptr ? std::wstring{} : MenuItemText(submenu, 0));
            Check(DestroyMenu(menu) != FALSE, L"resultmenu_native.similar_parent_destroys",
                std::wstring{});
        }

        resultmenu::Input groupOnly;
        groupOnly.hasDuplicateGroup = true;
        menu = omni::platform::BuildNativeResultMenu(
            resultmenu::BuildResultContextMenu(groupOnly));
        Check(menu != nullptr && GetMenuItemCount(menu) == 1,
            L"resultmenu_native.group_only_has_no_leading_divider",
            std::to_wstring(menu == nullptr ? -1 : GetMenuItemCount(menu)));
        if (menu != nullptr) {
            HMENU submenu = GetSubMenu(menu, 0);
            Check(submenu != nullptr && GetMenuItemCount(submenu) == 2,
                L"resultmenu_native.group_only_submenu_count",
                std::to_wstring(submenu == nullptr ? -1 : GetMenuItemCount(submenu)));
            Check(DestroyMenu(menu) != FALSE, L"resultmenu_native.group_only_destroys",
                std::wstring{});
        }

        resultmenu::Input terminalOnly;
        terminalOnly.openTerminalHere = true;
        menu = omni::platform::BuildNativeResultMenu(
            resultmenu::BuildResultContextMenu(terminalOnly));
        Check(menu != nullptr && GetMenuItemCount(menu) == 1
            && MenuItemCommand(menu, 0) == 1003,
            L"resultmenu_native.terminal_only_has_no_leading_divider", std::wstring{});
        if (menu != nullptr) {
            DestroyMenu(menu);
        }

        menu = omni::platform::BuildNativeResultMenu({});
        Check(menu != nullptr && GetMenuItemCount(menu) == 0,
            L"resultmenu_native.empty_plan_is_empty", std::wstring{});
        if (menu != nullptr) {
            DestroyMenu(menu);
        }

        // A malformed plan must not promote a nested verb: an unmatched close is ignored, a
        // depth-mismatched item is dropped, and only the legal top-level terminal survives.
        std::vector<resultmenu::Entry> malformed = {
            { EntryKind::SubmenuClose, resultmenu::Command::None, nullptr, 1 },
            { EntryKind::Item, resultmenu::Command::Open, L"打开文件", 1 },
            { EntryKind::Separator, resultmenu::Command::None, nullptr, 1 },
            { EntryKind::Item, resultmenu::Command::Terminal, L"在此处打开终端", 0 },
        };
        menu = omni::platform::BuildNativeResultMenu(malformed);
        Check(menu != nullptr && GetMenuItemCount(menu) == 1
            && MenuItemCommand(menu, 0) == 1003,
            L"resultmenu_native.malformed_plan_keeps_only_the_legal_item", std::wstring{});
        if (menu != nullptr) {
            DestroyMenu(menu);
        }

        // Repeated build/destroy must not accumulate USER objects: the menu is created per click.
        const DWORD baseline = GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS);
        unsigned int buildFailures = 0;
        for (int iteration = 0; iteration < 256; ++iteration) {
            HMENU repeated = omni::platform::BuildNativeResultMenu(
                resultmenu::BuildResultContextMenu(parent));
            if (repeated == nullptr) {
                ++buildFailures;
                continue;
            }
            DestroyMenu(repeated);
        }
        const DWORD after = GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS);
        Check(buildFailures == 0, L"resultmenu_native.repeated_builds_succeed",
            std::to_wstring(buildFailures));
        Check(baseline == 0 || after <= baseline + 32,
            L"resultmenu_native.repeated_builds_do_not_leak_user_objects",
            L"before=" + std::to_wstring(baseline) + L" after=" + std::to_wstring(after));
    }
}

namespace omni::diagnostics
{
    bool ShellProbeRequested()
    {
        int count = 0;
        LPWSTR* raw = CommandLineToArgvW(GetCommandLineW(), &count);
        if (raw == nullptr) {
            return false;
        }
        bool requested = false;
        for (int index = 1; index < count; ++index) {
            if (std::wstring{ raw[index] } == L"--shell-probe") {
                requested = true;
                break;
            }
        }
        LocalFree(raw);
        return requested;
    }

    int RunShellProbe()
    {
        const ProbeArguments arguments = ParseArguments();
        if (arguments.outPath.empty()) {
            return 2;
        }
        g_out = arguments.outPath;
        // The single-threaded apartment matches the launcher UI thread, so the shell objects that
        // the capability layer binds are exercised under the production threading model.
        const HRESULT initialized = CoInitializeEx(nullptr,
            COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        Line(std::wstring{ L"SHELLPROBE case=" } + arguments.caseName
            + L" com=" + std::to_wstring(static_cast<long>(initialized)));
        if (arguments.caseName == L"pure") {
            RunPureCase(arguments);
        }
        else if (arguments.caseName == L"terminal") {
            RunTerminalCase(arguments);
        }
        else if (arguments.caseName == L"open") {
            RunOpenCase(arguments);
        }
        else if (arguments.caseName == L"reveal") {
            RunRevealCase(arguments);
        }
        else if (arguments.caseName == L"menu") {
            RunMenuCase(arguments);
        }
        else if (arguments.caseName == L"menu-track") {
            RunMenuTrackCase(arguments);
        }
        else if (arguments.caseName == L"fileops") {
            RunFileOperationsCase(arguments);
        }
        else if (arguments.caseName == L"shellicon") {
            RunShellIconCase();
        }
        else if (arguments.caseName == L"resultmenu-native") {
            RunResultMenuNativeCase(arguments);
        }
        else {
            Check(false, L"case.unknown", L"case=" + arguments.caseName);
        }
        Line(L"SHELLPROBE_RESULT case=" + arguments.caseName + L" passed="
            + std::to_wstring(g_passed) + L" failed=" + std::to_wstring(g_failed));
        if (SUCCEEDED(initialized)) {
            CoUninitialize();
        }
        return g_failed == 0u ? 0 : 1;
    }
}
