#!/usr/bin/env bash
# 从万象拼音（rime_wanxiang）生成万象词库。0.7.18 以后它是默认词库，scripts/make-data.sh 调这个脚本放进数据目录的
# wanxiang/，各安装包装到系统数据目录的 wanxiang/ 下（雾凇还是数据目录里的 lexicon.tsv，设置里可以切回去）。
#
#   scripts/make-wanxiang.sh [rime_wanxiang 目录] [输出目录] [打包目录]
#
# 不给 rime_wanxiang 目录时自动 git clone 一份（--depth 1）。输出目录里：
#   lexicon.tsv   中文词库（条数生成时打出来）
#   LICENSE       万象的许可证（CC BY 4.0），随数据一起分发
#   SOURCE.txt    数据来源、版本和 WowType 做了哪些改动（CC BY 要求注明）
#   VERSION       万象词库的版本
# 给了打包目录时再打成 wowtype-data-wanxiang-<版本>.tar.gz：0.7.18 及以前的设置里「下载万象」下的是它，
# 发版时照旧放到 Release 上（新版不用它）。包里只能有上面四个文件，lexicon.tsv 至少 10 万条，
# 0.7.18 及以前的版本才肯装（规矩写在 v0.7.18 的 spec/lexicon-pack.json）。
#
# 只用万象的词条。它的 .gram 语法模型是 librime 的 octagram 格式，WowType 用不了，
# 语言模型和英文词表还是默认数据里的 words.lm、english.txt。
set -euo pipefail
cd "$(dirname "$0")/.."

SRC=${1:-}
OUT=${2:-dist/wanxiang}
PKG=${3:-}
mkdir -p "$OUT"

if [[ -z "$SRC" ]]; then
  SRC=$(mktemp -d)/rime_wanxiang
  git clone --depth 1 https://github.com/amzxyz/rime_wanxiang.git "$SRC"
fi

# 万象的总词频约 12 亿，雾凇约 75 亿；核心里自定义词、热词等几个绝对词频是照雾凇定的，
# 所以先整体缩放到同样的总词频
SCALE_TOTAL=7500000000
# dicts/cuoyin 是故意收的错音错字（秘鲁 mì lǔ、炽热 zhì rè），万象靠 lua 在候选旁提示正确读音，
# WowType 没有这个提示，收进来只会让人照错的读音打出字却不知道，所以不要
SKIP=(dicts/cuoyin)

skip_args=()
for name in "${SKIP[@]}"; do skip_args+=(--skip-import "$name"); done
# 万象把繁体字带着正经词频收在词库里（gei 第二个是「給」，guo 第一页有「過」「國」），WowType 的词库只放简体、
# 繁体输出由引擎转换，所以简体字的繁体写法降到最后（tools/rime2tsv.py --demote-traditional）。
# 有些常用词的词频明显偏（「老是」是「老师」的 38 倍），按 data/wanxiang-freq.tsv 提到同音的那个词前面（--raise-over）；
# 「成功地」「顺利地」这类副词有的只记了 di，按 data/wanxiang-readings.tsv 补上 de（--add-readings，只列出来、不组句）
python3 tools/rime2tsv.py "${skip_args[@]}" --scale-total "$SCALE_TOTAL" \
  --demote-traditional core/data/s2t.tsv --raise-over data/wanxiang-freq.tsv \
  --add-readings data/wanxiang-readings.tsv \
  "$SRC/wanxiang.dict.yaml" > "$OUT/lexicon.wanxiang.tsv"
python3 tools/add_hotwords.py "$OUT/lexicon.wanxiang.tsv" data/hotwords.tsv > "$OUT/lexicon.tsv"
rm "$OUT/lexicon.wanxiang.tsv"
cp "$SRC/LICENSE" "$OUT/LICENSE"

COMMIT=$(git -C "$SRC" rev-parse HEAD 2>/dev/null || echo unknown)
DATE=$(git -C "$SRC" log -1 --format=%cs 2>/dev/null || date +%F)
IMPORTS=$(sed -n '/^import_tables:/,/^[^ ]/p' "$SRC/wanxiang.dict.yaml" |
  sed -n 's/^ *- *\([^ #]*\).*/\1/p' | grep -vxF -f <(printf '%s\n' "${SKIP[@]}") | paste -sd' ')
