#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include <windows.h>
#include <bcrypt.h>
#include <commdlg.h>
#include <shellapi.h>

#pragma comment(lib, "ws2_32.lib")
#pragma comment(lib, "iphlpapi.lib")
#pragma comment(lib, "bcrypt.lib")
#pragma comment(lib, "comdlg32.lib")

#include "clipboard/LanSync.h"
#include "clipboard/LanSyncRemote.h"
#include "clipboard/LanSyncVaultBackup.h"
#include "common/WipeString.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstring>
#include <fstream>
#include <memory>
#include <mutex>
#include <set>
#include <sstream>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "clipboard/ClipboardManager.h"
#include "clipboard/ClipboardRustFfi.h"
#include "clipboard/PasswordVault.h"
#include "core/backup/BackupCrypto.h"
#include "core/ipc/MessageBridge.h"
#include "core/logger/Logger.h"
#include "core/utils/WinUtils.h"

namespace tools3000::clipboard::lan_sync {
namespace {

using Crypto = tools3000::core::backup::BackupCrypto;
using Win = tools3000::core::WinUtils;
namespace fs = std::filesystem;
using namespace std::chrono_literals;

constexpr const char* kSessionPrefix = "tools3000-lan-v1|";
constexpr const char* kWsMagicGuid = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
constexpr size_t kGcmIvLen = 12;
constexpr size_t kGcmTagLen = 16;
constexpr size_t kMaxHttpHeaderBytes = 16u * 1024u;
constexpr size_t kMaxHttpBodyBytes = 64u * 1024u;
constexpr int64_t kMaxDeltaItems = 30;
constexpr size_t kMaxPendingOutbound = 64;
constexpr size_t kMaxOfferedFiles = 128;
constexpr int64_t kPendingOutboundTtlMs = 24LL * 60LL * 60LL * 1000LL;

int64_t nowMs() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(
               std::chrono::system_clock::now().time_since_epoch())
        .count();
}

std::string toLowerAscii(std::string_view s) {
    std::string out(s);
    for (char& ch : out) {
        ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
    }
    return out;
}

std::string trimAscii(std::string_view s) {
    size_t start = 0;
    while (start < s.size() && std::isspace(static_cast<unsigned char>(s[start]))) ++start;
    size_t end = s.size();
    while (end > start && std::isspace(static_cast<unsigned char>(s[end - 1]))) --end;
    return std::string(s.substr(start, end - start));
}

std::string deviceName() {
    wchar_t name[MAX_COMPUTERNAME_LENGTH + 1]{};
    DWORD count = MAX_COMPUTERNAME_LENGTH + 1;
    return GetComputerNameW(name, &count) ? Win::wstringToUtf8(name) : "PC";
}

std::string randomHex(size_t byteCount) {
    std::vector<uint8_t> buf(byteCount, 0);
    if (!Crypto::generateRandomBytes(buf.data(), buf.size())) return "";
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.reserve(byteCount * 2);
    for (uint8_t b : buf) {
        out.push_back(kHex[(b >> 4) & 0xF]);
        out.push_back(kHex[b & 0xF]);
    }
    return out;
}

std::string randomPairCode(size_t len = 8) {
    static constexpr char kAlphabet[] = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    constexpr size_t kMod = sizeof(kAlphabet) - 1;
    std::vector<uint8_t> buf(len, 0);
    if (!Crypto::generateRandomBytes(buf.data(), buf.size())) return "00000000";
    std::string out;
    out.reserve(len);
    for (uint8_t b : buf) {
        out.push_back(kAlphabet[b % kMod]);
    }
    return out;
}

std::string newUuidLike() {
    auto h = randomHex(16);
    if (h.size() != 32) return h;
    return h.substr(0, 8) + "-" + h.substr(8, 4) + "-" + h.substr(12, 4) + "-" +
           h.substr(16, 4) + "-" + h.substr(20, 12);
}

std::vector<uint8_t> sha256Raw(const uint8_t* data, size_t len) {
    std::vector<uint8_t> out(32, 0);
    BCRYPT_ALG_HANDLE hAlg = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_SHA256_ALGORITHM, nullptr, 0))) {
        return {};
    }
    DWORD hashLen = 0, cbData = 0;
    BCryptGetProperty(hAlg, BCRYPT_HASH_LENGTH, reinterpret_cast<PUCHAR>(&hashLen), sizeof(hashLen), &cbData, 0);
    out.resize(hashLen);
    NTSTATUS st = BCryptHash(hAlg, nullptr, 0, const_cast<PUCHAR>(data), static_cast<ULONG>(len), out.data(), hashLen);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    return BCRYPT_SUCCESS(st) ? out : std::vector<uint8_t>{};
}

std::vector<uint8_t> sha1Raw(const uint8_t* data, size_t len) {
    std::vector<uint8_t> out(20, 0);
    BCRYPT_ALG_HANDLE hAlg = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_SHA1_ALGORITHM, nullptr, 0))) {
        return {};
    }
    DWORD hashLen = 0, cbData = 0;
    BCryptGetProperty(hAlg, BCRYPT_HASH_LENGTH, reinterpret_cast<PUCHAR>(&hashLen), sizeof(hashLen), &cbData, 0);
    out.resize(hashLen);
    NTSTATUS st = BCryptHash(hAlg, nullptr, 0, const_cast<PUCHAR>(data), static_cast<ULONG>(len), out.data(), hashLen);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    return BCRYPT_SUCCESS(st) ? out : std::vector<uint8_t>{};
}

std::vector<std::string> enumerateLocalIpv4Hosts() {
    ULONG bufLen = 16 * 1024;
    std::vector<uint8_t> buffer(bufLen);
    auto* addrs = reinterpret_cast<IP_ADAPTER_ADDRESSES*>(buffer.data());
    ULONG ret = GetAdaptersAddresses(AF_INET, GAA_FLAG_INCLUDE_PREFIX, nullptr, addrs, &bufLen);
    if (ret == ERROR_BUFFER_OVERFLOW) {
        buffer.resize(bufLen);
        addrs = reinterpret_cast<IP_ADAPTER_ADDRESSES*>(buffer.data());
        ret = GetAdaptersAddresses(AF_INET, GAA_FLAG_INCLUDE_PREFIX, nullptr, addrs, &bufLen);
    }
    if (ret != NO_ERROR) return {};

    std::vector<std::string> lan192, lan10, lan172, others;
    std::unordered_set<std::string> seen;
    for (auto* a = addrs; a != nullptr; a = a->Next) {
        if (a->OperStatus != IfOperStatusUp) continue;
        if (a->IfType == IF_TYPE_SOFTWARE_LOOPBACK) continue;
        std::string adapterName;
        if (a->FriendlyName) adapterName += toLowerAscii(Win::wstringToUtf8(a->FriendlyName));
        if (a->Description) {
            adapterName += ' ';
            adapterName += toLowerAscii(Win::wstringToUtf8(a->Description));
        }
        if (adapterName.find("vethernet") != std::string::npos ||
            adapterName.find("wsl") != std::string::npos ||
            adapterName.find("hyper-v") != std::string::npos ||
            adapterName.find("vmware") != std::string::npos ||
            adapterName.find("virtualbox") != std::string::npos ||
            adapterName.find("docker") != std::string::npos) {
            continue;
        }
        for (auto* u = a->FirstUnicastAddress; u != nullptr; u = u->Next) {
            if (!u->Address.lpSockaddr || u->Address.lpSockaddr->sa_family != AF_INET) continue;
            auto* sin = reinterpret_cast<sockaddr_in*>(u->Address.lpSockaddr);
            char ipBuf[INET_ADDRSTRLEN]{};
            if (!inet_ntop(AF_INET, &sin->sin_addr, ipBuf, sizeof(ipBuf))) continue;
            std::string ip(ipBuf);
            if (ip.rfind("127.", 0) == 0 || ip.rfind("169.254.", 0) == 0) continue;
            if (!seen.insert(ip).second) continue;

            uint8_t b0 = 0, b1 = 0;
            const auto bytes = reinterpret_cast<const uint8_t*>(&sin->sin_addr);
            b0 = bytes[0];
            b1 = bytes[1];
            if (b0 == 192 && b1 == 168) {
                lan192.push_back(std::move(ip));
            } else if (b0 == 10) {
                lan10.push_back(std::move(ip));
            } else if (b0 == 172 && b1 >= 16 && b1 <= 31) {
                lan172.push_back(std::move(ip));
            } else {
                others.push_back(std::move(ip));
            }
        }
    }
    std::vector<std::string> out;
    out.insert(out.end(), lan192.begin(), lan192.end());
    out.insert(out.end(), lan10.begin(), lan10.end());
    out.insert(out.end(), lan172.begin(), lan172.end());
    out.insert(out.end(), others.begin(), others.end());
    return out;
}

Json takeClipJson(char* raw) {
    if (!raw) return nullptr;
    std::unique_ptr<char, decltype(&t3k_clipboard_free_string)> guard(raw, t3k_clipboard_free_string);
    return Json::parse(raw, nullptr, false);
}

bool sendAll(SOCKET sock, const uint8_t* data, size_t len) {
    size_t sent = 0;
    while (sent < len) {
        const int chunk = static_cast<int>(std::min<size_t>(len - sent, 64 * 1024));
        const int n = send(sock, reinterpret_cast<const char*>(data + sent), chunk, 0);
        if (n <= 0) return false;
        sent += static_cast<size_t>(n);
    }
    return true;
}

bool sendAll(SOCKET sock, std::string_view text) {
    return sendAll(sock, reinterpret_cast<const uint8_t*>(text.data()), text.size());
}

bool recvExact(SOCKET sock, uint8_t* out, size_t len) {
    size_t got = 0;
    while (got < len) {
        const int n = recv(sock, reinterpret_cast<char*>(out + got), static_cast<int>(len - got), 0);
        if (n <= 0) return false;
        got += static_cast<size_t>(n);
    }
    return true;
}

bool sendWsFrame(SOCKET sock, uint8_t opcode, const uint8_t* payload, size_t len) {
    std::vector<uint8_t> frame;
    frame.reserve(len + 10);
    frame.push_back(static_cast<uint8_t>(0x80 | (opcode & 0x0F)));
    if (len < 126) {
        frame.push_back(static_cast<uint8_t>(len));
    } else if (len <= 0xFFFF) {
        frame.push_back(126);
        frame.push_back(static_cast<uint8_t>((len >> 8) & 0xFF));
        frame.push_back(static_cast<uint8_t>(len & 0xFF));
    } else {
        frame.push_back(127);
        for (int i = 7; i >= 0; --i) {
            frame.push_back(static_cast<uint8_t>((static_cast<uint64_t>(len) >> (i * 8)) & 0xFF));
        }
    }
    frame.insert(frame.end(), payload, payload + len);
    return sendAll(sock, frame.data(), frame.size());
}

bool readWsFrame(SOCKET sock, uint8_t& outOpcode, std::vector<uint8_t>& outPayload) {
    uint8_t hdr[2]{};
    if (!recvExact(sock, hdr, 2)) return false;
    outOpcode = hdr[0] & 0x0F;
    const bool masked = (hdr[1] & 0x80) != 0;
    uint64_t len = hdr[1] & 0x7F;
    if (len == 126) {
        uint8_t ext[2]{};
        if (!recvExact(sock, ext, 2)) return false;
        len = (static_cast<uint64_t>(ext[0]) << 8) | ext[1];
    } else if (len == 127) {
        uint8_t ext[8]{};
        if (!recvExact(sock, ext, 8)) return false;
        len = 0;
        for (int i = 0; i < 8; ++i) {
            len = (len << 8) | ext[i];
        }
    }
    if (len > kMaxWsFrameBytes) return false;
    uint8_t maskKey[4]{};
    if (masked && !recvExact(sock, maskKey, 4)) return false;
    outPayload.resize(static_cast<size_t>(len));
    if (len > 0 && !recvExact(sock, outPayload.data(), static_cast<size_t>(len))) return false;
    if (masked) {
        for (size_t i = 0; i < outPayload.size(); ++i) {
            outPayload[i] ^= maskKey[i & 3];
        }
    }
    return true;
}

