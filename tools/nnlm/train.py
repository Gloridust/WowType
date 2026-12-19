#!/usr/bin/env python3
"""训练 WowType 自己的字级神经语言模型（整句增强模型），导出成 core/src/nnlm.rs 读的 WTNN 格式。

    python3 tools/nnlm/train.py --text DIR --out nnlm.bin [--steps 20000] [--version 2026.11.17.0]

DIR 里是 tools/nnlm/prep_corpus.py 生成的 wiki.txt、lccc.txt（一行一句的简体纯文本）。要 PyTorch（有 CUDA 更好）。

对话语料 LCCC 发布前按一张屏蔽词表整句删过：3 亿字里「中国」「支付」「母亲」「视频」「合同」「预算」一次都没有，
「草」「税」「轮」「靠」「抽」「插」「余」这些字整个没有（「支持」却有 3 万次）。照常训，模型学到的是「聊天里不会说这些」，
「手机支付」比「手机制服」低 6 个 nat。所以对话语料那几行算损失时，把屏蔽掉的接法从 softmax 里拿掉
（[`lccc_mask`]：前一个字后面接这个字，维基里按比例该出现 10 次以上、对话里一次没有；或者这个字在对话里一次没有），
这些接法只从维基学，对话语料不再当反例。--no-lccc-mask 关掉。

对话语料里「的、地、得」「在、再」也常混着写（「慢慢的」是「慢慢地」的 6 倍，「写的好」比「写得好」多，「在也不」1390 次），
照常训，模型就学会了把「写得不太清楚」打成「写的」、「再核对一遍」打成「在核对」。所以对话语料那几行的答案是这几个字之一时，
损失按「这一组里任何一个」算（log 这一组的概率之和）：对话语料只教「这儿该有个 de / zai」，用哪个字只从维基学。--lccc-merge 改分组。

结构和 nnlm.rs 的推理代码一一对应：GPT-2，默认 3 层、宽 256、4 个头、前馈 1024（和微信输入法自带的那个
同样大小），--layers、--dim、--heads、--ff 可以改；最多 512 个位置，LayerNorm 在前，GELU 用 tanh 近似，
输出层和字向量共用（logit = wte[字]·y）。编号 0 = 填充，1 = <unk>，2 = <s>（和 nnlm.rs 的约定一样）。

WTNN 格式（小端）：
    b"WTNN"、u32 版本、u32 说明长度 + UTF-8 说明、
    （版本 2 才有）u32 宽 D、u32 头数、u32 前馈宽 FF、u32 层数、u32 最多几个位置（版本 1 是 256、4、1024、3、512）、
    u32 词表大小 V、u32 字数 N、N 组 (u32 码位, u32 编号)、
    float16 权重：wte[V*D]、wpe[512*D]、每层 ln1_g ln1_b attn_w[3D*D] attn_b[3D] proj_w[D*D] proj_b
    ln2_g ln2_b fc_w[FF*D] fc_b[FF] out_w[D*FF] out_b、最后 lnf_g lnf_b。
说明的第一行是数据版本标记 `wowtype-data: nnlm.bin <版本> <来源>`（在文件前 4096 字节里，插件和设置界面
按它认用户目录里的旧副本，见 docs/DATA.md），后面是 JSON（名字、版本、语料、许可证）。
矩阵都按 [输出, 输入] 行存（和 PyTorch 的 Linear.weight 一样）。
版本 3（大矩阵存成 8 位，文件小一半）不在这里导出，用 tools/nnlm/quantize.py 从这里导出的文件转。
"""

import argparse
import json
import math
import os
import struct
import time

import numpy as np
import torch
import torch.nn as nn
import torch.nn.functional as F

# 默认尺寸（WTNN 版本 1 的固定尺寸）；--dim、--heads、--ff、--layers 改了就导出成版本 2
D, HEADS, FF, LAYERS, MAX_POS = 256, 4, 1024, 3, 512
PAD, UNK, BOS = 0, 1, 2
SPECIAL = 3


