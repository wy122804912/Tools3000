#pragma once

#include <filesystem>
#include <string>
#include <string_view>

namespace tools3000::clipboard {

// Called after local authentication. The caller owns and clears the plaintext buffers.
struct VaultArchive final {
    static bool configure(const std::filesystem::path& vaultDir, const std::filesystem::path& targetDir,
                          std::string_view password, std::string_view json, std::string& error);
    static bool save(const std::filesystem::path& vaultDir, std::string_view json, std::string& error);
    static bool read(const std::filesystem::path& file, std::string_view password,
                     std::string& json, std::string& error);
    static bool disable(const std::filesystem::path& vaultDir);
    static bool enabled(const std::filesystem::path& vaultDir);
    static std::filesystem::path directory(const std::filesystem::path& vaultDir);
};

}  // namespace tools3000::clipboard
