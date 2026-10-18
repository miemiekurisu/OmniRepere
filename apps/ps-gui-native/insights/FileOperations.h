#pragma once
// Doc 66: File Operations and the safety boundary around them.
//
// OmniRepere offers five file actions and declines to be a file manager: rename, copy, move,
// delete to the Recycle Bin, and create a shortcut.  Everything that decides *whether* one of them
// may run, what its confirmation has to say, and whether a typed name is legal lives here rather
// than in the window, so the whole safety story is readable line by line and executable by the
// native probe without a window, a daemon or a shell call (repo rules 10, 11, 47).  Every function
// is total, every output is bounded, and nothing here touches the filesystem: the caller hands in
// what it already knows about the object and the volume it sits on.
//
// Doc 13.6 and doc 66 together fix the rules this file encodes:
//   - a destructive confirmation names real physical paths, never a display name of a
//     ContentIdentity, and it names every physical object one by one, so "the same content" is
//     never something the user is asked to agree to delete in one click;
//   - the Recycle Bin is the only delete the product offers by default, and a permanent delete
//     exists solely behind a phrase the user types themselves;
//   - an offline or read-only source disables the actions that could not have worked and says why,
//     instead of letting the shell answer with an error dialog.
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace omni::insights
{
    // Hard bounds (repo rule 1).  The batch an operation accepts is the File Buffer's own cap
    // (doc 64 MaxBufferItems) plus room for the result list's multi-selection; the confirmation
    // shows one screen of objects; and every string the view renders goes through Clamp.
    inline constexpr std::size_t MaxOperationTargets = 64;
    inline constexpr std::size_t MaxOperationLines = 12;
    inline constexpr std::size_t MaxOperationLineChars = 260;
    inline constexpr std::size_t MaxOperationMessageChars = 320;
    // One path component on NTFS, APFS and ext4 alike.  Longer names are refused here rather than
    // handed to a shell that would refuse them with a worse sentence.
    inline constexpr std::size_t MaxFileNameChars = 255;
    // A sibling listing only has to answer "is this name taken".  Past the cap a collision simply
    // goes unnoticed here, and the platform layer still refuses to overwrite anything, so the cap
    // costs a rename, never a file.
    inline constexpr std::size_t MaxSiblingNames = 512;

    // The actions doc 66 allows and nothing else.
    enum class FileOperation : std::uint8_t
    {
        Rename,
        Copy,
        Move,
        Recycle,
        Shortcut,
    };

    // Whose name rules apply.  Windows reserves device names and forbids ": * ? \ |"; a POSIX
    // volume forbids only "/" and NUL, so "nul", "con.txt" and "report:v2.md" are ordinary files
    // there and its names are case-sensitive.  Applying the wrong list would refuse names the user
    // is allowed to have, which is why the caller says which host it is on (doc 74).  The macOS
    // adapter (doc 74) adds ":" on top of this set when it lands.
    enum class NameRuleSet : std::uint8_t
    {
        Windows,
        Posix,
    };

    // Why a typed name cannot be used: 31 asks for a structured reason, not a string the view has
    // to interpret.
    enum class NameRejection : std::uint8_t
    {
        None,
        Empty,
        PathSeparator,
        IllegalCharacter,
        TrailingDot,
        TooLong,
        ReservedDevice,
        Unchanged,
        Collides,
    };

    struct NameCheck
    {
        NameRejection rejection{ NameRejection::None };
        // The candidate with surrounding blanks removed.  Only meaningful when Accepted().
        std::wstring name;
        // Bounded operator text; empty exactly when rejection == None.
        std::wstring message;

        bool Accepted() const
        {
            return rejection == NameRejection::None;
        }
    };

    // One physical object.  A duplicate group contributes one entry per physical path (doc 66),
    // not one entry per ContentIdentity.
    struct FileOperationTarget
    {
        std::wstring name;
        std::wstring path;
        bool directory{ false };
    };

    struct FileOperationRequest
    {
        FileOperation operation{ FileOperation::Rename };
        std::vector<FileOperationTarget> targets;
        // Copy / Move / Shortcut: the folder to write into.  Empty means the window has not asked
        // the user for one yet, which the plan reports as NeedsDestination rather than as a
        // refusal.
        std::wstring destination;
        // Rename: what the user typed.
        std::wstring newName;
        // Names that already live in the folder the operation lands in, so a collision is answered
        // here instead of by the shell.  `siblingToKeep` names the object being renamed; when it is
        // empty the object's own current name is what gets excluded from the collision test.
        std::vector<std::wstring> siblingNames;
        std::wstring siblingToKeep;
        // What the volume reports.  The planner turns each of these into a disabled action with a
        // reason (doc 66: 网络盘离线/只读时动作禁用并说明原因).
        bool sourceOffline{ false };
        bool sourceReadOnly{ false };
        bool destinationReadOnly{ false };
        // True only when the user explicitly asked to skip the Recycle Bin: permanent delete is
        // never the default, and it additionally needs the typed phrase below.
        bool permanent{ false };
        std::wstring typedPhrase;
        // The rules of the volume the rename lands on.  This build is Windows; the field exists so
        // the shared model never assumes it (doc 74).
        NameRuleSet nameRules{ NameRuleSet::Windows };
    };

    struct FileOperationPlan
    {
        // The operation is describable and the platform has something to do.  Confirmation and the
        // typed phrase are separate questions; use PlanIsExecutable().
        bool allowed{ false };
        // The window should open a folder picker rather than show a refusal.
        bool needsDestination{ false };
        bool destructive{ false };
        bool needsConfirmation{ false };
        bool requiresTypedPhrase{ false };
        std::wstring typedPhrase;
        bool phraseSatisfied{ false };
        std::wstring title;
        std::wstring primaryLabel;
        // The objects, one per line, then the sentence saying what happens to them.  Physical paths
        // for a destructive operation, names otherwise (doc 66).
        std::vector<std::wstring> lines;
        bool truncated{ false };
        // The true number of physical objects, after duplicates by path have been folded away.
        std::size_t targetCount{ 0 };
        std::wstring refusal;
    };

    // How much of `name` a rename box should preselect: the stem, so the extension survives an
    // accidental type-over.  A directory has no extension to protect.
    std::size_t FileNameStemLength(std::wstring const& name, bool directory);

    // The host's name rules, checked before the shell sees the request: one component, and under
    // Windows no reserved device name and no trailing dot.  A collision with another object in the
    // same folder is answered here rather than by a shell prompt.  Comparison is case-insensitive
    // under Windows and case-sensitive under POSIX, always case-preserving, and never
    // locale-dependent.
    NameCheck CheckFileName(std::wstring const& candidate, std::wstring const& currentName,
        std::vector<std::wstring> const& siblingNames, std::wstring const& siblingToKeep,
        NameRuleSet rules);

    // The whole plan for one operation.  Total: an empty selection, a target with no path, or an
    // over-long batch each come back as a refusal with a sentence, never as an empty plan.
    FileOperationPlan PlanFileOperation(FileOperationRequest const& request);

    // allowed, and satisfied if a typed phrase was demanded.  The window runs the platform call
    // only when this is true and the user has confirmed a needsConfirmation plan.
    bool PlanIsExecutable(FileOperationPlan const& plan);

    // The phrase a permanent delete asks for; also the hint text next to the box.
    wchar_t const* PermanentDeletePhrase();

    // Band titles and row labels (doc 65 / 76).  Bounded by Clamp.
    std::wstring FileOperationTitle(FileOperation operation);
    std::wstring FileOperationLabel(FileOperation operation, std::size_t count);
    // The panel's filter vocabulary: ASCII words plus the Chinese the user would type, whitespace
    // separated, so "copy" and "复制" both narrow to the same row (doc 65).
    std::wstring FileOperationKeywords(FileOperation operation);
}
