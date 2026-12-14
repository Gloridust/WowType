//! 整理云端数据（spec §9.4）：合并单设备快照成 master、备份旧快照、清理旧备份。
//!
//! 整理是低频维护动作：先做一次该类的正常同步/上传，再取云端租约，把
//! `devices/*.wts` 和旧 `master.wts` 合并成新的 master，随后把旧的设备快照和
//! master 移进 `backups/<UTC>/`，重新上传本机快照，最后清理过期备份。
//!
//! master 只是合并基线/加速文件，不是唯一的写入目标；整理后每台设备照旧写自己的
//! `devices/<id>.wts`。备份不参与普通同步。

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::datasync::config;
use crate::datasync::custom;
use crate::datasync::dict::{self, Summary, SyncOptions};
use crate::datasync::lock::{self, FileLock};
use crate::datasync::merge;
use crate::datasync::settings::defs;
use crate::datasync::snapshot::{
    self, CustomWord, HistorySnapshot, Kind, SettingEntry, Snapshot, UserWord,
};
use crate::datasync::state::{self, Paths, SyncState};
use crate::datasync::storage::Storage;
use crate::learn::Forgotten;

/// 词库云端根目录。
const DICT_DIR: &str = "wowtype-sync/v1/dict";
/// 配置云端根目录。
const CONFIG_DIR: &str = "wowtype-sync/v1/config";
/// 设备快照子目录。
const DEVICES: &str = "devices";
/// 备份子目录。
const BACKUPS: &str = "backups";
/// 合并基线文件名。
const MASTER: &str = "master.wts";
/// 云端整理租约文件名。
const LEASE: &str = "lock";
/// 另一个设备的租约在这个时间内算「正在整理」。
const LEASE_FRESH_MS: u64 = 15 * 60 * 1000;
/// 备份保留天数。
const BACKUP_MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;
/// 最多保留的备份目录数。
const BACKUP_KEEP: usize = 20;
/// 等本机锁最多 5 秒（与词库同步一致）。
const LOCK_WAIT: Duration = Duration::from_secs(5);
/// 长整理期间刷新本机锁的间隔，远小于锁的 10 分钟过期时间。
const LOCK_REFRESH_INTERVAL: Duration = Duration::from_secs(2 * 60);

/// 整理哪一类数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// 词库。
    Dict,
    /// 配置。
    Config,
    /// 两类都整理。
    All,
}

impl Category {
    /// 该类对应的云端根目录，按固定顺序执行。
    fn bases(self) -> &'static [&'static str] {
        match self {
            Self::Dict => &[DICT_DIR],
            Self::Config => &[CONFIG_DIR],
            Self::All => &[DICT_DIR, CONFIG_DIR],
        }
    }
}

/// 整理云端数据。整个过程持有本机锁，云端租约只负责跨设备的整理互斥。
pub fn compact(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    category: Category,
    now_ms: u64,
) -> Result<Summary, String> {
    let lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    let mut total = Summary::default();
    for base in category.bases() {
        let part = compact_one(paths, state, storage, base, now_ms, &lock)?;
        total.devices += part.devices;
        total.user_words += part.user_words;
        total.history_words += part.history_words;
        total.custom_words += part.custom_words;
        total.uploaded_bytes += part.uploaded_bytes;
        total.warnings.extend(part.warnings);
        total.skipped_due |= part.skipped_due;
    }
    Ok(total)
}

