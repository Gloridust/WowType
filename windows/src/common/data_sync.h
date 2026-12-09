#pragma once

// WebDAV 数据同步里和平台无关的部分：同步代理要不要起（剪贴板或 WebDAV 自动同步任一开着）、
// wowtype-sync 的命令行参数、webdav.json 的读/改/状态文字。不依赖 windows.h，Linux 上也能编（windows/test.sh）。
//
// 秘密（WebDAV 密码、同步密钥）永远不放命令行：密码用 --pass-file 指向临时文件，导入密钥用 --import-file；
// 这个头只拼地址、用户名这些不是秘密的参数，地址里的 userinfo 也先去掉。

#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "config.h"

namespace wowtype::datasync {

inline constexpr const char *kStateFile = "webdav.json";
inline constexpr const char *kPassFile = "webdav.pass";
inline constexpr const char *kKeyFile = "webdav.key";
inline constexpr const char *kStatusFile = "webdav-status.json";

/// webdav.json 里的字段（webdav-status 的 JSON 也能用）。没有文件、读不懂时 parsed=false。
struct WebdavState {
    bool parsed = false;
    std::string url;
    std::string username;
    bool autoSync = true;
    bool insecureTls = false;
    bool configured = false;
    bool configuredExplicit = false;
    long long lastAttemptMs = 0;
    long long lastSuccessMs = 0;
    long long nextDueMs = 0;
    int failures = 0;
    std::string lastAction;
    bool lastOk = true;
    std::string lastError;
    std::string lastWarning;
};

/// 代理要不要起：ClipboardSync 开着，或者 webdav.json 里 auto_sync 是 true。
/// 两样都关（或者 webdav.json 根本不在）就不起，也不注册登录启动。
bool dataSyncEnabled(const Config &config, std::string_view webdavState);
bool dataSyncEnabled(bool clipboardSync, bool webdavAutoSync);

/// 只读 webdav.json 里的 auto_sync；文件不在/坏掉算关着（不能因为默认值让每个用户都起后台进程）。
bool webdavAutoSync(std::string_view stateText);

WebdavState parseWebdavState(std::string_view text);

/// 地址、用户名、密码文件、同步密钥都齐了（和 webdav-status 的 configured 一样）。
bool webdavConfigured(const WebdavState &state, bool hasPassword, bool hasKey);

/// `wowtype-sync <action> --state … --data-dir … --conf …`，webdav-set 再带地址、用户名和自签名开关。
/// 密码、同步密钥只能通过 extra 传 `--pass-file` / `--import-file` 指向 0600 临时文件。
std::vector<std::string> buildWebdavCommand(std::string_view helper, std::string_view action,
                                            std::string_view statePath, std::string_view dataDir,
                                            std::string_view configPath, std::string_view url = {},
                                            std::string_view user = {}, bool insecure = false,
                                            std::vector<std::string> extra = {});

/// 自动同步：启动/定时各跑一次；真要不要同步由命令行看 webdav.json 的 next_due_ms 决定。
std::vector<std::string> buildDataSyncCommand(std::string_view helper, bool startup, std::string_view statePath,
                                              std::string_view dataDir, std::string_view configPath);

/// 去掉地址里的 userinfo（user:pass@host）：CLI 会拒绝这种地址，界面也不该显示或传它。
std::string webdavPublicUrl(std::string_view url);

/// wowtype-sync 的最后一行：ok → (true, 其余)；error 说明 → (false, 说明)。
std::pair<bool, std::string> webdavResult(std::string_view output);

/// 密码文件第一行去掉空白以后不是空的（和 core 的 load_pass 一样）。
bool webdavHasPassword(std::string_view passText);

/// 毫秒时间戳 → 本地时间；0/空 → 还没有。
std::string webdavTimeText(long long milliseconds);

/// webdav-status 的 JSON（或者直接读的 webdav.json）→ 一行给人看的状态。
std::string webdavStatusSummary(const WebdavState &state, bool hasPassword, bool hasKey);

/// 改 webdav.json 里的两个开关，不认识的字段（ETag、基线）原样留着。existing 读不懂时返回空串，调用方不能覆盖。
std::string updateWebdavState(std::string_view existing, std::optional<bool> autoSync,
                              std::optional<bool> insecureTls);

} // namespace wowtype::datasync