void sendHttpResponse(SOCKET sock, int status, std::string_view reason, std::string_view contentType, std::string_view body) {
    std::ostringstream oss;
    oss << "HTTP/1.1 " << status << ' ' << reason << "\r\n"
        << "Content-Type: " << contentType << "\r\n"
        << "Content-Length: " << body.size() << "\r\n"
        << "Connection: close\r\n\r\n"
        << body;
    sendAll(sock, oss.str());
}

struct HttpRequest {
    std::string method;
    std::string path;
    std::string query;
    std::unordered_map<std::string, std::string> headers;
    uint64_t contentLength = 0;
    std::string body;
};

bool readHttpHeaders(SOCKET sock, HttpRequest& req, std::string& outLeftover) {
    std::string raw;
    raw.reserve(2048);
    char buf[2048];
    size_t headerEnd = std::string::npos;
    while (headerEnd == std::string::npos) {
        const int n = recv(sock, buf, sizeof(buf), 0);
        if (n <= 0) return false;
        raw.append(buf, static_cast<size_t>(n));
        if (raw.size() > kMaxHttpHeaderBytes + 64 * 1024) return false;
        headerEnd = raw.find("\r\n\r\n");
    }
    const std::string headerPart = raw.substr(0, headerEnd);
    outLeftover = raw.substr(headerEnd + 4);

    std::istringstream iss(headerPart);
    std::string requestLine;
    if (!std::getline(iss, requestLine)) return false;
    if (!requestLine.empty() && requestLine.back() == '\r') requestLine.pop_back();
    std::istringstream rl(requestLine);
    std::string target;
    if (!(rl >> req.method >> target)) return false;
    const auto qPos = target.find('?');
    if (qPos != std::string::npos) {
        req.path = target.substr(0, qPos);
        req.query = target.substr(qPos + 1);
    } else {
        req.path = target;
    }

    std::string line;
    req.contentLength = 0;
    while (std::getline(iss, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        const auto colon = line.find(':');
        if (colon == std::string::npos) continue;
        const std::string key = toLowerAscii(trimAscii(line.substr(0, colon)));
        const std::string val = trimAscii(line.substr(colon + 1));
        if (key == "content-length") {
            req.contentLength = std::strtoull(val.c_str(), nullptr, 10);
        }
        req.headers[key] = val;
    }
    return true;
}

bool readHttpBodyFully(SOCKET sock, HttpRequest& req, const std::string& leftover, size_t maxBodyBytes = kMaxHttpBodyBytes) {
    if (req.contentLength > maxBodyBytes) return false;
    std::string bodyPart = leftover;
    char buf[4096];
    while (bodyPart.size() < req.contentLength) {
        const size_t remaining = static_cast<size_t>(req.contentLength) - bodyPart.size();
        const int want = static_cast<int>(std::min<size_t>(sizeof(buf), remaining));
        const int n = recv(sock, buf, want, 0);
        if (n <= 0) return false;
        bodyPart.append(buf, static_cast<size_t>(n));
        if (bodyPart.size() > maxBodyBytes) return false;
    }
    req.body = bodyPart.substr(0, static_cast<size_t>(req.contentLength));
    return true;
}

std::string headerValue(const HttpRequest& req, const char* lowerKey) {
    auto it = req.headers.find(lowerKey);
    return it == req.headers.end() ? std::string{} : it->second;
}

struct PairedDeviceRecord {
    std::string deviceId;
    std::string name;
    std::string protectedSecret;
    std::string fingerprint;
    int64_t pairedAtMs = 0;
    int64_t lastSeenMs = 0;
    std::vector<uint8_t> sessionKey;
};

struct ActivePairSession {
    std::string pairCode;
    std::vector<uint8_t> secretBytes;
    std::vector<uint8_t> sessionKey;
    std::string fingerprint;
    int64_t expiresAtMs = 0;
    bool used = false;
};

struct WsClient {
    SOCKET sock = INVALID_SOCKET;
    std::string deviceId;
    std::string name;
    std::vector<uint8_t> sessionKey;
    std::mutex sendMutex;
    std::atomic_bool closed{false};
};

struct OfferedFile {
    std::string fileId;
    Path path;
    std::string fileName;
    std::string mimeType;
    uint64_t sizeBytes = 0;
    std::string sha256;
    int64_t createdAtMs = 0;
};

struct PendingOutbound {
    std::string msgId;
    Json msg;
    int64_t createdAtMs = 0;
    std::unordered_set<std::string> pendingDeviceIds;
};

struct Runtime {
    Path root;
    bool enabled = false;
    uint16_t port = kDefaultPort;
    bool autoCopy = true;
    bool showDevice = true;
    std::string installation;
    std::string status = "off";
    std::unordered_map<std::string, PairedDeviceRecord> devices;
    std::unique_ptr<ActivePairSession> activePair;

    std::mutex filesMutex;
    std::unordered_map<std::string, OfferedFile> offeredFiles;
    int64_t receivedCount = 0;

    std::mutex pendingMutex;
    std::vector<PendingOutbound> pendingOutbound;

    std::mutex mutex;
    std::mutex clientsMutex;
    std::vector<std::shared_ptr<WsClient>> clients;

    SOCKET listenSock = INVALID_SOCKET;
    SOCKET udpSock = INVALID_SOCKET;
    std::atomic_bool running{false};
    std::jthread tcpThread;
    std::jthread udpThread;
    std::jthread pushThread;
    std::mutex pushMutex;
    std::condition_variable_any pushWake;

    EchoIgnoreCache echoCache{3000};
    std::string lastPushedHash;
    uint64_t lastSeenClipId = 0;
    int64_t lastSeenClipUpdatedAt = 0;
    DWORD lastClipSeq = 0;
    bool wsaReady = false;
};

Runtime& rt() {
    static Runtime state;
    return state;
}

Json defaultsJson() {
    return {
        {"enabled", false},
        {"port", kDefaultPort},
        {"autoCopy", true},
        {"showDevice", true},
        {"installation", ""},
        {"devices", Json::array()},
    };
}

Path settingsFilePath(const Path& root) {
    return root / "lan_sync" / "settings.json";
}

void saveSettingsLocked(const Runtime& state) {
    if (state.root.empty()) return;
    const auto path = settingsFilePath(state.root);
    std::error_code ec;
    fs::create_directories(path.parent_path(), ec);
    Json devices = Json::array();
    for (const auto& [_, d] : state.devices) {
        devices.push_back({
            {"deviceId", d.deviceId},
            {"name", d.name},
            {"protectedSecret", d.protectedSecret},
            {"fingerprint", d.fingerprint},
            {"pairedAtMs", d.pairedAtMs},
            {"lastSeenMs", d.lastSeenMs},
        });
    }
    Json doc = {
        {"enabled", state.enabled},
        {"port", state.port},
        {"autoCopy", state.autoCopy},
        {"showDevice", state.showDevice},
        {"installation", state.installation},
        {"devices", std::move(devices)},
    };
    const auto tmpPath = path.wstring() + L".tmp";
    {
        std::ofstream ofs(tmpPath, std::ios::binary | std::ios::trunc);
        if (!ofs) return;
        const auto text = doc.dump(2);
        ofs.write(text.data(), static_cast<std::streamsize>(text.size()));
    }
    MoveFileExW(tmpPath.c_str(), path.wstring().c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH);
}

void ensureWsa() {
    auto& state = rt();
    if (state.wsaReady) return;
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2, 2), &wsa) == 0) {
        state.wsaReady = true;
    }
}

void closeSocketSafe(SOCKET& sock) {
    if (sock != INVALID_SOCKET) {
        shutdown(sock, SD_BOTH);
        closesocket(sock);
        sock = INVALID_SOCKET;
    }
}

std::vector<uint8_t> decodeSecretFromProtected(const std::string& protectedSecret) {
    std::string plainB64;
    if (!Crypto::dpapiUnprotectUtf8(protectedSecret, plainB64) || plainB64.empty()) return {};
    std::vector<uint8_t> raw;
    if (!Crypto::base64Decode(plainB64, raw) || raw.size() != 32) return {};
    return raw;
}

bool sendEncryptedText(const std::shared_ptr<WsClient>& client, const Json& msg) {
    if (client->closed.load()) return false;
    std::string env, err;
    if (!aesGcmEncryptEnvelope(msg.dump(), client->sessionKey, env, err)) return false;
    std::lock_guard lock(client->sendMutex);
    if (client->closed.load()) return false;
    const bool ok = sendWsFrame(client->sock, 0x1, reinterpret_cast<const uint8_t*>(env.data()), env.size());
    if (!ok) client->closed.store(true);
    return ok;
}

void closeAllClients() {
    auto& state = rt();
    std::lock_guard lock(state.clientsMutex);
    for (auto& c : state.clients) {
        c->closed.store(true);
        shutdown(c->sock, SD_BOTH);
        closesocket(c->sock);
    }
    state.clients.clear();
}

void removeClient(const std::shared_ptr<WsClient>& client) {
    auto& state = rt();
    client->closed.store(true);
    std::lock_guard lock(state.clientsMutex);
    state.clients.erase(
        std::remove_if(state.clients.begin(), state.clients.end(),
                       [&](const auto& item) { return item.get() == client.get(); }),
        state.clients.end());
}

size_t onlineClientCount() {
    auto& state = rt();
    std::lock_guard lock(state.clientsMutex);
    return state.clients.size();
}

std::unordered_set<std::string> allPairedDeviceIds() {
    auto& state = rt();
    std::lock_guard lock(state.mutex);
    std::unordered_set<std::string> ids;
    ids.reserve(state.devices.size());
    for (const auto& [devId, _] : state.devices) {
        if (!devId.empty()) ids.insert(devId);
    }
    return ids;
}

void enqueuePendingOutbound(
    const std::string& msgId,
    const Json& msg,
    const std::unordered_set<std::string>& targetDeviceIds) {
    if (msgId.empty() || targetDeviceIds.empty()) return;
    auto& state = rt();
    const int64_t now = nowMs();
    std::lock_guard lock(state.pendingMutex);
    state.pendingOutbound.erase(
        std::remove_if(
            state.pendingOutbound.begin(),
            state.pendingOutbound.end(),
            [now](const PendingOutbound& item) {
                return item.pendingDeviceIds.empty() || (now - item.createdAtMs) > kPendingOutboundTtlMs;
            }),
        state.pendingOutbound.end());
    while (state.pendingOutbound.size() >= kMaxPendingOutbound) {
        state.pendingOutbound.erase(state.pendingOutbound.begin());
    }
    PendingOutbound entry;
    entry.msgId = msgId;
    entry.msg = msg;
    entry.createdAtMs = now;
    entry.pendingDeviceIds = targetDeviceIds;
    state.pendingOutbound.push_back(std::move(entry));
}