/// 单个类别的整理流程。
fn compact_one(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    base: &str,
    now_ms: u64,
    local_lock: &FileLock,
) -> Result<Summary, String> {
    // 1. 先做一次该类的正常操作，保证本机最新变化已经在云端。
    let mut summary = if base == DICT_DIR {
        dict::sync_locked(
            paths,
            state,
            storage,
            &SyncOptions {
                force: true,
                startup: false,
                periodic: false,
            },
            now_ms,
            local_lock,
        )?
    } else {
        config::upload_locked(paths, state, storage, now_ms, local_lock)?
    };

    // 整理可能持续很久：长段循环里按间隔刷新本机锁，避免超过 10 分钟被当成死进程。
    let mut keepalive = Keepalive::new(local_lock);
    keepalive.tick()?;

    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    let own_path = format!("{base}/{DEVICES}/{}.wts", state.device_id);

    // 2. 取云端租约，整个合并/备份期间持有。租约检查要在读本机快照之前，
    //    另一台设备正在整理时直接给出明确错误，而不是本机读取失败。
    let _lease = lease(storage, base, &state.device_id, now_ms)?;

    let own_snapshot = storage
        .get(&own_path)
        .map_err(|err| format!("读取本机快照 {own_path}：{err}"))?;
    keepalive.tick()?;

    // 3. 读所有设备快照 + 旧 master，合并成新的 master。
    let merged = merge_devices(
        storage,
        base,
        &key,
        &state.device_id,
        now_ms,
        &mut keepalive,
    )?;
    let master_bytes = merged
        .snapshot
        .encode(&key)
        .map_err(|err| format!("生成 master 快照：{err}"))?;
    let master_path = format!("{base}/{MASTER}");
    // 4. 先上传 master，再动旧文件：中途失败也不会丢数据。
    storage
        .put(&master_path, &master_bytes)
        .map_err(|err| format!("上传 {master_path}：{err}"))?;
    keepalive.tick()?;

    // 5. 旧的设备快照和旧 master 移进 backups/<UTC>/。
    let stamp = utc_stamp(now_ms);
    move_to_backup(storage, base, &stamp, &merged, &mut keepalive)?;

    // 6. 整理后本机仍是一份正常快照，重新上传（刚才被移进了备份）。
    storage
        .put(&own_path, &own_snapshot)
        .map_err(|err| format!("重新上传本机快照 {own_path}：{err}"))?;
    keepalive.tick()?;

    // 7. 清理过期备份；8. 租约在 `_lease` 析构时释放。
    let cleanup = cleanup_backups(storage, base, now_ms)?;

    summary.devices = merged.devices;
    summary.warnings.extend(merged.warnings);
    summary
        .warnings
        .push(format!("备份目录 {base}/{BACKUPS}/{stamp}"));
    if cleanup.deleted > 0 {
        summary
            .warnings
            .push(format!("清理了 {} 个旧备份", cleanup.deleted));
    }
    summary.warnings.extend(cleanup.warnings);
    Ok(summary)
}

/// 长整理期间定期刷新本机锁，避免超过 10 分钟被当成死进程接管。
struct Keepalive<'a> {
    lock: &'a FileLock,
    last: Instant,
}

impl<'a> Keepalive<'a> {
    fn new(lock: &'a FileLock) -> Self {
        Self {
            lock,
            last: Instant::now(),
        }
    }

    /// 距上次刷新超过间隔时刷新；锁已被接管会返回错误。
    fn tick(&mut self) -> Result<(), String> {
        if self.last.elapsed() < LOCK_REFRESH_INTERVAL {
            return Ok(());
        }
        self.lock.refresh()?;
        self.last = Instant::now();
        Ok(())
    }
}

/// 云端租约。`Drop` 时只删除仍属于自己的那一份。
struct Lease<'a> {
    storage: &'a dyn Storage,
    path: String,
    info: LeaseInfo,
    released: bool,
}

/// 租约内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LeaseInfo {
    device_id: String,
    at_ms: u64,
}

impl Lease<'_> {
    /// 释放租约。内容已经变了（被别人接管）或读不到时不动它。
    fn release(&mut self) -> Result<(), String> {
        if self.released {
            return Ok(());
        }
        self.released = true;
        match self.storage.get(&self.path) {
            Ok(bytes) => match serde_json::from_slice::<LeaseInfo>(&bytes) {
                Ok(current) if current == self.info => {}
                _ => return Ok(()),
            },
            // 读不到（已不存在或网络失败）就不要冒险删。
            Err(_) => return Ok(()),
        }
        self.storage.delete(&self.path)
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        // 租约过期也能被接管，删除失败无所谓。
        let _ = self.release();
    }
}

/// 取整理租约：`put_new(<cat>/lock)`；已存在时 15 分钟内且非本机就拒绝，否则接管。
fn lease<'a>(
    storage: &'a dyn Storage,
    cat: &str,
    device_id: &str,
    now_ms: u64,
) -> Result<Lease<'a>, String> {
    let path = format!("{cat}/{LEASE}");
    let info = LeaseInfo {
        device_id: device_id.to_string(),
        at_ms: now_ms,
    };
    let bytes = serde_json::to_vec(&info).map_err(|err| format!("序列化整理租约：{err}"))?;

    // 条件 PUT 成功就直接拿到；服务器不支持 If-None-Match（501/400 等）时
    // 按 spec §8.1 退化成 GET + 比较 + PUT。错误也可能发生在文件已经创建之后
    // （例如响应丢失），所以失败后仍要读一遍现有租约。
    let created = matches!(storage.put_new(&path, &bytes), Ok(true));
    if created {
        return Ok(Lease {
            storage,
            path,
            info,
            released: false,
        });
    }

    // 412 或条件 PUT 不支持：读现有内容；读不到就当没有租约。
    if let Ok(existing) = storage.get(&path) {
        if let Ok(current) = serde_json::from_slice::<LeaseInfo>(&existing) {
            if current.device_id != device_id
                && now_ms.saturating_sub(current.at_ms) < LEASE_FRESH_MS
            {
                return Err(format!(
                    "另一台设备正在整理云端数据（{}），请稍后再试",
                    current.device_id
                ));
            }
        }
    }
    storage
        .put(&path, &bytes)
        .map_err(|err| format!("创建整理租约 {path}：{err}"))?;
    Ok(Lease {
        storage,
        path,
        info,
        released: false,
    })
}

