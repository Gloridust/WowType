// 词库 WebDAV 同步定时器的单元测试（不依赖 fcitx5）。由 scripts/addon-test.sh 运行。

#include "data_sync.h"

#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace {

int failures = 0;

void check(bool ok, const std::string &what) {
    std::printf("%s %s\n", ok ? "ok  " : "FAIL", what.c_str());
    if (!ok) {
        ++failures;
    }
}

std::string slurp(const std::vector<std::string> &args) {
    std::string out;
    for (const auto &arg : args) {
        if (!out.empty()) {
            out += ' ';
        }
        out += arg;
    }
    return out;
}

} // namespace

int main() {
    namespace ds = wowtype::datasync;
    std::error_code ec;
    const std::filesystem::path dir =
        std::filesystem::temp_directory_path(ec) /
        ("wowtype-data-sync-test-" + std::to_string(::getpid()));
    std::filesystem::remove_all(dir, ec);
    std::filesystem::create_directories(dir, ec);

    // 命令行查找：WOWTYPE_SYNC_BIN 优先；设了却不是可执行文件时不兜底；都没有是空。
    const std::string fake = (dir / "wowtype-sync").string();
    {
        std::ofstream(fake) << "#!/bin/sh\nexit 0\n";
        std::filesystem::permissions(fake, std::filesystem::perms::owner_all,
                                     std::filesystem::perm_options::replace);
    }
    check(ds::executableFile(fake), "找到测试用的可执行文件");
    check(ds::findBinary(fake, "", "/no/such/wowtype-sync") == fake,
          "WOWTYPE_SYNC_BIN 优先");
    check(ds::findBinary("", (dir / "addon").string(), fake) == fake,
          "WOWTYPE_SYNC_BIN 没设时用 fallback");
    check(ds::findBinary("", (dir / "addon").string(), "/no/such/wowtype-sync").empty(),
          "插件旁边没有、fallback 不是可执行文件时找不到");
    check(ds::findBinary(fake, (dir / "addon").string(), "/no/such/wowtype-sync") == fake,
          "插件旁边没有时用 WOWTYPE_SYNC_BIN");
    // 插件同目录（安装包把 wowtype-sync 放在插件旁边）
    const std::string addonDir = (dir / "addon").string();
    const std::string beside = (dir / "addon" / "wowtype-sync").string();
    std::filesystem::create_directories(addonDir, ec);
    {
        std::ofstream(beside) << "#!/bin/sh\nexit 0\n";
        std::filesystem::permissions(beside, std::filesystem::perms::owner_all,
                                     std::filesystem::perm_options::replace);
    }
    check(ds::findBinary("", addonDir, "/no/such/wowtype-sync") == beside,
          "WOWTYPE_SYNC_BIN 没设时找插件旁边的 wowtype-sync");
    check(ds::findBinary((dir / "missing").string(), addonDir, beside).empty(),
          "WOWTYPE_SYNC_BIN 指了不存在的文件时不再兜底（测试可以据此模拟没装命令行）");

    // 找不到命令行：返回 nullptr，不 spawn，不崩（引擎构造会走这条路）。
    ds::Settings missing{"", (dir / "webdav.json").string(), dir.string(),
                         (dir / "wowtype.conf").string()};
    bool spawned = false;
    auto noTimer = ds::start(missing, std::chrono::milliseconds(20),
                             [&](const std::string &, const std::vector<std::string> &) { spawned = true; });
    check(noTimer == nullptr && !spawned, "找不到 wowtype-sync 时不起线程、不 spawn");

    // 定时器：先 --startup，之后按 interval 跑 --periodic，stop 以后不再跑。
    ds::Settings settings{fake, (dir / "webdav.json").string(), dir.string(),
                          (dir / "wowtype.conf").string()};
    std::mutex mutex;
    std::condition_variable cv;
    std::vector<std::vector<std::string>> calls;
    auto timer = ds::start(settings, std::chrono::milliseconds(20),
                           [&](const std::string &bin, const std::vector<std::string> &args) {
                               std::lock_guard<std::mutex> lock(mutex);
                               check(bin == fake, "spawn 的程序是找到的 wowtype-sync");
                               calls.push_back(args);
                               cv.notify_all();
                           });
    check(timer != nullptr, "找到命令行时起定时线程");
    {
        std::unique_lock<std::mutex> lock(mutex);
        cv.wait_for(lock, std::chrono::seconds(2), [&] { return calls.size() >= 2; });
    }
    std::vector<std::vector<std::string>> first;
    {
        std::lock_guard<std::mutex> lock(mutex);
        first = calls;
    }
    const std::string startup = first.empty() ? "" : slurp(first.front());
    check(first.size() >= 2 && startup.find("webdav-dict-sync --startup --state ") == 0,
          "启动时先跑一次 --startup：" + startup);
    check(!first.empty() && slurp(first.front()).find(" --data-dir " + dir.string() + " ") !=
                                std::string::npos &&
              slurp(first.front()).find(" --conf " + (dir / "wowtype.conf").string()) !=
                  std::string::npos,
          "命令行带上 --data-dir 和 --conf：" + startup);
    bool sawPeriodic = false;
    for (const auto &args : first) {
        const std::string line = slurp(args);
        if (line.find("webdav-dict-sync --periodic --state ") == 0) {
            sawPeriodic = true;
        }
    }
    check(sawPeriodic, "到点以后跑 --periodic");
    check(!first.empty() && slurp(first.front()).find("--force") == std::string::npos &&
              (!sawPeriodic || slurp(first.back()).find("--force") == std::string::npos),
          "自动同步不带 --force");

    ds::stop(timer);
    check(timer == nullptr, "stop 后定时器句柄清空");
    std::this_thread::sleep_for(std::chrono::milliseconds(120));
    std::size_t after = 0;
    {
        std::lock_guard<std::mutex> lock(mutex);
        after = calls.size();
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(120));
    std::size_t later = 0;
    {
        std::lock_guard<std::mutex> lock(mutex);
        later = calls.size();
    }
    check(after == later, "stop 以后不再 spawn（" + std::to_string(after) + " -> " +
                             std::to_string(later) + "）");

    // SaveStamp：自己刚存完的文件时间不能当成“外面的改动”，外面改过才算。
    //   载入 S0 -> 排队存盘（文件还是 S0，不算外部改动）-> 写完（文件变成 S1，不算外部改动）
    //   -> 外面改成 S2（算外部改动）-> 合并后记下 S2（不算）
    {
        ds::SaveStamp stamp;
        stamp.recordLoaded({10, 100});
        check(!stamp.changed({10, 100}), "刚载入的文件不算外部改动");

        stamp.queueSelfSave();
        check(stamp.pending(), "排了后台存盘后是 pending");
        check(!stamp.changed({10, 100}), "自己排了存盘、还没写完（文件没变）时不算外部改动");
        check(stamp.changed({11, 101}), "存盘还没写完时文件被外面改了（大小/时间变了）算外部改动");

        // 写完以后：用写完的文件时间收尾，之前 pending 时看到的“变化”就不算了
        check(stamp.finishSelfSave({12, 102}), "确认写完以后收尾");
        check(!stamp.pending(), "收尾以后不再是 pending");
        check(!stamp.changed({12, 102}), "自己存盘写下的时间不算外部改动（不会白合并）");

        check(!stamp.finishSelfSave({99, 999}) && !stamp.changed({12, 102}),
              "没排存盘时 finish 不生效");

        check(stamp.changed({13, 103}), "外面改过（S2）算外部改动");
        stamp.recordLoaded({13, 103});
        check(!stamp.changed({13, 103}), "合并以后记下新时间，不再算外部改动");

        stamp.queueSelfSave();
        stamp.cancelSelfSave();
        check(!stamp.pending() && !stamp.changed({13, 103}),
              "写失败 cancel 以后保留上次的时间，下次还会再合并/再存");
    }

    std::filesystem::remove_all(dir, ec);
    std::printf(failures ? "DATA SYNC TEST FAILED (%d)\n" : "DATA SYNC TEST OK\n", failures);
    return failures ? 1 : 0;
}
