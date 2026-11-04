#pragma once
#include "App.xaml.g.h"

namespace winrt::OmniRepere::implementation
{
    struct App : AppT<App>
    {
        App();
        void OnLaunched(Microsoft::UI::Xaml::LaunchActivatedEventArgs const&);
        void OnUnhandledException(winrt::Windows::Foundation::IInspectable const& sender,
            Microsoft::UI::Xaml::UnhandledExceptionEventArgs const& args);
    private:
        Microsoft::UI::Xaml::Window window{ nullptr };
        winrt::event_token unhandledExceptionToken{};
    };
}
