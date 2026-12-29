#include "clipboard/PasswordVault.h"
#include "clipboard/ClipboardRustFfi.h"
#include "common/AtomicFile.h"
#include <atomic>
#include <memory>
#include <unordered_set>
#include "core/backup/BackupCrypto.h"
#include <nlohmann/json.hpp>
#include <fstream>

namespace tools3000::clipboard {
namespace {
using Crypto = tools3000::core::backup::BackupCrypto;
constexpr size_t kFileLimit = 16 * 1024 * 1024;
// Clipboard forwarding can discard every registered format. Match on content too,
// independently of the originating HWND, clipboard sequence or verification lease.
struct HistoryFilter {
    std::string key;
    std::unordered_set<std::string> tags;
    bool unavailable = false;
    ~HistoryFilter() { SecureZeroMemory(key.data(), key.size()); }
};

std::shared_mutex historyWrites;
std::filesystem::path boundPath;
std::atomic<std::shared_ptr<const HistoryFilter>> historyFilter;

std::string contentTag(const std::string& key, std::string_view text) {
    // Windows may represent an LF as CRLF after redirection. Preserve case, spaces and lone CRs.
    std::string normalized;
    WipeString<char> wipe{normalized};
    if (text.find("\r\n") != std::string_view::npos) {
        normalized.reserve(text.size());
        for (size_t i = 0; i < text.size(); ++i) {
            if (text[i] == '\r' && i + 1 < text.size() && text[i + 1] == '\n') continue;
            normalized.push_back(text[i]);
        }
        text = normalized;
    }
    return Crypto::hmacSha256Hex(reinterpret_cast<const uint8_t*>(key.data()), key.size(),
                                 reinterpret_cast<const uint8_t*>(text.data()), text.size());
}

int32_t protectedUtf8(const char* data, size_t size) noexcept {
    return data && size && PasswordVault::protectedText({data, size}) ? 1 : 0;
}

bool validUtf8(std::string_view value) {
    return !value.empty() && value.find('\0') == std::string_view::npos &&
           MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.data(),
                               static_cast<int>(value.size()), nullptr, 0) > 0;
}
}

bool PasswordVault::protectedText(std::string_view value) noexcept {
    const auto filter = historyFilter.load();
    if (!filter || value.empty()) return false;
    if (filter->unavailable) return true; // A damaged vault must not silently turn off protection.
    if (filter->tags.empty()) return false;
    try {
        const auto tag = contentTag(filter->key, value);
        return tag.empty() || filter->tags.contains(tag);
    } catch (...) {
        return true; // Do not throw across the Rust ABI.
    }
}

std::shared_lock<std::shared_mutex> PasswordVault::guardHistoryWrite() {
    return std::shared_lock(historyWrites);
}

void PasswordVault::publishFilter() const {
    if (boundPath.empty() || path_ != boundPath) return;
    auto index = std::make_shared<HistoryFilter>();
    index->unavailable = !loaded_;
    index->key = filterKey_;
    for (const auto& entry : entries_) index->tags.insert(entry.tag);
    historyFilter.store(std::move(index));
    t3k_clip_set_password_filter(protectedUtf8);
}

void PasswordVault::bindHistory(const std::filesystem::path& directory) {
    std::unique_lock guard(historyWrites);
    PasswordVault vault(directory);
    boundPath = vault.path_;
    if (vault.load() && vault.legacy_) {
        // Legacy vaults have no tags. Derive them once for the private filter, never
        // dispatch a password to a caller. Only an authenticated action upgrades the file.
        vault.loaded_ = vault.prepareTags(vault.entries_);
    }
    vault.publishFilter();
}

void PasswordVault::unbindHistory() {
    std::unique_lock guard(historyWrites);
    t3k_clip_set_password_filter(nullptr);
    historyFilter.store(nullptr);
    boundPath.clear();
}

