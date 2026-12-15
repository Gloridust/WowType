//! 一个词打出来的是它的哪种读音，这种读音有多常用。
//!
//! 学到的东西（选词热度、搭配）和语言模型的证据本来都只认字：用 `he` 天天打的「和」，打 `huo` 时带着一样的
//! 热度、一样的「我 → 和」搭配，于是 `huo` 第一个出来的是「和」，「或」只排第二；「的」（de / di）、「了」（le /
//! liao）、「还」（hai / huan）、「没」（mei / mo）、「同行」（tong hang / tong xing）都一样。
//!
//! 规矩：**一条证据只算在一种读音上**。
//!
//! - 学到的：知道是按哪种读音选的，就只算在那种读音上。字（词）本身代表它最常用的读音，也是没写明读音的记录
//!   （以前学的、只打了声母选的）最可能指的那种；别的读音另外记（[`crate::learn::entry_for_reading`]）。
//! - 语言模型的：只看得见字，不知道读什么，按这种读音平时占多少分（[`Readings::share`]）；和前面的字拼得成词
//!   的（「出」后面的「差」读 chai）看那个词里读什么（[`Readings::joined`]）。
//!
//! 有哪些读音、哪种最常用，都从基础词库里查（[`Lexicon::char_readings`]），不另外维护名单。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::lexicon::{CharReading, Lexicon};
use crate::syllable::{self, SyllableId, SyllableQuery};

/// 一个词按某串拼音打出来，是它的哪种读音。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// None：最常用的那种（只有一种读音、词库里没有、看不出是哪种的也算）；
    /// Some：别的读音（全拼，音节之间一个空格）。
    pub other: Option<String>,
    /// 词库里这个词的各种读音和有多常用，最常用的在前；只有一种的是空的。
    all: Arc<[(String, f64)]>,
}

impl Reading {
    /// 词库里除了最常用的以外还有哪些读音。
    pub fn others(&self) -> impl Iterator<Item = &str> {
        self.all.iter().skip(1).map(|r| r.0.as_str())
    }

    /// 这种读音有多常用，是最常用读音的多少倍（0 到 1）。只有一种读音的、词库里没有这种读音的
    /// （用户自己加的词就是这么读的）是 1。
    pub fn share(&self) -> f64 {
        let Some(other) = &self.other else {
            return 1.0;
        };
        match (self.all.iter().find(|r| r.0 == *other), self.all.first()) {
            (Some(this), Some(top)) if top.1 > 0.0 => this.1 / top.1,
            _ => 1.0,
        }
    }
}

/// 词的读音表：单字直接查词库，词由字的读音拼出来再查词库里有没有，查过的记着。
pub struct Readings {
    lexicon: Arc<dyn Lexicon>,
    /// 词 -> 它的各种读音和有多常用，最常用的在前；只有一种的是空的。
    words: RwLock<HashMap<String, Arc<[(String, f64)]>>>,
}

