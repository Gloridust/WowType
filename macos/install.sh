#!/usr/bin/env bash
# 在 macOS 上安装 / 卸载 WowType 输入法（装到当前用户的 ~/Library/Input Methods，不要管理员权限）。
#
#   macos/install.sh WowType-<版本>-macos.zip     # 或者解压出来的 WowType.app
#   macos/install.sh --uninstall
set -euo pipefail

[[ "$(uname)" == Darwin ]] || { echo "这个脚本只在 macOS 上用" >&2; exit 1; }
src=${1:?用法：macos/install.sh WowType-<版本>-macos.zip | WowType.app | --uninstall}
install_dir="$HOME/Library/Input Methods"
dest="$install_dir/WowType.app"
transaction="$install_dir/.wowtype-install"
previous="$transaction/Previous-WowType.app"
staged="$transaction/WowType.app"
published=false
committed=false

stop_running() {
  pkill -x -u "$(id -u)" WowType 2>/dev/null || true
}

if [[ "$src" == --uninstall && ! -e "$install_dir" ]]; then
  echo "已卸载 WowType。用户数据保留在 ~/Library/Application Support/WowType。"
  exit 0
fi
mkdir -p "$install_dir"
if ! mkdir -m 700 "$transaction"; then
  printf '无法开始安装或卸载。请等待正在运行的操作结束，或检查上次操作保留的目录：%s\n' "$transaction" >&2
  exit 1
fi

cleanup_installation() {
  local status=$?
  if ! "$committed"; then
    if "$published" && [[ -e "$dest" || -L "$dest" ]] && ! mv "$dest" "$transaction/Failed-WowType.app"; then
      printf '无法移走安装失败的版本。安装文件保留在：%s\n' "$transaction" >&2
      return 1
    fi
    if [[ -e "$previous" || -L "$previous" ]]; then
      if [[ -e "$dest" || -L "$dest" ]] || ! mv "$previous" "$dest"; then
        printf '无法恢复旧版。旧版保留在：%s\n' "$previous" >&2
        return 1
      fi
      echo '已恢复原安装。' >&2
      if [[ -x "$dest/Contents/MacOS/WowType" ]]; then
        "$dest/Contents/MacOS/WowType" --register >/dev/null 2>&1 ||
          echo '旧版输入源未能重新注册，请在系统键盘设置中重新添加 WowType。' >&2
      fi
    fi
  fi
  rm -rf "$transaction"
  return "$status"
}
trap cleanup_installation EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ "$src" == --uninstall ]]; then
  # 新版自己会卸（关掉输入源、停掉输入法、去掉登记、删掉程序）；老版本不认 --uninstall，照下面的老办法
  if [[ -x "$dest/Contents/MacOS/WowType" ]] && "$dest/Contents/MacOS/WowType" --uninstall; then
    exit 0
  fi
  [[ -x "$dest/Contents/MacOS/WowType" ]] && "$dest/Contents/MacOS/WowType" --disable || true
  stop_running
  rm -rf "$dest"
  echo "已卸载 WowType。用户数据保留在 ~/Library/Application Support/WowType。"
  exit 0
fi

if [[ "$src" == *.zip ]]; then
  ditto -x -k "$src" "$transaction/extracted"
  src="$transaction/extracted/WowType.app"
fi
[[ -x "$src/Contents/MacOS/WowType" ]] || { echo "$src 不是 WowType.app" >&2; exit 1; }
ditto "$src" "$staged"
[[ -x "$staged/Contents/MacOS/WowType" ]] || { echo '无法复制完整的 WowType 安装文件。' >&2; exit 1; }
# 从网上下载的压缩包没有公证，沿用脚本的本地安装方式。
xattr -dr com.apple.quarantine "$staged" 2>/dev/null || true

stop_running
if [[ -e "$dest" || -L "$dest" ]]; then
  mv "$dest" "$previous"
fi
mv "$staged" "$dest"
published=true
# 上面停掉以后、新文件落盘之前，系统可能已经把旧程序又拉起来了（在终端里按一次键就会）：再停一次
stop_running

bin="$dest/Contents/MacOS/WowType"
if ! "$bin" --register; then
  echo '无法注册 WowType 输入源，安装未完成。' >&2
  exit 1
fi
committed=true
# 菜单栏的输入法菜单会缓存图标，升级换了图标时重启一下它才会刷新（系统会马上把它拉起来）
killall TextInputMenuAgent 2>/dev/null || true
# 刚登记完系统可能还没列出来，等一下再打开
for _ in 1 2 3 4 5; do
  if "$bin" --enable >/dev/null 2>&1; then
    echo "已登记并加入输入法列表。需要使用时，在菜单栏的输入法菜单中选择 WowType。"
    exit 0
  fi
  sleep 1
done
cat <<'MSG'
WowType 已安装，但未能自动添加到输入法列表。
请注销后重新登录，在「系统设置 → 键盘 → 输入法 → 编辑」中，
选择「添加」，然后在「简体中文」中选择 WowType。
MSG
open "x-apple.systempreferences:com.apple.Keyboard-Settings.extension" 2>/dev/null || true
