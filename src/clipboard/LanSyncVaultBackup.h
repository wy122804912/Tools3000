#pragma once
#ifndef TOOLS3000_CLIPBOARD_LANSYNCVAULTBACKUP_H
#define TOOLS3000_CLIPBOARD_LANSYNCVAULTBACKUP_H

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>

#include <nlohmann/json.hpp>

namespace tools3000::clipboard::lan_sync {

inline constexpr size_t kMaxVaultBackupBytes = 4u * 1024u * 1024u;
inline constexpr size_t kMaxVaultBackupEntries = 5000u;
inline constexpr size_t kMaxVaultBackupHistory = 5u;

struct MobileVaultBackupMeta {
    std::string deviceId;
    std::string deviceName;
    std::string payloadSha256;
    int64_t revision = 0;
    int64_t entryCount = 0;
    int64_t updatedAtMs = 0;
    int64_t backedUpAtMs = 0;
};

/// 清洗并校验备份设备 ID（仅允许 [A-Za-z0-9_-]，长度 1..96；非法返回空串）
std::string sanitizeBackupDeviceId(std::string_view raw);

/// 校验手机密码库备份 JSON 结构与字段边界（拒绝空描述、含 NUL/控制换行、超限条目）
bool validateMobileVaultBackupJson(const nlohmann::json& doc, std::string& outError);

/// 使用 Windows DPAPI 加密保存手机密码库备份，更新 meta.json 并仅保留最近 5 份历史快照
bool saveMobileVaultBackup(
    const std::filesystem::path& dataRoot,
    std::string_view deviceId,
    std::string_view fallbackDeviceName,
    std::string_view plaintextJson,
    int64_t nowMs,
    MobileVaultBackupMeta& outMeta,
    std::string& outError);

/// 列出电脑端保存的所有手机密码库备份摘要（按备份时间倒序）
nlohmann::json listMobileVaultBackups(
    const std::filesystem::path& dataRoot,
    std::string_view currentDeviceId);

/// 从 DPAPI 读取并解密指定设备 ID 的最新手机密码库备份
bool loadMobileVaultBackupPlaintext(
    const std::filesystem::path& dataRoot,
    std::string_view backupId,
    std::string& outPlaintextJson,
    MobileVaultBackupMeta& outMeta,
    std::string& outError);

}  // namespace tools3000::clipboard::lan_sync

#endif  // TOOLS3000_CLIPBOARD_LANSYNCVAULTBACKUP_H
