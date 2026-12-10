#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env,
    fs,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::Manager;

mod updates;

static CONFIG_WRITE_LOCK: Mutex<()> = Mutex::new(());
static CUSTOM_WORDS_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkPolicyStatus {
    network_allowed: bool,
    message: Option<&'static str>,
}

fn check_network_setting(
    key: &str,
    value: &str,
    policy: wowtype_platform_policy::NetworkPolicy,
) -> Result<(), String> {
    let network_setting = matches!(key, "Translate" | "TranslateFormal" | "TranslateOneShot" | "CheckUpdate" | "BetaUpdates");
    if network_setting && value == "True" && !policy.allows_network() {
        return Err(wowtype_platform_policy::OFFLINE_MODE_MESSAGE.into());
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CandidateSettings {
    layout: String,
    page_size: u8,
    font_size: u8,
    arrow_keys: String,
    page_keys_minus_equal: bool,
    page_keys_bracket: bool,
    page_keys_comma_period: bool,
    page_keys_tab: bool,
    select_keys: String,
    pick_char: bool,
    association: bool,
    input_scheme: String,
    shuangpin_scheme: String,
    shuangpin_show_keys: bool,
    shuangpin_abbrev: bool,
    wubi_auto_commit: bool,
    wubi_hint: bool,
    shift_toggle: String,
    toggle_key: String,
    translate_mode_key: String,
    initial_mode: String,
    window_mode: String,
    traditional: bool,
    punctuation_style: String,
    fuzzy: bool,
    fuzzy_pairs: BTreeMap<String, bool>,
    typo_correction: bool,
    rare_ext_chars: bool,
    inline_space_separator: bool,
    auto_space: bool,
    auto_space_letters: bool,
    auto_space_digits: bool,
    auto_pair_punct: bool,
    date_time: bool,
    calculator: bool,
    toolbar: bool,
    clipboard_history: bool,
    emoji_suggest: bool,
    emoji_key: String,
    voice: bool,
    voice_key: String,
    voice_silence_timeout: u32,
    voice_copy: bool,
    translate: bool,
    translate_target: String,
    translate_formal: bool,
    translate_one_shot: bool,
    typing_stats: bool,
    check_update: bool,
    beta_updates: bool,
    settings_theme: String,
    settings_accent: String,
    font_size_editable: bool,
    platform: String,
}

impl Default for CandidateSettings {
    fn default() -> Self {
        Self {
            layout: "Horizontal".into(),
            page_size: 9,
            font_size: 17,
            arrow_keys: "Candidates".into(),
            page_keys_minus_equal: true,
            page_keys_bracket: false,
            page_keys_comma_period: false,
            page_keys_tab: false,
            select_keys: "Off".into(),
            pick_char: true,
            association: false,
            input_scheme: "Quanpin".into(),
            shuangpin_scheme: "Ziranma".into(),
            shuangpin_show_keys: false,
            shuangpin_abbrev: true,
            wubi_auto_commit: true,
            wubi_hint: true,
            shift_toggle: "Both".into(),
            toggle_key: String::new(),
            translate_mode_key: String::new(),
            initial_mode: "Chinese".into(),
            window_mode: "Same".into(),
            traditional: false,
            punctuation_style: "Fullwidth".into(),
            fuzzy: false,
            fuzzy_pairs: [
                ("FuzzyZh", true), ("FuzzyCh", true), ("FuzzySh", true), ("FuzzyNL", false),
                ("FuzzyFH", false), ("FuzzyRL", false), ("FuzzyAn", true), ("FuzzyEn", true),
                ("FuzzyIn", true), ("FuzzyIan", true), ("FuzzyUan", true), ("FuzzyUn", false),
                ("FuzzyAnAi", false), ("FuzzyHuangWang", false), ("FuzzyUnIong", false),
                ("FuzzyEngOng", false),
            ].into_iter().map(|(key, value)| (key.to_owned(), value)).collect(),
            typo_correction: true,
            rare_ext_chars: false,
            inline_space_separator: false,
            auto_space: false,
            auto_space_letters: true,
            auto_space_digits: true,
            auto_pair_punct: false,
            date_time: true,
            calculator: true,
            toolbar: true,
            clipboard_history: false,
            emoji_suggest: true,
            emoji_key: if cfg!(any(target_os = "macos", target_os = "windows")) {
                "Control+period".into()
            } else {
                "Super+period".into()
            },
            voice: true,
            voice_key: "Alt_R".into(),
            voice_silence_timeout: 1500,
            voice_copy: false,
            translate: false,
            translate_target: "en".into(),
            translate_formal: false,
            translate_one_shot: false,
            typing_stats: false,
            check_update: true,
            beta_updates: false,
            settings_theme: "System".into(),
            settings_accent: "Green".into(),
            font_size_editable: cfg!(any(target_os = "windows", target_os = "macos")),
            platform: env::consts::OS.into(),
        }
    }
}

fn config_path() -> Result<PathBuf, String> {
    if let Some(dir) = env::var_os("WOWTYPE_DATA_DIR") {
        return Ok(PathBuf::from(dir).join("wowtype.conf"));
    }
    #[cfg(target_os = "windows")]
    {
        let root = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?;
        return Ok(PathBuf::from(root).join("WowType").join("wowtype.conf"));
    }
    #[cfg(target_os = "macos")]
    {
        let home = env::var_os("HOME").ok_or("HOME is unavailable")?;
        return Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("WowType")
            .join("wowtype.conf"));
    }
    #[cfg(target_os = "linux")]
    {
        let root = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or("No configuration directory is available")?;
        return Ok(root
            .join("fcitx5")
            .join("conf")
            .join("wowtype.conf"));
    }
    #[allow(unreachable_code)]
    Err("This platform is not supported".into())
}

fn custom_words_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("WOWTYPE_CUSTOM") {
        return Ok(PathBuf::from(path));
    }
    Ok(data_dir()?.join("custom.tsv"))
}

fn data_dir() -> Result<PathBuf, String> {
    if let Some(dir) = env::var_os("WOWTYPE_DATA_DIR") {
        return Ok(PathBuf::from(dir));
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        let config = config_path()?;
        return config.parent().map(Path::to_path_buf).ok_or("Data directory is unavailable".into());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let root = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .ok_or("No data directory is available")?;
        return Ok(root.join("wowtype"));
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DailyStats {
    date: String,
    chars: u64,
    active_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StatsReport {
    enabled: bool,
    days: Vec<DailyStats>,
    total_chars: u64,
    active_ms: u64,
}

fn stats_paths() -> Result<(PathBuf, PathBuf), String> {
    let data = data_dir()?;
    Ok((data.join("stats.json"), data.join("stats.clear")))
}

fn read_clear_count(path: &Path) -> u64 {
    fs::read_to_string(path).ok().and_then(|value| value.trim().parse().ok()).unwrap_or(0)
}

#[tauri::command]
fn load_stats() -> Result<StatsReport, String> {
    let values = read_top_level(&config_path()?)?;
    let enabled = values.get("TypingStats").is_some_and(|value| value == "True");
    let (stats_file, clear_file) = stats_paths()?;
    let clear_count = read_clear_count(&clear_file);
    let raw = match fs::read(&stats_file) {
        Ok(bytes) if bytes.len() <= 16 * 1024 * 1024 => bytes,
        Ok(_) => Vec::new(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(_) => Vec::new(),
    };
    let document: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let active = document.get("cleared").and_then(Value::as_u64).unwrap_or(0) == clear_count;
    let entries = document.get("days").and_then(Value::as_object);
    let mut days = Vec::new();
    let mut total_chars = 0_u64;
    let mut active_ms = 0_u64;
    if active {
        if let Some(entries) = entries {
            for (date, data) in entries {
                if !valid_stats_date(date) { continue; }
                let chars = data.get("chars").and_then(Value::as_u64).unwrap_or(0);
                let time = data.get("activeMs").and_then(Value::as_u64).unwrap_or(0);
                total_chars = total_chars.saturating_add(chars);
                active_ms = active_ms.saturating_add(time);
                days.push(DailyStats { date: date.clone(), chars, active_ms: time });
            }
        }
    }
    days.sort_by(|a, b| b.date.cmp(&a.date));
    days.truncate(30);
    Ok(StatsReport { enabled, days, total_chars, active_ms })
}

fn valid_stats_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-'
        || !bytes.iter().enumerate().all(|(i, byte)| matches!(i, 4 | 7) || byte.is_ascii_digit()) {
        return false;
    }
    let year = value[0..4].parse::<u32>().ok();
    let month = value[5..7].parse::<u32>().ok();
    let day = value[8..10].parse::<u32>().ok();
    let (Some(year), Some(month), Some(day)) = (year, month, day) else { return false; };
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days_in_month).contains(&day)
}

#[tauri::command]
fn clear_stats() -> Result<(), String> {
    let (stats_file, clear_file) = stats_paths()?;
    let next = read_clear_count(&clear_file).wrapping_add(1).max(1);
    let parent = clear_file.parent().ok_or("Data directory is unavailable")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    writeln!(staged, "{next}").map_err(|error| error.to_string())?;
    staged.as_file().sync_all().map_err(|error| error.to_string())?;
    staged.persist(&clear_file).map_err(|error| error.error.to_string())?;
    for path in [&stats_file, &stats_file.with_extension("json.bad")] {
        match fs::remove_file(path) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct CustomWord {
    code: String,
    word: String,
    #[serde(default)]
    frequency: Option<String>,
    #[serde(default, deserialize_with = "deserialize_extra_columns")]
    extra_columns: Option<String>,
}

// Older clients may still send the original array representation.
fn deserialize_extra_columns<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Columns { Compact(String), Legacy(Vec<String>), None }
    Ok(match Columns::deserialize(deserializer)? {
        Columns::Compact(value) => Some(value),
        Columns::Legacy(values) if values.iter().any(|value| value.contains(['\t', '\n'])) => {
            return Err(serde::de::Error::custom("Invalid custom word column"));
        }
        Columns::Legacy(values) if !values.is_empty() => Some(values.join("\t")),
        Columns::Legacy(_) | Columns::None => None,
    })
}

#[derive(Debug, Serialize)]
struct CustomWordsSnapshot {
    #[serde(serialize_with = "serialize_visible_custom_words")]
    rows: Vec<CustomWord>,
    revision: Option<String>,
}

fn serialize_visible_custom_words<S: serde::Serializer>(rows: &[CustomWord], serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct VisibleWord<'a> {
        code: &'a str,
        word: &'a str,
    }
    serializer.collect_seq(rows.iter().map(|row| VisibleWord { code: &row.code, word: &row.word }))
}

// Track the bytes seen by the editor, even when an external tool preserves file times.
fn custom_words_revision(mut reader: impl Read) -> io::Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut reader, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn custom_words_path_revision(path: &Path) -> io::Result<String> {
    match fs::File::open(path) {
        Ok(file) => custom_words_revision(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok("missing".into()),
        Err(error) => Err(error),
    }
}

struct RevisionWriter<'a, W> {
    output: W,
    digest: &'a mut Sha256,
}

impl<W: Write> Write for RevisionWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.output.write(bytes)?;
        self.digest.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[tauri::command]
async fn open_custom_words_in_editor() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let path = custom_words_path()?;
        let path = if path.is_absolute() {
            path
        } else {
            env::current_dir().map_err(|error| error.to_string())?.join(path)
        };

        {
            let _guard = CUSTOM_WORDS_WRITE_LOCK.lock()
                .map_err(|_| "Custom word writer is unavailable")?;
            let parent = path.parent().ok_or("Custom word path has no parent")?;
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => file.write_all(CUSTOM_WORD_FILE_HEADER.as_bytes())
                    .map_err(|error| error.to_string())?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => {}
                Err(error) => return Err(error.to_string()),
            }
        }

        launch_custom_words_editor(&path)
    }).await.map_err(|error| error.to_string())?
}

