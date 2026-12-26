#include <gtest/gtest.h>

#include <chrono>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "clipboard/ClipboardManager.h"
#include "clipboard/LanSync.h"
#include "clipboard/LanSyncRemote.h"

namespace tools3000::clipboard::lan_sync {

TEST(LanSyncTest, DeriveSessionKeyAndAesGcmRoundTrip) {
    std::vector<uint8_t> secret(32);
    for (size_t i = 0; i < secret.size(); ++i) secret[i] = static_cast<uint8_t>(i);
    const auto key = deriveSessionKey(secret);
    ASSERT_EQ(key.size(), 32u);

    const std::string plaintext = R"({"type":"clipboard.upsert","text":"Tools3000 中文同步测试"})";
    std::string env, err;
    ASSERT_TRUE(aesGcmEncryptEnvelope(plaintext, key, env, err)) << err;

    std::string decrypted;
    ASSERT_TRUE(aesGcmDecryptEnvelope(env, key, decrypted, err)) << err;
    EXPECT_EQ(decrypted, plaintext);

    // Tamper ciphertext must fail authentication
    auto parsed = Json::parse(env);
    std::string ct = parsed["ct"].get<std::string>();
    if (!ct.empty()) ct[0] = (ct[0] == 'A') ? 'B' : 'A';
    parsed["ct"] = ct;
    EXPECT_FALSE(aesGcmDecryptEnvelope(parsed.dump(), key, decrypted, err));

    // Wrong key must fail
    auto wrongKey = key;
    wrongKey[0] ^= 0xFF;
    EXPECT_FALSE(aesGcmDecryptEnvelope(env, wrongKey, decrypted, err));
}

TEST(LanSyncTest, HmacRequestAndPairSignatures) {
    std::vector<uint8_t> secret(32, 0x11);
    const auto key = deriveSessionKey(secret);
    const auto sig1 = signRequest(key, "GET", "/ws/v1", "1700000000000");
    const auto sig2 = signRequest(key, "GET", "/ws/v1", "1700000000000");
    EXPECT_EQ(sig1.size(), 64u);
    EXPECT_TRUE(verifySignatureHex(sig1, sig2));
    EXPECT_FALSE(verifySignatureHex(sig1, signRequest(key, "POST", "/ws/v1", "1700000000000")));

    const auto pairSig = signPairRequest(key, "ABCD2345", "android-1", "1700000000000");
    EXPECT_EQ(pairSig.size(), 64u);
    EXPECT_TRUE(verifySignatureHex(pairSig, signPairRequest(key, "ABCD2345", "android-1", "1700000000000")));
}

TEST(LanSyncTest, Rfc6455WebSocketAcceptVector) {
    EXPECT_EQ(computeWebSocketAccept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

TEST(LanSyncTest, EchoIgnoreCacheRespectsTtl) {
    EchoIgnoreCache cache(3000);
    cache.mark("hash-abc", 1000);
    EXPECT_TRUE(cache.consumeOrIgnore("hash-abc", 2000));
    EXPECT_FALSE(cache.consumeOrIgnore("hash-other", 2000));
    EXPECT_FALSE(cache.consumeOrIgnore("hash-abc", 4500));
}

TEST(LanSyncTest, SanitizeFileNamePreventsTraversal) {
    EXPECT_EQ(sanitizeFileName("../../evil.exe"), "evil.exe");
    EXPECT_EQ(sanitizeFileName("dir\\sub/test:name?.png"), "test_name_.png");
    EXPECT_EQ(sanitizeFileName("..."), "file.bin");
    EXPECT_EQ(sanitizeFileName("截图_2026.png"), "截图_2026.png");
}

TEST(LanSyncTest, OpenUrlValidationAllowAndReject) {
    EXPECT_EQ(normalizeOpenUrl("  \thttps://example.com/a\r\n "), "https://example.com/a");

    EXPECT_TRUE(isAllowedOpenUrl("http://example.com"));
    EXPECT_TRUE(isAllowedOpenUrl("https://github.com/wy122804912/Tools3000?a=1#top"));
    EXPECT_TRUE(isAllowedOpenUrl("HTTPS://192.168.3.10:8080/health"));
    EXPECT_TRUE(isAllowedOpenUrl("http://[::1]:8080/status"));

    EXPECT_FALSE(isAllowedOpenUrl(""));
    EXPECT_FALSE(isAllowedOpenUrl("file:///C:/Windows/win.ini"));
    EXPECT_FALSE(isAllowedOpenUrl("javascript:alert(1)"));
    EXPECT_FALSE(isAllowedOpenUrl("cmd.exe"));
    EXPECT_FALSE(isAllowedOpenUrl("C:\\Windows\\System32\\calc.exe"));
    EXPECT_FALSE(isAllowedOpenUrl("\\\\server\\share\\a.exe"));
    EXPECT_FALSE(isAllowedOpenUrl("http://"));
    EXPECT_FALSE(isAllowedOpenUrl("https:///onlypath"));
    EXPECT_FALSE(isAllowedOpenUrl("http://:8080"));
    EXPECT_FALSE(isAllowedOpenUrl("https://example.com/a b"));
    EXPECT_FALSE(isAllowedOpenUrl("https://example.com/\r\nfoo"));
    EXPECT_FALSE(isAllowedOpenUrl("https://example.com/a\"b"));
    EXPECT_FALSE(isAllowedOpenUrl("https://example.com/a<b>c"));
    EXPECT_FALSE(isAllowedOpenUrl("https://example.com/" + std::string(kMaxOpenUrlBytes, 'a')));
}

TEST(LanSyncTest, RemoteActionWhitelistAndVirtualKeyMapping) {
    EXPECT_EQ(virtualKeyForRemoteAction("media_play_pause"), static_cast<uint16_t>(VK_MEDIA_PLAY_PAUSE));
    EXPECT_EQ(virtualKeyForRemoteAction("media_prev"), static_cast<uint16_t>(VK_MEDIA_PREV_TRACK));
    EXPECT_EQ(virtualKeyForRemoteAction("media_next"), static_cast<uint16_t>(VK_MEDIA_NEXT_TRACK));
    EXPECT_EQ(virtualKeyForRemoteAction("volume_down"), static_cast<uint16_t>(VK_VOLUME_DOWN));
    EXPECT_EQ(virtualKeyForRemoteAction("volume_up"), static_cast<uint16_t>(VK_VOLUME_UP));
    EXPECT_EQ(virtualKeyForRemoteAction("volume_mute"), static_cast<uint16_t>(VK_VOLUME_MUTE));
    EXPECT_EQ(virtualKeyForRemoteAction("slide_prev"), static_cast<uint16_t>(VK_PRIOR));
    EXPECT_EQ(virtualKeyForRemoteAction("slide_next"), static_cast<uint16_t>(VK_NEXT));
    EXPECT_EQ(virtualKeyForRemoteAction("esc"), static_cast<uint16_t>(VK_ESCAPE));
    EXPECT_EQ(virtualKeyForRemoteAction("lock_screen"), 0u);
    EXPECT_EQ(virtualKeyForRemoteAction("screenshot_to_phone"), 0u);

    const char* allowed[] = {
        "media_prev", "media_play_pause", "media_next",
        "volume_down", "volume_mute", "volume_up",
        "slide_prev", "slide_next", "esc",
        "screenshot_to_phone", "lock_screen",
    };
    for (const char* act : allowed) {
        EXPECT_TRUE(isAllowedRemoteAction(act)) << act;
    }

    EXPECT_FALSE(isAllowedRemoteAction(""));
    EXPECT_FALSE(isAllowedRemoteAction("shutdown"));
    EXPECT_FALSE(isAllowedRemoteAction("reboot"));
    EXPECT_FALSE(isAllowedRemoteAction("cmd"));
    EXPECT_FALSE(isAllowedRemoteAction("VOLUME_UP"));
    EXPECT_FALSE(isAllowedRemoteAction("../lock_screen"));
}

TEST(LanSyncTest, PruneOldRemoteScreenshotsKeepsLatest) {
    namespace fs = std::filesystem;
    const auto uniqueTag = std::to_string(
        std::chrono::steady_clock::now().time_since_epoch().count());
    const fs::path tmpDir = fs::temp_directory_path() / ("t3k_remote_shots_" + uniqueTag);
    std::error_code ec;
    fs::create_directories(tmpDir, ec);
    ASSERT_FALSE(ec);

    const auto baseTime = fs::file_time_type::clock::now();
    std::vector<fs::path> created;
    for (int i = 0; i < 7; ++i) {
        const fs::path p = tmpDir / ("shot_" + std::to_string(i) + ".png");
        std::ofstream ofs(p, std::ios::binary | std::ios::trunc);
        ASSERT_TRUE(ofs.is_open());
        ofs << "png";
        ofs.close();
        fs::last_write_time(p, baseTime - std::chrono::seconds(100 - i * 10), ec);
        created.push_back(p);
    }

    const fs::path keepFile = created[6];
    pruneOldRemoteScreenshots(tmpDir, 5, keepFile);

    EXPECT_TRUE(fs::exists(keepFile));
    EXPECT_FALSE(fs::exists(created[0]));
    EXPECT_FALSE(fs::exists(created[1]));
    for (int i = 2; i < 7; ++i) {
        EXPECT_TRUE(fs::exists(created[i])) << created[i].string();
    }

    fs::remove_all(tmpDir, ec);
}

TEST(LanSyncTest, SendHelpersRejectWhenNoClientOnline) {
    const auto fileRes = sendFilePathToPhones(Path("nonexistent.txt"));
    EXPECT_FALSE(fileRes.value("ok", true));
    EXPECT_EQ(fileRes.value("error", ""), "no_online_device");

    const auto textRes = sendTextToPhones("hello");
    EXPECT_FALSE(textRes.value("ok", true));
    EXPECT_EQ(textRes.value("error", ""), "no_online_device");

    const auto clipRes = sendClipboardItemToPhones(1);
    EXPECT_FALSE(clipRes.value("ok", true));
    EXPECT_EQ(clipRes.value("error", ""), "no_online_device");
}

TEST(LanSyncTest, StaticImageExtensionClassification) {
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".png"));
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".PNG"));
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".jpg"));
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".jpeg"));
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".bmp"));
    EXPECT_TRUE(ClipboardManager::isStaticImageFileExtension(".webp"));

    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(".gif"));
    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(".svg"));
    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(".pdf"));
    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(".zip"));
    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(".mp4"));
    EXPECT_FALSE(ClipboardManager::isStaticImageFileExtension(""));
}

