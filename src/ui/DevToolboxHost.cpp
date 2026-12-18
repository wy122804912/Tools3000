#include "ui/DevToolboxHost.h"
#include "ui/NativeUiHostClient.h"
#include "core/config/ConfigManager.h"
#include "core/config/DevToolboxSettings.h"
#include "core/hotkey/HotkeyManager.h"
#include "core/i18n/UiI18n.h"
#include "core/ipc/MessageBridge.h"
#include "core/utils/ThemeUtils.h"
#include "core/utils/WinUtils.h"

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

}  // namespace tools3000::ui::dev_toolbox_host
