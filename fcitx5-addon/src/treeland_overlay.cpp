// WowType 的 Treeland 浮层：语音输入浮条（Voice1）和展开候选网格（Grid1）。
//
// Treeland 是 DDE 的 Wayland 合成器。这里在插件进程内开一条独立的 Wayland 客户端连接：
//   - wayland_v2 原生输入应用走 text-input 光标锚点：给 xdg_toplevel 设置公开的
//     "org.deepin.treeland.im-candidate-panel" 标签，由 Treeland 的 IMCandidatePanelManager
//     放进 popup 容器、去掉装饰、不抢键盘焦点并按 text-input 光标定位；
//   - 其它前端（XWayland / XIM / DBus / fcitx4 等）能拿到屏幕绝对光标矩形时，用标准
//     zwlr_layer_shell_v1 的 overlay 层浮层按光标自己定位（XWayland 物理像素坐标按最大输出
//     缩放换回逻辑坐标），光标靠近底部时翻到上方。
// 外观跟随 treeland_appearance_unstable_v1（主题、强调色、字体、圆角、窗口透明度），不可用时
// 回退到 XDG portal 的 color-scheme。不依赖 Treeland 私有特权协议。
//
// 和 GNOME 扩展（themes/gnome-shell/...）共用会话总线协议（末尾的 frontend/x11 是追加给
// Treeland 浮层用的，旧扩展忽略它们）：
//   VoiceOverlay / Voice1：State(u state, s label, i level, i x, i y, i w, i h, b relative, d scale,
//                               s frontend, b x11)
//                         <- Ack(u state)
//   CandidateGrid / Grid1：Show(u serial, as cells, u first, u cursor, u cols, u page, u pages,
//                               s header, i x, i y, i w, i h, b relative, d scale, ay forgettable,
//                               s frontend, b x11)
//                         <- Ack(u serial) / Select(uu) / Forget(uu) / Page(ui)
//                         Hide(u serial)
// layer 模式下坐标参数用来定位；tag 面板由合成器定位，这里只按逻辑尺寸绘制。

#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

#include "treeland_overlay.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <chrono>
#include <condition_variable>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include <errno.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <unistd.h>

#include <cairo/cairo.h>
#include <gio/gio.h>
#include <glib-unix.h>
#include <pango/pangocairo.h>
#include <wayland-client.h>

#include "fractional-scale-v1-client-protocol.h"
#include "treeland-appearance-unstable-v1-client-protocol.h"
#include "treeland_layout.h"
#include "viewporter-client-protocol.h"
// wayland-scanner 生成的 layer-shell 头里参数叫 namespace，在 C++ 里是关键字。
#define namespace layer_namespace
#include "wlr-layer-shell-unstable-v1-client-protocol.h"
#undef namespace
#include "xdg-output-unstable-v1-client-protocol.h"
#include "xdg-shell-client-protocol.h"
#include "xdg-toplevel-tag-v1-client-protocol.h"

namespace {

constexpr const char *kTag = "org.deepin.treeland.im-candidate-panel";
constexpr const char *kPath = "/io/github/gloridust/WowType";
constexpr const char *kVoiceService = "io.github.gloridust.WowType.VoiceOverlay";
constexpr const char *kVoiceInterface = "io.github.gloridust.WowType.Voice1";
constexpr const char *kGridService = "io.github.gloridust.WowType.CandidateGrid";
constexpr const char *kGridInterface = "io.github.gloridust.WowType.Grid1";

constexpr uint32_t kVoiceHide = 0;
constexpr uint32_t kVoiceListening = 1;
constexpr uint32_t kVoiceRecognizing = 2;
constexpr uint32_t kVoiceDone = 3;
constexpr uint32_t kVoiceError = 4;

constexpr int kShadowMargin = 8;
constexpr int kGridColsDefault = 6;
constexpr int64_t kVoiceDoneHoldMs = 350;
constexpr int64_t kVoiceStaleMs = 1500;
constexpr double kPi = 3.14159265358979323846;
constexpr double kVoiceAnimShowMs = 320.0;
constexpr double kVoiceAnimHideMs = 250.0;
constexpr double kCaretAnimMs = 200.0;
constexpr double kVoiceLabelMaxWidth = 360.0;
constexpr double kGridHeaderMaxWidth = 720.0;
constexpr double kGridCellMaxWidth = 150.0;

// 防止异常信号或极端文本撑爆 shm buffer / 布局。
constexpr size_t kMaxVoiceLabelBytes = 512;
constexpr size_t kMaxGridHeaderBytes = 1024;
constexpr size_t kMaxCellBytes = 256;
constexpr size_t kMaxGridCells = 64;
constexpr uint32_t kMaxGridCols = 16;
constexpr uint32_t kMaxGridFirst = 1000000000u;
constexpr int kMaxSurfaceDimension = 16384;
constexpr size_t kMaxBufferBytes = 64 * 1024 * 1024;

constexpr double kGreenR = 14.0 / 255.0;
constexpr double kGreenG = 175.0 / 255.0;
constexpr double kGreenB = 118.0 / 255.0;

int64_t monotonicMs() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(
               std::chrono::steady_clock::now().time_since_epoch())
        .count();
}

double clampD(double v, double a, double b) { return std::max(a, std::min(b, v)); }
int iceil(double v) { return static_cast<int>(std::ceil(v)); }
int iround(double v) { return static_cast<int>(std::llround(v)); }
double linear(double a, double b, double k) { return a + (b - a) * k; }
double easeOutQuad(double p) { p = clampD(p, 0.0, 1.0); return 1.0 - (1.0 - p) * (1.0 - p); }
double easeInQuad(double p) { p = clampD(p, 0.0, 1.0); return p * p; }
double easeOutBack(double p) {
    p = clampD(p, 0.0, 1.0);
    const double c1 = 1.70158;
    const double c3 = c1 + 1.0;
    const double q = p - 1.0;
    return 1.0 + c3 * q * q * q + c1 * q * q;
}

struct Color {
    double r = 0, g = 0, b = 0, a = 1;
};

void setSource(cairo_t *cr, Color c) { cairo_set_source_rgba(cr, c.r, c.g, c.b, c.a); }

struct Palette {
    Color panel{1, 1, 1, 1};
    Color border{220.0 / 255.0, 227.0 / 255.0, 223.0 / 255.0, 1};
    Color text{29.0 / 255.0, 35.0 / 255.0, 33.0 / 255.0, 1};
    Color comment{122.0 / 255.0, 133.0 / 255.0, 128.0 / 255.0, 1};
    Color error{229.0 / 255.0, 72.0 / 255.0, 77.0 / 255.0, 1};
    Color accent{kGreenR, kGreenG, kGreenB, 1};
    Color highlight{kGreenR, kGreenG, kGreenB, 1};
    Color highlightText{1, 1, 1, 1};
    double panelAlpha = 1.0;
    double cornerRadius = 14.0;
};

Palette lightPalette() { return Palette{}; }

Palette darkPalette() {
    Palette p;
    p.panel = {37.0 / 255.0, 41.0 / 255.0, 43.0 / 255.0, 1};
    p.border = {59.0 / 255.0, 65.0 / 255.0, 68.0 / 255.0, 1};
    p.text = {230.0 / 255.0, 234.0 / 255.0, 232.0 / 255.0, 1};
    p.comment = {142.0 / 255.0, 152.0 / 255.0, 148.0 / 255.0, 1};
    p.error = {255.0 / 255.0, 128.0 / 255.0, 132.0 / 255.0, 1};
    return p;
}

void pathRoundedRect(cairo_t *cr, double x, double y, double w, double h, double r) {
    r = std::min(r, std::min(w / 2.0, h / 2.0));
    if (r <= 0) {
        cairo_rectangle(cr, x, y, w, h);
        return;
    }
    cairo_new_sub_path(cr);
    cairo_arc(cr, x + w - r, y + r, r, -kPi / 2, 0);
    cairo_arc(cr, x + w - r, y + h - r, r, 0, kPi / 2);
    cairo_arc(cr, x + r, y + h - r, r, kPi / 2, kPi);
    cairo_arc(cr, x + r, y + r, r, kPi, 1.5 * kPi);
    cairo_close_path(cr);
}

void fillRoundedRect(cairo_t *cr, double x, double y, double w, double h, double r, Color c) {
    pathRoundedRect(cr, x, y, w, h, r);
    setSource(cr, c);
    cairo_fill(cr);
}

void drawPanelShadow(cairo_t *cr, double x, double y, double w, double h, double r,
                     double alpha = 1.0) {
    // 近似浮层阴影：几层半透明圆角矩形，避免引入额外依赖。
    for (int i = 5; i >= 1; --i) {
        const double pad = i * 1.4;
        fillRoundedRect(cr, x - pad, y - pad + 3.0, w + pad * 2, h + pad * 2, r + pad,
                        Color{29.0 / 255.0, 35.0 / 255.0, 33.0 / 255.0, 0.028 * alpha});
    }
}

PangoFontDescription *makeFont(const std::string &family, double px,
                              PangoWeight weight = PANGO_WEIGHT_NORMAL) {
    PangoFontDescription *desc = pango_font_description_new();
    pango_font_description_set_family(desc, family.empty() ? "Sans" : family.c_str());
    // Pango 的字号是 point；96dpi 下 1px = 0.75pt。Cairo 的缩放由 CTM 处理，这里按逻辑像素给。
    pango_font_description_set_size(desc, static_cast<int>(std::llround(px * 0.75 * PANGO_SCALE)));
    pango_font_description_set_weight(desc, weight);
    return desc;
}

struct TextMetrics {
    int w = 0;
    int h = 0;
};

void configureTextLayout(PangoLayout *layout, double maxWidth, bool wrap) {
    if (maxWidth <= 0) {
        return;
    }
    pango_layout_set_width(layout, std::max(1, static_cast<int>(std::floor(maxWidth * PANGO_SCALE))));
    pango_layout_set_ellipsize(layout, PANGO_ELLIPSIZE_END);
    if (wrap) {
        pango_layout_set_wrap(layout, PANGO_WRAP_WORD_CHAR);
        pango_layout_set_height(layout, -2);
    } else {
        pango_layout_set_single_paragraph_mode(layout, TRUE);
    }
}

TextMetrics measureText(PangoContext *ctx, const std::string &text, PangoFontDescription *font,
                        double maxWidth = 0, bool wrap = false) {
    if (text.empty()) {
        return {};
    }
    PangoLayout *layout = pango_layout_new(ctx);
    pango_layout_set_font_description(layout, font);
    pango_layout_set_text(layout, text.c_str(), static_cast<int>(text.size()));
    configureTextLayout(layout, maxWidth, wrap);
    int w = 0, h = 0;
    pango_layout_get_pixel_size(layout, &w, &h);
    g_object_unref(layout);
    return {w, h};
}

void drawText(cairo_t *cr, const std::string &text, PangoFontDescription *font, Color color,
              double x, double y, double maxWidth = 0, bool wrap = false) {
    if (text.empty()) {
        return;
    }
    PangoLayout *layout = pango_cairo_create_layout(cr);
    pango_layout_set_font_description(layout, font);
    pango_layout_set_text(layout, text.c_str(), static_cast<int>(text.size()));
    configureTextLayout(layout, maxWidth, wrap);
    cairo_move_to(cr, x, y);
    setSource(cr, color);
    pango_cairo_show_layout(cr, layout);
    g_object_unref(layout);
}

struct Rect {
    double x = 0, y = 0, w = 0, h = 0;
    bool contains(double px, double py) const {
        return px >= x && py >= y && px < x + w && py < y + h;
    }
};

struct Buffer {
    wl_buffer *buffer = nullptr;
    void *data = nullptr;
    size_t size = 0;
    int width = 0;
    int height = 0;
    int stride = 0;
    bool busy = false;
    wl_buffer_listener listener{};

    Buffer(wl_shm *shm, int w, int h) : width(w), height(h) {
        stride = cairo_format_stride_for_width(CAIRO_FORMAT_ARGB32, w);
        if (stride <= 0) {
            return;
        }
        size = static_cast<size_t>(stride) * static_cast<size_t>(h);
        if (size > kMaxBufferBytes) {
            size = 0;
            return;
        }
        const int fd = memfd_create("wowtype-treeland", MFD_CLOEXEC);
        if (fd < 0 || ftruncate(fd, static_cast<off_t>(size)) != 0) {
            if (fd >= 0) {
                close(fd);
            }
            return;
        }
        data = mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (data == MAP_FAILED) {
            data = nullptr;
            close(fd);
            return;
        }
        wl_shm_pool *pool = wl_shm_create_pool(shm, fd, static_cast<int>(size));
        if (!pool) {
            munmap(data, size);
            data = nullptr;
            close(fd);
            return;
        }
        buffer = wl_shm_pool_create_buffer(pool, 0, w, h, stride, WL_SHM_FORMAT_ARGB8888);
        wl_shm_pool_destroy(pool);
        close(fd);
        if (!buffer) {
            munmap(data, size);
            data = nullptr;
            return;
        }
        listener.release = [](void *user, wl_buffer *) {
            static_cast<Buffer *>(user)->busy = false;
        };
        wl_buffer_add_listener(buffer, &listener, this);
    }

    ~Buffer() {
        if (buffer) {
            wl_buffer_destroy(buffer);
        }
        if (data) {
            munmap(data, size);
        }
    }
};

/// 截断到不超过 maxBytes 的完整 UTF-8 字符边界。
void truncateUtf8(std::string &s, size_t maxBytes) {
    if (s.size() <= maxBytes) {
        return;
    }
    size_t n = maxBytes;
    while (n > 0 && (static_cast<unsigned char>(s[n]) & 0xC0) == 0x80) {
        --n;
    }
    s.resize(n);
}

/// g_source_remove() 只查全局默认 GMainContext；后台线程里的 source 必须按线程默认 context 销毁。
void removeThreadSource(guint &id) {
    if (!id) {
        return;
    }
    if (GMainContext *ctx = g_main_context_get_thread_default()) {
        if (GSource *source = g_main_context_find_source_by_id(ctx, id)) {
            g_source_destroy(source);
        }
    }
    id = 0;
}

struct App;

using CursorInfo = wowtype::OverlayCursor;
using OverlayOutput = wowtype::OverlayOutput;
using OverlayPlacement = wowtype::OverlayPlacement;
using VoiceAnchor = wowtype::VoiceAnchor;

struct OutputInfo {
    uint32_t registryName = 0;
    wl_output *output = nullptr;
    uint32_t outputVersion = 0;
    zxdg_output_v1 *xdgOutput = nullptr;
    wl_output_listener outputListener{};
    zxdg_output_v1_listener xdgListener{};
    int32_t geomX = 0, geomY = 0;
    int32_t transform = 0;
    int32_t modeW = 0, modeH = 0;
    int32_t outputScale = 1;
    int32_t logicalX = 0, logicalY = 0, logicalW = 0, logicalH = 0;
    bool hasGeometry = false;
    bool hasMode = false;
    bool hasLogical = false;

    double effectiveScale() const {
        if (hasLogical && logicalW > 0 && logicalH > 0 && hasMode && modeW > 0 && modeH > 0) {
            const bool rotated = transform == WL_OUTPUT_TRANSFORM_90 || transform == WL_OUTPUT_TRANSFORM_270 ||
                                 transform == WL_OUTPUT_TRANSFORM_FLIPPED_90 ||
                                 transform == WL_OUTPUT_TRANSFORM_FLIPPED_270;
            const double sw = rotated ? static_cast<double>(modeH) / logicalW
                                      : static_cast<double>(modeW) / logicalW;
            const double sh = rotated ? static_cast<double>(modeW) / logicalH
                                      : static_cast<double>(modeH) / logicalH;
            const double s = (sw + sh) / 2.0;
            if (std::isfinite(s) && s > 0.1 && s < 10.0) {
                return s;
            }
        }
        return std::max(1, outputScale);
    }

    OverlayOutput logicalRect() const {
        OverlayOutput r;
        r.scale = effectiveScale();
        if (hasLogical && logicalW > 0 && logicalH > 0) {
            r.x = logicalX;
            r.y = logicalY;
            r.w = logicalW;
            r.h = logicalH;
            return r;
        }
        if (hasGeometry && hasMode && modeW > 0 && modeH > 0) {
            const bool rotated = transform == WL_OUTPUT_TRANSFORM_90 || transform == WL_OUTPUT_TRANSFORM_270 ||
                                 transform == WL_OUTPUT_TRANSFORM_FLIPPED_90 ||
                                 transform == WL_OUTPUT_TRANSFORM_FLIPPED_270;
            r.x = geomX;
            r.y = geomY;
            r.w = (rotated ? modeH : modeW) / r.scale;
            r.h = (rotated ? modeW : modeH) / r.scale;
        }
        return r;
    }
};

enum class SurfaceMode { Tag, Layer };

struct OverlaySurface {
    App *app = nullptr;
    SurfaceMode mode = SurfaceMode::Tag;
    wl_surface *surface = nullptr;
    wp_fractional_scale_v1 *fractional = nullptr;
    wp_viewport *viewport = nullptr;
    // Tag (xdg-toplevel) role.
    xdg_surface *xdgSurface = nullptr;
    xdg_toplevel *toplevel = nullptr;
    xdg_surface_listener xdgSurfaceListener{};
    xdg_toplevel_listener xdgToplevelListener{};
    // Layer-shell role.
    zwlr_layer_surface_v1 *layerSurface = nullptr;
    wl_output *layerOutput = nullptr;
    zwlr_layer_surface_v1_listener layerListener{};
    wl_surface_listener surfaceListener{};
    std::vector<wl_output *> enteredOutputs;
    int layerX = 0, layerY = 0, layerW = 0, layerH = 0;
    bool hasFractionalScale = false;
    bool configured = false;
    bool awaitingConfigure = false;
    bool mapped = false;
    bool closed = false;
    uint32_t scale120 = 120;
    bool redrawPending = false;
    std::vector<std::unique_ptr<Buffer>> buffers;
    std::vector<std::unique_ptr<Buffer>> blankBuffers;
    wp_fractional_scale_v1_listener fractionalListener{};

