#pragma once

#include "clipboard/PasswordVault.h"

#include <cstddef>
#include <filesystem>
#include <string>
#include <string_view>
#include <vector>

namespace tools3000::clipboard {

inline constexpr size_t kMaxPasswordImportBytes = 4u * 1024u * 1024u;
inline constexpr size_t kMaxPasswordImportEntries = 5000u;

struct PasswordImportParseResult {
    std::string formatLabel;
    std::vector<PasswordVault::ImportedEntry> entries;
    size_t skippedCount = 0;
    std::vector<std::string> skippedReasons;  // 最多 3 条，严禁包含任何密码明文

    void wipeSecrets() noexcept;
};

/// 解析内存中的密码导入文件字节（自动剥离 UTF-8 BOM 并识别 JSON / CSV 格式）
bool parsePasswordImportBytes(
    std::string_view rawBytes,
    std::string_view fileNameUtf8,
    PasswordImportParseResult& outResult,
    std::string& outError);

/// 从磁盘安全读取（防重解析点、<= 4 MiB）并解析密码导入文件
bool parsePasswordImportFile(
    const std::filesystem::path& filePath,
    PasswordImportParseResult& outResult,
    std::string& outError);

}  // namespace tools3000::clipboard