bool PasswordVault::prepareTags(std::vector<Entry>& rows) {
    if (filterKey_.empty()) {
        uint8_t bytes[32]{};
        if (!Crypto::generateRandomBytes(bytes, sizeof(bytes))) return false;
        filterKey_ = Crypto::base64Encode(bytes, sizeof(bytes));
        SecureZeroMemory(bytes, sizeof(bytes));
        if (filterKey_.empty()) return false;
    }
    for (auto& entry : rows) {
        if (!entry.tag.empty()) continue;
        std::string transient;
        WipeString<char> wipe{transient};
        if (!Crypto::dpapiUnprotectUtf8(entry.encrypted, transient) || !validUtf8(transient)) return false;
        entry.tag = contentTag(filterKey_, transient);
        if (entry.tag.empty()) return false;
    }
    return true;
}

PasswordAccess& passwordAccess() {
    static PasswordAccess access;
    return access;
}

uint64_t PasswordAccess::generation() const {
    std::lock_guard guard(mutex_);
    return generation_;
}

bool PasswordAccess::verified(uint64_t requestGeneration, uint64_t tick) {
    std::lock_guard guard(mutex_);
    if (requestGeneration != generation_) return false;
    expires_ = tick + lifetimeMs;
    return true;
}

bool PasswordAccess::active(uint64_t tick) const {
    std::lock_guard guard(mutex_);
    return tick < expires_ && expires_ - tick <= lifetimeMs;
}

void PasswordAccess::lock() {
    std::lock_guard guard(mutex_);
    ++generation_;
    expires_ = 0;
}

PasswordVault::PasswordVault(const std::filesystem::path& directory) {
    if (!directory.empty()) path_ = directory / L"passwords.dpapi";
}

bool PasswordVault::valid(std::string_view label, std::string_view value) {
    return label.size() <= 512 && label.find_first_not_of(" \t\r\n") != std::string_view::npos &&
           label.find_first_of("\t\r\n") == std::string_view::npos &&
           value.size() <= 512 * 1024 && validUtf8(label) && validUtf8(value) &&
           label.find(value) == std::string_view::npos;
}

std::string PasswordVault::normalizeCategory(std::string_view raw) {
    size_t start = 0;
    while (start < raw.size() && (raw[start] == ' ' || raw[start] == '\t' || raw[start] == '\r' || raw[start] == '\n')) ++start;
    size_t end = raw.size();
    while (end > start && (raw[end - 1] == ' ' || raw[end - 1] == '\t' || raw[end - 1] == '\r' || raw[end - 1] == '\n')) --end;
    return std::string(raw.substr(start, end - start));
}

bool PasswordVault::validCategory(std::string_view category, std::string_view value) {
    if (category.empty()) return true;
    return category.size() <= 64 &&
           category.find_first_of("\t\r\n") == std::string_view::npos &&
           validUtf8(category) &&
           (value.empty() || category.find(value) == std::string_view::npos);
}

bool PasswordVault::load() {
    loaded_ = false;
    entries_.clear();
    legacy_ = false;
    filterKey_.clear();
    if (path_.empty() || common::pathContainsReparsePoint(path_.wstring())) return false;
    std::error_code ec;
    if (!std::filesystem::exists(path_, ec)) return loaded_ = !ec;
    const auto len = std::filesystem::file_size(path_, ec);
    if (ec || !len || len > kFileLimit) return false;
    std::ifstream file(path_, std::ios::binary);
    std::string bytes(static_cast<size_t>(len), '\0'), index;
    if (!file.read(bytes.data(), static_cast<std::streamsize>(len)) ||
        !Crypto::dpapiUnprotectUtf8(bytes, index)) return false;
    // The outer envelope protects labels and ordering. Each password stays sealed during browsing.
    const auto doc = nlohmann::json::parse(index, nullptr, false);
    if (!doc.is_object() || !doc.contains("version") || doc["version"] != 1 ||
        !doc.contains("entries") || !doc["entries"].is_array()) return false;
    if (doc.contains("matchKey")) {
        if (!doc["matchKey"].is_string()) return false;
        filterKey_ = doc["matchKey"].get<std::string>();
        if (filterKey_.size() != 44) return false;
    } else {
        legacy_ = !doc["entries"].empty();
    }
    std::vector<Entry> rows;
    for (const auto& row : doc["entries"]) {
        if (!row.contains("description") || !row["description"].is_string() ||
            !row.contains("encrypted") || !row["encrypted"].is_string()) return false;
        Entry e{row["description"].get<std::string>(), row["encrypted"].get<std::string>(), {}, {}};
        if ((row.contains("hidden") && !row["hidden"].is_boolean()) ||
            (row.contains("pinned") && !row["pinned"].is_boolean())) return false;
        e.hidden = row.value("hidden", false);
        e.pinned = !e.hidden && row.value("pinned", false);
        if (row.contains("category")) {
            if (!row["category"].is_string()) return false;
            e.category = normalizeCategory(row["category"].get<std::string>());
            if (!validCategory(e.category)) return false;
        }
        if (!legacy_) {
            if (!row.contains("matchTag") || !row["matchTag"].is_string()) return false;
            e.tag = row["matchTag"].get<std::string>();
            if (e.tag.size() != 64) return false;
        }
        if (!validUtf8(e.description) || !e.encrypted.starts_with("dpapi:v1:")) return false;
        rows.push_back(std::move(e));
    }
    entries_ = std::move(rows);
    loaded_ = true;
    return true;
}