    OverlaySurface(App *owner, SurfaceMode role, const char *title, wl_output *output = nullptr,
                   int localX = 0, int localY = 0, int w = 0, int h = 0);
    ~OverlaySurface();

    bool valid() const {
        if (closed) {
            return false;
        }
        if (mode == SurfaceMode::Tag) {
            return surface && xdgSurface && toplevel;
        }
        return surface && layerSurface;
    }
    void setLayerGeometry(int localX, int localY, int w, int h);
    void setInputRegion(const Rect *rect);
    bool draw(int w, int h, const std::function<void(cairo_t *)> &paint, const Rect *inputRect);
    void hide();
    bool takeRedrawPending();
    void handleConfigured();
    void handlePreferredScale(uint32_t scale);
    void updateOutputScale(bool notify = true);
    void forgetOutput(wl_output *output);
};

struct GridCell {
    int localIndex = -1;
    int globalIndex = -1;
    Rect rect;
};

struct GridLayout {
    double logicalW = 0, logicalH = 0;
    Rect panel;
    Rect headerRect;
    std::vector<GridCell> cells;
    Rect prevRect, nextRect, pageRect;
    bool hasPager = false;
    bool prevEnabled = false, nextEnabled = false;
    int cursorRow = 0;
    int cols = kGridColsDefault;
    double cellTextWidth = kGridCellMaxWidth;
};

struct App {
    GMainLoop *loop = nullptr;
    GCancellable *portalCancel = nullptr;
    bool quitRequested = false;
    bool enableVoice = true;
    bool enableGrid = true;
    GDBusConnection *dbus = nullptr;
    guint voiceNameId = 0;
    guint gridNameId = 0;

    wl_display *display = nullptr;
    wl_registry *registry = nullptr;
    wl_compositor *compositor = nullptr;
    uint32_t compositorVersion = 0;
    wl_shm *shm = nullptr;
    wl_seat *seat = nullptr;
    wl_pointer *pointer = nullptr;
    wl_touch *touch = nullptr;
    wl_pointer_listener pointerListener{};
    wl_touch_listener touchListener{};
    wl_seat_listener seatListener{};
    wl_registry_listener registryListener{};
    xdg_wm_base *xdgWmBase = nullptr;
    xdg_wm_base_listener xdgWmBaseListener{};
    xdg_toplevel_tag_manager_v1 *tagManager = nullptr;
    zwlr_layer_shell_v1 *layerShell = nullptr;
    zxdg_output_manager_v1 *xdgOutputManager = nullptr;
    std::vector<std::unique_ptr<OutputInfo>> outputs;
    treeland_appearance_v1 *appearance = nullptr;
    treeland_appearance_v1_listener appearanceListener{};
    wp_fractional_scale_manager_v1 *fractionalManager = nullptr;
    wp_viewporter *viewporter = nullptr;
    guint waylandSourceId = 0;
    guint voiceSignalId = 0;
    guint gridShowSignalId = 0;
    guint gridHideSignalId = 0;
    guint portalSignalId = 0;
    bool nameLost = false;

    std::unique_ptr<OverlaySurface> voiceSurface;
    std::unique_ptr<OverlaySurface> gridSurface;
    std::unique_ptr<OverlaySurface> caretSurface;

    PangoContext *pangoCtx = nullptr;
    PangoFontDescription *voiceLabelFont = nullptr;
    PangoFontDescription *voiceTagFont = nullptr;
    PangoFontDescription *gridTextFont = nullptr;
    PangoFontDescription *gridLabelFont = nullptr;
    PangoFontDescription *gridHeaderFont = nullptr;
    PangoFontDescription *gridPagerFont = nullptr;
    PangoFontDescription *menuFont = nullptr;
    PangoFontDescription *menuHintFont = nullptr;
    Palette palette = lightPalette();
    bool darkMode = false;
    bool hasTreelandColorScheme = false;
    bool hasAccentColor = false;
    std::string fontFamily = "Sans";
    double fontScale = 1.0;
    Color accentColor{kGreenR, kGreenG, kGreenB, 1};
    double cornerRadius = 14.0;
    double windowOpacity = 1.0;

    // 语音浮条状态
    bool voiceVisible = false;
    uint32_t voiceState = kVoiceHide;
    std::string voiceLabel;
    int voiceLevel = 0;
    std::string voiceSender;
    int64_t lastVoiceSignalMs = 0;
    int64_t voiceDoneDeadlineMs = 0;
    bool voiceAckPending = false;
    gint64 voiceLastFrameUs = 0;
    double voiceT = 0;
    double voiceSmoothLevel = 0;
    double voiceLevelTarget = 0;
    std::array<double, 24> voiceBars{};
    guint voiceTimerId = 0;
    CursorInfo voiceCursorInfo;
    VoiceAnchor voiceAnchor;
    OverlayPlacement voicePlacement;
    double voicePosX = 0, voicePosY = 0;
    bool voicePosValid = false;
    int voiceAnimState = 0; // 0 steady, 1 show, 2 hide
    int64_t voiceAnimStartMs = 0;
    double voiceAnimProgress = 1.0;
    double caretProgress = 0;
    std::array<double, 5> caretBars{};
    double caretCh = 0, caretBarW = 0, caretPitch = 0, caretGap = 0;
    int caretW = 0, caretH = 0;

    // 候选网格状态
    bool gridVisible = false;
    uint32_t gridSerial = 0;
    uint32_t gridFirst = 0;
    uint32_t gridCursor = 0;
    uint32_t gridCols = kGridColsDefault;
    uint32_t gridPage = 0;
    uint32_t gridPages = 0;
    std::vector<std::string> gridCells;
    std::vector<uint8_t> gridForgettable;
    std::string gridHeader;
    std::string gridSender;
    guint gridSenderWatch = 0;
    GridLayout gridLayout;
    double gridFit = 1.0;
    bool gridAckPending = false;
    CursorInfo gridCursorInfo;
    OverlayPlacement gridPlacement;
    bool gridPlaced = false;
    int gridPlacedW = 0, gridPlacedH = 0;
    int hoverCell = -1;
    int hoverPager = 0; // -1 prev, +1 next
    wl_surface *pointerSurface = nullptr;
    bool pointerKnown = false;
    double pointerX = 0, pointerY = 0;
    uint32_t pressedButton = 0;
    wl_surface *pressedSurface = nullptr;
    int touchId = -1;
    wl_surface *touchSurface = nullptr;
    double touchX = 0, touchY = 0;
    double axisAccum = 0;
    int64_t lastGridWheelMs = 0;
    int menuCell = -1;
    double menuAnchorX = 0, menuAnchorY = 0;
    Rect menuItemRect;

    explicit App(bool voice, bool grid) : enableVoice(voice), enableGrid(grid) {}
    ~App();

    bool initWayland(std::string &error);
    bool initDbus(std::string &error);
    void run();
    void quit();
    bool onWaylandReadable();
    void onConfigured(OverlaySurface *surface);
    void onScaleChanged();
    void clearPointerState();
    void onVoiceSignal(const char *sender, GVariant *params);
    void onGridShow(const char *sender, GVariant *params);
    void onGridHide();
    void onPointerEnter(wl_surface *surface, double x, double y);
    void onPointerMotion(wl_surface *surface, double x, double y);
    void onPointerLeave(wl_surface *surface);
    void onPointerButton(uint32_t button, bool down);
    void onTouchDown(int32_t id, wl_surface *surface, double x, double y);
    void onTouchUp(int32_t id);
    void onTouchMotion(int32_t id, wl_surface *surface, double x, double y);
    void onTouchCancel();
    void onAxis(double value);
    void onAxisStop();
    void showVoiceSurface();
    void hideVoice();
    void startHideVoice();
    void finishVoiceHide();
    bool renderVoice();
    bool renderCaret();
    bool canPlaceCaret(const CursorInfo &cursor) const;
    void advanceVoiceAnimation(int64_t nowMs);
    void tickVoice();
    void ensureVoiceTimer();
    void stopVoiceTimer();
    void showGrid();
    void hideGrid();
    bool renderGrid();
    void updateGridHover();
    void closeMenu();
    void openMenu(int localIndex, double anchorX, double anchorY);
    void emitAckVoice(uint32_t state);
    void emitAckGrid(uint32_t serial);
    void emitGridAction(const char *signal, GVariant *params);
    void watchGridSender(const std::string &sender);
    void drawVoice(cairo_t *cr);
    void drawCaret(cairo_t *cr);
    GridLayout layoutGrid(double maxPanelW, double maxPanelH) const;
    double availablePanelWidth(const CursorInfo &cursor) const;
    double availablePanelHeight(const CursorInfo &cursor) const;
    void drawGrid(cairo_t *cr);
    void drawGridCell(cairo_t *cr, const GridCell &cell, const std::string &text, bool active,
                      bool hovered, bool cursorRow);
    void drawPager(cairo_t *cr);
    void drawMenu(cairo_t *cr);
    void queryDarkMode();
    void setColorScheme(uint32_t scheme);
    void updatePalette();
    void rebuildFonts();
    void onAppearanceChanged();
    void setAccentColor(uint32_t r, uint32_t g, uint32_t b);
    void setFontFamily(const std::string &family);
    void setFontSize(uint32_t size10);
    void setCornerRadius(uint32_t radius);
    void setWindowOpacity(double opacity);
    OutputInfo *primaryOutput() const;
    OutputInfo *outputByWl(wl_output *output) const;
    OutputInfo *outputForPoint(double gx, double gy) const;
    OutputInfo *cursorOutput(const CursorInfo &cursor) const;
    std::vector<OverlayOutput> outputRects() const;
    double xwaylandScale() const;
    bool computePlacement(bool voice, double surfaceW, double surfaceH, const CursorInfo &cursor,
                          bool resetAnchor, OverlayPlacement &out,
                          double margin = kShadowMargin);
    OverlaySurface *ensureSurface(std::unique_ptr<OverlaySurface> &slot, const OverlayPlacement &placement,
                                  const char *title, int w, int h);
    void handleGridClick(double x, double y, uint32_t button);
};

App::~App() {
    quitRequested = true;
    stopVoiceTimer();
    if (gridSenderWatch) {
        g_bus_unwatch_name(gridSenderWatch);
        gridSenderWatch = 0;
    }
    removeThreadSource(waylandSourceId);
    if (voiceNameId) {
        g_bus_unown_name(voiceNameId);
        voiceNameId = 0;
    }
    if (gridNameId) {
        g_bus_unown_name(gridNameId);
        gridNameId = 0;
    }
    if (dbus) {
        for (guint *id : {&portalSignalId, &gridHideSignalId, &gridShowSignalId, &voiceSignalId}) {
            if (*id) {
                g_dbus_connection_signal_unsubscribe(dbus, *id);
                *id = 0;
            }
        }
    }
    if (portalCancel) {
        g_cancellable_cancel(portalCancel);
        g_object_unref(portalCancel);
        portalCancel = nullptr;
    }
    caretSurface.reset();
    voiceSurface.reset();
    gridSurface.reset();
    if (pointer) {
        wl_pointer_destroy(pointer);
        pointer = nullptr;
    }
    if (touch) {
        wl_touch_destroy(touch);
        touch = nullptr;
    }
    if (seat) {
        wl_seat_destroy(seat);
        seat = nullptr;
    }
    if (xdgWmBase) {
        xdg_wm_base_destroy(xdgWmBase);
        xdgWmBase = nullptr;
    }
    if (tagManager) {
        xdg_toplevel_tag_manager_v1_destroy(tagManager);
        tagManager = nullptr;
    }
    if (layerShell) {
        zwlr_layer_shell_v1_destroy(layerShell);
        layerShell = nullptr;
    }
    if (appearance) {
        treeland_appearance_v1_destroy(appearance);
        appearance = nullptr;
    }
    for (auto &info : outputs) {
        if (info->xdgOutput) {
            zxdg_output_v1_destroy(info->xdgOutput);
            info->xdgOutput = nullptr;
        }
        if (info->output) {
            if (info->outputVersion >= WL_OUTPUT_RELEASE_SINCE_VERSION) {
                wl_output_release(info->output);
            } else {
                wl_output_destroy(info->output);
            }
            info->output = nullptr;
        }
    }
    outputs.clear();
    if (xdgOutputManager) {
        zxdg_output_manager_v1_destroy(xdgOutputManager);
        xdgOutputManager = nullptr;
    }
    if (fractionalManager) {
        wp_fractional_scale_manager_v1_destroy(fractionalManager);
        fractionalManager = nullptr;
    }
    if (viewporter) {
        wp_viewporter_destroy(viewporter);
        viewporter = nullptr;
    }
    if (shm) {
        wl_shm_destroy(shm);
        shm = nullptr;
    }
    if (compositor) {
        wl_compositor_destroy(compositor);
        compositor = nullptr;
    }
    if (registry) {
        wl_registry_destroy(registry);
        registry = nullptr;
    }
    if (display) {
        wl_display_disconnect(display);
        display = nullptr;
    }
    auto freeFont = [](PangoFontDescription *&f) {
        if (f) {
            pango_font_description_free(f);
            f = nullptr;
        }
    };
    freeFont(voiceLabelFont);
    freeFont(voiceTagFont);
    freeFont(gridTextFont);
    freeFont(gridLabelFont);
    freeFont(gridHeaderFont);
    freeFont(gridPagerFont);
    freeFont(menuFont);
    freeFont(menuHintFont);
    if (pangoCtx) {
        g_object_unref(pangoCtx);
        pangoCtx = nullptr;
    }
    if (dbus) {
        g_object_unref(dbus);
        dbus = nullptr;
    }
    if (loop) {
        g_main_loop_unref(loop);
        loop = nullptr;
    }
}

// Forward declarations for C callbacks.
void handleRegistryGlobal(void *data, wl_registry *registry, uint32_t name, const char *iface,
                          uint32_t version);
void handleRegistryGlobalRemove(void *data, wl_registry *, uint32_t name);
void handleAppearanceColorScheme(void *data, treeland_appearance_v1 *appearance, uint32_t scheme);
void handleAppearanceAccentColor(void *data, treeland_appearance_v1 *appearance, uint32_t r, uint32_t g,
                                 uint32_t b);
void handleAppearanceFont(void *data, treeland_appearance_v1 *appearance, const char *fontName);
void handleAppearanceFontSize(void *data, treeland_appearance_v1 *appearance, uint32_t size);
void handleAppearanceCornerRadius(void *data, treeland_appearance_v1 *appearance, uint32_t radius);
void handleAppearanceWindowOpacity(void *data, treeland_appearance_v1 *appearance, wl_fixed_t opacity);
void handleAppearanceCursorTheme(void *, treeland_appearance_v1 *, const char *) {}
void handleAppearanceCursorSize(void *, treeland_appearance_v1 *, uint32_t, uint32_t) {}
void handleAppearanceMonospaceFont(void *, treeland_appearance_v1 *, const char *) {}
void handleAppearanceIconTheme(void *, treeland_appearance_v1 *, const char *) {}
void handleAppearanceTitlebarHeight(void *, treeland_appearance_v1 *, uint32_t) {}
void handleXdgWmBasePing(void *data, xdg_wm_base *base, uint32_t serial);
void handleXdgSurfaceConfigure(void *data, xdg_surface *surface, uint32_t serial);
void handleXdgToplevelConfigure(void *data, xdg_toplevel *toplevel, int32_t w, int32_t h,
                                wl_array *states);
void handleXdgToplevelClose(void *data, xdg_toplevel *toplevel);
void handleXdgtoplevelConfigureBounds(void *, xdg_toplevel *, int32_t, int32_t) {}
void handleXdgtoplevelWmCapabilities(void *, xdg_toplevel *, wl_array *) {}
void handleFractionalPreferredScale(void *data, wp_fractional_scale_v1 *, uint32_t scale);
void handleLayerSurfaceConfigure(void *data, zwlr_layer_surface_v1 *layer, uint32_t serial, uint32_t w,
                                 uint32_t h);
void handleLayerSurfaceClosed(void *data, zwlr_layer_surface_v1 *layer);
void handleSurfaceEnter(void *data, wl_surface *surface, wl_output *output);
void handleSurfaceLeave(void *data, wl_surface *surface, wl_output *output);
void handleOutputName(void *, wl_output *, const char *) {}
void handleOutputDescription(void *, wl_output *, const char *) {}
void handleXdgOutputDone(void *, zxdg_output_v1 *) {}
void handleXdgOutputName(void *, zxdg_output_v1 *, const char *) {}
void handleXdgOutputDescription(void *, zxdg_output_v1 *, const char *) {}
void handleSeatName(void *, wl_seat *, const char *);
void handleSeatCapabilities(void *data, wl_seat *seat, uint32_t caps);
void handlePointerEnter(void *data, wl_pointer *, uint32_t serial, wl_surface *surface, wl_fixed_t sx,
                        wl_fixed_t sy);
void handlePointerLeave(void *data, wl_pointer *, uint32_t serial, wl_surface *surface);
void handlePointerMotion(void *data, wl_pointer *, uint32_t time, wl_fixed_t sx, wl_fixed_t sy);
void handlePointerButton(void *data, wl_pointer *, uint32_t serial, uint32_t time, uint32_t button,
                         uint32_t state);
