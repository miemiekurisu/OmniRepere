#pragma once
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

namespace omni::platform
{
    // 24 / 50 #24: the unified platform capability layer. The UI asks what this platform can
    // do and then requests an action; it never assembles a platform command line itself.
    // 74 #9: the macOS and Linux adapters implement the same contract on their machines,
    // which is why no Win32 type appears in this header.
    enum class ShellErrorKind : std::uint8_t
    {
        None,
        NotFound,
        PermissionDenied,
        Unsupported,
        InvalidInput,
        TransientIo,
        PermanentIo,
        ResourceLimit,
        // Doc 66: the user stopped the operation, or dismissed the picker.  It is a distinct kind
        // rather than a failure because the window has to stay silent for it instead of showing a
        // fault on the status line (31).
        Cancelled,
    };

    // 31: a structured failure, never a string the UI has to interpret.
    struct ShellOutcome
    {
        ShellErrorKind kind{ ShellErrorKind::None };
        // HRESULT or GetLastError(); recorded for the operator-facing status line only.
        long nativeCode{};

        bool Succeeded() const
        {
            return kind == ShellErrorKind::None;
        }
    };

    enum class TerminalPreference : std::uint8_t
    {
        SystemDefault,
        PowerShell,
        CommandPrompt,
        WindowsTerminal,
        Custom,
    };

    struct ShellCapabilitySet
    {
        bool openPath{};
        bool openWith{};
        bool properties{};
        bool revealAndSelect{};
        bool systemContextMenu{};
        bool openTerminalHere{};
        // Doc 66: the five file operations.  They are separate answers rather than one
        // "canMutateFiles" flag because an adapter may be able to copy long before it can recycle
        // (74), and the panel hides exactly the rows the platform cannot honour (50 #13).
        bool canRename{};
        bool canCopy{};
        bool canMove{};
        bool canRecycle{};
        bool canShortcut{};
    };

    // Doc 66: the operations the product offers and nothing else -- rename, copy, move, the Recycle
    // Bin, and a shortcut.  The window maps insights::FileOperation onto this enum; the two stay
    // independent so the decision model never has to know that a shell exists.
    enum class ShellFileOperation : std::uint8_t
    {
        Rename,
        Copy,
        Move,
        Recycle,
        Shortcut,
    };

    // The batch one call accepts.  insights::MaxOperationTargets already bounds the plan the user
    // confirmed; the platform layer repeats the bound because it is the last place that can refuse
    // before a volume is written to (repo rule 1).
    inline constexpr std::size_t MaxShellOperationSources = 64;
    // The Win32 path budget.  Longer strings are refused rather than truncated, and a truncated path
    // would act on the wrong object.
    inline constexpr std::size_t MaxShellOperationPathChars = 32767;

    // One bounded request.  `destination` is an existing folder for Copy, Move and Shortcut;
    // `newName` is one name component for Rename, never a path.  A Recycle goes to the Recycle Bin
    // unless the caller says the user asked for a permanent delete -- and the model only ever sets
    // that flag behind the typed phrase (doc 66).
    struct ShellFileOperationJob
    {
        ShellFileOperation operation{ ShellFileOperation::Rename };
        std::vector<std::wstring> sources;
        std::wstring destination;
        std::wstring newName;
        bool permanentDelete{};
    };

    // 50 #12: the result menu is fixed to Open, Reveal and Select, the system context menu
    // and Open Terminal Here, so exactly these four seams are part of the contract. Every
    // action reports a capability first so the UI can hide what the platform cannot do
    // instead of faking an entry (50 #13).
    class ShellService
    {
    public:
        static ShellService& Current();

        ShellCapabilitySet Capabilities() const;

        ShellOutcome OpenPath(std::wstring const& path) const;
        // 65: the system picker for another application, and the object's own property sheet.
        // OmniRepere keeps no application registry of its own: Explorer's verbs are the
        // authoritative ones, including "always" and the Store.  ownerWindow is an HWND so the
        // dialog the shell opens belongs to the launcher instead of the desktop (void* keeps this
        // header platform neutral, 80).
        ShellOutcome OpenWithDialog(std::wstring const& path, void* ownerWindow) const;
        ShellOutcome ShowProperties(std::wstring const& path, void* ownerWindow) const;
        ShellOutcome RevealAndSelect(std::wstring const& path) const;
        // Launches a terminal with the working directory resolved from the result path: a
        // directory is its own target, a file uses its parent (83).
        ShellOutcome OpenTerminalHere(std::wstring const& path, TerminalPreference preference,
            std::wstring const& customExecutable) const;
        // ownerWindow is an HWND; it is void* so this header stays platform neutral.  The anchor is
        // the screen point the menu must open at (and the point IContextMenu is invoked with): the
        // UI captures it from the right-click, because the pointer is gone by the time the verb runs
        // (KI-2026-11-01-14).  A point outside int range is InvalidInput, never a silent clamp.
        ShellOutcome ShowSystemContextMenu(void* ownerWindow, std::wstring const& path,
            long long anchorX, long long anchorY);

