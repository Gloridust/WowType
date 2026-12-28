#!/usr/bin/env bash
# 在真实 DDE/Treeland Wayland 会话里跑浮层冒烟测试：在独立的 dbus-run-session 里启动
# wowtype-treeland-test，不会占用当前登录会话里的 VoiceOverlay/CandidateGrid 名字。
# 不是 DDE/Treeland Wayland 会话时直接跳过。
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "${XDG_CURRENT_DESKTOP:-}" != *[Dd][Dd][Ee]* && "${DDE_CURRENT_COMPOSITOR:-}" == "" ]] || \
   [[ "${XDG_SESSION_TYPE:-}" != "wayland" && "${WAYLAND_DISPLAY:-}" == "" ]]; then
  echo "skip Treeland 实机冒烟：当前不是 DDE/Treeland Wayland 会话"
  exit 0
fi
if ! command -v dbus-run-session >/dev/null 2>&1; then
  echo "skip Treeland 实机冒烟：找不到 dbus-run-session"
  exit 0
fi

BUILD=$(realpath -m "${WOWTYPE_ADDON_TEST_BUILD:-fcitx5-addon/build-test}")
cmake -S fcitx5-addon -B "$BUILD" -DCMAKE_BUILD_TYPE=Release -DWOWTYPE_BUILD_TESTS=ON >/dev/null
cmake --build "$BUILD" --target wowtype-treeland-test -j >/dev/null
exec dbus-run-session -- "$BUILD/wowtype-treeland-test"
