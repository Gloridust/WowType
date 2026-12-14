// WowType 设置（wowtype-settings.exe）：和输入法分开的进程（输入法装在别人的进程里，不在那里开窗口）。
//
// 页面照 Linux 设置界面、macOS 设置窗口分：常规、候选、输入、模糊音、标点与表情、语音、翻译。控件按 common/config 的
// 设置项表生成（开关是勾选框、枚举是下拉框、数字和字符串是输入框），所以 spec/config.json 里 Windows 认的项这里都能改。
// 保存时只写改过的键（Config::merged：窗口开着时别处改了文件，别处改的留着），注释、不认识的键原样留着，
// 输入法下一次按键时自己重新读。互译的 API Key 存在同一个目录的 translate.key，不写进 wowtype.conf。
// 窗口的主题（跟随系统 / 浅色 / 深色）和强调色是「常规」页的 SettingsTheme、SettingsAccent，选了马上换（applyLook），
// 和 Linux、macOS 的设置窗口一样；颜色表在 common/look.h。

#include <windows.h>

#include <bcrypt.h>

#include <commctrl.h>
#include <commdlg.h>
#include <dwmapi.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <uxtheme.h>
#include <wrl/client.h>

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <wchar.h>
#include <fstream>
#include <functional>
#include <initializer_list>
#include <iterator>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

#include "app_update.h"
#include "config.h"
#include "custom_words.h"
#include "data_sync.h"
#include "json.h"
#include "look.h"
#include "stats_view.h"
#include "translate_engine.h"
#include "utf.h"
#include "wowtype_core.h"
#include "../win/updater.h"

#pragma comment(linker, "\"/manifestdependency:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'\"")

using namespace wowtype;

// 跨设备复制粘贴的后台进程（wowtype-settings.exe --sync-agent），定义在文件后面
void setSyncAgent(bool enabled);
void closeSyncAgent();
int runSyncAgent(HINSTANCE instance);

namespace {

constexpr wchar_t kClassName[] = L"WowTypeSettingsWindow";
/// 剪贴板写入定义在文件后面的跨设备复制粘贴里；「同步」页的「复制」密钥也用它。
bool writeClipboardText(HWND owner, const std::string &text);
constexpr int kIdTabs = 100;
constexpr int kIdSave = 101;
constexpr int kIdClose = 102;
constexpr int kIdCustom = 103;
constexpr int kIdDataDir = 104;
constexpr int kIdApiKey = 105;
constexpr int kIdWordList = 106;
constexpr int kIdWord = 107;
constexpr int kIdCode = 108;
constexpr int kIdWordAdd = 109;
constexpr int kIdWordRemove = 110;
constexpr int kIdWordImport = 111;
constexpr int kIdNnlm = 112;
constexpr int kIdVoiceModel = 113;
constexpr int kIdStatsText = 114;
constexpr int kIdStatsRefresh = 115;
constexpr int kIdStatsClear = 116;
constexpr int kIdDiagnostics = 117;
constexpr int kIdVoiceDownload = 118;
constexpr UINT kMessageVoiceDone = WM_APP + 1;

// 离线语音包（微信输入法资源 CDN，和 voice/src/wtlocal/pack.rs、Linux 设置界面的一样；windows/test.sh 核对）。
// 模型是腾讯的，不随安装包分发，用户自己点下载
constexpr wchar_t kVoicePackUrl[] =
    L"https://download.z.weixin.qq.com/publish_words/v1/ime_asr_decoder_model/20260710220526250_ime_asr_decoder_model.apk";
constexpr unsigned long long kVoicePackSize = 102920639ULL;
constexpr char kVoicePackMd5[] = "28386481eb94ff73b28ee3949c0cf690";

constexpr int kIdLocalModel = 119;
constexpr int kIdUpdateCheck = 120;
constexpr int kIdUpdateInstall = 121;
constexpr UINT kMessageUpdateChecked = WM_APP + 4;
constexpr UINT kMessageUpdateDownloaded = WM_APP + 5;
constexpr UINT kMessageStartUpdate = WM_APP + 6;
constexpr UINT kMessageLocalDone = WM_APP + 2;
// 「翻译」页的「翻译引擎」和它下面哔哩哔哩、自定义的几个控件（translate_engine.h）
constexpr int kIdEngine = 122;
constexpr int kIdBiliModel = 123;
constexpr int kIdBiliTest = 124;
constexpr int kIdCustomUrl = 125;
constexpr int kIdCustomModel = 126;
constexpr int kIdCustomTest = 127;
constexpr UINT_PTR kTimerTranslateTest = 1;
// 跨设备复制粘贴（docs/SYNC.md）
constexpr int kIdSyncHost = 128;
constexpr int kIdSyncCode = 129;
constexpr int kIdSyncJoin = 130;
constexpr int kIdSyncUnpair = 131;
constexpr int kIdSyncToken = 132;
constexpr int kIdSyncPing = 133;
constexpr int kIdDevlogExport = 134;
constexpr int kIdDevlogClear = 135;
// WebDAV 数据同步（「同步」页，调同目录的 wowtype-sync.exe）
constexpr int kIdWebdavUrl = 136;
constexpr int kIdWebdavUser = 137;
constexpr int kIdWebdavPass = 138;
constexpr int kIdWebdavSave = 139;
constexpr int kIdWebdavTest = 140;
constexpr int kIdWebdavInsecure = 141;
constexpr int kIdWebdavKeyShow = 142;
constexpr int kIdWebdavKeyCopy = 143;
constexpr int kIdWebdavKeyGenerate = 144;
constexpr int kIdWebdavKeyImport = 145;
constexpr int kIdWebdavKeyInput = 146;
constexpr int kIdWebdavKeyImportConfirm = 147;
constexpr int kIdWebdavDict = 148;
constexpr int kIdWebdavCompact = 149;
constexpr int kIdWebdavConfigUp = 150;
constexpr int kIdWebdavConfigDown = 151;
constexpr int kIdWebdavAutoSync = 152;
/// 勾上「开发者模式」时问一句（三端一样，Linux 是 DEVLOG_WARNING）。
constexpr wchar_t kDeveloperWarning[] =
    L"打开以后，WowType 会把你打的字明文记在这台电脑上：每次上屏的拼音、光标前的几个字、当时的候选、"
    L"选了第几个，还有在哪个应用里打的。\n\n"
    L"密码框里的不记；但终端里的密码提示这类没有标成密码框的地方，在中文模式下打的密码会被记下来。\n\n"
    L"记录只存在本机（数据目录的 devlog.jsonl），不上传，「复制诊断信息」也不带它。调试完请关掉，并清空记录。\n\n"
    L"点「确定」以后再点「保存」才开始记。";
constexpr UINT_PTR kTimerSyncPair = 2;
constexpr UINT kMessageSyncPing = WM_APP + 7;
/// 数据同步的定时器：只有单例代理 --sync-agent 用（TSF 的每个应用进程不各起一份）。
constexpr UINT_PTR kTimerDataSync = 3;
constexpr UINT kDataSyncIntervalMs = 30 * 60 * 1000;
/// 「同步」页后台跑完一条 wowtype-sync。
constexpr UINT kMessageWebdavDone = WM_APP + 8;
constexpr wchar_t kSyncAgentClass[] = L"WowTypeSyncAgent";
constexpr wchar_t kSyncRunValue[] = L"WowTypeSync";
constexpr wchar_t kRunKey[] = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
constexpr ULONGLONG kTranslateTestTimeoutMs = 45000;
constexpr UINT kMessageProgress = WM_APP + 3;

// 本地翻译模型（腾讯混元 Hy-MT3 1.8B，GGUF，Apache-2.0）和 llama.cpp 的 Windows 包：和 Linux 设置界面
// （settings/wowtype-config 的 LOCAL_MODEL_*、LLAMA_BUILD）、macOS 的 LocalModel.swift 同一个模型、同一个
// llama.cpp 构建（windows/test.sh 核对）
constexpr char kLocalModelFile[] = "Hy-MT3-1.8B-Q4_K_M.gguf";
constexpr wchar_t kLocalModelUrl[] =
    L"https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF/resolve/main/Hy-MT3-1.8B-Q4_K_M.gguf";
constexpr char kLocalModelSha256[] = "bae6e591103654ff43ef0de7d1492f6e6df1f955505f6bb2cc52e86fc399a942";
// 上一代的默认模型（HY-MT 1.5 1.8B）：升级前下载过的照旧能用（核心 llama::LEGACY_MODEL_FILE 认它），
// 再点下载会下新的，下好以后删掉它（和 Linux 设置的 LEGACY_MODEL_FILE 一样）
constexpr wchar_t kLegacyModelFile[] = L"HY-MT1.5-1.8B-Q4_K_M.gguf";
constexpr char kLlamaBuild[] = "b12110";
#if defined(_M_ARM64)
constexpr wchar_t kLlamaUrl[] = L"https://github.com/ggml-org/llama.cpp/releases/download/b12110/llama-b12110-bin-win-cpu-arm64.zip";
constexpr char kLlamaSha256[] = "f8d20fb07d0b499988ced8963afcd5ded2d2cdd9983b757fbc7e51c4abd722e8";
#else
constexpr wchar_t kLlamaUrl[] = L"https://github.com/ggml-org/llama.cpp/releases/download/b12110/llama-b12110-bin-win-cpu-x64.zip";
constexpr char kLlamaSha256[] = "98901e327c252875accaf2d1bf364e10e868843b0b63468baad1aa945cdc5da2";
#endif

#ifndef WOWTYPE_VERSION
#define WOWTYPE_VERSION "dev"
#endif
using namespace wowtype;
constexpr int kIdFirstSetting = 1000;

std::wstring widen(const std::string &s) {
    const std::u16string u = utf8To16(s);
    return std::wstring(u.begin(), u.end());
}

std::string narrow(const std::wstring &s) { return utf16To8(std::u16string(s.begin(), s.end())); }

struct Page {
    const wchar_t *title;
    std::vector<const char *> keys;
};

const std::vector<Page> &pages() {
    static const std::vector<Page> p = {
        {L"常规", {"InputScheme", "ShuangpinScheme", "ShuangpinShowKeys", "ShuangpinAbbrev", "WubiAutoCommit", "WubiHint",
                   // 默认状态（和 Linux、macOS 设置一样，#254）：换窗口时的中 / 英、全角还是半角标点
                   "WindowMode", "PunctuationStyle", "InitialMode", "ShiftToggle", "ToggleKey", "Traditional",
                   "Lexicon", "TypingStats", "SettingsTheme", "SettingsAccent"}},
        {L"候选", {"CandidateLayout", "PageSize", "CandidateFontSize", "ArrowKeys", "PageKeysMinusEqual",
                   "PageKeysBracket", "PageKeysCommaPeriod", "PageKeysTab", "SelectKeys", "PickChar", "Association"}},
        {L"输入", {"TypoCorrection", "RareExtChars", "InlineSpaceSeparator", "DateTime", "Calculator", "AutoSpace", "AutoSpaceLetters",
                   "AutoSpaceDigits", "EmojiSuggest",
                   // 开发者模式排在最后：勾上要先确认，下面是导出、清空打字记录的两个按钮（docs/DEVLOG.md）
                   "DeveloperMode"}},
        {L"模糊音", {"Fuzzy", "FuzzyZh", "FuzzyCh", "FuzzySh", "FuzzyNL", "FuzzyFH", "FuzzyRL", "FuzzyAn", "FuzzyEn",
                     "FuzzyIn", "FuzzyIan", "FuzzyUan", "FuzzyUn", "FuzzyAnAi", "FuzzyHuangWang", "FuzzyUnIong",
                     "FuzzyEngOng"}},
        {L"标点与表情", {"AutoPairPunct", "EmojiKey", "Toolbar", "ClipboardHistory"}},
        // 配对、访问口令、测试中转服务在这一页下面（refreshSync）
        {L"跨设备", {"ClipboardSync", "ClipboardSyncLan", "ClipboardSyncRelayUrl", "ClipboardSyncDeviceName"}},
        {L"语音", {"Voice", "VoiceKey", "VoiceSilenceTimeout", "VoiceCopy"}},
        // TranslateLocal、TranslateBaseUrl、TranslateModel 不单独列：「翻译引擎」下拉框和它下面的框写它们
        // （translate::EngineChoice，和 Linux、macOS 一样）。本地模型的三项只在选了本地翻译时出现（isLocalTranslateKey）
        {L"翻译", {"Translate", "TranslateOneShot", "TranslateModeKey", "TranslateTarget", "TranslateFormal", "TranslateLocalModel",
                   "TranslateLlamaServer", "TranslateIdleMinutes"}},
    };
    return p;
}

/// 设置项的名字（和 Linux 设置界面、macOS 设置窗口的叫法一样）。
const std::map<std::string, std::wstring> &labels() {
    static const std::map<std::string, std::wstring> l = {
        {"InputScheme", L"输入方案"},
        {"ShuangpinScheme", L"双拼方案"},
        {"ShuangpinShowKeys", L"双拼编辑区显示打的键（不翻成全拼）"},
        {"ShuangpinAbbrev", L"双拼简拼（只打声母，sm 出「什么」）"},
        {"WubiAutoCommit", L"五笔四码唯一时自动上屏"},
        {"WubiHint", L"五笔候选后面显示还要打的码"},
        {"WindowMode", L"默认中/英文（换到新窗口、新应用时）"},
        {"InitialMode", L"切到 WowType 时"},
        {"ShiftToggle", L"单按 Shift 切换中 / 英"},
        {"ToggleKey", L"另设切换中 / 英的快捷键"},
        {"Traditional", L"输出繁体字"},
        {"Lexicon", L"词库文件（留空用自带的）"},
        {"TypingStats", L"打字统计（只在本机记计数，不记内容）"},
        {"DeveloperMode", L"开发者模式（把打的字、候选和选了第几个明文记在本机，调试用）"},
        // 主题、强调色两个下拉框排在同一行（layout），强调色那一行不另写名字
        {"SettingsTheme", L"设置窗口的主题、强调色"},
        {"CandidateLayout", L"候选排列"},
        {"PageSize", L"每页候选个数（3–9）"},
        {"CandidateFontSize", L"候选字号（10–40）"},
        {"ArrowKeys", L"打字途中方向键"},
        {"PageKeysMinusEqual", L"- = 翻页"},
        {"PageKeysBracket", L"[ ] 翻页"},
        {"PageKeysCommaPeriod", L", . 翻页"},
        {"PageKeysTab", L"Tab、Shift+Tab 翻页"},
        {"SelectKeys", L"分号、引号选第 2、3 个"},
        {"PickChar", L"以词定字（[ ] 取首字、末字）"},
        {"Association", L"上屏以后的联想"},
        {"TypoCorrection", L"按错键纠错"},
        {"RareExtChars", L"出生僻字（CJK 扩展区）"},
        {"InlineSpaceSeparator", L"输入框里的拼音用空格分音节（不用 '）"},
        {"DateTime", L"日期时间候选（riqi、shijian）"},
        {"Calculator", L"V 模式计算器"},
        {"AutoSpace", L"中英文之间自动加空格"},
        {"AutoSpaceLetters", L"　汉字和字母之间"},
        {"AutoSpaceDigits", L"　汉字和数字之间"},
        {"EmojiSuggest", L"打字时推荐 emoji"},
        {"Fuzzy", L"打开模糊音"},
        {"FuzzyZh", L"z = zh"},
        {"FuzzyCh", L"c = ch"},
        {"FuzzySh", L"s = sh"},
        {"FuzzyNL", L"n = l"},
        {"FuzzyFH", L"f = h"},
        {"FuzzyRL", L"r = l"},
        {"FuzzyAn", L"an = ang"},
        {"FuzzyEn", L"en = eng"},
        {"FuzzyIn", L"in = ing"},
        {"FuzzyIan", L"ian = iang"},
        {"FuzzyUan", L"uan = uang"},
        {"FuzzyUn", L"un = ong"},
        {"FuzzyAnAi", L"an = ai"},
        {"FuzzyHuangWang", L"huang = wang"},
        {"FuzzyUnIong", L"un = iong"},
        {"FuzzyEngOng", L"eng = ong"},
        {"PunctuationStyle", L"默认全角/半角"},
        {"AutoPairPunct", L"中文标点自动配对"},
        {"EmojiKey", L"表情面板快捷键"},
        {"Toolbar", L"v + 空格打开工具栏"},
        {"ClipboardHistory", L"记剪贴板历史（只在内存里）"},
        {"ClipboardSync", L"跨设备复制粘贴（一台电脑上复制，另一台上直接粘贴）"},
        {"ClipboardSyncLan", L"同一个局域网里直接传"},
        {"ClipboardSyncRelayUrl", L"中转服务地址（https://…，不用就留空）"},
        {"ClipboardSyncDeviceName", L"这台设备的名字（留空用电脑名）"},
        {"Voice", L"语音输入"},
        {"VoiceKey", L"语音键（Alt_R、Control_R、F8……）"},
        {"VoiceSilenceTimeout", widen(kVoiceSilenceTitle)},
        {"VoiceCopy", L"识别结果也复制到剪贴板"},
        {"Translate", L"互译（Shift 在中 → 英 → 译之间切）"},
        {"TranslateOneShot", L"双击 Shift 单次互译（单按 Shift 只切中英，翻完一句自动回来）"},
        {"TranslateModeKey", L"进出「译」的快捷键"},
        {"TranslateTarget", L"译成"},
        {"TranslateLocalModel", L"本地模型文件（留空用数据目录里的）"},
        {"TranslateLlamaServer", L"llama-server（留空自己找）"},
        {"TranslateIdleMinutes", L"本地模型闲置几分钟后释放（0 不释放）"},
        {"TranslateFormal", L"译文用正式语气"},
    };
    return l;
}

/// 枚举值的叫法；没列的照原样显示。
std::wstring valueName(const std::string &key, const std::string &value) {
    // 设置窗口的主题、强调色：名字在 look.h（和 Linux、macOS 对照同一份规格）
    if (key == "SettingsTheme") {
        for (const auto &t : look::themes()) {
            if (value == t.value) {
                return widen(t.name);
            }
        }
    }
    if (key == "SettingsAccent") {
        return widen(look::accent(value).name);
    }
    static const std::map<std::string, std::wstring> names = {
        {"InputScheme/Quanpin", L"拼音输入"},     {"InputScheme/Shuangpin", L"双拼输入"},
        {"InputScheme/Wubi86", L"五笔输入"},      {"ShuangpinScheme/Ziranma", L"自然码"},
        {"ShuangpinScheme/Xiaohe", L"小鹤双拼"},  {"ShuangpinScheme/Microsoft", L"微软双拼"},
        {"ShuangpinScheme/Sogou", L"搜狗双拼"},   {"ShuangpinScheme/ABC", L"智能 ABC"},
        {"ShuangpinScheme/Ziguang", L"紫光双拼"}, {"ShuangpinScheme/PinyinJiajia", L"拼音加加"},
        {"InitialMode/Chinese", L"中文"},         {"InitialMode/English", L"英文"},
        {"InitialMode/Last", L"和上次一样"},      {"WindowMode/Same", L"和上次一样"},
        {"WindowMode/Chinese", L"中文"},          {"WindowMode/English", L"英文"},
        {"ShiftToggle/Both", L"左右 Shift 都行"},
        {"ShiftToggle/Left", L"只用左 Shift"},    {"ShiftToggle/Right", L"只用右 Shift"},
        {"ShiftToggle/Off", L"不用 Shift 切换"},  {"CandidateLayout/Horizontal", L"横排"},
        {"CandidateLayout/Vertical", L"竖排"},    {"ArrowKeys/Candidates", L"都用来选词、翻页"},
        {"ArrowKeys/Caret", L"左右键移动拼音里的光标"}, {"SelectKeys/Off", L"不用"},
        {"SelectKeys/Semicolon", L"分号选第 2 个"}, {"SelectKeys/SemicolonQuote", L"分号、引号选第 2、3 个"},
        {"PunctuationStyle/Fullwidth", L"中文标点（全角）"}, {"PunctuationStyle/Halfwidth", L"英文标点（半角）"},
        {"TranslateTarget/en", L"英语"},          {"TranslateTarget/ja", L"日语"},
        {"TranslateTarget/ko", L"韩语"},          {"TranslateTarget/fr", L"法语"},
        {"TranslateTarget/de", L"德语"},          {"TranslateTarget/es", L"西班牙语"},
        {"TranslateTarget/ru", L"俄语"},          {"TranslateTarget/pt", L"葡萄牙语"},
        {"TranslateTarget/it", L"意大利语"},      {"TranslateTarget/vi", L"越南语"},
        {"TranslateTarget/th", L"泰语"},          {"TranslateTarget/id", L"印尼语"},
        {"TranslateTarget/ar", L"阿拉伯语"},
    };
    const auto it = names.find(key + "/" + value);
    return it == names.end() ? widen(value) : it->second;
}

/// 设置窗口在安装目录里，词库在旁边的 data\（猜拼音用）。
std::wstring installDir() {
    wchar_t buffer[MAX_PATH * 2] = {};
    const DWORD n = GetModuleFileNameW(nullptr, buffer, static_cast<DWORD>(std::size(buffer)));
    std::wstring path(buffer, n);
    const auto slash = path.find_last_of(L"\\/");
    return slash == std::wstring::npos ? std::wstring() : path.substr(0, slash);
}

/// 新模型（models\ 下的 kLocalModelFile）在了就删掉旁边上一代的，连同它没下完的半截。llama-server 还开着
/// 旧模型时删不掉：核心下一次用新模型起 llama-server 前会补删（LocalConfig::remove_legacy_model）。
void removeLegacyModel(const std::wstring &dir) {
    const std::wstring models = dir + L"\\models\\";
    if (GetFileAttributesW((models + widen(kLocalModelFile)).c_str()) == INVALID_FILE_ATTRIBUTES) {
        return;
    }
    for (const wchar_t *suffix : {L"", L".download", L".download.part"}) {
        DeleteFileW((models + kLegacyModelFile + suffix).c_str());
    }
}

std::wstring dataDir() {
    wchar_t buffer[MAX_PATH] = {};
    if (GetEnvironmentVariableW(L"WOWTYPE_DATA_DIR", buffer, MAX_PATH) > 0) {
        return buffer;
    }
    wchar_t *local = nullptr;
    std::wstring dir;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr, &local))) {
        dir = std::wstring(local) + L"\\WowType";
        CoTaskMemFree(local);
    }
    return dir;
}

std::optional<std::string> readFile(const std::wstring &path) {
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        return std::nullopt;
    }
    std::string text((std::istreambuf_iterator<char>(in)), std::istreambuf_iterator<char>());
    if (text.size() >= 3 && text.compare(0, 3, "\xEF\xBB\xBF") == 0) {
        text.erase(0, 3);
    }
    return text;
}

