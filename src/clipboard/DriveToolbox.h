#pragma once

#include <filesystem>
#include <nlohmann/json.hpp>
#include <string>

namespace tools3000::clipboard::drive {

struct Toolbox {
    static nlohmann::json index(const std::filesystem::path& root, const std::string& category);
    static nlohmann::json exportOne(const std::filesystem::path& root, const std::string& category,
                                    const std::string& id);
    static bool apply(const std::filesystem::path& root, const std::string& category, const nlohmann::json& entry,
                      bool deleted);
    static bool explicitlyDeleted(const std::filesystem::path& root, const std::string& category,
                                  const std::string& id);
};

}  // namespace tools3000::clipboard::drive
