#pragma once

#include <filesystem>
#include <functional>
#include <nlohmann/json.hpp>

namespace tools3000::clipboard::drive {
using Json = nlohmann::json;
using Path = std::filesystem::path;

struct Store {
    std::function<Json()> index;
    std::function<Json(const Json&)> read;
    std::function<bool(const Json&, bool)> apply;
    std::function<Json(const Json&)> deleted;
};

// Each writer publishes immutable, authenticated batches. The local ledger
// contains only opaque IDs, fingerprints and logical revisions, never bodies.
struct Channel {
    Path folder;
    Path ledger;
    std::string writer;
    std::string secret;
    bool syncDeletes;
    std::function<bool()> cancelled;
    bool verified = false;
    void exchange(Store& store);
};

Json settings();
Json configure(const Json& input);
void start(const Path& dataRoot);
void stop();
}  // namespace tools3000::clipboard::drive