/// 合并结果和备份需要的信息。
struct Merged {
    snapshot: Snapshot,
    devices: usize,
    device_paths: Vec<String>,
    old_master: Option<Vec<u8>>,
    warnings: Vec<String>,
}

/// 读所有设备快照 + 旧 master，合并成 master 快照。
fn merge_devices(
    storage: &dyn Storage,
    cat: &str,
    key: &[u8; 20],
    device_id: &str,
    now_ms: u64,
    keepalive: &mut Keepalive<'_>,
) -> Result<Merged, String> {
    let expected = if cat == DICT_DIR {
        Kind::Dict
    } else {
        Kind::Config
    };
    let mut warnings = Vec::new();
    let mut snapshots = Vec::new();

    // 旧 master 也参与合并；先把它读出来，后面备份时用同一份字节。
    let master_path = format!("{cat}/{MASTER}");
    let root = storage
        .list(cat)
        .map_err(|err| format!("列出云端目录 {cat}：{err}"))?;
    let old_master = if root
        .iter()
        .any(|entry| !entry.is_dir && entry.path.trim_matches('/') == master_path)
    {
        let bytes = storage
            .get(&master_path)
            .map_err(|err| format!("下载 {master_path}：{err}"))?;
        keepalive.tick()?;
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) if snapshot.kind == Kind::Master || snapshot.kind == expected => {
                snapshots.push(snapshot);
            }
            Ok(_) => warnings.push(format!(
                "跳过 {master_path}：不是 {} 或 master 快照",
                kind_name(expected)
            )),
            Err(err) => warnings.push(format!("跳过云端快照 {master_path}：{err}")),
        }
        Some(bytes)
    } else {
        None
    };

    let devices_dir = format!("{cat}/{DEVICES}");
    let mut entries = storage
        .list(&devices_dir)
        .map_err(|err| format!("列出云端设备快照 {devices_dir}：{err}"))?;
    // 稳定顺序让同样的输入产生同样的警告顺序。
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    let mut device_paths = Vec::with_capacity(entries.len());
    let mut devices = 0usize;
    for entry in entries {
        if entry.is_dir || !entry.path.ends_with(".wts") {
            continue;
        }
        device_paths.push(entry.path.clone());
        // 下载失败不能当成坏快照跳过：否则它会被移进备份却没进 master。
        let bytes = storage
            .get(&entry.path)
            .map_err(|err| format!("下载 {}：{err}", entry.path))?;
        keepalive.tick()?;
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) if snapshot.kind == expected => {
                devices += 1;
                snapshots.push(snapshot);
            }
            Ok(_) => warnings.push(format!(
                "跳过云端快照 {}：不是 {}快照",
                entry.path,
                kind_name(expected)
            )),
            Err(err) => warnings.push(format!("跳过云端快照 {}：{err}", entry.path)),
        }
    }

    let snapshot = if expected == Kind::Dict {
        merge_dict_snapshots(snapshots, device_id, now_ms)
    } else {
        merge_config_snapshots(&snapshots, device_id, now_ms)
    };
    Ok(Merged {
        snapshot,
        devices,
        device_paths,
        old_master,
        warnings,
    })
}

/// 词库 master：历史/用户词/自定义词的合并规则和普通同步一致。
fn merge_dict_snapshots(snapshots: Vec<Snapshot>, device_id: &str, now_ms: u64) -> Snapshot {
    let histories: Vec<HistorySnapshot> = snapshots
        .iter()
        .map(|snapshot| snapshot.history.clone())
        .collect();
    let word_lists: Vec<Vec<UserWord>> = snapshots
        .iter()
        .map(|snapshot| snapshot.user_words.clone())
        .collect();
    let cloud_custom: Vec<CustomWord> = snapshots
        .iter()
        .flat_map(|snapshot| snapshot.custom_words.iter().cloned())
        .collect();

    let history = merge::merge_history(&histories, HistorySnapshot::default(), now_ms);
    let forgotten: Forgotten = history
        .forgotten
        .iter()
        .map(|entry| (entry.word.clone(), entry.at_ms))
        .collect();
    let user_words = merge::merge_user_words(&word_lists, Vec::new(), &history, &forgotten);
    let custom_words = custom::merge(Vec::new(), cloud_custom);

    Snapshot {
        format: snapshot::FORMAT.to_string(),
        version: snapshot::VERSION,
        kind: Kind::Master,
        device_id: device_id.to_string(),
        created_ms: now_ms,
        user_words,
        history,
        custom_words,
        settings: Vec::new(),
    }
}

