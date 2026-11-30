#include "pch.h"
#include "ResultItem.h"
#include "ResultItem.g.cpp"
#include "insights/DuplicatePresentation.h"

namespace winrt::OmniRepere::implementation
{
    void ResultItem::Glyph(winrt::hstring const& value)
    {
        if (!Assign(glyph, value)) {
            return;
        }
        Raise(L"Glyph");
    }

    void ResultItem::Title(winrt::hstring const& value)
    {
        if (!Assign(title, value)) {
            return;
        }
        Raise(L"Title");
        Raise(L"AutomationName");
    }

    // One row, one sentence: what it is, where it is, and -- for a content group -- how many
    // physical locations the row stands for.  Same wording as the badge and the expansion tail
    // because it comes from the same helper, and it names locations rather than copies since
    // the row itself is one of them.
    winrt::hstring ResultItem::AutomationName() const
    {
        std::wstring name{ title.c_str() };
        if (name.empty())
        {
            return winrt::hstring{};
        }
        const std::wstring locationText{ location.c_str() };
        if (!locationText.empty())
        {
            name += L" \xB7 " + locationText;
        }
        if (const std::wstring group = omni::insights::duplicates::SummarizeLocations(duplicateCount);
            !group.empty())
        {
            name += L" \xB7 " + group;
        }
        return winrt::hstring{ name };
    }

    void ResultItem::Evidence(winrt::hstring const& value)
    {
        if (!Assign(evidence, value)) {
            return;
        }
        Raise(L"Evidence");
    }

    void ResultItem::Location(winrt::hstring const& value)
    {
        if (!Assign(location, value)) {
            return;
        }
        Raise(L"Location");
        Raise(L"AutomationName");
    }

    void ResultItem::Metadata(winrt::hstring const& value)
    {
        if (!Assign(metadata, value)) {
            return;
        }
        Raise(L"Metadata");
    }

    void ResultItem::Path(winrt::hstring const& value)
    {
        if (!Assign(path, value)) {
            return;
        }
        Raise(L"Path");
    }

    void ResultItem::Expanded(bool value)
    {
        if (!Assign(expanded, value)) {
            return;
        }
        Raise(L"Expanded");
    }

    void ResultItem::PinnedExpanded(bool value)
    {
        if (!Assign(pinnedExpanded, value)) {
            return;
        }
        Raise(L"PinnedExpanded");
    }

    void ResultItem::DuplicateBadge(winrt::hstring const& value)
    {
        if (!Assign(duplicateBadge, value)) {
            return;
        }
        Raise(L"DuplicateBadge");
    }

    void ResultItem::SimilarBadge(winrt::hstring const& value)
    {
        if (!Assign(similarBadge, value)) {
            return;
        }
        Raise(L"SimilarBadge");
    }

    void ResultItem::ChevronGlyph(winrt::hstring const& value)
    {
        if (!Assign(chevronGlyph, value)) {
            return;
        }
        Raise(L"ChevronGlyph");
    }

    void ResultItem::MediaHint(winrt::hstring const& value)
    {
        if (!Assign(mediaHint, value)) {
            return;
        }
        Raise(L"MediaHint");
    }

    void ResultItem::KindText(winrt::hstring const& value)
    {
        if (!Assign(kindText, value)) {
            return;
        }
        Raise(L"KindText");
    }

    void ResultItem::ModifiedText(winrt::hstring const& value)
    {
        if (!Assign(modifiedText, value)) {
            return;
        }
        Raise(L"ModifiedText");
    }

    void ResultItem::SizeText(winrt::hstring const& value)
    {
        if (!Assign(sizeText, value)) {
            return;
        }
        Raise(L"SizeText");
    }

    void ResultItem::SourceText(winrt::hstring const& value)
    {
        if (!Assign(sourceText, value)) {
            return;
        }
        Raise(L"SourceText");
    }

    void ResultItem::PathText(winrt::hstring const& value)
    {
        if (!Assign(pathText, value)) {
            return;
        }
        Raise(L"PathText");
    }

    void ResultItem::NameColumnWidth(double value)
    {
        if (!Assign(nameColumnWidth, value)) {
            return;
        }
        Raise(L"NameColumnWidth");
    }

    void ResultItem::KindColumnIndex(std::int32_t value)
    {
        if (!Assign(kindColumnIndex, value)) {
            return;
        }
        Raise(L"KindColumnIndex");
    }

    void ResultItem::KindColumnWidth(double value)
    {
        if (!Assign(kindColumnWidth, value)) {
            return;
        }
        Raise(L"KindColumnWidth");
    }

    void ResultItem::PathColumnIndex(std::int32_t value)
    {
        if (!Assign(pathColumnIndex, value)) {
            return;
        }
        Raise(L"PathColumnIndex");
    }

    void ResultItem::PathColumnWidth(double value)
    {
        if (!Assign(pathColumnWidth, value)) {
            return;
        }
        Raise(L"PathColumnWidth");
    }

    void ResultItem::ModifiedColumnIndex(std::int32_t value)
    {
        if (!Assign(modifiedColumnIndex, value)) {
            return;
        }
        Raise(L"ModifiedColumnIndex");
    }

    void ResultItem::ModifiedColumnWidth(double value)
    {
        if (!Assign(modifiedColumnWidth, value)) {
            return;
        }
        Raise(L"ModifiedColumnWidth");
    }

    void ResultItem::SizeColumnIndex(std::int32_t value)
    {
        if (!Assign(sizeColumnIndex, value)) {
            return;
        }
        Raise(L"SizeColumnIndex");
    }

    void ResultItem::SizeColumnWidth(double value)
    {
        if (!Assign(sizeColumnWidth, value)) {
            return;
        }
        Raise(L"SizeColumnWidth");
    }

