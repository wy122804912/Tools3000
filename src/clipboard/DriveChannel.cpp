#include <algorithm>
#include <chrono>
#include <fstream>
#include <stdexcept>
#include <string_view>
#include <vector>

#include "clipboard/DriveSync.h"
#include "core/backup/BackupCrypto.h"
#include "core/utils/WinUtils.h"

namespace tools3000::clipboard::drive {
using Crypto = tools3000::core::backup::BackupCrypto;
using Win = tools3000::core::WinUtils;
namespace fs = std::filesystem;
namespace {
constexpr size_t MaxWire = 64u << 20;
constexpr size_t BatchBytes = 4u << 20;
constexpr int64_t Day = 86400000;
int64_t nowMs() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch())
        .count();
}

std::string randomId() {
    uint8_t bytes[16];
    if (!Crypto::generateRandomBytes(bytes, sizeof(bytes)))
        throw std::runtime_error("random");
    return Crypto::sha256Hex(bytes, sizeof(bytes)).substr(0, 32);
}

std::string load(const Path& path, size_t limit = MaxWire) {
    if (!fs::is_regular_file(path) || fs::is_symlink(path))
        throw std::runtime_error("path");
    const auto size = fs::file_size(path);
    if (!size || size > limit)
        throw std::runtime_error("size");
    std::string buf(static_cast<size_t>(size), '\0');
    std::ifstream stream(path, std::ios::binary);
    if (!stream.read(buf.data(), static_cast<std::streamsize>(size)))
        throw std::runtime_error("read");
    return buf;
}

void write(const Path& path, const std::string& data) {
    if (data.size() > MaxWire || !Win::atomicWriteFileWithFlush(path.wstring(), data))
        throw std::runtime_error("write");
}

std::string encode(const Json& data, const std::string& secret) {
    std::string wire, err;
    if (secret.empty())
        return data.dump();
    if (!Crypto::encryptEnvelope(data.dump(), secret, wire, err))
        throw std::runtime_error("encrypt");
    return wire;
}

Json decode(const Path& path, const std::string& secret) {
    const auto wire = load(path);
    if (secret.empty())
        return Json::parse(wire);
    std::string plain, err;
    if (!Crypto::decryptEnvelope(wire, secret, plain, err))
        throw std::runtime_error("locked");
    return Json::parse(plain);
}

std::string keyOf(const Json& item) {
    const auto hash = item.at("contentHash").get<std::string>();
    if (hash.empty() || hash.size() > 128)
        throw std::runtime_error("key");
    return Crypto::sha256Hex(item.value("kind", "") + ":" + hash);
}

Json summarize(const Json& row) {
    return {{"id", row.at("id")},
            {"contentHash", row.at("contentHash")},
            {"kind", row.value("kind", "")},
            {"sig", Crypto::sha256Hex(row.dump())}};
}

Json indexByKey(Store& store) {
    auto rows = store.index();
    if (!rows.is_array())
        throw std::runtime_error("index");
    auto map = Json::object();
    for (auto& row : rows) {
        const auto k = keyOf(row);
        if (!map.contains(k) || map[k].value("updatedAt", 0LL) < row.value("updatedAt", 0LL))
            map[k] = std::move(row);
    }
    return map;
}
}  // namespace

