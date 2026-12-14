#include "design.h"

#include <algorithm>
#include <limits>

// GdiplusTypes.h 里用不带 std:: 的 min/max（NOMINMAX 下需要这两个名字可见）
using std::max;
using std::min;
#include <gdiplus.h>
#pragma comment(lib, "gdiplus.lib")

namespace {
Gdiplus::Color gcolor(uint32_t rgb, int a = 255) {
    return Gdiplus::Color(static_cast<BYTE>(a), static_cast<BYTE>((rgb >> 16) & 0xFF),
                          static_cast<BYTE>((rgb >> 8) & 0xFF), static_cast<BYTE>(rgb & 0xFF));
}
Gdiplus::Graphics *asGraphics(void *g) { return static_cast<Gdiplus::Graphics *>(g); }
// 圆角矩形路径
void addRoundRect(Gdiplus::GraphicsPath &path, const RECT &r, int radius) {
    const int rad = std::max(1, radius);
    const int L = r.left, T = r.top, R = r.right, B = r.bottom;
    path.AddArc(L, T, rad * 2, rad * 2, 180, 90);
    path.AddArc(R - rad * 2, T, rad * 2, rad * 2, 270, 90);
    path.AddArc(R - rad * 2, B - rad * 2, rad * 2, rad * 2, 0, 90);
    path.AddArc(L, B - rad * 2, rad * 2, rad * 2, 90, 90);
    path.CloseFigure();
}
} // namespace
#include <cmath>
#include <initializer_list>
#include <utility>
#include <vector>

