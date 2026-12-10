//! 词库同步编排（spec §9.1）。
//!
//! 一次同步：取本机锁 → 检查是否到期 → 校验同步密钥 → 读云端所有设备快照和
//! `master.wts` → 读本地三个数据文件 → 合并 → 写临时工作区并校验 → 原子安装 →
//! 上传本机完整快照 → 更新本机同步状态。
//!
//! 失败时本地数据文件保持原样（上传失败除外：spec 要求先安装再上传，此时本地已更新）；
//! 本机状态记录这次尝试、失败次数和下次退避时间。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use wowtype_sync::envelope;

use crate::datasync::apply::{install, Workspace};
use crate::datasync::custom;
use crate::datasync::lock::{self, FileLock};
use crate::datasync::merge;
use crate::datasync::schedule;
use crate::datasync::snapshot::{CustomWord, HistorySnapshot, Snapshot, UserWord};
use crate::datasync::state::{self, Paths, SyncState};
use crate::datasync::storage::{Entry, Storage};
use crate::fsutil;
use crate::learn::{self, EnglishWord, Forgotten, NewWord, UserPairs};
use crate::lexicon;
use crate::HistoryEntry;

/// 云端根目录。
const DICT_DIR: &str = "wowtype-sync/v1/dict";
/// 每台设备自己的快照目录。
const DICT_DEVICES: &str = "wowtype-sync/v1/dict/devices";
/// `state.etags` 里设备快照的前缀。
const DEVICES_PREFIX: &str = "wowtype-sync/v1/dict/devices/";
/// 整理时生成的合并基线；普通同步也把它当一份输入。
const DICT_MASTER: &str = "wowtype-sync/v1/dict/master.wts";
/// keycheck 所在目录。
const META_DIR: &str = "wowtype-sync/v1/meta";
/// 用来先验同步密钥的已知明文。
pub(crate) const KEYCHECK: &str = "wowtype-sync/v1/meta/keycheck.wts";

/// 按顺序建好同步用到的云端目录（父目录必须先存在）。
const MKCOL_DIRS: &[&str] = &[
    "wowtype-sync",
    "wowtype-sync/v1",
    "wowtype-sync/v1/meta",
    "wowtype-sync/v1/dict",
    "wowtype-sync/v1/dict/devices",
    "wowtype-sync/v1/dict/backups",
    "wowtype-sync/v1/config",
    "wowtype-sync/v1/config/devices",
    "wowtype-sync/v1/config/backups",
];

/// 快照时间比现在晚超过一小时，只警告，不拒绝（设备时钟可能不准）。
const SKEW_MS: u64 = 60 * 60 * 1000;
/// 长同步期间刷新本机锁的间隔，远小于锁的 10 分钟过期时间。
const LOCK_REFRESH_INTERVAL: Duration = Duration::from_secs(2 * 60);
/// 等本机锁最多这么久（spec §9.1）。
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// 一次同步的行为选项。
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncOptions {
    /// 忽略到期检查（手动点「同步词库」）。
    pub force: bool,
    /// 启动时补同步：只有 `startup_due` 为真才跑。
    pub startup: bool,
    /// 定时同步：只有 `is_due` 为真才跑。
    pub periodic: bool,
}

/// 一次同步的摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// 读到了几台设备的快照（含本机，不含 master）。
    pub devices: usize,
    /// 合并后的用户词条数。
    pub user_words: usize,
    /// 合并后的输入习惯 `w` 行条数。
    pub history_words: usize,
    /// 合并后仍有效的自定义词条数（墓碑不算）。
    pub custom_words: usize,
    /// 上传的本机快照字节数。
    pub uploaded_bytes: usize,
    /// 跳过的坏快照、时钟偏差等提示。
    pub warnings: Vec<String>,
    /// 因为没到期而直接返回，什么也没做。
    pub skipped_due: bool,
}

impl Summary {
    /// 没到期，什么也没做。
    fn skipped() -> Self {
        Self {
            skipped_due: true,
            ..Self::default()
        }
    }
}

/// 同步词库。取本机锁后调用 [`sync_locked`]。
pub fn sync(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    opts: &SyncOptions,
    now_ms: u64,
) -> Result<Summary, String> {
    let lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    sync_locked(paths, state, storage, opts, now_ms, &lock)
}

/// 同 [`sync`]，但调用方已经持有 `webdav.lock`（`compact` 用）。
pub(crate) fn sync_locked(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    opts: &SyncOptions,
    now_ms: u64,
    lock: &FileLock,
) -> Result<Summary, String> {
    if !opts.force {
        let due = if opts.periodic {
            Some(schedule::is_due(state, now_ms))
        } else if opts.startup {
            Some(schedule::startup_due(state, now_ms))
        } else {
            None
        };
        if due == Some(false) {
            return Ok(Summary::skipped());
        }
    }

    let key = state::load_key(paths).ok_or_else(|| "没有同步密钥（webdav.key）".to_string())?;
    let workspace = Workspace::new(&paths.data_dir, "dict")?;

    match run_sync(paths, state, storage, &key, now_ms, lock, &workspace) {
        Ok(done) => {
            let summary = Summary {
                devices: done.devices,
                user_words: done.user_words,
                history_words: done.history_words,
                custom_words: done.custom_words,
                uploaded_bytes: done.uploaded_bytes,
                warnings: done.warnings.clone(),
                skipped_due: false,
            };
            apply_success(state, done, now_ms);
            let saved = state::save(paths, state);
            workspace.finish(true);
            saved?;
            Ok(summary)
        }
        // 密钥不对：本地数据文件不动，但同步状态要记下这次尝试（spec 的失败路径）。
        Err(RunError::WrongKey(message)) => {
            record_failure(state, paths, now_ms);
            workspace.finish(false);
            Err(message)
        }
        // 其它失败：记一次尝试和退避时间；本地数据文件保持原样（上传/部分安装除外）。
        Err(error) => {
            let message = error.message().to_string();
            record_failure(state, paths, now_ms);
            workspace.finish(false);
            Err(message)
        }
    }
}

