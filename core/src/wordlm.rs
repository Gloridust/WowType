//! 词级二元语言模型（紧凑二进制格式，`wowtype-lmbuild` 从语料训练）。
//!
//! 和 [`crate::lm::BigramLm`] 不同，这里的分数是**相对一元的提升**：
//! `ln P(cur | prev) - ln P(cur)`。词本身有多常用已经由词库词频管了（束搜索里的 lexical），
//! 语言模型只负责「这两个词连着出现是不是比各自随便出现更常见」，不重复计一元。
//!
//! P(cur | prev) 用绝对折扣插值：`max(c - d, 0) / H(prev) + λ(prev) · P(cur)`，
//! 没见过的搭配就是 `ln λ(prev)`（≤ 0，常接各种词的 prev 罚得轻）；模型里没有的词给 0。
//!
//! 文件格式（小端）：
//!
//! ```text
//! "WTLM" u32 版本=1
//! u32 词数 n  u32 二元组数 m
//! n × { u8 字节长 + UTF-8 }        词表，0 号是 <s>
//! n × f32  ln λ(prev)
//! (n+1) × u32  每个 prev 的二元组起点
//! m × u32  cur 编号（同一 prev 内升序）
//! m × f32  分数
//! ```
//!
//! 版本标记（见 [`crate::datamark`]）：官方发布的模型词表 1 号词是 `wowtype-data: words.lm <版本> <来源>`，
//! 没有搭配、回退分 0（λ = 1）。格式版本还是 1：0.4.0 及以前的读取代码把它当成一个普通的词，
//! 输入里永远打不出这样的词，查不到它，读新文件照常；这里读到时把它认成标记、不放进词表的查找。
//! 加标记以前发布的 lm-2026.11.09 没有这个词，按字节数认（[`crate::datamark::LEGACY_OFFICIAL_LM`]）。
//! 训练完用 [`set_data_marker`] 加标记（`tools/datamark.py stamp` 是同样的做法）。

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use anyhow::{bail, Context, Result};

use crate::datamark::{self, DataMarker};
use crate::lm::LanguageModel;
use crate::mmap_store::{Arr, Blob};

pub const MAGIC: &[u8; 4] = b"WTLM";
pub const VERSION: u32 = 1;
/// 零拷贝只读 mmap 格式（8 字节对齐 + 预计算 slots 哈希表 + 校验和），供移动端与桌面快速冷启动使用。
pub const VERSION_V2: u32 = 2;
const V2_HEADER_LEN: usize = 88;
pub const BOS: &str = "<s>";

/// 模型里没有的词，回退分最低给到这里（自然对数）。
/// 实测（rime-ice + words.lm）：不设下限时中低频词 top1 82.5%、整句 84.8%，−1.5 时 87.8%、86.2%；
/// 再高（−0.5）中低频 88.8%，但整句回落到 84.8%、简拼也降。设成 0 以前出过「分崩离兮」。
pub const OOV_FLOOR: f64 = -1.5;
const EMPTY_SLOT: u32 = 0;

pub struct WordLm {
    /// 词 -> 编号的开放寻址表：存「编号 + 1」，0 是空位。和词本身分开放，
    /// 束搜索每次查词不用为 String 分配内存、算 SipHash（#227）
    slots: Arr<u32>,
    /// 词表的字连成一整块，第 i 个词是 `word_bytes[word_end[i-1]..word_end[i]]`（#233：几十万个
    /// String 各一次堆分配，比字本身多占好几倍）
    word_bytes: Arr<u8>,
    word_end: Arr<u32>,
    backoff: Arr<f32>,
    starts: Arr<u32>,
    curs: Arr<u32>,
    scores: Arr<f32>,
    marker: Option<DataMarker>,
    /// 保活只读映射内存：必须声明在所有 `Arr` 字段之后，确保先释放切片再 munmap。
    _blob: Option<Arc<Blob>>,
}

