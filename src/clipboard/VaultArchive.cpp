#include "clipboard/VaultArchive.h"
#include "common/AtomicFile.h"
#include "common/WipeString.h"
#include "core/backup/BackupCrypto.h"

#include <windows.h>
#include <bcrypt.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <fstream>
#include <mutex>
#include <vector>

namespace tools3000::clipboard {
namespace {
namespace fs = std::filesystem;
using Crypto = core::backup::BackupCrypto;
constexpr std::string_view kMagic = "T3KVAULT\x01";
constexpr size_t kSalt = 16, kNonce = 12, kTag = 16, kKey = 32;
constexpr size_t kHeader = kMagic.size() + kSalt + kNonce;
constexpr size_t kLimit = 16u * 1024 * 1024;
constexpr wchar_t kConfig[] = L"vault_archive.dpapi";
constexpr wchar_t kSource[] = L"vault_archive.id";
std::mutex archiveMutex;

bool fail(std::string& error, const char* reason) {
    error = reason;
    return false;
}

bool readBounded(const fs::path& path, size_t limit, std::string& data) {
    std::error_code ec;
    if (path.empty() || common::pathContainsReparsePoint(path.native()) ||
        !fs::is_regular_file(path, ec)) return false;
    const auto size = fs::file_size(path, ec);
    if (ec || !size || size > limit) return false;
    std::ifstream input(path, std::ios::binary);
    data.resize(static_cast<size_t>(size));
    return input.read(data.data(), static_cast<std::streamsize>(size)) && input.peek() == EOF;
}

struct Settings {
    fs::path folder;
    std::array<UCHAR, kSalt> salt{};
    std::array<UCHAR, kKey> key{};
    ~Settings() { SecureZeroMemory(key.data(), key.size()); }
};

// DPAPI protects the path, salt and derived key together. No master password is persisted.
bool storeSettings(const fs::path& dir, const Settings& settings) {
    const auto path = settings.folder.u8string();
    std::string raw;
    common::WipeString<char> wipe{raw};
    raw.reserve(kHeader + kKey + path.size());
    raw.append(kMagic);
    raw.append(reinterpret_cast<const char*>(settings.salt.data()), kSalt);
    raw.append(reinterpret_cast<const char*>(settings.key.data()), kKey);
    raw.append(reinterpret_cast<const char*>(path.data()), path.size());
    std::string protectedData;
    return Crypto::dpapiProtectUtf8(raw, protectedData) &&
           common::atomicWriteFileWithFlush((dir / kConfig).native(), protectedData);
}

bool loadSettings(const fs::path& dir, Settings& settings) {
    std::string protectedData, raw;
    common::WipeString<char> wipe{raw};
    constexpr auto offset = kMagic.size() + kSalt;
    if (dir.empty() || !readBounded(dir / kConfig, 256 * 1024, protectedData) ||
        !Crypto::dpapiUnprotectUtf8(protectedData, raw) || raw.size() <= offset + kKey ||
        !raw.starts_with(kMagic) || raw.find('\0', offset + kKey) != std::string::npos) return false;
    std::memcpy(settings.salt.data(), raw.data() + kMagic.size(), kSalt);
    std::memcpy(settings.key.data(), raw.data() + offset, kKey);
    settings.folder = fs::path(std::u8string(reinterpret_cast<const char8_t*>(raw.data() + offset + kKey),
                                          raw.size() - offset - kKey));
    return settings.folder.is_absolute();
}

bool derive(std::string_view password, Settings& settings) {
    if (password.empty() || password.size() > 1024 * 1024 || password.find('\0') != std::string_view::npos ||
        !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, password.data(),
                             static_cast<int>(password.size()), nullptr, 0)) return false;
    BCRYPT_ALG_HANDLE alg = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(
            &alg, BCRYPT_SHA256_ALGORITHM, nullptr, BCRYPT_ALG_HANDLE_HMAC_FLAG))) return false;
    const auto status = BCryptDeriveKeyPBKDF2(alg, reinterpret_cast<PUCHAR>(const_cast<char*>(password.data())),
        static_cast<ULONG>(password.size()), settings.salt.data(), kSalt, 600000, settings.key.data(), kKey, 0);
    BCryptCloseAlgorithmProvider(alg, 0);
    return BCRYPT_SUCCESS(status);
}

