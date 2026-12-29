#include "clipboard/ClipboardManager.h"
#include "clipboard/ClipboardRustFfi.h"
#include "clipboard/PasswordImportParser.h"
#include "clipboard/PasswordVault.h"
#include "clipboard/PasswordClipboardPolicy.h"
#include "common/PrivateClipboard.h"
#include "core/utils/WinUtils.h"
#include <algorithm>

namespace tools3000::clipboard {
namespace {

bool putBytes(UINT format, const void* bytes, size_t len) {
    if (!format) return false;
    HGLOBAL block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len);
    if (!block) return false;
    if (void* p = GlobalLock(block)) {
        memcpy(p, bytes, len);
        GlobalUnlock(block);
        if (SetClipboardData(format, block)) return true;
        if (void* failed = GlobalLock(block)) {
            SecureZeroMemory(failed, len);
            GlobalUnlock(block);
        }
    }
    GlobalFree(block);
    return false;
}

// A moved entry may still be the current unmarked clipboard text.
bool clearMatchingOriginal(HWND owner, const std::string& original) {
    if (!owner || !IsClipboardFormatAvailable(CF_UNICODETEXT)) return true;
    if (!OpenClipboard(owner)) return false;
    bool ok = true;
    if (IsClipboardFormatAvailable(CF_UNICODETEXT)) {
        auto text = core::WinUtils::utf8ToWstring(original);
        WipeString<wchar_t> wipe{text};
        const HANDLE handle = GetClipboardData(CF_UNICODETEXT);
        const auto* data = handle ? static_cast<const wchar_t*>(GlobalLock(handle)) : nullptr;
        if (data) {
            const auto n = GlobalSize(handle) / sizeof(wchar_t);
            const bool match = !text.empty() && n > text.size() && data[text.size()] == 0 &&
                               std::equal(text.begin(), text.end(), data);
            GlobalUnlock(handle);
            if (match) ok = EmptyClipboard() != FALSE;
        } else {
            ok = false;
        }
    }
    CloseClipboard();
    return ok;
}
}  // namespace

ClipboardManager::PasswordSession::PasswordSession(ClipboardManager& manager)
    : manager_(manager), vault_(std::make_unique<PasswordVault>(manager.getDataDir())),
      generation_(passwordAccess().generation()) {}

ClipboardManager::PasswordSession::~PasswordSession() = default;

bool ClipboardManager::PasswordSession::load() { return vault_->load(); }
size_t ClipboardManager::PasswordSession::size() const { return vault_->size(); }
const std::string& ClipboardManager::PasswordSession::description(size_t index) const {
    return vault_->description(index);
}
const std::string& ClipboardManager::PasswordSession::category(size_t index) const {
    return vault_->category(index);
}

bool ClipboardManager::PasswordSession::live() const {
    return manager_.isEnabled() && generation_ == passwordAccess().generation();
}

bool ClipboardManager::PasswordSession::active() const {
    return live() && passwordAccess().active(GetTickCount64());
}

bool ClipboardManager::PasswordSession::acceptVerification() {
    return live() && passwordAccess().verified(generation_, GetTickCount64());
}

void ClipboardManager::PasswordSession::lock() {
    manager_.lockPasswords();
    generation_ = passwordAccess().generation();
}

bool ClipboardManager::PasswordSession::valid(std::string_view name, std::string_view value) {
    return PasswordVault::valid(name, value);
}

bool ClipboardManager::PasswordSession::validCategory(std::string_view category, std::string_view value) {
    return PasswordVault::validCategory(category, value);
}

bool ClipboardManager::PasswordSession::add(std::string_view name, std::string_view value, std::string_view category) {
    return active() && vault_->add(name, value, category);
}

bool ClipboardManager::PasswordSession::pinned(size_t i) const { return vault_->pinned(i); }
bool ClipboardManager::PasswordSession::hidden(size_t i) const { return vault_->hidden(i); }

