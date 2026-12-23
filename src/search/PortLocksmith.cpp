#include "search/PortLocksmith.h"

#include "core/logger/Logger.h"
#include "core/utils/WinUtils.h"

#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#include <tcpmib.h>
#include <udpmib.h>
#include <winternl.h>

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <filesystem>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace tools3000::search {
namespace {

std::string toLowerAscii(std::string_view sv) {
    std::string out(sv);
    std::transform(out.begin(), out.end(), out.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
    });
    return out;
}

std::string trimAscii(std::string_view sv) {
    size_t s = 0;
    while (s < sv.size() && std::isspace(static_cast<unsigned char>(sv[s]))) ++s;
    size_t e = sv.size();
    while (e > s && std::isspace(static_cast<unsigned char>(sv[e - 1]))) --e;
    return std::string(sv.substr(s, e - s));
}

bool isAllDigits(std::string_view sv) {
    if (sv.empty()) return false;
    return std::all_of(sv.begin(), sv.end(), [](unsigned char c) { return c >= '0' && c <= '9'; });
}

struct ProcessMeta {
    std::string exeName;
    std::string exePath;
    std::string cmdLine;
};

using NtQueryInformationProcessFn = LONG(WINAPI*)(
    HANDLE, PROCESSINFOCLASS, PVOID, ULONG, PULONG);

std::string readProcessCommandLine(HANDLE hProc) {
#if defined(_M_X64) || defined(_M_ARM64)
    static NtQueryInformationProcessFn s_ntQuery = []() -> NtQueryInformationProcessFn {
        HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
        if (!ntdll) return nullptr;
        return reinterpret_cast<NtQueryInformationProcessFn>(
            GetProcAddress(ntdll, "NtQueryInformationProcess"));
    }();
    if (!s_ntQuery) return {};

    PROCESS_BASIC_INFORMATION pbi{};
    ULONG retLen = 0;
    if (s_ntQuery(hProc, ProcessBasicInformation, &pbi, sizeof(pbi), &retLen) != 0 || !pbi.PebBaseAddress) {
        return {};
    }
    // 64-bit PEB: ProcessParameters at offset 0x20; RTL_USER_PROCESS_PARAMETERS::CommandLine at offset 0x70
    uint64_t procParamsPtr = 0;
    SIZE_T bytesRead = 0;
    if (!ReadProcessMemory(hProc,
                           reinterpret_cast<const uint8_t*>(pbi.PebBaseAddress) + 0x20,
                           &procParamsPtr, sizeof(procParamsPtr), &bytesRead) ||
        bytesRead != sizeof(procParamsPtr) || procParamsPtr == 0) {
        return {};
    }
    UNICODE_STRING cmdUs{};
    if (!ReadProcessMemory(hProc,
                           reinterpret_cast<const uint8_t*>(procParamsPtr) + 0x70,
                           &cmdUs, sizeof(cmdUs), &bytesRead) ||
        bytesRead != sizeof(cmdUs) || !cmdUs.Buffer || cmdUs.Length == 0 || cmdUs.Length > 16384) {
        return {};
    }
    std::wstring wbuf(cmdUs.Length / sizeof(wchar_t), L'\0');
    if (!ReadProcessMemory(hProc, cmdUs.Buffer, wbuf.data(), cmdUs.Length, &bytesRead) || bytesRead == 0) {
        return {};
    }
    wbuf.resize(bytesRead / sizeof(wchar_t));
    return tools3000::core::WinUtils::wstringToUtf8(wbuf);
#else
    (void)hProc;
    return {};
#endif
}

ProcessMeta queryProcessMeta(uint32_t pid, std::unordered_map<uint32_t, ProcessMeta>& cache) {
    if (auto it = cache.find(pid); it != cache.end()) {
        return it->second;
    }
    ProcessMeta meta{};
    if (pid == 0) {
        meta.exeName = "System Idle Process";
    } else if (pid == 4) {
        meta.exeName = "System";
    } else {
        HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, FALSE, pid);
        if (!hProc) {
            hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
        }
        if (hProc) {
            wchar_t pathBuf[MAX_PATH * 2]{};
            DWORD len = static_cast<DWORD>(std::size(pathBuf));
            if (QueryFullProcessImageNameW(hProc, 0, pathBuf, &len) && len > 0) {
                std::wstring wp(pathBuf, len);
                meta.exePath = tools3000::core::WinUtils::wstringToUtf8(wp);
                meta.exeName = tools3000::core::WinUtils::wstringToUtf8(
                    std::filesystem::path(wp).filename().wstring());
            }
            meta.cmdLine = readProcessCommandLine(hProc);
            CloseHandle(hProc);
        }
    }
    if (meta.exeName.empty()) {
        meta.exeName = "PID " + std::to_string(pid);
    }
    cache.emplace(pid, meta);
    return meta;
}

