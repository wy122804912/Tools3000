#pragma once

#include <cstdint>
#include <filesystem>
#include <functional>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <string_view>
#include <vector>

namespace tools3000::clipboard {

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
    size_t size() const { return entries_.size(); }
    const std::string& description(size_t i) const { return entries_.at(i).description; }
    bool add(std::string_view description, std::string_view password);
    bool remove(size_t i);
    bool use(size_t i, const std::function<bool(std::string_view)>& consumer);
    static bool valid(std::string_view description, std::string_view password);
private:
    struct Entry { std::string description, encrypted, tag; };
    void publishFilter() const;
    bool prepareTags(std::vector<Entry>& entries);
    bool legacy_ = false;
    std::string filterKey_;
    bool commit(std::vector<Entry> entries);
    std::filesystem::path path_;
    std::vector<Entry> entries_;
    bool loaded_ = false;
};

template<typename Char>
struct WipeString {
    std::basic_string<Char>& data;
    ~WipeString() {
        volatile Char* p = data.data();
        for (size_t i = 0; i < data.size(); ++i) p[i] = 0;
    }
};

}  // namespace tools3000::clipboard
