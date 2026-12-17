#!/usr/bin/env python3
"""把 Rime 词库（.dict.yaml）转成 WowType 的 lexicon TSV。

用法：
    python3 tools/rime2tsv.py rime_ice.dict.yaml > lexicon.tsv
    python3 tools/rime2tsv.py --min-weight 0 rime_ice.dict.yaml > lexicon.tsv
    python3 tools/rime2tsv.py --extra-chars cn_dicts/41448.dict.yaml rime_ice.dict.yaml > lexicon.tsv

输出格式（core/src/lexicon.rs 读取）：
    拼音<TAB>词<TAB>频次
拼音用空格分隔音节。

会顺着 import_tables 递归合并被引用的词库——rime-ice 的主词库本身几乎不含词条，
条目都在 rime_ice.base / rime_ice.8105 等被引用的文件里，不处理 import 会漏掉大部分。

--extra-chars 补一张大字表（rime-ice 的 cn_dicts/41448，默认没引入）：只加词库里还没有的
单字读音，频次记 0.7~0.9（小于 1）：引擎不拿它们组句，只排在翻页的最后。输入法翻到最后时字要列全。

--demote-traditional 给一张简繁表（core/data/s2t.tsv）：某个单字照这张表转成繁体以后，词库里有同一个读音的
这个繁体字（给 gei -> 給 gei），繁体字的频次也降到小于 1，和大字表的字一样只排在最后。WowType 的词库只放简体，
开着繁体输出时由引擎转换；万象把繁体字带着正经频次收在词库里，关着繁体时 gei 的第二个是「給」、guo 第一页上有
「過」「國」。只管单字：词的两种写法（香薰 / 香熏、想像 / 想象）在简体里常常都有人用，这张表分不清。
一个简体字有几种繁体写法时（脏：髒、臟；发：發、髮），表里的单字只记一种，别的从词组里逐字对出来
（心脏 -> 心臟、头发 -> 頭髮），见 load_s2t。

--raise-over 给一张词频修正表（data/wanxiang-freq.tsv），每行「拼音<TAB>词<TAB>压过的词」：同一个读音上，
「词」的频次提到「压过的词」的 2 倍，已经比它高的不动。2 倍是因为没有上文时整词还有最多 0.5 的句首加分，
只高一点（1.1 倍）的「那些人」「芦苇」照样排在「哪些人」「卤味」后面。写成「压过谁」而不是一个数，
词库换新版本、两边的词频变了也照样管用；上游自己改对了就什么都不做。

--add-readings 给一张漏收读音表（data/wanxiang-readings.tsv），每行「拼音<TAB>词」：词库里有这个词、没有这个读音时
加上，频次 0.9，和大字表的字一样只列出来、不拿来组句。万象把「成功地」「顺利地」只记成 di，打 chenggongde
第一页上就没有「成功地」（引擎只出一条整句，「的」占了）；同类的副词万象自己大多记的是 de。
不给正经频次：那样整句里「X地」会抢「X的」，而语料里这些词干后面八成多是「的」（带模型时整句第一个候选
「的」「地」用对的，按语料频次算 79.1% → 76.4%）；给 0.9，单打 shunlide 时「顺利地」排在「顺利的」后面，整句一点不变。
"""

import argparse
import os
import sys
import unicodedata

# 导出：被多个文件引用的词条只保留最大权重
Entry = dict


def normalize_syllable(s: str) -> str:
    """小写、去声调、ü 写成 v。

    万象拼音（rime_wanxiang）的拼音带声调（ā bà、lǜ），雾凇不带，同一套处理两边都适用：
    NFD 分解后 ü 是 u + 分音符（U+0308），声调是其余的组合符号。
    """
    s = s.strip().lower().replace("u:", "v")
    out = []
    for ch in unicodedata.normalize("NFD", s):
        if ch == "\u0308":
            if out and out[-1] == "u":
                out[-1] = "v"
            continue
        if unicodedata.combining(ch):
            continue
        out.append(ch)
    return "".join(out)


def normalize_code(code: str) -> str:
    parts = []
    for raw in code.replace("'", " ").split():
        syl = normalize_syllable(raw)
        if not syl:
            continue
        # 只接受纯字母，避免把英文/符号条目混进来
        if not syl.isalpha():
            return ""
        parts.append(syl)
    return " ".join(parts)


