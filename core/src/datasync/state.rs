//! 本机同步状态与秘密文件的读写。
//!
//! 状态文件是 `webdav.json`（地址、用户名、设备号、时间、ETag 缓存、基线），
//! 与它同目录的 `webdav.key`、`webdav.pass` 存同步密钥和 WebDAV 密码。
//! 三类文件都是 0600；坏文件报错而不是当成空状态，避免悄悄覆盖用户数据。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::datasync::settings::BaselineEntry;
use crate::datasync::snapshot::CustomWord;
use wowtype_sync::crypto::{hex_decode, hex_encode, random};

/// 同步用到的本机路径。
#[derive(Debug, Clone)]
pub struct Paths {
    /// `webdav.json`。
    pub state_file: PathBuf,
    /// `user.tsv`、`history.tsv`、`custom.tsv` 和 `sync_tmp/` 所在目录。
    pub data_dir: PathBuf,
    /// `wowtype.conf`。
    pub conf_file: PathBuf,
    /// `webdav.json`/`webdav.key`/`webdav.pass`/`webdav.lock` 所在目录。
    pub config_dir: PathBuf,
}

impl Paths {
    /// 同步密钥文件。
    pub fn key_file(&self) -> PathBuf {
        self.config_dir.join("webdav.key")
    }

    /// WebDAV 密码文件。
    pub fn pass_file(&self) -> PathBuf {
        self.config_dir.join("webdav.pass")
    }

    /// 本机同步锁。
    pub fn lock_file(&self) -> PathBuf {
        self.config_dir.join("webdav.lock")
    }
}

/// `webdav.json` 的内容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncState {
    pub version: u32,
    pub url: String,
    pub username: String,
    /// 16 个十六进制字符（8 字节）。
    pub device_id: String,
    pub device_name: String,
    pub auto_sync: bool,
    pub period_hours: u32,
    pub next_due_ms: u64,
    pub last_attempt_ms: u64,
    pub last_success_ms: u64,
    pub failures: u32,
    pub insecure_tls: bool,
    /// 云端路径 → ETag。
    pub etags: BTreeMap<String, String>,
    /// 设置项上次同步出去的值。
    pub config_baseline: BTreeMap<String, BaselineEntry>,
    /// 自定义词上次同步出去的完整状态（含墓碑和 device_id）。
    pub custom_baseline: Vec<CustomWord>,
}

impl SyncState {
    /// 新装/文件不存在时的初始状态。
    pub fn fresh(device_id: &str) -> Self {
        Self {
            version: 1,
            url: String::new(),
            username: String::new(),
            device_id: device_id.to_string(),
            device_name: String::new(),
            auto_sync: true,
            period_hours: 12,
            next_due_ms: 0,
            last_attempt_ms: 0,
            last_success_ms: 0,
            failures: 0,
            insecure_tls: false,
            etags: BTreeMap::new(),
            config_baseline: BTreeMap::new(),
            custom_baseline: Vec::new(),
        }
    }
}

/// 读 `webdav.json`。文件不存在按新装处理；内容坏了报错，绝不悄悄覆盖。
pub fn load(paths: &Paths) -> Result<SyncState, String> {
    let text = match std::fs::read_to_string(&paths.state_file) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // 从来没过配置：生成一个 16 位十六进制的设备号，别留空。
            return Ok(SyncState::fresh(&hex_encode(&random::<8>())));
        }
        Err(err) => return Err(format!("读取 {}：{err}", paths.state_file.display())),
    };
    serde_json::from_str(&text)
        .map_err(|err| format!("状态文件 {} 读不懂：{err}", paths.state_file.display()))
}

/// 原子写 `webdav.json`，权限 0600。
pub fn save(paths: &Paths, state: &SyncState) -> Result<(), String> {
    if state.device_id.is_empty() {
        return Err("同步状态缺少设备号，拒绝写入".to_string());
    }
    let mut bytes =
        serde_json::to_vec_pretty(state).map_err(|err| format!("序列化同步状态：{err}"))?;
    bytes.push(b'\n');
    write_private(&paths.state_file, &bytes)
}

/// 读同步密钥；没有或格式不对返回 `None`。
pub fn load_key(paths: &Paths) -> Option<[u8; 20]> {
    let text = std::fs::read_to_string(paths.key_file()).ok()?;
    let bytes = hex_decode(text.trim())?;
    bytes.try_into().ok()
}

/// 原子写同步密钥，权限 0600。
pub fn save_key(paths: &Paths, key: &[u8; 20]) -> Result<(), String> {
    let mut text = hex_encode(key);
    text.push('\n');
    write_private(&paths.key_file(), text.as_bytes())
}

