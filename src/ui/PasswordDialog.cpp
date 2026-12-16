#include "ui/PasswordDialog.h"
#include "clipboard/ClipboardManager.h"
#include "clipboard/PasswordVault.h"
#include "core/i18n/UiI18n.h"
#include "core/events/EventBus.h"
#include "core/hotkey/KeyboardHook.h"
#include "core/utils/ThemeUtils.h"
#include "core/utils/WinUtils.h"
#include "resource.h"

#include <commctrl.h>
#include <roapi.h>
#include "ui/PasswordDialogStyle.h"
#include "ui/PasswordVerification.h"

namespace tools3000::ui {
namespace {
using namespace tools3000::clipboard;
using password_auth::State;
using core::WinUtils;

HWND activeDialog = nullptr;
constexpr UINT_PTR kPoll = 1;
enum class Action { None, Save, Copy, Delete };

struct PasswordDialog {
    ClipboardManager& manager = ClipboardManager::instance();
    PasswordVault vault{manager.getDataDir()};
    const nlohmann::json& labels;
    uint64_t sourceId, updatedAt;
    uint64_t generation = passwordAccess().generation();
    HWND window = nullptr;
    bool editing = false, wasUnlocked = false, polling = false, closing = false;
    Action pending = Action::None;
    size_t row = 0;
    password_auth::Verification verification;
    PasswordDialogStyle style;

    PasswordDialog(const nlohmann::json& strings, uint64_t source, uint64_t stamp)
        : labels(strings), sourceId(source), updatedAt(stamp) {}
    std::wstring tr(const char* key) const {
        return WinUtils::utf8ToWstring(labels.value(key, ""));
    }
    void label(int id, const char* key) {
        SetDlgItemTextW(window, id, tr(key).c_str());
    }
    void warn(const char* key) {
        MessageBoxW(window, tr(key).c_str(), tr("filterPassword").c_str(), MB_ICONWARNING | MB_OK);
    }
    HWND child(int id) const { return GetDlgItem(window, id); }
    std::wstring read(int id) const {
        const int length = GetWindowTextLengthW(child(id));
        std::wstring text(length + 1, L'\0');
        const int actual = GetDlgItemTextW(window, id, text.data(), length + 1);
        text.resize(actual);
        return text;
    }
    void wipeEdit() {
        SetDlgItemTextW(window, IDC_PW_SECRET, L"");
        SendDlgItemMessageW(window, IDC_PW_SECRET, EM_EMPTYUNDOBUFFER, 0, 0);
    }
    bool live() const {
        return !closing && manager.isEnabled() && generation == passwordAccess().generation();
    }
    bool unlocked() const {
        return live() && passwordAccess().active(GetTickCount64());
    }
    void status() {
        wasUnlocked = unlocked();
        style.setLocked(!wasUnlocked);
        style.feedback(tr(wasUnlocked ? "pwUnlocked" : "pwLocked"));
    }
    void buttons() {
        const bool idle = pending == Action::None;
        const bool hasRow = SendDlgItemMessageW(window, IDC_PW_LIST, LB_GETCURSEL, 0, 0) != LB_ERR;
        for (int id : {IDC_PW_SEARCH, IDC_PW_LIST, IDC_PW_NEW, IDC_PW_NAME, IDC_PW_SECRET})
            EnableWindow(child(id), idle);
        EnableWindow(child(IDC_PW_DELETE), idle && hasRow);
        EnableWindow(child(IDOK), idle && (editing || hasRow));
        EnableWindow(child(IDC_PW_LOCK), idle && unlocked());
    }
    void refresh() {
        const auto query = read(IDC_PW_SEARCH);
        HWND list = child(IDC_PW_LIST);
        SendMessageW(list, WM_SETREDRAW, FALSE, 0);
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        for (size_t i = 0; i < vault.size(); ++i) {
            auto name = WinUtils::utf8ToWstring(vault.description(i));
            if (!query.empty() && FindNLSStringEx(LOCALE_NAME_USER_DEFAULT, FIND_FROMSTART | NORM_IGNORECASE,
                    name.c_str(), -1, query.c_str(), -1, nullptr, nullptr, nullptr, 0) < 0) continue;
            auto idx = SendMessageW(list, LB_ADDSTRING, 0, reinterpret_cast<LPARAM>(name.c_str()));
            if (idx >= 0) SendMessageW(list, LB_SETITEMDATA, idx, i);
        }
        const bool empty = SendMessageW(list, LB_GETCOUNT, 0, 0) == 0;
        if (!empty) SendMessageW(list, LB_SETCURSEL, 0, 0);
        SendMessageW(list, WM_SETREDRAW, TRUE, 0);
        ShowWindow(list, empty || editing ? SW_HIDE : SW_SHOW);
        ShowWindow(child(IDC_PW_EMPTY), empty && !editing ? SW_SHOW : SW_HIDE);
        InvalidateRect(list, nullptr, TRUE);
        buttons();
    }
    void mode(bool edit) {
        editing = edit;
        wipeEdit();
        SetDlgItemTextW(window, IDC_PW_NAME, L"");
        for (int id : {IDC_PW_SEARCH, IDC_PW_LIST, IDC_PW_EMPTY, IDC_PW_NEW, IDC_PW_DELETE, IDC_PW_LOCK})
            ShowWindow(child(id), edit ? SW_HIDE : SW_SHOW);
        for (int id : {IDC_PW_NAME_LABEL, IDC_PW_NAME}) ShowWindow(child(id), edit ? SW_SHOW : SW_HIDE);
        for (int id : {IDC_PW_SECRET_LABEL, IDC_PW_SECRET})
            ShowWindow(child(id), edit && !sourceId ? SW_SHOW : SW_HIDE);
        label(IDC_PW_HINT, sourceId ? "pwTransferHint" : "pwHint");
        label(IDOK, edit ? "pwSave" : "pwUse");
        label(IDCANCEL, edit ? "pwCancel" : "pwClose");
        label(IDC_PW_DISMISS, "pwClose");
        ShowWindow(child(IDCANCEL), edit ? SW_SHOW : SW_HIDE);
        SetWindowTextW(window, tr(sourceId ? "protectText" : edit ? "pwCreate" : "filterPassword").c_str());
        status();
        using Page = PasswordDialogStyle::Page;
        style.layout(sourceId ? Page::Transfer : edit ? Page::Create : Page::List);
        if (!edit) refresh();
        else buttons();
        SetFocus(child(edit ? IDC_PW_NAME : IDC_PW_SEARCH));
    }