#[cfg(target_os = "windows")]
fn launch_custom_words_editor(path: &Path) -> Result<(), String> {
    let system_root = env::var_os("SystemRoot").ok_or("Windows directory is unavailable")?;
    let editor = PathBuf::from(system_root).join("System32").join("notepad.exe");
    std::process::Command::new(editor).arg(path)
        .spawn().map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn launch_custom_words_editor(path: &Path) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open").arg("-e").arg(path)
        .status().map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(format!("TextEdit launch failed: {status}"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn launch_custom_words_editor(path: &Path) -> Result<(), String> {
    use gio::prelude::*;
    // 按纯文本选择程序，避免 .tsv 的默认文件关联打开电子表格。
    let editor = gio::AppInfo::default_for_type("text/plain", false)
        .ok_or("No default text editor is available")?;
    editor.launch(&[gio::File::for_path(path)], None::<&gio::AppLaunchContext>)
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn load_custom_words(known_revision: Option<String>) -> Result<Option<CustomWordsSnapshot>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        read_changed_custom_words(&custom_words_path()?, known_revision.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn read_changed_custom_words(path: &Path, known_revision: Option<&str>) -> Result<Option<CustomWordsSnapshot>, String> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((known_revision != Some("missing")).then(|| CustomWordsSnapshot {
                rows: Vec::new(),
                revision: Some("missing".into()),
            }));
        }
        Err(error) => return Err(error.to_string()),
    };

    if let Some(已知版本) = known_revision {
        let 当前版本 = custom_words_revision(&mut file).map_err(|error| error.to_string())?;
        if 当前版本 == 已知版本 {
            return Ok(None);
        }
        // 复用同一文件句柄。外部编辑器原子替换路径时，仍按实际读取的内容生成版本。
        file.rewind().map_err(|error| error.to_string())?;
    }

    let 词库快照 = read_custom_words_from(BufReader::new(file)).map_err(|error| error.to_string())?;
    Ok((known_revision.is_none() || 词库快照.revision.as_deref() != known_revision).then_some(词库快照))
}

#[cfg(test)]
fn read_custom_words_snapshot(path: &Path) -> Result<CustomWordsSnapshot, String> {
    read_changed_custom_words(path, None).map(|snapshot| snapshot.expect("unconditional word snapshot"))
}

#[cfg(test)]
fn read_custom_words(path: &Path) -> Result<Vec<CustomWord>, String> {
    read_custom_words_snapshot(path).map(|snapshot| snapshot.rows)
}

fn read_custom_words_from(mut reader: impl BufRead) -> io::Result<CustomWordsSnapshot> {
    let mut rows = Vec::new();
    let mut digest = Sha256::new();
    let mut line = String::new();
    let mut first = true;
    while reader.read_line(&mut line)? != 0 {
        digest.update(line.as_bytes());
        let content = custom_word_content(&line);
        let content = if first { content.strip_prefix('\u{feff}').unwrap_or(content) } else { content };
        if let Some(word) = parse_custom_word_line(content) {
            rows.push(word);
        }
        first = false;
        line.clear();
    }
    Ok(CustomWordsSnapshot { rows, revision: Some(format!("{:x}", digest.finalize())) })
}

fn dictionary_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("WOWTYPE_LEXICON") {
        candidates.push(PathBuf::from(path));
    }
    if let Ok(values) = config_path().and_then(|path| read_top_level(&path)) {
        if let Some(path) = values.get("Lexicon").filter(|path| !path.is_empty()) {
            candidates.push(PathBuf::from(path));
        }
    }
    if let Ok(directory) = data_dir() {
        candidates.push(directory.join("lexicon.tsv"));
    }
    #[cfg(target_os = "linux")]
    candidates.extend([
        PathBuf::from("/usr/share/wowtype/lexicon.tsv"),
        PathBuf::from("/usr/share/wowtype/demo_lexicon.tsv"),
    ]);
    #[cfg(target_os = "windows")]
    {
        if let Ok(executable) = env::current_exe() {
            if let Some(directory) = executable.parent() {
                candidates.push(directory.join("data/lexicon.tsv"));
            }
        }
        if let Some(directory) = env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(directory).join("WowType/data/lexicon.tsv"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(executable) = env::current_exe() {
            candidates.push(executable.with_file_name("../Resources/lexicon.tsv"));
        }
        if let Some(home) = env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join("Library/Input Methods/WowType.app/Contents/Resources/lexicon.tsv"));
        }
        candidates.push(PathBuf::from("/Library/Input Methods/WowType.app/Contents/Resources/lexicon.tsv"));
    }
    candidates
}

fn guess_new_custom_word(word: &str) -> Option<String> {
    let word = word.trim();
    if word.is_empty() || word.len() > 512 || word.contains(['\t', '\r', '\n']) {
        return None;
    }
    let lexicon = dictionary_candidates().into_iter().find_map(|path| fs::read(path).ok())?;
    wowtype_core::lexicon::guess_pinyin(&lexicon, word)
}

const RIME_ICE_URL: &str = "https://github.com/iDvel/rime-ice";
const WANXIANG_URL: &str = "https://github.com/amzxyz/rime_wanxiang";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DictionarySource {
    kind: &'static str,
    version: Option<String>,
    homepage: Option<&'static str>,
    author: Option<&'static str>,
    license: Option<&'static str>,
    license_text: Option<String>,
}

fn read_dictionary_license(path: &Path) -> Option<String> {
    let mut text = String::new();
    const LIMIT: u64 = 128 * 1024;
    if !fs::symlink_metadata(path).ok()?.file_type().is_file() { return None; }
    fs::File::open(path).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    let header = text.trim_start();
    (text.len() <= LIMIT as usize && [
        "GNU GENERAL PUBLIC LICENSE",
        "Creative Commons",
        "Attribution 4.0 International",
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/",
    ].iter().any(|prefix| header.starts_with(prefix))).then_some(text)
}

fn dictionary_source_at(path: &Path, license_path: Option<&Path>) -> DictionarySource {
    let marker = wowtype_core::datamark::read_marker(path);
    let known = marker.as_ref().and_then(|marker| {
        match (marker.name.as_str(), marker.source.split_whitespace().next()) {
            ("lexicon.tsv", Some("rime-ice")) => Some(("rimeIce", RIME_ICE_URL, "iDvel / rime-ice contributors", "GPL-3.0")),
            ("wanxiang/lexicon.tsv", Some("rime_wanxiang")) => Some(("wanxiang", WANXIANG_URL, "amzxyz", "CC BY 4.0")),
            _ => None,
        }
    });
    let (kind, homepage, author, license) = match known {
        Some((kind, homepage, author, license)) => (kind, Some(homepage), Some(author), Some(license)),
        None if path == Path::new("/usr/share/wowtype/demo_lexicon.tsv") => ("demo", None, None, None),
        None => ("unknown", None, None, None),
    };
    DictionarySource {
        kind, homepage, author, license,
        version: marker.map(|marker| marker.version),
        license_text: license.and_then(|_| license_path.and_then(read_dictionary_license)),
    }
}

fn readable_dictionary(path: &Path) -> bool {
    path.is_file() && fs::File::open(path).is_ok()
}

#[tauri::command]
async fn dictionary_sources() -> Result<Vec<DictionarySource>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut result = Vec::new();
        let extension = data_dir().ok().map(|path| path.join("dicts/wanxiang"));
        let primary = dictionary_candidates().into_iter().find(|path| readable_dictionary(path));
        if let Some(primary) = primary.as_deref() {
            let license = if primary == Path::new("/usr/share/wowtype/lexicon.tsv") {
                Some(PathBuf::from("/usr/share/doc/wowtype/copyright"))
            } else if extension.as_ref().is_some_and(|directory| directory.join("lexicon.tsv") == primary) {
                Some(primary.with_file_name("LICENSE"))
            } else {
                primary.parent().filter(|parent| {
                    let name = parent.file_name().and_then(|name| name.to_str());
                    (name == Some("Resources") && parent.ends_with("WowType.app/Contents/Resources"))
                        || (name == Some("data") && parent.ends_with("WowType/data"))
                }).map(|directory| directory.join("DATA-LICENSE"))
            };
            result.push(dictionary_source_at(primary, license.as_deref()));
        }
        if let Some(directory) = extension {
            let path = directory.join("lexicon.tsv");
            if readable_dictionary(&path) && primary.as_deref() != Some(path.as_path()) {
                let source = dictionary_source_at(&path, Some(&directory.join("LICENSE")));
                if source.kind == "wanxiang" {
                    result.push(source);
                }
            }
        }
        result
    }).await.map_err(|error| error.to_string())
}

#[tauri::command]
fn open_dictionary_homepage(kind: &str) -> Result<(), String> {
    wowtype_platform_policy::ensure_network_allowed().map_err(|error| error.to_string())?;
    let url = match kind {
        "rimeIce" => RIME_ICE_URL,
        "wanxiang" => WANXIANG_URL,
        _ => return Err("Unknown dictionary source".into()),
    };
    #[cfg(target_os = "windows")]
    let mut browser = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut browser = std::process::Command::new("/usr/bin/open");
    #[cfg(target_os = "linux")]
    let mut browser = std::process::Command::new("xdg-open");
    browser.arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null()).spawn().map(|_| ()).map_err(|error| error.to_string())
}

fn custom_word_fields(line: &str) -> Option<(&str, &str, std::str::Split<'_, char>)> {
    if line.is_empty() || line.starts_with('#') { return None; }
    let mut fields = line.split('\t');
    let code = fields.next()?.trim();
    let word = fields.next()?.trim();
    if code.is_empty() || word.is_empty() { return None; }
    Some((code, word, fields))
}

fn parse_custom_word_line(line: &str) -> Option<CustomWord> {
    let (code, word, _) = custom_word_fields(line)?;
    let mut fields = line.splitn(4, '\t');
    fields.next();
    fields.next();
    let frequency = fields.next().map(str::to_owned);
    let extra_columns = fields.next().map(str::to_owned);
    Some(CustomWord { code: code.to_owned(), word: word.to_owned(), frequency, extra_columns })
}

#[cfg(test)]
fn parse_custom_words(raw: &str) -> Vec<CustomWord> {
    raw.strip_prefix('\u{feff}').unwrap_or(raw).lines().filter_map(parse_custom_word_line).collect()
}

const CUSTOM_WORD_BACKUP_HEADER: &str = "# WowType custom words: code<TAB>word[<TAB>frequency]";

fn check_backup_word_code(code: &str, line: usize) -> Result<(), String> {
    // The backup reader trims codes before writing. A code cannot become a comment.
    if code.starts_with('#') {
        return Err(format!("invalid-backup-code:{line}"));
    }
    Ok(())
}

