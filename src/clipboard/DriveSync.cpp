#include "clipboard/DriveSync.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <fstream>
#include <mutex>
#include <thread>
#include <unordered_map>

#include "clipboard/ClipboardManager.h"
#include "clipboard/ClipboardRustFfi.h"
#include "clipboard/DriveToolbox.h"
#include "core/backup/BackupCrypto.h"
#include "core/ipc/MessageBridge.h"
#include "core/utils/WinUtils.h"

namespace tools3000::clipboard::drive {
namespace {
using Crypto = tools3000::core::backup::BackupCrypto;
using Win = tools3000::core::WinUtils;
namespace fs = std::filesystem;
using namespace std::chrono_literals;

Json defaults() {
    return {{"enabled", false},   {"folder", ""},       {"intervalSeconds", 5}, {"syncText", true},
            {"syncImages", true}, {"syncPinned", true}, {"syncDeletes", false}, {"autoCopy", false},
            {"showDevice", true}, {"encrypted", true},  {"syncJson", false},    {"syncCodec", false},
            {"syncCurl", false}};
}

std::string deviceName() {
    wchar_t name[MAX_COMPUTERNAME_LENGTH + 1]{};
    DWORD count = MAX_COMPUTERNAME_LENGTH + 1;
    return GetComputerNameW(name, &count) ? Win::wstringToUtf8(name) : "PC";
}

struct Runtime {
    Path root;
    Json config = defaults();
    std::string status = "off";
    std::atomic_uint64_t generation{0};
    std::mutex mutex;
    std::condition_variable_any wake;
    std::jthread worker;
};

Runtime& runtime() {
    static Runtime state;
    return state;
}

Json view(const Runtime& rt) {
    auto output = defaults();
    for (auto& [key, value] : output.items())
        value = rt.config.at(key);
    output["hasPassphrase"] = !rt.config.value("protected", "").empty();
    output["deviceName"] = deviceName();
    output["status"] = rt.status;
    return output;
}

Json take(char* raw) {
    if (!raw)
        throw std::runtime_error("not ready");
    std::unique_ptr<char, decltype(&t3k_clipboard_free_string)> guard(raw, t3k_clipboard_free_string);
    return Json::parse(raw);
}

int64_t nowMs() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch())
        .count();
}

bool within(const Path& root, const Path& path) {
    auto it = path.begin();
    for (const auto& part : root) {
        if (it == path.end() || _wcsicmp(part.c_str(), it->c_str()) != 0)
            return false;
        ++it;
    }
    return true;
}

class Session {
    const Json cfg;
    const Path root;
    const Path folder;
    const std::function<bool()> cancelled;
    std::unordered_map<std::string, Channel> channels;
    std::string writer, secret;
    Json deletes = Json::object();
    bool tracking = false;
    bool receivedInitial = false;
    int64_t copySince = nowMs();
    uint64_t copyId = 0;
    bool changed = false;

    void exchange(const std::string& name, Store store) {
        auto& ch = channels[name];
        if (ch.folder.empty()) {
            ch.folder = folder / name;
            ch.ledger =
                root / "drive_sync" / (Crypto::sha256Hex(Win::wstringToUtf8(ch.folder.wstring()) + writer) + ".json");
            ch.writer = writer;
            ch.secret = secret;
            ch.syncDeletes = cfg.at("syncDeletes");
            ch.cancelled = cancelled;
        }
        ch.exchange(store);
    }

    void clips(bool images) {
        const bool pins = cfg.at("syncPinned");
        const auto allowed = [&](const Json& row) {
            const auto kind = row.value("kind", "");
            return (images ? kind == "image" : kind == "text" || kind == "color") &&
                   (pins || !row.value("pinned", false));
        };
        exchange(images ? "images" : "text",
                 {[&] {
                      Json index = Json::array();
                      auto all = take(t3k_clip_drive_index());
                      for (auto& row : all)
                          if (allowed(row))
                              index.push_back(std::move(row));
                      return index;
                  },
                  [&](const Json& row) -> Json {
                      auto* raw = t3k_clip_drive_export(row.at("id").get<uint64_t>());
                      if (!raw)
                          return nullptr;
                      auto item = take(raw);
                      if (!allowed(item))
                          return nullptr;
                      if (cfg.at("showDevice") == true)
                          item["device"] = deviceName();
                      return item;
                  },
                  [&](const Json& item, bool removed) {
                      if (!allowed(item))
                          return true;
                      auto device = cfg.at("showDevice").get<bool>() ? item.value("device", "") : "";
                      if (device.size() > 128 || device.find('\0') != std::string::npos)
                          return false;
                      const int64_t id = t3k_clip_drive_apply(item.dump().c_str(), device.c_str(), removed, pins);
                      if (id < 0)
                          return false;
                      changed |= id > 0;
                      const auto stamp = item.value("updatedAt", 0LL);
                      if (id > 0 && receivedInitial && !removed && cfg.at("autoCopy") == true && stamp > copySince &&
                          stamp >= nowMs() - 120000 && stamp <= nowMs() + 30000) {
                          copySince = stamp;
                          copyId = static_cast<uint64_t>(id);
                      }
                      return true;
                  },
                  [&](const Json& meta) -> Json {
                      const auto hash = meta.at("contentHash").get<std::string>();
                      return deletes.contains(hash) ? deletes[hash] : Json(nullptr);
                  }});
    }

