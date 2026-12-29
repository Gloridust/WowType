//! 移动端九宫格（T9）多路径拼音展开与候选聚合。
//!
//! 相比单路径贪心切分，本模块针对同一串九宫格数字展开多条合法汉语拼音路径，
//! 交由 `wowtype-core` 的完整词库 + 语言模型（`words.lm` / `nnlm.bin`）联合打分并去重重排，
//! 显著提升 `64426`（你好/米糕）、`94664486`（中国）等高歧义数字串的首选命中率。

use std::collections::{HashMap, HashSet};

/// 标准普通话合法拼音音节表（高频音节靠前，用于路径优先级）。
const VALID_SYLLABLES: &[&str] = &[
    "de", "shi", "wo", "ni", "bu", "le", "zai", "ren", "you", "ta",
    "zhe", "zhong", "da", "wei", "shang", "ge", "guo", "he", "yi", "dao",
    "shuo", "men", "hui", "ke", "yao", "jiu", "chu", "ye", "neng", "hao",
    "lai", "dui", "xia", "nian", "sheng", "zi", "tian", "qi", "ming", "jin",
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

/// 将字母映射为 T9 数字键（`2`–`9`），其余字符原样返回。
pub fn char_to_digit(c: u8) -> u8 {
    match c.to_ascii_lowercase() {
        b'a' | b'b' | b'c' => b'2',
        b'd' | b'e' | b'f' => b'3',
        b'g' | b'h' | b'i' => b'4',
        b'j' | b'k' | b'l' => b'5',
        b'm' | b'n' | b'o' => b'6',
        b'p' | b'q' | b'r' | b's' => b'7',
        b't' | b'u' | b'v' => b'8',
        b'w' | b'x' | b'y' | b'z' => b'9',
        other => other,
    }
}

/// 将拼音串转换为对应的 T9 数字串。
pub fn to_digits(s: &str) -> String {
    s.bytes().map(|b| char_to_digit(b) as char).collect()
}

struct T9Tables {
    exact: HashMap<String, Vec<&'static str>>,
    prefix: HashMap<String, Vec<String>>,
}

fn tables() -> &'static T9Tables {
    static T: std::sync::OnceLock<T9Tables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut exact: HashMap<String, Vec<&'static str>> = HashMap::new();
        let mut prefix: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen_syl = HashSet::new();
        for &syl in VALID_SYLLABLES {
            if !seen_syl.insert(syl) {
                continue;
            }
            let d = to_digits(syl);
            exact.entry(d.clone()).or_default().push(syl);
            for len in 1..=d.len() {
                let key = d[..len].to_string();
                let pref = syl[..len].to_string();
                let list = prefix.entry(key).or_default();
                if !list.contains(&pref) {
                    list.push(pref);
                }
            }
        }
        T9Tables { exact, prefix }
    })
}

