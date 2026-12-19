//! 双拼形码辅助码表与筛选条件。
//!
//! 数据来自万象拼音 PRO 的 `zi.pro.dict.yaml`，由 `tools/make-aux.py` 生成到
//! `core/data/aux.tsv` 并编进二进制。每个汉字对应唯一两位小写字母辅码。

use anyhow::{bail, Result};
use std::collections::HashSet;
use std::sync::OnceLock;

use crate::lexicon::{LexEntry, Lexicon};
use crate::syllable::{SyllableId, SyllableQuery};

/// 一位或两位辅码约束；空约束表示不加辅码。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct AuxFilter {
    bytes: [u8; 2],
    len: u8,
}

impl AuxFilter {
    /// 无约束。
    pub const NONE: Self = Self {
        bytes: [0, 0],
        len: 0,
    };

    /// 解析 1～2 位小写 `a-z`；其他（空串、大写、超长、非字母）返回 `None`。
    pub fn parse(s: &str) -> Option<Self> {
        let raw = s.as_bytes();
        if raw.is_empty() || raw.len() > 2 || !raw.iter().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let mut bytes = [0u8; 2];
        bytes[..raw.len()].copy_from_slice(raw);
        Some(Self {
            bytes,
            len: raw.len() as u8,
        })
    }

    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    /// 两位完整辅码是否以本约束为前缀；空约束匹配任何码。
    pub fn matches(self, code: [u8; 2]) -> bool {
        let n = self.len as usize;
        self.bytes[..n] == code[..n]
    }

    pub fn len(self) -> u8 {
        self.len
    }

    /// 测试/调试用。
    pub fn bytes(self) -> [u8; 2] {
        self.bytes
    }

    /// 本约束是否以 `other` 为前缀。
    pub fn starts_with(self, other: AuxFilter) -> bool {
        let n = other.len as usize;
        n <= self.len as usize && self.bytes[..n] == other.bytes[..n]
    }
}

/// 汉字到两位辅码的只读表，条目按码位排序以支持二分查找。
#[derive(Debug, Clone)]
pub struct AuxTable {
    entries: Vec<(char, [u8; 2])>,
}

impl AuxTable {
    /// 从 TSV 解析：空行与 `#` 注释跳过，每行 `字<TAB>两位小写字母`。
    /// 畸形行或同一字码冲突报错。
    pub fn from_tsv_str(text: &str) -> Result<Self> {
        let mut entries = Vec::new();
        for (line_no, raw) in text.lines().enumerate() {
            let line = raw.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let (Some(ch_col), Some(code_col), None) = (cols.next(), cols.next(), cols.next())
            else {
                bail!("第 {} 行应为两列：字<TAB>两位辅码", line_no + 1);
            };
            let mut chars = ch_col.chars();
            let ch = match (chars.next(), chars.next()) {
                (Some(ch), None) => ch,
                _ => bail!("第 {} 行第一列应为单个字", line_no + 1),
            };
            let code = code_col.as_bytes();
            if code.len() != 2 || !code.iter().all(|b| b.is_ascii_lowercase()) {
                bail!("第 {} 行辅码应为两位小写字母：{}", line_no + 1, code_col);
            }
            entries.push((ch, [code[0], code[1]]));
        }
        entries.sort_unstable_by_key(|(ch, _)| *ch);
        let mut unique: Vec<(char, [u8; 2])> = Vec::with_capacity(entries.len());
        for (ch, code) in entries {
            if let Some(&(prev, prev_code)) = unique.last() {
                if prev == ch {
                    if prev_code != code {
                        bail!("字 {} 的辅码冲突", ch);
                    }
                    continue;
                }
            }
            unique.push((ch, code));
        }
        Ok(Self { entries: unique })
    }

