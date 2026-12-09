#!/usr/bin/env bash
# 无网络、无 root、无真实包管理操作的安装器回归测试。
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
real_dpkg_deb=$(command -v dpkg-deb || true)
real_dpkg=$(command -v dpkg || true)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/bin" "$work/assets"

# 拦截所有可能修改系统/输入法配置的命令；curl 只读取本地夹具。
cat > "$work/bin/mock" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
name=${0##*/}
case "$name" in
  sudo)
    if [[ -n "${FIXTURE_SUDO_LOG:-}" ]]; then printf '%s\n' "$*" >> "$FIXTURE_SUDO_LOG"; fi
    case "${1:-}" in
      test)
        [[ -n "${FIXTURE_ROOT_EXISTS_PATH:-}" && "${3:-}" == "$FIXTURE_ROOT_EXISTS_PATH" ]] && exit 0
        if [[ "${2:-}" == -f && "${3:-}" == /var/lib/wowtype/install_manifest.txt && -n "${FIXTURE_OLD_MANIFEST:-}" ]]; then exit 0; fi
        exec "$@"
        ;;
      env)
        if [[ "${FIXTURE_STAT_SUDO_ERROR:-}" == 1 && "${5:-}" == "${FIXTURE_ROOT_EXISTS_PATH:-}" ]]; then
          echo 'sudo: a password is required' >&2; exit 1
        fi
        if [[ -n "${FIXTURE_ROOT_EXISTS_PATH:-}" && "${5:-}" == "$FIXTURE_ROOT_EXISTS_PATH" ]] ||
          [[ " ${FIXTURE_ROOT_EXISTS_PATHS:-} " == *" ${5:-} "* ]]; then
          printf '%s\n' "${5}"
          exit 0
        fi
        if [[ -n "${FIXTURE_STAT_MISSING_PATH:-}" && "${5:-}" == "$FIXTURE_STAT_MISSING_PATH" ]]; then
          echo "stat: cannot stat '$5': No such file or directory" >&2; exit 1
        fi
        exec "$@"
        ;;
      cat)
        if [[ "${2:-}" == /var/lib/wowtype/install_manifest.txt && -n "${FIXTURE_OLD_MANIFEST:-}" ]]; then
          cat "$FIXTURE_OLD_MANIFEST"
          exit
        fi
        ;;
      install|mv|rm|rmdir)
        printf '%s' "$1" >> "$FIXTURE_LOG"
        printf ' %q' "${@:2}" >> "$FIXTURE_LOG"
        printf '\n' >> "$FIXTURE_LOG"
        if [[ "$1" == install && "${*: -1}" == /var/lib/wowtype/install_manifest.txt.* && -n "${FIXTURE_CAPTURE_MANIFEST:-}" ]]; then
          cp -- "${@: -2:1}" "$FIXTURE_CAPTURE_MANIFEST"
        fi
        exit 0
        ;;
    esac
    if [[ -n "${FIXTURE_SUDO_RUNCWD:-}" ]]; then cd -- "$FIXTURE_SUDO_RUNCWD"; fi
    exec "$@"
    ;;
  # GitHub 的地址从本地夹具取：FIXTURE_MIRROR 是测试里的代理前缀（去掉前缀再认地址），
  # FIXTURE_DIRECT_DOWN=1 时直连 GitHub 像被重置一样失败（curl 35），
  # FIXTURE_MIRROR_FOLLOWS=1 时代理自己跟着跳转，releases/latest 不跳到 tag 地址、直接返回发布页
  curl)
    printf '%s\n' "$*" >> "$FIXTURE_STATE/curl-arguments"
    output= url= writeout=
    while (($#)); do
      case "$1" in
        -o) output=$2; shift 2 ;;
        -w) writeout=1; shift 2 ;;
        --connect-timeout|--max-time|--speed-limit|--speed-time) shift 2 ;;
        *) url=$1; shift ;;
      esac
    done
    printf 'curl %s\n' "$url" >> "$FIXTURE_FETCH_LOG"
    direct=$url via=direct gh=https://github.com/Gloridust/WowType tag=${FIXTURE_RELEASE_TAG:-v0.3.8}
    if [[ -n "${FIXTURE_MIRROR:-}" && "$url" == "$FIXTURE_MIRROR"* ]]; then direct=${url#"$FIXTURE_MIRROR"} via=mirror; fi
    if [[ "$via" == direct && "$direct" == https://* && -n "${FIXTURE_DIRECT_DOWN:-}" ]]; then
      echo 'curl: (35) Recv failure: Connection reset by peer' >&2; exit 35
    fi
    case "$direct" in
      file://*) [[ "$via" == direct ]] || { echo "代理不该转发本地地址：$url" >&2; exit 1; }
        cp -- "${url#file://}" "$output" ;;
      "$gh/releases/latest")
        if [[ "$via" == mirror && -n "${FIXTURE_MIRROR_FOLLOWS:-}" ]]; then
          if [[ -n "$writeout" ]]; then printf '%s\n' "$url"
          else printf '<a href="/Gloridust/WowType/releases/tag/v0.3.8">WowType v0.3.8</a>\n'; fi
        else
          printf '%s\n' "${url%/latest}/tag/$tag"
        fi ;;
      "$gh/releases/download/$tag/"*) cp -- "$FIXTURE_ASSETS/${direct##*/}" "$output" || exit 22 ;;
      "$gh/archive/refs/tags/v0.3.8.tar.gz") cp -- "$FIXTURE_SOURCE" "$output" || exit 22 ;;
      *) printf '测试禁止联网：%s\n' "$url" >&2; exit 1 ;;
    esac
    ;;
  pgrep) exit 1 ;;
  shasum) [[ "${1:-}" == -a && "${2:-}" == 256 ]] && shift 2; sha256sum "$@" ;;
  dpkg-query)
    printf 'dpkg-query %s\n' "$*" >> "$FIXTURE_LOG"
    [[ "${FIXTURE_INSTALLED:-1}" == 1 && ! -e "$FIXTURE_STATE/removed" ]] || exit 1
    if [[ "${2:-}" == *'${Version}'* ]]; then
      case "${3:-}" in wowtype-data-rime-ice) version=${FIXTURE_INSTALLED_DATA_VERSION:-0.3.2} ;; *) version=${FIXTURE_INSTALLED_VERSION:-0.3.7} ;; esac
      printf 'installed %s\n' "$version"
    else
      printf 'installed\n'
    fi
    ;;
  dpkg-deb)
    [[ "${1:-}" == -f ]] || { echo "unexpected dpkg-deb command: $*" >&2; exit 1; }
    if [[ -n "${FIXTURE_REAL_DPKG_DEB:-}" ]]; then exec "$FIXTURE_REAL_DPKG_DEB" "$@"; fi
    case "${2##*/}" in
      wowtype-data-rime-ice_*) package=wowtype-data-rime-ice; version=0.3.3 ;;
      wowtype_*) package=wowtype; version=0.3.8 ;;
      *) echo "unexpected local package: ${2##*/}" >&2; exit 1 ;;
    esac
    case "${3:-Package}" in Package) printf '%s\n' "$package" ;; Version) printf '%s\n' "$version" ;; *) exit 1 ;; esac
    ;;
  dpkg)
    printf 'dpkg %s\n' "$*" >> "$FIXTURE_LOG"
    if [[ "${1:-}" == --compare-versions ]]; then
      [[ -z "${FIXTURE_REAL_DPKG:-}" ]] || exec "$FIXTURE_REAL_DPKG" "$@"
      [[ "$#" == 4 && "${3:-}" == lt ]] || { echo "unexpected version comparison: $*" >&2; exit 2; }
      [[ "$(printf '%s\n' "$2" "$4" | sort -V | head -n 1)" == "$2" && "$2" != "$4" ]]
      exit
    fi
    [[ "${1:-}" == --install ]] || { echo "unexpected dpkg command: $*" >&2; exit 1; }
    for arg in "${@:2}"; do
      case "$arg" in
        *.deb) [[ "$arg" == /* && -r "$arg" ]] || { echo "offline package path must be absolute and readable: $arg" >&2; exit 1; } ;;
      esac
    done
    ;;
  rpm)
    if [[ "${1:-}" == -qf ]]; then
      if [[ -n "${FIXTURE_RPM_QUERY_LOG:-}" ]]; then printf '%s\n' "${5:-}" >> "$FIXTURE_RPM_QUERY_LOG"; fi
      if [[ -n "${FIXTURE_RPM_DENIED_PATH:-}" && "${5:-}" == "$FIXTURE_RPM_DENIED_PATH" ]]; then
        echo 'rpm: Permission denied' >&2; exit 1
      fi
      if [[ -n "${FIXTURE_RPM_OWNED_PATH:-}" && "${5:-}" == "$FIXTURE_RPM_OWNED_PATH" ]]; then
        printf 'mock-system-package\n'; exit 0
      fi
      if [[ -n "${FIXTURE_RPM_UNOWNED_PATH:-}" && "${5:-}" == "$FIXTURE_RPM_UNOWNED_PATH" ]]; then
        echo 'file is not owned by any package' >&2; exit 1
      fi
    fi
    [[ "${FIXTURE_INSTALLED:-1}" == 1 && ! -e "$FIXTURE_STATE/removed" ]]
    ;;
  stat)
    path=${@: -1}
    if [[ "${FIXTURE_STAT_SUDO_ERROR:-}" == 1 && "$path" == "${FIXTURE_ROOT_EXISTS_PATH:-}" ]]; then
      echo 'sudo: a password is required' >&2; exit 1
    fi
    if [[ -n "${FIXTURE_ROOT_EXISTS_PATH:-}" && "$path" == "$FIXTURE_ROOT_EXISTS_PATH" ]] ||
      [[ " ${FIXTURE_ROOT_EXISTS_PATHS:-} " == *" $path "* ]]; then exit 0; fi
    if [[ -n "${FIXTURE_STAT_MISSING_PATH:-}" && "$path" == "$FIXTURE_STAT_MISSING_PATH" ]]; then
      echo "stat: cannot stat '$path': No such file or directory" >&2; exit 1
    fi
    if [[ -n "${FIXTURE_SYSROOT:-}" && "$path" == /usr/* ]]; then
      args=("$@")
      args[${#args[@]}-1]="$FIXTURE_SYSROOT$path"
      exec /usr/bin/stat "${args[@]}"
    fi
    exec /usr/bin/stat "$@"
    ;;
  rm|rmdir)
    printf '%s' "$name" >> "$FIXTURE_LOG"
    printf ' %q' "$@" >> "$FIXTURE_LOG"
    printf '\n' >> "$FIXTURE_LOG"
    args=()
    for path in "$@"; do
      case "$path" in
        --|-*) args+=("$path") ;;
        "$FIXTURE_STATE"/*) args+=("$path") ;;
        /usr/*)
          [[ -n "${FIXTURE_SYSROOT:-}" ]] || { echo "refusing to delete outside test fixture: $path" >&2; exit 1; }
          args+=("$FIXTURE_SYSROOT$path")
          ;;
        /var/lib/wowtype)
          [[ "$name" == rmdir ]] || { echo "refusing to delete outside test fixture: $path" >&2; exit 1; }
          [[ -n "${FIXTURE_SYSROOT:-}" ]] || exit 1
          args+=("$FIXTURE_SYSROOT$path")
          ;;
        *) echo "refusing to delete outside test fixture: $path" >&2; exit 1 ;;
      esac
    done
    exec "/usr/bin/$name" "${args[@]}"
    ;;
  unshare)
    [[ "${1:-}" == --net && "${2:-}" == -- ]] || { echo 'offline transaction did not use a network namespace' >&2; exit 1; }
    printf 'unshare %s\n' "$*" >> "$FIXTURE_LOG"
    if [[ "${FIXTURE_UNSHARE_FAIL:-}" == 1 ]]; then
      echo 'unshare: operation not permitted' >&2
      exit 1
    fi
    shift 2
    exec "$@"
    ;;
  pacman)
    if [[ "${1:-}" == -Qq ]]; then [[ "${FIXTURE_INSTALLED:-1}" == 1 && ! -e "$FIXTURE_STATE/removed" ]]; else
      printf '%s' "$name" >> "$FIXTURE_LOG"
      printf ' %q' "$@" >> "$FIXTURE_LOG"
      printf '\n' >> "$FIXTURE_LOG"
      if [[ "${1:-}" == -R && -z "${FIXTURE_REFUSE_REMOVE:-}" ]]; then touch "$FIXTURE_STATE/removed"; fi
    fi
    ;;
  # GNOME 扩展：FIXTURE_EXTENSIONS / FIXTURE_ENABLED 是装了的、启用了的；FIXTURE_KIMPANEL=1 时软件源里有 kimpanel
  gnome-extensions)
    case "${1:-}" in
      list) if [[ "${2:-}" == --enabled ]]; then printf '%s' "${FIXTURE_ENABLED:-}"; else printf '%s' "${FIXTURE_EXTENSIONS:-}"; fi ;;
      *) printf 'gnome-extensions %s\n' "$*" >> "$FIXTURE_LOG"; exit "${FIXTURE_ENABLE_EXIT:-0}" ;;
    esac
    ;;
  apt-cache) [[ -n "${FIXTURE_KIMPANEL:-}" ]] ;;
  gsettings)
    printf 'gsettings %s\n' "$*" >> "$FIXTURE_LOG"
    [[ "${1:-}" != get ]] || printf '%s\n' "${FIXTURE_GSETTINGS:-@as []}"
    ;;
  im-config) [[ "${1:-}" != -m ]] || printf 'fcitx5\nfcitx5\n' ;;
  installer)
    printf 'installer' >> "$FIXTURE_LOG"
    printf ' %q' "$@" >> "$FIXTURE_LOG"
    printf '\n' >> "$FIXTURE_LOG"
    if [[ -z "${FIXTURE_MACOS_NO_PAYLOAD:-}" ]]; then
      app="$HOME/Library/Input Methods/WowType.app/Contents/MacOS"
      mkdir -p "$app"
      name=${2##*/}
      version=${name#WowType-}
      printf '%s\n' "${FIXTURE_MACOS_VERSION:-${version%-macos.pkg}}" > "$app/version"
      cat > "$app/WowType" <<'APP'
#!/usr/bin/env bash
printf 'app %q\n' "$@" >> "$FIXTURE_LOG"
case "$1" in
  --version) cat "${0%/*}/version" ;;
  --enable) exit "${FIXTURE_MACOS_ENABLE_EXIT:-0}" ;;
  *) exit 1 ;;
