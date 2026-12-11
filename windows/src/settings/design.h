#pragma once

// 设置窗口的新版界面（照 Linux / macOS 的 SettingsView）：
// 左侧强调色渐变导航栏 + 右侧卡片式设置。纯 GDI 自绘，不依赖新控件库。
//
// 设计常量取自 macOS SettingsView.swift 的 Palette / PrefGroup / RowLabel / SwitchRow / PickerRow：
//   侧栏宽 210，内容底色 #F5F7F6，卡片白底 #FFFFFF + 边框 #E6EAE8 + 圆角 12，
//   分组标题 13pt 粗、颜色 #5F6A65，页面标题 26pt 特粗，行高至少 46，行内边距 14x10，
//   分隔线从卡片左边距 14 开始，开关/单选/下拉用强调色 strong。

#include <windows.h>

#include <cstdint>
#include <functional>
#include <string>
#include <vector>

namespace wowtype::design {

// 0xRRGGBB -> COLORREF
COLORREF ref(uint32_t rgb);
uint32_t blend(uint32_t over, uint32_t under, double alpha);

struct Palette {
    bool dark = false;
    uint32_t accentColor = 0x0EAF76; // 强调色本身（侧栏底色、悬停、图）
    uint32_t accentStrong = 0x0A8358; // 白字底（选中导航、开关、按钮）
    uint32_t accentText = 0x0A8358;   // 强调色当字用
    uint32_t content = 0xF5F7F6;      // 内容区底色
    uint32_t card = 0xFFFFFF;         // 卡片底色
    uint32_t cardBorder = 0xE6EAE8;   // 卡片边框
    uint32_t headingColor() const { return dark ? 0xA3ACA8 : 0x5F6A65; }
    uint32_t textColor = 0x000000;
    uint32_t secondary = 0x6E7672;
    uint32_t dividerColor() const { return dark ? 0x3B4144 : 0xE8ECE9; }

    void fromAccent(bool isDark, uint32_t color, uint32_t strong, uint32_t light);
};

enum class WidgetKind {
    None,
    Nav,          // 侧栏导航项
    Toggle,       // 开关
    Radio,        // 单选组里的一项
    Picker,       // 下拉框
    StepperMinus, // 步进器减
    StepperPlus,  // 步进器加
    Button,       // 普通按钮
    Text,         // 编辑框（点击聚焦）
    Link,         // 打开链接 / 目录
    Scroll,       // 内容区滚动（滚轮）
};

/// 一次绘制期间登记的可点击区域。绘制函数把它们 push 进来，鼠标命中测试再用。
struct Hotspot {
    WidgetKind kind = WidgetKind::None;
    RECT rect{};
    int page = -1;        // Nav: 目标页
    std::string key;      // 设置键 / 命令 id 字符串
    std::wstring label;   // Nav: 页名
    int index = -1;       // Radio 的值序号 / Stepper 的 delta
    RECT textRect{};      // Text: 输入框的可编辑区域
};

/// 一个卡片里的行。
struct Row {
    enum class Type { Toggle, Radio, Picker, Stepper, Text, Action, Info, Divider };
    Type type = Type::Action;
    std::wstring title;
    std::wstring subtitle;
    std::string key;
    bool on = false;                       // Toggle
    bool selected = false;                 // Radio
    std::wstring valueText;                // Picker / Stepper / Text 当前显示
    int min = 0;
    int max = 100;
    int value = 0;
    bool dim = false;
    std::wstring buttonText;               // Action 右侧按钮
};

struct Section {
    std::wstring title;
    std::vector<Row> rows;
};

/// 侧栏导航项的图标（GDI 画的线性小图标，统一粗细）
enum class NavIcon { Gear, Keyboard, Smiley, Mic, Book, ArrowUp, Circle, Wave, Punct, Swap, Translate, Chart };

struct NavItem {
    const wchar_t *label;
    NavIcon icon;
};

/// 在 r 里画一个线性图标（用 GDI+ 抗锯齿），g 是 Painter 的 Gdiplus::Graphics*
void drawNavIcon(void *g, NavIcon icon, const RECT &r, uint32_t color, int scale);

/// 绘制 + 命中测试的状态机。调用方在 WM_PAINT 里 begin()，绘制，end()；
/// 在 WM_LBUTTONDOWN / WM_MOUSEMOVE 里用 hitTest()。
class Painter {
public:
    Painter(HDC dc, const Palette &palette, HFONT font, HFONT fontBold, HFONT fontTitle, int scale,
            HFONT fontSideTitle = nullptr);
    ~Painter();
    /// 把记录下来的文字统一用 GDI 画（形状已经用 GDI+ 抗锯齿画完）。每次绘制结束要调用。
    void flushText();

