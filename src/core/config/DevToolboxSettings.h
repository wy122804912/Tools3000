#pragma once

#include "core/config/ConfigManager.h"
#include "core/hotkey/HotkeyManager.h"

namespace tools3000::core::dev_toolbox {

inline constexpr char kHotkeyName[] = "Open Developer Toolbox";

inline HotkeyDef configuredHotkey() {
    const HotkeyDef fallback{ModKey::Ctrl | ModKey::Alt, 'J'};
    const auto text = ConfigManager::instance().get<std::string>(
        "/hotkeys/Open Developer Toolbox", fallback.toString());
    if (text.empty()) return {}; // 空串是用户显式解绑，不能回退到默认快捷键。
    const auto parsed = HotkeyDef::fromString(text);
    return parsed && parsed->isSafe() ? *parsed : fallback;
}

inline bool isEnabled() {
    auto& cfg = ConfigManager::instance();
    return cfg.get<bool>("/plugins/dev_toolbox/enabled", cfg.get<bool>("/dev_toolbox/enabled", false));
}

struct HistoryLimit {
    const char* name;
    int defaultValue;
    int maximum;
};

inline constexpr HistoryLimit kLimits[] = {
    {"jsonMaxDays", 90, 3650}, {"jsonMaxItems", 500, 5000}, {"jsonMaxMiB", 100, 2048},
    {"codecMaxDays", 90, 3650}, {"codecMaxItems", 500, 5000}, {"codecMaxMiB", 100, 2048},
};

inline constexpr const char* kTools[] = {
    "toolJsonEnabled", "toolTableEnabled", "toolDiffEnabled",
    "toolCurlEnabled", "toolCronEnabled", "toolRegexEnabled",
    "toolBackendConvertEnabled", "toolCalculatorEnabled", "toolStatisticsEnabled",
    "toolDelimiterEnabled", "toolSetsEnabled", "toolTextEnabled",
    "toolTimeEnabled", "toolImageEnabled", "toolQrEnabled",
    "toolTokenEnabled", "toolPasswordEnabled", "toolHostsEnabled",
    "toolEnvEnabled",
};

inline bool isValidField(const std::string& key, const json& value) {
    if (key == "enabled" || key == "jsonHistoryEnabled" || key == "codecHistoryEnabled") {
        return value.is_boolean();
    }
    for (const auto* name : kTools) {
        if (key == name) return value.is_boolean();
    }
    for (const auto& limit : kLimits) {
        if (key == limit.name) {
            return value.is_number_integer() && value >= 1 && value <= limit.maximum;
        }
    }
    return false;
}

inline json settings() {
    json result = {{"jsonHistoryEnabled", true}, {"codecHistoryEnabled", true}};
    for (const auto* name : kTools) result[name] = true;
    for (const auto& limit : kLimits) result[limit.name] = limit.defaultValue;
    const auto stored = ConfigManager::instance().get<json>("/dev_toolbox");
    if (stored.is_object()) {
        for (const auto& [key, value] : stored.items()) {
            if (isValidField(key, value)) result[key] = value;
        }
    }
    result["enabled"] = isEnabled();
    return result;
}

// 插件开关与工具箱配置须写入同一个快照，供独立进程直接读取。
inline json configPatch(const json& values) {
    return {{"dev_toolbox", values}, {"plugins", {{"dev_toolbox", {{"enabled", values.at("enabled")}}}}}};
}

} // namespace tools3000::core::dev_toolbox