    void ResultItem::SourceColumnIndex(std::int32_t value)
    {
        if (!Assign(sourceColumnIndex, value)) {
            return;
        }
        Raise(L"SourceColumnIndex");
    }

    void ResultItem::SourceColumnWidth(double value)
    {
        if (!Assign(sourceColumnWidth, value)) {
            return;
        }
        Raise(L"SourceColumnWidth");
    }

    void ResultItem::DuplicateColumnIndex(std::int32_t value)
    {
        if (!Assign(duplicateColumnIndex, value)) {
            return;
        }
        Raise(L"DuplicateColumnIndex");
    }

    void ResultItem::DuplicateColumnWidth(double value)
    {
        if (!Assign(duplicateColumnWidth, value)) {
            return;
        }
        Raise(L"DuplicateColumnWidth");
    }

    void ResultItem::RowListVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(rowListVisibility, value)) {
            return;
        }
        Raise(L"RowListVisibility");
    }

    void ResultItem::RowDetailsVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(rowDetailsVisibility, value)) {
            return;
        }
        Raise(L"RowDetailsVisibility");
    }

    void ResultItem::GroupPadding(Microsoft::UI::Xaml::Thickness const& value)
    {
        groupPadding = value;
        Raise(L"GroupPadding");
    }

    void ResultItem::RowListPadding(Microsoft::UI::Xaml::Thickness const& value)
    {
        rowListPadding = value;
        Raise(L"RowListPadding");
    }

    void ResultItem::RowDetailsPadding(Microsoft::UI::Xaml::Thickness const& value)
    {
        rowDetailsPadding = value;
        Raise(L"RowDetailsPadding");
    }

    void ResultItem::GroupLabel(winrt::hstring const& value)
    {
        if (!Assign(groupLabel, value)) {
            return;
        }
        Raise(L"GroupLabel");
    }

    void ResultItem::GroupToken(winrt::hstring const& value)
    {
        if (!Assign(groupToken, value)) {
            return;
        }
        Raise(L"GroupToken");
    }

    void ResultItem::GroupChevronGlyph(winrt::hstring const& value)
    {
        if (!Assign(groupChevronGlyph, value)) {
            return;
        }
        Raise(L"GroupChevronGlyph");
    }

    void ResultItem::GroupHeaderVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(groupHeaderVisibility, value)) {
            return;
        }
        Raise(L"GroupHeaderVisibility");
    }

    void ResultItem::DuplicateCount(std::uint32_t value)
    {
        if (!Assign(duplicateCount, value)) {
            return;
        }
        Raise(L"DuplicateCount");
        Raise(L"AutomationName");
    }

    void ResultItem::GroupVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(groupVisibility, value)) {
            return;
        }
        Raise(L"GroupVisibility");
    }

    void ResultItem::DuplicateVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(duplicateVisibility, value)) {
            return;
        }
        Raise(L"DuplicateVisibility");
    }

    void ResultItem::SimilarVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(similarVisibility, value)) {
            return;
        }
        Raise(L"SimilarVisibility");
    }

    void ResultItem::OverflowActionVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(overflowActionVisibility, value)) {
            return;
        }
        Raise(L"OverflowActionVisibility");
    }

    void ResultItem::MediaHintVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(mediaHintVisibility, value)) {
            return;
        }
        Raise(L"MediaHintVisibility");
    }

    void ResultItem::OfflineVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(offlineVisibility, value)) {
            return;
        }
        Raise(L"OfflineVisibility");
    }

    void ResultItem::Tint(Microsoft::UI::Xaml::Media::SolidColorBrush const& value)
    {
        if (!Assign(tint, value)) {
            return;
        }
        Raise(L"Tint");
    }

    void ResultItem::Icon(Microsoft::UI::Xaml::Media::ImageSource const& value)
    {
        if (!Assign(icon, value)) {
            return;
        }
        Raise(L"Icon");
    }

    void ResultItem::ShellIconVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(shellIconVisibility, value)) {
            return;
        }
        Raise(L"ShellIconVisibility");
    }

    void ResultItem::ChipVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(chipVisibility, value)) {
            return;
        }
        Raise(L"ChipVisibility");
    }

    void ResultItem::RowDividerVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(rowDividerVisibility, value)) {
            return;
        }
        Raise(L"RowDividerVisibility");
    }

    void ResultItem::TreeConnectorVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(treeConnectorVisibility, value)) {
            return;
        }
        Raise(L"TreeConnectorVisibility");
    }

    void ResultItem::TreeStemMargin(Microsoft::UI::Xaml::Thickness const& value)
    {
        treeStemMargin = value;
        Raise(L"TreeStemMargin");
    }

    void ResultItem::OfflineBadge(winrt::hstring const& value)
    {
        if (!Assign(offlineBadge, value)) {
            return;
        }
        Raise(L"OfflineBadge");
    }

    void ResultItem::EvidenceVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(evidenceVisibility, value)) {
            return;
        }
        Raise(L"EvidenceVisibility");
    }

    void ResultItem::MetadataVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        if (!Assign(metadataVisibility, value)) {
            return;
        }
        Raise(L"MetadataVisibility");
    }

    winrt::event_token ResultItem::PropertyChanged(Microsoft::UI::Xaml::Data::PropertyChangedEventHandler const& handler)
    {
        return propertyChanged.add(handler);
    }

    void ResultItem::PropertyChanged(winrt::event_token const& token) noexcept
    {
        propertyChanged.remove(token);
    }

    void ResultItem::Raise(winrt::param::hstring const& name)
    {
        propertyChanged(*this, Microsoft::UI::Xaml::Data::PropertyChangedEventArgs{name});
    }
}
