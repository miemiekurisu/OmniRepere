#include "pch.h"
#include "ShellCapabilities.h"
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <objidl.h>
#include <array>
#include <filesystem>
#include <limits>
#include <vector>

namespace omni::platform
{
    namespace
    {
        constexpr wchar_t const* PowerShellExecutable = L"powershell.exe";
        constexpr wchar_t const* CommandPromptExecutable = L"cmd.exe";
        constexpr wchar_t const* WindowsTerminalExecutable = L"wt.exe";
        constexpr wchar_t const* PowerShellArguments = L"-NoProfile -NoExit";
        constexpr std::size_t MaxEnvironmentValue = 320;
        // Reserved verb id window for the system menu, matching the Shell convention that a
        // caller-owned range starts after the ids the host already uses.
        constexpr unsigned int SystemMenuCommandBase = 100;

        // 83: a directory is its own terminal target; a file uses its parent directory.
        bool IsDirectoryPath(std::wstring const& path)
        {
            std::error_code error;
            return std::filesystem::is_directory(std::filesystem::path{ path }, error);
        }

        // A value that reaches a command line may not carry a quote or a control character.
        // The working directory itself never enters a command line: it is a structured field.
        bool ContainsUnsafeCharacter(std::wstring const& value)
        {
            for (wchar_t const character : value) {
                if (character < 0x20 || character == 0x22) {
                    return true;
                }
            }
            return false;
        }

        // Every structured failure is built here so a kind and a native code never drift.
        ShellOutcome Failure(ShellErrorKind kind, long nativeCode)
        {
            ShellOutcome outcome;
            outcome.kind = kind;
            outcome.nativeCode = nativeCode;
            return outcome;
        }

        // Doc 66: Explorer names a link after the whole file name plus the localized suffix, so
        // "report.md" becomes "report.md - 快捷方式.lnk".  A link created here is therefore
        // indistinguishable from one created in a folder window.
        wchar_t const* const ShortcutSuffix = L" - 快捷方式.lnk";
        constexpr std::size_t ShortcutSuffixChars = 11;
        // One name component on NTFS, APFS and ext4; the suffix has to fit inside it.
        constexpr std::size_t MaxShortcutBaseChars = 255 - ShortcutSuffixChars;
        constexpr std::size_t MaxShellNameChars = 255;
        // Bounded bumping instead of an unbounded hunt for a free name: past the cap the request is
        // refused with a reason, which is honest, rather than guessed at, which is not.
        constexpr std::size_t MaxShortcutAttempts = 64;
        // The listing a name is checked against is bounded too, so a folder with a million entries
        // cannot turn one click into a million comparisons (repo rule 1).
        constexpr std::size_t MaxShortcutTakenNames = 512;

        wchar_t FoldAscii(wchar_t value)
        {
            return value >= L'A' && value <= L'Z' ? static_cast<wchar_t>(value + 32) : value;
        }

        // ASCII-only folding: on Windows a link called "Report.md - 快捷方式.lnk" occupies the name
        // "report.md - 快捷方式.lnk", and a locale-dependent comparison would make the answer
        // machine-specific.  Non-ASCII code points are compared exactly.
        bool SameLinkName(std::wstring const& left, std::wstring const& right)
        {
            if (left.size() != right.size()) {
                return false;
            }
            for (std::size_t index = 0; index < left.size(); ++index) {
                if (FoldAscii(left[index]) != FoldAscii(right[index])) {
                    return false;
                }
            }
            return true;
        }

        // Attempt 0 is the plain name; each later attempt carries an ordinal, which is how a second
        // link in the same folder is named by hand.
        std::wstring LinkNameForAttempt(std::wstring const& base, std::size_t attempt)
        {
            std::wstring name{ base.size() > MaxShortcutBaseChars ? base.substr(0, MaxShortcutBaseChars)
                : base };
            if (attempt > 0u) {
                name += L" (";
                name += std::to_wstring(static_cast<unsigned long long>(attempt));
                name += L")";
            }
            name += ShortcutSuffix;
            return name;
        }

        // The last component of a path, under either separator.  It reads the string only; the caller
        // has already bound the object, so there is nothing to stat here.
        std::wstring PathLeaf(std::wstring const& path)
        {
            std::size_t end = path.size();
            while (end > 0u && (path[end - 1] == L'\\' || path[end - 1] == L'/')) {
                --end;
            }
            std::size_t start = end;
            while (start > 0u && path[start - 1] != L'\\' && path[start - 1] != L'/') {
                --start;
            }
            return path.substr(start, end - start);
        }

        std::wstring PathParent(std::wstring const& path)
        {
            std::size_t const cut = path.find_last_of(L"\\/");
            if (cut == std::wstring::npos || cut == 0u) {
                return std::wstring{};
            }
            return path.substr(0, cut);
        }

        // Joining by hand keeps a path library out of the write path: the caller has refused the
        // empty and the over-long, and the separator is not doubled.
        std::wstring JoinFolderAndName(std::wstring const& folder, std::wstring const& name)
        {
            if (!folder.empty() && (folder.back() == L'\\' || folder.back() == L'/')) {
                return folder + name;
            }
            return folder + L'\\' + name;
        }

        bool CarriesSeparator(std::wstring const& value)
        {
            return value.find(L'\\') != std::wstring::npos || value.find(L'/') != std::wstring::npos;
        }
#if defined(_WIN32)
        // Doc 66: IFileOperation, the folder picker and the link writer are all in-process shell COM
        // objects, so the calling thread needs an apartment.  CoInitializeEx is reference counted:
        // S_OK created the apartment and S_FALSE took a further reference on one that already
        // existed, and both have to be handed back.  RPC_E_CHANGED_MODE takes no reference at all --
        // uninitializing on that answer would pull the apartment out from under the XAML dispatcher.
        struct ComApartment
        {
            ComApartment()
            {
                HRESULT const result = ::CoInitializeEx(nullptr,
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                owned = result == S_OK || result == S_FALSE;
            }

            ~ComApartment()
            {
                if (owned)
                {
                    ::CoUninitialize();
                }
            }

            ComApartment(ComApartment const&) = delete;
            ComApartment& operator=(ComApartment const&) = delete;

            bool owned = false;
        };