bool PasswordVault::commit(std::vector<Entry> entries) {
    if (!loaded_ || !passwordAccess().active(GetTickCount64())) return false;
    if (!prepareTags(entries)) return false;
    auto rows = nlohmann::json::array();
    for (const auto& e : entries)
        rows.push_back({{"description", e.description}, {"encrypted", e.encrypted}, {"matchTag", e.tag}, {"category", e.category},
                        {"pinned", e.pinned}, {"hidden", e.hidden}});
    const nlohmann::json index{{"version", 1}, {"matchKey", filterKey_}, {"entries", std::move(rows)}};
    std::string bytes;
    if (!Crypto::dpapiProtectUtf8(index.dump(), bytes) || bytes.empty() || bytes.size() > kFileLimit ||
        !common::ensureDirectorySafeNoReparse(path_.parent_path().wstring())) return false;
    std::unique_lock guard(historyWrites);
    if (!passwordAccess().active(GetTickCount64()) ||
        !common::atomicWriteFileWithFlush(path_.wstring(), bytes)) return false;
    entries_ = std::move(entries);
    legacy_ = false;
    publishFilter();
    guard.unlock();
    // A failed secondary write must never roll back a successful local edit.
    backupError_.clear();
    try {
        if (backupEnabled()) backupNow(backupError_);
    } catch (...) {
        backupError_ = "自动备份失败，请检查备份目录后重新备份。";
    }
    return true;
}

bool PasswordVault::add(std::string_view label, std::string_view value, std::string_view category) {
    const std::string cleanCategory = normalizeCategory(category);
    if (!loaded_ || !passwordAccess().active(GetTickCount64()) || !valid(label, value) || !validCategory(cleanCategory, value)) return false;
    std::string encrypted;
    if (!Crypto::dpapiProtectUtf8(value, encrypted) || encrypted.empty()) return false;
    auto next = entries_;
    if (!prepareTags(next)) return false;
    auto tag = contentTag(filterKey_, value);
    if (tag.empty()) return false;
    next.insert(next.begin(), {std::string(label), std::move(encrypted), std::move(tag), cleanCategory});
    return commit(std::move(next));
}

bool PasswordVault::updateMetadata(size_t i, std::string_view description, std::string_view category) {
    if (!loaded_ || i >= entries_.size() || !passwordAccess().active(GetTickCount64())) return false;
    const auto& original = entries_[i];
    const auto label = description == original.description ? original.description : normalizeCategory(description);
    const auto cleanCategory = normalizeCategory(category);
    if (label == original.description && cleanCategory == original.category) return true;
    // Use the same validation and duplicate key as batch import. Never send the secret to the UI.
    {
        std::string secret;
        WipeString<char> wipe{secret};
        if (!Crypto::dpapiUnprotectUtf8(original.encrypted, secret) ||
            !valid(label, secret) || !validCategory(cleanCategory, secret)) return false;
    }
    auto next = entries_;
    if (label != original.description) {
        if (!prepareTags(next)) return false;
        for (const auto& entry : next) {
            if (entry.description == label && entry.tag == next[i].tag) return false;
        }
    }
    next[i].description = label;
    next[i].category = cleanCategory;
    return commit(std::move(next));
}