esac
APP
      chmod +x "$app/WowType"
    fi
    ;;
  open)
    printf 'open %s\n' "$*" >> "$FIXTURE_LOG"
    exit "${FIXTURE_MACOS_OPEN_EXIT:-0}"
    ;;
  # openSUSE 源码编译：cargo 要在解开的源码目录里跑，cmake --install 时词库要已经解到 dist/data
  cargo) [[ -f fcitx5-addon/CMakeLists.txt ]] || { echo "cargo 不在源码目录里跑：$PWD" >&2; exit 1; } ;&
  cmake)
    if [[ "$name" == cmake && "${1:-}" == --install ]]; then
      [[ -f "${2%/build}/dist/data/lexicon.tsv" ]] || { echo "词库没解到 dist/data" >&2; exit 1; }
      mkdir -p "$2"
      printf '/usr/lib/fcitx5/wowtype.so\n/usr/share/wowtype/data/lexicon.tsv\n' > "$2/install_manifest.txt"
    fi
    ;&
  apt|apt-get|pacman|dnf|zypper|wowtype-config)
    if [[ "$name" == apt-get && "${FIXTURE_REQUIRE_TRANSACTION_CONFIRMATION:-}" == 1 && "$*" == *'remove wowtype'* ]]; then
      if [[ -n "${FIXTURE_TRANSACTION_READY_FILE:-}" ]]; then : > "$FIXTURE_TRANSACTION_READY_FILE"; fi
      IFS= read -r confirmation || { echo 'APT did not receive a transaction confirmation' >&2; exit 1; }
      [[ "$confirmation" =~ ^[Yy]$ ]] || { echo 'APT transaction was not confirmed' >&2; exit 1; }
    fi
    if [[ "$name" == apt-get && "$*" == *'--no-download'* ]]; then
      for arg in "$@"; do
        case "$arg" in
          *.deb) [[ "$arg" == /* && -r "$arg" ]] || { echo "offline package path must be absolute and readable: $arg" >&2; exit 1; } ;;
        esac
      done
    fi
    if [[ "$name" == apt-get && "$*" == *'--simulate'* ]]; then
      printf '%s' "$name" >> "$FIXTURE_LOG"
      printf ' %q' "$@" >> "$FIXTURE_LOG"
      printf '\n' >> "$FIXTURE_LOG"
      if [[ -n "${FIXTURE_APT_DEB_ARGS_LOG:-}" ]]; then
        for arg in "$@"; do case "$arg" in *.deb) printf '%s\0' "$arg" >> "$FIXTURE_APT_DEB_ARGS_LOG" ;; esac; done
        printf '\0' >> "$FIXTURE_APT_DEB_ARGS_LOG"
      fi
      for arg in "$@"; do
        case "${arg##*/}" in
          wowtype-data-rime-ice_*.deb) printf 'Inst wowtype-data-rime-ice (local)\nConf wowtype-data-rime-ice (local)\n' ;;
          wowtype_*.deb) printf 'Inst wowtype (local)\nConf wowtype (local)\n' ;;
        esac
      done
      [[ -z "${FIXTURE_MISSING_DEPENDENCY:-}" ]] || printf 'Inst %s (offline cache)\n' "$FIXTURE_MISSING_DEPENDENCY"
      [[ -z "${FIXTURE_UNCONFIGURED_DEPENDENCY:-}" ]] || printf 'Conf %s (unpacked)\n' "$FIXTURE_UNCONFIGURED_DEPENDENCY"
      exit 0
    fi
    printf '%s' "$name" >> "$FIXTURE_LOG"
    printf ' %q' "$@" >> "$FIXTURE_LOG"
    printf '\n' >> "$FIXTURE_LOG"
    case "$name:$*" in
      apt-get:*remove*|dnf:*remove*|zypper:remove*) [[ -n "${FIXTURE_REFUSE_REMOVE:-}" ]] || touch "$FIXTURE_STATE/removed" ;;
    esac
    # wowtype-config --setup 的退出码：0 好了、2 要注销重新登录、3 刚重启了 fcitx5、4 还差一步、1 出错
    [[ "$name $*" != "wowtype-config --setup"* ]] || exit "${FIXTURE_SETUP_EXIT:-0}"
    ;;
  *) printf '意外命令：%s\n' "$name" >&2; exit 1 ;;
esac
MOCK
chmod +x "$work/bin/mock"
for name in sudo curl apt apt-get pacman dnf zypper cargo cmake pgrep shasum im-config wowtype-config installer open gnome-extensions apt-cache gsettings dpkg-query dpkg-deb dpkg rpm stat rm rmdir unshare; do
  ln -s mock "$work/bin/$name"
done

test_arch=x86_64
test_version=v0.3.8
test_system=Linux
test_no_switch=1
test_desktop=
test_base="file://$work/assets"
test_source="file://$work/source.tar.gz"
test_mirror=
test_tmp=
export FIXTURE_REAL_DPKG="$real_dpkg" FIXTURE_APT_DEB_ARGS_LOG="$work/APT本地DEB参数记录.log"
count=0
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
pass() { count=$((count + 1)); printf 'ok %s - %s\n' "$count" "$*"; }
assert_apt_deb_args() {
  python3 - "$FIXTURE_APT_DEB_ARGS_LOG" "$@" <<'PY'
import os
import sys

data = open(sys.argv[1], "rb").read()
base = os.path.normpath(os.path.abspath(sys.argv[2]))
expected = set(sys.argv[3:])
for record in data.split(b"\0\0"):
    paths = [os.fsdecode(arg) for arg in record.split(b"\0") if arg]
    if len(paths) == len(expected) and all(os.path.isabs(path) for path in paths):
        normalized = [os.path.normpath(path) for path in paths]
        try:
            under_base = all(os.path.commonpath((base, path)) == base for path in normalized)
        except ValueError:
            under_base = False
        if under_base and {os.path.basename(path) for path in normalized} == expected:
            raise SystemExit(0)
raise SystemExit(f"APT did not receive the expected local DEBs as separate absolute arguments: {data!r}")
PY
}
if env PATH="$work/bin:$PATH" FIXTURE_LOG="$work/commands" FIXTURE_STATE="$work" \
  "$work/bin/rm" -f -- /usr/local/bin/wowtype-test-guard > "$work/output" 2>&1; then
  fail 'test rm wrapper allowed deletion outside its fixture'
fi
grep -Fq 'refusing to delete outside test fixture' "$work/output" || fail 'test rm wrapper did not explain blocked host deletion'
pass 'installer test delete shim refuses paths outside its fixture'
# macOS 自带的 bash 3.2 在 UTF-8 下把变量名后面紧跟的全角字符（比如全角括号）当成变量名的一部分（set -u 时直接报
# unbound variable）。变量后面紧跟非 ASCII 字符的一律要写成 ${version}。CI 的 bash 5 复现不了，只能这样查。
bad=$(cd "$root" && git ls-files -z '*.sh' macos/pkg/scripts | xargs -0 perl -ne 'print "$ARGV:$.: $_" if /\$[A-Za-z_]\w*[^\x00-\x7f]/; close ARGV if eof' || true)
[[ -z "$bad" ]] || fail "变量后面紧跟中文要加花括号（macOS 的 bash 3.2 会报 unbound variable）：
$bad"

