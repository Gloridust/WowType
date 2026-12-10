//! 跨设备合并：输入习惯（`history.tsv`）和用户词（`user.tsv`）。
//!
//! 快照是完整状态，合并靠「新时间赢」和「取最大」；规则见
//! `docs/superpowers/specs/2026-12-09-webdav-data-sync-design.md` §10。

use std::collections::HashMap;

use crate::datasync::snapshot::{
    HistoryEnglish, HistoryForgotten, HistoryNewWord, HistoryPair, HistorySnapshot, HistoryWord,
    UserWord,
};
use crate::learn::{self, EnglishWord, Forgotten, NewWord, UserPairs};
use crate::lexicon::user_word_valid;
use crate::HistoryEntry;

/// 合并输入习惯：所有设备快照加上本机状态，按 `history.tsv` 的规则（w/p/e 取最近用的、
/// 同时间取热度大的；n 取最早、f 取最晚）合并到同一组 map，再用 [`learn::apply_forgotten`]
/// 去掉忘掉之前学到的，最后用 [`learn::history_text_with`] 现有的淘汰规则序列化回快照。
///
/// `now_ms` 用于淘汰判断（太冷的热度、过期的新词和忘记记录）。
pub fn merge_history(
    snapshots: &[HistorySnapshot],
    local: HistorySnapshot,
    now_ms: u64,
) -> HistorySnapshot {
    let mut words = HashMap::new();
    let mut pairs = UserPairs::default();
    let mut new_words = HashMap::new();
    let mut forgotten = Forgotten::new();
    let mut english = HashMap::new();
    // w/p/e 行：载入器对同一时间戳是「先到的留下」，所以跨快照先按 (last_used 降序, count 降序)
    // 排好——同一时间戳就留下 count 大的；e 行同时间还会继续把 learned 取或。
    // n 行相反，载入器留先到的，也就是最早的那份：按时间升序排在最后。
    #[derive(Clone, Copy)]
    enum Row {
        Word(u64, f64),
        Pair(u64, f64),
        English(u64, f64),
        NewWord(u64),
        Other,
    }
    let mut word_rows = Vec::new();
    let mut pair_rows = Vec::new();
    let mut english_rows = Vec::new();
    let mut new_word_rows = Vec::new();
    let mut other = Vec::new();
    for snapshot in snapshots.iter().chain(std::iter::once(&local)) {
        for line in snapshot.to_tsv_lines() {
            let row = {
                let fields: Vec<&str> = line.split('\t').collect();
                match fields.as_slice() {
                    ["w", _, count, last] => match (last.parse::<u64>(), count.parse::<f64>()) {
                        (Ok(last), Ok(count)) => Row::Word(last, count),
                        _ => Row::Other,
                    },
                    ["p", _, _, count, last] => match (last.parse::<u64>(), count.parse::<f64>()) {
                        (Ok(last), Ok(count)) => Row::Pair(last, count),
                        _ => Row::Other,
                    },
                    ["e", _, count, last, _] => match (last.parse::<u64>(), count.parse::<f64>()) {
                        (Ok(last), Ok(count)) => Row::English(last, count),
                        _ => Row::Other,
                    },
                    ["n", _, _, at] => match at.parse::<u64>() {
                        Ok(at) => Row::NewWord(at),
                        Err(_) => Row::Other,
                    },
                    _ => Row::Other,
                }
            };
            match row {
                Row::Word(last, count) => word_rows.push((last, count, line)),
                Row::Pair(last, count) => pair_rows.push((last, count, line)),
                Row::English(last, count) => english_rows.push((last, count, line)),
                Row::NewWord(at) => new_word_rows.push((at, line)),
                Row::Other => other.push(line),
            }
        }
    }
    let by_time_and_count = |a: &(u64, f64, String), b: &(u64, f64, String)| {
        b.0.cmp(&a.0).then_with(|| b.1.total_cmp(&a.1))
    };
    word_rows.sort_by(by_time_and_count);
    pair_rows.sort_by(by_time_and_count);
    english_rows.sort_by(by_time_and_count);
    new_word_rows.sort_by_key(|(at, _)| *at);
    let mut lines: Vec<String> = Vec::new();
    lines.extend(word_rows.into_iter().map(|(_, _, line)| line));
    lines.extend(pair_rows.into_iter().map(|(_, _, line)| line));
    lines.extend(english_rows.into_iter().map(|(_, _, line)| line));
    lines.extend(other);
    lines.extend(new_word_rows.into_iter().map(|(_, line)| line));
    learn::load_history_lines(
        lines.iter().map(String::as_str),
        &mut words,
        &mut pairs,
        &mut new_words,
        &mut forgotten,
        &mut english,
    );
    // 合并后的忘记记录作用到学到的词上：忘掉之前学到的去掉，忘掉之后又用过的留着。
    learn::apply_forgotten(&mut forgotten, &mut words, &mut pairs, &mut new_words);
    // 用存盘时的淘汰规则再序列化一遍，保证合并结果和 history.tsv 读出来的一致。
    let text = learn::history_text_with(&words, &pairs, &new_words, &forgotten, &english, now_ms);
    // 读回序列化后的文本，得到去掉淘汰项、格式规范化的快照。
    let mut words = HashMap::new();
    let mut pairs = UserPairs::default();
    let mut new_words = HashMap::new();
    let mut forgotten = Forgotten::new();
    let mut english = HashMap::new();
    learn::load_history_lines(
        text.lines(),
        &mut words,
        &mut pairs,
        &mut new_words,
        &mut forgotten,
        &mut english,
    );
    from_maps(words, pairs, new_words, forgotten, english)
}

