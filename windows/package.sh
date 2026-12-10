#!/usr/bin/env bash
# 打 Windows 安装包（zip）：输入法 DLL + 数据 + 安装脚本。CI 的 Windows 任务在 Git Bash 里跑，Linux 上也能跑（只拼文件）。
#
#   windows/package.sh <数据目录> <wowtype.dll> [输出目录]
#
# 数据目录是 scripts/make-data.sh + scripts/make-wubi.sh 的输出（和 macos/build.sh 一样）。
# wowtype-sync.exe（WebDAV 数据同步的辅助程序）默认要和 wowtype.dll 放在同一个目录；
# 用 WOWTYPE_SYNC_EXE 可以指到别处（CI 用 cargo 的产物）。
# 产物：<输出目录>/WowType-<版本>-windows-x64/（解开后的样子）和同名 .zip。
# 微信输入法的模型（nlrgpt2_nnlm.bin、wtlocal）、翻译模型不许带；nnlm.bin 是 WowType 自己训的，可以带。
set -euo pipefail
cd "$(dirname "$0")/.."

DATA=${1:?用法：windows/package.sh <数据目录> <wowtype.dll> [输出目录]}
DLL=${2:?用法：windows/package.sh <数据目录> <wowtype.dll> [输出目录]}
# 设置窗口和 DLL 在同一个目录（CMake 一起编出来的）
SETTINGS=$(dirname "$DLL")/wowtype-settings.exe
# WebDAV 数据同步的辅助程序：设置窗口和引擎按“和自己同一个目录”找它。
# 默认要求它和 DLL 放在一起；CI 用 WOWTYPE_SYNC_EXE 指到 cargo 的产物。
SYNC=${WOWTYPE_SYNC_EXE:-$(dirname "$DLL")/wowtype-sync.exe}
OUT=${3:-dist/windows}
VERSION=${WOWTYPE_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' core/Cargo.toml | head -1)}
# x64 或 arm64（DLL 要和应用进程一样的架构）
ARCH=${WOWTYPE_WINDOWS_ARCH:-x64}

for f in lexicon.tsv english.txt wubi86.tsv WUBI-LICENSE WUBI-AUTHORS WUBI-SOURCE.txt; do
  [[ -f "$DATA/$f" ]] || { echo "数据目录里没有 $f" >&2; exit 1; }
done
[[ -f "$SYNC" ]] || {
  echo "没有 wowtype-sync.exe：$SYNC" >&2
  echo "先 cargo build --release -p wowtype-core --bin wowtype-sync（或用 WOWTYPE_SYNC_EXE 指定路径）" >&2
  exit 1
}

name=WowType-$VERSION-windows-$ARCH
pkg=$OUT/$name
rm -rf "$pkg" "$OUT/$name.zip"
mkdir -p "$pkg/data"
cp "$DLL" "$pkg/wowtype.dll"
cp "$SYNC" "$pkg/wowtype-sync.exe"
if [[ -f "$SETTINGS" ]]; then cp "$SETTINGS" "$pkg/"; fi
cp windows/install.ps1 "$pkg/"
cp "$DATA/lexicon.tsv" "$DATA/english.txt" "$DATA/wubi86.tsv" "$pkg/data/"
for f in words.lm nnlm.bin; do
  if [[ -f "$DATA/$f" ]]; then cp "$DATA/$f" "$pkg/data/"; fi
done
cp core/data/s2t.tsv core/data/OPENCC-LICENSE "$pkg/data/"
for f in LICENSE SOURCE.txt VERSION; do
  if [[ -f "$DATA/$f" ]]; then cp "$DATA/$f" "$pkg/data/DATA-${f}"; fi
done
if [[ -f "$DATA/DATA-MANIFEST" ]]; then cp "$DATA/DATA-MANIFEST" "$pkg/data/"; fi
cp "$DATA/WUBI-LICENSE" "$pkg/data/DATA-WUBI-LICENSE"
cp "$DATA/WUBI-AUTHORS" "$pkg/data/DATA-WUBI-AUTHORS"
cp "$DATA/WUBI-SOURCE.txt" "$pkg/data/DATA-WUBI-SOURCE.txt"
# 说明用 CRLF，记事本老版本也能看
{ printf '\xef\xbb\xbf'; sed 's/$/\r/'; } > "$pkg/README.txt" <<EOF
WowType ${VERSION}（Windows ${ARCH}，开发中的第一阶段，没有在很多机器上试过）

安装：以管理员身份打开 PowerShell，进到这个目录，运行
    powershell -ExecutionPolicy Bypass -File .\install.ps1
装到 %ProgramFiles%\WowType，然后用 Win + 空格切到 WowType。
卸载：powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall

设置：开始菜单里的「WowType 设置」，或者任务栏上「中」按钮右键 →「WowType 设置…」。
数据（学到的词、设置、日志）：%LOCALAPPDATA%\WowType
说明和已知问题：https://github.com/Gloridust/WowType/blob/main/docs/WINDOWS.md
EOF

# 安装包里只能有这些文件
allowed='^(wowtype\.dll|wowtype-sync\.exe|wowtype-settings\.exe|install\.ps1|README\.txt|data|data/(lexicon\.tsv|english\.txt|words\.lm|nnlm\.bin|s2t\.tsv|wubi86\.tsv|OPENCC-LICENSE|DATA-LICENSE|DATA-SOURCE\.txt|DATA-VERSION|DATA-MANIFEST|DATA-WUBI-LICENSE|DATA-WUBI-AUTHORS|DATA-WUBI-SOURCE\.txt))$'
bad=$(cd "$pkg" && find . -mindepth 1 | sed 's#^\./##' | grep -Ev "$allowed" || true)
if [[ -n "$bad" ]]; then
  echo "安装包里有不该带的文件：" >&2
  echo "$bad" >&2
  exit 1
fi

if command -v zip >/dev/null; then
  (cd "$OUT" && zip -qr "$name.zip" "$name")
else
  # Windows 的 Git Bash 没有 zip：用 PowerShell
  powershell -NoProfile -Command "Compress-Archive -Path '$(cygpath -w "$pkg")' -DestinationPath '$(cygpath -w "$OUT/$name.zip")'"
fi
echo "$OUT/$name.zip"
