#pragma once
// ─────────────────────────────────────────────────────────────────────────────
// LanSync.h — 局域网 / OpenVPN 实时双向剪贴板同步网关 (Protocol v1)
//
// 安全边界：
//   - 默认关闭，需在设置页显式开启
//   - 扫码配对（一次性 8 位配对码 + 2 分钟有效期）
//   - 应用层 AES-256-GCM 端到端加密（随机 12B IV + 16B Tag，空 AAD 兼容 JDK/Android）
//   - HMAC-SHA256 请求签名 + ±60s 时间窗校验
//   - 严格沿用 PasswordVault 与 Rust 剪贴板密码过滤规则，绝不外发受保护密码
// ─────────────────────────────────────────────────────────────────────────────

#ifndef TOOLS3000_CLIPBOARD_LANSYNC_H
#define TOOLS3000_CLIPBOARD_LANSYNC_H

#include <chrono>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

#include <nlohmann/json.hpp>

namespace tools3000::clipboard::lan_sync {

using Json = nlohmann::json;
using Path = std::filesystem::path;

inline constexpr uint16_t kDefaultPort = 18300;
inline constexpr uint16_t kDiscoveryPort = 18301;
inline constexpr int64_t kPairExpireMs = 120000;
inline constexpr int64_t kAuthWindowMs = 60000;
inline constexpr size_t kMaxWsFrameBytes = 2u * 1024u * 1024u;
inline constexpr uint64_t kMaxFileBytes = 512ULL * 1024ULL * 1024ULL;
inline constexpr size_t kMaxOpenUrlBytes = 4096;

/// 会话密钥派生：SHA256("tools3000-lan-v1|" + secretRawBytes)
std::vector<uint8_t> deriveSessionKey(const std::vector<uint8_t>& secretBytes);

/// 使用 AES-256-GCM（12B IV / 16B Tag / 空 AAD）加密明文为 JSON 信封
bool aesGcmEncryptEnvelope(
    std::string_view plaintextUtf8,
    const std::vector<uint8_t>& sessionKey,
    std::string& outEnvelopeJson,
    std::string& outError);

/// 解密并认证 AES-256-GCM JSON 信封
bool aesGcmDecryptEnvelope(
    std::string_view envelopeJson,
    const std::vector<uint8_t>& sessionKey,
    std::string& outPlaintextUtf8,
    std::string& outError);

/// HTTP / WS 握手签名：HMAC-SHA256(sessionKey, METHOD + "\n" + PATH + "\n" + ts)
std::string signRequest(
    const std::vector<uint8_t>& sessionKey,
    std::string_view method,
    std::string_view path,
    std::string_view tsMs);

/// 配对请求签名：HMAC-SHA256(sessionKey, pairCode + "|" + deviceId + "|" + ts)
std::string signPairRequest(
    const std::vector<uint8_t>& sessionKey,
    std::string_view pairCode,
    std::string_view deviceId,
    std::string_view tsMs);

/// 常量时间十六进制签名校验
bool verifySignatureHex(std::string_view expectedHex, std::string_view actualHex);

/// RFC 6455 Sec-WebSocket-Accept 计算（SHA-1 + Base64）
std::string computeWebSocketAccept(std::string_view clientKey);

/// 清洗上传文件名，阻断路径穿越、控制字符与 Windows 非法字符
std::string sanitizeFileName(std::string_view raw);

/// 规范化待打开的 URL（仅裁剪首尾 ASCII 空白）
std::string normalizeOpenUrl(std::string_view raw);

/// 校验 URL 是否为允许唤起浏览器的安全 http/https 链接
bool isAllowedOpenUrl(std::string_view url);

/// 防回环短期忽略缓存（默认 3000ms TTL）
class EchoIgnoreCache {
public:
    explicit EchoIgnoreCache(int64_t ttlMs = 3000) : m_ttlMs(ttlMs) {}

    void mark(std::string_view contentHash, int64_t nowMs);
    bool consumeOrIgnore(std::string_view contentHash, int64_t nowMs);
    void clear();

private:
    int64_t m_ttlMs;
    std::mutex m_mutex;
    std::unordered_map<std::string, int64_t> m_entries;
};

Json settings();
Json configure(const Json& input);
Json createPairSession();
Json removeDevice(const std::string& deviceId);
Json openReceivedDir();
Json sendFileToPhones();
Json sendFilePathToPhones(const Path& filePath, const std::string& displayNameOverride = {});
Json sendTextToPhones(const std::string& text, const std::string& kind = "text", const std::string& note = {});
Json sendClipboardItemToPhones(uint64_t itemId);
void start(const Path& dataRoot);
void stop();

}  // namespace tools3000::clipboard::lan_sync

#endif  // TOOLS3000_CLIPBOARD_LANSYNC_H