// Shared with Android: authenticate the complete 37-byte header, then append the 16-byte tag.
bool crypt(bool encrypt, Settings& settings, std::string& envelope, std::string_view input, char* output) {
    BCRYPT_ALG_HANDLE alg = nullptr;
    if (!BCRYPT_SUCCESS(BCryptOpenAlgorithmProvider(&alg, BCRYPT_AES_ALGORITHM, nullptr, 0))) return false;
    BCRYPT_KEY_HANDLE key = nullptr;
    ULONG written = 0;
    auto* header = reinterpret_cast<PUCHAR>(envelope.data());
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO info{};
    BCRYPT_INIT_AUTH_MODE_INFO(info);
    info.pbNonce = header + kHeader - kNonce;
    info.cbNonce = kNonce;
    info.pbAuthData = header;
    info.cbAuthData = kHeader;
    info.pbTag = header + envelope.size() - kTag;
    info.cbTag = kTag;
    auto operation = encrypt ? BCryptEncrypt : BCryptDecrypt;
    const auto length = static_cast<ULONG>(input.size());
    const bool success = BCRYPT_SUCCESS(BCryptSetProperty(alg, BCRYPT_CHAINING_MODE,
        reinterpret_cast<PUCHAR>(const_cast<wchar_t*>(BCRYPT_CHAIN_MODE_GCM)), sizeof(BCRYPT_CHAIN_MODE_GCM), 0)) &&
        BCRYPT_SUCCESS(BCryptGenerateSymmetricKey(alg, &key, nullptr, 0, settings.key.data(), kKey, 0)) &&
        BCRYPT_SUCCESS(operation(key, reinterpret_cast<PUCHAR>(const_cast<char*>(input.data())), length, &info,
                                 nullptr, 0, reinterpret_cast<PUCHAR>(output), length, &written, 0)) &&
        written == length;
    if (key) BCryptDestroyKey(key);
    BCryptCloseAlgorithmProvider(alg, 0);
    return success;
}

// Retain the random source identifier across password changes and disable/re-enable.
bool sourceId(const fs::path& dir, bool configuring, std::string& id) {
    const auto file = dir / kSource;
    std::error_code ec;
    std::string sealed;
    if (fs::exists(file, ec)) {
        if (readBounded(file, 8192, sealed) && Crypto::dpapiUnprotectUtf8(sealed, id) &&
            id.size() == 32 && id.find_first_not_of("0123456789abcdef") == std::string::npos) return true;
        // A copied portable directory can contain another Windows profile's DPAPI state.
        if (!configuring) return false;
        id.clear();
    }
    std::array<uint8_t, 16> random{};
    if (ec || !Crypto::generateRandomBytes(random.data(), random.size())) return false;
    constexpr char hex[] = "0123456789abcdef";
    for (const auto byte : random) {
        id += hex[byte >> 4];
        id += hex[byte & 15];
    }
    return Crypto::dpapiProtectUtf8(id, sealed) && common::atomicWriteFileWithFlush(file.native(), sealed);
}

bool writeSnapshot(const fs::path& dir, Settings& settings, std::string_view json,
                   bool configuring, std::string& error) {
    if (json.empty() || json.size() > kLimit) return fail(error, "密码库为空或超过 16 MiB，无法备份。");
    std::error_code ec;
    if (!settings.folder.is_absolute() || !fs::is_directory(settings.folder, ec) ||
        common::pathContainsReparsePoint(settings.folder.native()))
        return fail(error, "备份目录不可用，请确认同步盘已连接，且所选目录不是链接。");
    std::string id;
    if (dir.empty() || !sourceId(dir, configuring, id)) return fail(error, "无法读取或创建本机备份标识。");

    std::string envelope(kHeader + json.size() + kTag, '\0');
    std::memcpy(envelope.data(), kMagic.data(), kMagic.size());
    std::memcpy(envelope.data() + kMagic.size(), settings.salt.data(), kSalt);
    if (!Crypto::generateRandomBytes(reinterpret_cast<PUCHAR>(envelope.data()) + kHeader - kNonce, kNonce) ||
        !crypt(true, settings, envelope, json, envelope.data() + kHeader))
        return fail(error, "无法加密密码库，未写入备份。");

    const auto prefix = L"t3kvault-" + std::wstring(id.begin(), id.end()) + L"-";
    constexpr std::wstring_view suffix = L".t3kvault";
    std::vector<fs::path> previous;
    long long stamp = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::system_clock::now().time_since_epoch()).count();
    for (fs::directory_iterator it(settings.folder, ec), end; !ec && it != end; it.increment(ec)) {
        const auto name = it->path().filename().wstring();
        if (name.size() != prefix.size() + 13 + suffix.size() ||
            !name.starts_with(prefix) || !name.ends_with(suffix)) continue;
        const auto digits = name.substr(prefix.size(), 13);
        if (digits.find_first_not_of(L"0123456789") != std::wstring::npos ||
            common::pathContainsReparsePoint(it->path().native()) || !it->is_regular_file(ec)) continue;
        previous.push_back(it->path());
        stamp = (std::max)(stamp, std::stoll(digits) + 1);
    }
    if (ec || stamp > 9999999999999LL) return fail(error, "无法读取备份目录或生成新文件名。");
    const auto file = settings.folder / (prefix + std::to_wstring(stamp) + std::wstring(suffix));
    if (fs::exists(file, ec) || ec || !common::atomicWriteFileWithFlush(file.native(), envelope))
        return fail(error, "无法写入备份，请检查目录权限及可用空间。");
    std::string verified;
    if (!readBounded(file, envelope.size(), verified) || verified != envelope)
        return fail(error, "备份写入后无法核对，已保留全部旧版本。");
    if (configuring && !storeSettings(dir, settings)) {
        if (!common::pathContainsReparsePoint(file.native())) fs::remove(file, ec);
        return fail(error, "无法保存本地备份设置，原设置未改变。");
    }
    if (previous.size() >= 30) {
        std::sort(previous.begin(), previous.end());
        for (size_t i = 0; i < previous.size() - 29; ++i) {
            if (common::pathContainsReparsePoint(previous[i].native()) || !DeleteFileW(previous[i].c_str()))
                error = "新备份已保存，但旧版本清理失败，请检查同步目录权限。";
        }
    }
    return true;
}
}  // namespace

