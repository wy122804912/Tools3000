#include <gtest/gtest.h>

#include <chrono>
#include <fstream>
#include <map>

#include "clipboard/ClipboardRustFfi.h"
#include "clipboard/DriveSync.h"
#include "core/utils/WinUtils.h"

namespace tools3000::clipboard::drive {
namespace {
struct Memory {
    std::map<std::string, Json> items;
    bool removed = false;
    int applied = 0;
    Store store() {
        return {[&]() {
                    auto index = Json::array();
                    for (const auto& [_, item] : items)
                        index.push_back(item);
                    return index;
                },
                [](const Json& row) { return row; },
                [&](const Json& row, bool del) {
                    const auto key = row.at("contentHash").get<std::string>();
                    if (del)
                        items.erase(key);
                    else
                        items[key] = row;
                    ++applied;
                    return true;
                },
                [&](const Json& meta) -> Json {
                    if (!removed)
                        return nullptr;
                    return {{"contentHash", meta.at("contentHash")}};
                }};
    }
    void add(std::string id) {
        items[id] = {{"id", id}, {"contentHash", id}, {"updatedAt", 100}, {"body", "test-private-value"}};
    }
};

TEST(DriveSyncTest, TwoWritersOfflineReplayEncryptionDeletesAndPin) {
    auto root = std::filesystem::temp_directory_path() /
                ("t3k-drive-test-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    auto folder = root / "text";
    Channel a{folder, root / "a.json", std::string(32, 'a'), "sample-passphrase", true, [] {return false; }};
    Channel b{folder, root / "b.json", std::string(32, 'b'), "sample-passphrase", true, [] {return false; }};
    Memory first, second;
    first.add("a");
    second.add("b");
    auto x = first.store(), y = second.store();
    a.exchange(x);
    auto bad = b;
    bad.secret = "another-passphrase";
    EXPECT_THROW(bad.exchange(y), std::exception);
    EXPECT_EQ(second.applied, 0);
    b.exchange(y);
    a.exchange(x);
    EXPECT_EQ(first.items, second.items);
    EXPECT_EQ(first.items.size(), 2u);
    b.exchange(y);
    EXPECT_EQ(second.applied, 1);
    second.items["a"]["pinned"] = true;
    b.exchange(y);
    a.exchange(x);
    EXPECT_EQ(first.items["a"]["pinned"], true);
    first.items.erase("a");
    first.removed = true;
    a.exchange(x);
    b.exchange(y);
    EXPECT_FALSE(second.items.contains("a"));
    second.items.erase("b");
    second.removed = true;
    b.syncDeletes = false;
    b.exchange(y);
    a.exchange(x);
    EXPECT_TRUE(first.items.contains("b"));
    for (const auto& file : std::filesystem::directory_iterator(folder)) {
        std::ifstream stream(file.path(), std::ios::binary);
        std::string bytes((std::istreambuf_iterator<char>(stream)), {});
        EXPECT_EQ(bytes.find("test-private-value"), std::string::npos);
    }
    std::filesystem::remove_all(root);
}
}  // namespace

TEST(DriveSyncTest, ClipboardKernelRoundTripWithRestartAndNoEcho) {
    const auto root = std::filesystem::temp_directory_path() /
                      ("t3k-drive-ffi-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    auto use = [&](const char* name) {
        auto local = root / name;
        std::filesystem::create_directories(local);
        return t3k_clip_init(tools3000::core::WinUtils::wstringToUtf8(local.wstring()).c_str()) != 0;
    };
    auto take = [](char* raw) {
        std::unique_ptr<char, decltype(&t3k_clipboard_free_string)> ptr(raw, t3k_clipboard_free_string);
        if (!raw)
            throw std::runtime_error("store");
        return Json::parse(raw);
    };
    struct Cleanup {
        ~Cleanup() { t3k_clip_shutdown(); }
    } cleanup;
    Store db{[&] { return take(t3k_clip_drive_index()); },
             [&](const Json& row) { return take(t3k_clip_drive_export(row.at("id").get<uint64_t>())); },
             [](const Json& body, bool del) { return t3k_clip_drive_apply(body.dump().c_str(), "demo", del, 1) > 0; },
             [](const Json&) -> Json { return nullptr; }};
    const auto folder = root / "text";
    Channel a{folder, root / "a.json", std::string(32, 'a'), "", false, [] {return false; }};
    Channel b{folder, root / "b.json", std::string(32, 'b'), "", false, [] {return false; }};
    ASSERT_TRUE(use("A"));
    auto id = t3k_clip_add_item(0, "sample-text", nullptr, 0, 0, nullptr, "demo.exe", 11, 100, 30, nullptr, nullptr);
    ASSERT_NE(0u, id);
    t3k_clip_toggle_pin(id);
    a.exchange(db);
    t3k_clip_shutdown();
    ASSERT_TRUE(use("B"));
    b.exchange(db);
    auto rows = db.index();
    ASSERT_EQ(rows.size(), 1u);
    ASSERT_EQ(db.read(rows.at(0)).at("text"), "sample-text");
    ASSERT_TRUE(rows.at(0).at("pinned").get<bool>());
    b.exchange(db);
    t3k_clip_shutdown();
    ASSERT_TRUE(use("B"));
    b.exchange(db);
    EXPECT_EQ(db.index().size(), 1u);
    size_t files = 0;
    for (const auto& f : std::filesystem::directory_iterator(folder))
        if (f.path().extension() == L".t3sync")
            ++files;
    EXPECT_EQ(files, 1u);
    t3k_clip_shutdown();
    std::filesystem::remove_all(root);
}

TEST(DriveSyncTest, SettingsPersistPerUserWithoutExposingPassphrase) {
    auto root = std::filesystem::temp_directory_path() /
                ("t3k-drive-config-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    std::filesystem::create_directories(root);
    start(root);
    auto result = configure({{"enabled", false}, {"passphrase", "test-only-passphrase"}, {"syncJson", true}});
    EXPECT_TRUE(result.value("hasPassphrase", false));
    EXPECT_FALSE(result.contains("protected"));
    stop();
    start(root);
    result = settings();
    EXPECT_TRUE(result.value("hasPassphrase", false));
    EXPECT_TRUE(result.value("syncJson", false));
    EXPECT_FALSE(result.value("enabled", true));
    EXPECT_FALSE(result.value("syncCurl", true));
    stop();
    std::ifstream input(root / "drive_sync" / "settings.json");
    std::string bytes((std::istreambuf_iterator<char>(input)), {});
    EXPECT_EQ(bytes.find("test-only-passphrase"), std::string::npos);
    input.close();
    std::filesystem::remove_all(root);
}
}  // namespace tools3000::clipboard::drive
