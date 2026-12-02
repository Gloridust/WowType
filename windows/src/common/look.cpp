#include "look.h"

#include <cmath>
#include <cstdio>
#include <string_view>

namespace wowtype::look {

const std::vector<Theme> &themes() {
    static const std::vector<Theme> t = {
        {"System", "跟随系统"},
        {"Light", "浅色"},
        {"Dark", "深色"},
    };
    return t;
}

const std::vector<Accent> &accents() {
    static const std::vector<Accent> a = {
        {"Green", "绿色", 0x0EAF76, 0x0A8358, 0x1AB37D},
        {"Blue", "蓝色", 0x3584E4, 0x2D70C2, 0x68A3EB},
        {"Purple", "紫色", 0x9141AC, 0x9141AC, 0xBD8DCD},
        {"Orange", "橙色", 0xE66100, 0xB84E00, 0xEC8840},
        {"Pink", "粉色", 0xD56199, 0xAA4E7A, 0xDD81AD},
    };
    return a;
}

const Accent &accent(const std::string &value) {
    for (const auto &a : accents()) {
        if (value == a.value) {
            return a;
        }
    }
    return accents().front();
}

bool dark(const std::string &theme, bool systemDark) {
    if (theme == "Light") {
        return false;
    }
    if (theme == "Dark") {
        return true;
    }
    return systemDark;
}

bool candidateDark(const std::string &mode, const std::string &fallback,
                   const std::string &overrides, const std::string &application,
                   std::optional<bool> applicationDark, std::optional<bool> systemDark) {
    auto isLight = [](std::string_view value) { return value == "Light" || value == "浅色" || value == "淺色"; };
    auto isDark = [](std::string_view value) { return value == "Dark" || value == "深色"; };
    if (mode == "Light") return false;
    if (mode == "Dark") return true;
    if (mode == "Auto") {
        auto lower = [](std::string s) {
            for (char &c : s) if (c >= 'A' && c <= 'Z') c += 'a' - 'A';
            return s;
        };
        auto trim = [](std::string_view s) {
            while (!s.empty() && (s.front() == ' ' || s.front() == '\t')) s.remove_prefix(1);
            while (!s.empty() && (s.back() == ' ' || s.back() == '\t')) s.remove_suffix(1);
            return s;
        };
        for (std::size_t begin = 0; begin < overrides.size() && !application.empty();) {
            std::size_t end = begin;
            bool quoted = false;
            for (; end < overrides.size(); ++end) {
                if (overrides[end] == '"') quoted = !quoted;
                if (overrides[end] == ';' && !quoted) break;
            }
            const std::string_view item(overrides.data() + begin, end - begin);
            std::size_t eq = std::string_view::npos;
            quoted = false;
            for (std::size_t i = 0; i < item.size(); ++i) {
                if (item[i] == '"') quoted = !quoted;
                if (item[i] == '=' && !quoted) eq = i;
            }
            if (eq != std::string_view::npos) {
                auto path = trim(item.substr(0, eq));
                if (path.size() >= 2 && path.front() == '"' && path.back() == '"') {
                    path.remove_prefix(1);
                    path.remove_suffix(1);
                }
                if (lower(std::string(path)) == lower(application)) {
                    const auto value = trim(item.substr(eq + 1));
                    if (isLight(value)) return false;
                    if (isDark(value)) return true;
                }
            }
            if (end == overrides.size()) break;
            begin = end + 1;
        }
        if (applicationDark) return *applicationDark;
    }
    if (systemDark) return *systemDark;
    return fallback == "Dark";
}

uint32_t blend(uint32_t over, uint32_t under, double alpha) {
    uint32_t out = 0;
    for (int shift = 16; shift >= 0; shift -= 8) {
        const double top = (over >> shift) & 0xFF;
        const double bottom = (under >> shift) & 0xFF;
        const auto channel = static_cast<uint32_t>(std::lround(bottom + (top - bottom) * alpha));
        out |= (channel & 0xFF) << shift;
    }
    return out;
}

std::string hex(uint32_t rgb) {
    char buf[8];
    std::snprintf(buf, sizeof buf, "#%06X", static_cast<unsigned>(rgb & 0xFFFFFF));
    return buf;
}

} // namespace wowtype::look