impl WordLm {
    /// 从文件读：自动识别 WTLM v2（零拷贝只读 mmap）与 v1（流式读入，向后兼容）。
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        let mut file = std::fs::File::open(path).with_context(|| format!("读取 {}", path.display()))?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head)
            .with_context(|| format!("读取 {} 文件头", path.display()))?;
        if &head[..4] != MAGIC {
            bail!("解析 {}: 不是 WowType 词级语言模型", path.display());
        }
        let version = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        if version == VERSION_V2 {
            drop(file);
            return Self::open_mapped(path).with_context(|| format!("映射 {}", path.display()));
        }
        drop(file);
        let file = std::fs::File::open(path).with_context(|| format!("读取 {}", path.display()))?;
        let mut reader = std::io::BufReader::with_capacity(1 << 16, file);
        Self::parse(&mut reader).with_context(|| format!("解析 {}", path.display()))
    }

    /// 以只读 mmap 方式打开 WTLM v2 文件（Unix 零堆内存占用）。
    pub fn open_mapped<P: AsRef<Path>>(path: P) -> Result<Self> {
        let blob = Arc::new(Blob::open(path.as_ref())?);
        Self::from_v2_blob(blob)
    }

    pub fn from_bytes(mut data: &[u8]) -> Result<Self> {
        if data.len() >= 8 && &data[..4] == MAGIC {
            let version = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
            if version == VERSION_V2 {
                let blob = Arc::new(Blob::from_bytes(data));
                return Self::from_v2_blob(blob);
            }
        }
        Self::parse(&mut data)
    }

    fn from_v2_blob(blob: Arc<Blob>) -> Result<Self> {
        let b = blob.bytes();
        if b.len() < V2_HEADER_LEN {
            bail!("WTLM v2 文件截断");
        }
        if &b[..4] != MAGIC {
            bail!("不是 WowType 词级语言模型");
        }
        let u32_at = |off: usize| -> u32 {
            u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
        };
        let u64_at = |off: usize| -> u64 {
            u64::from_le_bytes([
                b[off],
                b[off + 1],
                b[off + 2],
                b[off + 3],
                b[off + 4],
                b[off + 5],
                b[off + 6],
                b[off + 7],
            ])
        };
        let version = u32_at(4);
        if version != VERSION_V2 {
            bail!("期望 WTLM v2，实际版本 {version}");
        }
        let n = u32_at(8) as usize;
        let m = u32_at(12) as usize;
        let slot_count = u32_at(16) as usize;
        let word_bytes_len = u32_at(20) as usize;
        let expected_sum = u64_at(24);
        if hash_bytes(&b[32..]) != expected_sum {
            bail!("WTLM v2 校验和不匹配");
        }
        if slot_count < 2 || !slot_count.is_power_of_two() {
            bail!("WTLM v2 哈希槽数量非法");
        }
        let off_slots = usize::try_from(u64_at(32)).context("偏移溢出")?;
        let off_word_bytes = usize::try_from(u64_at(40)).context("偏移溢出")?;
        let off_word_end = usize::try_from(u64_at(48)).context("偏移溢出")?;
        let off_backoff = usize::try_from(u64_at(56)).context("偏移溢出")?;
        let off_starts = usize::try_from(u64_at(64)).context("偏移溢出")?;
        let off_curs = usize::try_from(u64_at(72)).context("偏移溢出")?;
        let off_scores = usize::try_from(u64_at(80)).context("偏移溢出")?;

        let slots: Arr<u32> = blob.section(off_slots, slot_count).context("slots 节越界或未对齐")?;
        let word_bytes: Arr<u8> = blob
            .section(off_word_bytes, word_bytes_len)
            .context("word_bytes 节越界")?;
        let word_end: Arr<u32> = blob.section(off_word_end, n).context("word_end 节越界或未对齐")?;
        let backoff: Arr<f32> = blob.section(off_backoff, n).context("backoff 节越界或未对齐")?;
        let starts: Arr<u32> = blob
            .section(off_starts, n.checked_add(1).context("词数溢出")?)
            .context("starts 节越界或未对齐")?;
        let curs: Arr<u32> = blob.section(off_curs, m).context("curs 节越界或未对齐")?;
        let scores: Arr<f32> = blob.section(off_scores, m).context("scores 节越界或未对齐")?;

        // 结构完整性校验：防止损坏文件导致查询越界或探测死循环
        if n > 0 {
            if word_end[n - 1] as usize != word_bytes_len {
                bail!("WTLM v2 词表偏移末尾不匹配");
            }
            if word_end.windows(2).any(|w| w[0] > w[1]) {
                bail!("WTLM v2 词表偏移非单调");
            }
        }
        let mut has_empty = false;
        for &s in slots.iter() {
            if s == EMPTY_SLOT {
                has_empty = true;
            } else if (s - 1) as usize >= n {
                bail!("WTLM v2 哈希槽编号越界");
            }
        }
        if !has_empty {
            bail!("WTLM v2 哈希表缺少空槽");
        }
        if starts.last().copied() != Some(m as u32) || starts.windows(2).any(|w| w[0] > w[1]) {
            bail!("WTLM v2 二元组索引损坏");
        }
        if curs.iter().any(|&c| c as usize >= n) {
            bail!("WTLM v2 二元组词编号越界");
        }
        let marker = if n > 1 {
            let s = word_end[0] as usize;
            let e = word_end[1] as usize;
            std::str::from_utf8(&word_bytes[s..e])
                .ok()
                .filter(|w| w.starts_with(datamark::KEY))
                .and_then(DataMarker::parse)
        } else {
            None
        };
        Ok(Self {
            slots,
            word_bytes,
            word_end,
            backoff,
            starts,
            curs,
            scores,
            marker,
            _blob: Some(blob),
        })
    }

    /// 导出为 WTLM v2（8 字节对齐，可直接零拷贝 mmap）。
    pub fn to_v2_bytes(&self) -> Vec<u8> {
        let n = self.word_end.len();
        let m = self.curs.len();
        let slot_count = self.slots.len();
        let word_bytes_len = self.word_bytes.len();

        let align8 = |v: usize| (v + 7) & !7;
        let off_slots = align8(V2_HEADER_LEN);
        let off_word_bytes = align8(off_slots + slot_count * 4);
        let off_word_end = align8(off_word_bytes + word_bytes_len);
        let off_backoff = align8(off_word_end + n * 4);
        let off_starts = align8(off_backoff + n * 4);
        let off_curs = align8(off_starts + (n + 1) * 4);
        let off_scores = align8(off_curs + m * 4);
        let total = align8(off_scores + m * 4);

        let mut out = vec![0u8; total];
        out[..4].copy_from_slice(MAGIC);
        out[4..8].copy_from_slice(&VERSION_V2.to_le_bytes());
        out[8..12].copy_from_slice(&(n as u32).to_le_bytes());
        out[12..16].copy_from_slice(&(m as u32).to_le_bytes());
        out[16..20].copy_from_slice(&(slot_count as u32).to_le_bytes());
        out[20..24].copy_from_slice(&(word_bytes_len as u32).to_le_bytes());
        out[32..40].copy_from_slice(&(off_slots as u64).to_le_bytes());
        out[40..48].copy_from_slice(&(off_word_bytes as u64).to_le_bytes());
        out[48..56].copy_from_slice(&(off_word_end as u64).to_le_bytes());
        out[56..64].copy_from_slice(&(off_backoff as u64).to_le_bytes());
        out[64..72].copy_from_slice(&(off_starts as u64).to_le_bytes());
        out[72..80].copy_from_slice(&(off_curs as u64).to_le_bytes());
        out[80..88].copy_from_slice(&(off_scores as u64).to_le_bytes());

        let write_u32s = |dst: &mut [u8], src: &[u32]| {
            for (chunk, &v) in dst.chunks_exact_mut(4).zip(src.iter()) {
                chunk.copy_from_slice(&v.to_le_bytes());
            }
        };
        let write_f32s = |dst: &mut [u8], src: &[f32]| {
            for (chunk, &v) in dst.chunks_exact_mut(4).zip(src.iter()) {
                chunk.copy_from_slice(&v.to_le_bytes());
            }
        };
        write_u32s(&mut out[off_slots..off_slots + slot_count * 4], &self.slots);
        out[off_word_bytes..off_word_bytes + word_bytes_len].copy_from_slice(&self.word_bytes);
        write_u32s(&mut out[off_word_end..off_word_end + n * 4], &self.word_end);
        write_f32s(&mut out[off_backoff..off_backoff + n * 4], &self.backoff);
        write_u32s(&mut out[off_starts..off_starts + (n + 1) * 4], &self.starts);
        write_u32s(&mut out[off_curs..off_curs + m * 4], &self.curs);
        write_f32s(&mut out[off_scores..off_scores + m * 4], &self.scores);

        let checksum = hash_bytes(&out[32..]);
        out[24..32].copy_from_slice(&checksum.to_le_bytes());
        out
    }

    /// 当前模型占用的堆内存字节数（只读 mmap 模式下为 0）。
    pub fn heap_bytes(&self) -> usize {
        self.slots.heap_bytes()
            + self.word_bytes.heap_bytes()
            + self.word_end.heap_bytes()
            + self.backoff.heap_bytes()
            + self.starts.heap_bytes()
            + self.curs.heap_bytes()
            + self.scores.heap_bytes()
    }

    /// 是否通过操作系统 `mmap` 只读映射加载。
    pub fn is_mapped(&self) -> bool {
        self._blob.as_ref().is_some_and(|b| b.is_mapped())
    }

    fn parse(r: &mut impl std::io::Read) -> Result<Self> {
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic).context("文件截断")?;
        if &magic != MAGIC {
            bail!("不是 WowType 词级语言模型");
        }
        let version = read_u32(r)?;
        if version != VERSION {
            bail!("版本 {version} 不认识");
        }
        let n = read_u32(r)? as usize;
        let m = read_u32(r)? as usize;
        let mut word_bytes = Vec::new();
        let mut word_end = Vec::with_capacity(n.min(1 << 20));
        let mut marker = None;
        for i in 0..n {
            let mut len = [0u8; 1];
            r.read_exact(&mut len).context("文件截断")?;
            let start = word_bytes.len();
            word_bytes.resize(start + usize::from(len[0]), 0);
            r.read_exact(&mut word_bytes[start..]).context("文件截断")?;
            let w = std::str::from_utf8(&word_bytes[start..]).context("词表不是 UTF-8")?;
            if i == 1 && w.starts_with(datamark::KEY) {
                // 版本标记：不当词查（下面建查找表时跳过它）
                marker = DataMarker::parse(w);
            }
            word_end.push(u32::try_from(word_bytes.len()).context("词表太大")?);
        }
        word_bytes.shrink_to_fit();
        let word_at = |i: usize| {
            let start = if i == 0 { 0 } else { word_end[i - 1] as usize };
            &word_bytes[start..word_end[i] as usize]
        };
        let mut slot_count = 1usize;
        while slot_count < n.saturating_mul(2).max(2) {
            slot_count = slot_count.checked_mul(2).context("词表太大")?;
        }
        let mut slots = vec![EMPTY_SLOT; slot_count];
        for id in 0..n {
            let word = word_at(id);
            // 版本标记留在词表里（搭配的编号不变），但不进查找表
            if id == 1 && word.starts_with(datamark::KEY.as_bytes()) {
                continue;
            }
            let mut slot = hash_bytes(word) as usize & (slot_count - 1);
            loop {
                let stored = slots[slot];
                // 空位放下；同一个词出现两次时用后面的编号（和原来 HashMap::insert 一样）
                if stored == EMPTY_SLOT || word_at(stored as usize - 1) == word {
                    slots[slot] = id as u32 + 1;
                    break;
                }
                slot = (slot + 1) & (slot_count - 1);
            }
        }
        let backoff = read_f32s(r, n)?;
        let starts = read_u32s(r, n + 1)?;
        let curs = read_u32s(r, m)?;
        let scores = read_f32s(r, m)?;
        if starts.last().copied() != Some(m as u32) || starts.windows(2).any(|w| w[0] > w[1]) {
            bail!("二元组索引坏了");
        }
        let mut rest = Vec::new();
        r.read_to_end(&mut rest)?;
        if !rest.is_empty() {
            bail!("文件末尾多了 {} 字节", rest.len());
        }
        Ok(Self {
            slots: Arr::Owned(slots),
            word_bytes: Arr::Owned(word_bytes),
            word_end: Arr::Owned(word_end),
            backoff: Arr::Owned(backoff),
            starts: Arr::Owned(starts),
            curs: Arr::Owned(curs),
            scores: Arr::Owned(scores),
            marker,
            _blob: None,
        })
    }

    /// 第 i 个词的字。
    fn word_bytes(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.word_end[i - 1] as usize };
        &self.word_bytes[start..self.word_end[i] as usize]
    }

    /// 词表里的版本标记（官方发布的模型才有；加标记以前的 lm-2026.11.09 没有）。
    pub fn data_marker(&self) -> Option<&DataMarker> {
        self.marker.as_ref()
    }

    pub fn words(&self) -> usize {
        self.word_end.len()
    }

    pub fn bigrams(&self) -> usize {
        self.curs.len()
    }

    fn pair(&self, prev: u32, cur: u32) -> Option<f32> {
        let (a, b) = (
            self.starts[prev as usize] as usize,
            self.starts[prev as usize + 1] as usize,
        );
        let row = &self.curs[a..b];
        row.binary_search(&cur).ok().map(|i| self.scores[a + i])
    }

    fn id(&self, word: &str) -> Option<u32> {
        let mask = self.slots.len() - 1;
        let mut slot = hash_word(word) as usize & mask;
        loop {
            let stored = self.slots[slot];
            if stored == EMPTY_SLOT {
                return None;
            }
            let id = stored - 1;
            if self.word_bytes(id as usize) == word.as_bytes() {
                return Some(id);
            }
            slot = (slot + 1) & mask;
        }
    }
}

