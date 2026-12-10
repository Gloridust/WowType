#pragma once

/// 词库 WebDAV 同步的定时器（Linux 插件）。
///
/// 插件的按键线程上不做网络：引擎启动时起一个分离的线程，立刻跑一次 `--startup`，
/// 以后每 30 分钟跑一次 `--periodic`。真的要不要同步、什么时候同步由命令行看
/// `webdav.json` 里的 `next_due_ms`，这里只负责按时把子进程叫起来。
///
/// 这个头文件只用标准库（加 POSIX 的 access），不依赖 fcitx5，测试可以单独编。

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include <unistd.h>

namespace wowtype::datasync {

/// 定时同步的周期：30 分钟醒一次，命令行没到点会立刻退出（几毫秒）。
inline constexpr std::chrono::milliseconds kPeriodicInterval =
    std::chrono::milliseconds(30 * 60 * 1000);

/// 同步命令要用到的路径。命令行只从这两个文件里读状态和设置，秘密不进 argv。
struct Settings {
    /// wowtype-sync 的路径，空表示没找到。
    std::string bin;
    /// `webdav.json`（~/.config/wowtype/webdav.json）。
    std::string stateFile;
    /// user.tsv / history.tsv 所在目录。
    std::string dataDir;
    /// fcitx5 的 wowtype.conf（--conf；自动同步不下载配置，只用来对比/上传）。
    std::string confFile;
};

inline std::string joinPath(const std::string &dir, const std::string &name) {
    if (dir.empty()) {
        return {};
    }
    return (std::filesystem::path(dir) / name).string();
}

inline bool executableFile(const std::string &path) {
    if (path.empty()) {
        return false;
    }
    std::error_code ec;
    if (!std::filesystem::is_regular_file(path, ec) || ec) {
        return false;
    }
    return ::access(path.c_str(), X_OK) == 0;
}

/// 按顺序找 wowtype-sync：WOWTYPE_SYNC_BIN（设了就是它，找不到也不再兜底）>
/// 插件旁边的 wowtype-sync > fallback（/usr/bin/wowtype-sync）。都没有返回空。
inline std::string findBinary(const std::string &fromEnv, const std::string &addonDir,
                              const std::string &fallback) {
    if (!fromEnv.empty()) {
        return executableFile(fromEnv) ? fromEnv : std::string();
    }
    if (const std::string beside = joinPath(addonDir, "wowtype-sync"); executableFile(beside)) {
        return beside;
    }
    return executableFile(fallback) ? fallback : std::string();
}

/// `wowtype-sync webdav-dict-sync --startup|--periodic --state … --data-dir … --conf …`
inline std::vector<std::string> argsFor(const Settings &settings, bool startup) {
    return {"webdav-dict-sync", startup ? "--startup" : "--periodic",
            "--state",         settings.stateFile,
            "--data-dir",      settings.dataDir,
            "--conf",          settings.confFile};
}

/// 定时线程和引擎之间的共享状态。线程只拿这个 shared_ptr，不碰引擎：
/// 引擎析构时 stop()，线程就算还在等子进程也不会访问已经没了的对象。
struct State {
    std::atomic<bool> stop{false};
    std::mutex mutex;
    std::condition_variable cv;
};

/// 一个用户数据文件的修改时间。用来区分“外面的进程改了文件”和“刚才自己存盘写了文件”：
/// 后台存盘是异步的，排队时文件还没变；只有 save_wait 说写完了，当前时间才是自己写下的。
class SaveStamp {
public:
    using Stamp = std::pair<std::uintmax_t, long long>;

    /// 载入完成（或者合并外部改动以后）：记下文件时间。
    void recordLoaded(Stamp current) {
        stamp_ = current;
        pending_ = false;
    }

    /// 排了一次后台存盘：写没写完还不知道。
    void queueSelfSave() { pending_ = true; }

    /// 后台存盘已经确认写完：现在的文件就是我们刚写下的。
    /// 没排过存盘时什么也不做（返回 false）。
    bool finishSelfSave(Stamp current) {
        if (!pending_) {
            return false;
        }
        stamp_ = current;
        pending_ = false;
        return true;
    }

    /// 后台存盘写失败了：别把当前（可能没写成的）文件时间当成自己的，下次存再试。
    void cancelSelfSave() { pending_ = false; }

    bool pending() const { return pending_; }

    /// 磁盘上的时间和上次载入/写完的不一样：是外面的进程改了。
    bool changed(Stamp current) const { return current != stamp_; }

private:
    Stamp stamp_{};
    bool pending_ = false;
};

/// 起子进程（在定时线程上调用）。参数是程序名和完整的 argv[1..]。
using Spawn = std::function<void(const std::string &, const std::vector<std::string> &)>;

/// 起定时线程：马上跑一次 --startup，以后每个 interval 跑一次 --periodic。
/// bin 为空或者 spawn 为空时什么都不做，返回 nullptr（找不到命令行时只记一次日志，
/// 不反复尝试）。返回的 state 交给 stop()；线程是分离的，不 join。
inline std::shared_ptr<State> start(Settings settings, std::chrono::milliseconds interval,
                                    Spawn spawn) {
    if (settings.bin.empty() || !spawn) {
        return nullptr;
    }
    auto state = std::make_shared<State>();
    std::thread([state, settings = std::move(settings), interval,
                 spawn = std::move(spawn)]() mutable {
        if (!state->stop.load()) {
            spawn(settings.bin, argsFor(settings, true));
        }
        std::unique_lock<std::mutex> lock(state->mutex);
        while (!state->stop.load()) {
            if (state->cv.wait_for(lock, interval, [&state] { return state->stop.load(); })) {
                break;
            }
            lock.unlock();
            if (state->stop.load()) {
                break;
            }
            spawn(settings.bin, argsFor(settings, false));
            lock.lock();
        }
    }).detach();
    return state;
}

/// 停定时线程（不 join）：置位、叫醒，线程下次醒来就退出。
inline void stop(std::shared_ptr<State> &state) {
    if (!state) {
        return;
    }
    {
        std::lock_guard<std::mutex> lock(state->mutex);
        state->stop.store(true);
    }
    state->cv.notify_all();
    state.reset();
}

} // namespace wowtype::datasync