void handlePointerAxis(void *, wl_pointer *, uint32_t, uint32_t, wl_fixed_t);
void handlePointerFrame(void *, wl_pointer *);
void handlePointerAxisSource(void *, wl_pointer *, uint32_t);
void handlePointerAxisStop(void *, wl_pointer *, uint32_t, uint32_t);
void handlePointerAxisDiscrete(void *, wl_pointer *, uint32_t, int32_t);
void handleTouchDown(void *data, wl_touch *, uint32_t serial, uint32_t time, wl_surface *surface,
                     int32_t id, wl_fixed_t x, wl_fixed_t y);
void handleTouchUp(void *data, wl_touch *, uint32_t serial, uint32_t time, int32_t id);
void handleTouchMotion(void *data, wl_touch *, uint32_t time, int32_t id, wl_fixed_t x, wl_fixed_t y);
void handleTouchFrame(void *, wl_touch *) {}
void handleTouchCancel(void *data, wl_touch *);
void handleTouchShape(void *, wl_touch *, int32_t, wl_fixed_t, wl_fixed_t) {}
void handleTouchOrientation(void *, wl_touch *, int32_t, wl_fixed_t) {}

OverlaySurface::OverlaySurface(App *owner, SurfaceMode role, const char *title, wl_output *output,
                               int localX, int localY, int w, int h) : app(owner), mode(role) {
    if (!app->compositor) {
        return;
    }
    surface = wl_compositor_create_surface(app->compositor);
    if (!surface) {
        return;
    }
    surfaceListener.enter = handleSurfaceEnter;
    surfaceListener.leave = handleSurfaceLeave;
    wl_surface_add_listener(surface, &surfaceListener, this);
    if (app->fractionalManager && app->viewporter) {
        fractional = wp_fractional_scale_manager_v1_get_fractional_scale(app->fractionalManager, surface);
        if (fractional) {
            fractionalListener.preferred_scale = handleFractionalPreferredScale;
            wp_fractional_scale_v1_add_listener(fractional, &fractionalListener, this);
        }
    }
    if (app->viewporter) {
        viewport = wp_viewporter_get_viewport(app->viewporter, surface);
    }
    if (mode == SurfaceMode::Tag) {
        if (!app->xdgWmBase || !app->tagManager) {
            return;
        }
        xdgSurface = xdg_wm_base_get_xdg_surface(app->xdgWmBase, surface);
        if (!xdgSurface) {
            return;
        }
        xdgSurfaceListener.configure = handleXdgSurfaceConfigure;
        xdg_surface_add_listener(xdgSurface, &xdgSurfaceListener, this);
        toplevel = xdg_surface_get_toplevel(xdgSurface);
        if (!toplevel) {
            return;
        }
        xdgToplevelListener.configure = handleXdgToplevelConfigure;
        xdgToplevelListener.close = handleXdgToplevelClose;
        xdgToplevelListener.configure_bounds = handleXdgtoplevelConfigureBounds;
        xdgToplevelListener.wm_capabilities = handleXdgtoplevelWmCapabilities;
        xdg_toplevel_add_listener(toplevel, &xdgToplevelListener, this);
        xdg_toplevel_set_title(toplevel, title);
        xdg_toplevel_set_app_id(toplevel, "io.github.gloridust.WowType");
        // 标记成 Treeland 的输入法候选面板：合成器会把它放进 popup 容器并按 text-input 光标定位。
        xdg_toplevel_tag_manager_v1_set_toplevel_tag(app->tagManager, toplevel, kTag);
    } else {
        if (!app->layerShell) {
            return;
        }
        layerOutput = output;
        layerSurface = zwlr_layer_shell_v1_get_layer_surface(
            app->layerShell, surface, output, ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY, "io.github.gloridust.WowType");
        if (!layerSurface) {
            return;
        }
        layerListener.configure = handleLayerSurfaceConfigure;
        layerListener.closed = handleLayerSurfaceClosed;
        zwlr_layer_surface_v1_add_listener(layerSurface, &layerListener, this);
        zwlr_layer_surface_v1_set_keyboard_interactivity(
            layerSurface, ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE);
        zwlr_layer_surface_v1_set_exclusive_zone(layerSurface, -1);
        zwlr_layer_surface_v1_set_anchor(
            layerSurface, ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP | ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT);
        layerX = localX;
        layerY = localY;
        layerW = std::max(1, w);
        layerH = std::max(1, h);
        zwlr_layer_surface_v1_set_size(layerSurface, static_cast<uint32_t>(layerW),
                                       static_cast<uint32_t>(layerH));
        zwlr_layer_surface_v1_set_margin(layerSurface, layerY, 0, 0, layerX);
    }
    setInputRegion(nullptr);
    if (mode == SurfaceMode::Layer && layerOutput) {
        updateOutputScale(false);
    }
    awaitingConfigure = true;
    wl_surface_commit(surface);
    wl_display_flush(app->display);
}

OverlaySurface::~OverlaySurface() {
    blankBuffers.clear();
    buffers.clear();
    if (layerSurface) {
        zwlr_layer_surface_v1_destroy(layerSurface);
        layerSurface = nullptr;
    }
    if (toplevel) {
        xdg_toplevel_destroy(toplevel);
    }
    if (xdgSurface) {
        xdg_surface_destroy(xdgSurface);
    }
    if (fractional) {
        wp_fractional_scale_v1_destroy(fractional);
    }
    if (viewport) {
        wp_viewport_destroy(viewport);
    }
    if (surface) {
        wl_surface_destroy(surface);
    }
}

void OverlaySurface::setLayerGeometry(int localX, int localY, int w, int h) {
    if (mode != SurfaceMode::Layer || !layerSurface) {
        return;
    }
    w = std::max(1, w);
    h = std::max(1, h);
    localX = std::max(0, localX);
    localY = std::max(0, localY);
    if (layerX == localX && layerY == localY && layerW == w && layerH == h) {
        return;
    }
    layerX = localX;
    layerY = localY;
    layerW = w;
    layerH = h;
    zwlr_layer_surface_v1_set_anchor(
        layerSurface, ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP | ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT);
    zwlr_layer_surface_v1_set_size(layerSurface, static_cast<uint32_t>(w), static_cast<uint32_t>(h));
    zwlr_layer_surface_v1_set_margin(layerSurface, localY, 0, 0, localX);
}

void OverlaySurface::setInputRegion(const Rect *rect) {
    if (!surface || !app->compositor) {
        return;
    }
    wl_region *region = wl_compositor_create_region(app->compositor);
    if (!region) {
        return;
    }
    if (rect && rect->w > 0 && rect->h > 0) {
        wl_region_add(region, iround(rect->x), iround(rect->y), iceil(rect->w), iceil(rect->h));
    }
    wl_surface_set_input_region(surface, region);
    wl_region_destroy(region);
}

bool OverlaySurface::draw(int w, int h, const std::function<void(cairo_t *)> &paint,
                          const Rect *inputRect) {
    if (!valid() || w <= 0 || h <= 0) {
        return false;
    }
    if (!configured) {
        // 未配置时先做一次无 buffer 的初始 commit 并等 configure/ack，才能 attach buffer。
        if (!awaitingConfigure) {
            awaitingConfigure = true;
            wl_surface_commit(surface);
            wl_display_flush(app->display);
        }
        return false;
    }
    const double scaledW = static_cast<double>(w) * scale120 / 120.0;
    const double scaledH = static_cast<double>(h) * scale120 / 120.0;
    if (!(scaledW >= 1.0) || !(scaledH >= 1.0) || scaledW > kMaxSurfaceDimension ||
        scaledH > kMaxSurfaceDimension) {
        return false;
    }
    const int pixelW = std::max(1, iround(scaledW));
    const int pixelH = std::max(1, iround(scaledH));
    if (pixelW > kMaxSurfaceDimension || pixelH > kMaxSurfaceDimension) {
        return false;
    }
    Buffer *buf = nullptr;
    for (auto it = buffers.begin(); it != buffers.end();) {
        auto &candidate = *it;
        if (!candidate->busy && (candidate->width != pixelW || candidate->height != pixelH)) {
            it = buffers.erase(it);
            continue;
        }
        if (!buf && !candidate->busy && candidate->width == pixelW && candidate->height == pixelH) {
            buf = candidate.get();
        }
        ++it;
    }
    if (!buf) {
        // 合成器暂时没释放旧 buffer 时最多保留 4 块；等下次 release 事件再重画。
        if (buffers.size() >= 4) {
            redrawPending = true;
            return false;
        }
        auto fresh = std::make_unique<Buffer>(app->shm, pixelW, pixelH);
        if (!fresh->buffer) {
            return false;
        }
        buf = fresh.get();
        buffers.push_back(std::move(fresh));
    }

    cairo_surface_t *cs = cairo_image_surface_create_for_data(
        static_cast<unsigned char *>(buf->data), CAIRO_FORMAT_ARGB32, pixelW, pixelH, buf->stride);
    if (cairo_surface_status(cs) != CAIRO_STATUS_SUCCESS) {
        cairo_surface_destroy(cs);
        return false;
    }
    cairo_t *cr = cairo_create(cs);
    cairo_set_operator(cr, CAIRO_OPERATOR_CLEAR);
    cairo_paint(cr);
    cairo_set_operator(cr, CAIRO_OPERATOR_OVER);
    cairo_scale(cr, static_cast<double>(pixelW) / static_cast<double>(w),
                static_cast<double>(pixelH) / static_cast<double>(h));
    paint(cr);
    cairo_destroy(cr);
    cairo_surface_destroy(cs);

    if (inputRect) {
        setInputRegion(inputRect);
    }
    wl_surface_attach(surface, buf->buffer, 0, 0);
    if (viewport) {
        wl_surface_set_buffer_scale(surface, 1);
        wp_viewport_set_destination(viewport, w, h);
    } else {
        const int integerScale = std::max(1, iround(static_cast<double>(scale120) / 120.0));
        wl_surface_set_buffer_scale(surface, integerScale);
    }
    if (app->compositorVersion >= 4) {
        wl_surface_damage_buffer(surface, 0, 0, pixelW, pixelH);
    } else {
        wl_surface_damage(surface, 0, 0, w, h);
    }
    wl_surface_commit(surface);
    buf->busy = true;
    mapped = true;
    redrawPending = false;
    wl_display_flush(app->display);
    return true;
}

void OverlaySurface::hide() {
    if (!surface || !mapped || closed) {
        return;
    }
    // 不用 attach(NULL) unmap：Treeland 不会在 unmap 后的 bufferless commit 上重新发
    // configure，再次 attach buffer 会触发 XDG_SURFACE_ERROR_UNCONFIGURED_BUFFER。
    // 这里改用 1x1 全透明 buffer 保持 surface 已 map，清空输入区域即可隐形。
    Buffer *blank = nullptr;
    for (auto it = blankBuffers.begin(); it != blankBuffers.end();) {
        if (!(*it)->busy) {
            if (!blank) {
                blank = it->get();
                ++it;
            } else {
                it = blankBuffers.erase(it);
            }
        } else {
            ++it;
        }
    }
    if (!blank) {
        auto fresh = std::make_unique<Buffer>(app->shm, 1, 1);
        if (!fresh->buffer) {
            return;
        }
        blank = fresh.get();
        blankBuffers.push_back(std::move(fresh));
    }
    setInputRegion(nullptr);
    wl_surface_attach(surface, blank->buffer, 0, 0);
    wl_surface_set_buffer_scale(surface, 1);
    if (viewport) {
        wp_viewport_set_destination(viewport, 1, 1);
    }
    if (app->compositorVersion >= 4) {
        wl_surface_damage_buffer(surface, 0, 0, 1, 1);
    } else {
        wl_surface_damage(surface, 0, 0, 1, 1);
    }
    wl_surface_commit(surface);
    wl_display_flush(app->display);
    blank->busy = true;
    mapped = false;
    redrawPending = false;
}

bool OverlaySurface::takeRedrawPending() {
    const bool pending = redrawPending;
    redrawPending = false;
    return pending;
}

void OverlaySurface::handleConfigured() {
    configured = true;
    awaitingConfigure = false;
    if (app) {
        app->onConfigured(this);
    }
}

void OverlaySurface::handlePreferredScale(uint32_t scale) {
    hasFractionalScale = true;
    if (!viewport || scale == 0) {
        return;
    }
    scale = std::clamp(scale, 60u, 600u);
    if (scale == scale120) {
        return;
    }
    scale120 = scale;
    app->onScaleChanged();
}

void OverlaySurface::updateOutputScale(bool notify) {
    if (!app) {
        return;
    }
    if (fractional && hasFractionalScale) {
        return;
    }
    double best = 0.0;
    for (wl_output *output : enteredOutputs) {
        if (auto *info = app->outputByWl(output)) {
            best = std::max(best, info->effectiveScale());
        }
    }
    if (best <= 0.0) {
        if (auto *info = app->outputByWl(layerOutput)) {
            best = info->effectiveScale();
        }
    }
    if (best <= 0.0) {
        return;
    }
    uint32_t next = 120;
    if (viewport) {
        next = static_cast<uint32_t>(std::clamp(iround(best * 120.0), 60, 600));
    } else {
        const int integerScale = std::max(1, iround(best));
        next = static_cast<uint32_t>(std::clamp(integerScale * 120, 60, 600));
    }
    if (next == scale120) {
        return;
    }
    scale120 = next;
    if (notify) {
        app->onScaleChanged();
    }
}

void OverlaySurface::forgetOutput(wl_output *output) {
    enteredOutputs.erase(std::remove(enteredOutputs.begin(), enteredOutputs.end(), output),
                         enteredOutputs.end());
}

void handleOutputGeometry(void *data, wl_output *, int32_t x, int32_t y, int32_t, int32_t, int32_t,
                          const char *, const char *, int32_t transform) {
    auto *info = static_cast<OutputInfo *>(data);
    info->geomX = x;
    info->geomY = y;
    info->transform = transform;
    info->hasGeometry = true;
}

void handleOutputMode(void *data, wl_output *, uint32_t flags, int32_t width, int32_t height, int32_t) {
    if (!(flags & WL_OUTPUT_MODE_CURRENT)) {
        return;
    }
    auto *info = static_cast<OutputInfo *>(data);
    info->modeW = width;
    info->modeH = height;
    info->hasMode = true;
}

void handleOutputDone(void *, wl_output *) {}

void handleOutputScale(void *data, wl_output *, int32_t factor) {
    static_cast<OutputInfo *>(data)->outputScale = std::max(1, factor);
}

void handleXdgOutputLogicalPosition(void *data, zxdg_output_v1 *, int32_t x, int32_t y) {
    auto *info = static_cast<OutputInfo *>(data);
    info->logicalX = x;
    info->logicalY = y;
}

void handleXdgOutputLogicalSize(void *data, zxdg_output_v1 *, int32_t w, int32_t h) {
    auto *info = static_cast<OutputInfo *>(data);
    info->logicalW = w;
    info->logicalH = h;
    info->hasLogical = w > 0 && h > 0;
}

void attachOutput(App *app, uint32_t name, wl_output *output, uint32_t version) {
    auto info = std::make_unique<OutputInfo>();
    info->registryName = name;
    info->output = output;
    info->outputVersion = version;
    info->outputListener.geometry = handleOutputGeometry;
    info->outputListener.mode = handleOutputMode;
    info->outputListener.done = handleOutputDone;
    info->outputListener.scale = handleOutputScale;
    info->outputListener.name = handleOutputName;
    info->outputListener.description = handleOutputDescription;
    wl_output_add_listener(output, &info->outputListener, info.get());
    if (app->xdgOutputManager) {
        info->xdgOutput = zxdg_output_manager_v1_get_xdg_output(app->xdgOutputManager, output);
        if (info->xdgOutput) {
            info->xdgListener.logical_position = handleXdgOutputLogicalPosition;
            info->xdgListener.logical_size = handleXdgOutputLogicalSize;
            info->xdgListener.done = handleXdgOutputDone;
            info->xdgListener.name = handleXdgOutputName;
            info->xdgListener.description = handleXdgOutputDescription;
            zxdg_output_v1_add_listener(info->xdgOutput, &info->xdgListener, info.get());
        }
    }
    app->outputs.push_back(std::move(info));
}

void createMissingXdgOutputs(App *app) {
    if (!app->xdgOutputManager) {
        return;
    }
    for (auto &info : app->outputs) {
        if (info->xdgOutput || !info->output) {
            continue;
        }
        info->xdgOutput = zxdg_output_manager_v1_get_xdg_output(app->xdgOutputManager, info->output);
        if (info->xdgOutput) {
            info->xdgListener.logical_position = handleXdgOutputLogicalPosition;
            info->xdgListener.logical_size = handleXdgOutputLogicalSize;
            info->xdgListener.done = handleXdgOutputDone;
            info->xdgListener.name = handleXdgOutputName;
            info->xdgListener.description = handleXdgOutputDescription;
            zxdg_output_v1_add_listener(info->xdgOutput, &info->xdgListener, info.get());
        }
    }
}

