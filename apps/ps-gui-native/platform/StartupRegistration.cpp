#include "pch.h"
#include "platform/StartupRegistration.h"

#include <cwctype>
#include <limits>

namespace omni::platform::startup
{
    namespace
    {
        constexpr wchar_t RunKeyPath[] =
            L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
        constexpr std::size_t MaxStartupValueNameChars = 128;
        constexpr std::size_t MaxStartupValueChars = 1024;
        constexpr DWORD MaxExecutablePathChars = 32768;
        constexpr wchar_t StartupSwitch[] = L" --autostart";

        struct RegKey
        {
            HKEY handle{ nullptr };

            RegKey() = default;
            RegKey(RegKey const&) = delete;
            RegKey& operator=(RegKey const&) = delete;
            ~RegKey()
            {
                if (handle != nullptr) {
                    RegCloseKey(handle);
                }
            }
        };

        bool IsSeparator(wchar_t character)
        {
            return character == L'\\' || character == L'/';
        }

        bool IsDriveAbsolute(std::wstring_view path)
        {
            return path.size() >= 3u
                && std::iswalpha(static_cast<wint_t>(path[0])) != 0
                && path[1] == L':'
                && IsSeparator(path[2]);
        }

        bool IsUncAbsolute(std::wstring_view path)
        {
            if (path.size() < 3u || !IsSeparator(path[0]) || !IsSeparator(path[1])) {
                return false;
            }
            //  \\?\ and \\.\ are device namespaces, not shares.  The Run key hands the command to
            //  the shell, where those spellings have no stable meaning.
            return path[2] != L'?' && path[2] != L'.';
        }

        std::wstring DescribeWin32Error(DWORD error)
        {
            wchar_t* buffer = nullptr;
            const DWORD length = FormatMessageW(
                FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM
                    | FORMAT_MESSAGE_IGNORE_INSERTS,
                nullptr, error, MAKELANGID(LANG_NEUTRAL, SUBLANG_DEFAULT),
                reinterpret_cast<LPWSTR>(&buffer), 0, nullptr);
            std::wstring text;
            if (length != 0 && buffer != nullptr) {
                text.assign(buffer, static_cast<std::size_t>(length));
                if (text.size() > 512u) {
                    text.resize(512u);
                }
                while (!text.empty()
                    && (text.back() == L'\r' || text.back() == L'\n' || text.back() == L' ')) {
                    text.pop_back();
                }
            }
            if (buffer != nullptr) {
                LocalFree(buffer);
            }
            if (text.empty()) {
                text = L"Windows 错误 " + std::to_wstring(error);
            }
            return text;
        }

        bool ValidValueName(std::wstring_view name, std::wstring& failure)
        {
            if (name.empty()) {
                failure = L"启动项名称不能为空。";
                return false;
            }
            if (name.size() > MaxStartupValueNameChars) {
                failure = L"启动项名称过长。";
                return false;
            }
            for (wchar_t const character : name) {
                if (character == L'\0' || character == L'\\' || character < 0x20) {
                    failure = L"启动项名称含有不允许的字符。";
                    return false;
                }
            }
            return true;
        }

        bool CurrentExecutablePath(std::wstring& path, std::wstring& failure)
        {
            path.assign(512u, L'\0');
            while (path.size() < MaxExecutablePathChars) {
                const DWORD written = GetModuleFileNameW(
                    nullptr, path.data(), static_cast<DWORD>(path.size()));
                if (written == 0) {
                    failure = L"无法读取当前程序路径：" + DescribeWin32Error(GetLastError());
                    return false;
                }
                if (written < path.size()) {
                    path.resize(static_cast<std::size_t>(written));
                    return true;
                }
                path.resize(path.size() * 2u);
            }
            failure = L"当前程序路径超过 Windows 上限。";
            return false;
        }
    }

