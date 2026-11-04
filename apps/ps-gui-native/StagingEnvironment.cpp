#include "pch.h"
#include "StagingEnvironment.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <mutex>
#include <string_view>
#include <utility>
#include <vector>

namespace omni::gui
{
    namespace
    {
        // A staging file is configuration, not payload: 64 KiB is far above any
        // legitimate entry list and keeps a corrupt file from driving allocation.
        constexpr std::size_t MaxStagingFileBytes = 64 * 1024;
        constexpr std::size_t MaxVariableNameChars = 64;
        constexpr std::size_t MaxVariableValueChars = 32767;
        constexpr std::size_t MaxEntries = 32;
        constexpr wchar_t const* StagingFileName = L"staging.env";

        constexpr int StagingNotLoaded = -1;
        constexpr int StagingClearFailed = -2;
        constexpr int StagingApplyFailed = -3;

        constexpr std::wstring_view AllowedVariables[] = {
            L"PS_GUI_ENDPOINT",
            L"PS_INDEXD_ENDPOINT",
            L"PS_MODEL_DIR",
            L"PS_OCR_MODEL_DIR",
            L"PS_L1_MODEL_DIR",
            L"PS_CLIP_MODEL_DIR",
            L"PS_L2_MODEL_DIR",
            L"PS_ASR_DOLPHIN_DIR",
            L"SHERPA_ONNX_DLL_DIR",
            L"PS_DAEMON_EXE",
            L"PS_DAEMON_CONFIG",
        };

        struct Entry
        {
            std::wstring name;
            std::wstring value;
        };

        std::once_flag g_loadOnce;
        std::vector<Entry> g_entries;
        bool g_loaded = false;

        bool IsAllowedVariable(std::wstring_view name)
        {
            for (std::wstring_view allowed : AllowedVariables) {
                if (name == allowed) {
                    return true;
                }
            }
            return false;
        }

        // Paths in a staged install are resolved by the daemon, whose working
        // directory differs from the GUI's.  Only absolute Win32 paths
        // (drive-rooted or UNC/device) are accepted; a relative value would
        // silently point at a different tree.
        bool IsPathVariable(std::wstring_view name)
        {
            return name == L"PS_MODEL_DIR"
                || name == L"PS_OCR_MODEL_DIR"
                || name == L"PS_L1_MODEL_DIR"
                || name == L"PS_CLIP_MODEL_DIR"
                || name == L"PS_L2_MODEL_DIR"
                || name == L"PS_ASR_DOLPHIN_DIR"
                || name == L"SHERPA_ONNX_DLL_DIR"
                || name == L"PS_DAEMON_EXE"
                || name == L"PS_DAEMON_CONFIG";
        }

        bool IsAbsoluteWindowsPath(std::wstring_view value)
        {
            if (value.size() >= 3
                && ((value[0] >= L'A' && value[0] <= L'Z')
                    || (value[0] >= L'a' && value[0] <= L'z'))
                && value[1] == L':'
                && (value[2] == L'\\' || value[2] == L'/')) {
                return true;
            }
            // UNC (`\\server\share`) and device paths (`\\?\`, `\\.\`).
            return value.size() >= 2 && value[0] == L'\\' && value[1] == L'\\';
        }

        std::wstring ExecutableDirectory()
        {
            std::wstring buffer(MaxVariableValueChars, L'\0');
            const DWORD length = GetModuleFileNameW(nullptr, buffer.data(),
                static_cast<DWORD>(buffer.size()));
            if (length == 0 || static_cast<std::size_t>(length) >= buffer.size()) {
                return L"";
            }
            buffer.resize(length);
            const std::size_t separator = buffer.find_last_of(L"\\/");
            if (separator == std::wstring::npos) {
                return L"";
            }
            return separator == 0 ? buffer.substr(0, 1) : buffer.substr(0, separator);
        }