bool ClipboardManager::PasswordSession::configureBackup(const std::filesystem::path& dir, std::string_view password, std::string& error) {
    return active() && vault_->configureBackup(dir, password, error);
}
bool ClipboardManager::PasswordSession::backupNow(std::string& error) {
    return active() && vault_->backupNow(error);
}
bool ClipboardManager::PasswordSession::disableBackup() { return active() && vault_->disableBackup(); }
bool ClipboardManager::PasswordSession::backupEnabled() const { return vault_->backupEnabled(); }
std::filesystem::path ClipboardManager::PasswordSession::backupDirectory() const {
    return active() ? vault_->backupDirectory() : std::filesystem::path{};
}
const std::string& ClipboardManager::PasswordSession::backupError() const { return vault_->backupError(); }
bool ClipboardManager::PasswordSession::restoreBackup(const std::filesystem::path& file, std::string_view password,
                                                       ImportResult& result, std::string& error) {
    result = {};
    PasswordVault::ImportSummary summary;
    if (!active() || !vault_->restoreBackup(file, password, summary, error)) return false;
    result = {summary.added, summary.duplicates, summary.invalid};
    return true;
}

bool ClipboardManager::PasswordSession::previewImportFile(
    const std::filesystem::path& filePath,
    ImportPreview& outPreview,
    std::string& outError) const {
    outPreview = {};
    PasswordImportParseResult parsed;
    if (!parsePasswordImportFile(filePath, parsed, outError)) {
        parsed.wipeSecrets();
        return false;
    }
    outPreview.formatLabel = parsed.formatLabel;
    outPreview.validCount = parsed.entries.size();
    outPreview.skippedCount = parsed.skippedCount;
    outPreview.skippedReasons = parsed.skippedReasons;
    const size_t n = std::min<size_t>(5, parsed.entries.size());
    for (size_t i = 0; i < n; ++i) {
        const auto& entry = parsed.entries[i];
        if (entry.hidden) continue;
        outPreview.previewLabels.push_back(entry.category.empty() ? entry.description :
                                           "[" + entry.category + "] " + entry.description);
    }
    parsed.wipeSecrets();
    return true;
}

bool ClipboardManager::PasswordSession::importFromFile(
    const std::filesystem::path& filePath,
    std::string_view defaultCategory,
    ImportResult& outResult,
    std::string& outError) {
    outResult = {};
    if (!active()) {
        outError = "locked";
        return false;
    }
    PasswordImportParseResult parsed;
    if (!parsePasswordImportFile(filePath, parsed, outError)) {
        parsed.wipeSecrets();
        return false;
    }
    PasswordVault::ImportSummary summary;
    const bool ok = vault_->importBatch(parsed.entries, defaultCategory, summary);
    parsed.wipeSecrets();
    if (!ok) {
        outError = "commit_failed";
        return false;
    }
    outResult.added = summary.added;
    outResult.duplicates = summary.duplicates;
    outResult.invalid = summary.invalid;
    return true;
}

bool ClipboardManager::PasswordSession::updateMetadata(size_t index, std::string_view description, std::string_view category) {
    return active() && vault_->updateMetadata(index, description, category);
}

bool ClipboardManager::PasswordSession::togglePin(size_t index) {
    return active() && vault_->togglePin(index);
}

bool ClipboardManager::PasswordSession::toggleHidden(size_t index) {
    return active() && vault_->toggleHidden(index);
}

bool ClipboardManager::PasswordSession::remove(size_t index) {
    return removeMany({index});
}

bool ClipboardManager::PasswordSession::removeMany(const std::vector<size_t>& indices) {
    return active() && vault_->removeMany(indices);
}

bool ClipboardManager::PasswordSession::copy(size_t index) {
    return active() && vault_->use(index, [this](std::string_view value) {
        return active() && manager_.copyPassword(value);
    });
}

bool ClipboardManager::passwordSourceBusy(uint64_t id) const {
    const auto queue = getPasteQueueSnapshot();
    return queue.autoFilling || std::any_of(queue.items.begin(), queue.items.end(),
        [id](const auto& item) { return item.historyId == id; });
}

