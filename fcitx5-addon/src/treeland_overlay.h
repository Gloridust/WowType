#ifndef WOWTYPE_FCITX5_TREELAND_OVERLAY_H
#define WOWTYPE_FCITX5_TREELAND_OVERLAY_H

#include <memory>

namespace wowtype {

/// Treeland/DDE Wayland 的语音浮条和展开网格渲染器。在插件进程内运行一个独立的
/// Wayland 客户端线程，通过会话总线的 Voice1 / Grid1 协议和插件通信；不是单独的可执行文件。
class TreelandOverlay {
public:
    /// enableVoice / enableGrid：只登记启用了的浮层服务名。
    explicit TreelandOverlay(bool enableVoice = true, bool enableGrid = true);
    ~TreelandOverlay();
    TreelandOverlay(const TreelandOverlay &) = delete;
    TreelandOverlay &operator=(const TreelandOverlay &) = delete;
    TreelandOverlay(TreelandOverlay &&) = delete;
    TreelandOverlay &operator=(TreelandOverlay &&) = delete;

    /// 启动后台渲染线程；出错后会在后台重试，直到 stop()。
    void start();
    /// 停止渲染线程并等待它退出。
    void stop();

private:
    class Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace wowtype

#endif // WOWTYPE_FCITX5_TREELAND_OVERLAY_H