/// 读 WebDAV 密码；没有或为空返回 `None`。
pub fn load_pass(paths: &Paths) -> Option<String> {
    let text = std::fs::read_to_string(paths.pass_file()).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// 原子写 WebDAV 密码，权限 0600。
pub fn save_pass(paths: &Paths, pass: &str) -> Result<(), String> {
    let mut text = pass
        .trim_end_matches(|c| c == '\r' || c == '\n')
        .to_string();
    text.push('\n');
    write_private(&paths.pass_file(), text.as_bytes())
}

/// 整份原子写一个秘密文件：先收紧旧文件的权限，写完再把新文件收紧到 0600。
///
/// 临时文件也用 0600 创建（不用 `fsutil::write_atomic`，它的临时文件按 umask 建，
/// 在 0755 的配置目录里会短暂暴露出密钥）；写完改名，失败时删掉临时文件。
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            create_private_dir(dir)?;
        }
    }
    set_private_mode(path)?;

    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{}.{}.{seq}.secret.tmp",
        name.unwrap_or_default(),
        std::process::id()
    ));

    let written = (|| -> std::io::Result<()> {
        let mut file = private_create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {}：{err}", tmp.display()));
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("改名为 {}：{err}", path.display()));
    }
    set_private_mode(path)
}

#[cfg(unix)]
fn private_create(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    // 以前留下的同名临时文件权限可能更松。
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

#[cfg(not(unix))]
fn private_create(path: &Path) -> std::io::Result<File> {
    File::create(path)
}

/// 配置目录不存在时建出来（0700）；已经存在就不动它的权限。
pub(crate) fn create_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|err| format!("创建 {}：{err}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir).map_err(|err| format!("创建 {}：{err}", dir.display()))
    }
}

#[cfg(unix)]
fn set_private_mode(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|err| format!("设置 {} 权限：{err}", path.display()))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_private_mode(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// 当前时间（毫秒）。
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::state as state_mod;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("wowtype-datasync-state-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Temp {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    fn paths(dir: &Path) -> Paths {
        Paths {
            state_file: dir.join("webdav.json"),
            data_dir: dir.to_path_buf(),
            conf_file: dir.join("wowtype.conf"),
            config_dir: dir.to_path_buf(),
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn secrets_are_0600_and_roundtrip() {
        let dir = Temp::new();
        let paths = paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = "https://x/".into();
        state.username = "me".into();
        state
            .etags
            .insert("dict/devices/a.wts".into(), "\"e1\"".into());
        state.config_baseline.insert(
            "PageSize".into(),
            BaselineEntry {
                value: Some("9".into()),
                updated_ms: 123,
                device_id: "0123456789abcdef".into(),
            },
        );
        state.custom_baseline.push(CustomWord {
            code: "mail".into(),
            word: "x@example.com".into(),
            freq: Some(5.0),
            order: 1.0,
            updated_ms: 123,
            deleted_ms: None,
            device_id: "0123456789abcdef".into(),
        });
        state_mod::save(&paths, &state).unwrap();
        assert_eq!(state_mod::load(&paths).unwrap(), state);
        #[cfg(unix)]
        {
            assert_eq!(mode(&paths.state_file), 0o600);
        }
        state_mod::save_key(&paths, &[7u8; 20]).unwrap();
        assert_eq!(state_mod::load_key(&paths), Some([7u8; 20]));
        #[cfg(unix)]
        {
            assert_eq!(mode(&paths.key_file()), 0o600);
        }

        state_mod::save_pass(&paths, "app-password").unwrap();
        assert_eq!(
            state_mod::load_pass(&paths).as_deref(),
            Some("app-password")
        );
        #[cfg(unix)]
        {
            assert_eq!(mode(&paths.pass_file()), 0o600);
        }

        // 原子写的临时文件不能留在目录里。
        let leftovers: Vec<String> = std::fs::read_dir(&*dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件没删：{leftovers:?}");
    }

    #[test]
    fn missing_state_is_fresh_and_corrupt_state_is_reported() {
        let dir = Temp::new();
        let paths = paths(&dir);

        // 还没配置：按新装处理，并生成一个非空的 16 位十六进制设备号。
        let fresh = state_mod::load(&paths).unwrap();
        assert_eq!(fresh.version, 1);
        assert!(fresh.auto_sync);
        assert_eq!(fresh.period_hours, 12);
        assert_eq!(fresh.failures, 0);
        assert!(fresh.etags.is_empty());
        assert!(fresh.config_baseline.is_empty());
        assert!(fresh.custom_baseline.is_empty());
        assert_eq!(fresh.device_id.len(), 16);
        assert!(fresh.device_id.bytes().all(|b| b.is_ascii_hexdigit()));

        // 空的设备号不能落盘。
        assert!(state_mod::save(&paths, &SyncState::fresh("")).is_err());
        assert!(!paths.state_file.exists());

        // 坏文件必须报错，而且不能改动它（调用方据此拒绝覆盖）。
        std::fs::write(&paths.state_file, "{ 这不是 JSON").unwrap();
        let before = std::fs::read(&paths.state_file).unwrap();
        assert!(state_mod::load(&paths).is_err());
        assert_eq!(std::fs::read(&paths.state_file).unwrap(), before);
    }

    #[test]
    fn secrets_absent_are_none_and_bad_key_is_none() {
        let dir = Temp::new();
        let paths = paths(&dir);
        assert_eq!(state_mod::load_key(&paths), None);
        assert_eq!(state_mod::load_pass(&paths), None);
        std::fs::write(paths.key_file(), "not-a-key\n").unwrap();
        assert_eq!(state_mod::load_key(&paths), None);
        std::fs::write(paths.pass_file(), "  \n").unwrap();
        assert_eq!(state_mod::load_pass(&paths), None);
    }
}
