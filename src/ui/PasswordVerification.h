#pragma once

#include <windows.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Security.Credentials.UI.h>
#include <string>

namespace tools3000::ui::password_auth {

using Availability = winrt::Windows::Security::Credentials::UI::UserConsentVerifierAvailability;
using Result = winrt::Windows::Security::Credentials::UI::UserConsentVerificationResult;

enum class State {
    Waiting, PromptAccount, Verified, NoDevice, NotConfigured, Policy, Busy,
    Cancelled, Exhausted, Failed, AccountFailed
};

constexpr State route(Availability status, bool rdp) noexcept {
    switch (status) {
    case Availability::Available: return State::Waiting;
    case Availability::DeviceNotPresent: return rdp ? State::PromptAccount : State::NoDevice;
    case Availability::NotConfiguredForUser: return State::NotConfigured;
    case Availability::DisabledByPolicy: return State::Policy;
    case Availability::DeviceBusy: return State::Busy;
    default: return State::Failed;
    }
}

constexpr State outcome(Result status, bool rdp) noexcept {
    switch (status) {
    case Result::Verified: return State::Verified;
    case Result::DeviceNotPresent: return rdp ? State::PromptAccount : State::NoDevice;
    case Result::NotConfiguredForUser: return State::NotConfigured;
    case Result::DisabledByPolicy: return State::Policy;
    case Result::DeviceBusy: return State::Busy;
    case Result::Canceled: return State::Cancelled;
    case Result::RetriesExhausted: return State::Exhausted;
    default: return State::Failed;
    }
}

class Verification final {
public:
    ~Verification() { cancel(); }
    void cancel() noexcept;
    State begin() noexcept;
    State poll(HWND owner, const std::wstring& prompt) noexcept;
    State verifyAccount(HWND owner, const std::wstring& prompt) noexcept;
    HRESULT error() const noexcept { return error_; }
private:
    winrt::Windows::Foundation::IAsyncOperation<Availability> check_{nullptr};
    winrt::Windows::Foundation::IAsyncOperation<Result> hello_{nullptr};
    HRESULT error_ = S_OK;
    bool accountRequested_ = false;
};

}  // namespace tools3000::ui::password_auth
