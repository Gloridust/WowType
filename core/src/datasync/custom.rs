//! 自定义词（`custom.tsv`）的差量、墓碑与合并。
//!
//! `custom.tsv` 没有时间戳，跨设备同步靠 [`diff_local`] 对照本地基线（上次同步的快照）
//! 补出 `updated_ms`/`deleted_ms`，再用 [`merge`] 按「时间新的赢、同时间设备 id 大的赢」
//! 合并。规则见 `docs/superpowers/specs/2026-12-09-webdav-data-sync-design.md` §10.3。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use crate::datasync::snapshot::CustomWord;

/// 解析 `custom.tsv`：一行 `编码<TAB>词[<TAB>频次]`。
///
/// 空行和 `#` 注释行跳过。词里的 `\n`/`\t` 转义原样保留（不反转义，上屏时才处理）。
/// 频次列可以缺失或非法，解析不出来就当 `None`；`order` 按收下的行序从 0.0 递增，
/// 时间戳一律归零，等 [`diff_local`] 补。
pub fn parse_tsv(text: &str) -> Vec<CustomWord> {
    parse_rows(text)
        .into_iter()
        .enumerate()
        .map(|(order, row)| CustomWord {
            code: row.code.to_string(),
            word: row.word.to_string(),
            freq: row.freq,
            order: order as f64,
            updated_ms: 0,
            deleted_ms: None,
            device_id: String::new(),
        })
        .collect()
}

/// 把合并后的词写成 `custom.tsv`：按 `order` 升序、同 `order` 按 `word` 字典序。
///
/// 墓碑不写回文件。本地没变的词（按 `word` 匹配，编码和频次都相同）保留
/// `local_text` 里原来的第三列（可能是空、非法或别的写法）；新词和改过的词写快照里的
/// `freq`，没有就只写两列。
pub fn to_tsv(entries: &[CustomWord], local_text: &str) -> String {
    let local: HashMap<&str, Row> = parse_rows(local_text)
        .into_iter()
        .map(|row| (row.word, row))
        .collect();
    let mut ordered: Vec<&CustomWord> = entries.iter().filter(|entry| !is_deleted(entry)).collect();
    ordered.sort_by(|a, b| {
        a.order
            .total_cmp(&b.order)
            .then_with(|| a.word.cmp(&b.word))
    });

    let mut out = String::new();
    for entry in ordered {
        out.push_str(&entry.code);
        out.push('\t');
        out.push_str(&entry.word);
        let unchanged = local
            .get(entry.word.as_str())
            .filter(|row| row.code == entry.code.as_str() && row.freq == entry.freq);
        match unchanged {
            // 本地没变：原样保留第三列（没有就不写）。
            Some(row) => {
                if let Some(raw) = row.raw_freq {
                    out.push('\t');
                    out.push_str(raw);
                }
            }
            // 新词/改动词：用快照里的频次，没有就只写两列。
            None => {
                if let Some(freq) = entry.freq {
                    out.push('\t');
                    out.push_str(&freq.to_string());
                }
            }
        }
        out.push('\n');
    }
    out
}