    void toolbox(const std::string& category) {
        exchange(category,
                 {[&] { return Toolbox::index(root, category); },
                  [&](const Json& row) { return Toolbox::exportOne(root, category, row.at("id").get<std::string>()); },
                  [&](const Json& entry, bool removed) { return Toolbox::apply(root, category, entry, removed); },
                  [&](const Json& meta) -> Json {
                      if (!Toolbox::explicitlyDeleted(root, category, meta.at("id").get<std::string>()))
                          return nullptr;
                      return {{"contentHash", meta.at("contentHash")}};
                  }});
    }

public:
    Session(Json config, Path data, std::function<bool()> stop)
        : cfg(std::move(config)),
          root(std::move(data)),
          folder(Path(Win::utf8ToWstring(cfg.at("folder").get<std::string>())) /
                 (cfg.at("encrypted") == true ? "Tools3000-Sync-v1" : "Tools3000-Plain-v1")),
          cancelled(std::move(stop)) {
        writer = Crypto::sha256Hex(cfg.at("installation").get<std::string>() + deviceName()).substr(0, 32);
        if (cfg.at("encrypted") == true &&
            (!Crypto::dpapiUnprotectUtf8(cfg.value("protected", ""), secret) || secret.empty()))
            throw std::runtime_error("locked");
    }

    std::string tick() {
        if (!fs::is_directory(folder.parent_path()) || within(fs::weakly_canonical(root), fs::weakly_canonical(folder)))
            return "folder";
        auto& mgr = ClipboardManager::instance();
        std::string result = "ok";
        const auto attempt = [&](auto work) {
            if (cancelled())
                return;
            try {
                work();
            } catch (const std::exception& ex) {
                if (std::string_view(ex.what()) == "locked")
                    result = "locked";
                else if (result != "locked")
                    result = "error";
            }
        };
        if ((cfg.at("syncText") == true || cfg.at("syncImages") == true) && mgr.isEnabled()) {
            if (!mgr.waitForStoreReady(500))
                result = "waiting";
            else {
                const auto seq = GetClipboardSequenceNumber();
                auto events = take(t3k_clip_drive_deleted());
                if (tracking && cfg.at("syncDeletes") == true)
                    for (auto& e : events) {
                        const auto hash = e.at("contentHash").get<std::string>();
                        deletes[hash] = std::move(e);
                    }
                tracking = true;
                changed = false;
                copyId = 0;
                if (cfg.at("syncText") == true)
                    attempt([&] { clips(false); });
                if (cfg.at("syncImages") == true)
                    attempt([&] { clips(true); });
                if (result == "ok") {
                    deletes.clear();
                    receivedInitial = true;
                }
                if (changed && !cancelled()) {
                    const auto s = mgr.getSettings();
                    t3k_clip_prune(s.maxItems, s.maxDays);
                    mgr.notifyDriveChanged();
                    if (copyId && seq == GetClipboardSequenceNumber())
                        mgr.activateItem(copyId, false, false, nullptr, false, false);
                }
            }
        }
        if (!mgr.isEnabled() && (cfg.at("syncText") == true || cfg.at("syncImages") == true))
            result = "waiting";
        if (cfg.at("syncJson") == true)
            attempt([&] { toolbox("json"); });
        if (cfg.at("syncCodec") == true)
            attempt([&] { toolbox("codec"); });
        if (cfg.at("syncCurl") == true)
            attempt([&] { toolbox("curl"); });
        return result;
    }
};