fn hash_word(word: &str) -> u64 {
    hash_bytes(word.as_bytes())
}

fn hash_bytes(word: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in word {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

impl LanguageModel for WordLm {
    fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
        // 前一个词不在模型里：没有可用的信息，给 0
        let Some(p) = self.id(prev.unwrap_or(BOS)) else {
            return 0.0;
        };
        // 当前词不在模型里（语料里太少见、被裁掉了）：按「没见过的搭配」给回退分（≤ 0），
        // 和模型认识、但没跟 prev 搭配过的词一样。以前给 0，比回退分高，
        // 结果模型不认识的冷僻词、错字词反而比常用词分高：
        // fenbenglixi 首选成了「分崩离兮」，pingwenguodu 成了「平稳过度」。
        // 不再额外罚分：实测再罚会把这类词所在的整句挤出前几名（日常句 90.6% -> 87.7%）。
        // 回退分再设个下限 OOV_FLOOR：句首的回退分低到 −4.2，热词表里补的新词（大模型、黑神话、
        // 永远的神）都不在模型里，30000 的词频实际只顶 450 用。
        let Some(c) = self.id(cur) else {
            return (self.backoff[p as usize] as f64).max(OOV_FLOOR);
        };
        match self.pair(p, c) {
            Some(s) => s as f64,
            None => self.backoff[p as usize] as f64,
        }
    }

    fn score_matrix(&self, previous: &[Option<&str>], words: &[Option<&str>], scores: &mut [f64]) {
        if words.is_empty() {
            return;
        }
        // 每个后续词只解析一次编号，所有前词行复用。
        let ids: Vec<_> = words.iter().map(|word| word.map(|word| self.id(word))).collect();
        for (&prev, row) in previous.iter().zip(scores.chunks_exact_mut(words.len())) {
            let Some(p) = self.id(prev.unwrap_or(BOS)) else {
                row.fill(0.0);
                continue;
            };
            let backoff = self.backoff[p as usize] as f64;
            for (&id, score) in ids.iter().zip(row) {
                *score = match id {
                    Some(Some(c)) => self.pair(p, c).map_or(backoff, f64::from),
                    Some(None) => backoff.max(OOV_FLOOR),
                    None => 0.0,
                };
            }
        }
    }

    fn knows_word(&self, word: &str) -> Option<bool> {
        Some(self.id(word).is_some())
    }

    fn unseen_score(&self, prev: &str) -> Option<f64> {
        self.id(prev).map(|p| f64::from(self.backoff[p as usize]))
    }

    fn has_bigram(&self, prev: &str, cur: &str) -> bool {
        match (self.id(prev), self.id(cur)) {
            (Some(p), Some(c)) => self.pair(p, c).is_some(),
            _ => false,
        }
    }

    fn top_next(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        let Some(p) = self.id(prev) else {
            return Vec::new();
        };
        let (a, b) = (
            self.starts[p as usize] as usize,
            self.starts[p as usize + 1] as usize,
        );
        let mut items: Vec<(String, f64)> = (a..b)
            .map(|i| {
                (
                    // 载入时每个词都检查过是合法 UTF-8
                    String::from_utf8_lossy(self.word_bytes(self.curs[i] as usize)).into_owned(),
                    self.scores[i] as f64,
                )
            })
            .collect();
        items.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
        items.truncate(limit);
        items
    }
}

fn read_u32(r: &mut impl std::io::Read) -> Result<u32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf).context("文件截断")?;
    Ok(u32::from_le_bytes(buf))
}