namespace wowtype::design {

COLORREF ref(uint32_t rgb) { return RGB((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF); }

uint32_t blend(uint32_t over, uint32_t under, double alpha) {
    auto ch = [&](int shift) {
        double a = ((over >> shift) & 0xFF);
        double b = ((under >> shift) & 0xFF);
        return static_cast<uint32_t>(std::lround(a * alpha + b * (1.0 - alpha)));
    };
    return (ch(16) << 16) | (ch(8) << 8) | ch(0);
}

namespace {
ULONG_PTR g_gdiplusToken = 0;
void ensureGdiplus() {
    if (!g_gdiplusToken) {
        Gdiplus::GdiplusStartupInput in;
        Gdiplus::GdiplusStartup(&g_gdiplusToken, &in, nullptr);
    }
}
} // namespace

Painter::Painter(HDC dc, const Palette &palette, HFONT font, HFONT fontBold, HFONT fontTitle, int scale,
                 HFONT fontSideTitle)
    : dc_(dc), p_(palette), font_(font), fontBold_(fontBold), fontTitle_(fontTitle), s_(scale),
      fontSideTitle_(fontSideTitle) {
    ensureGdiplus();
    auto *g = new Gdiplus::Graphics(dc);
    g->SetSmoothingMode(Gdiplus::SmoothingModeAntiAlias);
    g->SetPixelOffsetMode(Gdiplus::PixelOffsetModeHalf);
    g_ = g;
}

Painter::~Painter() {
    delete asGraphics(g_);
    g_ = nullptr;
}

void Painter::flushText() {
    if (g_) {
        asGraphics(g_)->Flush();
    }
    for (const auto &op : textOps_) {
        int saved = 0;
        if (op.clip.right > op.clip.left && op.clip.bottom > op.clip.top) {
            saved = SaveDC(dc_);
            IntersectClipRect(dc_, op.clip.left, op.clip.top, op.clip.right, op.clip.bottom);
        }
        HFONT old = reinterpret_cast<HFONT>(SelectObject(dc_, op.font));
        SetTextColor(dc_, ref(op.color));
        SetBkMode(dc_, TRANSPARENT);
        RECT r = op.r;
        DrawTextW(dc_, op.s.c_str(), -1, &r, op.flags);
        SelectObject(dc_, old);
        if (saved) {
            RestoreDC(dc_, saved);
        }
    }
    textOps_.clear();
}

void Painter::setClip(const RECT &r) {
    clip_ = r;
    asGraphics(g_)->SetClip(Gdiplus::Rect(r.left, r.top, r.right - r.left, r.bottom - r.top));
}

void Painter::resetClip() {
    clip_ = RECT{};
    asGraphics(g_)->ResetClip();
}

void Painter::addHotspot(WidgetKind kind, const RECT &r, int page, const std::string &key, int index) {
    hotspots_.push_back(Hotspot{kind, r, page, key, L"", index, {}});
}

void Palette::fromAccent(bool isDark, uint32_t color, uint32_t strong, uint32_t light) {
    dark = isDark;
    accentColor = color;
    accentStrong = strong;
    accentText = isDark ? light : strong;
    if (isDark) {
        content = 0x1D201F;
        card = 0x282C2A;
        cardBorder = 0x3B4144;
        textColor = 0xFFFFFF;
        secondary = 0xA3ACA8;
    } else {
        content = 0xF5F7F6;
        card = 0xFFFFFF;
        cardBorder = 0xE6EAE8;
        textColor = 0x000000;
        secondary = 0x6E7672;
    }
}

void Painter::roundedRect(const RECT &r, int radius, uint32_t fill, uint32_t border, int borderWidth) {
    if (r.right <= r.left || r.bottom <= r.top) {
        return;
    }
    auto *g = asGraphics(g_);
    Gdiplus::GraphicsPath path;
    addRoundRect(path, r, radius);
    Gdiplus::SolidBrush brush(gcolor(fill));
    g->FillPath(&brush, &path);
    if (border) {
        Gdiplus::Pen pen(gcolor(border), static_cast<Gdiplus::REAL>(borderWidth));
        g->DrawPath(&pen, &path);
    }
}

void Painter::fillEllipse(const RECT &r, uint32_t color) {
    auto *g = asGraphics(g_);
    Gdiplus::SolidBrush brush(gcolor(color));
    g->FillEllipse(&brush, static_cast<INT>(r.left), static_cast<INT>(r.top), static_cast<INT>(r.right - r.left),
                   static_cast<INT>(r.bottom - r.top));
}

void Painter::strokeEllipse(const RECT &r, uint32_t color, int width) {
    auto *g = asGraphics(g_);
    Gdiplus::Pen pen(gcolor(color), static_cast<Gdiplus::REAL>(width));
    g->DrawEllipse(&pen, static_cast<INT>(r.left), static_cast<INT>(r.top), static_cast<INT>(r.right - r.left),
                   static_cast<INT>(r.bottom - r.top));
}

void Painter::text(const RECT &r, const std::wstring &s, HFONT font, uint32_t color, UINT flags) {
    textOps_.push_back(TextOp{r, s, font, color, flags, clip_});
}

void Painter::line(const RECT &r, uint32_t color) {
    if (r.right <= r.left || r.bottom <= r.top) {
        return;
    }
    auto *g = asGraphics(g_);
    Gdiplus::SolidBrush brush(gcolor(color));
    g->FillRectangle(&brush, static_cast<INT>(r.left), static_cast<INT>(r.top), static_cast<INT>(r.right - r.left),
                     static_cast<INT>(r.bottom - r.top));
}

// 线性图标：都在 24×24 的格子里画，按图标区的实际大小缩放（用 GDI+ 抗锯齿）
void drawNavIcon(void *gv, NavIcon icon, const RECT &r, uint32_t color, int scale) {
    auto *g = asGraphics(gv);
    if (!g) {
        return;
    }
    const double u = std::min(r.right - r.left, r.bottom - r.top) / 24.0;
    const double bx = (r.left + r.right) / 2.0 - 12 * u;
    const double by = (r.top + r.bottom) / 2.0 - 12 * u;
    auto X = [&](double v) { return static_cast<Gdiplus::REAL>(bx + v * u); };
    auto Y = [&](double v) { return static_cast<Gdiplus::REAL>(by + v * u); };
    Gdiplus::Pen pen(gcolor(color), static_cast<Gdiplus::REAL>(std::max(1.0, 1.6 * u)));
    pen.SetStartCap(Gdiplus::LineCapRound);
    pen.SetEndCap(Gdiplus::LineCapRound);
    auto line = [&](double x1, double y1, double x2, double y2) { g->DrawLine(&pen, X(x1), Y(y1), X(x2), Y(y2)); };
    auto poly = [&](std::initializer_list<std::pair<double, double>> pts) {
        std::vector<Gdiplus::PointF> p;
        for (auto &pt : pts) {
            p.push_back(Gdiplus::PointF(X(pt.first), Y(pt.second)));
        }
        g->DrawLines(&pen, p.data(), static_cast<INT>(p.size()));
    };
    auto dot = [&](double cx, double cy, double radius) {
        Gdiplus::SolidBrush b(gcolor(color));
        g->FillEllipse(&b, X(cx - radius), Y(cy - radius), static_cast<Gdiplus::REAL>(2 * radius * u),
                       static_cast<Gdiplus::REAL>(2 * radius * u));
    };
    auto ring = [&](double x1, double y1, double x2, double y2) {
        g->DrawEllipse(&pen, X(x1), Y(y1), static_cast<Gdiplus::REAL>((x2 - x1) * u),
                       static_cast<Gdiplus::REAL>((y2 - y1) * u));
    };
    auto box = [&](double x1, double y1, double x2, double y2) {
        g->DrawRectangle(&pen, X(x1), Y(y1), static_cast<Gdiplus::REAL>((x2 - x1) * u),
                         static_cast<Gdiplus::REAL>((y2 - y1) * u));
    };
    auto roundbox = [&](double x1, double y1, double x2, double y2, double rad) {
        Gdiplus::GraphicsPath p;
        RECT rr{X(x1), Y(y1), X(x2), Y(y2)};
        addRoundRect(p, rr, static_cast<int>(rad * u));
        g->DrawPath(&pen, &p);
    };
    switch (icon) {
    case NavIcon::Gear: { // 三条滑杆
        line(3, 6, 21, 6); line(3, 12, 21, 12); line(3, 18, 21, 18);
        dot(8, 6, 2.2); dot(16, 12, 2.2); dot(10, 18, 2.2);
        break;
    }
    case NavIcon::Keyboard: {
        roundbox(2, 6, 22, 18, 4);
        for (double x = 5; x <= 19; x += 3.5) {
            line(x, 9, x, 9.01);
        }
        line(6, 15, 18, 15);
        break;
    }
    case NavIcon::Smiley: {
        ring(3, 3, 21, 21);
        dot(9, 10, 1.2); dot(15, 10, 1.2);
        poly({{8, 14.5}, {10, 16.5}, {14, 16.5}, {16, 14.5}});
        break;
    }
    case NavIcon::Mic: {
        roundbox(9, 3, 15, 14, 3);
        line(12, 14, 12, 18.5); line(8, 18.5, 16, 18.5);
        poly({{7, 11}, {7, 14}, {12, 16}, {17, 14}, {17, 11}});
        break;
    }
    case NavIcon::Book: {
        line(5, 4, 5, 20); line(5, 4, 19, 4); line(5, 20, 19, 20); line(19, 4, 19, 20);
        line(10, 4, 10, 20);
        line(12, 9, 17, 9); line(12, 13, 17, 13);
        break;
    }
    case NavIcon::ArrowUp: {
        line(12, 20, 12, 5);
        poly({{6, 11}, {12, 5}, {18, 11}});
        break;
    }
    case NavIcon::Circle: {
        ring(5, 5, 19, 19);
        break;
    }
    case NavIcon::Wave: {
        poly({{3, 10}, {7, 8}, {11, 10}, {15, 12}, {19, 10}, {21, 9}});
        poly({{3, 16}, {7, 14}, {11, 16}, {15, 18}, {19, 16}, {21, 15}});
        break;
    }
    case NavIcon::Punct: {
        ring(8, 10, 16, 18);
        break;
    }
    case NavIcon::Swap: {
        line(4, 9, 19, 9); poly({{15, 5}, {19, 9}, {15, 13}});
        line(20, 15, 5, 15); poly({{9, 11}, {5, 15}, {9, 19}});
        break;
    }
    case NavIcon::Translate: {
        ring(3, 4, 21, 20);
        line(3, 12, 21, 12);
        poly({{12, 4}, {9, 12}, {12, 20}, {15, 12}, {12, 4}});
        break;
    }
    case NavIcon::Chart: {
        line(4, 20, 4, 5);
        box(8, 11, 12, 20); box(13, 7, 17, 20); box(18, 13, 21, 20);
        break;
    }
    }
}

void Painter::sidebar(const RECT &rect, const std::vector<NavItem> &items, int selected, const RECT &logoRect,
                      const std::wstring &title, const std::wstring &subtitle, int navScroll) {
    // 底色：竖直线性渐变（强调色叠在内容底色上，上深下浅），用 GDI+ 抗锯齿画
    {
        Gdiplus::LinearGradientBrush brush(
            Gdiplus::Rect(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top),
            gcolor(blend(p_.accentColor, p_.content, p_.dark ? 0.22 : 0.16)),
            gcolor(blend(p_.accentColor, p_.content, 0.02)), Gdiplus::LinearGradientModeVertical);
        asGraphics(g_)->FillRectangle(&brush, static_cast<INT>(rect.left), static_cast<INT>(rect.top),
                                      static_cast<INT>(rect.right - rect.left),
                                      static_cast<INT>(rect.bottom - rect.top));
    }
    // 右侧分隔线
    RECT sep{rect.right - 1, rect.top, rect.right, rect.bottom};
    line(sep, p_.dark ? p_.cardBorder : blend(p_.accentColor, p_.content, 0.25));

    // logo：绿色圆 + 白色 W
    {
        RECT r = logoRect;
        int diameter = std::min(r.right - r.left, r.bottom - r.top);
        int cx = (r.left + r.right) / 2;
        int cy = (r.top + r.bottom) / 2;
        RECT circle{cx - diameter / 2, cy - diameter / 2, cx + diameter / 2, cy + diameter / 2};
        fillEllipse(circle, p_.accentColor);
        text(circle, L"W", fontTitle_, 0xFFFFFF, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
    // 标题「WowType」：单独的字号，垂直居中在 logo 高度里，宽度留够；不再显示「设置」
    HFONT titleFont = fontSideTitle_ ? fontSideTitle_ : fontBold_;
    RECT titleRect{logoRect.right + px(10), logoRect.top, rect.right - px(8), logoRect.bottom};
    text(titleRect, title, titleFont, p_.textColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    (void)subtitle;

    // 导航项（窗口矮时可上下滚，滚的时候裁掉标题上面的部分）
    const int navTop = logoRect.bottom + px(18);
    int itemTop = navTop - navScroll;
    int itemH = px(40);
    int itemGap = px(4);
    int mx = rect.left + px(12);
    int mw = (rect.right - rect.left) - px(24);
    setClip(RECT{rect.left, navTop, rect.right, rect.bottom});
    for (std::size_t i = 0; i < items.size(); ++i) {
        RECT item{mx, itemTop + static_cast<int>(i) * (itemH + itemGap), mx + mw,
                  itemTop + static_cast<int>(i) * (itemH + itemGap) + itemH};
        bool active = static_cast<int>(i) == selected;
        if (active) {
            roundedRect(item, px(9), p_.accentStrong);
        } else if (hoverKind_ == WidgetKind::Nav && hoverPage_ == static_cast<int>(i)) {
            // 悬停：强调色淡淡一层
            roundedRect(item, px(9), blend(p_.accentColor, p_.content, p_.dark ? 0.22 : 0.14));
        }
        uint32_t fg = active ? 0xFFFFFF : p_.textColor;
        RECT icon{item.left + px(12), item.top + px(10), item.left + px(36), item.bottom - px(10)};
        drawNavIcon(g_, items[i].icon, icon, fg, s_);
        RECT label{item.left + px(44), item.top, item.right - px(10), item.bottom};
        text(label, items[i].label, fontBold_, fg, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        hotspots_.push_back({WidgetKind::Nav, item, static_cast<int>(i), "", items[i].label, -1, {}});
    }
    resetClip();
}

void Painter::pageTitle(const RECT &r, const std::wstring &title) { text(r, title, fontTitle_, p_.textColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE); }

void Painter::section(const RECT &cardRect, const Section &section) {
    // 分组标题：13pt 粗，颜色 heading（在卡片上方）
    RECT head{cardRect.left, cardRect.top - px(26), cardRect.right, cardRect.top - px(4)};
    text(head, section.title, fontBold_, p_.headingColor(), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    // 卡片
    roundedRect(cardRect, px(12), p_.card, p_.cardBorder, 1);
}

static int rowRightWidth(const Row &r, const Painter &p) {
    switch (r.type) {
    case Row::Type::Toggle: return p.px(44);
    case Row::Type::Radio: return p.px(24);
    case Row::Type::Picker: return p.px(170);
    case Row::Type::Stepper: return p.px(90);
    case Row::Type::Text: return p.px(180);
    case Row::Type::Action: return r.buttonText.empty() ? 0 : p.px(90);
    default: return 0;
    }
}

int Painter::measureRow(const Row &r, int cardWidth) {
    if (r.type == Row::Type::Divider) {
        return 1;
    }
    const int rightW = rowRightWidth(r, *this);
    int labelW = cardWidth - px(28) - rightW - px(12);
    if (labelW < px(60)) {
        labelW = px(60);
    }
    int textH = r.title.empty() ? 0 : px(22); // 标题一行（没有标题就不占）
    if (!r.subtitle.empty()) {
        RECT rc{0, 0, labelW, 0};
        HFONT old = reinterpret_cast<HFONT>(SelectObject(dc_, font_));
        DrawTextW(dc_, r.subtitle.c_str(), -1, &rc, DT_LEFT | DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX);
        SelectObject(dc_, old);
        textH += (rc.bottom - rc.top) + px(2);
    }
    return std::max(px(46), textH + px(10) + px(10));
}

int Painter::row(const RECT &card, int y, int width, const Row &r, int *hoverIndex) {
    (void)hoverIndex;
    int left = card.left;
    int right = left + width;
    int labelH = px(22);
    int h = measureRow(r, width);

    // 计算右侧控件区
    const int rightW = rowRightWidth(r, *this);
    int labelRight = right - px(14) - rightW - px(12);

    // 文本（标题 + 副标题，副标题可换行）
    RECT label{left + px(14), y + px(9), labelRight, y + h - px(9)};
    uint32_t titleColor = r.dim ? p_.secondary : p_.textColor;
    if (!r.subtitle.empty()) {
        int subTop = label.top;
        if (!r.title.empty()) {
            RECT titleRect{label.left, label.top, label.right, label.top + labelH};
            text(titleRect, r.title, font_, titleColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            subTop = label.top + labelH;
        }
        RECT subRect{label.left, subTop, label.right, label.bottom};
        text(subRect, r.subtitle, font_, p_.secondary, DT_LEFT | DT_TOP | DT_WORDBREAK | DT_END_ELLIPSIS);
    } else {
        text(label, r.title, font_, titleColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    }

    int cy = y + h / 2;
    switch (r.type) {
    case Row::Type::Toggle: {
        int w = px(40), ht = px(22);
        RECT sw{right - px(14) - w, cy - ht / 2, right - px(14), cy + ht / 2};
        roundedRect(sw, ht / 2, r.on ? p_.accentStrong : blend(p_.textColor, p_.card, 0.70), 0);
        int knob = ht - px(4);
        RECT k{r.on ? sw.right - knob - px(2) : sw.left + px(2), cy - knob / 2,
               r.on ? sw.right - px(2) : sw.left + knob + px(2), cy + knob / 2};
        fillEllipse(k, 0xFFFFFF);
        strokeEllipse(k, r.on ? p_.accentStrong : 0xC8CDC9, 1);
        hotspots_.push_back({WidgetKind::Toggle, sw, -1, r.key, L"", -1, {}});
        break;
    }
    case Row::Type::Radio: {
        int d = px(20);
        RECT circle{right - px(14) - d, cy - d / 2, right - px(14), cy + d / 2};
        fillEllipse(circle, r.selected ? p_.accentStrong : p_.card);
        strokeEllipse(circle, r.selected ? p_.accentStrong : p_.secondary, 1);
        if (r.selected) {
            RECT dot{circle.left + px(5), circle.top + px(5), circle.right - px(5), circle.bottom - px(5)};
            fillEllipse(dot, 0xFFFFFF);
        }
        hotspots_.push_back({WidgetKind::Radio, circle, -1, r.key, L"", r.value, {}});
        break;
    }
    case Row::Type::Picker: {
        RECT box{right - px(14) - px(170), cy - px(14), right - px(14), cy + px(14)};
        roundedRect(box, px(6), p_.card, p_.cardBorder, 1);
        RECT valueBox{box.left + px(8), box.top, box.right - px(24), box.bottom};
        text(valueBox, r.valueText, font_, p_.textColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        RECT arrow{box.right - px(22), box.top, box.right - px(6), box.bottom};
        text(arrow, L"\x25BE", font_, p_.secondary, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        hotspots_.push_back({WidgetKind::Picker, box, -1, r.key, L"", -1, {}});
        break;
    }
    case Row::Type::Stepper: {
        RECT minus{right - px(14) - px(90), cy - px(13), right - px(14) - px(45), cy + px(13)};
        RECT plus{right - px(14) - px(45), cy - px(13), right - px(14), cy + px(13)};
        roundedRect(minus, px(5), p_.card, p_.cardBorder, 1);
        roundedRect(plus, px(5), p_.card, p_.cardBorder, 1);
        text(minus, L"\x2212", font_, p_.textColor, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        text(plus, L"+", font_, p_.textColor, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        RECT val{minus.right, cy - px(16), plus.left, cy + px(16)};
        text(val, std::to_wstring(r.value), font_, p_.textColor, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        hotspots_.push_back({WidgetKind::StepperMinus, minus, -1, r.key, L"", -1, {}});
        hotspots_.push_back({WidgetKind::StepperPlus, plus, -1, r.key, L"", 1, {}});
        break;
    }
    case Row::Type::Text: {
        RECT box{right - px(14) - px(180), cy - px(13), right - px(14), cy + px(13)};
        roundedRect(box, px(5), p_.card, p_.cardBorder, 1);
        RECT textBox{box.left + px(6), box.top, box.right - px(6), box.bottom};
        text(textBox, r.valueText, font_, p_.textColor, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        hotspots_.push_back({WidgetKind::Text, box, -1, r.key, L"", -1, box});
        break;
    }
    case Row::Type::Action: {
        if (!r.buttonText.empty()) {
            RECT btn{right - px(14) - px(90), cy - px(14), right - px(14), cy + px(14)};
            const bool hovered = hoverKind_ == WidgetKind::Button && hoverKey_ == r.key;
            roundedRect(btn, px(6), blend(p_.accentColor, p_.card, hovered ? 0.26 : 0.12), p_.cardBorder, 1);
            text(btn, r.buttonText, font_, p_.accentText, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            hotspots_.push_back({WidgetKind::Button, btn, -1, r.key, L"", -1, {}});
        }
        break;
    }
    case Row::Type::Divider: {
        RECT div{left + px(14), y + h - 1, right, y + h};
        line(div, p_.dividerColor());
        break;
    }
    default: break;
    }

    // 整行可点击（除 Divider/Info），登记到 hotspot 供 hover 提示：这里不用于命中，仅装饰
    return h;
}

Hotspot Painter::hitTest(const std::vector<Hotspot> &spots, int x, int y) {
    // 反向遍历：后画的（右侧控件）优先
    for (auto it = spots.rbegin(); it != spots.rend(); ++it) {
        if (x >= it->rect.left && x < it->rect.right && y >= it->rect.top && y < it->rect.bottom) {
            return *it;
        }
    }
    return {};
}

int sectionsHeight(const std::vector<Section> &sections, int width, Painter &painter) {
    // 无法在 draw 之外精确测量文字高度，这里给一个稳定的估算（和 macOS 的 26 间距一致）
    int total = 0;
    for (const auto &sec : sections) {
        total += painter.px(26) + painter.px(8); // 标题区
        for (const auto &r : sec.rows) {
            int sub = r.subtitle.empty() ? 0 : painter.px(18);
            total += std::max(painter.px(46), painter.px(10) + painter.px(22) + sub + painter.px(10));
        }
        total += painter.px(8);
    }
    (void)width;
    return total;
}

} // namespace wowtype::design