    void init() {
        activeDialog = window;
        core::KeyboardHook::setPrivateInputWindow(window);
        const bool dark = core::NativeThemePalette::isEffectiveDarkMode();
        const auto rgb = core::NativeThemePalette::getEffectiveAccentColorRGB();
        const auto accent = core::ConfigManager::instance().get<std::string>("/general/accentColor", "blue");
        COLORREF color = RGB(rgb.r * 255 + .5f, rgb.g * 255 + .5f, rgb.b * 255 + .5f);
        if (!dark) {
            // Same light palette as clipboard_ui::resolve_accent_color.
            if (accent == "blue" || accent.empty()) color = RGB(37,99,235);
            else if (accent == "violet") color = RGB(124,58,237);
            else if (accent == "cyan") color = RGB(8,145,178);
            else if (accent == "amber") color = RGB(217,119,6);
            else if (accent == "mint") color = RGB(5,150,105);
            else if (accent == "coral") color = RGB(225,29,72);
        }
        WinUtils::applyImmersiveDarkMode(window, dark);
        const auto lang = core::UiI18n::getEffectiveLanguageTag();
        style.attach(window, dark, color, lang.starts_with("zh") ? L"Microsoft YaHei UI" : L"Segoe UI");
        if (core::UiI18n::isEffectiveLanguageRtl()) {
            SetWindowLongPtrW(window, GWL_EXSTYLE, GetWindowLongPtrW(window, GWL_EXSTYLE) | WS_EX_LAYOUTRTL);
        }
        SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETLIMITTEXT, 120, 0);
        SendDlgItemMessageW(window, IDC_PW_SECRET, EM_SETLIMITTEXT, 32767, 0);
        SendDlgItemMessageW(window, IDC_PW_SEARCH, EM_SETCUEBANNER, TRUE, reinterpret_cast<LPARAM>(tr("pwSearch").c_str()));
        SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETCUEBANNER, TRUE, reinterpret_cast<LPARAM>(tr("pwPlaceholder").c_str()));
        label(IDC_PW_NEW, "pwNew");
        label(IDC_PW_LOCK, "pwLock");
        label(IDC_PW_DELETE, "pwDelete");
        label(IDC_PW_EMPTY, "pwEmpty");
        label(IDC_PW_NAME_LABEL, "pwName");
        label(IDC_PW_SECRET_LABEL, "pwSecret");
        if (!vault.load() || !SetTimer(window, kPoll, 250, nullptr)) {
            warn("pwError");
            EndDialog(window, IDCANCEL);
            return;
        }
        mode(sourceId != 0);
        SetForegroundWindow(window);
    }