bool VaultArchive::configure(const fs::path& dir, const fs::path& folder,
                             std::string_view password, std::string_view json, std::string& error) try {
    std::scoped_lock lock(archiveMutex);
    error.clear();
    if (password.find_first_not_of(" \t\r\n") == std::string_view::npos ||
        std::count_if(password.begin(), password.end(), [](unsigned char c) { return (c & 0xc0) != 0x80; }) < 12)
        return fail(error, "主密码至少需要 12 个字符。");
    Settings settings;
    settings.folder = folder;
    if (!Crypto::generateRandomBytes(settings.salt.data(), kSalt) || !derive(password, settings))
        return fail(error, "主密码无效或密钥生成失败。");
    return writeSnapshot(dir, settings, json, true, error);
} catch (...) { return fail(error, "无法配置密码库备份。"); }

bool VaultArchive::save(const fs::path& dir, std::string_view json, std::string& error) try {
    std::scoped_lock lock(archiveMutex);
    error.clear();
    Settings settings;
    if (!loadSettings(dir, settings)) return fail(error, "无法读取本地备份设置，请重新配置。");
    return writeSnapshot(dir, settings, json, false, error);
} catch (...) { return fail(error, "密码库备份失败。"); }

bool VaultArchive::read(const fs::path& file, std::string_view password, std::string& json,
                        std::string& error) try {
    error.clear();
    json.clear();
    std::string envelope;
    if (!readBounded(file, kLimit + kHeader + kTag, envelope) ||
        envelope.size() <= kHeader + kTag || !envelope.starts_with(kMagic))
        return fail(error, "备份文件不可读、格式不支持或大小异常。");
    Settings settings;
    std::memcpy(settings.salt.data(), envelope.data() + kMagic.size(), kSalt);
    const std::string_view input(envelope.data() + kHeader, envelope.size() - kHeader - kTag);
    std::string plain(input.size(), '\0');
    common::WipeString<char> wipe{plain};
    if (!derive(password, settings) || !crypt(false, settings, envelope, input, plain.data()))
        return fail(error, "主密码错误或备份文件已损坏。");
    json.swap(plain);
    return true;
} catch (...) { return fail(error, "无法读取密码库备份。"); }

bool VaultArchive::disable(const fs::path& dir) try {
    std::scoped_lock lock(archiveMutex);
    const auto file = dir / kConfig;
    if (dir.empty() || common::pathContainsReparsePoint(file.native())) return false;
    return DeleteFileW(file.c_str()) || GetLastError() == ERROR_FILE_NOT_FOUND;
} catch (...) { return false; }

bool VaultArchive::enabled(const fs::path& dir) try {
    std::error_code ec;
    return !dir.empty() && fs::exists(dir / kConfig, ec);
} catch (...) { return false; }

fs::path VaultArchive::directory(const fs::path& dir) try {
    std::scoped_lock lock(archiveMutex);
    Settings settings;
    if (loadSettings(dir, settings)) return settings.folder;
    return {};
} catch (...) { return {}; }

}  // namespace tools3000::clipboard
