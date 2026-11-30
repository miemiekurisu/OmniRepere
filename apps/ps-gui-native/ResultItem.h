#pragma once
#include "ResultItem.g.h"
#include <winrt/Microsoft.UI.Xaml.Media.h>

namespace winrt::OmniRepere::implementation
{
    struct ResultItem : ResultItemT<ResultItem>
    {
        ResultItem() = default;

        std::int64_t ObjectId() const noexcept { return objectId; }
        void ObjectId(std::int64_t value) { objectId = value; }
        winrt::hstring Glyph() const noexcept { return glyph; }
        void Glyph(winrt::hstring const& value);
        winrt::hstring Title() const noexcept { return title; }
        void Title(winrt::hstring const& value);
        // Derived from Title, Location and DuplicateCount (see the .cpp).  Read-only on
        // purpose: the container style binds AutomationProperties.Name to this, and a row that
        // recycles into a different item gets a different name without the window touching it.
        winrt::hstring AutomationName() const;
        winrt::hstring Evidence() const noexcept { return evidence; }
        void Evidence(winrt::hstring const& value);
        winrt::hstring Location() const noexcept { return location; }
        void Location(winrt::hstring const& value);
        winrt::hstring Metadata() const noexcept { return metadata; }
        void Metadata(winrt::hstring const& value);
        winrt::hstring Path() const noexcept { return path; }
        void Path(winrt::hstring const& value);
        winrt::hstring DuplicateBadge() const noexcept { return duplicateBadge; }
        void DuplicateBadge(winrt::hstring const& value);
        winrt::hstring SimilarBadge() const noexcept { return similarBadge; }
        void SimilarBadge(winrt::hstring const& value);
        winrt::hstring ChevronGlyph() const noexcept { return chevronGlyph; }
        void ChevronGlyph(winrt::hstring const& value);
        winrt::hstring MediaHint() const noexcept { return mediaHint; }
        void MediaHint(winrt::hstring const& value);
        winrt::hstring OfflineBadge() const noexcept { return offlineBadge; }
        void OfflineBadge(winrt::hstring const& value);
        std::uint32_t DuplicateCount() const noexcept { return duplicateCount; }
        void DuplicateCount(std::uint32_t value);
        bool Expanded() const noexcept { return expanded; }
        void Expanded(bool value);
        bool PinnedExpanded() const noexcept { return pinnedExpanded; }
        void PinnedExpanded(bool value);
        // Exact and near-duplicate members share one group, so one chevron owns it regardless of
        // which kinds it holds.  The badge visibilities still describe only their own text.
        Microsoft::UI::Xaml::Visibility GroupVisibility() const noexcept { return groupVisibility; }
        void GroupVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility EvidenceVisibility() const noexcept { return evidenceVisibility; }
        void EvidenceVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility MetadataVisibility() const noexcept { return metadataVisibility; }
        void MetadataVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility DuplicateVisibility() const noexcept { return duplicateVisibility; }
        void DuplicateVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility SimilarVisibility() const noexcept { return similarVisibility; }
        void SimilarVisibility(Microsoft::UI::Xaml::Visibility value);
        // Only the overflow line turns this on; every other row keeps it collapsed.
        Microsoft::UI::Xaml::Visibility OverflowActionVisibility() const noexcept
        {
            return overflowActionVisibility;
        }
        void OverflowActionVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility MediaHintVisibility() const noexcept { return mediaHintVisibility; }
        void MediaHintVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility OfflineVisibility() const noexcept { return offlineVisibility; }
        void OfflineVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Media::SolidColorBrush Tint() const noexcept { return tint; }
        void Tint(Microsoft::UI::Xaml::Media::SolidColorBrush const& value);
        Microsoft::UI::Xaml::Media::ImageSource Icon() const noexcept { return icon; }
        void Icon(Microsoft::UI::Xaml::Media::ImageSource const& value);
        Microsoft::UI::Xaml::Visibility ShellIconVisibility() const noexcept
        {
            return shellIconVisibility;
        }
        void ShellIconVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility ChipVisibility() const noexcept { return chipVisibility; }
        void ChipVisibility(Microsoft::UI::Xaml::Visibility value);
        // Mockup 02 divides consecutive rows only, so a row that has no position in a batch yet
        // shows no line.  The render pass owns the position and is the only thing that turns it on.
        Microsoft::UI::Xaml::Visibility RowDividerVisibility() const noexcept
        {
            return rowDividerVisibility;
        }
        void RowDividerVisibility(Microsoft::UI::Xaml::Visibility value);
        // Guide 7.2: the copies are rows of the same list, so the tree connector that says "these
        // belong to the row above" is per-row state like the divider, not a second row body.  A row
        // that has never been placed in a group draws nothing.
        Microsoft::UI::Xaml::Visibility TreeConnectorVisibility() const noexcept
        {
            return treeConnectorVisibility;
        }
        void TreeConnectorVisibility(Microsoft::UI::Xaml::Visibility value);
        // The extent depends on the row below, so it is a per-row margin the expansion pass
        // computes: edge to edge of the row box, or to the centre of it for the last copy.
        Microsoft::UI::Xaml::Thickness TreeStemMargin() const noexcept { return treeStemMargin; }
        void TreeStemMargin(Microsoft::UI::Xaml::Thickness const& value);
        winrt::hstring KindText() const noexcept { return kindText; }
        void KindText(winrt::hstring const& value);
        winrt::hstring ModifiedText() const noexcept { return modifiedText; }
        void ModifiedText(winrt::hstring const& value);
        winrt::hstring SizeText() const noexcept { return sizeText; }
        void SizeText(winrt::hstring const& value);
        winrt::hstring SourceText() const noexcept { return sourceText; }
        void SourceText(winrt::hstring const& value);
        winrt::hstring PathText() const noexcept { return pathText; }
        void PathText(winrt::hstring const& value);
        double NameColumnWidth() const noexcept { return nameColumnWidth; }
        void NameColumnWidth(double value);
        std::int32_t KindColumnIndex() const noexcept { return kindColumnIndex; }
        void KindColumnIndex(std::int32_t value);
        double KindColumnWidth() const noexcept { return kindColumnWidth; }
        void KindColumnWidth(double value);
        std::int32_t PathColumnIndex() const noexcept { return pathColumnIndex; }
        void PathColumnIndex(std::int32_t value);
        double PathColumnWidth() const noexcept { return pathColumnWidth; }
        void PathColumnWidth(double value);
        std::int32_t ModifiedColumnIndex() const noexcept { return modifiedColumnIndex; }
        void ModifiedColumnIndex(std::int32_t value);
        double ModifiedColumnWidth() const noexcept { return modifiedColumnWidth; }
        void ModifiedColumnWidth(double value);
        std::int32_t SizeColumnIndex() const noexcept { return sizeColumnIndex; }
        void SizeColumnIndex(std::int32_t value);
        double SizeColumnWidth() const noexcept { return sizeColumnWidth; }
        void SizeColumnWidth(double value);
        std::int32_t SourceColumnIndex() const noexcept { return sourceColumnIndex; }
        void SourceColumnIndex(std::int32_t value);
        double SourceColumnWidth() const noexcept { return sourceColumnWidth; }
        void SourceColumnWidth(double value);
        std::int32_t DuplicateColumnIndex() const noexcept { return duplicateColumnIndex; }
        void DuplicateColumnIndex(std::int32_t value);
        double DuplicateColumnWidth() const noexcept { return duplicateColumnWidth; }
        void DuplicateColumnWidth(double value);
        Microsoft::UI::Xaml::Visibility RowListVisibility() const noexcept { return rowListVisibility; }
        void RowListVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Visibility RowDetailsVisibility() const noexcept { return rowDetailsVisibility; }
        void RowDetailsVisibility(Microsoft::UI::Xaml::Visibility value);
        Microsoft::UI::Xaml::Thickness GroupPadding() const noexcept { return groupPadding; }
        void GroupPadding(Microsoft::UI::Xaml::Thickness const& value);
        Microsoft::UI::Xaml::Thickness RowListPadding() const noexcept { return rowListPadding; }
        void RowListPadding(Microsoft::UI::Xaml::Thickness const& value);
        Microsoft::UI::Xaml::Thickness RowDetailsPadding() const noexcept { return rowDetailsPadding; }
        void RowDetailsPadding(Microsoft::UI::Xaml::Thickness const& value);
        winrt::hstring GroupLabel() const noexcept { return groupLabel; }
        void GroupLabel(winrt::hstring const& value);
        winrt::hstring GroupToken() const noexcept { return groupToken; }
        void GroupToken(winrt::hstring const& value);
        winrt::hstring GroupChevronGlyph() const noexcept { return groupChevronGlyph; }
        void GroupChevronGlyph(winrt::hstring const& value);
        Microsoft::UI::Xaml::Visibility GroupHeaderVisibility() const noexcept { return groupHeaderVisibility; }
        void GroupHeaderVisibility(Microsoft::UI::Xaml::Visibility value);
        winrt::event_token PropertyChanged(Microsoft::UI::Xaml::Data::PropertyChangedEventHandler const& handler);
        void PropertyChanged(winrt::event_token const& token) noexcept;

