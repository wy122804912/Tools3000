#include "clipboard/DriveToolbox.h"

#include <objbase.h>
#include <windows.h>

#include <algorithm>
#include <chrono>
#include <fstream>
#include <map>
#include <mutex>
#include <set>
#include <stdexcept>

#include "core/backup/BackupCrypto.h"
#include "core/config/DevToolboxSettings.h"

namespace tools3000::clipboard::drive {
namespace {
using Json = nlohmann::json;
using Crypto = tools3000::core::backup::BackupCrypto;
namespace fs = std::filesystem;
constexpr size_t MiB = 1024 * 1024;
constexpr size_t MaxIndex = 32 * MiB;
constexpr size_t MaxInput = 10 * MiB;
constexpr size_t MaxCurl = MaxInput * 2 + 65536;
constexpr int64_t Day = 86400000;

void check(bool ok) {
    if (!ok)
        throw std::runtime_error("Invalid or unavailable toolbox history");
}

void checkPath(const fs::path& p) {
    const auto attr = GetFileAttributesW(p.c_str());
    if (attr == INVALID_FILE_ATTRIBUTES) {
        const auto code = GetLastError();
        check(code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND);
    } else {
        check(!(attr & FILE_ATTRIBUTE_REPARSE_POINT));
    }
}

// Matches history.rs File::lock. Lock the stable sibling of the directory,
// never index.json, which is replaced at each commit.
struct LockedHistory {
    fs::path dir;
    HANDLE handle = INVALID_HANDLE_VALUE;
    LockedHistory(const fs::path& root, const std::string& cat) {
        check(!root.empty() && (cat == "json" || cat == "codec" || cat == "curl"));
        dir = root / L"dev_toolbox" / L"history" / cat;
        checkPath(dir.parent_path().parent_path());
        checkPath(dir.parent_path());
        checkPath(dir);
        fs::create_directories(dir);
        auto path = dir;
        path += L".lock";
        checkPath(path);
        handle = CreateFileW(path.c_str(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr,
                             OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        check(handle != INVALID_HANDLE_VALUE);
        OVERLAPPED ov{};
        if (!LockFileEx(handle, LOCKFILE_EXCLUSIVE_LOCK, 0, MAXDWORD, MAXDWORD, &ov)) {
            CloseHandle(handle);
            check(false);
        }
    }
    ~LockedHistory() { CloseHandle(handle); }
    LockedHistory(const LockedHistory&) = delete;
    LockedHistory& operator=(const LockedHistory&) = delete;
};

std::string uniqueId() {
    GUID guid{};
    check(SUCCEEDED(CoCreateGuid(&guid)));
    return Crypto::sha256Hex(reinterpret_cast<const uint8_t*>(&guid), sizeof(guid)).substr(0, 40);
}

bool hexId(std::string_view s, size_t length = 40) {
    return s.size() == length && s.find_first_not_of("0123456789abcdefABCDEF") == s.npos;
}

std::string readFile(const fs::path& path, size_t limit) {
    checkPath(path);
    const auto length = fs::file_size(path);
    check(length <= limit);
    std::ifstream f(path, std::ios::binary);
    std::string out(static_cast<size_t>(length), '\0');
    check(static_cast<bool>(f.read(out.data(), static_cast<std::streamsize>(length))));
    return out;
}

void writeFile(const fs::path& path, std::string_view value, bool replace) {
    checkPath(path);
    const auto tmp = path.parent_path() / (uniqueId() + ".tmp");
    HANDLE f = CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, 0, nullptr);
    check(f != INVALID_HANDLE_VALUE);
    DWORD written = 0;
    const auto bytes = static_cast<DWORD>(value.size());
    const bool ok = WriteFile(f, value.data(), bytes, &written, nullptr) && written == bytes && FlushFileBuffers(f);
    CloseHandle(f);
    if (!ok ||
        !MoveFileExW(tmp.c_str(), path.c_str(), MOVEFILE_WRITE_THROUGH | (replace ? MOVEFILE_REPLACE_EXISTING : 0))) {
        DeleteFileW(tmp.c_str());
        check(false);
    }
}

int64_t millis(const Json& value) {
    check(value.is_number_integer());
    auto ms = value.get<int64_t>();
    check(ms > 0 && ms < 253402300800000LL);
    return ms;
}

std::string text(const Json& r, const char* key, size_t max) {
    const auto s = r.value(key, "");
    check(s.size() <= max);
    return s;
}

void choice(const std::string& value, std::initializer_list<std::string_view> choices) {
    check(std::find(choices.begin(), choices.end(), value) != choices.end());
}

// Only options consumed by this tool participate in its identity. Mirror
// history.rs same_operation, including ignoring indentation for compression.
Json operation(const Json& r, const std::string& cat) {
    const auto& o = r.at("options");
    check(o.is_object() && o.dump().size() <= 4096);
    const auto tool = o.at("tool").get<std::string>();
    if (cat == "json")
        check(tool == "Json");
    if (cat == "curl")
        check(tool == "Curl");
    if (cat == "codec")
        choice(tool, {"Text", "Time", "Image", "Qr", "Delimiter", "Token", "Calculator", "Statistics"});
    std::initializer_list<std::string_view> encoding = {"Plain", "Unicode", "Hex", "Url", "Base64"};
    const auto from = o.value("from", "Plain"), to = o.value("to", "Unicode");
    check(std::find(encoding.begin(), encoding.end(), from) != encoding.end());
    check(std::find(encoding.begin(), encoding.end(), to) != encoding.end());
    const auto unit = o.value("timeUnit", "Auto"), split = o.value("splitBy", "Auto"),
               join = o.value("joinWith", "SqlIn");
    choice(unit, {"Auto", "Seconds", "Millis"});
    choice(split, {"Auto", "Lines", "Tab", "Space", "Comma", "Pipe"});
    choice(join, {"SqlIn", "Pipe", "Comma", "Lines", "Tab", "Custom"});
    const auto pretty = o.value("pretty", true), utc = o.value("utc", false);
    const auto image = o.value("imageEncode", true), qr = o.value("qrGenerate", true);
    check(!o.contains("indent") || (o["indent"].is_number_unsigned() && o["indent"] <= 255));
    const auto delimiter = text(r, "delimiter", 4096);
    if (tool == "Json")
        return Json::array({tool, pretty, pretty ? o.value("indent", 2) : 0});
    if (tool == "Text")
        return Json::array({tool, from, to});
    if (tool == "Time")
        return Json::array({tool, unit, utc});
    if (tool == "Image")
        return Json::array({tool, image});
    if (tool == "Qr")
        return Json::array({tool, qr});
    if (tool == "Delimiter")
        return Json::array({tool, split, join, delimiter});
    return Json::array({tool});
}

std::string identity(const Json& r, const std::string& cat, std::string_view bytes) {
    // Stored cURL bytes are metadata LF command LF response. Responses and
    // elapsed time never alter the identity. No request is sent during sync.
    if (cat == "curl") {
        const size_t n = bytes.find('\n');
        check(n <= 65536);
        const auto meta = Json::parse(bytes.substr(0, n));
        const size_t len = meta.at("command_bytes").get<size_t>();
        check(len <= MaxInput && n + 1 + len < bytes.size() && bytes[n + 1 + len] == '\n');
        check(bytes.size() - n - 2 - len <= MaxInput);
        check(meta.at("host").is_string() && meta.at("method").is_string() && meta.at("status").is_number_unsigned() &&
              meta.at("status") <= 65535 && meta.at("elapsed_ms").is_number_unsigned());
        bytes = bytes.substr(n + 1, len);
    }
    const auto key = Crypto::sha256Hex(operation(r, cat).dump() + ":" + Crypto::sha256Hex(bytes));
    check(hexId(key, 64));
    return key;
}

Json records(const fs::path& dir, const std::string& cat) {
    const auto path = dir / L"index.json";
    checkPath(path);
    if (!fs::exists(path))
        return Json::array();
    Json rows = Json::parse(readFile(path, MaxIndex));
    check(rows.is_array() && rows.size() <= 5000);
    for (const auto& r : rows) {
        check(hexId(r.at("id").get<std::string>()) && hexId(r.at("body").get<std::string>()));
        check(r.at("sizeBytes").get<uint64_t>() <= (cat == "curl" ? MaxCurl : MaxInput));
        millis(r.at("timestampMs"));
        operation(r, cat);
    }
    return rows;
}

fs::path bodyPath(const fs::path& dir, const Json& r) {
    return dir / (r.at("body").get<std::string>() + ".bin");
}

std::string readBody(const fs::path& dir, const Json& r) {
    const auto n = r.at("sizeBytes").get<size_t>();
    auto bytes = readFile(bodyPath(dir, r), n);
    check(bytes.size() == n);
    return bytes;
}

// Immutable, randomly named bodies never change in place. Avoid re-reading
// large images on every tick. Cache digests only, never requests or bodies.
std::string keyOf(const fs::path& dir, const std::string& cat, const Json& r) {
    static std::mutex mutex;
    static std::map<std::pair<fs::path, std::string>, std::string> cache;
    const auto k = std::make_pair(bodyPath(dir, r), Crypto::sha256Hex(operation(r, cat).dump()));
    {
        std::lock_guard lock(mutex);
        if (auto it = cache.find(k); it != cache.end())
            return it->second;
    }
    auto hash = identity(r, cat, readBody(dir, r));
    std::lock_guard lock(mutex);
    if (cache.size() >= 20000)
        cache.clear();
    cache.emplace(k, hash);
    return hash;
}

Json summary(const Json& r, const std::string& hash) {
    return {{"id", r.at("id")},
            {"contentHash", hash},
            {"updatedAt", r.value("sync_modified_ms", millis(r.at("timestampMs")))},
            {"pinned", r.contains("pinnedAtMs") && !r.at("pinnedAtMs").is_null()},
            {"note", r.value("remark", "")}};
}

void trim(Json& rows, const std::string& cat, std::set<fs::path>& retired, const fs::path& dir) {
    const auto settings = core::dev_toolbox::settings();
    const std::string prefix = cat == "json" ? "json" : "codec";
    const auto count = settings.at(prefix + "MaxItems").get<size_t>();
    auto bytes = settings.at(prefix + "MaxMiB").get<size_t>() * MiB;
    auto now =
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch())
            .count();
    const auto oldest = now - Day * settings.at(prefix + "MaxDays").get<int>();
    std::set<fs::path> seen;
    std::stable_sort(rows.begin(), rows.end(), [](const Json& a, const Json& b) {
        return millis(a.at("timestampMs")) > millis(b.at("timestampMs"));
    });
    size_t keep = 0;
    for (const auto& r : rows) {
        if (keep == count || millis(r.at("timestampMs")) < oldest)
            break;
        if (seen.insert(bodyPath(dir, r)).second) {
            const auto n = r.at("sizeBytes").get<size_t>();
            if (n > bytes)
                break;
            bytes -= n;
        }
        ++keep;
    }
    while (rows.size() > keep) {
        retired.insert(bodyPath(dir, rows.back()));
        rows.erase(rows.end() - 1);
    }
}

Json incoming(const Json& e, const std::string& cat, std::string& bytes) {
    auto r = e.at("record");
    check(r.is_object() && r.dump().size() <= 128 * 1024);
    const auto& base64 = e.at("bodyBase64").get_ref<const std::string&>();
    const size_t max = cat == "curl" ? MaxCurl : MaxInput;
    check(base64.size() <= ((max + 2) / 3) * 4);
    std::vector<uint8_t> raw;
    if (!base64.empty())
        check(Crypto::base64Decode(base64, raw));
    check(raw.size() <= max && raw.size() == r.at("sizeBytes").get<size_t>());
    bytes.assign(raw.begin(), raw.end());
    check(identity(r, cat, bytes) == e.at("contentHash").get<std::string>());
    auto stamp = millis(e.at("updatedAt"));
    millis(r.at("timestampMs"));
    check(r.at("fingerprint").is_number_unsigned() && r.at("summary").is_string());
    text(r, "time_result", 4096);
    text(r, "data_uri_header", 65536);
    r["remark"] = text(e, "note", 1024);
    r["sync_modified_ms"] = stamp;
    if (e.at("pinned").get<bool>()) {
        r["pinnedAtMs"] = r.contains("pinnedAtMs") ? millis(r.at("pinnedAtMs")) : stamp;
    } else {
        r.erase("pinnedAtMs");
    }
    // Both names are local. Never use a path or id supplied by another device.
    r["id"] = uniqueId();
    r["body"] = uniqueId();
    return r;
}

}  // namespace

Json Toolbox::index(const fs::path& root, const std::string& cat) {
    LockedHistory lock(root, cat);
    Json out = Json::array();
    for (const auto& r : records(lock.dir, cat)) {
        out.push_back(summary(r, keyOf(lock.dir, cat, r)));
    }
    return out;
}

Json Toolbox::exportOne(const fs::path& root, const std::string& cat, const std::string& id) {
    LockedHistory lock(root, cat);
    for (const auto& r : records(lock.dir, cat)) {
        if (r.at("id") != id)
            continue;
        const auto bytes = readBody(lock.dir, r);
        auto out = summary(r, identity(r, cat, bytes));
        out["record"] = r;
        out["bodyBase64"] =
            bytes.empty() ? "" : Crypto::base64Encode(reinterpret_cast<const uint8_t*>(bytes.data()), bytes.size());
        return out;
    }
    return nullptr;
}

bool Toolbox::explicitlyDeleted(const fs::path& root, const std::string& cat, const std::string& id) {
    if (!hexId(id))
        return false;
    LockedHistory lock(root, cat);
    auto path = lock.dir;
    path += L".deleted";
    checkPath(path);
    if (!fs::exists(path))
        return false;
    const auto ids = Json::parse(readFile(path, MiB));
    return ids.is_array() && std::find(ids.begin(), ids.end(), id) != ids.end();
}

bool Toolbox::apply(const fs::path& root, const std::string& cat, const Json& e, bool deleted) {
    try {
        const auto hash = e.at("contentHash").get<std::string>();
        check(hexId(hash, 64));
        LockedHistory lock(root, cat);
        auto rows = records(lock.dir, cat);
        std::string bytes;
        Json r;
        if (!deleted)
            r = incoming(e, cat, bytes);
        std::set<fs::path> retired;
        for (auto it = rows.begin(); it != rows.end();) {
            if (keyOf(lock.dir, cat, *it) != hash) {
                ++it;
                continue;
            }
            if (!deleted) {
                // Do not race a local change made after the worker's scan.
                if (millis(summary(*it, hash).at("updatedAt")) > millis(e.at("updatedAt")))
                    return false;
                r["id"] = it->at("id");
            }
            retired.insert(bodyPath(lock.dir, *it));
            it = rows.erase(it);
        }
        if (!deleted) {
            rows.insert(rows.begin(), r);
            trim(rows, cat, retired, lock.dir);
            if (retired.contains(bodyPath(lock.dir, r)))
                return true;
        } else if (retired.empty()) {
            return true;
        }
        for (const auto& item : rows)
            retired.erase(bodyPath(lock.dir, item));
        const auto serialized = rows.dump();
        check(serialized.size() <= MaxIndex);
        if (!deleted)
            writeFile(bodyPath(lock.dir, r), bytes, false);
        try {
            writeFile(lock.dir / L"index.json", serialized, true);
        } catch (...) {
            if (!deleted)
                DeleteFileW(bodyPath(lock.dir, r).c_str());
            throw;
        }
        // Orphan collection also runs on toolbox startup after an interruption.
        for (const auto& path : retired)
            DeleteFileW(path.c_str());
        return true;
    } catch (const std::exception&) {
        return false;
    }
}

}  // namespace tools3000::clipboard::drive