/// 合并用户词：所有设备快照加上本机状态。同一个词取较大的 `freq`；同频时取 `history` 里
/// 最后使用时间较新的（同一个词时间相同），再按拼音字典序稳定决定。合并后的 `forgotten`
/// 里的忘记时间 ≥ 该词最后使用时间（没有记录算 0）就去掉。拼音解析不了、带 tab/换行的词
/// 不写进结果（和 `user.tsv` 的载入规则一致）。
pub fn merge_user_words(
    snapshots: &[Vec<UserWord>],
    local: Vec<UserWord>,
    history: &HistorySnapshot,
    forgotten: &Forgotten,
) -> Vec<UserWord> {
    let last_used: HashMap<&str, u64> = history
        .words
        .iter()
        .map(|e| (e.word.as_str(), e.last_used_ms))
        .collect();
    let used = |word: &str| last_used.get(word).copied().unwrap_or(0);

    let mut merged: HashMap<String, UserWord> = HashMap::new();
    for word in snapshots
        .iter()
        .flat_map(|words| words.iter())
        .chain(local.iter())
    {
        // 拼音解析不了、或者带 tab/换行的词写进 user.tsv 会把整行读错，直接丢掉。
        if !user_word_valid(&word.pinyin, &word.word) {
            continue;
        }
        match merged.get_mut(&word.word) {
            None => {
                merged.insert(word.word.clone(), word.clone());
            }
            Some(current) => {
                let replace = match word.freq.total_cmp(&current.freq) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => {
                        // 同一个词的两个拼音变体查的是同一条 history，最后使用时间相同；
                        // 这里仍按规则比较，实际由拼音字典序决定。
                        let (newer, older) = (used(&word.word), used(&current.word));
                        if newer != older {
                            newer > older
                        } else {
                            word.pinyin < current.pinyin
                        }
                    }
                };
                if replace {
                    *current = word.clone();
                }
            }
        }
    }

    merged.retain(|word, _| forgotten.get(word).map_or(true, |at| used(word) > *at));
    let mut out: Vec<UserWord> = merged.into_values().collect();
    out.sort_by(|a, b| a.pinyin.cmp(&b.pinyin).then_with(|| a.word.cmp(&b.word)));
    out
}

impl HistorySnapshot {
    /// 按 [`learn::history_text_with`] 的格式写成 TSV 行，交给 [`learn::load_history_lines`] 合并。
    pub(crate) fn to_tsv_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(
            self.words.len()
                + self.pairs.len()
                + self.new_words.len()
                + self.forgotten.len()
                + self.english.len(),
        );
        for w in &self.words {
            lines.push(format!("w\t{}\t{}\t{}", w.word, w.count, w.last_used_ms));
        }
        for p in &self.pairs {
            lines.push(format!(
                "p\t{}\t{}\t{}\t{}",
                p.prev, p.cur, p.count, p.last_used_ms
            ));
        }
        for n in &self.new_words {
            lines.push(format!("n\t{}\t{}\t{}", n.word, n.pinyin, n.at_ms));
        }
        for f in &self.forgotten {
            lines.push(format!("f\t{}\t{}", f.word, f.at_ms));
        }
        for e in &self.english {
            lines.push(format!(
                "e\t{}\t{}\t{}\t{}",
                e.text,
                e.count,
                e.last_used_ms,
                u8::from(e.learned)
            ));
        }
        lines
    }
}