    void begin() { hotspots_.clear(); }
    const std::vector<Hotspot> &hotspots() const { return hotspots_; }
    int px(int dip) const { return MulDiv(dip, s_, 96); }
    /// 鼠标悬停在哪一项上（画时给悬停的导航 / 按钮加底色）
    void setHover(WidgetKind kind, int page, const std::string &key) {
        hoverKind_ = kind;
        hoverPage_ = page;
        hoverKey_ = key;
    }

    // 基础形状
    void roundedRect(const RECT &r, int radius, uint32_t fill, uint32_t border = 0, int borderWidth = 1);
    void fillEllipse(const RECT &r, uint32_t color);
    void strokeEllipse(const RECT &r, uint32_t color, int width);
    /// 设置/清除绘制裁剪区（形状走 GDI+ 裁剪，文字记录裁剪区在 flushText 时按 GDI 裁剪）
    void setClip(const RECT &r);
    void resetClip();
    /// 手动登记一个可点击区域（自绘列表行等）
    void addHotspot(WidgetKind kind, const RECT &r, int page, const std::string &key, int index);
    void text(const RECT &r, const std::wstring &s, HFONT font, uint32_t color, UINT flags = 0);
    void line(const RECT &r, uint32_t color);

    // 组件
    /// 侧栏：返回每个导航项的点击区（同时登记到 hotspots）。logoRect 是图标位置。
    void sidebar(const RECT &rect, const std::vector<NavItem> &items, int selected,
                 const RECT &logoRect, const std::wstring &title, const std::wstring &subtitle, int navScroll = 0);
    /// 页面标题（26pt 特粗）
    void pageTitle(const RECT &r, const std::wstring &title);
    /// 分组：标题 + 卡片（卡片里逐行画）
    void section(const RECT &cardRect, const Section &section);
    /// 单行（卡片内，y 由调用方给定，返回实际高度）
    int row(const RECT &card, int y, int width, const Row &row, int *hoverIndex);
    /// 一行要占多高（副标题换行也算进去）
    int measureRow(const Row &row, int cardWidth);

    static Hotspot hitTest(const std::vector<Hotspot> &spots, int x, int y);

private:
    HDC dc_ = nullptr;
    const Palette &p_;
    HFONT font_ = nullptr;
    HFONT fontBold_ = nullptr;
    HFONT fontTitle_ = nullptr;
    HFONT fontSideTitle_ = nullptr;
    int s_ = 96;
    std::vector<Hotspot> hotspots_;
    void *g_ = nullptr; // Gdiplus::Graphics*（形状用 GDI+ 抗锯齿画）
    struct TextOp {
        RECT r{};
        std::wstring s;
        HFONT font = nullptr;
        uint32_t color = 0;
        UINT flags = 0;
        RECT clip{};
    };
    std::vector<TextOp> textOps_;
    RECT clip_{};
    WidgetKind hoverKind_ = WidgetKind::None;
    int hoverPage_ = -1;
    std::string hoverKey_;
};

/// 计算一列 Section 的总高度（含分组标题、间距、卡片）。
int sectionsHeight(const std::vector<Section> &sections, int width, Painter &painter);

} // namespace wowtype::design