    private:
        void Raise(winrt::param::hstring const& name);
        // Every presentation setter compares before it writes.  The render pass writes the whole
        // set of row values on every batch it receives -- including the batch that changed nothing
        // about this row -- and the row template carries one classic binding per value, so an
        // unchanged write used to cost one layout invalidation per value per row per keystroke.
        // Returns whether the value actually moved, which is what lets the setter skip the
        // notification; a value that is its own opposite (NaN) simply always notifies.
        template <typename T>
        bool Assign(T& field, T const& value)
        {
            if (field == value) {
                return false;
            }
            field = value;
            return true;
        }

        std::int64_t objectId{};
        winrt::hstring glyph{ L"\uE8A5" };
        winrt::hstring title;
        winrt::hstring evidence;
        winrt::hstring location;
        winrt::hstring metadata;
        winrt::hstring path;
        winrt::hstring duplicateBadge;
        winrt::hstring similarBadge;
        winrt::hstring chevronGlyph{ L"\uE970" };
        winrt::hstring mediaHint;
        std::uint32_t duplicateCount{};
        bool expanded = false;
        bool pinnedExpanded = false;
        Microsoft::UI::Xaml::Visibility groupVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        // §9.3: the evidence slot stays Visible-but-empty so a late snippet never
        // changes an already rendered row height. Microsoft.UI.Xaml.Visibility has no
        // Hidden member, so the layout box comes from Visible + empty text plus the
        // MinHeight the row template puts on the evidence TextBlock.
        Microsoft::UI::Xaml::Visibility evidenceVisibility = Microsoft::UI::Xaml::Visibility::Visible;
        Microsoft::UI::Xaml::Visibility metadataVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility duplicateVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility similarVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility overflowActionVisibility =
            Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility mediaHintVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility offlineVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Media::SolidColorBrush tint{ nullptr };
        // Doc 57.3.  A row is born on the chip because the shell answer arrives asynchronously off
        // the UI thread; the two visibilities are only ever written as a pair, so exactly one
        // leading icon is on screen at any moment and a refusal can never blank the icon column.
        Microsoft::UI::Xaml::Media::ImageSource icon{ nullptr };
        Microsoft::UI::Xaml::Visibility shellIconVisibility =
            Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility chipVisibility =
            Microsoft::UI::Xaml::Visibility::Visible;
        Microsoft::UI::Xaml::Visibility rowDividerVisibility =
            Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Visibility treeConnectorVisibility =
            Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Thickness treeStemMargin =
            Microsoft::UI::Xaml::ThicknessHelper::FromLengths(16, -7, 0, -7);
        // §35: the offline card badge keeps the literal token "Offline".
        winrt::hstring offlineBadge{ L"Offline" };
        // Doc 57.2: the Details/Table cells.  Empty text and a zero width are the collapsed shape,
        // so a row that was never laid out for the table shows nothing; the slot defaults name the
        // canonical column order, which is what an unset row would render as anyway.
        winrt::hstring kindText;
        winrt::hstring pathText;
        double nameColumnWidth{};
        winrt::hstring modifiedText;
        winrt::hstring sizeText;
        winrt::hstring sourceText;
        std::int32_t kindColumnIndex = 1;
        double kindColumnWidth{};
        std::int32_t pathColumnIndex = 2;
        double pathColumnWidth{};
        std::int32_t modifiedColumnIndex = 3;
        double modifiedColumnWidth{};
        std::int32_t sizeColumnIndex = 4;
        double sizeColumnWidth{};
        std::int32_t sourceColumnIndex = 5;
        double sourceColumnWidth{};
        std::int32_t duplicateColumnIndex = 6;
        double duplicateColumnWidth{};
        // Doc 57.2: a row that was never laid out keeps the list shape, which is the view the
        // window opens with, so an unlaid-out row is visually identical to the old build.
        Microsoft::UI::Xaml::Visibility rowListVisibility = Microsoft::UI::Xaml::Visibility::Visible;
        Microsoft::UI::Xaml::Visibility rowDetailsVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        Microsoft::UI::Xaml::Thickness groupPadding = Microsoft::UI::Xaml::ThicknessHelper::FromLengths(4, 5, 4, 5);
        Microsoft::UI::Xaml::Thickness rowListPadding = Microsoft::UI::Xaml::ThicknessHelper::FromLengths(0, 7, 0, 7);
        Microsoft::UI::Xaml::Thickness rowDetailsPadding = Microsoft::UI::Xaml::ThicknessHelper::FromLengths(0, 4, 0, 4);
        // Doc 58: an item that was never told it is a header renders a row, which is what every
        // row in the window is until a grouping mode is chosen.
        winrt::hstring groupLabel;
        winrt::hstring groupToken;
        winrt::hstring groupChevronGlyph{ L"\uE970" };
        Microsoft::UI::Xaml::Visibility groupHeaderVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        winrt::event<Microsoft::UI::Xaml::Data::PropertyChangedEventHandler> propertyChanged;
    };
}

namespace winrt::OmniRepere::factory_implementation
{
    struct ResultItem : winrt::implements<ResultItem, winrt::Windows::Foundation::IActivationFactory>
    {
        winrt::hstring GetRuntimeClassName() const
        {
            return L"OmniRepere.ResultItem";
        }

        winrt::Windows::Foundation::IInspectable ActivateInstance() const
        {
            return winrt::make<implementation::ResultItem>();
        }
    };
}
