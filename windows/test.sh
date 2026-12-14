#!/usr/bin/env bash
# Windows 外壳里和平台无关的部分（Composer、设置、按键翻译）的测试。不依赖 windows.h，Linux 上也跑。
#
#   windows/test.sh [lexicon.tsv]
#
# 先编核心的静态库（不带语音，和 Windows 安装包一样），再用 c++ 把 windows/src/common 和 windows/tests 编成
# 两个可执行文件：按键测试（composer_test.cpp）和设置导出（config_dump.cpp，拿 spec/config.json 对照）。
# Windows 上 CI 用 CMake 编同样的两个（windows/CMakeLists.txt 的 WOWTYPE_WINDOWS_TESTS）。
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET_DIR=${WOWTYPE_WINDOWS_TARGET_DIR:-target/windows-novoice}
OUT=$TARGET_DIR/harness
mkdir -p "$OUT"

cargo build --release -q -p wowtype-core --no-default-features --target-dir "$TARGET_DIR"
LIB=$TARGET_DIR/release/libwowtype_core.a
CXX=${CXX:-c++}
FLAGS=(-std=c++17 -O1 -Wall -Wextra -Icore/include -Iwindows/src/common)

"$CXX" "${FLAGS[@]}" windows/src/common/*.cpp windows/tests/composer_test.cpp "$LIB" -lpthread -ldl -lm \
  -o "$OUT/wowtype-windows-harness"
"$CXX" "${FLAGS[@]}" windows/src/common/config.cpp windows/src/common/keys.cpp windows/src/common/look.cpp \
  windows/src/common/translate_engine.cpp windows/tests/config_dump.cpp \
  -o "$OUT/wowtype-windows-config-dump"
"$CXX" "${FLAGS[@]}" windows/src/common/config.cpp windows/src/common/keys.cpp windows/src/common/data_sync.cpp \
  windows/tests/data_sync_test.cpp -o "$OUT/wowtype-windows-data-sync-test"

# 设置窗口下载的语音包（地址、大小、MD5）和核心的 voice/src/wtlocal/pack.rs 一样
for c in URL SIZE MD5; do
  rust=$(sed -n "s/^pub const $c: [^=]*= \(.*\);/\1/p" voice/src/wtlocal/pack.rs | tr -d '"')
  if [[ $c == SIZE ]]; then rust=${rust//_/}; fi
  grep -q -- "$rust" <(tr -d "'" < windows/src/settings/settings_app.cpp) \
    || { echo "FAIL 语音包的 $c 和 voice/src/wtlocal/pack.rs 对不上（${rust}）"; exit 1; }
done

# 本地翻译模型、llama.cpp 构建号和 Linux 设置界面的一样
for c in LOCAL_MODEL_SHA256 LLAMA_BUILD; do
  py=$(grep -A1 "^$c = " settings/wowtype-config | grep -o '"[0-9a-fb]\{6,\}"' | head -1 | tr -d '"')
  grep -q -- "$py" windows/src/settings/settings_app.cpp \
    || { echo "FAIL 设置窗口的 $c 和 settings/wowtype-config 对不上（${py}）"; exit 1; }
done

"$OUT/wowtype-windows-harness" "$@"
"$OUT/wowtype-windows-data-sync-test"

# 设置窗口 / 后台代理里真正接上了 WebDAV 同步（Windows 专用代码在 Linux 上编不了，这里只查关键调用在）。
# 纯逻辑（启动条件、命令行参数、webdav.json）由上面的 data-sync-test 测。
for needle in 'datasync::dataSyncEnabled' 'buildDataSyncCommand' 'SetTimer(hwnd, kTimerDataSync' 'wowtype-sync.exe' \
              'agent.listening' 'title == L"同步"'; do
  grep -q -- "$needle" windows/src/settings/settings_app.cpp \
    || { echo "FAIL settings_app.cpp 里找不到：$needle"; exit 1; }
done
# 剪贴板同步关着时不读剪贴板内容（只开 WebDAV 自动同步的用户不该被读到剪贴板）。
grep -A4 'case WM_CLIPBOARDUPDATE' windows/src/settings/settings_app.cpp | grep -q 'syncAgent->clipboard' \
  || { echo "FAIL WM_CLIPBOARDUPDATE 没有按 ClipboardSync 开关拦住"; exit 1; }
# 代理启停只按已保存的设置（base_），不能用可能没保存的控件值。
if grep -q 'updateAgentFromConfig(fromControls())' windows/src/settings/settings_app.cpp; then
  echo "FAIL 代理启停用了没保存的控件值（fromControls）"
  exit 1
fi
python3 scripts/test-config-contract.py --windows "$OUT/wowtype-windows-config-dump"