struct PortEntry {
    uint16_t port = 0;
    uint32_t pid = 0;
    std::string proto;
    bool isListen = false;
    ProcessMeta meta;
};

}  // namespace

ParsedPortQuery PortLocksmith::parsePortQuery(std::string_view rawQuery) {
    ParsedPortQuery parsed{};
    const std::string t = trimAscii(rawQuery);
    if (t.size() >= 5 && toLowerAscii(std::string_view(t).substr(0, 5)) == "port:") {
        parsed.isPortQuery = true;
        parsed.filter = trimAscii(std::string_view(t).substr(5));
    }
    return parsed;
}

bool PortLocksmith::isPortKillUri(std::string_view path) {
    return path.size() >= 11 && toLowerAscii(path.substr(0, 11)) == "portkill://";
}

ParsedPortKillUri PortLocksmith::parsePortKillUri(std::string_view path) {
    ParsedPortKillUri out{};
    if (!isPortKillUri(path)) return out;
    const std::string_view rest = path.substr(11);
    const size_t s1 = rest.find('/');
    const std::string_view pidPart = (s1 == std::string_view::npos) ? rest : rest.substr(0, s1);
    if (!isAllDigits(pidPart)) return out;
    try {
        const unsigned long pidVal = std::stoul(std::string(pidPart));
        if (pidVal == 0 || pidVal > 0xFFFFFFFFul) return out;
        out.pid = static_cast<uint32_t>(pidVal);
    } catch (...) {
        return out;
    }
    if (s1 != std::string_view::npos) {
        const std::string_view tail = rest.substr(s1 + 1);
        const size_t s2 = tail.find('/');
        const std::string_view portPart = (s2 == std::string_view::npos) ? tail : tail.substr(0, s2);
        if (isAllDigits(portPart)) {
            try {
                const unsigned long pv = std::stoul(std::string(portPart));
                if (pv <= 65535ul) out.port = static_cast<uint16_t>(pv);
            } catch (...) {}
        }
        if (s2 != std::string_view::npos) {
            out.proto = std::string(tail.substr(s2 + 1));
        }
    }
    out.valid = true;
    return out;
}

nlohmann::json PortLocksmith::executePortKillUri(std::string_view path) {
    const auto parsed = parsePortKillUri(path);
    if (!parsed.valid) {
        return {{"success", false}, {"error", "invalid portkill uri"}};
    }
    if (parsed.pid <= 4 || parsed.pid == GetCurrentProcessId()) {
        return {{"success", false}, {"pid", parsed.pid}, {"error", "refused to terminate protected/self process"}};
    }
    HANDLE hProc = OpenProcess(PROCESS_TERMINATE, FALSE, parsed.pid);
    if (!hProc) {
        const DWORD err = GetLastError();
        LOG_WARN("PortLocksmith: OpenProcess failed for pid={} err={}", parsed.pid, err);
        return {{"success", false}, {"pid", parsed.pid}, {"error", "access denied or process exited"}};
    }
    const BOOL ok = TerminateProcess(hProc, 1);
    const DWORD err = ok ? 0 : GetLastError();
    CloseHandle(hProc);
    if (!ok) {
        LOG_WARN("PortLocksmith: TerminateProcess failed for pid={} err={}", parsed.pid, err);
        return {{"success", false}, {"pid", parsed.pid}, {"error", "terminate failed"}};
    }
    LOG_INFO("PortLocksmith: terminated pid={} port={} proto={}", parsed.pid, parsed.port, parsed.proto);
    return {{"success", true}, {"pid", parsed.pid}, {"port", parsed.port}};
}

