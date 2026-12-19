#!/usr/bin/env bash
# 建 Claude 分诊、看板用到的标签。只建这里列的新标签（已有的会改成这里的颜色和说明，不会重复建）；
# GitHub 自带的 bug、enhancement、question、documentation、duplicate、invalid、wontfix 不动。
# 标签的意思和怎么用见 CLAUDE.md「issue 标签」。改了这里也要改 claude-triage.yml 里的标签清单。
#
#   .github/claude/setup-labels.sh [owner/repo]
set -euo pipefail
repo="${1:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}"
mk() { gh label create "$1" --repo "$repo" --color "$2" --description "$3" --force >/dev/null && echo "✓ $1"; }

mk "area:ranking"      "1d76db" "候选排序：词频、纠错、模糊音、简拼、联想"
mk "area:keys"         "1d76db" "按键：中英切换、快捷键、Shift / CapsLock、选词翻页"
mk "area:punct"        "1d76db" "标点和符号：全半角、自动配对、符号面板"
mk "area:candidate-ui" "1d76db" "候选框：位置、样式、主题、字号"
mk "area:app-compat"   "1d76db" "某个应用里打不了字或表现不对（浏览器、Electron、微信、终端…）"
mk "area:voice"        "1d76db" "语音输入"
mk "area:translate"    "1d76db" "互译、整理、翻译模型"
mk "area:lexicon"      "1d76db" "词库、自定义词、学词"
mk "area:scheme"       "1d76db" "双拼、五笔等输入方案"
mk "area:settings"     "1d76db" "设置界面"
mk "area:install"      "1d76db" "安装、更新、打包、发行版支持"
mk "area:sync"         "1d76db" "跨设备复制粘贴、同步"
mk "platform:linux"    "c5def5" "Linux（fcitx5）"
mk "platform:macos"    "c5def5" "macOS"
mk "platform:windows"  "c5def5" "Windows"
mk "needs-info"        "fbca04" "缺复现信息，等反馈"
mk "claude-fix"        "7057ff" "维护者确认后交给 Claude 修，开 PR 到 pre-release"
mk "claude-triaged"    "ededed" "已由 Claude 分诊"
mk "maintainer-dashboard" "0e8a16" "每周维护看板（claude-digest 自动更新）"