    void save() {
        const auto name = WinUtils::wstringToUtf8(read(IDC_PW_NAME));
        if (sourceId) {
            if (manager.passwordSourceBusy(sourceId)) { warn("pwQueue"); return; }
            auto item = manager.getItem(sourceId);
            if (!item.is_object() || item.value("kind", "") != "text" ||
                item.value("updatedAt", uint64_t{0}) != updatedAt ||
                !item.contains("text") || !item["text"].is_string()) { warn("pwError"); return; }
            auto& original = item["text"].get_ref<std::string&>();
            WipeString<char> wipe{original};
            if (!PasswordVault::valid(name, original)) { style.feedback(tr("pwInvalid"), true); return; }
            if (!vault.add(name, original)) { warn("pwError"); return; }
            // Keep the encrypted copy even if the ordinary record changed or the disk write failed.
            const int removed = manager.removeProtectedSource(sourceId, original);
            sourceId = 0;
            if (removed != 1) warn("pwPartial");
        } else {
            auto typed = read(IDC_PW_SECRET);
            WipeString<wchar_t> wipeWide{typed};
            auto value = WinUtils::wstringToUtf8(typed);
            WipeString<char> wipe{value};
            if (!PasswordVault::valid(name, value)) { style.feedback(tr("pwInvalid"), true); return; }
            if (!vault.add(name, value)) { warn("pwError"); return; }
        }
        manager.refreshPasswordProtection();
        SetDlgItemTextW(window, IDC_PW_SEARCH, L"");
        mode(false);
    }

