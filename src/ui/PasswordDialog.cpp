#include "ui/PasswordDialog.h"
#include "clipboard/ClipboardManager.h"
#include "common/WipeString.h"
#include "core/i18n/UiI18n.h"
#include "core/events/EventBus.h"
#include "core/hotkey/KeyboardHook.h"
#include "core/utils/OutOfProcessFileDialog.h"
#include "core/utils/ThemeUtils.h"
#include "core/utils/WinUtils.h"
#include "resource.h"

#include <commctrl.h>
#include <roapi.h>
#include <map>
#include <set>
#include "ui/PasswordDialogStyle.h"
#include "ui/PasswordVerification.h"

namespace tools3000::ui {
namespace {
using namespace tools3000::clipboard;
using common::WipeString;
using password_auth::State;
using core::WinUtils;

HWND activeDialog = nullptr;
constexpr UINT_PTR kPoll = 1;
enum class Action { None, Save, Copy, Delete, EditEntry, Pin, Hide, Import, Archive };
constexpr const wchar_t* kFilterAllKey = L"\tall";
constexpr const wchar_t* kFilterNoneKey = L"\tnone";
constexpr const wchar_t* kFilterHiddenKey = L"\thidden";
constexpr const wchar_t* kFilterPinnedKey = L"\tpinned";

// Category validation forbids tabs, so filter keys never shadow imported categories.
bool isCategory(const std::wstring& key) { return !key.empty() && key.front() != L'\t'; }

struct PasswordDialog {
    ClipboardManager& manager = ClipboardManager::instance();
    ClipboardManager::PasswordSession session{manager};
    const nlohmann::json& labels;
    uint64_t sourceId, updatedAt;
    HWND window = nullptr;
    bool editingEntry = false;
    bool editing = false, wasUnlocked = false, polling = false, closing = false;
    bool archive = false, restoring = false;
    std::filesystem::path archivePath;
    Action pending = Action::None;
    size_t row = 0;
    std::vector<size_t> pendingDelete;
    std::vector<std::wstring> filterKeys_;
    std::wstring selectedFilterKey_ = kFilterAllKey;
    password_auth::Verification verification;
    PasswordDialogStyle style;