        // 31: one HRESULT becomes one structured kind.  Cancelled is kept apart from the faults on
        // purpose -- the user pressing cancel in the shell's own dialog is an ordinary outcome, and
        // the window must not turn it into a fault on the status line.
        ShellOutcome MapOperationFailure(HRESULT result)
        {
            if (result == E_ABORT || result == HRESULT_FROM_WIN32(ERROR_CANCELLED)) {
                return Failure(ShellErrorKind::Cancelled, static_cast<long>(result));
            }
            if (result == HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
                || result == HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND)
                || result == HRESULT_FROM_WIN32(ERROR_BAD_PATHNAME)) {
                return Failure(ShellErrorKind::NotFound, static_cast<long>(result));
            }
            if (result == HRESULT_FROM_WIN32(ERROR_ACCESS_DENIED)
                || result == HRESULT_FROM_WIN32(ERROR_ELEVATION_REQUIRED)
                || result == HRESULT_FROM_WIN32(ERROR_PRIVILEGE_NOT_HELD)) {
                return Failure(ShellErrorKind::PermissionDenied, static_cast<long>(result));
            }
            if (result == E_INVALIDARG
                || result == HRESULT_FROM_WIN32(ERROR_INVALID_PARAMETER)
                || result == HRESULT_FROM_WIN32(ERROR_DIRECTORY)) {
                return Failure(ShellErrorKind::InvalidInput, static_cast<long>(result));
            }
            if (result == E_OUTOFMEMORY
                || result == HRESULT_FROM_WIN32(ERROR_NOT_ENOUGH_MEMORY)
                || result == HRESULT_FROM_WIN32(ERROR_OUTOFMEMORY)
                || result == HRESULT_FROM_WIN32(ERROR_DISK_FULL)
                || result == HRESULT_FROM_WIN32(ERROR_HANDLE_DISK_FULL)) {
                return Failure(ShellErrorKind::ResourceLimit, static_cast<long>(result));
            }
            return Failure(ShellErrorKind::PermanentIo, static_cast<long>(result));
        }

        // One parsing name to one bound item.  A path that no longer resolves is NotFound, which is
        // the window's cue to reconcile the index: the object may have moved while the panel was
        // open, and that is a changed world rather than a user mistake (doc 66).
        ShellOutcome BindShellItem(std::wstring const& path, winrt::com_ptr<IShellItem>& item)
        {
            if (path.empty() || path.size() > MaxShellOperationPathChars) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            HRESULT const result = SHCreateItemFromParsingName(path.c_str(), nullptr,
                IID_PPV_ARGS(item.put()));
            if (FAILED(result) || item == nullptr) {
                return Failure(ShellErrorKind::NotFound, static_cast<long>(result));
            }
            return ShellOutcome{};
        }

        // The batch as one IShellItemArray.  CopyItems / MoveItems / DeleteItems are transactional
        // over the whole array, which is what lets one confirmation stand for up to 64 objects.
        ShellOutcome BindShellItems(std::vector<std::wstring> const& paths,
            winrt::com_ptr<IShellItemArray>& array)
        {
            array = nullptr;
            if (paths.empty() || paths.size() > MaxShellOperationSources) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            std::vector<PIDLIST_ABSOLUTE> identifiers;
            identifiers.reserve(paths.size());
            for (std::wstring const& path : paths) {
                // ILCreateFromPathW is the parsing-name to pidl conversion the shell itself uses, so
                // long paths, UNC shares and the device namespace resolve the way Explorer resolves
                // them.  Every pidl handed out here is freed before this function returns.
                PIDLIST_ABSOLUTE const identifier = (path.empty() || path.size() > MaxShellOperationPathChars)
                    ? nullptr
                    : ILCreateFromPathW(path.c_str());
                if (identifier == nullptr) {
                    for (PIDLIST_ABSOLUTE const other : identifiers) {
                        ILFree(other);
                    }
                    return Failure(path.empty() || path.size() > MaxShellOperationPathChars
                        ? ShellErrorKind::InvalidInput
                        : ShellErrorKind::NotFound, static_cast<long>(GetLastError()));
                }
                identifiers.push_back(identifier);
            }
            // The SDK declaration wants IShellItemArray** out, and com_ptr::put() yields void**,
            // so the raw pointer is taken here and handed to the smart pointer by attach() once
            // the call is known to have succeeded.  A success without an object is treated as a
            // failure rather than trusted.
            std::vector<LPCITEMIDLIST> view;
            view.reserve(identifiers.size());
            for (PIDLIST_ABSOLUTE const identifier : identifiers) {
                view.push_back(identifier);
            }
            IShellItemArray* created = nullptr;
            HRESULT const result = SHCreateShellItemArrayFromIDLists(
                static_cast<UINT>(view.size()), view.data(), &created);
            for (PIDLIST_ABSOLUTE const identifier : identifiers) {
                ILFree(identifier);
            }
            if (FAILED(result) || created == nullptr) {
                if (created != nullptr) {
                    created->Release();
                }
                return MapOperationFailure(result);
            }
            array.attach(created);
            return ShellOutcome{};
        }

