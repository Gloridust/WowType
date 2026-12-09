//! 配置上传与下载（spec §9.2、§9.3）。
//!
//! 配置**从不自动同步**：只有用户点「上传配置」/「下载配置」才会跑。
//! 只读写 `spec/config.json` 里 `sync = true` 的键；本机键、秘密、注释、
//! `[分组]`、未知键原样保留。上传不修改本地 conf；下载先写临时工作区，
//! 读回校验后用 [`install`] 原子替换。

use std::collections::BTreeMap;
use std::time::Duration;

use crate::datasync::apply::{install, Workspace};
use crate::datasync::dict::Summary;
use crate::datasync::lock::{self, FileLock};
use crate::datasync::schedule;
use crate::datasync::settings::{self, defs, BaselineEntry, SettingDef};
use crate::datasync::snapshot::{Kind, SettingEntry, Snapshot};
use crate::datasync::state::{self, Paths, SyncState};
use crate::datasync::storage::Storage;

/// 云端配置根目录。
const CONFIG_DIR: &str = "wowtype-sync/v1/config";
/// 每台设备自己的配置快照。
const CONFIG_DEVICES: &str = "wowtype-sync/v1/config/devices";
/// 整理生成的合并基线；下载时也当一份输入。
const CONFIG_MASTER: &str = "wowtype-sync/v1/config/master.wts";
/// 上传前按顺序建好的目录（父目录必须先存在）。
const MKCOL_DIRS: &[&str] = &[
    "wowtype-sync",
    "wowtype-sync/v1",
    "wowtype-sync/v1/config",
    "wowtype-sync/v1/config/devices",
];
/// 快照或条目时间比现在晚超过一小时，只警告，不拒绝（设备时钟可能不准）。
const SKEW_MS: u64 = 60 * 60 * 1000;
/// 等本机锁最多 5 秒（spec §9.1）。
const LOCK_WAIT: Duration = Duration::from_secs(5);
/// 摘要里最多列出多少个变化的键。
const MAX_LISTED_CHANGES: usize = 10;

/// 上传本机配置。取本机锁后调用 [`upload_locked`]。
pub fn upload(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    now_ms: u64,
) -> Result<Summary, String> {
    let lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    upload_locked(paths, state, storage, now_ms, &lock)
}

/// 同 [`upload`]，但调用方已经持有 `webdav.lock`（`compact` 用）。
pub(crate) fn upload_locked(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    now_ms: u64,
    _lock: &FileLock,
) -> Result<Summary, String> {
    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    match prepare_upload(paths, state, storage, &key, now_ms) {
        Ok(prepared) => {
            state.config_baseline = prepared.baseline;
            apply_success(state, now_ms);
            let saved = state::save(paths, state);
            saved?;
            Ok(Summary {
                uploaded_bytes: prepared.bytes.len(),
                ..Summary::default()
            })
        }
        Err(error) => {
            record_failure(state, paths, now_ms);
            Err(error)
        }
    }
}

/// 上传快照和新的基线；`put` 成功后才由调用方写回 state。
struct PreparedUpload {
    bytes: Vec<u8>,
    baseline: BTreeMap<String, BaselineEntry>,
}

/// spec §9.2 的上传主体：读本地 → 和基线比较 → 生成完整快照 → 上传。
fn prepare_upload(
    paths: &Paths,
    state: &SyncState,
    storage: &dyn Storage,
    key: &[u8; 20],
    now_ms: u64,
) -> Result<PreparedUpload, String> {
    create_dirs(storage)?;
    let text = read_conf_text(paths)?;
    let current = local_values(&text);
    let (entries, baseline) =
        upload_entries(&state.device_id, &state.config_baseline, &current, now_ms);

    let snapshot = Snapshot::config(&state.device_id, now_ms, entries);
    let bytes = snapshot
        .encode(key)
        .map_err(|err| format!("生成配置快照：{err}"))?;
    let path = format!("{CONFIG_DEVICES}/{}.wts", state.device_id);
    storage
        .put(&path, &bytes)
        .map_err(|err| format!("上传配置快照 {path}：{err}"))?;
    Ok(PreparedUpload { bytes, baseline })
}