    bool BuildStartupCommand(std::wstring_view executablePath, std::wstring& command,
        std::wstring& failure)
    {
        command.clear();
        failure.clear();
        if (executablePath.empty()) {
            failure = L"程序路径为空。";
            return false;
        }
        for (wchar_t const character : executablePath) {
            if (character == L'\0' || character == L'"'
                || character < 0x20 || character == 0x7f) {
                failure = L"程序路径含有无法写入启动项的字符。";
                return false;
            }
        }
        if (!IsDriveAbsolute(executablePath) && !IsUncAbsolute(executablePath)) {
            failure = L"程序路径必须是绝对路径。";
            return false;
        }
        if (IsSeparator(executablePath.back())) {
            failure = L"程序路径不能以目录分隔符结尾。";
            return false;
        }
        std::wstring candidate;
        candidate.reserve(executablePath.size() + 16u);
        candidate.push_back(L'"');
        candidate.append(executablePath.data(), executablePath.size());
        candidate.push_back(L'"');
        candidate.append(StartupSwitch);
        if (candidate.size() > MaxStartupCommandChars) {
            failure = L"程序路径过长：启动命令超过 "
                + std::to_wstring(MaxStartupCommandChars) + L" 个字符。";
            return false;
        }
        command = std::move(candidate);
        return true;
    }

    bool QueryStartupValue(std::wstring_view valueName, bool& exists, std::wstring& command,
        std::wstring& failure)
    {
        exists = false;
        command.clear();
        failure.clear();
        if (!ValidValueName(valueName, failure)) {
            return false;
        }
        const std::wstring name{ valueName };
        RegKey key;
        LSTATUS status = RegOpenKeyExW(
            HKEY_CURRENT_USER, RunKeyPath, 0, KEY_QUERY_VALUE, &key.handle);
        if (status == ERROR_FILE_NOT_FOUND) {
            return true;
        }
        if (status != ERROR_SUCCESS) {
            failure = L"无法打开当前用户启动项：" + DescribeWin32Error(status);
            return false;
        }
        DWORD type = 0;
        DWORD bytes = 0;
        status = RegQueryValueExW(
            key.handle, name.c_str(), nullptr, &type, nullptr, &bytes);
        if (status == ERROR_FILE_NOT_FOUND) {
            return true;
        }
        if (status != ERROR_SUCCESS) {
            failure = L"无法读取启动项：" + DescribeWin32Error(status);
            return false;
        }
        exists = true;
        if (type != REG_SZ && type != REG_EXPAND_SZ) {
            failure = L"启动项不是字符串类型，无法判断来源。";
            return false;
        }
        if (bytes == 0) {
            return true;
        }
        if (bytes % sizeof(wchar_t) != 0
            || bytes > MaxStartupValueChars * sizeof(wchar_t)) {
            failure = L"启动项内容长度异常，已拒绝读取。";
            return false;
        }
        std::wstring value(bytes / sizeof(wchar_t), L'\0');
        DWORD readBytes = bytes;
        status = RegQueryValueExW(key.handle, name.c_str(), nullptr, &type,
            reinterpret_cast<LPBYTE>(value.data()), &readBytes);
        if (status != ERROR_SUCCESS) {
            failure = L"无法读取启动项内容：" + DescribeWin32Error(status);
            return false;
        }
        if (readBytes % sizeof(wchar_t) != 0 || readBytes > bytes) {
            failure = L"启动项内容长度异常，已拒绝读取。";
            return false;
        }
        value.resize(readBytes / sizeof(wchar_t));
        while (!value.empty() && value.back() == L'\0') {
            value.pop_back();
        }
        command = std::move(value);
        return true;
    }

