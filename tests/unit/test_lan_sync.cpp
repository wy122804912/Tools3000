#include <gtest/gtest.h>

#include <string>
#include <vector>

#include "clipboard/LanSync.h"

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

}  // namespace tools3000::clipboard::lan_sync