/// 本机同步键相对基线有没有变化，返回快照条目和新基线。
///
/// - 和基线相同：沿用基线的 `updated_ms` / `device_id`，不刷新时间；
/// - 变了（含基线有、现在回默认 → `null`）：时间取 `now_ms`、设备取本机；
/// - 基线没有、当前也是默认：不上传。这样新设备第一次上传只带非默认值，
///   不会拿一台新机器的默认设置覆盖其他设备。
fn upload_entries(
    device_id: &str,
    baseline: &BTreeMap<String, BaselineEntry>,
    current: &BTreeMap<String, Option<String>>,
    now_ms: u64,
) -> (Vec<SettingEntry>, BTreeMap<String, BaselineEntry>) {
    let mut entries = Vec::new();
    let mut new_baseline = BTreeMap::new();

    for (key, value) in current {
        let entry = match baseline.get(key) {
            Some(old) if old.value == *value => {
                new_baseline.insert(key.clone(), old.clone());
                SettingEntry {
                    key: key.clone(),
                    value: value.clone(),
                    updated_ms: old.updated_ms,
                    device_id: old.device_id.clone(),
                }
            }
            Some(_) => {
                let updated = BaselineEntry {
                    value: value.clone(),
                    updated_ms: now_ms,
                    device_id: device_id.to_string(),
                };
                new_baseline.insert(key.clone(), updated);
                SettingEntry {
                    key: key.clone(),
                    value: value.clone(),
                    updated_ms: now_ms,
                    device_id: device_id.to_string(),
                }
            }
            None if value.is_some() => {
                let updated = BaselineEntry {
                    value: value.clone(),
                    updated_ms: now_ms,
                    device_id: device_id.to_string(),
                };
                new_baseline.insert(key.clone(), updated);
                SettingEntry {
                    key: key.clone(),
                    value: value.clone(),
                    updated_ms: now_ms,
                    device_id: device_id.to_string(),
                }
            }
            // 基线没有、当前是默认值：新设备第一次上传不带它。
            None => continue,
        };
        entries.push(entry);
    }

    (entries, new_baseline)
}

/// 下载云端配置。取本机锁后跑主体流程。
pub fn download(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    force: bool,
    now_ms: u64,
) -> Result<Summary, String> {
    let _lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    let workspace = Workspace::new(&paths.data_dir, "config")?;

    match run_download(paths, state, storage, &key, force, now_ms, &workspace) {
        Ok(Outcome::Applied(summary)) => {
            apply_success(state, now_ms);
            let saved = state::save(paths, state);
            workspace.finish(true);
            saved?;
            Ok(summary)
        }
        // 冲突或云端没有配置：本地和状态都不动。
        Ok(Outcome::Unchanged(summary)) => {
            workspace.finish(true);
            Ok(summary)
        }
        Err(error) => {
            record_failure(state, paths, now_ms);
            workspace.finish(false);
            Err(error)
        }
    }
}

/// 下载流程的结果。
enum Outcome {
    /// 已经安装并更新基线。
    Applied(Summary),
    /// 冲突、云端没有配置或没有可写入的键：什么都没改。
    Unchanged(Summary),
}

/// 读到的云端配置。
struct ConfigCloud {
    entries: Vec<SettingEntry>,
    warnings: Vec<String>,
    /// 成功解开的设备快照数（不含 master）。
    devices: usize,
    /// 云端至少有一个配置文件（哪怕解不开）。
    seen_file: bool,
}