cat > "$OUT/SOURCE.txt" <<EOF
数据来源：万象拼音 rime_wanxiang（https://github.com/amzxyz/rime_wanxiang，作者 amzxyz），
许可证 CC BY 4.0，见 LICENSE。
版本：${COMMIT}（${DATE}）

WowType 做的改动（tools/rime2tsv.py、tools/add_hotwords.py，脚本 scripts/make-wanxiang.sh）：
- 只取 wanxiang.dict.yaml 引用的这些词库：$IMPORTS
  没有收 ${SKIP[*]}（错音错字，WowType 没有读音提示）。
- 拼音去掉声调，ü 写成 v（ā bà -> a ba，lǜ -> lv），只留文字、拼音、词频三列。
- 同一个词同一个读音出现多次时取最大词频。
- 词频整体乘同一个系数，让总和为 ${SCALE_TOTAL}（和默认的雾凇词库同一个量级），
  排序不变。
- 简体单字的繁体写法（同一个读音，比如「给 gei」的「給」、「发 fa」的「發」「髮」）词频降到 1 以下，
  只排在同音字最后、不拿来组句：WowType 的词库只放简体，要繁体时由输入法转换。
- 按 data/wanxiang-freq.tsv 把十几个常用词的词频提到同音的另一个词的 2 倍（老师 / 老是、巴西 / 把戏），
  只收对话语料、维基、雾凇词库三边都认它更常用的。
- 按 data/wanxiang-readings.tsv 补几十个漏收的读音（「成功地」「顺利地」这类副词只记了 di，补上 de），
  词频 0.9：单打这个词时列出来，不拿来组句。
- 合进 WowType 的热词表 data/hotwords.tsv（AI、工作、网络用语）。
没有用万象的 .gram 语法模型。
EOF
# 万象词库的版本 = 万象提交日期 + WowType 的修订号（只改了转换方式、热词表时加 REV，万象换新日期时归 0）
# 1：「嗯」加读音 en（#390）。
# 2：简体单字的繁体写法降到最后（給、過、國不再占第一页）。
# 3：「嗯」加读音 eng；data/wanxiang-freq.tsv 的词频修正（laoshi 先出「老师」）。
# 4：data/wanxiang-readings.tsv 补漏收的读音（「成功地」「顺利地」读 de）。
REV=4
VERSION="${DATE//-/.}.$REV"
echo "$VERSION" > "$OUT/VERSION"
# 版本标记（docs/DATA.md「数据版本标记」）。名字是它在系统数据目录里的路径 wanxiang/lexicon.tsv，不叫 lexicon.tsv：
# 它不是雾凇那份 lexicon.tsv 的另一版，用户拿它换掉 ~/.local/share/wowtype/lexicon.tsv 时插件不会当成旧副本让给雾凇
python3 tools/datamark.py stamp "$OUT/lexicon.tsv" wanxiang/lexicon.tsv "$VERSION" \
  --source "rime_wanxiang ${COMMIT:0:12} (${DATE})"

LINES=$(grep -vc '^#' "$OUT/lexicon.tsv" || true)
echo "词库 $LINES 条 -> $OUT/lexicon.tsv（万象 ${DATE}，修订 ${REV}）"
if (( LINES < 500000 )); then
  echo "词库条数太少，rime_wanxiang 的目录结构可能变了" >&2
  exit 1
fi
for word in 你好 中国 输入法; do
  grep -qP "\t$word\t" "$OUT/lexicon.tsv" || { echo "词库里没有「${word}」，转换有问题" >&2; exit 1; }
done

if [[ -n "$PKG" ]]; then
  mkdir -p "$PKG"
  tarball="$PKG/wowtype-data-wanxiang-$VERSION.tar.gz"
  tar -C "$OUT" -czf "$tarball" lexicon.tsv LICENSE SOURCE.txt VERSION
  echo "$tarball"
fi