fn parse_custom_word_import(raw: &str) -> Result<Vec<CustomWord>, String> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let exported_backup = raw.lines().next() == Some(CUSTOM_WORD_BACKUP_HEADER);
    let mut incoming = Vec::<CustomWord>::new();
    let mut positions = BTreeMap::<&str, usize>::new();
    for (index, line) in raw.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') { continue; }
        let mut fields = line.splitn(4, '\t');
        let (Some(code), Some(word)) = (fields.next(), fields.next()) else { continue; };
        let code = code.trim();
        let word = word.trim();
        if code.is_empty() || word.is_empty() { continue; }
        if exported_backup {
            check_backup_word_code(code, index + 1)?;
        }
        let frequency = fields.next().map(str::to_owned);
        if !exported_backup && frequency.as_ref().is_some_and(|value| value.len() > 128) {
            return Err(format!("frequency-too-long:{}", index + 1));
        }
        let extra_columns = fields.next().map(str::to_owned);
        let entry = CustomWord { code: code.to_owned(), word: word.to_owned(), frequency, extra_columns };
        if exported_backup {
            incoming.push(entry);
        } else if let Some(&position) = positions.get(word) {
            incoming[position] = entry;
        } else {
            positions.insert(word, incoming.len());
            incoming.push(entry);
        }
    }
    if incoming.is_empty() { return Err("empty-import".into()); }
    if !exported_backup {
        for entry in &mut incoming {
            entry.code = validated_custom_word_code(entry)?;
        }
    }
    Ok(incoming)
}

#[tauri::command]
async fn export_custom_words(app: tauri::AppHandle) -> Result<String, String> {
    let directory = app.path().download_dir().map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        export_custom_words_at(&custom_words_path()?, &directory).map_err(|error| error.to_string())
    }).await.map_err(|error| error.to_string())?
}

fn export_custom_words_at(path: &Path, directory: &Path) -> io::Result<String> {
    let source = match fs::File::open(path) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    fs::create_dir_all(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut output = BufWriter::new(&mut staged);
        writeln!(output, "{CUSTOM_WORD_BACKUP_HEADER}")?;
        if let Some(source) = source {
            for (index, line) in BufReader::new(source).lines().enumerate() {
                let line = line?;
                let content = if index == 0 { line.strip_prefix('\u{feff}').unwrap_or(&line) } else { &line };
                if let Some((code, _, _)) = custom_word_fields(content) {
                    check_backup_word_code(code, index + 1)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                    // Keep the complete TSV row, including legacy codes and extra columns.
                    if content.ends_with('\r') {
                        writeln!(output, "{content}\r")?;
                    } else {
                        writeln!(output, "{content}")?;
                    }
                }
            }
        }
        output.flush()?;
    }
    staged.as_file().sync_all()?;
    for suffix in 0..u32::MAX {
        let name = if suffix == 0 { "wowtype-custom-words.tsv".into() }
            else { format!("wowtype-custom-words ({suffix}).tsv") };
        match staged.persist_noclobber(directory.join(&name)) {
            Ok(_) => return Ok(name),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => staged = error.file,
            Err(error) => return Err(error.error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "No unused dictionary backup name is available"))
}

fn merge_prepared_custom_word_import(
    mut existing: Vec<CustomWord>, incoming: Vec<CustomWord>,
) -> Vec<CustomWord> {
    let imported_words = incoming.iter().map(|entry| entry.word.as_str()).collect::<BTreeSet<_>>();
    existing.retain(|entry| !imported_words.contains(entry.word.as_str()));
    existing.extend(incoming);
    existing
}

#[cfg(test)]
fn merge_custom_word_import(existing: Vec<CustomWord>, raw: &str) -> Result<(Vec<CustomWord>, String), String> {
    let words = merge_prepared_custom_word_import(existing, parse_custom_word_import(raw)?);
    let serialized = serialize_custom_words(&words, words.len())?;
    Ok((words, serialized))
}

#[tauri::command]
async fn import_custom_words(contents: String) -> Result<CustomWordsSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path = custom_words_path().map_err(|_| "custom-word-import-read")?;
        let snapshot = import_custom_words_at(&path, &contents)?;
        reload_input_method_config();
        Ok(snapshot)
    }).await.map_err(|_| "custom-word-import-write")?
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CustomWordEdit {
    Add { word: String, code: String },
    Delete {
        word: String,
        #[serde(default, rename = "expectedRevision")]
        expected_revision: Option<String>,
    },
    Restore { word: String, lines: Vec<String> },
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct CustomWordEditResult {
    #[serde(serialize_with = "serialize_visible_custom_words")]
    rows: Vec<CustomWord>,
    removed: Vec<String>,
    source_revision: Option<String>,
    revision: Option<String>,
}

#[tauri::command]
async fn edit_custom_words(edit: CustomWordEdit) -> Result<CustomWordEditResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let edit = match edit {
            CustomWordEdit::Add { word, code } => {
                let code = if code.trim().is_empty() {
                    guess_new_custom_word(&word).ok_or("custom-word-code-required")?
                } else {
                    wowtype_core::lexicon::normalize_code(&code).ok_or("custom-word-code-invalid")?
                };
                CustomWordEdit::Add { word, code }
            }
            edit => edit,
        };
        let guard = CUSTOM_WORDS_WRITE_LOCK.lock().map_err(|_| "Custom word writer is unavailable")?;
        let result = edit_custom_words_at(&custom_words_path()?, edit)?;
        drop(guard);
        reload_input_method_config();
        Ok(result)
    }).await.map_err(|error| error.to_string())?
}

fn custom_word_content(line: &str) -> &str {
    line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(line)
}

fn edit_custom_words_at(path: &Path, edit: CustomWordEdit) -> Result<CustomWordEditResult, String> {
    let delete = matches!(edit, CustomWordEdit::Delete { .. });
    let restore = matches!(edit, CustomWordEdit::Restore { .. });
    let (word, new_entry, removed_lines, expected_revision) = match edit {
        CustomWordEdit::Add { word, code } => {
            let word = word.trim().to_owned();
            let entry = CustomWord { code, word: word.clone(), frequency: None, extra_columns: None };
            (word, vec![entry], vec![], None)
        }
        CustomWordEdit::Delete { word, expected_revision } => (word, vec![], vec![], expected_revision),
        CustomWordEdit::Restore { word, lines } => (word, vec![], lines, None),
    };
    // Undo uses the original TSV, including legacy codes and optional columns.
    // A restore request may only append rows for the deleted word.
    if word.is_empty() || word.contains(['\t', '\r', '\n'])
        || (restore && removed_lines.is_empty())
        || removed_lines.iter().any(|line| {
            let content = custom_word_content(line);
            content.contains('\n') || custom_word_fields(content).map(|(_, entry, _)| entry) != Some(word.as_str())
        })
    {
        return Err("Invalid custom word edit".into());
    }
    if let Some(expected) = expected_revision.as_deref() {
        // Reject stale selections before creating or writing the replacement file.
        if custom_words_path_revision(path).map_err(|error| error.to_string())? != expected {
            return Err("custom-word-edit-conflict".into());
        }
    }
    let serialized = validate_custom_words(&new_entry)?;
    let rows = if restore {
        removed_lines.iter().map(String::as_str).collect::<Vec<_>>()
    } else {
        serialized.lines().skip(1).collect()
    };
    let parent = path.parent().ok_or("Custom word path has no parent")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    let mut result = CustomWordEditResult::default();
    let mut matched = false;
    let mut newline = "\n";
    let mut needs_separator = false;
    let mut output_digest = Sha256::new();
    {
        let mut output = RevisionWriter { output: BufWriter::new(&mut staged), digest: &mut output_digest };
        match fs::File::open(path) {
            Ok(file) => {
                let mut source = BufReader::new(file);
                let mut digest = Sha256::new();
                let mut line = String::new();
                let mut first = true;
                let mut comment = false;
                while source.read_line(&mut line).map_err(|error| error.to_string())? != 0 {
                    digest.update(line.as_bytes());
                    if first && line.ends_with("\r\n") {
                        newline = "\r\n";
                    }
                    let raw = custom_word_content(&line);
                    let content = if first { raw.strip_prefix('\u{feff}').unwrap_or(raw) } else { raw };
                    let fields = custom_word_fields(content);
                    let is_target = fields.as_ref().is_some_and(|(_, existing, _)| *existing == word);
                    matched |= is_target;
                    if is_target && !restore {
                        if first && raw.starts_with('\u{feff}') {
                            output.write_all("\u{feff}".as_bytes()).map_err(|error| error.to_string())?;
                        }
                        if comment {
                            output.write_all(newline.as_bytes()).map_err(|error| error.to_string())?;
                            needs_separator = false;
                        }
                        if delete {
                            let original = if first { line.strip_prefix('\u{feff}').unwrap_or(&line) } else { &line };
                            result.removed.push(original.to_owned());
                        }
                    } else {
                        output.write_all(line.as_bytes()).map_err(|error| error.to_string())?;
                        needs_separator = !line.ends_with('\n');
                        if restore && is_target {
                            result.rows.extend(parse_custom_word_line(content));
                        }
                    }
                    comment = content.starts_with('#');
                    first = false;
                    line.clear();
                }
                result.source_revision = Some(format!("{:x}", digest.finalize()));
                result.revision = result.source_revision.clone();
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                result.source_revision = Some("missing".into());
                result.revision = result.source_revision.clone();
                if !delete {
                    if let Some(header) = serialized.lines().next() {
                        writeln!(output, "{header}").map_err(|error| error.to_string())?;
                    }
                }
            }
            Err(error) => return Err(error.to_string()),
        }
        if expected_revision.as_ref().is_some_and(|expected| result.source_revision.as_ref() != Some(expected)) {
            return Err("custom-word-edit-conflict".into());
        }
        // 撤销删除时保留窗口外新写入的同名词，避免覆盖更新。
        if (restore && matched) || (delete && !matched) {
            return Ok(result);
        }
        if !rows.is_empty() {
            if needs_separator {
                output.write_all(newline.as_bytes()).map_err(|error| error.to_string())?;
            }
            for (index, row) in rows.iter().enumerate() {
                output.write_all(row.as_bytes()).map_err(|error| error.to_string())?;
                if !row.ends_with('\n') && (!restore || index + 1 < rows.len()) {
                    output.write_all(newline.as_bytes()).map_err(|error| error.to_string())?;
                }
                result.rows.extend(parse_custom_word_line(custom_word_content(row)));
            }
        }
        output.flush().map_err(|error| error.to_string())?;
    }
    staged.as_file().sync_all().map_err(|error| error.to_string())?;
    result.revision = Some(format!("{:x}", output_digest.finalize()));
    let current = custom_words_path_revision(path).map_err(|error| error.to_string())?;
    if result.source_revision.as_deref() != Some(current.as_str()) {
        return Err("custom-word-edit-conflict".into());
    }
    staged.persist(path).map_err(|error| error.error.to_string())?;
    Ok(result)
}

fn validate_custom_words(words: &[CustomWord]) -> Result<String, String> {
    serialize_custom_words(words, 0)
}