/// 用本地当前文件对照基线，补出本机的变化。
///
/// - 新增：`updated_ms = now_ms`、`device_id`、`order = max+1`；
/// - 改了编码/频次：`updated_ms = now_ms`，`order` 沿用基线；
/// - 删了基线里有的词：`deleted_ms = updated_ms = now_ms`，保留编码/频次/order；
/// - 没变：沿用基线的 `updated_ms`/`order`/`device_id`；
/// - 基线为空（第一次同步）：本机所有词都当最老，`updated_ms = 0`，order 按文件序。
///
/// 基线里已经死掉的墓碑原样带出来，供后续快照继续传播。结果按 order/word 排序。
pub fn diff_local(
    local: &[CustomWord],
    baseline: &[CustomWord],
    now_ms: u64,
    device_id: &str,
) -> Vec<CustomWord> {
    if baseline.is_empty() {
        return local
            .iter()
            .enumerate()
            .map(|(order, entry)| CustomWord {
                code: entry.code.clone(),
                word: entry.word.clone(),
                freq: entry.freq,
                order: order as f64,
                updated_ms: 0,
                deleted_ms: None,
                device_id: device_id.to_string(),
            })
            .collect();
    }

    let baseline_by_word: HashMap<&str, &CustomWord> = baseline
        .iter()
        .map(|entry| (entry.word.as_str(), entry))
        .collect();
    let local_words: HashSet<&str> = local.iter().map(|entry| entry.word.as_str()).collect();
    // 新增词的顺序接在基线最大 order 后面；同一批新增按本机文件序递增。
    let mut next_order = baseline
        .iter()
        .map(|entry| entry.order)
        .fold(f64::NEG_INFINITY, f64::max)
        + 1.0;

    let mut diff = Vec::with_capacity(local.len() + baseline.len());
    for entry in local {
        let Some(base) = baseline_by_word.get(entry.word.as_str()) else {
            diff.push(CustomWord {
                order: next_order,
                updated_ms: now_ms,
                deleted_ms: None,
                device_id: device_id.to_string(),
                ..entry.clone()
            });
            next_order += 1.0;
            continue;
        };
        if !is_deleted(base) && base.code == entry.code && base.freq == entry.freq {
            // 没变：沿用基线的时间/顺序/设备。
            diff.push(CustomWord {
                order: base.order,
                updated_ms: base.updated_ms,
                deleted_ms: None,
                device_id: base.device_id.clone(),
                ..entry.clone()
            });
        } else {
            // 改了编码/频次，或者基线里是墓碑而本机又加回来了：算本机的新修改。
            diff.push(CustomWord {
                order: base.order,
                updated_ms: now_ms,
                deleted_ms: None,
                device_id: device_id.to_string(),
                ..entry.clone()
            });
        }
    }

    for base in baseline {
        if local_words.contains(base.word.as_str()) {
            continue;
        }
        if is_deleted(base) {
            // 已经死掉的墓碑原样保留。
            diff.push(base.clone());
        } else {
            // 本机删掉的词：记墓碑，order 沿用。
            diff.push(CustomWord {
                updated_ms: now_ms,
                deleted_ms: Some(now_ms),
                device_id: device_id.to_string(),
                ..base.clone()
            });
        }
    }

    diff.sort_by(|a, b| {
        a.order
            .total_cmp(&b.order)
            .then_with(|| a.word.cmp(&b.word))
    });
    diff
}

/// 合并本地差量和云端所有快照里的自定义词。
///
/// 按 `word` 去重，`updated_ms` 大的赢；时间相同按 `device_id` 字典序（大的赢）。
/// 胜者的 `deleted_ms >= updated_ms` 表示删除，墓碑保留在结果里供后续快照传播。
/// 输出按 `order` 升序、同 order 按 `word`。
pub fn merge(local: Vec<CustomWord>, cloud: Vec<CustomWord>) -> Vec<CustomWord> {
    let mut winners: HashMap<String, CustomWord> = HashMap::new();
    for entry in local.into_iter().chain(cloud) {
        match winners.entry(entry.word.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(entry);
            }
            Entry::Occupied(mut slot) => {
                let current = slot.get();
                let wins = entry.updated_ms > current.updated_ms
                    || (entry.updated_ms == current.updated_ms
                        && entry.device_id > current.device_id);
                if wins {
                    slot.insert(entry);
                }
            }
        }
    }

    let mut merged: Vec<CustomWord> = winners.into_values().collect();
    merged.sort_by(|a, b| {
        a.order
            .total_cmp(&b.order)
            .then_with(|| a.word.cmp(&b.word))
    });
    merged
}

/// 一行里解析出来的字段。`raw_freq` 保留第三列原文，供 [`to_tsv`] 原样写回。
struct Row<'a> {
    code: &'a str,
    word: &'a str,
    freq: Option<f64>,
    raw_freq: Option<&'a str>,
}

fn parse_rows(text: &str) -> Vec<Row<'_>> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.split('\t');
        let (Some(code), Some(word)) = (cols.next(), cols.next()) else {
            continue;
        };
        if code.is_empty() || word.is_empty() {
            continue;
        }
        let raw_freq = cols.next();
        rows.push(Row {
            code,
            word,
            freq: raw_freq.and_then(parse_freq),
            raw_freq,
        });
    }
    rows
}

/// 频次列：空、非法或非有限值都当没有。负数保留（文件里写什么就同步什么）。
fn parse_freq(text: &str) -> Option<f64> {
    let freq = text.trim().parse::<f64>().ok()?;
    freq.is_finite().then_some(freq)
}