TEST(LanSyncTest, ImportExternalFileRejectsMissingPath) {
    const auto res = ClipboardManager::instance().importExternalFileToClipboard(
        Path("nonexistent_t3k_file.bin"), "手机", false);
    EXPECT_EQ(res.historyId, 0u);
    EXPECT_FALSE(res.copiedToClipboard);
    EXPECT_FALSE(res.importedAsImage);
}

TEST(LanSyncTest, ImportExternalFileAutoCopyDisabledDoesNotCrash) {
    namespace fs = std::filesystem;
    const auto uniqueTag = std::to_string(
        std::chrono::steady_clock::now().time_since_epoch().count());
    const fs::path tmpFile = fs::temp_directory_path() / ("t3k_lan_recv_" + uniqueTag + ".txt");
    {
        std::ofstream ofs(tmpFile, std::ios::binary | std::ios::trunc);
        ASSERT_TRUE(ofs.is_open());
        ofs << "lan sync test payload";
    }
    const auto res = ClipboardManager::instance().importExternalFileToClipboard(
        tmpFile, "手机 · Test", false);
    std::error_code ec;
    fs::remove(tmpFile, ec);
    EXPECT_FALSE(res.copiedToClipboard);
    EXPECT_FALSE(res.importedAsImage);
}

}  // namespace tools3000::clipboard::lan_sync