void flushPendingOutboundForClient(const std::shared_ptr<WsClient>& client) {
    if (!client || client->closed.load()) return;
    auto& state = rt();
    const int64_t now = nowMs();
    std::vector<std::pair<std::string, Json>> toSend;
    {
        std::lock_guard lock(state.pendingMutex);
        state.pendingOutbound.erase(
            std::remove_if(
                state.pendingOutbound.begin(),
                state.pendingOutbound.end(),
                [now](const PendingOutbound& item) {
                    return item.pendingDeviceIds.empty() || (now - item.createdAtMs) > kPendingOutboundTtlMs;
                }),
            state.pendingOutbound.end());
        for (const auto& item : state.pendingOutbound) {
            if (item.pendingDeviceIds.count(client->deviceId) > 0) {
                toSend.emplace_back(item.msgId, item.msg);
            }
        }
    }
    if (toSend.empty()) return;

    std::vector<std::string> deliveredMsgIds;
    for (const auto& [msgId, msg] : toSend) {
        if (sendEncryptedText(client, msg)) {
            deliveredMsgIds.push_back(msgId);
        } else {
            break;
        }
    }
    if (deliveredMsgIds.empty()) return;

    {
        std::lock_guard lock(state.pendingMutex);
        std::unordered_set<std::string> doneSet(deliveredMsgIds.begin(), deliveredMsgIds.end());
        for (auto& item : state.pendingOutbound) {
            if (doneSet.count(item.msgId) > 0) {
                item.pendingDeviceIds.erase(client->deviceId);
            }
        }
        state.pendingOutbound.erase(
            std::remove_if(
                state.pendingOutbound.begin(),
                state.pendingOutbound.end(),
                [](const PendingOutbound& item) { return item.pendingDeviceIds.empty(); }),
            state.pendingOutbound.end());
    }
    LOG_INFO("LanSync: flushed {} queued message(s) to {}", deliveredMsgIds.size(), client->name);
}

Json deliverOrQueueToPhones(
    const Json& msg,
    const std::string& msgId,
    const std::string& extraKey = {},
    const std::string& extraVal = {}) {
    auto& state = rt();
    std::vector<std::shared_ptr<WsClient>> snapshot;
    {
        std::lock_guard lock(state.clientsMutex);
        snapshot = state.clients;
    }
    const auto pairedIds = allPairedDeviceIds();
    if (snapshot.empty() && pairedIds.empty()) {
        return {{"ok", false}, {"error", "no_online_device"}};
    }

    int sentCount = 0;
    std::unordered_set<std::string> deliveredIds;
    for (const auto& c : snapshot) {
        if (sendEncryptedText(c, msg)) {
            ++sentCount;
            deliveredIds.insert(c->deviceId);
        }
    }

    std::unordered_set<std::string> offlineIds;
    for (const auto& devId : pairedIds) {
        if (deliveredIds.count(devId) == 0) {
            offlineIds.insert(devId);
        }
    }
    if (!offlineIds.empty()) {
        enqueuePendingOutbound(msgId, msg, offlineIds);
    }

    auto attachExtra = [&](Json& resp) {
        if (!extraKey.empty()) resp[extraKey] = extraVal;
        return resp;
    };

    if (sentCount > 0) {
        Json resp = {
            {"ok", true},
            {"queued", false},
            {"count", sentCount},
            {"queuedCount", offlineIds.size()},
        };
        return attachExtra(resp);
    }
    if (!offlineIds.empty()) {
        Json resp = {
            {"ok", true},
            {"queued", true},
            {"count", 0},
            {"queuedCount", offlineIds.size()},
        };
        return attachExtra(resp);
    }
    return {{"ok", false}, {"error", "no_online_device"}};
}

Json buildStatusViewLocked(const Runtime& state) {
    Json devs = Json::array();
    std::unordered_set<std::string> onlineIds;
    {
        std::lock_guard cl(const_cast<std::mutex&>(state.clientsMutex));
        for (const auto& c : state.clients) {
            if (!c->closed.load()) onlineIds.insert(c->deviceId);
        }
    }
    for (const auto& [_, d] : state.devices) {
        devs.push_back({
            {"deviceId", d.deviceId},
            {"name", d.name},
            {"fingerprint", d.fingerprint},
            {"lastSeenMs", d.lastSeenMs},
            {"online", onlineIds.count(d.deviceId) > 0},
        });
    }
    Json hosts = Json::array();
    for (const auto& ip : enumerateLocalIpv4Hosts()) hosts.push_back(ip);
    const std::string receivedDir = state.root.empty()
        ? std::string{}
        : Win::wstringToUtf8((state.root / "lan_sync" / "received").wstring());

    return {
        {"enabled", state.enabled},
        {"port", state.port},
        {"autoCopy", state.autoCopy},
        {"showDevice", state.showDevice},
        {"deviceId", state.installation},
        {"deviceName", deviceName()},
        {"status", state.status},
        {"onlineCount", onlineIds.size()},
        {"receivedDir", receivedDir},
        {"receivedCount", state.receivedCount},
        {"hosts", std::move(hosts)},
        {"devices", std::move(devs)},
    };
}

bool authenticateRequest(const HttpRequest& req, std::string& outDeviceId, std::string& outName, std::vector<uint8_t>& outSessionKey) {
    const std::string devId = headerValue(req, "x-t3k-device");
    const std::string tsStr = headerValue(req, "x-t3k-ts");
    const std::string sig = headerValue(req, "x-t3k-sig");
    if (devId.empty() || tsStr.empty() || sig.empty()) return false;
    const int64_t ts = std::strtoll(tsStr.c_str(), nullptr, 10);
    if (std::llabs(nowMs() - ts) > kAuthWindowMs) return false;

    auto& state = rt();
    std::lock_guard lock(state.mutex);
    auto it = state.devices.find(devId);
    if (it == state.devices.end() || it->second.sessionKey.size() != 32) return false;
    const std::string expected = signRequest(it->second.sessionKey, req.method, req.path, tsStr);
    if (!verifySignatureHex(expected, sig)) return false;

    it->second.lastSeenMs = nowMs();
    outDeviceId = it->second.deviceId;
    outName = it->second.name;
    outSessionKey = it->second.sessionKey;
    return true;
}

Json collectRecentDeltaItems(int64_t limit = kMaxDeltaItems) {
    Json arr = Json::array();
    auto index = takeClipJson(t3k_clip_drive_index());
    if (!index.is_array()) return arr;

    struct RowRef {
        uint64_t id = 0;
        int64_t updatedAt = 0;
    };
    std::vector<RowRef> rows;
    rows.reserve(index.size());
    for (const auto& row : index) {
        const auto kind = row.value("kind", "");
        if (kind != "text" && kind != "color") continue;
        rows.push_back({row.value("id", 0ULL), row.value("updatedAt", 0LL)});
    }
    std::sort(rows.begin(), rows.end(), [](const RowRef& a, const RowRef& b) { return a.updatedAt > b.updatedAt; });
    if (static_cast<int64_t>(rows.size()) > limit) rows.resize(static_cast<size_t>(limit));

    for (const auto& r : rows) {
        auto item = takeClipJson(t3k_clip_drive_export(r.id));
        if (!item.is_object()) continue;
        const std::string text = item.value("text", "");
        if (text.empty()) continue;
        const std::string kind = item.value("kind", "text");
        arr.push_back({
            {"kind", kind},
            {"text", text},
            {"contentHash", Crypto::sha256Hex(text)},
            {"pinned", item.value("pinned", false)},
            {"note", item.value("note", "")},
            {"updatedAtMs", item.value("updatedAt", nowMs())},
        });
    }
    return arr;
}

void applyIncomingClipboardItem(const Json& payload, const std::string& originName) {
    const std::string text = payload.value("text", "");
    if (text.empty() || text.size() > 512u * 1024u || text.find('\0') != std::string::npos) return;
    if (PasswordVault::protectedText(text)) return;

    const std::string kindStr = payload.value("kind", "text");
    const uint8_t kindVal = (kindStr == "color") ? 3 : 0;
    const std::string note = payload.value("note", "");

    const std::string hash = Crypto::sha256Hex(text);
    auto& state = rt();
    state.echoCache.mark(hash, nowMs());

    bool showDevice = true;
    bool autoCopy = true;
    {
        std::lock_guard lock(state.mutex);
        showDevice = state.showDevice;
        autoCopy = state.autoCopy;
    }

    auto guard = PasswordVault::guardHistoryWrite();
    auto& mgr = ClipboardManager::instance();
    bool copied = false;
    if (mgr.isEnabled()) {
        if (!mgr.isStoreReady()) {
            (void)mgr.waitForStoreReady(1500u);
        }
        const auto s = mgr.getSettings();
        if (s.maxItems > 0) {
            const std::string sourceLabel = showDevice ? ("手机 · " + originName) : "手机";
            const uint64_t id = t3k_clip_add_item(
                kindVal,
                text.c_str(),
                "",
                0,
                0,
                "",
                sourceLabel.c_str(),
                static_cast<uint64_t>(text.size()),
                static_cast<uint32_t>(s.maxItems),
                static_cast<uint32_t>(s.maxDays),
                "",
                "");
            if (id > 0) {
                if (!note.empty()) {
                    t3k_clip_set_item_note(id, note.c_str());
                }
                mgr.notifyDriveChanged();
                if (autoCopy) {
                    copied = mgr.activateItem(id, false, false, nullptr, false, false);
                }
            }
        }
    }
    if (autoCopy && !copied) {
        (void)mgr.copyTextToSystemClipboard(text);
    }
}

ClipboardManager::ExternalFileImportResult applyIncomingReceivedFile(
    const Path& filePath,
    const std::string& originName) {
    bool showDevice = true;
    bool autoCopy = true;
    {
        std::lock_guard lock(rt().mutex);
        showDevice = rt().showDevice;
        autoCopy = rt().autoCopy;
    }
    const std::string sourceLabel = showDevice ? ("手机 · " + originName) : "手机";
    const auto res = ClipboardManager::instance().importExternalFileToClipboard(
        filePath, sourceLabel, autoCopy);
    LOG_INFO(
        "LanSync: imported received file to clipboard (historyId={}, asImage={}, copied={})",
        res.historyId,
        res.importedAsImage,
        res.copiedToClipboard);
    return res;
}

void handlePairRequest(SOCKET sock, const HttpRequest& req) {
    auto body = Json::parse(req.body, nullptr, false);
    if (!body.is_object()) {
        sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"invalid_json"})");
        return;
    }
    const std::string devId = trimAscii(body.value("deviceId", ""));
    const std::string name = trimAscii(body.value("name", "Android"));
    const std::string pairCode = trimAscii(body.value("pairCode", ""));
    const std::string tsStr = body.contains("ts") ? (body["ts"].is_string() ? body["ts"].get<std::string>() : std::to_string(body["ts"].get<int64_t>())) : "";
    const std::string sig = body.value("sig", "");

    if (devId.empty() || devId.size() > 128 || pairCode.empty() || tsStr.empty() || sig.empty()) {
        sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"missing_fields"})");
        return;
    }
    const int64_t ts = std::strtoll(tsStr.c_str(), nullptr, 10);
    if (std::llabs(nowMs() - ts) > kAuthWindowMs) {
        sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"clock_skew"})");
        return;
    }

    auto& state = rt();
    std::lock_guard lock(state.mutex);
    if (!state.activePair || state.activePair->used || nowMs() > state.activePair->expiresAtMs) {
        sendHttpResponse(sock, 403, "Forbidden", "application/json", R"({"ok":false,"error":"pair_expired"})");
        return;
    }
    if (!verifySignatureHex(toLowerAscii(state.activePair->pairCode), toLowerAscii(pairCode))) {
        sendHttpResponse(sock, 403, "Forbidden", "application/json", R"({"ok":false,"error":"invalid_pair_code"})");
        return;
    }
    const std::string expected = signPairRequest(state.activePair->sessionKey, pairCode, devId, tsStr);
    if (!verifySignatureHex(expected, sig)) {
        sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"bad_signature"})");
        return;
    }

    const std::string secretB64 = Crypto::base64Encode(state.activePair->secretBytes.data(), state.activePair->secretBytes.size());
    std::string protectedSecret;
    if (!Crypto::dpapiProtectUtf8(secretB64, protectedSecret)) {
        sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"dpapi_failed"})");
        return;
    }

    PairedDeviceRecord rec;
    rec.deviceId = devId;
    rec.name = name.empty() ? "Android" : name.substr(0, 64);
    rec.protectedSecret = std::move(protectedSecret);
    rec.fingerprint = state.activePair->fingerprint;
    rec.pairedAtMs = nowMs();
    rec.lastSeenMs = rec.pairedAtMs;
    rec.sessionKey = state.activePair->sessionKey;
    state.devices[devId] = std::move(rec);
    state.activePair->used = true;
    saveSettingsLocked(state);

    Json resp = {
        {"ok", true},
        {"deviceId", state.installation},
        {"name", deviceName()},
        {"port", state.port},
    };
    sendHttpResponse(sock, 200, "OK", "application/json", resp.dump());
}

