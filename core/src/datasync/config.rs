//! 配置上传与下载（spec §9.2、§9.3）。
//!
//! 配置**从不自动同步**：只有用户点「上传配置」/「下载配置」才会跑。
//! 只读写 `spec/config.json` 里 `sync = true` 的键；本机键、秘密、注释、
//! `[分组]`、未知键原样保留。上传不修改本地 conf；下载先写临时工作区，
//! 读回校验后用 [`install`] 原子替换。

use std::collections::BTreeMap;
use std::time::Duration;

use wowtype_sync::envelope;

use crate::datasync::apply::{install, Workspace};
use crate::datasync::dict::{self, Summary};
use crate::datasync::lock::{self, FileLock};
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
    "wowtype-sync/v1/meta",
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
    if !dict::valid_device_id(&state.device_id) {
        return Err("同步状态缺少有效的设备号".to_string());
    }
    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    let prepared = prepare_upload(paths, state, storage, &key, now_ms)?;
    state.config_baseline = prepared.baseline;
    state::save(paths, state)?;
    Ok(Summary {
        uploaded_bytes: prepared.bytes.len(),
        warnings: prepared.warnings,
        ..Summary::default()
    })
}

/// 上传快照、新的基线和补写 keycheck 时的提示；`put` 成功后才由调用方写回 state。
struct PreparedUpload {
    bytes: Vec<u8>,
    baseline: BTreeMap<String, BaselineEntry>,
    warnings: Vec<String>,
}

