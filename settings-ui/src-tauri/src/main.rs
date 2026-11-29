use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::Manager;

static CONFIG_WRITE_LOCK: Mutex<()> = Mutex::new(());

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

#[tauri::command]
fn load_candidate_settings() -> Result<CandidateSettings, String> {
    let path = config_path()?;
    let values = read_top_level(&path)?;
    let mut settings = CandidateSettings::default();
    if let Some(value) = values.get("CandidateLayout") {
        if matches!(value.as_str(), "Horizontal" | "Vertical") {
            settings.layout.clone_from(value);
        }
    }
    if let Some(value) = values.get("PageSize").and_then(|v| v.parse::<u8>().ok()) {
        if (3..=9).contains(&value) {
            settings.page_size = value;
        }
    }
    if let Some(value) = values.get("CandidateFontSize").and_then(|v| v.parse::<u8>().ok()) {
        if (10..=40).contains(&value) {
            settings.font_size = value;
        }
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
    Ok(settings)
}

#[tauri::command]
fn save_candidate_setting(key: String, value: String) -> Result<(), String> {
    let _guard = CONFIG_WRITE_LOCK.lock().map_err(|_| "Configuration writer is unavailable")?;
    let mut allowed = BTreeMap::new();
    allowed.insert("CandidateLayout", BTreeSet::from(["Horizontal", "Vertical"]));
    allowed.insert("ArrowKeys", BTreeSet::from(["Candidates", "Caret"]));
    allowed.insert("SelectKeys", BTreeSet::from(["Off", "Semicolon", "SemicolonQuote"]));
    allowed.insert("SettingsTheme", BTreeSet::from(["System", "Light", "Dark"]));
    allowed.insert("SettingsAccent", BTreeSet::from(["Green", "Blue", "Purple", "Orange", "Pink"]));
    let mut update = BTreeMap::new();
    if let Some(choices) = allowed.get(key.as_str()) {
        if !choices.contains(value.as_str()) {
            return Err("Invalid setting value".into());
        }
        update.insert(key, value);
    } else if matches!(
        key.as_str(),
        "PageKeysMinusEqual" | "PageKeysBracket" | "PageKeysCommaPeriod" | "PageKeysTab" | "PickChar" | "Association"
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
    } else {
        return Err("Setting is not editable here".into());
    }
    write_updates(&config_path()?, &update)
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
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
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

#[tauri::command]
fn platform_name() -> &'static str {
    env::consts::OS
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
            load_candidate_settings,
            save_candidate_setting,
            platform_name
        ])
        .run(tauri::generate_context!())
        .expect("failed to start WowType Settings");
}