void handleWsSession(SOCKET sock, const HttpRequest& req) {
    std::string deviceId, mobileName;
    std::vector<uint8_t> sessionKey;
    if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
        sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
        return;
    }
    const std::string wsKey = headerValue(req, "sec-websocket-key");
    if (wsKey.empty()) {
        sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"missing_ws_key"})");
        return;
    }

    const std::string accept = computeWebSocketAccept(wsKey);
    std::ostringstream oss;
    oss << "HTTP/1.1 101 Switching Protocols\r\n"
        << "Upgrade: websocket\r\n"
        << "Connection: Upgrade\r\n"
        << "Sec-WebSocket-Accept: " << accept << "\r\n\r\n";
    if (!sendAll(sock, oss.str())) return;

    auto client = std::make_shared<WsClient>();
    client->sock = sock;
    client->deviceId = deviceId;
    client->name = mobileName;
    client->sessionKey = std::move(sessionKey);

    {
        auto& state = rt();
        std::vector<std::shared_ptr<WsClient>> staleClients;
        {
            std::lock_guard lock(state.clientsMutex);
            auto it = state.clients.begin();
            while (it != state.clients.end()) {
                if ((*it)->deviceId == deviceId) {
                    staleClients.push_back(*it);
                    it = state.clients.erase(it);
                } else {
                    ++it;
                }
            }
            state.clients.push_back(client);
        }
        for (const auto& old : staleClients) {
            old->closed.store(true);
            shutdown(old->sock, SD_BOTH);
            closesocket(old->sock);
        }
    }
    LOG_INFO("LanSync: ws client connected (device={}, name={})", deviceId, mobileName);
    DWORD timeoutMs = 90000;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&timeoutMs), sizeof(timeoutMs));
    flushPendingOutboundForClient(client);

    uint8_t opcode = 0;
    std::vector<uint8_t> payload;
    while (rt().running.load() && !client->closed.load()) {
        if (!readWsFrame(sock, opcode, payload)) break;
        if (opcode == 0x8) {
            break;
        }
        if (opcode == 0x9) {
            std::lock_guard lock(client->sendMutex);
            sendWsFrame(sock, 0xA, payload.data(), payload.size());
            continue;
        }
        if (opcode != 0x1) continue;

        std::string envText(payload.begin(), payload.end());
        std::string plain, err;
        if (!aesGcmDecryptEnvelope(envText, client->sessionKey, plain, err)) {
            continue;
        }
        auto msg = Json::parse(plain, nullptr, false);
        if (!msg.is_object()) continue;
        const std::string type = msg.value("type", "");
        if (type == "ping") {
            sendEncryptedText(client, {{"type", "pong"}, {"ts", nowMs()}});
        } else if (type == "clipboard.upsert") {
            const std::string msgId = msg.value("msgId", "");
            const std::string originName = msg.value("originName", client->name);
            LOG_INFO("LanSync: received clipboard.upsert from {} (msgId={})", originName, msgId);
            if (msg.contains("payload") && msg["payload"].is_object()) {
                applyIncomingClipboardItem(msg["payload"], originName);
            }
            if (!msgId.empty()) {
                sendEncryptedText(client, {{"type", "ack"}, {"msgId", msgId}});
            }
        } else if (type == "url.open") {
            const std::string msgId = msg.value("msgId", "");
            const std::string originName = msg.value("originName", client->name);
            std::string rawUrl;
            if (msg.contains("payload") && msg["payload"].is_object()) {
                rawUrl = msg["payload"].value("url", "");
            }
            const std::string url = normalizeOpenUrl(rawUrl);
            if (!isAllowedOpenUrl(url)) {
                LOG_WARN("LanSync: rejected invalid url.open from {} (msgId={})", originName, msgId);
                if (!msgId.empty()) {
                    sendEncryptedText(client, {{"type", "ack"}, {"msgId", msgId}, {"ok", false}, {"error", "invalid_url"}});
                }
            } else {
                LOG_INFO("LanSync: opening url from {} (msgId={})", originName, msgId);
                const std::wstring urlW = Win::utf8ToWstring(url);
                const bool opened = Win::openUrl(urlW);
                if (!opened) {
                    LOG_WARN("LanSync: WinUtils::openUrl failed for url.open (msgId={})", msgId);
                }
                if (!msgId.empty()) {
                    sendEncryptedText(client, {{"type", "ack"}, {"msgId", msgId}, {"ok", opened}});
                }
            }
        } else if (type == "remote.action") {
            const std::string msgId = msg.value("msgId", "");
            const std::string originName = msg.value("originName", client->name);
            std::string action;
            if (msg.contains("payload") && msg["payload"].is_object()) {
                action = msg["payload"].value("action", "");
            }
            if (!isAllowedRemoteAction(action)) {
                LOG_WARN("LanSync: rejected unsupported remote.action '{}' from {} (msgId={})",
                         action, originName, msgId);
                if (!msgId.empty()) {
                    sendEncryptedText(client, {{"type", "ack"}, {"msgId", msgId}, {"ok", false}, {"error", "unsupported_action"}});
                }
            } else {
                LOG_INFO("LanSync: executing remote.action '{}' from {} (msgId={})", action, originName, msgId);
                bool ok = false;
                if (action == "lock_screen") {
                    ok = executeLockScreenAction();
                } else if (action == "screenshot_to_phone") {
                    Path dataRoot;
                    {
                        std::lock_guard lock(rt().mutex);
                        dataRoot = rt().root;
                    }
                    if (!dataRoot.empty()) {
                        const Path shotsDir = dataRoot / "lan_sync" / "remote_shots";
                        const std::string shotName = "pc_screen_" + std::to_string(nowMs()) + ".png";
                        const Path shotPath = shotsDir / Win::utf8ToWstring(shotName);
                        std::string shotErr;
                        if (capturePrimaryScreenToPng(shotPath, shotErr)) {
                            const auto offerRes = sendFilePathToPhones(shotPath, shotName);
                            ok = offerRes.value("ok", false);
                            pruneOldRemoteScreenshots(shotsDir, 5, shotPath);
                        } else {
                            LOG_WARN("LanSync: screenshot_to_phone failed ({})", shotErr);
                        }
                    }
                } else {
                    ok = executeRemoteKeyAction(action);
                }
                if (!msgId.empty()) {
                    sendEncryptedText(client, {{"type", "ack"}, {"msgId", msgId}, {"ok", ok}, {"action", action}});
                }
            }
        }
    }
    LOG_INFO("LanSync: ws client disconnected (device={})", deviceId);
    removeClient(client);
}

std::string bytesToLowerHex(const uint8_t* data, size_t len) {
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.reserve(len * 2);
    for (size_t i = 0; i < len; ++i) {
        out.push_back(kHex[(data[i] >> 4) & 0xF]);
        out.push_back(kHex[data[i] & 0xF]);
    }
    return out;
}

std::string sha256FileHex(const Path& filePath, uint64_t& outSize) {
    outSize = 0;
    std::ifstream ifs(filePath, std::ios::binary);
    if (!ifs) return {};

    BCRYPT_ALG_HANDLE hAlg = nullptr;
    BCRYPT_HASH_HANDLE hHash = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_SHA256_ALGORITHM, nullptr, 0))) {
        return {};
    }
    if (!BCRYPT_SUCCESS(BCryptCreateHash(hAlg, &hHash, nullptr, 0, nullptr, 0, 0))) {
        BCryptCloseAlgorithmProvider(hAlg, 0);
        return {};
    }
    std::vector<char> buf(64 * 1024);
    while (ifs) {
        ifs.read(buf.data(), static_cast<std::streamsize>(buf.size()));
        const auto got = ifs.gcount();
        if (got > 0) {
            outSize += static_cast<uint64_t>(got);
            BCryptHashData(hHash, reinterpret_cast<PUCHAR>(buf.data()), static_cast<ULONG>(got), 0);
        }
    }
    uint8_t digest[32]{};
    const NTSTATUS st = BCryptFinishHash(hHash, digest, sizeof(digest), 0);
    BCryptDestroyHash(hHash);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    return BCRYPT_SUCCESS(st) ? bytesToLowerHex(digest, sizeof(digest)) : std::string{};
}

std::string guessMimeType(const Path& filePath) {
    const std::string ext = toLowerAscii(Win::wstringToUtf8(filePath.extension().wstring()));
    if (ext == ".png") return "image/png";
    if (ext == ".jpg" || ext == ".jpeg") return "image/jpeg";
    if (ext == ".gif") return "image/gif";
    if (ext == ".webp") return "image/webp";
    if (ext == ".pdf") return "application/pdf";
    if (ext == ".txt" || ext == ".log" || ext == ".md") return "text/plain";
    if (ext == ".json") return "application/json";
    if (ext == ".zip") return "application/zip";
    if (ext == ".mp4") return "video/mp4";
    return "application/octet-stream";
}

Path ensureUniquePath(const Path& dir, const std::string& safeNameUtf8) {
    const Path base = Path(Win::utf8ToWstring(safeNameUtf8));
    Path candidate = dir / base;
    if (!fs::exists(candidate)) return candidate;
    const auto stem = base.stem().wstring();
    const auto ext = base.extension().wstring();
    for (int i = 1; i < 1000; ++i) {
        candidate = dir / (stem + L"_" + std::to_wstring(i) + ext);
        if (!fs::exists(candidate)) return candidate;
    }
    return dir / (std::to_wstring(nowMs()) + L"_" + base.wstring());
}