/// 读 n 个小端的 4 字节数，一小块一小块地转好放进最后的数组，不经过整份字节的副本。
fn read_words<T>(
    r: &mut impl std::io::Read,
    n: usize,
    conv: impl Fn([u8; 4]) -> T,
) -> Result<Vec<T>> {
    // 流的长度没法先知道：一次最多先开 1M 个，截断的文件不会因为头里写了个大数就先要几 GB
    let mut out = Vec::with_capacity(n.min(1 << 20));
    let mut chunk = [0u8; 1 << 14];
    let mut left = n;
    while left > 0 {
        let take = left.min(chunk.len() / 4);
        r.read_exact(&mut chunk[..take * 4]).context("文件截断")?;
        out.extend(
            chunk[..take * 4]
                .chunks_exact(4)
                .map(|c| conv([c[0], c[1], c[2], c[3]])),
        );
        left -= take;
    }
    Ok(out)
}

fn read_u32s(r: &mut impl std::io::Read, n: usize) -> Result<Vec<u32>> {
    read_words(r, n, u32::from_le_bytes)
}

fn read_f32s(r: &mut impl std::io::Read, n: usize) -> Result<Vec<f32>> {
    read_words(r, n, f32::from_le_bytes)
}

struct Reader<'a> {
    d: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self.d.get(self.at..self.at + n).context("文件截断")?;
        self.at += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u32s(&mut self, n: usize) -> Result<Vec<u32>> {
        let b = self.take(n * 4)?;
        Ok(b.chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }
}

