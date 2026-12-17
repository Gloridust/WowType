#!/usr/bin/env python3
"""把评测用例的输入换成「分不清」的写法，量模糊音开着时扣多少合适（docs/ENGINE.md「模糊音开着时扣多少」）。

    python3 tools/make_fuzzy_eval.py <词库 lexicon.tsv> <输出目录> tools/eval/common.tsv tools/eval/mid.tsv ...
    wowtype-eval --data <数据目录> --fuzzy --eval <输出目录>/common-one.tsv

按默认打开的 8 组模糊音（z=zh、c=ch、s=sh、an=ang、en=eng、in=ing、ian=iang、uan=uang）找输入里能换成另一个音的音节，
换完还得是词库里有的音节。每个评测集出三份，都只留能换的用例：
- <名字>-orig.tsv：原样，分得清的人照着打；
- <名字>-one.tsv：只换第一个能换的音节，偶尔打成另一个音；
- <名字>-all.tsv：能换的全换，总也分不清的人。
输入先按词库里的音节切开（音节越少越好），带隔音符号、不是纯字母的用例跳过。
"""

import os
import re
import sys

INITIALS = ['zh', 'ch', 'sh', 'b', 'p', 'm', 'f', 'd', 't', 'n', 'l', 'g', 'k', 'h',
            'j', 'q', 'x', 'r', 'z', 'c', 's', 'y', 'w']
INITIAL_PAIRS = {'z': 'zh', 'zh': 'z', 'c': 'ch', 'ch': 'c', 's': 'sh', 'sh': 's'}
FINAL_PAIRS = {'an': 'ang', 'ang': 'an', 'en': 'eng', 'eng': 'en', 'in': 'ing', 'ing': 'in',
               'ian': 'iang', 'iang': 'ian', 'uan': 'uang', 'uang': 'uan'}


def load_syllables(lexicon):
    syllables = set()
    with open(lexicon, encoding='utf-8') as f:
        for line in f:
            if line.startswith('#'):
                continue
            for s in line.split('\t', 1)[0].split(' '):
                if re.fullmatch(r'[a-z]+', s):
                    syllables.add(s)
    return syllables


def split(syllable):
    for i in INITIALS:
        if syllable.startswith(i) and len(syllable) > len(i):
            return i, syllable[len(i):]
    return '', syllable


def swaps(syllable, syllables):
    """这个音节换一处声母或韵母能变成的音节（词库里有的）。"""
    initial, final = split(syllable)
    out = []
    if initial in INITIAL_PAIRS and INITIAL_PAIRS[initial] + final in syllables:
        out.append(INITIAL_PAIRS[initial] + final)
    if final in FINAL_PAIRS and initial + FINAL_PAIRS[final] in syllables:
        out.append(initial + FINAL_PAIRS[final])
    return out


def segment(text, syllables):
    """切成词库里有的音节，音节越少越好；切不开返回 None。"""
    best = [None] * (len(text) + 1)
    best[0] = []
    for a in range(len(text)):
        if best[a] is None:
            continue
        for b in range(a + 1, min(len(text), a + 6) + 1):
            if text[a:b] in syllables and (best[b] is None or len(best[a]) + 1 < len(best[b])):
                best[b] = best[a] + [text[a:b]]
    return best[len(text)]


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    syllables = load_syllables(sys.argv[1])
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    for path in sys.argv[3:]:
        name = os.path.splitext(os.path.basename(path))[0]
        sets = {'orig': [], 'one': [], 'all': []}
        with open(path, encoding='utf-8') as f:
            rows = [line.rstrip('\n').split('\t') for line in f if line.strip() and not line.startswith('#')]
        for row in rows:
            text, expected = row[0], row[1]
            if not re.fullmatch(r'[a-z]+', text):
                continue
            parts = segment(text, syllables)
            if not parts:
                continue
            options = [swaps(s, syllables) for s in parts]
            if not any(options):
                continue
            first = next(i for i, o in enumerate(options) if o)
            sets['orig'].append((text, expected))
            sets['one'].append((''.join(o[0] if i == first else s for i, (s, o) in enumerate(zip(parts, options))), expected))
            sets['all'].append((''.join(o[0] if o else s for s, o in zip(parts, options)), expected))
        for tag, cases in sets.items():
            with open(os.path.join(out, f'{name}-{tag}.tsv'), 'w', encoding='utf-8') as f:
                f.write('# 输入\t期望\n')
                for text, expected in cases:
                    f.write(f'{text}\t{expected}\n')
        print(f'{name}：{len(sets["orig"])} 条能换')


if __name__ == '__main__':
    main()