        // Reads at most MaxStagingFileBytes.  A short read, a vanished file or an
        // unreadable path all mean "no staging file", never an error the launcher
        // should surface.
        bool ReadStagingFile(std::string& bytes)
        {
            const std::wstring directory = ExecutableDirectory();
            if (directory.empty()) {
                return false;
            }
            const std::wstring path = directory + L'\\' + StagingFileName;
            HANDLE file = CreateFileW(path.c_str(), GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (file == INVALID_HANDLE_VALUE) {
                return false;
            }
            LARGE_INTEGER size{};
            if (!GetFileSizeEx(file, &size) || size.QuadPart <= 0
                || size.QuadPart > static_cast<LONGLONG>(MaxStagingFileBytes)) {
                CloseHandle(file);
                return false;
            }
            const std::size_t total = static_cast<std::size_t>(size.QuadPart);
            bytes.assign(total, '\0');
            std::size_t read = 0;
            bool ok = true;
            while (read < total) {
                DWORD chunk = 0;
                const DWORD request = static_cast<DWORD>(
                    (std::min)(total - read, static_cast<std::size_t>(64 * 1024)));
                if (!ReadFile(file, bytes.data() + read, request, &chunk, nullptr)
                    || chunk == 0) {
                    ok = false;
                    break;
                }
                read += chunk;
            }
            CloseHandle(file);
            if (!ok || read != total) {
                bytes.clear();
                return false;
            }
            return true;
        }

        std::wstring WidenUtf8(std::string const& bytes)
        {
            if (bytes.empty()
                || bytes.size() > static_cast<std::size_t>((std::numeric_limits<int>::max)())) {
                return L"";
            }
            const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                bytes.data(), static_cast<int>(bytes.size()), nullptr, 0);
            if (length <= 0) {
                return L"";
            }
            std::wstring wide(static_cast<std::size_t>(length), L'\0');
            if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes.data(),
                static_cast<int>(bytes.size()), wide.data(), length) != length) {
                return L"";
            }
            return wide;
        }

        std::wstring_view Trim(std::wstring_view value)
        {
            std::size_t begin = 0;
            while (begin < value.size() && (value[begin] == L' ' || value[begin] == L'\t')) {
                ++begin;
            }
            std::size_t end = value.size();
            while (end > begin && (value[end - 1] == L' ' || value[end - 1] == L'\t')) {
                --end;
            }
            return value.substr(begin, end - begin);
        }

        std::wstring_view Unquote(std::wstring_view value)
        {
            if (value.size() >= 2) {
                const wchar_t first = value.front();
                if ((first == L'"' || first == L'\'') && value.back() == first) {
                    return value.substr(1, value.size() - 2);
                }
            }
            return value;
        }

        // One entry per line, `NAME=VALUE`, `#` comments.  Later duplicates win so
        // a generated file can append an override without rewriting earlier lines.
        void ParseEntries(std::wstring_view text, std::vector<Entry>& entries)
        {
            std::size_t position = 0;
            while (position < text.size() && entries.size() < MaxEntries) {
                std::size_t next = text.find(L'\n', position);
                if (next == std::wstring_view::npos) {
                    next = text.size();
                }
                std::wstring_view line = text.substr(position, next - position);
                position = next + 1;
                if (!line.empty() && line.back() == L'\r') {
                    line.remove_suffix(1);
                }
                line = Trim(line);
                if (line.empty() || line.front() == L'#') {
                    continue;
                }
                const std::size_t separator = line.find(L'=');
                if (separator == std::wstring_view::npos) {
                    continue;
                }
                const std::wstring_view name = Trim(line.substr(0, separator));
                const std::wstring_view value = Unquote(Trim(line.substr(separator + 1)));
                if (name.empty() || name.size() > MaxVariableNameChars
                    || value.size() > MaxVariableValueChars
                    || !IsAllowedVariable(name)
                    || (IsPathVariable(name) && !IsAbsoluteWindowsPath(value))) {
                    continue;
                }
                Entry entry{ std::wstring{ name }, std::wstring{ value } };
                bool replaced = false;
                for (Entry& existing : entries) {
                    if (existing.name == entry.name) {
                        existing.value = std::move(entry.value);
                        replaced = true;
                        break;
                    }
                }
                if (!replaced) {
                    entries.push_back(std::move(entry));
                }
            }
        }

        bool EnsureLoaded()
        {
            std::call_once(g_loadOnce, []
            {
                std::string bytes;
                if (!ReadStagingFile(bytes)) {
                    return;
                }
                const std::wstring text = WidenUtf8(bytes);
                if (text.empty()) {
                    return;
                }
                std::vector<Entry> entries;
                entries.reserve(8);
                ParseEntries(text, entries);
                // An empty (or fully invalid) file is not an authoritative
                // configuration: clearing inherited variables from it would
                // make the staged GUI unusable with no diagnostic.
                if (entries.empty()) {
                    return;
                }
                g_entries = std::move(entries);
                g_loaded = true;
            });
            return g_loaded;
        }

        bool ReadEnvironment(wchar_t const* name, std::wstring& value)
        {
            SetLastError(ERROR_SUCCESS);
            const DWORD required = GetEnvironmentVariableW(name, nullptr, 0);
            if (required == 0) {
                return GetLastError() != ERROR_ENVVAR_NOT_FOUND;
            }
            // `required` includes the terminating NUL, so a value of exactly
            // MaxVariableValueChars characters reports max + 1.
            if (static_cast<std::size_t>(required) > MaxVariableValueChars + 1) {
                return false;
            }
            std::wstring buffer(required, L'\0');
            const DWORD written = GetEnvironmentVariableW(name, buffer.data(), required);
            if (written == 0 || static_cast<std::size_t>(written) >= buffer.size()) {
                return false;
            }
            buffer.resize(written);
            value = std::move(buffer);
            return true;
        }
    }

    int ApplyStagingEnvironment()
    {
        if (!EnsureLoaded()) {
            return StagingNotLoaded;
        }
        // Authoritative clear first: an inherited endpoint/model path that the
        // staging file does not mention must never survive into the daemon.
        for (std::wstring_view allowed : AllowedVariables) {
            const bool present = std::any_of(g_entries.begin(), g_entries.end(),
                [allowed](Entry const& entry) { return entry.name == allowed; });
            if (present) {
                continue;
            }
            const std::wstring name{ allowed };
            if (!SetEnvironmentVariableW(name.c_str(), nullptr)
                && GetLastError() != ERROR_ENVVAR_NOT_FOUND) {
                return StagingClearFailed;
            }
        }
        int applied = 0;
        for (Entry const& entry : g_entries) {
            if (SetEnvironmentVariableW(entry.name.c_str(), entry.value.c_str())) {
                ++applied;
            }
            else {
                return StagingApplyFailed;
            }
        }
        return applied;
    }

    std::wstring StagingValue(wchar_t const* name)
    {
        if (name == nullptr || name[0] == L'\0') {
            return L"";
        }
        // An explicit process value is a deliberate override: verification probes point
        // PS_GUI_ENDPOINT at a fake peer, and a developer may redirect one plane.  The
        // staging file stays the default for a double-clicked install.  A normal GUI run
        // calls ApplyStagingEnvironment first, which clears inherited values and rewrites
        // this environment from the file before any window exists, so a stale endpoint
        // still cannot leak into the client or the daemon it spawns.
        std::wstring value;
        if (ReadEnvironment(name, value)) {
            return value;
        }
        (void)EnsureLoaded();
        for (Entry const& entry : g_entries) {
            if (entry.name == name) {
                return entry.value;
            }
        }
        return L"";
    }
}