/// 给模型文件加上（或换掉）版本标记：词表 1 号插入标记，原来 1 号及以后的词编号加一；
/// 已经有标记时只换掉那个词。格式版本不变，0.4.0 的读取代码照样能读。
pub fn set_data_marker(data: &[u8], marker: &DataMarker) -> Result<Vec<u8>> {
    let body = marker.body();
    if body.len() > 255 {
        bail!("标记太长（{} 字节，最多 255）", body.len());
    }
    let mut r = Reader { d: data, at: 0 };
    if r.take(4)? != MAGIC {
        bail!("不是 WowType 词级语言模型");
    }
    let version = r.u32()?;
    if version != VERSION {
        bail!("版本 {version} 不认识");
    }
    let n = r.u32()? as usize;
    let m = r.u32()? as usize;
    if n == 0 {
        bail!("词表是空的（没有 <s>）");
    }
    let mut words = Vec::with_capacity(n);
    for _ in 0..n {
        let len = r.take(1)?[0] as usize;
        words.push(r.take(len)?);
    }
    let backoff = r.take(n * 4)?;
    let starts = r.u32s(n + 1)?;
    let curs = r.u32s(m)?;
    let scores = r.take(m * 4)?;
    if r.at != data.len() {
        bail!("文件末尾多了 {} 字节", data.len() - r.at);
    }
    let has = n > 1 && words[1].starts_with(datamark::KEY.as_bytes());

    let mut out = Vec::with_capacity(data.len() + body.len() + 16);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&((n + usize::from(!has)) as u32).to_le_bytes());
    out.extend_from_slice(&(m as u32).to_le_bytes());
    for (i, w) in words.iter().enumerate() {
        if i == 1 && has {
            continue;
        }
        out.push(w.len() as u8);
        out.extend_from_slice(w);
        if i == 0 {
            out.push(body.len() as u8);
            out.extend_from_slice(body.as_bytes());
        }
    }
    out.extend_from_slice(&backoff[..4]);
    if !has {
        out.extend_from_slice(&0f32.to_le_bytes());
    }
    out.extend_from_slice(&backoff[4..]);
    for (i, s) in starts.iter().enumerate() {
        out.extend_from_slice(&s.to_le_bytes());
        if i == 1 && !has {
            out.extend_from_slice(&s.to_le_bytes()); // 标记那一行是空的
        }
    }
    for &c in &curs {
        let c = if has || c == 0 { c } else { c + 1 };
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(scores);
    Ok(out)
}

