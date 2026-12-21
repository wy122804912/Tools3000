#include <gtest/gtest.h>
#include <windows.h>

#include <chrono>
#include <fstream>

#include "clipboard/DriveSync.h"
#include "clipboard/DriveToolbox.h"
#include "core/utils/WinUtils.h"

namespace {
using tools3000::clipboard::drive::Toolbox;
using Json = nlohmann::json;
namespace fs = std::filesystem;

struct DriveToolboxTest : testing::Test {
    fs::path base;
    fs::path a, b;
    void SetUp() override {
        auto dir = fs::temp_directory_path() / ("tools3000-drive-tools-" + std::to_string(GetCurrentProcessId()) + "-" +
                                                std::to_string(GetTickCount64()));
        ASSERT_TRUE(fs::create_directory(dir));
        base = dir;
        a = dir / L"a";
        b = dir / L"b";
    }
    void TearDown() override {
        if (!base.empty() && base.parent_path() == fs::temp_directory_path() &&
            base.filename().string().starts_with("tools3000-drive-tools-")) {
            std::error_code ec;
            fs::remove_all(base, ec);
        }
    }
    static Json seed(const fs::path& root, const std::string& cat, const std::string& tool, const std::string& data) {
        const auto dir = root / L"dev_toolbox" / L"history" / cat;
        fs::create_directories(dir);
        const auto now =
            std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch())
                .count();
        const std::string id(40, 'a'), body(40, 'b');
        const Json record = {{"id", id},
                             {"body", body},
                             {"timestampMs", now},
                             {"pinnedAtMs", now},
                             {"fingerprint", 42},
                             {"sizeBytes", data.size()},
                             {"summary", "sample"},
                             {"remark", "demo"},
                             {"options", {{"tool", tool}}}};
        std::ofstream(dir / (body + ".bin"), std::ios::binary) << data;
        std::ofstream(dir / L"index.json") << Json::array({record}).dump();
        return Toolbox::exportOne(root, cat, id);
    }
};

TEST_F(DriveToolboxTest, WorkerExchangesEncryptedJsonOnlyAndRestarts) {
    namespace drive = tools3000::clipboard::drive;
    auto shared = base / L"shared";
    fs::create_directories(shared);
    seed(a, "json", "Json", "{\"sample\":1}");
    seed(a, "codec", "Text", "not shared");
    auto run = [&](const fs::path& root, bool setup) {
        drive::start(root);
        if (setup) {
            drive::configure({{"folder", tools3000::core::WinUtils::wstringToUtf8(shared.wstring())},
                              {"enabled", true},
                              {"passphrase", "local-test-value"},
                              {"syncJson", true},
                              {"syncText", false},
                              {"syncImages", false}});
        }
        auto result = drive::settings();
        for (int i = 0; i < 200 && result.at("status") == "waiting"; ++i) {
            Sleep(50);
            result = drive::settings();
        }
        drive::stop();
        EXPECT_EQ(result.at("status"), "ok");
    };
    run(a, true);
    run(b, true);
    ASSERT_EQ(Toolbox::index(b, "json").size(), 1u);
    EXPECT_TRUE(Toolbox::index(b, "codec").empty());
    auto data = Toolbox::index(b, "json");
    auto record = Toolbox::exportOne(b, "json", data.at(0).at("id").get<std::string>());
    record["note"] = "from second device";
    record["updatedAt"] = record["updatedAt"].get<int64_t>() + 1;
    ASSERT_TRUE(Toolbox::apply(b, "json", record, false));
    run(b, false);
    run(a, false);
    data = Toolbox::index(a, "json");
    ASSERT_EQ(data.size(), 1u);
    EXPECT_EQ(data.at(0).at("note"), "from second device");
}

TEST_F(DriveToolboxTest, JsonKeepsMetadataDeduplicatesAndRemovesOnlyLocalFiles) {
    auto e = seed(a, "json", "Json", "{\"count\":1}");
    e["record"]["body"] = "../untrusted";
    e["record"]["id"] = "../../untrusted";
    ASSERT_TRUE(Toolbox::apply(b, "json", e, false));
    ASSERT_TRUE(Toolbox::apply(b, "json", e, false));
    auto rows = Toolbox::index(b, "json");
    ASSERT_EQ(rows.size(), 1u);
    EXPECT_EQ(rows[0].at("note"), "demo");
    EXPECT_EQ(rows[0].at("pinned"), true);
    auto id = rows[0].at("id").get<std::string>();
    EXPECT_NE(id, e.at("id").get<std::string>());
    EXPECT_EQ(Toolbox::exportOne(b, "json", id).at("bodyBase64"), e.at("bodyBase64"));
    ASSERT_TRUE(Toolbox::apply(b, "json", {{"contentHash", e.at("contentHash")}}, true));
    EXPECT_TRUE(Toolbox::index(b, "json").empty());
    EXPECT_FALSE(Toolbox::explicitlyDeleted(b, "json", id));
    EXPECT_EQ(Toolbox::index(a, "json").size(), 1u);
}

TEST_F(DriveToolboxTest, ImagePreservesExactBytesAndRejectsInvalidInput) {
    auto e = seed(a, "codec", "Image", std::string("\x89PNG\0\n\xff", 7));
    ASSERT_TRUE(Toolbox::apply(b, "codec", e, false));
    auto rows = Toolbox::index(b, "codec");
    ASSERT_EQ(rows.size(), 1u);
    auto id = rows[0].at("id").get<std::string>();
    EXPECT_EQ(Toolbox::exportOne(b, "codec", id).at("bodyBase64"), e.at("bodyBase64"));
    EXPECT_FALSE(Toolbox::apply(b, "../codec", e, false));
    auto invalid = e;
    invalid["record"]["options"]["tool"] = "Password";
    EXPECT_FALSE(Toolbox::apply(b, "codec", invalid, false));
    invalid = e;
    invalid["bodyBase64"] = "YQ==";
    EXPECT_FALSE(Toolbox::apply(b, "codec", invalid, false));
    EXPECT_EQ(Toolbox::index(b, "codec").size(), 1u);
}

TEST_F(DriveToolboxTest, CurlMatchesByRequestAndStoresUpdatedOfflineSnapshot) {
    const std::string command = "curl https://example.invalid/";
    const std::string prefix = Json({{"command_bytes", command.size()},
                                     {"method", "GET"},
                                     {"host", "example.invalid"},
                                     {"status", 200},
                                     {"elapsed_ms", 1}})
                                   .dump() +
                               "\n" + command + "\n";
    auto first = seed(a, "curl", "Curl", prefix + "original");
    ASSERT_TRUE(Toolbox::apply(b, "curl", first, false));
    auto next = seed(a, "curl", "Curl", prefix + "updated");
    ASSERT_EQ(next.at("contentHash"), first.at("contentHash"));
    ASSERT_TRUE(Toolbox::apply(b, "curl", next, false));
    auto rows = Toolbox::index(b, "curl");
    ASSERT_EQ(rows.size(), 1u);
    EXPECT_EQ(Toolbox::exportOne(b, "curl", rows[0].at("id").get<std::string>()).at("bodyBase64"),
              next.at("bodyBase64"));
}
}  // namespace
