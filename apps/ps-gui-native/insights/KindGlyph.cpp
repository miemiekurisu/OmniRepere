#include "pch.h"
#include "insights/KindGlyph.h"
#include <cctype>
#include <cstdint>
#include <initializer_list>

namespace omni::insights
{
    namespace
    {
        // One family per row icon.  The glyph and the chip colour are derived from the same
        // classification so the two can never disagree about what a file is.
        enum class Family
        {
            Note,
            Bookmark,
            Schedule,
            Collection,
            Folder,
            Image,
            Video,
            Audio,
            Pdf,
            Word,
            Sheet,
            Slide,
            Markdown,
            Text,
            RichText,
            Table,
            Archive,
            Document,
            Other,
        };

        bool HasExtension(std::filesystem::path const& path,
            std::initializer_list<wchar_t const*> extensions)
        {
            std::wstring extension = path.extension().wstring();
            for (wchar_t& character : extension) {
                // Classify runs over every hit of every batch, and std::towlower is a locale
                // lookup per character.  An extension is ASCII in almost every real file name,
                // so that range is folded from two comparisons; above U+007F the Unicode fold
                // is kept, which is what decides a non-ASCII extension's family unchanged.
                character = character >= L'A' && character <= L'Z'
                    ? static_cast<wchar_t>(character + (L'a' - L'A'))
                    : (character < 0x80 ? character : static_cast<wchar_t>(std::towlower(character)));
            }
            for (wchar_t const* candidate : extensions) {
                if (extension == candidate) {
                    return true;
                }
            }
            return false;
        }

        // The backend's video table (ps_media::video::is_video_ext).  One
        // list feeds both the row glyph and the preview decision, so a video
        // the ingest plane can sample a keyframe from is never a row that
        // refuses to ask for that keyframe.
        bool HasVideoExtensionPath(std::filesystem::path const& path)
        {
            return HasExtension(path, { L".mp4", L".m4v", L".mkv", L".mov", L".avi", L".webm",
                L".flv", L".wmv", L".mpg", L".mpeg", L".ts", L".m2ts" });
        }

        // Must stay identical to insights::IsDirectoryHit: the row glyph, the chip colour and the
        // inspector's type name all read this one rule, and the launcher's type label reads the
        // other.  LogicProbe asserts the two implementations agree on one shared corpus, so a
        // change made in only one of them is caught by a test instead of by two disagreeing rows.
        bool LooksLikeFolder(std::wstring const& kind, std::wstring const& path)
        {
            if (kind == L"folder") {
                return true;
            }
            return !path.empty() && (path.back() == L'\\' || path.back() == L'/');
        }

        Family Classify(std::wstring const& kind, std::wstring const& path)
        {
            // A folder outranks every extension rule: "C:\foo\v1.0\" must not be classified by
            // the ".0" its name happens to carry, and a plain file named "folder.d" inside a
            // directory is not a folder because its path does not end with a separator.
            if (LooksLikeFolder(kind, path)) {
                return Family::Folder;
            }
            if (kind == L"note") {
                return Family::Note;
            }
            if (kind == L"bookmark") {
                return Family::Bookmark;
            }
            if (kind == L"schedule") {
                return Family::Schedule;
            }
            if (kind == L"collection") {
                return Family::Collection;
            }
            const std::filesystem::path filePath{ path };
            if (HasImageExtension(path)) {
                return Family::Image;
            }
            if (HasVideoExtensionPath(filePath)) {
                return Family::Video;
            }
            if (HasExtension(filePath, { L".mp3", L".flac", L".m4a", L".wav", L".aac", L".ogg" })) {
                return Family::Audio;
            }
            if (HasExtension(filePath, { L".pdf" })) {
                return Family::Pdf;
            }
            if (HasExtension(filePath, { L".doc", L".docx" })) {
                return Family::Word;
            }
            if (HasExtension(filePath, { L".xls", L".xlsx" })) {
                return Family::Sheet;
            }
            if (HasExtension(filePath, { L".ppt", L".pptx" })) {
                return Family::Slide;
            }
            if (HasExtension(filePath, { L".md" })) {
                return Family::Markdown;
            }
            if (HasExtension(filePath, { L".txt" })) {
                return Family::Text;
            }
            if (HasExtension(filePath, { L".rtf" })) {
                return Family::RichText;
            }
            if (HasExtension(filePath, { L".csv" })) {
                return Family::Table;
            }
            if (HasExtension(filePath, { L".zip", L".7z", L".rar", L".tar", L".gz" })) {
                return Family::Archive;
            }
            if (HasExtension(filePath, { L".doc", L".docx", L".txt", L".md", L".pdf", L".xlsx",
                    L".pptx" })) {
                return Family::Document;
            }
            return Family::Other;
        }
    }

