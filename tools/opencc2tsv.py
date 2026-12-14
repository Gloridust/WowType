#!/usr/bin/env python3
"""用 OpenCC 生成简繁映射表（TSV：简体<TAB>繁体）。

先输出字符映射；给了 OpenCC 的词组表时，再输出词组映射，
引擎转换时词组按最长匹配优先，「头发 -> 頭髮」「干净 -> 乾淨」这类一对多的字就能转对。

词组整张照收，不挑「逐字转会转错」的那些：OpenCC 自己也是拿整张词组表从左到右
最长匹配，逐字就能转对的词组在整句里还负责挡住别的词组（「为了」挡住「为了解决」
里的「了解 -> 瞭解」，「控制」挡住「控制面板」里的「制面 -> 製麪」）。少收一个，
整句就可能和 OpenCC 转得不一样；整张照收，引擎的结果和 OpenCC 一致。

OpenCC 的 s2t 出的是它自己的「OpenCC 标准」字形，有些字台湾和香港的标准写法都不是那样：「为」出「爲」、
「审核」出「審覈」、「吃」出「喫」（#410）。两地写法一致的 21 个字最后再换成两地的写法，见 COMMON_GLYPHS；
两地不一样的（裏 / 裡、羣 / 群、麪 / 麵）照 OpenCC 标准，不替用户选地区。

OpenCC 是 Apache-2.0。词组表要和 pip 装的 opencc 是同一个版本（版本号会写进表头）。
1.4.1 的 s2t 用两张词组表的并集：源码里的 STPhrases.txt，和构建时生成、只有 ocd2 的
STPhrases_GeneratedFromRegionalPhrases（从 pip 包里导出）。现在仓库里的表这样生成：

    python3 -m venv /tmp/occ && /tmp/occ/bin/pip install opencc==1.4.1
    curl -LO https://raw.githubusercontent.com/BYVoid/OpenCC/ver.1.4.1/data/dictionary/STPhrases.txt
    C=$(echo /tmp/occ/lib/python3*/site-packages/opencc/clib)
    $C/bin/opencc_dict -i $C/share/opencc/STPhrases_GeneratedFromRegionalPhrases.ocd2 \\
        -o Regional.txt -f ocd2 -t text
    /tmp/occ/bin/python tools/opencc2tsv.py STPhrases.txt Regional.txt > core/data/s2t.tsv
    python3 tools/datamark.py stamp core/data/s2t.tsv s2t.tsv <生成日期>.0 --source "OpenCC 1.4.1"

最后一步加数据版本标记（docs/DATA.md「数据版本标记」）：版本是生成日期加修订号（2026.11.14.0），
换 OpenCC 版本、重新生成时换成当天的日期，同一天再改就加修订号。插件靠它认出用户目录里的旧副本。

只要字符映射时不给参数。只改了 COMMON_GLYPHS、不想重新装 OpenCC 时，把现成的表过一遍：

    python3 tools/opencc2tsv.py --common-glyphs core/data/s2t.tsv > 新表
"""

import sys

# OpenCC 标准字形 -> 台湾（TWVariants）和香港（HKVariants）一致的写法：OpenCC 1.1.9 的 t2tw、t2hk
# 把 CJK 基本区和扩展 A 区逐字转一遍，两边结果一样、又和原字不同的，一个不落。
COMMON_GLYPHS = dict(
    "僞偽 喫吃 嬀媯 擡抬 棱稜 潙溈 潨潀 爲為 癡痴 皁皂 祕秘 竈灶 糉粽 纔才 脣唇 蔿蒍 衆眾 覈核 踊踴 鉢缽 鍼針".split()
)

# 左边这些字里，简体平时也用的只有这两个，单字要跟着换；别的（爲、喫）只会是特意挑出来的，照原样给
ALSO_SIMPLIFIED = "棱踊"


def common_glyphs(text):
    return "".join(COMMON_GLYPHS.get(ch, ch) for ch in text)


def char_row(ch, converted):
    """单字的映射；不用写进表里的是 None。"""
    to = common_glyphs(converted)
    if to == ch or len(to) != 1 or (ch in COMMON_GLYPHS and ch not in ALSO_SIMPLIFIED):
        return None
    return f"{ch}\t{to}\n"


def rewrite(path):
    """现成的表换成两地一致的写法。换完和简体一样的单字不用再写（词组留着：它们还负责挡住别的词组）。"""
    head, chars, rest = [], {}, []
    with open(path, encoding="utf-8") as f:
        for line in f:
            cols = line.rstrip("\n").split("\t")
            if line.startswith("#"):
                head.append(line)
            elif len(cols[0]) == 1 and len(cols[1]) == 1:
                chars[cols[0]] = cols[1]
            else:
                rest.append(f"{cols[0]}\t{common_glyphs(cols[1])}\n")
    for ch in ALSO_SIMPLIFIED:
        chars.setdefault(ch, ch)
    # 和重新生成时一样的先后：基本区在前，扩展 A 区在后
    order = sorted(chars, key=lambda ch: (ord(ch) < 0x4E00, ord(ch)))
    rows = [row for ch in order if (row := char_row(ch, chars[ch]))]
    sys.stdout.writelines(head + rows + rest)
    print(f"{len(rows)} 条字符映射，{len(rest)} 条词组映射", file=sys.stderr)


def read_phrases(paths):
    """词组表：简体词组 -> 文件里的第一个繁体写法，去重、保持顺序。"""
    seen = {}
    for path in paths:
        with open(path, encoding="utf-8") as f:
            for line in f:
                if line.startswith("#"):
                    continue
                cols = line.rstrip("\n").split("\t")
                key = cols[0].strip()
                if len(key) > 1 and len(cols) > 1:
                    seen.setdefault(key, cols[1].split(" ")[0])
    return seen


def main():
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__, file=sys.stderr)
        return 2
    if sys.argv[1:2] == ["--common-glyphs"] and len(sys.argv) == 3:
        rewrite(sys.argv[2])
        return 0
    try:
        import opencc
    except ImportError:
        print("需要先安装：pip install opencc", file=sys.stderr)
        return 1

    conv = opencc.OpenCC("s2t")
    version = getattr(opencc, "__version__", "?")
    out = sys.stdout
    out.write(f"# 由 tools/opencc2tsv.py 生成，数据来源 OpenCC {version} (Apache-2.0)\n")
    out.write("# 简体<TAB>繁体；左边多于一个字的是词组，转换时最长匹配优先\n")

    chars = 0
    ranges = [(0x4E00, 0x9FFF), (0x3400, 0x4DBF)]
    for lo, hi in ranges:
        for code in range(lo, hi + 1):
            ch = chr(code)
            row = char_row(ch, conv.convert(ch))
            if row:
                out.write(row)
                chars += 1
    print(f"生成 {chars} 条字符映射", file=sys.stderr)

    if len(sys.argv) > 1:
        phrases = read_phrases(sys.argv[1:])
        stale = 0
        for p, listed in phrases.items():
            t = conv.convert(p)
            stale += t != listed
            out.write(f"{p}\t{common_glyphs(t)}\n")
        print(f"生成 {len(phrases)} 条词组映射", file=sys.stderr)
        if stale:
            # 词组表和 pip 的 opencc 不是同一个版本：字和词会来自两个版本
            print(f"警告：{stale} 个词组 OpenCC {version} 转出来和词组表写的不一样，"
                  "检查两边版本是否一致", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