/// 整份写进去：先写临时文件再改名，不会留下写了一半的设置文件（输入法随时会读）。
bool writeFile(const std::wstring &path, const std::string &text) {
    const std::wstring temporary = path + L".tmp";
    {
        std::ofstream out(temporary, std::ios::binary | std::ios::trunc);
        if (!out) {
            return false;
        }
        out << text;
        if (!out) {
            return false;
        }
    }
    return MoveFileExW(temporary.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != 0;
}

bool fileExists(const std::wstring &path) {
    const DWORD attrs = GetFileAttributesW(path.c_str());
    return attrs != INVALID_FILE_ATTRIBUTES && !(attrs & FILE_ATTRIBUTE_DIRECTORY);
}

std::wstring controlText(HWND control) {
    const int length = GetWindowTextLengthW(control);
    std::wstring text(static_cast<std::size_t>(length) + 1, L'\0');
    text.resize(static_cast<std::size_t>(GetWindowTextW(control, text.data(), static_cast<int>(text.size()))));
    return text;
}

std::string trimmed(std::string_view text) {
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t' || text.front() == '\r' ||
                             text.front() == '\n')) {
        text.remove_prefix(1);
    }
    while (!text.empty() && (text.back() == ' ' || text.back() == '\t' || text.back() == '\r' ||
                             text.back() == '\n')) {
        text.remove_suffix(1);
    }
    return std::string(text);
}

/// URL 的 scheme 不区分大小写（和 Linux、macOS 的 lower().startswith 一样）。
bool startsWithIgnoreCase(std::string_view text, std::string_view prefix) {
    if (text.size() < prefix.size()) {
        return false;
    }
    for (std::size_t i = 0; i < prefix.size(); ++i) {
        if (std::tolower(static_cast<unsigned char>(text[i])) !=
            std::tolower(static_cast<unsigned char>(prefix[i]))) {
            return false;
        }
    }
    return true;
}

// WebDAV 数据同步（和 Linux、macOS 的路径规则一样：webdav.json / webdav.pass / webdav.key 在配置目录，
/// Windows 的配置目录就是 %LOCALAPPDATA%\WowType\）。wowtype-sync.exe 和设置程序在同一个目录。
std::wstring webdavStateFile() { return dataDir() + L"\\" + widen(datasync::kStateFile); }
std::wstring webdavPassFile() { return dataDir() + L"\\" + widen(datasync::kPassFile); }
std::wstring webdavKeyFile() { return dataDir() + L"\\" + widen(datasync::kKeyFile); }
std::wstring webdavConfFile() { return dataDir() + L"\\wowtype.conf"; }
std::wstring webdavHelperFile() { return installDir() + L"\\wowtype-sync.exe"; }

/// 临时目录里放密码/密钥文件，命令跑完就删。和现有的 sync-relay.key 一样只靠用户目录的默认 ACL。
std::wstring makeTempSecretDir(const wchar_t *prefix) {
    wchar_t temp[MAX_PATH] = {};
    if (!GetTempPathW(MAX_PATH, temp)) {
        return {};
    }
    const std::wstring dir = std::wstring(temp) + prefix + std::to_wstring(GetCurrentProcessId()) + L"-" +
                             std::to_wstring(GetTickCount64());
    return CreateDirectoryW(dir.c_str(), nullptr) ? dir : std::wstring();
}

void removeTempDir(const std::wstring &dir) {
    if (dir.empty()) {
        return;
    }
    WIN32_FIND_DATAW data{};
    HANDLE find = FindFirstFileW((dir + L"\\*").c_str(), &data);
    if (find != INVALID_HANDLE_VALUE) {
        do {
            if (std::wcscmp(data.cFileName, L".") != 0 && std::wcscmp(data.cFileName, L"..") != 0) {
                DeleteFileW((dir + L"\\" + data.cFileName).c_str());
            }
        } while (FindNextFileW(find, &data));
        FindClose(find);
    }
    RemoveDirectoryW(dir.c_str());
}

/// CreateProcessW 的命令行：参数里有空格的加引号，引号前的反斜杠按 Windows 的规矩加倍。
std::wstring quoteArgument(const std::wstring &arg) {
    if (arg.find_first_of(L" \t\n\v\"") == std::wstring::npos) {
        return arg;
    }
    std::wstring out = L"\"";
    std::size_t backslashes = 0;
    for (const wchar_t c : arg) {
        if (c == L'\\') {
            ++backslashes;
            continue;
        }
        if (c == L'"') {
            out.append(backslashes * 2 + 1, L'\\');
            out += c;
        } else {
            out.append(backslashes, L'\\');
            out += c;
        }
        backslashes = 0;
    }
    out.append(backslashes * 2, L'\\');
    out += L'"';
    return out;
}

std::wstring commandLine(const std::vector<std::string> &args) {
    std::wstring line;
    for (const auto &arg : args) {
        if (!line.empty()) {
            line += L' ';
        }
        line += quoteArgument(widen(arg));
    }
    return line;
}

struct ProcessResult {
    bool started = false;
    bool timedOut = false;
    DWORD exitCode = 1;
    std::string output;
};

/// 后台 wowtype-sync 跑到主线程的结果（`kMessageWebdavDone`）。
struct WebdavDoneResult {
    bool success = false;
    bool timedOut = false;
    std::string output;
};

/// 跑一条命令，收 stdout+stderr，超时杀掉。不显示窗口。只给 wowtype-sync 用（参数里没有秘密）。
ProcessResult runProcess(const std::wstring &exe, const std::vector<std::string> &args, DWORD timeoutMs) {
    ProcessResult result;
    SECURITY_ATTRIBUTES security{sizeof security, nullptr, TRUE};
    HANDLE read = nullptr;
    HANDLE write = nullptr;
    if (!CreatePipe(&read, &write, &security, 0)) {
        return result;
    }
    SetHandleInformation(read, HANDLE_FLAG_INHERIT, 0);
    HANDLE nul = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &security, OPEN_EXISTING, 0, nullptr);
    STARTUPINFOW startup{};
    startup.cb = sizeof startup;
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = nul;
    startup.hStdOutput = write;
    startup.hStdError = write;
    PROCESS_INFORMATION process{};
    std::wstring line = commandLine(args);
    const BOOL ok = CreateProcessW(exe.c_str(), line.data(), nullptr, nullptr, TRUE, CREATE_NO_WINDOW, nullptr, nullptr,
                                   &startup, &process);
    CloseHandle(write);
    if (nul != INVALID_HANDLE_VALUE) {
        CloseHandle(nul);
    }
    if (!ok) {
        CloseHandle(read);
        return result;
    }
    result.started = true;
    std::thread reader([read, &result] {
        char buffer[4096];
        DWORD got = 0;
        while (ReadFile(read, buffer, sizeof buffer, &got, nullptr) && got > 0) {
            result.output.append(buffer, got);
        }
    });
    if (WaitForSingleObject(process.hProcess, timeoutMs) == WAIT_TIMEOUT) {
        result.timedOut = true;
        TerminateProcess(process.hProcess, 1);
    }
    WaitForSingleObject(process.hProcess, INFINITE);
    GetExitCodeProcess(process.hProcess, &result.exitCode);
    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    reader.join();
    CloseHandle(read);
    return result;
}

// ---------------------------------------------------------------- 统计页的图：最近 30 天的柱子、键盘热力图（和 macOS 的统计页一样）

constexpr wchar_t kChartClass[] = L"WowTypeStatsChart";

struct ChartData {
    std::vector<std::pair<std::string, long long>> days;
    std::map<std::string, long long> keys;
};
ChartData g_chart;

/// 0xRRGGBB 换成 GDI 的 COLORREF
COLORREF colorRef(uint32_t rgb) { return RGB((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF); }

/// 设置窗口现在的颜色（applyLook 换）：浅色跟着系统的窗口颜色，深色用固定的一套
struct LookColors {
    bool dark = false;
    uint32_t bg = 0xFFFFFF;      // 窗口底色
    uint32_t fg = 0x000000;      // 文字
    uint32_t dim = 0x5F5F5F;     // 次要文字（和底色的对比度至少 4.5:1）
    uint32_t field = 0xFFFFFF;   // 输入框、下拉框的底
    const look::Accent *accent = &look::accents().front();
};
LookColors g_look;

LRESULT CALLBACK chartProc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam) {
    if (message != WM_PAINT) {
        return DefWindowProcW(hwnd, message, wParam, lParam);
    }
    PAINTSTRUCT ps;
    HDC dc = BeginPaint(hwnd, &ps);
    RECT client{};
    GetClientRect(hwnd, &client);
    const UINT dpi = GetDpiForWindow(hwnd);
    const auto px = [dpi](int dip) { return MulDiv(dip, static_cast<int>(dpi), 96); };
    {
        HBRUSH background = CreateSolidBrush(colorRef(g_look.bg));
        FillRect(dc, &client, background);
        DeleteObject(background);
    }
    HFONT font = CreateFontW(-px(11), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                             CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH, L"Microsoft YaHei UI");
    HGDIOBJ oldFont = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, colorRef(g_look.dim));
    const int width = client.right - client.left;

    // 最近 30 天：每天一根柱子，最高的那天顶满
    RECT title{0, 0, width, px(18)};
    DrawTextW(dc, L"最近 30 天上屏的字数", -1, &title, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
    const int height = client.bottom - client.top;
    const int chartTop = px(20);
    const int chartHeight = std::max(px(36), std::min(px(70), height / 4));
    long long most = 1;
    for (const auto &day : g_chart.days) {
        most = std::max(most, day.second);
    }
    HBRUSH bar = CreateSolidBrush(colorRef(g_look.accent->color));
    const int n = static_cast<int>(g_chart.days.size());
    for (int i = 0; i < n; ++i) {
        const int left = width * i / std::max(n, 1);
        const int right = width * (i + 1) / std::max(n, 1) - px(2);
        const int h = static_cast<int>(chartHeight * g_chart.days[static_cast<std::size_t>(i)].second / most);
        RECT r{left, chartTop + chartHeight - std::max(h, g_chart.days[static_cast<std::size_t>(i)].second ? px(1) : 0),
               right, chartTop + chartHeight};
        FillRect(dc, &r, bar);
    }
    DeleteObject(bar);
    if (n > 0) {
        RECT first{0, chartTop + chartHeight + px(2), width / 2, chartTop + chartHeight + px(18)};
        RECT last{width / 2, first.top, width, first.bottom};
        DrawTextW(dc, widen(stats::dayLabel(g_chart.days.front().first)).c_str(), -1, &first, DT_LEFT | DT_SINGLELINE);
        DrawTextW(dc, L"今天", -1, &last, DT_RIGHT | DT_SINGLELINE);
    }

    // 键盘热力图：按得越多颜色越深（五档，和 macOS 一样）
    const int mapTop = chartTop + chartHeight + px(28);
    RECT mapTitle{0, mapTop - px(4), width, mapTop + px(14)};
    DrawTextW(dc, L"按键热力图（全部日子）", -1, &mapTitle, DT_LEFT | DT_SINGLELINE);
    long long hottest = 0;
    for (const auto &row : stats::keyboardRows()) {
        for (const auto &cap : row) {
            if (!cap.code.empty()) {
                const auto it = g_chart.keys.find(cap.code);
                hottest = std::max(hottest, it == g_chart.keys.end() ? 0LL : it->second);
            }
        }
    }
    // 五档：最浅是一点点字色，中间三档是强调色叠在底色上（字用窗口的字色），最深一档是 strong（白字）
    const COLORREF levels[] = {colorRef(look::blend(g_look.fg, g_look.bg, 0.07)),
                               colorRef(look::blend(g_look.accent->color, g_look.bg, 0.20)),
                               colorRef(look::blend(g_look.accent->color, g_look.bg, 0.40)),
                               colorRef(look::blend(g_look.accent->color, g_look.bg, 0.60)),
                               colorRef(g_look.accent->strong)};
    const double unit = width / 15.25;
    // 键的高度照剩下的地方算（6 排），最多是宽的 0.8 倍
    const int keyHeight = std::max(px(14), std::min(static_cast<int>(unit * 0.8), (height - mapTop - px(20)) / 6));
    int y = mapTop + px(18);
    for (const auto &row : stats::keyboardRows()) {
        double x = 0;
        for (const auto &cap : row) {
            const int left = static_cast<int>(x);
            x += cap.weight * unit;
            if (cap.code.empty()) {
                continue;
            }
            const auto it = g_chart.keys.find(cap.code);
            const int heat = stats::level(it == g_chart.keys.end() ? 0 : it->second, hottest);
            RECT r{left + px(1), y, static_cast<int>(x) - px(1), y + keyHeight - px(2)};
            HBRUSH brush = CreateSolidBrush(levels[heat]);
            FillRect(dc, &r, brush);
            DeleteObject(brush);
            SetTextColor(dc, heat >= 4 ? RGB(0xFF, 0xFF, 0xFF) : colorRef(g_look.fg));
            DrawTextW(dc, widen(cap.label).c_str(), -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        y += keyHeight;
    }
    SelectObject(dc, oldFont);
    DeleteObject(font);
    EndPaint(hwnd, &ps);
    return 0;
}

/// 「翻译」页里只属于本地翻译的项：选了别的引擎就不显示
bool isLocalTranslateKey(const std::string &key) {
    return key == "TranslateLocalModel" || key == "TranslateLlamaServer" || key == "TranslateIdleMinutes";
}

/// 数字项里用下拉框选的（VoiceSilenceTimeout）：选项见 config.h，和 Linux、macOS 的设置一样
bool isChoiceKey(const std::string &key) { return key == "VoiceSilenceTimeout"; }

struct Row {
    const SettingDef *def;
    HWND label = nullptr;
    HWND control = nullptr;
    /// 控件下面一行说明（VoiceSilenceTimeout）
    HWND note = nullptr;
    int page = 0;
    /// 下拉框的选项（isChoiceKey）；文件里写了别的数时下拉框多一项「其他」，选它是原来的数
    std::vector<IntChoice> choices;
};

class SettingsWindow {
public:
    bool create(HINSTANCE instance);
    /// 输入法菜单里点了「有新版本…」：打开「常规」页，查一下、下载、装
    void startUpdate() { checkUpdate(true); }
    /// 打开某一页（--page 统计）：页名是标签上的字
    void openPage(const std::wstring &title) {
        int page = pageNamed(title.c_str());
        if (title == L"自定义词") {
            page = customPage();
        } else if (title == L"统计") {
            page = statsPage();
        } else if (title == L"同步") {
            page = syncPage();
        }
        if (page >= 0) {
            TabCtrl_SetCurSel(tabs_, page);
            showPage(page);
        }
    }

private:
    static LRESULT CALLBACK proc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam);
    static LRESULT CALLBACK tabsProc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam, UINT_PTR id, DWORD_PTR self);
    LRESULT handle(UINT message, WPARAM wParam, LPARAM lParam);
    /// 换上 config 里的主题、强调色（SettingsTheme、SettingsAccent）：窗口、控件、标签、统计图的颜色
    void applyLook(const Config &config);
    void paintTabs(HWND tabs, HDC dc);
    static bool systemDark();
    void build();
    void layout();
    void showPage(int page);
    void load();
    Config fromControls() const;
    bool save();
    int scale(int dip) const { return MulDiv(dip, static_cast<int>(dpi_), 96); }
    int customPage() const { return static_cast<int>(pages().size()); }
    int statsPage() const { return static_cast<int>(pages().size()) + 1; }
    void refreshStats();
    void clearStats();
    void exportDevlog();
    void clearDevlog();
    void copyDiagnostics();
    // 自定义词页
    void loadWords();
    bool saveWords();
    void addWord();
    void removeWord();
    void importWords();
    void wordChanged();
    void importNnlm();
    void importVoiceModel();
    void downloadVoiceModel();
    void downloadLocalModel();
    // 「翻译引擎」：选中哪个、下面出现哪个的设置（和 Linux 的 refresh_local_translate 一样）
    void syncTranslateControls();
    void refreshTranslate();
    void testTranslate(bool bilibili);
    void pollTranslateTest();
    void finishTranslateTest(const std::string &message);
    void stopTranslateTest();
    void showUpdateState();
    void checkUpdate(bool thenInstall);
    void installUpdate();
    bool updateAfterCheck_ = false;
    std::optional<update::Release> release_;
    int pageNamed(const wchar_t *title) const;
    // 跨设备复制粘贴
    void refreshSync(const wchar_t *note = nullptr);
    bool saveSyncToken();
    bool startSyncPairing(bool host);
    void hostSyncPairing();
    void joinSyncPairing();
    void pollSyncPairing();
    void stopSyncPairing();
    void unpairSync();
    void pingSyncRelay();
    // WebDAV 数据同步（「同步」页）
    int syncPage() const { return static_cast<int>(pages().size()) + 2; }
    void refreshWebdav();
    void refreshWebdavStatus();
    void refreshWebdavControls();
    void refreshWebdavKeyRow();
    void updateWebdavHttpWarning();
    void saveWebdav();
    void testWebdav();
    void showWebdavKey();
    void copyWebdavKey();
    void generateWebdavKey();
    void toggleWebdavKeyInput();
    void importWebdavKey();
    void webdavDictSync();
    void webdavCompact();
    void webdavConfigUpload();
    void webdavConfigDownload();
    void setWebdavAutoSync(bool on);
    void setWebdavInsecure(bool on);
    void runWebdav(std::vector<std::string> args, const std::wstring &note,
                   std::function<void(bool, const std::string &)> done, std::wstring cleanup = {},
                   DWORD timeoutMs = 30 * 60 * 1000);
    void setWebdavStatus(const std::wstring &text);
    std::wstring webdavHelper() const;
    void updateAgentFromConfig(const Config &config);
    HWND child(const wchar_t *cls, const wchar_t *text, DWORD style, int id);

    HINSTANCE instance_ = nullptr;
    HWND hwnd_ = nullptr;
    HWND tabs_ = nullptr;
    HWND apiKeyLabel_ = nullptr;
    HWND apiKey_ = nullptr;
    HWND engineLabel_ = nullptr;
    HWND engine_ = nullptr;
    HWND engineNote_ = nullptr;
    HWND biliModelLabel_ = nullptr;
    HWND biliModel_ = nullptr;
    HWND biliNote_ = nullptr;
    HWND biliTest_ = nullptr;
    HWND biliTestResult_ = nullptr;
    HWND customUrlLabel_ = nullptr;
    HWND customUrl_ = nullptr;
    HWND customModelLabel_ = nullptr;
    HWND customModel_ = nullptr;
    HWND customTest_ = nullptr;
    HWND customTestResult_ = nullptr;
    translate::EngineChoice translate_;
    bool syncingTranslate_ = false;
    // 「测试连接」：核心的翻译器（和输入法同一套请求），测完就放掉
    WowtypeTranslator *testTranslator_ = nullptr;
    HWND testResult_ = nullptr;
    ULONGLONG testStarted_ = 0;
    std::wstring testKeyFile_;
    HWND save_ = nullptr;
    HWND close_ = nullptr;
    HWND custom_ = nullptr;
    HWND dataDirButton_ = nullptr;
    HWND status_ = nullptr;
    HWND wordList_ = nullptr;
    HWND wordLabel_ = nullptr;
    HWND word_ = nullptr;
    HWND codeLabel_ = nullptr;
    HWND code_ = nullptr;
    HWND addWord_ = nullptr;
    HWND removeWord_ = nullptr;
    HWND importWords_ = nullptr;
    HWND nnlm_ = nullptr;
    /// 开发者模式的打字记录（数据目录的 devlog.jsonl）：导出、清空
    HWND devlogExport_ = nullptr;
    HWND devlogClear_ = nullptr;
    HWND statsText_ = nullptr;
    HWND statsChart_ = nullptr;
    HWND statsRefresh_ = nullptr;
    HWND statsClear_ = nullptr;
    HWND diagnostics_ = nullptr;
    HWND voiceModel_ = nullptr;
    HWND voiceDownload_ = nullptr;
    HWND localModel_ = nullptr;
    // 跨设备复制粘贴：配对的状态、显示配对码、输入配对码、取消配对、中转服务的访问口令、测试
    HWND syncStatus_ = nullptr;
    HWND syncHost_ = nullptr;
    HWND syncCodeLabel_ = nullptr;
    HWND syncCode_ = nullptr;
    HWND syncJoin_ = nullptr;
    HWND syncUnpair_ = nullptr;
    HWND syncTokenLabel_ = nullptr;
    HWND syncToken_ = nullptr;
    HWND syncPing_ = nullptr;
    /// 正在走的配对（主持或者加入）；没有是空
    WowtypeSyncPairing *syncPairing_ = nullptr;
    bool syncHosting_ = false;
    bool syncPinging_ = false;
    std::string syncTokenLoaded_;
    // WebDAV 数据同步：服务器、密钥、词库/配置按钮、自动同步
    HWND webdavUrlLabel_ = nullptr;
    HWND webdavUrl_ = nullptr;
    HWND webdavUserLabel_ = nullptr;
    HWND webdavUser_ = nullptr;
    HWND webdavPassLabel_ = nullptr;
    HWND webdavPass_ = nullptr;
    HWND webdavHttpWarning_ = nullptr;
    HWND webdavSave_ = nullptr;
    HWND webdavTest_ = nullptr;
    HWND webdavInsecure_ = nullptr;
    HWND webdavKeyStatus_ = nullptr;
    HWND webdavKeyShow_ = nullptr;
    HWND webdavKeyCopy_ = nullptr;
    HWND webdavKeyGenerate_ = nullptr;
    HWND webdavKeyImport_ = nullptr;
    HWND webdavKeyInput_ = nullptr;
    HWND webdavKeyImportConfirm_ = nullptr;
    HWND webdavStatus_ = nullptr;
    HWND webdavDict_ = nullptr;
    HWND webdavCompact_ = nullptr;
    HWND webdavConfigUp_ = nullptr;
    HWND webdavConfigDown_ = nullptr;
    HWND webdavAuto_ = nullptr;
    bool webdavBusy_ = false;
    bool webdavLoaded_ = false;
    bool webdavKeyInputVisible_ = false;
    std::string webdavKeyShown_;
    std::wstring webdavCleanupDir_;
    std::function<void(bool, const std::string &)> webdavDone_;
    HWND updateCheck_ = nullptr;
    HWND updateInstall_ = nullptr;
    bool downloading_ = false;
    CustomWords words_{std::nullopt};
    std::optional<std::string> lexicon_;
    bool codeTouched_ = false;
    bool settingCode_ = false;
    HFONT font_ = nullptr;
    HBRUSH backgroundBrush_ = nullptr;
    HBRUSH fieldBrush_ = nullptr;
    std::string lookApplied_;
    UINT dpi_ = 96;
    std::vector<Row> rows_;
    int page_ = 0;
    Config base_;
    std::string apiKeyLoaded_;
};

HWND SettingsWindow::child(const wchar_t *cls, const wchar_t *text, DWORD style, int id) {
    HWND h = CreateWindowExW(0, cls, text, WS_CHILD | style, 0, 0, 10, 10, hwnd_,
                             reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)), instance_, nullptr);
    SendMessageW(h, WM_SETFONT, reinterpret_cast<WPARAM>(font_), TRUE);
    return h;
}

bool SettingsWindow::create(HINSTANCE instance) {
    instance_ = instance;
    WNDCLASSEXW wc{};
    wc.cbSize = sizeof wc;
    wc.lpfnWndProc = proc;
    wc.hInstance = instance;
    wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    wc.hbrBackground = reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1);
    wc.lpszClassName = kClassName;
    wc.hIcon = LoadIconW(instance, MAKEINTRESOURCEW(101));
    RegisterClassExW(&wc);
    hwnd_ = CreateWindowExW(0, kClassName, L"WowType 设置", WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
                            CW_USEDEFAULT, CW_USEDEFAULT, 10, 10, nullptr, nullptr, instance, this);
    if (!hwnd_) {
        return false;
    }
    dpi_ = GetDpiForWindow(hwnd_);
    font_ = CreateFontW(-scale(14), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                        CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH, L"Microsoft YaHei UI");
    build();
    load();
    layout();
    applyLook(fromControls());
    showPage(0);
    showUpdateState();
    ShowWindow(hwnd_, SW_SHOWNORMAL);
    return true;
}

