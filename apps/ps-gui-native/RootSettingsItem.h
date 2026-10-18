#pragma once
#include "RootSettingsItem.g.h"

namespace winrt::OmniRepere::implementation
{
    struct RootSettingsItem : RootSettingsItemT<RootSettingsItem>
    {
        RootSettingsItem() = default;

        std::int64_t RootId() const noexcept { return rootId; }
        void RootId(std::int64_t value) noexcept { rootId = value; }
        winrt::hstring Label() const noexcept { return label; }
        void Label(winrt::hstring const& value) noexcept { label = value; }
        winrt::hstring Path() const noexcept { return path; }
        void Path(winrt::hstring const& value) noexcept { path = value; }
        winrt::hstring Status() const noexcept { return status; }
        void Status(winrt::hstring const& value) noexcept { status = value; }
        bool Enabled() const noexcept { return enabled; }
        void Enabled(bool value) noexcept { enabled = value; }

    private:
        std::int64_t rootId{};
        winrt::hstring label;
        winrt::hstring path;
        winrt::hstring status;
        bool enabled{};
    };
}

namespace winrt::OmniRepere::factory_implementation
{
    struct RootSettingsItem : winrt::implements<RootSettingsItem, winrt::Windows::Foundation::IActivationFactory>
    {
        winrt::hstring GetRuntimeClassName() const
        {
            return L"OmniRepere.RootSettingsItem";
        }

        winrt::Windows::Foundation::IInspectable ActivateInstance() const
        {
            return winrt::make<implementation::RootSettingsItem>();
        }
    };
}
