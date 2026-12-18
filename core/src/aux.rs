//! 双拼形码辅助码表与筛选条件。
//!
//! 数据来自万象拼音 PRO 的 `zi.pro.dict.yaml`，由 `tools/make-aux.py` 生成到
//! `core/data/aux.tsv` 并编进二进制。每个汉字对应唯一两位小写字母辅码。

use anyhow::{bail, Result};
use std::collections::HashSet;
use std::sync::OnceLock;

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
        self.code(ch).map_or(false, |code| filter.matches(code))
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
                    .map_or(false, |bit| self.first & (1 << bit) != 0)
            }
            2 => self.full.contains(&filter.bytes()),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