/// 同步过程中失败时，本地数据已经装到哪一步。
enum RunError {
    /// 同步密钥和云端对不上：不写本地数据文件。
    WrongKey(String),
    /// 安装之前就失败了：本地数据文件没动过。
    BeforeInstall(String),
    /// 已经安装完、上传失败：本地已更新。
    AfterInstall(String),
    /// 三个文件装到一半失败：本地数据只更新了一部分。
    PartialInstall(String),
}

impl RunError {
    fn before(message: impl Into<String>) -> Self {
        Self::BeforeInstall(message.into())
    }

    fn after(message: impl Into<String>) -> Self {
        Self::AfterInstall(message.into())
    }

    fn partial(message: impl Into<String>) -> Self {
        Self::PartialInstall(message.into())
    }

    fn message(&self) -> &str {
        match self {
            Self::WrongKey(message)
            | Self::BeforeInstall(message)
            | Self::AfterInstall(message)
            | Self::PartialInstall(message) => message,
        }
    }
}

/// 成功同步后要写回 `webdav.json` 的东西。
struct Done {
    devices: usize,
    user_words: usize,
    history_words: usize,
    custom_words: usize,
    uploaded_bytes: usize,
    warnings: Vec<String>,
    /// 刷新后的设备 ETag；列目录失败时保留旧缓存。
    etags: Option<BTreeMap<String, String>>,
    custom_baseline: Vec<CustomWord>,
}

/// 读到的云端快照。
struct Cloud {
    snapshots: Vec<Snapshot>,
    warnings: Vec<String>,
    /// 成功解开的设备快照数（不含 master）。
    devices: usize,
}

/// 长同步期间定期刷新本机锁，避免超过 10 分钟被当成死进程接管。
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

    fn tick(&mut self) -> Result<(), RunError> {
        if self.last.elapsed() < LOCK_REFRESH_INTERVAL {
            return Ok(());
        }
        self.lock
            .refresh()
            .map_err(|err| RunError::before(format!("刷新同步锁：{err}")))?;
        self.last = Instant::now();
        Ok(())
    }
}

/// spec §9.1 的主体流程。`workspace` 由调用方持有，失败时也要收尾。
fn run_sync(
    paths: &Paths,
    state: &mut SyncState,
    storage: &dyn Storage,
    key: &[u8; 20],
    now_ms: u64,
    lock: &FileLock,
    workspace: &Workspace,
) -> Result<Done, RunError> {
    if !valid_device_id(&state.device_id) {
        return Err(RunError::before("同步状态缺少有效的设备号"));
    }
    let mut keepalive = Keepalive::new(lock);

    create_dirs(storage)?;
    let keycheck_missing = !has_keycheck(storage).map_err(RunError::before)?;
    if !keycheck_missing {
        let bytes = storage
            .get(KEYCHECK)
            .map_err(|err| RunError::before(format!("读取云端 keycheck：{err}")))?;
        if !envelope::check_keycheck(key, &bytes) {
            return Err(RunError::WrongKey(
                "同步密钥不对：云端 keycheck 校验失败".to_string(),
            ));
        }
    }

    // 本地数据文件丢了（但密钥还在）时忽略 ETag，把云端所有快照都读回来。
    let full_get = keycheck_missing || data_missing(paths);
    let cloud = load_cloud(
        storage,
        key,
        state,
        now_ms,
        full_get,
        keycheck_missing,
        &mut keepalive,
    )?;

    keepalive.tick()?;
    // custom.tsv 不存在（丢了，不是空文件）时不能用基线 diff：否则基线里的每个词
    // 都会被当成「本机刚删掉」生成墓碑，反过来压过刚恢复的云端快照。
    let custom_present = paths.data_dir.join("custom.tsv").exists();
    let (local_user, local_history, local_custom, local_custom_text) =
        read_data(&paths.data_dir).map_err(RunError::before)?;

    // 云端所有快照 + 本机当前状态。
    let cloud_history: Vec<HistorySnapshot> = cloud
        .snapshots
        .iter()
        .map(|snapshot| snapshot.history.clone())
        .collect();
    let history = merge::merge_history(&cloud_history, local_history, now_ms);

    let cloud_words: Vec<Vec<UserWord>> = cloud
        .snapshots
        .iter()
        .map(|snapshot| snapshot.user_words.clone())
        .collect();
    let forgotten: Forgotten = history
        .forgotten
        .iter()
        .map(|entry| (entry.word.clone(), entry.at_ms))
        .collect();
    let user_words = merge::merge_user_words(&cloud_words, local_user, &history, &forgotten);

    let cloud_custom: Vec<CustomWord> = cloud
        .snapshots
        .iter()
        .flat_map(|snapshot| snapshot.custom_words.iter().cloned())
        .collect();
    let baseline: &[CustomWord] = if custom_present {
        &state.custom_baseline
    } else {
        &[]
    };
    let local_diff = custom::diff_local(&local_custom, baseline, now_ms, &state.device_id);
    let custom_words = custom::merge(local_diff, cloud_custom);

    write_local(
        workspace,
        &user_words,
        &history,
        &custom_words,
        &local_custom_text,
    )?;
    validate_merged(workspace, &user_words, &history, &custom_words)?;
    keepalive.tick()?;

    install_all(workspace, paths)?;

    // 安装成功就立刻把合并后的自定义词记为基线，哪怕后面的上传失败（AfterInstall）。
    // 否则下次同步会把刚合并进来的云端词当成「本机新改动」，用新的时间戳压过其他设备
    // 之后的删除/修改，把删掉的词复活。状态写不下去时明确报出来。
    state.custom_baseline = custom_words.clone();
    state::save(paths, state).map_err(|err| {
        RunError::after(format!(
            "本地已更新，但同步状态保存失败：{err}（自定义词基线没能写进 webdav.json，请重试）"
        ))
    })?;

    // 先安装本地、再上传：上传失败时本地合并仍然有效。
    let snapshot = Snapshot::dict(
        &state.device_id,
        now_ms,
        user_words.clone(),
        history.clone(),
        custom_words.clone(),
    );
    let bytes = snapshot.encode(key).map_err(|err| {
        RunError::after(format!("本地已更新，云端上传失败（生成快照出错）：{err}"))
    })?;
    let own_path = format!("{DICT_DEVICES}/{}.wts", state.device_id);
    storage
        .put(&own_path, &bytes)
        .map_err(|err| RunError::after(format!("本地已更新，云端上传失败，可重试：{err}")))?;

    let mut warnings = cloud.warnings;
    let etags = match storage.list(DICT_DEVICES) {
        Ok(entries) => Some(device_etags(entries)),
        Err(err) => {
            warnings.push(format!("刷新 ETag 缓存失败（下次会重新下载）：{err}"));
            None
        }
    };

    Ok(Done {
        devices: cloud.devices,
        user_words: user_words.len(),
        history_words: history.words.len(),
        custom_words: custom_words.iter().filter(|entry| is_live(entry)).count(),
        uploaded_bytes: bytes.len(),
        warnings,
        etags,
        custom_baseline: custom_words,
    })
}

