//! 设置策略、`wowtype.conf` 读取/写回与设置项 LWW 合并。
//!
//! 设置契约在 `spec/config.json`：`defs()` 在编译期嵌入、首次调用时解析，每项的
//! `sync` 决定是否跨设备同步（设计 §11）。读取规则见 spec 的 `readRules`，合并规则
//! 见设计 §10.4：同一键取 `updated_ms` 最大的，时间相同按 `device_id` 字典序（大的赢）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::datasync::snapshot::SettingEntry;

const CONFIG_JSON: &str = include_str!("../../../spec/config.json");

/// 一个设置项的定义（来自 `spec/config.json`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingDef {
    pub key: String,
    pub kind: SettingKind,
    pub default: String,
    /// 当前平台的默认值（`platformDefault`），没有时用 [`SettingDef::default`]。
    pub platform_default: Option<String>,
    /// 是否跨设备同步。
    pub sync: bool,
    /// 有这一项的端。
    pub platforms: Vec<String>,
}

/// 设置项的类型与约束。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Int { min: i64, max: i64 },
    Enum(Vec<String>),
    Key,
    Text,
}

/// 上传基线里一个键上次同步出去的值。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineEntry {
    pub value: Option<String>,
    pub updated_ms: u64,
    pub device_id: String,
}

/// 解析 `spec/config.json` 的 `settings`，结果缓存。
pub fn defs() -> &'static [SettingDef] {
    static DEFS: OnceLock<Vec<SettingDef>> = OnceLock::new();
    DEFS.get_or_init(|| {
        parse_defs(CONFIG_JSON)
            .unwrap_or_else(|err| panic!("spec/config.json 的设置项有问题：{err}"))
    })
}

fn parse_defs(json: &str) -> Result<Vec<SettingDef>, String> {
    let root: Value = serde_json::from_str(json).map_err(|err| format!("JSON 不合法：{err}"))?;
    let settings = root
        .get("settings")
        .and_then(Value::as_array)
        .ok_or_else(|| "没有 settings 数组".to_string())?;
    settings.iter().map(parse_def).collect()
}

fn parse_def(value: &Value) -> Result<SettingDef, String> {
    let key = value
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| "设置项没有 key".to_string())?
        .to_string();
    let kind = match value.get("type").and_then(Value::as_str) {
        Some("bool") => SettingKind::Bool,
        Some("int") => SettingKind::Int {
            min: value
                .get("min")
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("{key} 没有 min"))?,
            max: value
                .get("max")
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("{key} 没有 max"))?,
        },
        Some("enum") => {
            let items = value
                .get("values")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("{key} 没有 values"))?;
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                let enum_value = item
                    .as_str()
                    .or_else(|| item.get("value").and_then(Value::as_str))
                    .ok_or_else(|| format!("{key} 的枚举值没有 value"))?;
                values.push(enum_value.to_string());
            }
            SettingKind::Enum(values)
        }
        Some("key") => SettingKind::Key,
        Some("string") => SettingKind::Text,
        Some(other) => return Err(format!("{key} 的类型 {other} 不认识")),
        None => return Err(format!("{key} 没有 type")),
    };
    let default = value
        .get("default")
        .map(file_value)
        .ok_or_else(|| format!("{key} 没有 default"))?;
    let platform_default = value
        .get("platformDefault")
        .and_then(Value::as_object)
        .and_then(|defaults| platform_end().and_then(|end| defaults.get(end)))
        .map(file_value);
    let sync = value
        .get("sync")
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("{key} 没有布尔 sync"))?;
    let platforms = value
        .get("platforms")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{key} 没有 platforms"))?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    Ok(SettingDef {
        key,
        kind,
        default,
        platform_default,
        sync,
        platforms,
    })
}

/// 规格里的值写成 `wowtype.conf` 的样子。
fn file_value(value: &Value) -> String {
    match value {
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// 当前平台在 `platformDefault` 里用的端名。
fn platform_end() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("macos")
    } else if cfg!(target_os = "windows") {
        Some("windows")
    } else {
        None
    }
}

