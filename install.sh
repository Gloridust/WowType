#!/usr/bin/env bash
# WowType 一键安装：Ubuntu / Debian、Fedora（x86_64、arm64），Arch Linux、deepin，macOS 12 以上；
# openSUSE Tumbleweed 没有预编译包，问过以后在本机从源码编译安装。
#
#   curl -fsSL https://raw.githubusercontent.com/Gloridust/WowType/main/install.sh | bash
#
# macOS：下载 WowType-<版本>-macos.pkg，按 SHA256SUMS 校验，用系统的 installer 只装给当前用户
# （~/Library/Input Methods，不要密码），装完登记输入源，用户可从菜单栏选择。下面的 1–4 是 Linux 的步骤。
#
# 做这几件事：
#   1. 从 GitHub Release 下载和你系统对应的最新安装包（词库已经在包里），按 SHA256SUMS 校验
#   2. 用 apt-get / pacman / dnf 安装（含 fcitx5、GTK 4 / libadwaita）；
#      openSUSE：用 zypper 装编译依赖，下载这一版的源码，用发布页的词库包按 docs/INSTALL.md 编译安装
#   3. 输入法框架不是 fcitx5 时，用 im-config 切到 fcitx5（之后要注销重新登录一次）
#   4. 把 WowType 加进 fcitx5 的输入法列表（fcitx5 正在运行时会先重启它一次）
#   3、4 两步是 wowtype-config --setup 做的（直接装包的用户在「WowType 设置」第一页点「一键设置」也是它）
#
# 再跑一遍就是升级到最新版。发行版和源码安装说明见 docs/INSTALL.md。
#
# 环境变量：
#   WOWTYPE_VERSION=v0.3.8   装指定版本（默认最新）
#   WOWTYPE_REPO=owner/repo  指定发布仓库（默认 Gloridust/WowType）
#   WOWTYPE_NO_IM_CONFIG=1   不改输入法框架
#   WOWTYPE_NO_RESTART=1     不重启 fcitx5（之后自己重启或注销再登录，再到设置里添加 WowType）
#   WOWTYPE_YES=1            不问，直接按默认做
#   WOWTYPE_SOURCE_URL=...   openSUSE 源码包地址（默认 GitHub 上这一版 tag 的源码，测试时可用 file:///...）
#   WOWTYPE_GITHUB_MIRROR=https://<代理>/
#                            连不上 GitHub 时，从 GitHub 下载的地址前面都加上这个前缀，走你自己选的第三方代理
#                            （「代理地址 + 完整 GitHub 地址」那种）；SHA256SUMS 先试直连，安装包照样校验
set -euo pipefail

REPO=${WOWTYPE_REPO:-Gloridust/WowType}
MIRROR=${WOWTYPE_GITHUB_MIRROR:-}
OFFLINE_DIR=${WOWTYPE_OFFLINE_DIR:-}
offline_required=0

say() { printf '\033[1;32m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m注意：\033[0m%s\n' "$*" >&2; }
die() { printf '\033[1;31m出错：\033[0m%s\n' "$*" >&2; exit 1; }

# 问一句，默认「是」；curl | bash 时从终端读
confirm() {
  [[ -n "${WOWTYPE_YES:-}" ]] && return 0
  local answer=""
  if [[ -r /dev/tty ]] && { true </dev/tty; } 2>/dev/null; then
    read -r -p "$1 [Y/n] " answer </dev/tty || answer=""
  else
    return 0
  fi
  [[ -z "$answer" || "$answer" =~ ^[Yy是] ]]
}