pub(crate) fn valid_device_id(device_id: &str) -> bool {
    device_id.len() == 16 && device_id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn create_dirs(storage: &dyn Storage) -> Result<(), RunError> {
    for dir in MKCOL_DIRS {
        storage
            .mkcol(dir)
            .map_err(|err| RunError::before(format!("创建云端目录 {dir}：{err}")))?;
    }
    Ok(())
}

pub(crate) fn has_keycheck(storage: &dyn Storage) -> Result<bool, String> {
    let entries = storage
        .list(META_DIR)
        .map_err(|err| format!("列出云端 meta 目录：{err}"))?;
    Ok(entries
        .iter()
        .any(|entry| !entry.is_dir && entry.path.trim_matches('/') == KEYCHECK))
}

/// 读/校验云端 keycheck；返回 `true` 表示存在且密钥匹配，`false` 表示云端还没有。
///
/// 存在但对不上时返回「同步密钥不对」，调用方必须中止并且不写任何云端文件。
pub(crate) fn verify_keycheck(storage: &dyn Storage, key: &[u8; 20]) -> Result<bool, String> {
    if !has_keycheck(storage)? {
        return Ok(false);
    }
    let bytes = storage
        .get(KEYCHECK)
        .map_err(|err| format!("读取云端 keycheck：{err}"))?;
    if !envelope::check_keycheck(key, &bytes) {
        return Err("同步密钥不对：云端 keycheck 校验失败".to_string());
    }
    Ok(true)
}

/// 校验同步密钥；keycheck 不在时先用云端已有的快照推断密钥对不对。
///
/// 这是配置上传（以及整理里的配置上传）用的版本。只在 keycheck 缺失时多花一次探测：
/// 云端的配置/词库快照里只要有一份能用当前密钥解开，就说明密钥可用并补写 keycheck；
/// 有快照却一份都解不开，就按「同步密钥不对」中止，绝不覆盖本机快照或写一份错误的
/// keycheck 把真正的密钥锁在外面。返回补写 keycheck 失败的提示。
pub(crate) fn verify_or_probe_keycheck(
    storage: &dyn Storage,
    key: &[u8; 20],
) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    if has_keycheck(storage)? {
        let bytes = storage
            .get(KEYCHECK)
            .map_err(|err| format!("读取云端 keycheck：{err}"))?;
        if !envelope::check_keycheck(key, &bytes) {
            return Err("同步密钥不对：云端 keycheck 校验失败".to_string());
        }
        return Ok(warnings);
    }

    // keycheck 丢失：任意一类已有快照能解开就证明密钥对。目录可能还没建，跳过即可。
    let mut seen_file = false;
    let mut decoded_any = false;
    'dirs: for dir in [
        META_DIR,
        DICT_DIR,
        DICT_DEVICES,
        "wowtype-sync/v1/config",
        "wowtype-sync/v1/config/devices",
    ] {
        let Ok(entries) = storage.list(dir) else {
            continue;
        };
        for entry in entries {
            if entry.is_dir || !entry.path.ends_with(".wts") {
                continue;
            }
            seen_file = true;
            let bytes = storage
                .get(&entry.path)
                .map_err(|err| format!("下载 {}：{err}", entry.path))?;
            if Snapshot::decode(&bytes, key).is_ok() {
                decoded_any = true;
                break 'dirs;
            }
        }
    }

    if seen_file && !decoded_any {
        return Err("同步密钥不对：云端快照都解不开".to_string());
    }
    if let Err(err) = storage.put_new(KEYCHECK, &envelope::seal_keycheck(key)) {
        warnings.push(format!("补写 keycheck 失败：{err}"));
    }
    Ok(warnings)
}

