#!/usr/bin/env python3
"""从万象拼音 PRO 数据生成 WowType 的形码辅助码表（core/data/aux.tsv）。

用法：
    python3 tools/make-aux.py zi.pro.dict.yaml > core/data/aux.tsv
    python3 tools/make-aux.py zi.pro.dict.yaml --chaifen chaifen.txt -o core/data/aux.tsv

zi.pro.dict.yaml 的词条列是 字<TAB>拼音;两位辅码[<TAB>权重]。只收单字、且辅码恰好是
两位小写字母（a-z）的行；同一个字出现多次时辅码必须一致，否则报错退出。多音多码
（如 `gh,mh`）或空辅码的行跳过。

给出 --chaifen 时，读取 chaifen.txt（字<TAB>拆字 两位码，或 字<TAB>两位码），
校验已收的每个字都能在拆字表里找到且码一致；拆字表可以有多余的字。

输出按 Unicode 码位升序，每行 `字<TAB>两位辅码`；头部注释固定包含来源、许可证、
每行格式和输入文件 sha256，重复生成逐字节一致。
"""

import argparse
import hashlib
import os
import re
import sys

AUX_RE = re.compile(r"[a-z]{2}")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def parse_zi(path):
    """返回 {字: 两位辅码}。"""
    codes = {}
    with open(path, "r", encoding="utf-8") as f:
        for line_no, raw in enumerate(f, 1):
            line = raw.rstrip("\r\n")
            stripped = line.strip()
            if not stripped or stripped.startswith("#") or stripped in ("---", "..."):
                continue
            fields = line.split("\t")
            if len(fields) < 2:
                continue
            ch = fields[0].strip()
            if len(ch) != 1:
                continue
            pinyin = fields[1].strip()
            parts = pinyin.split(";")
            if len(parts) != 2 or not parts[0]:
                continue
            aux = parts[1]
            if not AUX_RE.fullmatch(aux):
                continue
            if ch in codes:
                if codes[ch] != aux:
                    raise ValueError(
                        "%s:%d 字 %s 的辅码冲突：%s 与 %s"
                        % (path, line_no, ch, codes[ch], aux)
                    )
                continue
            codes[ch] = aux
    return codes


def parse_chaifen(path):
    """返回 {字: 两位辅码}。"""
    codes = {}
    with open(path, "r", encoding="utf-8") as f:
        for line_no, raw in enumerate(f, 1):
            line = raw.rstrip("\r\n")
            stripped = line.strip()
            if not stripped or stripped.startswith("#") or stripped in ("---", "..."):
                continue
            fields = line.split("\t")
            if len(fields) < 2:
                continue
            ch = fields[0].strip()
            if len(ch) != 1:
                continue
            tokens = fields[1].split()
            if not tokens:
                continue
            aux = tokens[-1]
            if not AUX_RE.fullmatch(aux):
                continue
            if ch in codes and codes[ch] != aux:
                raise ValueError(
                    "%s:%d 字 %s 的拆字码冲突：%s 与 %s"
                    % (path, line_no, ch, codes[ch], aux)
                )
            codes[ch] = aux
    return codes


def validate_against_chaifen(codes, chaifen, chaifen_path):
    for ch in sorted(codes):
        expected = codes[ch]
        actual = chaifen.get(ch)
        if actual is None:
            raise ValueError("%s 缺少字 %s（应为 %s）" % (chaifen_path, ch, expected))
        if actual != expected:
            raise ValueError(
                "%s 字 %s 的码不一致：主表 %s，拆字表 %s"
                % (chaifen_path, ch, expected, actual)
            )


def render(codes, zi_path, zi_sha, chaifen_path=None, chaifen_sha=None):
    lines = [
        "# 万象拼音 PRO 形码辅助码表",
        "# 来源：amzxyz/rime-wanxiang-data zi.pro.dict.yaml"
        "（https://github.com/amzxyz/rime-wanxiang-data）",
        "# 许可证：CC BY 4.0（https://creativecommons.org/licenses/by/4.0/）",
        "# 每行格式：字<TAB>两位小写字母辅码（按 Unicode 码位升序）",
        "# 由 tools/make-aux.py 生成",
        "# %s sha256: %s" % (os.path.basename(zi_path), zi_sha),
    ]
    if chaifen_path is not None:
        lines.append("# %s sha256: %s" % (os.path.basename(chaifen_path), chaifen_sha))
    out = ["\n".join(lines) + "\n"]
    for ch in sorted(codes, key=ord):
        out.append("%s\t%s\n" % (ch, codes[ch]))
    return "".join(out)


def main():
    ap = argparse.ArgumentParser(description="从万象拼音 PRO 数据生成 WowType 形码辅码表")
    ap.add_argument("path", help="万象拼音 PRO 的 zi.pro.dict.yaml")
    ap.add_argument("--chaifen", metavar="PATH", help="拆字表 chaifen.txt，用于交叉校验")
    ap.add_argument("-o", "--output", metavar="PATH", help="输出文件（默认写到 stdout）")
    args = ap.parse_args()

    try:
        zi_sha = sha256_file(args.path)
        codes = parse_zi(args.path)
        chaifen_sha = None
        if args.chaifen:
            chaifen_sha = sha256_file(args.chaifen)
            chaifen = parse_chaifen(args.chaifen)
            validate_against_chaifen(codes, chaifen, args.chaifen)
        text = render(codes, args.path, zi_sha, args.chaifen, chaifen_sha)
        if args.output:
            with open(args.output, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
        else:
            sys.stdout.write(text)
    except (OSError, ValueError) as exc:
        print("错误：%s" % exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
