#include "data_sync.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <ctime>
#include <random>

#include "json.h"

namespace wowtype::datasync {

namespace {

std::string_view trim(std::string_view s) {
    while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r' || s.front() == '\n')) {
        s.remove_prefix(1);
    }
    while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r' || s.back() == '\n')) {
        s.remove_suffix(1);
    }
    return s;
}

bool truthy(const Json *value, bool fallback) {
    return value ? value->truthy() : fallback;
}

long long integer(const Json *value) {
    if (!value || value->kind != Json::Kind::Number || !std::isfinite(value->number)) {
        return 0;
    }
    return static_cast<long long>(value->number);
}

std::string numberText(double value) {
    char buffer[64] = {};
    if (std::isfinite(value) && value == std::floor(value) && std::abs(value) < 9.0e15) {
        std::snprintf(buffer, sizeof buffer, "%.0f", value);
    } else {
        std::snprintf(buffer, sizeof buffer, "%.17g", value);
    }
    return buffer;
}

void writeString(std::string &out, std::string_view value) {
    out += '"';
    for (const unsigned char c : value) {
        switch (c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\b': out += "\\b"; break;
        case '\f': out += "\\f"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (c < 0x20) {
                char escaped[8] = {};
                std::snprintf(escaped, sizeof escaped, "\\u%04x", c);
                out += escaped;
            } else {
                out += static_cast<char>(c);
            }
        }
    }
    out += '"';
}

/// 把 Json 写回文本（对象键有序、两格缩进）：只为了原样保住 webdav.json 里不认识的字段。
void writeJson(std::string &out, const Json &value, int depth) {
    const auto indent = [&](int level) { out.append(static_cast<std::size_t>(level) * 2, ' '); };
    switch (value.kind) {
    case Json::Kind::Null: out += "null"; break;
    case Json::Kind::Bool: out += value.number != 0 ? "true" : "false"; break;
    case Json::Kind::Number: out += numberText(value.number); break;
    case Json::Kind::String: writeString(out, value.text); break;
    case Json::Kind::Array:
        if (value.items.empty()) {
            out += "[]";
            break;
        }
        out += "[\n";
        for (std::size_t i = 0; i < value.items.size(); ++i) {
            indent(depth + 1);
            writeJson(out, value.items[i], depth + 1);
            out += i + 1 == value.items.size() ? "\n" : ",\n";
        }
        indent(depth);
        out += ']';
        break;
    case Json::Kind::Object:
        if (value.fields.empty()) {
            out += "{}";
            break;
        }
        out += "{\n";
        {
            std::size_t i = 0;
            for (const auto &[key, item] : value.fields) {
                indent(depth + 1);
                writeString(out, key);
                out += ": ";
                writeJson(out, item, depth + 1);
                out += ++i == value.fields.size() ? "\n" : ",\n";
            }
        }
        indent(depth);
        out += '}';
        break;
    }
}

std::string randomDeviceID() {
    std::random_device device;
    char buffer[17] = {};
    for (int i = 0; i < 8; ++i) {
        std::snprintf(buffer + i * 2, 3, "%02x", static_cast<unsigned>(device() & 0xFF));
    }
    return buffer;
}

std::string freshState(std::optional<bool> autoSync, std::optional<bool> insecureTls) {
    Json state;
    state.kind = Json::Kind::Object;
    const auto set = [&state](const char *key, Json value) { state.fields[key] = std::move(value); };
    const auto text = [](std::string value) {
        Json json;
        json.kind = Json::Kind::String;
        json.text = std::move(value);
        return json;
    };
    const auto number = [](double value) {
        Json json;
        json.kind = Json::Kind::Number;
        json.number = value;
        return json;
    };
    const auto boolean = [](bool value) {
        Json json;
        json.kind = Json::Kind::Bool;
        json.number = value ? 1 : 0;
        return json;
    };
    set("version", number(1));
    set("url", text(""));
    set("username", text(""));
    set("device_id", text(randomDeviceID()));
    set("device_name", text(""));
    set("auto_sync", boolean(autoSync.value_or(true)));
    set("period_hours", number(12));
    set("next_due_ms", number(0));
    set("last_attempt_ms", number(0));
    set("last_success_ms", number(0));
    set("failures", number(0));
    set("insecure_tls", boolean(insecureTls.value_or(false)));
    Json etags;
    etags.kind = Json::Kind::Object;
    set("etags", std::move(etags));
    Json baseline;
    baseline.kind = Json::Kind::Object;
    set("config_baseline", std::move(baseline));
    Json custom;
    custom.kind = Json::Kind::Array;
    set("custom_baseline", std::move(custom));
    std::string out;
    writeJson(out, state, 0);
    out += '\n';
    return out;
}

} // namespace