void handleRegistryGlobal(void *data, wl_registry *registry, uint32_t name, const char *iface,
                          uint32_t version) {
    auto *app = static_cast<App *>(data);
    if (std::strcmp(iface, wl_compositor_interface.name) == 0) {
        const uint32_t bound = std::min(version, 4u);
        app->compositor = static_cast<wl_compositor *>(
            wl_registry_bind(registry, name, &wl_compositor_interface, bound));
        app->compositorVersion = bound;
    } else if (std::strcmp(iface, wl_shm_interface.name) == 0) {
        app->shm = static_cast<wl_shm *>(
            wl_registry_bind(registry, name, &wl_shm_interface, std::min(version, 1u)));
    } else if (std::strcmp(iface, wl_output_interface.name) == 0) {
        const uint32_t bound = std::min(version, 4u);
        auto *output = static_cast<wl_output *>(
            wl_registry_bind(registry, name, &wl_output_interface, bound));
        if (output) {
            attachOutput(app, name, output, bound);
        }
    } else if (std::strcmp(iface, wl_seat_interface.name) == 0) {
        app->seat = static_cast<wl_seat *>(
            wl_registry_bind(registry, name, &wl_seat_interface, std::min(version, 5u)));
        if (app->seat) {
            app->seatListener.capabilities = handleSeatCapabilities;
            app->seatListener.name = handleSeatName;
            wl_seat_add_listener(app->seat, &app->seatListener, app);
        }
    } else if (std::strcmp(iface, xdg_wm_base_interface.name) == 0) {
        app->xdgWmBase = static_cast<xdg_wm_base *>(
            wl_registry_bind(registry, name, &xdg_wm_base_interface, std::min(version, 4u)));
        if (app->xdgWmBase) {
            app->xdgWmBaseListener.ping = handleXdgWmBasePing;
            xdg_wm_base_add_listener(app->xdgWmBase, &app->xdgWmBaseListener, app);
        }
    } else if (std::strcmp(iface, xdg_toplevel_tag_manager_v1_interface.name) == 0) {
        app->tagManager = static_cast<xdg_toplevel_tag_manager_v1 *>(wl_registry_bind(
            registry, name, &xdg_toplevel_tag_manager_v1_interface, std::min(version, 1u)));
    } else if (std::strcmp(iface, zwlr_layer_shell_v1_interface.name) == 0) {
        app->layerShell = static_cast<zwlr_layer_shell_v1 *>(wl_registry_bind(
            registry, name, &zwlr_layer_shell_v1_interface, std::min(version, 4u)));
    } else if (std::strcmp(iface, treeland_appearance_v1_interface.name) == 0) {
        app->appearance = static_cast<treeland_appearance_v1 *>(wl_registry_bind(
            registry, name, &treeland_appearance_v1_interface, std::min(version, 1u)));
        if (app->appearance) {
            app->appearanceListener.cursor_theme = handleAppearanceCursorTheme;
            app->appearanceListener.cursor_size = handleAppearanceCursorSize;
            app->appearanceListener.font = handleAppearanceFont;
            app->appearanceListener.monospace_font = handleAppearanceMonospaceFont;
            app->appearanceListener.font_size = handleAppearanceFontSize;
            app->appearanceListener.icon_theme = handleAppearanceIconTheme;
            app->appearanceListener.accent_color = handleAppearanceAccentColor;
            app->appearanceListener.window_opacity = handleAppearanceWindowOpacity;
            app->appearanceListener.color_scheme = handleAppearanceColorScheme;
            app->appearanceListener.titlebar_height = handleAppearanceTitlebarHeight;
            app->appearanceListener.corner_radius = handleAppearanceCornerRadius;
            treeland_appearance_v1_add_listener(app->appearance, &app->appearanceListener, app);
        }
    } else if (std::strcmp(iface, zxdg_output_manager_v1_interface.name) == 0) {
        app->xdgOutputManager = static_cast<zxdg_output_manager_v1 *>(wl_registry_bind(
            registry, name, &zxdg_output_manager_v1_interface, std::min(version, 3u)));
        createMissingXdgOutputs(app);
    } else if (std::strcmp(iface, wp_fractional_scale_manager_v1_interface.name) == 0) {
        app->fractionalManager = static_cast<wp_fractional_scale_manager_v1 *>(wl_registry_bind(
            registry, name, &wp_fractional_scale_manager_v1_interface, std::min(version, 1u)));
    } else if (std::strcmp(iface, wp_viewporter_interface.name) == 0) {
        app->viewporter = static_cast<wp_viewporter *>(
            wl_registry_bind(registry, name, &wp_viewporter_interface, std::min(version, 1u)));
    }
}

void handleRegistryGlobalRemove(void *data, wl_registry *, uint32_t name) {
    auto *app = static_cast<App *>(data);
    for (auto it = app->outputs.begin(); it != app->outputs.end(); ++it) {
        auto &info = *it;
        if (info->registryName != name) {
            continue;
        }
        wl_output *removed = info->output;
        if (app->voiceSurface && app->voiceSurface->layerOutput == removed) {
            app->voiceSurface->closed = true;
        }
        if (app->gridSurface && app->gridSurface->layerOutput == removed) {
            app->gridSurface->closed = true;
        }
        if (app->caretSurface && app->caretSurface->layerOutput == removed) {
            app->caretSurface->closed = true;
        }
        for (auto *surface : {app->voiceSurface.get(), app->gridSurface.get(), app->caretSurface.get()}) {
            if (surface) {
                surface->forgetOutput(removed);
            }
        }
        if (info->xdgOutput) {
            zxdg_output_v1_destroy(info->xdgOutput);
            info->xdgOutput = nullptr;
        }
        if (info->output) {
            if (info->outputVersion >= WL_OUTPUT_RELEASE_SINCE_VERSION) {
                wl_output_release(info->output);
            } else {
                wl_output_destroy(info->output);
            }
            info->output = nullptr;
        }
        app->outputs.erase(it);
        for (auto *surface : {app->voiceSurface.get(), app->gridSurface.get(), app->caretSurface.get()}) {
            if (surface && !surface->closed) {
                surface->updateOutputScale();
            }
        }
        break;
    }
}

void handleXdgWmBasePing(void *, xdg_wm_base *base, uint32_t serial) { xdg_wm_base_pong(base, serial); }

void handleXdgSurfaceConfigure(void *data, xdg_surface *surface, uint32_t serial) {
    xdg_surface_ack_configure(surface, serial);
    static_cast<OverlaySurface *>(data)->handleConfigured();
}

void handleXdgToplevelConfigure(void *, xdg_toplevel *, int32_t, int32_t, wl_array *) {}
void handleXdgToplevelClose(void *, xdg_toplevel *) {
    // 输入法候选面板没有用户可关闭的窗口；忽略合成器的 close 请求，别把
    // surface 藏了以后又被 50ms 的语音轮询重新画出来。
}

void handleLayerSurfaceConfigure(void *data, zwlr_layer_surface_v1 *layer, uint32_t serial, uint32_t,
                                 uint32_t) {
    zwlr_layer_surface_v1_ack_configure(layer, serial);
    static_cast<OverlaySurface *>(data)->handleConfigured();
}

void handleLayerSurfaceClosed(void *data, zwlr_layer_surface_v1 *) {
    static_cast<OverlaySurface *>(data)->closed = true;
}

void handleSurfaceEnter(void *data, wl_surface *, wl_output *output) {
    auto *surface = static_cast<OverlaySurface *>(data);
    if (output &&
        std::find(surface->enteredOutputs.begin(), surface->enteredOutputs.end(), output) ==
            surface->enteredOutputs.end()) {
        surface->enteredOutputs.push_back(output);
    }
    surface->updateOutputScale();
}

void handleSurfaceLeave(void *data, wl_surface *, wl_output *output) {
    auto *surface = static_cast<OverlaySurface *>(data);
    surface->forgetOutput(output);
    surface->updateOutputScale();
}

void handleAppearanceColorScheme(void *data, treeland_appearance_v1 *, uint32_t scheme) {
    auto *app = static_cast<App *>(data);
    app->hasTreelandColorScheme = true;
    app->setColorScheme(scheme);
}

void handleAppearanceAccentColor(void *data, treeland_appearance_v1 *, uint32_t r, uint32_t g,
                                 uint32_t b) {
    static_cast<App *>(data)->setAccentColor(r, g, b);
}

void handleAppearanceFont(void *data, treeland_appearance_v1 *, const char *fontName) {
    static_cast<App *>(data)->setFontFamily(fontName ? fontName : "");
}

void handleAppearanceFontSize(void *data, treeland_appearance_v1 *, uint32_t size) {
    static_cast<App *>(data)->setFontSize(size);
}

void handleAppearanceCornerRadius(void *data, treeland_appearance_v1 *, uint32_t radius) {
    static_cast<App *>(data)->setCornerRadius(radius);
}

void handleAppearanceWindowOpacity(void *data, treeland_appearance_v1 *, wl_fixed_t opacity) {
    static_cast<App *>(data)->setWindowOpacity(wl_fixed_to_double(opacity));
}

void handleFractionalPreferredScale(void *data, wp_fractional_scale_v1 *, uint32_t scale) {
    static_cast<OverlaySurface *>(data)->handlePreferredScale(scale);
}

void handleSeatName(void *, wl_seat *, const char *) {}

void handleSeatCapabilities(void *data, wl_seat *seat, uint32_t caps) {
    auto *app = static_cast<App *>(data);
    if ((caps & WL_SEAT_CAPABILITY_POINTER) && !app->pointer) {
        app->pointer = wl_seat_get_pointer(seat);
        app->pointerListener.enter = handlePointerEnter;
        app->pointerListener.leave = handlePointerLeave;
        app->pointerListener.motion = handlePointerMotion;
        app->pointerListener.button = handlePointerButton;
        app->pointerListener.axis = handlePointerAxis;
        app->pointerListener.frame = handlePointerFrame;
        app->pointerListener.axis_source = handlePointerAxisSource;
        app->pointerListener.axis_stop = handlePointerAxisStop;
        app->pointerListener.axis_discrete = handlePointerAxisDiscrete;
        wl_pointer_add_listener(app->pointer, &app->pointerListener, app);
    } else if (!(caps & WL_SEAT_CAPABILITY_POINTER) && app->pointer) {
        wl_pointer_destroy(app->pointer);
        app->pointer = nullptr;
        app->clearPointerState();
    }
    if ((caps & WL_SEAT_CAPABILITY_TOUCH) && !app->touch) {
        app->touch = wl_seat_get_touch(seat);
        app->touchListener.down = handleTouchDown;
        app->touchListener.up = handleTouchUp;
        app->touchListener.motion = handleTouchMotion;
        app->touchListener.frame = handleTouchFrame;
        app->touchListener.cancel = handleTouchCancel;
        app->touchListener.shape = handleTouchShape;
        app->touchListener.orientation = handleTouchOrientation;
        wl_touch_add_listener(app->touch, &app->touchListener, app);
    } else if (!(caps & WL_SEAT_CAPABILITY_TOUCH) && app->touch) {
        wl_touch_destroy(app->touch);
        app->touch = nullptr;
        app->onTouchCancel();
    }
}

void handlePointerEnter(void *data, wl_pointer *, uint32_t, wl_surface *surface, wl_fixed_t sx,
                        wl_fixed_t sy) {
    static_cast<App *>(data)->onPointerEnter(surface, wl_fixed_to_double(sx), wl_fixed_to_double(sy));
}

void handlePointerLeave(void *data, wl_pointer *, uint32_t, wl_surface *surface) {
    static_cast<App *>(data)->onPointerLeave(surface);
}

void handlePointerMotion(void *data, wl_pointer *, uint32_t, wl_fixed_t sx, wl_fixed_t sy) {
    static_cast<App *>(data)->onPointerMotion(nullptr, wl_fixed_to_double(sx), wl_fixed_to_double(sy));
}

void handlePointerButton(void *data, wl_pointer *, uint32_t, uint32_t, uint32_t button,
                         uint32_t state) {
    static_cast<App *>(data)->onPointerButton(button, state == WL_POINTER_BUTTON_STATE_PRESSED);
}

void handlePointerAxis(void *data, wl_pointer *, uint32_t, uint32_t axis, wl_fixed_t value) {
    if (axis == WL_POINTER_AXIS_VERTICAL_SCROLL) {
        static_cast<App *>(data)->onAxis(wl_fixed_to_double(value));
    }
}
void handlePointerFrame(void *, wl_pointer *) {}
void handlePointerAxisSource(void *, wl_pointer *, uint32_t) {}
void handlePointerAxisStop(void *data, wl_pointer *, uint32_t, uint32_t) {
    static_cast<App *>(data)->onAxisStop();
}
void handlePointerAxisDiscrete(void *, wl_pointer *, uint32_t, int32_t) {}

void handleTouchDown(void *data, wl_touch *, uint32_t, uint32_t, wl_surface *surface, int32_t id,
                     wl_fixed_t x, wl_fixed_t y) {
    static_cast<App *>(data)->onTouchDown(id, surface, wl_fixed_to_double(x), wl_fixed_to_double(y));
}
void handleTouchUp(void *data, wl_touch *, uint32_t, uint32_t, int32_t id) {
    static_cast<App *>(data)->onTouchUp(id);
}
void handleTouchMotion(void *data, wl_touch *, uint32_t, int32_t id, wl_fixed_t x, wl_fixed_t y) {
    static_cast<App *>(data)->onTouchMotion(id, nullptr, wl_fixed_to_double(x), wl_fixed_to_double(y));
}
void handleTouchCancel(void *data, wl_touch *) { static_cast<App *>(data)->onTouchCancel(); }

bool App::initWayland(std::string &error) {
    display = wl_display_connect(nullptr);
    if (!display) {
        error = "cannot connect to Wayland display";
        return false;
    }
    registry = wl_display_get_registry(display);
    registryListener.global = handleRegistryGlobal;
    registryListener.global_remove = handleRegistryGlobalRemove;
    wl_registry_add_listener(registry, &registryListener, this);
    if (wl_display_roundtrip(display) < 0) {
        error = "Wayland registry roundtrip failed";
        return false;
    }
    if (!compositor || !shm || (!layerShell && (!xdgWmBase || !tagManager))) {
        error = std::string("missing Wayland globals (compositor=") + (compositor ? "1" : "0") +
                " shm=" + (shm ? "1" : "0") + " xdg_wm_base=" + (xdgWmBase ? "1" : "0") +
                " xdg_toplevel_tag_manager_v1=" + (tagManager ? "1" : "0") +
                " zwlr_layer_shell_v1=" + (layerShell ? "1" : "0") + ")";
        return false;
    }
    if (wl_display_roundtrip(display) < 0) {
        error = "Wayland initial output roundtrip failed";
        return false;
    }
    // fractional-scale 必须配合 viewporter 才能用；缺一个就当普通 1x 处理。
    if (fractionalManager && !viewporter) {
        wp_fractional_scale_manager_v1_destroy(fractionalManager);
        fractionalManager = nullptr;
    }
    pangoCtx = pango_font_map_create_context(pango_cairo_font_map_get_default());
    pango_cairo_context_set_resolution(pangoCtx, 96.0);
    rebuildFonts();
    updatePalette();
    return true;
}

OutputInfo *App::outputByWl(wl_output *output) const {
    if (!output) {
        return nullptr;
    }
    for (const auto &info : outputs) {
        if (info->output == output) {
            return info.get();
        }
    }
    return nullptr;
}

OutputInfo *App::primaryOutput() const {
    const int idx = wowtype::primaryOutputIndex(outputRects());
    if (idx >= 0 && static_cast<std::size_t>(idx) < outputs.size()) {
        return outputs[static_cast<std::size_t>(idx)].get();
    }
    return outputs.empty() ? nullptr : outputs.front().get();
}

OutputInfo *App::outputForPoint(double gx, double gy) const {
    const auto rects = outputRects();
    const int idx = wowtype::outputForPoint(rects, gx, gy);
    if (idx >= 0 && static_cast<std::size_t>(idx) < outputs.size()) {
        return outputs[static_cast<std::size_t>(idx)].get();
    }
    return nullptr;
}

OutputInfo *App::cursorOutput(const CursorInfo &cursor) const {
    const auto rects = outputRects();
    const double xscale = wowtype::xwaylandScale(rects);
    double cx = 0, cy = 0, cw = 0, ch = 0;
    if (wowtype::normalizeCursor(cursor, xscale, cx, cy, cw, ch)) {
        if (auto *out = outputForPoint(cx + std::max(1.0, cw) * 0.5,
                                       cy + std::max(1.0, ch) * 0.5)) {
            return out;
        }
    }
    return primaryOutput();
}

std::vector<OverlayOutput> App::outputRects() const {
    std::vector<OverlayOutput> rects;
    rects.reserve(outputs.size());
    for (const auto &info : outputs) {
        rects.push_back(info->logicalRect());
    }
    return rects;
}

double App::xwaylandScale() const { return wowtype::xwaylandScale(outputRects()); }

double App::availablePanelWidth(const CursorInfo &cursor) const {
    const auto rects = outputRects();
    double width = 0;
    if (cursor.frontend.empty() || cursor.frontend == "wayland_v2") {
        for (const auto &r : rects) {
            if (r.w > 0) {
                width = width <= 0 ? r.w : std::min(width, r.w);
            }
        }
    } else {
        double x = 0, y = 0, w = 0, h = 0;
        if (wowtype::normalizeCursor(cursor, wowtype::xwaylandScale(rects), x, y, w, h)) {
            int idx = wowtype::outputForPoint(rects, x + std::max(1.0, w) * 0.5, y + h * 0.5);
            if (idx < 0) {
                idx = wowtype::primaryOutputIndex(rects);
            }
            if (idx >= 0) {
                width = rects[static_cast<std::size_t>(idx)].w;
            }
        }
    }
    if (width <= 0) {
        if (auto *out = primaryOutput()) {
            width = out->logicalRect().w;
        }
    }
    return width > 0 ? std::max(120.0, width - 2.0 * kShadowMargin) : 0.0;
}