# GitHub 的地址：github.com、raw.githubusercontent.com、codeload.github.com、发布文件的 *.githubusercontent.com
is_github() { [[ "$1" =~ ^https://([a-z0-9-]+\.)?(github\.com|githubusercontent\.com)/ ]]; }
# 设了 WOWTYPE_GITHUB_MIRROR 时 GitHub 的地址加上代理前缀，别的地址（WOWTYPE_BASE_URL 等）不动
mirrored() {
  if [[ -n "$MIRROR" ]] && is_github "$1"; then printf '%s%s\n' "$MIRROR" "$1"; else printf '%s\n' "$1"; fi
}

# 连不上 GitHub（连接被重置、超时、域名解析不了）又没设代理时，说一次怎么换条路
github_hint() { # <curl / wget 的退出码>
  [[ -z "$MIRROR" && -z "${hinted:-}" ]] || return 0
  case "$1" in 4|5|6|7|28|35|52|56) ;; *) return 0 ;; esac
  hinted=1
  warn "连不上 GitHub（下载出错，代码 ${1}）。可以选一个你信得过的 GitHub 下载代理再装，脚本本身从 jsDelivr 下载："
  printf '    curl -fsSL https://cdn.jsdelivr.net/gh/%s@main/install.sh | WOWTYPE_GITHUB_MIRROR=https://<代理地址>/ bash\n' "$REPO" >&2
  printf '    代理是第三方服务，安装包仍按 SHA256SUMS 校验。见 https://github.com/%s/blob/main/docs/INSTALL.md 的「连不上 GitHub」\n' "$REPO" >&2
}

download() { # <地址> <保存到>
  if command -v curl >/dev/null; then
    curl -fL --retry 3 --connect-timeout 15 --speed-limit 1 --speed-time 60 --progress-bar -o "$2" "$1"
  else
    wget -q --timeout=60 --show-progress -O "$2" "$1"
  fi
}

fetch() { # <地址> <保存到>：GitHub 的地址在设了代理时走代理
  local code=0
  download "$(mirrored "$1")" "$2" || code=$?
  if ((code)) && is_github "$1"; then github_hint "$code"; fi
  return "$code"
}

# SHA256SUMS：设了代理也先直连 GitHub 下（安装包按它校验），直连不通再走代理
fetch_sums() { # <资产目录> <保存到>
  local url="$1/SHA256SUMS" code=0
  if [[ -n "$MIRROR" ]] && is_github "$url"; then
    if command -v curl >/dev/null; then
      curl -fsSL --connect-timeout 10 --max-time 60 -o "$2" "$url" 2>/dev/null && code=0 || code=$?
    else
      wget -q -T 20 -t 1 -O "$2" "$url" 2>/dev/null && code=0 || code=$?
    fi
    if ((code == 0)); then
      say "SHA256SUMS 直接从 GitHub 下载，其余文件走代理、按它校验"
      return 0
    fi
    warn "直连 GitHub 下载 SHA256SUMS 失败，改从代理下载：校验值也来自代理，只能发现下载损坏，发现不了代理改包"
    code=0
  fi
  download "$(mirrored "$url")" "$2" 2>/dev/null || code=$?
  if ((code)) && [[ -z "$MIRROR" ]] && is_github "$url"; then github_hint "$code"; fi
  return "$code"
}

# `latest_tag` 返回发布页使用的实际标签。只有用户指定了版本时才试另一种前缀。
fetch_release_sums() { # <标签> <保存到>；成功时在 stdout 返回实际标签
  local requested="$1" sums="$2" candidate
  local -a tags=("$requested")
  if [[ -n "${WOWTYPE_VERSION:-}" && -z "${WOWTYPE_BASE_URL:-}" ]]; then
    if [[ "$requested" == v* ]]; then
      tags+=("${requested#v}")
    else
      tags+=("v$requested")
    fi
  fi
  for candidate in "${tags[@]}"; do
    if fetch_sums "${WOWTYPE_BASE_URL:-https://github.com/$REPO/releases/download/$candidate}" "$sums" >&2; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

latest_tag() {
  local page="https://github.com/$REPO/releases/latest" url="" tag="" code=0
  if command -v curl >/dev/null; then
    url=$(curl -fsSLI --connect-timeout 15 --max-time 60 -o /dev/null -w '%{url_effective}' "$(mirrored "$page")") || code=$?
  else
    url=$(wget -q --timeout=60 --max-redirect=5 -S --spider "$(mirrored "$page")" 2>&1 |
          sed -n 's/^ *[Ll]ocation: *//p' | tail -1) || code=4
  fi
  url=${url%$'\r'}
  if [[ "$url" == */tag/* ]]; then
    tag=${url##*/tag/}
  elif [[ -n "$MIRROR" ]]; then
    # 有的代理自己跟着跳转、直接返回发布页：从页面里的 /<仓库>/releases/tag/<版本> 链接取版本
    local -a get=(wget -q --timeout=60 -O-)
    command -v curl >/dev/null && get=(curl -fsSL --connect-timeout 15 --max-time 60)
    tag=$("${get[@]}" "$(mirrored "$page")" 2>/dev/null |
          grep -o "/${REPO//./\\.}/releases/tag/[a-zA-Z0-9._+~^-]*" | head -1) || true
    tag=${tag##*/tag/}
  fi
  if [[ -z "$tag" ]]; then
    ((code)) && github_hint "$code"
    die "查不到最新版本（GitHub 连不上？）。可以到 https://github.com/$REPO/releases 手动下载"
  fi
  echo "$tag"
}

# WOWTYPE_GITHUB_MIRROR：只接受 http(s) 地址，补上结尾的 /；设了就提醒一句下载走第三方代理
setup_mirror() { # <只打印计划：0 / 1>
  [[ -n "$MIRROR" ]] || return 0
  [[ "$MIRROR" =~ ^https?://[a-zA-Z0-9._~:/?#@!\&+,\;=%-]+$ ]] ||
    die "WOWTYPE_GITHUB_MIRROR 必须是 https:// 或 http:// 开头的代理地址前缀，例如 https://<代理地址>/"
  [[ "$MIRROR" == */ ]] || MIRROR="$MIRROR/"
  [[ "$1" == 1 ]] ||
    warn "从 GitHub 下载的文件都经第三方代理 ${MIRROR}（WOWTYPE_GITHUB_MIRROR）转发：代理能看到、也能改你下载的内容，安装包仍按 SHA256SUMS 校验"
}

usage() {
  cat <<'EOF'
用法：bash install.sh [--version <版本>] [--yes] [--no-im-config] [--no-restart] [--print-plan | --uninstall | --help]

普通系统默认下载并校验匹配当前发行版的 WowType 包；国产系统强制使用本地离线包和已准备好的系统依赖。
--print-plan  只显示发行版、包管理器和包名，不联网、不安装、不更改配置。
--offline-dir <目录>  国产系统仅从该目录安装目标发行版包；须包含 SHA256SUMS，缺少必需依赖时先用授权离线介质准备。
                       可选推荐包不会自动安装；彩色表情需要时，请从授权离线介质另行准备并安装 fonts-noto-color-emoji。
--version     安装指定版本；--yes 接受安装默认项。Linux 卸载仍显示完整包事务并要求确认。
--uninstall  只卸载 WowType 程序，保留个人数据及共享依赖。

支持 Ubuntu 22.04 / 24.04 / 26.04、Debian 13 及有明确兼容基线的衍生版，deepin 23 / 25，
Arch Linux / EndeavourOS / Garuda / CachyOS，Fedora；预编译包有 x86_64，
Ubuntu、Debian 的 deb 和 rpm 另有 arm64（aarch64）。macOS 12 以上（Apple 芯片和 Intel）装 pkg。
openSUSE Tumbleweed 没有预编译包：问过以后用 zypper 装编译依赖，在本机从源码编译安装。
Manjaro 请在本机用 scripts/package-arch.sh 构建；NixOS 使用 flake。
Fedora Atomic 桌面使用 rpm-ostree。其他发行版见 docs/INSTALL.md 的源码构建。

环境变量：WOWTYPE_VERSION、WOWTYPE_REPO、WOWTYPE_OFFLINE_DIR、WOWTYPE_YES、WOWTYPE_NO_IM_CONFIG、
          WOWTYPE_NO_RESTART、WOWTYPE_GITHUB_MIRROR（连不上 GitHub 时用的代理前缀，
          见 docs/INSTALL.md「连不上 GitHub」）。
测试夹具：WOWTYPE_SYSTEM 代替 uname -s（Linux / Darwin），
          WOWTYPE_OS_RELEASE 指定 os-release 文件，WOWTYPE_ARCH 指定机器架构，
          WOWTYPE_BASE_URL 指定资产目录（可用 file:///...），
          WOWTYPE_SOURCE_URL 指定 openSUSE 用的源码包（可用 file:///...）。
EOF
}

# os-release 的已知字段仅作数据读取，不执行文件里的 shell 代码。
read_os_release() {
  local release=${WOWTYPE_OS_RELEASE:-/etc/os-release} key value
  [[ -r "$release" ]] || {
    [[ -z "${WOWTYPE_OS_RELEASE:-}" ]] && release=/usr/lib/os-release
    [[ -r "$release" ]] || die "找不到 os-release，无法选择安装包"
  }
  ID= ID_LIKE= VERSION_ID= VERSION_CODENAME= UBUNTU_CODENAME= DEBIAN_CODENAME= VARIANT_ID= NAME= PRETTY_NAME=
  while IFS='=' read -r key value || [[ -n "$key" ]]; do
    case "$key" in
      ID|ID_LIKE|VERSION_ID|VERSION_CODENAME|UBUNTU_CODENAME|DEBIAN_CODENAME|VARIANT_ID|NAME|PRETTY_NAME)
        case "$value" in
          \"*\") value=${value:1:${#value}-2} ;;
          \'*\') value=${value:1:${#value}-2} ;;
        esac
        if [[ "$key" == NAME || "$key" == PRETTY_NAME ]]; then
          ((${#value} <= 256)) || die "os-release 的 $key 字段过长"
        else
          [[ "$value" =~ ^[a-zA-Z0-9._[:space:]-]*$ ]] || die "os-release 的 $key 字段格式无效"
        fi
        printf -v "$key" '%s' "$value"
        ;;
    esac
  done < "$release"
  ID=${ID,,}
}

has_vendor_marker() {
  local marker
  for marker in deepin-version kylin-release .kyinfo uos-release uniontechos-release; do
    [[ -e "/etc/$marker" || ( -n "${WOWTYPE_VENDOR_MARKERS:-}" && -e "$WOWTYPE_VENDOR_MARKERS/$marker" ) ]] && return 0
  done
  return 1
}

is_offline_distribution() {
  has_vendor_marker && return 0
  is_ubuntu_kylin_lsb && return 0
  case "$ID" in
    uos|uniontech|uniontechos|deepin|kylin|kylin-desktop|openkylin|ubuntukylin|ubuntu-kylin)
      return 0 ;;
    *) is_ubuntu_kylin ;;
  esac
}

is_ubuntu_kylin() {
  [[ "$ID" == ubuntukylin || "$ID" == ubuntu-kylin ]] && return 0
  [[ "$ID" == ubuntu ]] || return 1
  if [[ "${NAME,,}" == "ubuntu kylin"* || "${PRETTY_NAME,,}" == "ubuntu kylin"* ]]; then
    return 0
  fi
  is_ubuntu_kylin_lsb
}

is_ubuntu_kylin_lsb() {
  # Ubuntu Kylin may keep the Ubuntu os-release ID and NAME. Read its local
  # LSB description as an additional explicit distribution marker; never infer
  # it from locale, desktop environment, or the generic Ubuntu base.
  local release key value distrib_id distrib_description
  for release in /etc/lsb-release "${WOWTYPE_LSB_RELEASE:-/etc/lsb-release}"; do
    [[ -r "$release" ]] || continue
    distrib_id= distrib_description=
    while IFS='=' read -r key value || [[ -n "$key" ]]; do
      case "$key" in
        DISTRIB_ID|DISTRIB_DESCRIPTION)
          case "$value" in
            \"*\") value=${value:1:${#value}-2} ;;
            \'*\') value=${value:1:${#value}-2} ;;
          esac
          [[ "$value" =~ ^[[:print:][:space:]]*$ ]] || continue
          if [[ "$key" == DISTRIB_ID ]]; then distrib_id=${value,,}; else distrib_description=${value,,}; fi
          ;;
      esac
    done < "$release"
    [[ "$distrib_id" == ubuntukylin || "$distrib_id" == ubuntu-kylin || "$distrib_description" == "ubuntu kylin" || "$distrib_description" == "ubuntu kylin "* ]] && return 0
  done
  return 1
}

source_install() {
  die "$1。安装与源码构建说明：https://github.com/$REPO/blob/main/docs/INSTALL.md"
}

# macOS：下载 pkg、校验，用系统的 installer 只装给当前用户（不要密码）。curl 下载的文件没有隔离标记，
# 不用到「隐私与安全性」里放行。macOS 自带的是 bash 3.2：这里不能用 ${x,,} 这类 bash 4 的写法。
macos_install() { # <只打印计划：0 / 1>
  local machine=${WOWTYPE_ARCH:-$(uname -m)}
  case "$machine" in
    arm64|aarch64|x86_64) ;;
    *) source_install "macOS 版只有 Apple 芯片（arm64）和 Intel（x86_64）两种" ;;
  esac
  if [[ "$1" == 1 ]]; then
    local requested=${WOWTYPE_VERSION:-<版本>}
    printf '系统：macOS %s\n仓库：%s\n包文件：WowType-%s-macos.pkg\n' "$machine" "$REPO" "${requested#v}"
    [[ -z "$MIRROR" ]] || printf 'GitHub 代理：%s\n' "$MIRROR"
    return
  fi
  [[ $EUID -ne 0 ]] || die "请直接用普通用户运行，不要加 sudo（WowType 只装给当前用户）"
  command -v curl >/dev/null || die "需要 curl"
  local tag version package base expected actual
  tag=${WOWTYPE_VERSION:-$(latest_tag)}
  version=${tag#v}
  [[ "$version" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$ ]] || die "无效的版本号：$version"
  package="WowType-$version-macos.pkg"
  tmp=$(mktemp -d)
  trap 'rm -rf "${tmp:-}"' EXIT

  say "WowType ${version}（macOS）"
  tag=$(fetch_release_sums "$tag" "$tmp/SHA256SUMS") ||
    die "下载 $version 的 SHA256SUMS 失败，请检查版本和网络；发布页：https://github.com/$REPO/releases"
  base=${WOWTYPE_BASE_URL:-"https://github.com/$REPO/releases/download/$tag"}
  expected=$(manifest_hash "$package" "$tmp/SHA256SUMS") ||
    die "WowType $version 没有 macOS 安装包（${package}）；发布页：https://github.com/$REPO/releases"
  say "下载并校验 $package"
  fetch "$base/$package" "$tmp/$package"
  actual=$(shasum -a 256 "$tmp/$package")
  [[ "${actual%% *}" == "$(printf '%s' "$expected" | tr 'A-F' 'a-f')" ]] || die "$package 校验和对不上，请重新下载"

  say "安装到 ~/Library/Input Methods（只装给当前用户）"
  installer -pkg "$tmp/$package" -target CurrentUserHomeDirectory
  # 安装回执不能证明目标版本已落盘；先核对实际程序，再确认输入源可用。
  local bin="$HOME/Library/Input Methods/WowType.app/Contents/MacOS/WowType" installed_version
  [[ -x "$bin" ]] || die "未找到新安装的 WowType。请检查「~/Library/Input Methods」的安装结果后重试。"
  installed_version=$("$bin" --version 2>/dev/null) ||
    die "无法运行新安装的 WowType。请检查 macOS 版本和安装包后重试。"
  [[ "$installed_version" == "$version" ]] ||
    die "当前安装版本为 ${installed_version}，预期为 ${version}。请检查软件包安装结果后重试。"

  if "$bin" --enable >/dev/null 2>&1; then
    say "安装完成。请在菜单栏的输入法菜单中选择 WowType。"
    return 0
  fi

  warn "WowType ${version} 已安装，但未能自动加入输入法列表。"
  if open "x-apple.systempreferences:com.apple.Keyboard-Settings.extension" 2>/dev/null; then
    say "正在打开「系统设置 → 键盘」。"
  else
    echo "请打开「系统设置 → 键盘」。"
  fi
  echo "在「输入法 → 编辑」中选择添加，在「简体中文」中选择 WowType。若列表中没有 WowType，请注销后重新登录。"
}

uninstall_source_install() {
  local manifest="${1:-/var/lib/wowtype/install_manifest.txt}"
  [[ -s "$manifest" ]] || die "openSUSE 源码安装清单不存在：${manifest}；无法安全判断哪些文件属于 WowType，请按 https://github.com/$REPO/blob/main/docs/INSTALL.md 手动处理。"
  say "卸载清单：$manifest"
  # 在单次提权进程中检查整个清单并执行删除，避免 sudoers 禁用凭据缓存时
  # 每个路径都重新询问密码。先完成全量预检；归属查询或权限检查失败时不删文件。
  if "${SUDO[@]}" bash -s -- "$manifest" <<'WOWTYPE_UNINSTALL'
set -euo pipefail
manifest=$1
declare -a removable=()
while IFS= read -r path || [[ -n "$path" ]]; do
  [[ "$path" == /usr/* && "$path" != *'/../'* && "$path" != */.. && "$path" != *'/./'* ]] || {
    printf '源码安装清单包含不安全路径，已停止且未删除文件：%s\n' "$path" >&2
    exit 1
  }
  if output=$(LC_ALL=C stat --format= -- "$path" 2>&1); then
    :
  elif [[ "$output" == *'No such file or directory'* ]] && [[ ! -L "$path" ]]; then
    continue
  elif [[ -L "$path" ]]; then
    :
  else
    printf '无法确认源码安装文件是否存在，已停止且保留卸载清单：%s（%s）\n' "$path" "$output" >&2
    exit 1
  fi
  if owner_output=$(LC_ALL=C rpm -qf --qf '%{NAME}\n' -- "$path" 2>&1); then
    printf '保留由 RPM 软件包 %s 管理的文件：%s\n' "${owner_output//$'\n'/、}" "$path" >&2
  elif [[ "$owner_output" == *'is not owned by any package'* ]]; then
    removable+=("$path")
  else
    printf '无法确认 RPM 软件包对该文件的所有权，已停止且保留卸载清单：%s（%s）\n' "$path" "$owner_output" >&2
    exit 1
  fi
done < "$manifest"

# 在实际删除前再查一次状态和 RPM 归属；错误仍会保留清单以便恢复。
for path in "${removable[@]}"; do
  if output=$(LC_ALL=C stat --format= -- "$path" 2>&1); then
    :
  elif [[ "$output" == *'No such file or directory'* ]] && [[ ! -L "$path" ]]; then
    continue
  elif [[ -L "$path" ]]; then
    :
  else
    printf '无法确认源码安装文件是否存在，已停止且保留卸载清单：%s（%s）\n' "$path" "$output" >&2
    exit 1
  fi
  if owner_output=$(LC_ALL=C rpm -qf --qf '%{NAME}\n' -- "$path" 2>&1); then
    printf '文件现在由 RPM 软件包管理，予以保留：%s\n' "$path" >&2
  elif [[ "$owner_output" == *'is not owned by any package'* ]]; then
    rm -f -- "$path" || {
      printf '删除源码安装文件失败，已停止且保留卸载清单：%s\n' "$path" >&2
      exit 1
    }
  else
    printf '无法确认 RPM 软件包对该文件的所有权，已停止删除后续文件：%s（%s）\n' "$path" "$owner_output" >&2
    exit 1
  fi
done
rm -f -- "$manifest" || {
  printf '无法删除源码安装清单，后续可安全重试：%s\n' "$manifest" >&2
  exit 1
}
rmdir -- /var/lib/wowtype 2>/dev/null || true
WOWTYPE_UNINSTALL
  then
    :
  else
    die "源码安装卸载未能完成；清单已保留，请检查上方错误后重试。"
  fi
  say "WowType 源码安装文件已卸载；个人设置、词库和其他输入法配置均予保留。"
}

uninstall_linux() {
  local source_install=0 source_manifest=/var/lib/wowtype/install_manifest.txt
  if [[ $EUID -eq 0 ]]; then
    [[ -n "${SUDO_USER:-}" ]] && die "请直接用普通用户运行，不要加 sudo（需要时脚本会自己调 sudo）"
    SUDO=()
  else
    command -v sudo >/dev/null || die "需要 sudo 来卸载 WowType 软件包"
    SUDO=(sudo)
  fi

  local installed=0
  case "$manager" in
    apt-get) dpkg-query -W -f='${db:Status-Status}' wowtype 2>/dev/null | grep -qx installed && installed=1 || true ;;
    pacman) pacman -Qq wowtype >/dev/null 2>&1 && installed=1 || true ;;
    dnf|zypper) rpm -q wowtype >/dev/null 2>&1 && installed=1 || true ;;
  esac
  if [[ "$manager" == zypper ]] && (( ! installed )) && [[ -s "$source_manifest" ]]; then
    installed=1
    source_install=1
  fi
  if (( ! installed )); then
    if [[ "$manager" == zypper ]]; then
      die "没有检测到 WowType RPM 或受管理的源码安装清单。openSUSE 源码安装不会登记为 RPM；旧版安装没有保留清单，无法安全自动卸载。请按 https://github.com/$REPO/blob/main/docs/INSTALL.md 的 openSUSE 源码安装说明手动处理，本脚本不会猜测删除 /usr 下的文件。"
    fi
    say "WowType 程序包未安装；没有修改输入法设置或用户数据。"
    return 0
  fi

  if [[ -z "${WOWTYPE_YES:-}" ]]; then
    local answer=""
    if [[ -r /dev/tty ]] && { true </dev/tty; } 2>/dev/null; then
      read -r -p "只卸载 WowType 程序或源码安装文件，保留设置、词库和其他输入法配置？ [y/N] " answer </dev/tty || answer=""
    fi
    [[ "$answer" =~ ^[Yy是] ]] || die "已取消卸载；没有修改软件包或用户数据。--yes 只跳过脚本确认；包卸载仍需在控制终端确认完整事务。"
  fi

  if (( source_install )); then
    say "接下来会按 WowType 源码安装清单移除程序文件；个人设置、词库和其他输入法配置会保留。"
    uninstall_source_install
    return
  fi
  say "接下来会显示包管理器的完整卸载事务；若其中包含其他软件包，请拒绝该事务。"
  case "$manager" in
    apt-get) from_control_tty "${SUDO[@]}" apt-get -o APT::Get::Assume-Yes=false remove wowtype ;;
    pacman)
      from_control_tty "${SUDO[@]}" pacman -R wowtype
      ;;
    dnf) from_control_tty "${SUDO[@]}" dnf --setopt=assumeyes=False remove --noautoremove wowtype ;;
    zypper) from_control_tty env -u ZYPP_NON_INTERACTIVE "${SUDO[@]}" zypper remove wowtype ;;
  esac
  local still_installed=0
  case "$manager" in
    apt-get) dpkg-query -W -f='${db:Status-Status}' wowtype 2>/dev/null | grep -qx installed && still_installed=1 || true ;;
    pacman) pacman -Qq wowtype >/dev/null 2>&1 && still_installed=1 || true ;;
    dnf|zypper) rpm -q wowtype >/dev/null 2>&1 && still_installed=1 || true ;;
  esac
  (( ! still_installed )) || die "WowType 仍显示为已安装；卸载可能已取消。没有报告卸载成功。"
  say "WowType 程序包已卸载。个人设置、词库和其他输入法配置均予保留。"
}

