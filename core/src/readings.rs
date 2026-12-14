//! 一个词打出来的是它的哪种读音。
//!
//! 学到的东西（选词热度、搭配）和语言模型的证据本来都只认字：用 `he` 天天打的「和」，打 `huo` 时带着一样的
//! 热度、一样的「我 → 和」搭配，于是 `huo` 第一个出来的是「和」，「或」只排第二；「的」（de / di）、「了」（le /
//! liao）、「还」（hai / huan）、「没」（mei / mo）、「同行」（tong hang / tong xing）都一样。
//!
//! 规矩：**一条证据只算在一种读音上**。字（词）本身代表它最常用的那种读音——词库里频次最高的，也是没写明读音的
//! 记录（以前学的、只打了声母选的、语言模型的）最可能指的那种；按别的读音打的另外算。
//!
//! 有哪些读音、哪种最常用，都从基础词库里查（[`Lexicon::char_readings`]），不另外维护名单。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::lexicon::Lexicon;
use crate::syllable::{self, SyllableId, SyllableQuery};

/// 这个字按 `id` 打出来时，是它的哪种读音（在 [`Lexicon::char_readings`] 里的下标）。
/// 模糊音打的（`zong` 的「中」）找模糊音对得上的那种；都对不上是 None。
pub fn char_reading_index(readings: &[(SyllableId, f32)], id: SyllableId) -> Option<usize> {
    readings.iter().position(|r| r.0 == id).or_else(|| {
        readings
            .iter()
            .position(|r| syllable::fuzzy_groups_between(id, r.0).is_some())
    })
}