fn validated_custom_word_code(item: &CustomWord) -> Result<String, String> {
    let code = item.code.trim().replace(['\'', '’'], " ");
    let code = code.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let word = item.word.trim();
    if code.is_empty() || word.is_empty() || word.contains(['\t', '\n', '\r']) {
        return Err("Each custom word needs a code and a word without tabs or line breaks".into());
    }
    if !code.chars().all(|ch| ch.is_alphabetic() || ch == ' ') {
        return Err("Use Pinyin letters and spaces, or an alphabetic shortcut for the input code".into());
    }
    if code.len() > 128 || word.len() > 512 { return Err("A custom word entry is too long".into()); }
    if item.frequency.as_ref().is_some_and(|value| value.len() > 128 || value.contains(['\t', '\n', '\r'])) {
        return Err("Invalid custom word frequency".into());
    }
    if item.extra_columns.as_ref().is_some_and(|value| value.ends_with('\r') || value.contains('\n')) {
        return Err("Invalid custom word column".into());
    }
    Ok(code)
}

const CUSTOM_WORD_FILE_HEADER: &str = "# WowType custom words: code<TAB>word. Use \\\\n to add a line break in a word.\n";

fn custom_word_row(item: &CustomWord, code: &str, word: &str) -> String {
    let mut row = String::new();
    row.push_str(code);
    row.push('\t');
    row.push_str(word);
    if let Some(frequency) = &item.frequency {
        row.push('\t');
        row.push_str(frequency);
    } else if item.extra_columns.is_some() {
        row.push('\t');
    }
    if let Some(columns) = &item.extra_columns {
        row.push('\t');
        row.push_str(columns);
    }
    row
}

fn serialize_custom_words(words: &[CustomWord], validate_from: usize) -> Result<String, String> {
    let mut output = String::from(CUSTOM_WORD_FILE_HEADER);
    for (index, item) in words.iter().enumerate() {
        if index >= validate_from {
            let code = validated_custom_word_code(item)?;
            output.push_str(&custom_word_row(item, &code, item.word.trim()));
        } else {
            output.push_str(&custom_word_row(item, &item.code, &item.word));
        }
        output.push('\n');
    }
    Ok(output)
}

fn write_custom_word_lines<R: BufRead + Seek, W: Write>(
    mut existing: R, words: &[CustomWord], render_row: impl Fn(usize, &CustomWord) -> String, output: &mut W,
) -> io::Result<()> {
    struct OriginalWord {
        line: String,
        comments: Option<(u64, u64)>,
    }

    fn write_comments<R: BufRead + Seek, W: Write>(
        existing: &mut R, output: &mut W, begin: u64, end: u64,
    ) -> io::Result<()> {
        existing.seek(SeekFrom::Start(begin))?;
        let mut block = (&mut *existing).take(end - begin);
        let mut line = String::new();
        while block.read_line(&mut line)? != 0 {
            let content = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(&line);
            writeln!(output, "{content}")?;
            line.clear();
        }
        Ok(())
    }

    let mut wanted = BTreeMap::<&CustomWord, usize>::new();
    for word in words { *wanted.entry(word).or_default() += 1; }
    // 只有保留的原始词条才需要队列。新增词条直接在输出阶段生成。
    let mut retained_rows = BTreeMap::<&CustomWord, VecDeque<OriginalWord>>::new();
    let mut retained_positions = BTreeSet::new();
    let mut orphaned_comment_positions = BTreeSet::new();
    let mut moved_comments = BTreeMap::<u64, u64>::new();
    let mut comment_block: Option<(u64, u64)> = None;
    let mut line = String::new();
    let mut first = true;
    let mut has_bom = false;
    let mut position = 0u64;
    loop {
        let start = position;
        let bytes_read = existing.read_line(&mut line)?;
        if bytes_read == 0 { break; }
        position += bytes_read as u64;
        let end = position;
        let content = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(&line);
        let bom = first && content.starts_with('\u{feff}');
        has_bom |= bom;
        let content = if bom { content.strip_prefix('\u{feff}').unwrap() } else { content };
        if content.starts_with('#') {
            let block = comment_block.get_or_insert((start, end));
            block.1 = end;
        } else if let Some(word) = parse_custom_word_line(content) {
            if let Some((&matched, &remaining)) = wanted.get_key_value(&word).filter(|(_, remaining)| **remaining > 0) {
                let comments = comment_block.map(|(begin, end)| {
                    moved_comments.insert(begin, end);
                    // The BOM is written once at the start of the file.
                    (begin + if begin == 0 && has_bom { 3 } else { 0 }, end)
                });
                retained_rows.entry(matched).or_default().push_back(OriginalWord {
                    line: content.to_owned(), comments,
                });
                retained_positions.insert(start);
                if remaining == 1 {
                    wanted.remove(matched);
                } else {
                    wanted.insert(matched, remaining - 1);
                }
            }
            if comment_block.is_some() && !retained_positions.contains(&start) {
                orphaned_comment_positions.insert(start);
            }
            comment_block = None;
        } else {
            comment_block = None;
        }
        first = false;
        line.clear();
    }
    drop(wanted);
    existing.seek(SeekFrom::Start(0))?;
    let mut ordered = words.iter().enumerate().map(|(index, word)| {
        retained_rows.get_mut(word).and_then(VecDeque::pop_front).unwrap_or_else(|| OriginalWord {
            line: render_row(index, word), comments: None,
        })
    }).peekable();
    let mut in_place_comments = None;
    let mut first = true;
    let mut position = 0u64;
    loop {
        let start = position;
        let bytes_read = existing.read_line(&mut line)?;
        if bytes_read == 0 { break; }
        position += bytes_read as u64;
        let next_position = position;
        let content = line.strip_suffix("\r\n").or_else(|| line.strip_suffix('\n')).unwrap_or(&line);
        let content = if first {
            if let Some(content) = content.strip_prefix('\u{feff}') {
                output.write_all("\u{feff}".as_bytes())?;
                content
            } else { content }
        } else { content };
        if let Some(&end) = moved_comments.get(&start) {
            let begin = start + if first && has_bom { 3 } else { 0 };
            if ordered.peek().is_some_and(|next| next.comments == Some((begin, end))) {
                in_place_comments = Some((begin, end));
                writeln!(output, "{content}")?;
            } else {
                existing.seek(SeekFrom::Start(end))?;
                position = end;
            }
        } else if custom_word_fields(content).is_some() {
            if retained_positions.contains(&start) {
                if let Some(next) = ordered.next() {
                    if let Some((begin, end)) = next.comments {
                        if in_place_comments != Some((begin, end)) {
                            write_comments(&mut existing, output, begin, end)?;
                            existing.seek(SeekFrom::Start(next_position))?;
                        }
                    }
                    in_place_comments = None;
                    writeln!(output, "{}", next.line)?;
                }
            } else if orphaned_comment_positions.contains(&start) {
                // Keep deleted entries' comments separate from the next entry.
                writeln!(output)?;
            }
        } else {
            writeln!(output, "{content}")?;
        }
        first = false;
        line.clear();
    }
    for next in ordered {
        if let Some((begin, end)) = next.comments {
            write_comments(&mut existing, output, begin, end)?;
        }
        writeln!(output, "{}", next.line)?;
    }
    Ok(())
}

#[cfg(test)]
fn preserve_custom_word_lines(existing: Option<&str>, words: &[CustomWord], validated: &str) -> String {
    let Some(existing) = existing else { return validated.to_owned(); };
    let mut output = Vec::new();
    let rows: Vec<_> = validated.lines().skip(1).collect();
    write_custom_word_lines(io::Cursor::new(existing.as_bytes()), words,
        |index, _| rows[index].into(), &mut output).unwrap();
    String::from_utf8(output).unwrap()
}

fn import_custom_words_at(path: &Path, raw: &str) -> Result<CustomWordsSnapshot, String> {
    let incoming = parse_custom_word_import(raw)?;
    let _guard = CUSTOM_WORDS_WRITE_LOCK.lock().map_err(|_| "custom-word-import-write")?;
    let parent = path.parent().ok_or("custom-word-import-read")?;
    let existing = match fs::File::open(path) {
        Ok(file) => Some(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err("custom-word-import-read".into()),
    };
    fs::create_dir_all(parent).map_err(|_| "custom-word-import-write")?;
    // Merge and preserve the same input, including rows with legacy codes.
    let (existing_words, mut snapshot) = if let Some(mut existing) = existing {
        let mut snapshot = tempfile::tempfile_in(parent).map_err(|_| "custom-word-import-write")?;
        io::copy(&mut existing, &mut snapshot).map_err(|_| "custom-word-import-write")?;
        snapshot.rewind().map_err(|_| "custom-word-import-read")?;
        let words = read_custom_words_from(BufReader::new(&mut snapshot)).map_err(|_| "custom-word-import-read")?.rows;
        snapshot.rewind().map_err(|_| "custom-word-import-read")?;
        (words, Some(snapshot))
    } else {
        (Vec::new(), None)
    };
    let words = merge_prepared_custom_word_import(existing_words, incoming);
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|_| "custom-word-import-write")?;
    let mut digest = Sha256::new();
    {
        let mut output = RevisionWriter { output: BufWriter::new(&mut staged), digest: &mut digest };
        let mut write_rows = || -> io::Result<()> {
            if let Some(snapshot) = snapshot.as_mut() {
                write_custom_word_lines(BufReader::new(snapshot), &words, |_, word| {
                    let mut row = custom_word_row(word, &word.code, &word.word);
                    // The existing-file path writes LF for fallback rows.
                    if row.ends_with('\r') { row.pop(); }
                    row
                }, &mut output)?;
            } else {
                output.write_all(CUSTOM_WORD_FILE_HEADER.as_bytes())?;
                for word in &words {
                    writeln!(output, "{}", custom_word_row(word, &word.code, &word.word))?;
                }
            }
            output.flush()
        };
        write_rows().map_err(|_| "custom-word-import-write")?;
    }
    staged.as_file().sync_all().map_err(|_| "custom-word-import-write")?;
    let revision = format!("{:x}", digest.finalize());
    if !custom_word_snapshot_matches(path, snapshot.as_mut()).map_err(|_| "custom-word-import-read")? {
        return Err("custom-word-import-conflict".into());
    }
    staged.persist(path).map_err(|_| "custom-word-import-write")?;
    Ok(CustomWordsSnapshot { rows: words, revision: Some(revision) })
}

fn custom_word_snapshot_matches(path: &Path, snapshot: Option<&mut fs::File>) -> io::Result<bool> {
    let current = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(snapshot.is_none()),
        Err(error) => return Err(error),
    };
    let Some(snapshot) = snapshot else { return Ok(false); };
    snapshot.rewind()?;
    let mut current = BufReader::new(current);
    let mut previous = BufReader::new(snapshot);
    loop {
        let on_disk = current.fill_buf()?;
        let original = previous.fill_buf()?;
        let length = on_disk.len().min(original.len());
        if length == 0 {
            return Ok(on_disk.is_empty() && original.is_empty());
        }
        if on_disk[..length] != original[..length] {
            return Ok(false);
        }
        current.consume(length);
        previous.consume(length);
    }
}