    bool WriteStartupValue(std::wstring_view valueName, std::wstring_view command,
        std::wstring& failure)
    {
        failure.clear();
        if (!ValidValueName(valueName, failure)) {
            return false;
        }
        if (command.empty()) {
            failure = L"启动命令不能为空。";
            return false;
        }
        if (command.size() > MaxStartupCommandChars) {
            failure = L"启动命令超过 "
                + std::to_wstring(MaxStartupCommandChars) + L" 个字符。";
            return false;
        }
        for (wchar_t const character : command) {
            if (character == L'\0' || character == L'\r' || character == L'\n') {
                failure = L"启动命令含有无法写入启动项的字符。";
                return false;
            }
        }
        const std::wstring name{ valueName };
        const std::wstring text{ command };
        RegKey key;
        LSTATUS status = RegCreateKeyExW(HKEY_CURRENT_USER, RunKeyPath, 0, nullptr, 0,
            KEY_SET_VALUE, nullptr, &key.handle, nullptr);
        if (status != ERROR_SUCCESS) {
            failure = L"无法打开当前用户启动项：" + DescribeWin32Error(status);
            return false;
        }
        const std::size_t bytes = (text.size() + 1u) * sizeof(wchar_t);
        if (bytes > std::numeric_limits<DWORD>::max()) {
            failure = L"启动命令长度超出注册表限制。";
            return false;
        }
        status = RegSetValueExW(key.handle, name.c_str(), 0, REG_SZ,
            reinterpret_cast<const BYTE*>(text.c_str()), static_cast<DWORD>(bytes));
        if (status != ERROR_SUCCESS) {
            failure = L"无法写入启动项：" + DescribeWin32Error(status);
            return false;
        }
        return true;
    }

    bool DeleteStartupValue(std::wstring_view valueName, std::wstring& failure)
    {
        failure.clear();
        if (!ValidValueName(valueName, failure)) {
            return false;
        }
        const std::wstring name{ valueName };
        RegKey key;
        LSTATUS status = RegOpenKeyExW(
            HKEY_CURRENT_USER, RunKeyPath, 0, KEY_SET_VALUE, &key.handle);
        if (status == ERROR_FILE_NOT_FOUND) {
            return true;
        }
        if (status != ERROR_SUCCESS) {
            failure = L"无法打开当前用户启动项：" + DescribeWin32Error(status);
            return false;
        }
        status = RegDeleteValueW(key.handle, name.c_str());
        if (status == ERROR_FILE_NOT_FOUND || status == ERROR_SUCCESS) {
            return true;
        }
        failure = L"无法删除启动项：" + DescribeWin32Error(status);
        return false;
    }

    bool QueryStartupRegistration(StartupRegistrationSnapshot& snapshot, std::wstring& failure)
    {
        snapshot = StartupRegistrationSnapshot{};
        failure.clear();
        std::wstring executablePath;
        std::wstring command;
        std::wstring buildFailure;
        const bool built = CurrentExecutablePath(executablePath, buildFailure)
            && BuildStartupCommand(executablePath, command, buildFailure);
        bool exists = false;
        std::wstring stored;
        if (!QueryStartupValue(StartupRegistrationValueName, exists, stored, failure)) {
            snapshot.registered = exists;
            snapshot.command = std::move(stored);
            return false;
        }
        snapshot.registered = exists;
        snapshot.command = std::move(stored);
        snapshot.matchesCurrentExecutable = exists && built && snapshot.command == command;
        return true;
    }

    bool SetStartupRegistration(bool enabled, std::wstring& failure)
    {
        failure.clear();
        if (!enabled) {
            return DeleteStartupValue(StartupRegistrationValueName, failure);
        }
        std::wstring executablePath;
        if (!CurrentExecutablePath(executablePath, failure)) {
            return false;
        }
        const DWORD attributes = GetFileAttributesW(executablePath.c_str());
        if (attributes == INVALID_FILE_ATTRIBUTES) {
            failure = L"当前程序文件不可用：" + DescribeWin32Error(GetLastError());
            return false;
        }
        if ((attributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
            failure = L"当前程序路径指向目录，无法注册启动项。";
            return false;
        }
        std::wstring command;
        if (!BuildStartupCommand(executablePath, command, failure)) {
            return false;
        }
        if (!WriteStartupValue(StartupRegistrationValueName, command, failure)) {
            return false;
        }
        bool exists = false;
        std::wstring stored;
        if (!QueryStartupValue(StartupRegistrationValueName, exists, stored, failure)) {
            return false;
        }
        if (!exists || stored != command) {
            failure = L"启动项写入后回读不一致。";
            return false;
        }
        return true;
    }
}