    void complete(State result) {
        const auto action = pending;
        pending = Action::None;
        verification.cancel();
        if (!live()) return;
        status();
        buttons();
        if (result != State::Verified || !unlocked()) {
            const char* key = "pwUnavailable";
            switch (result) {
            case State::NoDevice: key = "pwNoDevice"; break;
            case State::NotConfigured: key = "pwNotConfigured"; break;
            case State::Policy: key = "pwPolicy"; break;
            case State::Busy: key = "pwBusy"; break;
            case State::Cancelled: key = "pwCancelled"; break;
            case State::Exhausted: key = "pwRetry"; break;
            case State::AccountFailed: key = "pwRdpFailed"; break;
            default: break;
            }
            auto message = tr(key);
            if (FAILED(verification.error())) {
                wchar_t code[18]{};
                swprintf_s(code, L" (0x%08lX)", static_cast<unsigned long>(verification.error()));
                message += code;
            }
            style.feedback(message, true);
            SetFocus(child(editing ? IDC_PW_NAME : IDC_PW_LIST));
            return;
        }
        switch (action) {
        case Action::Save:
            save();
            break;
        case Action::Copy:
            if (!vault.use(row, [this](std::string_view value) {
                    return unlocked() && manager.copyPassword(value);
                })) {
                warn("pwError");
                return;
            }
            EndDialog(window, IDOK);
            core::EventBus::instance().publish(core::ShowToastEvent{tr("pwCopied")});
            break;
        case Action::Delete:
            if (MessageBoxW(window, tr("pwDeleteConfirm").c_str(), tr("filterPassword").c_str(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES && unlocked()) {
                if (!vault.remove(row)) warn("pwError");
                else {
                    manager.refreshPasswordProtection();
                    refresh();
                }
            }
            break;
        default:
            break;
        }
    }

    void request(Action action) {
        if (pending != Action::None || !live()) return;
        if (action != Action::Save) {
            const auto selection = SendMessageW(child(IDC_PW_LIST), LB_GETCURSEL, 0, 0);
            if (selection == LB_ERR) return;
            row = static_cast<size_t>(SendMessageW(child(IDC_PW_LIST), LB_GETITEMDATA, selection, 0));
            if (row >= vault.size()) return;
        }
        if (action == Action::Save) {
            const auto description = read(IDC_PW_NAME);
            if (description.find_first_not_of(L" \t\r\n") == std::wstring::npos ||
                (!sourceId && !GetWindowTextLengthW(child(IDC_PW_SECRET)))) {
                style.feedback(tr("pwInvalid"), true);
                return;
            }
            if (sourceId && manager.passwordSourceBusy(sourceId)) {
                style.feedback(tr("pwQueue"), true);
                return;
            }
        }
        pending = action;
        if (unlocked()) { complete(State::Verified); return; }
        style.feedback(tr("pwWaiting"));
        buttons();
        const auto result = verification.begin();
        if (result != State::Waiting) complete(result);
    }

    void tick() {
        if (polling || closing) return;
        if (!live()) { EndDialog(window, IDCANCEL); return; }
        if (pending == Action::None) {
            if (wasUnlocked && !unlocked()) { status(); buttons(); }
            return;
        }
        // Both WinRT and CredUI can pump nested messages on this thread.
        polling = true;
        struct ResetPoll { bool& flag; ~ResetPoll() { flag = false; } } reset{polling};
        auto result = verification.poll(window, tr("pwAuth"));
        if (!live() || result == State::Waiting) return;
        if (result == State::PromptAccount) {
            style.feedback(tr("pwRdpWait"));
            UpdateWindow(window);
            result = verification.verifyAccount(window, tr("pwRdpAuth"));
        }
        if (!live()) return;
        if (result == State::Verified && !passwordAccess().verified(generation, GetTickCount64())) return;
        complete(result);
    }

    void command(int id, int code) {
        if (id == IDC_PW_DISMISS) { closing = true; EndDialog(window, IDCANCEL); return; }
        if (id == IDCANCEL) {
            if (editing && !sourceId && pending == Action::None) mode(false);
            else { closing = true; EndDialog(window, IDCANCEL); }
            return;
        }
        if (pending != Action::None || !live()) return;
        if (id == IDC_PW_SEARCH && code == EN_CHANGE && !editing) refresh();
        if (id == IDC_PW_LIST && code == LBN_SELCHANGE) buttons();
        if (id == IDC_PW_NEW && !editing) mode(true);
        if (id == IDC_PW_LOCK) {
            manager.lockPasswords();
            generation = passwordAccess().generation();
            status();
            buttons();
        }
        if (id == IDC_PW_DELETE && !editing) request(Action::Delete);
        if (id == IDOK || (id == IDC_PW_LIST && code == LBN_DBLCLK && !editing))
            request(editing ? Action::Save : Action::Copy);
    }

    static INT_PTR CALLBACK proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) noexcept {
        auto* dlg = reinterpret_cast<PasswordDialog*>(GetWindowLongPtrW(hwnd, DWLP_USER));
        try {
            if (msg == WM_INITDIALOG) {
                dlg = reinterpret_cast<PasswordDialog*>(lp);
                SetWindowLongPtrW(hwnd, DWLP_USER, lp);
                dlg->window = hwnd;
                dlg->init();
                return FALSE;
            }
            if (!dlg) return FALSE;
            switch (msg) {
            case WM_SIZE:
                if (wp != SIZE_MINIMIZED && LOWORD(lp) && HIWORD(lp))
                    WinUtils::applyUniversalRoundedCorners(hwnd, LOWORD(lp), HIWORD(lp));
                return FALSE;
            case WM_COMMAND: dlg->command(LOWORD(wp), HIWORD(wp)); return TRUE;
            case WM_TIMER: if (wp == kPoll) dlg->tick(); return TRUE;
            case WM_CLOSE: dlg->closing = true; EndDialog(hwnd, IDCANCEL); return TRUE;
            case WM_DESTROY:
                dlg->closing = true;
                activeDialog = nullptr;
                core::KeyboardHook::setPrivateInputWindow(nullptr);
                KillTimer(hwnd, kPoll);
                dlg->wipeEdit();
                dlg->verification.cancel();
                return TRUE;
            }
        } catch (...) {
            if (msg != WM_DESTROY) EndDialog(hwnd, IDCANCEL);
        }
        return FALSE;
    }
};
}  // namespace

bool activatePasswordDialog() {
    if (!activeDialog || !IsWindow(activeDialog)) return false;
    SetForegroundWindow(GetLastActivePopup(activeDialog));
    return true;
}

void showPasswordDialog(const nlohmann::json& labels, uint64_t sourceId, uint64_t updatedAt) {
    if (activatePasswordDialog()) return;
    const auto initialized = RoInitialize(RO_INIT_SINGLETHREADED);
    {
        PasswordDialog dialog(labels, sourceId, updatedAt);
        if (FAILED(initialized) && initialized != RPC_E_CHANGED_MODE) {
            dialog.warn("pwUnavailable");
        } else if (DialogBoxParamW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDD_CLIP_PASSWORDS),
                                  nullptr, &PasswordDialog::proc, reinterpret_cast<LPARAM>(&dialog)) == -1) {
            dialog.warn("pwError");
        }
    }
    if (SUCCEEDED(initialized)) RoUninitialize();
}
}  // namespace tools3000::ui