bool dataSyncEnabled(bool clipboardSync, bool webdavAutoSync) { return clipboardSync || webdavAutoSync; }

bool webdavAutoSync(std::string_view stateText) {
    // 必须是有效的 JSON 对象，而且明确写了 auto_sync: true。没写这个字段的部分文件不算打开
    // （全新安装没有 webdav.json；默认值不能替用户做决定，免得悄悄起后台进程）。
    Json json;
    if (stateText.empty() || !parseJson(std::string(stateText), json) || json.kind != Json::Kind::Object) {
        return false;
    }
    const Json *value = json.field("auto_sync");
    return value && value->truthy();
}

bool dataSyncEnabled(const Config &config, std::string_view webdavState) {
    return dataSyncEnabled(config.flag("ClipboardSync"), wowtype::datasync::webdavAutoSync(webdavState));
}

WebdavState parseWebdavState(std::string_view text) {
    WebdavState state;
    Json json;
    if (text.empty() || !parseJson(std::string(text), json) || json.kind != Json::Kind::Object) {
        return state;
    }
    state.parsed = true;
    if (const Json *value = json.field("url")) {
        state.url = value->str();
    }
    if (const Json *value = json.field("username")) {
        state.username = value->str();
    }
    state.autoSync = truthy(json.field("auto_sync"), true);
    state.insecureTls = truthy(json.field("insecure_tls"), false);
    if (const Json *value = json.field("configured")) {
        state.configured = value->truthy();
        state.configuredExplicit = true;
    }
    state.lastAttemptMs = integer(json.field("last_attempt_ms"));
    state.lastSuccessMs = integer(json.field("last_success_ms"));
    state.nextDueMs = integer(json.field("next_due_ms"));
    state.failures = static_cast<int>(integer(json.field("failures")));
    if (const Json *last = json.field("last"); last && last->kind == Json::Kind::Object) {
        if (const Json *value = last->field("action")) {
            state.lastAction = value->str();
        }
        state.lastOk = truthy(last->field("ok"), true);
        if (const Json *value = last->field("error")) {
            state.lastError = value->str();
        }
        if (const Json *warnings = last->field("warnings"); warnings && !warnings->items.empty()) {
            state.lastWarning = warnings->items.front().str();
        }
    }
    return state;
}

bool webdavConfigured(const WebdavState &state, bool hasPassword, bool hasKey) {
    if (state.configuredExplicit) {
        return state.configured;
    }
    return !trim(state.url).empty() && !state.username.empty() && hasPassword && hasKey;
}

std::vector<std::string> buildWebdavCommand(std::string_view helper, std::string_view action,
                                            std::string_view statePath, std::string_view dataDir,
                                            std::string_view configPath, std::string_view url,
                                            std::string_view user, bool insecure,
                                            std::vector<std::string> extra) {
    std::vector<std::string> args = {std::string(helper), std::string(action), "--state", std::string(statePath),
                                     "--data-dir",    std::string(dataDir),   "--conf",  std::string(configPath)};
    if (action == "webdav-set") {
        const std::string cleanUrl = webdavPublicUrl(url);
        const std::string_view cleanUser = trim(user);
        if (!cleanUrl.empty()) {
            args.push_back("--url");
            args.push_back(cleanUrl);
        }
        if (!cleanUser.empty()) {
            args.push_back("--user");
            args.push_back(std::string(cleanUser));
        }
        if (insecure) {
            args.push_back("--insecure");
        }
    }
    for (auto &arg : extra) {
        args.push_back(std::move(arg));
    }
    return args;
}

std::vector<std::string> buildDataSyncCommand(std::string_view helper, bool startup, std::string_view statePath,
                                              std::string_view dataDir, std::string_view configPath) {
    return {std::string(helper), "webdav-dict-sync", startup ? "--startup" : "--periodic",
            "--state",           std::string(statePath), "--data-dir", std::string(dataDir),
            "--conf",            std::string(configPath)};
}

std::string webdavPublicUrl(std::string_view url) {
    const std::string text(trim(url));
    const std::size_t schemeEnd = text.find("://");
    if (schemeEnd == std::string::npos) {
        return text;
    }
    const std::string_view rest(text.data() + schemeEnd + 3, text.size() - schemeEnd - 3);
    std::size_t authorityEnd = rest.size();
    for (const char c : {'/', '?', '#'}) {
        if (const std::size_t at = rest.find(c); at != std::string_view::npos) {
            authorityEnd = std::min(authorityEnd, at);
        }
    }
    const std::string_view authority = rest.substr(0, authorityEnd);
    const std::string_view tail = rest.substr(authorityEnd);
    const std::size_t at = authority.rfind('@');
    if (at == std::string_view::npos) {
        return text;
    }
    return text.substr(0, schemeEnd + 3) + std::string(authority.substr(at + 1)) + std::string(tail);
}