/// spec §9.3 的主体流程。
fn run_download(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    key: &[u8; 20],
    force: bool,
    now_ms: u64,
    workspace: &Workspace,
) -> Result<Outcome, String> {
    // 新云端还没有 config 目录：建出来，让下面的 list 不因 404 失败。
    create_dirs(storage)?;
    let cloud = load_cloud(storage, key, now_ms)?;
    if !cloud.seen_file {
        return Ok(Outcome::Unchanged(Summary {
            warnings: vec!["云端还没有配置".to_string()],
            ..Summary::default()
        }));
    }

    let text = read_conf_text(paths)?;
    let current = local_values(&text);
    let (merged, conflicts) =
        settings::merge_settings(&state.config_baseline, &current, &cloud.entries);

    if !force && !conflicts.is_empty() {
        let mut warnings = cloud.warnings;
        warnings.push(format!(
            "本机有未上传的配置修改，与云端冲突：{}（先上传本机配置，或确认覆盖本地未上传的修改）",
            conflicts.join("、")
        ));
        return Ok(Outcome::Unchanged(Summary {
            devices: cloud.devices,
            warnings,
            ..Summary::default()
        }));
    }

    if merged.is_empty() {
        return Ok(Outcome::Unchanged(Summary {
            devices: cloud.devices,
            warnings: cloud.warnings,
            ..Summary::default()
        }));
    }

    // 只改同步键：注释、分组、本机键和未知键由 write_conf 原样保留。
    let new_text = settings::write_conf(&text, &merged);
    write_and_validate(workspace, &new_text, &merged)?;
    install(
        workspace,
        &paths.conf_file,
        "wowtype.conf",
        new_text.as_bytes(),
    )?;

    // 基线记云端胜者的值和时间，不能记成本次下载的时间。
    for (key, value) in &merged {
        if let Some(winner) = cloud_winner(&cloud.entries, key) {
            state.config_baseline.insert(
                key.clone(),
                BaselineEntry {
                    value: value.clone(),
                    updated_ms: winner.updated_ms,
                    device_id: winner.device_id.clone(),
                },
            );
        }
    }

    let changed: Vec<String> = merged
        .iter()
        .filter(|(key, value)| current.get(key.as_str()) != Some(value))
        .map(|(key, _)| key.clone())
        .collect();
    let mut warnings = cloud.warnings;
    if !changed.is_empty() {
        let listed: Vec<&str> = changed
            .iter()
            .take(MAX_LISTED_CHANGES)
            .map(String::as_str)
            .collect();
        let suffix = if changed.len() > MAX_LISTED_CHANGES {
            format!(
                "（共 {} 项，只列前 {MAX_LISTED_CHANGES} 项）",
                changed.len()
            )
        } else {
            String::new()
        };
        warnings.push(format!("已更新配置{suffix}：{}", listed.join("、")));
    }

    Ok(Outcome::Applied(Summary {
        devices: cloud.devices,
        warnings,
        ..Summary::default()
    }))
}

/// 把新 conf 写进工作区并读回校验。
fn write_and_validate(
    workspace: &Workspace,
    text: &str,
    merged: &BTreeMap<String, Option<String>>,
) -> Result<(), String> {
    let path = workspace.merged("wowtype.conf");
    std::fs::write(&path, text.as_bytes())
        .map_err(|err| format!("写入 {}：{err}", path.display()))?;
    let written =
        std::fs::read_to_string(&path).map_err(|err| format!("读回 {}：{err}", path.display()))?;
    validate_merged(&written, merged)
}

/// 读回 `wowtype.conf`，确认每个同步键都写对了、删除的键确实没了。
fn validate_merged(text: &str, merged: &BTreeMap<String, Option<String>>) -> Result<(), String> {
    let parsed = settings::read_conf(text);
    for (key, expected) in merged {
        match expected {
            Some(value) => {
                if parsed.get(key) != Some(value) {
                    return Err(format!(
                        "合并后的 {key} 校验失败：期望 {value:?}，读到 {:?}",
                        parsed.get(key)
                    ));
                }
            }
            None => {
                if parsed.contains_key(key) {
                    return Err(format!("合并后的 {key} 应该已删除，但文件里还在"));
                }
            }
        }
    }
    Ok(())
}

/// 云端每个键按 LWW 选出的胜者（时间相同按 `device_id` 字典序）。
fn cloud_winner<'a>(entries: &'a [SettingEntry], key: &str) -> Option<&'a SettingEntry> {
    entries
        .iter()
        .filter(|entry| entry.key == key)
        .max_by(|a, b| {
            a.updated_ms
                .cmp(&b.updated_ms)
                .then_with(|| a.device_id.cmp(&b.device_id))
        })
}