        // Doc 66: the five operations, executed by the platform rather than by a command line the
        // UI assembled.  Nothing is confirmed here -- the window has already shown the object-by-
        // object plan from insights::PlanFileOperation -- so the call runs without a second shell
        // prompt, and an abort the shell itself raises still comes back as Cancelled.
        // ownerWindow is an HWND so the progress and elevation UI belong to the launcher.
        ShellOutcome RunFileOperation(ShellFileOperationJob const& job, void* ownerWindow) const;
        // The folder picker behind Copy / Move / Shortcut.  It has to run on the UI thread, which is
        // the only thread allowed to own the dialog; a dismissed dialog is Cancelled, not a failure.
        ShellOutcome PickFolder(void* ownerWindow, std::wstring const& title,
            std::wstring& folder) const;

        // 82: a tracked system menu has to receive WM_INITMENUPOPUP, WM_DRAWITEM and friends
        // from the owner window procedure. The platform layer owns the IContextMenu, so the
        // UI only forwards opaque message parameters.
        static bool ForwardContextMenuMessage(unsigned int message, unsigned long long wordParameter,
            long long longParameter, long long& result);

        // 31: failure kinds become operator text; the caller supplies the action wording it
        // already uses, so no code parses an error string to decide what happened.
        static std::wstring DescribeFailure(ShellOutcome const& outcome, std::wstring_view fallback);

        // Verification seams: the resolved target of a preference and the working directory
        // a path maps to, without spawning anything. Used by the shell capability probe.
        static std::wstring DescribeTerminalTarget(TerminalPreference preference,
            std::wstring const& customExecutable);
        static std::wstring TerminalWorkingDirectory(std::wstring const& path);
        // Refuses a job the platform could not run -- an empty batch, an over-cap batch, a rename
        // name that carries a separator, a transfer with no destination -- without touching the
        // shell.  Verification seam so the bounds are testable with no volume involved.
        static ShellOutcome ValidateFileOperationJob(ShellFileOperationJob const& job);
        // The link name a Shortcut will write for `name`, collision suffix included.  Same seam:
        // the window can show and test the name without creating a file.
        static std::wstring ShortcutLinkName(std::wstring const& name,
            std::vector<std::wstring> const& takenNames, bool& exhausted);
        // Doc 66: a read-only volume -- a protected share, a mounted image, a snapshot -- refuses
        // every write, and a row that can only fail is worse than no row.  Answered from volume
        // metadata only: no object is opened and no byte of content is read, which is what lets the
        // action panel decide its rows without touching the thing it is about.  A path this layer
        // cannot ask about counts as writable, because refusing on a failed query would hide working
        // actions on healthy volumes and the shell still refuses the write it does not allow.
        bool VolumeIsReadOnly(std::wstring const& path) const;
        // Binds the shell item and reports how many verbs the system menu would offer, without
        // opening a tracking menu. Zero means the platform has no menu for this item (50 #13).
        static unsigned long ProbeSystemContextMenuVerbs(std::wstring const& path);
        // How many menu messages the owner window forwarded into the tracked IContextMenu
        // during the most recent tracking session. Diagnostics seam for 82.
        static unsigned long ForwardedContextMenuMessages();
        // Whether a tracking shell menu currently owns the input pump. Guide 12 forbids the window
        // that owns a native menu from destroying itself on the focus loss that menu causes, so the
        // launcher asks this before hiding on deactivation -- it cannot read the answer off the
        // foreground window, which is the menu's own.
        static bool IsSystemContextMenuTracking();

    private:
        ShellService() = default;
    };

    // Settings stores a free-form choice and the platform layer owns the mapping to a real
    // terminal, so the UI never has to know an executable name. An empty value means the
    // system default (83).
    TerminalPreference ParseTerminalPreference(std::wstring const& value);
}
