#pragma once

#include <cstddef>
#include <string>
#include <string_view>

namespace omni::platform::startup
{
    //  HKCU\Software\Microsoft\Windows\CurrentVersion\Run holds one value per portable install.
    //  The name is stable across versions so an upgrade rewrites the same row instead of adding a
    //  second launcher at login.  Only the current user's hive is touched; HKLM would need an
    //  administrator and would make the setting impossible to change from the settings page.
    inline constexpr wchar_t StartupRegistrationValueName[] = L"OmniReperePersonalSearch";

    //  Microsoft documents the Run key command line as at most 260 characters.  The command is
    //  the quoted executable path plus the --autostart switch; a longer value is rejected here
    //  rather than written and then ignored by the shell at the next login.
    inline constexpr std::size_t MaxStartupCommandChars = 260;

    struct StartupRegistrationSnapshot
    {
        bool registered{};
        bool matchesCurrentExecutable{};
        std::wstring command;
    };

    //  Builds `"<absolute path>" --autostart`.  The path must be drive-absolute or UNC, must not
    //  contain quotes, NUL or control characters, and the finished command must fit the Run key
    //  limit.  `command` is cleared on failure and `failure` carries a user-facing reason.
    bool BuildStartupCommand(std::wstring_view executablePath, std::wstring& command,
        std::wstring& failure);

    //  Reads the real startup row.  A missing row is a successful query with registered=false.
    //  matchesCurrentExecutable is true only when the stored command is byte-for-byte the command
    //  this executable would write, so a moved portable folder is visible in the settings page.
    bool QueryStartupRegistration(StartupRegistrationSnapshot& snapshot, std::wstring& failure);

    //  Writes or removes the real startup row.  Enabling resolves the current executable, verifies
    //  that it exists, writes the Run value and reads it back.  Disabling removes only this value
    //  name; a missing row is success because the requested state is already true.
    bool SetStartupRegistration(bool enabled, std::wstring& failure);

    //  Test-facing registry seam.  Every call takes an explicit value name so the logic probe can
    //  exercise the real registry without ever touching StartupRegistrationValueName.
    bool QueryStartupValue(std::wstring_view valueName, bool& exists, std::wstring& command,
        std::wstring& failure);
    bool WriteStartupValue(std::wstring_view valueName, std::wstring_view command,
        std::wstring& failure);
    bool DeleteStartupValue(std::wstring_view valueName, std::wstring& failure);
}