/// 读所有配置快照：`config/master.wts` 和 `config/devices/*.wts`。
fn load_cloud(storage: &dyn Storage, key: &[u8; 20], now_ms: u64) -> Result<ConfigCloud, String> {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut devices = 0usize;
    let mut seen_file = false;

    // master.wts 也是一份输入；不存在就算了。
    let root = storage
        .list(CONFIG_DIR)
        .map_err(|err| format!("列出云端配置目录：{err}"))?;
    if let Some(entry) = root
        .into_iter()
        .find(|entry| !entry.is_dir && entry.path.trim_matches('/') == CONFIG_MASTER)
    {
        seen_file = true;
        let bytes = storage
            .get(&entry.path)
            .map_err(|err| format!("下载 {}：{err}", entry.path))?;
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) => push_config(&mut entries, &mut warnings, snapshot, &entry.path, now_ms),
            Err(err) => warnings.push(format!("跳过云端配置快照 {}：{err}", entry.path)),
        }
    }

    let device_entries = storage
        .list(CONFIG_DEVICES)
        .map_err(|err| format!("列出云端配置快照：{err}"))?;
    for entry in device_entries {
        if entry.is_dir || !entry.path.ends_with(".wts") {
            continue;
        }
        seen_file = true;
        let bytes = storage
            .get(&entry.path)
            .map_err(|err| format!("下载 {}：{err}", entry.path))?;
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) => {
                devices += 1;
                push_config(&mut entries, &mut warnings, snapshot, &entry.path, now_ms);
            }
            Err(err) => warnings.push(format!("跳过云端配置快照 {}：{err}", entry.path)),
        }
    }

    Ok(ConfigCloud {
        entries,
        warnings,
        devices,
        seen_file,
    })
}

/// 收集一份配置快照里的设置项，时间在未来只警告。
fn push_config(
    entries: &mut Vec<SettingEntry>,
    warnings: &mut Vec<String>,
    snapshot: Snapshot,
    label: &str,
    now_ms: u64,
) {
    if snapshot.kind != Kind::Config {
        warnings.push(format!("跳过云端配置快照 {label}：不是配置快照"));
        return;
    }
    let limit = now_ms.saturating_add(SKEW_MS);
    let too_new =
        snapshot.created_ms > limit || snapshot.settings.iter().any(|e| e.updated_ms > limit);
    if too_new {
        warnings.push(format!(
            "{label} 的时间在未来（设备时钟可能不准），仍按时间合并"
        ));
    }
    entries.extend(snapshot.settings);
}

/// 读本地 `wowtype.conf`；不存在按空文件处理。
fn read_conf_text(paths: &Paths) -> Result<String, String> {
    match std::fs::read_to_string(&paths.conf_file) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("读取 {}：{err}", paths.conf_file.display())),
    }
}

/// 本地所有同步键的生效值（`normalize` 之后，默认/非法 → `None`）。
///
/// 读的时候还要按 spec/config.json 的 `whenMissing` 处理老版本留下的键，
/// 但推断出来的值只用于同步，绝不写回 conf 或快照。
fn local_values(text: &str) -> BTreeMap<String, Option<String>> {
    let raw = settings::read_conf(text);
    let mut values = BTreeMap::new();
    for def in defs().iter().filter(|def| def.sync) {
        let value = match legacy_when_missing(def, &raw) {
            Some(value) if !raw.contains_key(&def.key) => value,
            _ => settings::normalize(def, raw.get(&def.key).map(String::as_str)),
        };
        values.insert(def.key.clone(), value);
    }
    values
}