/// 查过的词最多记这么多个，满了清空重来（学过的词里有多音字的也就几千个）。
const CACHE_MAX: usize = 8192;
/// 一个词最多试这么多种读音的组合；再多（四个多音字连在一起）就只一次换一个字的读音。
const COMBOS_MAX: usize = 64;
/// 看光标前最多几个字能不能和后面的拼成词（受不|了、信用卡|还款）。
const JOIN_CHARS: usize = 3;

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

    /// `word` 读作 `pinyin` 有多常用，是它最常用读音的多少倍（0 到 1），见 [`Reading::share`]。
    pub fn share(&self, word: &str, pinyin: &str) -> f64 {
        let mut chars = word.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            // 单字最多，也最快：不用拼字符串、查缓存
            let readings = self.lexicon.char_readings(ch);
            return match (readings.first(), fitting(pinyin.trim(), readings).next()) {
                (Some(top), Some(this)) if top.weight > 0.0 => f64::from(this.weight / top.weight),
                _ => 1.0,
            };
        }
        if !self.polyphonic(word) {
            return 1.0;
        }
        self.of(word, pinyin).share()
    }

    /// `before` 这几个字加上 `word` 是词库里的词时，`word` 在里面读作 `pinyin` 有多常用，是最常用读法的多少倍：
    /// 「银」后面的「行」读 hang 是 1、读 xing 是 0。不是词库里的词、`word` 只有一种读音的是 None。
    pub fn joined(&self, before: &[char], word: &str, pinyin: &str) -> Option<f64> {
        if !self.polyphonic(word) {
            return None;
        }
        let typed: Vec<&str> = pinyin.split_whitespace().collect();
        let whole: String = before.iter().copied().chain(word.chars()).collect();
        let options: Vec<&[CharReading]> =
            whole.chars().map(|ch| self.lexicon.char_readings(ch)).collect();
        let own = options.get(before.len()..).filter(|own| own.len() == typed.len())?;
        let lens: Vec<usize> = options.iter().map(|o| o.len()).collect();
        if lens.contains(&0) || lens.iter().product::<usize>() > COMBOS_MAX {
            return None;
        }
        // 每个字的哪几种读音和打的对得上
        let fits: Vec<Vec<SyllableId>> =
            own.iter().zip(&typed).map(|(o, t)| fitting(t, o).map(|r| r.id).collect()).collect();
        let (mut top, mut this) = (0.0f64, 0.0f64);
        each_combo(&lens, |at| {
            let ids: Vec<SyllableId> = at.iter().zip(&options).map(|(&i, o)| o[i].id).collect();
            let query: Vec<SyllableQuery> =
                ids.iter().map(|&id| SyllableQuery::Full { id, erhua: false }).collect();
            let mut freq = 0.0f64;
            self.lexicon.visit(&query, false, &mut |w, f| {
                if w == whole {
                    freq = freq.max(f);
                }
            });
            top = top.max(freq);
            if ids[before.len()..].iter().zip(&fits).all(|(id, fits)| fits.contains(id)) {
                this = this.max(freq);
            }
        });
        (top > 0.0).then(|| this / top)
    }

    /// 接在 `context` 后面的 `word` 读作 `pinyin` 有多常用（0 到 1）：和前面的字拼得成词、在那个词里这么读的，
    /// 按那个词算（「归」后面的「还」读 huan）；拼不成的按它自己平时的算。
    ///
    /// 前面的字只用来确认冷僻的读音，不用来否定平时的读音：「搭配」后面打 gei，不能因为有「配给」（pei ji）
    /// 就说「给」不读 gei。
    pub fn in_context(&self, context: &str, word: &str, pinyin: &str) -> f64 {
        let own = self.share(word, pinyin);
        if own >= 1.0 {
            return own;
        }
        let mut before: Vec<char> = context.chars().rev().take(JOIN_CHARS).collect();
        before.reverse();
        (0..before.len())
            .filter_map(|from| self.joined(&before[from..], word, pinyin))
            .fold(own, f64::max)
    }

    /// 有几种读音的词：词库里它按 `pinyin` 这种读音自己那一条的频次（没有这种读音是 0）。
    /// 只有一种读音的是 None。
    pub fn lexicon_freq(&self, word: &str, pinyin: &str) -> Option<f64> {
        if self.all(word, pinyin).len() < 2 {
            return None;
        }
        let query: Vec<SyllableQuery> = pinyin.split_whitespace().filter_map(query_of).collect();
        let mut freq = 0.0f64;
        self.lexicon.visit(&query, false, &mut |w, f| {
            if w == word {
                freq = freq.max(f);
            }
        });
        Some(freq)
    }

    /// 有没有多音字。没有的词（大多数）不用查读音。
    fn polyphonic(&self, word: &str) -> bool {
        word.chars().any(|ch| self.lexicon.char_readings(ch).len() > 1)
    }

    /// 词库里 `word` 的各种读音和有多常用，最常用的在前（一样多时按拼音的先后）；只有一种、查不到时是空的。
    fn all(&self, word: &str, pinyin: &str) -> Arc<[(String, f64)]> {
        if !self.polyphonic(word) {
            return Arc::from([]);
        }
        if let Some(found) = self.words.read().ok().and_then(|w| w.get(word).cloned()) {
            return found;
        }
        let chars: Vec<char> = word.chars().collect();
        let (all, sure) = if chars.len() == 1 {
            let named = |r: &CharReading| (text_of(r.id).to_string(), f64::from(r.weight));
            (self.lexicon.char_readings(chars[0]).iter().map(named).collect(), true)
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
                if readings.len() < 2 {
                    query_of(t).into_iter().collect()
                } else {
                    readings
                        .iter()
                        .map(|r| SyllableQuery::Full { id: r.id, erhua: false })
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
                    .map(|k| text_of(k.id))
                    .collect::<Vec<_>>()
                    .join(" ");
                match found.iter_mut().find(|f| f.0 == reading) {
                    Some(f) => f.1 = f.1.max(entry.freq),
                    None => found.push((reading, entry.freq)),
                }
            }
        };
        let lens: Vec<usize> = options.iter().map(Vec::len).collect();
        if lens.iter().product::<usize>() <= COMBOS_MAX {
            each_combo(&lens, |at| {
                let query: Vec<SyllableQuery> = at.iter().zip(&options).map(|(&i, o)| o[i]).collect();
                look_up(&query);
            });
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

fn text_of(id: SyllableId) -> &'static str {
    syllable::SYLLABLES[usize::from(id)]
}

/// 打的这个音节（可以只有声母）对得上这个字的哪几种读音，最常用的在前。一模一样的优先，
/// 没有才看模糊音（`zong` 的「中」）。
fn fitting<'a>(typed: &'a str, readings: &'a [CharReading]) -> impl Iterator<Item = &'a CharReading> {
    let fuzzy = !readings.iter().any(|r| fits_syllable(typed, text_of(r.id), false));
    readings.iter().filter(move |r| fits_syllable(typed, text_of(r.id), fuzzy))
}

/// 每一列各取一个，所有的组合挨个给 `f`：`lens` 是各列有几个，给的是各列取第几个。
fn each_combo(lens: &[usize], mut f: impl FnMut(&[usize])) {
    let mut at = vec![0usize; lens.len()];
    loop {
        f(&at);
        // 进位到下一种组合
        let Some(next) = (0..at.len()).find(|&i| at[i] + 1 < lens[i]) else {
            break;
        };
        at[next] += 1;
        at[..next].fill(0);
    }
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
        return reading.starts_with(typed.to_ascii_lowercase().as_str());
    }
    fuzzy
        && match (syllable::id_of(typed), syllable::id_of(reading)) {
            (Some(a), Some(b)) => syllable::fuzzy_groups_between(a, b).is_some(),
            _ => false,
        }
}