void handleFileUpload(SOCKET sock, const HttpRequest& req, const std::string& leftover) {
    std::string deviceId, mobileName;
    std::vector<uint8_t> sessionKey;
    if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
        sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
        return;
    }
    if (req.contentLength == 0 || req.contentLength > kMaxFileBytes) {
        sendHttpResponse(sock, 413, "Payload Too Large", "application/json", R"({"ok":false,"error":"invalid_size"})");
        return;
    }
    std::string rawName = "file.bin";
    const std::string nameB64 = headerValue(req, "x-t3k-filename-b64");
    if (!nameB64.empty()) {
        std::vector<uint8_t> decoded;
        if (Crypto::base64Decode(nameB64, decoded) && !decoded.empty()) {
            rawName.assign(reinterpret_cast<const char*>(decoded.data()), decoded.size());
        }
    }
    const std::string safeName = sanitizeFileName(rawName);
    const std::string expectedSha = toLowerAscii(trimAscii(headerValue(req, "x-t3k-sha256")));

    Path recvDir;
    {
        std::lock_guard lock(rt().mutex);
        recvDir = rt().root / "lan_sync" / "received";
    }
    std::error_code ec;
    fs::create_directories(recvDir, ec);
    const Path finalPath = ensureUniquePath(recvDir, safeName);
    const Path tmpPath = Path(finalPath.wstring() + L".tmp");

    std::ofstream ofs(tmpPath, std::ios::binary | std::ios::trunc);
    if (!ofs) {
        sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"open_failed"})");
        return;
    }

    BCRYPT_ALG_HANDLE hAlg = nullptr;
    BCRYPT_HASH_HANDLE hHash = nullptr;
    if (BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_SHA256_ALGORITHM, nullptr, 0))) {
        if (!BCRYPT_SUCCESS(BCryptCreateHash(hAlg, &hHash, nullptr, 0, nullptr, 0, 0))) {
            BCryptCloseAlgorithmProvider(hAlg, 0);
            hAlg = nullptr;
        }
    }

    DWORD timeoutMs = 60000;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&timeoutMs), sizeof(timeoutMs));

    uint64_t remaining = req.contentLength;
    bool ioOk = true;
    auto writeChunk = [&](const char* data, size_t n) {
        if (n == 0 || !ioOk) return;
        ofs.write(data, static_cast<std::streamsize>(n));
        if (!ofs) {
            ioOk = false;
            return;
        }
        if (hHash) {
            BCryptHashData(hHash, reinterpret_cast<PUCHAR>(const_cast<char*>(data)), static_cast<ULONG>(n), 0);
        }
    };

    if (!leftover.empty()) {
        const size_t take = static_cast<size_t>(std::min<uint64_t>(leftover.size(), remaining));
        writeChunk(leftover.data(), take);
        remaining -= take;
    }

    std::vector<char> buf(64 * 1024);
    while (ioOk && remaining > 0) {
        const int want = static_cast<int>(std::min<uint64_t>(buf.size(), remaining));
        const int n = recv(sock, buf.data(), want, 0);
        if (n <= 0) {
            ioOk = false;
            break;
        }
        writeChunk(buf.data(), static_cast<size_t>(n));
        remaining -= static_cast<uint64_t>(n);
    }
    ofs.close();

    std::string actualSha;
    if (hHash) {
        uint8_t digest[32]{};
        if (BCRYPT_SUCCESS(BCryptFinishHash(hHash, digest, sizeof(digest), 0))) {
            actualSha = bytesToLowerHex(digest, sizeof(digest));
        }
        BCryptDestroyHash(hHash);
    }
    if (hAlg) BCryptCloseAlgorithmProvider(hAlg, 0);

    if (!ioOk || remaining != 0) {
        fs::remove(tmpPath, ec);
        sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"incomplete_upload"})");
        return;
    }
    if (!expectedSha.empty() && !actualSha.empty() && !verifySignatureHex(expectedSha, actualSha)) {
        fs::remove(tmpPath, ec);
        sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"sha256_mismatch"})");
        return;
    }
    if (!MoveFileExW(tmpPath.wstring().c_str(), finalPath.wstring().c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        fs::remove(tmpPath, ec);
        sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"rename_failed"})");
        return;
    }

    {
        std::lock_guard lock(rt().mutex);
        ++rt().receivedCount;
    }
    const std::string savedName = Win::wstringToUtf8(finalPath.filename().wstring());
    const auto clipRes = applyIncomingReceivedFile(finalPath, mobileName);
    LOG_INFO("LanSync: received file {} ({} bytes) from {}", savedName, req.contentLength, mobileName);
    Json resp = {
        {"ok", true},
        {"fileName", savedName},
        {"savedPath", Win::wstringToUtf8(finalPath.wstring())},
        {"sizeBytes", req.contentLength},
        {"sha256", actualSha},
        {"clipboardCopied", clipRes.copiedToClipboard},
        {"clipboardHistoryId", clipRes.historyId},
    };
    sendHttpResponse(sock, 200, "OK", "application/json", resp.dump());
}

void handleFileDownload(SOCKET sock, const HttpRequest& req) {
    std::string deviceId, mobileName;
    std::vector<uint8_t> sessionKey;
    if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
        sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
        return;
    }
    const std::string fileId = req.path.substr(std::string_view("/api/v1/files/").size());
    OfferedFile offered;
    {
        std::lock_guard lock(rt().filesMutex);
        auto it = rt().offeredFiles.find(fileId);
        if (it == rt().offeredFiles.end()) {
            sendHttpResponse(sock, 404, "Not Found", "application/json", R"({"ok":false,"error":"file_not_found"})");
            return;
        }
        offered = it->second;
    }
    std::ifstream ifs(offered.path, std::ios::binary);
    if (!ifs) {
        sendHttpResponse(sock, 404, "Not Found", "application/json", R"({"ok":false,"error":"file_missing"})");
        return;
    }
    std::ostringstream oss;
    oss << "HTTP/1.1 200 OK\r\n"
        << "Content-Type: " << offered.mimeType << "\r\n"
        << "Content-Length: " << offered.sizeBytes << "\r\n"
        << "X-T3K-Sha256: " << offered.sha256 << "\r\n"
        << "Connection: close\r\n\r\n";
    if (!sendAll(sock, oss.str())) return;

    std::vector<char> buf(64 * 1024);
    while (ifs) {
        ifs.read(buf.data(), static_cast<std::streamsize>(buf.size()));
        const auto got = ifs.gcount();
        if (got > 0) {
            if (!sendAll(sock, reinterpret_cast<const uint8_t*>(buf.data()), static_cast<size_t>(got))) {
                break;
            }
        }
    }
    LOG_INFO("LanSync: sent file {} ({} bytes) to {}", offered.fileName, offered.sizeBytes, mobileName);
}

void handleClientSocket(SOCKET sock) {
    DWORD timeoutMs = 15000;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char*>(&timeoutMs), sizeof(timeoutMs));

    HttpRequest req;
    std::string leftover;
    if (readHttpHeaders(sock, req, leftover)) {
        if (req.method == "POST" && req.path == "/api/v1/files") {
            handleFileUpload(sock, req, leftover);
        } else if (req.method == "GET" && req.path.rfind("/api/v1/files/", 0) == 0) {
            handleFileDownload(sock, req);
        } else if (req.method == "POST" && req.path == "/api/v1/vault/backup") {
            std::string deviceId, mobileName;
            std::vector<uint8_t> sessionKey;
            if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
                sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
            } else if (!readHttpBodyFully(sock, req, leftover, kMaxVaultBackupBytes)) {
                sendHttpResponse(sock, 413, "Payload Too Large", "application/json", R"({"ok":false,"error":"invalid_size"})");
            } else {
                std::string plain, decErr;
                common::WipeString<char> wipe{plain};
                if (!aesGcmDecryptEnvelope(req.body, sessionKey, plain, decErr)) {
                    sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"decrypt_failed"})");
                } else {
                    Path dataRoot;
                    {
                        std::lock_guard lock(rt().mutex);
                        dataRoot = rt().root;
                    }
                    MobileVaultBackupMeta meta;
                    std::string saveErr;
                    if (!saveMobileVaultBackup(dataRoot, deviceId, mobileName, plain, nowMs(), meta, saveErr)) {
                        LOG_WARN("LanSync: vault backup rejected for device={} ({})", deviceId, saveErr);
                        Json resp = {{"ok", false}, {"error", saveErr}};
                        sendHttpResponse(sock, 400, "Bad Request", "application/json", resp.dump());
                    } else {
                        Json resp = {
                            {"ok", true},
                            {"backupId", meta.deviceId},
                            {"revision", meta.revision},
                            {"entryCount", meta.entryCount},
                            {"backedUpAtMs", meta.backedUpAtMs},
                            {"payloadSha256", meta.payloadSha256},
                        };
                        sendHttpResponse(sock, 200, "OK", "application/json", resp.dump());
                    }
                }
            }
        } else if (req.method == "GET" && req.path == "/ws/v1") {
            handleWsSession(sock, req);
        } else if (!readHttpBodyFully(sock, req, leftover)) {
            sendHttpResponse(sock, 400, "Bad Request", "application/json", R"({"ok":false,"error":"invalid_body"})");
        } else if (req.method == "GET" && req.path == "/api/v1/health") {
            auto& state = rt();
            std::string devId;
            uint16_t port = kDefaultPort;
            {
                std::lock_guard lock(state.mutex);
                devId = state.installation;
                port = state.port;
            }
            Json resp = {
                {"ok", true},
                {"v", 1},
                {"deviceId", devId},
                {"name", deviceName()},
                {"port", port},
            };
            sendHttpResponse(sock, 200, "OK", "application/json", resp.dump());
        } else if (req.method == "POST" && req.path == "/api/v1/pair") {
            handlePairRequest(sock, req);
        } else if (req.method == "GET" && req.path == "/api/v1/vault/backups") {
            std::string deviceId, mobileName;
            std::vector<uint8_t> sessionKey;
            if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
                sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
            } else {
                Path dataRoot;
                {
                    std::lock_guard lock(rt().mutex);
                    dataRoot = rt().root;
                }
                Json plain = {{"ok", true}, {"backups", listMobileVaultBackups(dataRoot, deviceId)}};
                std::string env, err;
                if (aesGcmEncryptEnvelope(plain.dump(), sessionKey, env, err)) {
                    sendHttpResponse(sock, 200, "OK", "application/json", env);
                } else {
                    sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"encrypt_failed"})");
                }
            }
        } else if (req.method == "GET" && req.path.rfind("/api/v1/vault/backup/", 0) == 0) {
            std::string deviceId, mobileName;
            std::vector<uint8_t> sessionKey;
            if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
                sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
            } else {
                std::string targetId = req.path.substr(std::string_view("/api/v1/vault/backup/").size());
                if (targetId == "self") targetId = deviceId;
                Path dataRoot;
                {
                    std::lock_guard lock(rt().mutex);
                    dataRoot = rt().root;
                }
                std::string plain, loadErr;
                common::WipeString<char> wipe{plain};
                MobileVaultBackupMeta meta;
                if (!loadMobileVaultBackupPlaintext(dataRoot, targetId, plain, meta, loadErr)) {
                    sendHttpResponse(sock, 404, "Not Found", "application/json", R"({"ok":false,"error":"backup_not_found"})");
                } else {
                    std::string env, err;
                    if (aesGcmEncryptEnvelope(plain, sessionKey, env, err)) {
                        sendHttpResponse(sock, 200, "OK", "application/json", env);
                    } else {
                        sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"encrypt_failed"})");
                    }
                }
            }
        } else if (req.method == "GET" && req.path == "/api/v1/sync/delta") {
            std::string deviceId, mobileName;
            std::vector<uint8_t> sessionKey;
            if (!authenticateRequest(req, deviceId, mobileName, sessionKey)) {
                sendHttpResponse(sock, 401, "Unauthorized", "application/json", R"({"ok":false,"error":"unauthorized"})");
            } else {
                Json plain = {
                    {"items", collectRecentDeltaItems(kMaxDeltaItems)},
                    {"serverTimeMs", nowMs()},
                };
                std::string env, err;
                if (aesGcmEncryptEnvelope(plain.dump(), sessionKey, env, err)) {
                    sendHttpResponse(sock, 200, "OK", "application/json", env);
                } else {
                    sendHttpResponse(sock, 500, "Internal Server Error", "application/json", R"({"ok":false,"error":"encrypt_failed"})");
                }
            }
        } else {
            sendHttpResponse(sock, 404, "Not Found", "application/json", R"({"ok":false,"error":"not_found"})");
        }
    }
    shutdown(sock, SD_BOTH);
    closesocket(sock);
}