fn read_top_level(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let mut result = BTreeMap::new();
    let mut in_section = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = true;
            continue;
        }
        if in_section || trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            result.insert(key.trim().to_owned(), value.trim().trim_matches('"').to_owned());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_sources_expose_metadata_and_licenses_only() {
        let dir = tempfile::tempdir().unwrap();
        let lexicon = dir.path().join("lexicon.tsv");
        let license = dir.path().join("LICENSE");
        let marker = wowtype_core::datamark::DataMarker::new(
            "lexicon.tsv", "2026.11.14.6", "rime-ice 0123456789ab",
        ).unwrap().comment_line();
        let private_fixture = "test-word-for-metadata";
        fs::write(&lexicon, format!("{marker}\nce shi\t{private_fixture}\t3\n")).unwrap();
        fs::write(&license, format!("ce shi\t{private_fixture}\t3\n")).unwrap();
        let metadata = dictionary_source_at(&lexicon, Some(&license));
        assert_eq!(metadata.kind, "rimeIce");
        assert_eq!(metadata.version.as_deref(), Some("2026.11.14.6"));
        assert_eq!(metadata.homepage, Some(RIME_ICE_URL));
        assert!(metadata.license_text.is_none());
        assert!(!serde_json::to_string(&metadata).unwrap().contains(private_fixture));
        fs::write(&license, "GNU GENERAL PUBLIC LICENSE\nVersion 3\n").unwrap();
        assert!(dictionary_source_at(&lexicon, Some(&license)).license_text.is_some());
    }

    #[test]
    fn word_edits_preserve_existing_rows_and_restore_only_the_deleted_word() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let unchanged = "# 用户备注\r\nlegacy42\t旧编码\t9\t额外列\r\n";
        let legacy_rows = " NI42 \t 你 \t40\tA\t\r\nNi  HaO\t你\t30\tB\r\n";
        let original = format!("\u{feff}{unchanged}{legacy_rows}# no trailing newline");
        fs::write(&path, &original).unwrap();
        let seen = read_custom_words_snapshot(&path).unwrap();
        let added = edit_custom_words_at(&path, CustomWordEdit::Add {
            word: " 好 ".into(), code: " HAO ".into(),
        }).unwrap();
        assert_eq!(added.rows[0].code, "hao");
        assert!(seen.revision.is_some());
        assert_eq!(added.source_revision, seen.revision);
        assert_ne!(added.revision, seen.revision);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{original}\r\nhao\t好\r\n"));

        let deleted = edit_custom_words_at(&path, CustomWordEdit::Delete { word: "你".into(), expected_revision: None }).unwrap();
        assert_eq!(deleted.removed.len(), 2);
        assert_eq!(deleted.removed.concat(), legacy_rows);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("\u{feff}{unchanged}# no trailing newline\r\nhao\t好\r\n"));

        let restored = edit_custom_words_at(&path, CustomWordEdit::Restore {
            word: "你".into(), lines: deleted.removed.clone(),
        }).unwrap();
        assert_eq!(restored.rows, parse_custom_words(legacy_rows));
        assert_eq!(fs::read_to_string(&path).unwrap(),
                   format!("\u{feff}{unchanged}# no trailing newline\r\nhao\t好\r\n{legacy_rows}"));
        let original = fs::read(&path).unwrap();
        let ignored = edit_custom_words_at(&path, CustomWordEdit::Restore {
            word: "你".into(), lines: deleted.removed,
        }).unwrap();
        assert_eq!(ignored.rows, restored.rows);
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn word_edit_reports_that_the_visible_dictionary_was_outdated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        fs::write(&path, "ni\tfirst\nwai\tprevious\n").unwrap();
        let timestamp = fs::metadata(&path).unwrap().modified().unwrap();
        let previous = read_custom_words_snapshot(&path).unwrap();
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all(b"ni\tfirst\nwai\texternal\n").unwrap();
        file.set_times(fs::FileTimes::new().set_modified(timestamp)).unwrap();
        drop(file);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), timestamp);

        let edit = edit_custom_words_at(&path, CustomWordEdit::Add {
            code: "xin".into(), word: "local".into(),
        }).unwrap();
        assert_ne!(edit.source_revision, previous.revision);
        let latest = read_custom_words_snapshot(&path).unwrap();
        assert_eq!(edit.revision, latest.revision);
        assert_eq!(latest.rows.iter().map(|row| row.word.as_str()).collect::<Vec<_>>(),
                   ["first", "external", "local"]);
    }

    #[test]
    fn word_delete_requires_reselection_after_an_external_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        fs::write(&path, "ni\t你\nold\t你\nother\t别人\n").unwrap();
        let visible = read_custom_words_snapshot(&path).unwrap();
        let updated = "ni\t你\nold\t你\nother\t别人\nnew\t你\n";
        fs::write(&path, updated).unwrap();
        let request = serde_json::from_value(serde_json::json!({
            "kind": "delete", "word": "你", "expectedRevision": visible.revision,
        })).unwrap();
        let rejected = edit_custom_words_at(&path, request);
        assert_eq!(rejected.err().as_deref(), Some("custom-word-edit-conflict"));
        assert_eq!(fs::read_to_string(&path).unwrap(), updated);

        let current = read_custom_words_snapshot(&path).unwrap();
        let removed = edit_custom_words_at(&path, CustomWordEdit::Delete {
            word: "你".into(), expected_revision: current.revision,
        }).unwrap();
        assert_eq!(removed.removed.len(), 3);
        assert_eq!(fs::read_to_string(&path).unwrap(), "other\t别人\n");
        assert_eq!(removed.revision, read_custom_words_snapshot(&path).unwrap().revision);
    }

    #[test]
    fn word_delete_from_stale_view_does_not_recreate_removed_dictionary_directory() {
        let dir = tempfile::tempdir().unwrap();
        let subdir = dir.path().join("dictionary");
        fs::create_dir(&subdir).unwrap();
        let path = subdir.join("custom.tsv");
        fs::write(&path, "ni\t你\n").unwrap();
        let visible = read_custom_words_snapshot(&path).unwrap();
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&subdir).unwrap();

        let rejected = edit_custom_words_at(&path, CustomWordEdit::Delete {
            word: "你".into(), expected_revision: visible.revision,
        });
        assert_eq!(rejected.err().as_deref(), Some("custom-word-edit-conflict"));
        assert!(!subdir.exists());
    }

    #[test]
    fn writes_missing_keys_before_sections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wowtype.conf");
        fs::write(&path, "Existing=True\n[Section]\nAutoSpace=False\n").unwrap();
        let updates = BTreeMap::from([("AutoSpace".to_owned(), "True".to_owned()), ("Existing".to_owned(), "False".to_owned())]);
        write_updates(&path, &updates).unwrap();
        let values = read_top_level(&path).unwrap();
        assert_eq!(values.get("AutoSpace").map(String::as_str), Some("True"));
        assert_eq!(values.get("Existing").map(String::as_str), Some("False"));
        assert!(fs::read_to_string(path).unwrap().contains("[Section]\nAutoSpace=False"));
    }

    #[test]
    fn stats_dates_are_calendar_dates() {
        assert!(valid_stats_date("2024-02-29"));
        assert!(valid_stats_date("2000-02-29"));
        assert!(!valid_stats_date("2025-02-29"));
        assert!(!valid_stats_date("2024-04-31"));
        assert!(!valid_stats_date("2024-13-01"));
        assert!(!valid_stats_date("2024-2-01"));
    }

    #[test]
    fn unchanged_word_file_is_not_parsed_and_changes_get_their_own_revision() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("custom.tsv");
        assert!(read_changed_custom_words(&path, Some("missing")).unwrap().is_none());

        // 无效 UTF-8 会让解析失败。版本一致时，只校验字节而不进入解析。
        fs::write(&path, [0xff]).unwrap();
        let previous = custom_words_path_revision(&path).unwrap();
        assert!(read_changed_custom_words(&path, Some(&previous)).unwrap().is_none());

        fs::write(&path, "ni hao\t你好\n").unwrap();
        let snapshot = read_changed_custom_words(&path, Some(&previous)).unwrap().unwrap();
        assert_eq!(snapshot.rows[0].word, "你好");
        let current = custom_words_path_revision(&path).unwrap();
        assert_eq!(snapshot.revision.as_deref(), Some(current.as_str()));
        assert!(read_changed_custom_words(&path, Some(&current)).unwrap().is_none());
    }

    #[test]
    fn custom_word_bom_is_accepted_and_preserved() {
        let raw = "\u{feff}ni hao\t你好\t40\nhello\t世界\n";
        let mut words = parse_custom_words(raw);
        assert_eq!(words[0].code, "ni hao");
        words.pop();
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &words, &validated),
            "\u{feff}ni hao\t你好\t40\n");
        let remaining = parse_custom_words(raw).into_iter().skip(1).collect::<Vec<_>>();
        let validated = validate_custom_words(&remaining).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &remaining, &validated),
            "\u{feff}hello\t世界\n");
        assert_eq!(merge_custom_word_import(Vec::new(), "\u{feff}# comment\nni hao\t你好\n").unwrap().0[0].code, "ni hao");
    }

    #[test]
    fn custom_word_save_preserves_requested_order_and_midfile_bom_identity() {
        let raw = "# header\n\u{feff}ni\t你\nni\t你\n# middle\nhao\t好\n";
        let words = parse_custom_words(raw);
        let remaining = vec![words[2].clone(), words[1].clone()];
        let validated = validate_custom_words(&remaining).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &remaining, &validated),
            "# header\n\n# middle\nhao\t好\nni\t你\n");
        let raw = "aa\t甲\n# note\nbb\t乙\n";
        let (merged, validated) = merge_custom_word_import(parse_custom_words(raw), "aa\t甲\n").unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &merged, &validated),
            "# note\nbb\t乙\naa\t甲\n");
    }

    #[test]
    fn custom_word_save_preserves_untouched_lines() {
        let raw = "# personal comment\n  NI hao \t你好\t40\tnote\t\ninvalid line\n\nhello\t世界\t2\n";
        let mut words = parse_custom_words(raw);
        words.pop();
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &words, &validated),
            "# personal comment\n  NI hao \t你好\t40\tnote\t\ninvalid line\n\n");
        assert_eq!(preserve_custom_word_lines(None, &words, &validated), validated);
    }

    #[test]
    fn custom_word_save_keeps_comments_with_retained_entries() {
        let raw = "\u{feff}# 甲的备注\naa\t甲\n# 乙的备注\nbb\t乙\n# 丙的备注\ncc\t丙\n";
        let mut words = parse_custom_words(raw);
        words.remove(0);
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &words, &validated),
            "\u{feff}# 甲的备注\n\n# 乙的备注\nbb\t乙\n# 丙的备注\ncc\t丙\n");

        let first_save = preserve_custom_word_lines(Some(raw), &words, &validated);
        let last_word = vec![words[1].clone()];
        let validated_last = validate_custom_words(&last_word).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(&first_save), &last_word, &validated_last),
            "\u{feff}# 甲的备注\n\n# 乙的备注\n\n# 丙的备注\ncc\t丙\n");

        words.reverse();
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &words, &validated),
            "\u{feff}# 甲的备注\n\n# 丙的备注\ncc\t丙\n# 乙的备注\nbb\t乙\n");
    }

    #[test]
    fn unchanged_comments_are_written_without_repeated_seeks() {
        use std::cell::Cell;
        use std::rc::Rc;

        struct CountingReader<'a> {
            inner: io::Cursor<&'a [u8]>,
            seeks: Rc<Cell<usize>>,
        }
        impl Read for CountingReader<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> { self.inner.read(buffer) }
        }
        impl BufRead for CountingReader<'_> {
            fn fill_buf(&mut self) -> io::Result<&[u8]> { self.inner.fill_buf() }
            fn consume(&mut self, amount: usize) { self.inner.consume(amount); }
        }
        impl Seek for CountingReader<'_> {
            fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
                self.seeks.set(self.seeks.get() + 1);
                self.inner.seek(position)
            }
        }

        let mut raw = String::from("\u{feff}");
        for index in 0..1000 {
            raw.push_str(&format!("# 备注 {index}\n# 第二行\naa\t词{index}\n"));
        }
        let mut words = parse_custom_words(&raw);
        words.push(CustomWord { code: "bb".into(), word: "新增".into(), frequency: None, extra_columns: None });
        let seeks = Rc::new(Cell::new(0));
        let reader = CountingReader { inner: io::Cursor::new(raw.as_bytes()), seeks: seeks.clone() };
        let mut output = Vec::new();
        write_custom_word_lines(reader, &words, |_, word| custom_word_row(word, &word.code, &word.word), &mut output).unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), format!("{raw}bb\t新增\n"));
        assert_eq!(seeks.get(), 1);
    }

    #[test]
    fn custom_word_save_preserves_large_comments_and_duplicate_order() {
        let comment = format!("# {}", "注".repeat(100_000));
        let raw = format!("\u{feff}{comment}\r\nni\t你\t1\r\nni\t你\t1\r\ninvalid\r");
        let mut words = parse_custom_words(&raw);
        words.pop();
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(&raw), &words, &validated),
            format!("\u{feff}{comment}\nni\t你\t1\ninvalid\r\n"));
    }

    #[test]
    fn custom_word_save_preserves_legacy_carriage_return_in_extra_column() {
        let raw = "ni\t你\t1\told\rnote\nhao\t好\t2\n";
        let mut words = parse_custom_words(raw);
        words.pop();
        let validated = validate_custom_words(&words).unwrap();
        assert_eq!(preserve_custom_word_lines(Some(raw), &words, &validated),
            "ni\t你\t1\told\rnote\n");
    }

    #[test]
    fn custom_word_frequency_and_trailing_columns_round_trip() {
        let words = parse_custom_words("ni hao\t你好\t40\tlegacy-note\t\n");
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].frequency.as_deref(), Some("40"));
        assert_eq!(words[0].extra_columns.as_deref(), Some("legacy-note\t"));
        assert!(validate_custom_words(&words).unwrap().contains("ni hao\t你好\t40\tlegacy-note\t\n"));
    }

    #[test]
    fn existing_custom_words_with_multiple_codes_can_be_saved() {
        let words = parse_custom_words("ni hao\t你好\t40\nhello\t你好\t2\n");
        let saved = validate_custom_words(&words).unwrap();
        assert!(saved.contains("ni hao\t你好\t40\n"));
        assert!(saved.contains("hello\t你好\t2\n"));
    }

    #[test]
    fn custom_word_import_merge_replaces_existing_and_keeps_input_order() {
        let existing = vec![
            CustomWord { code: "jiu".into(), word: "旧词".into(), frequency: None, extra_columns: None },
            CustomWord { code: "ni".into(), word: "你好".into(), frequency: Some("2".into()), extra_columns: None },
        ];
        let (merged, saved) = merge_custom_word_import(existing, "# list\nNI'HAO\t你好\t40\tnote\nshi jie\t世界\t10\n").unwrap();
        assert_eq!(merged.iter().map(|entry| entry.word.as_str()).collect::<Vec<_>>(), ["旧词", "你好", "世界"]);
        assert_eq!(merged[1].code, "ni hao");
        assert_eq!(merged, parse_custom_words(&saved));
        assert_eq!(merged[1].frequency.as_deref(), Some("40"));
        assert_eq!(merged[1].extra_columns.as_deref(), Some("note"));
    }

    #[test]
    fn custom_word_import_preserves_existing_legacy_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let original = "\u{feff}# Legacy note\n abc1 \t旧词\t3\tlegacy\t\nold\t世界\n";
        fs::write(&path, original).unwrap();
        let imported = import_custom_words_at(&path, "shi jie\t世界\n").unwrap();
        let loaded = read_custom_words_snapshot(&path).unwrap();
        assert_eq!(imported.rows, loaded.rows);
        assert_eq!(imported.revision, loaded.revision);
        assert_eq!(serde_json::to_value(&imported).unwrap()["rows"][0],
                   serde_json::json!({ "code": "abc1", "word": "旧词" }));
        let saved = "\u{feff}# Legacy note\n abc1 \t旧词\t3\tlegacy\t\nshi jie\t世界\n";
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        assert!(import_custom_words_at(&path, "abc1\t新词\n").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        fs::write(&path, b"\xff\n").unwrap();
        assert_eq!(import_custom_words_at(&path, "ni\t你\n").unwrap_err(), "custom-word-import-read");
        assert_eq!(fs::read(&path).unwrap(), b"\xff\n");
    }

    #[test]
    fn custom_word_import_merge_rejects_frequency_and_empty_input() {
        let too_long_frequency = format!("ni\t你好\t{}", "x".repeat(129));
        assert_eq!(merge_custom_word_import(Vec::new(), &too_long_frequency).unwrap_err(), "frequency-too-long:1");
        assert_eq!(merge_custom_word_import(Vec::new(), "# empty\ninvalid\n").unwrap_err(), "empty-import");
    }

    #[test]
    fn custom_word_import_preserves_multiple_codes_from_exported_backup() {
        let backup = "\u{feff}# WowType custom words: code<TAB>word[<TAB>frequency]\r\nni\t你\t1\tfirst\t\r\nhello1\t你\t2\tsecond\r\nni\t你\t1\tfirst\t\r\nhao\t好\r\n";
        let existing = parse_custom_words("old\t你\nother\t其他\n");
        let (merged, saved) = merge_custom_word_import(existing, backup).unwrap();
        assert_eq!(merged.iter().map(|entry| entry.code.as_str()).collect::<Vec<_>>(), ["other", "ni", "hello1", "ni", "hao"]);
        assert_eq!(merged[1].extra_columns.as_deref(), Some("first\t"));
        assert_eq!(merged[2].extra_columns.as_deref(), Some("second"));
        assert_eq!(merged[1], merged[3]);
        assert!(saved.contains("ni\t你\t1\tfirst\t\nhello1\t你\t2\tsecond\nni\t你\t1\tfirst\t\n"));
    }

    #[test]
    fn custom_word_backup_cannot_replace_an_entry_with_a_comment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let original = "ni hao\t你好\t7\n";
        fs::write(&path, original).unwrap();
        let backup = "# WowType custom words: code<TAB>word[<TAB>frequency]\n  #legacy\t你好\n";
        assert_eq!(import_custom_words_at(&path, backup).unwrap_err(), "invalid-backup-code:2");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(read_custom_words(&path).unwrap()[0].word, "你好");
    }

    #[test]
    fn custom_word_export_preserves_latest_rows_and_never_replaces_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let downloads = dir.path().join("Downloads");
        fs::write(&path, "\u{feff}# note\r\nni\t你\r\n").unwrap();
        let first = export_custom_words_at(&path, &downloads).unwrap();
        fs::write(&path, "\u{feff}# note\r\nni\t你\r\nFIN1\t新词\t2\tlegacy\t\r\r\n").unwrap();
        let second = export_custom_words_at(&path, &downloads).unwrap();
        assert_ne!(first, second);
        let old = fs::read_to_string(downloads.join(first)).unwrap();
        let latest = fs::read_to_string(downloads.join(second)).unwrap();
        assert_eq!(parse_custom_words(&old).len(), 1);
        assert_eq!(parse_custom_words(&latest), read_custom_words(&path).unwrap());
        assert_eq!(parse_custom_word_import(&latest).unwrap().len(), 2);
        assert!(!latest.contains("# note"));
    }

    #[test]
    fn custom_word_export_reports_an_unrestorable_legacy_row_before_publishing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let downloads = dir.path().join("Downloads");
        let original = "# Notes\nni\tvalid\n  #legacy\tinvalid\n";
        fs::write(&path, original).unwrap();
        let error = export_custom_words_at(&path, &downloads).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "invalid-backup-code:3");
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&downloads).unwrap().count(), 0);
    }

    #[test]
    fn custom_word_import_detects_an_external_save_after_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.tsv");
        let original = "ni hao\t你好\n";
        fs::write(&path, original).unwrap();
        let mut snapshot = tempfile::tempfile_in(dir.path()).unwrap();
        snapshot.write_all(original.as_bytes()).unwrap();
        assert!(custom_word_snapshot_matches(&path, Some(&mut snapshot)).unwrap());
        fs::write(&path, "ni hao\t您好\n").unwrap();
        assert!(!custom_word_snapshot_matches(&path, Some(&mut snapshot)).unwrap());
        assert!(!custom_word_snapshot_matches(&path, None).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(!custom_word_snapshot_matches(&path, Some(&mut snapshot)).unwrap());
        assert!(custom_word_snapshot_matches(&path, None).unwrap());
    }

    #[test]
    fn custom_word_import_restores_combined_backup_with_many_extra_columns() {
        let first = format!("aa\t甲\t1{}\n", "\t".repeat(600_000));
        let second = format!("bb\t乙\t2{}\n", "\t".repeat(600_000));
        let (words, _) = merge_custom_word_import(Vec::new(), &first).unwrap();
        let (words, backup) = merge_custom_word_import(words, &second).unwrap();
        let (restored, saved) = merge_custom_word_import(Vec::new(), &backup).unwrap();
        assert_eq!(restored, words);
        assert_eq!(saved, backup);
    }

    #[test]
    fn custom_word_backup_and_edit_support_more_than_one_hundred_thousand_entries() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("original.tsv");
        let mut words = BufWriter::new(fs::File::create(&source).unwrap());
        for index in 0..100_001 {
            writeln!(words, "code\t词{index}\t1\t备注").unwrap();
        }
        words.flush().unwrap();
        drop(words);

        let backup = export_custom_words_at(&source, dir.path()).unwrap();
        let restored = dir.path().join("restored.tsv");
        // 恢复到仅有表头的词库，覆盖大量新增词条的写入和摘要校验。
        fs::write(&restored, CUSTOM_WORD_FILE_HEADER).unwrap();
        let imported = import_custom_words_at(&restored, &fs::read_to_string(dir.path().join(backup)).unwrap()).unwrap();
        assert_eq!(imported.rows, read_custom_words(&source).unwrap());
        assert_eq!(imported.revision, read_custom_words_snapshot(&restored).unwrap().revision);

        edit_custom_words_at(&restored, CustomWordEdit::Add { code: "xin".into(), word: "新词".into() }).unwrap();
        let edited = read_custom_words(&restored).unwrap();
        assert_eq!(edited.len(), 100_002);
        assert_eq!(&edited[..100_001], &imported.rows);
        assert_eq!(edited.last().unwrap().word, "新词");
    }

    #[test]
    fn custom_word_extra_columns_accept_legacy_json_arrays() {
        let legacy = r#"{"code":"ni","word":"你","frequency":"1","extra_columns":["note",""]}"#;
        let compact = r#"{"code":"ni","word":"你","frequency":"1","extra_columns":"note\t"}"#;
        let from_legacy: CustomWord = serde_json::from_str(legacy).unwrap();
        let from_compact: CustomWord = serde_json::from_str(compact).unwrap();
        assert_eq!(from_legacy, from_compact);
        assert_eq!(serde_json::to_value(&from_legacy).unwrap()["extra_columns"], "note\t");
        let invalid = r#"{"code":"ni","word":"你","extra_columns":["a\tb"]}"#;
        assert!(serde_json::from_str::<CustomWord>(invalid).is_err());
        let empty = r#"{"code":"ni","word":"你","extra_columns":[]}"#;
        assert_eq!(serde_json::from_str::<CustomWord>(empty).unwrap().extra_columns, None);
    }

    #[test]
    fn custom_word_import_keeps_order_and_latest_duplicate_in_large_list() {
        let mut input = String::new();
        for index in 0..50_000 {
            input.push_str(&format!("code\t词{index}\t1\n"));
        }
        input.push_str("newcode\t词123\t2\n");
        let (merged, _) = merge_custom_word_import(Vec::new(), &input).unwrap();
        assert_eq!(merged.len(), 50_000);
        assert_eq!(merged[123].word, "词123");
        assert_eq!(merged[123].code, "newcode");
        assert_eq!(merged[123].frequency.as_deref(), Some("2"));
        assert_eq!(merged[49_999].word, "词49999");
    }

    #[test]
    fn offline_policy_rejects_enabling_network_settings_but_preserves_disabling() {
        let policy = wowtype_platform_policy::NetworkPolicy::OfflineRequired;
        for key in ["Translate", "TranslateFormal", "TranslateOneShot", "CheckUpdate", "BetaUpdates"] {
            assert!(check_network_setting(key, "True", policy).is_err(), "{key}");
            assert!(check_network_setting(key, "False", policy).is_ok(), "{key}");
        }
        assert!(check_network_setting("TypingStats", "True", policy).is_ok());
        assert!(check_network_setting("Voice", "True", policy).is_ok());
    }

    #[test]
    fn check_update_round_trip() {
        let policy = wowtype_platform_policy::NetworkPolicy::Allowed;
        let dir = tempfile::tempdir().unwrap();
        env::set_var("WOWTYPE_DATA_DIR", dir.path());
        let config = dir.path().join("wowtype.conf");
        for (page, font, timeout, expected) in [
            ("-1", "9", "-1", (3, 10, 0)),
            ("12", "41", "60001", (9, 40, 60_000)),
            ("invalid", "invalid", "invalid", (9, 17, 1500)),
        ] {
            fs::write(&config, format!("PageSize={page}\nCandidateFontSize={font}\nVoiceSilenceTimeout={timeout}\n")).unwrap();
            let loaded = load_settings().unwrap();
            assert_eq!((loaded.page_size, loaded.font_size, loaded.voice_silence_timeout), expected);
        }
        for (text, expected) in [
            ("Shuangpin=True\n", "Shuangpin"),
            ("Shuangpin=False\n", "Quanpin"),
            ("Shuangpin=True\nInputScheme=Quanpin\n", "Quanpin"),
            ("Shuangpin=True\nInputScheme=invalid\n", "Quanpin"),
            ("[Other]\nShuangpin=True\n", "Quanpin"),
        ] {
            fs::write(&config, text).unwrap();
            assert_eq!(load_settings().unwrap().input_scheme, expected);
        }
        fs::remove_file(config).unwrap();
        let custom = dir.path().join("external").join("words.tsv");
        env::set_var("WOWTYPE_CUSTOM", &custom);
        assert_eq!(custom_words_path().unwrap(), custom);
        fs::create_dir_all(custom.parent().unwrap()).unwrap();
        fs::write(&custom, "ni hao\t你好\t0.4\nshi jie\t世界\t40\n").unwrap();
        let words = read_custom_words(&custom_words_path().unwrap()).unwrap();
        assert_eq!(words[0].frequency.as_deref(), Some("0.4"));
        import_custom_words_at(&custom_words_path().unwrap(), "ni hao\t你好\t0.4\nshi jie\t世界\t40\n").unwrap();
        let saved = fs::read_to_string(&custom).unwrap();
        assert!(saved.contains("ni hao\t你好\t0.4\n"));
        assert!(saved.contains("shi jie\t世界\t40\n"));
        assert_eq!(stats_paths().unwrap(), (dir.path().join("stats.json"), dir.path().join("stats.clear")));
        env::remove_var("WOWTYPE_CUSTOM");
        assert!(load_settings().unwrap().check_update);
        assert!(!load_settings().unwrap().beta_updates);
        save_setting_with_policy("BetaUpdates".into(), "True".into(), policy).unwrap();
        assert!(load_settings().unwrap().beta_updates);
        assert!(save_setting_with_policy("BetaUpdates".into(), "invalid".into(), policy).is_err());
        save_setting_with_policy("BetaUpdates".into(), "False".into(), policy).unwrap();
        assert!(!load_settings().unwrap().beta_updates);
        save_setting_with_policy("CheckUpdate".into(), "False".into(), policy).unwrap();
        assert!(!load_settings().unwrap().check_update);
        assert!(save_setting_with_policy("CheckUpdate".into(), "invalid".into(), policy).is_err());
        assert!(!load_settings().unwrap().check_update);
        save_setting_with_policy("CheckUpdate".into(), "True".into(), policy).unwrap();
        assert!(load_settings().unwrap().check_update);
        let defaults = load_settings().unwrap();
        assert!(!defaults.translate && !defaults.translate_formal && !defaults.translate_one_shot);
        assert_eq!(defaults.translate_target, "en");
        assert!(defaults.toolbar && !defaults.clipboard_history);
        assert!(!defaults.auto_pair_punct && defaults.date_time && defaults.calculator);
        assert!(defaults.toggle_key.is_empty() && defaults.translate_mode_key.is_empty());
        save_setting_with_policy("ToggleKey".into(), "Control+Shift+space".into(), policy).unwrap();
        save_setting_with_policy("TranslateModeKey".into(), "Control+Shift+Y".into(), policy).unwrap();
        let loaded = load_settings().unwrap();
        assert_eq!(loaded.toggle_key, "Control+Shift+space");
        assert_eq!(loaded.translate_mode_key, "Control+Shift+Y");
        assert!(save_setting_with_policy("ToggleKey".into(), "bad\nvalue".into(), policy).is_err());
        let config = dir.path().join("wowtype.conf");
        let before_reset = fs::read(&config).unwrap();
        let invalid_reset = BTreeMap::from([
            ("ToggleKey".into(), String::new()),
            ("TranslateModeKey".into(), "bad\nvalue".into()),
        ]);
        assert!(save_shortcut_settings(invalid_reset).is_err());
        assert_eq!(fs::read(&config).unwrap(), before_reset);
        let reset = BTreeMap::from([
            ("ToggleKey".into(), String::new()),
            ("TranslateModeKey".into(), "Control+Shift+space".into()),
        ]);
        save_shortcut_settings(reset).unwrap();
        let loaded = load_settings().unwrap();
        assert!(loaded.toggle_key.is_empty());
        assert_eq!(loaded.translate_mode_key, "Control+Shift+space");
        assert!(loaded.check_update);

        save_setting_with_policy("Toolbar".into(), "False".into(), policy).unwrap();
        save_setting_with_policy(
            "ClipboardHistory".into(), "True".into(),
            wowtype_platform_policy::NetworkPolicy::OfflineRequired,
        ).unwrap();
        let loaded = load_settings().unwrap();
        assert!(!loaded.toolbar && loaded.clipboard_history);
        assert!(save_setting_with_policy("ClipboardHistory".into(), "invalid".into(), policy).is_err());
        for (key, value) in [("AutoPairPunct", "True"), ("DateTime", "False"), ("Calculator", "False")] {
            save_setting_with_policy(key.into(), value.into(), policy).unwrap();
        }
        let loaded = load_settings().unwrap();
        assert!(loaded.auto_pair_punct && !loaded.date_time && !loaded.calculator);
        for (key, value) in [("Translate", "True"), ("TranslateFormal", "True"), ("TranslateOneShot", "True"), ("TranslateTarget", "ja")] {
            save_setting_with_policy(key.into(), value.into(), policy).unwrap();
        }
        let loaded = load_settings().unwrap();
        assert!(loaded.translate && loaded.translate_formal && loaded.translate_one_shot);
        assert_eq!(loaded.translate_target, "ja");
        assert!(save_setting_with_policy("TranslateTarget".into(), "EN".into(), policy).is_err());
        assert!(save_setting_with_policy("TranslateFormal".into(), "invalid".into(), policy).is_err());
        let loaded = load_settings().unwrap();
        assert_eq!(loaded.translate_target, "ja");
        assert!(loaded.translate_formal);
        env::remove_var("WOWTYPE_DATA_DIR");
    }
}