run() {
  local -a session=()
  if [[ "${test_session:-}" == 1 ]]; then session=(setsid --wait); fi
  "${session[@]}" env -u SUDO_USER TMPDIR="${test_tmp:-$work}" PATH="$work/bin:$PATH" \
    FIXTURE_LOG="$work/commands" FIXTURE_FETCH_LOG="$work/fetches" FIXTURE_STATE="$work" FIXTURE_SYSROOT="$work/sysroot" \
    WOWTYPE_SYSTEM="$test_system" WOWTYPE_OS_RELEASE="$work/os-release" WOWTYPE_LSB_RELEASE="$work/lsb-release" WOWTYPE_VENDOR_MARKERS="$work/vendor-markers" WOWTYPE_ARCH="$test_arch" \
    WOWTYPE_VERSION="$test_version" WOWTYPE_REPO=Gloridust/WowType \
    WOWTYPE_BASE_URL="$test_base" WOWTYPE_SOURCE_URL="$test_source" WOWTYPE_YES=1 \
    WOWTYPE_OFFLINE_DIR="$test_offline_dir" \
    WOWTYPE_GITHUB_MIRROR="$test_mirror" FIXTURE_MIRROR=https://mirror.test/ \
    FIXTURE_ASSETS="$work/assets" FIXTURE_SOURCE="$work/source.tar.gz" \
    FIXTURE_OLD_MANIFEST="${FIXTURE_OLD_MANIFEST:-}" FIXTURE_CAPTURE_MANIFEST="${FIXTURE_CAPTURE_MANIFEST:-}" \
    FIXTURE_REQUIRE_TRANSACTION_CONFIRMATION="${test_require_transaction_confirmation:-}" \
    WOWTYPE_NO_IM_CONFIG="$test_no_switch" WOWTYPE_NO_RESTART="$test_no_switch" XDG_CURRENT_DESKTOP="$test_desktop" \
    HOME="$work/home" \
    bash "$root/install.sh" "$@"
}
run_no_tty() { test_session=1 run "$@"; }
run_with_tty() {
  python3 -c 'import errno, os, pty, select, signal, sys, time
tty_input = sys.argv[1].encode()
timeout = float(sys.argv[2])
command = sys.argv[3:]
pid, master = pty.fork()
if pid == 0:
    null_fd = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null_fd, 0)
    os.close(null_fd)
    os.execvp(command[0], command)