select_platform() {
  [[ "${WOWTYPE_SYSTEM:-$(uname -s)}" == Linux ]] || source_install "WowType 的 fcitx5 插件需要 Linux"
  read_os_release
  machine=${WOWTYPE_ARCH:-$(uname -m)}
  # deb 和 rpm 对同一种架构叫法不同：amd64 / x86_64、arm64 / aarch64
  case "$machine" in
    x86_64|amd64) deb_arch=amd64; rpm_arch=x86_64 ;;
    aarch64|arm64) deb_arch=arm64; rpm_arch=aarch64 ;;
    *) source_install "当前预编译包只有 x86_64 和 arm64；$machine 请从源码构建" ;;
  esac
  local family=" $ID $ID_LIKE " codename
  # deepin 25 的磐石系统基于 OSTree，但 apt-get install 照常能用（系统转给 deepin-immutable-ctl），
  # 所以要在下面「不可变系统」那条之前认出来。deepin 20 的 ID 是大写的 Deepin。
  # UOS 与 deepin 是不同产品。确认桌面、Fcitx 5 和动态库基线前，不把 deepin 包套用到 UOS。
  if [[ "$ID" == uos || "$ID" == uniontech || "$ID" == uniontechos ]]; then
    if [[ "${1:-0}" == 1 ]]; then
      # 卸载只查询系统已有的 deb，不按发行版选择下载包，也不依赖 deepin ABI。
      manager=apt-get
      distro=uos
      return
    fi
    case "$VERSION_ID" in
      25|25.*|25[0-9][0-9])
        distro=uos25; manager=apt-get; return ;;
      *) source_install "统信 UOS ${VERSION_ID:-$VERSION_CODENAME} 尚未验证安装包兼容性" ;;
    esac
  fi
  if [[ "$ID" == kylin || "$ID" == kylin-desktop ]]; then
    case "$VERSION_ID" in
      11|11.*|V11|v11) distro=kylin11 ;;
      *) source_install "银河麒麟桌面操作系统 ${VERSION_ID:-$VERSION_CODENAME} 尚无对应离线包目标" ;;
    esac
    if command -v apt-get >/dev/null; then
      manager=apt-get
    elif command -v dnf >/dev/null; then
      manager=dnf
    else
      source_install "未识别银河麒麟的本地包管理器；离线安装需要目标系统原生包格式"
    fi
    return
  fi
  if [[ "$ID" == openkylin ]]; then
    [[ -x "$(command -v apt-get 2>/dev/null || true)" ]] || source_install "openKylin 缺少 apt-get，无法使用 deb 离线包"
    distro="openkylin${VERSION_ID}"; manager=apt-get; return
  fi
  if is_ubuntu_kylin; then
    case "$VERSION_ID" in
      22.04|24.04|26.04) distro="ubuntu$VERSION_ID"; manager=apt-get; return ;;
      *) source_install "Ubuntu Kylin ${VERSION_ID:-$VERSION_CODENAME} 没有对应的受支持离线包" ;;
    esac
  fi
  # deepin 20 的 ID 是大写的 Deepin。
  if [[ "$ID" == deepin || "$ID" == Deepin ]]; then
    local name=deepin
    case "$name:$VERSION_CODENAME:$VERSION_ID" in
      deepin:crimson:*|*:25|*:25.*) distro=deepin25 ;;
      deepin:beige:*|deepin:*:23|deepin:*:23.*) distro=deepin23 ;;
      *) source_install "$name ${VERSION_ID:-$VERSION_CODENAME} 没有匹配的预编译包（有 deepin 23 和 25；deepin 20 暂不支持）" ;;
    esac
    [[ "$deb_arch" == amd64 ]] || source_install "$name 的预编译包只有 x86_64；$machine 请从源码构建"
    manager=apt-get
    return
  fi
  if [[ -e /run/ostree-booted || "$VARIANT_ID" == *atomic* ]]; then
    source_install "不可变系统请按说明使用 rpm-ostree 或系统自身的包配置"
  fi
  case "$VARIANT_ID" in
    silverblue|kinoite|sericea|onyx|coreos)
      source_install "Fedora $VARIANT_ID 请按说明使用 rpm-ostree" ;;
  esac
  case "$ID" in
    nixos) source_install "NixOS 请使用仓库 flake 和 i18n.inputMethod.fcitx5.addons" ;;
    # 没有预编译包：本机从源码编译（install_packages 的 zypper 一段）
    opensuse-tumbleweed) distro=opensuse-tumbleweed; manager=zypper ;;
    ubuntu)
      case "$VERSION_ID" in
        22.04|24.04|26.04) distro="ubuntu$VERSION_ID"; manager=apt-get ;;
        *) source_install "Ubuntu $VERSION_ID 没有匹配的预编译包" ;;
      esac
      ;;
    debian)
      case "$VERSION_ID" in
        13|13.*) distro=debian13; manager=apt-get ;;
        *) source_install "Debian ${VERSION_ID:-$VERSION_CODENAME} 没有匹配的预编译包" ;;
      esac
      ;;
    fedora)
      [[ "$VERSION_ID" =~ ^[0-9]+$ ]] || source_install "无法识别 Fedora 版本"
      distro="fedora$VERSION_ID"; manager=dnf
      ;;
    *)
      if [[ "$family" == *" manjaro "* ]]; then
        source_install "Manjaro 使用独立软件源，请在本机运行 scripts/package-arch.sh 构建，避免 Arch 二进制 ABI 不匹配"
      elif [[ "$family" == *" arch "* || "$ID" == archlinux || "$ID" == endeavouros || "$ID" == garuda || "$ID" == cachyos ]]; then
        [[ "$rpm_arch" == x86_64 ]] ||
          source_install "Arch Linux 的预编译包只有 x86_64；$machine 请按说明用 scripts/package-arch.sh 在本机构建"
        distro=archlinux; manager=pacman
      elif [[ -n "$UBUNTU_CODENAME" || "$family" == *" ubuntu "* ]]; then
        codename=${UBUNTU_CODENAME:-$VERSION_CODENAME}
        case "$codename" in
          jammy) distro=ubuntu22.04; manager=apt-get ;;
          noble) distro=ubuntu24.04; manager=apt-get ;;
          resolute) distro=ubuntu26.04; manager=apt-get ;;
          *) source_install "$ID 的 Ubuntu 基线 ${codename:-未知} 没有匹配的预编译包" ;;
        esac
      elif [[ -n "$DEBIAN_CODENAME" || "$family" == *" debian "* ]]; then
        codename=${DEBIAN_CODENAME:-$VERSION_CODENAME}
        [[ "$codename" == trixie ]] || source_install "$ID 的 Debian 基线 ${codename:-未知} 没有匹配的预编译包"
        distro=debian13; manager=apt-get
      else
        source_install "$ID 暂无匹配的预编译包，请使用发行版对应的源码构建命令"
      fi
      ;;
  esac
}