void tcpServerLoop(std::stop_token token, uint16_t port) {
    auto& state = rt();
    ensureWsa();
    SOCKET listenSock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (listenSock == INVALID_SOCKET) {
        std::lock_guard lock(state.mutex);
        state.status = "error";
        return;
    }
    BOOL reuse = TRUE;
    setsockopt(listenSock, SOL_SOCKET, SO_REUSEADDR, reinterpret_cast<const char*>(&reuse), sizeof(reuse));

    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons(port);
    if (bind(listenSock, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) == SOCKET_ERROR ||
        listen(listenSock, SOMAXCONN) == SOCKET_ERROR) {
        closesocket(listenSock);
        std::lock_guard lock(state.mutex);
        state.status = "error";
        LOG_WARN("LanSync: bind/listen failed on port {}", port);
        return;
    }
    {
        std::lock_guard lock(state.mutex);
        state.listenSock = listenSock;
        state.status = "listening";
    }
    LOG_INFO("LanSync: listening on TCP port {}", port);

    while (!token.stop_requested() && state.running.load()) {
        sockaddr_in clientAddr{};
        int clientLen = sizeof(clientAddr);
        SOCKET clientSock = accept(listenSock, reinterpret_cast<sockaddr*>(&clientAddr), &clientLen);
        if (clientSock == INVALID_SOCKET) {
            if (!state.running.load() || token.stop_requested()) break;
            continue;
        }
        std::thread([clientSock] { handleClientSocket(clientSock); }).detach();
    }
    {
        std::lock_guard lock(state.mutex);
        closeSocketSafe(state.listenSock);
    }
}

void udpDiscoveryLoop(std::stop_token token) {
    auto& state = rt();
    ensureWsa();
    SOCKET udp = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (udp == INVALID_SOCKET) return;
    BOOL reuse = TRUE;
    setsockopt(udp, SOL_SOCKET, SO_REUSEADDR, reinterpret_cast<const char*>(&reuse), sizeof(reuse));
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons(kDiscoveryPort);
    if (bind(udp, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) == SOCKET_ERROR) {
        closesocket(udp);
        return;
    }
    {
        std::lock_guard lock(state.mutex);
        state.udpSock = udp;
    }

    char buf[2048];
    while (!token.stop_requested() && state.running.load()) {
        sockaddr_in from{};
        int fromLen = sizeof(from);
        const int n = recvfrom(udp, buf, sizeof(buf) - 1, 0, reinterpret_cast<sockaddr*>(&from), &fromLen);
        if (n <= 0) {
            if (!state.running.load() || token.stop_requested()) break;
            continue;
        }
        buf[n] = '\0';
        auto req = Json::parse(buf, nullptr, false);
        if (!req.is_object() || req.value("t", "") != "discover") continue;

        std::string devId;
        uint16_t port = kDefaultPort;
        {
            std::lock_guard lock(state.mutex);
            devId = state.installation;
            port = state.port;
        }
        Json hosts = Json::array();
        for (const auto& ip : enumerateLocalIpv4Hosts()) hosts.push_back(ip);
        Json reply = {
            {"t", "announce"},
            {"v", 1},
            {"deviceId", devId},
            {"name", deviceName()},
            {"port", port},
            {"hosts", std::move(hosts)},
            {"nonce", req.value("nonce", "")},
        };
        const std::string text = reply.dump();
        sendto(udp, text.data(), static_cast<int>(text.size()), 0, reinterpret_cast<const sockaddr*>(&from), fromLen);
    }
    {
        std::lock_guard lock(state.mutex);
        closeSocketSafe(state.udpSock);
    }
}

void pushLoop(std::stop_token token) {
    auto& state = rt();
    while (!token.stop_requested() && state.running.load()) {
        std::unique_lock lk(state.pushMutex);
        state.pushWake.wait_for(lk, token, 300ms, [&] { return token.stop_requested() || !state.running.load(); });
        if (token.stop_requested() || !state.running.load()) break;
        lk.unlock();

        if (onlineClientCount() == 0) continue;
        auto& mgr = ClipboardManager::instance();
        if (!mgr.isEnabled()) continue;

        auto index = takeClipJson(t3k_clip_drive_index());
        if (!index.is_array() || index.empty()) continue;

        uint64_t latestId = 0;
        int64_t latestTs = -1;
        for (const auto& row : index) {
            const std::string kind = row.value("kind", "");
            if (kind != "text" && kind != "color") continue;
            const int64_t ts = row.value("updatedAt", 0LL);
            if (ts > latestTs) {
                latestTs = ts;
                latestId = row.value("id", 0ULL);
            }
        }
        if (latestId == 0) continue;
        if (latestId == state.lastSeenClipId && latestTs <= state.lastSeenClipUpdatedAt) continue;

        state.lastSeenClipId = latestId;
        state.lastSeenClipUpdatedAt = latestTs;

        auto item = takeClipJson(t3k_clip_drive_export(latestId));
        if (!item.is_object()) continue;  // 受密码过滤保护自动返回空
        const std::string text = item.value("text", "");
        if (text.empty()) continue;
        const std::string hash = Crypto::sha256Hex(text);
        if (state.echoCache.consumeOrIgnore(hash, nowMs())) continue;
        state.lastPushedHash = hash;

        std::string devId;
        {
            std::lock_guard lock(state.mutex);
            devId = state.installation;
        }
        Json msg = {
            {"type", "clipboard.upsert"},
            {"msgId", newUuidLike()},
            {"originDeviceId", devId},
            {"originName", deviceName()},
            {"sentAtMs", nowMs()},
            {"payload",
             {
                 {"kind", item.value("kind", "text")},
                 {"text", text},
                 {"contentHash", hash},
                 {"pinned", item.value("pinned", false)},
                 {"note", item.value("note", "")},
                 {"updatedAtMs", item.value("updatedAt", nowMs())},
             }},
        };

        std::vector<std::shared_ptr<WsClient>> snapshot;
        {
            std::lock_guard lock(state.clientsMutex);
            snapshot = state.clients;
        }
        for (const auto& client : snapshot) {
            sendEncryptedText(client, msg);
        }
        LOG_INFO("LanSync: pushed clipboard item id={} to {} client(s)", latestId, snapshot.size());
    }
}

void stopServerLocked() {
    auto& state = rt();
    state.running.store(false);
    state.pushWake.notify_all();
    closeSocketSafe(state.listenSock);
    closeSocketSafe(state.udpSock);
    closeAllClients();
    if (state.tcpThread.joinable()) {
        state.tcpThread.request_stop();
        state.tcpThread.join();
    }
    if (state.udpThread.joinable()) {
        state.udpThread.request_stop();
        state.udpThread.join();
    }
    if (state.pushThread.joinable()) {
        state.pushThread.request_stop();
        state.pushThread.join();
    }
    state.status = "off";
}

void startServer() {
    auto& state = rt();
    uint16_t port = kDefaultPort;
    {
        std::lock_guard lock(state.mutex);
        if (!state.enabled) {
            state.status = "off";
            return;
        }
        port = state.port;
        state.lastClipSeq = GetClipboardSequenceNumber();
        state.lastPushedHash.clear();
        state.lastSeenClipId = 0;
        state.lastSeenClipUpdatedAt = 0;
        if (auto index = takeClipJson(t3k_clip_drive_index()); index.is_array()) {
            for (const auto& row : index) {
                const std::string kind = row.value("kind", "");
                if (kind != "text" && kind != "color") continue;
                const int64_t ts = row.value("updatedAt", 0LL);
                if (ts > state.lastSeenClipUpdatedAt) {
                    state.lastSeenClipUpdatedAt = ts;
                    state.lastSeenClipId = row.value("id", 0ULL);
                }
            }
        }
        state.status = "starting";
    }
    state.running.store(true);
    state.tcpThread = std::jthread([port](std::stop_token tok) { tcpServerLoop(tok, port); });
    state.udpThread = std::jthread([](std::stop_token tok) { udpDiscoveryLoop(tok); });
    state.pushThread = std::jthread([](std::stop_token tok) { pushLoop(tok); });
}

}  // namespace

std::vector<uint8_t> deriveSessionKey(const std::vector<uint8_t>& secretBytes) {
    std::vector<uint8_t> buf;
    const std::string_view prefix(kSessionPrefix);
    buf.reserve(prefix.size() + secretBytes.size());
    buf.insert(buf.end(), prefix.begin(), prefix.end());
    buf.insert(buf.end(), secretBytes.begin(), secretBytes.end());
    return sha256Raw(buf.data(), buf.size());
}

bool aesGcmEncryptEnvelope(
    std::string_view plaintextUtf8,
    const std::vector<uint8_t>& sessionKey,
    std::string& outEnvelopeJson,
    std::string& outError) {
    if (sessionKey.size() != 32) {
        outError = "invalid_key_size";
        return false;
    }
    std::array<uint8_t, kGcmIvLen> iv{};
    if (!Crypto::generateRandomBytes(iv.data(), iv.size())) {
        outError = "rng_failed";
        return false;
    }

    BCRYPT_ALG_HANDLE hAlg = nullptr;
    BCRYPT_KEY_HANDLE hKey = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_AES_ALGORITHM, nullptr, 0))) {
        outError = "alg_open_failed";
        return false;
    }
    NTSTATUS st = BCryptSetProperty(
        hAlg, BCRYPT_CHAINING_MODE,
        reinterpret_cast<PUCHAR>(const_cast<wchar_t*>(BCRYPT_CHAIN_MODE_GCM)),
        sizeof(BCRYPT_CHAIN_MODE_GCM), 0);
    if (BCRYPT_SUCCESS(st)) {
        st = BCryptGenerateSymmetricKey(hAlg, &hKey, nullptr, 0, const_cast<PUCHAR>(sessionKey.data()), static_cast<ULONG>(sessionKey.size()), 0);
    }
    std::vector<uint8_t> cipher(plaintextUtf8.size());
    std::array<uint8_t, kGcmTagLen> tag{};
    ULONG cbResult = 0;
    if (BCRYPT_SUCCESS(st)) {
        BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO info;
        BCRYPT_INIT_AUTH_MODE_INFO(info);
        info.pbNonce = iv.data();
        info.cbNonce = static_cast<ULONG>(iv.size());
        info.pbTag = tag.data();
        info.cbTag = static_cast<ULONG>(tag.size());
        st = BCryptEncrypt(
            hKey,
            reinterpret_cast<PUCHAR>(const_cast<char*>(plaintextUtf8.data())),
            static_cast<ULONG>(plaintextUtf8.size()),
            &info,
            nullptr, 0,
            cipher.empty() ? nullptr : cipher.data(),
            static_cast<ULONG>(cipher.size()),
            &cbResult, 0);
    }
    if (hKey) BCryptDestroyKey(hKey);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    if (!BCRYPT_SUCCESS(st)) {
        outError = "encrypt_failed";
        return false;
    }
    cipher.resize(cbResult);
    Json env = {
        {"v", 1},
        {"iv", Crypto::base64Encode(iv.data(), iv.size())},
        {"ct", Crypto::base64Encode(cipher.data(), cipher.size())},
        {"tag", Crypto::base64Encode(tag.data(), tag.size())},
    };
    outEnvelopeJson = env.dump();
    return true;
}