/// 配置 master。spec §6.2 规定 master 快照用 `Kind::Master`；下载端也要把它
/// 当一份配置输入（`config::push_config` 接受 Config/Master 两种种类）。
fn merge_config_snapshots(snapshots: &[Snapshot], device_id: &str, now_ms: u64) -> Snapshot {
    let entries: Vec<SettingEntry> = snapshots
        .iter()
        .flat_map(|snapshot| snapshot.settings.iter().cloned())
        .collect();
    let mut master = Snapshot::config(device_id, now_ms, merge_master_settings(entries));
    master.kind = Kind::Master;
    master
}

/// 每个设置键按 LWW 选一个胜者；只保留 spec 里标了 `sync` 的已知键。
fn merge_master_settings(entries: Vec<SettingEntry>) -> Vec<SettingEntry> {
    let mut winners: BTreeMap<String, SettingEntry> = BTreeMap::new();
    for entry in entries {
        let Some(def) = defs().iter().find(|def| def.key == entry.key) else {
            continue;
        };
        if !def.sync {
            continue;
        }
        match winners.get(&entry.key) {
            Some(current) => {
                let wins = entry.updated_ms > current.updated_ms
                    || (entry.updated_ms == current.updated_ms
                        && entry.device_id > current.device_id);
                if wins {
                    winners.insert(entry.key.clone(), entry);
                }
            }
            None => {
                winners.insert(entry.key.clone(), entry);
            }
        }
    }
    winners.into_values().collect()
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Dict => "词库",
        Kind::Config => "配置",
        Kind::Master => "master",
    }
}

/// 把旧设备快照和旧 master 移进 `<cat>/backups/<stamp>/`。
fn move_to_backup(
    storage: &dyn Storage,
    cat: &str,
    stamp: &str,
    merged: &Merged,
    keepalive: &mut Keepalive<'_>,
) -> Result<(), String> {
    let backups = format!("{cat}/{BACKUPS}");
    let dir = format!("{backups}/{stamp}");
    let devices_dir = format!("{dir}/{DEVICES}");
    for path in [&backups, &dir, &devices_dir] {
        storage
            .mkcol(path)
            .map_err(|err| format!("创建备份目录 {path}：{err}"))?;
    }

    for from in &merged.device_paths {
        let name = from.rsplit('/').next().unwrap_or("snapshot.wts");
        let to = format!("{devices_dir}/{name}");
        move_file(storage, from, &to)
            .map_err(|err| format!("部分快照已备份，master 已上传；可重试：{err}"))?;
        keepalive.tick()?;
    }

    if let Some(bytes) = &merged.old_master {
        // 规范路径上已经是新 master，旧 master 只能按读到的字节写进备份。
        let to = format!("{dir}/{MASTER}");
        storage.put(&to, bytes).map_err(|err| {
            format!("部分快照已备份，master 已上传；可重试：备份旧 master：{err}")
        })?;
        let read_back = storage
            .get(&to)
            .map_err(|err| format!("部分快照已备份，master 已上传；可重试：读回 {to}：{err}"))?;
        if read_back != *bytes {
            return Err(
                "部分快照已备份，master 已上传；可重试：旧 master 备份校验失败".to_string(),
            );
        }
    }
    Ok(())
}

/// 优先 MOVE；不支持时 GET + PUT + 读回校验 + DELETE。
fn move_file(storage: &dyn Storage, from: &str, to: &str) -> Result<(), String> {
    match storage.mv(from, to) {
        Ok(true) => Ok(()),
        Ok(false) => {
            // 回退必须在删除原文件前读回校验。
            let bytes = storage
                .get(from)
                .map_err(|err| format!("读取 {from}：{err}"))?;
            storage
                .put(to, &bytes)
                .map_err(|err| format!("写入 {to}：{err}"))?;
            let read_back = storage.get(to).map_err(|err| format!("读回 {to}：{err}"))?;
            if read_back != bytes {
                return Err(format!("备份 {from} 校验失败：内容不一致"));
            }
            storage
                .delete(from)
                .map_err(|err| format!("删除 {from}：{err}"))
        }
        Err(err) => Err(format!("移动 {from} 到 {to}：{err}")),
    }
}

/// 清理结果。
struct Cleanup {
    deleted: usize,
    warnings: Vec<String>,
}