/// 读所有设备快照和 `master.wts`。
fn load_cloud(
    storage: &dyn Storage,
    key: &[u8; 20],
    state: &SyncState,
    now_ms: u64,
    full_get: bool,
    keycheck_missing: bool,
    keepalive: &mut Keepalive<'_>,
) -> Result<Cloud, RunError> {
    let mut warnings = Vec::new();
    let mut snapshots = Vec::new();
    let mut devices = 0usize;
    let mut seen_file = false;
    let mut decoded_any = false;

    // master.wts 也是一份输入；不存在就算了。
    let dict_entries = storage
        .list(DICT_DIR)
        .map_err(|err| RunError::before(format!("列出云端 dict 目录：{err}")))?;
    if let Some(entry) = dict_entries
        .into_iter()
        .find(|entry| !entry.is_dir && entry.path.trim_matches('/') == DICT_MASTER)
    {
        seen_file = true;
        keepalive.tick()?;
        let bytes = storage
            .get(&entry.path)
            .map_err(|err| RunError::before(format!("下载 {}：{err}", entry.path)))?;
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) => {
                decoded_any = true;
                push_snapshot(&mut snapshots, &mut warnings, snapshot, &entry.path, now_ms);
            }
            Err(err) => warnings.push(format!("跳过云端快照 {}：{err}", entry.path)),
        }
    }

    // 设备快照：包括本机自己的那一份（本地数据丢了时它是唯一恢复来源）。
    let own_path = format!("{DICT_DEVICES}/{}.wts", state.device_id);
    let entries = storage
        .list(DICT_DEVICES)
        .map_err(|err| RunError::before(format!("列出云端设备快照：{err}")))?;
    for entry in entries {
        if entry.is_dir || !entry.path.ends_with(".wts") {
            continue;
        }
        seen_file = true;
        keepalive.tick()?;
        // 自己的快照永远重新下载：本地文件可能被截断成 0 字节（存在，看不出丢失），
        // 只有自己的完整快照能恢复。合并幂等，多读一份不会改变结果。
        let is_own = entry.path.trim_matches('/') == own_path;
        let cached = if full_get || is_own {
            None
        } else {
            state.etags.get(&entry.path).map(String::as_str)
        };
        let Some(bytes) = storage
            .get_if_changed(&entry.path, cached)
            .map_err(|err| RunError::before(format!("下载 {}：{err}", entry.path)))?
        else {
            // ETag 没变：上次成功同步已经把它并入本地了。
            continue;
        };
        match Snapshot::decode(&bytes, key) {
            Ok(snapshot) => {
                decoded_any = true;
                devices += 1;
                push_snapshot(&mut snapshots, &mut warnings, snapshot, &entry.path, now_ms);
            }
            Err(err) => warnings.push(format!("跳过云端快照 {}：{err}", entry.path)),
        }
    }

    if keycheck_missing {
        // 一份都解不开、云端却有快照：多半是密钥不对，按 spec 中止且不碰本地。
        if seen_file && !decoded_any {
            return Err(RunError::WrongKey(
                "同步密钥不对：云端快照都解不开".to_string(),
            ));
        }
        // 老云端没有 keycheck 或第一次同步：能确认密钥就补一份。
        let bytes = envelope::seal_keycheck(key);
        if let Err(err) = storage.put_new(KEYCHECK, &bytes) {
            warnings.push(format!("补写 keycheck 失败：{err}"));
        }
    }

    Ok(Cloud {
        snapshots,
        warnings,
        devices,
    })
}

fn push_snapshot(
    snapshots: &mut Vec<Snapshot>,
    warnings: &mut Vec<String>,
    snapshot: Snapshot,
    label: &str,
    now_ms: u64,
) {
    if too_new(&snapshot, now_ms) {
        warnings.push(format!(
            "{label} 的时间在未来（设备时钟可能不准），仍按时间合并"
        ));
    }
    snapshots.push(snapshot);
}

/// 快照自身或任一条目时间超过 `now + 1h`。
fn too_new(snapshot: &Snapshot, now_ms: u64) -> bool {
    let limit = now_ms.saturating_add(SKEW_MS);
    if snapshot.created_ms > limit {
        return true;
    }
    let history = &snapshot.history;
    history.words.iter().any(|entry| entry.last_used_ms > limit)
        || history.pairs.iter().any(|entry| entry.last_used_ms > limit)
        || history.new_words.iter().any(|entry| entry.at_ms > limit)
        || history.forgotten.iter().any(|entry| entry.at_ms > limit)
        || history
            .english
            .iter()
            .any(|entry| entry.last_used_ms > limit)
        || snapshot
            .custom_words
            .iter()
            .any(|entry| entry.updated_ms > limit || entry.deleted_ms.is_some_and(|at| at > limit))
}

/// 本地三个数据文件任意一个不见了，就认为可能是数据丢失，忽略 ETag 全量恢复。
fn data_missing(paths: &Paths) -> bool {
    ["user.tsv", "history.tsv", "custom.tsv"]
        .iter()
        .any(|name| !paths.data_dir.join(name).exists())
}

/// 读一个 TSV；不存在按空文件处理，坏行由 [`fsutil::read_lines_lossy`] 跳过。
fn read_lines(path: &Path) -> Result<Vec<String>, String> {
    match fsutil::read_lines_lossy(path) {
        Ok((lines, _bad)) => Ok(lines),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(format!("读取 {}：{err}", path.display())),
    }
}

/// 数据目录里读到的本地状态：用户词、输入习惯、自定义词和原始 custom.tsv 文本。
type LocalData = (Vec<UserWord>, HistorySnapshot, Vec<CustomWord>, String);

fn read_data(dir: &Path) -> Result<LocalData, String> {
    let user_lines = read_lines(&dir.join("user.tsv"))?;
    let mut user_words = Vec::new();
    for line in &user_lines {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.split('\t');
        let (Some(pinyin), Some(word)) = (cols.next(), cols.next()) else {
            continue;
        };
        let pinyin = pinyin.trim();
        if pinyin.is_empty() || word.is_empty() {
            continue;
        }
        // 和 UserLexicon::load_tsv 一致：缺省/非法/非有限频次按 1000。
        // 非有限值序列化成 JSON 会变成 null，别的设备会当成坏快照。
        let freq = cols
            .next()
            .and_then(|freq| freq.parse::<f64>().ok())
            .filter(|freq| freq.is_finite())
            .unwrap_or(1000.0);
        user_words.push(UserWord {
            pinyin: pinyin.to_string(),
            word: word.to_string(),
            freq,
        });
    }

    let history_lines = read_lines(&dir.join("history.tsv"))?;
    let mut words: HashMap<String, HistoryEntry> = HashMap::new();
    let mut pairs = UserPairs::default();
    let mut new_words: HashMap<String, NewWord> = HashMap::new();
    let mut forgotten: Forgotten = Forgotten::new();
    let mut english: HashMap<String, EnglishWord> = HashMap::new();
    learn::load_history_lines(
        history_lines.iter().map(String::as_str),
        &mut words,
        &mut pairs,
        &mut new_words,
        &mut forgotten,
        &mut english,
    );
    learn::apply_forgotten(&mut forgotten, &mut words, &mut pairs, &mut new_words);
    let history = merge::from_maps(words, pairs, new_words, forgotten, english);

    let custom_lines = read_lines(&dir.join("custom.tsv"))?;
    let custom_text = custom_lines.join("\n");
    let custom_words = custom::parse_tsv(&custom_text);

    Ok((user_words, history, custom_words, custom_text))
}