void SettingsWindow::build() {
    tabs_ = child(WC_TABCONTROLW, L"", WS_VISIBLE | WS_CLIPSIBLINGS, kIdTabs);
    // 标签自己画（paintTabs）：深色时标签控件本身画不了深色，选中的标签下面画一道强调色
    SetWindowSubclass(tabs_, tabsProc, 1, reinterpret_cast<DWORD_PTR>(this));
    for (std::size_t i = 0; i < pages().size(); ++i) {
        TCITEMW item{};
        item.mask = TCIF_TEXT;
        item.pszText = const_cast<wchar_t *>(pages()[i].title);
        SendMessageW(tabs_, TCM_INSERTITEMW, i, reinterpret_cast<LPARAM>(&item));
    }
    int id = kIdFirstSetting;
    for (std::size_t p = 0; p < pages().size(); ++p) {
        for (const char *key : pages()[p].keys) {
            const SettingDef *def = nullptr;
            for (const auto &d : settingDefs()) {
                if (std::string(d.key) == key) {
                    def = &d;
                }
            }
            if (!def) {
                continue;
            }
            if (std::string(key) == "TranslateLocalModel") {
                // 「翻译引擎」排在本地模型的几项前面（Tab 键也按这个顺序走）
                engineLabel_ = child(L"STATIC", L"翻译引擎", SS_LEFT, 0);
                engine_ = child(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, kIdEngine);
                for (const auto &e : translate::engines()) {
                    SendMessageW(engine_, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(widen(e.name).c_str()));
                }
                engineNote_ = child(L"STATIC", L"", SS_LEFT, 0);
            }
            Row row{def};
            row.page = static_cast<int>(p);
            const auto label = labels().count(key) ? labels().at(key) : widen(key);
            if (isChoiceKey(key)) {
                // 「停顿多久自动结束」：下拉框选几个常用的值，下面一行说明（和 Linux、macOS 一样）
                row.label = child(L"STATIC", label.c_str(), SS_LEFT, 0);
                row.control = child(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, id++);
                row.choices = voiceSilenceChoices();
                for (const auto &choice : row.choices) {
                    SendMessageW(row.control, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(widen(choice.name).c_str()));
                }
                row.note = child(L"STATIC", widen(kVoiceSilenceInfo).c_str(), SS_LEFT, 0);
                rows_.push_back(row);
                continue;
            }
            switch (def->type) {
            case SettingType::Bool:
                row.control = child(L"BUTTON", label.c_str(), BS_AUTOCHECKBOX | WS_TABSTOP, id++);
                break;
            case SettingType::Enum:
                // 强调色的下拉框排在主题的右边（layout），这一行没有自己的名字
                if (std::string(key) != "SettingsAccent") {
                    row.label = child(L"STATIC", label.c_str(), SS_LEFT, 0);
                }
                row.control = child(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, id++);
                for (const auto &value : def->values) {
                    SendMessageW(row.control, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(valueName(key, value).c_str()));
                }
                break;
            default:
                row.label = child(L"STATIC", label.c_str(), SS_LEFT, 0);
                row.control = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP |
                                                      (def->type == SettingType::Int ? ES_NUMBER : 0),
                                    id++);
                break;
            }
            rows_.push_back(row);
        }
    }
    // 哔哩哔哩：模型、隐私说明、测试连接（和 Linux 的 build_bilibili_translate 一样）
    biliModelLabel_ = child(L"STATIC", L"模型", SS_LEFT, 0);
    biliModel_ = child(L"COMBOBOX", L"", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, kIdBiliModel);
    biliNote_ = child(L"STATIC",
                      (widen(translate::kBilibiliPrivacy) + L"。不用 API Key，也不会带上「自定义翻译服务」里存的 Key。").c_str(),
                      SS_LEFT, 0);
    biliTest_ = child(L"BUTTON", L"测试连接", BS_PUSHBUTTON | WS_TABSTOP, kIdBiliTest);
    biliTestResult_ = child(L"STATIC", L"用「你好」试一下", SS_LEFT, 0);
    // 自定义翻译服务：地址、API Key、模型、测试连接
    customUrlLabel_ = child(L"STATIC", L"翻译服务地址（OpenAI 格式）", SS_LEFT, 0);
    customUrl_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdCustomUrl);
    apiKeyLabel_ = child(L"STATIC", L"API Key（存在 translate.key，本机服务可以不填）", SS_LEFT, 0);
    apiKey_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP, kIdApiKey);
    customModelLabel_ = child(L"STATIC", L"模型", SS_LEFT, 0);
    customModel_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdCustomModel);
    customTest_ = child(L"BUTTON", L"测试连接", BS_PUSHBUTTON | WS_TABSTOP, kIdCustomTest);
    customTestResult_ = child(L"STATIC", L"用「你好」试一下", SS_LEFT, 0);
    {
        TCITEMW item{};
        item.mask = TCIF_TEXT;
        item.pszText = const_cast<wchar_t *>(L"自定义词");
        SendMessageW(tabs_, TCM_INSERTITEMW, pages().size(), reinterpret_cast<LPARAM>(&item));
    }
    wordList_ = child(WC_LISTVIEWW, L"", WS_BORDER | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | WS_TABSTOP,
                      kIdWordList);
    SendMessageW(wordList_, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, LVS_EX_FULLROWSELECT);
    for (int i = 0; i < 2; ++i) {
        LVCOLUMNW column{};
        column.mask = LVCF_TEXT | LVCF_WIDTH;
        column.pszText = const_cast<wchar_t *>(i == 0 ? L"编码" : L"词");
        column.cx = scale(i == 0 ? 160 : 300);
        SendMessageW(wordList_, LVM_INSERTCOLUMNW, i, reinterpret_cast<LPARAM>(&column));
    }
    wordLabel_ = child(L"STATIC", L"词（换行写成 \\n）", SS_LEFT, 0);
    word_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdWord);
    codeLabel_ = child(L"STATIC", L"编码（拼音，自动猜；也可以是 mail 这类字母）", SS_LEFT, 0);
    code_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdCode);
    addWord_ = child(L"BUTTON", L"添加", BS_PUSHBUTTON | WS_TABSTOP, kIdWordAdd);
    removeWord_ = child(L"BUTTON", L"删除选中的", BS_PUSHBUTTON | WS_TABSTOP, kIdWordRemove);
    importWords_ = child(L"BUTTON", L"导入…", BS_PUSHBUTTON | WS_TABSTOP, kIdWordImport);
    custom_ = child(L"BUTTON", L"用记事本编辑", BS_PUSHBUTTON | WS_TABSTOP, kIdCustom);
    {
        TCITEMW item{};
        item.mask = TCIF_TEXT;
        item.pszText = const_cast<wchar_t *>(L"统计");
        SendMessageW(tabs_, TCM_INSERTITEMW, pages().size() + 1, reinterpret_cast<LPARAM>(&item));
    }
    statsText_ = child(L"EDIT", L"", WS_BORDER | ES_MULTILINE | ES_READONLY | WS_VSCROLL | ES_AUTOVSCROLL, kIdStatsText);
    {
        WNDCLASSEXW chart{};
        chart.cbSize = sizeof chart;
        chart.lpfnWndProc = chartProc;
        chart.hInstance = instance_;
        chart.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        chart.lpszClassName = kChartClass;
        RegisterClassExW(&chart);
        statsChart_ = child(kChartClass, L"", 0, 0);
    }
    statsRefresh_ = child(L"BUTTON", L"刷新", BS_PUSHBUTTON | WS_TABSTOP, kIdStatsRefresh);
    statsClear_ = child(L"BUTTON", L"清空统计", BS_PUSHBUTTON | WS_TABSTOP, kIdStatsClear);
    {
        TCITEMW item{};
        item.mask = TCIF_TEXT;
        item.pszText = const_cast<wchar_t *>(L"同步");
        SendMessageW(tabs_, TCM_INSERTITEMW, pages().size() + 2, reinterpret_cast<LPARAM>(&item));
    }
    webdavUrlLabel_ = child(L"STATIC", L"WebDAV 地址（https://…）", SS_LEFT, 0);
    webdavUrl_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdWebdavUrl);
    webdavUserLabel_ = child(L"STATIC", L"用户名", SS_LEFT, 0);
    webdavUser_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdWebdavUser);
    webdavPassLabel_ = child(L"STATIC", L"密码 / 应用密码（留空则不修改）", SS_LEFT, 0);
    webdavPass_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP, kIdWebdavPass);
    webdavHttpWarning_ = child(L"STATIC", L"注意：地址是 HTTP，WebDAV 密码会明文经过网络；同步的内容仍然是加密的",
                               SS_LEFT, 0);
    webdavSave_ = child(L"BUTTON", L"保存", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavSave);
    webdavTest_ = child(L"BUTTON", L"测试连接", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavTest);
    webdavInsecure_ = child(L"BUTTON", L"接受自签名证书（自建 NAS 常用；会跳过 HTTPS 证书校验）",
                            BS_AUTOCHECKBOX | WS_TABSTOP, kIdWebdavInsecure);
    webdavKeyStatus_ = child(L"STATIC", L"同步密钥", SS_LEFT, 0);
    webdavKeyShow_ = child(L"BUTTON", L"显示", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavKeyShow);
    webdavKeyCopy_ = child(L"BUTTON", L"复制", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavKeyCopy);
    webdavKeyGenerate_ = child(L"BUTTON", L"生成新密钥", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavKeyGenerate);
    webdavKeyImport_ = child(L"BUTTON", L"输入密钥", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavKeyImport);
    webdavKeyInput_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP, kIdWebdavKeyInput);
    webdavKeyImportConfirm_ = child(L"BUTTON", L"导入", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavKeyImportConfirm);
    webdavStatus_ = child(L"STATIC", L"", SS_LEFT, 0);
    webdavDict_ = child(L"BUTTON", L"同步词库", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavDict);
    webdavCompact_ = child(L"BUTTON", L"整理云端数据", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavCompact);
    webdavConfigUp_ = child(L"BUTTON", L"上传配置", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavConfigUp);
    webdavConfigDown_ = child(L"BUTTON", L"下载配置", BS_PUSHBUTTON | WS_TABSTOP, kIdWebdavConfigDown);
    webdavAuto_ = child(L"BUTTON", L"自动同步词库（启动时补一次，以后每 12 小时；配置仍然只手动上传、下载）",
                        BS_AUTOCHECKBOX | WS_TABSTOP, kIdWebdavAutoSync);
    updateCheck_ = child(L"BUTTON", L"检查更新", BS_PUSHBUTTON | WS_TABSTOP, kIdUpdateCheck);
    updateInstall_ = child(L"BUTTON", L"下载并安装新版本", BS_PUSHBUTTON | WS_TABSTOP, kIdUpdateInstall);
    diagnostics_ = child(L"BUTTON", L"复制诊断信息（版本、数据文件、打码后的设置、最近的日志）", BS_PUSHBUTTON | WS_TABSTOP,
                         kIdDiagnostics);
    voiceDownload_ = child(L"BUTTON", L"下载语音模型（约 100 MB，从微信输入法的服务器）…", BS_PUSHBUTTON | WS_TABSTOP,
                           kIdVoiceDownload);
    localModel_ = child(L"BUTTON", L"下载本地翻译模型（1.35 GB）和 llama-server…", BS_PUSHBUTTON | WS_TABSTOP, kIdLocalModel);
    syncStatus_ = child(L"STATIC", L"", SS_LEFT, 0);
    syncHost_ = child(L"BUTTON", L"显示配对码（在另一台设备上输入）", BS_PUSHBUTTON | WS_TABSTOP, kIdSyncHost);
    syncCodeLabel_ = child(L"STATIC", L"另一台设备上显示的配对码", SS_LEFT, 0);
    syncCode_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, kIdSyncCode);
    syncJoin_ = child(L"BUTTON", L"配对", BS_PUSHBUTTON | WS_TABSTOP, kIdSyncJoin);
    syncUnpair_ = child(L"BUTTON", L"取消配对", BS_PUSHBUTTON | WS_TABSTOP, kIdSyncUnpair);
    syncTokenLabel_ = child(L"STATIC", L"中转服务的访问口令", SS_LEFT, 0);
    syncToken_ = child(L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP, kIdSyncToken);
    syncPing_ = child(L"BUTTON", L"测试中转服务", BS_PUSHBUTTON | WS_TABSTOP, kIdSyncPing);
    nnlm_ = child(L"BUTTON", L"导入整句增强模型（微信输入法的 nlrgpt2_nnlm.bin）…", BS_PUSHBUTTON | WS_TABSTOP, kIdNnlm);
    devlogExport_ = child(L"BUTTON", L"导出打字记录（开发者模式记的，明文）…", BS_PUSHBUTTON | WS_TABSTOP, kIdDevlogExport);
    devlogClear_ = child(L"BUTTON", L"清空打字记录", BS_PUSHBUTTON | WS_TABSTOP, kIdDevlogClear);
    voiceModel_ = child(L"BUTTON", L"导入语音模型（含 .xnet 和 dict.decoder.utf8.txt 的文件夹）…",
                        BS_PUSHBUTTON | WS_TABSTOP, kIdVoiceModel);
    dataDirButton_ = child(L"BUTTON", L"打开数据目录", BS_PUSHBUTTON | WS_VISIBLE | WS_TABSTOP, kIdDataDir);
    status_ = child(L"STATIC", L"", SS_LEFT | WS_VISIBLE, 0);
    save_ = child(L"BUTTON", L"保存", BS_DEFPUSHBUTTON | WS_VISIBLE | WS_TABSTOP, kIdSave);
    close_ = child(L"BUTTON", L"关闭", BS_PUSHBUTTON | WS_VISIBLE | WS_TABSTOP, kIdClose);
}

void SettingsWindow::layout() {
    const int width = scale(560);
    const int margin = scale(12);
    const int rowHeight = scale(30);
    const int tabTop = margin;
    const int top = tabTop + scale(36);
    std::vector<int> y(pages().size(), top);
    // 模糊音这一页的分组排两列
    std::vector<int> fuzzyIndex(pages().size(), 0);
    int bottom = top;
    HWND themeControl = nullptr;
    for (auto &row : rows_) {
        if (isLocalTranslateKey(row.def->key)) {
            continue; // 排在「翻译引擎」下面，见后面
        }
        int &at = y[static_cast<std::size_t>(row.page)];
        // 设置窗口的主题、强调色：两个下拉框排在同一行（「常规」页已经是最高的一页，不再加高）
        if (std::string(row.def->key) == "SettingsTheme") {
            themeControl = row.control;
        } else if (std::string(row.def->key) == "SettingsAccent" && themeControl) {
            const int x = margin * 2 + scale(260);
            const int half = (width - margin * 4 - scale(260) - scale(8)) / 2;
            MoveWindow(themeControl, x, at - rowHeight, half, scale(300), FALSE);
            MoveWindow(row.control, x + half + scale(8), at - rowHeight, half, scale(300), FALSE);
            continue;
        }
        const bool twoColumns = std::wstring(pages()[static_cast<std::size_t>(row.page)].title) == L"模糊音" &&
                                std::string(row.def->key) != "Fuzzy";
        if (twoColumns) {
            int &n = fuzzyIndex[static_cast<std::size_t>(row.page)];
            const int col = n % 2;
            const int x = margin * 2 + col * (width / 2 - margin);
            MoveWindow(row.control, x, at, width / 2 - margin * 3, scale(24), FALSE);
            if (col == 1) {
                at += rowHeight;
            }
            ++n;
            bottom = std::max(bottom, at + rowHeight);
            continue;
        }
        if (row.label) {
            MoveWindow(row.label, margin * 2, at + scale(4), scale(250), scale(22), FALSE);
            const bool combo = row.def->type == SettingType::Enum || !row.choices.empty();
            const int height = combo ? scale(300) : scale(24);
            MoveWindow(row.control, margin * 2 + scale(260), at, width - margin * 4 - scale(260), height, FALSE);
        } else {
            MoveWindow(row.control, margin * 2, at, width - margin * 4, scale(24), FALSE);
        }
        at += rowHeight;
        if (row.note) {
            MoveWindow(row.note, margin * 2, at, width - margin * 4, scale(48), FALSE);
            at += scale(52);
        }
        bottom = std::max(bottom, at);
    }
    // 「翻译」页：上面是互译的开关这些，接着「翻译引擎」和它的说明，下面三个引擎各自的设置排在同一块地方
    // （只显示选中的那个，refreshTranslate）
    {
        const auto translatePage = static_cast<std::size_t>(pageNamed(L"翻译"));
        const int fieldX = margin * 2 + scale(260);
        const int fieldWidth = width - margin * 4 - scale(260);
        const int full = width - margin * 4;
        const auto labeled = [&](HWND label, HWND control, int &at, int height) {
            MoveWindow(label, margin * 2, at + scale(4), scale(250), scale(22), FALSE);
            MoveWindow(control, fieldX, at, fieldWidth, height, FALSE);
            at += rowHeight;
        };
        const auto note = [&](HWND text, int &at) {
            MoveWindow(text, margin * 2, at, full, scale(40), FALSE);
            at += scale(44);
        };
        const auto testRow = [&](HWND button, HWND result, int &at) {
            MoveWindow(button, margin * 2, at, scale(96), scale(26), FALSE);
            MoveWindow(result, margin * 2 + scale(106), at + scale(4), full - scale(106), scale(40), FALSE);
            at += scale(48);
        };
        int at = y[translatePage];
        labeled(engineLabel_, engine_, at, scale(300));
        note(engineNote_, at);
        int local = at;
        for (const auto &row : rows_) {
            if (isLocalTranslateKey(row.def->key)) {
                labeled(row.label, row.control, local, scale(24));
            }
        }
        MoveWindow(localModel_, margin * 2, local + scale(6), full, scale(28), FALSE);
        local += rowHeight + scale(6);
        int bili = at;
        labeled(biliModelLabel_, biliModel_, bili, scale(300));
        note(biliNote_, bili);
        testRow(biliTest_, biliTestResult_, bili);
        int custom = at;
        labeled(customUrlLabel_, customUrl_, custom, scale(24));
        labeled(apiKeyLabel_, apiKey_, custom, scale(24));
        labeled(customModelLabel_, customModel_, custom, scale(24));
        testRow(customTest_, customTestResult_, custom);
        y[translatePage] = std::max({local, bili, custom});
        bottom = std::max(bottom, y[translatePage]);
    }
    // 输入页、语音页最后各有一个导入模型的按钮
    using ButtonOnPage = std::pair<HWND, const wchar_t *>;
    for (const auto &[button, title] :
         {ButtonOnPage{nnlm_, L"输入"}, ButtonOnPage{devlogExport_, L"输入"}, ButtonOnPage{devlogClear_, L"输入"},
          ButtonOnPage{voiceDownload_, L"语音"}, ButtonOnPage{voiceModel_, L"语音"},
          ButtonOnPage{updateCheck_, L"常规"}, ButtonOnPage{updateInstall_, L"常规"}, ButtonOnPage{diagnostics_, L"常规"}}) {
        const auto page = static_cast<std::size_t>(pageNamed(title));
        MoveWindow(button, margin * 2, y[page] + scale(6), width - margin * 4, scale(28), FALSE);
        y[page] += rowHeight + scale(6);
        bottom = std::max(bottom, y[page]);
    }
    // 「跨设备」页：开关这些下面是配对的状态和按钮，再下面是中转服务的访问口令
    {
        const auto page = static_cast<std::size_t>(pageNamed(L"跨设备"));
        const int full = width - margin * 4;
        const int labelWidth = scale(250);
        int at = y[page] + scale(6);
        MoveWindow(syncStatus_, margin * 2, at, full, scale(40), FALSE);
        at += scale(44);
        MoveWindow(syncHost_, margin * 2, at, scale(280), scale(28), FALSE);
        MoveWindow(syncUnpair_, margin * 2 + scale(290), at, scale(110), scale(28), FALSE);
        at += rowHeight + scale(6);
        MoveWindow(syncCodeLabel_, margin * 2, at + scale(4), labelWidth, scale(22), FALSE);
        MoveWindow(syncCode_, margin * 2 + scale(260), at, scale(110), scale(24), FALSE);
        MoveWindow(syncJoin_, margin * 2 + scale(380), at - scale(1), scale(80), scale(26), FALSE);
        at += rowHeight + scale(6);
        MoveWindow(syncTokenLabel_, margin * 2, at + scale(4), labelWidth, scale(22), FALSE);
        MoveWindow(syncToken_, margin * 2 + scale(260), at, full - scale(260) - scale(140), scale(24), FALSE);
        MoveWindow(syncPing_, margin * 2 + full - scale(130), at - scale(1), scale(130), scale(26), FALSE);
        at += rowHeight;
        y[page] = at;
        bottom = std::max(bottom, at);
    }
    // 「同步」页：WebDAV 服务器、同步密钥、词库/配置按钮、自动同步和状态（和 Linux、macOS 的同步页一样）
    {
        const int full = width - margin * 4;
        const int fieldX = margin * 2 + scale(170);
        const int fieldWidth = width - margin * 4 - scale(170);
        int at = top;
        const auto labeled = [&](HWND label, HWND control, int height) {
            MoveWindow(label, margin * 2, at + scale(4), scale(162), scale(22), FALSE);
            MoveWindow(control, fieldX, at, fieldWidth, height, FALSE);
            at += rowHeight;
        };
        const auto buttons = [&](std::initializer_list<std::pair<HWND, int>> items) {
            int x = margin * 2;
            for (const auto &[button, dip] : items) {
                MoveWindow(button, x, at - scale(1), scale(dip), scale(26), FALSE);
                x += scale(dip) + scale(8);
            }
            at += rowHeight + scale(2);
        };
        labeled(webdavUrlLabel_, webdavUrl_, scale(24));
        labeled(webdavUserLabel_, webdavUser_, scale(24));
        labeled(webdavPassLabel_, webdavPass_, scale(24));
        MoveWindow(webdavHttpWarning_, margin * 2, at, full, scale(22), FALSE);
        at += scale(24);
        buttons({{webdavSave_, 90}, {webdavTest_, 100}});
        MoveWindow(webdavInsecure_, margin * 2, at, full, scale(24), FALSE);
        at += rowHeight;
        MoveWindow(webdavKeyStatus_, margin * 2, at, full, scale(22), FALSE);
        at += scale(24);
        buttons({{webdavKeyShow_, 60}, {webdavKeyCopy_, 60}, {webdavKeyGenerate_, 110}, {webdavKeyImport_, 90}});
        MoveWindow(webdavKeyInput_, margin * 2, at, full - scale(80), scale(24), FALSE);
        MoveWindow(webdavKeyImportConfirm_, width - margin * 2 - scale(72), at - scale(1), scale(72), scale(26), FALSE);
        at += rowHeight;
        MoveWindow(webdavStatus_, margin * 2, at, full, scale(44), FALSE);
        at += scale(48);
        buttons({{webdavDict_, 100}, {webdavCompact_, 130}});
        buttons({{webdavConfigUp_, 110}, {webdavConfigDown_, 110}});
        MoveWindow(webdavAuto_, margin * 2, at, full, scale(24), FALSE);
        at += rowHeight;
        bottom = std::max(bottom, at + scale(6));
    }
    // 自定义词页：上面是列表，下面是加词的两个框和按钮
    // 1366×768 的屏幕上也要放得下（CI 的截图里 500 太高，下面的按钮被任务栏挡住）
    bottom = std::max(bottom, top + scale(420));
    const int inner = width - margin * 4;
    const int formTop = bottom - rowHeight * 3;
    MoveWindow(wordList_, margin * 2, top, inner, formTop - top - scale(8), FALSE);
    MoveWindow(wordLabel_, margin * 2, formTop + scale(4), scale(250), scale(22), FALSE);
    MoveWindow(word_, margin * 2 + scale(260), formTop, inner - scale(260), scale(24), FALSE);
    MoveWindow(codeLabel_, margin * 2, formTop + rowHeight + scale(4), scale(250), scale(22), FALSE);
    MoveWindow(code_, margin * 2 + scale(260), formTop + rowHeight, inner - scale(260), scale(24), FALSE);
    const int buttonRow = formTop + rowHeight * 2;
    MoveWindow(addWord_, margin * 2, buttonRow, scale(80), scale(26), FALSE);
    MoveWindow(removeWord_, margin * 2 + scale(88), buttonRow, scale(100), scale(26), FALSE);
    MoveWindow(importWords_, margin * 2 + scale(196), buttonRow, scale(80), scale(26), FALSE);
    MoveWindow(custom_, margin * 2 + scale(284), buttonRow, scale(110), scale(26), FALSE);
    // 统计页：一段摘要，下面两个按钮
    // 上面一段文字摘要，下面画图
    const int textHeight = scale(96);
    MoveWindow(statsText_, margin * 2, top, inner, textHeight, FALSE);
    MoveWindow(statsChart_, margin * 2, top + textHeight + scale(8), inner, buttonRow - top - textHeight - scale(16), FALSE);
    MoveWindow(statsRefresh_, margin * 2, buttonRow, scale(80), scale(26), FALSE);
    MoveWindow(statsClear_, margin * 2 + scale(88), buttonRow, scale(100), scale(26), FALSE);
    const int tabHeight = bottom - tabTop + margin;
    // 标签控件只当一排标签用：Windows 11 主题下它的页面底色是 #F9F9F9，和白底的控件对不上（CI 截图看出来一条条的），
    // 页面直接画在白色的窗口上
    MoveWindow(tabs_, margin, tabTop, width - margin * 2, scale(30), FALSE);
    const int buttons = tabTop + tabHeight + margin;
    MoveWindow(dataDirButton_, margin, buttons, scale(110), scale(28), FALSE);
    MoveWindow(status_, margin + scale(118), buttons + scale(5), width - scale(118) - margin * 2 - scale(176), scale(22), FALSE);
    MoveWindow(save_, width - margin - scale(168), buttons, scale(80), scale(28), FALSE);
    MoveWindow(close_, width - margin - scale(80), buttons, scale(80), scale(28), FALSE);
    RECT r{0, 0, width, buttons + scale(28) + margin};
    AdjustWindowRectExForDpi(&r, WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX, FALSE, 0, dpi_);
    // 放在屏幕（去掉任务栏）中间，整个窗口都在屏幕里
    MONITORINFO monitor{};
    monitor.cbSize = sizeof monitor;
    GetMonitorInfoW(MonitorFromWindow(hwnd_, MONITOR_DEFAULTTOPRIMARY), &monitor);
    const RECT work = monitor.rcWork;
    const int windowWidth = r.right - r.left;
    const int windowHeight = r.bottom - r.top;
    const int windowX =
        std::max(static_cast<int>(work.left), static_cast<int>(work.left + (work.right - work.left - windowWidth) / 2));
    const int windowY =
        std::max(static_cast<int>(work.top), static_cast<int>(work.top + (work.bottom - work.top - windowHeight) / 2));
    SetWindowPos(hwnd_, nullptr, windowX, windowY, windowWidth, windowHeight, SWP_NOZORDER);
}

