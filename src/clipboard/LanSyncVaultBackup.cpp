#include "clipboard/LanSyncVaultBackup.h"

#include <algorithm>
#include <fstream>
#include <string>
#include <vector>

#include "common/AtomicFile.h"
#include "common/WipeString.h"
#include "core/backup/BackupCrypto.h"
#include "core/logger/Logger.h"

namespace tools3000::clipboard::lan_sync {
namespace {

using Crypto = tools3000::core::backup::BackupCrypto;
using common::WipeString;
namespace fs = std::filesystem;

constexpr size_t kMaxDeviceIdLen = 96;
constexpr size_t kMaxEntryIdLen = 128;
constexpr size_t kMaxEntryDescBytes = 512;
constexpr size_t kMaxEntrySecretBytes = 512u * 1024u;
constexpr size_t kMaxMetaBytes = 64u * 1024u;
constexpr size_t kMaxDeviceNameLen = 64;

bool isSafeIdChar(unsigned char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ||
           (ch >= 'a' && ch <= 'z') ||
           (ch >= '0' && ch <= '9') ||
           ch == '_' || ch == '-';
}

fs::path backupsRootDir(const fs::path& dataRoot) {
    return dataRoot / "lan_sync" / "mobile_vault_backups";
}

bool readFileBounded(const fs::path& filePath, size_t maxBytes, std::string& outContent) {
    outContent.clear();
    if (common::pathContainsReparsePoint(filePath.wstring())) return false;
    std::error_code ec;
    if (!fs::is_regular_file(filePath, ec) || ec) return false;
    const auto sz = fs::file_size(filePath, ec);
    if (ec || sz == 0 || sz > maxBytes) return false;
    std::ifstream ifs(filePath, std::ios::binary);
    if (!ifs) return false;
    outContent.resize(static_cast<size_t>(sz));
    if (!ifs.read(outContent.data(), static_cast<std::streamsize>(sz))) {
        outContent.clear();
        return false;
    }
    return true;
}

bool readMetaFile(const fs::path& metaPath, MobileVaultBackupMeta& outMeta) {
    std::string raw;
    if (!readFileBounded(metaPath, kMaxMetaBytes, raw)) return false;
    const auto doc = nlohmann::json::parse(raw, nullptr, false);
    if (!doc.is_object() || doc.value("version", 0) != 1) return false;
    const std::string devId = sanitizeBackupDeviceId(doc.value("deviceId", ""));
    if (devId.empty()) return false;
    outMeta.deviceId = devId;
    outMeta.deviceName = doc.value("deviceName", "").substr(0, kMaxDeviceNameLen);
    outMeta.payloadSha256 = doc.value("payloadSha256", "");
    outMeta.revision = doc.value("revision", int64_t{0});
    outMeta.entryCount = doc.value("entryCount", int64_t{0});
    outMeta.updatedAtMs = doc.value("updatedAtMs", int64_t{0});
    outMeta.backedUpAtMs = doc.value("backedUpAtMs", int64_t{0});
    return true;
}

void pruneBackupHistory(const fs::path& historyDir, size_t maxKeep, const fs::path& keepPath) {
    if (common::pathContainsReparsePoint(historyDir.wstring())) return;
    std::error_code ec;
    if (!fs::is_directory(historyDir, ec) || ec) return;

    struct SnapshotEntry {
        fs::path path;
        fs::file_time_type mtime{};
    };
    std::vector<SnapshotEntry> items;
    for (const auto& entry : fs::directory_iterator(historyDir, ec)) {
        if (ec) break;
        if (!entry.is_regular_file(ec) || ec) continue;
        if (common::pathContainsReparsePoint(entry.path().wstring())) continue;
        if (entry.path().extension() != L".dpapi") continue;
        const auto mtime = entry.last_write_time(ec);
        if (ec) {
            ec.clear();
            continue;
        }
        items.push_back({entry.path(), mtime});
    }
    if (items.size() <= maxKeep) return;

    std::sort(items.begin(), items.end(), [](const SnapshotEntry& a, const SnapshotEntry& b) {
        if (a.mtime != b.mtime) return a.mtime > b.mtime;
        return a.path.filename().wstring() > b.path.filename().wstring();
    });

    size_t kept = 0;
    for (const auto& item : items) {
        if (!keepPath.empty() && item.path == keepPath) {
            ++kept;
            continue;
        }
        if (kept < maxKeep) {
            ++kept;
            continue;
        }
        fs::remove(item.path, ec);
        ec.clear();
    }
}

bool validUtf8String(std::string_view value) noexcept {
    if (value.empty() || value.find('\0') != std::string_view::npos) return false;
    return MultiByteToWideChar(
               CP_UTF8,
               MB_ERR_INVALID_CHARS,
               value.data(),
               static_cast<int>(value.size()),
               nullptr,
               0) > 0;
}

}  // namespace

std::string sanitizeBackupDeviceId(std::string_view raw) {
    if (raw.empty() || raw.size() > kMaxDeviceIdLen) return {};
    if (raw == "." || raw == "..") return {};
    std::string out;
    out.reserve(raw.size());
    for (char ch : raw) {
        if (!isSafeIdChar(static_cast<unsigned char>(ch))) {
            return {};
        }
        out.push_back(ch);
    }
    return out;
}

bool validateMobileVaultBackupJson(const nlohmann::json& doc, std::string& outError) {
    outError.clear();
    if (!doc.is_object()) {
        outError = "invalid_json";
        return false;
    }
    if (!doc.contains("version") || !doc["version"].is_number_integer() || doc["version"].get<int>() != 1) {
        outError = "unsupported_version";
        return false;
    }
    if (!doc.contains("revision") || !doc["revision"].is_number_integer() || doc["revision"].get<int64_t>() < 0) {
        outError = "invalid_revision";
        return false;
    }
    if (!doc.contains("entries") || !doc["entries"].is_array()) {
        outError = "invalid_entries";
        return false;
    }
    const auto& entries = doc["entries"];
    if (entries.size() > kMaxVaultBackupEntries) {
        outError = "too_many_entries";
        return false;
    }
    for (const auto& entry : entries) {
        if (!entry.is_object()) {
            outError = "invalid_entry";
            return false;
        }
        if (!entry.contains("id") || !entry["id"].is_string()) {
            outError = "invalid_entry_id";
            return false;
        }
        const auto& id = entry["id"].get_ref<const std::string&>();
        if (id.empty() || id.size() > kMaxEntryIdLen || !validUtf8String(id)) {
            outError = "invalid_entry_id";
            return false;
        }
        if (!entry.contains("description") || !entry["description"].is_string()) {
            outError = "invalid_entry_description";
            return false;
        }
        const auto& desc = entry["description"].get_ref<const std::string&>();
        if (desc.empty() || desc.size() > kMaxEntryDescBytes ||
            desc.find_first_not_of(" \t\r\n") == std::string::npos ||
            desc.find_first_of("\t\r\n") != std::string::npos ||
            !validUtf8String(desc)) {
            outError = "invalid_entry_description";
            return false;
        }
        if (!entry.contains("secret") || !entry["secret"].is_string()) {
            outError = "invalid_entry_secret";
            return false;
        }
        const auto& secret = entry["secret"].get_ref<const std::string&>();
        if (secret.empty() || secret.size() > kMaxEntrySecretBytes || !validUtf8String(secret)) {
            outError = "invalid_entry_secret";
            return false;
        }
    }
    return true;
}

bool saveMobileVaultBackup(
    const fs::path& dataRoot,
    std::string_view deviceId,
    std::string_view fallbackDeviceName,
    std::string_view plaintextJson,
    int64_t nowMs,
    MobileVaultBackupMeta& outMeta,
    std::string& outError) {
    outError.clear();
    outMeta = {};
    if (dataRoot.empty()) {
        outError = "missing_data_root";
        return false;
    }
    const std::string safeId = sanitizeBackupDeviceId(deviceId);
    if (safeId.empty()) {
        outError = "invalid_device_id";
        return false;
    }
    if (plaintextJson.empty() || plaintextJson.size() > kMaxVaultBackupBytes) {
        outError = "invalid_backup_size";
        return false;
    }

    const auto doc = nlohmann::json::parse(plaintextJson.begin(), plaintextJson.end(), nullptr, false);
    if (!validateMobileVaultBackupJson(doc, outError)) {
        return false;
    }

    const int64_t revision = doc["revision"].get<int64_t>();
    const int64_t entryCount = static_cast<int64_t>(doc["entries"].size());
    int64_t updatedAtMs = nowMs;
    if (doc.contains("updatedAtMs") && doc["updatedAtMs"].is_number_integer()) {
        updatedAtMs = doc["updatedAtMs"].get<int64_t>();
    }
    std::string deviceName = std::string(fallbackDeviceName);
    if (doc.contains("deviceName") && doc["deviceName"].is_string()) {
        const auto& fromDoc = doc["deviceName"].get_ref<const std::string&>();
        if (!fromDoc.empty()) deviceName = fromDoc;
    }
    if (deviceName.empty()) deviceName = "Android";
    if (deviceName.size() > kMaxDeviceNameLen) deviceName.resize(kMaxDeviceNameLen);

    const std::string payloadSha256 = Crypto::sha256Hex(plaintextJson);
    std::string protectedBytes;
    if (!Crypto::dpapiProtectUtf8(plaintextJson, protectedBytes) || protectedBytes.empty()) {
        outError = "dpapi_protect_failed";
        return false;
    }

    const fs::path deviceDir = backupsRootDir(dataRoot) / safeId;
    const fs::path historyDir = deviceDir / "history";
    if (!common::ensureDirectorySafeNoReparse(historyDir.wstring())) {
        outError = "unsafe_backup_dir";
        return false;
    }
    if (common::pathContainsReparsePoint(deviceDir.wstring()) ||
        common::pathContainsReparsePoint(historyDir.wstring())) {
        outError = "reparse_point_detected";
        return false;
    }

    const fs::path latestPath = deviceDir / "latest.dpapi";
    const fs::path historyPath =
        historyDir / ("backup_" + std::to_string(nowMs) + "_r" + std::to_string(revision) + ".dpapi");
    const fs::path metaPath = deviceDir / "meta.json";

    if (!common::atomicWriteFileWithFlush(latestPath.wstring(), protectedBytes)) {
        outError = "write_latest_failed";
        return false;
    }
    if (!common::atomicWriteFileWithFlush(historyPath.wstring(), protectedBytes)) {
        LOG_WARN("LanSyncVaultBackup: failed to write history snapshot for device={}", safeId);
    } else {
        pruneBackupHistory(historyDir, kMaxVaultBackupHistory, historyPath);
    }

    const nlohmann::json metaDoc = {
        {"version", 1},
        {"deviceId", safeId},
        {"deviceName", deviceName},
        {"revision", revision},
        {"entryCount", entryCount},
        {"updatedAtMs", updatedAtMs},
        {"backedUpAtMs", nowMs},
        {"payloadSha256", payloadSha256},
    };
    if (!common::atomicWriteFileWithFlush(metaPath.wstring(), metaDoc.dump())) {
        outError = "write_meta_failed";
        return false;
    }

    outMeta.deviceId = safeId;
    outMeta.deviceName = deviceName;
    outMeta.payloadSha256 = payloadSha256;
    outMeta.revision = revision;
    outMeta.entryCount = entryCount;
    outMeta.updatedAtMs = updatedAtMs;
    outMeta.backedUpAtMs = nowMs;
    LOG_INFO("LanSyncVaultBackup: saved encrypted backup for device={} rev={} entries={}",
             safeId, revision, entryCount);
    return true;
}

nlohmann::json listMobileVaultBackups(
    const fs::path& dataRoot,
    std::string_view currentDeviceId) {
    nlohmann::json out = nlohmann::json::array();
    if (dataRoot.empty()) return out;
    const fs::path root = backupsRootDir(dataRoot);
    if (common::pathContainsReparsePoint(root.wstring())) return out;
    std::error_code ec;
    if (!fs::is_directory(root, ec) || ec) return out;

    const std::string safeCurrent = sanitizeBackupDeviceId(currentDeviceId);
    std::vector<MobileVaultBackupMeta> metas;
    for (const auto& entry : fs::directory_iterator(root, ec)) {
        if (ec) break;
        if (!entry.is_directory(ec) || ec) continue;
        if (common::pathContainsReparsePoint(entry.path().wstring())) continue;
        MobileVaultBackupMeta meta;
        if (!readMetaFile(entry.path() / "meta.json", meta)) continue;
        if (!fs::is_regular_file(entry.path() / "latest.dpapi", ec) || ec) {
            ec.clear();
            continue;
        }
        metas.push_back(std::move(meta));
    }

    std::sort(metas.begin(), metas.end(), [](const MobileVaultBackupMeta& a, const MobileVaultBackupMeta& b) {
        if (a.backedUpAtMs != b.backedUpAtMs) return a.backedUpAtMs > b.backedUpAtMs;
        return a.deviceId < b.deviceId;
    });

    for (const auto& meta : metas) {
        out.push_back({
            {"backupId", meta.deviceId},
            {"deviceName", meta.deviceName},
            {"revision", meta.revision},
            {"entryCount", meta.entryCount},
            {"updatedAtMs", meta.updatedAtMs},
            {"backedUpAtMs", meta.backedUpAtMs},
            {"payloadSha256", meta.payloadSha256},
            {"isCurrentDevice", !safeCurrent.empty() && meta.deviceId == safeCurrent},
        });
    }
    return out;
}

bool loadMobileVaultBackupPlaintext(
    const fs::path& dataRoot,
    std::string_view backupId,
    std::string& outPlaintextJson,
    MobileVaultBackupMeta& outMeta,
    std::string& outError) {
    outError.clear();
    outPlaintextJson.clear();
    outMeta = {};
    if (dataRoot.empty()) {
        outError = "missing_data_root";
        return false;
    }
    const std::string safeId = sanitizeBackupDeviceId(backupId);
    if (safeId.empty()) {
        outError = "invalid_backup_id";
        return false;
    }
    const fs::path deviceDir = backupsRootDir(dataRoot) / safeId;
    if (common::pathContainsReparsePoint(deviceDir.wstring())) {
        outError = "reparse_point_detected";
        return false;
    }
    const fs::path latestPath = deviceDir / "latest.dpapi";
    std::string protectedBytes;
    if (!readFileBounded(latestPath, kMaxVaultBackupBytes * 2u, protectedBytes)) {
        outError = "backup_not_found";
        return false;
    }

    std::string plain;
    WipeString<char> wipe{plain};
    if (!Crypto::dpapiUnprotectUtf8(protectedBytes, plain)) {
        outError = "dpapi_unprotect_failed";
        return false;
    }
    const auto doc = nlohmann::json::parse(plain, nullptr, false);
    if (!validateMobileVaultBackupJson(doc, outError)) {
        return false;
    }

    if (!readMetaFile(deviceDir / "meta.json", outMeta)) {
        outMeta.deviceId = safeId;
        outMeta.deviceName = doc.value("deviceName", "Android");
        outMeta.revision = doc.value("revision", int64_t{0});
        outMeta.entryCount = static_cast<int64_t>(doc["entries"].size());
        outMeta.updatedAtMs = doc.value("updatedAtMs", int64_t{0});
        outMeta.backedUpAtMs = outMeta.updatedAtMs;
        outMeta.payloadSha256 = Crypto::sha256Hex(plain);
    }

    outPlaintextJson = std::move(plain);
    return true;
}

}  // namespace tools3000::clipboard::lan_sync