/// 单字按 `id` 这个读音的频次是它最常用读音的多少倍（0 到 1）。只有一种读音、查不到的是 1。
pub fn char_share(lexicon: &dyn Lexicon, ch: char, id: SyllableId) -> f32 {
    let readings = lexicon.char_readings(ch);
    match (readings.first(), char_reading_index(readings, id)) {
        (Some(&(_, top)), Some(at)) if at > 0 && top > 0.0 => (readings[at].1 / top).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// 一个词按某串拼音打出来，是它的哪种读音。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// None：最常用的那种（只有一种读音、词库里没有、看不出是哪种的也算）；
    /// Some：别的读音（全拼，音节之间一个空格）。
    pub other: Option<String>,
    /// 词库里这个词的各种读音和频次，最常用的在前；只有一种的是空的。
    all: Arc<[(String, f64)]>,
}

impl Reading {
    /// 词库里除了最常用的以外还有哪些读音。
    pub fn others(&self) -> impl Iterator<Item = &str> {
        self.all.iter().skip(1).map(|r| r.0.as_str())
    }

    /// 有几种读音的词：词库里这种读音的频次（用户自己加的读音是 0）。只有一种读音的是 None。
    pub fn lexicon_freq(&self) -> Option<f64> {
        let top = self.all.first()?;
        Some(match &self.other {
            None => top.1,
            Some(other) => self.all.iter().find(|r| r.0 == *other).map_or(0.0, |r| r.1),
        })
    }
}

/// 词的读音表：单字直接查词库，词由字的读音拼出来再查词库里有没有，查过的记着。
pub struct Readings {
    lexicon: Arc<dyn Lexicon>,
    /// 词 -> 它的各种读音和频次，最常用的在前；只有一种的是空的。
    words: RwLock<HashMap<String, Arc<[(String, f64)]>>>,
}

/// 查过的词最多记这么多个，满了清空重来（学过的词里有多音字的也就几千个）。
const CACHE_MAX: usize = 8192;
/// 一个词最多试这么多种读音的组合；再多（四个多音字连在一起）就只一次换一个字的读音。
const COMBOS_MAX: usize = 64;

impl Readings {
    pub fn new(lexicon: Arc<dyn Lexicon>) -> Self {
        Self {
            lexicon,
            words: RwLock::new(HashMap::new()),
        }
    }

    /// `word` 按 `pinyin`（候选上的拼音：音节用空格隔开，可以有只打了声母的）打出来是哪种读音。
    ///
    /// 只打了声母时，取对得上的读音里最常用的那种：`h` 的「和」是 he，`k` 的「会」是 kuai。
    pub fn of(&self, word: &str, pinyin: &str) -> Reading {
        let all = self.all(word, pinyin);
        if all.len() < 2 {
            return Reading::default();
        }
        let typed: Vec<&str> = pinyin.split_whitespace().collect();
        let fits = |fuzzy: bool| {
            all.iter().position(|reading| {
                let mut syllables = reading.0.split(' ');
                typed.iter().all(|t| syllables.next().is_some_and(|s| fits_syllable(t, s, fuzzy)))
                    && syllables.next().is_none()
            })
        };
        let other = match fits(false).or_else(|| fits(true)) {
            Some(0) => None,
            Some(at) => Some(all[at].0.clone()),
            // 词库里没有的读音（用户自己加的词）：打全了就单独算，没打全的看不出来
            None => (typed.len() == word.chars().count() && typed.iter().all(|t| syllable::is_valid(t)))
                .then(|| typed.join(" ")),
        };
        Reading { other, all }
    }

    /// 词库里 `word` 的各种读音和频次，最常用的在前（一样多时按拼音的先后）；只有一种、查不到时是空的。
    fn all(&self, word: &str, pinyin: &str) -> Arc<[(String, f64)]> {
        let chars: Vec<char> = word.chars().collect();
        // 没有多音字的词（大多数）：不用查表
        if chars.iter().all(|&ch| self.lexicon.char_readings(ch).is_empty()) {
            return Arc::from([]);
        }
        if let Some(found) = self.words.read().ok().and_then(|w| w.get(word).cloned()) {
            return found;
        }
        let (all, sure) = if chars.len() == 1 {
            let readings = self.lexicon.char_readings(chars[0]);
            let named = |r: &(SyllableId, f32)| Some((text_of(r.0)?, f64::from(r.1)));
            (readings.iter().filter_map(named).collect(), true)
        } else {
            self.word_readings(word, &chars, pinyin)
        };
        let all: Arc<[(String, f64)]> = if all.len() < 2 { Arc::from([]) } else { all.into() };
        if sure {
            if let Ok(mut words) = self.words.write() {
                if words.len() >= CACHE_MAX {
                    words.clear();
                }
                words.insert(word.to_string(), all.clone());
            }
        }
        all
    }

    /// 词的读音：每个多音字换着读音去词库里查，查得到的才算。第二个返回值是结果和怎么打的无关（可以记下来）。
    fn word_readings(&self, word: &str, chars: &[char], pinyin: &str) -> (Vec<(String, f64)>, bool) {
        let typed: Vec<&str> = pinyin.split_whitespace().collect();
        // 字和音节对不齐（儿化、带字母数字的词、整句只给了一部分拼音）
        if typed.len() != chars.len() {
            return (Vec::new(), false);
        }
        let options: Vec<Vec<SyllableQuery>> = chars
            .iter()
            .zip(&typed)
            .map(|(&ch, t)| {
                let readings = self.lexicon.char_readings(ch);
                if readings.is_empty() {
                    query_of(t).into_iter().collect()
                } else {
                    readings
                        .iter()
                        .map(|&(id, _)| SyllableQuery::Full { id, erhua: false })
                        .collect()
                }
            })
            .collect();
        if options.iter().any(Vec::is_empty) {
            return (Vec::new(), false);
        }
        let mut found: Vec<(String, f64)> = Vec::new();
        let mut look_up = |query: &[SyllableQuery]| {
            for entry in self.lexicon.lookup(query) {
                if entry.word != word {
                    continue;
                }
                let reading = entry
                    .keys
                    .iter()
                    .filter_map(|k| text_of(k.id))
                    .collect::<Vec<_>>()
                    .join(" ");
                match found.iter_mut().find(|f| f.0 == reading) {
                    Some(f) => f.1 = f.1.max(entry.freq),
                    None => found.push((reading, entry.freq)),
                }
            }
        };
        if options.iter().map(Vec::len).product::<usize>() <= COMBOS_MAX {
            let mut at = vec![0usize; options.len()];
            loop {
                let query: Vec<SyllableQuery> = at.iter().zip(&options).map(|(&i, o)| o[i]).collect();
                look_up(&query);
                // 进位到下一种组合
                let Some(next) = (0..at.len()).find(|&i| at[i] + 1 < options[i].len()) else {
                    break;
                };
                at[next] += 1;
                at[..next].fill(0);
            }
        } else {
            // 照着打的读音为准（没打全的位置用这个字最常用的读音），一次换一个字
            let base: Vec<SyllableQuery> = typed
                .iter()
                .zip(&options)
                .map(|(t, o)| match query_of(t) {
                    Some(q @ SyllableQuery::Full { .. }) => q,
                    _ => o[0],
                })
                .collect();
            look_up(&base);
            for (i, option) in options.iter().enumerate() {
                for &q in option.iter().filter(|&&q| q != base[i]) {
                    let mut query = base.clone();
                    query[i] = q;
                    look_up(&query);
                }
            }
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        // 一种都没查到：多半是模糊音打的、或者不是词库里的词，换一种打法结果可能不一样
        let sure = !found.is_empty();
        (found, sure)
    }
}

fn text_of(id: SyllableId) -> Option<String> {
    syllable::SYLLABLES.get(usize::from(id)).map(|s| s.to_string())
}

/// 候选拼音里的一个音节 -> 查词库用的写法：打全的按音节，只打了声母的按声母。
fn query_of(typed: &str) -> Option<SyllableQuery> {
    if syllable::is_abbrev_syllable(typed) {
        let bytes = typed.as_bytes();
        let letter = match bytes {
            [a, b] => syllable::jianpin_digraph(*a, *b)?,
            _ => bytes[0],
        };
        return Some(SyllableQuery::Jianpin { letter });
    }
    syllable::id_of(typed).map(|id| SyllableQuery::Full { id, erhua: false })
}

/// 打的音节 `typed`（可以只有声母）是不是读音 `reading`；`fuzzy` 时模糊音对得上的也算。
fn fits_syllable(typed: &str, reading: &str, fuzzy: bool) -> bool {
    if syllable::canonical(typed) == reading {
        return true;
    }
    if syllable::is_abbrev_syllable(typed) {
        return reading.starts_with(typed);
    }
    fuzzy
        && match (syllable::id_of(typed), syllable::id_of(reading)) {
            (Some(a), Some(b)) => syllable::fuzzy_groups_between(a, b).is_some(),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::MemoryLexicon;

    fn readings(tsv: &str) -> Readings {
        Readings::new(Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()))
    }

    #[test]
    fn single_char_readings_sort_by_freq() {
        let r = readings("hu\t和\t41260\nhe\t和\t6252031\nhuo\t和\t4126\nhuo\t或\t8967870\n");
        assert_eq!(r.of("和", "he").other, None, "最常用的读音就是字本身");
        assert_eq!(r.of("和", "huo").other.as_deref(), Some("huo"));
        assert_eq!(r.of("和", "he").others().collect::<Vec<_>>(), ["hu", "huo"]);
        assert_eq!(r.of("和", "he").lexicon_freq(), Some(6252031.0));
        assert_eq!(r.of("和", "huo").lexicon_freq(), Some(4126.0));
        // 只打了声母：对得上的里面最常用的
        assert_eq!(r.of("和", "h").other, None);
        // 只有一种读音、词库里没有的字
        assert_eq!(r.of("或", "huo"), Reading::default());
        assert_eq!(r.of("霜", "shuang"), Reading::default());
        // 词库里没有的读音，打全了单独算
        assert_eq!(r.of("和", "hai").other.as_deref(), Some("hai"));
        assert_eq!(r.of("和", "hai").lexicon_freq(), Some(0.0));
        assert_eq!(r.of("和", "").other, None);
    }

    #[test]
    fn abbreviation_picks_the_reading_it_can_mean() {
        let r = readings("hui\t会\t6824927\nkuai\t会\t6824\nzhang\t长\t10\nchang\t长\t90\n");
        assert_eq!(r.of("会", "h").other, None);
        assert_eq!(r.of("会", "k").other.as_deref(), Some("kuai"));
        assert_eq!(r.of("长", "zh").other.as_deref(), Some("zhang"));
        assert_eq!(r.of("长", "z").other.as_deref(), Some("zhang"));
        // 模糊音打的（can、zan）算对得上的那种
        assert_eq!(r.of("长", "can").other, None);
        assert_eq!(r.of("长", "zan").other.as_deref(), Some("zhang"));
    }

    #[test]
    fn word_readings_come_from_the_lexicon() {
        let tsv = concat!(
            "tong\t同\t900\n",
            "hang\t行\t500\n",
            "xing\t行\t800\n",
            "heng\t行\t1\n",
            "tong hang\t同行\t300\n",
            "tong xing\t同行\t200\n",
            "yin hang\t银行\t700\n",
            "yin\t银\t60\n",
        );
        let r = readings(tsv);
        assert_eq!(r.of("同行", "tong hang").other, None);
        assert_eq!(r.of("同行", "tong xing").other.as_deref(), Some("tong xing"));
        assert_eq!(r.of("同行", "t x").other.as_deref(), Some("tong xing"));
        assert_eq!(r.of("同行", "t h").other, None);
        // 有多音字、但词库里只有一种读音的词
        assert_eq!(r.of("银行", "yin hang"), Reading::default());
        // 字和音节对不齐：看不出来，当成最常用的
        assert_eq!(r.of("同行", "tong").other, None);
        assert_eq!(r.of("同行", "").other, None);
    }

    #[test]
    fn many_polyphonic_chars_still_find_the_other_reading() {
        // 四个字各有四种读音（256 种组合）：只一次换一个字
        let mut tsv = String::new();
        for ch in ["甲", "乙", "丙", "丁"] {
            for (i, s) in ["ba", "bi", "bo", "bu"].iter().enumerate() {
                tsv += &format!("{s}\t{ch}\t{}\n", 10 - i);
            }
        }
        tsv += "ba bi bo bu\t甲乙丙丁\t50\nba bi bo ba\t甲乙丙丁\t40\n";
        let r = readings(&tsv);
        assert_eq!(r.of("甲乙丙丁", "ba bi bo bu").other, None);
        assert_eq!(r.of("甲乙丙丁", "ba bi bo ba").other.as_deref(), Some("ba bi bo ba"));
    }

    #[test]
    fn share_is_relative_to_the_main_reading() {
        let lex = MemoryLexicon::from_tsv_str("hai\t还\t1000\nhuan\t还\t60\nhuan\t换\t900\n").unwrap();
        let id = |s: &str| syllable::id_of(s).unwrap();
        assert_eq!(char_share(&lex, '还', id("hai")), 1.0);
        assert!((char_share(&lex, '还', id("huan")) - 0.06).abs() < 1e-6);
        assert_eq!(char_share(&lex, '换', id("huan")), 1.0);
        assert_eq!(char_share(&lex, '还', id("ma")), 1.0, "对不上的不当成冷读音");
    }
}
