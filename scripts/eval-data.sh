#!/usr/bin/env bash
# 生成排序评测用的数据目录，和 CI「排序评测」任务用的一样：rime-ice 钉在 tools/eval/baseline.tsv
# 「# 数据」一行记的提交上，不带整句增强模型（eval.sh、invariants.sh 不用 nnlm.bin）。
#
#   scripts/eval-data.sh [输出目录，默认 target/eval-data]
#   scripts/eval.sh target/eval-data
#   scripts/invariants.sh target/eval-data
#
# rime-ice 的那个提交和下载的 words.lm 缓存在 target/eval-cache/（WOWTYPE_EVAL_CACHE 可以改），第二次不用再下载。
# 本机有 words.lm 时可以用 WOWTYPE_LM_FILE=path/to/words.lm（make-data.sh 照样核对 sha256）。
# 输出目录每次都重新生成：data/ 下的热词、词频表改了也算数。
set -euo pipefail
cd "$(dirname "$0")/.."

OUT=${1:-target/eval-data}
CACHE=${WOWTYPE_EVAL_CACHE:-target/eval-cache}

want=$(awk -F'\t' '$1 == "# 数据" { print $3 }' tools/eval/baseline.tsv)
want_version=$(awk -F'\t' '$1 == "# 数据" { print $2 }' tools/eval/baseline.tsv)
if [[ ! "$want" =~ ^[0-9a-f]{7,40}$ ]]; then
  echo "tools/eval/baseline.tsv 的「# 数据」一行没记 rime-ice 的提交" >&2
  exit 1
fi

mkdir -p "$CACHE"
RIME=$CACHE/rime-ice
if [[ "$(git -C "$RIME" rev-parse HEAD 2>/dev/null || true)" != "$want"* ]]; then
  rm -rf "$RIME"
  git init -q "$RIME"
  git -C "$RIME" fetch -q --depth 1 https://github.com/iDvel/rime-ice.git "$want"
  git -C "$RIME" checkout -q FETCH_HEAD
fi

if [[ -z "${WOWTYPE_LM_FILE:-}" && -s "$CACHE/words.lm" ]]; then
  export WOWTYPE_LM_FILE=$CACHE/words.lm
fi

# 只删空目录或者上次生成的数据目录，免得把别的目录（比如写错成 .）整个删掉
if [[ -e "$OUT" ]]; then
  if [[ -d "$OUT" && ( -z "$(ls -A "$OUT")" || ( -f "$OUT/VERSION" && -f "$OUT/DATA-MANIFEST" && -f "$OUT/lexicon.tsv" ) ) ]]; then
    rm -rf "$OUT"
  else
    echo "$OUT 里已经有别的东西（不是空目录，也不像上次生成的评测数据），不删。换一个目录，或者自己先清掉。" >&2
    exit 1
  fi
fi
WOWTYPE_NO_NNLM=1 scripts/make-data.sh "$RIME" "$OUT"
[[ -s "$CACHE/words.lm" ]] || cp "$OUT/words.lm" "$CACHE/words.lm"

have_version=$(cat "$OUT/VERSION")
if [[ "$have_version" != "$want_version" ]]; then
  echo "注意：生成的词库版本是 ${have_version}，基线记的是 ${want_version}（scripts/make-data.sh 的 REV 改过？）。" >&2
  echo "      eval.sh 照样比，但数字变了可能是数据变了，不是排序变了。" >&2
fi
echo "评测数据在 ${OUT}（rime-ice ${want:0:7}，词库 ${have_version}）"
