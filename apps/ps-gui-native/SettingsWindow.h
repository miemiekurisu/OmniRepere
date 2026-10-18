#pragma once
#include "SettingsWindow.g.h"

namespace winrt::OmniRepere::implementation
{
    struct SettingsWindow : SettingsWindowT<SettingsWindow>
    {
        SettingsWindow();
        ~SettingsWindow();

        void OnAddRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnNewRootKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnRefreshClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRemoveRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnToggleRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSaveExcludesClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnBrowseRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnBrowseExcludeClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHotkeyKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnSaveHotkeyClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnResetHotkeyClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSavePreferencesClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRootSelectionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnReconcileRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRescanRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnIndexModeChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnThemeChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnIncludeHiddenToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnGlobalIndexClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHistoryToggleToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHistoryRetentionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnClearHistoryClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnClearPreviewCacheClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnExportDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRebuildIndexClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void BeginLoad();
        winrt::event_token PreferencesChanged(winrt::Windows::Foundation::EventHandler<winrt::Windows::Foundation::IInspectable> const& handler);
        void PreferencesChanged(winrt::event_token const& token) noexcept;

    private:
        struct Implementation;
        std::unique_ptr<Implementation> implementation;
        friend struct SettingsSubmitHelper;

        void SubmitLoad();
        void SubmitAddRoot(std::wstring const& root, std::wstring const& label);
        void AddRootFromInput();
        void SubmitRemoveRoot(std::int64_t rootId);
        void SubmitToggleRoot(std::int64_t rootId, bool enabled);
        void SubmitExcludeRules(std::vector<std::wstring> const& directories);
        void SubmitSaveHotkey(std::wstring const& hotkey);
        void SubmitSavePreferences(std::wstring const& terminal, bool duplicateHoverExpand, int hoverDelayIndex,
            bool reducedMotion, bool fuzzy, bool semantic, bool previewDefault, bool previewRemember,
            int previewHoverDelayIndex, bool blurHide, bool invokeSelectAll);
        void SubmitSetIndexMode(int modeIndex);
        void SubmitSetAppearance(int themeIndex, int densityIndex);
        void SubmitSetIncludeHidden(bool includeHidden);
        void SubmitGlobalIndexing(bool pause);
        void SubmitRootMaintenance(std::int64_t rootId, bool rescan);
        void SubmitSetHistoryEnabled(bool enabled);
        void SubmitSetHistoryRetention(std::uint32_t retentionDays);
        void SubmitClearHistory();
        void SubmitClearPreviewCache();
        void SubmitDiagnostics();
        void SubmitRebuildIndex();
        bool ExportDiagnosticsText(std::wstring const& text, std::wstring const& folder,
            std::wstring& path, std::wstring& failure);
        std::int64_t SelectedRootId();
        void RenderRoots(std::vector<omni::ipc::RootInfo> const& roots);
        void RenderStatus(std::wstring const& status, bool isError);
        void SetBusy(bool busy);
        HWND OwnerHandle();
        bool PickFolderWithNativeDialog(HWND owner, std::wstring const& title, std::wstring& result,
            std::wstring& failure);

        winrt::event<winrt::Windows::Foundation::EventHandler<winrt::Windows::Foundation::IInspectable>> preferencesChanged;
    };
}

namespace winrt::OmniRepere::factory_implementation
{
    struct SettingsWindow : SettingsWindowT<SettingsWindow, implementation::SettingsWindow>
    {
    };
}
