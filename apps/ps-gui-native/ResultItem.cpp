#include "pch.h"
#include "ResultItem.h"
#include "ResultItem.g.cpp"
#include "insights/DuplicatePresentation.h"

namespace winrt::OmniRepere::implementation
{
    void ResultItem::Glyph(winrt::hstring const& value)
    {
        glyph = value;
        Raise(L"Glyph");
    }

    void ResultItem::Title(winrt::hstring const& value)
    {
        title = value;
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
        evidence = value;
        Raise(L"Evidence");
    }

    void ResultItem::Location(winrt::hstring const& value)
    {
        location = value;
        Raise(L"Location");
        Raise(L"AutomationName");
    }

    void ResultItem::Metadata(winrt::hstring const& value)
    {
        metadata = value;
        Raise(L"Metadata");
    }

    void ResultItem::Path(winrt::hstring const& value)
    {
        path = value;
        Raise(L"Path");
    }

    void ResultItem::Expanded(bool value)
    {
        expanded = value;
        Raise(L"Expanded");
    }

    void ResultItem::PinnedExpanded(bool value)
    {
        pinnedExpanded = value;
        Raise(L"PinnedExpanded");
    }

    void ResultItem::DuplicateBadge(winrt::hstring const& value)
    {
        duplicateBadge = value;
        Raise(L"DuplicateBadge");
    }

    void ResultItem::ChevronGlyph(winrt::hstring const& value)
    {
        chevronGlyph = value;
        Raise(L"ChevronGlyph");
    }

    void ResultItem::MediaHint(winrt::hstring const& value)
    {
        mediaHint = value;
        Raise(L"MediaHint");
    }

    void ResultItem::KindText(winrt::hstring const& value)
    {
        kindText = value;
        Raise(L"KindText");
    }

    void ResultItem::ModifiedText(winrt::hstring const& value)
    {
        modifiedText = value;
        Raise(L"ModifiedText");
    }

    void ResultItem::SizeText(winrt::hstring const& value)
    {
        sizeText = value;
        Raise(L"SizeText");
    }

    void ResultItem::SourceText(winrt::hstring const& value)
    {
        sourceText = value;
        Raise(L"SourceText");
    }

    void ResultItem::PathText(winrt::hstring const& value)
    {
        pathText = value;
        Raise(L"PathText");
    }

    void ResultItem::NameColumnWidth(double value)
    {
        nameColumnWidth = value;
        Raise(L"NameColumnWidth");
    }

    void ResultItem::KindColumnIndex(std::int32_t value)
    {
        kindColumnIndex = value;
        Raise(L"KindColumnIndex");
    }

    void ResultItem::KindColumnWidth(double value)
    {
        kindColumnWidth = value;
        Raise(L"KindColumnWidth");
    }

    void ResultItem::PathColumnIndex(std::int32_t value)
    {
        pathColumnIndex = value;
        Raise(L"PathColumnIndex");
    }

    void ResultItem::PathColumnWidth(double value)
    {
        pathColumnWidth = value;
        Raise(L"PathColumnWidth");
    }

    void ResultItem::ModifiedColumnIndex(std::int32_t value)
    {
        modifiedColumnIndex = value;
        Raise(L"ModifiedColumnIndex");
    }

    void ResultItem::ModifiedColumnWidth(double value)
    {
        modifiedColumnWidth = value;
        Raise(L"ModifiedColumnWidth");
    }

    void ResultItem::SizeColumnIndex(std::int32_t value)
    {
        sizeColumnIndex = value;
        Raise(L"SizeColumnIndex");
    }

    void ResultItem::SizeColumnWidth(double value)
    {
        sizeColumnWidth = value;
        Raise(L"SizeColumnWidth");
    }

    void ResultItem::SourceColumnIndex(std::int32_t value)
    {
        sourceColumnIndex = value;
        Raise(L"SourceColumnIndex");
    }

    void ResultItem::SourceColumnWidth(double value)
    {
        sourceColumnWidth = value;
        Raise(L"SourceColumnWidth");
    }

    void ResultItem::DuplicateColumnIndex(std::int32_t value)
    {
        duplicateColumnIndex = value;
        Raise(L"DuplicateColumnIndex");
    }

    void ResultItem::DuplicateColumnWidth(double value)
    {
        duplicateColumnWidth = value;
        Raise(L"DuplicateColumnWidth");
    }

    void ResultItem::RowListVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        rowListVisibility = value;
        Raise(L"RowListVisibility");
    }

    void ResultItem::RowDetailsVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        rowDetailsVisibility = value;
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
        groupLabel = value;
        Raise(L"GroupLabel");
    }

    void ResultItem::GroupToken(winrt::hstring const& value)
    {
        groupToken = value;
        Raise(L"GroupToken");
    }

    void ResultItem::GroupChevronGlyph(winrt::hstring const& value)
    {
        groupChevronGlyph = value;
        Raise(L"GroupChevronGlyph");
    }

    void ResultItem::GroupHeaderVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        groupHeaderVisibility = value;
        Raise(L"GroupHeaderVisibility");
    }

    void ResultItem::DuplicateCount(std::uint32_t value)
    {
        duplicateCount = value;
        Raise(L"DuplicateCount");
        Raise(L"AutomationName");
    }

    void ResultItem::DuplicateVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        duplicateVisibility = value;
        Raise(L"DuplicateVisibility");
    }

    void ResultItem::MediaHintVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        mediaHintVisibility = value;
        Raise(L"MediaHintVisibility");
    }

    void ResultItem::OfflineVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        offlineVisibility = value;
        Raise(L"OfflineVisibility");
    }

    void ResultItem::Tint(Microsoft::UI::Xaml::Media::SolidColorBrush const& value)
    {
        tint = value;
        Raise(L"Tint");
    }

    void ResultItem::Icon(Microsoft::UI::Xaml::Media::ImageSource const& value)
    {
        icon = value;
        Raise(L"Icon");
    }

    void ResultItem::ShellIconVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        shellIconVisibility = value;
        Raise(L"ShellIconVisibility");
    }

    void ResultItem::ChipVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        chipVisibility = value;
        Raise(L"ChipVisibility");
    }

    void ResultItem::RowDividerVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        rowDividerVisibility = value;
        Raise(L"RowDividerVisibility");
    }

    void ResultItem::TreeConnectorVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        treeConnectorVisibility = value;
        Raise(L"TreeConnectorVisibility");
    }

    void ResultItem::TreeStemMargin(Microsoft::UI::Xaml::Thickness const& value)
    {
        treeStemMargin = value;
        Raise(L"TreeStemMargin");
    }

    void ResultItem::OfflineBadge(winrt::hstring const& value)
    {
        offlineBadge = value;
        Raise(L"OfflineBadge");
    }

    void ResultItem::EvidenceVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        evidenceVisibility = value;
        Raise(L"EvidenceVisibility");
    }

    void ResultItem::MetadataVisibility(Microsoft::UI::Xaml::Visibility value)
    {
        metadataVisibility = value;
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