package_filename() {
  case "$manager" in
    apt-get) printf 'wowtype_%s_%s_%s.deb\n' "$1" "$distro" "$deb_arch" ;;
    pacman) printf 'wowtype-%s-1-x86_64.pkg.tar.zst\n' "$1" ;;
    dnf) [[ "$distro" == kylin11 ]] && printf 'wowtype-%s-1.kylin11.%s.rpm\n' "$1" "$rpm_arch" || printf 'wowtype-%s-1.fc%s.%s.rpm\n' "$1" "$VERSION_ID" "$rpm_arch" ;;
    zypper) printf 'WowType-%s 源码 + wowtype-data-rime-ice-<词库版本>.tar.gz（本机编译）\n' "$1" ;;
  esac
}

# openSUSE 的编译依赖，和 docs/INSTALL.md「openSUSE Tumbleweed」一节一样（源码用压缩包，不要 git）。
# 已经有 cargo（比如 rustup）就不装 rust、cargo：openSUSE 的 rustup 和 rust 包互相冲突。
zypper_deps() {
  ZYPPER_DEPS=(gcc-c++ make cmake extra-cmake-modules pkgconf-pkg-config curl xz
    fcitx5 fcitx5-devel fcitx5-configtool fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5 fcitx5-qt6 alsa-devel
    python3 python3-gobject python3-gobject-Gdk typelib-1_0-Gtk-4_0 typelib-1_0-Adw-1)
  command -v cargo >/dev/null || ZYPPER_DEPS=(rust cargo "${ZYPPER_DEPS[@]}")
}