void SettingsWindow::showPage(int page) {
    page_ = page;
    for (const auto &row : rows_) {
        const int show = row.page == page ? SW_SHOW : SW_HIDE;
        ShowWindow(row.control, show);
        if (row.label) {
            ShowWindow(row.label, show);
        }
        if (row.note) {
            ShowWindow(row.note, show);
        }
    }
    refreshTranslate();
    ShowWindow(nnlm_, page == pageNamed(L"输入") ? SW_SHOW : SW_HIDE);
    ShowWindow(devlogExport_, page == pageNamed(L"输入") ? SW_SHOW : SW_HIDE);
    ShowWindow(devlogClear_, page == pageNamed(L"输入") ? SW_SHOW : SW_HIDE);
    for (HWND h : {syncStatus_, syncHost_, syncCodeLabel_, syncCode_, syncJoin_, syncUnpair_, syncTokenLabel_,
                   syncToken_, syncPing_}) {
        ShowWindow(h, page == pageNamed(L"跨设备") ? SW_SHOW : SW_HIDE);
    }
    if (page == pageNamed(L"跨设备")) {
        refreshSync();
    }
    for (HWND h : {webdavUrlLabel_, webdavUrl_, webdavUserLabel_, webdavUser_, webdavPassLabel_, webdavPass_,
                   webdavSave_, webdavTest_, webdavInsecure_, webdavKeyStatus_, webdavKeyShow_, webdavKeyCopy_,
                   webdavKeyGenerate_, webdavKeyImport_, webdavStatus_, webdavDict_, webdavCompact_,
                   webdavConfigUp_, webdavConfigDown_, webdavAuto_}) {
        ShowWindow(h, page == syncPage() ? SW_SHOW : SW_HIDE);
    }
    ShowWindow(webdavKeyInput_, page == syncPage() && webdavKeyInputVisible_ ? SW_SHOW : SW_HIDE);
    ShowWindow(webdavKeyImportConfirm_, page == syncPage() && webdavKeyInputVisible_ ? SW_SHOW : SW_HIDE);
    if (page == syncPage()) {
        refreshWebdavControls();
        updateWebdavHttpWarning();
        refreshWebdavStatus();
    } else {
        ShowWindow(webdavHttpWarning_, SW_HIDE);
    }
    ShowWindow(diagnostics_, page == pageNamed(L"常规") ? SW_SHOW : SW_HIDE);
    ShowWindow(updateCheck_, page == pageNamed(L"常规") ? SW_SHOW : SW_HIDE);
    ShowWindow(updateInstall_, page == pageNamed(L"常规") ? SW_SHOW : SW_HIDE);
    for (HWND h : {statsText_, statsChart_, statsRefresh_, statsClear_}) {
        ShowWindow(h, page == statsPage() ? SW_SHOW : SW_HIDE);
    }
    if (page == statsPage()) {
        refreshStats();
    }
    ShowWindow(voiceModel_, page == pageNamed(L"语音") ? SW_SHOW : SW_HIDE);
    ShowWindow(voiceDownload_, page == pageNamed(L"语音") ? SW_SHOW : SW_HIDE);
    for (HWND h : {wordList_, wordLabel_, word_, codeLabel_, code_, addWord_, removeWord_, importWords_, custom_}) {
        ShowWindow(h, page == customPage() ? SW_SHOW : SW_HIDE);
    }
    if (page == customPage()) {
        loadWords();
    }
}

void SettingsWindow::load() {
    const auto text = readFile(dataDir() + L"\\wowtype.conf");
    base_ = text ? Config::parse(*text) : Config();
    for (const auto &row : rows_) {
        const std::string value = base_.value(row.def->key);
        if (!row.choices.empty()) {
            // 选项以外的数（文件里写的 2000）：多一项「其他（2000 毫秒）」，上次加的先去掉
            while (SendMessageW(row.control, CB_GETCOUNT, 0, 0) > static_cast<LRESULT>(row.choices.size())) {
                SendMessageW(row.control, CB_DELETESTRING, row.choices.size(), 0);
            }
            const int n = std::atoi(value.c_str());
            const auto it = std::find_if(row.choices.begin(), row.choices.end(),
                                         [n](const IntChoice &c) { return c.value == n; });
            if (it == row.choices.end()) {
                SendMessageW(row.control, CB_ADDSTRING, 0,
                             reinterpret_cast<LPARAM>((L"其他（" + widen(value) + L" 毫秒）").c_str()));
            }
            SendMessageW(row.control, CB_SETCURSEL, it - row.choices.begin(), 0);
            continue;
        }
        switch (row.def->type) {
        case SettingType::Bool:
            SendMessageW(row.control, BM_SETCHECK, value == "True" ? BST_CHECKED : BST_UNCHECKED, 0);
            break;
        case SettingType::Enum: {
            const auto &values = row.def->values;
            const auto it = std::find(values.begin(), values.end(), value);
            SendMessageW(row.control, CB_SETCURSEL, it == values.end() ? 0 : it - values.begin(), 0);
            break;
        }
        default:
            SetWindowTextW(row.control, widen(value).c_str());
            break;
        }
    }
    apiKeyLoaded_ = readFile(dataDir() + L"\\translate.key").value_or("");
    while (!apiKeyLoaded_.empty() && (apiKeyLoaded_.back() == '\n' || apiKeyLoaded_.back() == '\r')) {
        apiKeyLoaded_.pop_back();
    }
    SetWindowTextW(apiKey_, widen(apiKeyLoaded_).c_str());
    syncTokenLoaded_ = readFile(dataDir() + L"\\sync-relay.key").value_or("");
    while (!syncTokenLoaded_.empty() && (syncTokenLoaded_.back() == '\n' || syncTokenLoaded_.back() == '\r')) {
        syncTokenLoaded_.pop_back();
    }
    SetWindowTextW(syncToken_, widen(syncTokenLoaded_).c_str());
    translate_.load(base_);
    syncTranslateControls();
    if (!webdavLoaded_) {
        webdavLoaded_ = true;
        refreshWebdav();
    }
    if (!lookApplied_.empty()) {
        applyLook(fromControls());  // 文件在别处改了主题、强调色
    }
}

Config SettingsWindow::fromControls() const {
    Config config = base_;
    for (const auto &row : rows_) {
        if (!row.choices.empty()) {
            // 选了「其他」（最后一项）是文件里原来的数，不改
            const LRESULT i = SendMessageW(row.control, CB_GETCURSEL, 0, 0);
            if (i >= 0 && static_cast<std::size_t>(i) < row.choices.size()) {
                config.setValue(row.def->key, std::to_string(row.choices[static_cast<std::size_t>(i)].value));
            }
            continue;
        }
        switch (row.def->type) {
        case SettingType::Bool:
            config.setValue(row.def->key,
                            SendMessageW(row.control, BM_GETCHECK, 0, 0) == BST_CHECKED ? "True" : "False");
            break;
        case SettingType::Enum: {
            const LRESULT i = SendMessageW(row.control, CB_GETCURSEL, 0, 0);
            if (i >= 0 && static_cast<std::size_t>(i) < row.def->values.size()) {
                config.setValue(row.def->key, row.def->values[static_cast<std::size_t>(i)]);
            }
            break;
        }
        default: {
            wchar_t buffer[2048] = {};
            GetWindowTextW(row.control, buffer, 2048);
            config.setValue(row.def->key, narrow(buffer));
            break;
        }
        }
    }
    // TranslateLocal、TranslateBaseUrl、TranslateModel：「翻译引擎」和它下面的框（自定义的两个框改了就记进 translate_）
    translate_.apply(config);
    return config;
}

void SettingsWindow::syncTranslateControls() {
    syncingTranslate_ = true;
    SendMessageW(engine_, CB_SETCURSEL, static_cast<WPARAM>(translate_.engine()), 0);
    SetWindowTextW(customUrl_, widen(translate_.customUrl()).c_str());
    SetWindowTextW(customModel_, widen(translate_.customModel()).c_str());
    SendMessageW(biliModel_, CB_RESETCONTENT, 0, 0);
    for (const auto &option : translate_.bilibiliOptions()) {
        SendMessageW(biliModel_, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(widen(option.second).c_str()));
    }
    SendMessageW(biliModel_, CB_SETCURSEL, static_cast<WPARAM>(translate_.bilibiliIndex()), 0);
    syncingTranslate_ = false;
    refreshTranslate();
}

void SettingsWindow::refreshTranslate() {
    const bool here = page_ == pageNamed(L"翻译");
    const translate::Engine engine = translate_.engine();
    const auto show = [](HWND h, bool visible) { ShowWindow(h, visible ? SW_SHOW : SW_HIDE); };
    for (HWND h : {engineLabel_, engine_, engineNote_}) {
        show(h, here);
    }
    const bool local = here && engine == translate::Engine::Local;
    for (const auto &row : rows_) {
        if (isLocalTranslateKey(row.def->key)) {
            show(row.control, local);
            show(row.label, local);
        }
    }
    show(localModel_, local);
    for (HWND h : {biliModelLabel_, biliModel_, biliNote_, biliTest_, biliTestResult_}) {
        show(h, here && engine == translate::Engine::Bilibili);
    }
    for (HWND h : {customUrlLabel_, customUrl_, apiKeyLabel_, apiKey_, customModelLabel_, customModel_, customTest_,
                   customTestResult_}) {
        show(h, here && engine == translate::Engine::Custom);
    }
    SetWindowTextW(engineNote_, widen(translate::engines()[static_cast<std::size_t>(engine)].note).c_str());
}

void SettingsWindow::testTranslate(bool bilibili) {
    // 和 Linux 的 on_test_translate、macOS 的 testTranslate 一样：用「你好」试一下，跟着「译成」和「正式语气」
    stopTranslateTest();
    const Config config = fromControls();
    HWND result = bilibili ? biliTestResult_ : customTestResult_;
    std::string base;
    std::string model;
    std::string keyFile;
    if (bilibili) {
        // 哔哩哔哩不带 Key（核心看到它的地址也不带）
        base = translate::kBilibiliUrl;
        model = translate_.bilibiliSelected();
    } else {
        base = config.value("TranslateBaseUrl");
        model = config.value("TranslateModel");
        if (base.empty() || model.empty()) {
            SetWindowTextW(result, L"先填接口地址和模型");
            return;
        }
        // 用框里的 Key：没保存过（和 translate.key 不一样）时先写进一个临时文件，测完删掉
        wchar_t buffer[1024] = {};
        GetWindowTextW(apiKey_, buffer, 1024);
        const std::string key = narrow(buffer);
        if (key == apiKeyLoaded_) {
            keyFile = key.empty() ? std::string() : narrow(dataDir() + L"\\translate.key");
        } else if (!key.empty()) {
            CreateDirectoryW(dataDir().c_str(), nullptr);
            testKeyFile_ = dataDir() + L"\\translate.key.test";
            if (!writeFile(testKeyFile_, key + "\n")) {
                testKeyFile_.clear();
                SetWindowTextW(result, L"✗ 写不了临时的 Key 文件");
                return;
            }
            keyFile = narrow(testKeyFile_);
        }
    }
    testTranslator_ = wowtype_translate_new();
    wowtype_translate_configure(testTranslator_, base.c_str(), model.c_str(), config.value("TranslateTarget").c_str(),
                                config.flag("TranslateFormal"), keyFile.empty() ? nullptr : keyFile.c_str());
    wowtype_translate_configure_local(testTranslator_, "", "", 0);
    if (!wowtype_translate_ready(testTranslator_)) {
        stopTranslateTest();
        SetWindowTextW(result, L"先填接口地址和模型");
        return;
    }
    testResult_ = result;
    testStarted_ = GetTickCount64();
    EnableWindow(biliTest_, FALSE);
    EnableWindow(customTest_, FALSE);
    SetWindowTextW(result, L"正在连接…");
    wowtype_translate_start(testTranslator_, "你好");
    SetTimer(hwnd_, kTimerTranslateTest, 100, nullptr);
}

void SettingsWindow::pollTranslateTest() {
    if (!testTranslator_) {
        stopTranslateTest();
        return;
    }
    const ULONGLONG elapsed = GetTickCount64() - testStarted_;
    switch (wowtype_translate_poll(testTranslator_)) {
    case WOWTYPE_TRANSLATE_DONE: {
        const char *text = wowtype_translate_text(testTranslator_);
        finishTranslateTest(text && *text ? translate::testSummary(text, static_cast<double>(elapsed) / 1000.0)
                                          : std::string("✗ 服务返回了空的译文"));
        break;
    }
    case WOWTYPE_TRANSLATE_ERROR: {
        const char *error = wowtype_translate_error(testTranslator_);
        finishTranslateTest("✗ " + std::string(error && *error ? error : "出错了"));
        break;
    }
    default:
        if (elapsed > kTranslateTestTimeoutMs) {
            wowtype_translate_cancel(testTranslator_);
            finishTranslateTest("✗ 请求超时");
        }
        break;
    }
}

void SettingsWindow::finishTranslateTest(const std::string &message) {
    HWND result = testResult_;
    stopTranslateTest();
    if (result) {
        SetWindowTextW(result, widen(message).c_str());
    }
}

void SettingsWindow::stopTranslateTest() {
    KillTimer(hwnd_, kTimerTranslateTest);
    if (testTranslator_) {
        wowtype_translate_free(testTranslator_);
        testTranslator_ = nullptr;
    }
    if (!testKeyFile_.empty()) {
        DeleteFileW(testKeyFile_.c_str());
        testKeyFile_.clear();
    }
    testResult_ = nullptr;
    EnableWindow(biliTest_, TRUE);
    EnableWindow(customTest_, TRUE);
}

bool SettingsWindow::save() {
    CreateDirectoryW(dataDir().c_str(), nullptr);
    const std::wstring path = dataDir() + L"\\wowtype.conf";
    const Config wanted = fromControls();
    const auto current = readFile(path);
    const std::string text = wanted.merged(base_, current ? &*current : nullptr);
    if (!current || text != *current) {
        if (!writeFile(path, text)) {
            SetWindowTextW(status_, L"保存失败：写不了设置文件");
            return false;
        }
    }
    wchar_t buffer[1024] = {};
    GetWindowTextW(apiKey_, buffer, 1024);
    const std::string key = narrow(buffer);
    if (key != apiKeyLoaded_) {
        if (!writeFile(dataDir() + L"\\translate.key", key.empty() ? std::string() : key + "\n")) {
            SetWindowTextW(status_, L"保存失败：写不了 translate.key");
            return false;
        }
        apiKeyLoaded_ = key;
    }
    if (!saveSyncToken()) {
        SetWindowTextW(status_, L"保存失败：写不了 sync-relay.key");
        return false;
    }
    // 读回来：写进去的就是窗口里的（数字夹到范围里、写错的快捷键保持原样）
    load();
    // 跨设备复制粘贴或 WebDAV 自动同步开着：后台进程要在（登录时自己起）；都关了就不再自己起，
    // 开着的那个看到设置变了会退
    updateAgentFromConfig(base_);
    SetWindowTextW(status_, L"已保存，下一次按键时生效");
    return true;
}

void SettingsWindow::loadWords() {
    words_ = CustomWords(readFile(dataDir() + L"\\custom.tsv"));
    SendMessageW(wordList_, LVM_DELETEALLITEMS, 0, 0);
    int i = 0;
    for (const auto &entry : words_.entries()) {
        const std::wstring code = widen(entry.code);
        const std::wstring word = widen(CustomWords::shown(entry.word));
        LVITEMW item{};
        item.mask = LVIF_TEXT;
        item.iItem = i;
        item.pszText = const_cast<wchar_t *>(code.c_str());
        SendMessageW(wordList_, LVM_INSERTITEMW, 0, reinterpret_cast<LPARAM>(&item));
        item.iSubItem = 1;
        item.pszText = const_cast<wchar_t *>(word.c_str());
        SendMessageW(wordList_, LVM_SETITEMTEXTW, i, reinterpret_cast<LPARAM>(&item));
        ++i;
    }
}

bool SettingsWindow::saveWords() {
    CreateDirectoryW(dataDir().c_str(), nullptr);
    if (!writeFile(dataDir() + L"\\custom.tsv", words_.text())) {
        SetWindowTextW(status_, L"保存失败：写不了 custom.tsv");
        return false;
    }
    loadWords();
    return true;
}

void SettingsWindow::wordChanged() {
    // 编码框没自己改过：照词库猜拼音（和 Linux、macOS 设置一样，词库没有的字猜不出就空着）
    if (codeTouched_) {
        return;
    }
    if (!lexicon_) {
        lexicon_ = readFile(installDir() + L"\\data\\lexicon.tsv").value_or("");
    }
    wchar_t buffer[1024] = {};
    GetWindowTextW(word_, buffer, 1024);
    const auto guess = CustomWords::guessPinyin(narrow(buffer), *lexicon_);
    settingCode_ = true;
    SetWindowTextW(code_, guess ? widen(*guess).c_str() : L"");
    settingCode_ = false;
}

void SettingsWindow::addWord() {
    wchar_t buffer[1024] = {};
    GetWindowTextW(word_, buffer, 1024);
    const std::string word = narrow(buffer);
    GetWindowTextW(code_, buffer, 1024);
    const std::string rawCode = narrow(buffer);
    if (!CustomWords::isValidWord(word)) {
        SetWindowTextW(status_, L"词不能空，也不能有 TAB（换行写成 \\n）");
        return;
    }
    const auto code = CustomWords::normalizeCode(rawCode);
    if (!code) {
        SetWindowTextW(status_, L"编码要是拼音（ni hao）或者字母（mail）");
        return;
    }
    const bool replaced = words_.add(*code, word);
    if (saveWords()) {
        SetWindowTextW(word_, L"");
        settingCode_ = true;
        SetWindowTextW(code_, L"");
        settingCode_ = false;
        codeTouched_ = false;
        SetWindowTextW(status_, replaced ? L"换了编码，下一次按键时生效" : L"加好了，下一次按键时生效");
    }
}

void SettingsWindow::removeWord() {
    const auto selected = static_cast<int>(SendMessageW(wordList_, LVM_GETNEXTITEM, static_cast<WPARAM>(-1), LVNI_SELECTED));
    const auto entries = words_.entries();
    if (selected < 0 || static_cast<std::size_t>(selected) >= entries.size()) {
        SetWindowTextW(status_, L"先在列表里选一个词");
        return;
    }
    words_.remove(entries[static_cast<std::size_t>(selected)].word);
    if (saveWords()) {
        SetWindowTextW(status_, L"删掉了，下一次按键时生效");
    }
}

void SettingsWindow::importWords() {
    wchar_t file[MAX_PATH * 2] = {};
    OPENFILENAMEW open{};
    open.lStructSize = sizeof open;
    open.hwndOwner = hwnd_;
    open.lpstrFilter = L"自定义词（*.tsv;*.txt）\0*.tsv;*.txt\0所有文件\0*.*\0";
    open.lpstrFile = file;
    open.nMaxFile = static_cast<DWORD>(std::size(file));
    open.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    if (!GetOpenFileNameW(&open)) {
        return;
    }
    const auto text = readFile(file);
    const auto incoming = CustomWords::parseImport(text.value_or(""));
    const auto counts = words_.merge(incoming);
    if (saveWords()) {
        SetWindowTextW(status_, (L"导入：新增 " + std::to_wstring(counts.first) + L" 个，更新 " +
                                 std::to_wstring(counts.second) + L" 个")
                                    .c_str());
    }
}