class Block(nn.Module):
    def __init__(self, d, heads, ff):
        super().__init__()
        self.d, self.heads = d, heads
        self.ln1 = nn.LayerNorm(d, eps=1e-5)
        self.attn = nn.Linear(d, 3 * d)
        self.proj = nn.Linear(d, d)
        self.ln2 = nn.LayerNorm(d, eps=1e-5)
        self.fc = nn.Linear(d, ff)
        self.out = nn.Linear(ff, d)

    def forward(self, x):
        b, t, _ = x.shape
        q, k, v = self.attn(self.ln1(x)).split(self.d, dim=2)
        shape = (b, t, self.heads, self.d // self.heads)
        q, k, v = (z.view(shape).transpose(1, 2) for z in (q, k, v))
        o = F.scaled_dot_product_attention(q, k, v, is_causal=True)
        x = x + self.proj(o.transpose(1, 2).reshape(b, t, self.d))
        return x + self.out(F.gelu(self.fc(self.ln2(x)), approximate="tanh"))


class Model(nn.Module):
    def __init__(self, vocab, d=D, heads=HEADS, ff=FF, layers=LAYERS):
        super().__init__()
        self.dims = (d, heads, ff, layers, MAX_POS)
        self.wte = nn.Embedding(vocab, d)
        self.wpe = nn.Embedding(MAX_POS, d)
        self.blocks = nn.ModuleList(Block(d, heads, ff) for _ in range(layers))
        self.lnf = nn.LayerNorm(d, eps=1e-5)
        nn.init.normal_(self.wte.weight, std=0.02)
        nn.init.normal_(self.wpe.weight, std=0.01)

    def forward(self, idx):
        pos = torch.arange(idx.shape[1], device=idx.device)
        x = self.wte(idx) + self.wpe(pos)
        for block in self.blocks:
            x = block(x)
        return self.lnf(x) @ self.wte.weight.T


def codepoints(path, chunk=1 << 26):
    """逐块读一行一句的文本，每块在换行处切开，给出码位数组（uint32，换行是 10，每块以换行结尾）。"""
    with open(path, "rb") as f:
        rest = b""
        while True:
            block = f.read(chunk)
            if not block:
                break
            block = rest + block
            cut = block.rfind(b"\n") + 1
            rest = block[cut:]
            if cut:
                yield np.frombuffer(block[:cut].decode("utf-8").encode("utf-32-le"), dtype=np.uint32)
        if rest:
            yield np.frombuffer((rest.decode("utf-8") + "\n").encode("utf-32-le"), dtype=np.uint32)


def build_vocab(paths, max_chars, min_count):
    counts = np.zeros(0x110000, dtype=np.int64)
    for path in paths:
        for arr in codepoints(path):
            counts += np.bincount(arr, minlength=0x110000)
    counts[10] = 0
    # 次数从多到少，一样多的按码位（确定性）；取前 max_chars 个里够 min_count、不是空白的
    order = np.lexsort((np.arange(counts.size), -counts))[:max_chars]
    chars = [chr(c) for c in order if counts[c] >= min_count and not chr(c).isspace()]
    covered = sum(int(counts[ord(c)]) for c in chars)
    print(f"字表 {len(chars)} 个字，覆盖 {covered / max(1, int(counts.sum())):.4%}")
    return {c: SPECIAL + i for i, c in enumerate(chars)}


def encode(path, vocab, out):
    """一行一句 -> <s> 字 字 ... 的 uint16 流（空行跳过）；返回每句开头（<s>）的位置和总长。"""
    table = np.full(0x110000, UNK, dtype=np.uint16)
    for c, i in vocab.items():
        table[ord(c)] = i
    table[10] = BOS
    parts = []
    for arr in codepoints(path):
        # 每行结尾的换行换成下一行开头的 <s>：块里是 字… <s> 字… <s>，前面补一个 <s>、去掉最后一个
        ids = table[arr]
        parts.append(np.concatenate(([BOS], ids[:-1])).astype(np.uint16))
    ids = np.concatenate(parts) if parts else np.zeros(0, dtype=np.uint16)
    # 空行：<s> 后面紧跟 <s>（或者在最后）的那个 <s> 不要
    bos = ids == BOS
    empty = bos & np.concatenate((bos[1:], [True]))
    ids = ids[~empty]
    ids.tofile(out)
    return np.flatnonzero(ids == BOS).astype(np.int64), len(ids)


def pair_counts(path, vocab_size, chunk=1 << 27):
    """uint16 流里相邻两个编号 (a, b) 各出现几次：[V, V] 的 int64。"""
    data = np.memmap(path, dtype=np.uint16, mode="r")
    counts = np.zeros(vocab_size * vocab_size, dtype=np.int64)
    for start in range(0, max(0, len(data) - 1), chunk):
        part = np.asarray(data[start:start + chunk + 1], dtype=np.int64)
        counts += np.bincount(part[:-1] * vocab_size + part[1:], minlength=counts.size)
    return counts.reshape(vocab_size, vocab_size)


def lccc_mask(work, vocab_size, min_pair=10.0, min_char=20.0):
    """对话语料（LCCC）被屏蔽词表删掉的接法：[V, V] 的 bool，mask[a, b] 是「a 后面接 b」在对话语料里算损失时不算。

    - 两个字：(a, b) 在对话语料里一次没有，可按维基里 a 后面接 b 的比例，对话里 a 出现的次数该有 min_pair 次以上；
    - 一个字：b 在对话语料里一次没有，按两边总字数折算该有 min_char 次以上（「草」「税」「轮」整个被删的字）。
    只挑对话语料里一次都没有的，所以拿掉以后对话语料里不会有哪个字算不了损失。存在 WORK/lccc_mask.npy。"""
    path = os.path.join(work, "lccc_mask.npy")
    if os.path.exists(path):
        mask = np.load(path)
        if mask.shape == (vocab_size, vocab_size):
            return mask
    lccc = pair_counts(os.path.join(work, "lccc.u16"), vocab_size)
    wiki = pair_counts(os.path.join(work, "wiki.u16"), vocab_size)
    expected = lccc.sum(1, keepdims=True) * (wiki / np.maximum(wiki.sum(1, keepdims=True), 1))
    mask = (lccc == 0) & (expected >= min_pair)
    lccc_chars, wiki_chars = lccc.sum(0), wiki.sum(0)
    gone = (lccc_chars == 0) & (wiki_chars * (lccc_chars.sum() / max(1, wiki_chars.sum())) >= min_char)
    mask |= gone[None, :]
    # 填充、<unk>、<s> 不动：句子在哪儿结束照常从对话语料学
    mask[:, :SPECIAL] = False
    mask[:SPECIAL - 1, :] = False
    np.save(path, mask)
    return mask


class Stream:
    """从某句的 <s> 开始取一段（可以跨到后面几句）。"""

    def __init__(self, path, starts, length, seq, holdout):
        self.data = np.memmap(path, dtype=np.uint16, mode="r", shape=(length,))
        cut = int(len(starts) * (1 - holdout))
        self.train = starts[:cut][starts[:cut] + seq + 1 <= length]
        self.valid = starts[cut:][starts[cut:] + seq + 1 <= length]
        self.seq = seq

    def batch(self, n, rng, valid=False):
        pool = self.valid if valid else self.train
        picks = pool[rng.integers(0, len(pool), n)]
        rows = np.stack([self.data[p:p + self.seq + 1] for p in picks]).astype(np.int64)
        return torch.from_numpy(rows)


def export(model, vocab, path, meta):
    sd = {k: v.detach().float().cpu().numpy() for k, v in model.state_dict().items()}
    parts = [sd["wte.weight"], sd["wpe.weight"]]
    for l in range(len(model.blocks)):
        p = f"blocks.{l}."
        parts += [sd[p + "ln1.weight"], sd[p + "ln1.bias"], sd[p + "attn.weight"], sd[p + "attn.bias"],
                  sd[p + "proj.weight"], sd[p + "proj.bias"], sd[p + "ln2.weight"], sd[p + "ln2.bias"],
                  sd[p + "fc.weight"], sd[p + "fc.bias"], sd[p + "out.weight"], sd[p + "out.bias"]]
    parts += [sd["lnf.weight"], sd["lnf.bias"]]
    vocab_size = sd["wte.weight"].shape[0]
    marker = f"wowtype-data: nnlm.bin {meta['version']} wowtype-nnlm LCCC+zhwiki"
    text = (marker + "\n" + json.dumps(meta, ensure_ascii=False)).encode("utf-8")
    blob = bytearray(b"WTNN")
    # 默认尺寸照旧导出成版本 1，0.7.17 以前的程序也读得了；别的尺寸是版本 2，文件头里带上尺寸
    v1 = model.dims == (D, HEADS, FF, LAYERS, MAX_POS)
    blob += struct.pack("<II", 1 if v1 else 2, len(text)) + text
    if not v1:
        blob += struct.pack("<5I", *model.dims)
    blob += struct.pack("<II", vocab_size, len(vocab))
    for ch, i in sorted(vocab.items(), key=lambda kv: kv[1]):
        blob += struct.pack("<II", ord(ch), i)
    for p in parts:
        blob += np.ascontiguousarray(p, dtype="<f2").tobytes()
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(blob)
    os.replace(tmp, path)
    print(f"导出 {path}：{len(blob) / 1e6:.1f} MB")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--text", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--work", help="放编码后的语料和检查点的目录，默认 --text 目录")
    ap.add_argument("--steps", type=int, default=20000)
    ap.add_argument("--batch", type=int, default=512)
    ap.add_argument("--accum", type=int, default=1, help="每步分几次算、梯度攒起来再更新（显存不够时用，等效的批大小不变）")
    ap.add_argument("--seq", type=int, default=96)
    ap.add_argument("--lr", type=float, default=2e-3)
    ap.add_argument("--max-chars", type=int, default=7000)
    ap.add_argument("--min-count", type=int, default=50)
    ap.add_argument("--lccc-weight", type=float, default=0.6, help="每批里对话语料占的比例")
    ap.add_argument("--no-lccc-mask", action="store_true", help="对话语料被屏蔽词表删掉的接法也照常当反例（见文件头）")
    ap.add_argument("--lccc-merge", default="的地得,在再",
                    help="对话语料里常混着写的字，逗号分开几组；对话语料只学「是这一组里的一个」（见文件头），空的不合并")
    ap.add_argument("--version", default=time.strftime("%Y.%m.%d.0"))
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--dim", type=int, default=D, help="宽（每个头 dim/heads 维）")
    ap.add_argument("--heads", type=int, default=HEADS)
    ap.add_argument("--ff", type=int, default=FF, help="前馈层的宽")
    ap.add_argument("--layers", type=int, default=LAYERS)
    ap.add_argument("--warmup", type=int, default=500)
    ap.add_argument("--resume", action="store_true", help="从 --work 里的 checkpoint.pt 接着训（步数接着 checkpoint.step）")
    ap.add_argument("--export-only", action="store_true", help="不训练，把 --work 里的 checkpoint.pt 导出成 --out")
    args = ap.parse_args()
    work = args.work or args.text
    os.makedirs(work, exist_ok=True)
    torch.manual_seed(args.seed)
    rng = np.random.default_rng(args.seed)
    device = "cuda" if torch.cuda.is_available() else "cpu"

    sources = {name: os.path.join(args.text, name + ".txt") for name in ("lccc", "wiki")}
    vocab_path = os.path.join(work, "vocab.json")
    if os.path.exists(vocab_path):
        with open(vocab_path, encoding="utf-8") as f:
            vocab = json.load(f)
    else:
        vocab = build_vocab(sources.values(), args.max_chars, args.min_count)
        with open(vocab_path, "w", encoding="utf-8") as f:
            json.dump(vocab, f, ensure_ascii=False)
    streams = {}
    for name, path in sources.items():
        bin_path = os.path.join(work, name + ".u16")
        idx_path = os.path.join(work, name + ".starts.npy")
        if os.path.exists(idx_path):
            starts = np.load(idx_path)
            length = os.path.getsize(bin_path) // 2
        else:
            starts, length = encode(path, vocab, bin_path)
            np.save(idx_path, starts)
        streams[name] = Stream(bin_path, starts, length, args.seq, holdout=0.002)
        print(f"{name}: {length / 1e6:.0f}M 个字符，{len(starts) / 1e6:.1f}M 句")

    vocab_size = SPECIAL + len(vocab)
    if args.dim % args.heads:
        ap.error("--dim 要能被 --heads 整除")
    model = Model(vocab_size, args.dim, args.heads, args.ff, args.layers).to(device)
    meta = {
        "name": "wowtype-nnlm",
        "version": args.version,
        "corpus": "LCCC (thu-coai, MIT) + 中文维基百科 (wikimedia/wikipedia 20231101.zh, CC BY-SA 4.0)",
        "license": "CC BY-SA 4.0",
        "steps": args.steps,
        "dims": {"dim": args.dim, "heads": args.heads, "ff": args.ff, "layers": args.layers},
    }
    if args.export_only:
        model.load_state_dict(torch.load(os.path.join(work, "checkpoint.pt"), map_location=device))
        export(model, vocab, args.out, meta)
        return
    print(f"参数 {sum(p.numel() for p in model.parameters()) / 1e6:.2f}M")
    decay = [p for n, p in model.named_parameters() if p.dim() >= 2]
    no_decay = [p for n, p in model.named_parameters() if p.dim() < 2]
    opt = torch.optim.AdamW([{"params": decay, "weight_decay": 0.05},
                             {"params": no_decay, "weight_decay": 0.0}],
                            lr=args.lr, betas=(0.9, 0.98), fused=device == "cuda")
    warmup = args.warmup
    first = 1
    step_path = os.path.join(work, "checkpoint.step")
    if args.resume and os.path.exists(step_path):
        model.load_state_dict(torch.load(os.path.join(work, "checkpoint.pt"), map_location=device))
        opt_path = os.path.join(work, "optimizer.pt")
        if os.path.exists(opt_path):
            opt.load_state_dict(torch.load(opt_path, map_location=device))
        with open(step_path) as f:
            first = int(f.read()) + 1
        rng = np.random.default_rng(args.seed + first)
        print(f"从第 {first} 步接着训")

    def lr_at(step):
        if step < warmup:
            return args.lr * step / warmup
        progress = (step - warmup) / max(1, args.steps - warmup)
        return args.lr * (0.05 + 0.95 * 0.5 * (1 + math.cos(math.pi * progress)))

    n_lccc = int(args.batch * args.lccc_weight)
    mask = None
    if n_lccc and not args.no_lccc_mask:
        found = lccc_mask(work, vocab_size)
        inv = {i: c for c, i in vocab.items()}
        whole = np.flatnonzero(found[SPECIAL:].all(0))
        print(f"对话语料拿掉的接法 {int(found.sum())} 个，其中整个没有的字 {len(whole)} 个："
              + "".join(inv.get(int(i), "") for i in whole[:60]))
        mask = torch.from_numpy(found).to(device)
    # 对话语料混着写的几组字：group_of[编号] = 第几组（-1 不在哪组里），groups[k] = 这一组的编号
    groups = []
    for spec in filter(None, (args.lccc_merge or "").split(",")):
        ids = [vocab[c] for c in spec if c in vocab]
        if len(ids) >= 2:
            groups.append(torch.tensor(ids, device=device))
    group_of = torch.full((vocab_size,), -1, dtype=torch.long, device=device)
    for k, ids in enumerate(groups):
        group_of[ids] = k
    if n_lccc and groups:
        print("对话语料只学「是这一组里的一个」：" + "、".join("".join(c for c, i in vocab.items() if i in set(g.tolist()))
                                                         for g in groups))

    # 每次算的一小批：前 chat_rows 行是对话语料，后面是维基（--accum 把一步拆成几小批，比例不变）
    accum = max(1, args.accum)
    chat_rows = round(n_lccc / accum)
    wiki_rows = args.batch // accum - chat_rows

    def get_batch(valid=False):
        rows = torch.cat([streams["lccc"].batch(chat_rows, rng, valid),
                          streams["wiki"].batch(wiki_rows, rng, valid)])
        rows = rows.to(device, non_blocking=True)
        return rows[:, :-1], rows[:, 1:]

    def loss_of(x, y):
        with torch.autocast(device_type=device, dtype=torch.bfloat16, enabled=device == "cuda"):
            logits = model(x)
        logits = logits.float()
        if mask is not None and chat_rows:
            # 前 chat_rows 行是对话语料：被屏蔽词表删掉的接法不进 softmax（它们从来不是这几行的答案）
            logits[:chat_rows].masked_fill_(mask[x[:chat_rows]], float("-inf"))
        if not (chat_rows and groups):
            return F.cross_entropy(logits.reshape(-1, vocab_size), y.reshape(-1), ignore_index=PAD)
        # 逐位置的交叉熵 = log Σ exp(全部) − 答案的 logit；对话语料里答案在某一组里时，答案的 logit 换成这一组的
        # log Σ exp，也就是再减去（这一组的 log Σ exp − 答案的 logit）。修正量只在对话语料那几行、这几个字上算，
        # 不另外开整个词表那么大的张量（显存和不合并时一样）
        loss = F.cross_entropy(logits.reshape(-1, vocab_size), y.reshape(-1), ignore_index=PAD,
                               reduction="none").view_as(y)
        chat, chat_y = logits[:chat_rows], y[:chat_rows]
        own = chat.gather(-1, chat_y.unsqueeze(-1)).squeeze(-1)
        fix = torch.zeros_like(own)
        for k, ids in enumerate(groups):
            fix = torch.where(group_of[chat_y] == k, torch.logsumexp(chat[..., ids], -1) - own, fix)
        loss = torch.cat([loss[:chat_rows] - fix, loss[chat_rows:]])
        return loss[y != PAD].mean()

    started = time.time()
    for step in range(first, args.steps + 1):
        for g in opt.param_groups:
            g["lr"] = lr_at(step)
        opt.zero_grad(set_to_none=True)
        for _ in range(accum):
            x, y = get_batch()
            loss = loss_of(x, y)
            (loss / accum).backward()
        torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        opt.step()
        if step % 500 == 0 or step == args.steps:
            model.eval()
            with torch.no_grad():
                vl = sum(loss_of(*get_batch(valid=True)).item() for _ in range(8 * accum)) / (8 * accum)
            model.train()
            print(f"step {step} train {loss.item():.3f} valid {vl:.3f} "
                  f"({(time.time() - started) / 60:.1f} 分钟)", flush=True)
            # 先写临时文件再改名：写到一半被打断（或者别的程序正在读）时，旧的检查点还是完整的
            for obj, name in ((model.state_dict(), "checkpoint.pt"), (opt.state_dict(), "optimizer.pt")):
                torch.save(obj, os.path.join(work, name + ".tmp"))
                os.replace(os.path.join(work, name + ".tmp"), os.path.join(work, name))
            with open(step_path + ".tmp", "w") as f:
                f.write(str(step))
            os.replace(step_path + ".tmp", step_path)

    export(model, vocab, args.out, meta)


if __name__ == "__main__":
    main()
