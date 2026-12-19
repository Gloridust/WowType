# 数据格式分析笔记

记录 WeType `imeData.bundle` 里各二进制格式已确认的结构。所有结论都来自
静态分析 + 实际文件字节核对。

## 1. 词典容器（通用头部）

`_wxime_dict_item`（24 字节，来自 `ResourceMgr::Impl::ConfigDicts`）：

```c
struct item { void* fd_desc; const char* path; uint32_t id; };
// fd_desc 非空时走文件描述符：{ int fd; int size; int offset; }
```

`id` 取 `index.json` 的 `type` 字段。已知取值：

| type | 词典 |
|---|---|
| 65536 | bwcnmac.bin（旧版中文，含明文拼音） |
| 65537 | bwcnenmac.bin |
| 65538 | bccn.bin |
| 65546 | bwcjpmac_jianpin.bin（简拼） |
| 65551 | slwd_pc_second_level.bin |
| 65581 | bwcnmacv8.bin（新版中文） |
| 131072 | lmcnmac.bin（二元语言模型） |
| 262144 | hpmac_base.bin（超参数） |
| 524291 | swbd86/98/nc.bin（五笔） |

## 2. 中文词库

- 结构：LOUDS 压缩 trie（`wxime::data::ImeTrie` / `trie::LoudsTrie`）
- 节点标签是 `std::string_view`（`Cursor::MoveImpl` 里 `ldp x7,x22,[base+label_id*16]`）
- 词条正文 UTF-16LE
- `bwcnmac.bin`（type 65536）里能搜到明文拼音（5 万处），`bwcnmacv8.bin`（65581）没有，
  拼音被压成整数音节 ID
- 值的编码：`LargeDictValueHuffmanCodec` / `SecondLevelDictEntryHuffmanCodec` —— 词频与
  附加信息是 Huffman 编码的，需要连码本一起解

## 3. 二元语言模型 `lmcnmac.bin`

### 头部（`bi_gram::Reader::Impl::Impl` 指令级分析）

```
u32[0]   flags       0x80000001  （最高位表示扩展头；低字节 = 版本 1）
u32[1]   bucket 数   18852
u32[2..] CSR 偏移表  严格递增，共 bucket 数项
```

- 偏移表占 `4 + 18852*4 = 75416` 字节，数据正好从 75416 开始
- 最后一个偏移 16757388，文件大小 16758278（尾部 890 字节是别的段）
- 每个桶的条目落在 `[off[i], off[i+1])`，桶大小 860~1256 字节

### 查找逻辑（`bi_gram::Reader::LookUp`）

1. **把 key 反转**（原地首尾交换）——说明文件里的 key 是倒序存的
2. 走 `HashMapReader<DefaultKeyHash, DefaultKeyCheckHash>::operator[]`
3. 命中后读两个 `int16`（偏移 0 和 2），各解成一个 fp16 风格的定点概率：

```
mag = ((h & 0x7fff) << 13) | 0x70000000   // 当作 float 位模式
mag *= 2^-112                             // 等价于 (h & 0x7fff) * 2^-15
if ((h >> 10) & 0x1f) == 0 {              // 指数段为 0 的次正规情况
    mag = (h & 0x7fff) * 2^-15            // 线性公式
}
value = (h & 0x8000) 符号位 | mag
```

所以每个条目的值 = **4 字节（两个 16 位概率）**。

### 桶内布局（已解出）

`HashMapReader<DefaultKeyHash, DefaultKeyCheckHash>::operator[]`：

```
idx   = CityHash32(key) % size_          // size_ = u32[1]
off   = offsets[idx]                     // CSR
n     = u32  at buf + off
h[i]  = u32  at buf + off + 4 + 4*i      // CityHash64WithSeed(key, len, 0x1DBBA5) 低 32 位
ck[i] = u16  at buf + off + 4 + 4*n + 2*i // 该条目值在值区里的偏移
val   = deserialize(buf + off + 4 + 6*n + ck[i])
```

`[reader+0x30]` 为 0 时线性扫描、为 1 时二分（哈希数组有序）。

### 重要结论：lmcnmac 无法枚举导出

条目里**只存 32 位哈希，不存 key**，所以拿到文件也还原不出「哪些 bigram 存在」，
只能按已知 key 查询。想导出只能拿一份词表逐对算哈希做 join（top 5k 词约 2500 万次
CityHash，可行但重），更实际的是 Rust 侧用开源 bigram 或自建语料统计——
`LanguageModel` trait 已经支持替换实现。

### key 的拼接格式（已确认）

`PathV2::CalculateContextNGramScore` 里：

```
key = absl::StrCat(上下文文本, 候选文本)   // 直接拼，无分隔符
```

然后 `LookUp` 把 key **整体反转**再哈希。所以：

- 条目粒度和「上下文长度」强相关，key 是任意长度的文本串，不是简单的词语对
- 加上只存哈希，**lmcnmac 无法用词表 join 反推**，导出这条路实际上走不通

结论：Rust 侧不要指望复刻这份 LM，直接换开源/自建 bigram，
`LanguageModel` trait 已经预留了替换点。

### 3.1 字级神经语言模型 `nlrgpt2_nnlm.bin`（已跑通，`core/src/nnlm.rs`）

微信输入法 3.0.0（macOS）的 `imeData.bundle/nlrgpt2_nnlm.bin`，MD5 `edca685aba600497de298dd68a5d5e4d`，16,211,368 字节。

- 布局：1 字节 `0x01` + u32 长度 + TFLite 模型（15,883,720 字节）+ 一个和 §3 同格式的哈希表（字表）+ 末尾一段 JSON
  （`start_cache`：`<s>` 在位置 0 的 KV；`log_softmax`：`<s>` 之后的分布，可用来自检）。
- 字表哈希表：`flags=0x80000001`、桶数 5594。桶号 = CityHash32(字) % 5594，桶内哈希 = CityHash64WithSeed(字, 0x1DBBA5) 的低 32 位（CityHash **v1.1**）。
  值是 `04 01 <u16 码位> <u8 编号>` 或 `14 01 <u16 码位> <u16 编号>`，值里自带字，所以遍历所有桶就能拿到完整字表，不用算哈希。
  特殊编号：`<pad>`=0、`<unk>`=1、`<s>`=2、`</s>`=3；其余按字频排（，=4、的=5、。=6）。
- 模型：GPT-2，3 层、d=256、4 头×64、FFN 1024、最长 512 位置，词表 5594，输出头和 wte 共享，pre-LN（eps 1e-5），GELU 用 tanh 近似。
  权重全是 float32（没有量化），全连接权重按 [out, in] 存。输入 `input_ids`、`past`（KV 缓存）、`z_flag`（只控制另一个输出的 64 维符号哈希，打分用不到）。
- 验证：Rust 实现和 LiteRT 的输出差 < 2e-5。`我今天很开心` = −15.28，`我今天很开薪` = −35.95。一步约 4M 次乘加，单核约 1ms。
- `decgnr.bin`（12 层、768 维、词表 10496 的 WordPiece 模型）更大，逐键跑太重，没接。