# 只提取选定文件的校验值；重复、缺失或无效条目一律拒绝。
manifest_hash() {
  local wanted=$1 manifest=$2 hash filename found= count=0
  while read -r hash filename || [[ -n "$hash" ]]; do
    filename=${filename#\*}
    [[ "$filename" == "$wanted" ]] || continue
    [[ "$hash" =~ ^[[:xdigit:]]{64}$ ]] || return 1
    found=$hash
    ((count += 1))
  done < "$manifest"
  [[ "$count" == 1 ]] || return 1
  printf '%s\n' "$found"
}

# 要用户确认的命令从终端读输入（curl | bash 时标准输入是脚本本身）；没有终端就照常
from_tty() {
  if [[ -z "${WOWTYPE_YES:-}" ]] && { : < /dev/tty; } 2>/dev/null; then
    "$@" < /dev/tty
  else
    "$@"
  fi
}

# 包管理器必须能读取完整事务确认；没有控制终端时拒绝卸载，避免误用管道输入。
from_control_tty() {
  if { : < /dev/tty; } 2>/dev/null; then
    "$@" < /dev/tty
  else
    die "卸载需要交互式控制终端；请在终端中重新运行卸载命令"
  fi
}

install_packages() {
  local -a paths=("${files[@]/#/$tmp/}") offline_apt_paths=() yes=()
  local f
  for f in "${files[@]}"; do offline_apt_paths+=("./$f"); done
  [[ -n "${WOWTYPE_YES:-}" ]] && yes=(--noconfirm)
  if ((offline_required)); then
    command -v unshare >/dev/null || die "国产系统离线安装需要 unshare 提供网络隔离；请先准备该系统组件后重试"
    case "$manager" in
      apt-get)
        local -a local_packages=()
        local plan operation package archive_version installed_info status installed_version
        for f in "${paths[@]}"; do
          package=$(dpkg-deb -f "$f" Package) || die "无法读取本地 DEB 包信息：$f"
          archive_version=$(dpkg-deb -f "$f" Version) || die "无法读取本地 DEB 版本：$f"
          installed_info=$(dpkg-query -W -f='${db:Status-Status} ${Version}\n' "$package" 2>/dev/null || true)
          read -r status installed_version <<< "$installed_info"
          if [[ "$status" == installed && -n "$installed_version" ]] &&
            dpkg --compare-versions "$archive_version" lt "$installed_version"; then
            die "本地包 ${package} 版本低于已安装版本 ${installed_version}；为避免意外降级，已停止安装"
          fi
          local_packages+=("${package%%:*}")
        done
        # APT in Deepin can turn a local archive into a relative Filename and fail
        # while preparing dpkg's arguments. Simulate its offline dependency plan
        # first, then let dpkg install the already-validated local archives.
        plan=$(from_tty "${SUDO[@]}" unshare --net -- env DEBIAN_FRONTEND=noninteractive \
          apt-get --no-download --no-install-recommends --simulate install "${paths[@]}") ||
          die "无法在离线条件下解析本地 DEB 及依赖；请通过授权离线介质准备缺少的依赖"
        while read -r operation package _; do
          case "$operation" in
            Inst)
              package=${package%%:*}
              [[ " ${local_packages[*]} " == *" $package "* ]] ||
                die "缺少离线依赖：${package}；请先通过授权离线介质准备依赖，再重试" ;;
            Conf)
              package=${package%%:*}
              [[ " ${local_packages[*]} " == *" $package "* ]] ||
                die "离线依赖 ${package} 尚未配置；请先修复该依赖后重试" ;;
            Remv)
              die "本地包事务将移除现有软件包：${package}；已停止安装以保护系统" ;;
          esac
        done <<< "$plan"
        from_tty "${SUDO[@]}" unshare --net -- dpkg --install "${paths[@]}" ;;
      dnf)
        "${SUDO[@]}" unshare --net -- dnf --disablerepo='*' install -y "${paths[@]}" ;;
      pacman)
        from_tty "${SUDO[@]}" unshare --net -- pacman -U "${yes[@]}" "${paths[@]}" ;;
      *) die "${distro} 尚未配置经过验证的本地离线包管理路径" ;;
    esac
    return
  fi
  case "$manager" in
    apt-get)
      local -a extra
      case "$distro" in
        # 22.04 没有 fcitx5-frontend-all
        ubuntu22.04) extra=(fcitx5-config-qt fcitx5-frontend-gtk3 fcitx5-frontend-gtk4 fcitx5-frontend-qt5 im-config) ;;
        # deepin 自带 fcitx5 和控制中心里的输入法设置，不装 im-config、fcitx5-config-qt
        deepin*) extra=(fcitx5-frontend-all) ;;
        *) extra=(fcitx5-config-qt fcitx5-frontend-all im-config) ;;
      esac
      "${SUDO[@]}" apt-get update -qq || warn "apt-get update 失败，接着用现有的软件源列表安装"
      "${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y "${paths[@]}" \
        "${extra[@]}" python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1
      ;;
    pacman)
      # 不替用户 -Syu（整机升级该由用户自己决定）；-S 不带 y 不会造成部分升级。
      # 依赖装不上多半是软件源太旧：先 sudo pacman -Syu 再重跑。
      # curl | bash 时标准输入是脚本本身，pacman 的确认要从终端读。
      from_tty "${SUDO[@]}" pacman -S --needed "${yes[@]}" fcitx5 fcitx5-gtk fcitx5-qt \
        fcitx5-configtool python-gobject gtk4 libadwaita ||
        die "依赖装不上：先运行 sudo pacman -Syu 升级系统，再重新安装"
      from_tty "${SUDO[@]}" pacman -U "${yes[@]}" "${paths[@]}"
      ;;
    dnf)
      local -a fcitx_frontends=(fcitx5-configtool fcitx5-gtk3 fcitx5-gtk4 fcitx5-qt5 fcitx5-qt6)
      local desktop=${XDG_CURRENT_DESKTOP:-}
      if [[ "${XDG_SESSION_TYPE:-}" == wayland && ":${desktop,,}:" == *:kde:* ]]; then
        say "检测到 KDE Plasma Wayland：请在系统设置 → 键盘 → 虚拟键盘中选择 Fcitx 5，然后注销重新登录；不添加通用桌面自启动项。"
      else
        fcitx_frontends+=(fcitx5-autostart)
      fi
      "${SUDO[@]}" dnf install -y "${paths[@]}" "${fcitx_frontends[@]}" \
        python3-gobject gtk4 libadwaita gobject-introspection
      ;;
    zypper)
      # 没有预编译包：装编译依赖，下载这一版 tag 的源码，词库用发布页上校验过的词库包（files[0]），
      # 按 docs/INSTALL.md 第 4 节编译，cmake --install 装到 /usr（插件、设置界面、词库、自检工具）
      local -a zy=()
      [[ -n "${WOWTYPE_YES:-}" ]] && zy=(--non-interactive)
      from_tty "${SUDO[@]}" zypper "${zy[@]}" refresh || warn "zypper refresh 失败，接着用现有的软件源安装"
      from_tty "${SUDO[@]}" zypper "${zy[@]}" install -y "${ZYPPER_DEPS[@]}" ||
        die "编译依赖装不上（软件源连不上，或者系统太旧？）：检查网络，或先运行 sudo zypper dup 更新系统，再重新安装"
      local src="$tmp/src"
      mkdir -p "$src/dist/data"
      say "下载 WowType $tag 的源码"
      fetch "${WOWTYPE_SOURCE_URL:-https://github.com/$REPO/archive/refs/tags/$tag.tar.gz}" "$tmp/source.tar.gz" ||
        die "下载 WowType $tag 的源码失败，请检查版本和网络"
      tar -xzf "$tmp/source.tar.gz" -C "$src" --strip-components=1
      tar -xzf "${paths[0]}" -C "$src/dist/data"
      say "编译（要几分钟）"
      (cd "$src" && cargo build --release --locked -p wowtype-core &&
        cmake -S fcitx5-addon -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr &&
        cmake --build build -j"$(nproc)") ||
        die "编译失败。可以按 https://github.com/$REPO/blob/main/docs/INSTALL.md 手动构建"
      "${SUDO[@]}" cmake --install "$src/build"
      [[ -s "$src/build/install_manifest.txt" ]] || die "安装成功但 CMake 未生成卸载清单，无法安全登记源码安装文件"
      "${SUDO[@]}" install -d -m 0755 /var/lib/wowtype
      local manifest_tmp="$tmp/install_manifest.txt"
      cat "$src/build/install_manifest.txt" > "$manifest_tmp"
      if "${SUDO[@]}" test -f /var/lib/wowtype/install_manifest.txt; then
        "${SUDO[@]}" cat /var/lib/wowtype/install_manifest.txt >> "$manifest_tmp"
      fi
      sort -u "$manifest_tmp" -o "$manifest_tmp"
      "${SUDO[@]}" install -m 0644 "$manifest_tmp" "/var/lib/wowtype/install_manifest.txt.$$"
      "${SUDO[@]}" mv -f "/var/lib/wowtype/install_manifest.txt.$$" /var/lib/wowtype/install_manifest.txt
      say "已保存源码卸载清单：/var/lib/wowtype/install_manifest.txt"
      ;;
  esac
}

