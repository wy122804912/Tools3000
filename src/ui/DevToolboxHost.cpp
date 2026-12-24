#include "ui/DevToolboxHost.h"
#include "ui/NativeUiHostClient.h"
#include "core/config/ConfigManager.h"
#include "core/config/DevToolboxSettings.h"
#include "core/hotkey/HotkeyManager.h"
#include "core/i18n/UiI18n.h"
#include "core/ipc/MessageBridge.h"
#include "core/logger/Logger.h"
#include "core/utils/ThemeUtils.h"
#include "core/utils/WinUtils.h"

#include <chrono>
#include <filesystem>
#include <fstream>

namespace tools3000::ui::dev_toolbox_host {
namespace {
UINT settingsMessage = 0;
}

// 开发工具箱按需独立启动。管理员宿主经 Explorer 启动，保留从桌面拖入文件的能力。
void registerHandlers() {
    using namespace tools3000::core;
    MessageBridge::instance().registerAsyncHostHandler("devToolbox.open", [](const nlohmann::json&) -> nlohmann::json {
        if (!dev_toolbox::isEnabled()) {
            return {{"success", false}, {"error", "developer toolbox is disabled"}};
        }
        const auto exe = tools3000::ui::NativeUiHostClient::resolveHostExePath();
        const auto root = WinUtils::getAppDataDirectory();
        auto& cfg = ConfigManager::instance();
        if (exe.empty() || !root.is_absolute() || !cfg.flush()) {
            return {{"success", false}, {"error", "developer toolbox host or settings unavailable"}};
        }
        const auto args = tools3000::ui::NativeUiHostClient::devToolboxArguments(
            root, GetCurrentProcessId(), WinUtils::utf8ToWstring(UiI18n::getEffectiveLanguageTag()),
            WinUtils::utf8ToWstring(cfg.get<std::string>("/general/accentColor", "blue")),
            NativeThemePalette::isEffectiveDarkMode());
        if (!WinUtils::openProgramAsDesktopUser(exe, args)) {
            return {{"success", false}, {"error", "failed to start developer toolbox as desktop user"}};
        }
        return {{"success", true}};
    });

    auto& hotkeys = HotkeyManager::instance();
    hotkeys.setHotkeyFeatureEnabled(dev_toolbox::kHotkeyName, dev_toolbox::isEnabled());
    hotkeys.registerHotkey(dev_toolbox::kHotkeyName, dev_toolbox::configuredHotkey(), []() {
        MessageBridge::instance().handleMessageAsync(
            R"({"id":0,"method":"devToolbox.open","params":{}})", [](std::string) {});
    });
}

void allowSettingsRequest(HWND hwnd) {
    // 只放行当前实例的固定设置页请求，不接受路径、参数或其他指令。
    const auto toolboxMessage = L"Tools3000_DevToolbox_Settings_" + std::to_wstring(GetCurrentProcessId());
    settingsMessage = RegisterWindowMessageW(toolboxMessage.c_str());
    if (settingsMessage != 0) {
        ChangeWindowMessageFilterEx(hwnd, settingsMessage, MSGFLT_ALLOW, nullptr);
    }
}

bool handleSettingsRequest(UINT msg, WPARAM wParam, LPARAM lParam, ShowSettings showSettings) {
    if (!settingsMessage || msg != settingsMessage) return false;
    if (!wParam && !lParam && core::dev_toolbox::isEnabled()) {
        showSettings("dev_toolbox", "");
        core::MessageBridge::instance().pushEvent("settings:navigate", {{"page", "dev_toolbox"}});
    }
    return true;
}

bool openWithDiff(const std::string& leftLabel, const std::string& leftText,
                  const std::string& rightLabel, const std::string& rightText) {
    using namespace tools3000::core;
    auto& cfg = ConfigManager::instance();
    if (!cfg.get<bool>("/dev_toolbox/toolDiffEnabled", true)) return false;
    const auto exe = tools3000::ui::NativeUiHostClient::resolveHostExePath();
    const auto root = WinUtils::getAppDataDirectory();
    if (exe.empty() || !root.is_absolute()) {
        LOG_WARN("DevToolboxHost: openWithDiff skipped because host exe or app data dir is unavailable");
        return false;
    }

    const auto nowMs = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::system_clock::now().time_since_epoch()).count();
    const nlohmann::json payload = {
        {"leftLabel", leftLabel},
        {"rightLabel", rightLabel},
        {"left", leftText},
        {"right", rightText},
        {"createdAtMs", nowMs}
    };
    const std::string serialized = payload.dump();

    const std::filesystem::path pendingPath = root / L"dev_toolbox_pending_diff.json";
    const std::filesystem::path tmpPath = root / L"dev_toolbox_pending_diff.json.tmp";
    std::error_code ec;
    std::filesystem::create_directories(root, ec);
    {
        std::ofstream ofs(tmpPath, std::ios::binary | std::ios::trunc);
        if (!ofs) {
            LOG_WARN("DevToolboxHost: openWithDiff failed to open temporary diff payload file");
            return false;
        }
        ofs.write(serialized.data(), static_cast<std::streamsize>(serialized.size()));
        ofs.flush();
        if (!ofs) {
            ofs.close();
            std::filesystem::remove(tmpPath, ec);
            LOG_WARN("DevToolboxHost: openWithDiff failed to write temporary diff payload file");
            return false;
        }
    }
    std::filesystem::rename(tmpPath, pendingPath, ec);
    if (ec) {
        std::filesystem::remove(pendingPath, ec);
        ec.clear();
        std::filesystem::rename(tmpPath, pendingPath, ec);
        if (ec) {
            std::filesystem::remove(tmpPath, ec);
            LOG_WARN("DevToolboxHost: openWithDiff failed to commit pending diff payload file");
            return false;
        }
    }

    (void)cfg.flush();
    const auto args = tools3000::ui::NativeUiHostClient::devToolboxArguments(
        root, GetCurrentProcessId(), WinUtils::utf8ToWstring(UiI18n::getEffectiveLanguageTag()),
        WinUtils::utf8ToWstring(cfg.get<std::string>("/general/accentColor", "blue")),
        NativeThemePalette::isEffectiveDarkMode());
    if (!WinUtils::openProgramAsDesktopUser(exe, args)) {
        std::filesystem::remove(pendingPath, ec);
        LOG_WARN("DevToolboxHost: openWithDiff failed to launch dev toolbox host");
        return false;
    }
    return true;
}

}  // namespace tools3000::ui::dev_toolbox_host
