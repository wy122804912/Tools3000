#pragma once
// ─────────────────────────────────────────────────────────────────────────────
// PortLocksmith.h — 零常驻 `port:` 搜索前缀：TCP/UDP 端口占用速查（含完整命令行）与安全强杀
// ─────────────────────────────────────────────────────────────────────────────

#ifndef TOOLS3000_SEARCH_PORTLOCKSMITH_H
#define TOOLS3000_SEARCH_PORTLOCKSMITH_H

#include <nlohmann/json.hpp>

#include <cstdint>
#include <string>
#include <string_view>

namespace tools3000::search {

struct ParsedPortQuery {
    bool isPortQuery = false;
    std::string filter;  ///< 空=全部监听端口；纯数字=按端口匹配；否则按进程名/命令行子串过滤
};

struct ParsedPortKillUri {
    bool valid = false;
    uint32_t pid = 0;
    uint16_t port = 0;
    std::string proto;
};

class PortLocksmith {
public:
    static ParsedPortQuery parsePortQuery(std::string_view rawQuery);
    static nlohmann::json queryPortEntriesToJson(std::string_view filter, size_t maxResults = 80);

    static bool isPortKillUri(std::string_view path);
    static ParsedPortKillUri parsePortKillUri(std::string_view path);
    static nlohmann::json executePortKillUri(std::string_view path);
};

}  // namespace tools3000::search

#endif
