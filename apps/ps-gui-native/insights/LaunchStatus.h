#pragma once

// What the Quick Surface status row is allowed to say.
//
// The launcher is a search box with results under it, not a state board.  A healthy index has
// nothing to tell the person who is typing: the ready sentence and its file/content counters took
// the row above the results on every five-second refresh to report that nothing happened, which is
// the definition of noise.  Authority doc §3 gives the Quick Surface to the query, the six category
// filter and the result rows; the state board lives in the Advanced Surface, where
// insights::StatusLine still prints 索引就绪.
//
// What stays here is what changes the meaning of the rows on screen: the daemon is gone, indexing
// is paused by the person's own request, the answer is known to be incomplete, a source is offline,
// or a hotkey never registered.  A healthy index returns the empty string and MainWindow drops the
// row instead of filling it.
//
// Pure string logic on purpose, so LogicProbe can pin every branch and the empty case without a
// window, a pipe or a daemon.

#include <cstddef>
#include <cstdint>
#include <string>

namespace omni::insights
{
    struct LaunchStatusInput
    {
        // The pipe had no answer, so nothing below is known and the row says what is being done
        // about it instead of guessing about the index.
        bool daemonUnavailable = false;
        // No scan root exists, so no answer is possible until Settings has been opened.
        bool noRoots = false;
        bool paused = false;
        // Walk or heavy-lane work is still queued, so the rows on screen may miss a file.
        bool pendingWork = false;
        // Every file is known but document content and image understanding have not caught up.
        bool contentIncomplete = false;
        std::uint64_t objectDocs = 0;
        std::uint64_t contentDocs = 0;
        // Offline sources.  The first leaf is named because a leaf is what the person recognises;
        // the count covers the rest.
        std::size_t offlineCount = 0;
        std::wstring offlineLeaf;
        // Hotkey registration state, empty while the hotkey works.
        std::wstring hotkeyNotice;
    };

    // The counters ride a state sentence and never stand alone: 文件/内容 only mean something
    // beside the reason the row exists at all.
    inline std::wstring WithIndexCounters(std::wstring const& state, std::uint64_t objectDocs,
        std::uint64_t contentDocs)
    {
        return state + L" \xB7 文件 " + std::to_wstring(objectDocs)
            + L" \xB7 内容 " + std::to_wstring(contentDocs);
    }

    // Joins a sentence and its trailing notices without ever starting a line on the separator,
    // which is what would happen now that the leading sentence is legitimately empty.
    inline void AppendStatusSegment(std::wstring& line, std::wstring const& segment)
    {
        if (segment.empty()) {
            return;
        }
        if (!line.empty()) {
            line += L" \xB7 ";
        }
        line += segment;
    }

    inline std::wstring LaunchStatusLine(LaunchStatusInput const& input)
    {
        std::wstring line;
        if (input.daemonUnavailable) {
            line = L"正在重新连接索引服务\x2026";
        }
        else if (input.noRoots) {
            line = L"尚未配置扫描位置，请在设置中添加";
        }
        else if (input.paused) {
            line = WithIndexCounters(L"索引已暂停", input.objectDocs, input.contentDocs);
        }
        else if (input.pendingWork) {
            line = WithIndexCounters(L"正在后台索引", input.objectDocs, input.contentDocs);
        }
        else if (input.contentIncomplete) {
            line = WithIndexCounters(L"当前索引仍在完善，文档内容/图片理解尚未全部完成",
                input.objectDocs, input.contentDocs);
        }
        // And otherwise the index is healthy, which is not a message.  Notices that still deserve
        // the row are appended below, so an offline source is named even while everything else is
        // caught up.
        if (input.offlineCount != 0) {
            AppendStatusSegment(line, input.offlineLeaf.empty()
                ? std::to_wstring(input.offlineCount) + L" 个源当前离线，已有结果仍可用"
                : L"\x201C" + input.offlineLeaf + L"\x201D 当前离线，已有结果仍可用");
        }
        AppendStatusSegment(line, input.hotkeyNotice);
        return line;
    }
}