/// 这一端有没有这个设置项（设计 §11：没有的键忽略，不因为云端有就写进去）。
pub(crate) fn applies_to_platform(def: &SettingDef) -> bool {
    #[cfg(target_os = "macos")]
    {
        def.platforms.iter().any(|end| end == "macos")
    }
    #[cfg(target_os = "windows")]
    {
        def.platforms.iter().any(|end| end == "windows")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        def.platforms
            .iter()
            .any(|end| end == "fcitx5" || end == "settings")
    }
}

/// 读 `wowtype.conf`：只取顶层 `键=值`，`[分组]` 里的不取；去掉两边的空白、
/// 双引号以及 `\\`、`\"`、`\n` 转义。同名键后出现的覆盖先出现的。
pub fn read_conf(text: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::new();
    let mut in_group = false;
    for line in text.lines() {
        let start = line.trim_start();
        if start.starts_with('[') {
            in_group = true;
            continue;
        }
        if in_group || start.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        values.insert(key.to_string(), unquote_value(value.trim()));
    }
    values
}

/// 去掉两边双引号并还原 `\\`、`\"`、`\n`（和 fcitx5 写文件的转义对应）。
fn unquote_value(value: &str) -> String {
    if value.len() < 2 || !value.starts_with('"') || !value.ends_with('"') {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() - 2);
    let mut escaped = false;
    for c in value[1..value.len() - 1].chars() {
        if escaped {
            out.push(if c == 'n' { '\n' } else { c });
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// 把原始值规范成写进快照的值。缺省、非法或等于默认值时返回 `None`。
///
/// - `bool`：只认 `True` / `False`（区分大小写）；
/// - `int`：十进制，超出 `min`–`max` 夹到边上；
/// - `enum`：只认 `values` 里的原值（区分大小写）；
/// - `key` / `text`：去掉两边空白。
pub fn normalize(def: &SettingDef, raw: Option<&str>) -> Option<String> {
    let canonical = canonical_value(def, raw?)?;
    let default = def.platform_default.as_deref().unwrap_or(&def.default);
    (canonical != default).then_some(canonical)
}

/// 按类型校验并规范化一个值，但**不**把「等于默认值」折成 `None`。
///
/// 云端快照里的值要先用它校验：非法值跳过，超范围的数字夹到边上。和 [`normalize`]
/// 的区别是这里能区分「非法」和「合法但等于默认」。
pub fn canonical_value(def: &SettingDef, raw: &str) -> Option<String> {
    let raw = raw.trim();
    match &def.kind {
        SettingKind::Bool => matches!(raw, "True" | "False").then(|| raw.to_string()),
        SettingKind::Int { min, max } => {
            Some(raw.parse::<i64>().ok()?.clamp(*min, *max).to_string())
        }
        SettingKind::Enum(values) => values
            .iter()
            .any(|value| value == raw)
            .then(|| raw.to_string()),
        SettingKind::Key | SettingKind::Text => Some(raw.to_string()),
    }
}

/// 校验云端快照里的设置项：非法的条目跳过并返回警告，数字超范围时夹到边上，
/// 合法但等于默认值的值折成 `None`（删除/恢复默认）。
///
/// 一台设备写过一条坏设置（例如 `PageSize=abc`）不能把整次配置下载拖垮；跳过它，
/// 同一键里较早的合法值仍然可以胜出。
pub(crate) fn sanitize_cloud(entries: &[SettingEntry]) -> (Vec<SettingEntry>, Vec<String>) {
    let mut clean = Vec::with_capacity(entries.len());
    let mut warnings = Vec::new();
    for entry in entries {
        let Some(def) = defs().iter().find(|def| def.key == entry.key) else {
            // 未知键交给 merge_settings 忽略，不产生警告（可能是新版本写的）。
            continue;
        };
        if !def.sync || !applies_to_platform(def) {
            // 不同步/本端没有的键也不参与合并。
            continue;
        }
        let value = match entry.value.as_deref() {
            None => None,
            Some(raw) => match canonical_value(def, raw) {
                Some(canonical) => {
                    let default = def.platform_default.as_deref().unwrap_or(&def.default);
                    (canonical != default).then_some(canonical)
                }
                None => {
                    warnings.push(format!("跳过云端设置 {}：值 {:?} 不合法", entry.key, raw));
                    continue;
                }
            },
        };
        clean.push(SettingEntry {
            key: entry.key.clone(),
            value,
            updated_ms: entry.updated_ms,
            device_id: entry.device_id.clone(),
        });
    }
    (clean, warnings)
}

/// 只改顶层键：`Some(v)` 替换/插入，`None` 删除；注释、分组、未知键和行序原样保留。
///
/// 新键插在第一个 `[分组]` 之前，没有分组时追加到文件末尾。输出统一用 `\n`。
pub fn write_conf(text: &str, changes: &BTreeMap<String, Option<String>>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut insert_at = None;
    let mut in_group = false;
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            if insert_at.is_none() {
                insert_at = Some(lines.len());
            }
            in_group = true;
            lines.push(line.to_string());
            continue;
        }
        if !in_group {
            if let Some((key, _)) = line.split_once('=') {
                let key = key.trim();
                if let Some(change) = changes.get(key) {
                    match change {
                        Some(value) => {
                            // 顶层的第一个同名行换成新值，后面的重复行丢掉。
                            if seen.insert(key.to_string()) {
                                lines.push(format!("{key}={}", format_value(key, value)));
                            }
                            continue;
                        }
                        // 删除顶层的同名行；分组里的不动。
                        None => continue,
                    }
                }
            }
        }
        lines.push(line.to_string());
    }

    let insertions: Vec<String> = changes
        .iter()
        .filter_map(|(key, change)| {
            let value = change.as_ref()?;
            if seen.contains(key) {
                return None;
            }
            Some(format!("{key}={}", format_value(key, value)))
        })
        .collect();
    if !insertions.is_empty() {
        let at = insert_at.unwrap_or(lines.len());
        for (offset, line) in insertions.into_iter().enumerate() {
            lines.insert(at + offset, line);
        }
    }

    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// 值按类型加引号/转义：文本和快捷键可能带引号、反斜杠、换行或两边空白。
fn format_value(key: &str, value: &str) -> String {
    match defs()
        .iter()
        .find(|def| def.key == key)
        .map(|def| &def.kind)
    {
        Some(SettingKind::Text) | Some(SettingKind::Key) | None => quote_value(value),
        _ => value.to_string(),
    }
}

/// 和 fcitx5、Linux 设置界面写文件时一样的引号规则：已经有外层引号、带换行、
/// 或前后有空白的值加双引号并转义，读回来还是它。
fn quote_value(value: &str) -> String {
    let already_quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
    if already_quoted || value.contains('\n') || value.trim() != value {
        let escaped = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

/// 按设计 §10.4 合并云端设置项。
///
/// 每个键取云端 `updated_ms` 最大的条目，同时间按 `device_id` 字典序（大的赢）。
/// 只处理本端有、且 `sync = true` 的键；返回要写入本地的键→值，以及
/// 「本地相对基线有未上传修改，且云端胜者与本地不同」的冲突键（按键排序）。
pub fn merge_settings(
    local_baseline: &BTreeMap<String, BaselineEntry>,
    local_current: &BTreeMap<String, Option<String>>,
    cloud: &[SettingEntry],
) -> (BTreeMap<String, Option<String>>, Vec<String>) {
    let mut winners: BTreeMap<&str, &SettingEntry> = BTreeMap::new();
    for entry in cloud {
        let Some(def) = defs().iter().find(|def| def.key == entry.key) else {
            continue;
        };
        if !def.sync || !applies_to_platform(def) {
            continue;
        }
        match winners.get(entry.key.as_str()) {
            Some(current) => {
                let wins = entry.updated_ms > current.updated_ms
                    || (entry.updated_ms == current.updated_ms
                        && entry.device_id > current.device_id);
                if wins {
                    winners.insert(entry.key.as_str(), entry);
                }
            }
            None => {
                winners.insert(entry.key.as_str(), entry);
            }
        }
    }

    let mut merged = BTreeMap::new();
    let mut conflicts = Vec::new();
    for (key, winner) in winners {
        let local_value = local_current.get(key).cloned().flatten();
        let baseline_value = local_baseline
            .get(key)
            .and_then(|entry| entry.value.clone());
        if local_value != baseline_value && local_value != winner.value {
            conflicts.push(key.to_string());
        }
        merged.insert(key.to_string(), winner.value.clone());
    }
    (merged, conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(key: &str) -> &'static SettingDef {
        defs()
            .iter()
            .find(|d| d.key == key)
            .unwrap_or_else(|| panic!("spec/config.json 里没有设置项 {key}"))
    }

    fn effective_default(def: &SettingDef) -> String {
        def.platform_default
            .clone()
            .unwrap_or_else(|| def.default.clone())
    }

    /// 按 spec 的读法得到的「生效值」：`normalize` 有值用值，`None` 回默认。
    fn effective(text: &str, key: &str) -> String {
        let def = def(key);
        normalize(def, read_conf(text).get(key).map(String::as_str))
            .unwrap_or_else(|| effective_default(def))
    }

    fn baseline_map(
        entries: &[(&str, Option<&str>, u64, &str)],
    ) -> BTreeMap<String, BaselineEntry> {
        entries
            .iter()
            .map(|(key, value, updated_ms, device_id)| {
                (
                    (*key).to_string(),
                    BaselineEntry {
                        value: value.map(str::to_string),
                        updated_ms: *updated_ms,
                        device_id: (*device_id).to_string(),
                    },
                )
            })
            .collect()
    }

    fn current_map(entries: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.map(str::to_string)))
            .collect()
    }

    fn entry(key: &str, value: Option<&str>, updated_ms: u64, device_id: &str) -> SettingEntry {
        SettingEntry {
            key: key.to_string(),
            value: value.map(str::to_string),
            updated_ms,
            device_id: device_id.to_string(),
        }
    }

    /// spec/config.json 的 `readRules.cases`（`$comment` 说明三端都跑），
    /// 用三端都有的键对照「生效值」。例子里的值写的是读出来以后的样子。
    #[test]
    fn reads_spec_cases() {
        let cases: &[(&str, &[(&str, &str)])] = &[
            (
                "TypoCorrection=false\nTraditional=1\nFuzzy=yes",
                &[
                    ("TypoCorrection", "True"),
                    ("Traditional", "False"),
                    ("Fuzzy", "False"),
                ],
            ),
            (
                "TypoCorrection=False\nTraditional=True",
                &[("TypoCorrection", "False"), ("Traditional", "True")],
            ),
            (
                "ShuangpinScheme=xiaohe\nCandidateLayout=vertical\nShiftToggle=left",
                &[
                    ("ShuangpinScheme", "Ziranma"),
                    ("CandidateLayout", "Horizontal"),
                    ("ShiftToggle", "Both"),
                ],
            ),
            (
                "ShuangpinScheme=Xiaohe\nCandidateLayout=Vertical\nShiftToggle=Left",
                &[
                    ("ShuangpinScheme", "Xiaohe"),
                    ("CandidateLayout", "Vertical"),
                    ("ShiftToggle", "Left"),
                ],
            ),
            (
                "ShuangpinScheme=Dvorak\nTranslateTarget=EN\nSelectKeys=semicolon",
                &[
                    ("ShuangpinScheme", "Ziranma"),
                    ("TranslateTarget", "en"),
                    ("SelectKeys", "Off"),
                ],
            ),
            ("ArrowKeys=caret", &[("ArrowKeys", "Candidates")]),
            ("ArrowKeys=Caret", &[("ArrowKeys", "Caret")]),
            (
                "PageSize=abc\nTranslateIdleMinutes=",
                &[("PageSize", "9"), ("TranslateIdleMinutes", "5")],
            ),
            (
                "PageSize=12\nTranslateIdleMinutes=-3",
                &[("PageSize", "9"), ("TranslateIdleMinutes", "0")],
            ),
            (
                "PageSize=5\n\n[Hotkey]\nPageSize=4\nTraditional=True",
                &[("PageSize", "5"), ("Traditional", "False")],
            ),
            (
                "[Hotkey]\nTranslateLocal=False\nTranslateBaseUrl=https://a/v1",
                &[("TranslateLocal", "True"), ("TranslateBaseUrl", "")],
            ),
            (
                "Lexicon=\"/Users/me/词库 \\\"新\\\"\\\\v2.tsv\"",
                &[("Lexicon", "/Users/me/词库 \"新\"\\v2.tsv")],
            ),
            ("Lexicon=  /a/b.tsv  ", &[("Lexicon", "/a/b.tsv")]),
            (
                "  TypoCorrection = False\nPageSize\t=\t5",
                &[("TypoCorrection", "False"), ("PageSize", "5")],
            ),
        ];
        for (file, expect) in cases {
            for &(key, want) in *expect {
                assert_eq!(effective(file, key), want, "文件 {file:?} 的 {key}");
            }
        }
    }

    /// `normalize` 把缺省/非法/等于默认值都折成 `None`（读取时回默认值）。
    #[test]
    fn normalize_returns_none_for_defaults_and_invalid() {
        assert_eq!(normalize(def("TypoCorrection"), Some("false")), None);
        assert_eq!(normalize(def("Traditional"), Some("1")), None);
        assert_eq!(normalize(def("Fuzzy"), Some("yes")), None);
        assert_eq!(normalize(def("TypoCorrection"), None), None);
        assert_eq!(normalize(def("Traditional"), Some("False")), None);
    }

    #[test]
    fn read_conf_takes_top_level_only_and_trims() {
        let text =
            "  TypoCorrection = False\nPageSize\t=\t5\nUnknown=x\n[Hotkey]\nPageSize=4\nTraditional=True\n";
        let map = read_conf(text);
        assert_eq!(map.get("TypoCorrection").map(String::as_str), Some("False"));
        assert_eq!(map.get("PageSize").map(String::as_str), Some("5"));
        assert_eq!(map.get("Unknown").map(String::as_str), Some("x"));
        assert!(!map.contains_key("Traditional"), "[分组] 里的不算");
    }

    #[test]
    fn read_conf_unquotes_and_unescapes() {
        // 文件原文：Lexicon="/Users/me/词库 \"新\"\\v2.tsv"
        let map = read_conf("Lexicon=\"/Users/me/词库 \\\"新\\\"\\\\v2.tsv\"");
        assert_eq!(
            map.get("Lexicon").map(String::as_str),
            Some("/Users/me/词库 \"新\"\\v2.tsv")
        );

        // \n 还原成换行；反斜杠、引号也还原。
        let map = read_conf("Lexicon=\"a\\\\b\\\"c\\nd\"");
        assert_eq!(map.get("Lexicon").map(String::as_str), Some("a\\b\"c\nd"));
    }

    #[test]
    fn normalize_clamps_ints_like_out_of_range_cases() {
        let page = def("PageSize");
        assert_eq!(normalize(page, Some("2")), Some("3".into()));
        assert_eq!(normalize(page, Some("12")), None, "夹到 9，等于默认值");
        assert_eq!(normalize(page, Some("9")), None);
        assert_eq!(normalize(page, Some("abc")), None);
        assert_eq!(normalize(page, Some("")), None);
        assert_eq!(normalize(page, None), None);

        let idle = def("TranslateIdleMinutes");
        assert_eq!(normalize(idle, Some("-3")), Some("0".into()));
        assert_eq!(normalize(idle, Some("300")), Some("240".into()));
        assert_eq!(normalize(idle, Some("5")), None);
    }

    #[test]
    fn normalize_handles_every_kind() {
        let typo = def("TypoCorrection");
        assert_eq!(normalize(typo, Some("True")), None);
        assert_eq!(normalize(typo, Some("False")), Some("False".into()));
        assert_eq!(normalize(typo, Some("true")), None);

        let scheme = def("ShuangpinScheme");
        assert_eq!(normalize(scheme, Some("Xiaohe")), Some("Xiaohe".into()));
        assert_eq!(normalize(scheme, Some("xiaohe")), None);

        let lexicon = def("Lexicon");
        assert_eq!(normalize(lexicon, Some("  /a  ")), Some("/a".into()));
        assert_eq!(normalize(lexicon, Some("   ")), None);

        let toggle = def("ToggleKey");
        assert_eq!(normalize(toggle, Some("")), None);
        assert_eq!(
            normalize(toggle, Some("Control+Shift+space")),
            Some("Control+Shift+space".into())
        );
    }

    #[test]
    fn keeps_comments_and_groups() {
        let text = "# hello\nPageSize=5\n\n[Hotkey]\nPageSize=4\nUnknown=x\n";
        let mut changes = BTreeMap::new();
        changes.insert("PageSize".into(), Some("7".into()));
        changes.insert("Fuzzy".into(), Some("True".into()));
        let out = write_conf(text, &changes);
        assert!(out.contains("# hello"));
        assert!(out.contains("PageSize=7"));
        assert!(
            out.contains("[Hotkey]\nPageSize=4"),
            "分组里的 PageSize 不动"
        );
        assert!(out.contains("Unknown=x"));
        assert!(out.contains("Fuzzy=True"));
        assert!(out.ends_with('\n'));
    }

    #[test]
    fn write_conf_inserts_before_first_group_and_deletes_top_level_only() {
        let text = "# c\nPageSize=5\nOther=1\n[Hotkey]\nPageSize=4\n";
        let mut changes = BTreeMap::new();
        changes.insert("ArrowKeys".into(), Some("Candidates".into()));
        changes.insert("Fuzzy".into(), Some("True".into()));
        assert_eq!(
            write_conf(text, &changes),
            "# c\nPageSize=5\nOther=1\nArrowKeys=Candidates\nFuzzy=True\n[Hotkey]\nPageSize=4\n"
        );

        let mut deletes = BTreeMap::new();
        deletes.insert("PageSize".into(), None);
        assert_eq!(
            write_conf(text, &deletes),
            "# c\nOther=1\n[Hotkey]\nPageSize=4\n"
        );
    }

    #[test]
    fn write_conf_quotes_text_so_read_conf_roundtrips() {
        let value = "  a \"b\" \\c\nnext  ";
        let mut changes = BTreeMap::new();
        changes.insert("Lexicon".into(), Some(value.to_string()));
        let out = write_conf("", &changes);
        assert!(out.starts_with("Lexicon=\""));
        assert!(out.contains("\\\"b\\\""));
        assert!(out.contains("\\\\c"));
        assert_eq!(
            read_conf(&out).get("Lexicon").map(String::as_str),
            Some(value)
        );

        // 普通值（bool/int/enum/key）不加引号。
        let mut plain = BTreeMap::new();
        plain.insert("PageSize".into(), Some("7".into()));
        assert_eq!(write_conf("", &plain), "PageSize=7\n");
    }

    #[test]
    fn lww_and_conflicts() {
        let baseline = baseline_map(&[("PageSize", Some("9"), 100, "a")]);
        let current = current_map(&[("PageSize", Some("5"))]); // 本地改了
        let cloud = vec![entry("PageSize", Some("7"), 200, "b")];
        let (merged, conflicts) = merge_settings(&baseline, &current, &cloud);
        assert_eq!(merged.get("PageSize"), Some(&Some("7".into())));
        assert_eq!(conflicts, vec!["PageSize"]);
    }

    #[test]
    fn merge_picks_newest_then_largest_device_and_honours_null() {
        let cloud = vec![
            entry("PageSize", Some("5"), 100, "a"),
            entry("PageSize", Some("6"), 100, "b"), // 同时间：b > a
            entry("Fuzzy", None, 200, "a"),         // null = 删除，回默认
        ];
        let (merged, conflicts) = merge_settings(&BTreeMap::new(), &BTreeMap::new(), &cloud);
        assert_eq!(merged.get("PageSize"), Some(&Some("6".into())));
        assert_eq!(merged.get("Fuzzy"), Some(&None::<String>));
        assert!(conflicts.is_empty());
    }

    #[test]
    fn conflict_needs_a_local_change_that_the_cloud_does_not_match() {
        // 本地改了，云端胜者恰好也是本地这个值：不用报冲突。
        let baseline = baseline_map(&[("PageSize", Some("9"), 100, "a")]);
        let current = current_map(&[("PageSize", Some("7"))]);
        let cloud = vec![entry("PageSize", Some("7"), 200, "b")];
        let (merged, conflicts) = merge_settings(&baseline, &current, &cloud);
        assert!(conflicts.is_empty());
        assert_eq!(merged.get("PageSize"), Some(&Some("7".into())));

        // 基线里没有这个键：本地非默认也算未上传的修改。
        let cloud = vec![entry("PageSize", Some("8"), 200, "b")];
        let (_, conflicts) = merge_settings(&BTreeMap::new(), &current, &cloud);
        assert_eq!(conflicts, vec!["PageSize"]);

        // 本地没改：不报冲突。
        let (_, conflicts) = merge_settings(&baseline, &baseline_as_current(&baseline), &cloud);
        assert!(conflicts.is_empty());
    }

    fn baseline_as_current(
        baseline: &BTreeMap<String, BaselineEntry>,
    ) -> BTreeMap<String, Option<String>> {
        baseline
            .iter()
            .map(|(key, entry)| (key.clone(), entry.value.clone()))
            .collect()
    }

    #[test]
    fn merge_ignores_local_only_and_unknown_cloud_keys() {
        let cloud = vec![
            entry("TypingStats", Some("True"), 200, "a"), // sync = false
            entry("BogusKey", Some("x"), 200, "a"),
        ];
        let (merged, conflicts) = merge_settings(&BTreeMap::new(), &BTreeMap::new(), &cloud);
        assert!(merged.is_empty());
        assert!(conflicts.is_empty());
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn merge_ignores_keys_this_platform_does_not_have() {
        let cloud = vec![entry("CandidateFontSize", Some("20"), 200, "a")];
        let (merged, _) = merge_settings(&BTreeMap::new(), &BTreeMap::new(), &cloud);
        assert!(merged.is_empty());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn merge_includes_keys_this_platform_has() {
        let cloud = vec![entry("CandidateFontSize", Some("20"), 200, "a")];
        let (merged, _) = merge_settings(&BTreeMap::new(), &BTreeMap::new(), &cloud);
        assert_eq!(merged.get("CandidateFontSize"), Some(&Some("20".into())));
    }

    #[test]
    fn defs_parse_every_kind() {
        assert!(!defs().is_empty());

        let page = def("PageSize");
        assert_eq!(page.kind, SettingKind::Int { min: 3, max: 9 });
        assert_eq!(page.default, "9");
        assert!(page.sync);
        assert_eq!(
            page.platforms,
            vec![
                "fcitx5".to_string(),
                "settings".to_string(),
                "macos".to_string(),
                "windows".to_string()
            ]
        );

        assert_eq!(
            def("CandidateLayout").kind,
            SettingKind::Enum(vec!["Horizontal".to_string(), "Vertical".to_string()])
        );
        assert_eq!(
            def("InputScheme").kind,
            SettingKind::Enum(vec![
                "Quanpin".to_string(),
                "Shuangpin".to_string(),
                "Wubi86".to_string()
            ])
        );
        assert_eq!(def("TypoCorrection").kind, SettingKind::Bool);
        assert_eq!(def("TypoCorrection").default, "True");
        assert_eq!(def("VoiceKey").kind, SettingKind::Key);
        assert_eq!(def("VoiceKey").default, "Alt_R");
        assert_eq!(def("Lexicon").kind, SettingKind::Text);
        assert!(!def("Lexicon").sync);
    }

    /// 每个设置项都必须在 spec 里写 `sync`，`defs()` 的解析结果要和 spec 一致。
    #[test]
    fn every_setting_declares_sync() {
        let spec: serde_json::Value =
            serde_json::from_str(CONFIG_JSON).expect("spec/config.json 是合法 JSON");
        let settings = spec["settings"].as_array().expect("settings 是数组");
        assert!(!settings.is_empty());
        let by_key: BTreeMap<&str, &SettingDef> =
            defs().iter().map(|d| (d.key.as_str(), d)).collect();
        assert_eq!(by_key.len(), settings.len());
        for setting in settings {
            let key = setting["key"].as_str().expect("设置项有 key");
            let sync = setting["sync"]
                .as_bool()
                .unwrap_or_else(|| panic!("{key} 没有布尔 sync"));
            assert_eq!(by_key[key].sync, sync, "{key}");
        }
    }

    /// 设计 §11 的同步/本机清单；防止 spec 的 `sync` 和设计漂移。
    #[test]
    fn sync_policy_matches_design() {
        let sync: &[&str] = &[
            "CandidateLayout",
            "ArrowKeys",
            "PageSize",
            "CandidateFontSize",
            "PageKeysMinusEqual",
            "PageKeysBracket",
            "PageKeysCommaPeriod",
            "PageKeysTab",
            "Fuzzy",
            "FuzzyZh",
            "FuzzyCh",
            "FuzzySh",
            "FuzzyNL",
            "FuzzyFH",
            "FuzzyRL",
            "FuzzyAn",
            "FuzzyEn",
            "FuzzyIn",
            "FuzzyIan",
            "FuzzyUan",
            "FuzzyUn",
            "FuzzyAnAi",
            "FuzzyHuangWang",
            "FuzzyUnIong",
            "FuzzyEngOng",
            "TypoCorrection",
            "RareExtChars",
            "InputScheme",
            "ShuangpinScheme",
            "ShuangpinShowKeys",
            "ShuangpinAbbrev",
            "WubiAutoCommit",
            "WubiHint",
            "InlineSpaceSeparator",
            "ShiftToggle",
            "InitialMode",
            "WindowMode",
            "Traditional",
            "PunctuationStyle",
            "SelectKeys",
            "PickChar",
            "AutoPairPunct",
            "Association",
            "DateTime",
            "Calculator",
            "Toolbar",
            "ClipboardHistory",
            "AutoSpace",
            "AutoSpaceLetters",
            "AutoSpaceDigits",
            "Voice",
            "VoiceSilenceTimeout",
            "VoiceCopy",
            "EmojiSuggest",
            "Translate",
            "TranslateTarget",
            "TranslateFormal",
            "TranslateOneShot",
            "TranslateLocal",
            "TranslateIdleMinutes",
            "TranslateBaseUrl",
            "TranslateModel",
            "CheckUpdate",
            "BetaUpdates",
            "SettingsTheme",
            "SettingsAccent",
        ];
        let local: &[&str] = &[
            "Lexicon",
            "TranslateLocalModel",
            "TranslateLlamaServer",
            "VoiceKey",
            "EmojiKey",
            "ToggleKey",
            "TranslateModeKey",
            "ClipboardSync",
            "ClipboardSyncLan",
            "ClipboardSyncRelayUrl",
            "ClipboardSyncDeviceName",
            "ClipboardSyncPaste",
            "TypingStats",
            "DeveloperMode",
        ];

        for key in sync {
            assert!(def(key).sync, "{key} 应该同步");
        }
        for key in local {
            assert!(!def(key).sync, "{key} 应该只在本机");
        }

        let mut expected: Vec<&str> = sync.iter().chain(local).copied().collect();
        expected.sort_unstable();
        let mut actual: Vec<&str> = defs().iter().map(|d| d.key.as_str()).collect();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }

    #[test]
    fn platform_default_is_resolved_for_this_platform() {
        let emoji = def("EmojiKey");
        #[cfg(target_os = "macos")]
        {
            assert_eq!(emoji.platform_default.as_deref(), Some("Control+period"));
            assert_eq!(normalize(emoji, Some("Control+period")), None);
            assert_eq!(
                normalize(emoji, Some("Super+period")),
                Some("Super+period".into())
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(emoji.platform_default.as_deref(), Some("Control+period"));
            assert_eq!(normalize(emoji, Some("Control+period")), None);
            assert_eq!(
                normalize(emoji, Some("Super+period")),
                Some("Super+period".into())
            );
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            assert_eq!(emoji.platform_default, None);
            assert_eq!(normalize(emoji, Some("Super+period")), None);
            assert_eq!(
                normalize(emoji, Some("Control+period")),
                Some("Control+period".into())
            );
        }
    }
}