/// 删除早于 30 天的备份，并最多保留最近 20 个；只处理我们自己命名格式的目录。
fn cleanup_backups(storage: &dyn Storage, cat: &str, now_ms: u64) -> Result<Cleanup, String> {
    let dir = format!("{cat}/{BACKUPS}");
    let entries = storage
        .list(&dir)
        .map_err(|err| format!("列出备份目录 {dir}：{err}"))?;

    // 只认「目录 + 严格 YYYYMMDDTHHMMSSZ 名字」；解析不了的（文件、别人的目录）不碰。
    let mut backups: Vec<(u64, String)> = entries
        .into_iter()
        .filter(|entry| entry.is_dir)
        .filter_map(|entry| {
            let name = entry.path.rsplit('/').next()?;
            parse_stamp(name).map(|secs| (secs, entry.path))
        })
        .collect();
    backups.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let cutoff = (now_ms / 1000).saturating_sub(BACKUP_MAX_AGE_SECS);
    let mut remove = vec![false; backups.len()];
    for (index, (secs, _)) in backups.iter().enumerate() {
        if *secs < cutoff {
            remove[index] = true;
        }
    }
    if backups.len() > BACKUP_KEEP {
        // 按时间升序排过：多出来的都是最旧的。
        for flag in remove.iter_mut().take(backups.len() - BACKUP_KEEP) {
            *flag = true;
        }
    }

    let mut deleted = 0usize;
    let mut warnings = Vec::new();
    for (flag, (_, path)) in remove.into_iter().zip(backups) {
        if !flag {
            continue;
        }
        match storage.delete(&path) {
            Ok(()) => deleted += 1,
            // 删除失败只警告，不中止整理。
            Err(err) => warnings.push(format!("删除旧备份 {path} 失败：{err}")),
        }
    }
    Ok(Cleanup { deleted, warnings })
}

/// 毫秒时间戳 → UTC 的 `YYYYMMDDTHHMMSSZ`。
fn utc_stamp(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// 解析 `YYYYMMDDTHHMMSSZ` 成 epoch 秒；不是严格的本格式返回 `None`。
fn parse_stamp(stamp: &str) -> Option<u64> {
    let bytes = stamp.as_bytes();
    if bytes.len() != 16 || bytes[8] != b'T' || bytes[15] != b'Z' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u64> {
        let mut value = 0u64;
        for &byte in &bytes[range] {
            if !byte.is_ascii_digit() {
                return None;
            }
            value = value * 10 + u64::from(byte - b'0');
        }
        Some(value)
    };
    let year = number(0..4)?;
    let month = number(4..6)?;
    let day = number(6..8)?;
    let hour = number(9..11)?;
    let minute = number(11..13)?;
    let second = number(13..15)?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year as i64, month as u32, day as u32);
    if days < 0 {
        return None;
    }
    let secs = days as u64 * 86_400 + hour * 3600 + minute * 60 + second;
    // 闰年/大小月越界（如 2 月 30 日）会在格式化时滚到下一天，回读不一致。
    (utc_stamp(secs.saturating_mul(1000)) == stamp).then_some(secs)
}