nlohmann::json PortLocksmith::queryPortEntriesToJson(std::string_view filter, size_t maxResults) {
    const std::string filtLower = toLowerAscii(trimAscii(filter));
    const bool numericFilter = isAllDigits(filtLower);
    const uint32_t targetPort = numericFilter ? static_cast<uint32_t>(std::stoul(filtLower)) : 0;

    std::unordered_map<uint32_t, ProcessMeta> metaCache;
    std::unordered_set<std::string> dedup;
    std::vector<PortEntry> entries;

    auto pushEntry = [&](uint16_t port, uint32_t pid, const char* proto, bool isListen) {
        if (port == 0) return;
        const std::string key = std::to_string(pid) + ":" + std::to_string(port) + ":" + proto;
        if (!dedup.insert(key).second) return;
        if (numericFilter && port != targetPort) return;
        if (!numericFilter && filtLower.empty() && !isListen) return;

        ProcessMeta meta = queryProcessMeta(pid, metaCache);
        if (!numericFilter && !filtLower.empty()) {
            const std::string hay = toLowerAscii(meta.exeName + " " + meta.cmdLine + " " + meta.exePath + " " + std::to_string(port));
            if (hay.find(filtLower) == std::string::npos) return;
        }
        entries.push_back(PortEntry{port, pid, proto, isListen, std::move(meta)});
    };

    // TCP IPv4
    ULONG sz = 0;
    if (GetExtendedTcpTable(nullptr, &sz, FALSE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) == ERROR_INSUFFICIENT_BUFFER && sz > 0) {
        std::vector<uint8_t> buf(sz);
        if (GetExtendedTcpTable(buf.data(), &sz, FALSE, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) == NO_ERROR) {
            const auto* tbl = reinterpret_cast<const MIB_TCPTABLE_OWNER_PID*>(buf.data());
            for (DWORD i = 0; i < tbl->dwNumEntries; ++i) {
                const auto& r = tbl->table[i];
                const uint16_t port = ntohs(static_cast<u_short>(r.dwLocalPort));
                pushEntry(port, r.dwOwningPid, "TCP", r.dwState == MIB_TCP_STATE_LISTEN);
            }
        }
    }
    // TCP IPv6
    sz = 0;
    if (GetExtendedTcpTable(nullptr, &sz, FALSE, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0) == ERROR_INSUFFICIENT_BUFFER && sz > 0) {
        std::vector<uint8_t> buf(sz);
        if (GetExtendedTcpTable(buf.data(), &sz, FALSE, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0) == NO_ERROR) {
            const auto* tbl = reinterpret_cast<const MIB_TCP6TABLE_OWNER_PID*>(buf.data());
            for (DWORD i = 0; i < tbl->dwNumEntries; ++i) {
                const auto& r = tbl->table[i];
                const uint16_t port = ntohs(static_cast<u_short>(r.dwLocalPort));
                pushEntry(port, r.dwOwningPid, "TCP6", r.dwState == MIB_TCP_STATE_LISTEN);
            }
        }
    }
    // UDP IPv4
    sz = 0;
    if (GetExtendedUdpTable(nullptr, &sz, FALSE, AF_INET, UDP_TABLE_OWNER_PID, 0) == ERROR_INSUFFICIENT_BUFFER && sz > 0) {
        std::vector<uint8_t> buf(sz);
        if (GetExtendedUdpTable(buf.data(), &sz, FALSE, AF_INET, UDP_TABLE_OWNER_PID, 0) == NO_ERROR) {
            const auto* tbl = reinterpret_cast<const MIB_UDPTABLE_OWNER_PID*>(buf.data());
            for (DWORD i = 0; i < tbl->dwNumEntries; ++i) {
                const auto& r = tbl->table[i];
                const uint16_t port = ntohs(static_cast<u_short>(r.dwLocalPort));
                pushEntry(port, r.dwOwningPid, "UDP", true);
            }
        }
    }

    std::sort(entries.begin(), entries.end(), [](const PortEntry& a, const PortEntry& b) {
        if (a.isListen != b.isListen) return a.isListen > b.isListen;
        if (a.port != b.port) return a.port < b.port;
        return a.pid < b.pid;
    });

    nlohmann::json arr = nlohmann::json::array();
    const size_t limit = (std::min)(entries.size(), maxResults);
    for (size_t i = 0; i < limit; ++i) {
        const auto& e = entries[i];
        const std::string uri = "portkill://" + std::to_string(e.pid) + "/" +
                                std::to_string(e.port) + "/" + e.proto;
        const std::string name = ":" + std::to_string(e.port) + " [" + e.proto + "] · " +
                                 e.meta.exeName + " (PID " + std::to_string(e.pid) + ")";
        const std::string detail = !e.meta.cmdLine.empty()
                                       ? e.meta.cmdLine
                                       : (!e.meta.exePath.empty() ? e.meta.exePath : uri);
        arr.push_back({
            {"name", name},
            {"path", uri},
            {"dir", detail},
            {"ext", ""},
            {"isDir", false},
            {"size", 0},
            {"mtime", 0},
            {"type", "command"},
            {"resultType", "command"},
            {"score", 10000 - static_cast<int>(i)},
        });
    }
    return arr;
}

}  // namespace tools3000::search