/// 返回九宫格左侧音节筛选栏候选（完整音节优先，其次合法前缀）。
pub fn leading_syllables(digits: &str, limit: usize) -> Vec<String> {
    if digits.is_empty() || limit == 0 {
        return Vec::new();
    }
    let tbl = tables();
    let mut out = Vec::with_capacity(limit);
    let max_len = digits.len().min(6);
    for len in (1..=max_len).rev() {
        let sub = &digits[..len];
        if sub.contains('\'') {
            continue;
        }
        if let Some(list) = tbl.exact.get(sub) {
            for &s in list {
                let st = s.to_string();
                if !out.contains(&st) {
                    out.push(st);
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
    }
    let pref_len = digits.len().min(2);
    if let Some(list) = tbl.prefix.get(&digits[..pref_len]) {
        for p in list {
            if !out.contains(p) {
                out.push(p.clone());
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

/// 针对九宫格数字串展开最多 `max_paths` 条高优先合法拼音路径（束搜索剪枝）。
pub fn expand_pinyin_paths(digits: &str, max_paths: usize) -> Vec<String> {
    if digits.is_empty() || max_paths == 0 {
        return Vec::new();
    }
    let tbl = tables();
    let bytes = digits.as_bytes();
    let n = bytes.len();

    // 状态：(已拼拼音, 惩罚分，越低越优)
    let mut dp: Vec<Vec<(String, i32)>> = vec![Vec::new(); n + 1];
    dp[0].push((String::new(), 0));

    let beam = max_paths.max(6) * 2;

    for i in 0..n {
        if dp[i].is_empty() {
            continue;
        }
        let mut states = dp[i].clone();
        states.sort_by_key(|(_, cost)| *cost);
        states.truncate(beam);

        if bytes[i] == b'\'' {
            for (p, cost) in &states {
                let mut next = p.clone();
                if !next.ends_with('\'') {
                    next.push('\'');
                }
                dp[i + 1].push((next, *cost));
            }
            continue;
        }

        let max_len = (n - i).min(6);
        let mut matched_exact = false;
        for len in (1..=max_len).rev() {
            let sub = &digits[i..i + len];
            if sub.contains('\'') {
                continue;
            }
            if let Some(list) = tbl.exact.get(sub) {
                matched_exact = true;
                for (rank, &syl) in list.iter().take(4).enumerate() {
                    // 优先更长音节（少切分）和高频音节
                    let step_cost = 10 + (rank as i32) * 3 - (len as i32) * 2;
                    for (p, cost) in &states {
                        let mut next = String::with_capacity(p.len() + syl.len() + 1);
                        next.push_str(p);
                        if !next.is_empty() && !next.ends_with('\'') {
                            next.push('\'');
                        }
                        next.push_str(syl);
                        dp[i + len].push((next, cost + step_cost));
                    }
                }
            }
        }

        // 尾部未打完音节时，允许用合法前缀收尾
        if i + max_len == n {
            for len in (1..=max_len).rev() {
                let sub = &digits[i..i + len];
                if sub.contains('\'') {
                    continue;
                }
                if let Some(list) = tbl.prefix.get(sub) {
                    for (rank, pref) in list.iter().take(3).enumerate() {
                        let step_cost = 25 + (rank as i32) * 4;
                        for (p, cost) in &states {
                            let mut next = String::with_capacity(p.len() + pref.len() + 1);
                            next.push_str(p);
                            if !next.is_empty() && !next.ends_with('\'') {
                                next.push('\'');
                            }
                            next.push_str(pref);
                            dp[n].push((next, cost + step_cost));
                        }
                    }
                    break;
                }
            }
        } else if !matched_exact {
            // 单字符兜底推进，避免死路
            let fallback = match bytes[i] {
                b'2' => "a",
                b'3' => "d",
                b'4' => "g",
                b'5' => "j",
                b'6' => "m",
                b'7' => "p",
                b'8' => "t",
                b'9' => "w",
                _ => "",
            };
            for (p, cost) in &states {
                let mut next = p.clone();
                next.push_str(fallback);
                dp[i + 1].push((next, cost + 40));
            }
        }
    }

    let mut finals = std::mem::take(&mut dp[n]);
    finals.sort_by_key(|(_, cost)| *cost);
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(max_paths);
    for (p, _) in finals {
        let clean = p.trim_matches('\'').to_string();
        if !clean.is_empty() && seen.insert(clean.clone()) {
            out.push(clean);
            if out.len() >= max_paths {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t9_expands_nihao_and_leading_syllables() {
        let syls = leading_syllables("64426", 8);
        assert!(syls.iter().any(|s| s == "ni"));
        assert!(syls.iter().any(|s| s == "mi"));
        let paths = expand_pinyin_paths("64426", 8);
        assert!(paths.iter().any(|p| p == "ni'hao"));
    }

    #[test]
    fn t9_handles_separator_and_empty_input() {
        assert!(leading_syllables("", 5).is_empty());
        assert!(expand_pinyin_paths("", 5).is_empty());
        let paths = expand_pinyin_paths("64'426", 8);
        assert!(paths.iter().any(|p| p == "ni'hao"));
    }
}
