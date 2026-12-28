// 真实 Treeland 上的冒烟测试：在独立会话总线上启动进程内浮层，发 Voice1/Grid1 信号，
// 检查 layer-shell 浮层、tag 面板和网格都能在真实合成器上拿到回执；并检查只启用语音或网格时
// 不会占用另一个 D-Bus 服务名。
//
// 由 scripts/treeland-live-test.sh 在真实 DDE/Treeland Wayland 会话里运行；其它桌面直接跳过。

#include "treeland.h"
#include "treeland_overlay.h"

#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <string>
#include <thread>

#include <gio/gio.h>

namespace {

constexpr const char *kPath = "/io/github/gloridust/WowType";
constexpr const char *kVoiceService = "io.github.gloridust.WowType.VoiceOverlay";
constexpr const char *kVoiceInterface = "io.github.gloridust.WowType.Voice1";
constexpr const char *kGridService = "io.github.gloridust.WowType.CandidateGrid";
constexpr const char *kGridInterface = "io.github.gloridust.WowType.Grid1";

struct Acks {
    bool voice = false;
    uint32_t voiceState = 0;
    bool grid = false;
    uint32_t gridSerial = 0;
};

void onVoiceAck(GDBusConnection *, const gchar *, const gchar *, const gchar *, const gchar *,
                GVariant *params, gpointer data) {
    auto *acks = static_cast<Acks *>(data);
    g_variant_get(params, "(u)", &acks->voiceState);
    acks->voice = true;
}

void onGridAck(GDBusConnection *, const gchar *, const gchar *, const gchar *, const gchar *,
               GVariant *params, gpointer data) {
    auto *acks = static_cast<Acks *>(data);
    g_variant_get(params, "(u)", &acks->gridSerial);
    acks->grid = true;
}

bool nameHasOwner(GDBusConnection *conn, const char *name) {
    GError *err = nullptr;
    GVariant *reply = g_dbus_connection_call_sync(
        conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "NameHasOwner", g_variant_new("(s)", name), G_VARIANT_TYPE("(b)"),
        G_DBUS_CALL_FLAGS_NONE, 1000, nullptr, &err);
    if (!reply) {
        if (err) {
            g_error_free(err);
        }
        return false;
    }
    gboolean owned = FALSE;
    g_variant_get(reply, "(b)", &owned);
    g_variant_unref(reply);
    return owned == TRUE;
}

std::string nameOwner(GDBusConnection *conn, const char *name) {
    GError *err = nullptr;
    GVariant *reply = g_dbus_connection_call_sync(
        conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
        "GetNameOwner", g_variant_new("(s)", name), G_VARIANT_TYPE("(s)"),
        G_DBUS_CALL_FLAGS_NONE, 1000, nullptr, &err);
    if (!reply) {
        if (err) {
            g_error_free(err);
        }
        return {};
    }
    const gchar *owner = nullptr;
    g_variant_get(reply, "(s)", &owner);
    std::string result = owner ? owner : "";
    g_variant_unref(reply);
    return result;
}

bool waitFor(const std::function<bool()> &pred, int timeoutMs) {
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
    while (std::chrono::steady_clock::now() < deadline) {
        if (pred()) {
            return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
    }
    return pred();
}

bool waitName(GDBusConnection *conn, const char *name, bool want, int timeoutMs) {
    return waitFor([&] { return nameHasOwner(conn, name) == want; }, timeoutMs);
}

bool emitSignal(GDBusConnection *conn, const std::string &dest, const char *iface, const char *member,
                GVariant *params) {
    GError *err = nullptr;
    const gboolean ok =
        g_dbus_connection_emit_signal(conn, dest.c_str(), kPath, iface, member, params, &err);
    if (!ok) {
        std::fprintf(stderr, "emit %s failed: %s\n", member, err ? err->message : "unknown");
        if (err) {
            g_error_free(err);
        }
    }
    return ok == TRUE;
}

bool waitAck(GDBusConnection *, Acks &acks, bool voice, int timeoutMs) {
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
    while (std::chrono::steady_clock::now() < deadline) {
        while (g_main_context_iteration(nullptr, FALSE)) {
        }
        if (voice ? acks.voice : acks.grid) {
            return true;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    return voice ? acks.voice : acks.grid;
}

void resetAcks(Acks &acks) {
    acks.voice = false;
    acks.voiceState = 0;
    acks.grid = false;
    acks.gridSerial = 0;
}

int run() {
    if (!wowtype::isTreelandDesktop()) {
        std::printf("skip Treeland 实机冒烟：当前不是 DDE/Treeland Wayland 会话\n");
        return 0;
    }
    const char *wayland = std::getenv("WAYLAND_DISPLAY");
    if (!wayland || !*wayland) {
        std::printf("skip Treeland 实机冒烟：没有 WAYLAND_DISPLAY\n");
        return 0;
    }
    GError *err = nullptr;
    GDBusConnection *conn = g_bus_get_sync(G_BUS_TYPE_SESSION, nullptr, &err);
    if (!conn) {
        std::fprintf(stderr, "无法连接会话总线：%s\n", err ? err->message : "unknown");
        if (err) {
            g_error_free(err);
        }
        return 1;
    }
    Acks acks;
    const guint voiceSub = g_dbus_connection_signal_subscribe(
        conn, nullptr, kVoiceInterface, "Ack", kPath, nullptr, G_DBUS_SIGNAL_FLAGS_NONE, onVoiceAck,
        &acks, nullptr);
    guint gridSub = g_dbus_connection_signal_subscribe(
        conn, nullptr, kGridInterface, "Ack", kPath, nullptr, G_DBUS_SIGNAL_FLAGS_NONE, onGridAck,
        &acks, nullptr);

    int failures = 0;
    auto check = [&](bool ok, const char *what) {
        std::printf("%s Treeland 实机：%s\n", ok ? "ok  " : "FAIL", what);
        if (!ok) {
            ++failures;
        }
    };

    {
        wowtype::TreelandOverlay overlay(true, true);
        overlay.start();
        const bool ready = waitName(conn, kVoiceService, true, 5000) &&
                           waitName(conn, kGridService, true, 5000);
        check(ready, "同时启用语音和网格时两个 D-Bus 服务名都登记成功");
        if (ready) {
            const std::string voiceOwner = nameOwner(conn, kVoiceService);
            const std::string gridOwner = nameOwner(conn, kGridService);

            resetAcks(acks);
            emitSignal(conn, voiceOwner, kVoiceInterface, "State",
                       g_variant_new("(usiiiiibdsb)", 1u, "正在听…", 40, 320, 260, 2, 24, FALSE,
                                     1.0, "fcitx4", FALSE));
            check(waitAck(conn, acks, true, 3000),
                  "XWayland/fcitx4 绝对光标矩形：layer-shell 语音浮条能画出并回执");
            emitSignal(conn, voiceOwner, kVoiceInterface, "State",
                       g_variant_new("(usiiiiibdsb)", 0u, "", 0, 0, 0, 0, 0, FALSE, 1.0, "fcitx4",
                                     FALSE));
            std::this_thread::sleep_for(std::chrono::milliseconds(300));

            resetAcks(acks);
            emitSignal(conn, voiceOwner, kVoiceInterface, "State",
                       g_variant_new("(usiiiiibdsb)", 1u, "正在听…", 30, 0, 0, 0, 0, FALSE, 1.0,
                                     "wayland_v2", FALSE));
            check(waitAck(conn, acks, true, 3000),
                  "wayland_v2 原生 text-input：tag 面板语音浮条能画出并回执");
            emitSignal(conn, voiceOwner, kVoiceInterface, "State",
                       g_variant_new("(usiiiiibdsb)", 0u, "", 0, 0, 0, 0, 0, FALSE, 1.0,
                                     "wayland_v2", FALSE));
            std::this_thread::sleep_for(std::chrono::milliseconds(300));

            resetAcks(acks);
            const gchar *cells[] = {"你", "好", "世", "界", "测", "试"};
            GVariant *cellArray = g_variant_new_strv(cells, 6);
            guint8 forgettable[6] = {0, 1, 0, 0, 0, 0};
            GVariant *forgetArray = g_variant_new_fixed_array(G_VARIANT_TYPE_BYTE, forgettable, 6, 1);
            emitSignal(conn, gridOwner, kGridInterface, "Show",
                       g_variant_new("(u@asuuuuusiiiibd@aysb)", 1u, cellArray, 0u, 0u, 6u, 0u, 1u,
                                     "ce", 360, 280, 2, 24, FALSE, 1.0, forgetArray, "dbus", FALSE));
            check(waitAck(conn, acks, false, 3000) && acks.gridSerial == 1,
                  "XWayland/DBus 绝对光标矩形：layer-shell 6x6 网格能画出并回执");
            emitSignal(conn, gridOwner, kGridInterface, "Hide", g_variant_new("(u)", 1u));
            std::this_thread::sleep_for(std::chrono::milliseconds(200));
        }
        overlay.stop();
        check(waitName(conn, kVoiceService, false, 3000) &&
                  waitName(conn, kGridService, false, 3000),
              "停止浮层后两个 D-Bus 服务名都释放");
    }

    {
        wowtype::TreelandOverlay overlay(true, false);
        overlay.start();
        const bool voice = waitName(conn, kVoiceService, true, 5000);
        std::this_thread::sleep_for(std::chrono::milliseconds(250));
        check(voice && !nameHasOwner(conn, kGridService),
              "WOWTYPE_GRID_OVERLAY=0 时只登记语音浮条，不占用网格服务名");
        overlay.stop();
        waitName(conn, kVoiceService, false, 3000);
    }

    {
        wowtype::TreelandOverlay overlay(false, true);
        overlay.start();
        const bool grid = waitName(conn, kGridService, true, 5000);
        std::this_thread::sleep_for(std::chrono::milliseconds(250));
        check(grid && !nameHasOwner(conn, kVoiceService),
              "WOWTYPE_VOICE_OVERLAY=0 时只登记候选网格，不占用语音浮条服务名");
        overlay.stop();
        waitName(conn, kGridService, false, 3000);
    }

    g_dbus_connection_signal_unsubscribe(conn, voiceSub);
    g_dbus_connection_signal_unsubscribe(conn, gridSub);
    g_object_unref(conn);
    return failures ? 1 : 0;
}

} // namespace

int main() {
    return run();
}