namespace {

/// 文件的摘要（BCRYPT_MD5_ALGORITHM、BCRYPT_SHA256_ALGORITHM，小写十六进制）；读不了是空串。
std::string hashFile(const std::wstring &path, LPCWSTR algorithmName) {
    BCRYPT_ALG_HANDLE algorithm = nullptr;
    BCRYPT_HASH_HANDLE hash = nullptr;
    std::string out;
    if (BCryptOpenAlgorithmProvider(&algorithm, algorithmName, nullptr, 0) != 0) {
        return out;
    }
    if (BCryptCreateHash(algorithm, &hash, nullptr, 0, nullptr, 0, 0) == 0) {
        std::ifstream in(path, std::ios::binary);
        std::vector<char> buffer(1 << 20);
        bool ok = static_cast<bool>(in);
        while (ok && in) {
            in.read(buffer.data(), static_cast<std::streamsize>(buffer.size()));
            const auto n = static_cast<ULONG>(in.gcount());
            if (n > 0 && BCryptHashData(hash, reinterpret_cast<PUCHAR>(buffer.data()), n, 0) != 0) {
                ok = false;
            }
        }
        DWORD length = 0;
        ULONG got = 0;
        BCryptGetProperty(algorithm, BCRYPT_HASH_LENGTH, reinterpret_cast<PUCHAR>(&length), sizeof length, &got, 0);
        std::vector<unsigned char> digest(length);
        if (ok && length > 0 && BCryptFinishHash(hash, digest.data(), length, 0) == 0) {
            for (const unsigned char b : digest) {
                char hex[3];
                std::snprintf(hex, sizeof hex, "%02x", b);
                out += hex;
            }
        }
        BCryptDestroyHash(hash);
    }
    BCryptCloseAlgorithmProvider(algorithm, 0);
    return out;
}

/// 用系统自带的 tar.exe（Windows 10 1803 起有，认 zip）解包；不弹黑框。
bool runTar(const std::wstring &archive, const std::wstring &dir, const std::wstring &member) {
    wchar_t system[MAX_PATH] = {};
    GetSystemDirectoryW(system, MAX_PATH);
    std::wstring command = L"\"" + std::wstring(system) + L"\\tar.exe\" -xf \"" + archive + L"\" -C \"" + dir + L"\"";
    if (!member.empty()) {
        command += L" " + member;
    }
    STARTUPINFOW startup{};
    startup.cb = sizeof startup;
    PROCESS_INFORMATION process{};
    if (!CreateProcessW(nullptr, command.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &startup,
                        &process)) {
        return false;
    }
    WaitForSingleObject(process.hProcess, INFINITE);
    DWORD code = 1;
    GetExitCodeProcess(process.hProcess, &code);
    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    return code == 0;
}

/// 在 dir 里（含子目录）找模型（.xnet）和词表，拷到 target；返回拷了几个。
int collectVoiceFiles(const std::wstring &dir, const std::wstring &target) {
    int copied = 0;
    WIN32_FIND_DATAW found{};
    HANDLE find = FindFirstFileW((dir + L"\\*").c_str(), &found);
    if (find == INVALID_HANDLE_VALUE) {
        return 0;
    }
    do {
        const std::wstring name = found.cFileName;
        if (name == L"." || name == L"..") {
            continue;
        }
        const std::wstring path = dir + L"\\" + name;
        if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            copied += collectVoiceFiles(path, target);
        } else if ((name.size() > 5 && name.compare(name.size() - 5, 5, L".xnet") == 0) ||
                   name == L"dict.decoder.utf8.txt") {
            copied += CopyFileW(path.c_str(), (target + L"\\" + name).c_str(), FALSE) ? 1 : 0;
        }
    } while (FindNextFileW(find, &found));
    FindClose(find);
    return copied;
}

void removeTree(const std::wstring &dir) {
    WIN32_FIND_DATAW found{};
    HANDLE find = FindFirstFileW((dir + L"\\*").c_str(), &found);
    if (find != INVALID_HANDLE_VALUE) {
        do {
            const std::wstring name = found.cFileName;
            if (name == L"." || name == L"..") {
                continue;
            }
            const std::wstring path = dir + L"\\" + name;
            if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
                removeTree(path);
            } else {
                DeleteFileW(path.c_str());
            }
        } while (FindNextFileW(find, &found));
        FindClose(find);
    }
    RemoveDirectoryW(dir.c_str());
}

/// 下载进度：每过一个百分点给窗口发一次（窗口在状态栏里写「语音模型：已下载 x%」）。
std::function<void(unsigned long long, unsigned long long)> reportProgress(HWND window, const wchar_t *what) {
    auto last = std::make_shared<int>(-1);
    return [window, what, last](unsigned long long done, unsigned long long total) {
        const int percent = total > 0 ? static_cast<int>(100ULL * done / total) : -1;
        if (percent >= 0 && percent != *last) {
            *last = percent;
            auto *text = new std::wstring(std::wstring(what) + L"：已下载 " + std::to_wstring(percent) + L"%");
            PostMessageW(window, kMessageProgress, 0, reinterpret_cast<LPARAM>(text));
        }
    };
}

/// llama-server 在不在：设置里写了路径、PATH 里有、数据目录的 llama\ 里有（和核心找的顺序一样）。
bool llamaServerFound(const std::wstring &dir, const std::string &configured) {
    if (!configured.empty()) {
        return GetFileAttributesW(widen(configured).c_str()) != INVALID_FILE_ATTRIBUTES;
    }
    wchar_t found[MAX_PATH] = {};
    if (SearchPathW(nullptr, L"llama-server.exe", nullptr, MAX_PATH, found, nullptr) > 0) {
        return true;
    }
    return GetFileAttributesW((dir + L"\\llama\\llama-server.exe").c_str()) != INVALID_FILE_ATTRIBUTES;
}

} // namespace

void SettingsWindow::downloadLocalModel() {
    if (downloading_) {
        return;
    }
    if (MessageBoxW(hwnd_,
                    L"本地翻译用腾讯混元 Hy-MT3 1.8B（1.35 GB，Apache-2.0 许可），从 Hugging Face 下载，WowType 不分发它。\n"
                    L"以前下载过上一代 HY-MT 1.5 的，新的下好以后会删掉它，下载期间照旧用它翻译。\n"
                    L"找不到 llama-server 时一起下载 llama.cpp 官方的 Windows 程序（MIT 许可）。继续吗？",
                    L"下载本地翻译模型", MB_OKCANCEL | MB_ICONINFORMATION) != IDOK) {
        return;
    }
    downloading_ = true;
    EnableWindow(localModel_, FALSE);
    SetWindowTextW(status_, L"正在下载本地翻译模型……");
    const std::wstring dir = dataDir();
    const Config config = fromControls();
    std::wstring model = widen(config.value("TranslateLocalModel"));
    const bool defaultPlace = model.empty();
    if (defaultPlace) {
        model = dir + L"\\models\\" + widen(kLocalModelFile);
    }
    const bool needLlama = !llamaServerFound(dir, config.value("TranslateLlamaServer"));
    HWND window = hwnd_;
    std::thread([dir, model, defaultPlace, needLlama, window] {
        auto *result = new std::wstring(L"本地翻译模型装好了，在这一页打开「互译」、翻译引擎选「本地翻译（离线）」就能用");
        CreateDirectoryW(dir.c_str(), nullptr);
        if (GetFileAttributesW(model.c_str()) == INVALID_FILE_ATTRIBUTES) {
            const auto slash = model.find_last_of(L"\\/");
            if (slash != std::wstring::npos) {
                SHCreateDirectoryExW(nullptr, model.substr(0, slash).c_str(), nullptr);
            }
            // 先下成 .download（断了留着 .download.part，下次接着下），校验过了才改成模型的名字
            const std::wstring staged = model + L".download";
            std::string error;
            if (!win::httpDownload(kLocalModelUrl, staged, reportProgress(window, L"本地翻译模型"), &error)) {
                *result = L"下载模型失败：" + widen(error);
            } else if (hashFile(staged, BCRYPT_SHA256_ALGORITHM) != kLocalModelSha256) {
                DeleteFileW(staged.c_str());
                *result = L"下载的模型校验不对（SHA256 不一致），已删除，请重试";
            } else if (!MoveFileExW(staged.c_str(), model.c_str(), MOVEFILE_REPLACE_EXISTING)) {
                *result = L"模型下好了，但放不到 " + model;
            }
        }
        if (defaultPlace) {
            removeLegacyModel(dir);
        }
        if (needLlama && result->find(L"装好了") != std::wstring::npos) {
            const std::wstring zip = dir + L"\\llama.zip";
            const std::wstring target = dir + L"\\llama";
            CreateDirectoryW(target.c_str(), nullptr);
            std::string error;
            if (!win::httpDownload(kLlamaUrl, zip, reportProgress(window, L"llama-server"), &error)) {
                *result = L"模型装好了，但下载 llama-server 失败：" + widen(error);
            } else if (hashFile(zip, BCRYPT_SHA256_ALGORITHM) != kLlamaSha256) {
                *result = L"下载的 llama-server 校验不对，已删除，请重试";
            } else if (!runTar(zip, target, L"")) {
                *result = L"解开 llama-server 失败（要 Windows 10 1803 以后自带的 tar.exe）";
            }
            DeleteFileW(zip.c_str());
        }
        PostMessageW(window, kMessageLocalDone, 0, reinterpret_cast<LPARAM>(result));
    }).detach();
}

// ---------------------------------------------------------------- 跨设备复制粘贴（docs/SYNC.md）
//
// 设置窗口只管配对和设置；收发在后台进程里（同一个程序带 --sync-agent，见 runSyncAgent）：输入法是加载进
// 每个应用进程的 DLL，不能每个进程各起一份。配对走核心的 wowtype_sync_pair_*，和 Linux、macOS 是同一套代码。

namespace {

std::wstring syncStateFile() { return dataDir() + L"\\sync.json"; }
std::wstring syncRelayKeyFile() { return dataDir() + L"\\sync-relay.key"; }

/// ClipboardSyncDeviceName 留空时用电脑名
std::string syncDeviceName(const Config &config) {
    std::string name = config.value("ClipboardSyncDeviceName");
    if (name.empty()) {
        wchar_t buffer[MAX_COMPUTERNAME_LENGTH + 1] = {};
        DWORD size = MAX_COMPUTERNAME_LENGTH + 1;
        if (GetComputerNameW(buffer, &size)) {
            name = narrow(buffer);
        }
    }
    return name;
}

/// 配对文件里记着的：配没配对、和谁配的（顿号隔开）。不读密钥。
std::pair<bool, std::wstring> syncPaired() {
    const std::string state = narrow(syncStateFile());
    const char *text = wowtype_sync_paired(state.c_str());
    Json json;
    if (!text || !parseJson(text, json)) {
        return {false, L""};
    }
    const Json *paired = json.field("paired");
    std::wstring names;
    if (const Json *devices = json.field("devices")) {
        for (const Json &device : devices->items) {
            names += (names.empty() ? L"" : L"、") + widen(device.str());
        }
    }
    return {paired && paired->truthy(), names};
}

} // namespace

void SettingsWindow::refreshSync(const wchar_t *note) {
    const auto [paired, names] = syncPaired();
    const bool busy = syncPairing_ != nullptr || syncPinging_;
    std::wstring text;
    if (note) {
        text = note;
    } else if (paired) {
        text = names.empty() ? L"已经配对" : L"已经和 " + names + L" 配对";
    } else {
        text = L"还没有配对：在一台设备上显示配对码，在另一台上输入。";
    }
    SetWindowTextW(syncStatus_, text.c_str());
    SetWindowTextW(syncHost_, syncHosting_ ? L"取消" : L"显示配对码（在另一台设备上输入）");
    EnableWindow(syncHost_, syncHosting_ || !busy);
    EnableWindow(syncCode_, !busy);
    EnableWindow(syncJoin_, !busy);
    EnableWindow(syncPing_, !busy);
    EnableWindow(syncUnpair_, paired && !busy);
}

/// 访问口令框里的和文件里的不一样就写文件（空的删掉）。配对、测试之前也要先写：核心从文件里读。
bool SettingsWindow::saveSyncToken() {
    wchar_t buffer[1024] = {};
    GetWindowTextW(syncToken_, buffer, 1024);
    const std::string token = narrow(buffer);
    if (token == syncTokenLoaded_) {
        return true;
    }
    CreateDirectoryW(dataDir().c_str(), nullptr);
    if (token.empty()) {
        DeleteFileW(syncRelayKeyFile().c_str());
    } else if (!writeFile(syncRelayKeyFile(), token + "\n")) {
        return false;
    }
    syncTokenLoaded_ = token;
    return true;
}

bool SettingsWindow::startSyncPairing(bool host) {
    if (syncPairing_ || syncPinging_) {
        return false;
    }
    if (!saveSyncToken()) {
        SetWindowTextW(status_, L"写不了 sync-relay.key");
        return false;
    }
    CreateDirectoryW(dataDir().c_str(), nullptr);
    const Config config = fromControls();
    const std::string state = narrow(syncStateFile());
    const std::string name = syncDeviceName(config);
    const std::string relay = config.value("ClipboardSyncRelayUrl");
    const std::string key = narrow(syncRelayKeyFile());
    WowtypeSyncPairConfig pair{};
    pair.size = sizeof(pair);
    pair.state_file = state.c_str();
    pair.device_name = name.c_str();
    pair.lan = config.flag("ClipboardSyncLan") ? 1 : 0;
    pair.relay_url = relay.c_str();
    pair.relay_key_file = key.c_str();
    if (host) {
        syncPairing_ = wowtype_sync_pair_host(&pair);
    } else {
        wchar_t buffer[64] = {};
        GetWindowTextW(syncCode_, buffer, 64);
        const std::string code = narrow(buffer);
        syncPairing_ = wowtype_sync_pair_join(&pair, code.c_str());
    }
    if (!syncPairing_) {
        SetWindowTextW(status_, L"这个版本没带跨设备复制粘贴");
        return false;
    }
    syncHosting_ = host;
    SetTimer(hwnd_, kTimerSyncPair, 200, nullptr);
    refreshSync(host ? L"正在准备配对码……" : L"正在找另一台设备……");
    return true;
}

void SettingsWindow::hostSyncPairing() {
    if (syncHosting_) {
        // 「取消」
        stopSyncPairing();
        refreshSync();
        return;
    }
    startSyncPairing(true);
}

void SettingsWindow::joinSyncPairing() {
    startSyncPairing(false);
}

void SettingsWindow::pollSyncPairing() {
    if (!syncPairing_) {
        KillTimer(hwnd_, kTimerSyncPair);
        return;
    }
    const int state = wowtype_sync_pairing_state(syncPairing_);
    const std::wstring text = widen(wowtype_sync_pairing_text(syncPairing_));
    if (state == WOWTYPE_SYNC_PAIR_STARTING) {
        return;
    }
    if (state == WOWTYPE_SYNC_PAIR_WAITING) {
        const std::wstring code = text.size() == 6 ? text.substr(0, 3) + L" " + text.substr(3) : text;
        refreshSync((L"配对码 " + code + L"：在另一台设备的 WowType 设置里输入，5 分钟内有效。").c_str());
        return;
    }
    const bool done = state == WOWTYPE_SYNC_PAIR_DONE;
    stopSyncPairing();
    if (done) {
        SetWindowTextW(syncCode_, L"");
        SetWindowTextW(status_, (L"已经和 " + text + L" 配对").c_str());
    } else {
        SetWindowTextW(status_, text.c_str());
    }
    refreshSync();
}

/// 放掉正在走的配对（还在等的话就是取消）。
void SettingsWindow::stopSyncPairing() {
    KillTimer(hwnd_, kTimerSyncPair);
    if (syncPairing_) {
        wowtype_sync_pairing_free(syncPairing_);
        syncPairing_ = nullptr;
    }
    syncHosting_ = false;
}

void SettingsWindow::unpairSync() {
    if (MessageBoxW(hwnd_,
                    L"这台设备不再收到别的设备复制的内容，也不再把这里复制的发出去。\n"
                    L"别的设备之间不受影响；以后想恢复，重新配一次对就行。",
                    L"取消配对？", MB_OKCANCEL | MB_ICONQUESTION) != IDOK) {
        return;
    }
    const std::string state = narrow(syncStateFile());
    SetWindowTextW(status_, wowtype_sync_unpair(state.c_str()) == 0 ? L"已取消配对" : L"配对文件改不了");
    refreshSync();
}

void SettingsWindow::pingSyncRelay() {
    if (syncPairing_ || syncPinging_) {
        return;
    }
    if (!saveSyncToken()) {
        SetWindowTextW(status_, L"写不了 sync-relay.key");
        return;
    }
    const std::string relay = fromControls().value("ClipboardSyncRelayUrl");
    if (relay.empty()) {
        SetWindowTextW(status_, L"先填中转服务的地址");
        return;
    }
    syncPinging_ = true;
    SetWindowTextW(status_, L"正在连接中转服务……");
    refreshSync();
    const std::string key = narrow(syncRelayKeyFile());
    HWND window = hwnd_;
    // 要连网，放后台线程；结果用消息带回来
    std::thread([relay, key, window] {
        auto *result = new std::wstring(L"中转服务连得上，访问口令也对");
        if (wowtype_sync_ping(relay.c_str(), key.c_str()) != 0) {
            *result = widen(wowtype_last_error());
        }
        PostMessageW(window, kMessageSyncPing, 0, reinterpret_cast<LPARAM>(result));
    }).detach();
}

// ---------------------------------------------------------------- WebDAV 数据同步（「同步」页）
//
// 设置窗口只收集地址、用户名和开关，真正同步都在同目录的 wowtype-sync.exe 里跑。密码、同步密钥永远不放命令行：
// 密码写进临时目录的 webdav.pass 经 --pass-file 传，导入密钥写进临时文件经 --import-file 传，跑完就删。

std::wstring SettingsWindow::webdavHelper() const { return webdavHelperFile(); }

void SettingsWindow::setWebdavStatus(const std::wstring &text) { SetWindowTextW(webdavStatus_, text.c_str()); }

void SettingsWindow::refreshWebdav() {
    const std::string text = readFile(webdavStateFile()).value_or("");
    const datasync::WebdavState state = datasync::parseWebdavState(text);
    SetWindowTextW(webdavUrl_, widen(datasync::webdavPublicUrl(state.url)).c_str());
    SetWindowTextW(webdavUser_, widen(state.username).c_str());
    SetWindowTextW(webdavPass_, L"");
    SendMessageW(webdavInsecure_, BM_SETCHECK, state.insecureTls ? BST_CHECKED : BST_UNCHECKED, 0);
    // 还没有状态文件时和新装一样默认打开（文件不存在不会因此起代理，dataSyncEnabled 要求文件在）。
    SendMessageW(webdavAuto_, BM_SETCHECK, (!state.parsed || state.autoSync) ? BST_CHECKED : BST_UNCHECKED, 0);
    webdavKeyShown_.clear();
    refreshWebdavKeyRow();
    updateWebdavHttpWarning();
    const bool password = datasync::webdavHasPassword(readFile(webdavPassFile()).value_or(""));
    const bool key = fileExists(webdavKeyFile());
    setWebdavStatus(widen(datasync::webdavStatusSummary(state, password, key)));
    refreshWebdavControls();
}

void SettingsWindow::refreshWebdavStatus() {
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        refreshWebdavControls();
        return;
    }
    if (webdavBusy_) {
        return;
    }
    const std::string helper = narrow(webdavHelper());
    const std::string state = narrow(webdavStateFile());
    const std::string data = narrow(dataDir());
    const std::string conf = narrow(webdavConfFile());
    const auto args = datasync::buildWebdavCommand(helper, "webdav-status", state, data, conf);
    runWebdav(args, L"正在读取同步状态…", [this](bool ok, const std::string &output) {
        if (!ok) {
            setWebdavStatus(L"读取同步状态失败：" + widen(datasync::webdavResult(output).second));
            return;
        }
        Json json;
        if (!parseJson(output, json)) {
            setWebdavStatus(L"同步工具回的状态读不懂");
            return;
        }
        const datasync::WebdavState state = datasync::parseWebdavState(output);
        SendMessageW(webdavAuto_, BM_SETCHECK, state.autoSync ? BST_CHECKED : BST_UNCHECKED, 0);
        SendMessageW(webdavInsecure_, BM_SETCHECK, state.insecureTls ? BST_CHECKED : BST_UNCHECKED, 0);
        const bool password = datasync::webdavHasPassword(readFile(webdavPassFile()).value_or(""));
        const bool key = fileExists(webdavKeyFile());
        setWebdavStatus(widen(datasync::webdavStatusSummary(state, password, key)));
        refreshWebdavKeyRow();
        updateAgentFromConfig(base_);
    }, {}, 30000);
}

void SettingsWindow::refreshWebdavControls() {
    const bool helper = fileExists(webdavHelper());
    const bool enabled = helper && !webdavBusy_;
    for (HWND button : {webdavSave_, webdavTest_, webdavKeyShow_, webdavKeyCopy_, webdavKeyGenerate_, webdavKeyImport_,
                        webdavKeyImportConfirm_, webdavDict_, webdavCompact_, webdavConfigUp_, webdavConfigDown_}) {
        EnableWindow(button, enabled);
    }
    for (HWND edit : {webdavUrl_, webdavUser_, webdavPass_, webdavKeyInput_}) {
        EnableWindow(edit, enabled);
    }
    // 自动同步、自签名两个开关有同步工具时走 webdav-set（命令行拿本机锁），没有工具时直接写状态文件。
    EnableWindow(webdavAuto_, !webdavBusy_);
    EnableWindow(webdavInsecure_, !webdavBusy_);
}

void SettingsWindow::refreshWebdavKeyRow() {
    std::wstring text;
    if (!webdavKeyShown_.empty()) {
        text = widen(webdavKeyShown_);
        SetWindowTextW(webdavKeyShow_, L"隐藏");
    } else {
        text = fileExists(webdavKeyFile()) ? L"已生成（•••• ••••，点「显示」查看，点「复制」复制）" : L"还没有同步密钥";
        SetWindowTextW(webdavKeyShow_, L"显示");
    }
    SetWindowTextW(webdavKeyStatus_, (L"同步密钥：" + text).c_str());
}

void SettingsWindow::updateWebdavHttpWarning() {
    const std::wstring url = controlText(webdavUrl_);
    const bool http = url.size() >= 7 && _wcsnicmp(url.c_str(), L"http://", 7) == 0;
    ShowWindow(webdavHttpWarning_, page_ == syncPage() && http ? SW_SHOW : SW_HIDE);
}

void SettingsWindow::updateAgentFromConfig(const Config &config) {
    const auto state = readFile(webdavStateFile());
    setSyncAgent(datasync::dataSyncEnabled(config, state.value_or("")));
}