#[tauri::command]
fn load_settings() -> Result<CandidateSettings, String> {
    let path = config_path()?;
    let values = read_top_level(&path)?;
    let mut settings = CandidateSettings::default();
    if let Some(value) = values.get("CandidateLayout") {
        if matches!(value.as_str(), "Horizontal" | "Vertical") {
            settings.layout.clone_from(value);
        }
    }
    if let Some(value) = values.get("PageSize").and_then(|v| v.parse::<i64>().ok()) {
        settings.page_size = value.clamp(3, 9) as u8;
    }
    if let Some(value) = values.get("CandidateFontSize").and_then(|v| v.parse::<i64>().ok()) {
        settings.font_size = value.clamp(10, 40) as u8;
    }
    if let Some(value) = values.get("ArrowKeys") {
        if matches!(value.as_str(), "Candidates" | "Caret") {
            settings.arrow_keys.clone_from(value);
        }
    }
    for (key, target) in [
        ("PageKeysMinusEqual", &mut settings.page_keys_minus_equal),
        ("PageKeysBracket", &mut settings.page_keys_bracket),
        ("PageKeysCommaPeriod", &mut settings.page_keys_comma_period),
        ("PageKeysTab", &mut settings.page_keys_tab),
        ("PickChar", &mut settings.pick_char),
        ("Association", &mut settings.association),
    ] {
        if let Some(value) = values.get(key) {
            match value.as_str() {
                "True" => *target = true,
                "False" => *target = false,
                _ => {}
            }
        }
    }
    if let Some(value) = values.get("SelectKeys") {
        if matches!(value.as_str(), "Off" | "Semicolon" | "SemicolonQuote") {
            settings.select_keys.clone_from(value);
        }
    }
    if let Some(value) = values.get("SettingsTheme") {
        if matches!(value.as_str(), "System" | "Light" | "Dark") {
            settings.settings_theme.clone_from(value);
        }
    }
    if let Some(value) = values.get("SettingsAccent") {
        if matches!(value.as_str(), "Green" | "Blue" | "Purple" | "Orange" | "Pink") {
            settings.settings_accent.clone_from(value);
        }
    }
    if let Some(value) = values.get("EmojiKey") {
        settings.emoji_key.clone_from(value);
    }
    if let Some(value) = values.get("VoiceKey") {
        settings.voice_key.clone_from(value);
    }
    if let Some(value) = values.get("ToggleKey") {
        settings.toggle_key.clone_from(value);
    }
    if let Some(value) = values.get("TranslateModeKey") {
        settings.translate_mode_key.clone_from(value);
    }
    if let Some(value) = values.get("VoiceSilenceTimeout").and_then(|value| value.parse::<i64>().ok()) {
        settings.voice_silence_timeout = value.clamp(0, 60_000) as u32;
    }
    for (key, target, allowed) in [
        ("InputScheme", &mut settings.input_scheme, &["Quanpin", "Shuangpin", "Wubi86"][..]),
        ("ShuangpinScheme", &mut settings.shuangpin_scheme, &["Ziranma", "Xiaohe", "Microsoft", "Sogou", "ABC", "Ziguang", "PinyinJiajia"][..]),
        ("ShiftToggle", &mut settings.shift_toggle, &["Both", "Left", "Right", "Off"][..]),
        ("InitialMode", &mut settings.initial_mode, &["Chinese", "English", "Last"][..]),
        ("WindowMode", &mut settings.window_mode, &["Same", "Chinese", "English"][..]),
        ("PunctuationStyle", &mut settings.punctuation_style, &["Fullwidth", "Halfwidth"][..]),
        ("TranslateTarget", &mut settings.translate_target, &["en", "ja", "ko", "fr", "de", "es", "ru", "pt", "it", "vi", "th", "id", "ar"][..]),
    ] {
        if let Some(value) = values.get(key) {
            if allowed.contains(&value.as_str()) {
                target.clone_from(value);
            }
        }
    }
    if !values.contains_key("InputScheme") && values.get("Shuangpin").map(String::as_str) == Some("True") {
        settings.input_scheme = "Shuangpin".into();
    }
    for (key, target) in [
        ("ShuangpinShowKeys", &mut settings.shuangpin_show_keys),
        ("ShuangpinAbbrev", &mut settings.shuangpin_abbrev),
        ("WubiAutoCommit", &mut settings.wubi_auto_commit),
        ("WubiHint", &mut settings.wubi_hint),
        ("Traditional", &mut settings.traditional),
        ("Fuzzy", &mut settings.fuzzy),
        ("TypoCorrection", &mut settings.typo_correction),
        ("RareExtChars", &mut settings.rare_ext_chars),
        ("InlineSpaceSeparator", &mut settings.inline_space_separator),
        ("AutoSpace", &mut settings.auto_space),
        ("AutoSpaceLetters", &mut settings.auto_space_letters),
        ("AutoSpaceDigits", &mut settings.auto_space_digits),
        ("AutoPairPunct", &mut settings.auto_pair_punct),
        ("DateTime", &mut settings.date_time),
        ("Calculator", &mut settings.calculator),
        ("Toolbar", &mut settings.toolbar),
        ("ClipboardHistory", &mut settings.clipboard_history),
        ("EmojiSuggest", &mut settings.emoji_suggest),
        ("Voice", &mut settings.voice),
        ("VoiceCopy", &mut settings.voice_copy),
        ("Translate", &mut settings.translate),
        ("TranslateFormal", &mut settings.translate_formal),
        ("TranslateOneShot", &mut settings.translate_one_shot),
        ("TypingStats", &mut settings.typing_stats),
        ("CheckUpdate", &mut settings.check_update),
        ("BetaUpdates", &mut settings.beta_updates),
    ] {
        if let Some(value) = values.get(key) {
            match value.as_str() {
                "True" => *target = true,
                "False" => *target = false,
                _ => {}
            }
        }
    }
    for (key, target) in &mut settings.fuzzy_pairs {
        if let Some(value) = values.get(key) {
            match value.as_str() {
                "True" => *target = true,
                "False" => *target = false,
                _ => {}
            }
        }
    }
    Ok(settings)
}