/// 胜者已经删除（墓碑）：`deleted_ms` 不早于 `updated_ms`。
fn is_deleted(entry: &CustomWord) -> bool {
    entry
        .deleted_ms
        .is_some_and(|deleted_ms| deleted_ms >= entry.updated_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::snapshot::CustomWord;

    /// 本机解析出来的词（`parse_tsv` 的产物）。
    fn cw(code: &str, word: &str, freq: Option<f64>, order: f64) -> CustomWord {
        CustomWord {
            code: code.into(),
            word: word.into(),
            freq,
            order,
            updated_ms: 0,
            deleted_ms: None,
            device_id: String::new(),
        }
    }

    /// 快照/基线里的词，显式带时间、墓碑和来源设备。
    fn timed(
        code: &str,
        word: &str,
        freq: Option<f64>,
        order: f64,
        updated_ms: u64,
        deleted_ms: Option<u64>,
        device_id: &str,
    ) -> CustomWord {
        CustomWord {
            code: code.into(),
            word: word.into(),
            freq,
            order,
            updated_ms,
            deleted_ms,
            device_id: device_id.into(),
        }
    }

    #[test]
    fn first_sync_local_is_oldest() {
        let local = parse_tsv("mail\thello@example.com\nzi jie\t字节跳动\n");
        let baseline = vec![];
        let diff = diff_local(&local, &baseline, 5000, "dev-a");
        assert!(diff
            .iter()
            .all(|e| e.updated_ms == 0 && e.device_id == "dev-a"));
        let cloud = vec![CustomWord {
            word: "字节跳动".into(),
            deleted_ms: Some(1),
            updated_ms: 1,
            device_id: "dev-b".into(),
            ..local[1].clone()
        }];
        let merged = merge(diff, cloud);
        assert!(!merged
            .iter()
            .any(|e| e.word == "字节跳动" && e.deleted_ms.is_none()));
    }

    #[test]
    fn tombstones_and_ties() {
        let a = CustomWord {
            code: "x".into(),
            word: "w".into(),
            freq: None,
            order: 0.0,
            updated_ms: 100,
            deleted_ms: None,
            device_id: "a".into(),
        };
        let b = CustomWord {
            deleted_ms: Some(100),
            updated_ms: 100,
            device_id: "b".into(),
            ..a.clone()
        };
        let merged = merge(vec![a], vec![b]);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].deleted_ms.is_some());
    }

    #[test]
    fn parse_preserves_order_escapes_and_optional_freq() {
        let words = parse_tsv(
            "# 注释行\n\nmail\thello@example.com\t5000000\nesc\ta\\nb\\tc\tbad\nplain\t无频次\n",
        );
        assert_eq!(words.len(), 3);
        // order 按文件里收下的行序，从 0 开始。
        assert_eq!(
            words.iter().map(|w| w.order).collect::<Vec<_>>(),
            [0.0, 1.0, 2.0]
        );
        assert_eq!(words[0].code, "mail");
        assert_eq!(words[0].word, "hello@example.com");
        assert_eq!(words[0].freq, Some(5_000_000.0));
        // 词里的转义原样保留，不反转义。
        assert_eq!(words[1].word, "a\\nb\\tc");
        assert_eq!(words[1].freq, None);
        assert_eq!(words[2].code, "plain");
        assert_eq!(words[2].freq, None);
        for word in &words {
            assert_eq!(word.updated_ms, 0);
            assert_eq!(word.device_id, "");
            assert_eq!(word.deleted_ms, None);
        }
    }

    #[test]
    fn to_tsv_sorts_and_keeps_untouched_freq_column() {
        let local =
            "ni hao\t你好\t123\nzi jie\t字节跳动\nmail\thello@example.com\t5000000\nbad\t坏频次\txyz\n";
        let entries = vec![
            // 别的设备合并进来的新词。
            timed("new", "新词", Some(42.0), 0.0, 9, None, "dev-b"),
            // 本地没变：保留原来的第三列（哪怕写法不标准）。
            timed("ni hao", "你好", Some(123.0), 1.0, 9, None, "dev-b"),
            // 本地没变且没有第三列：仍不写频次。
            timed("zi jie", "字节跳动", None, 2.0, 9, None, "dev-b"),
            // 本地频次变了：写快照里的频次。
            timed(
                "mail",
                "hello@example.com",
                Some(7.0),
                3.0,
                9,
                None,
                "dev-b",
            ),
            // 本地频次非法（解析成 None）且没变：原样保留非法列。
            timed("bad", "坏频次", None, 4.0, 9, None, "dev-b"),
        ];
        assert_eq!(
            to_tsv(&entries, local),
            "new\t新词\t42\n\
             ni hao\t你好\t123\n\
             zi jie\t字节跳动\n\
             mail\thello@example.com\t7\n\
             bad\t坏频次\txyz\n"
        );
    }

    #[test]
    fn to_tsv_skips_tombstones_but_writes_readded_words() {
        let entries = vec![
            // deleted_ms < updated_ms：后来又被加回来，算活着。
            timed("a", "活", None, 0.0, 100, Some(50), "d"),
            timed("b", "死", None, 1.0, 100, Some(100), "d"),
        ];
        assert_eq!(to_tsv(&entries, ""), "a\t活\n");
    }

    #[test]
    fn diff_add_change_delete_and_noop() {
        let now = 5000;
        let baseline = vec![
            timed("ni hao", "你好", Some(5_000_000.0), 0.0, 100, None, "old"),
            timed("jiu ci", "旧词", None, 1.0, 100, None, "old"),
            timed("bao liu", "保留", Some(2.0), 2.0, 100, None, "old"),
        ];
        let local = vec![
            cw("ni hao", "你好", Some(5_000_000.0), 0.0), // 没变
            cw("bao", "保留", Some(2.0), 2.0),            // 改了编码
            cw("xin ci", "新词", Some(1.0), 3.0),         // 新增
        ];
        let diff = diff_local(&local, &baseline, now, "me");
        let find = |word: &str| diff.iter().find(|e| e.word == word).unwrap();

        let unchanged = find("你好");
        assert_eq!(
            (
                unchanged.updated_ms,
                unchanged.device_id.as_str(),
                unchanged.order
            ),
            (100, "old", 0.0)
        );
        assert_eq!(unchanged.deleted_ms, None);

        let changed = find("保留");
        assert_eq!(
            (
                changed.updated_ms,
                changed.device_id.as_str(),
                changed.order
            ),
            (now, "me", 2.0)
        );
        assert_eq!(changed.code, "bao");
        assert_eq!(changed.deleted_ms, None);

        let added = find("新词");
        assert_eq!(
            (added.updated_ms, added.device_id.as_str(), added.order),
            (now, "me", 3.0)
        );
        assert_eq!(added.deleted_ms, None);

        // 基线里有、本地删了的词：墓碑，order 沿用。
        let deleted = find("旧词");
        assert_eq!(
            (
                deleted.updated_ms,
                deleted.deleted_ms,
                deleted.device_id.as_str(),
                deleted.order,
            ),
            (now, Some(now), "me", 1.0)
        );
    }

    #[test]
    fn diff_keeps_existing_tombstones_and_first_sync_uses_file_order() {
        let baseline = vec![
            timed("a", "甲", None, 0.0, 100, None, "old"),
            timed("b", "已删", None, 1.0, 100, Some(100), "old"),
        ];
        let local = vec![cw("a", "甲", None, 0.0)];
        let diff = diff_local(&local, &baseline, 5000, "me");
        let kept = diff.iter().find(|e| e.word == "已删").unwrap();
        // 已经死掉的基线墓碑原样保留，不再刷时间。
        assert_eq!(
            (
                kept.updated_ms,
                kept.deleted_ms,
                kept.device_id.as_str(),
                kept.order
            ),
            (100, Some(100), "old", 1.0)
        );
        assert_eq!(diff.len(), 2);

        // 第一次同步：order 按文件行序，时间归零。
        let local = parse_tsv("b\t乙\t7\na\t甲\n");
        let diff = diff_local(&local, &[], 5000, "dev");
        assert_eq!(
            diff.iter()
                .map(|e| (e.code.as_str(), e.order))
                .collect::<Vec<_>>(),
            [("b", 0.0), ("a", 1.0)]
        );
        assert_eq!(diff[0].freq, Some(7.0));
        assert!(diff
            .iter()
            .all(|e| e.updated_ms == 0 && e.device_id == "dev" && e.deleted_ms.is_none()));
    }

    #[test]
    fn merge_takes_latest_and_sorts_by_order() {
        let local = vec![
            timed("x", "w1", Some(1.0), 5.0, 100, None, "a"),
            timed("y", "w2", Some(1.0), 1.0, 100, None, "a"),
        ];
        let cloud = vec![
            timed("x", "w1", Some(2.0), 5.0, 200, None, "b"),
            timed("y", "w2", Some(9.0), 1.0, 100, None, "a"),
            timed("z", "w3", None, 0.0, 300, None, "c"),
        ];
        let merged = merge(local, cloud);
        assert_eq!(
            merged.iter().map(|e| e.word.as_str()).collect::<Vec<_>>(),
            ["w3", "w2", "w1"]
        );
        assert_eq!(merged[0].freq, None);
        assert_eq!(merged[1].freq, Some(1.0), "同时间同设备，先到的留下");
        assert_eq!(merged[2].freq, Some(2.0), "时间新的赢");
    }

    #[test]
    fn merge_newer_tombstone_wins_over_older_live_word() {
        let live = timed("a", "词", Some(1.0), 0.0, 100, None, "a");
        let tomb = timed("a", "词", Some(1.0), 0.0, 200, Some(200), "b");
        let merged = merge(vec![live], vec![tomb]);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            (
                merged[0].updated_ms,
                merged[0].deleted_ms,
                merged[0].device_id.as_str()
            ),
            (200, Some(200), "b")
        );
    }
}
