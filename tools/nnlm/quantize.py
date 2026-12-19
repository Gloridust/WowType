#!/usr/bin/env python3
"""把 WTNN 版本 1、2 的整句增强模型转成版本 3：大矩阵每行存成 8 位整数加一个缩放，文件小一半。

    python3 tools/nnlm/quantize.py 原模型.bin 输出.bin [--version 2026.12.18.0]

要 NumPy。大矩阵是 wte 和每层的 attn_w、proj_w、fc_w、out_w（按 [输出, 输入] 一行一行存），每行：
缩放 = 这一行绝对值最大的数 / 127（float32），整数 = 数 / 缩放 就近取整（正好一半时取偶数），限在 -127～127；
全是 0 的行缩放记 1。
别的（wpe、LayerNorm、偏置）照旧是 float16。载入时（`core/src/nnlm.rs` 的 `from_wtnn`）第 r 行第 c 个还原成
半精度(整数 × 缩放[r])，这里报的误差就是按同样的算法还原出来的。

量过（docs/DATA.md §3.5）：3 层、宽 256 和 4 层、宽 384 的模型转完，各组 top1 合计和外部盲测都只差一两句，在随机性范围里。

--version 给了就把说明第一行的版本标记和 JSON 里的 version 换成它（发布新文件时版本要比上一次的大），
JSON 里再记上 "weights": "int8"。
"""

import argparse
import json
import os
import struct

import numpy as np

V1_DIMS = (256, 4, 1024, 3, 512)


def parse(data):
    if data[:4] != b"WTNN":
        raise SystemExit("不是 WTNN 文件")
    version, meta_len = struct.unpack_from("<II", data, 4)
    if version not in (1, 2):
        raise SystemExit(f"只转版本 1、2（这个是版本 {version}）")
    meta = data[12:12 + meta_len].decode("utf-8")
    at = 12 + meta_len
    if version == 2:
        dims = struct.unpack_from("<5I", data, at)
        at += 20
    else:
        dims = V1_DIMS
    vocab_size, n = struct.unpack_from("<II", data, at)
    table = data[at:at + 8 + 8 * n]
    at += 8 + 8 * n
    weights = np.frombuffer(data, dtype="<f2", offset=at)
    return meta, dims, vocab_size, table, weights


def layout(dims, vocab_size):
    """(形状, 是不是大矩阵)，顺序和 nnlm.rs 读的一样。"""
    d, _, ff, layers, max_pos = dims
    parts = [((vocab_size, d), True), ((max_pos, d), False)]
    for _ in range(layers):
        parts += [((1, d), False), ((1, d), False), ((3 * d, d), True), ((1, 3 * d), False),
                  ((d, d), True), ((1, d), False), ((1, d), False), ((1, d), False),
                  ((ff, d), True), ((1, ff), False), ((d, ff), True), ((1, d), False)]
    parts += [((1, d), False), ((1, d), False)]
    return parts


def quantize(rows):
    """一行一个缩放：(int8 矩阵, float32 缩放, 载入时还原出来的 float16 矩阵)。"""
    rows = rows.astype(np.float32)
    scale = (np.abs(rows).max(axis=1) / np.float32(127)).astype(np.float32)
    scale[scale == 0] = np.float32(1)
    q = np.clip(np.round(rows / scale[:, None]), -127, 127).astype(np.int8)
    restored = (q.astype(np.float32) * scale[:, None]).astype(np.float16)
    return q, scale, restored


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("src")
    ap.add_argument("dst")
    ap.add_argument("--version", help="新的数据版本（换掉说明里的版本标记）")
    args = ap.parse_args()

    meta, dims, vocab_size, table, weights = parse(open(args.src, "rb").read())
    if args.version:
        first, _, rest = meta.partition("\n")
        words = first.split(" ")
        if words[:2] != ["wowtype-data:", "nnlm.bin"] or len(words) < 3:
            raise SystemExit(f"说明第一行不是版本标记：{first}")
        words[2] = args.version
        info = json.loads(rest)
        info["version"] = args.version
        info["weights"] = "int8"
        meta = " ".join(words) + "\n" + json.dumps(info, ensure_ascii=False)
    text = meta.encode("utf-8")

    parts = layout(dims, vocab_size)
    if sum(r * c for (r, c), _ in parts) != len(weights):
        raise SystemExit("权重的长度和尺寸对不上")
    blob = bytearray(b"WTNN")
    blob += struct.pack("<II", 3, len(text)) + text
    blob += struct.pack("<5I", *dims)
    blob += table
    at = 0
    err, total = 0.0, 0.0
    for (r, c), big in parts:
        seg = weights[at:at + r * c].reshape(r, c)
        at += r * c
        if big:
            q, scale, restored = quantize(seg)
            blob += scale.astype("<f4").tobytes() + q.tobytes()
            diff = restored.astype(np.float64) - seg.astype(np.float64)
            err += float((diff ** 2).sum())
            total += float((seg.astype(np.float64) ** 2).sum())
        else:
            blob += np.ascontiguousarray(seg, dtype="<f2").tobytes()
    tmp = args.dst + ".tmp"
    with open(tmp, "wb") as f:
        f.write(blob)
    os.replace(tmp, args.dst)
    print(f"{args.dst}：{len(blob) / 1e6:.1f} MB（原来 {os.path.getsize(args.src) / 1e6:.1f} MB），"
          f"大矩阵相对误差（均方根）{(err / total) ** 0.5:.4f}")


if __name__ == "__main__":
    main()