/// 候选上的拼音 `typed`（音节用空格隔开，可以只打了声母）是不是 `reading` 这种读音。模糊音对得上的也算；
/// 音节数不一样（儿化、拼音写得不一样）时看不出来，当成是。
pub(crate) fn same_reading(typed: &str, reading: &str) -> bool {
    let typed: Vec<&str> = typed.split_whitespace().collect();
    let reading: Vec<&str> = reading.split_whitespace().collect();
    typed.len() != reading.len() || typed.iter().zip(&reading).all(|(t, r)| fits_syllable(t, r, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::MemoryLexicon;

    fn readings(tsv: &str) -> Readings {
        Readings::new(Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()))
    }

    #[test]
    fn single_char_readings_sort_by_use() {
        let r = readings("hu\t和\t41260\nhe\t和\t6252031\nhuo\t和\t4126\nhuo\t或\t8967870\n");
        assert_eq!(r.of("和", "he").other, None, "最常用的读音就是字本身");
        assert_eq!(r.of("和", "huo").other.as_deref(), Some("huo"));
        assert_eq!(r.of("和", "he").others().collect::<Vec<_>>(), ["hu", "huo"]);
        // 只打了声母：对得上的里面最常用的
        assert_eq!(r.of("和", "h").other, None);
        // 只有一种读音、词库里没有的字
        assert_eq!(r.of("或", "huo"), Reading::default());
        assert_eq!(r.of("霜", "shuang"), Reading::default());
        // 词库里没有的读音，打全了单独算
        assert_eq!(r.of("和", "hai").other.as_deref(), Some("hai"));
        assert_eq!(r.of("和", "").other, None);
        assert_eq!(r.lexicon_freq("和", "he"), Some(6252031.0));
        assert_eq!(r.lexicon_freq("和", "huo"), Some(4126.0));
        assert_eq!(r.lexicon_freq("和", "hai"), Some(0.0));
        assert_eq!(r.lexicon_freq("或", "huo"), None);
    }

    #[test]
    fn words_decide_how_common_a_reading_is() {
        // 单字自己的频次不分读音（雾凇的「长」「得」）：看用到它的词
        let r = readings("chang\t长\t100\nzhang\t长\t100\nchang cheng\t长城\t300\nxiao zhang\t校长\t100\ncheng\t城\t50\nxiao\t校\t9\n");
        assert_eq!(r.of("长", "chang").other, None);
        assert_eq!(r.of("长", "zhang").other.as_deref(), Some("zhang"));
        assert_eq!(r.share("长", "chang"), 1.0);
        assert_eq!(r.share("长", "zhang"), 0.5);
        // 词库自己那一条的频次照实给
        assert_eq!(r.lexicon_freq("长", "zhang"), Some(100.0));
    }

    #[test]
    fn same_reading_allows_abbreviations_and_fuzzy_sounds() {
        assert!(same_reading("tong hang", "tong hang"));
        assert!(same_reading("tong h", "tong hang") && same_reading("t h", "tong hang"));
        assert!(!same_reading("tong xing", "tong hang") && !same_reading("t x", "tong hang"));
        assert!(same_reading("zong", "zhong"), "模糊音");
        assert!(same_reading("wanr", "wan er"), "对不齐的看不出来");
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
        let r = readings("hai\t还\t1000\nhuan\t还\t60\nhuan\t换\t900\ntong hang\t同行\t300\ntong xing\t同行\t30\ntong\t同\t1\nhang\t行\t1\nxing\t行\t1\n");
        assert_eq!(r.share("还", "hai"), 1.0);
        assert!((r.share("还", "huan") - 0.06).abs() < 1e-6);
        assert_eq!(r.share("换", "huan"), 1.0);
        assert_eq!(r.share("还", "ma"), 1.0, "对不上的不当成冷读音");
        assert_eq!(r.share("同行", "tong hang"), 1.0);
        assert!((r.share("同行", "tong xing") - 0.1).abs() < 1e-6);
        assert_eq!(r.share("同行", "t h"), 1.0);
    }

    #[test]
    fn text_before_the_cursor_confirms_a_rare_reading() {
        let r = readings(concat!(
            "cha\t差\t900\nchai\t差\t10\nchu\t出\t500\nchu chai\t出差\t80\n",
            "gei\t给\t900\nji\t给\t2\npei\t配\t50\npei ji\t配给\t3\nda\t搭\t20\n",
            "shui\t睡\t90\nzhe\t着\t900\nzhao\t着\t50\nshui zhe\t睡着\t40\nshui zhao\t睡着\t20\n",
            "shou\t受\t90\nbu\t不\t900\nle\t了\t900\nliao\t了\t3\nshou bu liao\t受不了\t70\n",
        ));
        let before = |s: &str| s.chars().collect::<Vec<char>>();
        // 词里怎么读就怎么算
        assert_eq!(r.joined(&before("出"), "差", "chai"), Some(1.0));
        assert_eq!(r.joined(&before("出"), "差", "cha"), Some(0.0));
        assert_eq!(r.joined(&before("睡"), "着", "zhao"), Some(0.5));
        assert_eq!(r.joined(&before("给"), "差", "chai"), None, "不是词");
        assert_eq!(r.joined(&before("出"), "出", "chu"), None, "只有一种读音");
        // 冷僻的读音：和前面的字拼得成词才算常用，前面最多看三个字
        assert_eq!(r.in_context("明天我要出", "差", "chai"), 1.0);
        assert!(r.in_context("这个有点", "差", "chai") < 0.2);
        assert!(r.in_context("", "差", "chai") < 0.2);
        assert_eq!(r.in_context("真的受不", "了", "liao"), 1.0);
        assert_eq!(r.in_context("他睡", "着", "zhao"), 0.5);
        // 平时的读音不会因为前面拼得出别的读法被否定：「搭配」后面的「给」
        assert_eq!(r.in_context("没见过的搭配", "给", "gei"), 1.0);
    }
}
