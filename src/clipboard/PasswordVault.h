#pragma once

#include "common/WipeString.h"

#include <cstdint>
#include <filesystem>
#include <functional>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <string_view>
#include <vector>

namespace tools3000::clipboard {

using common::WipeString;

// Only successful Windows verification starts a lease. Reading the lease never renews it.
class PasswordAccess final {
public:
    static constexpr uint64_t lifetimeMs = 60ULL * 60 * 1000;
    uint64_t generation() const;
    bool verified(uint64_t requestGeneration, uint64_t tick);
    bool active(uint64_t tick) const;
    void lock();

private:
    mutable std::mutex mutex_;
    uint64_t generation_ = 1;
    uint64_t expires_ = 0;
};

PasswordAccess& passwordAccess();

class PasswordVault final {
public:
    explicit PasswordVault(const std::filesystem::path& directory);
    bool load();

    // The history store receives a yes/no predicate only. It never sees the vault or its key.
    static void bindHistory(const std::filesystem::path& directory);
    static void unbindHistory();
    static bool protectedText(std::string_view value) noexcept;
    static std::shared_lock<std::shared_mutex> guardHistoryWrite();
    struct ImportedEntry {
        std::string description;
        std::string secret;
        std::string category;
        bool pinned = false;
        bool hidden = false;
    };
    struct ImportSummary {
        size_t added = 0;
        size_t duplicates = 0;
        size_t invalid = 0;
    };

    size_t size() const { return entries_.size(); }
    const std::string& description(size_t i) const { return entries_.at(i).description; }
    const std::string& category(size_t i) const { return entries_.at(i).category; }
    bool pinned(size_t i) const { return entries_.at(i).pinned; }
    bool hidden(size_t i) const { return entries_.at(i).hidden; }
    bool configureBackup(const std::filesystem::path& dir, std::string_view password, std::string& error);
    bool backupNow(std::string& error);
    bool disableBackup();
    bool backupEnabled() const;
    std::filesystem::path backupDirectory() const;
    bool restoreBackup(const std::filesystem::path& file, std::string_view password, ImportSummary& summary, std::string& error);
    const std::string& backupError() const;
    bool add(std::string_view description, std::string_view password, std::string_view category = {});
    bool updateMetadata(size_t i, std::string_view description, std::string_view category);
    bool togglePin(size_t i);
    bool toggleHidden(size_t i);
    bool setCategory(size_t i, std::string_view category);
    bool remove(size_t i);
    bool removeMany(const std::vector<size_t>& indices);
    bool use(size_t i, const std::function<bool(std::string_view)>& consumer);
    bool importBatch(const std::vector<ImportedEntry>& items, std::string_view defaultCategory, ImportSummary& outSummary, bool strict = false);
    static bool valid(std::string_view description, std::string_view password);
    static std::string normalizeCategory(std::string_view raw);
    static bool validCategory(std::string_view category, std::string_view password = {});
private:
    struct Entry {
        std::string description, encrypted, tag, category;
        bool pinned = false;
        bool hidden = false;
    };
    void publishFilter() const;
    bool prepareTags(std::vector<Entry>& entries);
    std::string backupError_;
    bool writeBackup(const std::filesystem::path* target, std::string_view password, std::string& error);
    bool legacy_ = false;
    std::string filterKey_;
    bool commit(std::vector<Entry> entries);
    std::filesystem::path path_;
    std::vector<Entry> entries_;
    bool loaded_ = false;
};

}  // namespace tools3000::clipboard