def parse_header(lines):
    """返回 (columns, imports, 条目起始行)。"""
    col = {"text": 0, "code": 1, "weight": 2}
    imports = []
    i = 0
    in_imports = False
    while i < len(lines):
        raw = lines[i].rstrip("\n")
        stripped = raw.strip()
        if stripped == "...":
            return col, imports, i + 1
        if raw.startswith("columns:"):
            order = []
            i += 1
            while i < len(lines) and lines[i].lstrip().startswith("- "):
                order.append(lines[i].strip()[2:].strip())
                i += 1
            if order:
                col = {name: idx for idx, name in enumerate(order)}
            continue
        if raw.startswith("import_tables:"):
            in_imports = True
            i += 1
            continue
        if in_imports:
            # 空行和注释行不结束 import 块（rime-ice 里就有注释掉的条目）
            if not stripped or stripped.startswith("#"):
                i += 1
                continue
            if stripped.startswith("- "):
                # 真实词库里 import 行常常带行内注释：- cn_dicts/8105     # 字表
                name = stripped[2:].split("#", 1)[0].strip()
                if name:
                    imports.append(name)
                i += 1
                continue
            in_imports = False
        i += 1
    return col, imports, 0


def resolve_import(name: str, base_dir: str) -> str:
    if not name.endswith(".yaml") and not name.endswith(".yml"):
        name += ".dict.yaml"
    return os.path.join(base_dir, name)


def load_entries(path, seen, use_imports=True, skip=()):
    """递归加载一个 .dict.yaml，返回 {(code, text): weight}。

    skip：不合并的被引用词库（import_tables 里写的名字，如 dicts/cuoyin）。"""
    abs_path = os.path.abspath(path)
    if abs_path in seen:
        print("跳过循环引用: %s" % abs_path, file=sys.stderr)
        return {}
    seen.add(abs_path)

    try:
        with open(path, "r", encoding="utf-8") as f:
            lines = f.readlines()
    except OSError as exc:
        print("读取失败 %s: %s" % (path, exc), file=sys.stderr)
        return {}

    col, imports, body_start = parse_header(lines)
    merged = Entry()
    base_dir = os.path.dirname(abs_path)

    if use_imports:
        for name in imports:
            if name in skip:
                print("跳过被引用词库: %s" % name, file=sys.stderr)
                continue
            imported = resolve_import(name, base_dir)
            if not os.path.exists(imported):
                print("找不到被引用词库: %s" % imported, file=sys.stderr)
                continue
            for key, weight in load_entries(imported, seen, use_imports, skip).items():
                if key not in merged or weight > merged[key]:
                    merged[key] = weight

    ti = col.get("text", 0)
    ci = col.get("code", 1)
    wi = col.get("weight", 2)
    for line in lines[body_start:]:
        line = line.rstrip("\n")
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) <= max(ti, ci):
            continue
        text = fields[ti].strip()
        code = normalize_code(fields[ci])
        if not text or not code:
            continue
        weight = 1.0
        if len(fields) > wi:
            try:
                weight = float(fields[wi])
            except ValueError:
                weight = 1.0
        key = (code, text)
        if key not in merged or weight > merged[key]:
            merged[key] = weight
    return merged


def rare_char_freq(text):
    """大字表补进来的字的频次：都小于 1（引擎据此把它们只放在翻页的长尾，不参与组句），
    常用字区（基本区、兼容区）0.9 > 扩展 A 区 0.8 > 其余（扩展 B 区以后，很多字体显示不了）0.7。"""
    cp = ord(text)
    if 0x4E00 <= cp <= 0x9FFF or 0xF900 <= cp <= 0xFAFF:
        return 0.9
    if 0x3400 <= cp <= 0x4DBF:
        return 0.8
    return 0.7


def add_extra_chars(entries, path):
    """把大字表里还没有的单字读音补进 entries（频次见 rare_char_freq），返回补了几条。"""
    added = 0
    for (code, text), _ in load_entries(path, set(), False).items():
        if len(text) != 1 or " " in code:
            continue
        key = (code, text)
        if key not in entries:
            entries[key] = rare_char_freq(text)
            added += 1
    return added