# GNOME 的候选框靠扩展 Input Method Panel（kimpanel@kde.org）画，活动概览的搜索框里才看得到。
# 发行版仓库里有它的（Debian 12 / 13 的 gnome-shell-extension-kimpanel，Fedora 45 起）就问一句装上并启用；
# 仓库里没有的（Ubuntu、Arch 官方仓库、更早的 Fedora）照旧只给链接。有没有按仓库实际查，不按发行版猜。
KIMPANEL_UUID=kimpanel@kde.org
KIMPANEL_PKG=gnome-shell-extension-kimpanel
KIMPANEL_URL=https://extensions.gnome.org/extension/261/kimpanel/
kimpanel_in_repo() {
  case "$manager" in
    apt-get) apt-cache show "$KIMPANEL_PKG" >/dev/null 2>&1 ;;
    dnf) dnf -q info "$KIMPANEL_PKG" >/dev/null 2>&1 ;;
    *) return 1 ;;
  esac
}
enable_kimpanel() {
  gnome-extensions enable "$KIMPANEL_UUID" 2>/dev/null && return 0
  # 刚装的扩展 GNOME Shell 还没扫到（Wayland 下要重新登录），enable 会失败：直接记进启用列表，登录后生效
  command -v gsettings >/dev/null || return 1
  local current
  current=$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null) || return 1
  [[ "$current" == *"'$KIMPANEL_UUID'"* ]] && return 0
  if [[ "$current" == "@as []" || "$current" == "[]" ]]; then
    current="['$KIMPANEL_UUID']"
  else
    current="${current%]}, '$KIMPANEL_UUID']"
  fi
  gsettings set org.gnome.shell enabled-extensions "$current"
}
gnome_kimpanel() {
  [[ "${XDG_CURRENT_DESKTOP:-}" == *GNOME* ]] && command -v gnome-extensions >/dev/null || return 0
  local installed
  installed=$(gnome-extensions list 2>/dev/null) || return 0
  if grep -qx "$KIMPANEL_UUID" <<<"$installed"; then
    gnome-extensions list --enabled 2>/dev/null | grep -qx "$KIMPANEL_UUID" && return 0
    if confirm "GNOME 扩展 Input Method Panel 装了但没启用（候选框要靠它显示），现在启用吗？"; then
      enable_kimpanel && say "已启用 GNOME 扩展 Input Method Panel" ||
        warn "没启用成功，请在「扩展」应用里打开 Input Method Panel"
    fi
    return 0
  fi
  if kimpanel_in_repo &&
     confirm "GNOME 下候选框要靠扩展 Input Method Panel 显示，现在装上（${KIMPANEL_PKG}）并启用吗？"; then
    local ok=""
    case "$manager" in
      apt-get) "${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y "$KIMPANEL_PKG" && ok=1 ;;
      dnf) "${SUDO[@]}" dnf install -y "$KIMPANEL_PKG" && ok=1 ;;
    esac
    if [[ -n "$ok" ]] && enable_kimpanel; then
      say "已装上并启用 GNOME 扩展 Input Method Panel（注销重新登录后生效）"
      relogin=1
      return 0
    fi
    warn "Input Method Panel 没装好，可以从 ${KIMPANEL_URL} 安装"
    return 0
  fi
  warn "GNOME 下建议装扩展 Input Method Panel（${KIMPANEL_URL}），活动概览的搜索框里才能显示候选框"
}

