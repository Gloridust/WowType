#ifndef WOWTYPE_FCITX5_TREELAND_H
#define WOWTYPE_FCITX5_TREELAND_H

#include <cstddef>
#include <cstdlib>
#include <string_view>

namespace wowtype {

/// ASCII 大小写不敏感比较，给桌面环境变量用（不依赖 locale）。
inline bool asciiIEquals(std::string_view a, std::string_view b) {
    if (a.size() != b.size()) {
        return false;
    }
    for (std::size_t i = 0; i < a.size(); ++i) {
        unsigned char ca = static_cast<unsigned char>(a[i]);
        unsigned char cb = static_cast<unsigned char>(b[i]);
        if (ca >= 'A' && ca <= 'Z') {
            ca = static_cast<unsigned char>(ca - 'A' + 'a');
        }
        if (cb >= 'A' && cb <= 'Z') {
            cb = static_cast<unsigned char>(cb - 'A' + 'a');
        }
        if (ca != cb) {
            return false;
        }
    }
    return true;
}

/// 当前桌面是不是 DDE（XDG_CURRENT_DESKTOP 的冒号分隔项里有 DDE / Deepin，
/// 或者系统设置了 DDE_CURRENT_COMPOSITOR）。
inline bool desktopIsDde() {
    if (const char *desktop = std::getenv("XDG_CURRENT_DESKTOP"); desktop && *desktop) {
        std::string_view rest(desktop);
        while (!rest.empty()) {
            const std::size_t colon = rest.find(':');
            const std::string_view item = rest.substr(0, colon);
            if (asciiIEquals(item, "DDE") || asciiIEquals(item, "Deepin")) {
                return true;
            }
            if (colon == std::string_view::npos) {
                break;
            }
            rest.remove_prefix(colon + 1);
        }
        return false;
    }
    if (const char *compositor = std::getenv("DDE_CURRENT_COMPOSITOR"); compositor && *compositor) {
        return true;
    }
    return false;
}

inline bool sessionIsWayland() {
    if (const char *type = std::getenv("XDG_SESSION_TYPE"); type && *type) {
        return asciiIEquals(type, "wayland");
    }
    const char *display = std::getenv("WAYLAND_DISPLAY");
    return display && *display;
}

/// DDE 的 Wayland 会话只支持 Treeland。DDE 的 X11 会话（以及别的桌面的 Wayland）不算。
inline bool isTreelandDesktop() { return desktopIsDde() && sessionIsWayland(); }

/// Treeland 的 `org.deepin.treeland.im-candidate-panel` 面板由合成器按 text-input 光标定位，
/// 只有通过 zwp_input_method_v2/text-input-v3 接入的原生应用（fcitx5 的 wayland_v2 前端）才有这个锚点。
/// 其他前端（XIM / DBus / fcitx4 等）只要能拿到屏幕绝对光标矩形，就由客户端用 layer-shell 自己定位；
/// 拿不到光标或只给相对窗口坐标时仍退回候选框里的文字提示/文字网格。
inline bool treelandOverlayFrontendAllowed(std::string_view frontend, bool hasCursor, bool relative) {
    return frontend == "wayland_v2" || (hasCursor && !relative);
}

inline bool overlayAllowedFor(bool treeland, std::string_view frontend, bool hasCursor = false,
                              bool relative = false) {
    return !treeland || treelandOverlayFrontendAllowed(frontend, hasCursor, relative);
}

} // namespace wowtype

#endif // WOWTYPE_FCITX5_TREELAND_H