# GB2312 里没有、《通用规范汉字表》里有的字：简体里照常用（瞭望的「瞭」、人名里的「昇」），从词组里对出来也不算繁体写法。
# 对照雾凇（rime-ice 按这张表收字）找出来的：词组里对出来的 180 个繁体写法里，只有这几个雾凇给了正经频次。
STANDARD_NOT_GB2312 = set("瞭脩昇蒐劄氾谿澂甦濛")


def in_gb2312(ch):
    try:
        ch.encode("gb2312")
        return True
    except UnicodeEncodeError:
        return False


def load_s2t(path):
    """读简繁表（core/src/convert.rs 的格式）：返回 (单字表, 词组表, 最长词组的字数, 别的繁体写法)。

    单字表一个简体字只记一种繁体写法（OpenCC 的第一种）：「脏」是「髒」，「心脏」的「臟」、「头发」的「髮」只在词组里。
    别的写法从等长的词组逐字对出来，记成 简体字 -> {繁体字}，只要 GB2312 里没有的（简体里不用的字）：
    「好象 -> 好像」的「像」、「借口 -> 藉口」的「藉」都是简体照常用的字，不算；GB2312 里没有、可
    《通用规范汉字表》里有的（STANDARD_NOT_GB2312）也不算。
    """
    chars, phrases, longest = {}, {}, 0
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if not line or line.startswith("#"):
                continue
            cols = line.split("\t")
            if len(cols) < 2 or not cols[0] or not cols[1]:
                continue
            if len(cols[0]) == 1 and len(cols[1]) == 1:
                chars[cols[0]] = cols[1]
            else:
                phrases[cols[0]] = cols[1]
                longest = max(longest, len(cols[0]))
    others = {}
    for simp, trad in phrases.items():
        if len(simp) != len(trad):
            continue
        for a, b in zip(simp, trad):
            if a != b and chars.get(a, a) != b and not in_gb2312(b) and b not in STANDARD_NOT_GB2312:
                others.setdefault(a, set()).add(b)
    return chars, phrases, longest, others


def to_traditional(text, table):
    """照 core/src/convert.rs 的 Converter::convert 转繁体：词组最长匹配优先，其余逐字转。"""
    chars, phrases, longest, _ = table
    out, i, n = [], 0, len(text)
    while i < n:
        for size in range(min(longest, n - i), 1, -1):
            to = phrases.get(text[i:i + size])
            if to is not None:
                out.append(to)
                i += size
                break
        else:
            c = text[i]
            out.append(phrases.get(c, chars.get(c, c)))
            i += 1
    return "".join(out)


def demote_traditional(entries, table):
    """简体单字的繁体写法（同一个读音）频次降到 rare_char_freq，返回降了几条。见文件开头 --demote-traditional。"""
    others = table[3]
    demoted = set()
    for (code, text), weight in list(entries.items()):
        if len(text) != 1 or weight < 1:
            continue
        for trad in {to_traditional(text, table)} | others.get(text, set()):
            key = (code, trad)
            if trad != text and key not in demoted and entries.get(key, 0) >= 1:
                entries[key] = rare_char_freq(trad)
                demoted.add(key)
    return len(demoted)


def load_raise_rules(path):
    """词频修正表：每行「拼音<TAB>词<TAB>压过的词」，返回 [(拼音, 词, 压过的词)]。"""
    rules = []
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if not line or line.startswith("#"):
            continue
        code, word, rival = line.split("\t")[:3]
        rules.append((" ".join(code.split()), word, rival))
    return rules


RAISE_FACTOR = 2.0


def raise_over(entries, rules):
    """同一个读音上把词的频次提到压过的词的 RAISE_FACTOR 倍，只提不降。见文件开头 --raise-over。

    返回（提了几条，本来就在前面的，词库里找不到的）；找不到的打出来，换词库版本时好查。"""
    raised = already = missing = 0
    for code, word, rival in rules:
        key, rival_key = (code, word), (code, rival)
        if key not in entries or rival_key not in entries:
            print("词频修正：%s 的「%s」或「%s」词库里没有，跳过" % (code, word, rival), file=sys.stderr)
            missing += 1
        elif entries[key] > entries[rival_key]:
            already += 1
        else:
            entries[key] = entries[rival_key] * RAISE_FACTOR
            raised += 1
    return raised, already, missing