void SettingsWindow::saveWebdav() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const std::wstring password = controlText(webdavPass_);
    const std::string cleanUrl = trimmed(narrow(controlText(webdavUrl_)));
    const std::string cleanUser = trimmed(narrow(controlText(webdavUser_)));
    const std::string cleanPassword = narrow(password);
    if (!startsWithIgnoreCase(cleanUrl, "http://") && !startsWithIgnoreCase(cleanUrl, "https://")) {
        setWebdavStatus(L"WebDAV 地址要以 http:// 或 https:// 开头");
        return;
    }
    if (datasync::webdavPublicUrl(cleanUrl) != cleanUrl) {
        setWebdavStatus(L"地址里不要写用户名或密码，分开填在下面");
        return;
    }
    if (cleanUser.empty()) {
        setWebdavStatus(L"先填 WebDAV 用户名");
        return;
    }
    if (cleanPassword.find_first_of("\r\n") != std::string::npos) {
        setWebdavStatus(L"密码不能含换行");
        return;
    }
    std::vector<std::string> extra;
    std::wstring cleanup;
    // 只输空白算没填（和 macOS 一样）；密码本身不 trim，首尾空格是合法的。
    if (cleanPassword.find_first_not_of(" \t") != std::string::npos) {
        cleanup = makeTempSecretDir(L"wowtype-webdav-");
        const std::wstring file = cleanup.empty() ? std::wstring() : cleanup + L"\\webdav.pass";
        if (file.empty() || !writeFile(file, cleanPassword + "\n")) {
            removeTempDir(cleanup);
            setWebdavStatus(L"临时密码文件写不了");
            return;
        }
        extra = {"--pass-file", narrow(file)};
    } else if (!datasync::webdavHasPassword(readFile(webdavPassFile()).value_or(""))) {
        setWebdavStatus(L"先填 WebDAV 密码");
        return;
    }
    const bool insecure = SendMessageW(webdavInsecure_, BM_GETCHECK, 0, 0) == BST_CHECKED;
    const auto args = datasync::buildWebdavCommand(
        narrow(webdavHelper()), "webdav-set", narrow(webdavStateFile()), narrow(dataDir()),
        narrow(webdavConfFile()), cleanUrl, cleanUser, insecure, extra);
    runWebdav(
        args, L"正在保存并连接 WebDAV…",
        [this](bool ok, const std::string &output) {
            const auto [success, message] = datasync::webdavResult(output);
            if (!ok || !success) {
                setWebdavStatus(L"保存失败：" + widen(message.empty() ? "同步工具没有回话" : message));
                return;
            }
            SetWindowTextW(webdavPass_, L"");
            refreshWebdav();
            updateAgentFromConfig(base_);
            setWebdavStatus(L"WebDAV 设置已保存，连接正常");
        },
        cleanup, 180000);
}

void SettingsWindow::testWebdav() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-test",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()));
    runWebdav(args, L"正在测试连接…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        if (ok && success) {
            setWebdavStatus(L"连接正常，认证也对");
        } else {
            setWebdavStatus(L"连接失败：" + widen(message.empty() ? "同步工具没有回话" : message));
        }
    }, {}, 180000);
}

void SettingsWindow::showWebdavKey() {
    if (webdavBusy_) {
        return;
    }
    if (!webdavKeyShown_.empty()) {
        webdavKeyShown_.clear();
        refreshWebdavKeyRow();
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-key",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--show"});
    runWebdav(args, L"正在读取同步密钥…", [this](bool ok, const std::string &output) {
        std::string key = output;
        while (!key.empty() && (key.back() == '\n' || key.back() == '\r')) {
            key.pop_back();
        }
        if (!ok || key.empty()) {
            setWebdavStatus(L"读取同步密钥失败：" + widen(datasync::webdavResult(output).second));
            return;
        }
        webdavKeyShown_ = key;
        refreshWebdavKeyRow();
        setWebdavStatus(L"已显示同步密钥（只在本机，不会上传）");
    }, {}, 30000);
}

void SettingsWindow::copyWebdavKey() {
    if (webdavBusy_) {
        return;
    }
    if (!webdavKeyShown_.empty()) {
        setWebdavStatus(writeClipboardText(hwnd_, webdavKeyShown_) ? L"已复制同步密钥" : L"复制失败");
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-key",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--show"});
    runWebdav(args, L"正在读取同步密钥…", [this](bool ok, const std::string &output) {
        std::string key = output;
        while (!key.empty() && (key.back() == '\n' || key.back() == '\r')) {
            key.pop_back();
        }
        if (!ok || key.empty()) {
            setWebdavStatus(L"读取同步密钥失败：" + widen(datasync::webdavResult(output).second));
            return;
        }
        setWebdavStatus(writeClipboardText(hwnd_, key) ? L"已复制同步密钥" : L"复制失败");
    }, {}, 30000);
}

void SettingsWindow::generateWebdavKey() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    if (MessageBoxW(hwnd_,
                    L"生成以后，这台电脑改用新密钥；其他设备必须输入新密钥才能同步。\n"
                    L"云端用旧密钥加密的快照可能再也打不开（除非你还留着旧密钥）。",
                    L"生成新密钥？", MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) != IDOK) {
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-key",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--generate"});
    runWebdav(args, L"正在生成新密钥…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        if (!ok || !success) {
            setWebdavStatus(L"生成新密钥失败：" + widen(message.empty() ? "同步工具没有回话" : message));
            return;
        }
        webdavKeyShown_.clear();
        refreshWebdav();
        updateAgentFromConfig(base_);
        setWebdavStatus(L"已生成新密钥；其他设备要输入新密钥才能继续同步");
    }, {}, 180000);
}

void SettingsWindow::toggleWebdavKeyInput() {
    webdavKeyInputVisible_ = !webdavKeyInputVisible_;
    ShowWindow(webdavKeyInput_, webdavKeyInputVisible_ ? SW_SHOW : SW_HIDE);
    ShowWindow(webdavKeyImportConfirm_, webdavKeyInputVisible_ ? SW_SHOW : SW_HIDE);
    SetWindowTextW(webdavKeyImport_, webdavKeyInputVisible_ ? L"收起" : L"输入密钥");
    if (webdavKeyInputVisible_) {
        SetWindowTextW(webdavKeyInput_, L"");
        SetFocus(webdavKeyInput_);
    }
}

void SettingsWindow::importWebdavKey() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const std::string key = narrow(controlText(webdavKeyInput_));
    if (key.empty()) {
        setWebdavStatus(L"先粘贴同步密钥");
        return;
    }
    const std::wstring cleanup = makeTempSecretDir(L"wowtype-key-");
    const std::wstring file = cleanup.empty() ? std::wstring() : cleanup + L"\\webdav.key";
    if (file.empty() || !writeFile(file, key + "\n")) {
        removeTempDir(cleanup);
        setWebdavStatus(L"临时密钥文件写不了");
        return;
    }
    const auto args = datasync::buildWebdavCommand(
        narrow(webdavHelper()), "webdav-key", narrow(webdavStateFile()), narrow(dataDir()), narrow(webdavConfFile()),
        {}, {}, false, {"--import-file", narrow(file)});
    runWebdav(
        args, L"正在导入同步密钥…",
        [this](bool ok, const std::string &output) {
            const auto [success, message] = datasync::webdavResult(output);
            if (!ok || !success) {
                setWebdavStatus(L"输入密钥失败：" + widen(message.empty() ? "同步工具没有回话" : message));
                return;
            }
            webdavKeyShown_.clear();
            webdavKeyInputVisible_ = false;
            ShowWindow(webdavKeyInput_, SW_HIDE);
            ShowWindow(webdavKeyImportConfirm_, SW_HIDE);
            SetWindowTextW(webdavKeyImport_, L"输入密钥");
            SetWindowTextW(webdavKeyInput_, L"");
            refreshWebdav();
            updateAgentFromConfig(base_);
            setWebdavStatus(L"已输入同步密钥");
        },
        cleanup, 180000);
}

void SettingsWindow::webdavDictSync() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-dict-sync",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--force"});
    runWebdav(args, L"正在同步词库…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        if (!ok || !success) {
            setWebdavStatus(L"同步失败：" + widen(message.empty() ? "同步工具没有回话" : message));
            return;
        }
        // 同步可能改了 custom.tsv：自定义词列表跟着重读。
        loadWords();
        refreshWebdav();
        setWebdavStatus(L"词库同步完成，重启输入法后生效");
    });
}

void SettingsWindow::webdavCompact() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    if (MessageBoxW(hwnd_,
                    L"把所有设备的快照合并成一份，备份旧快照，并删掉一个月前的备份。\n"
                    L"不会删除本机数据；整理完重启输入法后生效。",
                    L"整理云端数据？", MB_OKCANCEL | MB_ICONQUESTION) != IDOK) {
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-compact",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--category", "all"});
    runWebdav(args, L"正在整理云端数据…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        if (!ok || !success) {
            setWebdavStatus(L"整理失败：" + widen(message.empty() ? "同步工具没有回话" : message));
            return;
        }
        refreshWebdav();
        setWebdavStatus(L"云端数据已整理，重启输入法后生效");
    });
}

void SettingsWindow::webdavConfigUpload() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-config-up",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()));
    runWebdav(args, L"正在上传配置…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        setWebdavStatus(ok && success ? L"配置已上传"
                                      : L"上传失败：" + widen(message.empty() ? "同步工具没有回话" : message));
    });
}