/// spec/config.json 的 `whenMissing`：文件里没有这一行时，从遗留键推出当前值。
fn legacy_when_missing(def: &SettingDef, raw: &BTreeMap<String, String>) -> Option<Option<String>> {
    match def.key.as_str() {
        // 没有 InputScheme 行时，Shuangpin=True 视作选了双拼。
        "InputScheme" => (raw.get("Shuangpin").map(String::as_str) == Some("True"))
            .then(|| settings::normalize(def, Some("Shuangpin"))),
        // 没有 TranslateLocal 行时，填了 TranslateBaseUrl 视作不用本地模型。
        "TranslateLocal" => raw
            .get("TranslateBaseUrl")
            .is_some_and(|url| !url.trim().is_empty())
            .then(|| settings::normalize(def, Some("False"))),
        _ => None,
    }
}

fn create_dirs(storage: &dyn Storage) -> Result<(), String> {
    for dir in MKCOL_DIRS {
        storage
            .mkcol(dir)
            .map_err(|err| format!("创建云端目录 {dir}：{err}"))?;
    }
    Ok(())
}

/// 成功：更新同步时间并清零失败计数。
fn apply_success(state: &mut SyncState, now_ms: u64) {
    state.last_attempt_ms = now_ms;
    state.last_success_ms = now_ms;
    state.failures = 0;
    state.next_due_ms = schedule::next_due(now_ms, 0, 0);
}