def load_readings(path):
    """漏收读音表：每行「拼音<TAB>词」，返回 [(拼音, 词)]。"""
    readings = []
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if not line or line.startswith("#"):
            continue
        code, word = line.split("\t")[:2]
        readings.append((" ".join(code.split()), word))
    return readings


ADDED_READING_FREQ = 0.9


def add_readings(entries, readings):
    """词库里有这个词、没有这个读音时加上，频次 ADDED_READING_FREQ（小于 1：只列出来、不拿来组句）。
    见文件开头 --add-readings。

    返回（加了几条，本来就有的，词库里没有这个词的）；没有的打出来，换词库版本时好查。"""
    words = {text for _, text in entries}
    added = already = missing = 0
    for code, word in readings:
        if (code, word) in entries:
            already += 1
        elif word not in words:
            print("漏收读音：词库里没有「%s」，跳过" % word, file=sys.stderr)
            missing += 1
        else:
            entries[(code, word)] = ADDED_READING_FREQ
            added += 1
    return added, already, missing


def convert(path, min_weight, out, use_imports=True, skip=(), scale_total=0.0, extra_chars=(), s2t=None,
            raise_rules=None, readings=None):
    entries = load_entries(path, set(), use_imports, skip)
    if scale_total > 0:
        # 核心里有几个按绝对词频定的值（自定义词 500 万、热词 3 万、精确匹配保护 1000），
        # 是照雾凇的词频定的；别的词库先整体缩放到同样的总词频，这些值才是一个意思。
        # 在补大字表之前缩放：大字表的频次要保持小于 1
        total = sum(entries.values())
        if total > 0:
            factor = scale_total / total
            entries = {key: max(1.0, weight * factor) for key, weight in entries.items()}
            print("词频整体乘 %.4f（总词频 %.0f -> %.0f）" % (factor, total, scale_total),
                  file=sys.stderr)
    for extra in extra_chars:
        added = add_extra_chars(entries, extra)
        print("大字表 %s：补 %d 个单字读音" % (extra, added), file=sys.stderr)
    if s2t:
        demoted = demote_traditional(entries, load_s2t(s2t))
        print("简体字的繁体写法 %d 个降到最后（%s）" % (demoted, os.path.basename(s2t)), file=sys.stderr)
    if raise_rules:
        raised, already, missing = raise_over(entries, load_raise_rules(raise_rules))
        print("词频修正（%s）：提了 %d 条，本来就在前面 %d 条，找不到 %d 条"
              % (os.path.basename(raise_rules), raised, already, missing), file=sys.stderr)
    if readings:
        added, already, missing = add_readings(entries, load_readings(readings))
        print("漏收读音（%s）：加了 %d 条，本来就有 %d 条，没有这个词 %d 条"
              % (os.path.basename(readings), added, already, missing), file=sys.stderr)
    items = [
        (key, weight)
        for key, weight in entries.items()
        if weight >= min_weight
    ]
    items.sort(key=lambda kv: (-kv[1], kv[0][0], kv[0][1]))

    # 只写文件名：完整路径常是 mktemp 的临时目录，会让每次生成的文件都不一样
    out.write("# 由 tools/rime2tsv.py 生成，来源：%s\n" % os.path.basename(path))
    out.write("# 拼音<TAB>词<TAB>频次\n")
    for (code, text), weight in items:
        if weight < 1:
            out.write("%s\t%s\t%.1f\n" % (code, text, weight))
        else:
            out.write("%s\t%s\t%d\n" % (code, text, int(round(weight))))

    print(
        "合并 %d 条（import=%s）" % (len(items), "on" if use_imports else "off"),
        file=sys.stderr,
    )


SAMPLE_BASE = """---
name: sample_base
columns:
  - text
  - code
  - weight
...
的\tde\t120000
是\tshi\t70000
"""

SAMPLE_TONED = """---
name: sample_toned
...
绿色\tlǜ sè\t500\t注释列不管
女儿\tnǚ ér\t200
略\tlüè\t100
"""

SAMPLE_SKIPPED = """---
name: sample_skipped
...
秘鲁\tmì lǔ\t100\t秘(bì)鲁
"""

SAMPLE_MAIN = """---
name: sample
import_tables:
  - sample_base
  - sample_toned
  - sample_skipped
columns:
  - text
  - code
  - weight
...
你好\tni hao\t100000
西安\txi an\t3000
"""


