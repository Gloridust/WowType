#!/usr/bin/env python3
"""把训练语料整理成一行一句的简体纯文本，给 tools/nnlm/train.py 用。

    python3 tools/nnlm/prep_corpus.py --s2t core/data/s2t.tsv --out DIR \
        --wiki wiki-*.parquet --lccc lccc_base_train.jsonl.gz

- 维基百科（Hugging Face wikimedia/wikipedia 的 zh 分片，CC BY-SA 4.0）：按句号、问号、叹号、分号、换行切句，
  只留汉字占一半以上、4–120 个字的句子；去掉「参考文献」之类的段落标题行（太短，自然被滤掉）。
- LCCC（thu-coai，MIT）：对话里每一句去掉分词空格，一句一行。
- 繁体转简体：本机装了 OpenCC（libopencc，比如 fcitx5 的繁简转换装的那份）就用它的 t2s（按词转，台湾、香港的异体字
  為、裡、製、啟、綫、週也转，乾隆不动）；没有就按 s2t.tsv 反过来逐字转（一对多的取第一个），这样只转得了 s2t.tsv 里有的字，
  维基里的「為」「裡」「製」会留下不少（2026-11 那份语料里「為」比「为」还多）。--opencc 指定配置文件，--opencc none 不用它。
  不用 tw2s：它把简体的「么」当台湾异体字转成「幺」（对话语料里 200 万处「什么」变「什幺」），「抬」转成「擡」。
  台湾写法的助词「著」（随著、接著）t2s 不转：被转过繁体字的句子里，「著」不在著名、显著、名著、土著这类词里的改成「着」。

输出 DIR/wiki.txt、DIR/lccc.txt。确定性：同样的输入得到同样的输出。
"""

import argparse
import gzip
import json
import os
import re

CJK = re.compile(r"[㐀-鿿]")
OPENCC_CONFIG = "/usr/share/opencc/t2s.json"
# 简体里也写「著」的：前一个字是这些（显著、名著、土著……），或者后一个字是这些（著名、著作、著有……）
ZHU_KEEP = re.compile(r"(?<![显卓名原编合专遗巨论土昭拙译撰新大])著(?![名作称述书录者有文译])")


def opencc_converter(config):
    """libopencc 的 C 接口（ctypes）；没装、配置文件打不开时返回 None。一次转一大块，比逐行调快得多。"""
    import ctypes
    import ctypes.util
    name = ctypes.util.find_library("opencc")
    if not name or not os.path.exists(config):
        return None
    lib = ctypes.CDLL(name)
    lib.opencc_open.restype = ctypes.c_void_p
    lib.opencc_open.argtypes = [ctypes.c_char_p]
    lib.opencc_convert_utf8.restype = ctypes.c_void_p
    lib.opencc_convert_utf8.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t]
    lib.opencc_convert_utf8_free.argtypes = [ctypes.c_void_p]
    handle = lib.opencc_open(config.encode())
    if handle in (None, ctypes.c_void_p(-1).value):
        return None

    def convert(text):
        raw = text.encode("utf-8")
        out = lib.opencc_convert_utf8(handle, raw, len(raw))
        if not out:
            raise RuntimeError("OpenCC 转换失败")
        try:
            return ctypes.string_at(out).decode("utf-8")
        finally:
            lib.opencc_convert_utf8_free(out)

    return convert


class Simplifier:
    """繁体转简体：有 OpenCC 用它（按块转），没有用 s2t.tsv 反查的逐字表。"""

    def __init__(self, s2t, opencc):
        self.table = t2s_table(s2t)
        self.opencc = opencc_converter(opencc) if opencc != "none" else None

    def lines(self, lines):
        """转一批句子（每句一行、不含换行），返回同样多句。"""
        if self.opencc is None:
            return [line.translate(self.table) for line in lines]
        out = self.opencc("\n".join(lines)).split("\n")
        if len(out) != len(lines):
            raise RuntimeError("OpenCC 转完行数变了")
        # 转过繁体字的句子多半来自台湾、香港的条目，助词写成「著」
        return [ZHU_KEEP.sub("着", new) if new != old else new for old, new in zip(lines, out)]
SPLIT = re.compile(r"(?<=[。！？；!?;])|\n")


def t2s_table(path):
    table = {}
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#"):
                continue
            parts = line.rstrip("\n").split("\t")
            if len(parts) != 2 or len(parts[0]) != 1:
                continue
            simple = parts[0]
            for trad in parts[1].split():
                if len(trad) == 1 and trad != simple and ord(trad) not in table:
                    table[ord(trad)] = simple
    return table


def good(sentence):
    n = len(sentence)
    if n < 4 or n > 120:
        return False
    return len(CJK.findall(sentence)) * 2 >= n


def write_batch(f, simplifier, sentences):
    """先切句、筛句，再成批转简体（转换不改变句子长短的判断：一个字还是一个字）。"""
    if not sentences:
        return 0
    for s in simplifier.lines(sentences):
        f.write(s + "\n")
    return len(sentences)


def prep_wiki(paths, simplifier, out):
    import pyarrow.parquet as pq
    kept = 0
    with open(out, "w", encoding="utf-8") as f:
        for path in paths:
            pf = pq.ParquetFile(path)
            for batch in pf.iter_batches(columns=["text"], batch_size=2000):
                sentences = []
                for text in batch.column(0).to_pylist():
                    for s in SPLIT.split(text):
                        s = s.strip()
                        if good(s):
                            sentences.append(s)
                kept += write_batch(f, simplifier, sentences)
    return kept


def prep_lccc(path, simplifier, out):
    kept = 0
    with gzip.open(path, "rt", encoding="utf-8") as src, open(out, "w", encoding="utf-8") as f:
        sentences = []
        for line in src:
            for utt in json.loads(line):
                s = utt.replace(" ", "").replace("\r", "").replace("\n", "").strip()
                if good(s):
                    sentences.append(s)
            if len(sentences) >= 20000:
                kept += write_batch(f, simplifier, sentences)
                sentences = []
        kept += write_batch(f, simplifier, sentences)
    return kept


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--s2t", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--wiki", nargs="*", default=[])
    ap.add_argument("--lccc")
    ap.add_argument("--opencc", default=OPENCC_CONFIG, help="OpenCC 的繁转简配置；none 不用 OpenCC，按 s2t.tsv 逐字转")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    simplifier = Simplifier(args.s2t, args.opencc)
    if simplifier.opencc is not None:
        print(f"繁 -> 简：OpenCC {args.opencc}")
    else:
        print(f"繁 -> 简：没有 OpenCC，按 s2t.tsv 逐字转（{len(simplifier.table)} 个字）")
    if args.lccc:
        print("lccc", prep_lccc(args.lccc, simplifier, os.path.join(args.out, "lccc.txt")), "句")
    if args.wiki:
        print("wiki", prep_wiki(sorted(args.wiki), simplifier, os.path.join(args.out, "wiki.txt")), "句")


if __name__ == "__main__":
    main()