    bool HasImageExtension(std::wstring const& path)
    {
        // The set the ingest pipeline is willing to render a preview from.  It is deliberately wider
        // than any single codec: a picture the decoder refuses simply falls back to the evidence
        // text, while a picture this table misses would never even be asked for.
        return HasExtension(std::filesystem::path{ path }, { L".png", L".jpg", L".jpeg", L".webp",
            L".bmp", L".gif", L".svg", L".heic", L".tif", L".tiff" });
    }

    bool HasVideoExtension(std::wstring const& path)
    {
        // Video previews are a cached first keyframe, never a source decode:
        // the GUI only asks for a bitmap the ingest plane already stored.
        return HasVideoExtensionPath(std::filesystem::path{ path });
    }

    bool IsPdfPath(std::wstring const& path)
    {
        // Same table the glyph reads, so a row that says "PDF" is exactly a row the inspector
        // will let the page rasteriser open.
        return HasExtension(std::filesystem::path{ path }, { L".pdf" });
    }

    wchar_t const* ResultGlyph(std::wstring const& kind, std::wstring const& path)
    {
        switch (Classify(kind, path)) {
        case Family::Note: return L"\uE70B";
        case Family::Bookmark: return L"\uE734";
        case Family::Schedule: return L"\uE787";
        case Family::Collection: return L"\uE8FD";
        case Family::Folder: return L"\uE8D5";
        case Family::Image: return L"\uE722";
        case Family::Video: return L"\uE714";
        case Family::Audio: return L"\uE8D6";
        case Family::Pdf:
        case Family::Word:
        case Family::Sheet:
        case Family::Slide:
        case Family::Markdown:
        case Family::Text:
        case Family::RichText:
        case Family::Table:
        case Family::Document: return L"\uE8A5";
        case Family::Archive:
        case Family::Other: return L"\uE8B7";
        }
        return L"\uE8B7";
    }

    std::uint32_t ResultGlyphTint(std::wstring const& kind, std::wstring const& path)
    {
        switch (Classify(kind, path)) {
        // Sampled off the chip column in windows_11_风格项目文件搜索界面.png so the launcher
        // reads the same at a glance as the only appearance authority.
        case Family::Pdf: return 0x00E13B2E;
        case Family::Word: return 0x002B6CD9;
        case Family::RichText: return 0x002B6CD9;
        case Family::Document: return 0x002B6CD9;
        case Family::Collection: return 0x002B6CD9;
        case Family::Sheet: return 0x000E7A47;
        case Family::Table: return 0x000E7A47;
        case Family::Slide: return 0x00E05A1E;
        case Family::Markdown: return 0x006F59FC;
        case Family::Note: return 0x006F59FC;
        case Family::Text: return 0x008B85FD;
        case Family::Image: return 0x0059A5FD;
        case Family::Video: return 0x006D60FD;
        case Family::Audio: return 0x000E8A8A;
        case Family::Archive: return 0x00C8A000;
        case Family::Bookmark: return 0x00C8862B;
        case Family::Schedule: return 0x00E13B2E;
        case Family::Folder: return 0x008A8886;
        case Family::Other: return 0x008A8886;
        }
        return 0x008A8886;
    }

    wchar_t const* ResultTypeName(std::wstring const& kind, std::wstring const& path)
    {
        switch (Classify(kind, path)) {
        // The names follow the Windows shell vocabulary the mockup uses, so the inspector reads
        // like Explorer properties instead of leaking the internal kind string.
        case Family::Pdf: return L"PDF 文档";
        case Family::Word: return L"Microsoft Word 文档";
        case Family::RichText: return L"富文本文档";
        case Family::Document: return L"文档";
        case Family::Collection: return L"集合";
        case Family::Sheet: return L"Microsoft Excel 表格";
        case Family::Table: return L"表格";
        case Family::Slide: return L"Microsoft PowerPoint 演示文稿";
        case Family::Markdown: return L"Markdown 文档";
        case Family::Note: return L"笔记";
        case Family::Text: return L"文本文件";
        case Family::Image: return L"图片";
        case Family::Video: return L"视频";
        case Family::Audio: return L"音频";
        case Family::Archive: return L"压缩包";
        case Family::Bookmark: return L"书签";
        case Family::Schedule: return L"日程";
        case Family::Folder: return L"文件夹";
        case Family::Other: return L"文件";
        }
        return L"文件";
    }
}