void Channel::exchange(Store& store) {
    if (cancelled())
        return;
    fs::create_directories(folder);
    const auto channel = Win::wstringToUtf8(folder.filename().wstring());
    const auto marker = folder / L"channel.json";
    // Never publish into an existing encrypted channel with a mistyped passphrase.
    if (!fs::exists(marker)) {
        write(marker, encode({{"protocol", 1}, {"channel", channel}}, secret));
    }
    Json state = fs::exists(ledger) ? Json::parse(load(ledger)) : Json::object();
    const auto check = Crypto::sha256Hex(load(marker, 65536) + channel);
    if (state.value("check", "") != check || !verified) {
        const auto header = decode(marker, secret);
        if (header.at("protocol") != 1 || header.at("channel") != channel)
            throw std::runtime_error("locked");
        state["check"] = check;
        verified = true;
    }
    const auto previous = state.dump();
    auto& known = state["local"];
    auto& versions = state["versions"];
    auto& seen = state["seen"];
    if (known.is_null())
        known = Json::object();
    if (versions.is_null())
        versions = Json::object();
    if (seen.is_null())
        seen = Json::object();
    auto rows = indexByKey(store);
    const auto now = nowMs();
    auto batch = Json::array();
    size_t bytes = 0;
    auto flush = [&] {
        if (batch.empty())
            return;
        if (cancelled())
            throw std::runtime_error("cancel");
        const auto name = writer + "-" + randomId() + ".t3sync";
        Json payload = {{"channel", channel}, {"writer", writer}, {"name", name}, {"created", now}};
        payload["events"] = std::move(batch);
        write(folder / name, encode(payload, secret));
        write(ledger, state.dump());
        batch = Json::array();
        bytes = 0;
    };
    const auto queue = [&](const std::string& key, Json body, int64_t time, bool removed) {
        const auto cost = body.dump().size();
        if (cost > (44u << 20))
            throw std::runtime_error("size");
        if (cost + bytes > BatchBytes || batch.size() >= 128)
            flush();
        if (versions.contains(key))
            time = (std::max)(time, versions[key][0].get<int64_t>() + 1);
        const Json rev = Json::array({time, writer});
        versions[key] = rev;
        Json event = {{"rev", rev}, {"deleted", removed}};
        event["item"] = std::move(body);
        batch.push_back(std::move(event));
        bytes += cost;
    };

    for (auto& [k, row] : rows.items()) {
        if (cancelled())
            return;
        auto meta = summarize(row);
        if (known.contains(k) && known[k] == meta)
            continue;
        auto body = store.read(row);
        if (body.is_null())
            continue;
        if (keyOf(body) != k)
            continue;  // concurrent edit, retry next tick
        int64_t stamp = row.value("updatedAt", 0LL);
        if (known.contains(k) || versions.contains(k))
            stamp = now;
        queue(k, std::move(body), (std::clamp)(stamp, int64_t{1}, now), false);
        known[k] = std::move(meta);
    }
    std::vector<std::string> gone;
    for (auto& [k, meta] : known.items()) {
        if (rows.contains(k))
            continue;
        Json removed = store.deleted(meta);
        if (syncDeletes && !removed.is_null() && keyOf(removed) == k)
            queue(k, std::move(removed), now, true);
        gone.push_back(k);
    }
    for (const auto& k : gone)
        known.erase(k);
    flush();

    bool failed = false;
    std::vector<Path> files;
    for (const auto& entry : fs::directory_iterator(folder)) {
        auto path = entry.path();
        if (path.extension() != L".t3sync" || !entry.is_regular_file() || entry.is_symlink())
            continue;
        const auto name = Win::wstringToUtf8(path.filename().wstring());
        if (name.size() != 72 || name[32] != '-' || name.starts_with(writer + "-") || seen.contains(name))
            continue;
        files.push_back(path);
    }
    std::sort(files.begin(), files.end());
    for (const auto& file : files) {
        if (cancelled())
            return;
        try {
            const auto name = Win::wstringToUtf8(file.filename().wstring());
            const auto payload = decode(file, secret);
            const auto& events = payload.at("events");
            const auto author = name.substr(0, 32);
            if (payload.at("name") != name || payload.at("writer") != author || payload.at("channel") != channel ||
                !events.is_array() || events.size() > 128)
                throw std::runtime_error("packet");
            bool complete = true;
            std::vector<std::string> changed;
            for (const auto& event : events) {
                const auto& item = event.at("item");
                const auto k = keyOf(item);
                const auto& rev = event.at("rev");
                if (!rev.is_array() || rev.size() != 2 || !rev[0].is_number_integer() || rev[0].get<int64_t>() < 1 ||
                    rev[0].get<int64_t>() > now + Day || rev[1] != author)
                    throw std::runtime_error("revision");
                if (versions.contains(k) && versions[k] >= rev)
                    continue;
                const bool removed = event.at("deleted").get<bool>();
                if (cancelled())
                    return;
                if ((!removed || syncDeletes) && !store.apply(item, removed)) {
                    complete = false;
                    continue;
                }
                versions[k] = rev;
                changed.push_back(k);
            }
            if (!changed.empty()) {
                const auto latest = indexByKey(store);
                for (const auto& k : changed) {
                    if (latest.contains(k))
                        known[k] = summarize(latest[k]);
                    else
                        known.erase(k);
                }
            }
            if (complete)
                seen[name] = true;
            else
                failed = true;
            write(ledger, state.dump());
        } catch (...) {
            failed = true;
        }
    }
    if (previous != state.dump())
        write(ledger, state.dump());
    if (failed)
        throw std::runtime_error("packet");
}
}  // namespace tools3000::clipboard::drive