bool aesGcmDecryptEnvelope(
    std::string_view envelopeJson,
    const std::vector<uint8_t>& sessionKey,
    std::string& outPlaintextUtf8,
    std::string& outError) {
    if (sessionKey.size() != 32) {
        outError = "invalid_key_size";
        return false;
    }
    auto env = Json::parse(envelopeJson, nullptr, false);
    if (!env.is_object() || env.value("v", 0) != 1) {
        outError = "invalid_envelope";
        return false;
    }
    std::vector<uint8_t> iv, ct, tag;
    if (!Crypto::base64Decode(env.value("iv", ""), iv) || iv.size() != kGcmIvLen ||
        !Crypto::base64Decode(env.value("tag", ""), tag) || tag.size() != kGcmTagLen ||
        !Crypto::base64Decode(env.value("ct", ""), ct)) {
        outError = "invalid_envelope_fields";
        return false;
    }

    BCRYPT_ALG_HANDLE hAlg = nullptr;
    BCRYPT_KEY_HANDLE hKey = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_AES_ALGORITHM, nullptr, 0))) {
        outError = "alg_open_failed";
        return false;
    }
    NTSTATUS st = BCryptSetProperty(
        hAlg, BCRYPT_CHAINING_MODE,
        reinterpret_cast<PUCHAR>(const_cast<wchar_t*>(BCRYPT_CHAIN_MODE_GCM)),
        sizeof(BCRYPT_CHAIN_MODE_GCM), 0);
    if (BCRYPT_SUCCESS(st)) {
        st = BCryptGenerateSymmetricKey(hAlg, &hKey, nullptr, 0, const_cast<PUCHAR>(sessionKey.data()), static_cast<ULONG>(sessionKey.size()), 0);
    }
    std::vector<uint8_t> plain(ct.size());
    ULONG cbResult = 0;
    if (BCRYPT_SUCCESS(st)) {
        BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO info;
        BCRYPT_INIT_AUTH_MODE_INFO(info);
        info.pbNonce = iv.data();
        info.cbNonce = static_cast<ULONG>(iv.size());
        info.pbTag = tag.data();
        info.cbTag = static_cast<ULONG>(tag.size());
        st = BCryptDecrypt(
            hKey,
            ct.empty() ? nullptr : ct.data(),
            static_cast<ULONG>(ct.size()),
            &info,
            nullptr, 0,
            plain.empty() ? nullptr : plain.data(),
            static_cast<ULONG>(plain.size()),
            &cbResult, 0);
    }
    if (hKey) BCryptDestroyKey(hKey);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    if (!BCRYPT_SUCCESS(st)) {
        outError = "auth_failed";
        return false;
    }
    outPlaintextUtf8.assign(reinterpret_cast<const char*>(plain.data()), cbResult);
    return true;
}

std::string signRequest(
    const std::vector<uint8_t>& sessionKey,
    std::string_view method,
    std::string_view path,
    std::string_view tsMs) {
    std::string msg;
    msg.reserve(method.size() + path.size() + tsMs.size() + 2);
    msg.append(method);
    msg.push_back('\n');
    msg.append(path);
    msg.push_back('\n');
    msg.append(tsMs);
    return Crypto::hmacSha256Hex(
        sessionKey.data(), sessionKey.size(),
        reinterpret_cast<const uint8_t*>(msg.data()), msg.size());
}

std::string signPairRequest(
    const std::vector<uint8_t>& sessionKey,
    std::string_view pairCode,
    std::string_view deviceId,
    std::string_view tsMs) {
    std::string msg;
    msg.reserve(pairCode.size() + deviceId.size() + tsMs.size() + 2);
    msg.append(pairCode);
    msg.push_back('|');
    msg.append(deviceId);
    msg.push_back('|');
    msg.append(tsMs);
    return Crypto::hmacSha256Hex(
        sessionKey.data(), sessionKey.size(),
        reinterpret_cast<const uint8_t*>(msg.data()), msg.size());
}

bool verifySignatureHex(std::string_view expectedHex, std::string_view actualHex) {
    if (expectedHex.empty() || expectedHex.size() != actualHex.size()) return false;
    uint8_t diff = 0;
    for (size_t i = 0; i < expectedHex.size(); ++i) {
        const auto a = static_cast<uint8_t>(std::tolower(static_cast<unsigned char>(expectedHex[i])));
        const auto b = static_cast<uint8_t>(std::tolower(static_cast<unsigned char>(actualHex[i])));
        diff |= (a ^ b);
    }
    return diff == 0;
}

std::string computeWebSocketAccept(std::string_view clientKey) {
    std::string combined(clientKey);
    combined.append(kWsMagicGuid);
    const auto digest = sha1Raw(reinterpret_cast<const uint8_t*>(combined.data()), combined.size());
    if (digest.size() != 20) return {};
    return Crypto::base64Encode(digest.data(), digest.size());
}

std::string sanitizeFileName(std::string_view raw) {
    std::string s(raw);
    const auto slashPos = s.find_last_of("/\\");
    if (slashPos != std::string::npos) s = s.substr(slashPos + 1);
    std::string cleaned;
    cleaned.reserve(s.size());
    for (unsigned char ch : s) {
        if (ch < 0x20 || ch == '<' || ch == '>' || ch == ':' || ch == '"' ||
            ch == '/' || ch == '\\' || ch == '|' || ch == '?' || ch == '*') {
            cleaned.push_back('_');
        } else {
            cleaned.push_back(static_cast<char>(ch));
        }
    }
    while (!cleaned.empty() && (cleaned.front() == ' ' || cleaned.front() == '.')) cleaned.erase(cleaned.begin());
    while (!cleaned.empty() && (cleaned.back() == ' ' || cleaned.back() == '.')) cleaned.pop_back();
    if (cleaned.empty() || cleaned == "..") return "file.bin";
    if (cleaned.size() > 180) cleaned.resize(180);
    return cleaned;
}

std::string normalizeOpenUrl(std::string_view raw) {
    auto isAsciiTrim = [](unsigned char ch) {
        return ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n';
    };
    size_t start = 0;
    size_t end = raw.size();
    while (start < end && isAsciiTrim(static_cast<unsigned char>(raw[start]))) ++start;
    while (end > start && isAsciiTrim(static_cast<unsigned char>(raw[end - 1]))) --end;
    return std::string(raw.substr(start, end - start));
}

bool isAllowedOpenUrl(std::string_view url) {
    if (url.empty() || url.size() > kMaxOpenUrlBytes) return false;
    for (const char ch : url) {
        const auto u = static_cast<unsigned char>(ch);
        if (u < 0x20 || u == 0x7F) return false;
        if (std::isspace(u)) return false;
        if (ch == '\\' || ch == '"' || ch == '<' || ch == '>') return false;
    }

    size_t authorityStart = 0;
    const auto lowerPrefix = toLowerAscii(url.substr(0, std::min<size_t>(url.size(), 8)));
    if (lowerPrefix.rfind("https://", 0) == 0) {
        authorityStart = 8;
    } else if (lowerPrefix.rfind("http://", 0) == 0) {
        authorityStart = 7;
    } else {
        return false;
    }

    if (authorityStart >= url.size()) return false;
    const size_t authorityEnd = url.find_first_of("/?#", authorityStart);
    const std::string_view authority = (authorityEnd == std::string_view::npos)
        ? url.substr(authorityStart)
        : url.substr(authorityStart, authorityEnd - authorityStart);
    if (authority.empty()) return false;

    std::string_view host = authority;
    if (authority.front() == '[') {
        const size_t closeBracket = authority.find(']');
        if (closeBracket == std::string_view::npos || closeBracket <= 1) return false;
        host = authority.substr(1, closeBracket - 1);
    } else {
        const size_t colon = authority.rfind(':');
        if (colon != std::string_view::npos) {
            host = authority.substr(0, colon);
        }
    }
    return !host.empty();
}