这个模型是腾讯的，不能分发。安装包自带的是 WowType 照同样结构自己训的 `nnlm.bin`，见 [§3.5](#35-wowtype-自己的整句增强模型-nnlmbin)。

### 3.2 WowType 自己的词级语言模型 `words.lm`（`core/src/wordlm.rs`）

lmcnmac.bin 导不出来（§3），所以自己从语料训练。`wowtype-lmbuild`：

1. 繁体按 `s2t.tsv` 反查转简体；只看汉字，其余字符断开。句号、问号、叹号、分号和行首算句首（前一个词是 `<s>`）。
2. 每段汉字用词库分词：取 ∏ P(词) 最大的切法（词频来自 lexicon.tsv，一个词最多 8 字），词库里没有的字打断搭配。
3. 数一元、二元；P(cur | prev) 用绝对折扣（d = 0.75）插值一元，留次数 ≥ 3 的最多 400 万个搭配。
4. 存的是**相对一元的提升** ln P(cur | prev) − ln P(cur)（上限 6）：词频已经在束搜索的 lexical 里算过，不重复计；
   没见过的搭配给 ln λ(prev)；模型里没有的词给 0（罚分实测更差）。

评测（`tools/make_sentence_eval.py`，日常句是手写的 138 句，维基句是维基第 5 分片里抽的 600 句，训练只用第 0–4 分片）：

| 配置 | 日常句 top1 | 维基句 top1 |
|---|---|---|
| 只有词库 | 74.6% | 37.3% |
| + 微信 NNLM 重排 | 84.1% | 42.0% |
| + 热词 + NNLM | 86.2% | 41.7% |
| + 热词 + words.lm（LCCC + 维基，400 万搭配，38.5 MB） | 84.8% | 60.2% |
| + 热词 + words.lm + NNLM | **90.6%** | **58.2%** |
| 同上，words.lm 200 万搭配（22.4 MB） | 89.9% | 57.0% |
| 同上，words.lm 100 万搭配（14.4 MB） | 89.9% | 54.8% |

只用一种语料时：只用维基对日常句没帮助（74.6%），只用 LCCC 对维基句没帮助（37.5%），两个混着用才两头都好。
400 万搭配的 words.lm 载入约 56 ms、多占约 90 MB 内存；加上 NNLM 后逐键平均 5.9 ms、p99 25 ms。

日常句和热词表（`data/hotwords.tsv`）是同一时间写的，热词带来的那 3 个点有自评成分。

安装包里自带 400 万搭配的那份（`/usr/share/wowtype/words.lm`，CC BY-SA 4.0；0.3.3 及以前在单独的词库包 `2026.10.31.2` 里），
`scripts/make-data.sh` 从 [Release lm-2026.11.09](https://github.com/Gloridust/WowType/releases/tag/lm-2026.11.09)
下载并核对 sha256。不带 NNLM 时日常句 84.8%、维基句 60.2%，逐键平均约 1.9 ms，和不带它时一样
（安装包现在自带 WowType 自己的 NNLM，见 §3.5）。

**按哪份词库分词**（2026-12-17 量过，没换）：words.lm 是按雾凇分词训的。换成万象词库以后，雾凇当成一个词、万象拆开打的搭配
在模型里没有计数（「你吃饭了吗」雾凇是一个词，训练时从来没有「你 | 吃饭了吗」这个搭配），按没见过的搭配扣分，
万象打 nichifanlema 第一个是「你吃饭了嘛」。同一份语料（LCCC + 维基）按万象分词重训一份（57.7 万个词，同样 400 万搭配，42.6 MB），
和同一份语料按雾凇分词重训的比（都配万象、带现在的整句增强模型，`wowtype-eval` 逐组）：

| | 按雾凇分词 | 按万象分词 |
|---|---:|---:|
| daily / rare / 自建长句 B | 92.8% / 68.0% / 84.5% | 93.5% / 69.8% / 85.3% |
| 自建长句 A / 上文 / 截断精确 / 三字同音 | 82.1% / 94.0% / 78.3% / 96.0% | 80.3% / 93.4% / 77.1% / 95.0% |
| 外部盲测（1010 条）top1 | 64.0% | 64.6% |

「吃饭了吗」这类修好了，别的组又掉回去；配雾凇则全面掉（daily 94.2% → 92.0%，盲测 63.2% → 60.5%）。有涨有跌，
不值得为它另发一份模型（两个词库要各带一份，不然换词库的人吃亏）。万象的词多，搭配有 8400 万种（雾凇 6900 万），
400 万的名额摊得更薄，可能是掉的原因之一。发布的那份和同一份语料按雾凇分词重训的差不多（万象 + 模型 daily 都是 92.8%）。

**按语法改写对话语料**（2026-12-17 量过，没换）：对话语料里「的」常顶替「得」「地」（「写的不错」是「写得不错」的 3.5 倍；
雾凇词库里「写的」也是「写得」的 3 倍），带模型的长句没中的里面，叫得出名的错法这一类最多（见 ENGINE.md「长句错在哪一步」）。
按语法把没歧义的改回来（动词 + 的 + 程度词改成「得」，叠字副词 + 的 + 动词改成「地」；1764 万行里改了 4 万行，
抽查 40 条 37 条对）以后重训 words.lm，别的不变：两个词库、带不带模型，盲测 top1 差 0.1 以内，
盲测里「的地得」那组 50 句一句没多中；自建长句和开发集多中 1～3 句，可几个单打词的组因为搭配截断挪了 1～2 条。
词级模型只看前后两个词，「写的 | 不太」「写得 | 不太」的分差很小，选哪个主要看词频和字级模型。
字级模型（§3.5）照样用改写过的对话语料重训（同样大小、同样的训练法，只换语料）也没用：盲测里只差在的、地、得上的句子
两个词库都是 8 句，和没改写的一样；那组 50 句雾凇 68% → 66%、万象 66% → 62%（这组错的多半不在的地得上，涨跌是训练的随机性）。
所以都没换。

### 3.3 语料词频

`scripts/make-data.sh` 用雾凇拼音和 `data/` 下的表。除了热词表、词频修正、黑名单，默认还融一张
**语料词频表 `data/tatoeba-freq.tsv`**：从 Tatoeba 中文句子（2026-11-05 的导出，全部 89248 句，CC BY 2.0 FR）
挖出的两个字以上的词的次数，只有词频、不含句子。融合不联网、不要额外的 Python 包，本机构建和发布的词库一样。

- 融法：按权重 0.3 融进已有词的词频（不加词），每个词最多抬到 20 × max(原频次, 1000)
  （`blend-freq.py --max-factor 20 --floor 1000`）。不封顶时「汤姆」会从 52040 抬到 1563 万，比「现在」还高；
  封顶后是 104 万。
- 重新生成：`scripts/make-tatoeba-freq.sh`（下载钉死的导出、核对 sha256、用钉死版本的 jieba 和 opencc 分词转简）；
  `scripts/make-tatoeba-freq.sh --check` 核对仓库里的表能逐字节重新生成（不进默认构建，要装 `tools/requirements-data.txt`）。
- 不融：`WOWTYPE_NO_CORPUS_FREQ=1`，或者删掉 `data/tatoeba-freq.tsv`。
- 换本机语料现挖：`WOWTYPE_CORPUS="a.txt b.txt.bz2"`（要 jieba），必须用 `WOWTYPE_CORPUS_LICENSE` 写清来源和许可证；
  一行一句，带 TAB 的用 `WOWTYPE_CORPUS_COLUMN` 指定列，繁体加 `WOWTYPE_CORPUS_T2S=1`，权重 `WOWTYPE_CORPUS_WEIGHT`。
  SOURCE.txt 里只记文件名和 sha256，不记路径。
- Python 包：`python3 -m pip install --require-hashes -r tools/requirements-data.txt`（版本、哈希钉死；
  脚本会核对已装的版本，分词和繁转简随版本变）。
- 语料词频在合热词表之前做：`data/rime-ice-freq.tsv`（只提不降）和 `data/blocklist.tsv` 最后套，不会被冲掉。
- 署名：SOURCE.txt 正文、deb 的 copyright、README 的致谢和许可证、发版说明。所有安装包都带 SOURCE.txt
  （deb/rpm/Arch 装成 `/usr/share/doc/wowtype/DATA-SOURCE.txt`，macOS 在 Resources 里，数据压缩包和 Nix 也有）。

工具（`tools/`）：`lexdata.py` 是共用的读写规则，`blend-freq.py` 融合词频，`mine_corpus_freq.py` 从语料挖词频。几条规则：

- 「#」开头的表头和没改的行原样写回；改过的频次取整但不低于 1。频次小于 1 的词条只列出来、不参与组句
  （`LexEntry::is_rare`：大字表的生僻读音，雾凇里有 3.7 万个；万象里降下去的繁体字），
  一律不动：取整成 1 就会进束搜索。
- 占位频次（雾凇 ext/tencent 词表的 100，引擎加载时按组成部分重估）的词不融合、也不拿来算换算系数。
- 按词融合，不按行：多音词各读音的频次之和当这个词的频次，融合后按原比例分回各读音，
  换算系数也按词算（按行算的话，多音词的次数会给每个读音各加一遍，在换算系数里也重复算）。

#### 评测（2026-11-14，本机 macOS，release 构建，`wowtype-eval --lm words.lm`）

用例（都不提交）：

- **Tatoeba 留出 A，3000 句**：Tatoeba 中文句子按固定种子 20261114 打乱（`tools/make_corpus_eval.py --split`），取最前面 3000 句。
  选参数（单字要不要、权重、只提不降）时看过它，所以它不算完全没碰过。
- **Tatoeba 留出 B，3000 句**：同一次打乱里接下来的 3000 句，选参数时一次都没打过分；参数定下来以后只跑了这一次。
- **手写日常句 138 句**（`tools/eval/daily_sentences.txt`）、**逐词上下文 533 条**（`tools/eval/context.tsv`）：
  选参数时也看过，量太小，单靠它们说明不了什么。

评测时语料词频是从钉死的 Tatoeba 导出（89248 句）里去掉 A、B 两组和与日常句相同的句子之后挖的（83183 句），
所以表里四组都没进语料。仓库里的 `data/tatoeba-freq.tsv` 用的是全部 89248 句（包括 A、B），
拿它构建的词库不能再在 A、B 上评；下表的数字都是去掉 A、B 的那份挖出来的，融法和发布的一样（权重 0.3、封顶 20 倍）。
同一份 rime-ice（927e1cf）、同一个 words.lm，合进 2026-11-14 的 pre-release 之后重跑。
「+/-」是逐句比较：基线错、新的对 / 基线对、新的错。

| 词库 | Tatoeba B 3000 句 top1 / top3 | Tatoeba A 3000 句 top1 / top3 | 日常句 138 top1 / top3 | 上下文 533 top1 / top3 |
|---|---|---|---|---|
| 基线（不开） | 1794 (59.8%) / 2018 (67.3%) | 1843 (61.4%) / 2051 (68.4%) | 119 (86.2%) / 125 (90.6%) | 472 (88.6%) / 521 (97.7%) |
| 语料词频（发布的融法） | **1864 (62.1%)** / 2066 (68.9%)，+103 -33 | **1905 (63.5%)** / 2104 (70.1%)，+92 -30 | **123 (89.1%)** / 129 (93.5%)，+4 -0 | 473 (88.7%) / 521 (97.7%)，+2 -1 |
| 同上，不封顶 | 1862 (62.1%) / 2067 (68.9%)，+104 -36 | 1905 (63.5%) / 2104 (70.1%)，+93 -31 | 123 / 129，+4 -0 | 473 / 521，+2 -1 |

短输入（`wowtype-show --english --lm --max 18`，和插件一样，#156）：融了语料词频之后 d、l、b、ma、shi、ni、wo、zai、bu、de、le
的 18 个候选和基线完全一样；xz、nh、shim 第 3~9 个有调换（xz 第 5 个多了「鞋子」，nh 第 9 个多了「女孩」），首选不变，
`xz` 仍是「现在」（`data/rime-ice-freq.tsv` 修的那条）。
fcitx5 按键测试里依赖词库的输入（nihao、zhongdi、kyi、yongzwen、kaixin、jixu……）首选也不变；
`macos/test.sh`（`WOWTYPE_EXPECT_FULL_CHARS=1`）和 Ubuntu 24.04 容器里的 fcitx5 按键测试（`scripts/addon-test.sh`）
用默认构建的词库跑通过。

试过、没采用的：

- 语料把单字也融进去：Tatoeba A +137 -67、日常句 +6 -0，但 d、l、b、shi 等首页全变了（shi 的「师」从第 6 掉到第 10），
  改坏的大多是单字同音（再→在、是→市），所以只数两个字以上的词。
- 语料只提不降（语料里比词库低的词不动）：Tatoeba A 1897，比双向融合的 1903 略差，日常句、上下文一样。
- 语料权重 0.15 / 0.5（含单字时）：Tatoeba A 1910 / 1923，日常句 124 / 123，0.3（125）最好。
- 可选数据源 jieba（jieba 词典调词频，再补 pypinyin 注音的新词）、cedict（CC-CEDICT 补词，频次给 10）：Tatoeba A
  +35 -35 / +0 -0，日常句 -1 / 不变；新词的首选却变了一大片（jieba 5848 个拼音里 2880 个、cedict 1379 个），jieba 新词约一成是碎片。
  jieba 换权重（0.15 / 0.5）、cedict 频次给 100 也没有一组三项都不掉，所以连代码一起删了（`WOWTYPE_DATA_EXTRAS`，最后一版在 81571e2）。
- 语料封顶（只在 A 组、日常句、上下文上挑，B 组只在定下来以后跑一次）：倍数 3 / 4 / 10 / 20 / 30（下限 1000）时
  A 组 1887 / 1894 / 1896 / 1905 / 1904，不封顶 1905；下限 100、10000（10 倍）时 1896、1899。
  20 倍是 A 组上不掉分的最紧的一档：评测那份封顶 56 个词，发布那份（全部句子）57 个。

语料词频已知的毛病：Tatoeba 是翻译腔的短句，人名多。封顶后「汤姆」52040 → 104 万、「玛丽」49655 → 99 万、
「约翰」135770 → 58 万（`tangmu`、`mali` 首选本来就是它们）。雾凇里频次只有 1 的词最多抬到 2 万：
嫉妒、披萨该抬（`pisa` 以前首选是「屁嫂」，现在是「披萨」；`jidu` 的「嫉妒」排第二），
jieba 切出来的碎片也会抬（「道菜」1 → 13114，`daocai` 的首选成了「道菜」）——封顶分不开这两种，要压只能进黑名单。

结论：只有语料词频在留出用例上都不掉、短输入首选不变，所以默认融。

可复现：`data/tatoeba-freq.tsv` 在仓库里，默认构建只用标准库、不联网，同样的 rime-ice 跑两遍逐字节相同。
这张表本身钉的是 Internet Archive 上的 `cmn_sentences.tsv.bz2`（2026-11-05 导出，sha256 `d603c1b9…91743`，
地址和完整 sha256 在表头和 `scripts/make-tatoeba-freq.sh` 里）；`--check` 在 macOS（两个 venv）和 Ubuntu 24.04 容器里
都逐字节重现了它。词库包版本 = rime-ice 日期 + REV 5（4 → 5 因为默认词库变了）；发版后
`.github/scripts/nix-data-pr.sh` 照常开 PR 把 `nix/package.nix` 的 dataVersion 和 hash 改到新的词库包。

#### 万象词库的词频：同音词「并列」、单字偏（2026-12-17 量过，不改）

万象（`scripts/make-wanxiang.sh`）不融上面的语料词频。它的词频有两个和雾凇很不一样的地方：

- 同音词常常几乎一样高。同一个读音有两个以上多字词的 12.3 万个读音里，第二名正好等于第一名的 5895 个、
  正好是 95% 的 5005 个、90% 的 3724 个：心态 / 欣泰、键盘 / 间盘、中央 / 种养、重复 / 冲服都是 1.05 倍，
  雾凇里差几十到几百倍，或者根本没收后一个。万象自己靠 .gram 语法模型分，WowType 不用它。
- 单字偏：同一个音节第二个字和第一个字的比，中位数万象 0.22、雾凇 0.44；375 个音节里 93 个第一个字不一样，
  有的单打明显不顺手（qi 前四个是「其七柒妻」，si 是「四肆司丝」）。

整句里大多看不出来（词级模型把「心态很好」这种分开了），自己造的十几句里只有不带模型时的 yuansuzhouqibiao
出成「原宿周期表」；主要是短输入第二个起常是怪词（xintai 第二个「欣泰」）。下面几种改法都量过
（万象、当时的 pre-release，13 组 + 两组开发集，带不带模型，外部盲测；另造一组单打用例：同一读音里 Tatoeba
次数最多、至少是第二名 3 倍、至少 20 次的词，1593 个读音，和下面要融的 LCCC + 维基次数无关）：

| 改法 | 单打（Tatoeba 为准） | 盲测 top1 不带 / 带模型 | 别的 |
|---|---:|---|---|
| 不改 | 94.0% | 55.0% / 64.1% | |
| 照雾凇融 Tatoeba 词频（0.3，封顶 20 倍） | （同源，不算） | 55.4% / 64.4% | 开发集 A −3.4 / −1.7；心态、月份、重复的读音第一名换成欣泰、约分、冲服 |
| 融 LCCC + 维基次数，所有多字词（按万象分词数，几何平均 0.3，各字数分开换算） | 94.8% | 56.1% / 64.4% | 回归集 −1.3（wx 的「微信」1 → 5）；带模型 split −2.3 |
| 同上，单字也融 | 94.8% | 56.9% / 65.0% | 带模型逐句只是 33 好 28 坏；单字首选也跟着偏（cen「岑」、ga「噶」、liao「了」） |
| 只动「并列」（差 15% 以内）的词，按子串次数（LCCC、维基按每字频率各占一半）重排 | — | — | 7723 个读音第一名换了，不少换错（考公 → 考功、小区 → 校区；「美的」的子串次数把「完美的」这类也算进去了） |
| 只往下压：万象第一名不动，并列里次数不到它五分之一的压下去 | 94.1% | 56.3% / 64.3% | 各组第一名几乎不动（句子组逐句 2 好 1 坏）；可正经的词被压到没动的怪词后面（lvxing 的「履行」排到「吕姓」「驴行」后面） |

没采用的原因都一样：要把一个读音重新排好，得有这个读音里每个词都靠得住的次数。LCCC + 维基按字节四分之三是维基，
偏书面（政权、校区、德仁抬上来）；按分词数，切分时总被切开的词（会的、要的、的人）次数是 0，反倒输给灰的、咬的、德仁；
按子串数，跨词边界的也算进去。单个常用词明显偏的照旧走 `data/wanxiang-freq.tsv`（对话语料、维基、雾凇三边都认才收）。

### 3.4 数据版本标记

WowType 发布的每个数据文件都带一个机器可读的版本标记，插件、设置界面靠它认出用户目录
（`~/.local/share/wowtype/`）里的旧副本、在诊断信息里写版本，以后的数据更新提示也按它比新旧。

**标记**是一串 `wowtype-data: <名字> <版本> [来源]`，只在文件的前 4096 字节里找，以换行或 `\0` 结束：

- 名字：在系统数据目录里的文件名（`lexicon.tsv`、`english.txt`、`words.lm`、`nnlm.bin`、`wubi86.tsv`、`s2t.tsv`）。
  不进系统目录的数据用自己的名字（万象词库包是 `wanxiang/lexicon.tsv`），免得被当成同名文件的另一版。
- 版本：点分隔的数字，用数据日期加修订号（`2026.11.14.6`）。逐段按数字比（`2026.11.9` < `2026.11.10`），
  缺的段算 0（`2026.11.14` = `2026.11.14.0`）。同一份数据重新生成、内容变了，版本就要变大。
- 来源：剩下的整行，给人看（`rime-ice 927e1cf1d3ee (2026-11-11)`、`OpenCC 1.4.1`），程序不比较。

放在哪：

| 文件 | 标记的位置 | 谁写 |
|---|---|---|
| `lexicon.tsv`、`english.txt` | 第二行注释 `# wowtype-data: ...`（第一行原来的注释不动） | `scripts/make-data.sh`，版本 = `VERSION` |
| `wubi86.tsv` | 第一行注释 | `scripts/make-wubi.sh`，版本 = rime-wubi 提交日期 + `WUBI_REV` |
| `s2t.tsv` | 第二行注释 | 仓库里的 `core/data/s2t.tsv`，生成步骤见 `tools/opencc2tsv.py` |
| 万象 `lexicon.tsv` | 第二行注释，名字 `wanxiang/lexicon.tsv` | `scripts/make-wanxiang.sh` |
| `words.lm` | 词表的 1 号词（0 号是 `<s>`），没有搭配、回退分 0 | 发布模型前加（见下） |
| `nnlm.bin`（`WTNN`） | 文件前 4096 字节里一串以 `\0` 或换行结尾的标记 | 生成它的程序（`core/src/nnlm.rs` 的格式里留位置） |

兼容：

- 文本文件：读词库（`MemoryLexicon::from_tsv_str`）、英文词表（`Engine::load_english_str`）、五笔码表
  （`WubiTable::from_tsv_str`）、简繁表（`Converter::from_tsv_str`）的代码从 0.4.0 起都把 `#` 开头的行跳过，
  已发布的 0.4.0 插件读到新数据照常（`core/src/datamark.rs` 的测试、用 v0.4.0 的核心读新生成的数据，条数一样）。
  标记插在第一行注释之后，0.4.0 插件按第一行认旧副本的老办法也照样管用。
- `words.lm`：格式版本还是 1，加一个词而已。0.4.0 的 `wordlm.rs`（要求版本是 1、文件末尾不能多字节）读加了标记的文件
  照常，它只是多了一个输入里永远打不出来的词；新代码读到 1 号词是标记时把它认成标记、不放进查找表。
  用真实的 `words.lm`（lm-2026.11.09）验证过：加标记前后、新旧两版代码，`<s>` 后 40 个词和它们的搭配分数逐个相同，
  词数 346126 → 346127，搭配数 400 万不变。不改格式版本是因为改了 0.4.0 会读不了（它只认版本 1），
  而用户可能只升级数据不升级插件。
- 加标记以前发布的 `words.lm`（lm-2026.11.09，sha256 `42cb7c4a…`）不会重新生成，没有标记，按字节数（38455852）
  认出是那一版（`kOfficialLmSizes` / `kOfficialLmVersions`、设置界面的 `OFFICIAL_LM_SIZES`、`core/src/datamark.rs`
  的 `LEGACY_OFFICIAL_LM`、`tools/datamark.py` 的 `LEGACY_OFFICIAL_LM`）。这几张表只为它留着，以后不用再加。

**旧副本**（插件 `fcitx5-addon/src/data_files.h` 的 `isStaleBundledCopy`、设置界面的 `stale_bundled_copy`，同一套规则，
各自有测试：按键测试的 `runDataFileCase`、`wowtype-config --self-test`）。用户目录和系统目录都有同名文件时：

1. 用户目录这份带标记、名字和文件名一样：版本 ≤ 系统目录那份 → 旧副本，用系统目录的；版本更新（自己下了新数据）
   或者系统目录那份看不出版本（老安装包没有标记）→ 用用户目录的。
2. 带标记但名字不一样（别的数据）→ 用户自己放的，用用户目录的。
3. 没有标记 → 按加标记以前的老办法：第一行是 WowType 生成的数据（`# 由 tools/rime2tsv.py 生成` 等）而且不比系统目录的新，
   或者 `words.lm` 的字节数是 lm-2026.11.09 的 → 旧副本；别的（自己做的词库、自己训的模型）用用户目录的。

规则改了要四处一起改：`core/src/datamark.rs`、`fcitx5-addon/src/data_files.h`、`settings/wowtype-config`、`tools/datamark.py`。

**清单** `DATA-MANIFEST`：每行 `名字<TAB>版本<TAB>sha256<TAB>来源`，`#` 开头是注释。`make-data.sh`、`make-wubi.sh`
跑完时用 `tools/datamark.py manifest <数据目录> core/data/s2t.tsv` 写在数据目录里（列出目录里认识的数据文件和简繁表，
没有标记的文件报错），各安装包（deb、rpm、Arch、Nix、macOS、`cmake --install`）装进系统数据目录
（`/usr/share/wowtype/DATA-MANIFEST`，macOS 在 Resources 里），数据压缩包里也有。设置界面的诊断信息列出它。

工具：`tools/datamark.py show <文件>...` 看标记；`stamp <文件> <名字> <版本> [--source 来源]` 加上或换掉标记
（文本文件、`WTLM` 都行，和 `wordlm::set_data_marker` 写出来逐字节一样）；`--self-test` 自测。

**发布新数据时**：

- 词库、英文词表（rime-ice 更新，或者改了热词表、黑名单、语料词频）：rime-ice 换了日期时 `scripts/make-data.sh` 的
  `REV` 归 0，日期没变时 `REV` 加一。版本自动写进标记、`VERSION`、`DATA-MANIFEST`。
- `words.lm`：训练好以后先加标记再上传 Release（`lm-<日期>`），版本要比上一版大：
  `python3 tools/datamark.py stamp words.lm words.lm <日期>.0 --source "lm-<日期>"`
  （或者在 `wowtype-lmbuild` 里写完调 `wordlm::set_data_marker`）；然后改 `make-data.sh` 的 `LM_URL` 和
  `LM_SHA256`（加了标记以后的 sha256）。不用再往 `kOfficialLmSizes` 加字节数。没加标记的模型在写清单时报错。
- `nnlm.bin`：`tools/nnlm/train.py` 导出时就把标记写在文件头里（`--version`，版本规则一样），放进数据目录后清单自动列上；
  发布步骤见 §3.5。
- 五笔码表：换 rime-wubi 的提交时 `WUBI_REV` 归 0；只改了 `tools/wubi2tsv.py`、码表内容变了时 `WUBI_REV` 加一。
- 简繁表：重新生成后按 `tools/opencc2tsv.py` 文档里的最后一步加标记，版本用生成日期。
- 发版前看一眼 `DATA-MANIFEST`：每个文件都有版本，版本比上一次发布的大（或者内容没变、版本没变）。

### 3.5 WowType 自己的整句增强模型 `nnlm.bin`

微信输入法的 `nlrgpt2_nnlm.bin`（§3.1）不能分发，所以照同样的结构自己训了一个（现在发的是大一号的），安装包都带上
（Linux 装到 `/usr/share/wowtype/nnlm.bin`，macOS 在 `WowType.app/Contents/Resources/nnlm.bin`），许可证 CC BY-SA 4.0。
插件和输入法先用用户导入的微信输入法模型，没有再用它（`fcitx5-addon/src/wowtype_engine.cpp` 的 `findNnlm`、
macOS `AppState.nnlmPath`）。

- 结构：GPT-2，最长 512 位置，pre-LN，GELU 用 tanh 近似，输出头和字向量共用。现在发的是 4 层、d=384、6 头、FFN 1536
  （998 万参数），比微信的模型大；2026-12-19 以前发的是 3 层、d=256、4 头、FFN 1024，和微信的一样大，
  现在的每步推理的乘加约是它的 2.4 倍。字表 6995 个字（出现 50 次以上、最多 7000 个），覆盖语料 99.59%。
- 格式：`WTNN`（`core/src/nnlm.rs` 的 `from_wtnn`，格式写在 `tools/nnlm/train.py` 文件头）。现在发的是版本 3
  （8 位权重，见下面），10.3 MB（xz 压缩后 9.2 MB）；以前的 3 层模型是版本 1、权重 float16，8.6 MB（7.7 MB）。
  文件头的说明第一行是版本标记 `wowtype-data: nnlm.bin <版本> <来源>`（§3.4），后面是 JSON。
  版本 1 的尺寸固定是 3 层、d=256 那一套；版本 2 在说明后面多 5 个 u32（宽、头数、前馈宽、层数、最多几个位置），
  `train.py` 的 `--dim`、`--heads`、`--ff`、`--layers` 不是默认值时就导出成版本 2。读得懂版本 2 的插件才能用这种文件，
  旧插件读到会报「WTNN 版本 2 不认识」、不用它（照常打字，只是没有整句增强）。
- 版本 3（8 位权重）：和版本 2 一样，只是大矩阵（wte 和每层的 attn_w、proj_w、fc_w、out_w）每行存一个 float32 缩放、
  每个数一个 int8，载入时还原成半精度（`from_wtnn`），后面的推理和存成那些半精度值的版本 2 文件一位不差。
  `tools/nnlm/quantize.py 原模型 输出 --version <新版本>` 从版本 1、2 转（要 NumPy）：缩放是这一行绝对值最大的数 / 127，
  整数是就近取整。文件小将近一半，内存、逐键耗时和半精度一样（2026-12-17 量，同一个引擎，两个数是雾凇 / 万象）：

  | | 半精度 | 8 位 |
  |---|---|---|
  | 3 层、宽 256：文件（xz 压缩后） | 8.6 MB（7.7 MB） | 4.5 MB（4.1 MB） |
  | 3 层、宽 256：CI 13 组加两组开发集 top1 合计 | 8159 / 6814 | 8158 / 6813 |
  | 3 层、宽 256：外部盲测 1010 条 top1 | 64.0% / 64.1% | 64.1% / 64.0% |
  | 4 层、宽 384：文件（xz 压缩后） | 20.0 MB（17.9 MB） | 10.3 MB（9.2 MB） |
  | 4 层、宽 384：各组 top1 合计 | 8179 / 6835 | 8177 / 6834 |
  | 4 层、宽 384：外部盲测 top1 | 66.4% / 67.7% | 66.2% / 67.5% |

  差的都是一两句，在随机性的范围里。插件读得懂版本 3 才能用，旧插件读到会报「WTNN 版本 3 不认识」（照常打字，没有整句增强）；
  模型只随安装包发，同一个安装包里的插件总读得懂。
- 语料：[LCCC](https://huggingface.co/datasets/thu-coai/lccc)（清华 CoAI 组，MIT，2.4 亿字、1760 万句）
  和中文维基百科（Hugging Face `wikimedia/wikipedia` 的 `20231101.zh`，CC BY-SA 4.0，7.9 亿字、2820 万句）；
  每批里对话语料占 0.6。模型由维基的内容训练而来，按 CC BY-SA 4.0 发布。
- 训练：现在的模型 40000 步、批 512（`--accum 2` 分两小批算）、序列 96，12 GB 的 3060 上 224 分钟
  （`target/train/nnlm3/train.log`，参数见下面「更大的模型」），验证集交叉熵 2.93；以前的 3 层模型 20000 步、
  单卡约 50 分钟（`target/train/nnlm/train.log`），验证集交叉熵 3.21。
- 效果（2026-12-19 量，同一个 `wowtype-eval` 加 `--nnlm`，和外壳一样的用法：没有上文时只给 5 个音节以上的输入重排；
  两个数是雾凇 / 万象）：

  | | 不带模型 | 以前的 3 层 | 现在的 4 层 |
  |---|---|---|---|
  | 日常整句（138 条）第一个就对 | 92.0% / 87.7% | 94.9% / 92.8% | 96.4% / 96.4% |
  | 带上文（533 条） | 88.4% / 90.6% | 94.9% / 94.6% | 95.3% / 95.5% |
  | 切分（88 条） | 61.4% / 59.1% | 73.9% / 75.0% | 79.5% / 79.5% |
  | 外部盲测（1010 条，九成是长句） | 54.6% / 55.1% | 64.2% / 64.3% | 66.4% / 67.7% |
  | 逐键平均（`wowtype-bench` 逐键打日常整句） | 2.6 / 3.7 ms | 4.2 / 5.5 ms | 6.1 / 7.7 ms |
  | 逐键 p99 | 6.2 / 8.7 ms | 11.3 / 13.6 ms | 19.1 / 22.7 ms |

  单独打词的各组不用模型，不变。纠错的几组（自造的按反、漏按，5405 条）换成 4 层以后第一个就对的多 78、109 条，
  前九个里有的差不多。刚加上 3 层模型时（2026-11，权重 0.5）日常整句 90.6% → 94.2%，上文 89.1% → 94.0%。

**训练语料的几处改动、更大的模型**（2026-12-17 量过；4 层、宽 384 的转成 8 位以后 2026-12-19 发布，就是现在的模型。
同一个引擎上比，两个词库，`wowtype-eval` 的 CI 13 组加两组开发集，外部盲测 1010 条。这一段里「现在的模型」指当时发的 3 层模型）：

- 维基改用 OpenCC 的 t2s 按词转简体（本机有 libopencc 时；以前按 s2t.tsv 逐字反查，维基里「為」比「为」还多）。
  对话语料（LCCC）发布前按屏蔽词表整句删过，「中国」「支付」「视频」在 3 亿字里一次都没有，模型学成了「聊天里不说这些」：
  这些接法在对话语料那几行不当反例（`--no-lccc-mask` 关掉）。对话语料里「的地得」「在再」常混着写，这几行的答案是其中一个时
  按「这一组里任何一个」算损失，用哪个字只从维基学（`--lccc-merge`）。细节在 `tools/nnlm/prep_corpus.py`、`train.py` 的文件头。
- 只改这些、大小和步数不变（3 层、宽 256、2 万步）：各组 top1 合计两个词库都和现在的一样（雾凇 8159、万象 6814），
  盲测 top1 雾凇 64.0% → 63.4%、万象 64.1% → 64.4%，在训练随机性的范围里。数据改对了，小模型没因此变好。
- 同样的数据、同样的大小多训一倍（4 万步、约两遍语料，`--steps 40000 --accum 2`）：验证集 3.203 → 3.159，
  各组 top1 合计雾凇 8159 → 8162、万象 6814 → 6818，盲测 top1 63.4% → 63.1%、64.4% → 63.3%（top3 70.7% → 71.4%、
  72.4% → 72.6%）。小模型卡在大小上，不是没学够。
- 4 层、宽 384（`--layers 4 --dim 384 --heads 6 --ff 1536 --steps 40000 --lr 1.5e-3 --warmup 1000 --accum 2`，998 万参数，
  20 MB，WTNN 版本 2；12 GB 的 3060 上 224 分钟，要设 `PYTORCH_CUDA_ALLOC_CONF=expandable_segments:True`）：
  盲测 top1 雾凇 64.0% → 66.4%、万象 64.1% → 67.7%（top3 70.1% → 72.7%、72.2% → 74.4%）；各组 top1 合计 +20、+21
  （切分 +6/+4、日常 +3/+4、上文 +2/+5、开发集 +9/+7、回归集 +0/+1），单打词的组不变（不用模型）。
  盲测各组里职场、日常、写作涨得多（职场 65.0% → 75.0%、67.5% → 83.8%），技术组（60 句）反而少 3 句、1 句
  （不带模型 33.3%，现在的模型 48.3%、43.3%，大模型 43.3%、41.7%）：错的多是领域词换成了常用的同音词，缺的是技术文本，
  模型加大补不上。xz 压缩后 17.9 MB（现在的 7.7 MB）。
  权重照旧 1.5 最好（2、2.5、3 都不如，见 ENGINE.md「长句错在哪一步」）。逐键打日常整句（重排 8 条）平均
  雾凇 4.2 → 6.1 ms、万象 5.2 → 7.3 ms，p99 11 → 19 ms、13 → 22 ms；只重排 6 条时平均 5.6、6.7 ms，p99 17、19 ms。
  #459（退格取回候选、打字提速）合并以后同一时间交替再量（绝对值比上面高一点）：现在的模型平均 4.5 → 3.7 ms、5.5 → 4.7 ms，
  大模型 6.6 → 5.8 ms、7.8 → 7.0 ms，大模型 p99 20.5 → 19.1 ms、23.6 → 21.6 ms。换成大模型，每键平均比同一时间量的现在的模型多 2.1～2.3 ms（比还没有 #459 的 0.7.18 多 1.3～1.5 ms）。
- 对话语料按语法把「的」改回「得」「地」再训小模型没用（§3.2）。

当前版本：`2026.12.17.0`（4 层、宽 384，WTNN 版本 3），Release [`nnlm-2026.12.17`](https://github.com/Gloridust/WowType/releases/tag/nnlm-2026.12.17)，
解压后的 sha256 `9bbd4c364134ced1b9ae8f7d0ed0151aa1bfde5c72f4523eee7fc9e567349eb5`。
上一版 `2026.11.17.0`（3 层、宽 256，WTNN 版本 1），Release [`nnlm-2026.11.17`](https://github.com/Gloridust/WowType/releases/tag/nnlm-2026.11.17)。

**重新训练、发布**：

1. 整理语料（一行一句的简体纯文本；本机有 libopencc 时维基按它的 t2s 转）：
   `python3 tools/nnlm/prep_corpus.py --s2t core/data/s2t.tsv --out <目录> --wiki <wiki-*.parquet> --lccc <lccc_base_train.jsonl.gz>`
2. 训练、导出（要 PyTorch，最好有 CUDA）：
   `python3 tools/nnlm/train.py --text <目录> --out nnlm.bin --version <日期>.0`，
   版本要比上一版大；导出时标记就写好了，`python3 tools/datamark.py show nnlm.bin` 看一眼。
   更大的模型加 `--layers`、`--dim`、`--heads`、`--ff`（导出成 WTNN 版本 2，上面的参数见「更大的模型」）。
3. 转成 8 位（WTNN 版本 3，文件小将近一半，准确率不变；要 NumPy）：
   `python3 tools/nnlm/quantize.py nnlm.bin nnlm-int8.bin`，后面几步用转出来的这个（改名成 `nnlm.bin`）。
4. 评测：`scripts/eval.sh <数据目录> --nnlm nnlm.bin`，和不带它的比，贴进提交说明。
5. 压缩：`xz -9e -k nnlm.bin`（得到 `nnlm.bin.xz`）。
6. 上传 GitHub Release `nnlm-<日期>`（标成预发布、不设为最新版），附件 `nnlm.bin.xz`，说明里写上语料、许可证（CC BY-SA 4.0）
   和 sha256。
7. 改 `scripts/make-data.sh` 的 `NNLM_URL`（新 Release 的下载地址）和 `NNLM_SHA256`（**解压后**的 `nnlm.bin` 的 sha256）。

`scripts/make-data.sh` 下载不到这个文件（比如 Release 还没发）时只警告、不带 `nnlm.bin`，别的文件照常生成，
各安装包也就不带它；下载到了但 sha256 对不上时报错退出。`WOWTYPE_NNLM_FILE=<文件>` 用本机的、不下载，
`WOWTYPE_NO_NNLM=1` 不带它。

## 4. Cell 词典（`cell_dict.*.zh`）

运行中的 WeType 从
`~/Library/Application Support/WeType/DictUpdate/DownloadDicts/` 加载：

```
cell_dict_fi/763/cell_dict.fi
cell_dict_hf_zh/547/cell_dict.hf.zh
cell_dict_newhot_common_zh/7556/cell_dict.newhot.common.zh
cell_dict_sc_zh/867/cell_dict.sc.zh
cell_dict_ssrc_zh/1341|1342|1346/cell_dict.ssrc.zh
```

通过 `wxime_add_cell_dict(const char* path, int slot, const fd_desc*)` 装载，
槽位有类型校验。实测（用已知 dict_type 的文件反推）：

| 槽位 | 要求 dict_type |
|---|---|
| 1 | 4 |
| 2 | 3 |
| 4 | 14 |
| 8 | 21 |

文件自身的 dict_type（从报错里读）：`hf`=4、`sc`=4、`newhot`=4、`fi`=21、`ssrc`=22。
槽位 3/5/6/7/9/10 不报错，语义待确认。

## 5. 参考引擎当前状态

打通的部分：`dlopen` 引擎 → `wxime_initialize` → `wxime_config_dict`（28 个词典全装载）。

卡点：`wxime_create_session` 在 `ZhMostLikelySequelSearcherV2` 构造函数 +0x330 处，
对 `dict->GetSubDict(7)` 返回的空 shared_ptr 做虚调用 → 段错误。
说明联想词库的某个子词典（label 7）没有注册，最可能来自未正确装载的 cell dict。

## 6. 复现命令

见 `tools/ref-engine/README.md`。

## 8. 词典类型系统（已解开）

`_wxime_dict_config.item.id` 的低 16 位就是**词典 kind**，高 16 位是**分组**：

```
id = (group << 16) | kind
group: 1 = 拼音族, 2 = 语言模型, 4 = 参数, 8 = 五笔族
```

`AddDictToResources` 里对 `id & 0xffff` 查跳转表（`0x103191e90`，跳表基址 `adr+16 = 0x101c3d2e4`，
每项 u16 × 4 字节），表项决定构造哪个类。已验证的对应关系：

| kind | 类 |
|---|---|
| 0 | ChineseStaticDict |
| 8 | **AssociateWbDict** |
| 14 | StaticWubiDict |
| 19 | StaticReverseWubiDict |
| 29 | ChineseStaticDictV2 |
| 45 | ChineseStaticDictV3（bwcnmacv8） |
| 86 | CompactKVLargeDict |

`swbd*.bin` 是**复合文件**：group 8 的 id 会被「concat key」拆成两个子词典
（65550 = StaticWubiDict、65555 = StaticReverseWubiDict），所以低 16 位对它们不起作用。

## 9. 枚举已加载词典（工具已可用）

`tools/ref-engine/probe_dict_kinds.cpp`：

```
ResourceMgr::Instance() → operator*() → shared_ptr<Resources> → Resources+0 → DictManager*
DictManager::GetSharedDictByKind(u16) → shared_ptr<IDict>（x8 隐式返回）
```

拿到 `IDict*` 后读 `vtable[-1]` 的 typeinfo name 就能看到具体类名。
当前配置下枚举出 **45 个**词典，其中没有 AssociateWbDict。

## 10. AssociateWbDict 的来源（未定）

- 28 个 `.bin` 逐个用 `id=0x10008` 试过，都没有产出 kind 8
- `cell_dict.*` 用 `wxime_add_cell_dict(path, 8, ...)` 试过，返回 1 但没有 kind 8

下一步：看 `DictManager::Impl::AddCellDict` 那个 `function<unique_ptr<IDict>(unsigned short)>`
的 lambda 里对 kind 的分支，确定 cell 类型到 AssociateWbDict 的映射。

## 11. 直接遍历 trie（已跑通一半）

拿到 `IDict*` 后可以走它的 Cursor 接口，这条路比静态解析二进制省事得多：

```c
// GetRootCursor() 返回 Cursor（96 字节，x8 隐式返回）
// Cursor 布局：
//   +0x00 dict 指针
//   +0x0c 当前节点 freq
//   +0x18 是否为词尾（IsLeaf）
//   +0x1c / +0x20 / +0x24 / +0x28 节点索引与累加值
//   +0x44 std::string（Apple 备用布局：短串 data 在 0，长度在第 23 字节）

bool Move(int label);      // 成功返回 true（普通返回值，无 sret）
void TryMove(int, out);    // 返回 optional<Cursor>，x8 隐式返回 —— 别用这个
uint64 Freq();             // 低 32 位是频次，bit32 是有效标志
bool IsLeaf();
```

实测 root → Move(0..11) 都能成功，读到频次 21578 / 12911 / 13442 …，
说明 DFS 可用。

**未解**：label id → 文本的映射。`MoveImpl` 里从全局 `0x10367a768` 取表，
`base + label*16` 是 `{ptr,len}`，但实测越界/乱码，说明那是个分页表而不是扁平数组，
或者 label 空间不是从 0 连续。下一步要么解分页表，要么用 `Cursor::ToSyllable()`
（返回 Cursor+0x44 的引用）配合正确的字符串布局。

## 12. Cursor 遍历（本轮进展）

已确认：

```
Cursor::Path()       -> Cursor+0x2c 的引用（未解出内容）
Cursor::ToSyllable() -> Cursor+0x44 的引用（音节路径，逗号分隔，如 a,a）
Cursor::Move(int)    -> bool，label 是**全局音节 id**，不是下标
Cursor::Freq()       -> 低 32 位频次，bit32 有效
```

label 表在全局 `0x10367a768`（两层指针：`*(void**)slot` 才是 `string_view` 数组），
元素 16 字节 `{char* ptr; size_t len}`，内容就是拼音音节表：
`a, ai, an, ang, ao, ba, bai, ...`（按字典序）。

DFS 实测输出：

```
\ta\t21578
\ta,a\t10686
\ta,a,a\t10652
```

即「音节路径 + 频次」已经能读，但 `+0x2c` 那个字符串一直是空的，
所以**中文词条本体还没拿到**。`MoveImpl` 里确实会写 `+0x2c`（`stur x9,[x19,#0x2c]`），
说明它由某种条件触发，下一步要找到触发条件。

## 13. 字符串布局与 DFS 结论（本轮）

### libc++ 备用字符串布局（Apple）

```
长串: [0]=data  [8]=size  [16]=capacity（最低位为 1 作为长串标志）
短串: [0..22]=内联数据  [23]=长度（低 7 位）
```

之前按 data@16 读，导致词条永远是空；按上面的布局读才正确。
判长串要用 `(*(u64*)(b+16) & 1)`，并且要加 size < 4096、指针范围合理 之类的校验，
否则短串会被误判成长串而崩溃。

### V3 cursor 能给什么

DFS 实测（`probe_cursor_dfs.cpp`，dict kind 45）：

```
\ta\t21578
\ta,a\t10686
\ta,ai\t3978
\ta,ba\t10245
```

即：**音节路径 + 频次**。
`Cursor::Path()`（+0x2c）在所有叶子上都是空的，说明中文词条不在 cursor 里，
而是存在值区（`LargeDictValueHuffmanCodec` 编码），需要通过 LookUp 的结果拿。

### 其他类

- kind 29（ChineseStaticDictV2）用同一套 cursor 接口没有子节点，说明 API 不同。
- kind 0（ChineseStaticDict）直接崩溃。

### 结论

「遍历 trie 导出词库」这条路走不通：trie 只存音节序列和频次，词条在另一套值编码里。
要拿词条还是得解 `LargeDictValueHuffmanCodec` + 音节 ID 映射，或者换个思路。

## 13.5 本地资产结构查看工具

`tools/wetype-assets/` 下是只读的结构查看工具（互操作/研究用，读的是用户本机已安装的微信输入法，
WowType 不带、不下载其中任何数据）：

- `scan.py`：词典目录每份文件的大小、dict_type、头部魔数
- `dump_xllm.py`：XLLM 大模型容器的配置、分词器概况和张量蓝图
- `vad.py`：VAD 资源的配置参数、CMS 维度、DNN 头部
- `wubi.py`：五笔词典容器（`swbd*.bin`）的结构统计（不输出词条）

用法、边界和已确认的格式见 `tools/wetype-assets/README.md`。

## 14. 复现指南与失败记录（收尾）

这一节给后来者：怎么从零复现这套分析，以及**哪些路走过、为什么没走通**。
失败记录比成功记录更有价值——它能省掉重复踩坑。

### 14.1 环境

- WeType 2.2.0（build 637），universal Mach-O，155MB，未 strip（25 万符号）
- macOS 14 / arm64
- `lipo`、`codesign`、`python3`、`clang++`

### 14.2 让官方引擎可被调用

1. `lipo -thin arm64` 从主二进制切出 arm64
2. 把 Mach-O 头里的 filetype 从 `MH_EXECUTE(2)` 改成 `MH_BUNDLE(8)`
3. `codesign -s - -f` 做 ad-hoc 签名
4. 造一个假的 `.app`：把产物放到 `Contents/MacOS/libwxime.dylib`，
   并软链 `Contents/Resources`、`Contents/Frameworks` 到真实安装目录
5. 设 `DYLD_FRAMEWORK_PATH` / `DYLD_LIBRARY_PATH` 指向真实 Frameworks
6. `dlopen` 之后就能 dlsym 那 49 个 `wxime_*` 函数

（具体命令见 `tools/ref-engine/README.md`，那里有可直接执行的版本。）

常见错误对照：

| 报错 | 原因 |
|---|---|
| `MH_DYLIB is missing LC_ID_DYLIB` | filetype 还是 MH_EXECUTE，改成 8 |
| 找不到 framework | 没设 `DYLD_FRAMEWORK_PATH` |
| `init_context_.logger_ != nullptr` 断言 | 配置结构体第 0 个字段给非空指针即可 |
| `wxime_config_dict` 报 “wxime not init” | 必须先 `wxime_initialize` |
| `create_session` 段错误 | 见 14.4 第 3 条 |

### 14.3 工具索引（`tools/ref-engine/`）

| 文件 | 作用 |
|---|---|
| `probe_basic.c` | 最小可运行示例：初始化 + 建会话 + 输入 + 取候选 |
| `probe_runtime_patch.c` | 运行时改内存（`mach_vm_protect` + `VM_PROT_COPY` + `sys_icache_invalidate`）绕开崩溃点 |
| `probe_dict_kinds.cpp` | 枚举 45 个已加载词典的 kind 与类型名 |
| `probe_cell_kind.cpp` / `probe_cell_types.c` | cell 词典槽位与 dict_type 的对应关系 |
| `probe_cursor_walk.cpp` | 用 `Cursor::Move/Path/ToSyllable` 走 trie |
| `probe_cursor_dfs.cpp` | 深度优先遍历 V3 词库，打印「音节序列 + 频次」 |

`probe_cursor_dfs.cpp` 与 `probe_basic.c` 都验证过能编译：

```sh
clang++ -std=c++17 -o /tmp/pcd tools/ref-engine/probe_cursor_dfs.cpp
/tmp/pcd /tmp/WeTypeFake.app/Contents/MacOS/libwxime.dylib 45 40
# 输出形如：\ta\t21578（音节序列 + 频次）
```

### 14.4 失败的尝试（按投入排序）

**1. 遍历 trie 导出词条 ❌**

V3 词库（kind 45）的 cursor 在叶子上 `Path()` 恒为空，只给 `ToSyllable()`（音节序列）和 `Freq()`。
词条本身存在值区，由 `LargeDictValueHuffmanCodec` 编码。要导库得先解这套编码 + 音节 ID 映射。详见 §11–§13。

**2. 语言模型导出 ❌**

LM 的 key 是 `absl::StrCat(context, candidate)`（无分隔符）再反转后哈希，**键不可枚举**：
知道某个上下文才能查，无法反向列出全部 n-gram。

**3. 构造 AssociateWbDict（kind 8）❌**

`create_session` 依赖它。试过两条路都没成：28 个 bundle 内 `.bin` 逐个加载并检查 `item.id == 0x10008`；
以及 `wxime_add_cell_dict(path, 8, 0)`。怀疑 `DictManager::Impl::AddCellDict` 的槽位到 dict_type 映射没解对
（cell 槽位 1→4、2→3、4→14、8→21；文件 dict_type：hf=4、sc=4、newhot=4、fi=21、ssrc=22）。
已用补丁绕过崩溃点，但会话语义不完整。

**4. kind 29 / kind 0 的 cursor ❌**

kind 29 用同一套 cursor 接口没有子节点（API 不同）；kind 0 直接崩溃。

### 14.5 结论

分析到此为止：**能调用官方引擎（可做 teacher），但导不出它的词库和语言模型**。
可行路线是继续解 `LargeDictValueHuffmanCodec`。
当前项目采用开源词库（rime-ice）+ 自建引擎，实测完整输入 top1 99.2%。

### 14.6 法律边界

WeType 的二进制与模型是腾讯专有资产，**不随本仓库分发**。
`tools/ref-engine/` 里的工具只用于在你自己的机器上分析你自己的那份安装，理解格式与对照行为，不再分发。