# Detect installed browser launchers without changing their desktop files or
# claiming that the input method works. The session type is not necessarily the
# browser's Ozone backend, so users must verify input in each browser directly.
report_browser_compatibility() {
  local entry name command found=0 session=${XDG_SESSION_TYPE:-unknown}
  local -a browsers=(
    'Microsoft Edge:microsoft-edge:microsoft-edge-stable'
    'Google Chrome:google-chrome:google-chrome-stable'
    'Chromium:chromium:chromium-browser'
    'Brave:brave-browser:brave'
    'Firefox:firefox'
    'VS Code:code:code-insiders'
  )
  local -a detected=()
  for entry in "${browsers[@]}"; do
    name=${entry%%:*}
    command=${entry#*:}
    while [[ "$command" == *:* ]]; do
      if command -v "${command%%:*}" >/dev/null 2>&1; then
        detected+=("$name")
        break
      fi
      command=${command#*:}
    done
    if [[ "$command" != *:* ]] && command -v "$command" >/dev/null 2>&1; then
      detected+=("$name")
    fi
  done

  if ((${#detected[@]})); then
    say "检测到浏览器/应用：$(IFS='、'; echo "${detected[*]}")"
  else
    say "未检测到常见浏览器命令；安装不会替你安装浏览器。"
  fi
  case "$session" in
    wayland|x11) say "当前桌面会话：${session}。浏览器实际使用的 Wayland/XWayland 后端需按应用单独确认。" ;;
    *) say "未能识别当前图形会话类型；浏览器后端尚未核验。" ;;
  esac
  if ((${#detected[@]})); then
    echo "    安装器只检测到应用存在，不代表中文输入已验证。请切换到 WowType，实际输入 nihao、选择候选词并确认中文上屏。"
    echo "    先用浏览器默认启动方式测试；仅在确认输入失败后再查对应版本的兼容方案。安装器不会修改启动参数。"
    echo "    重启 Fcitx 5 后，需彻底退出并重新打开 Chromium/Electron 应用再测。"
  fi
}

main() {
  local plan=0 uninstall=0 help=0
  while (($#)); do
    case "$1" in
      --help|-h) help=1 ;;
      --print-plan) plan=1 ;;
      --uninstall) uninstall=1 ;;
      --yes|-y) WOWTYPE_YES=1; export WOWTYPE_YES ;;
      --no-im-config) WOWTYPE_NO_IM_CONFIG=1; export WOWTYPE_NO_IM_CONFIG ;;
      --no-restart) WOWTYPE_NO_RESTART=1; export WOWTYPE_NO_RESTART ;;
      --offline-dir)
        shift
        (($#)) && [[ "$1" != -* ]] || die "--offline-dir 需要本地目录"
        OFFLINE_DIR=$1 ;;
      --version)
        shift
        (($#)) && [[ "$1" != -* ]] || die "--version 需要版本号"
        WOWTYPE_VERSION=$1; export WOWTYPE_VERSION
        ;;
      *) die "未知参数：$1（用 --help 查看用法）" ;;
    esac
    shift
  done
  if ((help)); then usage; return; fi
  ((plan + uninstall <= 1)) || die "--print-plan 和 --uninstall 不能同时使用"
  if [[ -n "${WOWTYPE_VERSION:-}" && ! "$WOWTYPE_VERSION" =~ ^v?[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$ ]]; then
    die "无效的版本号：$WOWTYPE_VERSION"
  fi
  [[ "$REPO" =~ ^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]] || die "WOWTYPE_REPO 必须是 owner/repo"
  if [[ "$(uname -s)" == Linux && "${WOWTYPE_SYSTEM:-Linux}" != Linux ]] && (
    ID= NAME= PRETTY_NAME=
    is_offline_distribution || {
      unset WOWTYPE_OS_RELEASE
      read_os_release
      is_offline_distribution
    }
  ); then
    die "此操作系统强制离线，不能通过测试参数切换安装平台"
  fi
  if [[ "${WOWTYPE_SYSTEM:-$(uname -s)}" == Linux ]]; then
    # Test fixtures can add a match but cannot override the actual system policy.
    if [[ -n "${WOWTYPE_OS_RELEASE:-}" ]] && (
      unset WOWTYPE_OS_RELEASE
      read_os_release
      is_offline_distribution
    ); then
      offline_required=1
    fi
    read_os_release
    if ((offline_required)) || is_offline_distribution; then
      offline_required=1
      if ((!uninstall && !plan)) && [[ -n "$MIRROR" ]]; then
        die "此操作系统强制离线，不能配置 GitHub 代理或其他联网例外"
      fi
      MIRROR=
    fi
  fi
  if ((!offline_required)) && [[ -n "$OFFLINE_DIR" ]]; then
    die "--offline-dir 只适用于强制离线的国产系统；普通系统继续使用原有安装路径"
  fi
  if ((!uninstall && !offline_required)); then setup_mirror "$plan"; fi
  if [[ "${WOWTYPE_SYSTEM:-$(uname -s)}" == Darwin ]]; then
    [[ -z "${WOWTYPE_NO_IM_CONFIG:-}" && -z "${WOWTYPE_NO_RESTART:-}" ]] || die "--no-im-config 和 --no-restart 只适用于 Linux 输入法设置"
    if ((uninstall)); then
      local app="$HOME/Library/Input Methods/WowType.app/Contents/MacOS/WowType"
      [[ -x "$app" ]] || die "没有找到已安装的 WowType；请确认当前 macOS 用户或从输入法 App 运行卸载"
      "$app" --uninstall
      return
    fi
    macos_install "$plan"
    return
  fi
  if ((!uninstall)) && { has_vendor_marker || is_ubuntu_kylin_lsb; }; then
    case "$ID" in
      uos|uniontech|uniontechos|deepin|kylin|kylin-desktop|openkylin|ubuntukylin|ubuntu-kylin) ;;
      ubuntu) is_ubuntu_kylin || die "系统厂商标识与 os-release 不一致，无法安全选择安装包" ;;
      *) die "系统厂商标识与 os-release 不一致，无法安全选择安装包" ;;
    esac
  fi
  select_platform "$uninstall"
  if ((plan)); then
    local requested=${WOWTYPE_VERSION:-<版本>}
    printf '系统：%s %s\n包基线：%s\n包管理器：%s\n仓库：%s\n包文件：%s\n' \
      "$ID" "$VERSION_ID" "$distro" "$manager" "$REPO" \
      "$(package_filename "${requested#v}")"
    ((offline_required)) && printf '网络策略：强制离线；安装仅接受 --offline-dir 中的本地包\n'
    if [[ "$manager" == zypper ]]; then
      zypper_deps
      printf '编译依赖：%s\n' "${ZYPPER_DEPS[*]}"
    fi
    [[ -z "$MIRROR" ]] || printf 'GitHub 代理：%s\n' "$MIRROR"
    return
  fi
  if ((uninstall)); then
    uninstall_linux
    return
  fi
  if ((offline_required)); then
    [[ -n "$OFFLINE_DIR" ]] || die "此操作系统强制离线；请准备与本机发行版、架构匹配的包目录并传入 --offline-dir"
    [[ -d "$OFFLINE_DIR" && -r "$OFFLINE_DIR/SHA256SUMS" ]] || die "离线目录必须包含可读的 SHA256SUMS"
    [[ -n "${WOWTYPE_VERSION:-}" ]] || die "离线安装必须用 --version 指明本地包版本，不能联网查询最新版"
  fi
  if [[ $EUID -eq 0 ]]; then
    [[ -n "${SUDO_USER:-}" ]] && die "请直接用普通用户运行，不要加 sudo（需要时脚本会自己调 sudo）"
    SUDO=()
  else
    command -v sudo >/dev/null || die "需要 sudo 来安装软件包"
    SUDO=(sudo)
  fi
  command -v "$manager" >/dev/null || die "找不到当前发行版的包管理器 $manager"
  if ((!offline_required)); then
    command -v curl >/dev/null || command -v wget >/dev/null || die "需要 curl 或 wget，请先用发行版的包管理器安装"
  fi
  command -v sha256sum >/dev/null || die "需要 sha256sum（coreutils）校验安装包"

  local tag version package base
  tag=${WOWTYPE_VERSION:-$(latest_tag)}
  version=${tag#v}
  [[ "$version" =~ ^[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$ ]] || die "无效的版本号：$version"
  package=$(package_filename "$version")

  tmp=$(mktemp -d)   # 退出时的 trap 还要用它
  trap 'rm -rf "${tmp:-}"' EXIT
  chmod 755 "$tmp"   # apt 用 _apt 用户读本地包

  say "WowType ${version}（$ID → ${distro}）"
  if [[ "$manager" == zypper ]]; then
    zypper_deps
    say "$ID 没有预编译包，要在本机从源码编译（几分钟）。先用 zypper 安装这些编译依赖："
    printf '    %s\n' "${ZYPPER_DEPS[*]}"
    confirm "安装这些依赖，再下载 WowType $version 的源码和词库编译安装吗？" || die "已取消，什么都没装"
  fi
  if ((offline_required)); then
    [[ -f "$OFFLINE_DIR/$package" ]] || die "离线目录缺少目标系统包：$package"
    cp -- "$OFFLINE_DIR/SHA256SUMS" "$tmp/SHA256SUMS"
    files=("$package")
  else
    tag=$(fetch_release_sums "$tag" "$tmp/SHA256SUMS") ||
      die "下载 $version 的 SHA256SUMS 失败，请检查版本和网络；发布页：https://github.com/$REPO/releases"
    base=${WOWTYPE_BASE_URL:-"https://github.com/$REPO/releases/download/$tag"}
    files=()
    if [[ "$manager" != zypper ]]; then
      manifest_hash "$package" "$tmp/SHA256SUMS" >/dev/null ||
        source_install "WowType $version 没有 $distro 的有效安装包（${package}）"
      files=("$package")
    fi
  fi
  # 0.3.3 及以前的 deb 词库是单独的包；openSUSE 源码编译用词库压缩包；其他格式不另装词库。
  local hash filename data= pattern=
  case "$manager" in
    apt-get) pattern='^wowtype-data-rime-ice_[a-zA-Z0-9._+~^-]+_all\.deb$' ;;
    zypper) pattern='^wowtype-data-rime-ice-[a-zA-Z0-9._+~^-]+\.tar\.gz$' ;;
  esac
  if [[ -n "$pattern" ]]; then
    while read -r hash filename || [[ -n "$hash" ]]; do
      filename=${filename#\*}
      if [[ "$filename" =~ $pattern ]]; then
        [[ -z "$data" ]] || die "SHA256SUMS 包含多个词库包"
        data=$filename
      fi
    done < "$tmp/SHA256SUMS"
    [[ -z "$data" ]] || files+=("$data")
  fi
  [[ "$manager" != zypper || -n "$data" ]] ||
    source_install "WowType $version 的发布页没有词库包（wowtype-data-rime-ice-*.tar.gz）"
  local f expected actual
  for f in "${files[@]}"; do
    if ((offline_required)); then
      [[ -f "$OFFLINE_DIR/$f" ]] || die "离线目录缺少目标包：$f"
      cp -- "$OFFLINE_DIR/$f" "$tmp/$f"
    fi
    expected=$(manifest_hash "$f" "$tmp/SHA256SUMS") || die "$f 缺少唯一且有效的 SHA256"
    if ((offline_required)); then say "校验本地安装包 $f"; else say "下载并校验 $f"; fi
    if ((!offline_required)); then fetch "$base/$f" "$tmp/$f"; fi
    actual=$(sha256sum "$tmp/$f")
    if [[ "${actual%% *}" != "${expected,,}" ]]; then
      if ((offline_required)); then
        die "$f 校验和对不上，请从可信离线介质重新准备该包和 SHA256SUMS"
      else
        die "$f 校验和对不上，请重新下载"
      fi
    fi
    chmod 644 "$tmp/$f"
  done

  say "安装（需要时会要求输入密码）"
  install_packages

  # 没有中文字体时，候选窗和设置界面会显示方框。只提示，不改变离线系统的软件源。
  if command -v fc-list >/dev/null; then
    local chinese_fonts
    if chinese_fonts=$(fc-list :lang=zh 2>/dev/null) && [[ -z "$chinese_fonts" ]]; then
      warn "未检测到中文字体，候选词可能显示为方框。请从系统软件源或可信离线介质安装中文字体后重新打开应用。"
    fi
  fi

  # 输入法框架、输入法列表交给 wowtype-config --setup（直接装包的用户在设置第一页点「一键设置」是同一套）：
  #   fcitx5 没在跑：输入法框架不是 fcitx5 时问一句再 im-config -n fcitx5，写好 fcitx5 的输入法列表，要注销重新登录
  #   在跑但还没载入 WowType：问一句再重启 fcitx5，加进输入法列表；在跑也认得：直接加
  # 问话从终端读（from_tty）；WOWTYPE_YES / WOWTYPE_NO_IM_CONFIG / WOWTYPE_NO_RESTART 照旧。
  # deepin 默认就是 fcitx5（经 deepin-im），不去动输入法框架
  local relogin="" restarted="" code=0
  local -a setup=(--setup)
  [[ -n "${WOWTYPE_YES:-}" ]] && setup+=(--yes)
  [[ -n "${WOWTYPE_NO_IM_CONFIG:-}" || "$distro" == deepin* ]] && setup+=(--no-im-config)
  [[ -n "${WOWTYPE_NO_RESTART:-}" ]] && setup+=(--no-restart)
  if ! command -v wowtype-config >/dev/null || ! wowtype-config --self-test >/dev/null 2>&1; then
    warn "设置界面用不了（缺 PyGObject / GTK 4 / libadwaita？），请在「Fcitx 5 配置」里手动添加 WowType"
  else
    from_tty wowtype-config "${setup[@]}" || code=$?
    case "$code" in
      0) ;;
      2) relogin=1 ;;   # 切了输入法框架或 fcitx5 没在跑
      3) restarted=1 ;; # 刚重启了 fcitx5
      4) ;;             # 用户没答应或不让重启，wowtype-config 已经说了还差哪一步
      *) warn "没设置好，请在「WowType 设置」第一页点「一键设置」" ;;
    esac
  fi

  if ((!offline_required)); then
    gnome_kimpanel
    report_browser_compatibility
  fi

  echo
  say "已安装 WowType $version"
  if [[ -n "$relogin" ]]; then
    echo "    注销并重新登录，然后按 Ctrl+空格 切换到 WowType，打 nihao 试试。"
  else
    echo "    按 Ctrl+空格 切换到 WowType，打 nihao 试试。"
  fi
  [[ -n "$restarted" ]] &&
    echo "    刚重启了 fcitx5：Chrome、VS Code、微信等 Chromium/Electron 程序要彻底退出再打开才能打中文。"
  echo "    设置在应用菜单「WowType 设置」里。"
  if ((offline_required)); then
    echo "    当前系统保持离线。升级时请用授权离线介质重新运行安装脚本。"
  else
    echo "    以后有新版本会自动提醒。"
  fi
}

if [[ -z "${BASH_SOURCE[0]-}" || "${BASH_SOURCE[0]-}" == "$0" ]]; then
  main "$@"
fi