/// 训练用：一元、二元计数 -> 模型文件。
pub struct Counts {
    /// 词表（0 号是 `<s>`）。
    pub words: Vec<String>,
    /// 每个词出现的次数（`<s>` 是句子数）。
    pub unigram: Vec<u64>,
    /// 每个词后面接了多少次别的词（含没进 `bigram` 的搭配），用来算折扣后剩下的概率。
    pub history: Vec<u64>,
    /// (prev << 32 | cur, 次数)。可以只给次数够 `min_count` 的。
    pub bigram: Vec<(u64, u32)>,
}

/// 训练参数。
#[derive(Clone, Copy, Debug)]
pub struct BuildConfig {
    /// 至少出现几次的搭配才存。
    pub min_count: u32,
    /// 最多存多少个搭配（按次数从多到少取）。
    pub max_bigrams: usize,
    /// 绝对折扣。
    pub discount: f64,
    /// 分数上限（自然对数），免得罕见词对把分数拉得太高。
    pub max_score: f64,
    /// 不在任何搭配里的词，至少出现几次才进词表。
    pub min_unigram: u64,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            min_count: 3,
            max_bigrams: 4_000_000,
            discount: 0.75,
            max_score: 6.0,
            min_unigram: 20,
        }
    }
}

/// 把计数写成模型文件，返回 (词数, 二元组数)。
pub fn build(counts: &Counts, config: BuildConfig) -> Result<(Vec<u8>, usize, usize)> {
    let n_all = counts.words.len();
    let history = &counts.history;
    let mut kept: Vec<(u64, u32)> = counts
        .bigram
        .iter()
        .filter(|e| e.1 >= config.min_count)
        .copied()
        .collect();
    if kept.len() > config.max_bigrams {
        kept.select_nth_unstable_by(config.max_bigrams, |a, b| b.1.cmp(&a.1));
        kept.truncate(config.max_bigrams);
    }
    // 只留在搭配里出现过、或者自己够常见的词，重新编号（<s> 永远是 0）
    let mut in_pair = vec![false; n_all];
    for &(key, _) in &kept {
        in_pair[(key >> 32) as usize] = true;
        in_pair[(key & 0xffff_ffff) as usize] = true;
    }
    let mut remap = vec![u32::MAX; n_all];
    let mut words = Vec::new();
    for (i, w) in counts.words.iter().enumerate() {
        if i == 0 || in_pair[i] || counts.unigram[i] >= config.min_unigram.max(1) {
            if w.len() > 255 {
                continue;
            }
            remap[i] = words.len() as u32;
            words.push(i);
        }
    }
    let total: f64 = counts.unigram.iter().skip(1).sum::<u64>() as f64;
    if total <= 0.0 {
        bail!("语料里没有一个词");
    }
    let vocab = words.len() as f64;
    let p_uni = |i: usize| (counts.unigram[i] as f64 + 0.5) / (total + 0.5 * vocab);

    let mut rows: Vec<Vec<(u32, f32)>> = vec![Vec::new(); words.len()];
    let mut mass = vec![0.0f64; n_all];
    for &(key, c) in &kept {
        let (p, q) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
        if remap[p] == u32::MAX || remap[q] == u32::MAX {
            continue;
        }
        mass[p] += (c as f64 - config.discount).max(0.0);
    }
    let lambda: Vec<f64> = (0..n_all)
        .map(|p| {
            if history[p] == 0 {
                1.0
            } else {
                (1.0 - mass[p] / history[p] as f64).clamp(1e-6, 1.0)
            }
        })
        .collect();
    for &(key, c) in &kept {
        let (p, q) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
        if remap[p] == u32::MAX || remap[q] == u32::MAX {
            continue;
        }
        let pu = p_uni(q);
        let prob = (c as f64 - config.discount).max(0.0) / history[p] as f64 + lambda[p] * pu;
        let score = (prob / pu).ln().min(config.max_score);
        rows[remap[p] as usize].push((remap[q], score as f32));
    }
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(words.len() as u32).to_le_bytes());
    let m: usize = rows.iter().map(Vec::len).sum();
    out.extend_from_slice(&(m as u32).to_le_bytes());
    for &i in &words {
        let w = counts.words[i].as_bytes();
        out.push(w.len() as u8);
        out.extend_from_slice(w);
    }
    for &i in &words {
        out.extend_from_slice(&(lambda[i].ln() as f32).to_le_bytes());
    }
    let mut start = 0u32;
    out.extend_from_slice(&start.to_le_bytes());
    for row in rows.iter_mut() {
        row.sort_by_key(|e| e.0);
        start += row.len() as u32;
        out.extend_from_slice(&start.to_le_bytes());
    }
    for row in &rows {
        for &(c, _) in row {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    for row in &rows {
        for &(_, s) in row {
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    Ok((out, words.len(), m))
}

/// 直接构建 WTLM v2（零拷贝只读 mmap 格式），返回 (字节, 词数, 二元组数)。
pub fn build_v2(counts: &Counts, config: BuildConfig) -> Result<(Vec<u8>, usize, usize)> {
    let (v1, n, m) = build(counts, config)?;
    let lm = WordLm::from_bytes(&v1)?;
    Ok((lm.to_v2_bytes(), n, m))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_scores() {
        let words: Vec<String> = ["<s>", "我们", "明天", "见", "面"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let bigram = vec![
            (key(0, 1), 10),
            (key(1, 2), 8),
            (key(2, 3), 6),
            (key(2, 4), 1), // 少于 min_count，裁掉
        ];
        let counts = Counts {
            words,
            unigram: vec![10, 10, 9, 6, 50],
            history: vec![10, 8, 7, 0, 0],
            bigram,
        };
        let (bytes, n, m) = build(&counts, BuildConfig::default()).unwrap();
        assert_eq!((n, m), (5, 3));
        let lm = WordLm::from_bytes(&bytes).unwrap();
        assert!(lm.has_bigram("我们", "明天"));
        // 没见过的搭配都是这个分
        let unseen = lm.unseen_score("我们").unwrap();
        assert!(unseen < 0.0);
        assert_eq!(lm.score(Some("我们"), "面"), unseen);
        assert!(lm.score(Some("我们"), "明天") > unseen);
        assert_eq!(lm.unseen_score("他们"), None, "词表里没有");
        assert!(!lm.has_bigram("明天", "面"));
        // 见过的搭配比没见过的好；没见过的 ≤ 0
        assert!(lm.score(Some("明天"), "见") > 0.0);
        assert!(lm.score(Some("明天"), "面") <= 0.0);
        assert!(lm.score(None, "我们") > 0.0);
        assert_eq!(lm.score(Some("不认识"), "见"), 0.0);
        // 不认识的词和「认识但没搭配过」的词同分，不会比常用词高
        assert_eq!(
            lm.score(Some("明天"), "不认识"),
            lm.score(Some("明天"), "面")
        );
        assert_eq!(lm.top_next("明天", 1)[0].0, "见");

        let previous = [None, Some("不认识"), Some("明天")];
        let words = [Some("我们"), Some("见"), Some("面"), Some("不认识"), None];
        let mut scores = [0.0; 15];
        lm.score_matrix(&previous, &words, &mut scores);
        for (&prev, row) in previous.iter().zip(scores.chunks_exact(words.len())) {
            for (&word, &score) in words.iter().zip(row) {
                let scalar = word.map_or(0.0, |word| lm.score(prev, word));
                assert_eq!(score.to_bits(), scalar.to_bits(), "{prev:?} {word:?}");
            }
        }
    }

    #[test]
    fn v2_mmap_round_trip_and_checksum() {
        let words: Vec<String> = ["<s>", "我们", "明天", "见", "面"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let counts = Counts {
            words,
            unigram: vec![10, 10, 9, 6, 50],
            history: vec![10, 8, 7, 0, 0],
            bigram: vec![(key(0, 1), 10), (key(1, 2), 8), (key(2, 3), 6)],
        };
        let (v1_bytes, n1, m1) = build(&counts, BuildConfig::default()).unwrap();
        let (v2_bytes, n2, m2) = build_v2(&counts, BuildConfig::default()).unwrap();
        assert_eq!((n1, m1), (n2, m2));

        let lm1 = WordLm::from_bytes(&v1_bytes).unwrap();
        let lm2 = WordLm::from_bytes(&v2_bytes).unwrap();
        assert_eq!(lm2.heap_bytes(), 0);
        for (prev, cur) in [
            (None, "我们"),
            (Some("我们"), "明天"),
            (Some("明天"), "见"),
            (Some("明天"), "面"),
            (Some("明天"), "不认识"),
        ] {
            assert_eq!(lm1.score(prev, cur), lm2.score(prev, cur));
        }
        assert_eq!(lm1.top_next("明天", 5), lm2.top_next("明天", 5));

        // 篡改一个字节后校验和必须拒绝
        let mut damaged = v2_bytes.clone();
        let last = damaged.len() - 1;
        damaged[last] ^= 0xff;
        assert!(WordLm::from_bytes(&damaged).is_err());
    }

    /// 加了标记的模型分数一样；标记能读出来、能换；文件开头就能认出标记。
    #[test]
    fn data_marker_round_trip() {
        let words: Vec<String> = ["<s>", "我们", "明天", "见", "面"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let counts = Counts {
            words,
            unigram: vec![10, 10, 9, 6, 50],
            history: vec![10, 8, 7, 0, 0],
            bigram: vec![(key(0, 1), 10), (key(1, 2), 8), (key(2, 3), 6), (key(2, 1), 3)],
        };
        let (bytes, _, _) = build(&counts, BuildConfig::default()).unwrap();
        let plain = WordLm::from_bytes(&bytes).unwrap();
        assert!(plain.data_marker().is_none());
        assert!(datamark::scan(&bytes).is_none());

        let marker = DataMarker::new("words.lm", "2026.11.20.0", "lm-2026.11.20 测试").unwrap();
        let marked = set_data_marker(&bytes, &marker).unwrap();
        let lm = WordLm::from_bytes(&marked).unwrap();
        assert_eq!(lm.data_marker(), Some(&marker));
        assert_eq!(datamark::scan(&marked).as_ref(), Some(&marker));
        assert_eq!(lm.words(), plain.words() + 1);
        assert_eq!(lm.bigrams(), plain.bigrams());
        let probes = [
            (None, "我们"),
            (Some("我们"), "明天"),
            (Some("明天"), "见"),
            (Some("明天"), "我们"),
            (Some("明天"), "面"),
            (Some("见"), "面"),
            (Some("明天"), "不认识"),
            (Some("不认识"), "见"),
        ];
        for (prev, cur) in probes {
            assert_eq!(lm.score(prev, cur), plain.score(prev, cur), "{prev:?} {cur}");
        }
        assert_eq!(lm.top_next("明天", 5), plain.top_next("明天", 5));
        assert_eq!(lm.top_next("<s>", 5), plain.top_next("<s>", 5));
        assert_eq!(lm.knows_word(&marker.body()), Some(false));

        // 换标记：词数不变
        let newer = DataMarker::new("words.lm", "2026.12.01.0", "").unwrap();
        let again = set_data_marker(&marked, &newer).unwrap();
        let lm2 = WordLm::from_bytes(&again).unwrap();
        assert_eq!(lm2.data_marker(), Some(&newer));
        assert_eq!(lm2.words(), lm.words());
        assert_eq!(lm2.score(Some("明天"), "见"), plain.score(Some("明天"), "见"));
        // 坏文件、多出来的字节：报错，不乱写
        assert!(set_data_marker(&bytes[..bytes.len() - 1], &marker).is_err());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(set_data_marker(&longer, &marker).is_err());
    }
}