/// 读本地三个数据文件（供测试复用）。返回用户词、输入习惯和自定义词。
#[cfg(test)]
pub(crate) fn read_local(
    paths: &Paths,
) -> Result<(Vec<UserWord>, HistorySnapshot, Vec<CustomWord>), String> {
    let (user_words, history, custom_words, _) = read_data(&paths.data_dir)?;
    Ok((user_words, history, custom_words))
}

/// 把合并结果写进工作区的 `merged/`。
fn write_local(
    workspace: &Workspace,
    user_words: &[UserWord],
    history: &HistorySnapshot,
    custom_words: &[CustomWord],
    local_custom_text: &str,
) -> Result<(), RunError> {
    let rows: Vec<(String, String, f64)> = user_words
        .iter()
        .map(|word| (word.pinyin.clone(), word.word.clone(), word.freq))
        .collect();
    write_merged(
        workspace,
        "user.tsv",
        lexicon::user_dict_text(&rows).as_bytes(),
    )?;

    let mut history_text = String::from("# wowtype 用户输入习惯 v1\n");
    for line in history.to_tsv_lines() {
        history_text.push_str(&line);
        history_text.push('\n');
    }
    write_merged(workspace, "history.tsv", history_text.as_bytes())?;

    let custom_text = custom::to_tsv(custom_words, local_custom_text);
    write_merged(workspace, "custom.tsv", custom_text.as_bytes())?;
    Ok(())
}

fn write_merged(workspace: &Workspace, name: &str, bytes: &[u8]) -> Result<(), RunError> {
    let path = workspace.merged(name);
    std::fs::write(&path, bytes)
        .map_err(|err| RunError::before(format!("写入 {}：{err}", path.display())))
}

/// 读回合并后的文件，确认条数和格式都对。
fn validate_merged(
    workspace: &Workspace,
    user_words: &[UserWord],
    history: &HistorySnapshot,
    custom_words: &[CustomWord],
) -> Result<(), RunError> {
    let merged_user = workspace.merged("user.tsv");
    let dir = merged_user
        .parent()
        .ok_or_else(|| RunError::before("工作区路径异常"))?;
    let (read_user, read_history, read_custom, _) = read_data(dir).map_err(RunError::before)?;

    if read_user.len() != user_words.len() {
        return Err(RunError::before(format!(
            "合并后的 user.tsv 校验失败：期望 {} 条，读到 {} 条",
            user_words.len(),
            read_user.len()
        )));
    }
    for expected in user_words {
        if !read_user
            .iter()
            .any(|got| got.pinyin == expected.pinyin.trim() && got.word == expected.word)
        {
            return Err(RunError::before(format!(
                "合并后的 user.tsv 缺少 {}",
                expected.word
            )));
        }
    }

    let counts = |snapshot: &HistorySnapshot| {
        (
            snapshot.words.len(),
            snapshot.pairs.len(),
            snapshot.new_words.len(),
            snapshot.forgotten.len(),
            snapshot.english.len(),
        )
    };
    if counts(history) != counts(&read_history) {
        return Err(RunError::before(
            "合并后的 history.tsv 校验失败：条数对不上",
        ));
    }

    let live: Vec<&CustomWord> = custom_words.iter().filter(|entry| is_live(entry)).collect();
    if live.len() != read_custom.len() {
        return Err(RunError::before("合并后的 custom.tsv 校验失败：条数对不上"));
    }
    for expected in live {
        if !read_custom.iter().any(|got| {
            got.word == expected.word && got.code == expected.code && got.freq == expected.freq
        }) {
            return Err(RunError::before(format!(
                "合并后的 custom.tsv 缺少 {}",
                expected.word
            )));
        }
    }
    Ok(())
}

/// 本地三个数据文件，安装顺序固定。
const DATA_FILES: [&str; 3] = ["user.tsv", "history.tsv", "custom.tsv"];

/// 逐个原子安装三个数据文件；`previous/` 留旧文件。
///
/// 每个文件单独原子，但三个之间不是。装到一半失败时要明确告诉用户
/// 哪些已经更新、哪些没有，不能只报一个笼统的安装错误。
fn install_all(workspace: &Workspace, paths: &Paths) -> Result<(), RunError> {
    // 先把三份合并结果都读进内存：读取失败时一个文件都还没装，本地确实没动。
    let mut files: Vec<(&str, Vec<u8>)> = Vec::with_capacity(DATA_FILES.len());
    for name in DATA_FILES {
        let bytes = std::fs::read(workspace.merged(name))
            .map_err(|err| RunError::before(format!("读取合并后的 {name}：{err}")))?;
        files.push((name, bytes));
    }

    let mut installed: Vec<&str> = Vec::new();
    for (name, bytes) in &files {
        match install(workspace, &paths.data_dir.join(name), name, bytes) {
            Ok(()) => installed.push(*name),
            Err(err) => {
                let not_installed: Vec<&str> = DATA_FILES
                    .iter()
                    .copied()
                    .filter(|candidate| !installed.contains(candidate))
                    .collect();
                let installed_text = if installed.is_empty() {
                    "无".to_string()
                } else {
                    installed.join("、")
                };
                return Err(RunError::partial(format!(
                    "本地数据只更新了一部分：已安装 {installed_text}；未安装 {}。修改 {name} 失败：{err}",
                    not_installed.join("、")
                )));
            }
        }
    }
    Ok(())
}

/// 自定义词墓碑：删除时间不早于更新时间就是已删除。
fn is_live(entry: &CustomWord) -> bool {
    !entry
        .deleted_ms
        .is_some_and(|deleted_ms| deleted_ms >= entry.updated_ms)
}