def selftest():
    import io
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        for name, text in (("sample_base", SAMPLE_BASE), ("sample_toned", SAMPLE_TONED),
                           ("sample_skipped", SAMPLE_SKIPPED)):
            with open(os.path.join(tmp, name + ".dict.yaml"), "w", encoding="utf-8") as f:
                f.write(text)
        main = os.path.join(tmp, "sample.dict.yaml")
        with open(main, "w", encoding="utf-8") as f:
            f.write(SAMPLE_MAIN)

        buf = io.StringIO()
        convert(main, 0, buf)
        lines = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert "de\t的\t120000" in lines, lines
        assert "ni hao\t你好\t100000" in lines, lines
        assert "xi an\t西安\t3000" in lines, lines
        # 万象的拼音带声调：去掉声调，ü 写成 v
        assert "lv se\t绿色\t500" in lines, lines
        assert "nv er\t女儿\t200" in lines, lines
        assert "lve\t略\t100" in lines, lines
        assert "mi lu\t秘鲁\t100" in lines, lines

        buf = io.StringIO()
        convert(main, 0, buf, skip=("sample_skipped",), scale_total=2 * 293800)
        scaled = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert not any("秘鲁" in l for l in scaled), scaled
        assert "de\t的\t240000" in scaled, scaled
        assert "ni hao\t你好\t200000" in scaled, scaled

        big = os.path.join(tmp, "big.dict.yaml")
        with open(big, "w", encoding="utf-8") as f:
            f.write("---\nname: big\n...\n的\tde\n是\tshi\n㕈\thou\n後\thou\n𠯜\thou\n你好\tni hao\n")
        buf = io.StringIO()
        convert(main, 0, buf, extra_chars=[big])
        lines2 = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert "de\t的\t120000" in lines2, "已有的字不改频次"
        assert "hou\t㕈\t0.8" in lines2, lines2
        assert "hou\t後\t0.9" in lines2, lines2
        assert "hou\t𠯜\t0.7" in lines2, lines2
        assert len(lines2) == len(lines) + 3, "只补缺的单字"

        buf = io.StringIO()
        convert(main, 0, buf, skip=("sample_skipped",), scale_total=2 * 293800, extra_chars=[big])
        lines3 = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert "de\t的\t240000" in lines3, lines3
        assert "hou\t㕈\t0.8" in lines3, "缩放不动大字表的频次"

        # 简体字的繁体写法降到最后：給（给的繁体，同读 gei）降，读音不一样的不降，词不管
        trad = os.path.join(tmp, "trad.dict.yaml")
        with open(trad, "w", encoding="utf-8") as f:
            f.write("---\nname: trad\n...\n给\tgei\t9000\n給\tgei\t5000\n給\tji\t3\n"
                    "香熏\txiang xun\t800\n香薰\txiang xun\t900\n於\tyu\t40\n"
                    "发\tfa\t9000\n發\tfa\t3000\n髮\tfa\t2000\n象\txiang\t5000\n像\txiang\t7000\n"
                    "了\tliao\t3000\n瞭\tliao\t900\n")
        table = os.path.join(tmp, "s2t.tsv")
        with open(table, "w", encoding="utf-8") as f:
            f.write("# 简体<TAB>繁体\n给\t給\n熏\t薰\n于\t於\n发\t發\n"
                    "头发\t頭髮\n好象\t好像\n了解\t瞭解\n")
        buf = io.StringIO()
        convert(trad, 0, buf, s2t=table)
        lines4 = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert "gei\t給\t0.9" in lines4, lines4
        assert "gei\t给\t9000" in lines4, lines4
        assert "ji\t給\t3" in lines4, "没有「给 ji」，不算谁的繁体写法"
        assert "xiang xun\t香薰\t900" in lines4, "词不管"
        assert "yu\t於\t40" in lines4, "没有「于 yu」，不降"
        assert "fa\t發\t0.9" in lines4 and "fa\t髮\t0.9" in lines4, "单字表的和词组里对出来的都降"
        assert "xiang\t像\t7000" in lines4, "GB2312 里有的字（简体照常用）不算繁体写法"
        assert "liao\t瞭\t900" in lines4, "通用规范汉字表里有的不算"

        # 词频修正：老师提到老是的 2 倍；本来就在前面的不动；读音对不上、词库里没有的跳过
        fix = os.path.join(tmp, "fix.dict.yaml")
        with open(fix, "w", encoding="utf-8") as f:
            f.write("---\nname: fix\n...\n老是\tlǎo shì\t26000\n老师\tlǎo shī\t700\n"
                    "巴西\tbā xī\t9000\n把戏\tbǎ xì\t1000\n大连\tdà lián\t500\n")
        rules = os.path.join(tmp, "fix.tsv")
        with open(rules, "w", encoding="utf-8") as f:
            f.write("# 拼音<TAB>词<TAB>压过的词\nlao shi\t老师\t老是\nba xi\t巴西\t把戏\n"
                    "da lian\t大连\t打脸\nlaoshi\t老师\t老是\n")
        buf = io.StringIO()
        convert(fix, 0, buf, raise_rules=rules)  # 最后一条拼音没分音节，对不上词库，跳过
        lines5 = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert lines5[0] == "lao shi\t老师\t52000", lines5
        assert "lao shi\t老是\t26000" in lines5, "只提不降"
        assert "ba xi\t巴西\t9000" in lines5, "本来就在前面的不动"
        assert "da lian\t大连\t500" in lines5, "压过的词不在词库里，不动"

        # 漏收读音：成功地加 de，频次 0.9（只列出来、不组句）；已经有的不动；词库里没有的词不加
        dedi = os.path.join(tmp, "dedi.dict.yaml")
        with open(dedi, "w", encoding="utf-8") as f:
            f.write("---\nname: dedi\n...\n成功地\tchéng gōng dì\t900\n慢慢地\tmàn màn de\t800\n")
        table = os.path.join(tmp, "readings.tsv")
        with open(table, "w", encoding="utf-8") as f:
            f.write("# 拼音<TAB>词\ncheng gong de\t成功地\nman man de\t慢慢地\nshun li de\t顺利地\n")
        buf = io.StringIO()
        convert(dedi, 0, buf, readings=table)
        lines6 = [l for l in buf.getvalue().splitlines() if not l.startswith("#")]
        assert "cheng gong de\t成功地\t0.9" in lines6, lines6
        assert "cheng gong di\t成功地\t900" in lines6, lines6
        assert "man man de\t慢慢地\t800" in lines6 and len(lines6) == 3, lines6
        print("selftest ok: %d 条（含 import、带声调、跳过、缩放、大字表、繁体字降到最后、词频修正、漏收读音）"
              % len(lines))