        // The flags live here rather than arriving from the window, because the confirmation the user
        // answered is insights::PlanFileOperation's own text: the shell must not ask a second time
        // (FOF_NOCONFIRMATION), must not raise its own dialog over the launcher (FOF_NOERRORUI, the
        // same reason SEE_MASK_FLAG_NO_UI is used above), and must not show a progress box for a job
        // the launcher reports itself (FOF_SILENT).  FOF_RENAMEONCOLLISION is a safety rule rather
        // than a convenience -- nothing this product does overwrites an existing object, it renames
        // instead.  The batch stays in Explorer's Undo list, and an elevation the volume demands is
        // shown rather than swallowed.
        DWORD OperationFlags(ShellFileOperationJob const& job)
        {
            DWORD flags = FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_NOCONFIRMMKDIR
                | FOF_RENAMEONCOLLISION | FOF_ALLOWUNDO | FOFX_ADDUNDORECORD
                | FOFX_SHOWELEVATIONPROMPT;
            // Doc 66: the Recycle Bin is the only delete this product offers by default, and a
            // permanent delete reaches here only behind the phrase the user typed.  Dropping
            // FOFX_RECYCLEONDELETE is the whole difference between the two.
            if (job.permanentDelete) {
                flags &= ~(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO);
            }
            else {
                flags |= FOFX_RECYCLEONDELETE;
            }
            return flags;
        }

        // Doc 66 "create shortcut": a link is a file written into the chosen folder, so this is
        // IShellLink plus IPersistFile rather than a shell verb.  A taken name is bumped up to a
        // bounded number of attempts -- silently replacing somebody else's .lnk would make this the
        // worse of the two file managers on the machine.
        ShellOutcome WriteShortcut(ShellFileOperationJob const& job)
        {
            if (!IsDirectoryPath(job.destination)) {
                return Failure(ShellErrorKind::NotFound, 0);
            }
            std::wstring const leaf = PathLeaf(job.sources[0]);
            if (leaf.empty()) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            std::wstring chosen;
            for (std::size_t attempt = 0u; attempt < MaxShortcutAttempts; ++attempt) {
                std::wstring const candidate = JoinFolderAndName(job.destination,
                    LinkNameForAttempt(leaf, attempt));
                // GetFileAttributesW rather than a path library: no allocation, no exception, and a
                // "does this name exist" question does not need the filesystem to be interpretable.
                if (GetFileAttributesW(candidate.c_str()) == INVALID_FILE_ATTRIBUTES) {
                    chosen = candidate;
                    break;
                }
            }
            if (chosen.empty()) {
                return Failure(ShellErrorKind::ResourceLimit, 0);
            }
            winrt::com_ptr<IShellLinkW> link;
            // The coclass identity rather than CLSID_ShellLink: the same reason the folder picker
            // uses __uuidof(FileOpenDialog), and it keeps an optional import library out of the link.
            HRESULT result = ::CoCreateInstance(__uuidof(ShellLink), nullptr, CLSCTX_INPROC_SERVER,
                IID_PPV_ARGS(link.put()));
            if (FAILED(result) || link == nullptr) {
                return Failure(ShellErrorKind::Unsupported, static_cast<long>(result));
            }
            result = link->SetPath(job.sources[0].c_str());
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
            std::wstring const working = PathParent(job.sources[0]);
            if (!working.empty() && working.size() < MAX_PATH) {
                // The working directory is a property of the link, not of the link's correctness, and
                // the SDK caps it at MAX_PATH -- a longer parent is left off rather than failed on.
                (void)link->SetWorkingDirectory(working.c_str());
            }
            (void)link->SetShowCmd(SW_SHOWNORMAL);
            winrt::com_ptr<IPersistFile> persist;
            result = link->QueryInterface(IID_PPV_ARGS(persist.put()));
            if (FAILED(result) || persist == nullptr) {
                return MapOperationFailure(result);
            }
            result = persist->Save(chosen.c_str(), TRUE);
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
            return ShellOutcome{};
        }

        struct TrackedMenu
        {
            // 82: single-flight and owner-thread only, exactly like the window procedure that
            // forwards WM_INITMENUPOPUP, WM_DRAWITEM and friends into the IContextMenu.
            winrt::com_ptr<IContextMenu> contextMenu;
            bool tracking{};
            // Diagnostics seam: how many menu messages the owner window handed back into
            // the tracked IContextMenu during the most recent tracking session.
            unsigned long forwarded{};
        };

        TrackedMenu& TrackedMenuState()
        {
            static TrackedMenu state;
            return state;
        }

        std::wstring EnvironmentValue(wchar_t const* name)
        {
            wchar_t buffer[MaxEnvironmentValue]{};
            const DWORD length = GetEnvironmentVariableW(name, buffer, static_cast<DWORD>(MaxEnvironmentValue));
            if (length == 0 || length >= MaxEnvironmentValue) {
                return std::wstring{};
            }
            return std::wstring{ buffer, length };
        }

        // 83 System Default: %COMSPEC%, hosted by the default terminal application.
        std::wstring SystemShellExecutable()
        {
            std::wstring value = EnvironmentValue(L"ComSpec");
            return value.empty() ? std::wstring{ CommandPromptExecutable } : value;
        }

        // 31: a launch fault keeps its platform meaning instead of collapsing into one error.
        ShellErrorKind MapProcessFailure(long code)
        {
            switch (code) {
            case ERROR_FILE_NOT_FOUND:
            case ERROR_PATH_NOT_FOUND:
                return ShellErrorKind::NotFound;
            case ERROR_ACCESS_DENIED:
            case ERROR_ELEVATION_REQUIRED:
                return ShellErrorKind::PermissionDenied;
            case ERROR_BAD_FORMAT:
            case ERROR_BAD_EXE_FORMAT:
                return ShellErrorKind::Unsupported;
            case ERROR_NOT_ENOUGH_MEMORY:
            case ERROR_OUTOFMEMORY:
                return ShellErrorKind::ResourceLimit;
            default:
                return ShellErrorKind::PermanentIo;
            }
        }

