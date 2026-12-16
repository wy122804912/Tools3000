#include "ui/PasswordVerification.h"

#include <UserConsentVerifierInterop.h>
#include <ntsecapi.h>
#include <wincred.h>
#include <wtsapi32.h>
#include <utility>

namespace tools3000::ui::password_auth {
namespace {
using Status = winrt::Windows::Foundation::AsyncStatus;
using Verifier = winrt::Windows::Security::Credentials::UI::UserConsentVerifier;

bool inActiveRdpSession() noexcept {
    // SM_REMOTESESSION may retain its value across console/RDP reconnects.
    auto query = [](WTS_INFO_CLASS key, auto& result) {
        LPWSTR data = nullptr;
        DWORD size = 0;
        if (!WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, key, &data, &size))
            return false;
        const bool ok = data && size >= sizeof(result);
        if (ok) memcpy(&result, data, sizeof(result));
        if (data) WTSFreeMemory(data);
        return ok;
    };
    USHORT protocol = 0;
    WTS_CONNECTSTATE_CLASS state{};
    return query(WTSClientProtocolType, protocol) && protocol == 2 &&
           query(WTSConnectState, state) && state == WTSActive;
}

// Keep the system result opaque. Never unpack, serialize, retain or log a Windows password.
struct SystemPrompt {
    void* buffer = nullptr;
    ULONG length = 0;
    ULONG package = 0;
    ~SystemPrompt() {
        if (buffer) {
            SecureZeroMemory(buffer, length);
            CoTaskMemFree(buffer);
        }
    }
};

bool isCurrentUser(HANDLE authenticated) noexcept {
    alignas(TOKEN_USER) BYTE current[sizeof(TOKEN_USER) + SECURITY_MAX_SID_SIZE]{};
    alignas(TOKEN_USER) BYTE verified[sizeof(TOKEN_USER) + SECURITY_MAX_SID_SIZE]{};
    DWORD length = 0;
    return GetTokenInformation(GetCurrentProcessToken(), TokenUser, current, sizeof(current), &length) &&
           GetTokenInformation(authenticated, TokenUser, verified, sizeof(verified), &length) &&
           EqualSid(reinterpret_cast<TOKEN_USER*>(current)->User.Sid,
                    reinterpret_cast<TOKEN_USER*>(verified)->User.Sid);
}

// The dialog alone is not verification. Let Windows validate the provider's opaque
// response once and discard the token immediately after checking its SID.
bool validateCurrentAccount(const SystemPrompt& response) noexcept {
    if (!response.buffer || !response.length) return false;
    TOKEN_SOURCE source{};
    memcpy(source.SourceName, "T3KClip", 7);
    if (!AllocateLocallyUniqueId(&source.SourceIdentifier)) return false;
    LSA_HANDLE lsa{};
    if (LsaConnectUntrusted(&lsa) != 0) return false;
    char product[] = "Tools3000";
    LSA_STRING origin{sizeof(product) - 1, sizeof(product), product};
    void* profile = nullptr;
    ULONG profileLength = 0;
    QUOTA_LIMITS limits{};
    LUID logonId{};
    NTSTATUS subStatus{};
    HANDLE token = nullptr;
    const NTSTATUS result = LsaLogonUser(lsa, &origin, Interactive, response.package,
        response.buffer, response.length, nullptr, &source, &profile, &profileLength,
        &logonId, &token, &limits, &subStatus);
    const bool ok = result == 0 && token && isCurrentUser(token);
    if (token) CloseHandle(token);
    if (profile) LsaFreeReturnBuffer(profile);
    LsaDeregisterLogonProcess(lsa);
    return ok;
}
}  // namespace

void Verification::cancel() noexcept {
    accountRequested_ = false;
    try { if (check_) check_.Cancel(); } catch (...) {}
    try { if (hello_) hello_.Cancel(); } catch (...) {}
    check_ = nullptr;
    hello_ = nullptr;
}

State Verification::begin() noexcept {
    cancel();
    error_ = S_OK;
    try {
        check_ = Verifier::CheckAvailabilityAsync();
        return check_ ? State::Waiting : State::Failed;
    } catch (...) {
        error_ = winrt::to_hresult();
        return State::Failed;
    }
}

State Verification::poll(HWND owner, const std::wstring& prompt) noexcept {
    try {
        if (accountRequested_) return State::PromptAccount;
        State state = State::Failed;
        if (check_) {
            auto check = check_;
            if (check.Status() == Status::Started) return State::Waiting;
            if (check.Status() == Status::Canceled) return State::Cancelled;
            const auto result = check.GetResults();
            check_ = nullptr;
            state = route(result, result == Availability::DeviceNotPresent && inActiveRdpSession());
            if (state == State::Waiting) {
                const auto factory = winrt::get_activation_factory<Verifier, IUserConsentVerifierInterop>();
                const winrt::hstring message(prompt);
                winrt::check_hresult(factory->RequestVerificationForWindowAsync(
                    owner, static_cast<HSTRING>(winrt::get_abi(message)),
                    winrt::guid_of<decltype(hello_)>(), winrt::put_abi(hello_)));
                return hello_ ? State::Waiting : State::Failed;
            }
        } else if (hello_) {
            auto hello = hello_;
            if (hello.Status() == Status::Started) return State::Waiting;
            if (hello.Status() == Status::Canceled) return State::Cancelled;
            const auto result = hello.GetResults();
            hello_ = nullptr;
            state = outcome(result, result == Result::DeviceNotPresent && inActiveRdpSession());
        }
        accountRequested_ = state == State::PromptAccount;
        return state;
    } catch (...) {
        error_ = winrt::to_hresult();
        return error_ == HRESULT_FROM_WIN32(ERROR_CANCELLED) ? State::Cancelled : State::Failed;
    }
}

State Verification::verifyAccount(HWND owner, const std::wstring& prompt) noexcept {
    if (!std::exchange(accountRequested_, false) || !inActiveRdpSession() ||
        !IsWindowVisible(owner) || prompt.empty()) return State::Failed;

    CREDUI_INFOW info{sizeof(info), owner, prompt.c_str(), L"Tools3000", nullptr};
    SystemPrompt response;
    const auto status = CredUIPromptForWindowsCredentialsW(&info, 0, &response.package, nullptr, 0,
        &response.buffer, &response.length, nullptr, CREDUIWIN_ENUMERATE_CURRENT_USER | CREDUIWIN_SECURE_PROMPT);
    if (status == ERROR_CANCELLED) return State::Cancelled;
    if (status != ERROR_SUCCESS) {
        error_ = HRESULT_FROM_WIN32(status);
        return State::AccountFailed;
    }
    return inActiveRdpSession() && validateCurrentAccount(response) ? State::Verified : State::AccountFailed;
}

}  // namespace tools3000::ui::password_auth