void SettingsWindow::webdavConfigDownload() {
    if (webdavBusy_) {
        return;
    }
    if (!fileExists(webdavHelper())) {
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    if (MessageBoxW(hwnd_,
                    L"会把云端所有设备上传的配置合并后写到本机，覆盖同名的本地设置。\n"
                    L"下载完重启输入法后生效。继续吗？",
                    L"下载配置？", MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) != IDOK) {
        return;
    }
    const auto args = datasync::buildWebdavCommand(narrow(webdavHelper()), "webdav-config-down",
                                                   narrow(webdavStateFile()), narrow(dataDir()),
                                                   narrow(webdavConfFile()), {}, {}, false, {"--force"});
    runWebdav(args, L"正在下载配置…", [this](bool ok, const std::string &output) {
        const auto [success, message] = datasync::webdavResult(output);
        if (!ok || !success) {
            setWebdavStatus(L"下载失败：" + widen(message.empty() ? "同步工具没有回话" : message));
            return;
        }
        // 配置变了：窗口里的控件跟着重读（下载会覆盖同名的本地设置）。
        load();
        updateAgentFromConfig(base_);
        setWebdavStatus(L"配置已下载，重启输入法后生效");
    });
}

void SettingsWindow::setWebdavAutoSync(bool on) {
    if (webdavBusy_) {
        SendMessageW(webdavAuto_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
        return;
    }
    if (!fileExists(webdavHelper())) {
        // 没有同步工具就不可能有同步进程在跑，直接写状态文件是安全的（和以前一样能改开关）。
        const auto existing = readFile(webdavStateFile());
        const std::string updated =
            datasync::updateWebdavState(existing.value_or(""), on, std::nullopt);
        if (updated.empty()) {
            SendMessageW(webdavAuto_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
            setWebdavStatus(L"webdav.json 读不懂，先修好或删掉");
            return;
        }
        CreateDirectoryW(dataDir().c_str(), nullptr);
        if (!writeFile(webdavStateFile(), updated)) {
            SendMessageW(webdavAuto_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
            setWebdavStatus(L"保存自动同步开关失败");
            return;
        }
        updateAgentFromConfig(base_);
        setWebdavStatus(on ? L"已打开自动同步词库：启动时补一次，以后每 12 小时"
                           : L"已关闭自动同步词库");
        return;
    }
    // 走命令行改开关：它会先拿本机同步锁，避免和正在跑的同步互相覆盖状态（F1）。
    const auto args = datasync::buildWebdavCommand(
        narrow(webdavHelper()), "webdav-set", narrow(webdavStateFile()), narrow(dataDir()),
        narrow(webdavConfFile()), {}, {}, false, {"--auto-sync", on ? "true" : "false"});
    runWebdav(
        args, on ? L"正在打开自动同步词库…" : L"正在关闭自动同步词库…",
        [this, on](bool ok, const std::string &output) {
            const auto [success, message] = datasync::webdavResult(output);
            if (!ok || !success) {
                SendMessageW(webdavAuto_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
                setWebdavStatus(L"保存自动同步开关失败：" +
                                widen(message.empty() ? "同步工具没有回话" : message));
                return;
            }
            updateAgentFromConfig(base_);
            setWebdavStatus(on ? L"已打开自动同步词库：启动时补一次，以后每 12 小时"
                               : L"已关闭自动同步词库");
        },
        {}, 180000);
}

void SettingsWindow::setWebdavInsecure(bool on) {
    if (webdavBusy_) {
        SendMessageW(webdavInsecure_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
        return;
    }
    if (!fileExists(webdavHelper())) {
        // 没有同步工具就不可能有同步进程在跑，直接写状态文件是安全的。
        const auto existing = readFile(webdavStateFile());
        const std::string updated =
            datasync::updateWebdavState(existing.value_or(""), std::nullopt, on);
        if (updated.empty()) {
            SendMessageW(webdavInsecure_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
            setWebdavStatus(L"webdav.json 读不懂，先修好或删掉");
            return;
        }
        CreateDirectoryW(dataDir().c_str(), nullptr);
        if (!writeFile(webdavStateFile(), updated)) {
            SendMessageW(webdavInsecure_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
            setWebdavStatus(L"保存「接受自签名证书」失败");
            return;
        }
        setWebdavStatus(on ? L"已打开：接受自签名证书（只在信任服务器时用）"
                           : L"已关闭：接受自签名证书");
        updateAgentFromConfig(base_);
        return;
    }
    const auto args = datasync::buildWebdavCommand(
        narrow(webdavHelper()), "webdav-set", narrow(webdavStateFile()), narrow(dataDir()),
        narrow(webdavConfFile()), {}, {}, false, {"--insecure-tls", on ? "true" : "false"});
    runWebdav(
        args, on ? L"正在打开接受自签名证书…" : L"正在关闭接受自签名证书…",
        [this, on](bool ok, const std::string &output) {
            const auto [success, message] = datasync::webdavResult(output);
            if (!ok || !success) {
                SendMessageW(webdavInsecure_, BM_SETCHECK, on ? BST_UNCHECKED : BST_CHECKED, 0);
                setWebdavStatus(L"保存「接受自签名证书」失败：" +
                                widen(message.empty() ? "同步工具没有回话" : message));
                return;
            }
            setWebdavStatus(on ? L"已打开：接受自签名证书（只在信任服务器时用）"
                               : L"已关闭：接受自签名证书");
            updateAgentFromConfig(base_);
        },
        {}, 180000);
}

void SettingsWindow::runWebdav(std::vector<std::string> args, const std::wstring &note,
                               std::function<void(bool, const std::string &)> done, std::wstring cleanup,
                               DWORD timeoutMs) {
    if (webdavBusy_) {
        removeTempDir(cleanup);
        return;
    }
    if (!fileExists(webdavHelper())) {
        removeTempDir(cleanup);
        setWebdavStatus(L"这个安装包里没有同步工具（wowtype-sync.exe），更新 WowType 以后再试");
        return;
    }
    webdavBusy_ = true;
    webdavDone_ = std::move(done);
    webdavCleanupDir_ = std::move(cleanup);
    setWebdavStatus(note);
    refreshWebdavControls();
    const std::wstring exe = webdavHelper();
    HWND window = hwnd_;
    std::thread([window, exe, args = std::move(args), timeoutMs] {
        const ProcessResult result = runProcess(exe, args, timeoutMs);
        auto *payload = new WebdavDoneResult{result.started && result.exitCode == 0,
                                             result.timedOut, std::move(result.output)};
        // 窗口已经关了：消息没人收，自己把结果放掉（别把密码留在临时目录里由 WM_DESTROY 删）。
        if (!IsWindow(window) || !PostMessageW(window, kMessageWebdavDone, 0, reinterpret_cast<LPARAM>(payload))) {
            delete payload;
        }
    }).detach();
}

void SettingsWindow::downloadVoiceModel() {
    if (downloading_) {
        return;
    }
    if (MessageBoxW(hwnd_,
                    L"语音识别用的是微信输入法的离线模型（腾讯的，不随 WowType 分发）。\n"
                    L"现在从微信输入法的服务器下载（约 100 MB），校验以后放到数据目录的 wtlocal\\。继续吗？",
                    L"下载语音模型", MB_OKCANCEL | MB_ICONINFORMATION) != IDOK) {
        return;
    }
    downloading_ = true;
    EnableWindow(voiceDownload_, FALSE);
    SetWindowTextW(status_, L"正在下载语音模型（约 100 MB）……");
    const std::wstring dir = dataDir();
    HWND window = hwnd_;
    std::thread([dir, window] {
        auto *result = new std::wstring;
        CreateDirectoryW(dir.c_str(), nullptr);
        const std::wstring pack = dir + L"\\wtlocal.apk";
        const std::wstring tmp = dir + L"\\wtlocal.tmp";
        const std::wstring target = dir + L"\\wtlocal";
        WIN32_FILE_ATTRIBUTE_DATA info{};
        std::string error;
        if (!win::httpDownload(kVoicePackUrl, pack, reportProgress(window, L"语音模型"), &error)) {
            *result = L"下载失败：" + widen(error);
        } else if (!GetFileAttributesExW(pack.c_str(), GetFileExInfoStandard, &info) ||
                   ((static_cast<unsigned long long>(info.nFileSizeHigh) << 32) | info.nFileSizeLow) != kVoicePackSize ||
                   hashFile(pack, BCRYPT_MD5_ALGORITHM) != kVoicePackMd5) {
            *result = L"下载的语音包校验不对，再试一次";
        } else {
            removeTree(tmp);
            CreateDirectoryW(tmp.c_str(), nullptr);
            // 外层是签名过的 zip（.apk），只取里面的模型包，再解开模型包
            const std::wstring inner = tmp + L"\\ime_asr_decoder_model.zip";
            const std::wstring unpacked = tmp + L"\\model";
            CreateDirectoryW(unpacked.c_str(), nullptr);
            CreateDirectoryW(target.c_str(), nullptr);
            if (!runTar(pack, tmp, L"ime_asr_decoder_model.zip") || !runTar(inner, unpacked, L"") ||
                collectVoiceFiles(unpacked, target) < 2) {
                *result = L"解包失败（要 Windows 10 1803 以后自带的 tar.exe）";
            } else {
                *result = L"语音模型装好了：按住语音键说话";
            }
            removeTree(tmp);
        }
        DeleteFileW(pack.c_str());
        PostMessageW(window, kMessageVoiceDone, 0, reinterpret_cast<LPARAM>(result));
    }).detach();
}

void SettingsWindow::showUpdateState() {
    // 输入法每天查过一次的结果也在 update-state 里：有新版就把「下载并安装」点亮
    const auto latest = update::version(win::readState(dataDir()).latest);
    const bool newer = latest && update::isNewer(*latest, WOWTYPE_VERSION);
    EnableWindow(updateInstall_, newer);
    SetWindowTextW(updateInstall_, newer ? (L"下载并安装 " + widen(*latest)).c_str() : L"下载并安装新版本");
}

void SettingsWindow::checkUpdate(bool thenInstall) {
    if (downloading_) {
        return;
    }
    downloading_ = true;
    updateAfterCheck_ = thenInstall;
    EnableWindow(updateCheck_, FALSE);
    SetWindowTextW(status_, L"正在检查更新……");
    const std::wstring dir = dataDir();
    const bool beta = fromControls().flag("BetaUpdates");
    HWND window = hwnd_;
    std::thread([dir, beta, window] {
        std::string error;
        auto release = win::fetchLatest(dir, beta, WOWTYPE_VERSION, &error);
        auto *result = new std::pair<std::optional<update::Release>, std::string>(std::move(release), error);
        PostMessageW(window, kMessageUpdateChecked, 0, reinterpret_cast<LPARAM>(result));
    }).detach();
}

void SettingsWindow::installUpdate() {
    if (!release_) {
        checkUpdate(true);
        return;
    }
    const auto version = update::version(release_->tag);
    if (!version) {
        return;
    }
    const std::string name = update::packageName(*version, win::arch());
    const auto exe = release_->assets.find(name);
    const auto sums = release_->assets.find(update::kChecksumFile);
    if (exe == release_->assets.end()) {
        SetWindowTextW(status_, widen(release_->tag + " 的发布页上没有 Windows 安装程序 " + name).c_str());
        return;
    }
    if (sums == release_->assets.end()) {
        SetWindowTextW(status_, L"发布页上缺少 SHA256SUMS，不安装");
        return;
    }
    const std::string notes = update::highlights(release_->notes);
    const std::wstring ask = L"WowType " + widen(*version) + L"（现在 " + widen(WOWTYPE_VERSION) + L"）\n\n" +
                             widen(notes.size() > 2000 ? notes.substr(0, 2000) + "…" : notes) +
                             L"\n\n下载新版的安装程序并运行吗？安装时会问一次管理员权限；正在用着输入法的应用重新打开以后用新版。";
    if (MessageBoxW(hwnd_, ask.c_str(), L"更新 WowType", MB_OKCANCEL | MB_ICONINFORMATION) != IDOK) {
        return;
    }
    downloading_ = true;
    EnableWindow(updateInstall_, FALSE);
    const std::wstring folder = dataDir() + L"\\update";
    CreateDirectoryW(dataDir().c_str(), nullptr);
    CreateDirectoryW(folder.c_str(), nullptr);
    const std::wstring path = folder + L"\\" + widen(name);
    const std::wstring exeUrl = widen(exe->second);
    const std::wstring sumsUrl = widen(sums->second);
    HWND window = hwnd_;
    std::thread([name, path, exeUrl, sumsUrl, window] {
        auto *result = new std::wstring;
        std::string error;
        const auto text = win::httpGet(sumsUrl, &error);
        const auto expected = text ? update::checksum(*text, name, &error) : std::nullopt;
        if (!expected) {
            *result = L"!" + widen(error);
        } else {
            DeleteFileW(path.c_str());
            int last = -1;
            const bool ok = win::httpDownload(
                exeUrl, path,
                [&](unsigned long long done, unsigned long long total) {
                    const int percent = total ? static_cast<int>(100 * done / total) : -1;
                    if (percent != last && percent >= 0) {
                        last = percent;
                        auto *p = new std::wstring(L"正在下载新版本：" + std::to_wstring(percent) + L"%");
                        PostMessageW(window, kMessageProgress, 0, reinterpret_cast<LPARAM>(p));
                    }
                },
                &error);
            if (!ok) {
                *result = L"!" + widen(error);
            } else if (win::sha256File(path) != *expected) {
                DeleteFileW(path.c_str());
                *result = L"!下载的安装程序校验不对（SHA256 不一致），已删除，请重试";
            } else {
                *result = path;
            }
        }
        PostMessageW(window, kMessageUpdateDownloaded, 0, reinterpret_cast<LPARAM>(result));
    }).detach();
}

void SettingsWindow::refreshStats() {
    SYSTEMTIME t;
    GetLocalTime(&t);
    char today[16];
    std::snprintf(today, sizeof today, "%04u-%02u-%02u", t.wYear, t.wMonth, t.wDay);
    const auto doc = StatsDocument::parse(readFile(dataDir() + L"\\stats.json").value_or(""));
    SetWindowTextW(statsText_, widen(stats::summary(doc, today)).c_str());
    g_chart.days = stats::recentDays(doc, 30, today);
    g_chart.keys = stats::keyTotals(doc);
    InvalidateRect(statsChart_, nullptr, TRUE);
}

void SettingsWindow::clearStats() {
    if (MessageBoxW(hwnd_, L"清空所有打字统计？清空以后找不回来。", L"WowType", MB_OKCANCEL | MB_ICONQUESTION) != IDOK) {
        return;
    }
    // 和另两端一样由核心清：清除计数加一（开着的输入法丢掉攒着的旧计数），再删掉 stats.json
    if (wowtype_stats_clear(narrow(dataDir() + L"\\stats.json").c_str()) != 0) {
        SetWindowTextW(status_, L"清空失败");
        return;
    }
    refreshStats();
    SetWindowTextW(status_, L"统计清空了");
}

void SettingsWindow::exportDevlog() {
    // 换下来的旧文件（.1）在前，合成一个
    const std::wstring path = dataDir() + L"\\devlog.jsonl";
    const std::string all = readFile(path + L".1").value_or("") + readFile(path).value_or("");
    if (all.empty()) {
        SetWindowTextW(status_, L"还没有打字记录（开发者模式开着、打过字才有）");
        return;
    }
    wchar_t file[MAX_PATH * 2] = L"wowtype-devlog.jsonl";
    OPENFILENAMEW save{};
    save.lStructSize = sizeof save;
    save.hwndOwner = hwnd_;
    save.lpstrFilter = L"打字记录（*.jsonl）\0*.jsonl\0所有文件\0*.*\0";
    save.lpstrFile = file;
    save.nMaxFile = static_cast<DWORD>(std::size(file));
    save.lpstrDefExt = L"jsonl";
    save.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST;
    if (!GetSaveFileNameW(&save)) {
        return;
    }
    if (!writeFile(file, all)) {
        SetWindowTextW(status_, L"导出失败");
        return;
    }
    const auto count = std::count(all.begin(), all.end(), '\n');
    SetWindowTextW(status_, (std::to_wstring(count) + L" 条打字记录已保存（明文，别随手发给别人）").c_str());
}

void SettingsWindow::clearDevlog() {
    if (MessageBoxW(hwnd_, L"清空所有打字记录？清空以后找不回来。开关保持现在的位置。", L"WowType",
                    MB_OKCANCEL | MB_ICONQUESTION) != IDOK) {
        return;
    }
    // 和另两端一样由核心清：删掉 devlog.jsonl 和换下来的 devlog.jsonl.1
    if (wowtype_devlog_clear(narrow(dataDir() + L"\\devlog.jsonl").c_str()) != 0) {
        SetWindowTextW(status_, L"清空失败");
        return;
    }
    SetWindowTextW(status_, L"打字记录清空了");
}

void SettingsWindow::copyDiagnostics() {
    std::string text = "WowType " WOWTYPE_VERSION "（Windows）\n";
    {
        wchar_t build[64] = {};
        DWORD size = sizeof build;
        RegGetValueW(HKEY_LOCAL_MACHINE, L"SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", L"CurrentBuild",
                     RRF_RT_REG_SZ, nullptr, build, &size);
        text += "系统：Windows build " + narrow(build) + "\n";
    }
    text += "安装目录：" + narrow(installDir()) + "\n数据目录：" + narrow(dataDir()) + "\n\n数据文件：\n";
    for (const auto &[dir, names] :
         {std::pair<std::wstring, std::vector<const wchar_t *>>{installDir() + L"\\data",
                                                                 {L"lexicon.tsv", L"english.txt", L"words.lm", L"nnlm.bin",
                                                                  L"s2t.tsv", L"wubi86.tsv", L"DATA-VERSION"}},
          std::pair<std::wstring, std::vector<const wchar_t *>>{dataDir(),
                                                                 {L"user.tsv", L"history.tsv", L"custom.tsv",
                                                                  L"words.domain.lm", L"wetype\\nlrgpt2_nnlm.bin",
                                                                  L"wtlocal\\dict.decoder.utf8.txt", L"stats.json"}}}) {
        for (const wchar_t *name : names) {
            WIN32_FILE_ATTRIBUTE_DATA info{};
            const std::wstring path = dir + L"\\" + name;
            if (GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &info)) {
                const unsigned long long bytes = (static_cast<unsigned long long>(info.nFileSizeHigh) << 32) | info.nFileSizeLow;
                text += "  " + narrow(name) + "  " + std::to_string(bytes) + " 字节\n";
            } else {
                text += "  " + narrow(name) + "  没有\n";
            }
        }
    }
    text += "\n设置（打过码）：\n" + diagnostics::maskConfig(readFile(dataDir() + L"\\wowtype.conf").value_or("（没有设置文件，全用默认值）")) + "\n";
    // 日志最后 80 行（核心的错误、载入词库的情况；日志里不记打的字）
    const std::string log = readFile(dataDir() + L"\\wowtype.log").value_or("");
    std::size_t at = log.size();
    for (int lines = 0; at > 0 && lines <= 80; ) {
        --at;
        if (log[at] == '\n') {
            ++lines;
        }
    }
    text += "\n最近的日志：\n" + log.substr(at == 0 ? 0 : at + 1);
    const std::wstring wide = widen(text);
    if (OpenClipboard(hwnd_)) {
        EmptyClipboard();
        const SIZE_T bytes = (wide.size() + 1) * sizeof(wchar_t);
        if (HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, bytes)) {
            if (void *p = GlobalLock(memory)) {
                std::memcpy(p, wide.c_str(), bytes);
                GlobalUnlock(memory);
                if (!SetClipboardData(CF_UNICODETEXT, memory)) {
                    GlobalFree(memory);
                }
            } else {
                GlobalFree(memory);
            }
        }
        CloseClipboard();
        SetWindowTextW(status_, L"诊断信息复制好了，贴到问题里（看一眼有没有不想给别人看的）");
    }
}

int SettingsWindow::pageNamed(const wchar_t *title) const {
    for (std::size_t i = 0; i < pages().size(); ++i) {
        if (std::wstring(pages()[i].title) == title) {
            return static_cast<int>(i);
        }
    }
    return -1;
}

void SettingsWindow::importNnlm() {
    // 和 Linux、macOS 一样：核心解析得了就能用，不核对版本号；放到数据目录的 wetype\，输入法下次载入词库时用它
    wchar_t file[MAX_PATH * 2] = {};
    OPENFILENAMEW open{};
    open.lStructSize = sizeof open;
    open.hwndOwner = hwnd_;
    open.lpstrFilter = L"整句增强模型（*.bin）\0*.bin\0所有文件\0*.*\0";
    open.lpstrFile = file;
    open.nMaxFile = static_cast<DWORD>(std::size(file));
    open.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    if (!GetOpenFileNameW(&open)) {
        return;
    }
    if (wowtype_nnlm_check(narrow(file).c_str()) < 0) {
        const char *error = wowtype_last_error();
        SetWindowTextW(status_, (L"读不出来：" + widen(error ? error : "")).c_str());
        return;
    }
    const std::wstring dir = dataDir() + L"\\wetype";
    CreateDirectoryW(dataDir().c_str(), nullptr);
    CreateDirectoryW(dir.c_str(), nullptr);
    if (!CopyFileW(file, (dir + L"\\nlrgpt2_nnlm.bin").c_str(), FALSE)) {
        SetWindowTextW(status_, L"复制失败");
        return;
    }
    SetWindowTextW(status_, L"导入好了：重新打开应用（输入法重新载入词库）以后用它");
}

void SettingsWindow::importVoiceModel() {
    using Microsoft::WRL::ComPtr;
    ComPtr<IFileOpenDialog> dialog;
    if (FAILED(CoCreateInstance(CLSID_FileOpenDialog, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&dialog)))) {
        return;
    }
    DWORD options = 0;
    dialog->GetOptions(&options);
    dialog->SetOptions(options | FOS_PICKFOLDERS | FOS_PATHMUSTEXIST);
    dialog->SetTitle(L"选语音模型所在的文件夹（Linux 的 ~/.local/share/wowtype/wtlocal 拷过来的）");
    ComPtr<IShellItem> item;
    PWSTR picked = nullptr;
    if (FAILED(dialog->Show(hwnd_)) || FAILED(dialog->GetResult(&item)) ||
        FAILED(item->GetDisplayName(SIGDN_FILESYSPATH, &picked))) {
        return;
    }
    const std::wstring source = picked;
    CoTaskMemFree(picked);
    // 要有模型（.xnet）和词表，和核心的 wtlocal::is_ready 一样
    const bool hasDict = GetFileAttributesW((source + L"\\dict.decoder.utf8.txt").c_str()) != INVALID_FILE_ATTRIBUTES;
    WIN32_FIND_DATAW found{};
    HANDLE find = FindFirstFileW((source + L"\\*.xnet").c_str(), &found);
    const bool hasModel = find != INVALID_HANDLE_VALUE;
    if (find != INVALID_HANDLE_VALUE) {
        FindClose(find);
    }
    if (!hasDict || !hasModel) {
        SetWindowTextW(status_, L"这个文件夹里没有 .xnet 模型和 dict.decoder.utf8.txt");
        return;
    }
    const std::wstring target = dataDir() + L"\\wtlocal";
    CreateDirectoryW(dataDir().c_str(), nullptr);
    CreateDirectoryW(target.c_str(), nullptr);
    int copied = 0;
    find = FindFirstFileW((source + L"\\*").c_str(), &found);
    if (find != INVALID_HANDLE_VALUE) {
        do {
            if (!(found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) &&
                CopyFileW((source + L"\\" + found.cFileName).c_str(), (target + L"\\" + found.cFileName).c_str(), FALSE)) {
                ++copied;
            }
        } while (FindNextFileW(find, &found));
        FindClose(find);
    }
    SetWindowTextW(status_, (L"导入了 " + std::to_wstring(copied) + L" 个文件，按语音键就能说话").c_str());
}

bool SettingsWindow::systemDark() {
    // 「设置 → 个性化 → 颜色 → 选择默认应用模式」：AppsUseLightTheme 是 0 时是深色
    DWORD light = 1;
    DWORD size = sizeof light;
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                     L"AppsUseLightTheme", RRF_RT_REG_DWORD, nullptr, &light, &size) != ERROR_SUCCESS) {
        return false;
    }
    return light == 0;
}

void SettingsWindow::applyLook(const Config &config) {
    const std::string theme = config.value("SettingsTheme");
    const std::string accentName = config.value("SettingsAccent");
    const bool dark = look::dark(theme, systemDark());
    const std::string key = std::string(dark ? "dark/" : "light/") + accentName;
    if (key == lookApplied_) {
        return;
    }
    lookApplied_ = key;
    g_look.dark = dark;
    g_look.accent = &look::accent(accentName);
    if (dark) {
        g_look.bg = 0x202020;
        g_look.fg = 0xFFFFFF;
        g_look.dim = 0xC8C8C8;
        g_look.field = 0x2B2B2B;
    } else {
        const COLORREF window = GetSysColor(COLOR_WINDOW);
        const COLORREF text = GetSysColor(COLOR_WINDOWTEXT);
        g_look.bg = (GetRValue(window) << 16) | (GetGValue(window) << 8) | GetBValue(window);
        g_look.fg = (GetRValue(text) << 16) | (GetGValue(text) << 8) | GetBValue(text);
        g_look.dim = look::blend(g_look.fg, g_look.bg, 0.72);
        g_look.field = g_look.bg;
    }
    for (HBRUSH *brush : {&backgroundBrush_, &fieldBrush_}) {
        if (*brush) {
            DeleteObject(*brush);
        }
    }
    backgroundBrush_ = CreateSolidBrush(colorRef(g_look.bg));
    fieldBrush_ = CreateSolidBrush(colorRef(g_look.field));

    // 标题栏：Windows 10 2004 起是属性 20，之前的 1809–1909 是 19
    const BOOL darkTitle = dark ? TRUE : FALSE;
    if (FAILED(DwmSetWindowAttribute(hwnd_, 20, &darkTitle, sizeof darkTitle))) {
        DwmSetWindowAttribute(hwnd_, 19, &darkTitle, sizeof darkTitle);
    }
    // 控件：深色时换系统自带的深色样式（DarkMode_Explorer、DarkMode_CFD），浅色时换回默认。勾选框的深色样式
    // 还是画黑字，深色时去掉样式，字色走 WM_CTLCOLORSTATIC
    for (HWND h = GetWindow(hwnd_, GW_CHILD); h; h = GetWindow(h, GW_HWNDNEXT)) {
        wchar_t cls[32] = {};
        GetClassNameW(h, cls, 32);
        const std::wstring name = cls;
        const LONG_PTR style = GetWindowLongPtrW(h, GWL_STYLE);
        if (name == L"Button" && (style & BS_TYPEMASK) == BS_AUTOCHECKBOX) {
            SetWindowTheme(h, dark ? L"" : nullptr, dark ? L"" : nullptr);
        } else if (name == L"Button" || name == WC_LISTVIEWW) {
            SetWindowTheme(h, dark ? L"DarkMode_Explorer" : nullptr, nullptr);
        } else if (name == L"ComboBox" || name == L"Edit") {
            SetWindowTheme(h, dark ? L"DarkMode_CFD" : nullptr, nullptr);
        }
    }
    ListView_SetBkColor(wordList_, colorRef(g_look.field));
    ListView_SetTextBkColor(wordList_, colorRef(g_look.field));
    ListView_SetTextColor(wordList_, colorRef(g_look.fg));
    RedrawWindow(hwnd_, nullptr, nullptr, RDW_ERASE | RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN);
}

void SettingsWindow::paintTabs(HWND tabs, HDC dc) {
    RECT client{};
    GetClientRect(tabs, &client);
    HBRUSH background = CreateSolidBrush(colorRef(g_look.bg));
    FillRect(dc, &client, background);
    DeleteObject(background);
    // 底下一条细线，选中的标签下面一道强调色（浅色用 strong，深色用 light：和底色的对比度够）
    RECT line{client.left, client.bottom - scale(1), client.right, client.bottom};
    HBRUSH lineBrush = CreateSolidBrush(colorRef(look::blend(g_look.fg, g_look.bg, 0.15)));
    FillRect(dc, &line, lineBrush);
    DeleteObject(lineBrush);
    HGDIOBJ oldFont = SelectObject(dc, font_);
    SetBkMode(dc, TRANSPARENT);
    const int selected = TabCtrl_GetCurSel(tabs);
    const uint32_t accentText = look::textColor(*g_look.accent, g_look.dark);
    for (int i = 0; i < TabCtrl_GetItemCount(tabs); ++i) {
        RECT r{};
        TabCtrl_GetItemRect(tabs, i, &r);
        wchar_t text[64] = {};
        TCITEMW item{};
        item.mask = TCIF_TEXT;
        item.pszText = text;
        item.cchTextMax = 64;
        SendMessageW(tabs, TCM_GETITEMW, static_cast<WPARAM>(i), reinterpret_cast<LPARAM>(&item));
        SetTextColor(dc, colorRef(i == selected ? accentText : g_look.fg));
        DrawTextW(dc, text, -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if (i == selected) {
            RECT mark{r.left + scale(6), client.bottom - scale(3), r.right - scale(6), client.bottom};
            HBRUSH accentBrush = CreateSolidBrush(colorRef(accentText));
            FillRect(dc, &mark, accentBrush);
            DeleteObject(accentBrush);
        }
    }
    SelectObject(dc, oldFont);
}

LRESULT CALLBACK SettingsWindow::tabsProc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam, UINT_PTR id,
                                          DWORD_PTR self) {
    switch (message) {
    case WM_ERASEBKGND:
        return 1;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC dc = BeginPaint(hwnd, &ps);
        reinterpret_cast<SettingsWindow *>(self)->paintTabs(hwnd, dc);
        EndPaint(hwnd, &ps);
        return 0;
    }
    case WM_NCDESTROY:
        RemoveWindowSubclass(hwnd, tabsProc, id);
        break;
    default:
        break;
    }
    return DefSubclassProc(hwnd, message, wParam, lParam);
}

LRESULT CALLBACK SettingsWindow::proc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam) {
    if (message == WM_NCCREATE) {
        auto *create = reinterpret_cast<CREATESTRUCTW *>(lParam);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(create->lpCreateParams));
        static_cast<SettingsWindow *>(create->lpCreateParams)->hwnd_ = hwnd;
    }
    auto *self = reinterpret_cast<SettingsWindow *>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    return self ? self->handle(message, wParam, lParam) : DefWindowProcW(hwnd, message, wParam, lParam);
}

LRESULT SettingsWindow::handle(UINT message, WPARAM wParam, LPARAM lParam) {
    switch (message) {
    case WM_CTLCOLORSTATIC:
    case WM_CTLCOLORBTN: {
        // 页面直接画在窗口底色上：说明文字、勾选框也用窗口的底色和字色（不然是一条条灰的，深色时是黑字）
        HDC dc = reinterpret_cast<HDC>(wParam);
        SetBkColor(dc, colorRef(g_look.bg));
        SetTextColor(dc, colorRef(g_look.fg));
        return reinterpret_cast<LRESULT>(backgroundBrush_ ? backgroundBrush_ : GetSysColorBrush(COLOR_WINDOW));
    }
    case WM_CTLCOLOREDIT:
    case WM_CTLCOLORLISTBOX: {
        HDC dc = reinterpret_cast<HDC>(wParam);
        SetBkColor(dc, colorRef(g_look.field));
        SetTextColor(dc, colorRef(g_look.fg));
        return reinterpret_cast<LRESULT>(fieldBrush_ ? fieldBrush_ : GetSysColorBrush(COLOR_WINDOW));
    }
    case WM_ERASEBKGND: {
        RECT client{};
        GetClientRect(hwnd_, &client);
        FillRect(reinterpret_cast<HDC>(wParam), &client,
                 backgroundBrush_ ? backgroundBrush_ : GetSysColorBrush(COLOR_WINDOW));
        return 1;
    }
    case WM_SETTINGCHANGE:
        // 「设置 → 个性化 → 颜色」换了浅色 / 深色：跟随系统时跟着换
        if (lParam && std::wstring(reinterpret_cast<const wchar_t *>(lParam)) == L"ImmersiveColorSet") {
            lookApplied_.clear();
            applyLook(fromControls());
        }
        break;
    case WM_NOTIFY: {
        const auto *header = reinterpret_cast<NMHDR *>(lParam);
        if (header->hwndFrom == tabs_ && header->code == TCN_SELCHANGE) {
            showPage(static_cast<int>(SendMessageW(tabs_, TCM_GETCURSEL, 0, 0)));
        }
        return 0;
    }
    case WM_COMMAND:
        switch (LOWORD(wParam)) {
        case kIdSave:
            save();
            return 0;
        case kIdClose:
            DestroyWindow(hwnd_);
            return 0;
        case kIdCustom: {
            // 自定义词：custom.tsv（拼音<TAB>词），格式和 Linux、macOS 一样；没有就建一个带说明的
            CreateDirectoryW(dataDir().c_str(), nullptr);
            const std::wstring path = dataDir() + L"\\custom.tsv";
            if (GetFileAttributesW(path.c_str()) == INVALID_FILE_ATTRIBUTES) {
                writeFile(path, "# 自定义词：一行一个，拼音<TAB>词[<TAB>频次]，例如\n# wo de you xiang\tme@example.com\n");
            }
            ShellExecuteW(hwnd_, L"open", L"notepad.exe", path.c_str(), nullptr, SW_SHOWNORMAL);
            return 0;
        }
        case kIdStatsRefresh:
            refreshStats();
            return 0;
        case kIdStatsClear:
            clearStats();
            return 0;
        case kIdDevlogExport:
            exportDevlog();
            return 0;
        case kIdDevlogClear:
            clearDevlog();
            return 0;
        case kIdDiagnostics:
            copyDiagnostics();
            return 0;
        case kIdUpdateCheck:
            checkUpdate(false);
            return 0;
        case kIdUpdateInstall:
            installUpdate();
            return 0;
        case kIdLocalModel:
            downloadLocalModel();
            return 0;
        case kIdEngine:
            // 换引擎：写上这个引擎的地址和模型（存盘还是点「保存」），下面换成它的设置
            if (HIWORD(wParam) == CBN_SELCHANGE && !syncingTranslate_) {
                const LRESULT i = SendMessageW(engine_, CB_GETCURSEL, 0, 0);
                if (i >= 0 && static_cast<std::size_t>(i) < translate::engines().size()) {
                    stopTranslateTest();
                    SetWindowTextW(biliTestResult_, L"用「你好」试一下");
                    SetWindowTextW(customTestResult_, L"用「你好」试一下");
                    translate_.select(translate::engines()[static_cast<std::size_t>(i)].engine);
                    refreshTranslate();
                }
            }
            return 0;
        case kIdBiliModel:
            if (HIWORD(wParam) == CBN_SELCHANGE && !syncingTranslate_) {
                translate_.pickBilibili(static_cast<int>(SendMessageW(biliModel_, CB_GETCURSEL, 0, 0)));
            }
            return 0;
        case kIdCustomUrl:
        case kIdCustomModel:
            if (HIWORD(wParam) == EN_CHANGE && !syncingTranslate_) {
                HWND edit = LOWORD(wParam) == kIdCustomUrl ? customUrl_ : customModel_;
                std::wstring text(static_cast<std::size_t>(GetWindowTextLengthW(edit)) + 1, L'\0');
                text.resize(static_cast<std::size_t>(GetWindowTextW(edit, text.data(), static_cast<int>(text.size()))));
                if (LOWORD(wParam) == kIdCustomUrl) {
                    translate_.setCustomUrl(narrow(text));
                } else {
                    translate_.setCustomModel(narrow(text));
                }
            }
            return 0;
        case kIdBiliTest:
            testTranslate(true);
            return 0;
        case kIdCustomTest:
            testTranslate(false);
            return 0;
        case kIdVoiceDownload:
            downloadVoiceModel();
            return 0;
        case kIdNnlm:
            importNnlm();
            return 0;
        case kIdSyncHost:
            hostSyncPairing();
            return 0;
        case kIdSyncJoin:
            joinSyncPairing();
            return 0;
        case kIdSyncUnpair:
            unpairSync();
            return 0;
        case kIdSyncPing:
            pingSyncRelay();
            return 0;
        case kIdWebdavSave:
            saveWebdav();
            return 0;
        case kIdWebdavTest:
            testWebdav();
            return 0;
        case kIdWebdavKeyShow:
            showWebdavKey();
            return 0;
        case kIdWebdavKeyCopy:
            copyWebdavKey();
            return 0;
        case kIdWebdavKeyGenerate:
            generateWebdavKey();
            return 0;
        case kIdWebdavKeyImport:
            toggleWebdavKeyInput();
            return 0;
        case kIdWebdavKeyImportConfirm:
            importWebdavKey();
            return 0;
        case kIdWebdavDict:
            webdavDictSync();
            return 0;
        case kIdWebdavCompact:
            webdavCompact();
            return 0;
        case kIdWebdavConfigUp:
            webdavConfigUpload();
            return 0;
        case kIdWebdavConfigDown:
            webdavConfigDownload();
            return 0;
        case kIdWebdavInsecure:
            if (HIWORD(wParam) == BN_CLICKED) {
                setWebdavInsecure(SendMessageW(webdavInsecure_, BM_GETCHECK, 0, 0) == BST_CHECKED);
            }
            return 0;
        case kIdWebdavAutoSync:
            if (HIWORD(wParam) == BN_CLICKED) {
                setWebdavAutoSync(SendMessageW(webdavAuto_, BM_GETCHECK, 0, 0) == BST_CHECKED);
            }
            return 0;
        case kIdWebdavUrl:
            if (HIWORD(wParam) == EN_CHANGE) {
                updateWebdavHttpWarning();
            }
            return 0;
        case kIdVoiceModel:
            importVoiceModel();
            return 0;
        case kIdWordAdd:
            addWord();
            return 0;
        case kIdWordRemove:
            removeWord();
            return 0;
        case kIdWordImport:
            importWords();
            return 0;
        case kIdWord:
            if (HIWORD(wParam) == EN_CHANGE) {
                wordChanged();
            }
            return 0;
        case kIdCode:
            if (HIWORD(wParam) == EN_CHANGE && !settingCode_) {
                codeTouched_ = GetWindowTextLengthW(code_) > 0;
            }
            return 0;
        case kIdDataDir:
            CreateDirectoryW(dataDir().c_str(), nullptr);
            ShellExecuteW(hwnd_, L"open", dataDir().c_str(), nullptr, nullptr, SW_SHOWNORMAL);
            return 0;
        default:
            // 开发者模式：勾上的时候先问一句（记下来的是明文的打字记录），不同意就退回去
            if (HIWORD(wParam) == BN_CLICKED) {
                for (const auto &row : rows_) {
                    if (row.control == reinterpret_cast<HWND>(lParam) && std::string(row.def->key) == "DeveloperMode" &&
                        SendMessageW(row.control, BM_GETCHECK, 0, 0) == BST_CHECKED &&
                        MessageBoxW(hwnd_, kDeveloperWarning, L"打开开发者模式？",
                                    MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) != IDOK) {
                        SendMessageW(row.control, BM_SETCHECK, BST_UNCHECKED, 0);
                    }
                }
            }
            // 主题、强调色的下拉框：选了马上换上（存盘还是点「保存」）
            if (HIWORD(wParam) == CBN_SELCHANGE) {
                for (const auto &row : rows_) {
                    const std::string key = row.def->key;
                    if (row.control == reinterpret_cast<HWND>(lParam) &&
                        (key == "SettingsTheme" || key == "SettingsAccent")) {
                        applyLook(fromControls());
                    }
                }
            }
            break;
        }
        break;
    case WM_ACTIVATE:
        // 切回窗口时别处改了文件（记事本、另一个设置窗口）：没改过的控件跟上文件
        if (LOWORD(wParam) != WA_INACTIVE && fromControls() == base_) {
            load();
        }
        break;
    case WM_TIMER:
        if (wParam == kTimerTranslateTest) {
            pollTranslateTest();
            return 0;
        }
        if (wParam == kTimerSyncPair) {
            pollSyncPairing();
            return 0;
        }
        break;
    case kMessageSyncPing: {
        std::unique_ptr<std::wstring> text(reinterpret_cast<std::wstring *>(lParam));
        syncPinging_ = false;
        SetWindowTextW(status_, text->c_str());
        refreshSync();
        return 0;
    }
    case kMessageWebdavDone: {
        std::unique_ptr<WebdavDoneResult> result(
            reinterpret_cast<WebdavDoneResult *>(lParam));
        webdavBusy_ = false;
        removeTempDir(webdavCleanupDir_);
        webdavCleanupDir_.clear();
        // 超时被杀：CLI 可能已经装了一部分（词库/配置），把窗口对齐到磁盘再报错。
        if (result->timedOut) {
            load();
            loadWords();
            refreshWebdav();
            updateAgentFromConfig(base_);
        }
        auto done = std::move(webdavDone_);
        webdavDone_ = nullptr;
        if (done) {
            done(result->success, result->output);
        }
        refreshWebdavControls();
        return 0;
    }
    case kMessageProgress: {
        std::unique_ptr<std::wstring> text(reinterpret_cast<std::wstring *>(lParam));
        SetWindowTextW(status_, text->c_str());
        return 0;
    }
    case kMessageStartUpdate:
        TabCtrl_SetCurSel(tabs_, pageNamed(L"常规"));
        showPage(pageNamed(L"常规"));
        startUpdate();
        return 0;
    case kMessageUpdateChecked: {
        std::unique_ptr<std::pair<std::optional<update::Release>, std::string>> result(
            reinterpret_cast<std::pair<std::optional<update::Release>, std::string> *>(lParam));
        downloading_ = false;
        EnableWindow(updateCheck_, TRUE);
        release_ = result->first;
        showUpdateState();
        if (!release_) {
            SetWindowTextW(status_, (L"检查更新失败：" + widen(result->second)).c_str());
            return 0;
        }
        const auto latest = update::version(release_->tag);
        if (latest && update::isNewer(*latest, WOWTYPE_VERSION)) {
            SetWindowTextW(status_, (L"有新版本 " + widen(*latest)).c_str());
            if (updateAfterCheck_) {
                installUpdate();
            }
        } else {
            SetWindowTextW(status_, (L"已经是最新版（" + widen(WOWTYPE_VERSION) + L"）").c_str());
        }
        return 0;
    }
    case kMessageUpdateDownloaded: {
        std::unique_ptr<std::wstring> result(reinterpret_cast<std::wstring *>(lParam));
        downloading_ = false;
        showUpdateState();
        if (!result->empty() && (*result)[0] == L'!') {
            SetWindowTextW(status_, (L"更新失败：" + result->substr(1)).c_str());
            return 0;
        }
        // 运行安装程序（它自己问管理员权限），设置窗口退出：安装程序要换掉这个程序
        if (reinterpret_cast<INT_PTR>(ShellExecuteW(hwnd_, L"open", result->c_str(), nullptr, nullptr, SW_SHOWNORMAL)) <= 32) {
            SetWindowTextW(status_, (L"打不开安装程序：" + *result).c_str());
            return 0;
        }
        DestroyWindow(hwnd_);
        return 0;
    }
    case kMessageLocalDone: {
        std::unique_ptr<std::wstring> result(reinterpret_cast<std::wstring *>(lParam));
        downloading_ = false;
        EnableWindow(localModel_, TRUE);
        SetWindowTextW(status_, result->c_str());
        return 0;
    }
    case kMessageVoiceDone: {
        std::unique_ptr<std::wstring> result(reinterpret_cast<std::wstring *>(lParam));
        downloading_ = false;
        EnableWindow(voiceDownload_, TRUE);
        SetWindowTextW(status_, result->c_str());
        return 0;
    }
    case WM_DESTROY:
        stopTranslateTest();
        stopSyncPairing();
        removeTempDir(webdavCleanupDir_);
        webdavCleanupDir_.clear();
        if (backgroundBrush_) {
            DeleteObject(backgroundBrush_);
        }
        if (fieldBrush_) {
            DeleteObject(fieldBrush_);
        }
        PostQuitMessage(0);
        return 0;
    default:
        break;
    }
    return DefWindowProcW(hwnd_, message, wParam, lParam);
}

} // namespace