double App::availablePanelHeight(const CursorInfo &cursor) const {
    const auto rects = outputRects();
    double height = 0;
    if (cursor.frontend.empty() || cursor.frontend == "wayland_v2") {
        for (const auto &r : rects) {
            if (r.h > 0) {
                height = height <= 0 ? r.h : std::min(height, r.h);
            }
        }
    } else {
        double x = 0, y = 0, w = 0, h = 0;
        if (wowtype::normalizeCursor(cursor, wowtype::xwaylandScale(rects), x, y, w, h)) {
            int idx = wowtype::outputForPoint(rects, x + std::max(1.0, w) * 0.5, y + h * 0.5);
            if (idx < 0) {
                idx = wowtype::primaryOutputIndex(rects);
            }
            if (idx >= 0) {
                height = rects[static_cast<std::size_t>(idx)].h;
            }
        }
    }
    if (height <= 0) {
        if (auto *out = primaryOutput()) {
            height = out->logicalRect().h;
        }
    }
    return height > 0 ? std::max(100.0, height - 2.0 * kShadowMargin) : 0.0;
}

bool App::computePlacement(bool voice, double surfaceW, double surfaceH, const CursorInfo &cursor,
                           bool resetAnchor, OverlayPlacement &out, double margin) {
    auto anchor = voice ? voiceAnchor : VoiceAnchor{};
    auto placement = wowtype::computeOverlayPlacement(voice, surfaceW, surfaceH, margin, cursor,
                                                      outputRects(), anchor, resetAnchor);
    if (!placement.valid) {
        return false;
    }
    if (voice) {
        voiceAnchor = anchor;
    }
    out = placement;
    return true;
}

OverlaySurface *App::ensureSurface(std::unique_ptr<OverlaySurface> &slot,
                                   const OverlayPlacement &placement, const char *title, int w, int h) {
    const SurfaceMode mode = placement.tag ? SurfaceMode::Tag : SurfaceMode::Layer;
    wl_output *targetOutput = nullptr;
    if (mode == SurfaceMode::Layer) {
        if (placement.outputIndex < 0 ||
            static_cast<std::size_t>(placement.outputIndex) >= outputs.size()) {
            return nullptr;
        }
        targetOutput = outputs[static_cast<std::size_t>(placement.outputIndex)]->output;
    }
    if (slot && (slot->mode != mode || !slot->valid() ||
                 (mode == SurfaceMode::Layer && slot->layerOutput != targetOutput))) {
        slot.reset();
    }
    if (!slot) {
        if (mode == SurfaceMode::Tag && (!xdgWmBase || !tagManager)) {
            return nullptr;
        }
        if (mode == SurfaceMode::Layer && !layerShell) {
            return nullptr;
        }
        auto fresh = std::make_unique<OverlaySurface>(this, mode, title, targetOutput, placement.localX,
                                                      placement.localY, w, h);
        if (!fresh->valid()) {
            return nullptr;
        }
        slot = std::move(fresh);
    }
    slot->setLayerGeometry(placement.localX, placement.localY, w, h);
    return slot.get();
}

void App::updatePalette() {
    palette = darkMode ? darkPalette() : lightPalette();
    palette.accent = accentColor;
    palette.highlight = accentColor;
    const double lum = 0.299 * accentColor.r + 0.587 * accentColor.g + 0.114 * accentColor.b;
    if (lum > 0.62) {
        palette.highlightText = {0.10, 0.12, 0.11, 1};
    } else {
        palette.highlightText = {1, 1, 1, 1};
    }
    palette.cornerRadius = cornerRadius;
    palette.panelAlpha = windowOpacity;
    palette.panel.a = windowOpacity;
}

void App::rebuildFonts() {
    if (!pangoCtx) {
        return;
    }
    auto freeFont = [](PangoFontDescription *&f) {
        if (f) {
            pango_font_description_free(f);
            f = nullptr;
        }
    };
    freeFont(voiceLabelFont);
    freeFont(voiceTagFont);
    freeFont(gridTextFont);
    freeFont(gridLabelFont);
    freeFont(gridHeaderFont);
    freeFont(gridPagerFont);
    freeFont(menuFont);
    freeFont(menuHintFont);
    const double s = fontScale;
    voiceLabelFont = makeFont(fontFamily, 15.0 * s, PANGO_WEIGHT_MEDIUM);
    voiceTagFont = makeFont(fontFamily, 12.5 * s);
    gridTextFont = makeFont(fontFamily, 14.5 * s);
    gridLabelFont = makeFont(fontFamily, 11.5 * s);
    gridHeaderFont = makeFont(fontFamily, 13.5 * s);
    gridPagerFont = makeFont(fontFamily, 11.5 * s);
    menuFont = makeFont(fontFamily, 13.5 * s);
    menuHintFont = makeFont(fontFamily, 11.5 * s);
}

void App::onAppearanceChanged() {
    updatePalette();
    rebuildFonts();
    if (voiceVisible) {
        renderVoice();
    }
    if (gridVisible) {
        renderGrid();
    }
    if (voiceVisible && caretProgress > 0.001) {
        renderCaret();
    }
}

void App::setColorScheme(uint32_t scheme) {
    darkMode = scheme == 1;
    onAppearanceChanged();
}

void App::setAccentColor(uint32_t r, uint32_t g, uint32_t b) {
    accentColor = {std::clamp(r, 0u, 255u) / 255.0, std::clamp(g, 0u, 255u) / 255.0,
                   std::clamp(b, 0u, 255u) / 255.0, 1.0};
    hasAccentColor = true;
    onAppearanceChanged();
}

void App::setFontFamily(const std::string &family) {
    std::string value = family;
    truncateUtf8(value, 256);
    if (value.empty()) {
        value = "Sans";
    }
    if (value == fontFamily) {
        return;
    }
    fontFamily = std::move(value);
    onAppearanceChanged();
}

void App::setFontSize(uint32_t size10) {
    if (size10 == 0) {
        return;
    }
    const double points = size10 / 10.0;
    const double scale = clampD(points / 10.5, 0.75, 1.8);
    if (std::abs(scale - fontScale) < 0.001) {
        return;
    }
    fontScale = scale;
    onAppearanceChanged();
}

void App::setCornerRadius(uint32_t radius) {
    const double value = clampD(radius, 0.0, 32.0);
    if (std::abs(value - cornerRadius) < 0.001) {
        return;
    }
    cornerRadius = value;
    onAppearanceChanged();
}

void App::setWindowOpacity(double opacity) {
    const double value = clampD(opacity, 0.2, 1.0);
    if (std::abs(value - windowOpacity) < 0.001) {
        return;
    }
    windowOpacity = value;
    onAppearanceChanged();
}

void App::queryDarkMode() {
    if (!dbus) {
        return;
    }
    if (!portalCancel) {
        portalCancel = g_cancellable_new();
    }
    g_dbus_connection_call(
        dbus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings", "ReadOne",
        g_variant_new("(ss)", "org.freedesktop.appearance", "color-scheme"),
        G_VARIANT_TYPE("(v)"), G_DBUS_CALL_FLAGS_NO_AUTO_START, 1000, portalCancel,
        [](GObject *source, GAsyncResult *res, gpointer data) {
            auto *app = static_cast<App *>(data);
            GError *err = nullptr;
            GVariant *result = g_dbus_connection_call_finish(G_DBUS_CONNECTION(source), res, &err);
            if (err) {
                g_error_free(err);
                return;
            }
            if (!result) {
                return;
            }
            GVariant *inner = nullptr;
            g_variant_get(result, "(v)", &inner);
            if (inner) {
                if (!app->hasTreelandColorScheme && g_variant_is_of_type(inner, G_VARIANT_TYPE_UINT32)) {
                    app->setColorScheme(g_variant_get_uint32(inner));
                }
                g_variant_unref(inner);
            }
            g_variant_unref(result);
        },
        this);
}

void appNameAcquired(GDBusConnection *, const gchar *, gpointer) {}
void appNameLost(GDBusConnection *, const gchar *, gpointer data) {
    auto *app = static_cast<App *>(data);
    app->nameLost = true;
    std::fprintf(stderr, "wowtype-treeland: D-Bus name lost, exiting\n");
    app->quit();
}
void appBusClosed(GDBusConnection *, gboolean, GError *, gpointer data) {
    static_cast<App *>(data)->quit();
}

bool App::initDbus(std::string &error) {
    if (!loop) {
        loop = g_main_loop_new(g_main_context_get_thread_default(), FALSE);
    }
    GError *err = nullptr;
    gchar *address = g_dbus_address_get_for_bus_sync(G_BUS_TYPE_SESSION, nullptr, &err);
    if (!address) {
        error = std::string("cannot resolve session bus address: ") +
                (err ? err->message : "unknown error");
        if (err) {
            g_error_free(err);
        }
        return false;
    }
    // 私有连接：不和宿主进程其它 GIO 使用者共用连接/回调上下文，也不因总线断开把 fcitx5 一起退出。
    dbus = g_dbus_connection_new_for_address_sync(
        address,
        static_cast<GDBusConnectionFlags>(G_DBUS_CONNECTION_FLAGS_AUTHENTICATION_CLIENT |
                                          G_DBUS_CONNECTION_FLAGS_MESSAGE_BUS_CONNECTION),
        nullptr, nullptr, &err);
    g_free(address);
    if (!dbus) {
        error = std::string("cannot connect to session bus: ") + (err ? err->message : "unknown error");
        if (err) {
            g_error_free(err);
        }
        return false;
    }
    g_dbus_connection_set_exit_on_close(dbus, FALSE);
    g_signal_connect(dbus, "closed", G_CALLBACK(appBusClosed), this);
    // 信号订阅先于服务名登记：插件一旦看到服务名就可能立刻发第一条 State/Show。
    if (enableVoice) {
        voiceSignalId = g_dbus_connection_signal_subscribe(
            dbus, nullptr, kVoiceInterface, "State", kPath, nullptr, G_DBUS_SIGNAL_FLAGS_NONE,
            [](GDBusConnection *, const gchar *sender, const gchar *, const gchar *,
               const gchar *, GVariant *params, gpointer data) {
                if (g_variant_is_of_type(params, G_VARIANT_TYPE("(usiiiiibdsb)")) ||
                    g_variant_is_of_type(params, G_VARIANT_TYPE("(usiiiiibd)"))) {
                    static_cast<App *>(data)->onVoiceSignal(sender, params);
                }
                return;
            },
            this, nullptr);
    }
    if (enableGrid) {
        gridShowSignalId = g_dbus_connection_signal_subscribe(
            dbus, nullptr, kGridInterface, "Show", kPath, nullptr, G_DBUS_SIGNAL_FLAGS_NONE,
            [](GDBusConnection *, const gchar *sender, const gchar *, const gchar *,
               const gchar *, GVariant *params, gpointer data) {
                if (g_variant_is_of_type(params, G_VARIANT_TYPE("(uasuuuuusiiiibdaysb)")) ||
                    g_variant_is_of_type(params, G_VARIANT_TYPE("(uasuuuuusiiiibday)"))) {
                    static_cast<App *>(data)->onGridShow(sender, params);
                }
                return;
            },
            this, nullptr);
        gridHideSignalId = g_dbus_connection_signal_subscribe(
            dbus, nullptr, kGridInterface, "Hide", kPath, nullptr, G_DBUS_SIGNAL_FLAGS_NONE,
            [](GDBusConnection *, const gchar *sender, const gchar *, const gchar *,
               const gchar *, GVariant *params, gpointer data) {
                (void)params;
                auto *app = static_cast<App *>(data);
                if (!app->gridSender.empty() && g_strcmp0(sender, app->gridSender.c_str()) == 0) {
                    app->onGridHide();
                }
                return;
            },
            this, nullptr);
    }
    portalSignalId = g_dbus_connection_signal_subscribe(
        dbus, "org.freedesktop.portal.Desktop", "org.freedesktop.portal.Settings",
        "SettingChanged", "/org/freedesktop/portal/desktop", nullptr, G_DBUS_SIGNAL_FLAGS_NONE,
        [](GDBusConnection *, const gchar *, const gchar *, const gchar *, const gchar *,
           GVariant *params, gpointer data) {
            if (g_variant_is_of_type(params, G_VARIANT_TYPE("(ssv)"))) {
                const gchar *ns = nullptr;
                const gchar *key = nullptr;
                GVariant *value = nullptr;
                g_variant_get(params, "(&s&sv)", &ns, &key, &value);
                if (ns && key && value) {
                    if (g_strcmp0(ns, "org.freedesktop.appearance") == 0 &&
                        g_strcmp0(key, "color-scheme") == 0 &&
                        g_variant_is_of_type(value, G_VARIANT_TYPE_UINT32)) {
                        auto *app = static_cast<App *>(data);
                        if (!app->hasTreelandColorScheme) {
                            app->setColorScheme(g_variant_get_uint32(value));
                        }
                    }
                    g_variant_unref(value);
                }
            }
            return;
        },
        this, nullptr);
    if (enableVoice) {
        voiceNameId = g_bus_own_name_on_connection(dbus, kVoiceService, G_BUS_NAME_OWNER_FLAGS_NONE,
                                                   appNameAcquired, appNameLost, this, nullptr);
        if (!voiceNameId) {
            error = "cannot own voice overlay bus name";
            return false;
        }
    }
    if (enableGrid) {
        gridNameId = g_bus_own_name_on_connection(dbus, kGridService, G_BUS_NAME_OWNER_FLAGS_NONE,
                                                  appNameAcquired, appNameLost, this, nullptr);
        if (!gridNameId) {
            error = "cannot own candidate grid bus name";
            return false;
        }
    }
    queryDarkMode();
    return true;
}

void App::emitAckVoice(uint32_t state) {
    if (!dbus || voiceSender.empty()) {
        return;
    }
    GError *err = nullptr;
    g_dbus_connection_emit_signal(dbus, voiceSender.c_str(), kPath, kVoiceInterface, "Ack",
                                  g_variant_new("(u)", state), &err);
    if (err) {
        g_error_free(err);
    }
}

void App::emitAckGrid(uint32_t serial) {
    if (!dbus || gridSender.empty()) {
        return;
    }
    GError *err = nullptr;
    g_dbus_connection_emit_signal(dbus, gridSender.c_str(), kPath, kGridInterface, "Ack",
                                  g_variant_new("(u)", serial), &err);
    if (err) {
        g_error_free(err);
    }
}

void App::emitGridAction(const char *signal, GVariant *params) {
    if (!dbus || gridSender.empty()) {
        if (params) {
            g_variant_unref(g_variant_ref_sink(params));
        }
        return;
    }
    GError *err = nullptr;
    g_dbus_connection_emit_signal(dbus, gridSender.c_str(), kPath, kGridInterface, signal, params,
                                  &err);
    if (err) {
        g_error_free(err);
    }
}

// D-Bus Signal parsing helpers.
bool readU32(GVariant *tuple, gsize index, uint32_t *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    const bool ok = g_variant_is_of_type(v, G_VARIANT_TYPE_UINT32);
    if (ok) {
        *out = g_variant_get_uint32(v);
    }
    g_variant_unref(v);
    return ok;
}

bool readI32(GVariant *tuple, gsize index, int32_t *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    const bool ok = g_variant_is_of_type(v, G_VARIANT_TYPE_INT32);
    if (ok) {
        *out = g_variant_get_int32(v);
    }
    g_variant_unref(v);
    return ok;
}

bool readBool(GVariant *tuple, gsize index, bool *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    const bool ok = g_variant_is_of_type(v, G_VARIANT_TYPE_BOOLEAN);
    if (ok) {
        *out = g_variant_get_boolean(v);
    }
    g_variant_unref(v);
    return ok;
}

bool readDouble(GVariant *tuple, gsize index, double *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    const bool ok = g_variant_is_of_type(v, G_VARIANT_TYPE_DOUBLE);
    if (ok) {
        *out = g_variant_get_double(v);
    }
    g_variant_unref(v);
    return ok;
}

bool readString(GVariant *tuple, gsize index, std::string *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    bool ok = g_variant_is_of_type(v, G_VARIANT_TYPE_STRING);
    if (ok) {
        gsize len = 0;
        const gchar *text = g_variant_get_string(v, &len);
        if (len > 64 * 1024) {
            ok = false;
        } else {
            out->assign(text, len);
        }
    }
    g_variant_unref(v);
    return ok;
}

bool readStrings(GVariant *tuple, gsize index, std::vector<std::string> *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    if (!g_variant_is_of_type(v, G_VARIANT_TYPE("as"))) {
        g_variant_unref(v);
        return false;
    }
    const gsize n = g_variant_n_children(v);
    if (n > kMaxGridCells) {
        g_variant_unref(v);
        return false;
    }
    out->clear();
    out->reserve(n);
    for (gsize i = 0; i < n; ++i) {
        GVariant *s = g_variant_get_child_value(v, i);
        out->emplace_back(g_variant_get_string(s, nullptr));
        g_variant_unref(s);
    }
    g_variant_unref(v);
    return true;
}

bool readBytes(GVariant *tuple, gsize index, std::vector<uint8_t> *out) {
    GVariant *v = g_variant_get_child_value(tuple, index);
    if (!v) {
        return false;
    }
    if (!g_variant_is_of_type(v, G_VARIANT_TYPE("ay"))) {
        g_variant_unref(v);
        return false;
    }
    gsize n = 0;
    const guint8 *data = static_cast<const guint8 *>(g_variant_get_fixed_array(v, &n, 1));
    if (n > kMaxGridCells) {
        g_variant_unref(v);
        return false;
    }
    out->clear();
    if (n > 0 && data) {
        out->assign(data, data + n);
    }
    g_variant_unref(v);
    return true;
}