        // 65: Open, Open With and Properties are three verbs of one call, so they share one
        // failure table.  The mapping is explicit instead of a pass-through of GetLastError()
        // because the UI has to tell "the file vanished while the list was on screen" (a reconcile)
        // apart from "nothing is installed for this file type" (a capability gap) -- 31.
        ShellOutcome MapShellExecuteFailure(long code)
        {
            if (code == static_cast<long>(SE_ERR_FNF) || code == static_cast<long>(SE_ERR_PNF)
                || code == static_cast<long>(ERROR_FILE_NOT_FOUND)
                || code == static_cast<long>(ERROR_PATH_NOT_FOUND)) {
                return Failure(ShellErrorKind::NotFound, code);
            }
            if (code == static_cast<long>(SE_ERR_ACCESSDENIED)
                || code == static_cast<long>(ERROR_ACCESS_DENIED)
                || code == static_cast<long>(ERROR_ELEVATION_REQUIRED)) {
                return Failure(ShellErrorKind::PermissionDenied, code);
            }
            if (code == static_cast<long>(SE_ERR_NOASSOC)) {
                // No association is a capability gap for this file type, not a retryable fault.
                return Failure(ShellErrorKind::Unsupported, code);
            }
            if (code == static_cast<long>(SE_ERR_OOM) || code == static_cast<long>(ERROR_OUTOFMEMORY)) {
                return Failure(ShellErrorKind::ResourceLimit, code);
            }
            return Failure(ShellErrorKind::PermanentIo, code);
        }

        // One ShellExecuteEx verb, mapped through the shared failure table.  SEE_MASK_FLAG_NO_UI is
        // part of the contract rather than an optimisation: it suppresses the shell's own error
        // dialog, so a result whose file vanished between render and activation fails with a
        // structured kind instead of raising modal UI over the launcher and blocking a probe.  It
        // does not suppress the verb itself, which is why Open With still shows its picker.
        ShellOutcome InvokeShellVerb(std::wstring const& verb, std::wstring const& path,
            void* ownerWindow, unsigned long mask)
        {
            if (path.empty()) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            SHELLEXECUTEINFOW information{};
            information.cbSize = sizeof(information);
            information.fMask = mask;
            information.hwnd = static_cast<HWND>(ownerWindow);
            information.lpVerb = verb.c_str();
            information.lpFile = path.c_str();
            information.nShow = SW_SHOWNORMAL;
            if (ShellExecuteExW(&information)) {
                return ShellOutcome{};
            }
            return MapShellExecuteFailure(static_cast<long>(GetLastError()));
        }

        // 83: the target directory travels as a structured CreateProcessW working directory,
        // never as an interpolated shell string.
        ShellOutcome LaunchProcess(std::wstring const& executable, std::wstring const& arguments,
            std::wstring const& workingDirectory)
        {
            if (executable.empty() || executable.size() > 32767 || ContainsUnsafeCharacter(executable)
                || arguments.size() > 32767) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            for (wchar_t const character : arguments) {
                if (character < 0x20) {
                    return Failure(ShellErrorKind::InvalidInput, 0);
                }
            }
            std::wstring commandLine;
            if (executable.find(L' ') == std::wstring::npos) {
                commandLine = executable;
            }
            else {
                commandLine = L"\"" + executable + L"\"";
            }
            if (!arguments.empty()) {
                commandLine += L" ";
                commandLine += arguments;
            }
            std::vector<wchar_t> buffer{ commandLine.begin(), commandLine.end() };
            buffer.push_back(L'\0');
            STARTUPINFOW startup{};
            startup.cb = sizeof(startup);
            PROCESS_INFORMATION information{};
            const BOOL created = CreateProcessW(executable.c_str(), buffer.data(), nullptr, nullptr, FALSE,
                CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT, nullptr,
                workingDirectory.empty() ? nullptr : workingDirectory.c_str(), &startup, &information);
            if (created == FALSE) {
                const long code = static_cast<long>(GetLastError());
                return Failure(MapProcessFailure(code), code);
            }
            CloseHandle(information.hThread);
            CloseHandle(information.hProcess);
            return ShellOutcome{};
        }

        // 24: the tracked menu and the verification seam build the menu the same way, so a
        // probe result cannot drift away from what the launcher actually shows.
        ShellOutcome BuildShellMenu(std::wstring const& path, HMENU& menu,
            winrt::com_ptr<IContextMenu>& contextMenu)
        {
            menu = nullptr;
            contextMenu = nullptr;
            if (path.empty()) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            winrt::com_ptr<IShellItem> shellItem;
            HRESULT result = SHCreateItemFromParsingName(path.c_str(), nullptr, IID_PPV_ARGS(shellItem.put()));
            if (FAILED(result)) {
                return Failure(ShellErrorKind::NotFound, static_cast<long>(result));
            }
            winrt::com_ptr<IContextMenu> bound;
            result = shellItem->BindToHandler(nullptr, BHID_SFUIObject, IID_PPV_ARGS(bound.put()));
            if (FAILED(result)) {
                // 50 #13: the shell has no menu for this item, so the action reports honestly.
                return Failure(ShellErrorKind::Unsupported, static_cast<long>(result));
            }
            HMENU created = CreatePopupMenu();
            if (created == nullptr) {
                return Failure(ShellErrorKind::ResourceLimit, static_cast<long>(GetLastError()));
            }
            result = bound->QueryContextMenu(created, 0, SystemMenuCommandBase,
                SystemMenuCommandBase + 0x7fff, CMF_NORMAL | CMF_EXPLORE);
            if (FAILED(result)) {
                DestroyMenu(created);
                return Failure(ShellErrorKind::Unsupported, static_cast<long>(result));
            }
            menu = created;
            contextMenu = bound;
            return ShellOutcome{};
        }
#endif
    }

    ShellService& ShellService::Current()
    {
        static ShellService service;
        return service;
    }

    ShellCapabilitySet ShellService::Capabilities() const
    {
        ShellCapabilitySet capabilities;
#if defined(_WIN32)
        capabilities.openPath = true;
        capabilities.openWith = true;
        capabilities.properties = true;
        capabilities.revealAndSelect = true;
        capabilities.systemContextMenu = true;
        capabilities.openTerminalHere = true;
        // Doc 66: IFileOperation covers rename, copy, move and the Recycle Bin, and IShellLink covers
        // the link file, so on this platform all five answers are yes.  An adapter that cannot do one
        // of them says so here and the panel drops that row (50 #13).
        capabilities.canRename = true;
        capabilities.canCopy = true;
        capabilities.canMove = true;
        capabilities.canRecycle = true;
        capabilities.canShortcut = true;
#else
        // 74 #9: no adapter exists on this platform yet. The UI hides these actions rather
        // than showing an entry that cannot work (50 #13).
#endif
        return capabilities;
    }