/// 从一次 `list devices` 的结果收集 ETag 缓存。
fn device_etags(entries: Vec<Entry>) -> BTreeMap<String, String> {
    entries
        .into_iter()
        .filter(|entry| !entry.is_dir && entry.path.ends_with(".wts"))
        .filter_map(|entry| entry.etag.map(|etag| (entry.path, etag)))
        .collect()
}

/// 成功：更新状态、清失败计数、排下一次到期时间。
fn apply_success(state: &mut SyncState, done: Done, now_ms: u64) {
    state.last_attempt_ms = now_ms;
    state.last_success_ms = now_ms;
    state.failures = 0;
    state.next_due_ms = schedule::next_due(now_ms, 0, jitter());
    if let Some(etags) = done.etags {
        state
            .etags
            .retain(|path, _| !path.starts_with(DEVICES_PREFIX));
        state.etags.extend(etags);
    }
    state.custom_baseline = done.custom_baseline;
}

/// 失败：记一次尝试、累加失败次数，按退避规则排下一次。
fn record_failure(state: &mut SyncState, paths: &Paths, now_ms: u64) {
    state.last_attempt_ms = now_ms;
    state.failures = state.failures.saturating_add(1);
    state.next_due_ms = schedule::next_due(now_ms, state.failures, 0);
    // 状态都写不下去时只能放弃；原始错误更重要。
    let _ = state::save(paths, state);
}

/// 0–30 分钟随机抖动，避免多台设备同一时刻撞车。
fn jitter() -> u64 {
    u64::from_le_bytes(wowtype_sync::crypto::random::<8>()) % (schedule::JITTER_MAX_MS + 1)
}