    /// 内置万象辅码表（`core/data/aux.tsv`）。
    pub fn builtin() -> &'static AuxTable {
        static TABLE: OnceLock<AuxTable> = OnceLock::new();
        TABLE.get_or_init(|| {
            AuxTable::from_tsv_str(include_str!("../data/aux.tsv"))
                .expect("内置辅码表 core/data/aux.tsv 解析失败")
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn code(&self, ch: char) -> Option<[u8; 2]> {
        self.entries
            .binary_search_by_key(&ch, |&(c, _)| c)
            .ok()
            .map(|i| self.entries[i].1)
    }

    /// 字存在辅码且以 `filter` 为前缀时匹配；无辅码的字不匹配。
    pub fn matches(&self, ch: char, filter: AuxFilter) -> bool {
        self.code(ch).is_some_and(|code| filter.matches(code))
    }
}

/// 一组已出现辅码的前缀索引，用于音节可行性裁剪。
#[derive(Debug, Default, Clone)]
pub struct AuxPrefixes {
    first: u32,
    full: HashSet<[u8; 2]>,
}

impl AuxPrefixes {
    pub fn insert(&mut self, code: [u8; 2]) {
        if let Some(bit) = code[0].checked_sub(b'a').filter(|&i| i < 26) {
            self.first |= 1 << bit;
        }
        self.full.insert(code);
    }

    /// 已插入的码中是否存在以 `filter` 为前缀的码。
    pub fn has(&self, filter: AuxFilter) -> bool {
        match filter.len() {
            0 => !self.full.is_empty(),
            1 => {
                let b = filter.bytes()[0];
                b.checked_sub(b'a')
                    .filter(|&i| i < 26)
                    .is_some_and(|bit| self.first & (1 << bit) != 0)
            }
            2 => self.full.contains(&filter.bytes()),
            _ => false,
        }
    }
}

/// 给词典加一层辅码过滤的只读视图。
///
/// 查询里没有任何非空辅码约束时所有方法直接委托 `inner`；有约束时按词长和每个
/// 带约束位置对应字的辅码过滤查词结果，查组本身仍由 `inner` 完成。
pub struct AuxLexicon<'a> {
    inner: &'a dyn Lexicon,
    table: &'a AuxTable,
}

impl<'a> AuxLexicon<'a> {
    pub fn new(inner: &'a dyn Lexicon, table: &'a AuxTable) -> Self {
        Self { inner, table }
    }

    fn has_constraint(query: &[SyllableQuery]) -> bool {
        query.iter().any(|q| !q.aux_filter().is_empty())
    }

    /// 词长与查询音节数相同，且每个带约束位置的字在表里有码、满足约束。
    fn matches(&self, word: &str, query: &[SyllableQuery]) -> bool {
        word.chars().count() == query.len()
            && word.chars().zip(query).all(|(ch, q)| {
                let filter = q.aux_filter();
                filter.is_empty() || self.table.matches(ch, filter)
            })
    }

    fn retain_matches(&self, query: &[SyllableQuery], found: &mut Vec<LexEntry>) {
        if Self::has_constraint(query) {
            found.retain(|e| self.matches(&e.word, query));
        }
    }
}

impl Lexicon for AuxLexicon<'_> {
    fn lookup(&self, query: &[SyllableQuery]) -> Vec<LexEntry> {
        let mut found = self.inner.lookup(query);
        self.retain_matches(query, &mut found);
        found
    }

    fn lookup_common(&self, query: &[SyllableQuery]) -> Vec<LexEntry> {
        let mut found = self.inner.lookup_common(query);
        self.retain_matches(query, &mut found);
        found
    }

    fn lookup_fuzzy(&self, query: &[SyllableQuery], groups: u32) -> Vec<LexEntry> {
        let mut found = self.inner.lookup_fuzzy(query, groups);
        self.retain_matches(query, &mut found);
        found
    }

    fn prepare_fuzzy(&self) {
        self.inner.prepare_fuzzy();
    }

    fn visit_char_readings(&self, f: &mut dyn FnMut(char, SyllableId)) -> bool {
        self.inner.visit_char_readings(f)
    }

    fn has_longer(&self, query: &[SyllableQuery]) -> bool {
        self.inner.has_longer(query)
    }

    fn total_freq(&self) -> f64 {
        self.inner.total_freq()
    }

    fn len(&self) -> usize {
        self.inner.len()
    }

