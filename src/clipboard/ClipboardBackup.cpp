#include "clipboard/ClipboardManager.h"
#include "clipboard/ClipboardRustFfi.h"
#include "core/backup/ConfigBackupService.h"

namespace tools3000::clipboard {

bool ClipboardManager::exportClipboardBackupJson(
    const tools3000::core::backup::BackupScope& rawScope,
    nlohmann::json& outJson,
    std::string& outError) const {
    outJson = nlohmann::json::object();
    outError.clear();

    if (!m_initialized.load(std::memory_order_acquire)) {
        outError = "clipboard_not_initialized";
        return false;
    }
    if (!waitForStoreReady(3000u)) {
        outError = "clipboard_store_not_ready";
        return false;
    }

    const auto scope = tools3000::core::backup::ConfigBackupService::sanitizeScope(rawScope);
    const uint64_t maxImageBytes = static_cast<uint64_t>(scope.clipboardMaxImageKb) * 1024ull;
    const uint64_t maxTotalImageBytes = static_cast<uint64_t>(scope.clipboardMaxTotalImageMb) * 1024ull * 1024ull;

    char* raw = t3k_clipboard_export_filtered_json(
        scope.clipboardText ? 1 : 0,
        scope.clipboardColor ? 1 : 0,
        scope.clipboardImage ? 1 : 0,
        scope.clipboardFile ? 1 : 0,
        maxImageBytes,
        maxTotalImageBytes,
        static_cast<uint32_t>(scope.clipboardMaxItems));
    if (!raw) {
        outError = "clipboard_export_failed";
        return false;
    }

    std::string rawJson(raw);
    t3k_clipboard_free_string(raw);
    try {
        outJson = nlohmann::json::parse(rawJson);
    } catch (...) {
        outJson = nlohmann::json::object();
        outError = "clipboard_export_invalid_json";
        return false;
    }
    if (!outJson.is_object()) {
        outJson = nlohmann::json::object();
        outError = "clipboard_export_invalid_json";
        return false;
    }
    return true;
}

bool ClipboardManager::importClipboardBackupJson(
    const tools3000::core::backup::BackupScope& rawScope,
    const nlohmann::json& payloadJson,
    int& outImportedCount,
    std::string& outError) {
    outImportedCount = 0;
    outError.clear();

    if (!m_initialized.load(std::memory_order_acquire)) {
        outError = "clipboard_not_initialized";
        return false;
    }
    if (!waitForStoreReady(3000u)) {
        outError = "clipboard_store_not_ready";
        return false;
    }
    if (!payloadJson.is_object()) {
        outError = "invalid_clipboard_payload";
        return false;
    }

    const auto scope = tools3000::core::backup::ConfigBackupService::sanitizeScope(rawScope);
    const std::string serialized = payloadJson.dump();
    char* errRaw = nullptr;
    const int32_t imported = t3k_clipboard_import_filtered_json(
        serialized.c_str(),
        scope.clipboardText ? 1 : 0,
        scope.clipboardColor ? 1 : 0,
        scope.clipboardImage ? 1 : 0,
        scope.clipboardFile ? 1 : 0,
        &errRaw);

    if (errRaw) {
        outError.assign(errRaw);
        t3k_clipboard_free_string(errRaw);
    }
    if (imported < 0) {
        if (outError.empty()) {
            outError = "clipboard_import_failed";
        }
        return false;
    }

    outImportedCount = static_cast<int>(imported);
    if (outImportedCount > 0) {
        notifyChanged({
            {"reason", "backup_restored"},
            {"importedCount", outImportedCount},
        });
    }
    return true;
}

}  // namespace tools3000::clipboard