void App::onVoiceSignal(const char *sender, GVariant *params) {
    if (g_variant_n_children(params) < 9) {
        return;
    }
    uint32_t state = kVoiceHide;
    std::string label;
    int32_t level = 0, x = 0, y = 0, w = 0, h = 0;
    bool relative = false;
    double scale = 1.0;
    if (!readU32(params, 0, &state) || !readString(params, 1, &label) || !readI32(params, 2, &level) ||
        !readI32(params, 3, &x) || !readI32(params, 4, &y) || !readI32(params, 5, &w) ||
        !readI32(params, 6, &h) || !readBool(params, 7, &relative) || !readDouble(params, 8, &scale)) {
        return;
    }
    CursorInfo cursor;
    cursor.x = x;
    cursor.y = y;
    cursor.w = w;
    cursor.h = h;
    cursor.relative = relative;
    cursor.scale = scale;
    if (g_variant_n_children(params) >= 11) {
        readString(params, 9, &cursor.frontend);
        readBool(params, 10, &cursor.x11);
    }
    voiceSender = sender ? sender : "";
    lastVoiceSignalMs = monotonicMs();
    if (state == kVoiceHide) {
        if (voiceVisible) {
            startHideVoice();
        }
        return;
    }
    voiceCursorInfo = cursor;
    truncateUtf8(label, kMaxVoiceLabelBytes);
    voiceState = state;
    voiceLabel = std::move(label);
    voiceLevel = std::clamp(level, 0, 100);
    voiceDoneDeadlineMs = 0;
    if (state == kVoiceListening) {
        voiceLevelTarget = clampD((1.6 * std::pow(clampD((voiceLevel - 20.0) / 60.0, 0.0, 1.0), 0.9)), 0.0, 1.0);
    } else {
        voiceLevelTarget = 0;
    }
    if (state == kVoiceDone) {
        voiceDoneDeadlineMs = lastVoiceSignalMs + kVoiceDoneHoldMs;
    }
    showVoiceSurface();
    if (renderVoice()) {
        emitAckVoice(state);
        voiceAckPending = false;
    } else {
        voiceAckPending = true;
    }
}

void App::showVoiceSurface() {
    if (!voiceVisible) {
        voiceVisible = true;
        voiceLastFrameUs = 0;
        voiceT = 0;
        voiceBars.fill(0);
        voiceSmoothLevel = 0;
        voiceAnchor = {};
        voicePlacement = {};
        voicePosValid = false;
        voiceAnimState = 1;
        voiceAnimStartMs = monotonicMs();
        voiceAnimProgress = 0.0;
        caretProgress = 0.0;
        caretBars.fill(0);
    } else if (voiceAnimState == 2) {
        // 收起途中又来新状态：取消淡出，直接回到常显。
        voiceAnimState = 0;
        voiceAnimProgress = 1.0;
    }
    ensureVoiceTimer();
}

void App::startHideVoice() {
    if (!voiceVisible || voiceAnimState == 2) {
        return;
    }
    voiceState = kVoiceHide;
    voiceDoneDeadlineMs = 0;
    voiceLevelTarget = 0;
    voiceAnimState = 2;
    voiceAnimStartMs = monotonicMs();
    voiceAnimProgress = 0.0;
    ensureVoiceTimer();
}

void App::finishVoiceHide() {
    if (caretSurface) {
        caretSurface->hide();
    }
    if (voiceSurface) {
        voiceSurface->hide();
    }
    voiceVisible = false;
    voiceState = kVoiceHide;
    voiceDoneDeadlineMs = 0;
    voiceAckPending = false;
    voiceAnimState = 0;
    voiceAnimProgress = 1.0;
    caretProgress = 0.0;
    voicePosValid = false;
    stopVoiceTimer();
}

void App::hideVoice() { finishVoiceHide(); }

void App::advanceVoiceAnimation(int64_t nowMs) {
    if (voiceAnimState == 1) {
        const double p = clampD((nowMs - voiceAnimStartMs) / kVoiceAnimShowMs, 0.0, 1.0);
        voiceAnimProgress = p;
        if (p >= 1.0) {
            voiceAnimState = 0;
        }
    } else if (voiceAnimState == 2) {
        voiceAnimProgress = clampD((nowMs - voiceAnimStartMs) / kVoiceAnimHideMs, 0.0, 1.0);
    }
}

void App::ensureVoiceTimer() {
    if (voiceTimerId) {
        return;
    }
    // g_timeout_add 挂到全局默认 context；这里要挂到当前线程的 GMainContext。
    GSource *source = g_timeout_source_new(16);
    g_source_set_callback(source, [](gpointer data) -> gboolean {
        static_cast<App *>(data)->tickVoice();
        return G_SOURCE_CONTINUE;
    }, this, nullptr);
    voiceTimerId = g_source_attach(source, g_main_context_get_thread_default());
    g_source_unref(source);
}

void App::stopVoiceTimer() {
    removeThreadSource(voiceTimerId);
}

double followD(double cur, double target, double rate, double dt) {
    return cur + (target - cur) * (1.0 - std::exp(-rate * dt));
}

double voiceBarTarget(const App *app, size_t i) {
    if (app->voiceState == kVoiceRecognizing) {
        return 0.12 * std::max(0.0, std::sin(app->voiceT * 7.0 - static_cast<double>(i) * 0.45));
    }
    if (app->voiceState != kVoiceListening) {
        return 0.0;
    }
    const double t = app->voiceT;
    const double syl = 0.5 + 0.5 * std::sin(2 * kPi * 3.1 * t - static_cast<double>(i) * 0.35 +
                                            0.8 * std::sin(2 * kPi * 0.8 * t));
    const double v = 0.3 + 0.7 * std::abs(std::sin(2 * kPi * (1.7 + 0.23 * static_cast<double>(i)) * t +
                                                      static_cast<double>(i) * 2.1));
    return app->voiceSmoothLevel * (0.25 + 0.75 * syl) * v;
}

bool App::canPlaceCaret(const CursorInfo &cursor) const {
    if (cursor.frontend.empty() || cursor.frontend == "wayland_v2" || cursor.relative) {
        return false;
    }
    double x = 0, y = 0, w = 0, h = 0;
    return wowtype::normalizeCursor(cursor, xwaylandScale(), x, y, w, h) && h > 0.5;
}

void App::tickVoice() {
    if (!voiceVisible) {
        return;
    }
    const int64_t nowMs = monotonicMs();
    const gint64 nowUs = g_get_monotonic_time();
    const double dt = voiceLastFrameUs ? std::min(0.1, static_cast<double>(nowUs - voiceLastFrameUs) / 1e6)
                                       : 1.0 / 60.0;
    voiceLastFrameUs = nowUs;
    voiceT += dt;
    advanceVoiceAnimation(nowMs);
    if (voiceAnimState != 2) {
        if (nowMs - lastVoiceSignalMs > kVoiceStaleMs && voiceState != kVoiceDone) {
            startHideVoice();
        } else if (voiceDoneDeadlineMs && nowMs >= voiceDoneDeadlineMs) {
            startHideVoice();
        }
    }
    if (voiceState == kVoiceListening && voiceAnimState != 2) {
        voiceSmoothLevel = followD(voiceSmoothLevel, voiceLevelTarget,
                                   voiceLevelTarget > voiceSmoothLevel ? 18.0 : 5.0, dt);
    } else {
        voiceSmoothLevel = followD(voiceSmoothLevel, 0.0, 5.0, dt);
    }
    for (size_t i = 0; i < voiceBars.size(); ++i) {
        voiceBars[i] = followD(voiceBars[i], voiceBarTarget(this, i), 16.0, dt);
    }
    const bool caretOn = voiceAnimState != 2 && voiceState == kVoiceListening &&
                         canPlaceCaret(voiceCursorInfo);
    const double caretStep = dt * 1000.0 / kCaretAnimMs;
    if (caretOn) {
        caretProgress = std::min(1.0, caretProgress + caretStep);
    } else {
        caretProgress = std::max(0.0, caretProgress - caretStep);
    }
    static constexpr double kFactors[5] = {0.55, 0.8, 1.0, 0.8, 0.55};
    for (int i = 0; i < 5; ++i) {
        const double wobble =
            0.35 + 0.65 * std::abs(std::sin(2 * kPi * (2.1 + 0.37 * i) * voiceT + i * 1.9));
        const double target = voiceSmoothLevel * (0.3 + 0.7 * wobble) * kFactors[i];
        caretBars[static_cast<size_t>(i)] = followD(caretBars[static_cast<size_t>(i)], target, 14.0, dt);
    }
    renderVoice();
    if (caretProgress > 0.001 && voiceAnimState != 2) {
        renderCaret();
    } else if (caretSurface) {
        caretSurface->hide();
    }
    if (voiceAnimState == 2 && voiceAnimProgress >= 1.0 && caretProgress <= 0.001) {
        finishVoiceHide();
    }
}

struct VoiceLayout {
    double logicalW = 0, logicalH = 0;
    Rect pill;
    Rect mic;
    Rect label;
    Rect tag;
    Rect wave;
    bool showTag = true;
    double labelMaxWidth = kVoiceLabelMaxWidth;
};

VoiceLayout layoutVoice(const App *app, double maxPanelW) {
    VoiceLayout out;
    const bool showTag = app->voiceState != kVoiceError;
    const int tagW = showTag ? measureText(app->pangoCtx, "离线", app->voiceTagFont).w : 0;
    const double leftPad = 4, rightPad = 16, topPad = 3, bottomPad = 3;
    const double micSize = 46;
    const double labelGap = 4;
    const double tagGap = 8;
    const double waveGap = 18;
    const double waveW = 130;
    const double fixed = leftPad + micSize + labelGap + (showTag ? tagGap + tagW : 0) + waveGap +
                         waveW + rightPad;
    double labelMax = kVoiceLabelMaxWidth;
    if (maxPanelW > 0) {
        labelMax = std::min(labelMax, std::max(40.0, maxPanelW - fixed));
    }
    const int labelW = measureText(app->pangoCtx, app->voiceLabel, app->voiceLabelFont, labelMax).w;
    const double pillW = fixed + labelW;
    const double pillH = topPad + micSize + bottomPad;
    out.labelMaxWidth = labelMax;
    out.logicalW = pillW + 2 * kShadowMargin;
    out.logicalH = pillH + 2 * kShadowMargin;
    out.pill = {static_cast<double>(kShadowMargin), static_cast<double>(kShadowMargin), pillW, pillH};
    double x = out.pill.x + leftPad;
    out.mic = {x, out.pill.y + topPad, micSize, micSize};
    x += micSize + labelGap;
    out.label = {x, out.pill.y, static_cast<double>(labelW), pillH};
    x += labelW;
    if (showTag) {
        x += tagGap;
        out.tag = {x, out.pill.y, static_cast<double>(tagW), pillH};
        x += tagW;
    }
    x += waveGap;
    out.wave = {x, out.pill.y + (pillH - 34.0) / 2.0, waveW, 34.0};
    out.showTag = showTag;
    return out;
}

bool App::renderVoice() {
    if (!voiceVisible) {
        return false;
    }
    VoiceLayout layout = layoutVoice(this, availablePanelWidth(voiceCursorInfo));
    const int w = iceil(layout.logicalW);
    const int h = iceil(layout.logicalH);
    advanceVoiceAnimation(monotonicMs());
    OverlayPlacement placement;
    if (!computePlacement(true, w, h, voiceCursorInfo, false, placement)) {
        return false;
    }
    if (!placement.tag && voicePlacement.valid && !voicePlacement.tag &&
        voicePlacement.outputIndex == placement.outputIndex && voicePosValid) {
        const double targetX = placement.localX;
        const double targetY = placement.localY;
        voicePosX = followD(voicePosX, targetX, 22.0, 1.0 / 60.0);
        voicePosY = followD(voicePosY, targetY, 22.0, 1.0 / 60.0);
        if (std::abs(targetX - voicePosX) < 0.4) voicePosX = targetX;
        if (std::abs(targetY - voicePosY) < 0.4) voicePosY = targetY;
        placement.localX = iround(voicePosX);
        placement.localY = iround(voicePosY);
    } else if (!placement.tag) {
        voicePosX = placement.localX;
        voicePosY = placement.localY;
        voicePosValid = true;
    } else {
        voicePosValid = false;
    }
    OverlaySurface *surface = ensureSurface(voiceSurface, placement, "WowType 语音浮条", w, h);
    if (!surface) {
        return false;
    }
    voicePlacement = placement;
    auto *self = this;
    const bool ok = surface->draw(w, h, [self](cairo_t *cr) { self->drawVoice(cr); }, nullptr);
    if (ok && voiceAckPending) {
        emitAckVoice(voiceState);
        voiceAckPending = false;
    }
    return ok;
}

bool App::renderCaret() {
    if (!voiceVisible || caretProgress <= 0.001 || !canPlaceCaret(voiceCursorInfo)) {
        if (caretSurface) {
            caretSurface->hide();
        }
        return false;
    }
    const auto rects = outputRects();
    double x = 0, y = 0, w = 0, h = 0;
    if (!wowtype::normalizeCursor(voiceCursorInfo, wowtype::xwaylandScale(rects), x, y, w, h)) {
        return false;
    }
    int oi = wowtype::outputForPoint(rects, x + std::max(1.0, w) * 0.5, y + h * 0.5);
    if (oi < 0) {
        oi = wowtype::primaryOutputIndex(rects);
    }
    if (oi < 0 || static_cast<std::size_t>(oi) >= outputs.size()) {
        return false;
    }
    const auto &o = rects[static_cast<std::size_t>(oi)];
    const double ch = h;
    const double barW = std::max(2.0, std::round(ch * 0.1));
    const double pitch = barW + std::max(2.0, std::round(ch * 0.14));
    const double gap = std::max(3.0, ch * 0.18);
    const double cw = std::ceil(gap + 5 * pitch + barW);
    const double chH = std::ceil(ch * 1.6);
    double gx = x;
    double gy = y + ch / 2.0 - chH / 2.0;
    gx = o.w > cw ? clampD(gx, o.x, o.x + o.w - cw) : o.x;
    gy = o.h > chH ? clampD(gy, o.y, o.y + o.h - chH) : o.y;
    OverlayPlacement placement;
    placement.valid = true;
    placement.tag = false;
    placement.outputIndex = oi;
    placement.localX = std::max(0, iround(gx - o.x));
    placement.localY = std::max(0, iround(gy - o.y));
    caretCh = ch;
    caretBarW = barW;
    caretPitch = pitch;
    caretGap = gap;
    caretW = std::max(1, iceil(cw));
    caretH = std::max(1, iceil(chH));
    OverlaySurface *surface = ensureSurface(caretSurface, placement, "WowType 光标声波", caretW, caretH);
    if (!surface) {
        return false;
    }
    auto *self = this;
    return surface->draw(caretW, caretH, [self](cairo_t *cr) { self->drawCaret(cr); }, nullptr);
}

void App::drawCaret(cairo_t *cr) {
    const double k = clampD(caretProgress, 0.0, 1.0);
    if (k <= 0.001) {
        return;
    }
    const Color accent = palette.accent;
    for (int i = 0; i < 5; ++i) {
        const double full =
            caretCh * linear(0.3, 1.55, clampD(caretBars[static_cast<std::size_t>(i)], 0.0, 1.0));
        const double bh = linear(caretCh, full, k);
        const double bx = (caretGap + 2 * caretPitch) * k + (i - 2) * caretPitch * k;
        const double by = (caretH - bh) / 2.0;
        fillRoundedRect(cr, bx, by, caretBarW, bh, caretBarW / 2.0,
                        Color{accent.r, accent.g, accent.b, k});
    }
}

