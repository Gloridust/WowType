#!/usr/bin/env bash
# 回归 macOS 脚本安装的文件替换和失败恢复。系统注册调用由夹具记录。
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
fixture=$(mktemp -d "${TMPDIR:-/tmp}/wowtype-macos-install.XXXXXX")
trap 'rm -rf "$fixture"' EXIT
mkdir "$fixture/bin"

cat > "$fixture/bin/uname" <<'EOF'
#!/bin/sh
printf '%s\n' Darwin
EOF
cat > "$fixture/bin/ditto" <<'EOF'
#!/bin/bash
if [[ "$1" == -x ]]; then
  mkdir "$4"
  cp -R "$WOWTYPE_TEST_PAYLOAD" "$4/WowType.app"
elif [[ "$WOWTYPE_TEST_FAILURE" == copy ]]; then
  mkdir "$2"
  printf 'partial\n' > "$2/partial"
  exit 1
else
  cp -R "$1" "$2"
fi
EOF
cat > "$fixture/bin/mv" <<'EOF'
#!/bin/bash
if [[ "$WOWTYPE_TEST_FAILURE" == restore && "$1" == */Previous-WowType.app ]]; then
  exit 1
fi
exec /bin/mv "$@"
EOF
for command in pkill killall xattr open; do
  printf '#!/bin/sh\nexit 0\n' > "$fixture/bin/$command"
done
chmod +x "$fixture/bin/"*

make_app() {
  local app=$1 label=$2
  mkdir -p "$app/Contents/MacOS"
  printf '%s\n' "$label" > "$app/version"
  cat > "$app/Contents/MacOS/WowType" <<'EOF'
#!/bin/bash
version=$(cat "${0%/Contents/MacOS/WowType}/version")
printf '%s %s\n' "$version" "$1" >> "$WOWTYPE_TEST_TRACE"
case "$version:$1:$WOWTYPE_TEST_FAILURE" in
  new:--register:register|new:--register:restore|*:--uninstall:*) exit 1 ;;
esac
EOF
  chmod +x "$app/Contents/MacOS/WowType"
}

make_app "$fixture/payload.app" new
: > "$fixture/package.zip"

test_home="$fixture/用户目录"
install_dir="$test_home/Library/Input Methods"
data_dir="$test_home/Library/Application Support/WowType"
dest="$install_dir/WowType.app"
transaction="$install_dir/.wowtype-install"
mkdir -p "$data_dir"
printf 'existing data\n' > "$data_dir/custom.tsv"
make_app "$dest" old

run_install() {
  local failure=$1
  shift
  : > "$fixture/trace"
  env PATH="$fixture/bin:$PATH" HOME="$test_home" WOWTYPE_TEST_PAYLOAD="$fixture/payload.app" \
    WOWTYPE_TEST_FAILURE="$failure" WOWTYPE_TEST_TRACE="$fixture/trace" \
    bash "$root/macos/install.sh" "$@" > "$fixture/result" 2>&1
}

if run_install copy "$fixture/payload.app"; then
  echo '部分复制不应完成安装' >&2
  exit 1
fi
[[ $(cat "$dest/version") == old && ! -e "$transaction" ]]
[[ ! -s "$fixture/trace" ]]

if run_install register "$fixture/payload.app"; then
  echo '注册失败不应完成安装' >&2
  exit 1
fi
[[ $(cat "$dest/version") == old && ! -e "$transaction" ]]
[[ $(cat "$fixture/trace") == $'new --register\nold --register' ]]

run_install '' "$fixture/package.zip"
[[ $(cat "$dest/version") == new && ! -e "$transaction" ]]
[[ $(cat "$fixture/trace") == $'new --register\nnew --enable' ]]

if run_install restore "$fixture/payload.app"; then
  echo '恢复失败不应完成安装' >&2
  exit 1
fi
[[ $(cat "$transaction/Previous-WowType.app/version") == new && ! -e "$dest" ]]
grep -Fq "$transaction/Previous-WowType.app" "$fixture/result"

if run_install '' --uninstall; then
  echo '存在未恢复的安装时不可卸载' >&2
  exit 1
fi
[[ -f "$transaction/Previous-WowType.app/version" ]]
mv "$transaction/Previous-WowType.app" "$dest"
rm -rf "$transaction"

run_install '' --uninstall
[[ ! -e "$dest" && ! -e "$transaction" ]]
[[ $(cat "$data_dir/custom.tsv") == 'existing data' ]]
if run_install register "$fixture/payload.app"; then
  echo '首次注册失败不应完成安装' >&2
  exit 1
fi
[[ ! -e "$dest" && ! -e "$transaction" ]]
echo 'macOS 脚本安装回归通过'