void worker(std::stop_token token) {
    auto& rt = runtime();
    std::unique_lock lock(rt.mutex);
    while (!token.stop_requested()) {
        rt.wake.wait(lock, token, [&] { return rt.config["enabled"] == true; });
        if (token.stop_requested())
            break;
        const auto epoch = rt.generation.load();
        const auto cancelled = [&] { return token.stop_requested() || rt.generation.load() != epoch; };
        const auto config = rt.config;
        std::unique_ptr<Session> session;
        while (!cancelled()) {
            lock.unlock();
            std::string result;
            try {
                if (!session)
                    session = std::make_unique<Session>(config, rt.root, cancelled);
                result = session->tick();
            } catch (const std::exception& ex) {
                result = std::string_view(ex.what()) == "locked" ? "locked" : "error";
            }
            lock.lock();
            if (cancelled())
                break;
            rt.status = result;
            rt.wake.wait_for(lock, token, std::chrono::seconds(config.value("intervalSeconds", 5)), cancelled);
        }
    }
}
}  // namespace

Json settings() {
    auto& rt = runtime();
    std::lock_guard lock(rt.mutex);
    return view(rt);
}

Json configure(const Json& input) {
    auto& rt = runtime();
    std::lock_guard lock(rt.mutex);
    const Json fail = {{"ok", false}};
    try {
        if (rt.root.empty() || !input.is_object() || !input.contains("enabled"))
            return fail;
        auto cfg = rt.config;
        const auto fields = defaults();
        for (const auto& [key, value] : fields.items()) {
            if (!input.contains(key))
                continue;
            if (value.is_boolean() && !input[key].is_boolean())
                return fail;
            cfg[key] = input[key];
        }
        const int interval = cfg.at("intervalSeconds");
        if (interval < 5 || interval > 300)
            return fail;
        const auto folder = cfg.at("folder").get<std::string>();
        if (folder.find('\0') != std::string::npos)
            return fail;
        const auto dir = Path(Win::utf8ToWstring(folder));
        if (cfg["enabled"] == true &&
            (!dir.is_absolute() || !fs::is_directory(dir) || within(fs::weakly_canonical(rt.root), fs::canonical(dir))))
            return fail;
        if (!cfg.contains("installation")) {
            uint8_t id[16];
            if (!Crypto::generateRandomBytes(id, sizeof(id)))
                return fail;
            cfg["installation"] = Crypto::sha256Hex(id, sizeof(id));
        }
        auto pass = input.value("passphrase", "");
        if (!pass.empty()) {
            std::string protectedValue;
            if (pass.size() > 1024 || !Crypto::dpapiProtectUtf8(pass, protectedValue))
                return fail;
            cfg["protected"] = protectedValue;
        }
        if (cfg["enabled"] == true && cfg["encrypted"] == true && cfg.value("protected", "").empty())
            return fail;
        fs::create_directories(rt.root / "drive_sync");
        if (!Win::atomicWriteFileWithFlush((rt.root / "drive_sync" / "settings.json").wstring(), cfg.dump()))
            return fail;
        rt.config = std::move(cfg);
        rt.status = rt.config["enabled"] == true ? "waiting" : "off";
        ++rt.generation;
        rt.wake.notify_all();
        return view(rt);
    } catch (...) {
        return fail;
    }
}

void start(const Path& dataRoot) {
    auto& rt = runtime();
    std::lock_guard lock(rt.mutex);
    if (rt.worker.joinable())
        return;
    rt.root = dataRoot;
    rt.config = defaults();
    rt.status = "off";
    try {
        const auto path = dataRoot / "drive_sync" / "settings.json";
        if (fs::exists(path) && fs::file_size(path) < 65536) {
            auto saved = Json::parse(std::ifstream(path, std::ios::binary));
            if (saved.is_object() && saved.value("intervalSeconds", 0) >= 5 &&
                saved.value("intervalSeconds", 0) <= 300) {
                const auto fields = defaults();
                for (const auto& [name, def] : fields.items()) {
                    if (!saved.contains(name) || (def.is_boolean() && !saved[name].is_boolean()))
                        throw std::runtime_error("invalid");
                }
                if (!saved.at("folder").is_string() || saved.value("installation", "").size() != 64)
                    throw std::runtime_error("invalid");
                rt.config.update(saved);
                rt.status = rt.config["enabled"] == true ? "waiting" : "off";
            }
        }
    } catch (...) {
        rt.status = "error";
    }
    auto& mb = tools3000::core::MessageBridge::instance();
    mb.registerHostHandler("clipboard.getDriveSync",
                           [](const nlohmann::json&) { return tools3000::clipboard::drive::settings(); });
    mb.registerAsyncHostHandler("clipboard.setDriveSync", [](const nlohmann::json& input) {
        return tools3000::clipboard::drive::configure(input);
    });
    rt.worker = std::jthread(worker);
}

void stop() {
    auto& rt = runtime();
    if (!rt.worker.joinable())
        return;
    rt.worker.request_stop();
    rt.wake.notify_all();
    rt.worker.join();
}
}  // namespace tools3000::clipboard::drive