int ClipboardManager::removeProtectedSource(uint64_t id, const std::string& original) {
    if (!id || !isEnabled() || passwordSourceBusy(id) ||
        !passwordAccess().active(GetTickCount64())) return 0;
    const int result = t3k_clip_remove_protected_source(id, original.c_str());
    if (result != 0) {
        notifyChanged({{"deletedId", id}});
        if (!clearMatchingOriginal(m_listenerHwnd, original)) return -1;
    }
    return result;
}

bool ClipboardManager::copyPassword(std::string_view value) {
    if (!m_listenerHwnd || !isEnabled() || !passwordAccess().active(GetTickCount64()) ||
        value.empty() || value.size() > 512 * 1024 || value.find('\0') != std::string_view::npos)
        return false;
    const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.data(),
                                          static_cast<int>(value.size()), nullptr, 0);
    if (!count) return false;
    std::wstring text(count, L'\0');
    WipeString<wchar_t> wipe{text};
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.data(),
                             static_cast<int>(value.size()), text.data(), count)) return false;
    const UINT privateFmt = common::passwordClipboardFormat();
    const UINT cloud = RegisterClipboardFormatW(L"CanUploadToCloudClipboard");
    if (!privateFmt || !cloud || !m_fmtExcludeMonitor || !m_fmtViewerIgnore || !m_fmtCanIncludeHistory ||
        !OpenClipboard(m_listenerHwnd)) return false;

    bool ok = false;
    if (isEnabled() && passwordAccess().active(GetTickCount64()) && EmptyClipboard()) {
        // Set every privacy marker and arm cleanup before exposing any text.
        m_passwordClearAt = GetTickCount64() + PasswordClipboardPolicy::lifetimeMs;
        ok = SetTimer(m_listenerHwnd, IDT_PASSWORD_CLEAR, PasswordClipboardPolicy::lifetimeMs, nullptr) &&
             PasswordClipboardPolicy::publish(putBytes, privateFmt, m_fmtExcludeMonitor, m_fmtViewerIgnore,
                                              m_fmtCanIncludeHistory, cloud, text);
        if (!ok) {
            EmptyClipboard();
            KillTimer(m_listenerHwnd, IDT_PASSWORD_CLEAR);
            m_passwordSequence = 0;
        }
    }
    // Snapshot while we own the clipboard. A remote writer can replace it immediately on close.
    if (ok) {
        const DWORD seq = GetClipboardSequenceNumber();
        m_passwordSequence = seq;
        m_protectedCaptureSequence = seq;
    }
    CloseClipboard();
    return ok;
}

void ClipboardManager::clearTemporaryPassword() {
    if (!m_listenerHwnd) return;
    KillTimer(m_listenerHwnd, IDT_PASSWORD_CLEAR);
    const DWORD seq = m_passwordSequence.load();
    if (!seq || GetClipboardSequenceNumber() != seq || GetClipboardOwner() != m_listenerHwnd) {
        m_passwordSequence = 0;
        return;
    }
    bool retry = true;
    if (OpenClipboard(m_listenerHwnd)) {
        retry = PasswordClipboardPolicy::mayClear(seq, GetClipboardSequenceNumber(),
                    GetClipboardOwner() == m_listenerHwnd, common::isPasswordClipboard()) && !EmptyClipboard();
        CloseClipboard();
    }
    if (retry) SetTimer(m_listenerHwnd, IDT_PASSWORD_CLEAR, PasswordClipboardPolicy::retryMs, nullptr);
    else m_passwordSequence = 0;
}

void ClipboardManager::refreshPasswordProtection() {
    // A pre-existing row may already have cached a preview in the paste queue.
    const auto snapshot = m_pasteQueue.snapshot();
    for (const auto& item : snapshot.items) {
        const bool hidden = item.historyId ? t3k_clip_password_hidden(item.historyId) != 0
                                           : PasswordVault::protectedText(item.inlineText);
        if (hidden) m_pasteQueue.removeByQueueItemId(item.queueItemId);
    }
    notifyChanged({{"passwordFilterChanged", true}});
}

void ClipboardManager::lockPasswords() {
    passwordAccess().lock();
    m_passwordClearAt = 0;
    clearTemporaryPassword();
}

}  // namespace tools3000::clipboard