/// 读取并解码云端所有设备快照和 master；坏文件静默跳过。
///
/// 不校验 keycheck、不走 ETag 缓存，给后续编排和诊断复用。
#[allow(dead_code)]
pub(crate) fn snapshots(storage: &dyn Storage, key: &[u8; 20]) -> Vec<Snapshot> {
    let mut out = Vec::new();
    if let Ok(entries) = storage.list(DICT_DIR) {
        if let Some(entry) = entries
            .into_iter()
            .find(|entry| !entry.is_dir && entry.path.trim_matches('/') == DICT_MASTER)
        {
            if let Ok(bytes) = storage.get(&entry.path) {
                if let Ok(snapshot) = Snapshot::decode(&bytes, key) {
                    out.push(snapshot);
                }
            }
        }
    }
    if let Ok(entries) = storage.list(DICT_DEVICES) {
        for entry in entries {
            if entry.is_dir || !entry.path.ends_with(".wts") {
                continue;
            }
            if let Ok(bytes) = storage.get(&entry.path) {
                if let Ok(snapshot) = Snapshot::decode(&bytes, key) {
                    out.push(snapshot);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::schedule;
    use crate::datasync::snapshot::{HistorySnapshot, Snapshot};
    use crate::datasync::state;
    use crate::datasync::storage::MemoryStorage;
    use crate::datasync::test_support::*;

    #[test]
    fn two_devices_converge_and_recover_own_snapshot() {
        let mut a = fixture("a");
        let mut b = fixture("b");
        let storage = MemoryStorage::new();
        // A 有「你好」，B 有「世界」
        a.write_user(&[uw("ni hao", "你好", 5000.0)]);
        b.write_user(&[uw("shi jie", "世界", 5000.0)]);
        dict_sync(&mut a, &storage);
        dict_sync(&mut b, &storage);
        dict_sync(&mut a, &storage);
        assert!(a.read_words().iter().any(|w| w.word == "世界"));
        assert!(b.read_words().iter().any(|w| w.word == "你好"));
        // 清空 A 的本地 user.tsv，但仍有权钥：再同步应恢复
        std::fs::remove_file(a.paths.data_dir.join("user.tsv")).unwrap();
        dict_sync_at(&mut a, &storage, NOW + 1);
        assert!(a.read_words().iter().any(|w| w.word == "你好"));
        assert!(a.read_words().iter().any(|w| w.word == "世界"));
    }

    fn dict_sync(f: &mut Fixture, storage: &MemoryStorage) {
        dict_sync_at(f, storage, NOW);
    }

    fn dict_sync_at(f: &mut Fixture, storage: &MemoryStorage, now_ms: u64) {
        crate::datasync::dict::sync(&f.paths, &mut f.state, storage, &force(), now_ms).unwrap();
    }

    #[test]
    fn wrong_key_does_not_touch_local() {
        let mut a = fixture("a");
        let mut b = fixture("b");
        let storage = MemoryStorage::new();
        // B 换一把密钥写快照（同时补写 keycheck）。
        state::save_key(&b.paths, &[0x99; 20]).unwrap();
        b.write_user(&[uw("shi jie", "世界", 5000.0)]);
        dict_sync_at(&mut b, &storage, NOW);

        a.write_user(&[uw("ni hao", "你好", 5000.0)]);
        let before = std::fs::read(a.paths.data_dir.join("user.tsv")).unwrap();
        let err = crate::datasync::dict::sync(&a.paths, &mut a.state, &storage, &force(), NOW)
            .unwrap_err();
        assert!(err.contains("密钥"), "{err}");
        assert_eq!(
            std::fs::read(a.paths.data_dir.join("user.tsv")).unwrap(),
            before,
            "密钥不对时不能改本地数据文件"
        );
        // 数据文件不动，但状态要记一次失败，并按退避排下一次（spec 失败路径）。
        assert_eq!(a.state.last_attempt_ms, NOW);
        assert_eq!(a.state.failures, 1);
        assert_eq!(a.state.next_due_ms, schedule::next_due(NOW, 1, 0));
        assert_eq!(a.state.last_success_ms, 0);
    }

    #[test]
    fn due_checks_respect_schedule_and_force() {
        let mut f = fixture("due");
        let storage = MemoryStorage::new();
        f.write_user(&[uw("ni hao", "你好", 5000.0)]);
        // auto_sync 关掉：定时同步直接跳过，不碰云端。
        f.state.auto_sync = false;
        let periodic = SyncOptions {
            force: false,
            startup: false,
            periodic: true,
        };
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &periodic, NOW).unwrap();
        assert!(summary.skipped_due);
        assert!(storage.get_raw(&own_path(&f.state)).is_none());

        // force 忽略到期检查。
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW).unwrap();
        assert!(!summary.skipped_due);
        assert!(storage.get_raw(&own_path(&f.state)).is_some());
    }

    fn own_path(state: &SyncState) -> String {
        format!("wowtype-sync/v1/dict/devices/{}.wts", state.device_id)
    }

    #[test]
    fn corrupt_snapshot_is_skipped_with_warning() {
        let mut f = fixture("corrupt");
        let storage = MemoryStorage::new();
        f.write_user(&[uw("ni hao", "你好", 5000.0)]);
        dict_sync(&mut f, &storage);
        // 另一个设备的文件坏了：跳过并警告，不能中止本次同步。
        storage.put_raw(
            "wowtype-sync/v1/dict/devices/deadbeefdeadbeef.wts",
            b"not a snapshot",
        );
        f.write_user(&[uw("ni hao", "你好", 5000.0), uw("shi jie", "世界", 5000.0)]);
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW).unwrap();
        assert!(
            summary.warnings.iter().any(|w| w.contains("跳过")),
            "{:?}",
            summary.warnings
        );
        assert!(f.read_words().iter().any(|w| w.word == "世界"));
    }

    #[test]
    fn clock_skew_warns_but_still_merges() {
        let mut f = fixture("skew");
        let storage = MemoryStorage::new();
        let future = NOW + 2 * 60 * 60 * 1000;
        let snap = Snapshot::dict(
            "feedfacefeedface",
            future,
            vec![uw("wei lai", "未来", 5000.0)],
            HistorySnapshot::default(),
            vec![],
        );
        storage.put_raw(
            "wowtype-sync/v1/dict/devices/feedfacefeedface.wts",
            &snap.encode(&KEY).unwrap(),
        );
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW).unwrap();
        assert!(
            summary
                .warnings
                .iter()
                .any(|w| w.contains("未来") || w.contains("时钟")),
            "{:?}",
            summary.warnings
        );
        assert!(f.read_words().iter().any(|w| w.word == "未来"));
    }

    #[test]
    fn upload_failure_keeps_installed_files_and_records_failure() {
        let mut f = fixture("upload-fail");
        let mut storage = MemoryStorage::new();
        storage.fail_put = true;
        f.write_user(&[uw("ni hao", "你好", 5000.0)]);
        let err = crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW)
            .unwrap_err();
        assert!(err.contains("本地已更新"), "{err}");
        // 本地已经装好合并结果，只是云端上传失败。
        assert!(f.read_words().iter().any(|w| w.word == "你好"));
        assert_eq!(f.state.last_attempt_ms, NOW);
        assert_eq!(f.state.failures, 1);
        assert_eq!(f.state.next_due_ms, schedule::next_due(NOW, 1, 0));
        assert_eq!(f.state.last_success_ms, 0);
    }

    #[test]
    fn history_roundtrips_all_sections() {
        let mut f = fixture("sections");
        let storage = MemoryStorage::new();
        std::fs::write(
            f.paths.data_dir.join("history.tsv"),
            format!(
                "# history\n\
                 w\t你好\t3\t{NOW}\n\
                 p\t你好\t世界\t2\t{NOW}\n\
                 n\t新词\txin ci\t{NOW}\n\
                 f\t旧词\t{NOW}\n\
                 e\tVerah\t2\t{NOW}\t1\n"
            ),
        )
        .unwrap();
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW).unwrap();
        assert_eq!(summary.history_words, 1);
        let text = std::fs::read_to_string(f.paths.data_dir.join("history.tsv")).unwrap();
        for needle in ["w\t你好", "p\t你好\t世界", "n\t新词", "f\t旧词", "e\tVerah"] {
            assert!(text.contains(needle), "缺少 {needle:?}：{text}");
        }
    }

    #[test]
    fn history_and_custom_words_converge() {
        let mut a = fixture("a");
        let mut b = fixture("b");
        let storage = MemoryStorage::new();
        std::fs::write(
            a.paths.data_dir.join("history.tsv"),
            format!("# history\nw\t你好\t3\t{NOW}\n"),
        )
        .unwrap();
        std::fs::write(a.paths.data_dir.join("custom.tsv"), "ci tiao\t词条甲\n").unwrap();
        std::fs::write(
            b.paths.data_dir.join("history.tsv"),
            format!("# history\nw\t世界\t3\t{NOW}\n"),
        )
        .unwrap();
        std::fs::write(b.paths.data_dir.join("custom.tsv"), "ling yi\t词条乙\n").unwrap();

        dict_sync(&mut a, &storage);
        dict_sync(&mut b, &storage);
        dict_sync(&mut a, &storage);

        let history = std::fs::read_to_string(a.paths.data_dir.join("history.tsv")).unwrap();
        assert!(history.contains("你好"), "{history}");
        assert!(history.contains("世界"), "{history}");
        let custom = std::fs::read_to_string(a.paths.data_dir.join("custom.tsv")).unwrap();
        assert!(custom.contains("词条甲"), "{custom}");
        assert!(custom.contains("词条乙"), "{custom}");
    }

    #[test]
    fn lost_custom_tsv_recovers_instead_of_tombstoning() {
        let mut f = fixture("custom-loss");
        let storage = MemoryStorage::new();
        std::fs::write(f.paths.data_dir.join("custom.tsv"), "ci tiao\t词条甲\n").unwrap();
        dict_sync(&mut f, &storage);
        assert!(!f.state.custom_baseline.is_empty());

        // custom.tsv 丢了，不是被清空：基线里的每个词都不能变成墓碑。
        std::fs::remove_file(f.paths.data_dir.join("custom.tsv")).unwrap();
        dict_sync(&mut f, &storage);

        let text = std::fs::read_to_string(f.paths.data_dir.join("custom.tsv")).unwrap();
        assert!(text.contains("词条甲"), "本地自定义词应恢复：{text}");
        let snapshot =
            Snapshot::decode(&storage.get_raw(&own_path(&f.state)).unwrap(), &KEY).unwrap();
        assert!(
            snapshot
                .custom_words
                .iter()
                .any(|entry| entry.word == "词条甲" && entry.deleted_ms.is_none()),
            "云端应恢复自定义词：{:?}",
            snapshot.custom_words
        );
        assert!(
            snapshot
                .custom_words
                .iter()
                .all(|entry| entry.deleted_ms.is_none()),
            "不能上传墓碑：{:?}",
            snapshot.custom_words
        );
    }

    #[test]
    fn truncated_user_tsv_recovers_own_snapshot() {
        let mut f = fixture("truncated");
        let storage = MemoryStorage::new();
        f.write_user(&[uw("ni hao", "你好", 5000.0)]);
        dict_sync(&mut f, &storage);

        // 文件还在但被截断成 0 字节：只看「文件不存在」发现不了，自己的快照必须每次重读。
        std::fs::write(f.paths.data_dir.join("user.tsv"), b"").unwrap();
        dict_sync(&mut f, &storage);
        assert!(f.read_words().iter().any(|w| w.word == "你好"));

        let snapshot =
            Snapshot::decode(&storage.get_raw(&own_path(&f.state)).unwrap(), &KEY).unwrap();
        assert!(
            snapshot.user_words.iter().any(|word| word.word == "你好"),
            "恢复后要重新上传完整快照"
        );
    }

    #[test]
    fn upload_failure_still_advances_custom_baseline() {
        let mut f = fixture("after-install-baseline");
        let mut storage = MemoryStorage::new();
        let cloud_device = "feedfacefeedface";
        let cloud_word = CustomWord {
            code: "yun duan".into(),
            word: "云端词".into(),
            freq: None,
            order: 0.0,
            updated_ms: NOW - 1000,
            deleted_ms: None,
            device_id: cloud_device.into(),
        };
        let cloud = Snapshot::dict(
            cloud_device,
            NOW - 1000,
            vec![],
            HistorySnapshot::default(),
            vec![cloud_word.clone()],
        );
        storage.put_raw(
            &format!("wowtype-sync/v1/dict/devices/{cloud_device}.wts"),
            &cloud.encode(&KEY).unwrap(),
        );

        // 本地安装成功、上传失败：刚合并进来的云端词必须记进基线。
        storage.fail_put = true;
        let err = crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW)
            .unwrap_err();
        assert!(err.contains("本地已更新"), "{err}");
        let text = std::fs::read_to_string(f.paths.data_dir.join("custom.tsv")).unwrap();
        assert!(text.contains("云端词"), "{text}");
        let base = f
            .state
            .custom_baseline
            .iter()
            .find(|entry| entry.word == "云端词")
            .expect("安装成功后应立刻写基线");
        assert_eq!(
            (base.updated_ms, base.device_id.as_str()),
            (NOW - 1000, cloud_device)
        );

        // 另一台设备在上传失败期间删掉了这个词；下一次同步不能被「本机新改动」复活。
        let tombstone = CustomWord {
            updated_ms: NOW + 1,
            deleted_ms: Some(NOW + 1),
            device_id: "cafebabecafebabe".into(),
            ..cloud_word
        };
        let deletion = Snapshot::dict(
            "cafebabecafebabe",
            NOW + 1,
            vec![],
            HistorySnapshot::default(),
            vec![tombstone],
        );
        storage.put_raw(
            "wowtype-sync/v1/dict/devices/cafebabecafebabe.wts",
            &deletion.encode(&KEY).unwrap(),
        );
        storage.fail_put = false;
        dict_sync_at(&mut f, &storage, NOW + 2);

        let text = std::fs::read_to_string(f.paths.data_dir.join("custom.tsv")).unwrap();
        assert!(!text.contains("云端词"), "删除墓碑应生效，不能复活：{text}");
    }

    #[test]
    fn partial_install_reports_installed_files() {
        let mut f = fixture("partial");
        let storage = MemoryStorage::new();
        f.write_user(&[uw("ni hao", "你好", 5000.0)]);
        // write_atomic 的临时文件名固定：把它占成目录，只让 history.tsv 失败。
        let blocked = f
            .paths
            .data_dir
            .join(format!(".history.tsv.{}.tmp", std::process::id()));
        std::fs::create_dir(&blocked).unwrap();

        let err = crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW)
            .unwrap_err();
        assert!(err.contains("只更新了一部分"), "{err}");
        assert!(err.contains("已安装 user.tsv"), "{err}");
        assert!(err.contains("未安装 history.tsv、custom.tsv"), "{err}");
        // user.tsv 确实已经换成了合并结果。
        let user = std::fs::read_to_string(f.paths.data_dir.join("user.tsv")).unwrap();
        assert!(user.contains("你好"), "{user}");
        assert_eq!(f.state.failures, 1);
    }

    #[test]
    fn non_finite_user_freq_is_sanitized() {
        let mut f = fixture("non-finite");
        let storage = MemoryStorage::new();
        // serde_json 会把非有限浮点数写成 null，让别的设备以为快照坏了。
        std::fs::write(
            f.paths.data_dir.join("user.tsv"),
            "ni hao\t你好\tNaN\nshi jie\t世界\tinf\n",
        )
        .unwrap();
        let summary =
            crate::datasync::dict::sync(&f.paths, &mut f.state, &storage, &force(), NOW).unwrap();
        assert_eq!(summary.user_words, 2);

        let snapshot =
            Snapshot::decode(&storage.get_raw(&own_path(&f.state)).unwrap(), &KEY).unwrap();
        let hello = snapshot
            .user_words
            .iter()
            .find(|word| word.word == "你好")
            .unwrap();
        assert_eq!(hello.freq, 1000.0);
        assert!(snapshot.user_words.iter().all(|word| word.freq.is_finite()));
    }
}