Json openReceivedDir() {
    Path dir;
    {
        std::lock_guard lock(rt().mutex);
        if (rt().root.empty()) return {{"ok", false}};
        dir = rt().root / "lan_sync" / "received";
    }
    std::error_code ec;
    fs::create_directories(dir, ec);
    const auto dirW = dir.wstring();
    ShellExecuteW(nullptr, L"open", dirW.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
    return {{"ok", true}, {"path", Win::wstringToUtf8(dirW)}};
}

Json offerLocalFilePath(const Path& filePath, const std::string& displayNameOverride = {}) {
    if (onlineClientCount() == 0 && allPairedDeviceIds().empty()) {
        return {{"ok", false}, {"error", "no_online_device"}};
    }
    std::error_code ec;
    if (filePath.empty() || !fs::is_regular_file(filePath, ec)) {
        return {{"ok", false}, {"error", "invalid_file"}};
    }
    uint64_t sizeBytes = 0;
    const std::string sha256 = sha256FileHex(filePath, sizeBytes);
    if (sizeBytes == 0 || sizeBytes > kMaxFileBytes || sha256.empty()) {
        return {{"ok", false}, {"error", "invalid_file"}};
    }

    const int64_t now = nowMs();
    OfferedFile offered;
    offered.fileId = randomHex(16);
    offered.path = filePath;
    const std::string rawName = displayNameOverride.empty()
        ? Win::wstringToUtf8(filePath.filename().wstring())
        : displayNameOverride;
    offered.fileName = sanitizeFileName(rawName);
    offered.mimeType = guessMimeType(filePath);
    offered.sizeBytes = sizeBytes;
    offered.sha256 = sha256;
    offered.createdAtMs = now;

    {
        std::lock_guard lock(rt().filesMutex);
        if (rt().offeredFiles.size() > kMaxOfferedFiles) {
            for (auto it = rt().offeredFiles.begin(); it != rt().offeredFiles.end();) {
                if ((now - it->second.createdAtMs) > kPendingOutboundTtlMs) {
                    it = rt().offeredFiles.erase(it);
                } else {
                    ++it;
                }
            }
            if (rt().offeredFiles.size() > kMaxOfferedFiles) {
                auto oldest = rt().offeredFiles.begin();
                for (auto it = rt().offeredFiles.begin(); it != rt().offeredFiles.end(); ++it) {
                    if (it->second.createdAtMs < oldest->second.createdAtMs) {
                        oldest = it;
                    }
                }
                if (oldest != rt().offeredFiles.end()) {
                    rt().offeredFiles.erase(oldest);
                }
            }
        }
        rt().offeredFiles[offered.fileId] = offered;
    }

    const std::string msgId = newUuidLike();
    Json msg = {
        {"type", "file.offer"},
        {"msgId", msgId},
        {"originName", deviceName()},
        {"sentAtMs", now},
        {"payload",
         {
             {"fileId", offered.fileId},
             {"fileName", offered.fileName},
             {"mimeType", offered.mimeType},
             {"sizeBytes", offered.sizeBytes},
             {"sha256", offered.sha256},
         }},
    };

    const auto res = deliverOrQueueToPhones(msg, msgId, "fileName", offered.fileName);
    if (res.value("queued", false)) {
        LOG_INFO("LanSync: queued file {} ({} bytes) for {} offline device(s)",
                 offered.fileName, offered.sizeBytes, res.value("queuedCount", 0));
    } else {
        LOG_INFO("LanSync: offered file {} ({} bytes) to {} client(s)",
                 offered.fileName, offered.sizeBytes, res.value("count", 0));
    }
    return res;
}

Json sendFileToPhones() {
    if (onlineClientCount() == 0 && allPairedDeviceIds().empty()) {
        return {{"ok", false}, {"error", "no_online_device"}};
    }
    wchar_t fileBuf[4096]{};
    OPENFILENAMEW ofn{};
    ofn.lStructSize = sizeof(ofn);
    ofn.lpstrFile = fileBuf;
    ofn.nMaxFile = static_cast<DWORD>(std::size(fileBuf));
    ofn.lpstrFilter = L"All Files (*.*)\0*.*\0";
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if (!GetOpenFileNameW(&ofn)) {
        return {{"ok", false}, {"cancelled", true}};
    }
    return offerLocalFilePath(Path(fileBuf));
}

Json sendFilePathToPhones(const Path& filePath, const std::string& displayNameOverride) {
    return offerLocalFilePath(filePath, displayNameOverride);
}

Json sendTextToPhones(const std::string& text, const std::string& kind, const std::string& note) {
    if (onlineClientCount() == 0 && allPairedDeviceIds().empty()) {
        return {{"ok", false}, {"error", "no_online_device"}};
    }
    if (text.empty() || text.size() > 512u * 1024u || text.find('\0') != std::string::npos) {
        return {{"ok", false}, {"error", "invalid_text"}};
    }
    if (PasswordVault::protectedText(text)) {
        return {{"ok", false}, {"error", "protected_password"}};
    }

    auto& state = rt();
    std::string devId;
    {
        std::lock_guard lock(state.mutex);
        devId = state.installation;
    }
    const std::string normalizedKind = (kind == "color") ? "color" : "text";
    const std::string hash = Crypto::sha256Hex(text);
    const int64_t ts = nowMs();
    const std::string msgId = newUuidLike();
    Json msg = {
        {"type", "clipboard.upsert"},
        {"msgId", msgId},
        {"originDeviceId", devId},
        {"originName", deviceName()},
        {"sentAtMs", ts},
        {"payload",
         {
             {"kind", normalizedKind},
             {"text", text},
             {"contentHash", hash},
             {"pinned", false},
             {"note", note},
             {"updatedAtMs", ts},
         }},
    };

    const auto res = deliverOrQueueToPhones(msg, msgId);
    if (res.value("queued", false)) {
        LOG_INFO("LanSync: queued text ({} bytes) for {} offline device(s)",
                 text.size(), res.value("queuedCount", 0));
    } else {
        LOG_INFO("LanSync: sent text ({} bytes) to {} client(s)",
                 text.size(), res.value("count", 0));
    }
    return res;
}

Json sendClipboardItemToPhones(uint64_t itemId) {
    if (onlineClientCount() == 0 && allPairedDeviceIds().empty()) {
        return {{"ok", false}, {"error", "no_online_device"}};
    }
    if (itemId == 0) {
        return {{"ok", false}, {"error", "not_found"}};
    }
    auto& mgr = ClipboardManager::instance();
    const auto item = mgr.getItem(itemId);
    if (!item.is_object()) {
        return {{"ok", false}, {"error", "not_found"}};
    }

    const std::string kind = item.value("kind", "text");
    if (kind == "text" || kind == "color") {
        const std::string text = item.value("text", "");
        if (item.value("isPassword", false) || PasswordVault::protectedText(text)) {
            return {{"ok", false}, {"error", "protected_password"}};
        }
        return sendTextToPhones(text, kind, item.value("note", ""));
    }
    if (kind == "image") {
        const auto blobPath = mgr.resolveImageBlobPath(itemId);
        std::error_code ec;
        if (blobPath.empty() || !fs::is_regular_file(blobPath, ec)) {
            return {{"ok", false}, {"error", "invalid_file"}};
        }
        std::string ext = Win::wstringToUtf8(blobPath.extension().wstring());
        if (ext.empty()) ext = ".png";
        const std::string displayName = "clipboard_" + std::to_string(itemId) + ext;
        return sendFilePathToPhones(blobPath, displayName);
    }
    if (kind == "files") {
        const std::string text = item.value("text", "");
        std::istringstream iss(text);
        std::string line;
        int sentFiles = 0;
        int queuedFiles = 0;
        while (std::getline(iss, line)) {
            const std::string trimmed = trimAscii(line);
            if (trimmed.empty()) continue;
            const Path filePath(Win::utf8ToWstring(trimmed));
            std::error_code ec;
            if (!fs::is_regular_file(filePath, ec)) continue;
            const auto res = sendFilePathToPhones(filePath);
            if (res.value("ok", false)) {
                if (res.value("queued", false)) {
                    ++queuedFiles;
                } else {
                    ++sentFiles;
                }
            }
        }
        if (sentFiles > 0) {
            return {{"ok", true}, {"queued", false}, {"fileCount", sentFiles}, {"queuedCount", queuedFiles}};
        }
        if (queuedFiles > 0) {
            return {{"ok", true}, {"queued", true}, {"fileCount", queuedFiles}};
        }
        return {{"ok", false}, {"error", "invalid_file"}};
    }
    return {{"ok", false}, {"error", "unsupported_kind"}};
}

void EchoIgnoreCache::mark(std::string_view contentHash, int64_t nowMs) {
    std::lock_guard lock(m_mutex);
    m_entries[std::string(contentHash)] = nowMs + m_ttlMs;
}

bool EchoIgnoreCache::consumeOrIgnore(std::string_view contentHash, int64_t nowMs) {
    std::lock_guard lock(m_mutex);
    for (auto it = m_entries.begin(); it != m_entries.end();) {
        if (it->second <= nowMs) {
            it = m_entries.erase(it);
        } else {
            ++it;
        }
    }
    auto it = m_entries.find(std::string(contentHash));
    if (it != m_entries.end() && it->second > nowMs) {
        return true;
    }
    return false;
}

void EchoIgnoreCache::clear() {
    std::lock_guard lock(m_mutex);
    m_entries.clear();
}

Json settings() {
    auto& state = rt();
    std::lock_guard lock(state.mutex);
    return buildStatusViewLocked(state);
}

Json configure(const Json& input) {
    auto& state = rt();
    if (!input.is_object()) return {{"ok", false}};
    stopServerLocked();
    {
        std::lock_guard lock(state.mutex);
        if (input.contains("enabled") && input["enabled"].is_boolean()) {
            state.enabled = input["enabled"].get<bool>();
        }
        if (input.contains("autoCopy") && input["autoCopy"].is_boolean()) {
            state.autoCopy = input["autoCopy"].get<bool>();
        }
        if (input.contains("showDevice") && input["showDevice"].is_boolean()) {
            state.showDevice = input["showDevice"].get<bool>();
        }
        if (input.contains("port") && input["port"].is_number_integer()) {
            const int p = input["port"].get<int>();
            state.port = static_cast<uint16_t>(std::clamp(p, 1024, 65535));
        }
        saveSettingsLocked(state);
    }
    startServer();
    return settings();
}

Json createPairSession() {
    auto& state = rt();
    std::vector<uint8_t> secret(32, 0);
    if (!Crypto::generateRandomBytes(secret.data(), secret.size())) {
        return {{"ok", false}, {"error", "rng_failed"}};
    }
    auto session = std::make_unique<ActivePairSession>();
    session->pairCode = randomPairCode(8);
    session->secretBytes = secret;
    session->sessionKey = deriveSessionKey(secret);
    session->fingerprint = Crypto::sha256Hex(secret.data(), secret.size()).substr(0, 16);
    session->expiresAtMs = nowMs() + kPairExpireMs;

    std::string devId;
    uint16_t port = kDefaultPort;
    std::string pairCode = session->pairCode;
    std::string fp = session->fingerprint;
    int64_t expiresAt = session->expiresAtMs;
    {
        std::lock_guard lock(state.mutex);
        state.activePair = std::move(session);
        devId = state.installation;
        port = state.port;
    }
    Json hosts = Json::array();
    for (const auto& ip : enumerateLocalIpv4Hosts()) hosts.push_back(ip);

    Json qrPayload = {
        {"v", 1},
        {"deviceId", devId},
        {"name", deviceName()},
        {"hosts", hosts},
        {"port", port},
        {"pairCode", pairCode},
        {"secret", Crypto::base64Encode(secret.data(), secret.size())},
        {"fp", fp},
    };
    return {
        {"ok", true},
        {"pairCode", pairCode},
        {"fingerprint", fp},
        {"expiresAtMs", expiresAt},
        {"hosts", std::move(hosts)},
        {"port", port},
        {"qrText", qrPayload.dump()},
    };
}

Json removeDevice(const std::string& deviceId) {
    auto& state = rt();
    {
        std::lock_guard lock(state.mutex);
        state.devices.erase(deviceId);
        saveSettingsLocked(state);
    }
    {
        std::lock_guard lock(state.clientsMutex);
        for (auto& c : state.clients) {
            if (c->deviceId == deviceId) {
                c->closed.store(true);
                shutdown(c->sock, SD_BOTH);
                closesocket(c->sock);
            }
        }
    }
    return settings();
}

void start(const Path& dataRoot) {
    auto& state = rt();
    {
        std::lock_guard lock(state.mutex);
        if (state.running.load()) return;
        state.root = dataRoot;
        state.enabled = false;
        state.port = kDefaultPort;
        state.autoCopy = true;
        state.showDevice = true;
        state.devices.clear();
        state.installation = randomHex(32);

        const auto path = settingsFilePath(dataRoot);
        if (fs::exists(path) && fs::file_size(path) < 1024u * 1024u) {
            auto saved = Json::parse(std::ifstream(path, std::ios::binary), nullptr, false);
            if (saved.is_object()) {
                state.enabled = saved.value("enabled", false);
                state.port = static_cast<uint16_t>(std::clamp(saved.value("port", static_cast<int>(kDefaultPort)), 1024, 65535));
                state.autoCopy = saved.value("autoCopy", true);
                state.showDevice = saved.value("showDevice", true);
                const std::string inst = saved.value("installation", "");
                if (inst.size() == 64) state.installation = inst;
                if (saved.contains("devices") && saved["devices"].is_array()) {
                    for (const auto& d : saved["devices"]) {
                        if (!d.is_object()) continue;
                        PairedDeviceRecord rec;
                        rec.deviceId = d.value("deviceId", "");
                        rec.name = d.value("name", "Android");
                        rec.protectedSecret = d.value("protectedSecret", "");
                        rec.fingerprint = d.value("fingerprint", "");
                        rec.pairedAtMs = d.value("pairedAtMs", 0LL);
                        rec.lastSeenMs = d.value("lastSeenMs", 0LL);
                        if (rec.deviceId.empty() || rec.protectedSecret.empty()) continue;
                        const auto rawSecret = decodeSecretFromProtected(rec.protectedSecret);
                        if (rawSecret.size() == 32) {
                            rec.sessionKey = deriveSessionKey(rawSecret);
                            state.devices[rec.deviceId] = std::move(rec);
                        }
                    }
                }
            }
        }
    }

    auto& mb = tools3000::core::MessageBridge::instance();
    mb.registerHostHandler("clipboard.getLanSync", [](const nlohmann::json&) {
        return tools3000::clipboard::lan_sync::settings();
    });
    mb.registerAsyncHostHandler("clipboard.setLanSync", [](const nlohmann::json& input) {
        return tools3000::clipboard::lan_sync::configure(input);
    });
    mb.registerHostHandler("clipboard.createLanPair", [](const nlohmann::json&) {
        return tools3000::clipboard::lan_sync::createPairSession();
    });
    mb.registerAsyncHostHandler("clipboard.removeLanDevice", [](const nlohmann::json& input) {
        return tools3000::clipboard::lan_sync::removeDevice(input.value("deviceId", ""));
    });
    mb.registerAsyncHostHandler("clipboard.lanOpenReceivedDir", [](const nlohmann::json&) {
        return tools3000::clipboard::lan_sync::openReceivedDir();
    });
    mb.registerAsyncHostHandler("clipboard.lanSendFile", [](const nlohmann::json&) {
        return tools3000::clipboard::lan_sync::sendFileToPhones();
    });
    mb.registerAsyncHostHandler("clipboard.lanSendPath", [](const nlohmann::json& input) {
        const std::string path = input.value("path", "");
        if (path.empty()) return Json{{"ok", false}, {"error", "invalid_file"}};
        return tools3000::clipboard::lan_sync::sendFilePathToPhones(Path(Win::utf8ToWstring(path)));
    });
    mb.registerAsyncHostHandler("clipboard.lanSendText", [](const nlohmann::json& input) {
        return tools3000::clipboard::lan_sync::sendTextToPhones(input.value("text", ""));
    });

    startServer();
}

void stop() {
    stopServerLocked();
}

}  // namespace tools3000::clipboard::lan_sync