/// Howard Hinnant 的 civil-from-days：epoch 天数 → (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// civil-from-days 的逆运算：(年, 月, 日) → epoch 天数。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::snapshot::{HistorySnapshot, Kind, SettingEntry, Snapshot, UserWord};
    use crate::datasync::storage::MemoryStorage;
    use crate::datasync::test_support::*;

    const DEV_A: &str = "aaaaaaaaaaaaaaaa";
    const DEV_B: &str = "bbbbbbbbbbbbbbbb";
    const DEV_C: &str = "cccccccccccccccc";
    const DEV_OTHER: &str = "eeeeeeeeeeeeeeee";
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;

    fn stamp(ms: u64) -> String {
        utc_stamp(ms)
    }

    fn dict_snapshot(device: &str, at_ms: u64, words: &[(&str, &str)]) -> Vec<u8> {
        Snapshot::dict(
            device,
            at_ms,
            words
                .iter()
                .map(|(pinyin, word)| UserWord {
                    pinyin: (*pinyin).into(),
                    word: (*word).into(),
                    freq: 100.0,
                })
                .collect(),
            HistorySnapshot::default(),
            vec![],
        )
        .encode(&KEY)
        .unwrap()
    }

    fn master_snapshot(device: &str, at_ms: u64, words: &[(&str, &str)]) -> Vec<u8> {
        let mut snapshot = Snapshot::dict(
            device,
            at_ms,
            words
                .iter()
                .map(|(pinyin, word)| UserWord {
                    pinyin: (*pinyin).into(),
                    word: (*word).into(),
                    freq: 100.0,
                })
                .collect(),
            HistorySnapshot::default(),
            vec![],
        );
        snapshot.kind = Kind::Master;
        snapshot.encode(&KEY).unwrap()
    }

    fn config_snapshot(device: &str, at_ms: u64, entries: &[(&str, &str)]) -> Vec<u8> {
        Snapshot::config(
            device,
            at_ms,
            entries
                .iter()
                .map(|(key, value)| SettingEntry {
                    key: (*key).into(),
                    value: Some((*value).into()),
                    updated_ms: at_ms,
                    device_id: device.into(),
                })
                .collect(),
        )
        .encode(&KEY)
        .unwrap()
    }

    fn dict_path(rest: &str) -> String {
        format!("{DICT_DIR}/{rest}")
    }

    fn config_path(rest: &str) -> String {
        format!("{CONFIG_DIR}/{rest}")
    }

    fn backup(storage: &MemoryStorage, cat: &str, at_ms: u64) {
        let dir = format!("{cat}/{BACKUPS}/{}", stamp(at_ms));
        storage.put_raw(&format!("{dir}/{DEVICES}/old.wts"), b"old");
    }

    fn backup_file(cat: &str, at_ms: u64, name: &str) -> String {
        format!("{cat}/{BACKUPS}/{}/{DEVICES}/{name}", stamp(at_ms))
    }

    #[test]
    fn utc_stamp_formats_and_parses_round_trip() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(NOW), "20231114T221320Z");
        assert_eq!(parse_stamp("20231114T221320Z"), Some(1_700_000_000));

        for bad in [
            "",
            "2023-11-14T221320Z",
            "20231114T221320",
            "20231314T221320Z",
            "20231114T246000Z",
            "20230230T000000Z",
            "99999999T999999Z",
            "20231114t221320Z",
        ] {
            assert_eq!(parse_stamp(bad), None, "{bad:?} 不该被当成备份名");
        }
    }

    #[test]
    fn compacts_devices_into_master_and_keeps_backups() {
        let mut f = fixture("compact");
        let storage = MemoryStorage::new();
        // 本机在正常同步后会上传自己的快照；另外两台设备各有一份。
        f.write_user(&[uw("ni hao", "你好", 100.0)]);
        storage.put_raw(
            &dict_path(&format!("{DEVICES}/{DEV_B}.wts")),
            &dict_snapshot(DEV_B, NOW, &[("shi jie", "世界")]),
        );
        storage.put_raw(
            &dict_path(&format!("{DEVICES}/{DEV_C}.wts")),
            &dict_snapshot(DEV_C, NOW, &[("wei lai", "未来")]),
        );

        let summary = compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap();

        assert_eq!(summary.devices, 3, "本机 + B + C");
        let master_bytes = storage
            .get_raw(&dict_path(MASTER))
            .expect("应生成 master.wts");
        let master = Snapshot::decode(&master_bytes, &KEY).unwrap();
        assert_eq!(master.kind, Kind::Master);
        assert_eq!(master.device_id, f.state.device_id);
        assert_eq!(master.created_ms, NOW);
        let words: Vec<&str> = master.user_words.iter().map(|w| w.word.as_str()).collect();
        for word in ["你好", "世界", "未来"] {
            assert!(words.contains(&word), "master 缺少 {word}: {words:?}");
        }

        // 旧的设备快照移进备份，原位置只剩本机重新上传的那一份。
        assert!(storage
            .get_raw(&dict_path(&format!("{DEVICES}/{DEV_B}.wts")))
            .is_none());
        assert!(storage
            .get_raw(&dict_path(&format!("{DEVICES}/{DEV_C}.wts")))
            .is_none());
        let own_path = dict_path(&format!("{DEVICES}/{}.wts", f.state.device_id));
        let own = Snapshot::decode(
            &storage.get_raw(&own_path).expect("本机快照应重新上传"),
            &KEY,
        )
        .unwrap();
        assert!(own.user_words.iter().any(|w| w.word == "你好"));
        let backup_dir = format!("{DICT_DIR}/{BACKUPS}/{}", stamp(NOW));
        assert!(storage
            .get_raw(&format!("{backup_dir}/{DEVICES}/{DEV_B}.wts"))
            .is_some());
        assert!(storage
            .get_raw(&format!("{backup_dir}/{DEVICES}/{DEV_C}.wts"))
            .is_some());
        assert!(storage
            .get_raw(&format!("{backup_dir}/{DEVICES}/{}.wts", f.state.device_id))
            .is_some());

        // 租约和本机锁都释放。
        assert!(storage.get_raw(&dict_path(LEASE)).is_none());
        assert!(!f.paths.lock_file().exists());
    }

    #[test]
    fn backs_up_old_master_before_replacing_it() {
        let mut f = fixture("old-master");
        let storage = MemoryStorage::new();
        let old_master = master_snapshot(DEV_OTHER, NOW - 1000, &[("jiu ji", "旧基线")]);
        storage.put_raw(&dict_path(MASTER), &old_master);
        storage.put_raw(
            &dict_path(&format!("{DEVICES}/{DEV_A}.wts")),
            &dict_snapshot(DEV_A, NOW, &[("ni hao", "你好")]),
        );

        compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap();

        let backup_master = format!("{DICT_DIR}/{BACKUPS}/{}/{MASTER}", stamp(NOW));
        assert_eq!(
            storage.get_raw(&backup_master).as_deref(),
            Some(old_master.as_slice()),
            "旧 master 原样进备份"
        );
        let master = Snapshot::decode(&storage.get_raw(&dict_path(MASTER)).unwrap(), &KEY).unwrap();
        let words: Vec<&str> = master.user_words.iter().map(|w| w.word.as_str()).collect();
        assert!(
            words.contains(&"旧基线"),
            "旧 master 也要参与合并：{words:?}"
        );
        assert!(words.contains(&"你好"));
    }

    #[test]
    fn lease_blocks_second_device_and_takes_stale_one() {
        let mut f = fixture("lease");
        let storage = MemoryStorage::new();
        let lock_path = dict_path(LEASE);
        let lock = |device: &str, at_ms: u64| {
            serde_json::to_vec(&LeaseInfo {
                device_id: device.into(),
                at_ms,
            })
            .unwrap()
        };

        // 另一台设备 5 分钟前建的租约：拒绝整理。
        storage.put_raw(&lock_path, &lock(DEV_OTHER, NOW - 5 * 60 * 1000));
        let err = compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap_err();
        assert!(err.contains("另一台设备正在整理"), "{err}");
        assert!(
            storage.get_raw(&dict_path(MASTER)).is_none(),
            "租约冲突时不能开始合并"
        );
        assert!(!f.paths.lock_file().exists(), "本机锁仍要释放");

        // 20 分钟前的租约过期：接管并完成整理。
        storage.put_raw(&lock_path, &lock(DEV_OTHER, NOW - 20 * 60 * 1000));
        compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap();
        assert!(storage.get_raw(&dict_path(MASTER)).is_some());
        assert!(storage.get_raw(&lock_path).is_none(), "租约应释放");
    }

    #[test]
    fn lease_falls_back_when_conditional_put_is_unsupported() {
        let mut f = fixture("lease-fallback");
        let mut storage = MemoryStorage::new();
        // 服务器不支持 If-None-Match：put_new 返回错误，应退化成 GET + 比较 + PUT。
        storage.put_new_unsupported = true;
        let lock_path = dict_path(LEASE);
        let lock = |device: &str, at_ms: u64| {
            serde_json::to_vec(&LeaseInfo {
                device_id: device.into(),
                at_ms,
            })
            .unwrap()
        };

        // 回退路径仍然要尊重另一台设备的新鲜租约。
        storage.put_raw(&lock_path, &lock(DEV_OTHER, NOW - 5 * 60 * 1000));
        let err = compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap_err();
        assert!(err.contains("另一台设备正在整理"), "{err}");
        assert!(storage.get_raw(&dict_path(MASTER)).is_none());

        // 没有租约时 GET 读不到，PUT 接管并完成整理。
        storage.delete(&lock_path).unwrap();
        compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap();
        assert!(storage.get_raw(&dict_path(MASTER)).is_some());
        assert!(storage.get_raw(&lock_path).is_none());
    }

    #[test]
    fn move_unsupported_falls_back_to_copy_and_delete() {
        let mut f = fixture("no-move");
        let mut storage = MemoryStorage::new();
        storage.mv_supported = false;
        let original = dict_snapshot(DEV_B, NOW, &[("shi jie", "世界")]);
        storage.put_raw(&dict_path(&format!("{DEVICES}/{DEV_B}.wts")), &original);

        compact(&f.paths, &mut f.state, &storage, Category::Dict, NOW).unwrap();

        let backup = format!("{DICT_DIR}/{BACKUPS}/{}/{DEVICES}/{DEV_B}.wts", stamp(NOW));
        assert_eq!(
            storage.get_raw(&backup).as_deref(),
            Some(original.as_slice()),
            "回退路径必须原样备份"
        );
        assert!(storage
            .get_raw(&dict_path(&format!("{DEVICES}/{DEV_B}.wts")))
            .is_none());
        assert!(storage.get_raw(&dict_path(MASTER)).is_some());
    }

    #[test]
    fn cleanup_removes_backups_older_than_30_days_only_ours() {
        let storage = MemoryStorage::new();
        backup(&storage, DICT_DIR, NOW - 31 * DAY_MS);
        backup(&storage, DICT_DIR, NOW - 29 * DAY_MS);
        // 解析不了的名字、普通文件、名字像时间戳但其实是文件：都不碰。
        storage.put_raw(
            &format!("{DICT_DIR}/{BACKUPS}/not-a-stamp/keep.wts"),
            b"keep",
        );
        storage.put_raw(&format!("{DICT_DIR}/{BACKUPS}/notes.txt"), b"keep");
        storage.put_raw(
            &format!("{DICT_DIR}/{BACKUPS}/20200101T000000Z.wts"),
            b"keep",
        );

        let cleanup = cleanup_backups(&storage, DICT_DIR, NOW).unwrap();

        assert_eq!(cleanup.deleted, 1);
        assert!(storage
            .get_raw(&backup_file(DICT_DIR, NOW - 31 * DAY_MS, "old.wts"))
            .is_none());
        assert!(storage
            .get_raw(&backup_file(DICT_DIR, NOW - 29 * DAY_MS, "old.wts"))
            .is_some());
        assert!(storage
            .get_raw(&format!("{DICT_DIR}/{BACKUPS}/not-a-stamp/keep.wts"))
            .is_some());
        assert!(storage
            .get_raw(&format!("{DICT_DIR}/{BACKUPS}/notes.txt"))
            .is_some());
        assert!(storage
            .get_raw(&format!("{DICT_DIR}/{BACKUPS}/20200101T000000Z.wts"))
            .is_some());
    }

    #[test]
    fn cleanup_keeps_at_most_20_backup_directories() {
        let storage = MemoryStorage::new();
        for days in 1..=25u64 {
            backup(&storage, CONFIG_DIR, NOW - days * DAY_MS);
        }

        let cleanup = cleanup_backups(&storage, CONFIG_DIR, NOW).unwrap();

        assert_eq!(cleanup.deleted, 5, "25 个备份只保留最新 20 个");
        for days in 21..=25u64 {
            assert!(
                storage
                    .get_raw(&backup_file(CONFIG_DIR, NOW - days * DAY_MS, "old.wts"))
                    .is_none(),
                "最旧的 {days} 天前备份应删除"
            );
        }
        for days in [1u64, 19, 20] {
            assert!(
                storage
                    .get_raw(&backup_file(CONFIG_DIR, NOW - days * DAY_MS, "old.wts"))
                    .is_some(),
                "{days} 天前的备份应保留"
            );
        }
    }

    #[test]
    fn compacts_config_settings_into_master() {
        let mut f = fixture("config");
        let storage = MemoryStorage::new();
        storage.put_raw(
            &config_path(&format!("{DEVICES}/{DEV_B}.wts")),
            &config_snapshot(DEV_B, NOW, &[("Fuzzy", "True")]),
        );
        storage.put_raw(
            &config_path(&format!("{DEVICES}/{DEV_C}.wts")),
            &config_snapshot(DEV_C, NOW, &[("PageSize", "5")]),
        );

        let summary = compact(&f.paths, &mut f.state, &storage, Category::Config, NOW).unwrap();
        assert_eq!(summary.devices, 3, "本机 + B + C");

        let master =
            Snapshot::decode(&storage.get_raw(&config_path(MASTER)).unwrap(), &KEY).unwrap();
        // spec §6.2：master 快照用 Kind::Master。
        assert_eq!(master.kind, Kind::Master);
        let settings: BTreeMap<&str, &str> = master
            .settings
            .iter()
            .filter_map(|entry| {
                entry
                    .value
                    .as_deref()
                    .map(|value| (entry.key.as_str(), value))
            })
            .collect();
        assert_eq!(settings.get("Fuzzy"), Some(&"True"));
        assert_eq!(settings.get("PageSize"), Some(&"5"));

        assert!(storage
            .get_raw(&config_path(&format!("{DEVICES}/{DEV_B}.wts")))
            .is_none());
        let backup_dir = format!("{CONFIG_DIR}/{BACKUPS}/{}", stamp(NOW));
        assert!(storage
            .get_raw(&format!("{backup_dir}/{DEVICES}/{DEV_B}.wts"))
            .is_some());
        assert!(storage
            .get_raw(&config_path(&format!(
                "{DEVICES}/{}.wts",
                f.state.device_id
            )))
            .is_some());
        assert!(storage.get_raw(&config_path(LEASE)).is_none());
    }

    #[test]
    fn all_runs_both_categories() {
        let mut f = fixture("all");
        let storage = MemoryStorage::new();
        storage.put_raw(
            &dict_path(&format!("{DEVICES}/{DEV_B}.wts")),
            &dict_snapshot(DEV_B, NOW, &[("shi jie", "世界")]),
        );
        storage.put_raw(
            &config_path(&format!("{DEVICES}/{DEV_B}.wts")),
            &config_snapshot(DEV_B, NOW, &[("Fuzzy", "True")]),
        );

        let summary = compact(&f.paths, &mut f.state, &storage, Category::All, NOW).unwrap();

        assert!(storage.get_raw(&dict_path(MASTER)).is_some());
        assert!(storage.get_raw(&config_path(MASTER)).is_some());
        assert!(
            summary.devices >= 4,
            "词库和配置各至少两台设备：{}",
            summary.devices
        );
        assert!(summary.uploaded_bytes > 0);
        assert!(storage.get_raw(&dict_path(LEASE)).is_none());
        assert!(storage.get_raw(&config_path(LEASE)).is_none());
    }
}