bool PasswordVault::togglePin(size_t i) {
    if (!loaded_ || i >= entries_.size() || !passwordAccess().active(GetTickCount64())) return false;
    auto next = entries_;
    next[i].pinned = !next[i].pinned;
    next[i].hidden = false;
    return commit(std::move(next));
}

bool PasswordVault::toggleHidden(size_t i) {
    if (!loaded_ || i >= entries_.size() || !passwordAccess().active(GetTickCount64())) return false;
    auto next = entries_;
    next[i].hidden = !next[i].hidden;
    next[i].pinned = false;
    return commit(std::move(next));
}

bool PasswordVault::setCategory(size_t i, std::string_view category) {
    return i < entries_.size() && updateMetadata(i, entries_[i].description, category);
}

bool PasswordVault::importBatch(const std::vector<ImportedEntry>& items, std::string_view defaultCategory, ImportSummary& outSummary, bool strict) {
    outSummary = {};
    const std::string cleanDefault = normalizeCategory(defaultCategory);
    if (!loaded_ || !passwordAccess().active(GetTickCount64()) || !validCategory(cleanDefault)) return false;
    if (items.empty()) return true;

    auto next = entries_;
    if (!prepareTags(next)) return false;
    std::unordered_set<std::string> dedupe;
    dedupe.reserve(next.size() + items.size());
    for (const auto& e : next) {
        dedupe.insert(e.description + '\0' + e.tag);
    }

    constexpr size_t kMaxTotalEntries = 5000;
    std::vector<Entry> addedEntries;
    for (const auto& item : items) {
        std::string cat = normalizeCategory(item.category);
        if (cat.empty()) cat = cleanDefault;
        if (!valid(item.description, item.secret) || !validCategory(cat, item.secret)) {
            ++outSummary.invalid;
            continue;
        }
        auto tag = contentTag(filterKey_, item.secret);
        if (tag.empty()) {
            ++outSummary.invalid;
            continue;
        }
        std::string key = item.description + '\0' + tag;
        if (!dedupe.insert(std::move(key)).second) {
            ++outSummary.duplicates;
            continue;
        }
        if (next.size() + addedEntries.size() >= kMaxTotalEntries) {
            ++outSummary.invalid;
            continue;
        }
        std::string encrypted;
        if (!Crypto::dpapiProtectUtf8(item.secret, encrypted) || encrypted.empty()) {
            ++outSummary.invalid;
            continue;
        }
        addedEntries.push_back({item.description, std::move(encrypted), std::move(tag), std::move(cat),
                                item.pinned && !item.hidden, item.hidden});
        ++outSummary.added;
    }

    if (strict && outSummary.invalid) {
        outSummary.added = 0;
        return false;
    }
    if (addedEntries.empty()) return true;
    next.insert(next.begin(), std::make_move_iterator(addedEntries.begin()), std::make_move_iterator(addedEntries.end()));
    if (!commit(std::move(next))) {
        outSummary.added = 0;
        return false;
    }
    return true;
}

bool PasswordVault::remove(size_t i) {
    return removeMany({i});
}

bool PasswordVault::removeMany(const std::vector<size_t>& indices) {
    if (!loaded_ || !passwordAccess().active(GetTickCount64()) ||
        indices.empty() || indices.size() > entries_.size()) return false;
    std::vector<bool> removed(entries_.size());
    for (size_t index : indices) {
        if (index >= entries_.size() || removed[index]) return false;
        removed[index] = true;
    }
    std::vector<Entry> next;
    next.reserve(entries_.size() - indices.size());
    for (size_t i = 0; i < entries_.size(); ++i) {
        if (!removed[i]) next.push_back(entries_[i]);
    }
    return commit(std::move(next));
}

bool PasswordVault::use(size_t i, const std::function<bool(std::string_view)>& consumer) {
    if (!loaded_ || i >= entries_.size() || !passwordAccess().active(GetTickCount64())) return false;
    if (legacy_ && !commit(entries_)) return false;
    std::string value;
    WipeString<char> wipe{value};
    return Crypto::dpapiUnprotectUtf8(entries_[i].encrypted, value) && validUtf8(value) &&
           passwordAccess().active(GetTickCount64()) && consumer(value);
}

}  // namespace tools3000::clipboard
