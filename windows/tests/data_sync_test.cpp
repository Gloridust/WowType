// WebDAV 数据同步里和平台无关的部分：代理启动条件、命令行参数、webdav.json 的读改和状态文字。
// windows/test.sh 在 Linux 上编这个（和 windows/tests/composer_test.cpp 一样），不依赖 windows.h。

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

#include "config.h"
#include "data_sync.h"

using namespace wowtype;
using namespace wowtype::datasync;

namespace {

void check(bool ok, const char *what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL %s\n", what);
        std::exit(1);
    }
}

bool contains(const std::vector<std::string> &args, const std::string &value) {
    return std::find(args.begin(), args.end(), value) != args.end();
}

bool joinedHas(const std::vector<std::string> &args, const std::string &needle) {
    std::string joined;
    for (const auto &arg : args) {
        joined += arg + " ";
    }
    return joined.find(needle) != std::string::npos;
}

void configContract() {
    const Config config;
    // WebDAV 的设置存在 webdav.json，不往 wowtype.conf 里加键：契约和设置项表都不用动。
    check(config.value("ClipboardSync") == "False", "ClipboardSync default");
    check(config.value("WebDavUrl").empty(), "WebDavUrl is not a wowtype.conf key");
    check(config.value("WebDavAutoSync").empty(), "WebDavAutoSync is not a wowtype.conf key");
    for (const auto &def : settingDefs()) {
        const std::string key = def.key;
        check(key.rfind("WebDav", 0) != 0 && key.rfind("AutoSync", 0) != 0,
              "webdav settings stay out of the config contract");
    }
}

void agentStartCondition() {
    Config config;
    config.setValue("ClipboardSync", "False");
    check(!dataSyncEnabled(config, ""), "no config, no agent");
    check(!dataSyncEnabled(config, "{}"), "partial state without auto_sync is off");
    check(!dataSyncEnabled(config, R"({"version":1})"), "auto_sync missing is off");
    check(!dataSyncEnabled(config, R"({"auto_sync":false})"), "auto sync off, clipboard off");
    check(dataSyncEnabled(config, R"({"auto_sync":true})"), "auto sync on starts the agent");
    check(dataSyncEnabled(config, R"({"version":1,"auto_sync":true,"last_success_ms":1})"),
          "auto sync in a full state file");
    // 坏掉的状态文件不能算开着（默认值不能把每个用户都拉起来）。
    check(!dataSyncEnabled(config, "{"), "broken state with clipboard off");
    config.setValue("ClipboardSync", "True");
    check(dataSyncEnabled(config, R"({"auto_sync":false})"), "clipboard alone starts the agent");
    check(dataSyncEnabled(config, ""), "clipboard alone without a state file");
    check(dataSyncEnabled(true, false), "pure helper: clipboard");
    check(dataSyncEnabled(false, true), "pure helper: auto sync");
    check(!dataSyncEnabled(false, false), "pure helper: both off");
}

void dataSyncCommand() {
    const auto args = buildDataSyncCommand("C:\\WowType\\wowtype-sync.exe", false, "C:\\state.json",
                                           "C:\\data", "C:\\data\\wowtype.conf");
    check(args.size() >= 2, "data sync command size");
    check(args[0] == "C:\\WowType\\wowtype-sync.exe", "helper is the same directory executable");
    check(args[1] == "webdav-dict-sync", "action");
    check(contains(args, "--periodic"), "periodic flag");
    check(!contains(args, "--startup"), "not startup");
    check(args[args.size() - 6] == "--state" && args[args.size() - 4] == "--data-dir" &&
              args[args.size() - 2] == "--conf",
          "state/data/conf flags");
    check(!contains(args, "--pass-file") && !contains(args, "--import-file"), "no secret flags");
    const auto startup = buildDataSyncCommand("wowtype-sync", true, "s", "d", "c");
    check(contains(startup, "--startup") && !contains(startup, "--periodic"), "startup flag");
}

