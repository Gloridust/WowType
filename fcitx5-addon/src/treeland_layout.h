#ifndef WOWTYPE_FCITX5_TREELAND_LAYOUT_H
#define WOWTYPE_FCITX5_TREELAND_LAYOUT_H

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>
#include <vector>

namespace wowtype {

/// fcitx5 送来的光标矩形和前端信息，与 Voice1/Grid1 D-Bus 参数一致。
struct OverlayCursor {
    int32_t x = 0, y = 0, w = 0, h = 0;
    bool relative = false;
    double scale = 1.0;
    std::string frontend;
    bool x11 = false;
};

/// 一个输出在 Wayland 逻辑坐标系里的位置/尺寸，以及该输出的缩放系数。
struct OverlayOutput {
    double x = 0, y = 0, w = 0, h = 0;
    double scale = 1.0;
};

/// 浮层最终怎么摆：Tag 交给 Treeland 的候选面板管理器；Layer 由客户端用
/// zwlr_layer_shell_v1 定位到某个输出的 localX/localY。
struct OverlayPlacement {
    bool valid = false;
    bool tag = false;
    int outputIndex = -1;
    int localX = 0, localY = 0;
    bool bottomCenter = false;
};

/// 语音浮条在一次说话里记住的左边位置（GNOME 扩展的锚点迟滞）。
struct VoiceAnchor {
    bool initialized = false;
    double x = 0;
};

/// XWayland 把整个输出布局按所有输出里最大的缩放系数放大成物理像素坐标空间。
inline double xwaylandScale(const std::vector<OverlayOutput> &outputs) {
    double scale = 1.0;
    for (const auto &out : outputs) {
        if (std::isfinite(out.scale) && out.scale > scale) {
            scale = out.scale;
        }
    }
    return scale;
}

/// 把光标矩形换算到 Treeland 的 Wayland 逻辑坐标。没有光标（全 0）、相对窗口坐标
/// （需要窗口位置，Wayland 客户端拿不到）返回 false，调用方走底部居中回退。
inline bool normalizeCursor(const OverlayCursor &cursor, double xscale, double &x, double &y, double &w,
                            double &h) {
    if (cursor.x == 0 && cursor.y == 0 && cursor.w == 0 && cursor.h == 0) {
        return false;
    }
    if (cursor.relative) {
        return false;
    }
    const double div = cursor.x11 && xscale > 0 ? xscale : 1.0;
    x = static_cast<double>(cursor.x) / div;
    y = static_cast<double>(cursor.y) / div;
    w = std::max(0.0, static_cast<double>(cursor.w) / div);
    h = std::max(0.0, static_cast<double>(cursor.h) / div);
    return std::isfinite(x) && std::isfinite(y) && std::isfinite(w) && std::isfinite(h);
}

inline bool pointInOutput(const OverlayOutput &out, double px, double py) {
    return out.w > 0 && out.h > 0 && px >= out.x && px < out.x + out.w && py >= out.y &&
           py < out.y + out.h;
}

inline int outputForPoint(const std::vector<OverlayOutput> &outputs, double px, double py) {
    for (std::size_t i = 0; i < outputs.size(); ++i) {
        if (pointInOutput(outputs[i], px, py)) {
            return static_cast<int>(i);
        }
    }
    return -1;
}

inline int primaryOutputIndex(const std::vector<OverlayOutput> &outputs) {
    for (std::size_t i = 0; i < outputs.size(); ++i) {
        if (pointInOutput(outputs[i], 0.0, 0.0)) {
            return static_cast<int>(i);
        }
    }
    for (std::size_t i = 0; i < outputs.size(); ++i) {
        if (outputs[i].w > 0 && outputs[i].h > 0) {
            return static_cast<int>(i);
        }
    }
    return -1;
}

/// 计算浮层位置。surfaceW/surfaceH 是包含阴影边距的浮层逻辑尺寸，margin 是阴影边距。
/// 语音浮条按 GNOME 扩展的算法在光标下方，放不下时翻到上方，横向只在光标走到约 2/3 处才挪；
/// 网格在光标下方，放不下时翻到上方；两者都夹在输出内。无光标时回退到输出底部居中。
inline OverlayPlacement computeOverlayPlacement(bool voice, double surfaceW, double surfaceH, double margin,
                                                const OverlayCursor &cursor,
                                                const std::vector<OverlayOutput> &outputs,
                                                VoiceAnchor &anchor, bool resetAnchor) {
    OverlayPlacement out;
    if (cursor.frontend.empty() || cursor.frontend == "wayland_v2") {
        out.valid = true;
        out.tag = true;
        return out;
    }
    if (outputs.empty()) {
        return out;
    }
    const double xscale = xwaylandScale(outputs);
    double cx = 0, cy = 0, cw = 0, ch = 0;
    const bool haveCursor = normalizeCursor(cursor, xscale, cx, cy, cw, ch);
    int oi = -1;
    if (haveCursor) {
        const double px = cx + std::max(1.0, cw) * 0.5;
        const double py = cy + std::max(1.0, ch) * 0.5;
        oi = outputForPoint(outputs, px, py);
    }
    if (oi < 0) {
        oi = primaryOutputIndex(outputs);
    }
    if (oi < 0) {
        return out;
    }
    const auto &o = outputs[static_cast<std::size_t>(oi)];
    const double panelW = std::max(0.0, surfaceW - 2 * margin);
    const double panelH = std::max(0.0, surfaceH - 2 * margin);
    double panelX = 0, panelY = 0;
    if (!haveCursor) {
        out.bottomCenter = true;
        panelX = o.x + (o.w - panelW) / 2.0;
        panelY = o.y + o.h - panelH - (voice ? 96.0 : 48.0);
    } else if (voice) {
        if (resetAnchor) {
            anchor.initialized = false;
        }
        const double start = cx - 10.0;
        if (!anchor.initialized || cx < anchor.x) {
            anchor.x = start;
            anchor.initialized = true;
        }
        anchor.x = std::max(anchor.x, cx - panelW * 0.66);
        panelX = anchor.x;
        panelY = cy + ch + 10.0;
        if (panelY + panelH > o.y + o.h - margin) {
            panelY = cy - panelH - 10.0;
        }
    } else {
        double ay = cy;
        double ah = ch;
        if (ah == 0.0) {
            ah = 20.0;
            ay -= 20.0;
        }
        const double gap = 6.0;
        panelX = cx;
        panelY = ay + ah + gap;
        if (panelY + panelH > o.y + o.h - margin) {
            panelY = ay - panelH - gap;
        }
    }
    const double minX = o.x + margin;
    const double maxX = std::max(minX, o.x + o.w - margin - panelW);
    const double minY = o.y + margin;
    const double maxY = std::max(minY, o.y + o.h - margin - panelH);
    panelX = std::clamp(panelX, minX, maxX);
    panelY = std::clamp(panelY, minY, maxY);
    const double maxLocalX = std::max(0.0, o.w - surfaceW);
    const double maxLocalY = std::max(0.0, o.h - surfaceH);
    out.localX = static_cast<int>(
        std::llround(std::clamp(panelX - margin - o.x, 0.0, maxLocalX)));
    out.localY = static_cast<int>(
        std::llround(std::clamp(panelY - margin - o.y, 0.0, maxLocalY)));
    out.outputIndex = oi;
    out.valid = true;
    return out;
}

} // namespace wowtype

#endif // WOWTYPE_FCITX5_TREELAND_LAYOUT_H