/// spec §9.2 的上传主体：读本地 → 和基线比较 → 生成完整快照 → 上传。
fn prepare_upload(
    paths: &Paths,
    state: &SyncState,
    storage: &dyn Storage,
    key: &[u8; 20],
    now_ms: u64,
) -> Result<PreparedUpload, String> {
    // 先读本地配置：文件不在而基线里又有键时，绝不能上传「每个键都是删除」的空快照，
    // 那会把其他设备上的设置全部清掉。基线为空（新设备第一次上传）才允许空快照。
    let text = match read_conf_text(paths)? {
        Some(text) => text,
        None if state.config_baseline.is_empty() => String::new(),
        None => {
            return Err(format!(
                "找不到 {}：为避免把云端设置全部删掉，已中止上传。先打开一次输入法/设置生成配置，或确认配置文件路径",
                paths.conf_file.display()
            ))
        }
    };
    create_dirs(storage)?;
    // 先验同步密钥：不对时一个云端文件都不写，避免覆盖本机可读的快照。
    // keycheck 不在时，用云端的配置/词库快照试一下，防止丢过 keycheck 的设备用错密钥
    // 覆盖自己的快照、再写一份把别人锁在外面的 keycheck。
    let warnings = dict::verify_or_probe_keycheck(storage, key)?;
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

    Ok(PreparedUpload {
        bytes,
        baseline,
        warnings,
    })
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
    if !dict::valid_device_id(&state.device_id) {
        return Err("同步状态缺少有效的设备号".to_string());
    }
    let _lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    let workspace = Workspace::new(&paths.data_dir, "config")?;

    match run_download(paths, state, storage, &key, force, now_ms, &workspace) {
        Ok(Outcome::Applied(summary)) => {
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
    /// 至少有一份文件能解开（用来判断密钥是不是错了）。
    decoded_any: bool,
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
    // 先验同步密钥：keycheck 存在但对不上时立刻中止，什么都不读、不写。
    let keycheck_present = dict::verify_keycheck(storage, key)?;
    let mut cloud = load_cloud(storage, key, now_ms)?;
    if !keycheck_present {
        // 没有 keycheck 的老云端：有文件却一份都解不开，多半是密钥不对。
        if cloud.seen_file && !cloud.decoded_any {
            return Err("同步密钥不对：云端配置快照都解不开".to_string());
        }
        // 能解开就证明密钥可用，补写 keycheck 供下次先验。
        if cloud.decoded_any {
            if let Err(err) = storage.put_new(dict::KEYCHECK, &envelope::seal_keycheck(key)) {
                cloud.warnings.push(format!("补写 keycheck 失败：{err}"));
            }
        }
    }
    if !cloud.seen_file {
        return Ok(Outcome::Unchanged(Summary {
            warnings: vec!["云端还没有配置".to_string()],
            ..Summary::default()
        }));
    }

    let text = read_conf_text(paths)?.unwrap_or_default();
    let current = local_values(&text);
    // 云端一条非法/超范围的设置不能拖垮整次下载：校验、夹到范围内，坏的跳过并警告。
    let (entries, bad_settings) = settings::sanitize_cloud(&cloud.entries);
    cloud.warnings.extend(bad_settings);
    let (merged, conflicts) = settings::merge_settings(&state.config_baseline, &current, &entries);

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
    // 合并结果是 `null` 但遗留键会让「删除」后重新推断出非默认值时，改写成显式默认值，
    // 否则每次下载都会和 `null` 基线冲突。
    let write_changes = materialize_defaults(&text, &merged);
    let new_text = settings::write_conf(&text, &write_changes);
    write_and_validate(workspace, &new_text, &write_changes, &merged)?;
    install(
        workspace,
        &paths.conf_file,
        "wowtype.conf",
        new_text.as_bytes(),
    )?;

    // 基线记云端胜者的值和时间，不能记成本次下载的时间。
    for (key, value) in &merged {
        if let Some(winner) = cloud_winner(&entries, key) {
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
    write_changes: &BTreeMap<String, Option<String>>,
    merged: &BTreeMap<String, Option<String>>,
) -> Result<(), String> {
    let path = workspace.merged("wowtype.conf");
    std::fs::write(&path, text.as_bytes())
        .map_err(|err| format!("写入 {}：{err}", path.display()))?;
    let written =
        std::fs::read_to_string(&path).map_err(|err| format!("读回 {}：{err}", path.display()))?;
    validate_merged(&written, write_changes, merged)
}

/// 读回 `wowtype.conf`：写入的原始值要对，带 `whenMissing` 推断的生效值也要等于合并结果。
fn validate_merged(
    text: &str,
    write_changes: &BTreeMap<String, Option<String>>,
    merged: &BTreeMap<String, Option<String>>,
) -> Result<(), String> {
    let parsed = settings::read_conf(text);
    for (key, expected) in write_changes {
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

    let effective = local_values(text);
    for (key, expected) in merged {
        if effective.get(key) != Some(expected) {
            return Err(format!(
                "合并后的 {key} 生效值校验失败：期望 {expected:?}，读到 {:?}",
                effective.get(key)
            ));
        }
    }
    Ok(())
}

/// 合并结果是 `null` 时，如果删掉这一行会重新触发 `whenMissing` 推断，
/// 就写回显式默认值，让生效值真的是默认。
fn materialize_defaults(
    text: &str,
    merged: &BTreeMap<String, Option<String>>,
) -> BTreeMap<String, Option<String>> {
    // 判断 `whenMissing` 要看「应用合并结果之后」的 conf：触发键本身可能就在
    // 同一次合并里被写入（例如云端同时给出 TranslateBaseUrl=url 和
    // TranslateLocal=null）。
    let mut post_merge = settings::read_conf(text);
    for (key, value) in merged {
        match value {
            Some(value) => {
                post_merge.insert(key.clone(), value.clone());
            }
            None => {
                post_merge.remove(key);
            }
        }
    }

    let mut changes = merged.clone();
    for (key, value) in merged {
        if value.is_some() {
            continue;
        }
        let Some(def) = defs().iter().find(|def| def.key == *key) else {
            continue;
        };
        if legacy_when_missing(def, &post_merge).is_some() {
            changes.insert(key.clone(), Some(effective_default(def)));
        }
    }
    changes
}

/// 设置项写进文件的默认值（`platformDefault` 优先）。
fn effective_default(def: &SettingDef) -> String {
    def.platform_default
        .clone()
        .unwrap_or_else(|| def.default.clone())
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
    let mut decoded_any = false;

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
            Ok(snapshot) => {
                decoded_any = true;
                push_config(&mut entries, &mut warnings, snapshot, &entry.path, now_ms);
            }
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
                decoded_any = true;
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
        decoded_any,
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
    if snapshot.kind != Kind::Config && snapshot.kind != Kind::Master {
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

/// 读本地 `wowtype.conf`；不存在时返回 `None`（上传和下载对缺失的处理不同）。
fn read_conf_text(paths: &Paths) -> Result<Option<String>, String> {
    match std::fs::read_to_string(&paths.conf_file) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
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
    for def in defs()
        .iter()
        .filter(|def| def.sync && settings::applies_to_platform(def))
    {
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
        // 老云端没有 keycheck：解开快照后补写一份。
        let keycheck = storage
            .get_raw(crate::datasync::dict::KEYCHECK)
            .expect("下载后应补写 keycheck");
        assert!(envelope::check_keycheck(&KEY, &keycheck));
    }

    #[test]
    fn download_accepts_master_kind_for_master_file() {
        // spec §6.2/§9.4：master 快照用 Kind::Master；下载也要把它当一份输入。
        let storage = MemoryStorage::new();
        let mut master = Snapshot::config(
            "feedfacefeedface",
            NOW,
            vec![SettingEntry {
                key: "PageSize".into(),
                value: Some("5".into()),
                updated_ms: NOW,
                device_id: "feedfacefeedface".into(),
            }],
        );
        master.kind = Kind::Master;
        storage.put_raw(CONFIG_MASTER, &master.encode(&KEY).unwrap());

        let mut b = fixture("master-kind");
        std::fs::write(&b.paths.conf_file, "# keep\n").unwrap();
        let warnings = download(&mut b, &storage, true, NOW);
        let text = conf(&b);
        assert!(text.contains("PageSize=5"), "{text}");
        assert!(text.contains("# keep"), "{text}");
        assert_eq!(b.state.config_baseline["PageSize"].updated_ms, NOW);
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("不是配置快照")),
            "Kind::Master 的 master 不能被当成坏文件：{warnings:?}"
        );
    }

    #[test]
    fn wrong_key_upload_does_not_write_and_download_errors() {
        let mut f = fixture("wrong-key");
        let storage = MemoryStorage::new();
        let before = "# mine\nPageSize=5\n";
        std::fs::write(&f.paths.conf_file, before).unwrap();
        // 云端已经有另一把密钥写的 keycheck。
        storage.put_raw(
            crate::datasync::dict::KEYCHECK,
            &envelope::seal_keycheck(&[0x99; 20]),
        );

        let err =
            crate::datasync::config::upload(&f.paths, &mut f.state, &storage, NOW).unwrap_err();
        assert!(err.contains("密钥"), "{err}");
        assert!(
            storage
                .get_raw(&format!("{CONFIG_DEVICES}/{}.wts", f.state.device_id))
                .is_none(),
            "密钥不对时不能写本机快照"
        );
        assert!(f.state.config_baseline.is_empty());

        let err = crate::datasync::config::download(&f.paths, &mut f.state, &storage, true, NOW)
            .unwrap_err();
        assert!(err.contains("密钥"), "{err}");
        assert_eq!(conf(&f), before);
        assert!(f.state.config_baseline.is_empty());
    }

    #[test]
    fn wrong_key_download_rejects_undecodable_snapshots_without_keycheck() {
        let mut f = fixture("wrong-key-fallback");
        let storage = MemoryStorage::new();
        let before = "# keep\nPageSize=5\n";
        std::fs::write(&f.paths.conf_file, before).unwrap();
        // 没有 keycheck 的老云端：有快照但用的是另一把密钥。
        let snap = Snapshot::config("feedfacefeedface", NOW, vec![]);
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/feedfacefeedface.wts"),
            &snap.encode(&[0x99; 20]).unwrap(),
        );

        let err = crate::datasync::config::download(&f.paths, &mut f.state, &storage, true, NOW)
            .unwrap_err();
        assert!(err.contains("密钥"), "{err}");
        assert_eq!(conf(&f), before);
        assert!(f.state.config_baseline.is_empty());
    }

    #[test]
    fn config_ops_leave_dict_schedule_untouched_and_persist_state() {
        let mut a = fixture("schedule");
        let storage = MemoryStorage::new();
        std::fs::write(&a.paths.conf_file, "PageSize=5\n").unwrap();
        a.state.last_attempt_ms = 111;
        a.state.last_success_ms = 222;
        a.state.failures = 3;
        a.state.next_due_ms = 333;

        upload(&mut a, &storage, NOW);
        assert_eq!(a.state.last_attempt_ms, 111);
        assert_eq!(a.state.last_success_ms, 222);
        assert_eq!(a.state.failures, 3);
        assert_eq!(a.state.next_due_ms, 333);
        // 上传补写了 keycheck，并持久化基线。
        let keycheck = storage.get_raw(crate::datasync::dict::KEYCHECK).unwrap();
        assert!(envelope::check_keycheck(&KEY, &keycheck));
        let loaded = crate::datasync::state::load(&a.paths).unwrap();
        assert_eq!(loaded.config_baseline, a.state.config_baseline);
        assert_eq!(loaded.last_attempt_ms, 111);
        assert_eq!(loaded.last_success_ms, 222);
        assert_eq!(loaded.failures, 3);
        assert_eq!(loaded.next_due_ms, 333);

        download(&mut a, &storage, true, NOW + 1);
        assert_eq!(a.state.last_attempt_ms, 111);
        assert_eq!(a.state.last_success_ms, 222);
        assert_eq!(a.state.failures, 3);
        assert_eq!(a.state.next_due_ms, 333);
        let reloaded = crate::datasync::state::load(&a.paths).unwrap();
        assert_eq!(reloaded.config_baseline, a.state.config_baseline);
        assert_eq!(reloaded.next_due_ms, 333);
    }

    #[test]
    fn legacy_null_reset_materializes_explicit_default() {
        // InputScheme：云端 null 时，遗留 Shuangpin=True 会让删除后重新推断成双拼，
        // 所以要写回显式默认 Quanpin。
        let storage = MemoryStorage::new();
        let mut a = fixture("legacy-reset-a");
        std::fs::write(&a.paths.conf_file, "InputScheme=Shuangpin\n").unwrap();
        upload(&mut a, &storage, NOW);
        std::fs::write(&a.paths.conf_file, "").unwrap();
        upload(&mut a, &storage, NOW + 1);
        assert_eq!(a.state.config_baseline["InputScheme"].value, None);

        let mut b = fixture("legacy-reset-b");
        std::fs::write(&b.paths.conf_file, "Shuangpin=True\n").unwrap();
        download(&mut b, &storage, true, NOW);
        let text = conf(&b);
        assert!(text.contains("InputScheme=Quanpin"), "{text}");
        assert!(text.contains("Shuangpin=True"), "遗留行保留：{text}");
        assert_eq!(b.state.config_baseline["InputScheme"].value, None);
        assert_eq!(local_values(&text)["InputScheme"], None);
        // 第二次下载不能再报冲突。
        let warnings = download(&mut b, &storage, false, NOW + 2);
        assert!(
            !warnings.iter().any(|warning| warning.contains("冲突")),
            "{warnings:?}"
        );
        assert_eq!(conf(&b), text);
        // TranslateLocal 的同一次合并场景见
        // `cloud_null_reset_with_url_in_same_merge_materializes_default`。
    }

    #[test]
    fn cloud_null_reset_with_url_in_same_merge_materializes_default() {
        let storage = MemoryStorage::new();
        let mut a = fixture("same-merge-a");
        let url = "https://api.example.com/v1";
        // A 先上传 URL（遗留推断出 TranslateLocal=False），再切回本地翻译但保留 URL：
        // 云端同时出现 TranslateBaseUrl=Some(url) 和 TranslateLocal=null。
        std::fs::write(&a.paths.conf_file, format!("TranslateBaseUrl={url}\n")).unwrap();
        upload(&mut a, &storage, NOW);
        std::fs::write(
            &a.paths.conf_file,
            format!("TranslateBaseUrl={url}\nTranslateLocal=True\n"),
        )
        .unwrap();
        upload(&mut a, &storage, NOW + 1);
        assert_eq!(a.state.config_baseline["TranslateLocal"].value, None);

        // B 的本地 conf 没有 URL；URL 和 TranslateLocal=null 在同一次合并里到达。
        let mut b = fixture("same-merge-b");
        std::fs::write(&b.paths.conf_file, "# fresh\n").unwrap();
        let warnings = download(&mut b, &storage, true, NOW + 2);
        assert!(
            !warnings.iter().any(|warning| warning.contains("校验失败")),
            "{warnings:?}"
        );
        let text = conf(&b);
        assert!(text.contains(&format!("TranslateBaseUrl={url}")), "{text}");
        assert!(text.contains("TranslateLocal=True"), "{text}");
        assert_eq!(local_values(&text)["TranslateLocal"], None);
        assert_eq!(b.state.config_baseline["TranslateLocal"].value, None);

        // 第二次下载不再冲突。
        let warnings = download(&mut b, &storage, false, NOW + 3);
        assert!(
            !warnings.iter().any(|warning| warning.contains("冲突")),
            "{warnings:?}"
        );
        assert_eq!(conf(&b), text);
    }

    #[test]
    fn local_values_match_platform_sync_policy() {
        let values = local_values("");
        for def in defs() {
            if !def.sync {
                assert!(!values.contains_key(&def.key), "{} 不该同步", def.key);
            } else {
                assert_eq!(
                    values.contains_key(&def.key),
                    settings::applies_to_platform(def),
                    "{} 的平台过滤",
                    def.key
                );
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn unsupported_platform_key_is_neither_uploaded_nor_tombstoned() {
        let mut f = fixture("platform-key");
        let storage = MemoryStorage::new();
        // CandidateFontSize 只有 macOS / Windows 有。
        std::fs::write(&f.paths.conf_file, "CandidateFontSize=20\nPageSize=5\n").unwrap();
        upload(&mut f, &storage, NOW);
        assert!(!f.state.config_baseline.contains_key("CandidateFontSize"));
        assert!(f.state.config_baseline.contains_key("PageSize"));
        let snap = own_snapshot(&storage, &f.state.device_id);
        assert!(!snap
            .settings
            .iter()
            .any(|entry| entry.key == "CandidateFontSize"));

        // 删掉本机键后再上传，也不能变成墓碑。
        std::fs::write(&f.paths.conf_file, "PageSize=5\n").unwrap();
        upload(&mut f, &storage, NOW + 1);
        let snap = own_snapshot(&storage, &f.state.device_id);
        assert!(!snap
            .settings
            .iter()
            .any(|entry| entry.key == "CandidateFontSize"));
        assert_eq!(conf(&f), "PageSize=5\n");
    }

    #[test]
    fn invalid_device_id_errors_without_remote_writes() {
        let mut f = fixture("bad-id");
        let storage = MemoryStorage::new();
        f.state.device_id = "zzzzzzzzzzzzzzzz".to_string();
        std::fs::write(&f.paths.conf_file, "PageSize=5\n").unwrap();

        let err =
            crate::datasync::config::upload(&f.paths, &mut f.state, &storage, NOW).unwrap_err();
        assert!(err.contains("设备号"), "{err}");
        assert!(storage.list(CONFIG_DIR).unwrap().is_empty());
        assert!(storage.list(CONFIG_DEVICES).unwrap().is_empty());

        let err = crate::datasync::config::download(&f.paths, &mut f.state, &storage, true, NOW)
            .unwrap_err();
        assert!(err.contains("设备号"), "{err}");
        assert_eq!(conf(&f), "PageSize=5\n");
        assert!(f.state.config_baseline.is_empty());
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

    #[test]
    fn upload_refuses_missing_conf_when_baseline_is_not_empty() {
        let mut f = fixture("missing-conf");
        let storage = MemoryStorage::new();
        f.state.config_baseline.insert(
            "PageSize".into(),
            BaselineEntry {
                value: Some("5".into()),
                updated_ms: NOW,
                device_id: f.state.device_id.clone(),
            },
        );
        std::fs::remove_file(&f.paths.conf_file).unwrap();

        let err =
            crate::datasync::config::upload(&f.paths, &mut f.state, &storage, NOW).unwrap_err();
        assert!(err.contains("wowtype.conf"), "{err}");
        assert!(err.contains("中止"), "{err}");
        // 拒绝时一个云端文件都不写，基线也不能动。
        assert!(storage
            .get_raw(&format!("{CONFIG_DEVICES}/{}.wts", f.state.device_id))
            .is_none());
        assert!(storage.get_raw(crate::datasync::dict::KEYCHECK).is_none());
        assert_eq!(
            f.state.config_baseline["PageSize"].value.as_deref(),
            Some("5")
        );
    }

    #[test]
    fn upload_allows_empty_snapshot_with_empty_baseline() {
        let mut f = fixture("missing-conf-fresh");
        let storage = MemoryStorage::new();
        std::fs::remove_file(&f.paths.conf_file).unwrap();

        upload(&mut f, &storage, NOW);
        let snap = own_snapshot(&storage, &f.state.device_id);
        assert!(snap.settings.is_empty(), "{:?}", snap.settings);
        assert!(f.state.config_baseline.is_empty());
    }

    #[test]
    fn upload_probes_snapshots_when_keycheck_is_missing() {
        // 云端没有 keycheck，但有一份另一个密钥写的配置快照：上传必须中止，
        // 不能覆盖本机快照，也不能写一份把真正密钥锁在外面的 keycheck。
        let mut f = fixture("probe-wrong-key");
        let storage = MemoryStorage::new();
        std::fs::write(&f.paths.conf_file, "PageSize=5\n").unwrap();
        let foreign = Snapshot::config("feedfacefeedface", NOW, vec![]);
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/feedfacefeedface.wts"),
            &foreign.encode(&[0x99; 20]).unwrap(),
        );

        let err =
            crate::datasync::config::upload(&f.paths, &mut f.state, &storage, NOW).unwrap_err();
        assert!(err.contains("密钥"), "{err}");
        assert!(storage
            .get_raw(&format!("{CONFIG_DEVICES}/{}.wts", f.state.device_id))
            .is_none());
        assert!(storage.get_raw(crate::datasync::dict::KEYCHECK).is_none());
        assert!(f.state.config_baseline.is_empty());

        // 同一把密钥写的快照能解开：补写 keycheck，上传照常进行。
        let mut g = fixture("probe-good-key");
        let storage = MemoryStorage::new();
        std::fs::write(&g.paths.conf_file, "PageSize=5\n").unwrap();
        let friend = Snapshot::config("feedfacefeedface", NOW, vec![]);
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/feedfacefeedface.wts"),
            &friend.encode(&KEY).unwrap(),
        );
        upload(&mut g, &storage, NOW);
        let keycheck = storage
            .get_raw(crate::datasync::dict::KEYCHECK)
            .expect("探测成功后应补写 keycheck");
        assert!(envelope::check_keycheck(&KEY, &keycheck));
        assert_eq!(
            g.state.config_baseline["PageSize"].value.as_deref(),
            Some("5")
        );
    }

    #[test]
    fn invalid_or_out_of_range_cloud_setting_is_clamped_or_skipped() {
        let storage = MemoryStorage::new();
        let device = "feedfacefeedface";
        let snapshot = Snapshot::config(
            device,
            NOW,
            vec![
                // 数字超范围：夹到 60000，仍然生效。
                SettingEntry {
                    key: "VoiceSilenceTimeout".into(),
                    value: Some("999999".into()),
                    updated_ms: NOW,
                    device_id: device.into(),
                },
                // 非法枚举：跳过这一条并警告，不能中止整次下载。
                SettingEntry {
                    key: "CandidateLayout".into(),
                    value: Some("Sideways".into()),
                    updated_ms: NOW,
                    device_id: device.into(),
                },
                // 超范围后变成默认值：当作删除（写回时回默认）。
                SettingEntry {
                    key: "PageSize".into(),
                    value: Some("12".into()),
                    updated_ms: NOW,
                    device_id: device.into(),
                },
            ],
        );
        storage.put_raw(
            &format!("{CONFIG_DEVICES}/{device}.wts"),
            &snapshot.encode(&KEY).unwrap(),
        );

        let mut b = fixture("bad-cloud-value");
        std::fs::write(&b.paths.conf_file, "# keep\n").unwrap();
        let warnings = download(&mut b, &storage, true, NOW);
        let text = conf(&b);
        assert!(text.contains("# keep"), "{text}");
        assert!(text.contains("VoiceSilenceTimeout=60000"), "{text}");
        assert!(!text.contains("CandidateLayout"), "{text}");
        assert!(!text.contains("PageSize=12"), "{text}");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("CandidateLayout") && warning.contains("跳过")),
            "{warnings:?}"
        );
        assert_eq!(
            b.state.config_baseline["VoiceSilenceTimeout"]
                .value
                .as_deref(),
            Some("60000")
        );
        assert_eq!(b.state.config_baseline["PageSize"].value, None);
        assert!(!b.state.config_baseline.contains_key("CandidateLayout"));
        // 下载写出来的配置自己也要能通过校验（不会因为坏值报错）。
        assert_eq!(
            local_values(&text)["VoiceSilenceTimeout"],
            Some("60000".into())
        );
    }
}