#[tauri::command]
fn default_settings() -> CandidateSettings {
    CandidateSettings::default()
}

#[tauri::command]
fn save_setting(key: String, value: String) -> Result<(), String> {
    save_setting_with_policy(key, value, wowtype_platform_policy::NetworkPolicy::current())
}

fn save_setting_with_policy(
    key: String,
    value: String,
    policy: wowtype_platform_policy::NetworkPolicy,
) -> Result<(), String> {
    check_network_setting(
        &key,
        &value,
        policy,
    )?;
    let mut allowed = BTreeMap::new();
    allowed.insert("CandidateLayout", BTreeSet::from(["Horizontal", "Vertical"]));
    allowed.insert("ArrowKeys", BTreeSet::from(["Candidates", "Caret"]));
    allowed.insert("SelectKeys", BTreeSet::from(["Off", "Semicolon", "SemicolonQuote"]));
    allowed.insert("SettingsTheme", BTreeSet::from(["System", "Light", "Dark"]));
    allowed.insert("SettingsAccent", BTreeSet::from(["Green", "Blue", "Purple", "Orange", "Pink"]));
    allowed.insert("InputScheme", BTreeSet::from(["Quanpin", "Shuangpin", "Wubi86"]));
    allowed.insert("ShuangpinScheme", BTreeSet::from(["Ziranma", "Xiaohe", "Microsoft", "Sogou", "ABC", "Ziguang", "PinyinJiajia"]));
    allowed.insert("ShiftToggle", BTreeSet::from(["Both", "Left", "Right", "Off"]));
    allowed.insert("InitialMode", BTreeSet::from(["Chinese", "English", "Last"]));
    allowed.insert("WindowMode", BTreeSet::from(["Same", "Chinese", "English"]));
    allowed.insert("PunctuationStyle", BTreeSet::from(["Fullwidth", "Halfwidth"]));
    allowed.insert("TranslateTarget", BTreeSet::from(["en", "ja", "ko", "fr", "de", "es", "ru", "pt", "it", "vi", "th", "id", "ar"]));
    let mut update = BTreeMap::new();
    if is_shortcut_setting(&key) {
        validate_shortcut_value(&value)?;
        update.insert(key, value);
    } else if let Some(choices) = allowed.get(key.as_str()) {
        if !choices.contains(value.as_str()) {
            return Err("Invalid setting value".into());
        }
        update.insert(key, value);
    } else if matches!(
        key.as_str(),
        "PageKeysMinusEqual" | "PageKeysBracket" | "PageKeysCommaPeriod" | "PageKeysTab" | "PickChar" | "Association"
            | "ShuangpinShowKeys" | "ShuangpinAbbrev" | "WubiAutoCommit" | "WubiHint" | "Traditional" | "Fuzzy"
            | "FuzzyZh" | "FuzzyCh" | "FuzzySh" | "FuzzyNL" | "FuzzyFH" | "FuzzyRL" | "FuzzyAn" | "FuzzyEn"
            | "FuzzyIn" | "FuzzyIan" | "FuzzyUan" | "FuzzyUn" | "FuzzyAnAi" | "FuzzyHuangWang" | "FuzzyUnIong"
            | "FuzzyEngOng" | "TypoCorrection" | "RareExtChars" | "InlineSpaceSeparator" | "AutoSpace" | "AutoSpaceLetters" | "AutoSpaceDigits" | "AutoPairPunct" | "DateTime" | "Calculator" | "Toolbar" | "ClipboardHistory" | "EmojiSuggest" | "Voice" | "VoiceCopy" | "TypingStats" | "CheckUpdate" | "BetaUpdates" | "Translate" | "TranslateFormal" | "TranslateOneShot"
    ) {
        if !matches!(value.as_str(), "True" | "False") {
            return Err("Invalid boolean setting".into());
        }
        update.insert(key, value);
    } else if key == "PageSize" {
        let number = value.parse::<u8>().map_err(|_| "Invalid candidate page size")?;
        if !(3..=9).contains(&number) {
            return Err("Candidate page size must be between 3 and 9".into());
        }
        update.insert(key, value);
    } else if key == "CandidateFontSize" && cfg!(any(target_os = "windows", target_os = "macos")) {
        let number = value.parse::<u8>().map_err(|_| "Invalid candidate font size")?;
        if !(10..=40).contains(&number) {
            return Err("Candidate font size must be between 10 and 40".into());
        }
        update.insert(key, value);
    } else if key == "VoiceSilenceTimeout" {
        let number = value.parse::<u32>().map_err(|_| "Invalid speech timeout")?;
        if number > 60_000 {
            return Err("Speech timeout must not exceed 60 seconds".into());
        }
        update.insert(key, value);
    } else {
        return Err("Setting is not editable here".into());
    }
    persist_settings(&update)
}