std::pair<bool, std::string> webdavResult(std::string_view output) {
    std::string last;
    std::size_t start = 0;
    while (start <= output.size()) {
        const std::size_t end = output.find_first_of("\r\n", start);
        const std::string_view line =
            trim(output.substr(start, end == std::string_view::npos ? std::string_view::npos : end - start));
        if (!line.empty()) {
            last = line;
        }
        if (end == std::string_view::npos) {
            break;
        }
        start = end + 1;
    }
    if (last.empty()) {
        return {false, "同步工具没有回话"};
    }
    const std::size_t space = last.find(' ');
    const std::string word = last.substr(0, space);
    const std::string rest =
        space == std::string::npos ? std::string() : std::string(trim(last.substr(space + 1)));
    if (word == "ok") {
        return {true, rest};
    }
    if (word == "error") {
        return {false, rest.empty() ? "同步工具报错" : rest};
    }
    return {false, last};
}

bool webdavHasPassword(std::string_view passText) {
    const std::size_t end = passText.find_first_of("\r\n");
    return !trim(passText.substr(0, end == std::string_view::npos ? passText.size() : end)).empty();
}

std::string webdavTimeText(long long milliseconds) {
    if (milliseconds <= 0) {
        return "还没有";
    }
    const std::time_t seconds = static_cast<std::time_t>(milliseconds / 1000);
    std::tm local{};
#if defined(_WIN32)
    if (localtime_s(&local, &seconds) != 0) {
        return "时间不对";
    }
#else
    if (!localtime_r(&seconds, &local)) {
        return "时间不对";
    }
#endif
    char buffer[32] = {};
    if (!std::strftime(buffer, sizeof buffer, "%Y-%m-%d %H:%M", &local)) {
        return "时间不对";
    }
    return buffer;
}

std::string webdavStatusSummary(const WebdavState &state, bool hasPassword, bool hasKey) {
    std::vector<std::string> parts;
    parts.push_back(webdavConfigured(state, hasPassword, hasKey)
                        ? "WebDAV 和同步密钥都已配置"
                        : "还没有配置好：检查 WebDAV 地址、用户名、密码和同步密钥");
    parts.push_back("上次同步：" + webdavTimeText(state.lastSuccessMs));
    if (state.autoSync) {
        parts.push_back("下次自动同步：" + (state.nextDueMs > 0 ? webdavTimeText(state.nextDueMs) : "启动时"));
    } else {
        parts.push_back("自动同步关着");
    }
    if (state.failures > 0) {
        parts.push_back("连续失败 " + std::to_string(state.failures) + " 次");
    }
    if (!state.lastAction.empty()) {
        std::string action = "同步";
        if (state.lastAction == "dict_sync") {
            action = "同步词库";
        } else if (state.lastAction == "config_up") {
            action = "上传配置";
        } else if (state.lastAction == "config_down") {
            action = "下载配置";
        } else if (state.lastAction == "compact") {
            action = "整理云端数据";
        }
        if (!state.lastOk && !state.lastError.empty()) {
            parts.push_back("最近一次" + action + "出错：" + state.lastError);
        }
        if (!state.lastWarning.empty()) {
            parts.push_back(action + "提示：" + state.lastWarning);
        }
    }
    std::string out;
    for (const auto &part : parts) {
        out += (out.empty() ? "" : "；") + part;
    }
    return out;
}

std::string updateWebdavState(std::string_view existing, std::optional<bool> autoSync,
                              std::optional<bool> insecureTls) {
    if (trim(existing).empty()) {
        return freshState(autoSync, insecureTls);
    }
    Json state;
    if (!parseJson(std::string(existing), state) || state.kind != Json::Kind::Object) {
        return {};
    }
    const auto boolean = [](bool value) {
        Json json;
        json.kind = Json::Kind::Bool;
        json.number = value ? 1 : 0;
        return json;
    };
    if (autoSync) {
        state.fields["auto_sync"] = boolean(*autoSync);
    }
    if (insecureTls) {
        state.fields["insecure_tls"] = boolean(*insecureTls);
    }
    const Json *device = state.field("device_id");
    if (!device || device->str().empty()) {
        Json id;
        id.kind = Json::Kind::String;
        id.text = randomDeviceID();
        state.fields["device_id"] = std::move(id);
    }
    std::string out;
    writeJson(out, state, 0);
    out += '\n';
    return out;
}

} // namespace wowtype::datasync