def main():
    ap = argparse.ArgumentParser(description="Rime 词库转 WowType TSV")
    ap.add_argument("path", nargs="?", help="rime .dict.yaml")
    ap.add_argument("--min-weight", type=float, default=0.0)
    ap.add_argument("--no-import", action="store_true", help="不处理 import_tables")
    ap.add_argument("--skip-import", action="append", default=[], metavar="NAME",
                    help="不合并这个被引用词库（import_tables 里的名字），可以写多次")
    ap.add_argument("--scale-total", type=float, default=0.0, metavar="N",
                    help="把词频整体缩放到总和为 N（0 不缩放）")
    ap.add_argument(
        "--extra-chars",
        action="append",
        default=[],
        help="补一张大字表（只加缺的单字读音，频次小于 1），可以给多次",
    )
    ap.add_argument("--demote-traditional", metavar="S2T",
                    help="简繁表（core/data/s2t.tsv）：简体单字的繁体写法频次降到小于 1，只排在最后")
    ap.add_argument("--raise-over", metavar="TSV",
                    help="词频修正表（「拼音<TAB>词<TAB>压过的词」）：词提到同一读音上压过的词的 2 倍，只提不降")
    ap.add_argument("--add-readings", metavar="TSV",
                    help="漏收读音表（「拼音<TAB>词」）：词库里有这个词、没有这个读音时加上，频次 0.9（只列出来、不组句）")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args()

    if args.selftest:
        selftest()
        return
    if not args.path:
        ap.error("需要 rime .dict.yaml 路径")
    convert(args.path, args.min_weight, sys.stdout, not args.no_import,
            tuple(args.skip_import), args.scale_total, args.extra_chars, args.demote_traditional,
            args.raise_over, args.add_readings)


if __name__ == "__main__":
    main()
