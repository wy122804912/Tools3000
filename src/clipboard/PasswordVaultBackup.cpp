#include "clipboard/PasswordVault.h"
#include "clipboard/VaultArchive.h"
#include "core/backup/BackupCrypto.h"
#include <nlohmann/json.hpp>
#include <chrono>
#include <unordered_set>

namespace tools3000::clipboard {
namespace {
using Json = nlohmann::json;
using Crypto = core::backup::BackupCrypto;
constexpr size_t maxBytes = 16u * 1024u * 1024u;
constexpr size_t maxEntries = 5000;

struct RestoreBuffer {
    Json document;
    std::vector<PasswordVault::ImportedEntry> rows;
    ~RestoreBuffer() {
        if (document.is_object() && document.contains("entries")) {
            for (auto& row : document["entries"]) {
                if (row.is_object() && row.contains("secret") && row["secret"].is_string()) {
                    WipeString<char> clear{row["secret"].get_ref<std::string&>()};
                }
            }
        }
        for (auto& row : rows) {
            WipeString<char> clear{row.secret};
        }
    }
};
}

bool PasswordVault::backupEnabled() const {
    return !path_.empty() && VaultArchive::enabled(path_.parent_path());
}
std::filesystem::path PasswordVault::backupDirectory() const {
    if (!loaded_ || !passwordAccess().active(GetTickCount64())) return {};
    return VaultArchive::directory(path_.parent_path());
}
const std::string& PasswordVault::backupError() const { return backupError_; }

bool PasswordVault::disableBackup() {
    if (!loaded_ || !passwordAccess().active(GetTickCount64()) ||
        !VaultArchive::disable(path_.parent_path())) return false;
    backupError_.clear();
    return true;
}

bool PasswordVault::configureBackup(const std::filesystem::path& target, std::string_view password, std::string& error) {
    return writeBackup(&target, password, error);
}

bool PasswordVault::backupNow(std::string& error) {
    return writeBackup(nullptr, {}, error);
}

bool PasswordVault::writeBackup(const std::filesystem::path* target, std::string_view password, std::string& error) try {
    error = "请重新完成 Windows 验证。";
    if (!loaded_ || !passwordAccess().active(GetTickCount64())) return false;
    error = "密码库超过备份容量或有条目无法读取，未写入不完整的备份。";
    if (entries_.size() > maxEntries) return false;
    const auto now = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::system_clock::now().time_since_epoch()).count();
    std::string payload = R"({"version":1,"deviceName":"Windows","updatedAtMs":)" +
                          std::to_string(now) + R"(,"entries":[)";
    WipeString<char> clearPayload{payload};
    payload.reserve(maxBytes);
    for (const auto& item : entries_) {
        if (!passwordAccess().active(GetTickCount64())) return false;
        std::string secret;
        WipeString<char> clearSecret{secret};
        if (!Crypto::dpapiUnprotectUtf8(item.encrypted, secret) || !valid(item.description, secret) ||
            !validCategory(item.category, secret)) return false;
        const auto id = Crypto::sha256Hex(item.encrypted);
        if (id.empty()) return false;
        Json row{{"id", id}, {"description", item.description}, {"category", item.category},
                 {"hidden", item.hidden}, {"pinned", item.pinned}};
        row["secret"] = secret;
        WipeString<char> clearRow{row["secret"].get_ref<std::string&>()};
        auto encoded = row.dump();
        WipeString<char> clearEncoded{encoded};
        if (payload.size() + encoded.size() + 3 > maxBytes) return false;
        if (payload.back() != '[') payload += ',';
        payload += encoded;
    }
    payload += "]}";
    if (!passwordAccess().active(GetTickCount64())) return false;
    error.clear();
    const auto dir = path_.parent_path();
    const bool ok = target ? VaultArchive::configure(dir, *target, password, payload, error)
                           : VaultArchive::save(dir, payload, error);
    if (ok && &error != &backupError_) backupError_ = error;
    else if (error.empty()) error = "写入加密备份失败，请检查备份目录。";
    return ok;
} catch (...) {
    error = "生成加密备份失败。";
    return false;
}

bool PasswordVault::restoreBackup(const std::filesystem::path& file, std::string_view password,
                                  ImportSummary& summary, std::string& error) try {
    summary = {};
    error = "请重新完成 Windows 验证。";
    if (!loaded_ || !passwordAccess().active(GetTickCount64())) return false;
    std::string bytes;
    WipeString<char> clear{bytes};
    if (!VaultArchive::read(file, password, bytes, error)) return false;
    error = "备份格式无效或含不兼容的条目，未恢复。";
    RestoreBuffer data;
    data.document = Json::parse(bytes, [](int depth, Json::parse_event_t, Json&) {
        if (depth > 8) throw std::invalid_argument("depth");
        return true;
    });
    auto& doc = data.document;
    if (!doc.is_object() || !doc.contains("version") || !doc.at("version").is_number_integer() || doc.at("version") != 1 ||
        !doc.contains("entries") || !doc["entries"].is_array() || doc["entries"].size() > maxEntries) return false;
    data.rows.reserve(doc["entries"].size());
    std::unordered_set<std::string> ids;
    for (const auto& row : doc["entries"]) {
        const auto id = row.at("id").get<std::string>();
        if (id.empty() || !ids.insert(id).second) return false;
        auto& item = data.rows.emplace_back();
        item.description = row.at("description").get<std::string>();
        item.category = row.value("category", "");
        item.hidden = row.value("hidden", false);
        item.pinned = !item.hidden && row.value("pinned", false);
        item.secret = row.at("secret").get_ref<const std::string&>();
        if (!valid(item.description, item.secret) || !validCategory(item.category, item.secret)) return false;
    }
    error = "恢复失败，请检查验证状态、容量和可写权限。";
    if (!importBatch(data.rows, {}, summary, true)) return false;
    error.clear();
    return true;
} catch (...) {
    error = "无法读取备份，已取消恢复。";
    return false;
}
}  // namespace tools3000::clipboard
