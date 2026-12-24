#include <gtest/gtest.h>
#include <windows.h>
#include <shellapi.h>
#include <filesystem>
#include <fstream>

#include "core/config/DevToolboxSettings.h"
#include "core/ipc/MessageBridge.h"
#include "ui/NativeUiHostClient.h"

namespace {
using namespace tools3000::core;

class DevToolboxTest : public testing::Test {
protected:
    ConfigManager& cfg = ConfigManager::instance();
    MessageBridge& bridge = MessageBridge::instance();
    std::filesystem::path dir;

    void SetUp() override {
        const auto root = std::filesystem::temp_directory_path() /
            (L"Tools3000 DevToolbox " + std::to_wstring(GetCurrentProcessId()) + L"-" +
             std::to_wstring(GetTickCount64()));
        ASSERT_TRUE(std::filesystem::create_directory(root));
        dir = root;
        ASSERT_TRUE(cfg.initialize(dir));
        bridge.registerBuiltinHandlers();
    }

    void TearDown() override {
        cfg.shutdown();
        std::error_code ec;
        if (!dir.empty()) std::filesystem::remove_all(dir, ec);
    }
};

TEST_F(DevToolboxTest, DefaultsAndBuiltInPlugin) {
    json expected = {
        {"enabled", false},
        {"jsonHistoryEnabled", true}, {"jsonMaxDays", 90}, {"jsonMaxItems", 500}, {"jsonMaxMiB", 100},
        {"codecHistoryEnabled", true}, {"codecMaxDays", 90}, {"codecMaxItems", 500}, {"codecMaxMiB", 100}
    };
    for (const auto* field : dev_toolbox::kTools) expected[field] = true;
    EXPECT_EQ(bridge.invokeHandler("devToolbox.getSettings"), expected);
    EXPECT_EQ(dev_toolbox::configuredHotkey().toString(), "Ctrl+Alt+J");

    const auto plugins = bridge.invokeHandler("plugins.getAll");
    int found = 0;
    for (const auto& plugin : plugins) {
        if (plugin.value("id", "") != "dev_toolbox") continue;
        ++found;
        EXPECT_FALSE(plugin.at("isExtension").get<bool>());
        EXPECT_FALSE(plugin.at("enabled").get<bool>());
        EXPECT_FALSE(plugin.at("restartRequired").get<bool>());
    }
    EXPECT_EQ(found, 1);
}

TEST_F(DevToolboxTest, ToolSwitchesDefaultOnAndValidateAtomically) {
    const auto initial = bridge.invokeHandler("devToolbox.getSettings");
    for (const auto* field : dev_toolbox::kTools) EXPECT_TRUE(initial.at(field).get<bool>());
    const auto update = [this](const json& patch) {
        return bridge.invokeHandler("devToolbox.updateSettings", patch).value("success", false);
    };
    ASSERT_TRUE(update({{"toolJsonEnabled", false}, {"toolTableEnabled", false}}));
    EXPECT_FALSE(update({{"toolJsonEnabled", true}, {"toolCurlEnabled", 0}}));
    EXPECT_FALSE(update({{"toolUnknownEnabled", true}}));
    ASSERT_TRUE(update({{"jsonMaxDays", 60}}));
    const auto saved = bridge.invokeHandler("devToolbox.getSettings");
    EXPECT_FALSE(saved.at("toolJsonEnabled").get<bool>());
    EXPECT_FALSE(saved.at("toolTableEnabled").get<bool>());
    EXPECT_TRUE(saved.at("toolCurlEnabled").get<bool>());
}

TEST_F(DevToolboxTest, IndependentHistoryLimitsAndAtomicValidation) {
    const auto update = [this](const json& patch) {
        return bridge.invokeHandler("devToolbox.updateSettings", patch).value("success", false);
    };
    ASSERT_TRUE(update({{"jsonHistoryEnabled", false}, {"jsonMaxDays", 3650},
                        {"jsonMaxItems", 1}, {"jsonMaxMiB", 2048}}));
    ASSERT_TRUE(update({{"codecMaxDays", 1}, {"codecMaxItems", 5000}, {"codecMaxMiB", 1}}));
    const auto saved = bridge.invokeHandler("devToolbox.getSettings");
    EXPECT_EQ(saved.at("jsonMaxDays"), 3650);
    EXPECT_EQ(saved.at("jsonMaxItems"), 1);
    EXPECT_EQ(saved.at("jsonMaxMiB"), 2048);
    EXPECT_EQ(saved.at("codecMaxDays"), 1);
    EXPECT_EQ(saved.at("codecMaxItems"), 5000);
    EXPECT_EQ(saved.at("codecMaxMiB"), 1);
    EXPECT_FALSE(saved.at("jsonHistoryEnabled").get<bool>());
    EXPECT_TRUE(saved.at("codecHistoryEnabled").get<bool>());

    for (const auto& limit : dev_toolbox::kLimits) {
        EXPECT_FALSE(update({{"enabled", true}, {limit.name, 0}}));
        EXPECT_FALSE(update({{limit.name, limit.maximum + 1}}));
        EXPECT_FALSE(update({{limit.name, 1.5}}));
    }
    EXPECT_FALSE(update({{"codecHistoryEnabled", 0}}));
    EXPECT_FALSE(update({{"enabled", "true"}}));
    EXPECT_FALSE(update({{"unrelated", 1}}));
    EXPECT_EQ(bridge.invokeHandler("devToolbox.getSettings"), saved);

    // 返回成功后独立进程立即打开配置文件也应看到完整的新值。
    std::ifstream in(cfg.configFilePath(), std::ios::binary);
    const auto snapshot = json::parse(in);
    EXPECT_EQ(snapshot.at("dev_toolbox"), saved);
    EXPECT_FALSE(snapshot.at("plugins").at("dev_toolbox").at("enabled").get<bool>());
}

TEST_F(DevToolboxTest, PluginTogglePreservesReboundAndClearedHotkey) {
    auto& hotkeys = HotkeyManager::instance();
    const auto name = dev_toolbox::kHotkeyName;
    const auto toggle = [this](bool enabled) {
        return bridge.invokeHandler("plugins.setEnabled", {
            {"id", "dev_toolbox"}, {"enabled", enabled}
        }).value("success", false);
    };
    // 测试只验证注册表与配置的生命周期，不占用真实桌面的 Ctrl+Alt+J。
    hotkeys.setHotkeyFeatureEnabled(name, false);
    ASSERT_TRUE(hotkeys.registerHotkey(name, dev_toolbox::configuredHotkey(), []() {}));
    ASSERT_TRUE(hotkeys.setHotkeyArmed(name, false));
    ASSERT_TRUE(toggle(true));
    EXPECT_TRUE(cfg.get<bool>("/plugins/dev_toolbox/enabled", false));
    EXPECT_TRUE(cfg.get<bool>("/dev_toolbox/enabled", false));
    ASSERT_TRUE(bridge.invokeHandler("hotkey.rebind",
        {{"name", name}, {"hotkey", "Ctrl+Shift+J"}}).value("success", false));
    ASSERT_TRUE(bridge.invokeHandler("devToolbox.updateSettings",
        {{"enabled", false}}).value("success", false));
    EXPECT_FALSE(cfg.get<bool>("/plugins/dev_toolbox/enabled", true));
    EXPECT_FALSE(cfg.get<bool>("/dev_toolbox/enabled", true));
    EXPECT_FALSE(hotkeys.getHotkeyDef(name).has_value());
    ASSERT_TRUE(toggle(true));
    ASSERT_TRUE(hotkeys.getHotkeyDef(name).has_value());
    EXPECT_EQ(hotkeys.getHotkeyDef(name)->toString(), "Ctrl+Shift+J");
    EXPECT_EQ(dev_toolbox::configuredHotkey().toString(), "Ctrl+Shift+J");
    ASSERT_TRUE(bridge.invokeHandler("hotkey.rebind",
        {{"name", name}, {"hotkey", ""}}).value("success", false));
    ASSERT_TRUE(toggle(false));
    ASSERT_TRUE(toggle(true));
    EXPECT_TRUE(dev_toolbox::configuredHotkey().isEmpty());
    EXPECT_TRUE(hotkeys.getHotkeyDef(name).value_or(HotkeyDef{}).isEmpty());
    hotkeys.unregisterHotkey(name);
}

TEST(DevToolboxLaunchTest, WindowsArgumentRoundTrip) {
    const std::filesystem::path root = L"D:\\开发工具 Test\\data\\";
    for (bool dark : {false, true}) {
        const auto cmd = L"Tools3000_GpuiHost.exe " +
            tools3000::ui::NativeUiHostClient::devToolboxArguments(root, 123, L"zh-CN", L"#a0b0c0", dark);
        int count = 0;
        auto** argv = CommandLineToArgvW(cmd.c_str(), &count);
        ASSERT_NE(argv, nullptr);
        EXPECT_EQ(count, 7);
        if (count == 7) {
            EXPECT_STREQ(argv[1], L"--standalone=dev_toolbox");
            EXPECT_EQ(std::wstring(argv[2]), L"--dev-root=" + root.wstring());
            EXPECT_STREQ(argv[3], L"--dev-owner=123");
            EXPECT_STREQ(argv[4], L"--lang=zh-CN");
            EXPECT_STREQ(argv[5], L"--accent=#a0b0c0");
            EXPECT_STREQ(argv[6], dark ? L"--dark" : L"--light");
        }
        LocalFree(argv);
    }
}
} // namespace