    TerminalPreference ParseTerminalPreference(std::wstring const& value)
    {
        if (value.size() > 32767) {
            // A stored value that long is corrupt; the CreateProcess limit bounds a real path,
            // so this is treated as an explicit custom target instead of being copied.
            return TerminalPreference::Custom;
        }
        std::wstring choice;
        choice.reserve(value.size());
        for (wchar_t const character : value) {
            choice.push_back(character < 0x80 ? static_cast<wchar_t>(towlower(character)) : character);
        }
        if (choice.empty()) {
            return TerminalPreference::SystemDefault;
        }
        if (choice == L"powershell" || choice == L"powershell.exe") {
            return TerminalPreference::PowerShell;
        }
        if (choice == L"cmd" || choice == L"cmd.exe") {
            return TerminalPreference::CommandPrompt;
        }
        if (choice == L"wt" || choice == L"wt.exe") {
            return TerminalPreference::WindowsTerminal;
        }
        // Anything else is an explicit executable path chosen in Settings.
        return TerminalPreference::Custom;
    }

    std::wstring ShellService::TerminalWorkingDirectory(std::wstring const& path)
    {
        if (path.empty()) {
            return std::wstring{};
        }
        if (IsDirectoryPath(path)) {
            return path;
        }
        const std::filesystem::path candidate{ path };
        return candidate.parent_path().wstring();
    }

    std::wstring ShellService::DescribeTerminalTarget(TerminalPreference preference,
        std::wstring const& customExecutable)
    {
#if defined(_WIN32)
        switch (preference) {
        case TerminalPreference::PowerShell:
            return std::wstring{ PowerShellExecutable };
        case TerminalPreference::CommandPrompt:
            // The configured choice is the system command interpreter, %COMSPEC%.
            return std::wstring{ SystemShellExecutable() };
        case TerminalPreference::WindowsTerminal:
            return std::wstring{ WindowsTerminalExecutable };
        case TerminalPreference::Custom:
            return customExecutable;
        case TerminalPreference::SystemDefault:
        default:
            return std::wstring{ SystemShellExecutable() };
        }
#else
        (void)preference;
        (void)customExecutable;
        return std::wstring{};
#endif
    }

    std::wstring ShellService::DescribeFailure(ShellOutcome const& outcome, std::wstring_view fallback)
    {
        switch (outcome.kind) {
        case ShellErrorKind::Unsupported:
            return std::wstring{ L"当前平台不支持该操作" };
        case ShellErrorKind::NotFound:
            return std::wstring{ L"目标已不存在或无法访问" };
        case ShellErrorKind::PermissionDenied:
            return std::wstring{ L"没有权限执行该操作" };
        case ShellErrorKind::InvalidInput:
            return std::wstring{ L"路径无效，无法执行该操作" };
        case ShellErrorKind::ResourceLimit:
            // The same kind covers "a tracked menu still owns the shell" and "the volume or the batch
            // is over budget", so the sentence has to be true for both.
            return std::wstring{ L"操作未能开始：已有菜单或操作在进行，或磁盘空间不足" };
        case ShellErrorKind::Cancelled:
            // Doc 66: the user stopped this.  It is reported so a caller that does show it stays
            // honest, and the window itself keeps quiet for it.
            return std::wstring{ L"操作已取消" };
        default:
            return std::wstring{ fallback };
        }
    }