void App::drawVoice(cairo_t *cr) {
    VoiceLayout layout = layoutVoice(this, availablePanelWidth(voiceCursorInfo));
    double opacity = 1.0, scale = 1.0, translateY = 0.0;
    if (voiceAnimState == 1) {
        const double p = clampD(voiceAnimProgress, 0.0, 1.0);
        const double back = easeOutBack(p);
        translateY = 8.0 * (1.0 - back);
        scale = 0.94 + 0.06 * back;
        opacity = easeOutQuad(p);
    } else if (voiceAnimState == 2) {
        const double p = clampD(voiceAnimProgress, 0.0, 1.0);
        translateY = 6.0 * easeInQuad(p);
        opacity = 1.0 - easeInQuad(p);
    }
    cairo_save(cr);
    if (translateY != 0.0) {
        cairo_translate(cr, 0.0, translateY);
    }
    if (std::abs(scale - 1.0) > 0.0005) {
        const double pivotX = layout.pill.x + layout.pill.w * 0.12;
        const double pivotY = layout.pill.y + layout.pill.h * 0.5;
        cairo_translate(cr, pivotX, pivotY);
        cairo_scale(cr, scale, scale);
        cairo_translate(cr, -pivotX, -pivotY);
    }
    if (opacity < 0.999) {
        cairo_push_group(cr);
    }
    const Rect &pill = layout.pill;
    const double r = palette.cornerRadius;
    drawPanelShadow(cr, pill.x, pill.y, pill.w, pill.h, r, palette.panelAlpha);
    fillRoundedRect(cr, pill.x, pill.y, pill.w, pill.h, r, palette.panel);
    cairo_save(cr);
    pathRoundedRect(cr, pill.x + 0.75, pill.y + 0.75, pill.w - 1.5, pill.h - 1.5,
                   std::max(0.0, r - 0.5));
    setSource(cr, palette.border);
    cairo_set_line_width(cr, 1.5);
    cairo_stroke(cr);
    cairo_restore(cr);

    // 话筒
    const double micSize = 46.0;
    const double cx = layout.mic.x + micSize / 2.0;
    const double cy = layout.mic.y + micSize / 2.0;
    const double haloR = 16.0 + (22.5 - 16.0) * clampD(voiceSmoothLevel, 0, 1);
    setSource(cr, Color{palette.accent.r, palette.accent.g, palette.accent.b, 0.16});
    cairo_arc(cr, cx, cy, haloR, 0, 2 * kPi);
    cairo_fill(cr);
    setSource(cr, palette.accent);
    cairo_arc(cr, cx, cy, 15.0, 0, 2 * kPi);
    cairo_fill(cr);
    setSource(cr, Color{1, 1, 1, 1});
    pathRoundedRect(cr, cx - 3.2, cy - 8.2, 6.4, 10.8, 3.2);
    cairo_fill(cr);
    cairo_set_line_width(cr, 1.6);
    cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
    cairo_arc(cr, cx, cy - 1.4, 5.4, 0.15 * kPi, 0.85 * kPi);
    cairo_stroke(cr);
    cairo_move_to(cr, cx, cy + 4);
    cairo_line_to(cr, cx, cy + 7.2);
    cairo_stroke(cr);

    // 文字：按垂直居中的方式画
    if (!voiceLabel.empty()) {
        const TextMetrics m =
            measureText(pangoCtx, voiceLabel, voiceLabelFont, layout.labelMaxWidth);
        const Color labelColor = voiceState == kVoiceError ? palette.error : palette.text;
        drawText(cr, voiceLabel, voiceLabelFont, labelColor, layout.label.x,
                 layout.label.y + (layout.label.h - m.h) / 2.0, layout.labelMaxWidth);
    }
    if (layout.showTag) {
        const TextMetrics m = measureText(pangoCtx, "离线", voiceTagFont);
        drawText(cr, "离线", voiceTagFont, palette.comment, layout.tag.x,
                 layout.tag.y + (layout.tag.h - m.h) / 2.0);
    }

    // 24 根音量条
    constexpr int kBarCount = 24;
    constexpr double kBarW = 3.0;
    constexpr double kBarPitch = 5.5;
    constexpr double kBarMin = 4.0;
    constexpr double kBarMax = 30.0;
    const double env = voiceState == kVoiceListening ? clampD(voiceSmoothLevel, 0, 1) : 0.0;
    setSource(cr, Color{palette.accent.r, palette.accent.g, palette.accent.b, 0.55 + 0.45 * env});
    for (int i = 0; i < kBarCount; ++i) {
        const double t = clampD(voiceBars[static_cast<size_t>(i)], 0.0, 1.0);
        const double bh = kBarMin + (kBarMax - kBarMin) * t;
        pathRoundedRect(cr, layout.wave.x + i * kBarPitch, layout.wave.y + (34.0 - bh) / 2.0,
                        kBarW, bh, kBarW / 2.0);
        cairo_fill(cr);
    }
    if (opacity < 0.999) {
        cairo_pop_group_to_source(cr);
        cairo_paint_with_alpha(cr, opacity);
    }
    cairo_restore(cr);
}

void App::onGridShow(const char *sender, GVariant *params) {
    if (g_variant_n_children(params) < 15) {
        return;
    }
    uint32_t serial = 0, first = 0, cursor = 0, cols = 0, page = 0, pages = 0;
    std::string header;
    int32_t x = 0, y = 0, w = 0, h = 0;
    bool relative = false;
    double scale = 1.0;
    std::vector<std::string> cells;
    std::vector<uint8_t> forgettable;
    if (!readU32(params, 0, &serial) || !readStrings(params, 1, &cells) || !readU32(params, 2, &first) ||
        !readU32(params, 3, &cursor) || !readU32(params, 4, &cols) || !readU32(params, 5, &page) ||
        !readU32(params, 6, &pages) || !readString(params, 7, &header) || !readI32(params, 8, &x) ||
        !readI32(params, 9, &y) || !readI32(params, 10, &w) || !readI32(params, 11, &h) ||
        !readBool(params, 12, &relative) || !readDouble(params, 13, &scale) ||
        !readBytes(params, 14, &forgettable)) {
        return;
    }
    CursorInfo cursorInfo;
    cursorInfo.x = x;
    cursorInfo.y = y;
    cursorInfo.w = w;
    cursorInfo.h = h;
    cursorInfo.relative = relative;
    cursorInfo.scale = scale;
    if (g_variant_n_children(params) >= 17) {
        readString(params, 15, &cursorInfo.frontend);
        readBool(params, 16, &cursorInfo.x11);
    }
    if (cells.size() > kMaxGridCells || first > kMaxGridFirst) {
        return;
    }
    for (auto &cell : cells) {
        truncateUtf8(cell, kMaxCellBytes);
    }
    truncateUtf8(header, kMaxGridHeaderBytes);
    const uint32_t safeCols = std::clamp(cols, 1u, kMaxGridCols);
    if (!cells.empty()) {
        const uint32_t last = first + static_cast<uint32_t>(cells.size()) - 1;
        cursor = std::clamp(cursor, first, last);
    } else {
        cursor = first;
    }
    gridSender = sender ? sender : "";
    watchGridSender(gridSender);
    gridSerial = serial;
    gridFirst = first;
    gridCursor = cursor;
    gridCols = safeCols;
    gridPage = page;
    gridPages = pages;
    gridCells = std::move(cells);
    gridForgettable = std::move(forgettable);
    gridHeader = std::move(header);
    gridCursorInfo = cursorInfo;
    gridVisible = true;
    gridPlacement = {};
    menuCell = -1;
    menuItemRect = {};
    hoverCell = -1;
    hoverPager = 0;
    gridFit = 1.0;
    gridLayout = layoutGrid(availablePanelWidth(gridCursorInfo), availablePanelHeight(gridCursorInfo));
    if (renderGrid()) {
        emitAckGrid(gridSerial);
        gridAckPending = false;
    } else {
        gridAckPending = true;
    }
}

void App::onGridHide() {
    hideGrid();
}

void App::hideGrid() {
    if (gridSurface) {
        gridSurface->hide();
    }
    gridVisible = false;
    gridAckPending = false;
    gridPlacement = {};
    gridFit = 1.0;
    gridPlaced = false;
    menuCell = -1;
    menuItemRect = {};
    hoverCell = -1;
    hoverPager = 0;
    pressedButton = 0;
    pressedSurface = nullptr;
    touchId = -1;
    touchSurface = nullptr;
}

void App::watchGridSender(const std::string &sender) {
    if (gridSenderWatch && gridSender == sender) {
        return;
    }
    if (gridSenderWatch) {
        g_bus_unwatch_name(gridSenderWatch);
        gridSenderWatch = 0;
    }
    if (!sender.empty()) {
        gridSenderWatch = g_bus_watch_name_on_connection(
            dbus, sender.c_str(), G_BUS_NAME_WATCHER_FLAGS_NONE, nullptr,
            [](GDBusConnection *, const gchar *name, gpointer data) {
                auto *app = static_cast<App *>(data);
                if (app->gridSender == name) {
                    app->hideGrid();
                }
            },
            this, nullptr);
    }
}

GridLayout App::layoutGrid(double maxPanelW, double maxPanelH) const {
    GridLayout out;
    const int n = static_cast<int>(gridCells.size());
    const int cols = std::clamp(static_cast<int>(gridCols), 1, static_cast<int>(kMaxGridCols));
    const int rows = n > 0 ? (n + cols - 1) / cols : 0;
    const uint32_t relativeCursor = gridCursor >= gridFirst ? gridCursor - gridFirst : 0;
    const int cursorRow =
        n > 0 ? std::min(rows - 1, static_cast<int>(relativeCursor / static_cast<uint32_t>(cols))) : 0;
    out.cols = cols;
    out.cursorRow = cursorRow;
    const double contentPadX = 8.0;
    const double cellPadX = 8.0;
    const int labelW = measureText(pangoCtx, "1", gridLabelFont).w;
    const TextMetrics oneM = measureText(pangoCtx, "1", gridLabelFont);
    const double labelH = std::max(1.0, static_cast<double>(oneM.h));
    const TextMetrics pagerText = measureText(pangoCtx, "1/1", gridPagerFont);
    const bool hasPager = gridPages > 1;
    double cellMax = kGridCellMaxWidth;
    if (maxPanelW > 0) {
        const double fixedW = 2 * contentPadX + 2.0 * std::max(0, cols - 1) +
                              cols * (labelW + 4.0 + 2 * cellPadX);
        cellMax = std::max(24.0, std::min(cellMax, (maxPanelW - fixedW) / cols));
    }
    out.cellTextWidth = cellMax;
    double headerMax = kGridHeaderMaxWidth;
    if (maxPanelW > 0) {
        headerMax = std::min(headerMax, std::max(80.0, maxPanelW - 2 * contentPadX));
    }
    auto build = [&](double padY, double rowGap, double contentPadY, double pagerMinH) {
        GridLayout g;
        g.cols = cols;
        g.cursorRow = cursorRow;
        g.cellTextWidth = cellMax;
        std::vector<int> colW(static_cast<size_t>(cols), 0);
        std::vector<int> rowH(static_cast<size_t>(rows), 0);
        for (int i = 0; i < n; ++i) {
            const int r = i / cols;
            const int c = i % cols;
            const TextMetrics m =
                measureText(pangoCtx, gridCells[static_cast<size_t>(i)], gridTextFont, cellMax);
            const int cw = static_cast<int>(std::ceil(labelW + 4.0 + m.w + 2 * cellPadX));
            const int ch =
                static_cast<int>(std::ceil(std::max(static_cast<double>(m.h), labelH) + padY * 2));
            colW[static_cast<size_t>(c)] = std::max(colW[static_cast<size_t>(c)], cw);
            rowH[static_cast<size_t>(r)] = std::max(rowH[static_cast<size_t>(r)], ch);
        }
        const TextMetrics headerM =
            gridHeader.empty()
                ? TextMetrics{}
                : measureText(pangoCtx, gridHeader, gridHeaderFont, headerMax, true);
        const double headerH = gridHeader.empty() ? 0.0 : headerM.h + 4.0;
        const double pagerH = hasPager ? std::max(pagerMinH, pagerText.h + 8.0) : 0.0;
        double gridW = 0;
        for (int w : colW) {
            gridW += w;
        }
        gridW += 2.0 * std::max(0, cols - 1);
        double gridH = 0;
        for (int h : rowH) {
            gridH += h;
        }
        gridH += rowGap * std::max(0, rows - 1);
        const double headerW = static_cast<double>(headerM.w);
        const double pagerW = hasPager ? (18 + 8 + pagerText.w + 8 + 18) : 0.0;
        const double contentW = std::max({gridW, headerW, pagerW});
        const double panelW = contentW + 2 * contentPadX;
        const double panelH = 2 * contentPadY + headerH + gridH + pagerH;
        g.panel = {static_cast<double>(kShadowMargin), static_cast<double>(kShadowMargin), panelW,
                   panelH};
        g.logicalW = panelW + 2 * kShadowMargin;
        g.logicalH = panelH + 2 * kShadowMargin;
        double y = g.panel.y + contentPadY;
        if (headerH > 0) {
            g.headerRect = {g.panel.x + contentPadX, y, headerW, static_cast<double>(headerM.h)};
            y += headerH;
        }
        double gy = y;
        for (int r = 0; r < rows; ++r) {
            double gx = g.panel.x + contentPadX;
            for (int c = 0; c < cols; ++c) {
                const int idx = r * cols + c;
                if (idx >= n) {
                    break;
                }
                Rect cellRect{gx, gy, static_cast<double>(colW[static_cast<size_t>(c)]),
                              static_cast<double>(rowH[static_cast<size_t>(r)])};
                g.cells.push_back({idx, static_cast<int>(gridFirst) + idx, cellRect});
                gx += colW[static_cast<size_t>(c)] + 2.0;
            }
            gy += rowH[static_cast<size_t>(r)] + rowGap;
        }
        if (hasPager) {
            const double py = g.panel.y + panelH - contentPadY - pagerH;
            const double right = g.panel.x + panelW - contentPadX;
            const double nextW = 18.0;
            const double prevW = 18.0;
            g.nextRect = {right - nextW, py, nextW, pagerH};
            g.pageRect = {g.nextRect.x - 8.0 - pagerText.w, py, static_cast<double>(pagerText.w),
                          pagerH};
            g.prevRect = {g.pageRect.x - 8.0 - prevW, py, prevW, pagerH};
            g.hasPager = true;
            g.prevEnabled = gridPage > 0;
            g.nextEnabled = gridPage + 1 < gridPages;
        }
        return g;
    };
    GridLayout built = build(5.0, 2.0, 6.0, 26.0);
    if (maxPanelH > 0 && built.logicalH - 2 * kShadowMargin > maxPanelH + 0.5) {
        built = build(2.0, 0.0, 3.0, 20.0);
    }
    return built;
}

bool App::renderGrid() {
    if (!gridVisible) {
        return false;
    }
    const double maxPanelW = availablePanelWidth(gridCursorInfo);
    const double maxPanelH = availablePanelHeight(gridCursorInfo);
    gridLayout = layoutGrid(maxPanelW, maxPanelH);
    double fit = 1.0;
    const double naturalPanelW = std::max(1.0, gridLayout.logicalW - 2 * kShadowMargin);
    const double naturalPanelH = std::max(1.0, gridLayout.logicalH - 2 * kShadowMargin);
    if (maxPanelW > 0) {
        fit = std::min(fit, maxPanelW / naturalPanelW);
    }
    if (maxPanelH > 0) {
        fit = std::min(fit, maxPanelH / naturalPanelH);
    }
    gridFit = clampD(fit, 0.25, 1.0);
    const int w = std::max(1, iceil(gridLayout.logicalW * gridFit));
    const int h = std::max(1, iceil(gridLayout.logicalH * gridFit));
    OverlayPlacement placement;
    if (!computePlacement(false, w, h, gridCursorInfo, false, placement, kShadowMargin * gridFit)) {
        return false;
    }
    if (!placement.tag && gridPlaced && !gridPlacement.tag && gridPlacement.valid &&
        gridPlacement.outputIndex == placement.outputIndex && gridPlacedW == w && gridPlacedH == h) {
        if (std::abs(placement.localX - gridPlacement.localX) <= 2) {
            placement.localX = gridPlacement.localX;
        }
        if (std::abs(placement.localY - gridPlacement.localY) <= 2) {
            placement.localY = gridPlacement.localY;
        }
    }
    gridPlaced = !placement.tag;
    gridPlacedW = w;
    gridPlacedH = h;
    OverlaySurface *surface = ensureSurface(gridSurface, placement, "WowType 候选网格", w, h);
    if (!surface) {
        return false;
    }
    gridPlacement = placement;
    Rect inputRect{gridLayout.panel.x * gridFit, gridLayout.panel.y * gridFit,
                   gridLayout.panel.w * gridFit, gridLayout.panel.h * gridFit};
    auto *self = this;
    const bool ok = surface->draw(w, h, [self](cairo_t *cr) {
        cairo_scale(cr, self->gridFit, self->gridFit);
        self->drawGrid(cr);
    }, &inputRect);
    if (ok && gridAckPending) {
        emitAckGrid(gridSerial);
        gridAckPending = false;
    }
    return ok;
}

void App::drawGrid(cairo_t *cr) {
    const Rect &panel = gridLayout.panel;
    const double r = palette.cornerRadius;
    drawPanelShadow(cr, panel.x, panel.y, panel.w, panel.h, r, palette.panelAlpha);
    fillRoundedRect(cr, panel.x, panel.y, panel.w, panel.h, r, palette.panel);
    cairo_save(cr);
    pathRoundedRect(cr, panel.x + 0.75, panel.y + 0.75, panel.w - 1.5, panel.h - 1.5,
                   std::max(0.0, r - 0.5));
    setSource(cr, palette.border);
    cairo_set_line_width(cr, 1.5);
    cairo_stroke(cr);
    cairo_restore(cr);

    if (!gridHeader.empty()) {
        drawText(cr, gridHeader, gridHeaderFont, palette.text, gridLayout.headerRect.x,
                 gridLayout.headerRect.y, gridLayout.headerRect.w, true);
    }
    const int n = static_cast<int>(gridCells.size());
    for (int i = 0; i < n; ++i) {
        const GridCell &cell = gridLayout.cells[static_cast<size_t>(i)];
        const int row = i / gridLayout.cols;
        drawGridCell(cr, cell, gridCells[static_cast<size_t>(i)],
                     static_cast<uint32_t>(cell.globalIndex) == gridCursor, i == hoverCell,
                     row == gridLayout.cursorRow);
    }
    if (gridLayout.hasPager) {
        drawPager(cr);
    }
    if (menuCell >= 0) {
        drawMenu(cr);
    }
}

void App::drawGridCell(cairo_t *cr, const GridCell &cell, const std::string &text, bool active,
                       bool hovered, bool cursorRow) {
    const Rect &r = cell.rect;
    const double cellRadius = std::min(9.0, std::max(4.0, palette.cornerRadius * 0.75));
    if (active) {
        fillRoundedRect(cr, r.x, r.y, r.w, r.h, cellRadius, palette.highlight);
    } else if (hovered) {
        fillRoundedRect(cr, r.x, r.y, r.w, r.h, cellRadius,
                        Color{palette.accent.r, palette.accent.g, palette.accent.b,
                              palette.panel.r > 0.5 ? 0.10 : 0.18});
    }
    const TextMetrics tm = measureText(pangoCtx, text, gridTextFont, gridLayout.cellTextWidth);
    const int labelW = measureText(pangoCtx, "1", gridLabelFont).w;
    const Color textColor = active ? palette.highlightText : palette.text;
    const Color labelColor = active ? palette.highlightText : palette.comment;
    if (cursorRow) {
        const std::string label = std::to_string(cell.localIndex % gridLayout.cols + 1);
        const TextMetrics lm = measureText(pangoCtx, label, gridLabelFont);
        drawText(cr, label, gridLabelFont, labelColor, r.x + 8,
                 r.y + (r.h - lm.h) / 2.0);
    }
    drawText(cr, text, gridTextFont, textColor, r.x + 8 + labelW + 4,
             r.y + (r.h - tm.h) / 2.0, gridLayout.cellTextWidth);
}

