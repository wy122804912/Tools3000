#include <gtest/gtest.h>
#include <windows.h>
#include <filesystem>
#include <fstream>
#include "clipboard/PasswordVault.h"
#include "clipboard/PasswordImportParser.h"
#include "ui/PasswordVerification.h"
#include "clipboard/ClipboardManager.h"
#include "clipboard/ClipboardRustFfi.h"
#include "clipboard/PasswordClipboardPolicy.h"
#include "core/backup/BackupCrypto.h"

namespace tools3000::clipboard {
// Exercise the actual worker without reading or replacing the desktop clipboard.
struct ClipboardCaptureTestAccess {
    static void record(ClipboardManager& manager) { manager.m_pasteQueue.startRecording(true); }
    static void capture(ClipboardManager& manager, std::string text, bool rich, size_t limit = 0) {
        ClipboardManager::PendingCaptureTask task{};
        task.textUtf8 = std::move(text);
        task.textCaptureBytes = limit;
        if (rich) {
            task.rawHtmlBytes.assign(task.textUtf8.begin(), task.textUtf8.end());
            task.rawRtfBytes = task.rawHtmlBytes;
        }
        manager.processTask(task, {});
    }
};
}  // namespace tools3000::clipboard

namespace {
using namespace tools3000::clipboard;

TEST(PasswordVerificationTest, OnlyAbsentDeviceOnRdpOffersWindowsAccount) {
    using namespace tools3000::ui::password_auth;
    EXPECT_EQ(route(Availability::DeviceNotPresent, true), State::PromptAccount);
    EXPECT_EQ(route(Availability::DeviceNotPresent, false), State::NoDevice);
    EXPECT_EQ(outcome(Result::DeviceNotPresent, true), State::PromptAccount);
    EXPECT_EQ(outcome(Result::DeviceNotPresent, false), State::NoDevice);
    for (const bool rdp : {true, false}) {
        EXPECT_EQ(route(Availability::Available, rdp), State::Waiting);
        EXPECT_EQ(route(Availability::NotConfiguredForUser, rdp), State::NotConfigured);
        EXPECT_EQ(route(Availability::DisabledByPolicy, rdp), State::Policy);
        EXPECT_EQ(route(Availability::DeviceBusy, rdp), State::Busy);
        EXPECT_EQ(outcome(Result::NotConfiguredForUser, rdp), State::NotConfigured);
        EXPECT_EQ(outcome(Result::DisabledByPolicy, rdp), State::Policy);
        EXPECT_EQ(outcome(Result::DeviceBusy, rdp), State::Busy);
        EXPECT_EQ(outcome(Result::Canceled, rdp), State::Cancelled);
        EXPECT_EQ(outcome(Result::RetriesExhausted, rdp), State::Exhausted);
        EXPECT_EQ(outcome(Result::Verified, rdp), State::Verified);
        EXPECT_EQ(outcome(static_cast<Result>(999), rdp), State::Failed);
    }
}

TEST(PasswordAccessTest, HourIsAbsoluteAndLockInvalidatesPendingVerification) {
    PasswordAccess access;
    EXPECT_FALSE(access.active(0));
    const auto start = 15000ULL;
    const auto request = access.generation();
    ASSERT_TRUE(access.verified(request, start));
    EXPECT_TRUE(access.active(start));
    EXPECT_TRUE(access.active(start + 3599999));
    EXPECT_FALSE(access.active(start + 3600000));
    EXPECT_FALSE(access.active(start - 1));
    access.lock();
    EXPECT_FALSE(access.verified(request, start + 3600001));
    EXPECT_FALSE(access.active(start + 3600002));
    ASSERT_TRUE(access.verified(access.generation(), start + 3600003));
    access.lock();
    EXPECT_FALSE(access.active(start + 3600004));
}

class PasswordVaultTest : public testing::Test {
protected:
    std::filesystem::path dir;
    void SetUp() override {
        dir = std::filesystem::temp_directory_path() /
              (L"T3k-Synthetic-Vault-" + std::to_wstring(GetCurrentProcessId()) +
               L"-" + std::to_wstring(GetTickCount64()));
        ASSERT_TRUE(std::filesystem::create_directory(dir));
        passwordAccess().lock();
    }
    void allow() {
        ASSERT_TRUE(passwordAccess().verified(passwordAccess().generation(), GetTickCount64()));
    }
    void TearDown() override {
        passwordAccess().lock();
        std::error_code ec;
        std::filesystem::remove(dir / "passwords.dpapi", ec);
        std::filesystem::remove(dir / "history.t3k", ec);
        std::filesystem::remove(dir / "history.t3k.bak", ec);
        std::filesystem::remove(dir / "blobs", ec);
        std::filesystem::remove(dir, ec);
    }
};


TEST_F(PasswordVaultTest, LocalArchiveRoundTripRotationAndOfflineFailure) {
    namespace fs = std::filesystem;
    const auto sync = dir / "sync";
    const auto other = dir / "other";
    ASSERT_TRUE(fs::create_directory(sync));
    const std::string master = "Test-only-测试😀-123";
    const std::string secret = "synthetic-😀-secret";
    PasswordVault source(dir);
    ASSERT_TRUE(source.load());
    std::string error;
    EXPECT_FALSE(source.configureBackup(sync, master, error));
    allow();
    ASSERT_TRUE(source.add("Desktop test", secret, "工作"));
    EXPECT_FALSE(source.configureBackup(sync, "short", error));
    EXPECT_FALSE(source.configureBackup(sync, std::string(12, ' '), error));
    EXPECT_FALSE(source.backupEnabled());
    ASSERT_TRUE(source.configureBackup(sync, master, error)) << error;
    ASSERT_EQ(source.backupDirectory(), sync);
    const auto first = fs::directory_iterator(sync)->path();
    std::ifstream in(first, std::ios::binary);
    std::string bytes((std::istreambuf_iterator<char>(in)), {});
    in.close();
    ASSERT_GT(bytes.size(), 53u);
    EXPECT_EQ(bytes.find(master), std::string::npos);
    EXPECT_EQ(bytes.find(secret), std::string::npos);
    EXPECT_EQ(bytes.find("Desktop test"), std::string::npos);
    PasswordVault target(other);
    ASSERT_TRUE(target.load());
    PasswordVault::ImportSummary result;
    EXPECT_FALSE(target.restoreBackup(first, "incorrect-password", result, error));
    EXPECT_EQ(target.size(), 0u);
    bytes.back() ^= 1;
    const auto broken = sync / "broken.t3kvault";
    std::ofstream(broken, std::ios::binary).write(bytes.data(), bytes.size());
    EXPECT_FALSE(target.restoreBackup(broken, master, result, error));
    EXPECT_EQ(target.size(), 0u);
    ASSERT_TRUE(target.restoreBackup(first, master, result, error)) << error;
    ASSERT_EQ(result.added, 1u);
    EXPECT_EQ(target.category(0), "工作");
    EXPECT_TRUE(target.use(0, [&](auto value){ return value == secret; }));
    ASSERT_TRUE(target.restoreBackup(first, master, result, error));
    EXPECT_EQ(result.duplicates, 1u);
    EXPECT_EQ(target.size(), 1u);
    // Synthetic Android JVM fixture, matching the Windows sample in PortableVaultFormatTest.
    std::vector<uint8_t> fixture;
    ASSERT_TRUE(tools3000::core::backup::BackupCrypto::base64Decode(
        "VDNLVkFVTFQBuap3ZmDS3CsvfnEf/U/ugQhMykXdL+K/EeOh79r4UmzetMyQlx6g6+U8oPNP5K9DENW+BsYPuy96yOW0vPHL"
        "PH55tbQLNmw57lX+UkgLw3pEveBYNFShyT+4bkBrZ85dsB/A3AGrIBrW/iDq+X62E8Jnd64DvLZGxbNfVmzXdoO/Tc6Jrv4M"
        "6D+BZBXfZbPtOWbB3qVFDgpp8vRz8Tr8yXOMgUNATRZTPYOmOJoJ7ufu6fVYITLn58YnzJEuGf0yOizrvtmyKkYKX+2Q0aOZ"
        "uMe762iA/hHLJ2TRYnfJ7BeKLpgJKUFXKSOiwJaTSJMDhyIbK3d1fKgCheaZINrlDnfVLyg5AT1Oj+T2yGaFLjiWTQR4ZBmR"
        "ig7849Y=", fixture));
    const auto android = dir / "android.t3kvault";
    std::ofstream(android, std::ios::binary).write(reinterpret_cast<const char*>(fixture.data()), fixture.size());
    ASSERT_TRUE(target.restoreBackup(android, master, result, error)) << error;
    ASSERT_EQ(result.added, 1u);
    EXPECT_EQ(target.description(0), "跨端兼容");
    EXPECT_EQ(target.category(0), "工作");
    EXPECT_TRUE(target.use(0, [&](auto value){ return value == secret; }));
    fs::remove(android);
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_TRUE(reopened.backupEnabled());
    ASSERT_TRUE(reopened.setCategory(0, "生活"));
    ASSERT_TRUE(reopened.remove(0));
    EXPECT_EQ(std::distance(fs::directory_iterator(sync), fs::directory_iterator()), 4);
    for (int i = 0; i < 31; ++i) ASSERT_TRUE(reopened.backupNow(error)) << error;
    EXPECT_EQ(std::distance(fs::directory_iterator(sync), fs::directory_iterator()), 31);
    EXPECT_TRUE(fs::exists(broken));
    EXPECT_FALSE(fs::exists(first));
    fs::rename(sync, dir / "offline");
    ASSERT_TRUE(reopened.add("Local", "local-only-secret"));
    EXPECT_FALSE(reopened.backupError().empty());
    EXPECT_EQ(reopened.size(), 1u);
    passwordAccess().lock();
    EXPECT_FALSE(reopened.backupNow(error));
    EXPECT_FALSE(reopened.disableBackup());
    allow();
    ASSERT_TRUE(reopened.disableBackup());
    EXPECT_FALSE(reopened.backupEnabled());
    fs::remove_all(dir / "offline");
    fs::remove_all(other);
    fs::remove(dir / "vault_archive.id");
}

TEST_F(PasswordVaultTest, EncryptedReopenAndReadOnlyLabelsWhileLocked) {
    PasswordVault store(dir);
    ASSERT_TRUE(store.load());
    const std::string label = "Example description";
    const auto sample = " 合成数据 " + std::to_string(GetTickCount64()) + "  ";
    EXPECT_FALSE(store.add(label, sample));
    allow();
    ASSERT_TRUE(store.add(label, sample));
    passwordAccess().lock();
    std::ifstream file(dir / "passwords.dpapi", std::ios::binary);
    std::string bytes{std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
    file.close();
    ASSERT_TRUE(bytes.starts_with("dpapi:v1:"));
    EXPECT_EQ(bytes.find(sample), std::string::npos);
    EXPECT_EQ(bytes.find(label), std::string::npos);
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_EQ(reopened.size(), 1u);
    EXPECT_EQ(reopened.description(0), label);
    unsigned int calls = 0;
    auto consume = [&](std::string_view value) { ++calls; return value == sample; };
    EXPECT_FALSE(reopened.use(0, consume));
    EXPECT_FALSE(reopened.remove(0));
    EXPECT_EQ(calls, 0u);
    allow();
    EXPECT_TRUE(reopened.use(0, consume));
    EXPECT_EQ(calls, 1u);
    ASSERT_TRUE(reopened.remove(0));
    ASSERT_TRUE(store.load());
    EXPECT_EQ(store.size(), 0u);
}

TEST_F(PasswordVaultTest, CorruptFileIsNeverOverwritten) {
    std::ofstream(dir / "passwords.dpapi", std::ios::binary) << "broken";
    PasswordVault store(dir);
    allow();
    EXPECT_FALSE(store.load());
    EXPECT_FALSE(store.add("Label", "test"));
    EXPECT_EQ(std::filesystem::file_size(dir / "passwords.dpapi"), 6u);
}

TEST_F(PasswordVaultTest, RejectsEmptyInputAndPasswordInLabel) {
    EXPECT_FALSE(PasswordVault::valid("  ", "example"));
    EXPECT_FALSE(PasswordVault::valid("Label", ""));
    EXPECT_FALSE(PasswordVault::valid("example: test", "test"));
    EXPECT_FALSE(PasswordVault::valid("Label", std::string_view("abc\0def", 7)));
    EXPECT_TRUE(PasswordVault::valid("Label", " 0 "));
}
TEST_F(PasswordVaultTest, HeadlessTransferAndQueueGuard) {
    auto& manager = ClipboardManager::instance();
    struct Shutdown {
        ClipboardManager& manager;
        std::filesystem::path path;
        ~Shutdown() {
            manager.shutdown();
            std::error_code ec;
            std::filesystem::remove(path / "history.t3k", ec);
            std::filesystem::remove(path / "blobs", ec);
        }
    } cleanup{manager, dir};
    ASSERT_TRUE(manager.initialize(nullptr, dir));
    manager.setEnabled(true);
    ASSERT_TRUE(manager.getDataDir() == dir);
    const auto sample = "测试-" + std::to_string(GetTickCount64());
    ASSERT_FALSE(manager.copyPassword(sample));
    allow();
    const uint64_t id = t3k_clip_add_item(0, sample.c_str(), "", 0, 0, "", "test", sample.size(), 100, 30, "", "");
    ASSERT_NE(id, 0u);
    ASSERT_TRUE(manager.enqueueClipboardIds({id}, false));
    EXPECT_TRUE(manager.passwordSourceBusy(id));
    EXPECT_EQ(manager.removeProtectedSource(id, sample), 0);
    manager.clearPasteQueue();
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    ASSERT_TRUE(vault.add("Synthetic", sample));
    ASSERT_EQ(manager.removeProtectedSource(id, sample), 1);
    EXPECT_FALSE(manager.getItem(id).is_object());
    ASSERT_TRUE(vault.use(0, [&](std::string_view value) { return value == sample; }));
    EXPECT_TRUE(manager.queryItems("", "all")["items"].empty());
    manager.lockPasswords();
    EXPECT_FALSE(passwordAccess().active(GetTickCount64()));
}

struct HeadlessHistory {
    ClipboardManager& manager = ClipboardManager::instance();
    ~HeadlessHistory() {
        manager.stopPasteQueueRecording();
        manager.clearPasteQueue();
        manager.shutdown();
    }
    bool open(const std::filesystem::path& dir) {
        if (!manager.initialize(nullptr, dir)) return false;
        manager.setEnabled(true);
        return manager.getDataDir() == dir;
    }
    static uint64_t add(const std::string& value) {
        return t3k_clip_add_item(0, value.c_str(), "", 0, 0, "", "fixture", value.size(), 100, 30, "", "");
    }
};

TEST_F(PasswordVaultTest, DialogSessionKeepsOnlyLabelsVisibleAndRejectsStaleVerification) {
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    ClipboardManager::PasswordSession session(history.manager);
    ASSERT_TRUE(session.load());
    EXPECT_FALSE(session.add("Synthetic", "sample"));
    ASSERT_TRUE(session.acceptVerification());
    ASSERT_TRUE(session.add("Synthetic", "sample"));
    session.lock();
    ASSERT_EQ(session.size(), 1u);
    EXPECT_EQ(session.description(0), "Synthetic");
    EXPECT_FALSE(session.active());
    EXPECT_FALSE(session.updateMetadata(0, "Locked", ""));
    EXPECT_FALSE(session.remove(0));
    EXPECT_FALSE(session.copy(0));
    history.manager.lockPasswords();
    EXPECT_FALSE(session.live());
    EXPECT_FALSE(session.acceptVerification());
    EXPECT_FALSE(passwordAccess().active(GetTickCount64()));
}

TEST_F(PasswordVaultTest, UnmarkedRemoteReplaySkipsPlainRichAndQueueWhileLocked) {
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    auto& manager = history.manager;
    const std::string sample = " Abc-样例\n第二行 ";
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    allow();
    ASSERT_TRUE(vault.add("Synthetic", sample));
    ASSERT_TRUE(vault.add("Color", "#FE0123"));
    ASSERT_TRUE(vault.add("Long", std::string(262145, 'x')));
    passwordAccess().lock();
    ClipboardCaptureTestAccess::record(manager);
    const std::string redirected = " Abc-样例\r\n第二行 ";
    EXPECT_TRUE(PasswordVault::protectedText(redirected));
    EXPECT_FALSE(PasswordVault::protectedText(" abc-样例\n第二行 "));
    EXPECT_FALSE(PasswordVault::protectedText("Abc-样例\n第二行 "));
    ClipboardCaptureTestAccess::capture(manager, redirected, true);
    ClipboardCaptureTestAccess::capture(manager, std::string(262145, 'x'), true, 262144);
    ClipboardCaptureTestAccess::capture(manager, "#FE0123-other", true, 7);
    EXPECT_TRUE(std::filesystem::is_empty(dir / "blobs"));
    EXPECT_EQ(history.add(sample), 0u);
    EXPECT_EQ(history.add("#FE0123"), 0u);
    EXPECT_TRUE(manager.queryItems("", "all")["items"].empty());
    EXPECT_TRUE(manager.getPasteQueueSnapshot().items.empty());
    ClipboardCaptureTestAccess::capture(manager, "next regular copy", false);
    EXPECT_EQ(manager.queryItems("", "all")["items"].size(), 1u);
    EXPECT_EQ(manager.getPasteQueueSnapshot().items.size(), 1u);
    EXPECT_EQ(manager.enqueueSplitLines("#FE0123\nordinary", false), 1u);
    EXPECT_EQ(manager.enqueueSplitLines(redirected, true), 0u);
    EXPECT_FALSE(passwordAccess().active(GetTickCount64()));
}

TEST_F(PasswordVaultTest, ExistingCopiesHiddenThroughRestartUntilLastMatchingPasswordRemoved) {
    const std::string value = "fixture-text-123";
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    auto& manager = history.manager;
    const auto id = history.add(value);
    ASSERT_NE(id, 0u);
    ASSERT_TRUE(t3k_clip_toggle_pin(id));
    ASSERT_EQ(manager.enqueueClipboardIds({id}), 1u);
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    allow();
    ASSERT_TRUE(vault.add("One", value));
    manager.refreshPasswordProtection();
    EXPECT_TRUE(manager.getPasteQueueSnapshot().items.empty());
    EXPECT_FALSE(manager.getItem(id).is_object());
    EXPECT_TRUE(manager.queryItems("fixture", "all")["items"].empty());
    manager.shutdown();
    passwordAccess().lock();
    ASSERT_TRUE(history.open(dir));
    EXPECT_FALSE(manager.getItem(id).is_object());
    EXPECT_EQ(history.add(value), 0u);
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    allow();
    ASSERT_TRUE(reopened.add("Two", value));
    ASSERT_TRUE(reopened.remove(0));
    EXPECT_EQ(history.add(value), 0u);
    ASSERT_TRUE(reopened.remove(0));
    EXPECT_TRUE(manager.getItem(id).is_object());
    EXPECT_FALSE(PasswordVault::protectedText(value));
}

TEST_F(PasswordVaultTest, LegacyVaultFiltersBeforeUnlockAndUpgradesOnlyOnVerifiedUse) {
    using Crypto = tools3000::core::backup::BackupCrypto;
    const std::string value = "fixture-legacy";
    std::string encrypted, bytes;
    ASSERT_TRUE(Crypto::dpapiProtectUtf8(value, encrypted));
    const nlohmann::json row{{"description", "Test"}, {"encrypted", encrypted}};
    const nlohmann::json index{{"version", 1}, {"entries", nlohmann::json::array({row})}};
    ASSERT_TRUE(Crypto::dpapiProtectUtf8(index.dump(), bytes));
    const auto path = dir / "passwords.dpapi";
    std::ofstream(path, std::ios::binary) << bytes;
    auto read = [&]() {
        std::ifstream file(path, std::ios::binary);
        return std::string{std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
    };
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    ASSERT_EQ(history.add(value), 0u);
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    EXPECT_FALSE(vault.use(0, [](auto) { return true; }));
    EXPECT_TRUE(read() == bytes);
    allow();
    EXPECT_TRUE(vault.use(0, [&](auto input) { return input == value; }));
    EXPECT_TRUE(read() != bytes);
    EXPECT_TRUE(PasswordVault::protectedText(value));
}

TEST_F(PasswordVaultTest, BrokenVaultBlocksTextCaptureInsteadOfLeaking) {
    std::ofstream(dir / "passwords.dpapi", std::ios::binary) << "broken";
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    EXPECT_EQ(history.add("synthetic"), 0u);
    EXPECT_TRUE(PasswordVault::protectedText("synthetic"));
}

TEST_F(PasswordVaultTest, CategoryValidationPersistenceAndLegacyCompat) {
    EXPECT_TRUE(PasswordVault::validCategory(""));
    EXPECT_TRUE(PasswordVault::validCategory("工作"));
    EXPECT_FALSE(PasswordVault::validCategory("line1\nline2"));
    EXPECT_FALSE(PasswordVault::validCategory("bad\tcat"));
    EXPECT_FALSE(PasswordVault::validCategory(std::string(65, 'a')));
    EXPECT_FALSE(PasswordVault::validCategory("cat-MySecret!", "MySecret!"));

    PasswordVault store(dir);
    ASSERT_TRUE(store.load());
    allow();
    ASSERT_TRUE(store.add("Mail", "MailPass1!", "  工作  "));
    EXPECT_EQ(store.category(0), "工作");
    ASSERT_TRUE(store.setCategory(0, "金融"));
    EXPECT_EQ(store.category(0), "金融");
    EXPECT_FALSE(store.setCategory(0, "x-MailPass1!"));

    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_EQ(reopened.size(), 1u);
    EXPECT_EQ(reopened.category(0), "金融");

    // 兼容无 category 字段的旧版 passwords.dpapi
    using Crypto = tools3000::core::backup::BackupCrypto;
    std::string encrypted, bytes;
    ASSERT_TRUE(Crypto::dpapiProtectUtf8("OldPass1!", encrypted));
    const nlohmann::json row{{"description", "LegacyNoCat"}, {"encrypted", encrypted}};
    const nlohmann::json index{{"version", 1}, {"entries", nlohmann::json::array({row})}};
    ASSERT_TRUE(Crypto::dpapiProtectUtf8(index.dump(), bytes));
    std::ofstream(dir / "passwords.dpapi", std::ios::binary | std::ios::trunc) << bytes;
    PasswordVault legacy(dir);
    ASSERT_TRUE(legacy.load());
    ASSERT_EQ(legacy.size(), 1u);
    EXPECT_EQ(legacy.description(0), "LegacyNoCat");
    EXPECT_EQ(legacy.category(0), "");
}

TEST_F(PasswordVaultTest, ImportBatchDeduplicatesAndProtectsClipboard) {
    HeadlessHistory history;
    ASSERT_TRUE(history.open(dir));
    PasswordVault store(dir);
    ASSERT_TRUE(store.load());
    allow();
    ASSERT_TRUE(store.add("Existing", "ExistPass1!", "工作"));

    const std::vector<PasswordVault::ImportedEntry> batch = {
        {"Existing", "ExistPass1!", "工作"},
        {"New One", "NewPass1!", ""},
        {"New Two", "NewPass2!", "服务器"},
        {"Bad", "BadPass!", "BadPass!"},
    };
    PasswordVault::ImportSummary summary;
    ASSERT_TRUE(store.importBatch(batch, "生活", summary));
    EXPECT_EQ(summary.added, 2u);
    EXPECT_EQ(summary.duplicates, 1u);
    EXPECT_EQ(summary.invalid, 1u);
    EXPECT_EQ(store.size(), 3u);

    bool foundOne = false, foundTwo = false;
    for (size_t i = 0; i < store.size(); ++i) {
        if (store.description(i) == "New One") {
            EXPECT_EQ(store.category(i), "生活");
            foundOne = true;
        } else if (store.description(i) == "New Two") {
            EXPECT_EQ(store.category(i), "服务器");
            foundTwo = true;
        }
    }
    EXPECT_TRUE(foundOne);
    EXPECT_TRUE(foundTwo);
    EXPECT_TRUE(PasswordVault::protectedText("NewPass1!"));
    EXPECT_TRUE(PasswordVault::protectedText("NewPass2!"));
}

TEST_F(PasswordVaultTest, BatchDeleteValidatesWholeSelectionAndBacksUpOnce) {
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    allow();
    ASSERT_TRUE(vault.add("first", "fixture-a"));
    ASSERT_TRUE(vault.add("second", "fixture-b", "work"));
    ASSERT_TRUE(vault.add("third", "fixture-c"));
    ASSERT_TRUE(vault.add("fourth", "fixture-d"));
    ASSERT_TRUE(vault.togglePin(3));
    ASSERT_TRUE(vault.toggleHidden(2));
    passwordAccess().lock();
    EXPECT_FALSE(vault.removeMany({3, 1}));
    allow();
    const auto folder = dir / "snapshots";
    ASSERT_TRUE(std::filesystem::create_directory(folder));
    std::string error;
    ASSERT_TRUE(vault.configureBackup(folder, "batch-test-only", error)) << error;
    EXPECT_FALSE(vault.removeMany({}));
    EXPECT_FALSE(vault.removeMany({1, 4}));
    EXPECT_FALSE(vault.removeMany({1, 1}));
    ASSERT_EQ(vault.size(), 4u);
    ASSERT_TRUE(vault.removeMany({3, 1}));
    size_t backups = 0;
    for (const auto& file : std::filesystem::directory_iterator(folder))
        if (file.is_regular_file()) ++backups;
    EXPECT_EQ(backups, 2u);
    ASSERT_TRUE(vault.disableBackup());
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_EQ(reopened.size(), 2u);
    EXPECT_EQ(reopened.description(0), "fourth");
    EXPECT_EQ(reopened.description(1), "second");
    EXPECT_EQ(reopened.category(1), "work");
    EXPECT_TRUE(reopened.hidden(1));
    EXPECT_TRUE(reopened.use(1, [](auto v){ return v == "fixture-b"; }));
    ASSERT_TRUE(reopened.removeMany({0, 1}));
    EXPECT_EQ(reopened.size(), 0u);
    std::filesystem::remove_all(folder);
    std::filesystem::remove(dir / "vault_archive.id");
}

TEST_F(PasswordVaultTest, EditMetadataIsAtomicAndPreservesSecretsAndFlags) {
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    allow();
    ASSERT_TRUE(vault.add("Other", "fixture-a"));
    ASSERT_TRUE(vault.add("Original", "fixture-a", "工作"));
    ASSERT_TRUE(vault.toggleHidden(0));
    ASSERT_TRUE(vault.togglePin(1));
    passwordAccess().lock();
    EXPECT_FALSE(vault.updateMetadata(0, "Locked", "生活"));
    allow();
    const auto folder = dir / "snapshots";
    ASSERT_TRUE(std::filesystem::create_directory(folder));
    const std::string key = "test-metadata-only";
    std::string error;
    ASSERT_TRUE(vault.configureBackup(folder, key, error)) << error;
    EXPECT_FALSE(vault.updateMetadata(2, "Invalid", ""));
    EXPECT_FALSE(vault.updateMetadata(0, "  ", ""));
    EXPECT_FALSE(vault.updateMetadata(0, "fixture-a shown", "生活"));
    EXPECT_FALSE(vault.updateMetadata(0, "New", "category fixture-a"));
    EXPECT_FALSE(vault.updateMetadata(0, "New", std::string(65, 'x')));
    EXPECT_FALSE(vault.updateMetadata(0, std::string(513, 'x'), ""));
    EXPECT_FALSE(vault.updateMetadata(0, "Other", "生活"));
    EXPECT_EQ(vault.description(0), "Original");
    EXPECT_EQ(vault.category(0), "工作");
    ASSERT_TRUE(vault.updateMetadata(0, "Original", "工作"));
    ASSERT_TRUE(vault.updateMetadata(0, " 新描述 ", " 项目甲 "));
    std::vector<std::filesystem::path> files;
    for (const auto& f : std::filesystem::directory_iterator(folder)) files.push_back(f.path());
    ASSERT_EQ(files.size(), 2u);
    PasswordVault restored(dir / "restored");
    ASSERT_TRUE(restored.load());
    PasswordVault::ImportSummary result;
    ASSERT_TRUE(restored.restoreBackup(*(std::max_element)(files.begin(), files.end()), key, result, error)) << error;
    ASSERT_EQ(restored.size(), 2u);
    EXPECT_EQ(restored.description(0), "新描述");
    EXPECT_EQ(restored.category(0), "项目甲");
    EXPECT_TRUE(restored.hidden(0));
    ASSERT_TRUE(vault.disableBackup());
    ASSERT_TRUE(vault.updateMetadata(0, "新描述", ""));
    ASSERT_TRUE(vault.updateMetadata(1, "置顶修改", "工作"));
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_EQ(reopened.size(), 2u);
    EXPECT_EQ(reopened.description(0), "新描述");
    EXPECT_TRUE(reopened.category(0).empty());
    EXPECT_TRUE(reopened.hidden(0));
    EXPECT_TRUE(reopened.pinned(1));
    EXPECT_EQ(reopened.category(1), "工作");
    EXPECT_TRUE(reopened.use(0, [](auto v){ return v == "fixture-a"; }));
    ASSERT_TRUE(reopened.add("Different", "fixture-b"));
    EXPECT_TRUE(reopened.updateMetadata(0, "新描述", "工作"));
    std::filesystem::remove_all(folder);
    std::filesystem::remove_all(dir / "restored");
    std::filesystem::remove(dir / "vault_archive.id");
}

TEST_F(PasswordVaultTest, ManualPinHidePersistAndBackUpWithoutChangingSecrets) {
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    allow();
    ASSERT_TRUE(vault.add("first", "fixture-a", "工作"));
    ASSERT_TRUE(vault.add("second", "fixture-b"));
    EXPECT_FALSE(vault.toggleHidden(2));
    ASSERT_TRUE(vault.togglePin(1));
    EXPECT_TRUE(vault.pinned(1));
    EXPECT_FALSE(vault.pinned(0));
    ASSERT_TRUE(vault.togglePin(1));
    EXPECT_FALSE(vault.pinned(1));
    ASSERT_TRUE(vault.togglePin(1));
    passwordAccess().lock();
    EXPECT_FALSE(vault.togglePin(1));
    EXPECT_FALSE(vault.toggleHidden(1));
    allow();
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_TRUE(reopened.pinned(1));
    ASSERT_TRUE(reopened.toggleHidden(1));
    EXPECT_TRUE(reopened.hidden(1));
    EXPECT_FALSE(reopened.pinned(1));
    ASSERT_TRUE(reopened.toggleHidden(1));
    EXPECT_FALSE(reopened.hidden(1));
    EXPECT_FALSE(reopened.pinned(1));
    ASSERT_TRUE(reopened.toggleHidden(1));
    const auto archive = dir / "snapshots";
    ASSERT_TRUE(std::filesystem::create_directory(archive));
    std::string error;
    const std::string key = "test-vault-switch";
    ASSERT_TRUE(reopened.configureBackup(archive, key, error)) << error;
    ASSERT_TRUE(reopened.togglePin(1));
    EXPECT_FALSE(reopened.hidden(1));
    EXPECT_TRUE(reopened.pinned(1));
    ASSERT_TRUE(reopened.toggleHidden(0));
    std::vector<std::filesystem::path> files;
    for (const auto& f : std::filesystem::directory_iterator(archive)) files.push_back(f.path());
    ASSERT_EQ(files.size(), 3u);
    PasswordVault restored(dir / "restored");
    ASSERT_TRUE(restored.load());
    PasswordVault::ImportSummary result;
    ASSERT_TRUE(restored.restoreBackup(*(std::max_element)(files.begin(), files.end()), key, result, error)) << error;
    ASSERT_EQ(restored.size(), 2u);
    EXPECT_TRUE(restored.hidden(0));
    EXPECT_TRUE(restored.pinned(1));
    EXPECT_EQ(restored.category(1), "工作");
    EXPECT_TRUE(restored.use(1, [](auto text){ return text == "fixture-a"; }));
    ASSERT_TRUE(reopened.disableBackup());
    std::filesystem::remove_all(archive);
    std::filesystem::remove_all(dir / "restored");
    std::filesystem::remove(dir / "vault_archive.id");
}

TEST_F(PasswordVaultTest, AndroidImportFormatsRetainFlagsAndCategories) {
    PasswordImportParseResult parsed;
    std::string err;
    auto parse = [&](const std::string& text, const char* file, size_t count) {
        parsed.wipeSecrets();
        return parsePasswordImportBytes(text, file, parsed, err) && parsed.entries.size() == count;
    };
    ASSERT_TRUE(parse(R"({"entries":[{"name":"web","title":"other","password":"example-a","favorite":true}]})", "tools.json", 1)) << err;
    EXPECT_EQ(parsed.entries[0].description, "web");
    EXPECT_TRUE(parsed.entries[0].pinned);
    ASSERT_TRUE(parse(R"([{"描述":"site","账号":123,"口令":"example-b","隐藏":true,"置顶":true}])", "array.json", 1));
    EXPECT_EQ(parsed.entries[0].description, "site (123)");
    EXPECT_TRUE(parsed.entries[0].hidden);
    EXPECT_FALSE(parsed.entries[0].pinned);
    ASSERT_TRUE(parse(R"({"items":[{"name":"web","login":{"password":"example-c"},"favorite":true}]})", "bw.json", 1));
    EXPECT_TRUE(parsed.entries[0].pinned);
    ASSERT_TRUE(parse("name,login_password,favorite\nweb,example-d,1", "bw.csv", 1));
    EXPECT_TRUE(parsed.entries[0].pinned);
    ASSERT_TRUE(parse("web,example-e", "simple.csv", 1));
    EXPECT_FALSE(parsed.entries[0].hidden);
    ASSERT_TRUE(parse("分类,标题,密码,收藏,隐藏\r\n工作,邮件,\"example,f\",是,0\r\n生活,云盘,example-g,Y,yes", "vault.csv", 2));
    allow();
    PasswordVault vault(dir);
    ASSERT_TRUE(vault.load());
    PasswordVault::ImportSummary result;
    ASSERT_TRUE(vault.importBatch(parsed.entries, "", result));
    EXPECT_EQ(result.added, 2u);
    PasswordVault reopened(dir);
    ASSERT_TRUE(reopened.load());
    ASSERT_EQ(reopened.size(), 2u);
    EXPECT_EQ(reopened.category(0), "工作");
    EXPECT_TRUE(reopened.pinned(0));
    EXPECT_FALSE(reopened.hidden(0));
    EXPECT_TRUE(reopened.hidden(1));
    EXPECT_FALSE(reopened.pinned(1));
    EXPECT_TRUE(reopened.use(0, [](auto s) { return s == "example,f"; }));
    const auto folder = dir / "archive";
    ASSERT_TRUE(std::filesystem::create_directory(folder));
    const std::string key = "synthetic-test-only";
    ASSERT_TRUE(reopened.configureBackup(folder, key, err)) << err;
    PasswordVault target(dir / "restored");
    ASSERT_TRUE(target.load());
    ASSERT_TRUE(target.restoreBackup(std::filesystem::directory_iterator(folder)->path(), key, result, err)) << err;
    ASSERT_EQ(target.size(), 2u);
    EXPECT_TRUE(target.pinned(0));
    EXPECT_TRUE(target.hidden(1));
    ASSERT_TRUE(reopened.disableBackup());
    std::filesystem::remove_all(folder);
    std::filesystem::remove_all(dir / "restored");
    std::filesystem::remove(dir / "vault_archive.id");
}

TEST(PasswordImportParserTest, ParsesChromeBitwardenGenericCsvAndJsonSafely) {
    PasswordImportParseResult res;
    std::string err;

    // 1. Chrome / Edge CSV（含引号、逗号、域名回退）
    const std::string chromeCsv =
        "name,url,username,password\n"
        "\"GitHub, Main\",https://github.com/login,alice@example.com,\"P@ss,word\"\"123\"\n"
        ",https://portal.example.org/auth,bob,SimplePass!\n";
    ASSERT_TRUE(parsePasswordImportBytes(chromeCsv, "chrome.csv", res, err)) << err;
    EXPECT_EQ(res.formatLabel, "Chrome / Edge CSV");
    ASSERT_EQ(res.entries.size(), 2u);
    EXPECT_EQ(res.entries[0].description, "GitHub, Main (alice@example.com)");
    EXPECT_EQ(res.entries[0].secret, "P@ss,word\"123");
    EXPECT_EQ(res.entries[1].description, "portal.example.org (bob)");
    res.wipeSecrets();

    // 2. Bitwarden JSON（folderId -> folder name）
    const std::string bwJson = R"({
        "folders": [{"id": "f1", "name": "金融"}],
        "items": [
            {"folderId": "f1", "name": "MyBank", "login": {"username": "u1", "password": "BankPass!"}},
            {"name": "Note Only"}
        ]
    })";
    ASSERT_TRUE(parsePasswordImportBytes(bwJson, "bw.json", res, err)) << err;
    EXPECT_EQ(res.formatLabel, "Bitwarden JSON");
    ASSERT_EQ(res.entries.size(), 1u);
    EXPECT_EQ(res.skippedCount, 1u);
    EXPECT_EQ(res.entries[0].category, "金融");
    EXPECT_EQ(res.entries[0].description, "MyBank (u1)");
    res.wipeSecrets();

    // 3. 中文表头 CSV + UTF-8 BOM + 脱敏跳过原因
    const std::string leak = "NeverLeakThisSecret!";
    const std::string zhCsv =
        "\xEF\xBB\xBF分类,描述,密码\n"
        "服务器,Prod SSH,SshSecret#1\n"
        + leak + ",BadCat," + leak + "\n";
    ASSERT_TRUE(parsePasswordImportBytes(zhCsv, "zh.csv", res, err)) << err;
    ASSERT_EQ(res.entries.size(), 1u);
    EXPECT_EQ(res.entries[0].category, "服务器");
    EXPECT_EQ(res.skippedCount, 1u);
    for (const auto& reason : res.skippedReasons) {
        EXPECT_EQ(reason.find(leak), std::string::npos);
    }
    res.wipeSecrets();

    // 4. 无表头 3 列 CSV 与超 4 MiB 文件拒绝
    const std::string simple3 = "工作,VPN,VpnPass1\n";
    ASSERT_TRUE(parsePasswordImportBytes(simple3, "s3.csv", res, err)) << err;
    ASSERT_EQ(res.entries.size(), 1u);
    EXPECT_EQ(res.entries[0].category, "工作");
    res.wipeSecrets();

    const std::string huge(kMaxPasswordImportBytes + 1u, 'a');
    EXPECT_FALSE(parsePasswordImportBytes(huge, "huge.csv", res, err));
}

TEST(PasswordClipboardPolicyTest, WritesPrivacyFlagsFirstAndFailsClosed) {
    using Policy = PasswordClipboardPolicy;
    const std::wstring value = L"sample";
    for (size_t fail = 0; fail <= 6; ++fail) {
        std::vector<UINT> formats;
        const auto write = [&](UINT format, const void* data, size_t length) {
            if (formats.size() == fail) return false;
            if (format == CF_UNICODETEXT) {
                EXPECT_EQ(formats.size(), 5u);
                EXPECT_EQ(length, (value.size() + 1) * sizeof(wchar_t));
                EXPECT_TRUE(static_cast<const wchar_t*>(data) == value);
            } else {
                EXPECT_EQ(length, sizeof(DWORD));
                EXPECT_EQ(*static_cast<const DWORD*>(data), format < 103 ? 1u : 0u);
            }
            formats.push_back(format);
            return true;
        };
        EXPECT_EQ(Policy::publish(write, 100, 101, 102, 103, 104, value), fail == 6);
        EXPECT_EQ(formats.size(), fail);
        EXPECT_EQ(std::count(formats.begin(), formats.end(), CF_UNICODETEXT), fail == 6 ? 1 : 0);
    }
}

TEST(PasswordClipboardPolicyTest, TimeoutDoesNotClearNewOrUnmarkedData) {
    using Policy = PasswordClipboardPolicy;
    const uint64_t deadline = 2300 + Policy::lifetimeMs;
    EXPECT_EQ(Policy::remaining(deadline, 2300), 30000u);
    EXPECT_EQ(Policy::remaining(deadline, 32299), 1u);
    EXPECT_EQ(Policy::remaining(deadline, 32300), 0u);
    EXPECT_EQ(Policy::remaining(deadline, 33000), 0u);
    EXPECT_TRUE(Policy::mayClear(81, 81, true, true));
    EXPECT_FALSE(Policy::mayClear(81, 82, true, true));
    EXPECT_FALSE(Policy::mayClear(81, 81, false, true));
    EXPECT_FALSE(Policy::mayClear(81, 81, true, false));
    EXPECT_FALSE(Policy::mayClear(0, 0, true, true));
}
}  // namespace