fn is_shortcut_setting(key: &str) -> bool {
    matches!(key, "EmojiKey" | "VoiceKey" | "ToggleKey" | "TranslateModeKey")
}

fn validate_shortcut_value(value: &str) -> Result<(), String> {
    if value.len() > 64 || !value.chars().all(|c| c.is_ascii_alphanumeric() || "_+.-".contains(c)) {
        return Err("Invalid shortcut value".into());
    }
    Ok(())
}

#[tauri::command]
fn save_shortcut_settings(updates: BTreeMap<String, String>) -> Result<(), String> {
    for (key, value) in &updates {
        if !is_shortcut_setting(key) {
            return Err("Setting is not a shortcut".into());
        }
        validate_shortcut_value(value)?;
    }
    if updates.is_empty() {
        return Ok(());
    }
    persist_settings(&updates)
}

fn persist_settings(updates: &BTreeMap<String, String>) -> Result<(), String> {
    let _guard = CONFIG_WRITE_LOCK.lock().map_err(|_| "Configuration writer is unavailable")?;
    write_updates(&config_path()?, updates)?;
    reload_input_method_config();
    Ok(())
}

fn write_updates(path: &Path, updates: &BTreeMap<String, String>) -> Result<(), String> {
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    let mut output = Vec::new();
    let mut in_section = false;
    let mut written = BTreeSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if !in_section && trimmed.starts_with('[') && trimmed.ends_with(']') {
            for (key, value) in updates {
                if !written.contains(key) {
                    output.push(format!("{key}={value}"));
                    written.insert(key.to_owned());
                }
            }
            in_section = true;
        }
        if !in_section {
            if let Some((key, _)) = line.split_once('=') {
                let key = key.trim();
                if let Some(value) = updates.get(key) {
                    output.push(format!("{key}={value}"));
                    written.insert(key.to_owned());
                    continue;
                }
            }
        }
        output.push(line.to_owned());
    }
    for (key, value) in updates {
        if !written.contains(key) {
            output.push(format!("{key}={value}"));
        }
    }
    let mut text = output.join("\n");
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let parent = path.parent().ok_or("Configuration path has no parent")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    staged.write_all(text.as_bytes()).map_err(|error| error.to_string())?;
    staged.as_file().sync_all().map_err(|error| error.to_string())?;
    staged.persist(path).map_err(|error| error.error.to_string())?;
    Ok(())
}

fn reload_input_method_config() {
    #[cfg(target_os = "linux")]
    {
        use std::process::{Command, Stdio};
        let _ = Command::new("gdbus")
            .args([
                "call", "--session",
                "--dest", "org.fcitx.Fcitx5",
                "--object-path", "/controller",
                "--method", "org.fcitx.Fcitx.Controller1.ReloadAddonConfig",
                "wowtype",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[tauri::command]
fn platform_name() -> &'static str {
    env::consts::OS
}

#[tauri::command]
fn network_policy() -> NetworkPolicyStatus {
    let policy = wowtype_platform_policy::NetworkPolicy::current();
    NetworkPolicyStatus {
        network_allowed: policy.allows_network(),
        message: (!policy.allows_network())
            .then_some(wowtype_platform_policy::OFFLINE_MODE_MESSAGE),
    }
}


fn main() {
    tauri::Builder::default()
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                window.set_decorations(cfg!(target_os = "macos"))?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_settings,
            default_settings,
            save_setting,
            save_shortcut_settings,
            load_custom_words,
            open_custom_words_in_editor,
            dictionary_sources,
            open_dictionary_homepage,
            import_custom_words,
            export_custom_words,
            edit_custom_words,
            load_stats,
            clear_stats,
            updates::installed_version,
            updates::check_for_update,
            updates::open_update_installer,
            platform_name,
            network_policy
        ])
        .run(tauri::generate_context!())
        .expect("failed to start WowType Settings");
}