/// 失败：记一次尝试、累加失败次数，按退避规则排下一次。
fn record_failure(state: &mut SyncState, paths: &Paths, now_ms: u64) {
    state.last_attempt_ms = now_ms;
    state.failures = state.failures.saturating_add(1);
    state.next_due_ms = schedule::next_due(now_ms, state.failures, 0);
    // 状态都写不下去时只能放弃；原始错误更重要。
    let _ = state::save(paths, state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::snapshot::{Kind, Snapshot};
    use crate::datasync::storage::MemoryStorage;
    use crate::datasync::test_support::*;

    fn upload(f: &mut Fixture, storage: &MemoryStorage, now_ms: u64) {
        crate::datasync::config::upload(&f.paths, &mut f.state, storage, now_ms).unwrap();
    }

    fn download(f: &mut Fixture, storage: &MemoryStorage, force: bool, now_ms: u64) -> Vec<String> {
        crate::datasync::config::download(&f.paths, &mut f.state, storage, force, now_ms)
            .unwrap()
            .warnings
    }

    fn own_snapshot(storage: &MemoryStorage, device_id: &str) -> Snapshot {
        let path = format!("{CONFIG_DEVICES}/{device_id}.wts");
        Snapshot::decode(&storage.get_raw(&path).expect("云端应有本机配置快照"), &KEY).unwrap()
    }

    fn conf(f: &Fixture) -> String {
        std::fs::read_to_string(&f.paths.conf_file).unwrap()
    }

    #[test]
    fn upload_non_default_only_and_download_merge() {
        let mut a = fixture("a");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\nTypingStats=True\n").unwrap();
        upload(&mut a, &storage, NOW);

        // 基线里只有 PageSize（TypingStats 是 local）。
        assert!(a.state.config_baseline.contains_key("PageSize"));
        assert!(!a.state.config_baseline.contains_key("TypingStats"));
        assert_eq!(
            a.state.config_baseline["PageSize"].value.as_deref(),
            Some("5")
        );
        // 上传不修改本地 conf。
        assert_eq!(conf(&a), "PageSize=5\nTypingStats=True\n");

        let snap = own_snapshot(&storage, &a.state.device_id);
        assert_eq!(snap.kind, Kind::Config);
        assert!(snap
            .settings
            .iter()
            .any(|entry| entry.key == "PageSize" && entry.value.as_deref() == Some("5")));
        assert!(!snap.settings.iter().any(|entry| entry.key == "TypingStats"));

        // B 下载拿到 PageSize=5，保留自己的注释、本机键、分组和未知键。
        let mut b = fixture("b");
        std::fs::write(
            &b.paths.conf_file,
            "# mine\nTypingStats=False\nLexicon=/local/path\n[Hotkey]\nPageSize=3\n",
        )
        .unwrap();
        download(&mut b, &storage, true, NOW);
        let text = conf(&b);
        assert!(text.contains("# mine"), "{text}");
        assert!(text.contains("PageSize=5"), "{text}");
        assert!(text.contains("TypingStats=False"), "{text}");
        assert!(text.contains("Lexicon=/local/path"), "{text}");
        assert!(
            text.contains("[Hotkey]\nPageSize=3"),
            "分组里的不动：{text}"
        );
        assert!(!b.state.config_baseline.contains_key("TypingStats"));
        assert!(!b.state.config_baseline.contains_key("Lexicon"));
        // 下载保留云端胜者的时间，不能把时间顶到下载这一刻。
        assert_eq!(b.state.config_baseline["PageSize"].updated_ms, NOW);
        assert_eq!(
            b.state.config_baseline["PageSize"].device_id,
            a.state.device_id
        );
    }

    #[test]
    fn local_unuploaded_change_blocks_download() {
        let mut a = fixture("a");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\n").unwrap();
        upload(&mut a, &storage, NOW);

        let mut b = fixture("b");
        std::fs::write(&b.paths.conf_file, "PageSize=7\n").unwrap();
        let warnings = download(&mut b, &storage, false, NOW);
        assert!(
            warnings.iter().any(|warning| warning.contains("PageSize")),
            "{warnings:?}"
        );
        assert_eq!(conf(&b), "PageSize=7\n", "冲突时不能写本地");
        assert!(!b.state.config_baseline.contains_key("PageSize"));

        // force 覆盖本地未上传的修改。
        download(&mut b, &storage, true, NOW + 1);
        assert_eq!(conf(&b), "PageSize=5\n");
    }

    #[test]
    fn upload_keeps_baseline_timestamps_for_unchanged_keys() {
        let mut a = fixture("timestamps");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\nFuzzy=True\n").unwrap();
        upload(&mut a, &storage, NOW);
        assert_eq!(a.state.config_baseline["PageSize"].updated_ms, NOW);
        assert_eq!(a.state.config_baseline["Fuzzy"].updated_ms, NOW);

        // 没改过的键沿用基线时间，不刷新。
        upload(&mut a, &storage, NOW + 100);
        assert_eq!(a.state.config_baseline["PageSize"].updated_ms, NOW);
        assert_eq!(a.state.config_baseline["Fuzzy"].updated_ms, NOW);
        let snap = own_snapshot(&storage, &a.state.device_id);
        assert_eq!(
            snap.settings
                .iter()
                .find(|entry| entry.key == "PageSize")
                .unwrap()
                .updated_ms,
            NOW
        );

        // 只改 PageSize：它换新时间，Fuzzy 不动。
        std::fs::write(&a.paths.conf_file, "PageSize=6\nFuzzy=True\n").unwrap();
        upload(&mut a, &storage, NOW + 200);
        assert_eq!(a.state.config_baseline["PageSize"].updated_ms, NOW + 200);
        assert_eq!(
            a.state.config_baseline["PageSize"].value.as_deref(),
            Some("6")
        );
        assert_eq!(a.state.config_baseline["Fuzzy"].updated_ms, NOW);
        let snap = own_snapshot(&storage, &a.state.device_id);
        assert_eq!(
            snap.settings
                .iter()
                .find(|entry| entry.key == "PageSize")
                .unwrap()
                .updated_ms,
            NOW + 200
        );
        assert_eq!(
            snap.settings
                .iter()
                .find(|entry| entry.key == "Fuzzy")
                .unwrap()
                .updated_ms,
            NOW
        );
    }

    #[test]
    fn first_upload_only_uploads_non_default_keys() {
        let mut a = fixture("defaults");
        let storage = MemoryStorage::new();
        // 都是默认值或本机键：第一次上传没有可上传的设置项。
        std::fs::write(
            &a.paths.conf_file,
            "PageSize=9\nFuzzy=False\nTypingStats=True\n",
        )
        .unwrap();
        upload(&mut a, &storage, NOW);
        assert!(a.state.config_baseline.is_empty());
        let snap = own_snapshot(&storage, &a.state.device_id);
        assert!(snap.settings.is_empty(), "{:?}", snap.settings);
        assert_eq!(
            conf(&a),
            "PageSize=9\nFuzzy=False\nTypingStats=True\n",
            "上传不能改本地文件"
        );
    }

    #[test]
    fn upload_propagates_reset_to_default_as_null() {
        let mut a = fixture("reset-a");
        let mut b = fixture("reset-b");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\n").unwrap();
        upload(&mut a, &storage, NOW);
        download(&mut b, &storage, true, NOW);
        assert!(conf(&b).contains("PageSize=5"));

        // A 把 PageSize 删掉（回默认）：基线里记一条 null，时间取当前。
        std::fs::write(&a.paths.conf_file, "").unwrap();
        upload(&mut a, &storage, NOW + 1);
        let base = &a.state.config_baseline["PageSize"];
        assert_eq!(base.value, None);
        assert_eq!(base.updated_ms, NOW + 1);
        let snap = own_snapshot(&storage, &a.state.device_id);
        assert!(snap.settings.iter().any(|entry| entry.key == "PageSize"
            && entry.value.is_none()
            && entry.updated_ms == NOW + 1));

        // B 的 PageSize 与基线相同，没有未上传修改：null 会删除本地键。
        download(&mut b, &storage, false, NOW + 2);
        assert!(!conf(&b).contains("PageSize"), "{}", conf(&b));
        assert_eq!(b.state.config_baseline["PageSize"].value, None);
        assert_eq!(b.state.config_baseline["PageSize"].updated_ms, NOW + 1);
    }

    #[test]
    fn legacy_shuangpin_infers_input_scheme_without_writing_it() {
        let mut a = fixture("legacy-shuangpin");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "Shuangpin=True\n").unwrap();
        upload(&mut a, &storage, NOW);

        let snap = own_snapshot(&storage, &a.state.device_id);
        assert!(
            snap.settings
                .iter()
                .any(|entry| entry.key == "InputScheme"
                    && entry.value.as_deref() == Some("Shuangpin"))
        );
        assert!(
            !snap.settings.iter().any(|entry| entry.key == "Shuangpin"),
            "遗留键不能写进快照"
        );
        assert_eq!(
            a.state.config_baseline["InputScheme"].value.as_deref(),
            Some("Shuangpin")
        );
        assert_eq!(conf(&a), "Shuangpin=True\n", "不能补写 InputScheme");

        // 显式 InputScheme 覆盖遗留推断。
        std::fs::write(&a.paths.conf_file, "Shuangpin=True\nInputScheme=Wubi86\n").unwrap();
        upload(&mut a, &storage, NOW + 1);
        assert_eq!(
            a.state.config_baseline["InputScheme"].value.as_deref(),
            Some("Wubi86")
        );

        // 另一台机器也有遗留 Shuangpin、没有 InputScheme：与云端的双拼相同，
        // 不算冲突；下载写入显式 InputScheme，保留遗留行。
        let mut b = fixture("legacy-shuangpin-b");
        std::fs::write(&b.paths.conf_file, "Shuangpin=True\n").unwrap();
        // a 的最新快照现在是 Wubi86；让 b 先看双拼版本：重新用一台 A 写双拼。
        let mut c = fixture("legacy-shuangpin-c");
        std::fs::write(&c.paths.conf_file, "Shuangpin=True\n").unwrap();
        let storage2 = MemoryStorage::new();
        upload(&mut c, &storage2, NOW);
        download(&mut b, &storage2, false, NOW);
        let text = conf(&b);
        assert!(text.contains("InputScheme=Shuangpin"), "{text}");
        assert!(text.contains("Shuangpin=True"), "遗留行原样保留：{text}");
    }

    #[test]
    fn legacy_translate_base_url_infers_local_off() {
        let mut a = fixture("legacy-translate");
        let storage = MemoryStorage::new();
        std::fs::write(
            &a.paths.conf_file,
            "TranslateBaseUrl=https://api.example.com/v1\n",
        )
        .unwrap();
        upload(&mut a, &storage, NOW);
        let snap = own_snapshot(&storage, &a.state.device_id);
        assert!(snap
            .settings
            .iter()
            .any(|entry| entry.key == "TranslateLocal" && entry.value.as_deref() == Some("False")));
        assert!(snap
            .settings
            .iter()
            .any(|entry| entry.key == "TranslateBaseUrl"
                && entry.value.as_deref() == Some("https://api.example.com/v1")));
        assert_eq!(
            a.state.config_baseline["TranslateLocal"].value.as_deref(),
            Some("False")
        );

        // 显式 TranslateLocal 优先；空 TranslateBaseUrl 不推断。
        let mut b = fixture("legacy-translate-explicit");
        std::fs::write(
            &b.paths.conf_file,
            "TranslateLocal=True\nTranslateBaseUrl=https://api.example.com/v1\n",
        )
        .unwrap();
        upload(&mut b, &storage, NOW);
        let snap = own_snapshot(&storage, &b.state.device_id);
        assert!(!snap
            .settings
            .iter()
            .any(|entry| entry.key == "TranslateLocal"));
        assert!(!b.state.config_baseline.contains_key("TranslateLocal"));

        let mut c = fixture("legacy-translate-blank");
        std::fs::write(&c.paths.conf_file, "TranslateBaseUrl=   \n").unwrap();
        upload(&mut c, &storage, NOW);
        let snap = own_snapshot(&storage, &c.state.device_id);
        assert!(!snap
            .settings
            .iter()
            .any(|entry| entry.key == "TranslateLocal"));
    }

    #[test]
    fn corrupt_snapshot_is_skipped_with_warning() {
        let mut a = fixture("corrupt-a");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\n").unwrap();
        upload(&mut a, &storage, NOW);
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/deadbeefdeadbeef.wts"),
            b"not a snapshot",
        );

        let mut b = fixture("corrupt-b");
        std::fs::write(&b.paths.conf_file, "# keep\n").unwrap();
        let warnings = download(&mut b, &storage, true, NOW);
        assert!(
            warnings.iter().any(|warning| warning.contains("跳过")),
            "{warnings:?}"
        );
        assert!(conf(&b).contains("PageSize=5"), "{}", conf(&b));
    }

    #[test]
    fn download_reads_master_and_warns_about_future_entries() {
        let storage = MemoryStorage::new();
        let future = NOW + 2 * 60 * 60 * 1000;
        let master = Snapshot::config(
            "feedfacefeedface",
            NOW,
            vec![SettingEntry {
                key: "PageSize".into(),
                value: Some("5".into()),
                updated_ms: NOW,
                device_id: "feedfacefeedface".into(),
            }],
        );
        storage.put_raw(CONFIG_MASTER, &master.encode(&KEY).unwrap());
        let device = Snapshot::config(
            "deadbeefdeadbeef",
            NOW,
            vec![SettingEntry {
                key: "Fuzzy".into(),
                value: Some("True".into()),
                updated_ms: future,
                device_id: "deadbeefdeadbeef".into(),
            }],
        );
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/deadbeefdeadbeef.wts"),
            &device.encode(&KEY).unwrap(),
        );

        let mut b = fixture("master");
        std::fs::write(&b.paths.conf_file, "# keep\n").unwrap();
        let warnings = download(&mut b, &storage, true, NOW);
        let text = conf(&b);
        assert!(text.contains("PageSize=5"), "{text}");
        assert!(text.contains("Fuzzy=True"), "{text}");
        assert!(text.contains("# keep"), "{text}");
        assert!(
            warnings.iter().any(|warning| warning.contains("未来")),
            "{warnings:?}"
        );
        assert_eq!(b.state.config_baseline["PageSize"].updated_ms, NOW);
        assert_eq!(b.state.config_baseline["Fuzzy"].updated_ms, future);
    }

    #[test]
    fn missing_cloud_config_does_not_touch_local() {
        let mut f = fixture("no-cloud");
        let storage = MemoryStorage::new();
        std::fs::write(&f.paths.conf_file, "# keep\nPageSize=5\n").unwrap();
        let warnings = download(&mut f, &storage, true, NOW);
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("云端还没有配置")),
            "{warnings:?}"
        );
        assert_eq!(conf(&f), "# keep\nPageSize=5\n");
        assert!(f.state.config_baseline.is_empty());
    }
}