    PasswordDialog(const nlohmann::json& strings, uint64_t source, uint64_t stamp)
        : labels(strings), sourceId(source), updatedAt(stamp) {}
    bool isZh() const {
        return core::UiI18n::getEffectiveLanguageTag().starts_with("zh");
    }
    std::wstring tr(const char* key) const {
        return WinUtils::utf8ToWstring(labels.value(key, ""));
    }
    std::wstring trOr(const char* key, const wchar_t* zh, const wchar_t* en) const {
        const auto v = labels.value(key, std::string{});
        if (!v.empty()) return WinUtils::utf8ToWstring(v);
        return isZh() ? std::wstring(zh) : std::wstring(en);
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
        for (int id : {IDC_PW_SECRET, IDC_PW_CONFIRM}) {
            SetDlgItemTextW(window, id, L"");
            SendDlgItemMessageW(window, id, EM_EMPTYUNDOBUFFER, 0, 0);
        }
    }
    bool live() const {
        return !closing && session.live();
    }
    bool unlocked() const {
        return !closing && session.active();
    }
    void status() {
        wasUnlocked = unlocked();
        style.setLocked(!wasUnlocked);
        style.feedback(tr(wasUnlocked ? "pwUnlocked" : "pwLocked"));
    }
    std::vector<size_t> selectedRows() const {
        const auto list = child(IDC_PW_LIST);
        const auto count = SendMessageW(list, LB_GETSELCOUNT, 0, 0);
        if (count <= 0 || static_cast<size_t>(count) > session.size()) return {};
        std::vector<int> positions(static_cast<size_t>(count));
        if (SendMessageW(list, LB_GETSELITEMS, count, reinterpret_cast<LPARAM>(positions.data())) != count)
            return {};
        std::vector<size_t> rows;
        rows.reserve(positions.size());
        for (int pos : positions) {
            const auto index = static_cast<size_t>(SendMessageW(list, LB_GETITEMDATA, pos, 0));
            if (index >= session.size()) return {};
            rows.push_back(index);
        }
        return rows;
    }
    void buttons() {
        const bool idle = pending == Action::None;
        const auto count = SendMessageW(child(IDC_PW_LIST), LB_GETSELCOUNT, 0, 0);
        const auto rows = count == 1 ? selectedRows() : std::vector<size_t>{};
        const auto index = rows.empty() ? session.size() : rows.front();
        if (!editing) {
            const auto caption = count > 1
                ? trOr("pwSelectedCount", L"已选 ", L"Selected: ") + std::to_wstring(count)
                : tr("pwUse");
            SetDlgItemTextW(window, IDOK, caption.c_str());
        }
        const bool hasRow = index < session.size();
        EnableWindow(child(IDC_PW_EDIT_ENTRY), idle && hasRow);
        EnableWindow(child(IDC_PW_PIN), idle && hasRow);
        EnableWindow(child(IDC_PW_HIDE), idle && hasRow);
        SetDlgItemTextW(window, IDC_PW_PIN, (hasRow && session.pinned(index)
            ? trOr("pwUnpin", L"取消置顶", L"Unpin") : trOr("pwPin", L"置顶", L"Pin")).c_str());
        SetDlgItemTextW(window, IDC_PW_HIDE, (hasRow && session.hidden(index)
            ? trOr("pwUnhide", L"取消隐藏", L"Unhide") : trOr("pwHide", L"隐藏", L"Hide")).c_str());
        for (int id : {IDC_PW_SEARCH, IDC_PW_CAT_FILTER, IDC_PW_LIST, IDC_PW_ARCHIVE, IDC_PW_IMPORT, IDC_PW_NEW, IDC_PW_NAME, IDC_PW_CAT_EDIT, IDC_PW_SECRET})
            EnableWindow(child(id), idle);
        EnableWindow(child(IDC_PW_DELETE), idle && count > 0);
        EnableWindow(child(IDOK), idle && (editing || hasRow));
        EnableWindow(child(IDC_PW_LOCK), idle && unlocked());
    }
    void populateCategoryEditor() {
        HWND combo = child(IDC_PW_CAT_EDIT);
        const std::wstring current = read(IDC_PW_CAT_EDIT);
        SendMessageW(combo, CB_RESETCONTENT, 0, 0);
        std::set<std::wstring> seen;
        auto addOpt = [&](const std::wstring& s) {
            if (s.empty() || !seen.insert(s).second) return;
            SendMessageW(combo, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(s.c_str()));
        };
        for (size_t i = 0; i < session.size(); ++i) {
            if (!session.hidden(i)) addOpt(WinUtils::utf8ToWstring(session.category(i)));
        }
        if (isZh()) {
            for (const wchar_t* p : {L"工作", L"生活", L"金融", L"社交", L"服务器", L"游戏"}) addOpt(p);
        } else {
            for (const wchar_t* p : {L"Work", L"Life", L"Finance", L"Social", L"Server", L"Game"}) addOpt(p);
        }
        SetWindowTextW(combo, current.c_str());
    }
    void refreshCategoryFilter() {
        HWND combo = child(IDC_PW_CAT_FILTER);
        std::map<std::wstring, size_t> counts;
        size_t uncategorized = 0, hidden = 0, pinned = 0;
        for (size_t i = 0; i < session.size(); ++i) {
            if (session.hidden(i)) { ++hidden; continue; }
            if (session.pinned(i)) ++pinned;
            auto cat = WinUtils::utf8ToWstring(session.category(i));
            if (cat.empty()) ++uncategorized;
            else ++counts[cat];
        }
        filterKeys_.clear();
        SendMessageW(combo, CB_RESETCONTENT, 0, 0);
        auto addFilter = [&](const std::wstring& key, const std::wstring& text) {
            filterKeys_.push_back(key);
            SendMessageW(combo, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(text.c_str()));
        };
        const std::wstring allPrefix = trOr("pwCatAll", L"全部分类", L"All Categories");
        addFilter(kFilterAllKey, allPrefix + L" (" + std::to_wstring(session.size() - hidden) + L")");
        if (pinned) addFilter(kFilterPinnedKey, trOr("pwPinned", L"已置顶", L"Pinned") + L" (" + std::to_wstring(pinned) + L")");
        if (hidden) addFilter(kFilterHiddenKey, trOr("pwHidden", L"已隐藏", L"Hidden") + L" (" + std::to_wstring(hidden) + L")");
        for (const auto& [cat, cnt] : counts) {
            addFilter(cat, cat + L" (" + std::to_wstring(cnt) + L")");
        }
        if (uncategorized > 0) {
            const std::wstring nonePrefix = trOr("pwCatNone", L"未分类", L"Uncategorized");
            addFilter(kFilterNoneKey, nonePrefix + L" (" + std::to_wstring(uncategorized) + L")");
        }
        int selIdx = 0;
        for (size_t i = 0; i < filterKeys_.size(); ++i) {
            if (filterKeys_[i] == selectedFilterKey_) { selIdx = static_cast<int>(i); break; }
        }
        selectedFilterKey_ = filterKeys_[selIdx];
        SendMessageW(combo, CB_SETCURSEL, selIdx, 0);
    }
    static void selectOnly(HWND list, int pos) {
        SendMessageW(list, LB_SETSEL, FALSE, -1);
        SendMessageW(list, LB_SETSEL, TRUE, pos);
        SendMessageW(list, LB_SETCARETINDEX, pos, FALSE);
        SendMessageW(list, LB_SETANCHORINDEX, pos, 0);
    }
    void refresh(bool selectFirst = true) {
        refreshCategoryFilter();
        const auto query = read(IDC_PW_SEARCH);
        HWND list = child(IDC_PW_LIST);
        SendMessageW(list, WM_SETREDRAW, FALSE, 0);
        SendMessageW(list, LB_RESETCONTENT, 0, 0);
        size_t pinnedRows = 0;
        for (size_t i = 0; i < session.size(); ++i) {
            if (session.hidden(i) != (selectedFilterKey_ == kFilterHiddenKey)) continue;
            const bool pinned = session.pinned(i);
            if (selectedFilterKey_ == kFilterPinnedKey && !pinned) continue;
            auto name = WinUtils::utf8ToWstring(session.description(i));
            auto cat = WinUtils::utf8ToWstring(session.category(i));
            if (selectedFilterKey_ == kFilterNoneKey && !cat.empty()) continue;
            if (isCategory(selectedFilterKey_) && cat != selectedFilterKey_) continue;
            if (!query.empty()) {
                const bool matchName = FindNLSStringEx(LOCALE_NAME_USER_DEFAULT, FIND_FROMSTART | NORM_IGNORECASE,
                    name.c_str(), -1, query.c_str(), -1, nullptr, nullptr, nullptr, 0) >= 0;
                const bool matchCat = !cat.empty() && FindNLSStringEx(LOCALE_NAME_USER_DEFAULT, FIND_FROMSTART | NORM_IGNORECASE,
                    cat.c_str(), -1, query.c_str(), -1, nullptr, nullptr, nullptr, 0) >= 0;
                if (!matchName && !matchCat) continue;
            }
            const std::wstring itemText = cat + L"\t" + (pinned ? L"★ " : L"") + name;
            auto idx = SendMessageW(list, pinned ? LB_INSERTSTRING : LB_ADDSTRING,
                                    pinned ? pinnedRows : 0, reinterpret_cast<LPARAM>(itemText.c_str()));
            if (idx >= 0 && pinned) ++pinnedRows;
            if (idx >= 0) SendMessageW(list, LB_SETITEMDATA, idx, i);
        }
        const bool empty = SendMessageW(list, LB_GETCOUNT, 0, 0) == 0;
        if (!empty && selectFirst) selectOnly(list, 0);
        SendMessageW(list, WM_SETREDRAW, TRUE, 0);
        ShowWindow(list, empty || editing ? SW_HIDE : SW_SHOW);
        ShowWindow(child(IDC_PW_EMPTY), empty && !editing ? SW_SHOW : SW_HIDE);
        InvalidateRect(list, nullptr, TRUE);
        buttons();
    }
    bool selectRow() {
        // Sorted and filtered list positions are not vault indices.
        const auto list = child(IDC_PW_LIST);
        const auto count = SendMessageW(list, LB_GETCOUNT, 0, 0);
        for (LRESULT pos = 0; pos < count; ++pos) {
            if (static_cast<size_t>(SendMessageW(list, LB_GETITEMDATA, pos, 0)) == row) {
                selectOnly(list, static_cast<int>(pos));
                return true;
            }
        }
        return false;
    }
    void mode(bool edit, bool editEntry = false) {
        if (archive) {
            archive = restoring = false;
            archivePath.clear();
            for (int id : {IDC_PW_BACKUP_NOW, IDC_PW_DISABLE_BACKUP, IDC_PW_RESTORE, IDC_PW_CONFIRM, IDC_PW_BROWSE})
                ShowWindow(child(id), SW_HIDE);
            SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETREADONLY, FALSE, 0);
            label(IDC_PW_NAME_LABEL, "pwName");
            label(IDC_PW_SECRET_LABEL, "pwSecret");
            SetDlgItemTextW(window, IDC_PW_CAT_LABEL, trOr("pwCategory", L"分类（可选）", L"Category (optional)").c_str());
        }
        editing = edit;
        editingEntry = editEntry;
        wipeEdit();
        SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETLIMITTEXT, editEntry ? 512 : 120, 0);
        SetDlgItemTextW(window, IDC_PW_NAME, editEntry ? WinUtils::utf8ToWstring(session.description(row)).c_str() : L"");
        if (edit) {
            std::wstring seedCat;
            if (editEntry) {
                seedCat = WinUtils::utf8ToWstring(session.category(row));
            } else if (isCategory(selectedFilterKey_)) {
                seedCat = selectedFilterKey_;
            }
            SetDlgItemTextW(window, IDC_PW_CAT_EDIT, seedCat.c_str());
            populateCategoryEditor();
        }
        for (int id : {IDC_PW_SEARCH, IDC_PW_CAT_FILTER, IDC_PW_LIST, IDC_PW_EMPTY, IDC_PW_EDIT_ENTRY, IDC_PW_ARCHIVE, IDC_PW_IMPORT, IDC_PW_NEW, IDC_PW_PIN, IDC_PW_HIDE, IDC_PW_DELETE, IDC_PW_LOCK})
            ShowWindow(child(id), edit ? SW_HIDE : SW_SHOW);
        for (int id : {IDC_PW_NAME_LABEL, IDC_PW_NAME, IDC_PW_CAT_LABEL, IDC_PW_CAT_EDIT})
            ShowWindow(child(id), edit ? SW_SHOW : SW_HIDE);
        for (int id : {IDC_PW_SECRET_LABEL, IDC_PW_SECRET})
            ShowWindow(child(id), edit && !editEntry && !sourceId ? SW_SHOW : SW_HIDE);
        auto hint = tr(sourceId ? "pwTransferHint" : "pwHint");
        if (!edit) hint += L"\n" + trOr("pwMultiHint",
            L"Ctrl + 单击多选，Shift + 单击连选，列表中按 Ctrl+A 全选当前筛选结果。",
            L"Ctrl+click to select multiple entries, Shift+click for a range, Ctrl+A for all filtered entries.");
        SetDlgItemTextW(window, IDC_PW_HINT, hint.c_str());
        label(IDOK, edit ? "pwSave" : "pwUse");
        label(IDCANCEL, edit ? "pwCancel" : "pwClose");
        label(IDC_PW_DISMISS, "pwClose");
        ShowWindow(child(IDCANCEL), edit ? SW_SHOW : SW_HIDE);
        if (editEntry) {
            SetWindowTextW(window, trOr("pwEditEntry", L"编辑条目", L"Edit entry").c_str());
            SetDlgItemTextW(window, IDC_PW_HINT, trOr("pwEditEntryHint",
                L"清空分类可移至未分类。描述和分类会显示在列表中，请勿填写密码。",
                L"Clear the category to move to Uncategorized. Keep passwords out of both visible fields.").c_str());
        } else {
            SetWindowTextW(window, tr(sourceId ? "protectText" : edit ? "pwCreate" : "filterPassword").c_str());
        }
        status();
        using Page = PasswordDialogStyle::Page;
        style.layout((editEntry || sourceId) ? Page::Transfer : edit ? Page::Create : Page::List);
        if (!edit) {
            refresh();
            showBackupIssue();
        }
        else buttons();
        SetFocus(child(edit ? IDC_PW_NAME : IDC_PW_SEARCH));
        if (editEntry) SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETSEL, 0, -1);
    }

    bool createExtraControls() {
        const auto make = [&](int id, const wchar_t* cls, DWORD flags, const wchar_t* text) {
            return CreateWindowExW(0, cls, text, WS_CHILD | WS_TABSTOP | flags,
                0, 0, 0, 0, window, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)),
                GetModuleHandleW(nullptr), nullptr) != nullptr;
        };
        return make(IDC_PW_EDIT_ENTRY, L"Button", BS_OWNERDRAW, trOr("pwEditEntry", L"编辑条目", L"Edit entry").c_str()) &&
               make(IDC_PW_PIN, L"Button", BS_OWNERDRAW, L"") &&
               make(IDC_PW_HIDE, L"Button", BS_OWNERDRAW, L"") &&
               make(IDC_PW_ARCHIVE, L"Button", BS_OWNERDRAW, core::UiI18n::trWCstr(L"备份与恢复", L"Backup and restore")) &&
               make(IDC_PW_BROWSE, L"Button", BS_OWNERDRAW, core::UiI18n::trWCstr(L"选择…", L"Browse…")) &&
               make(IDC_PW_BACKUP_NOW, L"Button", BS_OWNERDRAW, core::UiI18n::trWCstr(L"立即备份", L"Back up now")) &&
               make(IDC_PW_DISABLE_BACKUP, L"Button", BS_OWNERDRAW, core::UiI18n::trWCstr(L"停用自动备份", L"Disable backups")) &&
               make(IDC_PW_RESTORE, L"Button", BS_OWNERDRAW, core::UiI18n::trWCstr(L"从文件恢复", L"Restore from file")) &&
               make(IDC_PW_CONFIRM, L"Edit", ES_PASSWORD | ES_AUTOHSCROLL, L"");
    }

    void showBackupIssue() {
        if (!session.backupError().empty()) {
            style.feedback(core::UiI18n::trWCstr(L"密码库已保存，自动备份失败。请在「备份与恢复」中重试。", L"Vault saved. Automatic backup failed. Retry from Backup and restore."), true);
        }
    }

    void archivePage(bool restore) {
        if (!unlocked()) { mode(false); return; }
        archive = editing = true;
        restoring = restore;
        wipeEdit();
        const bool enabled = session.backupEnabled();
        archivePath = restore ? std::filesystem::path{} : session.backupDirectory();
        for (int id : {IDC_PW_SEARCH, IDC_PW_CAT_FILTER, IDC_PW_LIST, IDC_PW_EMPTY, IDC_PW_EDIT_ENTRY, IDC_PW_ARCHIVE,
                       IDC_PW_IMPORT, IDC_PW_NEW, IDC_PW_PIN, IDC_PW_HIDE, IDC_PW_DELETE, IDC_PW_LOCK, IDC_PW_CAT_EDIT})
            ShowWindow(child(id), SW_HIDE);
        for (int id : {IDC_PW_BACKUP_NOW, IDC_PW_DISABLE_BACKUP, IDC_PW_RESTORE, IDC_PW_CAT_LABEL, IDC_PW_CONFIRM})
            ShowWindow(child(id), restore ? SW_HIDE : SW_SHOW);
        for (int id : {IDC_PW_NAME_LABEL, IDC_PW_NAME, IDC_PW_BROWSE, IDC_PW_SECRET_LABEL, IDC_PW_SECRET, IDCANCEL})
            ShowWindow(child(id), SW_SHOW);
        EnableWindow(child(IDC_PW_BACKUP_NOW), enabled);
        EnableWindow(child(IDC_PW_DISABLE_BACKUP), enabled);
        EnableWindow(child(IDOK), TRUE);
        SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETREADONLY, TRUE, 0);
        SetDlgItemTextW(window, IDC_PW_NAME, archivePath.c_str());
        SetWindowTextW(window, restore ? (core::UiI18n::trWCstr(L"恢复密码库", L"Restore vault")) :
            enabled ? (core::UiI18n::trWCstr(L"自动备份已开启", L"Automatic backups on")) : (core::UiI18n::trWCstr(L"自动备份未开启", L"Automatic backups off")));
        SetDlgItemTextW(window, IDC_PW_NAME_LABEL, restore ? (core::UiI18n::trWCstr(L"加密备份文件", L"Encrypted backup file")) :
            (core::UiI18n::trWCstr(L"备份目录（可选择 Google Drive 同步目录）", L"Backup folder (e.g. a synced Google Drive folder)")));
        SetDlgItemTextW(window, IDC_PW_SECRET_LABEL, restore ? (core::UiI18n::trWCstr(L"备份时设置的主密码", L"Backup master password")) :
            (core::UiI18n::trWCstr(L"设置主密码（至少 12 个字符）", L"Set master password (at least 12 characters)")));
        SetDlgItemTextW(window, IDC_PW_CAT_LABEL, core::UiI18n::trWCstr(L"再次输入主密码", L"Confirm master password"));
        SetDlgItemTextW(window, IDC_PW_HINT, restore
            ? (core::UiI18n::trWCstr(L"支持手机和电脑生成的 .t3kvault 文件。恢复会合并去重，保留现有记录。", L"Choose a phone or desktop .t3kvault file. Restore merges records and skips duplicates."))
            : (core::UiI18n::trWCstr(L"密码变更后自动加密备份，每台设备保留最近 30 份。旧备份仍需原主密码，忘记后无法找回。请将主密码另存于安全处。", L"Changes trigger encrypted backups. Keep 30 per device. Old backups need their original passwords. Lost passwords cannot be recovered. Store yours safely.")));
        SetDlgItemTextW(window, IDCANCEL, core::UiI18n::trWCstr(L"返回", L"Go back to vault"));
        SetDlgItemTextW(window, IDOK, restore ? (core::UiI18n::trWCstr(L"合并恢复", L"Merge")) :
            (core::UiI18n::trWCstr(L"保存并备份", L"Save and back up")));
        status();
        style.layout(restore ? PasswordDialogStyle::Page::Restore : PasswordDialogStyle::Page::Backup);
        if (!restore) showBackupIssue();
        SetFocus(child(archivePath.empty() ? IDC_PW_BROWSE : IDC_PW_SECRET));
    }

    void chooseArchivePath() {
        core::FileDialogRequest req;
        req.mode = restoring ? core::FileDialogMode::OpenFile : core::FileDialogMode::PickFolder;
        req.ownerHwnd = window;
        req.title = read(IDC_PW_NAME_LABEL);
        req.initialDirectory = session.backupDirectory();
        if (restoring) req.filters = {{L"Tools3000 (*.t3kvault)", L"*.t3kvault"}};
        const auto pick = core::OutOfProcessFileDialog::show(req);
        if (!archive || !unlocked() || !pick.accepted || pick.selectedPath.empty()) return;
        archivePath = pick.selectedPath;
        // Manual backups always use the saved settings, never an unsaved location.
        if (!restoring)
            EnableWindow(child(IDC_PW_BACKUP_NOW), session.backupEnabled() && archivePath == session.backupDirectory());
        SetDlgItemTextW(window, IDC_PW_NAME, archivePath.c_str());
        SetFocus(child(IDC_PW_SECRET));
    }

    void archiveCommand(int id) {
        if (!unlocked()) { mode(false); return; }
        if (id == IDC_PW_BROWSE) { chooseArchivePath(); return; }
        if (id == IDC_PW_RESTORE && !restoring) { archivePage(true); chooseArchivePath(); return; }
        const auto confirm = [&](const wchar_t* message) {
            return MessageBoxW(window, message, tr("filterPassword").c_str(),
                               MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES && archive && unlocked();
        };
        std::string error;
        const auto failure = [&]() {
            style.feedback(isZh() && !error.empty() ? WinUtils::utf8ToWstring(error) :
                core::UiI18n::trWCstr(L"操作失败，请检查主密码、文件及目录权限。", L"Failed. Check the password, file and folder permissions."), true);
        };
        if (id == IDC_PW_DISABLE_BACKUP && !restoring) {
            if (!confirm(core::UiI18n::trWCstr(L"停用自动备份？已保存的备份文件会保留。", L"Disable automatic backups? Existing backups will be kept."))) return;
            if (!session.disableBackup()) { failure(); return; }
            archivePage(false);
            return;
        }
        if (id == IDC_PW_BACKUP_NOW && !restoring) {
            if (!session.backupNow(error)) { failure(); return; }
            archivePage(false);
            style.feedback(core::UiI18n::trWCstr(L"已备份到设置的目录", L"Backup saved"));
            return;
        }
        if (id != IDOK) return;
        if (archivePath.empty()) { chooseArchivePath(); return; }
        auto typed = read(IDC_PW_SECRET);
        WipeString<wchar_t> wipeWide{typed};
        if (typed.empty()) {
            style.feedback(core::UiI18n::trWCstr(L"请输入主密码。", L"Enter your master password."), true);
            return;
        }
        if (!restoring) {
            auto repeated = read(IDC_PW_CONFIRM);
            WipeString<wchar_t> wipeRepeat{repeated};
            if (typed != repeated) {
                style.feedback(core::UiI18n::trWCstr(L"两次输入的主密码不一致。", L"Passwords do not match."), true);
                SetFocus(child(IDC_PW_CONFIRM));
                return;
            }
        }
        auto password = WinUtils::wstringToUtf8(typed);
        WipeString<char> wipe{password};
        if (restoring) {
            if (!confirm(core::UiI18n::trWCstr(L"合并时不覆盖现有记录。新条目将保留置顶和隐藏状态。确认恢复？", L"Merge without overwriting existing records? New entries keep their pinned and hidden status."))) return;
            ClipboardManager::PasswordSession::ImportResult result;
            if (!session.restoreBackup(archivePath, password, result, error)) { failure(); return; }
            manager.refreshPasswordProtection();
            selectedFilterKey_ = kFilterAllKey;
            SetDlgItemTextW(window, IDC_PW_SEARCH, L"");
            mode(false);
            const auto message = core::UiI18n::trFmtW(
                L"恢复新增 {0} 条，重复 {1} 条，跳过 {2} 条", L"Restored {0}, duplicates {1}, skipped {2}",
                {std::to_wstring(result.added), std::to_wstring(result.duplicates), std::to_wstring(result.invalid)});
            core::EventBus::instance().publish(core::ShowToastEvent{message});
        } else {
            if (session.backupEnabled() && !confirm(core::UiI18n::trWCstr(L"更新自动备份目录和主密码？已有备份仍需原主密码才能恢复。", L"Update the backup folder and master password? Older backups still need their original passwords."))) return;
            if (!session.configureBackup(archivePath, password, error)) { failure(); return; }
            archivePage(false);
            style.feedback(core::UiI18n::trWCstr(L"已保存设置并完成备份", L"Settings and backup saved"));
        }
    }

    void init() {
        activeDialog = window;
        core::KeyboardHook::setPrivateInputWindow(window);
        if (!createExtraControls()) {
            warn("pwError");
            EndDialog(window, IDCANCEL);
            return;
        }
        // Keep the folder picker and confirmation in the form's keyboard order.
        constexpr UINT reorder = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(child(IDC_PW_EDIT_ENTRY), child(IDC_PW_CAT_FILTER), 0, 0, 0, 0, reorder);
        SetWindowPos(child(IDC_PW_PIN), child(IDC_PW_LIST), 0, 0, 0, 0, reorder);
        SetWindowPos(child(IDC_PW_HIDE), child(IDC_PW_PIN), 0, 0, 0, 0, reorder);
        SetWindowPos(child(IDC_PW_BROWSE), child(IDC_PW_NAME), 0, 0, 0, 0, reorder);
        SetWindowPos(child(IDC_PW_CONFIRM), child(IDC_PW_SECRET), 0, 0, 0, 0, reorder);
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
        SendDlgItemMessageW(window, IDC_PW_CAT_EDIT, CB_LIMITTEXT, 64, 0);
        SendDlgItemMessageW(window, IDC_PW_SECRET, EM_SETLIMITTEXT, 32767, 0);
        SendDlgItemMessageW(window, IDC_PW_CONFIRM, EM_SETLIMITTEXT, 32767, 0);
        SendDlgItemMessageW(window, IDC_PW_SEARCH, EM_SETCUEBANNER, TRUE, reinterpret_cast<LPARAM>(trOr("pwSearchCat", L"搜索描述或分类", L"Search description or category").c_str()));
        SendDlgItemMessageW(window, IDC_PW_NAME, EM_SETCUEBANNER, TRUE, reinterpret_cast<LPARAM>(tr("pwPlaceholder").c_str()));
        SetDlgItemTextW(window, IDC_PW_IMPORT, trOr("pwImport", L"导入", L"Import").c_str());
        SetDlgItemTextW(window, IDC_PW_CAT_LABEL, trOr("pwCategory", L"分类（可选）", L"Category (optional)").c_str());
        label(IDC_PW_NEW, "pwNew");
        label(IDC_PW_LOCK, "pwLock");
        label(IDC_PW_DELETE, "pwDelete");
        label(IDC_PW_EMPTY, "pwEmpty");
        label(IDC_PW_NAME_LABEL, "pwName");
        label(IDC_PW_SECRET_LABEL, "pwSecret");
        if (!session.load()) {
            MessageBoxW(window, core::UiI18n::trWCstr(
                L"无法打开密码库。若已重装系统，请保留原目录，在全新便携目录运行程序，打开密码库，选择「备份与恢复」并从加密备份恢复。",
                L"Cannot open the vault. If Windows was reinstalled, keep the original folder intact. Run a fresh portable copy in a new folder, open the vault and use Backup and restore to load an encrypted backup."),
                tr("filterPassword").c_str(), MB_ICONWARNING | MB_OK);
            EndDialog(window, IDCANCEL);
            return;
        }
        if (!SetTimer(window, kPoll, 250, nullptr)) {
            warn("pwError");
            EndDialog(window, IDCANCEL);
            return;
        }
        mode(sourceId != 0);
        SetForegroundWindow(window);
    }

    void save() {
        const auto name = WinUtils::wstringToUtf8(read(IDC_PW_NAME));
        const auto cat = WinUtils::wstringToUtf8(read(IDC_PW_CAT_EDIT));
        if (editingEntry) {
            if (!session.updateMetadata(row, name, cat)) {
                style.feedback(trOr("pwEditEntryFailed",
                    L"保存失败。请检查描述和分类的长度、是否包含密码，或条目是否重复。",
                    L"Could not save. Check the length, remove the password and avoid a duplicate entry.").c_str(), true);
                SetFocus(child(IDC_PW_NAME));
                return;
            }
            if (isCategory(selectedFilterKey_) || selectedFilterKey_ == kFilterNoneKey) {
                const auto& category = session.category(row);
                selectedFilterKey_ = category.empty() ? kFilterNoneKey : WinUtils::utf8ToWstring(category);
            }
            mode(false);
            if (!selectRow() && GetWindowTextLengthW(child(IDC_PW_SEARCH))) {
                SetDlgItemTextW(window, IDC_PW_SEARCH, L"");
                selectRow();
            }
            buttons();
            SetFocus(child(IDC_PW_LIST));
            return;
        }
        if (sourceId) {
            if (manager.passwordSourceBusy(sourceId)) { warn("pwQueue"); return; }
            auto item = manager.getItem(sourceId);
            if (!item.is_object() || item.value("kind", "") != "text" ||
                item.value("updatedAt", uint64_t{0}) != updatedAt ||
                !item.contains("text") || !item["text"].is_string()) { warn("pwError"); return; }
            auto& original = item["text"].get_ref<std::string&>();
            WipeString<char> wipe{original};
            if (!ClipboardManager::PasswordSession::valid(name, original) ||
                !ClipboardManager::PasswordSession::validCategory(cat, original)) { style.feedback(tr("pwInvalid"), true); return; }
            if (!session.add(name, original, cat)) { warn("pwError"); return; }
            // Keep the encrypted copy even if the ordinary record changed or the disk write failed.
            const int removed = manager.removeProtectedSource(sourceId, original);
            sourceId = 0;
            if (removed != 1) warn("pwPartial");
        } else {
            auto typed = read(IDC_PW_SECRET);
            WipeString<wchar_t> wipeWide{typed};
            auto value = WinUtils::wstringToUtf8(typed);
            WipeString<char> wipe{value};
            if (!ClipboardManager::PasswordSession::valid(name, value) ||
                !ClipboardManager::PasswordSession::validCategory(cat, value)) { style.feedback(tr("pwInvalid"), true); return; }
            if (!session.add(name, value, cat)) { warn("pwError"); return; }
        }
        manager.refreshPasswordProtection();
        SetDlgItemTextW(window, IDC_PW_SEARCH, L"");
        mode(false);
    }

    void runImport() {
        core::FileDialogRequest req;
        req.mode = core::FileDialogMode::OpenFile;
        req.ownerHwnd = window;
        req.title = trOr("pwImportTitle", L"选择要导入的密码文件 (CSV / JSON)", L"Select Password File to Import (CSV / JSON)");
        req.filters = {
            {trOr("pwImportFilterAll", L"密码导入文件 (*.csv;*.json;*.txt)", L"Password Files (*.csv;*.json;*.txt)"), L"*.csv;*.json;*.txt"},
            {L"CSV (*.csv)", L"*.csv"},
            {L"JSON (*.json)", L"*.json"},
            {trOr("pwImportFilterAny", L"所有文件 (*.*)", L"All Files (*.*)"), L"*.*"},
        };
        const auto pick = core::OutOfProcessFileDialog::pickOpenFile(req);
        if (!pick.accepted || pick.selectedPath.empty()) return;

        ClipboardManager::PasswordSession::ImportPreview preview;
        std::string parseErr;
        if (!session.previewImportFile(pick.selectedPath, preview, parseErr)) {
            const std::wstring msg = isZh()
                ? (L"解析导入文件失败：" + WinUtils::utf8ToWstring(parseErr) + L"\n支持 Tools3000 JSON、Bitwarden JSON/CSV、Chrome/Edge CSV、通用 CSV 及无表头 2/3 列文件（上限 4 MiB）。")
                : (L"Failed to parse import file: " + WinUtils::utf8ToWstring(parseErr));
            MessageBoxW(window, msg.c_str(), tr("filterPassword").c_str(), MB_ICONWARNING | MB_OK);
            return;
        }

        std::wstring defaultCatW;
        if (isCategory(selectedFilterKey_)) {
            defaultCatW = selectedFilterKey_;
        }
        std::wstring confirmMsg;
        if (isZh()) {
            confirmMsg = L"文件：" + pick.selectedPath.filename().wstring() +
                         L"\n识别格式：" + WinUtils::utf8ToWstring(preview.formatLabel) +
                         L"\n可导入：" + std::to_wstring(preview.validCount) + L" 条" +
                         L"\n跳过异常：" + std::to_wstring(preview.skippedCount) + L" 条";
            if (!defaultCatW.empty()) {
                confirmMsg += L"\n无分类条目将自动归入：「" + defaultCatW + L"」";
            }
            if (!preview.skippedReasons.empty()) {
                confirmMsg += L"\n\n跳过原因（不含明文密码）：";
                for (const auto& r : preview.skippedReasons) confirmMsg += L"\n- " + WinUtils::utf8ToWstring(r);
            }
            if (!preview.previewLabels.empty()) {
                confirmMsg += L"\n\n前 " + std::to_wstring(preview.previewLabels.size()) + L" 条预览（描述与分类，隐藏项不展示）：";
                for (const auto& l : preview.previewLabels) confirmMsg += L"\n• " + WinUtils::utf8ToWstring(l);
            }
            confirmMsg += L"\n\n确认导入？导入完成后建议及时删除原明文文件。";
        } else {
            confirmMsg = L"File: " + pick.selectedPath.filename().wstring() +
                         L"\nFormat: " + WinUtils::utf8ToWstring(preview.formatLabel) +
                         L"\nValid: " + std::to_wstring(preview.validCount) +
                         L"\nSkipped: " + std::to_wstring(preview.skippedCount);
            if (!defaultCatW.empty()) confirmMsg += L"\nDefault category for uncategorized: " + defaultCatW;
            confirmMsg += L"\n\nProceed with import? Delete the plaintext file afterwards.";
        }
        if (preview.validCount == 0) {
            MessageBoxW(window, confirmMsg.c_str(), tr("filterPassword").c_str(), MB_ICONINFORMATION | MB_OK);
            return;
        }
        if (MessageBoxW(window, confirmMsg.c_str(), tr("filterPassword").c_str(),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON1) != IDYES || !unlocked()) {
            return;
        }

        ClipboardManager::PasswordSession::ImportResult result;
        std::string importErr;
        if (!session.importFromFile(pick.selectedPath, WinUtils::wstringToUtf8(defaultCatW), result, importErr)) {
            warn("pwError");
            return;
        }
        manager.refreshPasswordProtection();
        refresh();
        const std::wstring summary = isZh()
            ? (L"导入完成：新增 " + std::to_wstring(result.added) +
               L" 条，重复 " + std::to_wstring(result.duplicates) +
               L" 条，跳过 " + std::to_wstring(result.invalid) + L" 条；请记得删除原明文文件。")
            : (L"Imported " + std::to_wstring(result.added) +
               L", duplicates " + std::to_wstring(result.duplicates) +
               L", skipped " + std::to_wstring(result.invalid) + L". Delete the plaintext file.");
        style.feedback(summary);
        showBackupIssue();
        core::EventBus::instance().publish(core::ShowToastEvent{summary});
    }

    void complete(State result) {
        const auto action = pending;
        auto deleting = std::move(pendingDelete);
        pendingDelete.clear();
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
        case Action::Archive:
            archivePage(false);
            break;
        case Action::Import:
            runImport();
            break;
        case Action::Copy:
            if (closing || !session.copy(row)) {
                warn("pwError");
                return;
            }
            EndDialog(window, IDOK);
            core::EventBus::instance().publish(core::ShowToastEvent{tr("pwCopied")});
            break;
        case Action::EditEntry:
            mode(true, true);
            break;
        case Action::Pin:
        case Action::Hide: {
            const bool ok = action == Action::Pin ? session.togglePin(row) : session.toggleHidden(row);
            if (!ok) { warn("pwError"); break; }
            refresh();
            selectRow();
            buttons();
            showBackupIssue();
            break;
        }
        case Action::Delete: {
            if (deleting.empty() || selectedRows() != deleting) break;
            const auto prompt = deleting.size() == 1 ? tr("pwDeleteConfirm") :
                trOr("pwBatchDeleteConfirm", L"确认删除所选密码条目？此操作无法撤销。",
                     L"Delete the selected password entries? This cannot be undone.") +
                L"\n\n" + trOr("pwSelectedCount", L"已选 ", L"Selected: ") + std::to_wstring(deleting.size());
            if (MessageBoxW(window, prompt.c_str(), tr("filterPassword").c_str(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES &&
                live() && unlocked() && selectedRows() == deleting) {
                if (!session.removeMany(deleting)) warn("pwError");
                else {
                    manager.refreshPasswordProtection();
                    refresh(false);
                    showBackupIssue();
                }
            }
            break;
        }
        default:
            break;
        }
    }

    void request(Action action) {
        if (pending != Action::None || !live()) return;
        if (action == Action::Copy || action == Action::Delete || action == Action::EditEntry || action == Action::Pin || action == Action::Hide) {
            auto rows = selectedRows();
            if (rows.empty()) return;
            if (action == Action::Delete) pendingDelete = std::move(rows);
            else if (rows.size() == 1) row = rows.front();
            else return;
        }
        if (action == Action::Save) {
            const auto description = read(IDC_PW_NAME);
            if (description.find_first_not_of(L" \t\r\n") == std::wstring::npos ||
                (!editingEntry && !sourceId && !GetWindowTextLengthW(child(IDC_PW_SECRET)))) {
                style.feedback(tr("pwInvalid"), true);
                return;
            }
            if (sourceId && manager.passwordSourceBusy(sourceId)) {
                style.feedback(tr("pwQueue"), true);
                return;
            }
        }
        pending = action;
        // A cached copy grant must not authorize a fresh master password and bulk export.
        if (action != Action::Archive && unlocked()) { complete(State::Verified); return; }
        style.feedback(tr("pwWaiting"));
        buttons();
        const auto result = verification.begin();
        if (result != State::Waiting) complete(result);
    }

    void tick() {
        if (polling || closing) return;
        if (!live()) { EndDialog(window, IDCANCEL); return; }
        if (pending == Action::None) {
            if (wasUnlocked && !unlocked()) {
                if (archive || editingEntry) mode(false);
                else { status(); buttons(); }
            }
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
        if (result == State::Verified && !session.acceptVerification()) return;
        complete(result);
    }

    void command(int id, int code) {
        if (id == IDC_PW_DISMISS) { closing = true; EndDialog(window, IDCANCEL); return; }
        if (id == IDCANCEL) {
            if (restoring && unlocked()) archivePage(false);
            else if (editing && !sourceId && pending == Action::None) mode(false);
            else { closing = true; EndDialog(window, IDCANCEL); }
            return;
        }
        if (pending != Action::None || !live()) return;
        if (archive) {
            if (code == BN_CLICKED) archiveCommand(id);
            return;
        }
        if (id == IDC_PW_ARCHIVE && !editing) { request(Action::Archive); return; }
        if (id == IDC_PW_SEARCH && code == EN_CHANGE && !editing) refresh();
        if (id == IDC_PW_CAT_FILTER && code == CBN_SELCHANGE && !editing) {
            const auto sel = SendMessageW(child(IDC_PW_CAT_FILTER), CB_GETCURSEL, 0, 0);
            if (sel >= 0 && static_cast<size_t>(sel) < filterKeys_.size()) {
                selectedFilterKey_ = filterKeys_[static_cast<size_t>(sel)];
                refresh();
            }
        }
        if (id == IDC_PW_LIST && code == LBN_SELCHANGE) buttons();
        if (id == IDC_PW_IMPORT && !editing) request(Action::Import);
        if (id == IDC_PW_NEW && !editing) mode(true);
        if (id == IDC_PW_LOCK) {
            session.lock();
            status();
            buttons();
        }
        if (id == IDC_PW_EDIT_ENTRY && !editing && code == BN_CLICKED) request(Action::EditEntry);
        if (id == IDC_PW_PIN && !editing && code == BN_CLICKED) request(Action::Pin);
        if (id == IDC_PW_HIDE && !editing && code == BN_CLICKED) request(Action::Hide);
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
            case WM_VKEYTOITEM:
                if (reinterpret_cast<HWND>(lp) != dlg->child(IDC_PW_LIST) ||
                    dlg->editing || dlg->pending != Action::None) return -1;
                if (LOWORD(wp) == 'A' && (GetKeyState(VK_CONTROL) & 0x8000)) {
                    SendMessageW(dlg->child(IDC_PW_LIST), LB_SETSEL, TRUE, -1);
                    dlg->buttons();
                    return -2;
                }
                if (LOWORD(wp) == VK_DELETE) {
                    dlg->request(Action::Delete);
                    return -2;
                }
                return -1;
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