/// 把 WowType 加进（或移出）当前用户的键盘列表（「设置 → 时间和语言 → 语言」里中文下面的键盘），没有中文就连中文一起加。
/// 安装程序装完、卸载前以原来的用户身份调（--enable-input / --disable-input），和 macOS 装完加进输入法、Linux 加进 fcitx5 一样。
/// 用系统 input.dll 的 InstallLayoutOrTip（Windows 文档里给输入法安装程序用的）。
// ---- 跨设备复制粘贴的后台进程
//
// wowtype-settings.exe --sync-agent：一个不显示的窗口，听剪贴板变化，把复制的文字交给核心发出去；别的设备
// 复制过来的放进系统剪贴板（Ctrl+V 就能贴，输入法的剪贴板历史也看得到）。开了「跨设备复制粘贴」并保存时由设置
// 窗口起，以后登录时自己起（HKCU 的 Run）；设置里关掉以后它下一秒自己退。同一时间只有一个。

namespace {

struct SyncAgent {
    WowtypeSync *sync = nullptr;
    /// 剪贴板上现在的文字。nullopt：现在读不了，或者复制它的程序说了别拿走（密码管理器）
    std::optional<std::string> text;
    /// 上次看到的 wowtype.conf、webdav.json 原文（变了才重新配置）
    std::optional<std::string> configText;
    std::optional<std::string> webdavText;
    bool configured = false;
    /// 这两样任一开着代理才跑；定时器只看 dataSync。
    bool clipboard = false;
    bool dataSync = false;
    /// 剪贴板监听只在 ClipboardSync 开着时加（关着时不读剪贴板内容，隐私）。
    bool listening = false;
};

SyncAgent *syncAgent = nullptr;

/// 复制的程序给剪贴板标了「别让监视剪贴板的程序拿走」（密码管理器会标）。
bool clipboardExcluded() {
    static const UINT exclude = RegisterClipboardFormatW(L"ExcludeClipboardContentFromMonitorProcessing");
    static const UINT history = RegisterClipboardFormatW(L"CanIncludeInClipboardHistory");
    static const UINT cloud = RegisterClipboardFormatW(L"CanUploadToCloudClipboard");
    if (exclude && IsClipboardFormatAvailable(exclude)) {
        return true;
    }
    // 这两个是 DWORD：0 表示不许进剪贴板历史 / 不许传到别的设备
    for (const UINT format : {history, cloud}) {
        if (!format || !IsClipboardFormatAvailable(format)) {
            continue;
        }
        if (HANDLE data = GetClipboardData(format)) {
            if (GlobalSize(data) >= sizeof(DWORD)) {
                if (const auto *value = static_cast<const DWORD *>(GlobalLock(data))) {
                    const bool refused = *value == 0;
                    GlobalUnlock(data);
                    if (refused) {
                        return true;
                    }
                }
            }
        }
    }
    return false;
}

/// 读剪贴板上的文字。读不了、标了别拿走是 nullopt；没有文字（复制的是图片、文件）是空串。
std::optional<std::string> readClipboardText(HWND owner) {
    bool opened = false;
    // 别的程序正开着剪贴板时要等一下
    for (int attempt = 0; attempt < 5 && !(opened = OpenClipboard(owner) != 0); ++attempt) {
        Sleep(20);
    }
    if (!opened) {
        return std::nullopt;
    }
    std::optional<std::string> text = std::string();
    if (clipboardExcluded()) {
        text = std::nullopt;
    } else if (IsClipboardFormatAvailable(CF_UNICODETEXT)) {
        if (HANDLE data = GetClipboardData(CF_UNICODETEXT)) {
            if (const auto *chars = static_cast<const wchar_t *>(GlobalLock(data))) {
                text = narrow(chars);
                GlobalUnlock(data);
            }
        }
    }
    CloseClipboard();
    // 太长的核心反正不发，不留一大段在内存里
    if (text && text->size() > 16 * 1024) {
        text = std::string();
    }
    return text;
}

bool writeClipboardText(HWND owner, const std::string &text) {
    const std::wstring wide = widen(text);
    const SIZE_T bytes = (wide.size() + 1) * sizeof(wchar_t);
    HGLOBAL memory = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if (!memory) {
        return false;
    }
    if (auto *target = static_cast<wchar_t *>(GlobalLock(memory))) {
        std::memcpy(target, wide.c_str(), bytes);
        GlobalUnlock(memory);
    }
    bool opened = false;
    for (int attempt = 0; attempt < 5 && !(opened = OpenClipboard(owner) != 0); ++attempt) {
        Sleep(20);
    }
    if (!opened) {
        GlobalFree(memory);
        return false;
    }
    EmptyClipboard();
    // 放进去以后内存归系统管；没放成要自己还
    const bool placed = SetClipboardData(CF_UNICODETEXT, memory) != nullptr;
    if (!placed) {
        GlobalFree(memory);
    }
    CloseClipboard();
    return placed;
}

/// 读设置、照着配核心。剪贴板和数据同步都关掉时返回 false（后台进程该退了）。
void spawnDataSync(bool startup);

bool configureSyncAgent(SyncAgent &agent) {
    const auto text = readFile(dataDir() + L"\\wowtype.conf");
    const auto webdav = readFile(webdavStateFile());
    if (agent.configured && text == agent.configText && webdav == agent.webdavText) {
        return agent.clipboard || agent.dataSync;
    }
    agent.configText = text;
    agent.webdavText = webdav;
    agent.configured = true;
    const Config config = text ? Config::parse(*text) : Config();
    const bool clipboard = config.flag("ClipboardSync");
    const bool dataSync = datasync::dataSyncEnabled(config, webdav.value_or(""));
    const bool wasDataSync = agent.dataSync;
    agent.dataSync = dataSync;
    agent.clipboard = clipboard;
    // 数据同步从关到开：补一次 --startup（登录启动的那次也走这里）。
    if (dataSync && !wasDataSync) {
        spawnDataSync(true);
    }
    if (!clipboard) {
        // 剪贴板关了：放掉核心，定时器（如果数据同步开着）接着跑。
        if (agent.sync) {
            wowtype_sync_free(agent.sync);
            agent.sync = nullptr;
        }
        agent.text.reset();
        return dataSync;
    }
    if (!agent.sync) {
        agent.sync = wowtype_sync_new();
    }
    if (!agent.sync) {
        agent.clipboard = false;
        return dataSync; // 核心没带跨设备复制粘贴，但数据同步还能单独跑
    }
    const std::string state = narrow(syncStateFile());
    const std::string key = narrow(syncRelayKeyFile());
    const std::string relay = config.value("ClipboardSyncRelayUrl");
    const std::string name = syncDeviceName(config);
    WowtypeSyncConfig raw{};
    raw.size = sizeof(raw);
    raw.enabled = 1;
    raw.lan = config.flag("ClipboardSyncLan") ? 1 : 0;
    raw.relay_url = relay.c_str();
    raw.relay_key_file = key.c_str();
    raw.state_file = state.c_str();
    raw.device_name = name.c_str();
    wowtype_sync_configure(agent.sync, &raw);
    return true;
}

/// 起一个同目录的 wowtype-sync.exe：启动时 --startup，以后每 30 分钟 --periodic（CLI 没到点会立刻退出）。
/// 只由单例代理调用，TSF 的每个应用进程不各起一份。
void spawnDataSync(bool startup) {
    if (!fileExists(webdavHelperFile())) {
        return;
    }
    const auto args = datasync::buildDataSyncCommand(narrow(webdavHelperFile()), startup,
                                                      narrow(webdavStateFile()), narrow(dataDir()),
                                                      narrow(webdavConfFile()));
    std::wstring command = commandLine(args);
    STARTUPINFOW startupInfo{};
    startupInfo.cb = sizeof startupInfo;
    PROCESS_INFORMATION process{};
    // 不显示窗口，也不等它；同步逻辑、网络和磁盘都在子进程里。
    if (CreateProcessW(webdavHelperFile().c_str(), command.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr,
                       nullptr, &startupInfo, &process)) {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
}

void tickSyncAgent(HWND hwnd, SyncAgent &agent) {
    if (!configureSyncAgent(agent)) {
        // 两样都关了：连登录启动也别留，然后退出。
        setSyncAgent(false);
        DestroyWindow(hwnd);
        return;
    }
    // 剪贴板同步关着时不加监听、也不读剪贴板内容（只开数据同步的用户不该被读到剪贴板）。
    if (agent.clipboard && !agent.listening) {
        AddClipboardFormatListener(hwnd);
        agent.listening = true;
        // 刚打开时把剪贴板现在的内容当基准（和以前启动时一样）。
        agent.text = readClipboardText(hwnd);
    } else if (!agent.clipboard && agent.listening) {
        RemoveClipboardFormatListener(hwnd);
        agent.listening = false;
        agent.text.reset();
    }
    if (!agent.clipboard || !agent.sync) {
        return;
    }
    // 没变也照报同一段（空的也报）：核心重新起来以后（刚配好对、换了设置）靠它认出「没变」，
    // 第一次报的只当基准
    if (agent.text) {
        wowtype_sync_observe(agent.sync, agent.text->c_str());
    }
    // 最近十分钟有人动过键盘鼠标：中转服务那边保持连接，别的设备复制的马上能到
    LASTINPUTINFO input{};
    input.cbSize = sizeof(input);
    if (GetLastInputInfo(&input) && GetTickCount() - input.dwTime < 10 * 60 * 1000) {
        wowtype_sync_touch(agent.sync);
    }
    std::optional<std::string> latest;
    while (const char *received = wowtype_sync_poll(agent.sync)) {
        latest = received;
    }
    // 放进系统剪贴板：Ctrl+V 能贴。放进去会触发一次「剪贴板变了」，读回来的还是这一段，核心认得出来、不往回发
    if (latest && writeClipboardText(hwnd, *latest)) {
        agent.text = *latest;
    }
}

LRESULT CALLBACK syncAgentProc(HWND hwnd, UINT message, WPARAM wParam, LPARAM lParam) {
    switch (message) {
    case WM_CLIPBOARDUPDATE:
        // 剪贴板同步关着时连内容都不读（数据同步代理不需要剪贴板）。
        if (syncAgent && syncAgent->clipboard) {
            syncAgent->text = readClipboardText(hwnd);
        }
        return 0;
    case WM_TIMER:
        if (wParam == kTimerDataSync) {
            if (syncAgent && configureSyncAgent(*syncAgent) && syncAgent->dataSync) {
                spawnDataSync(false);
            }
            return 0;
        }
        if (syncAgent) {
            tickSyncAgent(hwnd, *syncAgent);
        }
        return 0;
    case WM_QUERYENDSESSION:
        return TRUE;
    case WM_ENDSESSION:
    case WM_CLOSE:
        // 注销、安装程序换新版本、卸载
        DestroyWindow(hwnd);
        return 0;
    case WM_DESTROY:
        RemoveClipboardFormatListener(hwnd);
        KillTimer(hwnd, 1);
        KillTimer(hwnd, kTimerDataSync);
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcW(hwnd, message, wParam, lParam);
    }
}

} // namespace

int runSyncAgent(HINSTANCE instance) {
    // 同一时间只有一个
    HANDLE mutex = CreateMutexW(nullptr, TRUE, L"Local\\WowTypeSyncAgent");
    if (!mutex || GetLastError() == ERROR_ALREADY_EXISTS) {
        return 0;
    }
    SyncAgent agent;
    if (!configureSyncAgent(agent)) {
        return 0; // 设置里没开
    }
    WNDCLASSEXW cls{};
    cls.cbSize = sizeof(cls);
    cls.lpfnWndProc = syncAgentProc;
    cls.hInstance = instance;
    cls.lpszClassName = kSyncAgentClass;
    RegisterClassExW(&cls);
    // 一个从不显示的普通窗口（不是只收消息的窗口）：安装程序换新版本时要找得到它、叫它退
    HWND hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, kSyncAgentClass, L"WowType 跨设备复制粘贴", WS_POPUP, 0, 0, 0, 0,
                                nullptr, nullptr, instance, nullptr);
    if (!hwnd) {
        return 1;
    }
    syncAgent = &agent;
    // 安装程序换完新版本以后把它再起起来
    RegisterApplicationRestart(L"--sync-agent", 0);
    // 剪贴板监听和第一份剪贴板内容由 tickSyncAgent 按 ClipboardSync 开关决定（关着时不读）。
    SetTimer(hwnd, 1, 1000, nullptr);
    // 30 分钟醒一次，调同目录的 wowtype-sync.exe webdav-dict-sync --periodic；启动时 configureSyncAgent
    // 已经补跑过一次 --startup。只有这个单例代理有定时器，TSF 的应用进程没有。
    SetTimer(hwnd, kTimerDataSync, kDataSyncIntervalMs, nullptr);
    MSG msg;
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    syncAgent = nullptr;
    if (agent.sync) {
        wowtype_sync_free(agent.sync);
    }
    ReleaseMutex(mutex);
    CloseHandle(mutex);
    return 0;
}

/// 叫正在跑的后台进程退（卸载、换版本）。
void closeSyncAgent() {
    if (HWND agent = FindWindowW(kSyncAgentClass, nullptr)) {
        PostMessageW(agent, WM_CLOSE, 0, 0);
    }
}

/// 开着：登录时自己起（HKCU 的 Run），现在没在跑就起一个。关了：不再自己起（开着的那个看到设置变了会退）。
void setSyncAgent(bool enabled) {
    if (!enabled) {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, kRunKey, kSyncRunValue);
        return;
    }
    wchar_t path[MAX_PATH] = {};
    if (!GetModuleFileNameW(nullptr, path, MAX_PATH)) {
        return;
    }
    std::wstring command = L"\"" + std::wstring(path) + L"\" --sync-agent";
    RegSetKeyValueW(HKEY_CURRENT_USER, kRunKey, kSyncRunValue, REG_SZ, command.c_str(),
                    static_cast<DWORD>((command.size() + 1) * sizeof(wchar_t)));
    if (FindWindowW(kSyncAgentClass, nullptr)) {
        return; // 已经在跑
    }
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION process{};
    // CreateProcessW 会改命令行那块内存，要给它一份能写的
    if (CreateProcessW(path, command.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &startup, &process)) {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
}

int changeInputList(bool enable) {
    using InstallLayoutOrTipFn = BOOL(WINAPI *)(LPCWSTR, DWORD);
    HMODULE input = LoadLibraryW(L"input.dll");
    const auto install =
        input ? reinterpret_cast<InstallLayoutOrTipFn>(GetProcAddress(input, "InstallLayoutOrTip")) : nullptr;
    if (!install) {
        return 2;
    }
    // 0804:{文本服务 CLSID}{配置 GUID}（和 windows/src/tsf/globals.cpp 一样）
    const wchar_t *tip = L"0804:{A895B83F-8F60-4990-A48F-17821E3BC14A}{8106DB80-2DC6-4558-B368-86D26F78EC68}";
    constexpr DWORD kUninstall = 0x00000001; // ILOT_UNINSTALL
    const BOOL ok = install(tip, enable ? 0 : kUninstall);
    FreeLibrary(input);
    return ok ? 0 : 1;
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    if (wcsstr(GetCommandLineW(), L"--enable-input")) {
        return changeInputList(true);
    }
    if (wcsstr(GetCommandLineW(), L"--disable-input")) {
        // 卸载：后台同步进程也停掉、不再登录时自己起
        setSyncAgent(false);
        closeSyncAgent();
        return changeInputList(false);
    }
    if (wcsstr(GetCommandLineW(), L"--sync-agent")) {
        return runSyncAgent(instance);
    }
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    // 已经开着：切过去
    if (HWND existing = FindWindowW(kClassName, nullptr)) {
        ShowWindow(existing, SW_RESTORE);
        SetForegroundWindow(existing);
        if (wcsstr(GetCommandLineW(), L"--update")) {
            PostMessageW(existing, kMessageStartUpdate, 0, 0);
        }
        return 0;
    }
    CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    INITCOMMONCONTROLSEX controls{sizeof controls, ICC_TAB_CLASSES | ICC_STANDARD_CLASSES | ICC_LISTVIEW_CLASSES};
    InitCommonControlsEx(&controls);
    SettingsWindow window;
    if (!window.create(instance)) {
        return 1;
    }
    if (wcsstr(GetCommandLineW(), L"--update")) {
        window.startUpdate();
    }
    // --page <页名>：打开就在那一页（菜单、CI 截图用）
    {
        int argc = 0;
        LPWSTR *argv = CommandLineToArgvW(GetCommandLineW(), &argc);
        for (int i = 1; argv && i + 1 < argc; ++i) {
            if (std::wstring(argv[i]) == L"--page") {
                window.openPage(argv[i + 1]);
            }
        }
        LocalFree(argv);
    }
    MSG msg;
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        if (!IsDialogMessageW(GetActiveWindow(), &msg)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    return 0;
}
