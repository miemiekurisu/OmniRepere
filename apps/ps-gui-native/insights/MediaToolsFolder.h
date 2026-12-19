#pragma once

// The Settings page promises one concrete drop target: <exe_dir>\tpa.  The
// folder is created by the page, not by the daemon's read-only discovery poll.
// Keeping this helper free of WinUI lets LogicProbe exercise the filesystem
// contract with real directories.
#include <filesystem>
#include <optional>
#include <string>
#include <system_error>

namespace omni::insights
{
    // Returns the existing directory unchanged, creates it only when it is
    // missing, and reports a real failure when the path exists as a file or
    // cannot be created.  `failure` is always cleared on success.
    inline std::optional<std::filesystem::path> EnsureMediaToolsFolderAt(
        std::filesystem::path const& executableDirectory,
        std::wstring& failure)
    {
        failure.clear();
        if (executableDirectory.empty()) {
            failure = L"无法确定程序目录，不能创建 tpa 文件夹。";
            return std::nullopt;
        }

        const std::filesystem::path folder = executableDirectory / L"tpa";
        std::error_code error;
        if (std::filesystem::is_directory(folder, error)) {
            return folder;
        }

        // A missing parent makes is_directory report a path error on Windows.
        // Only an existing non-directory is a hard conflict; otherwise let
        // create_directories make the whole chain.
        error.clear();
        if (std::filesystem::exists(folder, error) && !error) {
            failure = L"tpa 路径已存在但不是文件夹，请先改名或删除该文件。";
            return std::nullopt;
        }

        error.clear();
        std::filesystem::create_directories(folder, error);
        if (error) {
            failure = L"无法创建 tpa 文件夹（错误码 "
                + std::to_wstring(error.value()) + L"）。";
            return std::nullopt;
        }
        error.clear();
        if (!std::filesystem::is_directory(folder, error)) {
            failure = error
                ? L"无法读取新创建的 tpa 文件夹（错误码 "
                    + std::to_wstring(error.value()) + L"）。"
                : L"tpa 文件夹创建后不可用。";
            return std::nullopt;
        }
        return folder;
    }
}