void App::drawPager(cairo_t *cr) {
    const Rect &prev = gridLayout.prevRect;
    const Rect &next = gridLayout.nextRect;
    const Rect &page = gridLayout.pageRect;
    const Color normal{127.0 / 255.0, 127.0 / 255.0, 127.0 / 255.0, 0.95};
    const double navRadius = std::min(6.0, palette.cornerRadius);
    if (hoverPager == -1 && gridLayout.prevEnabled) {
        fillRoundedRect(cr, prev.x, prev.y, prev.w, prev.h, navRadius,
                        Color{palette.accent.r, palette.accent.g, palette.accent.b, 0.16});
    } else if (hoverPager == 1 && gridLayout.nextEnabled) {
        fillRoundedRect(cr, next.x, next.y, next.w, next.h, navRadius,
                        Color{palette.accent.r, palette.accent.g, palette.accent.b, 0.16});
    }
    const double prevTextW = measureText(pangoCtx, "‹", gridPagerFont).w;
    const double nextTextW = measureText(pangoCtx, "›", gridPagerFont).w;
    drawText(cr, "‹", gridPagerFont, Color{normal.r, normal.g, normal.b, gridLayout.prevEnabled ? 0.95 : 0.35},
             prev.x + (prev.w - prevTextW) / 2.0, prev.y + (prev.h - measureText(pangoCtx, "‹", gridPagerFont).h) / 2.0);
    drawText(cr, "›", gridPagerFont, Color{normal.r, normal.g, normal.b, gridLayout.nextEnabled ? 0.95 : 0.35},
             next.x + (next.w - nextTextW) / 2.0, next.y + (next.h - measureText(pangoCtx, "›", gridPagerFont).h) / 2.0);
    const std::string pageText = std::to_string(gridPage + 1) + "/" + std::to_string(std::max(1u, gridPages));
    const TextMetrics pm = measureText(pangoCtx, pageText, gridPagerFont);
    drawText(cr, pageText, gridPagerFont, Color{normal.r, normal.g, normal.b, 0.9}, page.x,
             page.y + (page.h - pm.h) / 2.0);
}

void App::drawMenu(cairo_t *cr) {
    // 菜单大小/位置在 layoutGrid 之后根据内容计算；每次绘制重新算一次，绑定到 menuItemRect。
    if (menuCell < 0) {
        return;
    }
    const std::string item = "忘掉这个词";
    const std::string hint = "Ctrl+Delete";
    const TextMetrics im = measureText(pangoCtx, item, menuFont);
    const TextMetrics hm = measureText(pangoCtx, hint, menuHintFont);
    const double padX = 10, padY = 7;
    const double gap = 18;
    const double w = im.w + gap + hm.w + padX * 2;
    const double h = std::max(im.h, hm.h) + padY * 2;
    double x = clampD(menuAnchorX, gridLayout.panel.x + 4, gridLayout.panel.x + gridLayout.panel.w - w - 4);
    double y = clampD(menuAnchorY, gridLayout.panel.y + 4, gridLayout.panel.y + gridLayout.panel.h - h - 4);
    menuItemRect = {x, y, w, h};
    const double mr = std::min(10.0, palette.cornerRadius);
    drawPanelShadow(cr, x, y, w, h, mr, palette.panelAlpha);
    fillRoundedRect(cr, x, y, w, h, mr, palette.panel);
    pathRoundedRect(cr, x + 0.75, y + 0.75, w - 1.5, h - 1.5, std::max(0.0, mr - 0.5));
    setSource(cr, palette.border);
    cairo_set_line_width(cr, 1.5);
    cairo_stroke(cr);
    drawText(cr, item, menuFont, palette.text, x + padX, y + (h - im.h) / 2.0);
    drawText(cr, hint, menuHintFont, palette.comment, x + padX + im.w + gap, y + (h - hm.h) / 2.0);
}

void App::onConfigured(OverlaySurface *surface) {
    if (surface == voiceSurface.get() && voiceVisible) {
        renderVoice();
    } else if (surface == gridSurface.get() && gridVisible) {
        renderGrid();
    } else if (surface == caretSurface.get() && voiceVisible && caretProgress > 0.001) {
        renderCaret();
    }
}

void App::onScaleChanged() {
    if (voiceVisible) {
        renderVoice();
    }
    if (gridVisible) {
        renderGrid();
    }
    if (voiceVisible && caretProgress > 0.001) {
        renderCaret();
    }
}

void App::updateGridHover() {
    if (!gridVisible || !pointerKnown) {
        hoverCell = -1;
        hoverPager = 0;
        return;
    }
    const double lx = pointerX / std::max(0.01, gridFit);
    const double ly = pointerY / std::max(0.01, gridFit);
    int newCell = -1;
    for (const auto &cell : gridLayout.cells) {
        if (cell.rect.contains(lx, ly)) {
            newCell = cell.localIndex;
            break;
        }
    }
    int newPager = 0;
    if (gridLayout.hasPager) {
        if (gridLayout.prevRect.contains(lx, ly)) {
            newPager = -1;
        } else if (gridLayout.nextRect.contains(lx, ly)) {
            newPager = 1;
        }
    }
    if (newCell != hoverCell || newPager != hoverPager) {
        hoverCell = newCell;
        hoverPager = newPager;
        renderGrid();
    }
}

void App::onPointerEnter(wl_surface *surface, double x, double y) {
    pointerSurface = surface;
    if (gridSurface && surface == gridSurface->surface) {
        pointerKnown = true;
        pointerX = x;
        pointerY = y;
        updateGridHover();
    }
}

void App::onPointerMotion(wl_surface *surface, double x, double y) {
    if (surface) {
        pointerSurface = surface;
    }
    if (gridSurface && pointerSurface == gridSurface->surface) {
        pointerKnown = true;
        pointerX = x;
        pointerY = y;
        updateGridHover();
    }
}

void App::onPointerLeave(wl_surface *surface) {
    if (pointerSurface == surface) {
        pointerSurface = nullptr;
    }
    if (gridSurface && surface == gridSurface->surface) {
        pointerKnown = false;
        hoverCell = -1;
        hoverPager = 0;
        if (menuCell >= 0) {
            menuCell = -1;
            menuItemRect = {};
        }
        if (gridVisible) {
            renderGrid();
        }
    }
}

void App::clearPointerState() {
    pointerSurface = nullptr;
    pointerKnown = false;
    pressedButton = 0;
    pressedSurface = nullptr;
    touchId = -1;
    touchSurface = nullptr;
    hoverCell = -1;
    hoverPager = 0;
    if (menuCell >= 0) {
        menuCell = -1;
        menuItemRect = {};
        if (gridVisible) {
            renderGrid();
        }
    }
}

void App::closeMenu() {
    if (menuCell >= 0) {
        menuCell = -1;
        menuItemRect = {};
        if (gridVisible) {
            renderGrid();
        }
    }
}

void App::openMenu(int localIndex, double anchorX, double anchorY) {
    menuCell = localIndex;
    menuAnchorX = anchorX;
    menuAnchorY = anchorY;
    renderGrid();
    // 第一次绘制时 menuItemRect 才算出来；这里已经画好在同一帧，命中检测用它即可。
}

void App::onPointerButton(uint32_t button, bool down) {
    if (!gridSurface) {
        return;
    }
    if (down) {
        if (gridVisible && pointerSurface == gridSurface->surface &&
            (button == 0x110 || button == 0x111)) {
            pressedButton = button;
            pressedSurface = pointerSurface;
        }
        return;
    }
    if (!gridVisible || pressedButton != button || pressedSurface != gridSurface->surface) {
        return;
    }
    pressedButton = 0;
    pressedSurface = nullptr;
    if (pointerSurface == gridSurface->surface) {
        handleGridClick(pointerX, pointerY, button);
    }
}

void App::onTouchDown(int32_t id, wl_surface *surface, double x, double y) {
    if (!gridSurface || surface != gridSurface->surface || !gridVisible) {
        return;
    }
    touchId = id;
    touchSurface = surface;
    touchX = x;
    touchY = y;
    pointerSurface = surface;
    pointerKnown = true;
    pointerX = x;
    pointerY = y;
    updateGridHover();
}

void App::onTouchUp(int32_t id) {
    if (id != touchId) {
        return;
    }
    const bool click = touchSurface && gridSurface && touchSurface == gridSurface->surface &&
                       gridVisible;
    const double x = touchX, y = touchY;
    touchId = -1;
    touchSurface = nullptr;
    if (click) {
        handleGridClick(x, y, 0x110);
    }
}

void App::onTouchMotion(int32_t id, wl_surface *surface, double x, double y) {
    if (id != touchId) {
        return;
    }
    if (surface && touchSurface && surface != touchSurface) {
        return;
    }
    touchX = x;
    touchY = y;
    if (touchSurface == gridSurface->surface) {
        pointerX = x;
        pointerY = y;
        updateGridHover();
    }
}

void App::onTouchCancel() {
    touchId = -1;
    touchSurface = nullptr;
}

void App::onAxis(double value) {
    if (!gridVisible || !gridSurface || pointerSurface != gridSurface->surface) {
        return;
    }
    const int64_t now = monotonicMs();
    axisAccum += value;
    if (std::abs(axisAccum) < 1.0 || now - lastGridWheelMs < 120) {
        return;
    }
    const int32_t delta = axisAccum > 0 ? 1 : -1;
    axisAccum = 0;
    lastGridWheelMs = now;
    if (delta > 0 && gridLayout.nextEnabled && gridLayout.hasPager) {
        emitGridAction("Page", g_variant_new("(ui)", gridSerial, 1));
    } else if (delta < 0 && gridLayout.prevEnabled && gridLayout.hasPager) {
        emitGridAction("Page", g_variant_new("(ui)", gridSerial, -1));
    }
}

void App::onAxisStop() { axisAccum = 0; }

void App::handleGridClick(double x, double y, uint32_t button) {
    if (!gridVisible) {
        return;
    }
    x /= std::max(0.01, gridFit);
    y /= std::max(0.01, gridFit);
    if (menuCell >= 0) {
        if (button == 0x110 && menuItemRect.contains(x, y)) {
            const int local = menuCell;
            const uint32_t index = gridFirst + static_cast<uint32_t>(local);
            menuCell = -1;
            emitGridAction("Forget", g_variant_new("(uu)", gridSerial, index));
            renderGrid();
        } else if (button == 0x110 || button == 0x111) {
            closeMenu();
        }
        return;
    }
    if (button == 0x110) { // BTN_LEFT
        if (gridLayout.hasPager) {
            if (gridLayout.prevRect.contains(x, y) && gridLayout.prevEnabled) {
                emitGridAction("Page", g_variant_new("(ui)", gridSerial, -1));
                return;
            }
            if (gridLayout.nextRect.contains(x, y) && gridLayout.nextEnabled) {
                emitGridAction("Page", g_variant_new("(ui)", gridSerial, 1));
                return;
            }
        }
        for (const auto &cell : gridLayout.cells) {
            if (cell.rect.contains(x, y)) {
                const uint32_t index = static_cast<uint32_t>(cell.globalIndex);
                emitGridAction("Select", g_variant_new("(uu)", gridSerial, index));
                return;
            }
        }
    } else if (button == 0x111) { // BTN_RIGHT
        for (const auto &cell : gridLayout.cells) {
            if (cell.rect.contains(x, y)) {
                const bool forgettable = cell.localIndex < static_cast<int>(gridForgettable.size()) &&
                                         gridForgettable[static_cast<size_t>(cell.localIndex)] != 0;
                if (forgettable) {
                    openMenu(cell.localIndex, x, y);
                } else {
                    closeMenu();
                }
                return;
            }
        }
        closeMenu();
    }
}

bool App::onWaylandReadable() {
    while (wl_display_prepare_read(display) != 0) {
        if (wl_display_dispatch_pending(display) < 0) {
            quit();
            return false;
        }
    }
    if (wl_display_flush(display) < 0 && errno != EAGAIN) {
        wl_display_cancel_read(display);
        quit();
        return false;
    }
    if (wl_display_read_events(display) < 0) {
        quit();
        return false;
    }
    if (wl_display_dispatch_pending(display) < 0) {
        quit();
        return false;
    }
    if (voiceSurface && voiceSurface->takeRedrawPending() && voiceVisible) {
        renderVoice();
    }
    if (gridSurface && gridSurface->takeRedrawPending() && gridVisible) {
        renderGrid();
    }
    if (caretSurface && caretSurface->takeRedrawPending() && voiceVisible && caretProgress > 0.001) {
        renderCaret();
    }
    wl_display_flush(display);
    return true;
}

void App::run() {
    if (!loop) {
        loop = g_main_loop_new(g_main_context_get_thread_default(), FALSE);
    }
    if (nameLost || quitRequested || !display) {
        return;
    }
    const int fd = wl_display_get_fd(display);
    GSource *source = g_unix_fd_source_new(
        fd, static_cast<GIOCondition>(G_IO_IN | G_IO_HUP | G_IO_ERR));
    using FdFunc = gboolean (*)(gint, GIOCondition, gpointer);
    FdFunc fdFunc = [](gint, GIOCondition cond, gpointer data) -> gboolean {
        auto *app = static_cast<App *>(data);
        if (cond & (G_IO_HUP | G_IO_ERR)) {
            app->waylandSourceId = 0;
            app->quit();
            return G_SOURCE_REMOVE;
        }
        if (!app->onWaylandReadable()) {
            app->waylandSourceId = 0;
            return G_SOURCE_REMOVE;
        }
        return G_SOURCE_CONTINUE;
    };
    g_source_set_callback(source, reinterpret_cast<GSourceFunc>(fdFunc), this, nullptr);
    waylandSourceId = g_source_attach(source, g_main_context_get_thread_default());
    g_source_unref(source);
    g_main_loop_run(loop);
}

void App::quit() {
    quitRequested = true;
    if (loop) {
        g_main_loop_quit(loop);
    }
}

} // namespace

namespace wowtype {

class TreelandOverlay::Impl {
public:
    explicit Impl(bool voice, bool grid) : enableVoice_(voice), enableGrid_(grid) {}
    ~Impl() { stop(); }

    void start() {
        std::lock_guard lock(mutex_);
        if (thread_.joinable() || stopRequested_) {
            return;
        }
        thread_ = std::thread([this] { worker(); });
    }

    void stop() {
        {
            std::lock_guard lock(mutex_);
            stopRequested_ = true;
            if (context_ && app_) {
                g_main_context_invoke_full(
                    context_, G_PRIORITY_HIGH,
                    [](gpointer data) -> gboolean {
                        static_cast<App *>(data)->quit();
                        return G_SOURCE_REMOVE;
                    },
                    app_, nullptr);
            }
        }
        cv_.notify_all();
        if (thread_.joinable()) {
            thread_.join();
        }
    }

private:
    static std::chrono::seconds retryDelay(int failures) {
        const int shift = std::clamp(failures - 1, 0, 5);
        return std::chrono::seconds(std::min(60, 2 << shift));
    }

    void worker() {
        int failures = 0;
        std::string lastLogged;
        int64_t lastLoggedMs = 0;
        while (true) {
            {
                std::lock_guard lock(mutex_);
                if (stopRequested_) {
                    return;
                }
            }
            GMainContext *ctx = g_main_context_new();
            g_main_context_push_thread_default(ctx);
            bool retry = true;
            {
                auto app = std::make_unique<App>(enableVoice_, enableGrid_);
                {
                    std::lock_guard lock(mutex_);
                    if (stopRequested_) {
                        retry = false;
                    } else {
                        context_ = g_main_context_ref(ctx);
                        app_ = app.get();
                    }
                }
                if (retry) {
                    std::string error;
                    if (app->initWayland(error) && app->initDbus(error)) {
                        failures = 0;
                        lastLogged.clear();
                        lastLoggedMs = 0;
                        app->run();
                    } else {
                        ++failures;
                        const int64_t now = monotonicMs();
                        const std::string message =
                            error.empty() ? std::string("initialization failed") : error;
                        if (message != lastLogged || now - lastLoggedMs >= 5 * 60 * 1000) {
                            std::fprintf(stderr, "wowtype-treeland: %s\n", message.c_str());
                            lastLogged = message;
                            lastLoggedMs = now;
                        }
                    }
                    {
                        std::lock_guard lock(mutex_);
                        app_ = nullptr;
                        if (context_) {
                            g_main_context_unref(context_);
                            context_ = nullptr;
                        }
                        if (stopRequested_) {
                            retry = false;
                        }
                    }
                }
            }
            g_main_context_pop_thread_default(ctx);
            g_main_context_unref(ctx);
            if (!retry) {
                return;
            }
            std::unique_lock lock(mutex_);
            if (cv_.wait_for(lock, retryDelay(failures > 0 ? failures : 1),
                             [this] { return stopRequested_; })) {
                return;
            }
        }
    }

    bool enableVoice_ = true;
    bool enableGrid_ = true;
    std::thread thread_;
    std::mutex mutex_;
    std::condition_variable cv_;
    bool stopRequested_ = false;
    GMainContext *context_ = nullptr;
    App *app_ = nullptr;
};

TreelandOverlay::TreelandOverlay(bool enableVoice, bool enableGrid)
    : impl_(std::make_unique<Impl>(enableVoice, enableGrid)) {}
TreelandOverlay::~TreelandOverlay() = default;
void TreelandOverlay::start() { impl_->start(); }
void TreelandOverlay::stop() { impl_->stop(); }

} // namespace wowtype