/// 由合并后的 map 构造快照；各类按稳定顺序排列，同样的输入合并多少次结果都一样。
pub(crate) fn from_maps(
    words: HashMap<String, HistoryEntry>,
    pairs: UserPairs,
    new_words: HashMap<String, NewWord>,
    forgotten: Forgotten,
    english: HashMap<String, EnglishWord>,
) -> HistorySnapshot {
    let mut words: Vec<HistoryWord> = words
        .into_iter()
        .map(|(word, e)| HistoryWord {
            word,
            count: e.count,
            last_used_ms: e.last_used_ms,
        })
        .collect();
    words.sort_by(|a, b| a.word.cmp(&b.word));

    let mut pairs: Vec<HistoryPair> = pairs
        .iter()
        .map(|(prev, cur, e)| HistoryPair {
            prev: prev.to_string(),
            cur: cur.to_string(),
            count: e.count,
            last_used_ms: e.last_used_ms,
        })
        .collect();
    pairs.sort_by(|a, b| (a.prev.as_str(), a.cur.as_str()).cmp(&(b.prev.as_str(), b.cur.as_str())));

    let mut new_words: Vec<HistoryNewWord> = new_words
        .into_iter()
        .map(|(word, n)| HistoryNewWord {
            word,
            pinyin: n.pinyin,
            at_ms: n.at_ms,
        })
        .collect();
    new_words.sort_by(|a, b| a.word.cmp(&b.word));

    let mut forgotten: Vec<HistoryForgotten> = forgotten
        .into_iter()
        .map(|(word, at_ms)| HistoryForgotten { word, at_ms })
        .collect();
    forgotten.sort_by(|a, b| a.word.cmp(&b.word));

    let mut english: Vec<HistoryEnglish> = english
        .into_iter()
        .map(|(_, word)| HistoryEnglish {
            text: word.text,
            count: word.entry.count,
            last_used_ms: word.entry.last_used_ms,
            learned: word.learned,
        })
        .collect();
    english.sort_by(|a, b| a.text.cmp(&b.text));

    HistorySnapshot {
        words,
        pairs,
        new_words,
        forgotten,
        english,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(word: &str, count: f64, last_used_ms: u64) -> HistoryWord {
        HistoryWord {
            word: word.into(),
            count,
            last_used_ms,
        }
    }

    fn p(prev: &str, cur: &str, count: f64, last_used_ms: u64) -> HistoryPair {
        HistoryPair {
            prev: prev.into(),
            cur: cur.into(),
            count,
            last_used_ms,
        }
    }

    fn nw(word: &str, pinyin: &str, at_ms: u64) -> HistoryNewWord {
        HistoryNewWord {
            word: word.into(),
            pinyin: pinyin.into(),
            at_ms,
        }
    }

    fn f(word: &str, at_ms: u64) -> HistoryForgotten {
        HistoryForgotten {
            word: word.into(),
            at_ms,
        }
    }

    fn e(text: &str, count: f64, last_used_ms: u64, learned: bool) -> HistoryEnglish {
        HistoryEnglish {
            text: text.into(),
            count,
            last_used_ms,
            learned,
        }
    }

    fn uw(pinyin: &str, word: &str, freq: f64) -> UserWord {
        UserWord {
            pinyin: pinyin.into(),
            word: word.into(),
            freq,
        }
    }

    #[test]
    fn history_merges_by_time_and_keeps_tombstones() {
        let a = HistorySnapshot {
            words: vec![w("旧词", 3.0, 900), w("又用了", 2.0, 3000)],
            ..Default::default()
        };
        let b = HistorySnapshot {
            words: vec![w("旧词", 5.0, 950)],
            forgotten: vec![f("旧词", 1000)],
            ..Default::default()
        };
        let merged = merge_history(&[a, b], HistorySnapshot::default(), 4000);
        assert!(!merged.words.iter().any(|e| e.word == "旧词"));
        assert_eq!(
            merged
                .words
                .iter()
                .find(|e| e.word == "又用了")
                .unwrap()
                .count,
            2.0
        );
        assert_eq!(merged.forgotten.len(), 1);
    }

    #[test]
    fn user_words_take_max_freq_and_respect_forgotten() {
        let a = vec![uw("ni hao", "你好", 3000.0), uw("jiu ci", "旧词", 5000.0)];
        let b = vec![uw("ni hao", "你好", 5000.0)];
        let mut forgotten = Forgotten::new();
        forgotten.insert("旧词".into(), 1000);
        let history = HistorySnapshot::default();
        let merged = merge_user_words(&[a, b], vec![], &history, &forgotten);
        assert_eq!(
            merged.iter().find(|w| w.word == "你好").unwrap().freq,
            5000.0
        );
        assert!(!merged.iter().any(|w| w.word == "旧词"));
    }

    /// 每种行按各自的规则合并：w/p/e 留最近用的，n 留最早的，f 留最晚的；local 也参与合并。
    #[test]
    fn history_merges_every_line_kind_by_its_rule() {
        let a = HistorySnapshot {
            words: vec![w("词", 3.0, 900), w("只在一台", 1.0, 100)],
            pairs: vec![p("发", "给", 1.0, 100), p("只", "一台", 2.0, 100)],
            new_words: vec![nw("新词", "xin ci", 500)],
            forgotten: vec![f("忘一", 100)],
            english: vec![e("Verah", 1.0, 100, false)],
        };
        let b = HistorySnapshot {
            words: vec![w("词", 5.0, 950)],
            pairs: vec![p("发", "给", 4.0, 200)],
            new_words: vec![nw("新词", "xin ci", 300), nw("另一个", "ling yi ge", 400)],
            forgotten: vec![f("忘一", 200)],
            english: vec![e("Verah", 2.0, 200, true)],
        };
        let local = HistorySnapshot {
            words: vec![w("本地", 1.0, 5000)],
            ..Default::default()
        };
        let merged = merge_history(&[a, b], local, 4000);

        let word = |name: &str| merged.words.iter().find(|e| e.word == name).unwrap();
        assert_eq!((word("词").count, word("词").last_used_ms), (5.0, 950));
        assert_eq!(word("只在一台").count, 1.0);
        assert_eq!(word("本地").last_used_ms, 5000);

        let pair = |prev: &str, cur: &str| {
            merged
                .pairs
                .iter()
                .find(|e| e.prev == prev && e.cur == cur)
                .unwrap()
        };
        assert_eq!(
            (pair("发", "给").count, pair("发", "给").last_used_ms),
            (4.0, 200)
        );
        assert_eq!(pair("只", "一台").count, 2.0);

        let new_word = |name: &str| merged.new_words.iter().find(|e| e.word == name).unwrap();
        assert_eq!(new_word("新词").at_ms, 300, "n 行留最早");
        assert_eq!(new_word("另一个").at_ms, 400);

        assert_eq!(
            merged
                .forgotten
                .iter()
                .find(|e| e.word == "忘一")
                .unwrap()
                .at_ms,
            200,
            "f 行留最晚"
        );

        let english = merged.english.iter().find(|e| e.text == "Verah").unwrap();
        assert_eq!((english.count, english.last_used_ms), (2.0, 200));
        assert!(english.learned, "较新的那份的 learned 留下");
    }

    /// 同一时间戳时 w/p/e 取 count 大的，和快照顺序无关；e 的 learned 还要取或。
    #[test]
    fn history_merge_breaks_equal_time_ties_by_count() {
        let a = HistorySnapshot {
            words: vec![w("词", 3.0, 1000)],
            pairs: vec![p("发", "给", 2.0, 500)],
            english: vec![e("Verah", 1.0, 700, false)],
            ..Default::default()
        };
        let b = HistorySnapshot {
            words: vec![w("词", 5.0, 1000)],
            pairs: vec![p("发", "给", 4.0, 500)],
            english: vec![e("Verah", 3.0, 700, true)],
            ..Default::default()
        };
        for merged in [
            merge_history(&[a.clone(), b.clone()], HistorySnapshot::default(), 4000),
            merge_history(&[b, a], HistorySnapshot::default(), 4000),
        ] {
            let word = merged.words.iter().find(|x| x.word == "词").unwrap();
            assert_eq!((word.count, word.last_used_ms), (5.0, 1000));
            let pair = merged.pairs.iter().find(|x| x.prev == "发").unwrap();
            assert_eq!((pair.count, pair.last_used_ms), (4.0, 500));
            let english = merged.english.iter().find(|x| x.text == "Verah").unwrap();
            assert_eq!((english.count, english.last_used_ms), (3.0, 700));
            assert!(english.learned, "同时间 learned 取或");
        }
    }

    /// 合并后的忘记记录作用到 w/p/n：忘掉之前学到的词、搭配、候选新词都去掉。
    #[test]
    fn history_merge_applies_forgotten_to_pairs_and_new_words() {
        let a = HistorySnapshot {
            words: vec![w("旧词", 3.0, 900)],
            pairs: vec![p("旧词", "你好", 1.0, 900), p("你好", "世界", 1.0, 900)],
            new_words: vec![nw("旧词", "jiu ci", 800)],
            forgotten: vec![f("旧词", 1000)],
            ..Default::default()
        };
        let merged = merge_history(&[a], HistorySnapshot::default(), 4000);
        assert!(merged.words.is_empty());
        assert!(!merged
            .pairs
            .iter()
            .any(|e| e.prev == "旧词" || e.cur == "旧词"));
        assert_eq!(merged.pairs.len(), 1, "和忘掉的词无关的搭配留着");
        assert!(merged.new_words.is_empty());
        assert_eq!(merged.forgotten.len(), 1, "忘掉的记录留着当墓碑");
    }

    /// e 行也受忘记记录影响：忘掉之前收下的去掉，忘掉以后又选了的留着。
    #[test]
    fn history_merge_drops_english_forgotten_before_last_use() {
        let a = HistorySnapshot {
            english: vec![e("Verah", 1.0, 100, true), e("Zhang", 1.0, 600, true)],
            forgotten: vec![f("Verah", 200), f("Zhang", 500)],
            ..Default::default()
        };
        let merged = merge_history(&[a], HistorySnapshot::default(), 4000);
        assert!(!merged.english.iter().any(|e| e.text == "Verah"));
        assert!(merged.english.iter().any(|e| e.text == "Zhang"));
    }

    #[test]
    fn history_merge_keeps_learning_after_forgetting() {
        let a = HistorySnapshot {
            words: vec![w("旧词", 1.0, 900)],
            forgotten: vec![f("旧词", 1000)],
            ..Default::default()
        };
        let b = HistorySnapshot {
            words: vec![w("旧词", 2.0, 2000)],
            ..Default::default()
        };
        let merged = merge_history(&[a, b], HistorySnapshot::default(), 4000);
        let word = merged.words.iter().find(|e| e.word == "旧词").unwrap();
        assert_eq!((word.count, word.last_used_ms), (2.0, 2000));
        assert!(merged.forgotten.is_empty(), "又用过了：不再算忘掉的");
    }

    /// local 也参与用户词合并；同频时按拼音字典序稳定决定。
    #[test]
    fn user_words_merge_local_and_break_pinyin_ties() {
        let a = vec![uw("z ci", "同频", 100.0)];
        let b = vec![uw("ni hao", "你好", 3000.0)];
        let local = vec![uw("a ci", "同频", 100.0), uw("ni hao", "你好", 5000.0)];
        let history = HistorySnapshot {
            words: vec![w("同频", 1.0, 500)],
            ..Default::default()
        };
        let merged = merge_user_words(&[a, b], local, &history, &Forgotten::new());
        let same = merged.iter().find(|w| w.word == "同频").unwrap();
        assert_eq!(same.freq, 100.0);
        assert_eq!(same.pinyin, "a ci", "同频按拼音字典序");
        assert_eq!(
            merged.iter().find(|w| w.word == "你好").unwrap().freq,
            5000.0
        );
    }

    /// 忘记时间 ≥ 该词最后使用时间才去掉；忘掉以后又用过的留着。
    #[test]
    fn user_words_respect_forgotten_order() {
        let words = vec![
            uw("you yong le", "又用了", 1000.0),
            uw("jiu ci", "旧词", 1000.0),
        ];
        let history = HistorySnapshot {
            words: vec![w("又用了", 2.0, 600), w("旧词", 1.0, 900)],
            ..Default::default()
        };
        let mut forgotten = Forgotten::new();
        forgotten.insert("旧词".into(), 1000);
        forgotten.insert("又用了".into(), 500);
        let merged = merge_user_words(&[words], vec![], &history, &forgotten);
        assert!(merged.iter().any(|w| w.word == "又用了"));
        assert!(!merged.iter().any(|w| w.word == "旧词"));
    }

    /// 拼音解析不了、拼音/词里带 tab/换行的用户词丢掉（写进 user.tsv 会把整行读错）。
    #[test]
    fn user_words_drop_invalid_entries() {
        let words = vec![
            uw("zzzz", "坏拼音", 1.0),
            uw("ni\thao", "制表符拼音", 1.0),
            uw("ni hao", "换\n行", 1.0),
            uw("", "空拼音", 1.0),
            uw("ni hao", "你好", 1.0),
        ];
        let merged = merge_user_words(
            &[words],
            vec![],
            &HistorySnapshot::default(),
            &Forgotten::new(),
        );
        let kept: Vec<_> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(kept, ["你好"]);
    }
}