    ShellOutcome ShellService::OpenPath(std::wstring const& path) const
    {
        if (path.empty()) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
#if defined(_WIN32)
        return InvokeShellVerb(L"open", path, nullptr, SEE_MASK_FLAG_NO_UI);
#else
        (void)path;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::OpenWithDialog(std::wstring const& path, void* ownerWindow) const
    {
        if (path.empty()) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
#if defined(_WIN32)
        // 65: "Open With…" is Explorer's own picker, so per-filetype defaults, the "always"
        // checkbox and the Store all behave exactly as they do in a folder window.
        return InvokeShellVerb(L"openas", path, ownerWindow, SEE_MASK_FLAG_NO_UI);
#else
        (void)path;
        (void)ownerWindow;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::ShowProperties(std::wstring const& path, void* ownerWindow) const
    {
        if (path.empty()) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
#if defined(_WIN32)
        // 65 "Properties" is the object's own property sheet -- richer than anything the index
        // could show -- and SEE_MASK_INVOKEIDLIST is required for the verb to be invoked at all.
        return InvokeShellVerb(L"properties", path, ownerWindow,
            SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI);
#else
        (void)path;
        (void)ownerWindow;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::RevealAndSelect(std::wstring const& path) const
    {
        if (path.empty()) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
#if defined(_WIN32)
        // 50 #14: Reveal opens the parent folder and selects the item, nothing else.
        PIDLIST_ABSOLUTE pidl = ILCreateFromPathW(path.c_str());
        if (pidl == nullptr) {
            return Failure(ShellErrorKind::NotFound, 0);
        }
        const HRESULT result = SHOpenFolderAndSelectItems(pidl, 0, nullptr, 0);
        ILFree(pidl);
        if (FAILED(result)) {
            return Failure(ShellErrorKind::PermanentIo, static_cast<long>(result));
        }
        return ShellOutcome{};
#else
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::OpenTerminalHere(std::wstring const& path, TerminalPreference preference,
        std::wstring const& customExecutable) const
    {
        const std::wstring directory = TerminalWorkingDirectory(path);
#if defined(_WIN32)
        if (directory.empty() || !IsDirectoryPath(directory)) {
            return Failure(ShellErrorKind::NotFound, 0);
        }
        switch (preference) {
        case TerminalPreference::PowerShell:
            return LaunchProcess(PowerShellExecutable, PowerShellArguments, directory);
        case TerminalPreference::CommandPrompt:
            return LaunchProcess(SystemShellExecutable(), std::wstring{}, directory);
        case TerminalPreference::WindowsTerminal: {
            ShellOutcome launch;
            if (!ContainsUnsafeCharacter(directory)) {
                std::wstring target = directory;
                if (target.find(L' ') != std::wstring::npos && (target.back() == L'\\' || target.back() == L'/')) {
                    target.pop_back();
                }
                launch = LaunchProcess(WindowsTerminalExecutable,
                    target.find(L' ') == std::wstring::npos ? L"-d " + target : L"-d \"" + target + L"\"", directory);
            }
            if (launch.Succeeded()) {
                return launch;
            }
            // Windows Terminal is an App execution alias; falling back to the system shell
            // keeps the action alive when it is absent instead of failing silently.
            return LaunchProcess(SystemShellExecutable(), std::wstring{}, directory);
        }
        case TerminalPreference::Custom:
            return LaunchProcess(customExecutable, std::wstring{}, directory);
        case TerminalPreference::SystemDefault:
        default:
            // 83 System Default: %COMSPEC% with the working directory set, hosted by the
            // default terminal application.
            return LaunchProcess(SystemShellExecutable(), std::wstring{}, directory);
        }
#else
        (void)preference;
        (void)customExecutable;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::ShowSystemContextMenu(void* ownerWindow, std::wstring const& path,
        long long anchorX, long long anchorY)
    {
#if defined(_WIN32)
        auto* window = static_cast<HWND>(ownerWindow);
        // KI-2026-11-01-14: the popup and the verb both use the point the UI captured at the
        // right-click.  Sampling the cursor here instead would place the menu wherever the
        // pointer drifted to, and InvokeCommand would inflate the shell's own context at that
        // wrong point.  A point that cannot narrow to int is rejected, not clamped.
        constexpr long long kMin = std::numeric_limits<int>::min();
        constexpr long long kMax = std::numeric_limits<int>::max();
        if (window == nullptr || path.empty() || anchorX < kMin || anchorX > kMax
            || anchorY < kMin || anchorY > kMax) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
        const POINT anchorPoint{ static_cast<int>(anchorX), static_cast<int>(anchorY) };
        TrackedMenu& state = TrackedMenuState();
        if (state.tracking) {
            // 82: a second modal pump while the first one still owns the IContextMenu would
            // break the forwarded menu messages.
            return Failure(ShellErrorKind::ResourceLimit, 0);
        }
        HMENU menu = nullptr;
        winrt::com_ptr<IContextMenu> contextMenu;
        const ShellOutcome built = BuildShellMenu(path, menu, contextMenu);
        if (!built.Succeeded()) {
            return built;
        }
        SetForegroundWindow(window);
        // 82: the object stays published for the whole modal pump so the owner window can
        // hand WM_INITMENUPOPUP, WM_DRAWITEM and the rest back to IContextMenu2/3.
        state.contextMenu = contextMenu;
        state.forwarded = 0;
        state.tracking = true;
        const unsigned int command = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            anchorPoint.x, anchorPoint.y, window, nullptr);
        state.tracking = false;
        state.contextMenu = nullptr;
        DestroyMenu(menu);
        // Shell contract: let the owner window drain the menu teardown first.
        PostMessageW(window, WM_NULL, 0, 0);
        if (command < SystemMenuCommandBase) {
            // Dismissed without choosing a verb.
            return ShellOutcome{};
        }
        CMINVOKECOMMANDINFOEX info{};
        info.cbSize = sizeof(info);
        info.fMask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
        info.hwnd = window;
        info.lpVerb = MAKEINTRESOURCEA(static_cast<DWORD>(command - SystemMenuCommandBase));
        info.lpVerbW = MAKEINTRESOURCEW(static_cast<DWORD>(command - SystemMenuCommandBase));
        info.nShow = SW_SHOWNORMAL;
        info.ptInvoke = anchorPoint;
        // 82: the verb goes back to the shell untouched; OmniRepere never reinterprets a
        // system verb or guesses what it should have done.
        const HRESULT invoked = contextMenu->InvokeCommand(reinterpret_cast<CMINVOKECOMMANDINFO*>(&info));
        if (FAILED(invoked)) {
            return Failure(ShellErrorKind::PermanentIo, static_cast<long>(invoked));
        }
        return ShellOutcome{};
#else
        (void)ownerWindow;
        (void)path;
        (void)anchorX;
        (void)anchorY;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    bool ShellService::ForwardContextMenuMessage(unsigned int message, unsigned long long wordParameter,
        long long longParameter, long long& result)
    {
#if defined(_WIN32)
        TrackedMenu& state = TrackedMenuState();
        if (state.contextMenu == nullptr) {
            return false;
        }
        // 82: only IContextMenu3 understands the full menu message set; IContextMenu2 covers
        // the older subset. WM_MENUGETOBJECT is deliberately not forwarded because this
        // tracked popup hosts no shell-drawn submenu window, so dynamic shell submenus that
        // need it stay unavailable (documented limitation).
        winrt::com_ptr<IContextMenu3> extended;
        if (SUCCEEDED(state.contextMenu->QueryInterface(IID_PPV_ARGS(extended.put())))) {
            result = static_cast<long long>(extended->HandleMenuMsg2(message,
                static_cast<WPARAM>(wordParameter), static_cast<LPARAM>(longParameter), nullptr));
            ++state.forwarded;
            return true;
        }
        winrt::com_ptr<IContextMenu2> legacy;
        if (SUCCEEDED(state.contextMenu->QueryInterface(IID_PPV_ARGS(legacy.put())))) {
            result = static_cast<long long>(legacy->HandleMenuMsg(message,
                static_cast<WPARAM>(wordParameter), static_cast<LPARAM>(longParameter)));
            ++state.forwarded;
            return true;
        }
        return false;
#else
        (void)message;
        (void)wordParameter;
        (void)longParameter;
        (void)result;
        return false;
#endif
    }

    unsigned long ShellService::ProbeSystemContextMenuVerbs(std::wstring const& path)
    {
#if defined(_WIN32)
        HMENU menu = nullptr;
        winrt::com_ptr<IContextMenu> contextMenu;
        const ShellOutcome outcome = BuildShellMenu(path, menu, contextMenu);
        if (!outcome.Succeeded()) {
            return 0u;
        }
        const int items = GetMenuItemCount(menu);
        DestroyMenu(menu);
        return items > 0 ? static_cast<unsigned long>(items) : 0u;
#else
        (void)path;
        return 0u;
#endif
    }

    unsigned long ShellService::ForwardedContextMenuMessages()
    {
#if defined(_WIN32)
        return TrackedMenuState().forwarded;
#else
        return 0u;
#endif
    }

    bool ShellService::IsSystemContextMenuTracking()
    {
#if defined(_WIN32)
        return TrackedMenuState().tracking;
#else
        return false;
#endif
    }

    ShellOutcome ShellService::ValidateFileOperationJob(ShellFileOperationJob const& job)
    {
        // Pure shape, no shell and no volume: the same answers on every platform, which is what makes
        // the bounds testable without a filesystem (repo rules 10, 11).
        if (job.sources.empty()) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
        if (job.sources.size() > MaxShellOperationSources) {
            return Failure(ShellErrorKind::ResourceLimit, 0);
        }
        for (std::wstring const& source : job.sources) {
            if (source.empty() || source.size() > MaxShellOperationPathChars) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
        }
        switch (job.operation) {
        case ShellFileOperation::Rename:
            // One object at a time.  "These twelve files, each named 报告.docx" has no confirmation
            // text that could honestly describe the result.
            if (job.sources.size() != 1u) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            // A new name is one component: carrying a separator would turn a rename into a move the
            // user never confirmed, and "." / ".." would be a traversal.
            if (job.newName.empty() || job.newName.size() > MaxShellNameChars
                || CarriesSeparator(job.newName) || job.newName == L"." || job.newName == L"..") {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            break;
        case ShellFileOperation::Copy:
        case ShellFileOperation::Move:
        case ShellFileOperation::Shortcut:
            // The window asks for the folder before it plans, so an empty destination here is a bug
            // in the caller rather than a state worth prompting for.
            if (job.destination.empty() || job.destination.size() > MaxShellOperationPathChars) {
                return Failure(ShellErrorKind::InvalidInput, 0);
            }
            break;
        case ShellFileOperation::Recycle:
        default:
            break;
        }
        return ShellOutcome{};
    }

    std::wstring ShellService::ShortcutLinkName(std::wstring const& name,
        std::vector<std::wstring> const& takenNames, bool& exhausted)
    {
        exhausted = false;
        if (name.empty()) {
            return std::wstring{};
        }
        for (std::size_t attempt = 0u; attempt < MaxShortcutAttempts; ++attempt) {
            std::wstring const candidate = LinkNameForAttempt(name, attempt);
            bool taken = false;
            for (std::size_t index = 0u; index < takenNames.size() && index < MaxShortcutTakenNames;
                ++index) {
                if (SameLinkName(candidate, takenNames[index])) {
                    taken = true;
                    break;
                }
            }
            if (!taken) {
                return candidate;
            }
        }
        // Every ordinal is taken.  The caller reports the refusal; nothing is overwritten.
        exhausted = true;
        return LinkNameForAttempt(name, 0u);
    }

    ShellOutcome ShellService::PickFolder(void* ownerWindow, std::wstring const& title,
        std::wstring& folder) const
    {
        folder.clear();
#if defined(_WIN32)
        if (ownerWindow == nullptr) {
            // A modal dialog with no owner would be created on the desktop and could be missed
            // entirely, and the plan the user confirmed would look like it had done nothing.
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
        ComApartment const apartment;
        winrt::com_ptr<IFileOpenDialog> dialog;
        // The coclass identity, not the interface identity: __uuidof(IFileOpenDialog) answers
        // REGDB_E_CLASSNOTREG.  This is the object Explorer itself uses for Copy To / Move To, so the
        // vocabulary the user meets is the shell's own rather than an imitation of it (doc 66).
        HRESULT result = ::CoCreateInstance(__uuidof(FileOpenDialog), nullptr, CLSCTX_INPROC_SERVER,
            IID_PPV_ARGS(dialog.put()));
        if (FAILED(result) || dialog == nullptr) {
            return Failure(ShellErrorKind::Unsupported, static_cast<long>(result));
        }
        result = dialog->SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST
            | FOS_FORCESHOWHIDDEN);
        if (SUCCEEDED(result) && !title.empty()) {
            result = dialog->SetTitle(title.c_str());
        }
        if (SUCCEEDED(result)) {
            result = dialog->Show(static_cast<HWND>(ownerWindow));
        }
        if (FAILED(result)) {
            // Dismissing the picker is the ordinary answer to Copy To and must stay silent (66).
            return result == HRESULT_FROM_WIN32(ERROR_CANCELLED)
                ? Failure(ShellErrorKind::Cancelled, static_cast<long>(result))
                : MapOperationFailure(result);
        }
        winrt::com_ptr<IShellItem> item;
        result = dialog->GetResult(item.put());
        if (FAILED(result) || item == nullptr) {
            return Failure(ShellErrorKind::InvalidInput, static_cast<long>(result));
        }
        PWSTR rawPath = nullptr;
        result = item->GetDisplayName(SIGDN_FILESYSPATH, &rawPath);
        if (FAILED(result) || rawPath == nullptr) {
            if (rawPath != nullptr) {
                CoTaskMemFree(rawPath);
            }
            return Failure(ShellErrorKind::InvalidInput, static_cast<long>(result));
        }
        std::wstring path{ rawPath };
        CoTaskMemFree(rawPath);
        // The shell can answer with an extended-length path.  It is returned in the same spelling the
        // typed-path input and the index use, so the daemon sees one canonical form (34).
        if (path.starts_with(L"\\\\?\\UNC\\")) {
            path.replace(0, 8, L"\\\\");
        }
        else if (path.starts_with(L"\\\\?\\")) {
            path.erase(0, 4);
        }
        while (path.size() > 3u && path.back() == L'\\') {
            path.pop_back();
        }
        if (path.empty() || path.size() > MaxShellOperationPathChars) {
            return Failure(ShellErrorKind::InvalidInput, 0);
        }
        folder = path;
        return ShellOutcome{};
#else
        (void)ownerWindow;
        (void)title;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    ShellOutcome ShellService::RunFileOperation(ShellFileOperationJob const& job,
        void* ownerWindow) const
    {
        // Refused before an apartment is entered and before a volume is touched, so the bounds are the
        // same on a machine with no shell at all.
        ShellOutcome const validation = ValidateFileOperationJob(job);
        if (!validation.Succeeded()) {
            return validation;
        }
#if defined(_WIN32)
        ComApartment const apartment;
        if (job.operation == ShellFileOperation::Shortcut) {
            // A link file is written, not moved or copied, so IFileOperation has no verb for it and
            // the operation object is never created.
            return WriteShortcut(job);
        }
        winrt::com_ptr<IFileOperation> operation;
        // The shell does the mutating work rather than a Win32 file call: a Recycle Bin respects the
        // volume's policy and the user's size threshold, a cross-volume move copies then removes, an
        // ACL survives the copy, and an elevated target asks for elevation instead of failing.  Re-
        // implementing any of that would hand OmniRepere a second, weaker file manager -- the exact
        // thing doc 66 says not to build.
        HRESULT result = ::CoCreateInstance(__uuidof(FileOperation), nullptr, CLSCTX_ALL,
            IID_PPV_ARGS(operation.put()));
        if (FAILED(result) || operation == nullptr) {
            return Failure(ShellErrorKind::Unsupported, static_cast<long>(result));
        }
        if (ownerWindow != nullptr) {
            // Every dialog the shell still decides to show belongs to the launcher, not the desktop.
            result = operation->SetOwnerWindow(static_cast<HWND>(ownerWindow));
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
        }
        result = operation->SetOperationFlags(OperationFlags(job));
        if (FAILED(result)) {
            return MapOperationFailure(result);
        }
        if (job.operation == ShellFileOperation::Rename) {
            winrt::com_ptr<IShellItem> item;
            ShellOutcome const bound = BindShellItem(job.sources[0], item);
            if (!bound.Succeeded()) {
                return bound;
            }
            // A null parent renames in place; validation holds that the name is one component.
            result = operation->RenameItem(item.get(), job.newName.c_str(), nullptr);
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
        }
        else if (job.operation == ShellFileOperation::Recycle) {
            winrt::com_ptr<IShellItemArray> items;
            ShellOutcome const bound = BindShellItems(job.sources, items);
            if (!bound.Succeeded()) {
                return bound;
            }
            result = operation->DeleteItems(items.get());
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
        }
        else {
            winrt::com_ptr<IShellItem> folder;
            ShellOutcome const boundFolder = BindShellItem(job.destination, folder);
            if (!boundFolder.Succeeded()) {
                return boundFolder;
            }
            winrt::com_ptr<IShellItemArray> items;
            ShellOutcome const boundItems = BindShellItems(job.sources, items);
            if (!boundItems.Succeeded()) {
                return boundItems;
            }
            result = job.operation == ShellFileOperation::Copy
                ? operation->CopyItems(items.get(), folder.get())
                : operation->MoveItems(items.get(), folder.get());
            if (FAILED(result)) {
                return MapOperationFailure(result);
            }
        }
        // Declaration only queues the shell transaction.  PerformOperations is the API
        // contract that commits it, so success now means Explorer's action really landed.
        result = operation->PerformOperations();
        BOOL aborted = FALSE;
        bool const abortKnown = SUCCEEDED(operation->GetAnyOperationsAborted(&aborted));
        if (FAILED(result)) {
            if (abortKnown && aborted == TRUE) {
                return Failure(ShellErrorKind::Cancelled, static_cast<long>(result));
            }
            return MapOperationFailure(result);
        }
        // A batch can return S_OK with one object refused and the shell reporting that it aborted that
        // item.  GetAnyOperationsAborted is the only way to see it, and claiming a whole-batch success
        // after that would be a lie about the user's files.
        if (abortKnown && aborted == TRUE) {
            return Failure(ShellErrorKind::Cancelled, 0);
        }
        return ShellOutcome{};
#else
        (void)ownerWindow;
        return Failure(ShellErrorKind::Unsupported, 0);
#endif
    }

    bool ShellService::VolumeIsReadOnly(std::wstring const& path) const
    {
        // Refused rather than guessed at: an empty path or one past the Win32 budget has no volume
        // to ask, and "writable" is the answer that leaves every row available for the shell to
        // judge.  No allocation -- a volume root is a drive letter or a share name, and a buffer
        // too small for it makes the API fail, which lands on the same answer as any other failure.
        if (path.empty() || path.size() > MaxShellOperationPathChars) {
            return false;
        }
#if defined(_WIN32)
        std::array<wchar_t, 260> volume{};
        // The API takes the buffer length by value and NUL-terminates inside it, so both ends of the
        // buffer are the check: an empty answer and an answer that filled the buffer without a
        // terminator are both refused, which is also the answer for a path with no volume at all.
        if (GetVolumePathNameW(path.c_str(), volume.data(), static_cast<DWORD>(volume.size())) == FALSE
            || volume.front() == L'\0' || volume.back() != L'\0') {
            return false;
        }
        DWORD flags = 0u;
        if (GetVolumeInformationW(volume.data(), nullptr, 0u, nullptr, nullptr, &flags,
                nullptr, 0u) == FALSE) {
            return false;
        }
        return (flags & FILE_READ_ONLY_VOLUME) != 0u;
#else
        // The other adapters answer this from their own mount table when they land (doc 74); until
        // then the platform has no read-only answer, so it reports none.
        return false;
#endif
    }
}
