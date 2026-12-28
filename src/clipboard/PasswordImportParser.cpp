#include "clipboard/PasswordImportParser.h"

#include "common/AtomicFile.h"
#include "common/WipeString.h"

#include <algorithm>
#include <cctype>
#include <fstream>
#include <unordered_map>

#include <nlohmann/json.hpp>

namespace tools3000::clipboard {
namespace {

using common::WipeString;
using Json = nlohmann::json;

constexpr size_t kMaxSkippedReasons = 3;

std::string toLowerAscii(std::string_view s) {
    std::string out;
    out.reserve(s.size());
    for (char ch : s) {
        out.push_back(static_cast<char>(std::tolower(static_cast<unsigned char>(ch))));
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

std::string sanitizeSingleLine(std::string_view raw) {
    std::string out;
    out.reserve(raw.size());
    bool lastSpace = false;
    for (char ch : raw) {
        if (ch == '\t' || ch == '\r' || ch == '\n') {
            if (!lastSpace && !out.empty()) {
                out.push_back(' ');
                lastSpace = true;
            }
        } else if (ch == ' ') {
            if (!lastSpace && !out.empty()) {
                out.push_back(' ');
                lastSpace = true;
            }
        } else {
            out.push_back(ch);
            lastSpace = false;
        }
    }
    while (!out.empty() && out.back() == ' ') out.pop_back();
    return out;
}

std::string extractHostOrClean(std::string_view rawUrl) {
    const std::string trimmed = trimAscii(rawUrl);
    if (trimmed.empty()) return {};
    size_t start = 0;
    const auto schemePos = trimmed.find("://");
    if (schemePos != std::string::npos) {
        start = schemePos + 3;
    }
    if (start >= trimmed.size()) return sanitizeSingleLine(trimmed);
    size_t end = trimmed.find_first_of("/?#", start);
    std::string authority = (end == std::string::npos)
                                ? trimmed.substr(start)
                                : trimmed.substr(start, end - start);
    const auto atPos = authority.rfind('@');
    if (atPos != std::string::npos) authority = authority.substr(atPos + 1);
    if (!authority.empty() && authority.front() == '[') {
        const auto closePos = authority.find(']');
        if (closePos != std::string::npos) return sanitizeSingleLine(authority.substr(0, closePos + 1));
    }
    const auto colonPos = authority.find(':');
    if (colonPos != std::string::npos) authority = authority.substr(0, colonPos);
    return authority.empty() ? sanitizeSingleLine(trimmed) : sanitizeSingleLine(authority);
}

bool containsIgnoreCaseAscii(std::string_view haystack, std::string_view needle) {
    if (needle.empty()) return true;
    const std::string h = toLowerAscii(haystack);
    const std::string n = toLowerAscii(needle);
    return h.find(n) != std::string::npos;
}

std::string combineDescription(std::string_view title, std::string_view url, std::string_view username) {
    std::string base = sanitizeSingleLine(title);
    const std::string cleanUser = sanitizeSingleLine(username);
    if (base.empty() && !url.empty()) {
        base = extractHostOrClean(url);
    }
    if (base.empty()) {
        base = cleanUser;
    }
    if (!cleanUser.empty() && !containsIgnoreCaseAscii(base, cleanUser)) {
        return base + " (" + cleanUser + ")";
    }
    return base;
}

bool inAliasSet(std::string_view lower, const std::vector<std::string_view>& aliases) {
    return std::find(aliases.begin(), aliases.end(), lower) != aliases.end();
}

const std::vector<std::string_view>& descAliases() {
    static const std::vector<std::string_view> k = {
        "description", "title", "name", "label",
        "\xe6\x8f\x8f\xe8\xbf\xb0", "\xe6\xa0\x87\xe9\xa2\x98", "\xe5\x90\x8d\xe7\xa7\xb0",
        "\xe8\xb4\xa6\xe5\x8f\xb7\xe7\x94\xa8\xe9\x80\x94", "\xe5\xa4\x87\xe6\xb3\xa8",
    };
    return k;
}

const std::vector<std::string_view>& secretAliases() {
    static const std::vector<std::string_view> k = {
        "secret", "password", "pass", "pwd",
        "\xe5\xaf\x86\xe7\xa0\x81", "\xe5\x8f\xa3\xe4\xbb\xa4",
    };
    return k;
}

const std::vector<std::string_view>& categoryAliases() {
    static const std::vector<std::string_view> k = {
        "category", "folder", "group", "tag",
        "\xe5\x88\x86\xe7\xb1\xbb", "\xe5\x88\x86\xe7\xbb\x84", "\xe6\xa0\x87\xe7\xad\xbe",
    };
    return k;
}

const std::vector<std::string_view>& usernameAliases() {
    static const std::vector<std::string_view> k = {
        "username", "user", "account", "login_username",
        "\xe7\x94\xa8\xe6\x88\xb7\xe5\x90\x8d", "\xe8\xb4\xa6\xe5\x8f\xb7", "\xe8\xb4\xa6\xe6\x88\xb7",
    };
    return k;
}

const std::vector<std::string_view>& urlAliases() {
    static const std::vector<std::string_view> k = {
        "url", "uri", "website", "login_uri",
        "\xe7\xbd\x91\xe5\x9d\x80", "\xe9\x93\xbe\xe6\x8e\xa5",
    };
    return k;
}

bool importFlag(std::string_view raw) {
    const auto v = toLowerAscii(trimAscii(raw));
    return v == "1" || v == "true" || v == "yes" || v == "y" || v == "是";
}

bool jsonFlag(const Json& obj, std::initializer_list<const char*> names) {
    for (auto name : names) {
        const auto it = obj.find(name);
        if (it == obj.end()) continue;
        if (it->is_boolean()) return it->get<bool>();
        if (it->is_string()) return importFlag(it->get_ref<const std::string&>());
        if (it->is_number_integer()) return *it == 1;
    }
    return false;
}

std::string firstJsonString(const Json& obj, const std::vector<std::string_view>& keys) {
    if (!obj.is_object()) return {};
    for (std::string_view k : keys) {
        auto it = obj.find(std::string(k));
        if (it == obj.end() || it->is_null()) continue;
        if (it->is_string()) {
            const auto& s = it->get_ref<const std::string&>();
            if (!s.empty()) return s;
        } else if (it->is_number_integer() || it->is_boolean()) {
            return it->dump();
        }
    }
    return {};
}

std::string jsonStringOrEmpty(const Json& obj, const char* key) {
    return firstJsonString(obj, {key});
}

void recordSkip(PasswordImportParseResult& result, const std::string& label, const std::string& reason) {
    ++result.skippedCount;
    if (result.skippedReasons.size() < kMaxSkippedReasons) {
        result.skippedReasons.push_back(label + ": " + reason);
    }
}

void tryAddCandidate(
    PasswordImportParseResult& result,
    const std::string& label,
    std::string_view descRaw,
    std::string&& secret,
    std::string_view categoryRaw, bool pinned = false, bool hidden = false) {
    WipeString<char> wipe{secret};
    if (result.entries.size() >= kMaxPasswordImportEntries) {
        recordSkip(result, label, "exceeds 5000 entry limit");
        return;
    }
    const std::string desc = sanitizeSingleLine(descRaw);
    const std::string cat = sanitizeSingleLine(categoryRaw);
    if (secret.empty()) {
        recordSkip(result, label, "empty password");
        return;
    }
    if (desc.empty()) {
        recordSkip(result, label, "empty description");
        return;
    }
    if (!PasswordVault::valid(desc, secret)) {
        recordSkip(result, label, "invalid description or password");
        return;
    }
    if (!PasswordVault::validCategory(cat, secret)) {
        recordSkip(result, label, "invalid category");
        return;
    }
    PasswordVault::ImportedEntry entry;
    entry.description = desc;
    entry.category = cat;
    entry.hidden = hidden;
    entry.pinned = pinned && !hidden;
    entry.secret = std::move(secret);
    result.entries.push_back(std::move(entry));
}

bool parseJsonImport(std::string_view text, PasswordImportParseResult& outResult, std::string& outError) {
    const Json root = Json::parse(text.begin(), text.end(), nullptr, false);
    if (root.is_discarded()) {
        outError = "invalid_json";
        return false;
    }

    if (root.is_object()) {
        if (root.contains("entries") && root["entries"].is_array()) {
            outResult.formatLabel = "Tools3000 JSON";
            const auto& arr = root["entries"];
            for (size_t i = 0; i < arr.size(); ++i) {
                const std::string label = "#" + std::to_string(i + 1);
                if (!arr[i].is_object()) {
                    recordSkip(outResult, label, "invalid entry object");
                    continue;
                }
                std::string secret = firstJsonString(arr[i], secretAliases());
                WipeString<char> wipe{secret};
                const std::string title = firstJsonString(arr[i], {"description", "name", "title", "label", "描述", "标题", "名称", "账号用途", "备注"});
                const std::string user = firstJsonString(arr[i], usernameAliases());
                const std::string desc = combineDescription(title, "", user);
                const std::string cat = firstJsonString(arr[i], categoryAliases());
                tryAddCandidate(outResult, label, desc, std::move(secret), cat,
                            jsonFlag(arr[i], {"pinned", "favorite", "置顶"}), jsonFlag(arr[i], {"hidden", "archived", "隐藏"}));
            }
        } else if (root.contains("items") && root["items"].is_array()) {
            outResult.formatLabel = "Bitwarden JSON";
            std::unordered_map<std::string, std::string> folders;
            if (root.contains("folders") && root["folders"].is_array()) {
                for (const auto& f : root["folders"]) {
                    const std::string fid = jsonStringOrEmpty(f, "id");
                    const std::string fname = jsonStringOrEmpty(f, "name");
                    if (!fid.empty() && !fname.empty()) folders[fid] = fname;
                }
            }
            const auto& items = root["items"];
            for (size_t i = 0; i < items.size(); ++i) {
                const std::string label = "#" + std::to_string(i + 1);
                const auto& item = items[i];
                if (!item.is_object() || !item.contains("login") || !item["login"].is_object()) {
                    recordSkip(outResult, label, "not a login entry");
                    continue;
                }
                const auto& login = item["login"];
                std::string secret = jsonStringOrEmpty(login, "password");
                WipeString<char> wipe{secret};
                const std::string name = jsonStringOrEmpty(item, "name");
                const std::string user = jsonStringOrEmpty(login, "username");
                std::string firstUri;
                if (login.contains("uris") && login["uris"].is_array() && !login["uris"].empty()) {
                    firstUri = jsonStringOrEmpty(login["uris"][0], "uri");
                }
                const std::string desc = combineDescription(name, firstUri, user);
                const std::string folderId = jsonStringOrEmpty(item, "folderId");
                std::string cat;
                if (auto it = folders.find(folderId); it != folders.end()) cat = it->second;
                tryAddCandidate(outResult, label, desc, std::move(secret), cat,
                            jsonFlag(item, {"pinned", "favorite", "置顶"}), jsonFlag(item, {"hidden", "archived", "隐藏"}));
            }
        } else {
            outError = "unsupported_json_schema";
            return false;
        }
    } else if (root.is_array()) {
        outResult.formatLabel = "JSON Array";
        for (size_t i = 0; i < root.size(); ++i) {
            const std::string label = "#" + std::to_string(i + 1);
            if (!root[i].is_object()) {
                recordSkip(outResult, label, "invalid entry object");
                continue;
            }
            std::string secret = firstJsonString(root[i], secretAliases());
            WipeString<char> wipe{secret};
            const std::string title = firstJsonString(root[i], descAliases());
            const std::string user = firstJsonString(root[i], usernameAliases());
            const std::string url = firstJsonString(root[i], urlAliases());
            const std::string desc = combineDescription(title, url, user);
            const std::string cat = firstJsonString(root[i], categoryAliases());
            tryAddCandidate(outResult, label, desc, std::move(secret), cat,
                            jsonFlag(root[i], {"pinned", "favorite", "置顶"}), jsonFlag(root[i], {"hidden", "archived", "隐藏"}));
        }
    } else {
        outError = "invalid_json_root";
        return false;
    }

    if (outResult.entries.empty() && outResult.skippedCount == 0) {
        outError = "empty_import";
        return false;
    }
    return true;
}

std::vector<std::vector<std::string>> parseRfc4180Csv(std::string_view input) {
    std::vector<std::vector<std::string>> rows;
    std::vector<std::string> currentRow;
    std::string field;
    bool inQuotes = false;
    size_t i = 0;
    const size_t len = input.size();
    while (i < len) {
        const char ch = input[i];
        if (inQuotes) {
            if (ch == '"') {
                if (i + 1 < len && input[i + 1] == '"') {
                    field.push_back('"');
                    i += 2;
                } else {
                    inQuotes = false;
                    ++i;
                }
            } else {
                field.push_back(ch);
                ++i;
            }
        } else {
            if (ch == '"') {
                if (field.empty()) inQuotes = true;
                else field.push_back(ch);
                ++i;
            } else if (ch == ',') {
                currentRow.push_back(std::move(field));
                field.clear();
                ++i;
            } else if (ch == '\r') {
                currentRow.push_back(std::move(field));
                field.clear();
                rows.push_back(std::move(currentRow));
                currentRow.clear();
                i += (i + 1 < len && input[i + 1] == '\n') ? 2 : 1;
            } else if (ch == '\n') {
                currentRow.push_back(std::move(field));
                field.clear();
                rows.push_back(std::move(currentRow));
                currentRow.clear();
                ++i;
            } else {
                field.push_back(ch);
                ++i;
            }
        }
    }
    if (!field.empty() || !currentRow.empty()) {
        currentRow.push_back(std::move(field));
        rows.push_back(std::move(currentRow));
    }
    return rows;
}

int findColumnIndex(const std::vector<std::string>& header, const std::vector<std::string_view>& aliases) {
    for (size_t i = 0; i < header.size(); ++i) {
        if (inAliasSet(header[i], aliases)) return static_cast<int>(i);
    }
    return -1;
}

int findExactColumn(const std::vector<std::string>& header, std::string_view target) {
    for (size_t i = 0; i < header.size(); ++i) {
        if (header[i] == target) return static_cast<int>(i);
    }
    return -1;
}

std::string cellAt(const std::vector<std::string>& row, int idx) {
    if (idx < 0 || static_cast<size_t>(idx) >= row.size()) return {};
    return row[static_cast<size_t>(idx)];
}

void wipeCsvRows(std::vector<std::vector<std::string>>& rows) noexcept {
    for (auto& r : rows) {
        for (auto& c : r) {
            if (!c.empty()) SecureZeroMemory(c.data(), c.size());
        }
    }
}

bool parseCsvImport(std::string_view text, PasswordImportParseResult& outResult, std::string& outError) {
    auto allRows = parseRfc4180Csv(text);
    std::vector<std::vector<std::string>> rows;
    rows.reserve(allRows.size());
    for (auto& r : allRows) {
        const bool nonEmpty = std::any_of(r.begin(), r.end(), [](const std::string& c) {
            return c.find_first_not_of(" \t\r\n") != std::string::npos;
        });
        if (nonEmpty) rows.push_back(std::move(r));
    }
    struct WipeRowsGuard {
        std::vector<std::vector<std::string>>& r1;
        std::vector<std::vector<std::string>>& r2;
        ~WipeRowsGuard() { wipeCsvRows(r1); wipeCsvRows(r2); }
    } guard{allRows, rows};

    if (rows.empty()) {
        outError = "empty_csv";
        return false;
    }

    std::vector<std::string> header;
    header.reserve(rows[0].size());
    for (const auto& cell : rows[0]) {
        header.push_back(toLowerAscii(trimAscii(cell)));
    }

    const bool isBitwardenCsv = findExactColumn(header, "login_password") >= 0;
    const bool isChromeEdgeCsv = !isBitwardenCsv &&
                                 findExactColumn(header, "url") >= 0 &&
                                 findExactColumn(header, "password") >= 0;
    const bool hasGenericHeader = findColumnIndex(header, secretAliases()) >= 0;

    if (isBitwardenCsv) {
        outResult.formatLabel = "Bitwarden CSV";
        const int idxFolder = findExactColumn(header, "folder");
        const int idxFavorite = findExactColumn(header, "favorite");
        const int idxName = findExactColumn(header, "name");
        const int idxUser = findExactColumn(header, "login_username");
        const int idxPass = findExactColumn(header, "login_password");
        const int idxUri = findExactColumn(header, "login_uri");
        for (size_t i = 1; i < rows.size(); ++i) {
            std::string secret = cellAt(rows[i], idxPass);
            const std::string desc = combineDescription(
                cellAt(rows[i], idxName),
                cellAt(rows[i], idxUri),
                cellAt(rows[i], idxUser));
            tryAddCandidate(outResult, "Line " + std::to_string(i + 1), desc, std::move(secret), cellAt(rows[i], idxFolder),
                            importFlag(cellAt(rows[i], idxFavorite)));
        }
    } else if (isChromeEdgeCsv) {
        outResult.formatLabel = "Chrome / Edge CSV";
        const int idxName = findExactColumn(header, "name");
        const int idxUrl = findExactColumn(header, "url");
        const int idxUser = findExactColumn(header, "username");
        const int idxPass = findExactColumn(header, "password");
        const int idxCat = findColumnIndex(header, categoryAliases());
        for (size_t i = 1; i < rows.size(); ++i) {
            std::string secret = cellAt(rows[i], idxPass);
            const std::string desc = combineDescription(
                cellAt(rows[i], idxName),
                cellAt(rows[i], idxUrl),
                cellAt(rows[i], idxUser));
            tryAddCandidate(outResult, "Line " + std::to_string(i + 1), desc, std::move(secret), cellAt(rows[i], idxCat));
        }
    } else if (hasGenericHeader) {
        outResult.formatLabel = "Generic CSV";
        const int idxPass = findColumnIndex(header, secretAliases());
        const int idxDesc = findColumnIndex(header, descAliases());
        const int idxPin = findColumnIndex(header, {"pinned", "favorite", "fav", "置顶", "收藏"});
        const int idxHide = findColumnIndex(header, {"hidden", "archived", "隐藏"});
        const int idxUser = findColumnIndex(header, usernameAliases());
        const int idxUrl = findColumnIndex(header, urlAliases());
        const int idxCat = findColumnIndex(header, categoryAliases());
        for (size_t i = 1; i < rows.size(); ++i) {
            std::string secret = cellAt(rows[i], idxPass);
            const std::string desc = combineDescription(
                cellAt(rows[i], idxDesc),
                cellAt(rows[i], idxUrl),
                cellAt(rows[i], idxUser));
            tryAddCandidate(outResult, "Line " + std::to_string(i + 1), desc, std::move(secret), cellAt(rows[i], idxCat),
                            importFlag(cellAt(rows[i], idxPin)), importFlag(cellAt(rows[i], idxHide)));
        }
    } else {
        const size_t colCount = rows[0].size();
        if (colCount != 2 && colCount != 3) {
            outError = "unrecognized_csv_header";
            return false;
        }
        outResult.formatLabel = (colCount == 3) ? "Simple CSV (category,description,password)" : "Simple CSV (description,password)";
        for (size_t i = 0; i < rows.size(); ++i) {
            if (colCount == 3 && rows[i].size() >= 3) {
                std::string secret = rows[i][2];
                tryAddCandidate(outResult, "Line " + std::to_string(i + 1), rows[i][1], std::move(secret), rows[i][0]);
            } else if (colCount == 2 && rows[i].size() >= 2) {
                std::string secret = rows[i][1];
                tryAddCandidate(outResult, "Line " + std::to_string(i + 1), rows[i][0], std::move(secret), "");
            } else {
                recordSkip(outResult, "Line " + std::to_string(i + 1), "missing columns");
            }
        }
    }

    if (outResult.entries.empty() && outResult.skippedCount == 0) {
        outError = "empty_import";
        return false;
    }
    return true;
}

}  // namespace

void PasswordImportParseResult::wipeSecrets() noexcept {
    for (auto& e : entries) {
        if (!e.secret.empty()) {
            SecureZeroMemory(e.secret.data(), e.secret.size());
            e.secret.clear();
        }
    }
    entries.clear();
}

bool parsePasswordImportBytes(
    std::string_view rawBytes,
    std::string_view fileNameUtf8,
    PasswordImportParseResult& outResult,
    std::string& outError) {
    outResult = {};
    outError.clear();
    if (rawBytes.empty()) {
        outError = "empty_file";
        return false;
    }
    if (rawBytes.size() > kMaxPasswordImportBytes) {
        outError = "file_too_large";
        return false;
    }
    if (rawBytes.size() >= 3 &&
        static_cast<unsigned char>(rawBytes[0]) == 0xEF &&
        static_cast<unsigned char>(rawBytes[1]) == 0xBB &&
        static_cast<unsigned char>(rawBytes[2]) == 0xBF) {
        rawBytes.remove_prefix(3);
    }
    size_t firstNonWs = 0;
    while (firstNonWs < rawBytes.size() && std::isspace(static_cast<unsigned char>(rawBytes[firstNonWs]))) {
        ++firstNonWs;
    }
    if (firstNonWs >= rawBytes.size()) {
        outError = "empty_file";
        return false;
    }
    const std::string_view trimmed = rawBytes.substr(firstNonWs);
    const std::string lowerName = toLowerAscii(fileNameUtf8);
    const bool looksJson = trimmed.front() == '{' || trimmed.front() == '[' ||
                           (lowerName.size() >= 5 && lowerName.substr(lowerName.size() - 5) == ".json");
    if (looksJson) {
        return parseJsonImport(trimmed, outResult, outError);
    }
    return parseCsvImport(rawBytes, outResult, outError);
}

bool parsePasswordImportFile(
    const std::filesystem::path& filePath,
    PasswordImportParseResult& outResult,
    std::string& outError) {
    outResult = {};
    outError.clear();
    if (filePath.empty() || common::pathContainsReparsePoint(filePath.wstring())) {
        outError = "unsafe_file_path";
        return false;
    }
    std::error_code ec;
    if (!std::filesystem::is_regular_file(filePath, ec) || ec) {
        outError = "file_not_found";
        return false;
    }
    const auto sz = std::filesystem::file_size(filePath, ec);
    if (ec || sz == 0 || sz > kMaxPasswordImportBytes) {
        outError = (sz > kMaxPasswordImportBytes) ? "file_too_large" : "empty_file";
        return false;
    }
    std::ifstream ifs(filePath, std::ios::binary);
    if (!ifs) {
        outError = "file_open_failed";
        return false;
    }
    std::string buffer(static_cast<size_t>(sz), '\0');
    WipeString<char> wipe{buffer};
    if (!ifs.read(buffer.data(), static_cast<std::streamsize>(sz))) {
        outError = "file_read_failed";
        return false;
    }
    const auto nameUtf8 = filePath.filename().u8string();
    std::string nameStr(reinterpret_cast<const char*>(nameUtf8.data()), nameUtf8.size());
    return parsePasswordImportBytes(buffer, nameStr, outResult, outError);
}

}  // namespace tools3000::clipboard