os.write(master, tty_input)
status = None
captured = bytearray()
deadline = time.monotonic() + timeout
while True:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        sys.stdout.buffer.write(b"\nPTY helper timed out; captured output follows:\n" + captured)
        sys.stdout.buffer.flush()
        try:
            os.killpg(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            _, status = os.waitpid(pid, 0)
        except ChildProcessError:
            pass
        os.close(master)
        sys.exit(124)
    ready, _, _ = select.select([master], [], [], min(0.1, remaining))
    if ready:
        try:
            output = os.read(master, 4096)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not output:
            break
        captured.extend(output)
        sys.stdout.buffer.write(output)
        sys.stdout.buffer.flush()
    else:
        finished, child_status = os.waitpid(pid, os.WNOHANG)
        if finished:
            status = child_status
            break
if status is None:
    _, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))' "${test_tty_input:-y}" "${test_tty_timeout:-10}" \
    env -u SUDO_USER TMPDIR="$work" PATH="$work/bin:$PATH" \
    FIXTURE_LOG="$work/commands" FIXTURE_STATE="$work" \
    FIXTURE_SYSROOT="$work/sysroot" \
    FIXTURE_REQUIRE_TRANSACTION_CONFIRMATION="${test_require_transaction_confirmation:-}" \
  FIXTURE_TRANSACTION_READY_FILE="${test_transaction_ready_file:-}" \
    WOWTYPE_SYSTEM="$test_system" WOWTYPE_OS_RELEASE="$work/os-release" WOWTYPE_LSB_RELEASE="$work/lsb-release" WOWTYPE_VENDOR_MARKERS="$work/vendor-markers" WOWTYPE_ARCH="$test_arch" \
    WOWTYPE_REPO=Gloridust/WowType WOWTYPE_YES="${test_yes:-}" HOME="$work/home" \
    bash "$root/install.sh" "$@"
}
reset() {
  : > "$work/commands"
  : > "$work/fetches"
  rm -f "$work/assets/"* "$work/source.tar.gz"
  test_arch=x86_64
  test_version=v0.3.8
  test_system=Linux
  test_session=
  test_tty_input=y
  test_tty_timeout=10
  test_yes=1
  test_require_transaction_confirmation=
  test_transaction_ready_file=
  test_no_switch=1
  test_desktop=
  test_base="file://$work/assets"
  test_source="file://$work/source.tar.gz"
  test_mirror=
  test_tmp=
  test_offline_dir=
  unset FIXTURE_SETUP_EXIT FIXTURE_EXTENSIONS FIXTURE_ENABLED FIXTURE_KIMPANEL FIXTURE_ENABLE_EXIT FIXTURE_GSETTINGS
  unset FIXTURE_DIRECT_DOWN FIXTURE_MIRROR_FOLLOWS
  unset FIXTURE_UNSHARE_FAIL FIXTURE_MISSING_DEPENDENCY FIXTURE_UNCONFIGURED_DEPENDENCY
  unset FIXTURE_SUDO_RUNCWD FIXTURE_SUDO_LOG
  unset FIXTURE_INSTALLED FIXTURE_REFUSE_REMOVE FIXTURE_OLD_MANIFEST FIXTURE_CAPTURE_MANIFEST
  rm -f "$work/removed" "$work/transaction-ready" "$work/rpm-queries" "$work/APT本地DEB参数记录.log"
  unset FIXTURE_MACOS_NO_PAYLOAD FIXTURE_MACOS_VERSION FIXTURE_MACOS_ENABLE_EXIT FIXTURE_MACOS_OPEN_EXIT
  rm -rf "$work/vendor-markers" "$work/home/Library/Input Methods/WowType.app"
  mkdir -p "$work/vendor-markers"
  : > "$work/lsb-release"
  printf '%s\n' "$1" > "$work/os-release"
}
asset() {
  printf 'WowType fixture for %s\n' "$1" > "$work/assets/$1"
  (cd "$work/assets" && sha256sum "$1") >> "$work/assets/SHA256SUMS"
}
plan() {
  reset "$1"
  local result
  result=$(run --print-plan) || fail "计划失败：$1"
  [[ "$result" == *"$2"* ]] || fail "包选择错误：$result"
  [[ "$result" == *"包管理器：$3"* ]] || fail "包管理器错误：$result"
  [[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail '--print-plan 有副作用'
  pass "$4"
}
rejected() {
  reset "$1"
  if run --print-plan > "$work/output" 2>&1; then fail "不应支持：$1"; fi
  grep -Fq "$2" "$work/output" || fail "缺少有效指引：$(cat "$work/output")"
  [[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail '拒绝平台时有副作用'
  pass "$3"
}
assert_log() { grep -Fq -- "$1" "$work/commands" || fail "缺少命令：$1"; }
assert_no_install() {
  if grep -Eq '^(apt|apt-get|pacman|dnf|zypper|cargo|cmake|installer) ' "$work/commands"; then fail '校验失败仍运行包管理器'; fi
}

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
missing_source_path=/usr/share/wowtype/test-retry-missing
unowned_source_path=/usr/local/share/wowtype-test/unowned-file
rpm_source_path=/usr/local/share/wowtype-test/system-file
mkdir -p "$work/sysroot/usr/local/share/wowtype-test"
printf 'source install file\n' > "$work/sysroot$unowned_source_path"
printf 'rpm owned file\n' > "$work/sysroot$rpm_source_path"
printf '%s\n' "$missing_source_path" "$unowned_source_path" "$rpm_source_path" > "$work/partial-uninstall-manifest"
(
  export PATH="$work/bin:$PATH" FIXTURE_LOG="$work/commands" FIXTURE_STATE="$work" FIXTURE_SYSROOT="$work/sysroot"
  export FIXTURE_STAT_MISSING_PATH="$missing_source_path"
  export FIXTURE_SUDO_LOG="$work/source-uninstall-sudo.log"
  export FIXTURE_RPM_UNOWNED_PATH="$unowned_source_path" FIXTURE_RPM_OWNED_PATH="$rpm_source_path"
  export FIXTURE_RPM_QUERY_LOG="$work/rpm-queries"
  source "$root/install.sh"
  SUDO=("$work/bin/sudo")
  uninstall_source_install "$work/partial-uninstall-manifest"
) > "$work/output" 2>&1 || fail "openSUSE partial uninstall retry: $(cat "$work/output")"
grep -Fq "rm -f -- $unowned_source_path" "$work/commands" || fail 'retry did not remove remaining unowned source file'
if grep -Fq "rm -f -- $missing_source_path" "$work/commands"; then fail 'retry attempted to delete an already missing file'; fi
if grep -Fq "rm -f -- $rpm_source_path" "$work/commands"; then fail 'retry attempted to delete an RPM-owned file'; fi
grep -Fxq "$rpm_source_path" "$work/rpm-queries" || fail 'retry did not check RPM ownership for the fixture package path'
[[ ! -e "$work/sysroot$unowned_source_path" ]] || fail 'retry did not remove the fixture source file'
[[ -e "$work/sysroot$rpm_source_path" ]] || fail 'retry removed the fixture RPM-owned file'
[[ ! -e "$work/sysroot$missing_source_path" ]] || fail 'missing fixture path unexpectedly exists'
pass 'openSUSE source uninstall retry skips missing paths and preserves RPM-owned files'
[[ $(wc -l < "$work/source-uninstall-sudo.log") -eq 1 ]] || fail 'source uninstall did not use one sudo transaction'
pass 'openSUSE source uninstall checks and removes the manifest in one sudo transaction'

unreadable_path=/usr/local/share/wowtype/inaccessible-file
printf '%s\n' "$unreadable_path" > "$work/inaccessible-uninstall-manifest"
if (
  export PATH="$work/bin:$PATH" FIXTURE_LOG="$work/commands" FIXTURE_STATE="$work"
  export FIXTURE_ROOT_EXISTS_PATH="$unreadable_path" FIXTURE_RPM_DENIED_PATH="$unreadable_path"
  source "$root/install.sh"
  SUDO=("$work/bin/sudo")
  uninstall_source_install "$work/inaccessible-uninstall-manifest"
) > "$work/output" 2>&1; then
  fail 'inaccessible source path was treated as absent'
fi
grep -Fq '无法确认 RPM 软件包' "$work/output" || fail "access error did not stop source uninstall: $(cat "$work/output")"
[[ -s "$work/inaccessible-uninstall-manifest" ]] || fail 'source uninstall removed the manifest after an access error'
pass 'openSUSE source uninstall preserves the manifest when path ownership cannot be checked'

printf '%s\n' "$unreadable_path" > "$work/sudo-failure-uninstall-manifest"
sudo_failure_commands="$work/sudo-failure-commands"
: > "$sudo_failure_commands"
if (
  export PATH="$work/bin:$PATH" FIXTURE_LOG="$sudo_failure_commands" FIXTURE_STATE="$work"
  export FIXTURE_ROOT_EXISTS_PATH="$unreadable_path" FIXTURE_STAT_SUDO_ERROR=1
  source "$root/install.sh"
  SUDO=("$work/bin/sudo")
  uninstall_source_install "$work/sudo-failure-uninstall-manifest"
) > "$work/output" 2>&1; then
  fail 'sudo failure was treated as a missing path'
fi
grep -Fq 'a password is required' "$work/output" || fail "sudo failure reason was lost: $(cat "$work/output")"
[[ -s "$work/sudo-failure-uninstall-manifest" ]] || fail 'source uninstall removed the manifest after sudo failed'
if grep -Fq "rm -f -- $work/sudo-failure-uninstall-manifest" "$sudo_failure_commands"; then
  fail 'source uninstall requested removal of the manifest after sudo failed'
fi
pass 'openSUSE source uninstall preserves the manifest when sudo path inspection fails'

plan $'ID=ubuntu\nVERSION_ID="22.04"' wowtype_0.3.8_ubuntu22.04_amd64.deb apt-get 'Ubuntu 22.04'
plan $'ID=linuxmint\nVERSION_ID="21.3"\nID_LIKE="ubuntu debian"\nUBUNTU_CODENAME=jammy' ubuntu22.04 apt-get 'Linux Mint 21 uses Ubuntu 22.04 base'
plan $'ID=ubuntu\nVERSION_ID="24.04"' wowtype_0.3.8_ubuntu24.04_amd64.deb apt-get 'Ubuntu 24.04'
plan $'ID=ubuntu\nVERSION_ID="24.04"\nNAME="Ubuntu (generic)"' wowtype_0.3.8_ubuntu24.04_amd64.deb apt-get 'Ubuntu display names may contain punctuation'
plan $'ID=ubuntu\nVERSION_ID="24.04"\nNAME="Ubuntu（桌面版）"' wowtype_0.3.8_ubuntu24.04_amd64.deb apt-get 'Ubuntu display names may use localized punctuation'
plan $'ID=deepin\nVERSION_ID="25"\nVERSION_CODENAME=crimson' wowtype_0.3.8_deepin25_amd64.deb apt-get 'deepin 25'
plan $'ID=deepin\nVERSION_ID="25.0.9"' wowtype_0.3.8_deepin25_amd64.deb apt-get 'deepin 25 point release'
plan $'ID=deepin\nVERSION_ID="23"\nVERSION_CODENAME=beige' wowtype_0.3.8_deepin23_amd64.deb apt-get 'deepin 23'
plan $'ID=uos\nVERSION_ID="25"' wowtype_0.3.8_uos25_amd64.deb apt-get 'UOS V25 uses an exact offline DEB target'
plan $'ID=kylin\nVERSION_ID="V11"' wowtype_0.3.8_kylin11_amd64.deb apt-get 'Kylin Desktop V11 selects its own offline package target'
plan $'ID=ubuntu\nVERSION_ID="24.04"\nNAME="Ubuntu"\nPRETTY_NAME="Ubuntu Kylin 24.04"' wowtype_0.3.8_ubuntu24.04_amd64.deb apt-get 'Ubuntu Kylin PRETTY_NAME is detected with a generic NAME'
reset $'ID=ubuntu\nVERSION_ID="24.04"\nNAME="Ubuntu"\nPRETTY_NAME="Ubuntu 24.04"'
printf 'DISTRIB_ID=UbuntuKylin\nDISTRIB_DESCRIPTION="Ubuntu Kylin 24.04"\n' > "$work/lsb-release"
result=$(run --print-plan) || fail "Ubuntu Kylin local marker plan failed: $(cat "$work/output")"
[[ "$result" == *'网络策略：强制离线'* ]] || fail "Ubuntu Kylin local marker did not enable offline mode: $result"
[[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail 'Ubuntu Kylin plan accessed the network or package manager'
pass 'Ubuntu Kylin LSB marker enables offline mode when os-release NAME is generic'
for marker in deepin-version kylin-release .kyinfo uos-release uniontechos-release; do
  reset $'ID=ubuntu\nVERSION_ID="24.04"'
  touch "$work/vendor-markers/$marker"
  if run --print-plan > "$work/output" 2>&1; then fail "vendor marker $marker selected a generic package"; fi
  grep -Fq '系统厂商标识与 os-release 不一致' "$work/output" || fail "vendor marker $marker did not reject ambiguous identity"
  if run > "$work/output" 2>&1; then fail "vendor marker $marker allowed installation without offline media"; fi
  [[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail "vendor marker $marker allowed network or package operations"
done
pass 'vendor markers enforce offline mode even with a generic distribution ID'
reset $'ID=debian\nVERSION_ID="13"'
printf 'DISTRIB_ID=UbuntuKylin\n' > "$work/lsb-release"
if run --print-plan > "$work/output" 2>&1; then fail 'generic ID bypassed Ubuntu Kylin LSB marker'; fi
grep -Fq '系统厂商标识与 os-release 不一致' "$work/output" || fail 'ambiguous Ubuntu Kylin identity was not rejected'
if [[ "$(uname -s)" == Linux ]]; then
  reset $'ID=ubuntu\nVERSION_ID="24.04"'
  touch "$work/vendor-markers/kylin-release"
  test_system=Darwin
  if run --print-plan > "$work/output" 2>&1; then fail 'platform fixture bypassed the actual Linux offline policy'; fi
  grep -Fq '不能通过测试参数切换安装平台' "$work/output" || fail 'missing platform override rejection'
fi
pass 'offline markers cannot be bypassed by generic identity or platform fixtures'
plan $'ID=ubuntu\nVERSION_ID="24.04"\nNAME="Ubuntu"\nPRETTY_NAME="Ubuntu 24.04"' wowtype_0.3.8_ubuntu24.04_amd64.deb apt-get 'generic Ubuntu remains online-compatible'
rejected $'ID=uos\nVERSION_ID="20"' '尚未验证' 'UOS 20 remains outside the V25 offline target'
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
asset wowtype-data-rime-ice_0.3.3_all.deb
test_offline_dir="$work/assets"
mkdir -p "$work/sudo-runcwd"
export FIXTURE_SUDO_RUNCWD="$work/sudo-runcwd" FIXTURE_SUDO_LOG="$work/sudo.log"
run > "$work/output" 2>&1 || fail "UOS offline install: $(cat "$work/output")"
if ((EUID == 0)); then
  grep -Fq 'unshare --net -- env DEBIAN_FRONTEND=noninteractive apt-get --no-download --no-install-recommends --simulate install' "$work/commands" || fail 'UOS 离线依赖预检没有启动隔离事务'
else
  grep -Fq 'unshare --net -- env DEBIAN_FRONTEND=noninteractive apt-get --no-download --no-install-recommends --simulate install' "$work/sudo.log" || fail 'UOS 离线依赖预检没有通过 sudo 启动隔离事务'
fi
unset FIXTURE_SUDO_RUNCWD FIXTURE_SUDO_LOG
assert_log 'wowtype-data-rime-ice_0.3.3_all.deb'
assert_log 'apt-get --no-download --no-install-recommends --simulate install'
assert_log 'wowtype_0.3.8_uos25_amd64.deb'
assert_log 'unshare --net -- dpkg --install'
assert_apt_deb_args "${test_tmp:-$work}" wowtype_0.3.8_uos25_amd64.deb wowtype-data-rime-ice_0.3.3_all.deb || fail 'UOS APT 依赖预检未从指定临时目录收到主包和词库包'
grep -Eq '^dpkg --install /[^ ]+/wowtype_0\.3\.8_uos25_amd64\.deb /[^ ]+/wowtype-data-rime-ice_0\.3\.3_all\.deb$' "$work/commands" || fail 'UOS 未用 dpkg 安装已校验的本地包'
if grep -Eq '^(curl|wget) |apt-get update|https?://' "$work/commands" "$work/fetches"; then fail '国产系统离线安装触发了网络操作'; fi
pass 'UOS V25 preflights dependencies and installs checksummed local DEBs without network access'
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
asset wowtype-data-rime-ice_0.3.3_all.deb
test_offline_dir="$work/assets"
test_tmp="$work/temp directory with spaces"
mkdir -p "$test_tmp"
run > "$work/output" 2>&1 || fail "UOS offline install with spaces in TMPDIR: $(cat "$work/output")"
assert_apt_deb_args "$test_tmp" wowtype_0.3.8_uos25_amd64.deb wowtype-data-rime-ice_0.3.3_all.deb || fail 'APT did not preserve both DEB arguments under TMPDIR containing spaces'
pass 'UOS offline APT receives both local DEBs when the temporary directory contains spaces'
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
asset wowtype-data-rime-ice_0.3.3_all.deb
test_offline_dir="$work/assets"
export FIXTURE_MISSING_DEPENDENCY=libgtk-4-1
if run > "$work/output" 2>&1; then fail 'UOS install proceeded with a missing offline dependency'; fi
unset FIXTURE_MISSING_DEPENDENCY
grep -Fq '缺少离线依赖：libgtk-4-1' "$work/output" || fail "缺少离线依赖时提示错误：$(cat "$work/output")"
if grep -Eq '^dpkg --install ' "$work/commands"; then fail 'UOS changed package state before dependency preflight passed'; fi
pass 'UOS offline install stops before dpkg when a dependency is unavailable'
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
test_offline_dir="$work/assets"
export FIXTURE_UNCONFIGURED_DEPENDENCY=libgtk-4-1
if run > "$work/output" 2>&1; then fail 'UOS install proceeded with an unpacked but unconfigured dependency'; fi
unset FIXTURE_UNCONFIGURED_DEPENDENCY
grep -Fq '尚未配置' "$work/output" || fail "未配置依赖提示错误：$(cat "$work/output")"
if grep -Eq '^dpkg --install ' "$work/commands"; then fail 'UOS changed package state with an unconfigured dependency'; fi
pass 'UOS offline install rejects unconfigured unpacked dependencies before dpkg'
if [[ -n "$real_dpkg_deb" ]]; then
  reset $'ID=uos\nVERSION_ID="25"'
  real_deb_root="$work/real-deb-root"
  mkdir -p "$real_deb_root/DEBIAN"
  chmod 755 "$real_deb_root/DEBIAN"
  cat > "$real_deb_root/DEBIAN/control" <<'CONTROL'
Package: wowtype
Version: 0.3.8
Architecture: amd64
Maintainer: WowType Test Fixture <fixture@example.invalid>
Depends: libgtk-4-1
Description: installer regression fixture
CONTROL
  real_deb_name=wowtype_0.3.8_uos25_amd64.deb
  "$real_dpkg_deb" --build "$real_deb_root" "$work/assets/$real_deb_name" >/dev/null
  (cd "$work/assets" && sha256sum "$real_deb_name" > SHA256SUMS)
  test_offline_dir="$work/assets"
  export FIXTURE_REAL_DPKG_DEB="$real_dpkg_deb" FIXTURE_UNCONFIGURED_DEPENDENCY=libgtk-4-1
  if run > "$work/output" 2>&1; then fail 'installer accepted an actual DEB with an unconfigured dependency'; fi
  unset FIXTURE_REAL_DPKG_DEB FIXTURE_UNCONFIGURED_DEPENDENCY
  grep -Fq '尚未配置' "$work/output" || fail "真实 DEB 未配置依赖提示错误：$(cat "$work/output")"
  if grep -Eq '^dpkg --install ' "$work/commands"; then fail 'installer changed package state for an actual DEB with an unconfigured dependency'; fi
  pass 'actual DEB metadata is checked and unconfigured dependencies stop before dpkg'
else
  printf 'skip - actual DEB metadata regression requires dpkg-deb (available on the GitHub Ubuntu runner)\n'
fi
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
test_offline_dir="$work/assets"
export FIXTURE_INSTALLED_VERSION=0.3.9
if run > "$work/output" 2>&1; then fail 'UOS install downgraded a newer installed WowType'; fi
unset FIXTURE_INSTALLED_VERSION
grep -Fq '意外降级' "$work/output" || fail "降级保护提示错误：$(cat "$work/output")"
if grep -Eq '^dpkg --install ' "$work/commands"; then fail 'UOS started dpkg before rejecting a downgrade'; fi
pass 'UOS offline install prevents downgrading an installed WowType package'
reset $'ID=uos\nVERSION_ID="25"'
asset wowtype_0.3.8_uos25_amd64.deb
test_offline_dir="$work/assets"
export FIXTURE_UNSHARE_FAIL=1
if run > "$work/output" 2>&1; then fail 'offline install continued without network namespace isolation'; fi
unset FIXTURE_UNSHARE_FAIL
if grep -Eq '^(apt|apt-get) ' "$work/commands"; then fail 'offline package manager ran after namespace creation failed'; fi
grep -Fq 'operation not permitted' "$work/output" || fail 'network namespace failure reason was hidden'
pass 'offline install stops when network namespace creation is denied'
reset $'ID=uos\nVERSION_ID="25"'
if run > "$work/output" 2>&1; then fail 'UOS install without offline media proceeded'; fi
grep -Fq '强制离线' "$work/output" || fail "缺少离线安装提示：$(cat "$work/output")"
[[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail '国产系统缺少本地包时发生了网络或包管理器调用'
pass 'Chinese distribution refuses online installation when offline media is absent'
reset $'ID=uos\nVERSION_ID="25"'
test_mirror=https://mirror.invalid/
if run --offline-dir "$work/assets" > "$work/output" 2>&1; then fail 'Chinese installation accepted a proxy exception'; fi
grep -Fq '强制离线' "$work/output" || fail "代理例外未被明确拒绝：$(cat "$work/output")"
[[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail '拒绝代理时发生了网络操作'
pass 'Chinese offline policy rejects proxy configuration even with local packages'
plan $'ID=uos\nVERSION_ID="2500"' wowtype_0.3.8_uos25_amd64.deb apt-get 'UOS V25 build number resolves to the same offline target'
plan $'ID=ubuntu\nVERSION_ID="26.04"' wowtype_0.3.8_ubuntu26.04_amd64.deb apt-get 'Ubuntu 26.04'
plan $'ID=debian\nVERSION_ID="13.1"' wowtype_0.3.8_debian13_amd64.deb apt-get 'Debian 13 point release'
plan $'ID=linuxmint\nVERSION_ID="22.1"\nID_LIKE="ubuntu debian"\nUBUNTU_CODENAME=noble' ubuntu24.04 apt-get 'Linux Mint uses Ubuntu base'
plan $'ID=pop\nVERSION_ID="24.04"\nID_LIKE="ubuntu debian"\nVERSION_CODENAME=noble' ubuntu24.04 apt-get 'Pop!_OS uses explicit base'
plan $'ID=example\nID_LIKE=debian\nDEBIAN_CODENAME=trixie' debian13 apt-get 'Debian derivative with explicit trixie base'
plan 'ID=arch' wowtype-0.3.8-1-x86_64.pkg.tar.zst pacman 'Arch Linux'
plan $'ID=endeavouros\nID_LIKE=arch' pkg.tar.zst pacman 'EndeavourOS'
plan $'ID=garuda\nID_LIKE=arch' pkg.tar.zst pacman 'Garuda'
plan $'ID=cachyos\nID_LIKE=arch' pkg.tar.zst pacman 'CachyOS'
plan $'ID=fedora\nVERSION_ID=43' wowtype-0.3.8-1.fc43.x86_64.rpm dnf 'Fedora version-specific RPM'
rejected $'ID=ubuntu\nVERSION_ID=20.04' '源码' 'Ubuntu 20.04 is not silently upgraded to a newer binary'
rejected $'ID=Deepin\nVERSION_ID="20.8"\nVERSION_CODENAME="apricot"' 'deepin 20 暂不支持' 'deepin 20 rejected with reason'
rejected $'ID=uos\nVERSION_ID="20"\nVERSION_CODENAME="eagle"' '尚未验证' 'UOS 20 rejected pending compatibility verification'
rejected $'ID=linuxmint\nVERSION_ID=22\nID_LIKE="ubuntu debian"' '基线' 'Unknown derivative base rejected'
rejected $'ID=manjaro\nID_LIKE=arch' 'package-arch.sh' 'Manjaro uses native source package'
rejected $'ID=example\nID_LIKE="arch manjaro"' 'package-arch.sh' 'Manjaro derivative rejected'
rejected $'ID=fedora\nVERSION_ID=43\nVARIANT_ID=silverblue' 'rpm-ostree' 'Silverblue uses rpm-ostree'
rejected $'ID=fedora\nVERSION_ID=43\nVARIANT_ID=sway-atomic' 'rpm-ostree' 'Fedora Atomic uses rpm-ostree'
rejected 'ID=nixos' 'flake' 'NixOS uses flake'
plan $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"\nVERSION_ID=20261120' 'WowType-0.3.8 源码' zypper 'openSUSE Tumbleweed builds from source'
rejected $'ID=opensuse-leap\nID_LIKE="suse opensuse"\nVERSION_ID=16.0' '源码' 'openSUSE Leap source guidance'
rejected $'ID=rocky\nID_LIKE="rhel centos fedora"\nVERSION_ID=9' '源码' 'RHEL derivative is not treated as Fedora'
rejected 'ID=alpine' '源码' 'Alpine source guidance'

# arm64：deb 和 rpm 有预编译包，Arch 没有
arm_plan() { # <os-release> <uname -m> <期望包名> <说明>
  reset "$1"
  test_arch=$2
  local result
  result=$(run --print-plan) || fail "计划失败：$1 $2"
  [[ "$result" == *"$3"* ]] || fail "包选择错误：$result"
  pass "$4"
}
arm_plan $'ID=ubuntu\nVERSION_ID="24.04"' aarch64 wowtype_0.3.8_ubuntu24.04_arm64.deb 'Ubuntu 24.04 arm64'
arm_plan $'ID=debian\nVERSION_ID="13"' arm64 wowtype_0.3.8_debian13_arm64.deb 'Debian 13 arm64 (uname arm64)'
arm_plan $'ID=fedora\nVERSION_ID=44' aarch64 wowtype-0.3.8-1.fc44.aarch64.rpm 'Fedora aarch64 RPM'
arm_plan $'ID=ubuntu\nVERSION_ID="22.04"' aarch64 wowtype_0.3.8_ubuntu22.04_arm64.deb 'Ubuntu 22.04 arm64'

reset $'ID=deepin\nVERSION_ID="25"'
test_arch=aarch64
if run --print-plan > "$work/output" 2>&1; then fail 'Unexpected aarch64 deepin binary'; fi
grep -Fq 'x86_64' "$work/output" || fail 'Missing deepin arch guidance'
pass 'deepin aarch64 builds from source'

reset 'ID=arch'
test_arch=aarch64
if run --print-plan > "$work/output" 2>&1; then fail 'Unexpected aarch64 Arch binary'; fi
grep -Fq 'package-arch.sh' "$work/output" || fail 'Missing Arch aarch64 guidance'
pass 'Arch aarch64 builds locally'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
result=$(run --print-plan) || fail 'openSUSE 计划失败'
[[ "$result" == *'编译依赖：'*'fcitx5-devel'*'typelib-1_0-Adw-1'* ]] || fail "openSUSE 计划没列编译依赖：$result"
[[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail 'openSUSE --print-plan 有副作用'
pass 'openSUSE plan lists zypper build dependencies'

reset $'ID=ubuntu\nVERSION_ID="24.04"'
test_arch=riscv64
if run --print-plan > "$work/output" 2>&1; then fail 'Unexpected riscv64 binary'; fi
grep -Fq '源码' "$work/output" || fail 'Missing architecture guidance'
pass 'Architecture mismatch rejected'

reset "ID=\$(touch $work/unexpected)"
if run --print-plan > "$work/output" 2>&1; then fail 'Unsafe os-release accepted'; fi
[[ ! -e "$work/unexpected" ]] || fail 'os-release shell code executed'
pass 'os-release is parsed as data'

reset 'ID=arch'
test_version=
result=$(run --print-plan)
[[ "$result" == *'wowtype-<版本>-1-x86_64.pkg.tar.zst'* && ! -s "$work/fetches" ]] || fail 'Default plan needs network'
pass 'Plan with unspecified version stays offline'

# 管道入口没有 BASH_SOURCE[0]；--help 仍应在入口守卫后正常执行。
result=$(cat "$root/install.sh" | env WOWTYPE_SYSTEM=Linux bash -s -- --help) || fail 'install.sh from stdin failed under nounset'
[[ "$result" == *'用法：bash install.sh'* ]] || fail 'stdin help did not reach main'
pass 'install.sh supports execution from stdin'

reset $'ID=ubuntu\nVERSION_ID=24.04'
asset wowtype_0.3.8_ubuntu24.04_amd64.deb
asset wowtype-data-rime-ice_20260101_all.deb
run > "$work/output" 2>&1 || fail "apt install: $(cat "$work/output")"
assert_log 'apt-get update -qq'
assert_log 'apt-get install -y'
assert_log 'fcitx5-config-qt fcitx5-frontend-all im-config'
assert_log 'python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1'
assert_log 'wowtype_0.3.8_ubuntu24.04_amd64.deb'
assert_log 'wowtype-data-rime-ice_20260101_all.deb'
assert_log 'wowtype-config --setup --yes --no-im-config --no-restart'
pass 'APT installs verified local packages and legacy data'

reset $'ID=ubuntu\nVERSION_ID=24.04'
asset wowtype_0.3.8_ubuntu24.04_amd64.deb
printf '#!/bin/sh\nexit 0\n' > "$work/bin/fc-list"
chmod +x "$work/bin/fc-list"
run > "$work/output" 2>&1 || fail "apt install without Chinese fonts: $(cat "$work/output")"
grep -Fq '未检测到中文字体' "$work/output" || fail '缺少中文字体时没有提示'
pass 'Missing Chinese fonts are reported after installation'

reset $'ID=ubuntu\nVERSION_ID=22.04'
asset wowtype_0.3.8_ubuntu22.04_amd64.deb
run > "$work/output" 2>&1 || fail "apt install 22.04: $(cat "$work/output")"
assert_log 'fcitx5-config-qt fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5 im-config'
if grep -Fq 'fcitx5-frontend-all' "$work/commands"; then fail '22.04 没有 fcitx5-frontend-all'; fi
assert_log 'wowtype_0.3.8_ubuntu22.04_amd64.deb'
pass 'Ubuntu 22.04 installs the frontends it has'

reset $'ID=deepin\nVERSION_ID=25\nVERSION_CODENAME=crimson'
asset wowtype_0.3.8_deepin25_amd64.deb
test_offline_dir="$work/assets"
run > "$work/output" 2>&1 || fail "apt install deepin: $(cat "$work/output")"
assert_log 'apt-get --no-download --no-install-recommends --simulate install'
assert_log 'wowtype_0.3.8_deepin25_amd64.deb'
assert_apt_deb_args "${test_tmp:-$work}" wowtype_0.3.8_deepin25_amd64.deb || fail 'Deepin APT 依赖预检未从指定临时目录收到本地包'
grep -Eq '^dpkg --install /[^ ]+/wowtype_0\.3\.8_deepin25_amd64\.deb$' "$work/commands" || fail 'Deepin 未用 dpkg 安装已校验的本地包'
assert_log 'wowtype-config --setup --yes --no-im-config --no-restart'
[[ ! -s "$work/fetches" ]] || fail 'deepin offline install attempted a download'
grep -Fq '升级时请用授权离线介质' "$work/output" || fail 'offline install did not explain how to upgrade'
if grep -Fq '新版本会自动提醒' "$work/output"; then fail 'offline install advertised automatic updates'; fi
pass 'deepin preflights dependencies, installs its checksummed local package, and retains its IM setup'

# 输入法框架、输入法列表交给 wowtype-config --setup：不设 WOWTYPE_NO_* 时不带对应的选项，退出码决定最后的提示
reset $'ID=ubuntu\nVERSION_ID=24.04'
asset wowtype_0.3.8_ubuntu24.04_amd64.deb
test_no_switch=
export FIXTURE_SETUP_EXIT=2
run > "$work/output" 2>&1 || fail "setup relogin: $(cat "$work/output")"
grep -Eq '^wowtype-config --setup --yes$' "$work/commands" || fail "--setup 的选项不对：$(cat "$work/commands")"
grep -Fq '注销并重新登录' "$work/output" || fail "缺少注销提示：$(cat "$work/output")"
FIXTURE_SETUP_EXIT=3 run > "$work/output" 2>&1 || fail "setup restarted: $(cat "$work/output")"
grep -Fq 'Chromium/Electron' "$work/output" || fail "缺少重启提示：$(cat "$work/output")"
FIXTURE_SETUP_EXIT=1 run > "$work/output" 2>&1 || fail "setup failed 时安装不该失败：$(cat "$work/output")"
grep -Fq '一键设置' "$work/output" || fail "缺少一键设置提示：$(cat "$work/output")"
pass 'Setup is delegated to wowtype-config --setup'

reset $'ID=deepin\nVERSION_ID=25\nVERSION_CODENAME=crimson'
asset wowtype_0.3.8_deepin25_amd64.deb
test_offline_dir="$work/assets"
test_no_switch=
run > "$work/output" 2>&1 || fail "deepin setup: $(cat "$work/output")"
grep -Eq '^wowtype-config --setup --yes --no-im-config$' "$work/commands" || fail "deepin 不该切输入法框架：$(cat "$work/commands")"
pass 'deepin setup never switches the IM framework'

# GNOME：软件源里有 kimpanel 就装上并启用；没有的只给链接；装了没启用的只启用
reset $'ID=debian\nVERSION_ID=13'
asset wowtype_0.3.8_debian13_amd64.deb
test_desktop=ubuntu:GNOME
export FIXTURE_KIMPANEL=1 FIXTURE_ENABLE_EXIT=1 FIXTURE_GSETTINGS="['ding@rastersoft.com']"
run > "$work/output" 2>&1 || fail "kimpanel: $(cat "$work/output")"
assert_log 'apt-get install -y gnome-shell-extension-kimpanel'
assert_log 'gnome-extensions enable kimpanel@kde.org'
assert_log "gsettings set org.gnome.shell enabled-extensions ['ding@rastersoft.com', 'kimpanel@kde.org']"
grep -Fq '注销并重新登录' "$work/output" || fail "装了扩展要提示重新登录：$(cat "$work/output")"
pass 'GNOME installs and enables kimpanel from the distro repository'

reset $'ID=ubuntu\nVERSION_ID=24.04'
asset wowtype_0.3.8_ubuntu24.04_amd64.deb
test_desktop=ubuntu:GNOME
run > "$work/output" 2>&1 || fail "kimpanel link: $(cat "$work/output")"
if grep -q 'kimpanel' "$work/commands"; then fail "软件源里没有 kimpanel 时不该装：$(cat "$work/commands")"; fi
grep -Fq 'extensions.gnome.org/extension/261' "$work/output" || fail "缺少扩展链接：$(cat "$work/output")"
pass 'GNOME without a kimpanel package keeps the link'

reset $'ID=ubuntu\nVERSION_ID=24.04'
asset wowtype_0.3.8_ubuntu24.04_amd64.deb
test_desktop=GNOME
export FIXTURE_EXTENSIONS=$'kimpanel@kde.org\n'
run > "$work/output" 2>&1 || fail "kimpanel enable: $(cat "$work/output")"
assert_log 'gnome-extensions enable kimpanel@kde.org'
if grep -q 'apt-get install -y gnome-shell' "$work/commands"; then fail '装了的扩展不该再装'; fi
export FIXTURE_ENABLED=$'kimpanel@kde.org\n'
: > "$work/commands"
run > "$work/output" 2>&1 || fail "kimpanel enabled: $(cat "$work/output")"
if grep -q 'gnome-extensions\|gsettings' "$work/commands"; then fail '已经启用了不该再动'; fi
pass 'GNOME only enables an installed kimpanel when needed'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
asset wowtype-data-rime-ice_20260101_all.deb
run > "$work/output" 2>&1 || fail "pacman install: $(cat "$work/output")"
assert_log 'pacman -S --needed --noconfirm'
if grep -q 'pacman -Syu' "$work/commands"; then fail 'installer ran a full system upgrade'; fi
assert_log 'python-gobject gtk4 libadwaita'
assert_log 'pacman -U --noconfirm'
if grep -q 'wowtype-data-rime-ice' "$work/fetches"; then fail 'Arch fetched a Debian data package'; fi
pass 'Pacman installs GUI dependencies and local package without -Syu'

reset $'ID=fedora\nVERSION_ID=43'
asset wowtype-0.3.8-1.fc43.x86_64.rpm
run > "$work/output" 2>&1 || fail "dnf install: $(cat "$work/output")"
assert_log 'dnf install -y'
assert_log 'wowtype-0.3.8-1.fc43.x86_64.rpm'
assert_log 'fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5 fcitx5-qt6'
pass 'DNF installs exact Fedora RPM and GTK/Qt frontends'

# --uninstall requires a control TTY; run these cases in a new session even if the test runner has a terminal.
reset $'ID=ubuntu\nVERSION_ID=24.04'
if printf 'y\n' | run_no_tty --uninstall > "$work/output" 2>&1; then fail 'APT uninstall accepted piped confirmation without a control TTY'; fi
grep -Fq '需要交互式控制终端' "$work/output" || fail "APT uninstall did not explain the TTY requirement: $(cat "$work/output")"
if grep -Fq 'apt-get -o APT::Get::Assume-Yes=false remove wowtype' "$work/commands"; then fail 'APT uninstall invoked the package manager without a TTY'; fi
pass 'APT uninstall rejects piped confirmation without a control TTY'

reset $'ID=ubuntu\nVERSION_ID=24.04'
test_no_switch=
test_yes=
test_tty_input=$'n\n'
if run_with_tty --uninstall > "$work/output" 2>&1; then fail 'interactive uninstall did not honor cancellation'; fi
grep -Fq '已取消卸载' "$work/output" || fail "interactive cancellation was not explained: $(cat "$work/output")"
if grep -Eq '^apt-get .* (remove|purge)( |$)' "$work/commands" || [[ -e "$work/removed" ]]; then fail 'cancelled uninstall invoked an APT removal transaction'; fi
pass 'interactive uninstall cancellation leaves the package untouched'

reset $'ID=ubuntu\nVERSION_ID=24.04'
test_no_switch=
test_yes=
test_require_transaction_confirmation=1
test_tty_input=$'y\ny\n'
run_with_tty --uninstall > "$work/output" 2>&1 || fail "interactive uninstall confirmation failed: $(cat "$work/output")"
assert_log 'apt-get -o APT::Get::Assume-Yes=false remove wowtype'
pass 'interactive uninstall sends a separate confirmation to the package manager transaction'

reset $'ID=ubuntu\nVERSION_ID=24.04'
test_yes=
test_require_transaction_confirmation=1
test_tty_input=$'y\n'
test_tty_timeout=5
test_transaction_ready_file="$work/transaction-ready"
run_with_tty --uninstall > "$work/output" 2>&1 &
pty_pid=$!
ready=0
for _ in {1..80}; do
  if [[ -e "$test_transaction_ready_file" ]]; then ready=1; break; fi
  if ! kill -0 "$pty_pid" 2>/dev/null; then break; fi
  sleep 0.05
done
if (( ! ready )); then
  wait "$pty_pid" || true
  fail 'APT timeout test never reached its transaction confirmation prompt'
fi
if wait "$pty_pid"; then fail 'PTY timeout case unexpectedly completed'; else status=$?; fi
[[ "$status" == 124 ]] || fail "PTY timeout returned unexpected status $status: $(cat "$work/output")"
grep -Fq 'PTY helper timed out' "$work/output" || fail "PTY timeout omitted captured output: $(cat "$work/output")"
pass 'interactive uninstall PTY helper bounds a stalled transaction confirmation after reaching APT prompt'

reset $'ID=uos\nVERSION_ID=25'
platform=$( (
  source "$root/install.sh"
  WOWTYPE_OS_RELEASE="$work/os-release" WOWTYPE_ARCH=x86_64
  select_platform 1
  printf '%s %s\n' "$manager" "$distro"
) ) || fail 'UOS uninstall platform detection failed'
[[ "$platform" == 'apt-get uos' ]] || fail "UOS uninstall selected the wrong package manager: $platform"
if run_no_tty --uninstall > "$work/output" 2>&1; then fail 'UOS uninstall bypassed the control TTY requirement'; fi
grep -Fq '需要交互式控制终端' "$work/output" || fail "UOS did not reach the APT uninstall path: $(cat "$work/output")"
if grep -Fq '尚未验证安装包兼容性' "$work/output"; then fail 'UOS uninstall was blocked by the installation compatibility guard'; fi
if grep -Fq 'apt-get -o APT::Get::Assume-Yes=false remove wowtype' "$work/commands"; then fail 'UOS uninstall invoked APT without a control TTY'; fi
test_yes=1
run_with_tty --uninstall > "$work/output" 2>&1 || fail "UOS uninstall did not reach its package manager: $(cat "$work/output")"
assert_log 'dpkg-query -W -f=${db:Status-Status} wowtype'
assert_log 'apt-get -o APT::Get::Assume-Yes=false remove wowtype'
if grep -Eq '^(dnf|pacman|zypper) ' "$work/commands"; then fail 'UOS uninstall was routed to a non-APT package manager'; fi
pass 'UOS V25 keeps the existing DEB uninstall path'

reset $'ID=fedora\nVERSION_ID=45'
if run_no_tty --uninstall > "$work/output" 2>&1; then fail 'DNF uninstall proceeded without a control TTY'; fi
[[ ! -s "$work/commands" ]] || fail 'DNF uninstall invoked the package manager without a TTY'
pass 'DNF uninstall rejects non-interactive package removal'

reset 'ID=arch'
if run_no_tty --uninstall > "$work/output" 2>&1; then fail 'Pacman uninstall proceeded without a control TTY'; fi
[[ ! -s "$work/commands" ]] || fail 'Pacman uninstall invoked the package manager without a TTY'
pass 'Pacman uninstall rejects non-interactive package removal'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
if run_no_tty --uninstall > "$work/output" 2>&1; then fail 'Zypper uninstall proceeded without a control TTY'; fi
[[ ! -s "$work/commands" ]] || fail 'Zypper uninstall invoked the package manager without a TTY'
pass 'Zypper uninstall rejects non-interactive package removal'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
export FIXTURE_INSTALLED=0
if run --uninstall > "$work/output" 2>&1; then fail 'openSUSE source install was reported as a successful no-op'; fi
grep -Fq '源码安装不会登记为 RPM' "$work/output" || fail "源码安装卸载提示不明确：$(cat "$work/output")"
[[ ! -s "$work/commands" ]] || fail 'openSUSE without RPM ran package manager commands'
pass 'openSUSE source installs are not misreported as absent RPM packages'

reset $'ID=fedora\nVERSION_ID=45'
export FIXTURE_INSTALLED=0
run --uninstall > "$work/output" 2>&1 || fail "uninstalled package detection: $(cat "$work/output")"
grep -Fq '程序包未安装' "$work/output" || fail "缺少未安装提示：$(cat "$work/output")"
[[ ! -s "$work/commands" ]] || fail '卸载未安装的软件包时调用了包管理器'
pass 'Uninstall is a no-op when WowType is not installed'

reset 'ID=arch'
test_version=v0.3.7
result=$(run --version 0.3.8 --print-plan) || fail 'CLI version option failed'
[[ "$result" == *'wowtype-0.3.8-1-x86_64.pkg.tar.zst'* ]] || fail "--version 未覆盖环境变量：$result"
pass 'CLI version option overrides the environment default'

# openSUSE：zypper 装编译依赖，源码用这一版 tag 的压缩包，词库用发布页上校验过的词库包
opensuse_assets() {
  mkdir -p "$work/tree/WowType-0.3.8/fcitx5-addon" "$work/tree/data"
  : > "$work/tree/WowType-0.3.8/fcitx5-addon/CMakeLists.txt"
  printf '你好\tnihao\t1\n' > "$work/tree/data/lexicon.tsv"
  tar -czf "$work/source.tar.gz" -C "$work/tree" WowType-0.3.8
  tar -czf "$work/assets/wowtype-data-rime-ice-2026.1.1.1.tar.gz" -C "$work/tree/data" lexicon.tsv
  (cd "$work/assets" && sha256sum wowtype-data-rime-ice-2026.1.1.1.tar.gz) >> "$work/assets/SHA256SUMS"
  rm -rf "$work/tree"
}
reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
opensuse_assets
asset wowtype-data-rime-ice_20260101_all.deb
run > "$work/output" 2>&1 || fail "openSUSE install: $(cat "$work/output")"
assert_log 'zypper --non-interactive refresh'
assert_log 'zypper --non-interactive install -y'
assert_log 'fcitx5-devel fcitx5-configtool fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5 fcitx5-qt6 alsa-devel'
assert_log 'python3-gobject python3-gobject-Gdk typelib-1_0-Gtk-4_0 typelib-1_0-Adw-1'
assert_log 'cargo build --release --locked -p wowtype-core'
assert_log 'cmake -S fcitx5-addon -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr'
assert_log 'cmake --install'
assert_log 'wowtype-config --setup --yes --no-im-config --no-restart'
grep -Fq "curl file://$work/source.tar.gz" "$work/fetches" || fail 'openSUSE 没下载源码包'
if grep -q 'wowtype-data-rime-ice_' "$work/fetches"; then fail 'openSUSE fetched a Debian data package'; fi
[[ "$(grep -n '^zypper .*install' "$work/commands" | cut -d: -f1)" -lt "$(grep -n '^cargo ' "$work/commands" | cut -d: -f1)" ]] ||
  fail '要先装依赖再编译'
pass 'openSUSE installs build deps with zypper and builds the release source with its lexicon'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
opensuse_assets
printf 'corruption\n' >> "$work/assets/wowtype-data-rime-ice-2026.1.1.1.tar.gz"
if run > "$work/output" 2>&1; then fail 'Corrupted openSUSE lexicon accepted'; fi
assert_no_install
pass 'openSUSE lexicon checksum mismatch prevents zypper and the build'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
asset wowtype-0.3.8-1.fc43.x86_64.rpm
if run > "$work/output" 2>&1; then fail 'openSUSE release without a lexicon tarball accepted'; fi
grep -Fq '词库包' "$work/output" || fail "缺少词库包提示：$(cat "$work/output")"
assert_no_install
pass 'openSUSE release without a lexicon tarball fails before zypper'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
printf 'corruption\n' >> "$work/assets/wowtype-0.3.8-1-x86_64.pkg.tar.zst"
if run > "$work/output" 2>&1; then fail 'Corrupted asset accepted'; fi
assert_no_install
pass 'Checksum mismatch prevents all package operations'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
cat "$work/assets/SHA256SUMS" > "$work/duplicate"
cat "$work/duplicate" >> "$work/assets/SHA256SUMS"
if run > "$work/output" 2>&1; then fail 'Duplicate hashes accepted'; fi
assert_no_install
pass 'Duplicate manifest entries rejected'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
printf 'bad  wowtype-0.3.8-1-x86_64.pkg.tar.zst\n' > "$work/assets/SHA256SUMS"
if run > "$work/output" 2>&1; then fail 'Malformed hash accepted'; fi
assert_no_install
pass 'Malformed manifest hash rejected'

reset $'ID=fedora\nVERSION_ID=44'
asset wowtype-0.3.8-1.fc43.x86_64.rpm
if run > "$work/output" 2>&1; then fail 'Wrong Fedora version accepted'; fi
assert_no_install
pass 'Missing target release asset fails before package operations'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
rm "$work/assets/wowtype-0.3.8-1-x86_64.pkg.tar.zst"
if run > "$work/output" 2>&1; then fail 'Missing asset accepted'; fi
assert_no_install
pass 'Failed asset download prevents package operations'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
sed -i 's/  / */' "$work/assets/SHA256SUMS"
run > "$work/output" 2>&1 || fail 'Binary-mode checksum line rejected'
pass 'Binary-mode SHA256SUMS supported'

reset 'ID=arch'
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
test_version=
run > "$work/output" 2>&1 || fail 'Latest release resolution failed'
grep -Fq 'https://github.com/Gloridust/WowType/releases/latest' "$work/fetches" || fail 'Wrong release repository'
grep -Fq -- '--connect-timeout 15 --max-time 60' "$work/curl-arguments" || fail 'latest release lookup has no bounded timeout'
grep -Fq -- '--connect-timeout 15 --speed-limit 1 --speed-time 60' "$work/curl-arguments" || fail 'asset downloads have no stalled-transfer timeout'
pass 'Latest release uses the upstream repository with bounded network waits'

reset 'ID=arch'
test_base=
test_version=
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
FIXTURE_RELEASE_TAG=0.3.8 run > "$work/output" 2>&1 || fail "latest unprefixed release: $(cat "$work/output")"
grep -Fxq 'curl https://github.com/Gloridust/WowType/releases/download/0.3.8/wowtype-0.3.8-1-x86_64.pkg.tar.zst' "$work/fetches" ||
  fail 'latest release download did not use the published tag'
pass 'Latest release preserves an unprefixed tag'

reset 'ID=arch'
test_base=
test_version=0.3.8
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "prefixed release fallback: $(cat "$work/output")"
grep -Fxq 'curl https://github.com/Gloridust/WowType/releases/download/0.3.8/SHA256SUMS' "$work/fetches" ||
  fail 'the explicitly requested tag was not tried'
grep -Fxq 'curl https://github.com/Gloridust/WowType/releases/download/v0.3.8/wowtype-0.3.8-1-x86_64.pkg.tar.zst' "$work/fetches" ||
  fail 'asset was not downloaded from the tag that provided its checksum'
pass 'Explicit version tries the exact tag before the v-prefixed variant'

# 连不上 GitHub：WOWTYPE_GITHUB_MIRROR 给 GitHub 的地址加代理前缀，不设时什么都不变
gh_dl=https://github.com/Gloridust/WowType/releases/download/v0.3.8
mirror_dl=https://mirror.test/$gh_dl
only_mirror() { # 除了 <允许的直连地址>，下载记录里的 GitHub 地址都要带代理前缀
  if grep -v -Fx "curl $1" "$work/fetches" | grep -v '^curl https://mirror.test/https://' | grep -q .; then
    fail "有地址没走代理：$(cat "$work/fetches")"
  fi
}

reset 'ID=arch'
test_base=
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "no mirror: $(cat "$work/output")"
grep -Fxq "curl $gh_dl/SHA256SUMS" "$work/fetches" || fail "SHA256SUMS 地址不对：$(cat "$work/fetches")"
grep -Fxq "curl $gh_dl/wowtype-0.3.8-1-x86_64.pkg.tar.zst" "$work/fetches" || fail "安装包地址不对：$(cat "$work/fetches")"
if grep -q 'mirror.test' "$work/fetches" || grep -Fq '代理' "$work/output"; then fail '没设代理却走了代理'; fi
assert_log 'pacman -U --noconfirm'
pass 'Without a mirror GitHub URLs are fetched unchanged'

reset 'ID=arch'
test_base=
test_version=
test_mirror=https://mirror.test
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "mirror: $(cat "$work/output")"
grep -Fxq 'curl https://mirror.test/https://github.com/Gloridust/WowType/releases/latest' "$work/fetches" ||
  fail "查最新版没走代理：$(cat "$work/fetches")"
grep -Fxq "curl $gh_dl/SHA256SUMS" "$work/fetches" || fail "SHA256SUMS 该先直连：$(cat "$work/fetches")"
grep -Fxq "curl $mirror_dl/wowtype-0.3.8-1-x86_64.pkg.tar.zst" "$work/fetches" || fail "安装包没走代理：$(cat "$work/fetches")"
only_mirror "$gh_dl/SHA256SUMS"
grep -Fq '第三方代理 https://mirror.test/' "$work/output" || fail "缺少第三方代理提醒：$(cat "$work/output")"
grep -Fq 'SHA256SUMS 直接从 GitHub 下载' "$work/output" || fail "缺少直连提示：$(cat "$work/output")"
assert_log 'pacman -U --noconfirm'
pass 'Mirror prefixes every GitHub download, SHA256SUMS tries GitHub first'

reset 'ID=arch'
test_base=
test_mirror=https://mirror.test/
export FIXTURE_DIRECT_DOWN=1
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "mirror fallback: $(cat "$work/output")"
grep -Fxq "curl $mirror_dl/SHA256SUMS" "$work/fetches" || fail "SHA256SUMS 没改走代理：$(cat "$work/fetches")"
only_mirror "$gh_dl/SHA256SUMS"
grep -Fq '改从代理下载' "$work/output" || fail "缺少改走代理的说明：$(cat "$work/output")"
assert_log 'pacman -U --noconfirm'
pass 'SHA256SUMS falls back to the mirror and says so'

reset 'ID=arch'
test_base=
test_mirror=https://mirror.test/
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
printf 'corruption\n' >> "$work/assets/wowtype-0.3.8-1-x86_64.pkg.tar.zst"
if run > "$work/output" 2>&1; then fail 'Corrupted asset accepted through mirror'; fi
grep -Fq '校验和对不上' "$work/output" || fail "缺少校验失败提示：$(cat "$work/output")"
assert_no_install
pass 'Checksums are still enforced through a mirror'

reset 'ID=arch'
test_base=
test_version=
test_mirror=https://mirror.test/
export FIXTURE_MIRROR_FOLLOWS=1
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "mirror follows redirects: $(cat "$work/output")"
grep -Fxq "curl $mirror_dl/wowtype-0.3.8-1-x86_64.pkg.tar.zst" "$work/fetches" || fail "没认出最新版：$(cat "$work/fetches")"
only_mirror "$gh_dl/SHA256SUMS"
pass 'Latest tag is read from the release page when the mirror follows redirects'

reset 'ID=arch'
test_mirror=https://mirror.test/
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
run > "$work/output" 2>&1 || fail "mirror with local assets: $(cat "$work/output")"
if grep -q 'mirror.test' "$work/fetches"; then fail "不是 GitHub 的地址不该加代理：$(cat "$work/fetches")"; fi
pass 'Mirror leaves non-GitHub asset URLs alone'

reset $'ID=opensuse-tumbleweed\nID_LIKE="opensuse suse"'
test_base=
test_source=
test_mirror=https://mirror.test/
printf '/usr/share/wowtype/old-file\n/usr/share/wowtype/shared-file\n' > "$work/old-manifest"
export FIXTURE_OLD_MANIFEST="$work/old-manifest" FIXTURE_CAPTURE_MANIFEST="$work/captured-manifest"
opensuse_assets
run > "$work/output" 2>&1 || fail "openSUSE mirror: $(cat "$work/output")"
grep -Fxq 'curl https://mirror.test/https://github.com/Gloridust/WowType/archive/refs/tags/v0.3.8.tar.gz' "$work/fetches" ||
  fail "源码包没走代理：$(cat "$work/fetches")"
grep -Fxq "curl $mirror_dl/wowtype-data-rime-ice-2026.1.1.1.tar.gz" "$work/fetches" || fail "词库包没走代理：$(cat "$work/fetches")"
only_mirror "$gh_dl/SHA256SUMS"
assert_log 'cmake --install'
assert_log 'install -d -m 0755 /var/lib/wowtype'
grep -Eq '^install -m 0644 .*/install_manifest[.]txt /var/lib/wowtype/install_manifest[.]txt[.][0-9]+$' "$work/commands" ||
  fail "openSUSE source install did not persist its uninstall manifest: $(cat "$work/commands")"
assert_log 'mv -f /var/lib/wowtype/install_manifest.txt.'
grep -Fxq '/usr/share/wowtype/old-file' "$work/captured-manifest" || fail 'source upgrade dropped an old uninstall manifest entry'
grep -Fxq '/usr/share/wowtype/shared-file' "$work/captured-manifest" || fail 'source upgrade dropped a shared uninstall manifest entry'
[[ $(grep -Fxc '/usr/share/wowtype/shared-file' "$work/captured-manifest") == 1 ]] || fail 'source upgrade did not deduplicate its uninstall manifest'
pass 'openSUSE source upgrade preserves and deduplicates old uninstall manifest entries'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
test_base=
test_mirror=https://mirror.test/
asset WowType-0.3.8-macos.pkg
run > "$work/output" 2>&1 || fail "macOS mirror: $(cat "$work/output")"
grep -Fxq "curl $mirror_dl/WowType-0.3.8-macos.pkg" "$work/fetches" || fail "macOS 包没走代理：$(cat "$work/fetches")"
only_mirror "$gh_dl/SHA256SUMS"
assert_log 'installer -pkg'
pass 'macOS pkg goes through the mirror'

reset 'ID=arch'
test_mirror=https://mirror.test
result=$(run --print-plan) || fail '代理计划失败'
[[ "$result" == *'GitHub 代理：https://mirror.test/'* && ! -s "$work/fetches" ]] || fail "计划里没写代理：$result"
pass 'Plan shows the mirror and stays offline'

for bad_mirror in 'ftp://mirror.test/' 'https://mirror test/' "https://mirror.test/\$(id)"; do
  reset 'ID=arch'
  test_mirror=$bad_mirror
  if run --print-plan > "$work/output" 2>&1; then fail "不该接受代理地址：$bad_mirror"; fi
  grep -Fq 'WOWTYPE_GITHUB_MIRROR' "$work/output" || fail "缺少代理地址格式提示：$(cat "$work/output")"
done
pass 'Malformed mirror prefixes are rejected'

# 没设代理、GitHub 连不上：给出 WOWTYPE_GITHUB_MIRROR 和 jsDelivr 的用法
reset 'ID=arch'
test_base=
export FIXTURE_DIRECT_DOWN=1
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
if run > "$work/output" 2>&1; then fail 'GitHub 连不上还装成功了'; fi
grep -Fq 'WOWTYPE_GITHUB_MIRROR=https://<代理地址>/' "$work/output" || fail "缺少代理用法提示：$(cat "$work/output")"
grep -Fq 'https://cdn.jsdelivr.net/gh/Gloridust/WowType@main/install.sh' "$work/output" || fail "缺少 jsDelivr 提示：$(cat "$work/output")"
assert_no_install
test_version=
: > "$work/fetches"
if run > "$work/output" 2>&1; then fail '查不到最新版还装成功了'; fi
grep -Fq 'cdn.jsdelivr.net' "$work/output" || fail "查最新版失败时缺少提示：$(cat "$work/output")"
pass 'Connection failures without a mirror explain how to use one'

# macOS：下载 pkg，用系统的 installer 只装给当前用户，不碰 Linux 的包管理器
reset 'ID=unused'
test_system=Darwin
test_no_switch=
test_arch=arm64
result=$(run --print-plan) || fail 'macOS 计划失败'
[[ "$result" == *'WowType-0.3.8-macos.pkg'* ]] || fail "macOS 包选择错误：$result"
[[ ! -s "$work/commands" && ! -s "$work/fetches" ]] || fail 'macOS --print-plan 有副作用'
pass 'macOS plan picks the pkg'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
mkdir -p "$work/home/Library/Input Methods/WowType.app/Contents/MacOS"
cat > "$work/home/Library/Input Methods/WowType.app/Contents/MacOS/WowType" <<'APP'
#!/usr/bin/env bash
printf 'app %q\n' "$@" >> "$FIXTURE_LOG"
APP
chmod +x "$work/home/Library/Input Methods/WowType.app/Contents/MacOS/WowType"
run --uninstall > "$work/output" 2>&1 || fail "macOS uninstall: $(cat "$work/output")"
assert_log 'app --uninstall'
[[ ! -s "$work/fetches" ]] || fail 'macOS uninstall downloaded or installed a package'
pass 'macOS uninstall delegates to the installed app and preserves its user data'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset WowType-0.3.8-macos.pkg
run > "$work/output" 2>&1 || fail "macOS install: $(cat "$work/output")"
assert_log 'installer -pkg'
assert_log 'WowType-0.3.8-macos.pkg -target CurrentUserHomeDirectory'
if grep -Eq '^(apt-get|pacman|dnf|wowtype-config) ' "$work/commands"; then fail 'macOS 跑了 Linux 的命令'; fi
assert_log 'app --version'
assert_log 'app --enable'
grep -Fq '安装完成' "$work/output" || fail 'macOS did not report a verified install'
pass 'macOS installs the verified pkg for the current user'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset WowType-0.3.8-macos.pkg
if FIXTURE_MACOS_NO_PAYLOAD=1 run > "$work/output" 2>&1; then fail 'macOS accepted a missing payload'; fi
grep -Fq '未找到新安装的 WowType' "$work/output" || fail 'macOS did not report the missing payload'
assert_log 'installer -pkg'
pass 'macOS rejects a successful package command that leaves no app'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset WowType-0.3.8-macos.pkg
if FIXTURE_MACOS_VERSION=0.3.7 run > "$work/output" 2>&1; then fail 'macOS accepted the wrong installed version'; fi
grep -Fq '当前安装版本为 0.3.7，预期为 0.3.8' "$work/output" || fail 'macOS did not report the installed version'
if grep -Fq 'app --enable' "$work/commands"; then fail 'macOS enabled the unexpected version'; fi
pass 'macOS verifies the installed version before enabling it'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset WowType-0.3.8-macos.pkg
FIXTURE_MACOS_ENABLE_EXIT=1 FIXTURE_MACOS_OPEN_EXIT=1 run > "$work/output" 2>&1 || fail 'macOS discarded an installed app'
assert_log 'open x-apple.systempreferences:com.apple.Keyboard-Settings.extension'
grep -Fq '请打开「系统设置 → 键盘」' "$work/output" || fail 'macOS did not explain how to finish setup'
if grep -Fq '已打开「系统设置 → 键盘」' "$work/output"; then fail 'macOS claimed the settings window opened'; fi
pass 'macOS reports manual setup when the input source and settings window cannot be opened'


reset 'ID=unused'
test_system=Darwin
test_no_switch=1
if run --no-im-config > "$work/output" 2>&1; then fail 'macOS silently accepted a Linux-only option'; fi
grep -Fq '只适用于 Linux' "$work/output" || fail "macOS 不适用选项提示不清楚：$(cat "$work/output")"
[[ ! -s "$work/fetches" ]] || fail 'macOS fetched files before rejecting a Linux-only option'
pass 'macOS rejects Linux-only setup options'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset WowType-0.3.8-macos.pkg
printf 'corruption\n' >> "$work/assets/WowType-0.3.8-macos.pkg"
if run > "$work/output" 2>&1; then fail 'Corrupted macOS pkg accepted'; fi
assert_no_install
pass 'macOS checksum mismatch prevents install'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
asset wowtype-0.3.8-1-x86_64.pkg.tar.zst
if run > "$work/output" 2>&1; then fail 'Release without macOS pkg accepted'; fi
grep -Fq 'macOS 安装包' "$work/output" || fail "缺少 macOS 提示：$(cat "$work/output")"
assert_no_install
pass 'Release without a macOS pkg fails clearly'

reset 'ID=unused'
test_system=Darwin
test_no_switch=
test_arch=ppc
if run --print-plan > "$work/output" 2>&1; then fail 'Unexpected PowerPC Mac'; fi
assert_no_install
pass 'macOS rejects unknown architectures'

printf '%s installer checks passed\n' "$count"