void webdavCommand() {
    const auto args = buildWebdavCommand("wowtype-sync", "webdav-dict-sync", "state", "data", "conf");
    check(args[1] == "webdav-dict-sync" && contains(args, "--state") && contains(args, "--data-dir") &&
              contains(args, "--conf"),
          "base args");
    check(!contains(args, "--pass-file") && !contains(args, "--import-file"), "no secrets by default");
    const auto set = buildWebdavCommand("wowtype-sync", "webdav-set", "state", "data", "conf",
                                        " https://user:secret@dav.example/dav/ ", " me ", true,
                                        {"--pass-file", "temp.pass"});
    check(contains(set, "https://dav.example/dav/"), "userinfo stripped from --url");
    check(!joinedHas(set, "secret") && !joinedHas(set, "user:"), "password never in argv");
    check(contains(set, "me") && contains(set, "--insecure"), "user and insecure");
    check(contains(set, "--pass-file") && contains(set, "temp.pass"), "pass file only when caller asks");
    check(webdavPublicUrl("https://dav.example/dav/") == "https://dav.example/dav/", "public url unchanged");
    check(webdavPublicUrl("https://user:secret@dav.example/dav/") == "https://dav.example/dav/",
          "public url strips userinfo");
    check(webdavPublicUrl("http://host:8080/x") == "http://host:8080/x", "public url with port");
}

void resultsAndState() {
    check(webdavResult("ok\n") == std::make_pair(true, std::string()), "ok result");
    check(webdavResult("error 连不上\n") == std::make_pair(false, std::string("连不上")), "error result");
    check(webdavResult("") == std::make_pair(false, std::string("同步工具没有回话")), "empty result");
    check(webdavHasPassword("  \n") == false, "blank pass is missing");
    check(webdavHasPassword(" p \n") == true, "pass present");

    const std::string existing =
        R"({"version":1,"url":"https://dav.example/","username":"me","auto_sync":true,)"
        R"("insecure_tls":false,"last_success_ms":1700000000000,"next_due_ms":123,"failures":2,)"
        R"("etags":{"wowtype-sync/v1/dict/master.wts":"W/\"x\""},)"
        R"("config_baseline":{"PageSize":"9"},"custom_baseline":[]})";
    const std::string updated = updateWebdavState(existing, false, true);
    check(!updated.empty(), "state update works");
    const WebdavState state = parseWebdavState(updated);
    check(state.parsed && !state.autoSync && state.insecureTls, "toggles updated");
    check(state.url == "https://dav.example/" && state.username == "me", "url/user kept");
    check(state.lastSuccessMs == 1700000000000LL && state.nextDueMs == 123, "timestamps kept");
    check(state.failures == 2, "failures kept");
    check(updated.find("master.wts") != std::string::npos, "unknown etag kept");
    check(updated.find("config_baseline") != std::string::npos, "baseline kept");
    check(updateWebdavState("{", false, false).empty(), "broken state is not overwritten");
    const std::string fresh = updateWebdavState("", true, false);
    const WebdavState freshState = parseWebdavState(fresh);
    check(freshState.parsed && freshState.autoSync && !freshState.insecureTls, "fresh state");
    check(fresh.find("\"device_id\": \"") != std::string::npos, "fresh state has a device id");

    check(webdavTimeText(0) == "还没有", "zero time");
    const std::string summary =
        webdavStatusSummary(parseWebdavState(R"({"configured":false,"auto_sync":false})"), false, false);
    check(summary.find("还没有配置好") != std::string::npos, "summary unconfigured");
    check(summary.find("自动同步关着") != std::string::npos, "summary auto off");
    const std::string configured =
        webdavStatusSummary(parseWebdavState(R"({"url":"https://x/","username":"me","configured":true,)"
                                             R"("last_success_ms":0,"auto_sync":true,"next_due_ms":0})"),
                            true, true);
    check(configured.find("都已配置") != std::string::npos && configured.find("启动时") != std::string::npos,
          "summary configured");
}

} // namespace

int main() {
    configContract();
    agentStartCondition();
    dataSyncCommand();
    webdavCommand();
    resultsAndState();
    std::puts("data sync self-test ok");
    return 0;
}