    fn visit(&self, query: &[SyllableQuery], common: bool, f: &mut dyn FnMut(&str, f64)) {
        if !Self::has_constraint(query) {
            self.inner.visit(query, common, f);
            return;
        }
        let found = if common {
            self.lookup_common(query)
        } else {
            self.lookup(query)
        };
        found.iter().for_each(|e| f(&e.word, e.freq));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::{Lexicon, MemoryLexicon, UserLexicon};
    use crate::syllable::{Syllable, SyllableId, SyllableQuery};
    use std::sync::Arc;

    fn full(id: SyllableId, aux: AuxFilter) -> SyllableQuery {
        SyllableQuery::Full {
            id,
            erhua: false,
            aux,
        }
    }

    #[test]
    fn aux_lexicon_filters_by_char_code() {
        let lex =
            MemoryLexicon::from_tsv_str("ni\t你\t100\nni\t泥\t50\nni hao\t你好\t80\nhao\t好\t50\n")
                .unwrap();
        let table = AuxTable::from_tsv_str("你\trx\n泥\tnx\n好\tnz\n").unwrap();
        let view = AuxLexicon::new(&lex, &table);
        let ni = Syllable::from_text("ni").unwrap().id;
        let hao = Syllable::from_text("hao").unwrap().id;
        let q = [full(ni, AuxFilter::parse("rx").unwrap())];
        let hits: Vec<_> = view.lookup(&q).into_iter().map(|e| e.word).collect();
        assert_eq!(hits, vec!["你"]);
        // 两位词：第二个音节约束只匹配「好」
        let q2 = [
            full(ni, AuxFilter::NONE),
            full(hao, AuxFilter::parse("nz").unwrap()),
        ];
        let hits2: Vec<_> = view.lookup(&q2).into_iter().map(|e| e.word).collect();
        assert_eq!(hits2, vec!["你好"]);
        // 一个音节查询只匹配单个字的词，不匹配「你好」；字/音节数对不上的词条直接排除
        let q3 = [full(hao, AuxFilter::NONE)];
        let hits3: Vec<_> = view.lookup(&q3).into_iter().map(|e| e.word).collect();
        assert_eq!(hits3, vec!["好"]);
        assert!(!view.matches("你好", &q3));
        assert!(view.matches("好", &q3));
        // 无约束时顺序/条目和直接查一样
        let plain = [full(ni, AuxFilter::NONE)];
        assert_eq!(
            view.lookup(&plain)
                .iter()
                .map(|e| (&e.word, e.freq))
                .collect::<Vec<_>>(),
            lex.lookup(&plain)
                .iter()
                .map(|e| (&e.word, e.freq))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn aux_lexicon_unknown_char_and_user_word() {
        let base = Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t80\n").unwrap());
        let user = UserLexicon::new(base);
        user.add("jia yi", "甲乙", 70.0).unwrap();
        // 表里没有「好」：在「好」上带约束不匹配，不带约束照常查得到「你好」
        let table = AuxTable::from_tsv_str("你\trx\n甲\tab\n乙\tcd\n").unwrap();
        let view = AuxLexicon::new(&user, &table);
        let ni = Syllable::from_text("ni").unwrap().id;
        let hao = Syllable::from_text("hao").unwrap().id;
        assert!(view
            .lookup(&[
                full(ni, AuxFilter::parse("rx").unwrap()),
                full(hao, AuxFilter::parse("nz").unwrap()),
            ])
            .is_empty());
        let plain = [full(ni, AuxFilter::NONE), full(hao, AuxFilter::NONE)];
        assert!(view.lookup(&plain).iter().any(|e| e.word == "你好"));
        let jia = Syllable::from_text("jia").unwrap().id;
        let yi = Syllable::from_text("yi").unwrap().id;
        let user_q = [
            full(jia, AuxFilter::parse("ab").unwrap()),
            full(yi, AuxFilter::parse("cd").unwrap()),
        ];
        assert_eq!(
            view.lookup_common(&user_q)
                .iter()
                .map(|e| e.word.as_str())
                .collect::<Vec<_>>(),
            vec!["甲乙"]
        );
    }

    #[test]
    fn aux_lexicon_visit_and_delegation() {
        let lex =
            MemoryLexicon::from_tsv_str("ni\t你\t100\nni\t泥\t50\nni hao\t你好\t80\n").unwrap();
        let table = AuxTable::from_tsv_str("你\trx\n泥\tnx\n好\tnz\n").unwrap();
        let view = AuxLexicon::new(&lex, &table);
        let ni = Syllable::from_text("ni").unwrap().id;
        let hao = Syllable::from_text("hao").unwrap().id;
        let constrained = [full(ni, AuxFilter::parse("rx").unwrap())];
        let mut visited = Vec::new();
        view.visit(&constrained, false, &mut |word, freq| {
            visited.push((word.to_string(), freq))
        });
        assert_eq!(visited, vec![("你".to_string(), 100.0)]);
        // 带约束的 visit(common=true) 也走 lookup_common 再过滤
        let mut common_visited = Vec::new();
        view.visit(&constrained, true, &mut |word, freq| {
            common_visited.push((word.to_string(), freq))
        });
        assert_eq!(common_visited, vec![("你".to_string(), 100.0)]);
        assert_eq!(
            common_visited,
            view.lookup_common(&constrained)
                .into_iter()
                .map(|e| (e.word, e.freq))
                .collect::<Vec<_>>()
        );
        let plain = [full(ni, AuxFilter::NONE), full(hao, AuxFilter::NONE)];
        let mut from_view = Vec::new();
        let mut from_inner = Vec::new();
        view.visit(&plain, false, &mut |w, f| {
            from_view.push((w.to_string(), f))
        });
        lex.visit(&plain, false, &mut |w, f| {
            from_inner.push((w.to_string(), f))
        });
        assert_eq!(from_view, from_inner);
        assert_eq!(view.has_longer(&plain), lex.has_longer(&plain));
        assert_eq!(view.len(), lex.len());
        assert_eq!(view.total_freq(), lex.total_freq());
        let mut readings = Vec::new();
        assert!(view.visit_char_readings(&mut |ch, id| readings.push((ch, id))));
        assert!(readings.contains(&('你', ni)));
        assert!(readings.contains(&('好', hao)));
        view.prepare_fuzzy();
    }

    #[test]
    fn aux_lexicon_lookup_fuzzy_filters_constraints() {
        use crate::syllable::fuzzy;
        let lex = MemoryLexicon::from_tsv_str(
            "zhi\t知\t100\nzhi\t直\t80\nzi\t资\t90\nzhi zi\t知资\t70\n",
        )
        .unwrap();
        let table = AuxTable::from_tsv_str("知\trx\n直\tnx\n资\tab\n").unwrap();
        let view = AuxLexicon::new(&lex, &table);
        let zi = Syllable::from_text("zi").unwrap().id;
        let q = [full(zi, AuxFilter::parse("rx").unwrap())];
        let hits: Vec<_> = view
            .lookup_fuzzy(&q, fuzzy::ZH)
            .into_iter()
            .map(|e| e.word)
            .collect();
        assert_eq!(hits, vec!["知"]);
        // 无约束时模糊音结果原样保留
        let plain = [full(zi, AuxFilter::NONE)];
        let mut plain_hits: Vec<_> = view
            .lookup_fuzzy(&plain, fuzzy::ZH)
            .into_iter()
            .map(|e| e.word)
            .collect();
        plain_hits.sort();
        assert_eq!(plain_hits, vec!["直", "知", "资"]);
    }

    #[test]
    fn aux_table_parses_and_matches() {
        let t = AuxTable::from_tsv_str("# 注释\n你\trx\n好\tnz\n").unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t.code('你'), Some(*b"rx"));
        assert!(t.matches('你', AuxFilter::parse("r").unwrap()));
        assert!(t.matches('你', AuxFilter::parse("rx").unwrap()));
        assert!(!t.matches('好', AuxFilter::parse("r").unwrap()));
        assert_eq!(AuxFilter::parse("abc"), None);
        assert_eq!(AuxFilter::parse("R"), None);
        assert!(AuxFilter::NONE.is_empty());
        let mut p = AuxPrefixes::default();
        p.insert(*b"rx");
        assert!(p.has(AuxFilter::parse("r").unwrap()) && p.has(AuxFilter::parse("rx").unwrap()));
        assert!(!p.has(AuxFilter::parse("nx").unwrap()));
    }

    #[test]
    fn builtin_aux_table_has_wanxiang_codes() {
        let t = AuxTable::builtin();
        assert!(t.len() >= 43000);
        assert_eq!(t.code('你'), Some(*b"rx"));
        assert_eq!(t.code('好'), Some(*b"nz"));
        assert_eq!(t.code('的'), Some(*b"bu"));
    }

    #[test]
    fn aux_filter_and_table_edges() {
        assert_eq!(AuxFilter::parse(""), None);
        assert_eq!(AuxFilter::parse("rxz"), None);
        let one = AuxFilter::parse("r").unwrap();
        let two = AuxFilter::parse("rx").unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one.bytes(), [b'r', 0]);
        assert_eq!(two.bytes(), *b"rx");
        assert!(two.starts_with(one));
        assert!(!one.starts_with(two));
        assert!(two.starts_with(AuxFilter::NONE));
        assert!(AuxFilter::NONE.matches(*b"rx"));
        assert!(!AuxFilter::NONE.starts_with(one));

        let empty = AuxTable::from_tsv_str("# 只有注释\n\n").unwrap();
        assert!(empty.is_empty());
        assert!(!empty.matches('你', AuxFilter::NONE));
        let t = AuxTable::from_tsv_str("好\tnz\n你\trx\n你\trx\n").unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t.code('吗'), None);
        assert!(t.matches('你', AuxFilter::NONE));
        assert_eq!(t.code('啊'), None);
        assert!(AuxTable::from_tsv_str("只有一列\n").is_err());
        assert!(AuxTable::from_tsv_str("你\tR\n").is_err());
        assert!(AuxTable::from_tsv_str("你\trx\n你\tnz\n").is_err());

        let mut p = AuxPrefixes::default();
        assert!(!p.has(AuxFilter::NONE));
        p.insert(*b"rx");
        assert!(p.has(AuxFilter::NONE));
        assert!(!p.has(AuxFilter::parse("x").unwrap()));
    }
}
