//! Provider-independent Git backup and synchronization.
//!
//! The on-repository format deliberately contains no provider identity, access
//! token, SSH key, input history, or machine-specific paths. Network access is
//! opt-in at the application layer; [`BackupRepository`] works fully offline.

use git2::{
    Cred, Direction, FetchOptions, Index, IndexEntry, IndexTime, PushOptions, RemoteCallbacks,
    Repository, Signature,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use uuid::Uuid;

pub mod providers;
#[cfg(target_os = "macos")]
mod macos_acl;

const FORMAT_VERSION: u32 = 2;
const LEGACY_FORMAT_VERSION: u32 = 1;
const SNAPSHOT_PATH: &str = "wowtype-sync.json";
#[cfg(test)]
thread_local! {
    static RESTORE_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static RESTORE_PREPARE_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static SNAPSHOT_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static SNAPSHOT_PREPARED_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static CHECKOUT_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static ROLLBACK_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static ROLLBACK_BEFORE_LOCK_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
    static EXCLUDE_MIGRATION_TEST_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}
#[cfg(feature = "native-credentials")]
const KEYRING_SERVICE: &str = "com.wowtype.git-sync";

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("Git operation failed: {0}")]
    Git(#[from] git2::Error),
    #[error("secure credential storage is unavailable: {0}")]
    CredentialStore(String),
    #[error(
        "invalid remote URL: credentials must be stored in the operating system credential store"
    )]
    CredentialsInUrl,
    #[error("远端地址包含片段，请删除 # 及其后内容，重新保存地址并重新设置凭据")]
    RemoteUrlFragment,
    #[error("unsupported sync format version {0}")]
    UnsupportedFormat(u32),
    #[error("remote and local histories cannot be reconciled safely: {0}")]
    UnrelatedHistory(String),
    #[error("data operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("provider operation failed: {0}")]
    Provider(String),
    #[error("network synchronization is turned off")]
    NetworkSyncDisabled,
    #[error("the local Git branch changed during synchronization; the remote was updated but the local snapshot was left untouched")]
    ConcurrentHeadChange,
    #[error("恢复期间备份仓库发生变化，已保留较新的快照，请检查后重试")]
    ConcurrentRestoreChange,
    #[error("the remote and local backup reference were updated, but the active branch changed before the working snapshot could be checked out")]
    LocalRefAdvancedNotCheckedOut,
    #[error("远端已更新，但无法安全检出本地快照：{0}")]
    LocalCheckoutUnavailable(String),
    #[error("snapshot publication failed and local state could not be fully rolled back: {0}")]
    SnapshotRollback(String),
    #[error("备份分支引用丢失，原有快照仍保留。请先恢复备份引用，再继续保存")]
    MissingSnapshotReference,
    #[error("备份引用已被锁定：{0}。请关闭 WowType 和使用此仓库的 Git 工具。仅确认没有写入进程后，将残留锁文件移出仓库，再重试恢复")]
    SnapshotRecoveryLocked(PathBuf),
    #[error("the backup snapshot path must be a regular file")]
    SnapshotPathNotRegular,
    #[error("remote repository must be confirmed private before it can be used")]
    PrivateRemoteNotConfirmed,
    #[error("selected directory already contains a repository not managed by WowType")]
    RepositoryNotDedicated,
    #[error("sync data is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("system clock is before the Unix epoch")]
    Clock,
}

pub type Result<T> = std::result::Result<T, SyncError>;

/// Describes an account/service adapter, never the portable data format.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    Github,
    Gitee,
    Gitlab,
    Gitea,
    Forgejo,
    Bitbucket,
    CustomGit,
    LocalOnly,
}

impl ProviderKind {
    pub fn supports_api_repository_management(self) -> bool {
        matches!(
            self,
            Self::Github
                | Self::Gitee
                | Self::Gitlab
                | Self::Gitea
                | Self::Forgejo
                | Self::Bitbucket
        )
    }

    pub fn supports_git_remote(self) -> bool {
        self != Self::LocalOnly
    }
}

/// Separate provider adapters own login/repository UX. All return a standard
/// Git URL consumed by the same engine. `api_base` supports self-hosted services.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteProfile {
    pub provider: ProviderKind,
    pub display_name: String,
    pub api_base: Option<String>,
    pub remote_name: String,
    pub remote_url: String,
    pub private_repository: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VersionedSetting {
    pub value: Value,
    pub changed_at_ms: u64,
    pub device_id: String,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WordRecord {
    pub code: String,
    pub word: String,
    pub frequency: u32,
    pub deleted: bool,
    pub changed_at_ms: u64,
    pub device_id: String,
}

impl WordRecord {
    pub fn stable_id(code: &str, word: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(code.as_bytes());
        hash.update([0]);
        hash.update(word.as_bytes());
        format!("{:x}", hash.finalize())
    }
}

/// Portable, provider-neutral state. Deliberately excludes raw input history,
/// statistics, credentials, device paths, and platform registration settings.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SyncDocument {
    pub format_version: u32,
    pub settings: BTreeMap<String, VersionedSetting>,
    pub words: BTreeMap<String, WordRecord>,
}

impl SyncDocument {
    pub fn empty() -> Self {
        Self {
            format_version: FORMAT_VERSION,
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !matches!(self.format_version, LEGACY_FORMAT_VERSION | FORMAT_VERSION) {
            return Err(SyncError::UnsupportedFormat(self.format_version));
        }
        if self
            .settings
            .values()
            .any(|entry| entry.changed_at_ms == u64::MAX)
            || self
                .words
                .values()
                .any(|entry| entry.changed_at_ms == u64::MAX)
        {
            return Err(SyncError::UnrelatedHistory(
                "sync revision exhausted".into(),
            ));
        }
        Ok(())
    }

    /// Merge each setting and each word independently, preserving unrelated
    /// concurrent edits and deletion tombstones. Ties are deterministic.
    pub fn merge(&self, other: &Self) -> Result<Self> {
        self.validate()?;
        other.validate()?;
        let mut merged = self.clone();
        merged.format_version = FORMAT_VERSION;
        for (key, incoming) in &other.settings {
            if merged
                .settings
                .get(key)
                .map(|current| setting_order(incoming) > setting_order(current))
                .unwrap_or(true)
            {
                merged.settings.insert(key.clone(), incoming.clone());
            }
        }
        for (id, incoming) in &other.words {
            if merged
                .words
                .get(id)
                .map(|current| word_order(incoming) > word_order(current))
                .unwrap_or(true)
            {
                merged.words.insert(id.clone(), incoming.clone());
            }
        }
        Ok(merged)
    }

    pub fn active_settings(&self) -> BTreeMap<String, Value> {
        self.settings
            .iter()
            .filter(|(_, setting)| !setting.deleted)
            .map(|(key, setting)| (key.clone(), setting.value.clone()))
            .collect()
    }

    /// Compare the current local settings and dictionary with the last synced
    /// document. Only changed fields receive a new revision, and removed words
    /// become tombstones so another device cannot silently resurrect them.
    pub fn reconcile_local(
        &self,
        settings: BTreeMap<String, Value>,
        words: &[LocalWord],
        device_id: &str,
        changed_at_ms: u64,
    ) -> Result<Self> {
        self.validate()?;
        let mut next = self.clone();
        let local_setting_keys = settings
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        for (key, value) in settings {
            let changed = next
                .settings
                .get(&key)
                .map(|current| current.deleted || current.value != value)
                .unwrap_or(true);
            if changed {
                let revision = next_local_revision(
                    next.settings.get(&key).map(|current| current.changed_at_ms),
                    changed_at_ms,
                )?;
                next.settings.insert(
                    key,
                    VersionedSetting {
                        value,
                        changed_at_ms: revision,
                        device_id: device_id.to_owned(),
                        deleted: false,
                    },
                );
            }
        }
        for (key, current) in &mut next.settings {
            if !local_setting_keys.contains(key) && !current.deleted {
                current.deleted = true;
                current.changed_at_ms =
                    next_local_revision(Some(current.changed_at_ms), changed_at_ms)?;
                current.device_id = device_id.to_owned();
            }
        }
        let mut local_ids = std::collections::BTreeSet::new();
        for word in words {
            let id = WordRecord::stable_id(&word.code, &word.word);
            local_ids.insert(id.clone());
            let changed = next
                .words
                .get(&id)
                .map(|current| {
                    current.deleted
                        || current.code != word.code
                        || current.word != word.word
                        || current.frequency != word.frequency
                })
                .unwrap_or(true);
            if changed {
                let revision = next_local_revision(
                    next.words.get(&id).map(|current| current.changed_at_ms),
                    changed_at_ms,
                )?;
                next.words.insert(
                    id,
                    WordRecord {
                        code: word.code.clone(),
                        word: word.word.clone(),
                        frequency: word.frequency,
                        deleted: false,
                        changed_at_ms: revision,
                        device_id: device_id.to_owned(),
                    },
                );
            }
        }
        for (id, existing) in next.words.iter_mut() {
            if !existing.deleted && !local_ids.contains(id) {
                existing.deleted = true;
                existing.frequency = 0;
                existing.changed_at_ms =
                    next_local_revision(Some(existing.changed_at_ms), changed_at_ms)?;
                existing.device_id = device_id.to_owned();
            }
        }
        Ok(next)
    }
}

fn next_local_revision(previous: Option<u64>, requested: u64) -> Result<u64> {
    let revision = match previous {
        Some(previous) => requested.max(
            previous
                .checked_add(1)
                .ok_or_else(|| SyncError::UnrelatedHistory("sync revision exhausted".into()))?,
        ),
        None => requested,
    };
    if revision == u64::MAX {
        return Err(SyncError::UnrelatedHistory(
            "sync revision exhausted".into(),
        ));
    }
    Ok(revision)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalWord {
    pub code: String,
    pub word: String,
    pub frequency: u32,
}

impl SyncDocument {
    pub fn active_words(&self) -> Vec<LocalWord> {
        self.words
            .values()
            .filter(|word| !word.deleted)
            .map(|word| LocalWord {
                code: word.code.clone(),
                word: word.word.clone(),
                frequency: word.frequency,
            })
            .collect()
    }
}

fn setting_order(value: &VersionedSetting) -> (u64, &str, bool, String) {
    (
        value.changed_at_ms,
        value.device_id.as_str(),
        value.deleted,
        serde_json::to_string(&value.value).unwrap_or_default(),
    )
}

fn word_order(value: &WordRecord) -> (u64, &str, bool, u32) {
    (
        value.changed_at_ms,
        value.device_id.as_str(),
        value.deleted,
        value.frequency,
    )
}

/// Platform boundary for short-lived authentication material. Implementations
/// must use secure storage and must not fall back to plaintext persistence.
pub trait CredentialProvider: Send + Sync + std::fmt::Debug {
    fn get(&self, entry: &str) -> Result<String>;
    fn set(&self, entry: &str, secret: &str) -> Result<()>;
    fn delete(&self, entry: &str) -> Result<()>;
}

#[derive(Debug)]
struct ScopedCredentials {
    provider: Arc<dyn CredentialProvider>,
    remote_name: String,
    entry: String,
}

impl ScopedCredentials {
    fn entry_for(&self, name: &str) -> Result<&str> {
        if name != self.remote_name {
            return Err(SyncError::CredentialStore(
                "credential entry is outside the configured remote".into(),
            ));
        }
        Ok(&self.entry)
    }
}

impl CredentialProvider for ScopedCredentials {
    fn get(&self, name: &str) -> Result<String> {
        self.provider.get(self.entry_for(name)?)
    }
    fn set(&self, name: &str, secret: &str) -> Result<()> {
        self.provider.set(self.entry_for(name)?, secret)
    }
    fn delete(&self, name: &str) -> Result<()> {
        self.provider.delete(self.entry_for(name)?)
    }
}

/// Host operating-system credential storage. This implementation is behind the
/// `native-credentials` feature; mobile hosts can inject their own provider.
#[derive(Debug, Default)]
pub struct NativeCredentialProvider;

#[cfg(feature = "native-credentials")]
impl CredentialProvider for NativeCredentialProvider {
    fn get(&self, entry: &str) -> Result<String> {
        keyring_entry(entry)?
            .get_password()
            .map_err(|error| SyncError::CredentialStore(error.to_string()))
    }

    fn set(&self, entry: &str, secret: &str) -> Result<()> {
        keyring_entry(entry)?
            .set_password(secret)
            .map_err(|error| SyncError::CredentialStore(error.to_string()))
    }

    fn delete(&self, entry: &str) -> Result<()> {
        match keyring_entry(entry)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(SyncError::CredentialStore(error.to_string())),
        }
    }
}

#[cfg(not(feature = "native-credentials"))]
impl CredentialProvider for NativeCredentialProvider {
    fn get(&self, _entry: &str) -> Result<String> {
        Err(SyncError::CredentialStore(
            "no secure credential provider is configured for this platform".into(),
        ))
    }
    fn set(&self, _entry: &str, _secret: &str) -> Result<()> {
        Err(SyncError::CredentialStore(
            "no secure credential provider is configured for this platform".into(),
        ))
    }
    fn delete(&self, _entry: &str) -> Result<()> {
        Err(SyncError::CredentialStore(
            "no secure credential provider is configured for this platform".into(),
        ))
    }
}

#[cfg(feature = "native-credentials")]
fn keyring_entry(entry: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, entry)
        .map_err(|error| SyncError::CredentialStore(error.to_string()))
}

pub fn default_credential_provider() -> Arc<dyn CredentialProvider> {
    Arc::new(NativeCredentialProvider)
}

/// Authentication adapter for libgit2. The core owns Git operations while a
/// host can supply platform-specific HTTPS/SSH credentials without requiring a
/// desktop SSH agent or system credential API in shared business logic.
pub trait GitAuthenticator: Send + Sync + std::fmt::Debug {
    fn credential(
        &self,
        remote_name: &str,
        url: &str,
        username: Option<&str>,
        allowed: git2::CredentialType,
        secrets: &dyn CredentialProvider,
    ) -> std::result::Result<Cred, git2::Error>;
}

#[derive(Debug, Default)]
pub struct NativeGitAuthenticator;

#[cfg(feature = "native-credentials")]
impl GitAuthenticator for NativeGitAuthenticator {
    fn credential(
        &self,
        remote_name: &str,
        url: &str,
        username: Option<&str>,
        allowed: git2::CredentialType,
        secrets: &dyn CredentialProvider,
    ) -> std::result::Result<Cred, git2::Error> {
        if allowed.contains(git2::CredentialType::SSH_KEY) {
            return Cred::ssh_key_from_agent(username.unwrap_or("git")).map_err(|_| {
                git2::Error::from_str(
                    "No SSH key is available in the system SSH agent. Load a key or use an HTTPS remote.",
                )
            });
        }
        if allowed.contains(git2::CredentialType::USERNAME) {
            return Cred::username(username.unwrap_or("git"));
        }
        if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            if !url.to_ascii_lowercase().starts_with("https://") {
                return Err(git2::Error::from_str(
                    "Refusing to send credentials over an insecure Git transport.",
                ));
            }
            let secret = secrets
                .get(remote_name)
                .map_err(|error| git2::Error::from_str(&error.to_string()))?;
            return Cred::userpass_plaintext(username.unwrap_or("wowtype"), &secret);
        }
        if allowed.contains(git2::CredentialType::DEFAULT) {
            return Cred::default();
        }
        Err(git2::Error::from_str(
            "No supported secure Git authentication method is available.",
        ))
    }
}

#[cfg(not(feature = "native-credentials"))]
impl GitAuthenticator for NativeGitAuthenticator {
    fn credential(
        &self,
        _remote_name: &str,
        _url: &str,
        _username: Option<&str>,
        _allowed: git2::CredentialType,
        _secrets: &dyn CredentialProvider,
    ) -> std::result::Result<Cred, git2::Error> {
        Err(git2::Error::from_str(
            "No platform Git authentication adapter is configured. Add secure credentials or use an authenticated HTTPS remote.",
        ))
    }
}

pub fn default_git_authenticator() -> Arc<dyn GitAuthenticator> {
    Arc::new(NativeGitAuthenticator)
}

#[cfg(all(test, feature = "native-credentials"))]
#[test]
fn native_ssh_authenticator_supplies_username_before_requesting_key() {
    let 凭据 = NativeGitAuthenticator
        .credential(
            "wowtype-test-ssh",
            "ssh://example.com/repo",
            None,
            git2::CredentialType::USERNAME,
            &NativeCredentialProvider,
        )
        .unwrap();
    assert!(凭据.has_username());
    assert_eq!(凭据.credtype() as u32, git2::CredentialType::USERNAME.bits());
}

type RepositoryLocks = OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>>;
static REPOSITORY_OPERATION_LOCKS: RepositoryLocks = OnceLock::new();
static REPOSITORY_INITIALIZATION_LOCKS: RepositoryLocks = OnceLock::new();

fn repository_lock(root: &Path, locks: &RepositoryLocks) -> Arc<Mutex<()>> {
    let locks = locks.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(root).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(root.to_path_buf(), Arc::downgrade(&lock));
    lock
}

const INITIALIZATION_PREFIX: &str = ".wowtype-init-";
const INITIALIZATION_MARKER: &str = ".wowtype-owned";
const STAGED_REPOSITORY: &str = "repository";

fn is_initialization_stage(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(INITIALIZATION_PREFIX))
        .is_some_and(|suffix| suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// 暂存元数据放在一个不构成仓库的 .git 目录内。Git 跳过该目录，
/// 同一暂存路径下的普通文件仍可按正常规则暂存。
fn staged_repository_path(staging: &Path) -> PathBuf {
    staging.join(".git").join(STAGED_REPOSITORY)
}

fn remove_empty_initialization_stage(staging: &Path) {
    let metadata = staging.join(".git");
    let _ = fs::remove_dir(metadata.join(INITIALIZATION_MARKER));
    let _ = fs::remove_dir(metadata);
    let _ = fs::remove_dir(staging);
}

// Keep the ownership marker until the staged Git directory is removed, so
// concurrent openers can recognize the stage throughout cleanup.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
struct InitializationCleanup(PathBuf);

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
impl Drop for InitializationCleanup {
    fn drop(&mut self) {
        match fs::remove_dir_all(staged_repository_path(&self.0)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return,
        }
        remove_empty_initialization_stage(&self.0);
    }
}

// Reject paths where another account can replace a component while libgit2
// initializes its staging repository using path-based APIs.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn validate_initialization_path(root: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let current_user = rustix::process::geteuid().as_raw();
    #[cfg(target_os = "macos")]
    let writers = macos_acl::TrustedWriters::new(current_user);
    let components: Vec<_> = root.ancestors().collect();
    for path in components.into_iter().rev() {
        let metadata = fs::symlink_metadata(path)?;
        let mode = metadata.mode();
        let trusted_owner = metadata.uid() == current_user || metadata.uid() == 0;
        // A private ancestor cannot restrict access through another mount of a descendant.
        let shared_writable = mode & 0o022 != 0;
        let protected_sticky_parent = path != root && mode & 0o1000 != 0;
        if !metadata.is_dir() || !trusted_owner || (shared_writable && !protected_sticky_parent) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Choose a backup location protected from writes by other users: {}",
                    path.display()
                ),
            ));
        }
        #[cfg(target_os = "macos")]
        if !matches!(macos_acl::has_trusted_writers(path, &writers), Ok(true)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("Could not verify that the backup location is private: {}", path.display()),
            ));
        }
    }
    Ok(())
}

// Ignore only our private staging directories, and never delete interrupted ones.
#[derive(Debug, PartialEq, Eq)]
enum DirectoryScan {
    Available,
    Retry,
    Rejected,
}

fn repository_directory_available(root: &Path) -> std::io::Result<bool> {
    // Concurrent libgit2 initialization can leave transient probe entries for
    // longer than a few filesystem operations, especially on busy systems.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match repository_directory_scan(root)? {
            DirectoryScan::Available => return Ok(true),
            DirectoryScan::Rejected => return Ok(false),
            DirectoryScan::Retry if std::time::Instant::now() < deadline && !root.join(".git").exists() => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            DirectoryScan::Retry => return Ok(false),
        }
    }
}

fn repository_directory_scan(root: &Path) -> std::io::Result<DirectoryScan> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if !is_initialization_stage(&name) {
            return Ok(DirectoryScan::Rejected);
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return Ok(DirectoryScan::Rejected),
        }
        let entries = match fs::read_dir(entry.path()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Ok(DirectoryScan::Retry),
        };
        let mut has_git = false;
        for item in entries {
            let item = match item {
                Ok(item) => item,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let name = item.file_name();
            // libgit2 probes filesystem capabilities with short-lived entries.
            let probe = name
                .to_str()
                .and_then(|name| name.strip_prefix("_git2_"))
                .is_some_and(|suffix| {
                    suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
                });
            let kind = match item.file_type() {
                Ok(kind) => kind,
                Err(error) if probe && error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(DirectoryScan::Retry),
                Err(error) => return Err(error),
            };
            if name == ".git" && kind.is_dir() {
                has_git = true;
            } else if probe && kind.is_dir() {
                match fs::read_dir(item.path()) {
                    Ok(mut contents) => {
                        if contents.next().is_some() {
                            return Ok(DirectoryScan::Retry);
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    _ => return Ok(DirectoryScan::Retry),
                }
            } else if name == INITIALIZATION_MARKER && kind.is_dir()
                || probe && (kind.is_file() || kind.is_symlink())
            {
            } else {
                return Ok(DirectoryScan::Rejected);
            }
        }
        if has_git {
            match fs::symlink_metadata(entry.path().join(INITIALIZATION_MARKER)) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if !initialization_container(&entry.path().join(".git"))? {
                        return Ok(DirectoryScan::Retry);
                    }
                }
                Err(error) => return Err(error),
                _ => return Ok(DirectoryScan::Rejected),
            }
        }
    }
    Ok(DirectoryScan::Available)
}

// 创建和清理的中间状态可以只含 .git 空目录或所有权标识。
fn initialization_container(path: &Path) -> std::io::Result<bool> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    let mut marker = false;
    let mut repository = false;
    for entry in entries {
        let entry = entry?;
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
            _ => return Ok(false),
        }
        let name = entry.file_name();
        if name == INITIALIZATION_MARKER {
            marker = true;
        } else if name == STAGED_REPOSITORY {
            repository = true;
        } else {
            return Ok(false);
        }
    }
    Ok(marker || !repository)
}

// Publish only a complete repository, without replacing an unrelated .git.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn publish_repository(source: &Path, destination: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE)
        .map_err(publication_error)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn publication_error(error: rustix::io::Errno) -> std::io::Error {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if matches!(
        error,
        rustix::io::Errno::INVAL | rustix::io::Errno::NOTSUP | rustix::io::Errno::NOSYS
    ) {
        return std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!("atomic repository publication is unavailable on this filesystem; choose a supported location ({error})"),
        );
    }
    error.into()
}

#[cfg(windows)]
fn publish_repository(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
)))]
fn publish_repository(_source: &Path, _destination: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic repository publication is unavailable",
    ))
}

struct HeadLock {
    path: PathBuf,
    file: Option<File>,
    owns_path: bool,
}

impl HeadLock {
    fn acquire(repository: &Repository) -> Result<Self> {
        let path = repository.path().join("HEAD.lock");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    SyncError::ConcurrentHeadChange
                } else {
                    error.into()
                }
            })?;
        Ok(Self {
            path,
            file: Some(file),
            owns_path: true,
        })
    }
}

impl Drop for HeadLock {
    fn drop(&mut self) {
        self.file.take();
        if self.owns_path {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct RepositoryFileLock(PathBuf);

impl RepositoryFileLock {
    fn acquire(path: PathBuf) -> std::io::Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self(path))
    }
}

impl Drop for RepositoryFileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn read_legacy_exclude(path: &Path) -> std::io::Result<Option<(fs::Metadata, Vec<u8>)>> {
    use std::io::Read;

    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    let opened = {
        use rustix::fs::{open, Mode, OFlags};
        match open(path, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK, Mode::empty()) {
            Ok(file) => Ok(File::from(file)),
            Err(rustix::io::Errno::LOOP) => return Ok(None),
            Err(error) => Err(std::io::Error::from(error)),
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    let opened = File::open(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let opened_metadata = file.metadata()?;
    if !opened_metadata.is_file() || !same_exclude_file(&metadata, &opened_metadata)? {
        return Ok(None);
    }
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    Ok(Some((opened_metadata, contents)))
}

fn same_exclude_file(before: &fs::Metadata, after: &fs::Metadata) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Ok(false);
        }
    }
    Ok(before.modified()? == after.modified()? && before.permissions() == after.permissions())
}

// 早期备份仓库会忽略整个初始化暂存目录，包括其中后来写入的用户文件。
fn migrate_initialization_exclude(repository: &Repository) -> std::io::Result<()> {
    let info = repository.path().join("info");
    let exclude = info.join("exclude");
    let is_missing = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
    match fs::symlink_metadata(&info) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(error) if is_missing(&error) => return Ok(()),
        Err(error) => return Err(error),
    }
    let Some((original_metadata, original)) = read_legacy_exclude(&exclude)? else {
        return Ok(());
    };
    let legacy = format!("/{INITIALIZATION_PREFIX}{}/", "[a-zA-Z0-9]".repeat(16));
    let migrated: Vec<u8> = original
        .split_inclusive(|&byte| byte == b'\n')
        .filter(|line| {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            line.strip_suffix(b"\r").unwrap_or(line) != legacy.as_bytes()
        })
        .flatten()
        .copied()
        .collect();
    if migrated == original {
        return Ok(());
    }
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    validate_initialization_path(&info)?;
    let _lock = match RepositoryFileLock::acquire(info.join("exclude.lock")) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    };
    let Some((current_metadata, current)) = read_legacy_exclude(&exclude)? else { return Ok(()); };
    if current != original || !same_exclude_file(&original_metadata, &current_metadata)? {
        return Ok(());
    }
    let mut pending = tempfile::NamedTempFile::new_in(&info)?;
    pending.write_all(&migrated)?;
    pending.as_file().set_permissions(original_metadata.permissions())?;
    pending.as_file().sync_all()?;
    let mut moved = Vec::new();
    let mut archive_parent = None;
    let migration = (|| {
        move_legacy_initialization_metadata(repository, &mut moved, &mut archive_parent)?;
        #[cfg(test)]
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            if let Some(change_exclude) = hook.borrow_mut().take() {
                change_exclude();
            }
        });
        // 编辑器通常不会持有 Git 的锁。临时文件就绪后复核排除规则。
        let Some((current_metadata, current)) = read_legacy_exclude(&exclude)? else {
            return Ok(false);
        };
        if current != original || !same_exclude_file(&original_metadata, &current_metadata)? {
            return Ok(false);
        }
        if let Some(archive) = &archive_parent {
            verify_archive_path(repository, archive)?;
            for staged in &moved {
                staged.verify_archived_metadata(archive)?;
            }
        }
        pending.persist(&exclude).map_err(|error| error.error)?;
        Ok(true)
    })();
    if !matches!(migration, Ok(true)) {
        let mut rollback_error = None;
        for staged in moved.iter().rev() {
            if let Err(error) = staged.restore(archive_parent.as_ref().unwrap()) {
                rollback_error.get_or_insert_with(|| std::io::Error::other(format!(
                    "could not restore {} after deferring legacy repository migration; check retained metadata at {}: {error}",
                    staged.original.display(), staged.archive.display()
                )));
            }
        }
        return rollback_error.map_or_else(|| migration.map(|_| ()), Err);
    }
    #[cfg(unix)]
    File::open(info)?.sync_all()?;
    Ok(())
}

#[derive(Eq, PartialEq)]
struct MetadataDirectoryIdentity {
    volume: u64,
    file: u64,
    timestamp: std::time::SystemTime,
}

struct LegacyMetadataMove {
    original: PathBuf,
    archive: PathBuf,
    original_parent: MetadataDirectoryIdentity,
    metadata: MetadataDirectoryIdentity,
}

impl LegacyMetadataMove {
    fn verify_archived_metadata(&self, archive_parent: &File) -> std::io::Result<()> {
        verify_legacy_metadata(archive_parent, &self.archive, &self.metadata)
    }

    fn restore(&self, archive_parent: &File) -> std::io::Result<()> {
        // Reopen only this entry to bound handle use. The relative move uses the
        // checked directories even if a path changes after the identity comparison.
        let original_parent = open_metadata_parent(self.original.parent().unwrap())?;
        if metadata_directory_identity(&original_parent)? != self.original_parent {
            return Err(std::io::Error::other("Git metadata parent directory changed"));
        }
        self.verify_archived_metadata(archive_parent)?;
        // Unix renames use the original open archive, which remains valid even
        // if its name changed. On Windows the handle prevents it from moving.
        move_legacy_metadata(archive_parent, &self.archive, &original_parent, &self.original)?;
        #[cfg(unix)]
        original_parent.sync_all()?;
        Ok(())
    }
}

const LEGACY_METADATA_ARCHIVE: &str = "wowtype-retained-initialization";

fn verify_archive_path(repository: &Repository, archive: &File) -> std::io::Result<()> {
    let path = repository.path().join(LEGACY_METADATA_ARCHIVE);
    let current = open_metadata_parent(&path);
    if current.and_then(|folder| metadata_directory_identity(&folder)).ok()
        != Some(metadata_directory_identity(archive)?)
    {
        return Err(std::io::Error::other("Git metadata archive directory changed"));
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn open_metadata_parent(path: &Path) -> std::io::Result<File> {
    use rustix::fs::{open, Mode, OFlags};
    Ok(open(path, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY, Mode::empty())?.into())
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn open_legacy_metadata(parent: &File, path: &Path) -> std::io::Result<File> {
    use rustix::fs::{openat, Mode, OFlags};

    Ok(openat(parent, path.file_name().unwrap(),
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY, Mode::empty())?.into())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn open_legacy_metadata(_parent: &File, path: &Path) -> std::io::Result<File> {
    open_metadata_parent(path)
}

fn verify_legacy_metadata(parent: &File, path: &Path, expected: &MetadataDirectoryIdentity) -> std::io::Result<()> {
    let actual = open_legacy_metadata(parent, path).and_then(|file| metadata_directory_identity(&file));
    if actual.as_ref().ok() != Some(expected) {
        return Err(std::io::Error::other(format!("Git metadata directory changed: {}", path.display())));
    }
    Ok(())
}

#[cfg(windows)]
fn open_metadata_parent(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    // Keep the directory open without FILE_SHARE_DELETE while using path-based moves.
    let file = OpenOptions::new().read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attributes = file.metadata()?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != FILE_ATTRIBUTE_DIRECTORY {
        return Err(std::io::Error::other("Git metadata parent is not a regular directory"));
    }
    Ok(file)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn open_metadata_parent(_path: &Path) -> std::io::Result<File> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "atomic repository publication is unavailable"))
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn metadata_directory_identity(directory: &File) -> std::io::Result<MetadataDirectoryIdentity> {
    use std::os::unix::fs::MetadataExt;

    let metadata = directory.metadata()?;
    Ok(MetadataDirectoryIdentity {
        volume: metadata.dev(),
        file: metadata.ino(),
        // A creation time stays stable when the user edits this directory and
        // distinguishes a reused inode once the transient handle is closed.
        timestamp: metadata.created().map_err(|error| {
            if error.kind() == std::io::ErrorKind::Unsupported {
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, "legacy Git metadata migration requires stable directory identity")
            } else {
                error
            }
        })?,
    })
}

#[cfg(windows)]
fn metadata_directory_identity(directory: &File) -> std::io::Result<MetadataDirectoryIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(directory.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(MetadataDirectoryIdentity {
        volume: u64::from(info.dwVolumeSerialNumber),
        file: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        timestamp: directory.metadata()?.created()?,
    })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn metadata_directory_identity(_directory: &File) -> std::io::Result<MetadataDirectoryIdentity> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Git metadata identity is unavailable"))
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn move_legacy_metadata(
    source_parent: &File, source: &Path, destination_parent: &File, destination: &Path,
) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    renameat_with(
        source_parent, source.file_name().unwrap(),
        destination_parent, destination.file_name().unwrap(),
        RenameFlags::NOREPLACE,
    ).map_err(publication_error)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn move_legacy_metadata(
    _source_parent: &File, source: &Path, _destination_parent: &File, destination: &Path,
) -> std::io::Result<()> {
    publish_repository(source, destination)
}

// 旧版中断可能遗留没有提交的嵌套仓库。先保留其 Git 元数据，
// 再取消通配排除，用户文件可以继续由外层 Git 正常暂存。
fn move_legacy_initialization_metadata(
    repository: &Repository, moved: &mut Vec<LegacyMetadataMove>, archive_parent: &mut Option<File>,
) -> std::io::Result<()> {
    if let Some(root) = repository.workdir() {
        let is_missing = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
        let retained = repository.path().join(LEGACY_METADATA_ARCHIVE);
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let name = entry.file_name();
            if !is_initialization_stage(&name) || !entry.file_type()?.is_dir() {
                continue;
            }
            let marker = entry.path().join(INITIALIZATION_MARKER);
            match fs::symlink_metadata(&marker) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => continue,
                Err(error) if is_missing(&error) => continue,
                Err(error) => return Err(error),
            }
            let source = entry.path().join(".git");
            match fs::symlink_metadata(&source) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => continue,
                Err(error) if is_missing(&error) => continue,
                Err(error) => return Err(error),
            }
            #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
            validate_initialization_path(&source)?;
            let original_parent = open_metadata_parent(source.parent().unwrap())?;
            let directory = open_legacy_metadata(&original_parent, &source)?;
            let Ok(staged) = Repository::open(&source) else { continue; };
            if !staged.is_empty().map_err(std::io::Error::other)? {
                continue;
            }
            drop(staged);
            let original_identity = metadata_directory_identity(&original_parent)?;
            let metadata = metadata_directory_identity(&directory)?;
            // Windows must close this handle before moving its directory entry.
            drop(directory);
            if archive_parent.is_none() {
                match fs::create_dir(&retained) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(&retained)?.is_dir() => {}
                    Err(error) => return Err(error),
                }
                #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
                validate_initialization_path(&retained)?;
                let archive = open_metadata_parent(&retained)?;
                metadata_directory_identity(&archive)?;
                *archive_parent = Some(archive);
            }
            let archive = retained.join(&name);
            let archive_handle = archive_parent.as_ref().unwrap();
            verify_legacy_metadata(&original_parent, &source, &metadata)?;
            move_legacy_metadata(&original_parent, &source, archive_handle, &archive)?;
            moved.push(LegacyMetadataMove {
                original: source, archive, original_parent: original_identity, metadata,
            });
            moved.last().unwrap().verify_archived_metadata(archive_handle)?;
            #[cfg(unix)]
            original_parent.sync_all()?;
        }
        #[cfg(unix)]
        if let Some(archive_parent) = archive_parent {
            archive_parent.sync_all()?;
            File::open(repository.path())?.sync_all()?;
        }
    }
    Ok(())
}

struct SnapshotBackup(Option<tempfile::TempPath>);

impl SnapshotBackup {
    fn capture(root: &Path, path: &Path) -> Result<Self> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => {
                let backup = tempfile::NamedTempFile::new_in(root)?.into_temp_path();
                fs::remove_file(&backup)?;
                if fs::hard_link(path, &backup).is_err() {
                    fs::copy(path, &backup)?;
                }
                Ok(Self(Some(backup)))
            }
            Ok(_) => Err(SyncError::SnapshotPathNotRegular),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self(None)),
            Err(error) => Err(error.into()),
        }
    }

    fn restore(self, path: &Path) -> Result<()> {
        match self.0 {
            Some(backup) => {
                if let Err(error) = backup.persist(path) {
                    let backup = error.path;
                    let restore_result = (|| -> Result<()> {
                        let parent = path.parent().ok_or_else(|| {
                            std::io::Error::new(std::io::ErrorKind::InvalidInput, "snapshot has no parent directory")
                        })?;
                        let staged = tempfile::NamedTempFile::new_in(parent)?;
                        fs::copy(&backup, staged.path())?;
                        staged.as_file().sync_all()?;
                        staged.persist(path).map_err(|error| error.error)?;
                        Ok(())
                    })();
                    if let Err(restore_error) = restore_result {
                        return Err(SnapshotBackup(Some(backup)).preserve_error(&format!(
                            "working file restore error: {}; fallback restore error: {restore_error}", error.error
                        )));
                    }
                }
            }
            None => match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            },
        }
        Ok(())
    }

    fn preserve_error(self, reason: &str) -> SyncError {
        match self.0 {
            Some(mut backup) => {
                let path = backup.to_path_buf();
                backup.disable_cleanup(true);
                SyncError::SnapshotRollback(format!(
                    "{reason}; 原工作快照保存在 {}", path.display()
                ))
            }
            None => SyncError::SnapshotRollback(reason.to_owned()),
        }
    }
}

struct FetchNamespaceCleanup<'repo> {
    repository: &'repo Repository,
    namespace: String,
}

impl<'repo> FetchNamespaceCleanup<'repo> {
    fn new(repository: &'repo Repository, namespace: String) -> Self {
        Self {
            repository,
            namespace,
        }
    }
}

impl Drop for FetchNamespaceCleanup<'_> {
    fn drop(&mut self) {
        let Ok(references) = self
            .repository
            .references_glob(&format!("{}/*", self.namespace))
        else {
            return;
        };
        for mut reference in references.flatten() {
            let _ = reference.delete();
        }
    }
}

/// A small embedded-libgit2 repository for local backups and remote sync.
/// Call network methods only after the user has enabled network sync.
pub struct BackupRepository {
    repo: Repository,
    root: PathBuf,
    device_id: String,
    credential_provider: Arc<dyn CredentialProvider>,
    git_authenticator: Arc<dyn GitAuthenticator>,
    operation_lock: Arc<Mutex<()>>,
}

impl BackupRepository {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with_adapters(
            path,
            default_credential_provider(),
            default_git_authenticator(),
        )
    }

    pub fn open_with_adapters(
        path: impl AsRef<Path>,
        credential_provider: Arc<dyn CredentialProvider>,
        git_authenticator: Arc<dyn GitAuthenticator>,
    ) -> Result<Self> {
        let root = path.as_ref().to_path_buf();
        let mut directories = fs::DirBuilder::new();
        directories.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directories.mode(0o700);
        }
        directories.create(&root)?;
        let root = fs::canonicalize(root)?;
        // 首次打开及设备标识创建需要串行，但查看历史不能等待联网同步结束。
        let initialization_lock = repository_lock(&root, &REPOSITORY_INITIALIZATION_LOCKS);
        let initialization = initialization_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let git_path = root.join(".git");
        if !git_path.exists() {
            if !repository_directory_available(&root)? && !git_path.exists() {
                return Err(SyncError::RepositoryNotDedicated);
            }
            if !git_path.exists() {
                #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
                validate_initialization_path(&root)?;
                let staging = tempfile::Builder::new()
                    .prefix(INITIALIZATION_PREFIX)
                    .rand_bytes(16)
                    .tempdir_in(&root)?;
                // Preserve stages on unsupported platforms where the parent
                // directory has not been checked against replacement.
                let staging = staging.keep();
                #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
                let _cleanup = InitializationCleanup(staging.clone());
                let metadata = staging.join(".git");
                fs::create_dir(&metadata)?;
                fs::create_dir(metadata.join(INITIALIZATION_MARKER))?;
                let source = staged_repository_path(&staging);
                let mut options = git2::RepositoryInitOptions::new();
                options.bare(true).no_reinit(true).initial_head("main");
                let staged_repo = Repository::init_opts(&source, &options)?;
                staged_repo.config()?.set_bool("core.bare", false)?;
                OpenOptions::new().write(true).open(source.join("config"))?.sync_all()?;
                for (name, contents) in [
                    ("wowtype-device-id", Uuid::new_v4().to_string()),
                    (
                        "wowtype-sync-owned",
                        "WowType managed backup repository\n".to_owned(),
                    ),
                ] {
                    let mut file = File::create(staged_repo.path().join(name))?;
                    file.write_all(contents.as_bytes())?;
                    file.sync_all()?;
                }
                drop(staged_repo);
                // Persist the identity entries before publishing their directory.
                #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
                {
                    File::open(&source)?.sync_all()?;
                    File::open(&metadata)?.sync_all()?;
                    File::open(&staging)?.sync_all()?;
                }
                if !repository_directory_available(&root)? && !git_path.exists() {
                    return Err(SyncError::RepositoryNotDedicated);
                }
                if let Err(error) = publish_repository(&source, &git_path) {
                    if !git_path.exists() {
                        return Err(error.into());
                    }
                    // 另一个进程已先发布，仅在父目录经过验证的平台清理暂存目录。
                } else {
                    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
                    remove_empty_initialization_stage(&staging);
                }
            }
        }
        let repo = Repository::open(&root).map_err(|_| SyncError::RepositoryNotDedicated)?;
        let marker = repo.path().join("wowtype-sync-owned");
        if !marker.is_file() {
            return Err(SyncError::RepositoryNotDedicated);
        }
        // Also sync on opening an existing repository: another initializer may
        // have published it but failed before syncing the destination directory.
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        File::open(&root)?.sync_all()?;
        let device_file = repo.path().join("wowtype-device-id");
        let device_id = match fs::read_to_string(&device_file) {
            Ok(id) => id.trim().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let id = Uuid::new_v4().to_string();
                let mut temporary = tempfile::NamedTempFile::new_in(repo.path())?;
                temporary.write_all(id.as_bytes())?;
                temporary.as_file().sync_all()?;
                match temporary.persist_noclobber(&device_file) {
                    Ok(_) => id,
                    Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        fs::read_to_string(&device_file)?.trim().to_owned()
                    }
                    Err(error) => return Err(error.error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        };
        // This covers both a newly published ID and a concurrent publisher
        // whose directory sync has not yet completed.
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        File::open(repo.path())?.sync_all()?;
        if device_id.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "backup repository device ID is empty",
            )
            .into());
        }
        if let Err(error) = migrate_initialization_exclude(&repo) {
            // 无法写入旧迁移文件时，保留规则并允许用户读取已有备份。下次打开会再尝试。
            if error.kind() != std::io::ErrorKind::PermissionDenied {
                return Err(error.into());
            }
        }
        drop(initialization);
        let operation_lock = repository_lock(&root, &REPOSITORY_OPERATION_LOCKS);
        Ok(Self {
            repo,
            root,
            device_id,
            credential_provider,
            git_authenticator,
            operation_lock,
        })
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn add_remote(&self, name: &str, url: &str, private_remote_confirmed: bool) -> Result<()> {
        if !private_remote_confirmed {
            return Err(SyncError::PrivateRemoteNotConfirmed);
        }
        if !git2::Remote::is_valid_name(name) {
            return Err(SyncError::Git(git2::Error::from_str("invalid remote name")));
        }
        validate_remote_url(url)?;
        if let Ok(remote) = self.repo.find_remote(name) {
            if remote.url() != Some(url) {
                let mut config = self.repo.config()?;
                match config.remove(&format!("remote.{name}.wowtypeUsername")) {
                    Ok(()) => {}
                    Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            self.repo.remote_set_url(name, url)?;
        } else {
            self.repo.remote(name, url)?;
        }
        Ok(())
    }

    /// 设置服务商提供的非秘密 Git 用户名；令牌必须另存于凭据提供器。
    pub fn set_remote_username(&self, name: &str, username: &str) -> Result<()> {
        self.repo.find_remote(name)?;
        if username.is_empty() || username.len() > 255 || username.chars().any(char::is_control) {
            return Err(SyncError::Git(git2::Error::from_str(
                "invalid Git username",
            )));
        }
        self.repo
            .config()?
            .set_str(&format!("remote.{name}.wowtypeUsername"), username)?;
        Ok(())
    }

    pub fn remove_remote(&self, name: &str) -> Result<()> {
        if self.repo.find_remote(name).is_ok() {
            let entry = self.credential_entry(name)?;
            self.credential_provider.delete(&entry)?;
            self.repo.remote_delete(name)?;
        }
        Ok(())
    }

    pub fn save_secret(&self, remote_name: &str, secret: &str) -> Result<()> {
        self.credential_provider
            .set(&self.credential_entry(remote_name)?, secret)
    }

    pub fn copy_secret(&self, from_entry: &str, to_entry: &str) -> Result<()> {
        let secret = self.credential_provider.get(from_entry)?;
        self.credential_provider
            .set(&self.credential_entry(to_entry)?, &secret)
    }

    fn credential_entry(&self, remote_name: &str) -> Result<String> {
        let remote = self.repo.find_remote(remote_name)?;
        let url = remote
            .url()
            .ok_or_else(|| git2::Error::from_str("remote URL is not valid UTF-8"))?;
        let mut hash = Sha256::new();
        for part in [&self.device_id, remote_name, url] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        Ok(format!("git-{:x}", hash.finalize()))
    }

    pub fn snapshot(&self, document: SyncDocument, message: &str) -> Result<git2::Oid> {
        let _operation = self
            .operation_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.snapshot_locked(document, message, None).map(|(_, oid)| oid)
    }

    fn snapshot_locked(
        &self,
        mut document: SyncDocument,
        message: &str,
        expected_head: Option<(&str, Option<git2::Oid>)>,
    ) -> Result<(String, git2::Oid)> {
        document.format_version = FORMAT_VERSION;
        document.validate()?;
        let bytes = serde_json::to_vec_pretty(&document)?;
        let snapshot_path = self.root.join(SNAPSHOT_PATH);
        let (head_target, local_head) = self.current_head()?;
        if let Some((expected_target, expected_oid)) = expected_head {
            if head_target != expected_target || local_head != expected_oid {
                return Err(SyncError::ConcurrentRestoreChange);
            }
        }
        let oid = self.snapshot_with_parent(document, message, local_head, None)?;
        let commit = self.repo.find_commit(oid)?;
        let blob_id = commit.tree()?.get_path(Path::new(SNAPSHOT_PATH))?.id();
        let mut staged_snapshot = tempfile::NamedTempFile::new_in(&self.root)?;
        staged_snapshot.write_all(&bytes)?;
        staged_snapshot.as_file().sync_all()?;
        #[cfg(test)]
        SNAPSHOT_PREPARED_TEST_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let _head_lock = if head_target == "HEAD" {
            None
        } else {
            Some(HeadLock::acquire(&self.repo)?)
        };
        // Hold the active reference as well as symbolic HEAD until the file
        // and index are ready, so another Git writer cannot advance the branch.
        let mut transaction = self.repo.transaction()?;
        transaction.lock_ref(&head_target)?;
        if !self.head_is(&head_target, local_head)? {
            return Err(SyncError::ConcurrentHeadChange);
        }
        if let Some((expected_target, expected_oid)) = expected_head {
            if head_target != expected_target || local_head != expected_oid {
                return Err(SyncError::ConcurrentRestoreChange);
            }
        }
        #[cfg(test)]
        SNAPSHOT_TEST_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        // Capture rollback state only after the active branch is protected and
        // verified, so the file and index snapshots belong to the same branch.
        let previous_file = SnapshotBackup::capture(self.repo.path(), &snapshot_path)?;
        staged_snapshot
            .persist(&snapshot_path)
            .map_err(|error| error.error)?;

        let entry = IndexEntry {
            ctime: IndexTime::new(0, 0),
            mtime: IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: blob_id,
            flags: 0,
            flags_extended: 0,
            path: SNAPSHOT_PATH.as_bytes().to_vec(),
        };
        let previous_index_entry = match self.update_snapshot_index(Some(&entry)) {
            Ok(previous) => previous,
            Err(error) => {
                if let Err(rollback_error) = previous_file.restore(&snapshot_path) {
                    return Err(SyncError::SnapshotRollback(format!(
                        "index update error: {error}; working file rollback error: {rollback_error}"
                    )));
                }
                return Err(error);
            }
        };
        #[cfg(test)]
        let force_failure = ROLLBACK_TEST_HOOK.with(|hook| hook.borrow().is_some())
            || ROLLBACK_BEFORE_LOCK_TEST_HOOK.with(|hook| hook.borrow().is_some());
        #[cfg(test)]
        let publish_result = if force_failure {
            drop(transaction);
            Err(git2::Error::from_str("injected publication failure").into())
        } else {
            self.advance_snapshot_head(&head_target, local_head, oid, transaction)
        };
        #[cfg(not(test))]
        let publish_result = self.advance_snapshot_head(&head_target, local_head, oid, transaction);
        if let Err(error) = publish_result {
            #[cfg(test)]
            ROLLBACK_BEFORE_LOCK_TEST_HOOK.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook();
                }
            });
            // Publication releases the reference lock even on failure. Hold it
            // again while checking and restoring the associated worktree state.
            let mut attempts = 0;
            let _rollback_transaction = loop {
                let mut transaction = match self.repo.transaction() {
                    Ok(transaction) => transaction,
                    Err(transaction_error) => return Err(previous_file.preserve_error(&format!(
                        "publication error: {error}; rollback transaction error: {transaction_error}"
                    ))),
                };
                match transaction.lock_ref(&head_target) {
                    Ok(()) => break transaction,
                    Err(lock_error) if lock_error.code() == git2::ErrorCode::Locked && attempts < 20 => {
                        drop(transaction);
                        attempts += 1;
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(lock_error) => return Err(previous_file.preserve_error(&format!(
                        "publication error: {error}; rollback reference lock error: {lock_error}"
                    ))),
                }
            };
            #[cfg(test)]
            ROLLBACK_TEST_HOOK.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook();
                }
            });
            match self.head_is(&head_target, local_head) {
                Ok(true) => {}
                Ok(false) => return Err(previous_file.preserve_error(&format!(
                    "publication error: {error}; HEAD changed before rollback"
                ))),
                Err(check_error) => return Err(previous_file.preserve_error(&format!(
                    "publication error: {error}; rollback HEAD check error: {check_error}"
                ))),
            }
            if let Err(rollback_error) =
                self.rollback_snapshot(&snapshot_path, previous_file, previous_index_entry)
            {
                return Err(SyncError::SnapshotRollback(format!(
                    "publication error: {error}; rollback error: {rollback_error}"
                )));
            }
            return Err(error);
        }
        Ok((head_target, oid))
    }

    fn update_snapshot_index(&self, entry: Option<&IndexEntry>) -> Result<Option<IndexEntry>> {
        let index_path = self
            .repo
            .index()?
            .path()
            .ok_or_else(|| git2::Error::from_str("Git index has no on-disk path"))?
            .to_path_buf();
        let _lock = RepositoryFileLock::acquire(index_path.with_file_name("index.lock"))?;
        let parent = index_path
            .parent()
            .ok_or_else(|| git2::Error::from_str("Git index has no parent directory"))?;
        let temporary_path = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
        if index_path.exists() {
            fs::remove_file(&temporary_path)?;
            if fs::hard_link(&index_path, &temporary_path).is_err() {
                // Some filesystems do not support hard links. Keep the update
                // portable while avoiding a full index copy on normal local
                // filesystems.
                fs::copy(&index_path, &temporary_path)?;
            }
        } else {
            // Ask libgit2 to create a valid empty index for the repository's
            // object format rather than hand-writing an index header.
            let temporary_repository = tempfile::tempdir_in(parent)?;
            let repository = Repository::init(temporary_repository.path())?;
            repository.index()?.write()?;
            fs::copy(repository.path().join("index"), &temporary_path)?;
        }

        let mut index = Index::open(&temporary_path)?;
        let previous = index
            .get_path(Path::new(SNAPSHOT_PATH), 0)
            .map(|entry| copy_index_entry(&entry));
        match entry {
            Some(entry) => index.add(entry)?,
            None if previous.is_some() => index.remove_path(Path::new(SNAPSHOT_PATH))?,
            None => {}
        }
        index.write()?;
        drop(index);
        temporary_path
            .persist(&index_path)
            .map_err(|error| error.error)?;
        // Refresh libgit2's repository-owned index view after replacing the
        // on-disk index; later operations on this repository reuse that view.
        self.repo.index()?.read(true)?;
        Ok(previous)
    }

    fn advance_snapshot_head(
        &self,
        target: &str,
        expected: Option<git2::Oid>,
        oid: git2::Oid,
        mut transaction: git2::Transaction<'_>,
    ) -> Result<()> {
        if !self.head_is(target, expected)? {
            return Err(SyncError::ConcurrentHeadChange);
        }
        let signature = signature()?;
        transaction.set_target(target, oid, Some(&signature), "Synchronize WowType backup")?;
        Ok(transaction.commit()?)
    }

    fn rollback_snapshot(
        &self,
        path: &Path,
        previous_file: SnapshotBackup,
        previous_index_entry: Option<IndexEntry>,
    ) -> Result<()> {
        previous_file.restore(path)?;
        self.update_snapshot_index(previous_index_entry.as_ref())?;
        Ok(())
    }

    pub fn latest(&self) -> Result<Option<SyncDocument>> {
        let (_, 当前快照提交) = self.current_head()?;
        self.latest_at(当前快照提交)
    }

    fn latest_at(&self, head: Option<git2::Oid>) -> Result<Option<SyncDocument>> {
        let Some(head) = head else {
            return Ok(None);
        };
        let commit = self.repo.find_commit(head)?;
        let tree = commit.tree()?;
        let Ok(entry) = tree.get_path(Path::new(SNAPSHOT_PATH)) else {
            return Ok(None);
        };
        let blob = self.repo.find_blob(entry.id())?;
        let document: SyncDocument = serde_json::from_slice(blob.content())?;
        document.validate()?;
        Ok(Some(document))
    }

    pub fn history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let (_, Some(head)) = self.current_head()? else {
            return Ok(Vec::new());
        };
        let mut walk = self.repo.revwalk()?;
        walk.push(head)?;
        walk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)?;
        let mut entries = Vec::new();
        for oid in walk.take(limit) {
            let commit = self.repo.find_commit(oid?)?;
            entries.push(HistoryEntry {
                id: commit.id().to_string(),
                message: commit.message().unwrap_or_default().to_owned(),
                timestamp_seconds: commit.time().seconds(),
            });
        }
        Ok(entries)
    }

    /// Reconnect a missing branch to the newest valid snapshot in its existing
    /// reflog. This leaves the worktree and staged files untouched. If a lock
    /// remains after an interruption, close all writers before moving it aside.
    pub fn recover_snapshot_reference(&self) -> Result<git2::Oid> {
        let _操作锁 = self
            .operation_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _当前分支锁 = HeadLock::acquire(&self.repo).map_err(|错误| match 错误 {
            SyncError::ConcurrentHeadChange => {
                SyncError::SnapshotRecoveryLocked(self.repo.path().join("HEAD.lock"))
            }
            其他错误 => 其他错误,
        })?;
        let 当前引用 = self.repo.find_reference("HEAD")?;
        let 分支 = 当前引用
            .symbolic_target()
            .filter(|目标| 目标.starts_with("refs/heads/"))
            .ok_or(SyncError::MissingSnapshotReference)?;
        let mut 事务 = self.repo.transaction()?;
        事务.lock_ref(分支).map_err(|错误| {
            if 错误.code() == git2::ErrorCode::Locked {
                SyncError::SnapshotRecoveryLocked(self.repo.path().join(format!("{分支}.lock")))
            } else {
                错误.into()
            }
        })?;
        match self.current_head() {
            Err(SyncError::MissingSnapshotReference) => {}
            Err(错误) => return Err(错误),
            Ok(_) => return Err(git2::Error::from_str("No missing backup reference to recover").into()),
        }
        let 引用日志 = self.repo.reflog(分支)?;
        for 条目 in 引用日志.iter() {
            let 快照提交 = 条目.id_new();
            match self.latest_at(Some(快照提交)) {
                Ok(Some(_)) => {
                    事务.set_target(
                        分支,
                        快照提交,
                        Some(&signature()?),
                        "Recover WowType backup reference",
                    )?;
                    事务.commit()?;
                    return Ok(快照提交);
                }
                Ok(None) | Err(SyncError::Json(_) | SyncError::UnrelatedHistory(_)) => {}
                Err(SyncError::Git(错误)) if 错误.code() == git2::ErrorCode::NotFound => {}
                Err(错误) => return Err(错误),
            }
        }
        Err(SyncError::MissingSnapshotReference)
    }

    pub fn restore(&self, commit_id: &str, current: SyncDocument) -> Result<git2::Oid> {
        let (initial_target, initial_head) = {
            let _operation = self
                .operation_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.current_head()?
        };
        #[cfg(test)]
        RESTORE_PREPARE_TEST_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let oid = git2::Oid::from_str(commit_id)?;
        let commit = self.repo.find_commit(oid)?;
        let tree = commit.tree()?;
        let entry = tree
            .get_path(Path::new(SNAPSHOT_PATH))
            .map_err(|_| SyncError::UnrelatedHistory("backup has no WowType snapshot".into()))?;
        let restored =
            serde_json::from_slice::<SyncDocument>(self.repo.find_blob(entry.id())?.content())?;
        restored.validate()?;
        let max_revision = current
            .settings
            .values()
            .chain(restored.settings.values())
            .map(|entry| entry.changed_at_ms)
            .chain(
                current
                    .words
                    .values()
                    .chain(restored.words.values())
                    .map(|entry| entry.changed_at_ms),
            )
            .max()
            .unwrap_or_default();
        let revision = max_revision
            .checked_add(1)
            .ok_or_else(|| SyncError::UnrelatedHistory("sync revision exhausted".into()))?
            .max(now_ms()?);
        let words = restored.active_words();
        let settings = restored
            .settings
            .into_iter()
            .filter(|(_, entry)| !entry.deleted)
            .map(|(key, entry)| (key, entry.value))
            .collect();
        let next = current.reconcile_local(settings, &words, &self.device_id, revision)?;
        let _operation = self
            .operation_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Save a rollback point before restoring anything.
        let (head_target, before_restore) = self
            .snapshot_locked(current, "Before restoring backup", Some((&initial_target, initial_head)))
            .map_err(|error| match error {
                SyncError::ConcurrentHeadChange => SyncError::ConcurrentRestoreChange,
                other => other,
            })?;
        #[cfg(test)]
        RESTORE_TEST_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        self.snapshot_locked(next, "Restore backup", Some((&head_target, Some(before_restore))))
            .map(|(_, oid)| oid)
            .map_err(|error| match error {
                SyncError::ConcurrentHeadChange => SyncError::ConcurrentRestoreChange,
                other => other,
            })
    }

    /// Fetch, merge settings and words, and push a backup. The caller supplies
    /// permission to use the network for this operation.
    pub fn synchronize(
        &self,
        remote_name: &str,
        network_sync_enabled: bool,
    ) -> Result<Option<git2::Oid>> {
        if !network_sync_enabled {
            return Err(SyncError::NetworkSyncDisabled);
        }
        let mut remote = self.repo.find_remote(remote_name)?;
        let expected_url = remote
            .url()
            .ok_or_else(|| git2::Error::from_str("remote URL is not valid UTF-8"))?
            .to_owned();
        validate_remote_url(&expected_url)?;
        let credential_entry = self.credential_entry(remote_name)?;
        let git_username = self
            .repo
            .config()?
            .get_string(&format!("remote.{remote_name}.wowtypeUsername"))
            .ok();
        let connection = remote.connect_auth(
            Direction::Fetch,
            Some(self.remote_callbacks(
                remote_name,
                &credential_entry,
                &expected_url,
                git_username.as_deref(),
            )),
            None,
        )?;
        let default_branch = connection
            .default_branch()
            .ok()
            .and_then(|name| std::str::from_utf8(name.as_ref()).ok().map(str::to_owned))
            .and_then(|name| name.strip_prefix("refs/heads/").map(str::to_owned));
        drop(connection);
        let fetch_namespace = format!("refs/remotes/wowtype-sync/{}", Uuid::new_v4());
        let _fetch_cleanup = FetchNamespaceCleanup::new(&self.repo, fetch_namespace.clone());
        let mut fetch = FetchOptions::new();
        fetch.remote_callbacks(self.remote_callbacks(
            remote_name,
            &credential_entry,
            &expected_url,
            git_username.as_deref(),
        ));
        remote.fetch(
            &[&format!("+refs/heads/*:{fetch_namespace}/*")],
            Some(&mut fetch),
            None,
        )?;

        let fetched_refs = self
            .repo
            .references_glob(&format!("{fetch_namespace}/*"))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let fetched_branches = fetched_refs
            .iter()
            .filter_map(|reference| reference.name())
            .filter_map(|name| {
                name.strip_prefix(&format!("{fetch_namespace}/"))
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>();
        let branch = match default_branch.filter(|branch| fetched_branches.contains(branch)) {
            Some(branch) => branch,
            None if fetched_branches.is_empty() => "main".into(),
            None => {
                return Err(SyncError::UnrelatedHistory(
                    "remote default branch could not be determined".into(),
                ))
            }
        };
        let remote_has_branch = fetched_branches.contains(&branch);

        let operation = self
            .operation_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (head_target, local_head) = self.current_head()?;
        let head_lock = if head_target == "HEAD" {
            None
        } else {
            Some(HeadLock::acquire(&self.repo)?)
        };
        if !self.head_is(&head_target, local_head)? {
            return Err(SyncError::ConcurrentHeadChange);
        }
        let local = self
            .latest_at(local_head)?
            .unwrap_or_else(SyncDocument::empty);
        let remote_ref = format!("{fetch_namespace}/{branch}");
        let remote_commit = if remote_has_branch {
            let reference = self.repo.find_reference(&remote_ref)?;
            let oid = reference
                .target()
                .ok_or_else(|| SyncError::UnrelatedHistory("remote branch has no commit".into()))?;
            Some(self.repo.find_commit(oid)?)
        } else {
            None
        };
        let incoming = if let Some(commit) = remote_commit.as_ref() {
            let tree = commit.tree()?;
            let entry = tree.get_path(Path::new(SNAPSHOT_PATH)).map_err(|_| {
                SyncError::UnrelatedHistory("remote branch has no WowType snapshot".into())
            })?;
            serde_json::from_slice::<SyncDocument>(self.repo.find_blob(entry.id())?.content())?
        } else {
            SyncDocument::empty()
        };
        let merged = local.merge(&incoming)?;
        if !self.head_is(&head_target, local_head)? {
            return Err(SyncError::ConcurrentHeadChange);
        }
        if let Some(commit) = remote_commit.as_ref() {
            if merged == local && local_head == Some(commit.id()) {
                if !self.head_is(&head_target, local_head)? {
                    return Err(SyncError::ConcurrentHeadChange);
                }
                let _checkout_lock = if head_target == "HEAD" {
                    Some(HeadLock::acquire(&self.repo)?)
                } else {
                    None
                };
                let mut branch_lock = self.repo.transaction()?;
                if head_target != "HEAD" {
                    branch_lock.lock_ref(&head_target)?;
                }
                if !self.head_is(&head_target, local_head)? {
                    return Err(SyncError::ConcurrentHeadChange);
                }
                self.checkout_snapshot(commit.id())?;
                if !self.head_is(&head_target, local_head)? {
                    return Err(SyncError::ConcurrentHeadChange);
                }
                return Ok(Some(commit.id()));
            }
        }
        let oid = self.snapshot_with_parent(
            merged,
            "Synchronize WowType backup",
            local_head,
            remote_commit.as_ref().map(|commit| commit.id()),
        )?;
        drop(operation);
        drop(head_lock);

        let mut push = PushOptions::new();
        push.remote_callbacks(self.remote_callbacks(
            remote_name,
            &credential_entry,
            &expected_url,
            git_username.as_deref(),
        ));
        let push_ref = format!("refs/wowtype-sync/push/{}", Uuid::new_v4());
        self.repo
            .reference(&push_ref, oid, true, "Temporary WowType sync push")?;
        let push_result = remote.push(
            &[format!("{push_ref}:refs/heads/{branch}")],
            Some(&mut push),
        );
        let cleanup_result = self
            .repo
            .find_reference(&push_ref)
            .and_then(|mut reference| reference.delete());
        push_result?;
        // The remote already accepted the candidate. A stale temporary ref is
        // harmless; do not report sync failure before publishing the accepted
        // snapshot locally just because ref cleanup failed.
        let _ = cleanup_result;
        let _operation = self
            .operation_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut head_lock = if head_target == "HEAD" {
            None
        } else {
            Some(HeadLock::acquire(&self.repo)?)
        };
        if !self.head_is(&head_target, local_head)? {
            return Err(SyncError::ConcurrentHeadChange);
        }
        self.advance_head_if_unchanged(&head_target, local_head, oid, head_lock.as_mut())?;
        self.checkout_published_snapshot(&head_target, oid, head_lock)?;
        Ok(Some(oid))
    }

    fn checkout_published_snapshot(
        &self,
        head_target: &str,
        expected: git2::Oid,
        head_lock: Option<HeadLock>,
    ) -> Result<()> {
        self.checkout_published_snapshot_with_lock(
            head_target,
            expected,
            head_lock,
            HeadLock::acquire,
        )
    }

    fn checkout_published_snapshot_with_lock(
        &self,
        head_target: &str,
        expected: git2::Oid,
        head_lock: Option<HeadLock>,
        acquire_head_lock: impl FnOnce(&Repository) -> Result<HeadLock>,
    ) -> Result<()> {
        if let Some(_head_lock) = head_lock {
            let mut branch_lock = self.repo.transaction()
                .map_err(|error| SyncError::LocalCheckoutUnavailable(error.to_string()))?;
            if head_target != "HEAD" {
                branch_lock.lock_ref(head_target)
                    .map_err(|error| SyncError::LocalCheckoutUnavailable(error.to_string()))?;
            }
            if !self.head_is(head_target, Some(expected))? {
                return Err(SyncError::LocalRefAdvancedNotCheckedOut);
            }
            self.checkout_snapshot(expected)?;
            if !self.head_is(head_target, Some(expected))? {
                return Err(SyncError::LocalRefAdvancedNotCheckedOut);
            }
            return Ok(());
        }

        // Detached HEAD is published through a ref transaction; reacquire its
        // lock only after that transaction has committed.
        self.checkout_snapshot_if_head_unchanged_with_lock(
            head_target,
            expected,
            acquire_head_lock,
        )
    }

    fn checkout_snapshot_if_head_unchanged_with_lock(
        &self,
        head_target: &str,
        expected: git2::Oid,
        acquire_head_lock: impl FnOnce(&Repository) -> Result<HeadLock>,
    ) -> Result<()> {
        // Reacquire HEAD.lock for both symbolic and detached HEADs. The lock
        // used to publish the ref has already been released, so verify the
        // published identity again while protecting the worktree checkout.
        let _head_lock = acquire_head_lock(&self.repo)?;
        if !self.head_is(head_target, Some(expected))? {
            return Err(SyncError::LocalRefAdvancedNotCheckedOut);
        }
        self.checkout_snapshot(expected)?;
        if !self.head_is(head_target, Some(expected))? {
            return Err(SyncError::LocalRefAdvancedNotCheckedOut);
        }
        Ok(())
    }

    fn head_is(&self, target: &str, expected: Option<git2::Oid>) -> Result<bool> {
        let (current_target, current_oid) = self.current_head()?;
        Ok(current_target == target && current_oid == expected)
    }

    fn current_head(&self) -> Result<(String, Option<git2::Oid>)> {
        let head = self.repo.find_reference("HEAD")?;
        let target = head.symbolic_target().unwrap_or("HEAD").to_owned();
        let oid = match self.repo.head() {
            Ok(reference) => reference.target(),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
                // libgit2 的 reflog 读取会创建缺失的日志。这里只核对现有证据，
                // 让历史查询保持只读，也允许已显式创建空日志的分支保存首个快照。
                let 日志路径 = self.repo.path().join("logs").join(&target);
                match fs::metadata(日志路径) {
                    Ok(日志) if 日志.is_file() && 日志.len() == 0 => None,
                    Err(读取错误) if 读取错误.kind() == std::io::ErrorKind::NotFound => None,
                    Ok(_) => return Err(SyncError::MissingSnapshotReference),
                    Err(读取错误) => return Err(读取错误.into()),
                }
            }
            Err(error) => return Err(error.into()),
        };
        Ok((target, oid))
    }

    fn advance_head_if_unchanged(
        &self,
        target: &str,
        expected: Option<git2::Oid>,
        oid: git2::Oid,
        mut head_lock: Option<&mut HeadLock>,
    ) -> Result<()> {
        if target == "HEAD" {
            let mut transaction = self.repo.transaction()?;
            transaction.lock_ref("HEAD")?;
            if !self.head_is(target, expected)? {
                return Err(SyncError::ConcurrentHeadChange);
            }
            let signature = signature()?;
            transaction.set_target("HEAD", oid, Some(&signature), "Synchronize WowType backup")?;
            return Ok(transaction.commit()?);
        }
        let _head_lock = head_lock.take().ok_or(SyncError::ConcurrentHeadChange)?;
        match expected {
            Some(previous) => {
                self.repo.reference_matching(
                    target,
                    oid,
                    true,
                    previous,
                    "Synchronize WowType backup",
                )?;
            }
            None => {
                self.repo
                    .reference(target, oid, false, "Synchronize WowType backup")?;
            }
        }
        Ok(())
    }

    fn checkout_snapshot(&self, oid: git2::Oid) -> Result<()> {
        #[cfg(test)]
        CHECKOUT_TEST_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let commit = self.repo.find_commit(oid)?;
        let tree = commit.tree()?;
        self.repo.checkout_tree(
            tree.as_object(),
            Some(
                git2::build::CheckoutBuilder::new()
                    .force()
                    .path(SNAPSHOT_PATH),
            ),
        )?;
        Ok(())
    }

    fn snapshot_with_parent(
        &self,
        document: SyncDocument,
        message: &str,
        local_parent: Option<git2::Oid>,
        merge_parent: Option<git2::Oid>,
    ) -> Result<git2::Oid> {
        let mut document = document;
        document.format_version = FORMAT_VERSION;
        let local_parent = local_parent.and_then(|id| self.repo.find_commit(id).ok());
        let remote_parent = merge_parent.and_then(|id| self.repo.find_commit(id).ok());
        let mut parents: Vec<&git2::Commit<'_>> = local_parent.iter().collect();
        if let Some(remote_parent) = remote_parent.as_ref() {
            if !parents
                .iter()
                .any(|parent| parent.id() == remote_parent.id())
            {
                parents.push(remote_parent);
            }
        }
        let bytes = serde_json::to_vec_pretty(&document)?;
        let blob_id = self.repo.blob(&bytes)?;
        let base = local_parent
            .as_ref()
            .map(|commit| commit.tree())
            .transpose()?;
        let mut builder = self.repo.treebuilder(base.as_ref())?;
        builder.insert(SNAPSHOT_PATH, blob_id, 0o100644)?;
        let tree_id = builder.write()?;
        let tree = self.repo.find_tree(tree_id)?;
        let signature = signature()?;
        Ok(self
            .repo
            .commit(None, &signature, &signature, message, &tree, &parents)?)
    }

    fn remote_callbacks(
        &self,
        remote_name: &str,
        credential_entry: &str,
        expected_url: &str,
        git_username: Option<&str>,
    ) -> RemoteCallbacks<'static> {
        let remote_name = remote_name.to_owned();
        let expected_url = expected_url.to_owned();
        let git_username = git_username.map(str::to_owned);
        let credential_provider = ScopedCredentials {
            provider: Arc::clone(&self.credential_provider),
            remote_name: remote_name.clone(),
            entry: credential_entry.to_owned(),
        };
        let git_authenticator = Arc::clone(&self.git_authenticator);
        let mut callbacks = RemoteCallbacks::new();
        callbacks.credentials(move |url, username, allowed| {
            if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT)
                && !same_https_target(&expected_url, url)
            {
                return Err(git2::Error::from_str(
                    "Refusing credentials for a different Git remote.",
                ));
            }
            if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT)
                && url.to_ascii_lowercase().starts_with("http://")
            {
                return Err(git2::Error::from_str("Refusing credentials over HTTP."));
            }
            git_authenticator.credential(
                &remote_name,
                url,
                authentication_username(url, git_username.as_deref(), username),
                allowed,
                &credential_provider,
            )
        });
        callbacks.push_update_reference(|_, status| match status {
            Some(_) => Err(git2::Error::from_str("remote rejected the push")),
            None => Ok(()),
        });
        callbacks
    }
}

fn authentication_username<'a>(
    url: &str,
    configured: Option<&'a str>,
    supplied: Option<&'a str>,
) -> Option<&'a str> {
    if url.to_ascii_lowercase().starts_with("https://") {
        configured.or(supplied)
    } else {
        supplied
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub message: String,
    pub timestamp_seconds: i64,
}

fn signature() -> Result<Signature<'static>> {
    Ok(Signature::now("WowType", "backup@wowtype.invalid")?)
}

fn copy_index_entry(entry: &IndexEntry) -> IndexEntry {
    IndexEntry {
        ctime: entry.ctime,
        mtime: entry.mtime,
        dev: entry.dev,
        ino: entry.ino,
        mode: entry.mode,
        uid: entry.uid,
        gid: entry.gid,
        file_size: entry.file_size,
        id: entry.id,
        flags: entry.flags,
        flags_extended: entry.flags_extended,
        path: entry.path.clone(),
    }
}

fn validate_remote_url(url: &str) -> Result<()> {
    if let Some((scheme, rest)) = url.split_once("://") {
        let authority = rest.split('/').next().unwrap_or_default();
        if let Some((userinfo, _)) = authority.rsplit_once('@') {
            if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
                || userinfo.contains(':')
                || authority.matches('@').count() > 1
            {
                return Err(SyncError::CredentialsInUrl);
            }
        }
        if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
            let parsed = reqwest::Url::parse(url)
                .map_err(|_| git2::Error::from_str("invalid HTTP remote URL"))?;
            if parsed.fragment().is_some() {
                return Err(SyncError::RemoteUrlFragment);
            }
            if parsed.query_pairs().any(|(name, _)| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "token"
                        | "access_token"
                        | "password"
                        | "auth"
                        | "authorization"
                        | "private_token"
                )
            }) {
                return Err(SyncError::CredentialsInUrl);
            }
        }
    }
    Ok(())
}

fn same_https_target(expected: &str, actual: &str) -> bool {
    match (reqwest::Url::parse(expected), reqwest::Url::parse(actual)) {
        (Ok(expected), Ok(actual)) => {
            expected.scheme() == "https" && actual.scheme() == "https" && expected == actual
        }
        _ => false,
    }
}

pub fn now_ms() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .map_err(|_| SyncError::Clock)
}

#[cfg(test)]
mod concurrent_open_tests {
    use super::*;

    #[test]
    fn 空仓库历史与最新快照一致() {
        let 临时目录 = tempfile::tempdir().unwrap();
        let 备份 = BackupRepository::open(临时目录.path().join("repo")).unwrap();
        assert!(备份.latest().unwrap().is_none());
        assert!(备份.history(10).unwrap().is_empty());
        assert!(!备份.repo.reference_has_log("refs/heads/main").unwrap());
        备份.repo.reference_ensure_log("refs/heads/main").unwrap();
        assert!(备份.history(10).unwrap().is_empty());

        let 快照 = 备份.snapshot(SyncDocument::empty(), "initial").unwrap();
        assert!(备份.latest().unwrap().is_some());
        assert_eq!(备份.history(10).unwrap()[0].id, 快照.to_string());
    }

    #[test]
    fn 损坏的引用不会被当作空仓库() {
        let 临时目录 = tempfile::tempdir().unwrap();
        let 备份 = BackupRepository::open(临时目录.path().join("repo")).unwrap();
        let 快照 = 备份.snapshot(SyncDocument::empty(), "initial").unwrap();
        let 引用路径 = 备份.repo.path().join("refs/heads/main");
        let 原引用 = fs::read(&引用路径).unwrap();
        fs::write(&引用路径, b"invalid object id\n").unwrap();
        assert!(备份.latest().is_err());
        assert!(备份.history(10).is_err());

        fs::write(&引用路径, 原引用).unwrap();
        assert_eq!(备份.history(10).unwrap()[0].id, 快照.to_string());
    }

    #[test]
    fn 丢失的引用不会覆盖已有备份() {
        let 临时目录 = tempfile::tempdir().unwrap();
        let 备份 = BackupRepository::open(临时目录.path().join("repo")).unwrap();
        备份
            .repo
            .config()
            .unwrap()
            .set_bool("core.logAllRefUpdates", true)
            .unwrap();
        let 快照 = 备份.snapshot(SyncDocument::empty(), "initial").unwrap();
        let 引用路径 = 备份.repo.path().join("refs/heads/main");
        let 快照路径 = 备份.root.join(SNAPSHOT_PATH);
        let 原快照 = fs::read(&快照路径).unwrap();
        fs::remove_file(&引用路径).unwrap();

        assert!(备份.history(10).is_err());
        assert!(备份.latest().is_err());
        assert!(备份.snapshot(SyncDocument::empty(), "next").is_err());
        assert!(!引用路径.exists());
        assert_eq!(fs::read(快照路径).unwrap(), 原快照);

        assert_eq!(备份.recover_snapshot_reference().unwrap(), 快照);
        assert_eq!(备份.history(10).unwrap()[0].id, 快照.to_string());
    }

    #[test]
    fn 首次发布在写入日志后中断仍可恢复并保存下一条() {
        let 临时目录 = tempfile::tempdir().unwrap();
        let 备份 = BackupRepository::open(临时目录.path().join("repo")).unwrap();
        let 首次快照 = 备份
            .snapshot_with_parent(SyncDocument::empty(), "initial", None, None)
            .unwrap();
        let mut 日志 = 备份.repo.reflog("refs/heads/main").unwrap();
        日志
            .append(首次快照, &signature().unwrap(), Some("Synchronize WowType backup"))
            .unwrap();
        日志.write().unwrap();
        assert!(!备份.root.join(SNAPSHOT_PATH).exists());
        assert!(matches!(备份.history(10), Err(SyncError::MissingSnapshotReference)));

        for 相对锁路径 in ["HEAD.lock", "refs/heads/main.lock"] {
            let 锁路径 = 备份.repo.path().join(相对锁路径);
            fs::write(&锁路径, b"interrupted writer").unwrap();
            assert!(matches!(
                备份.recover_snapshot_reference(),
                Err(SyncError::SnapshotRecoveryLocked(报告路径)) if 报告路径 == 锁路径
            ));
            assert_eq!(fs::read(&锁路径).unwrap(), b"interrupted writer");
            assert!(!备份.repo.path().join("refs/heads/main").exists());
            // 夹具无并行写入者，模拟用户将中断进程留下的锁移走。
            fs::rename(&锁路径, 临时目录.path().join(锁路径.file_name().unwrap())).unwrap();
        }
        assert_eq!(备份.recover_snapshot_reference().unwrap(), 首次快照);
        assert!(备份.recover_snapshot_reference().is_err());
        let 下一条 = 备份.snapshot(SyncDocument::empty(), "next").unwrap();
        let 提交 = 备份.repo.find_commit(下一条).unwrap();
        assert_eq!(提交.parent_id(0).unwrap(), 首次快照);
        assert_eq!(备份.history(10).unwrap().len(), 2);
    }

    #[test]
    fn 恢复跳过没有快照的较新提交并保留工作区和索引() {
        let 临时目录 = tempfile::tempdir().unwrap();
        let 备份 = BackupRepository::open(临时目录.path().join("repo")).unwrap();
        let 签名 = signature().unwrap();
        let 快照 = 备份.snapshot(SyncDocument::empty(), "initial").unwrap();
        let 上一个提交 = 备份.repo.find_commit(快照).unwrap();
        let 空树 = 备份.repo.treebuilder(None).unwrap().write().unwrap();
        let 空树 = 备份.repo.find_tree(空树).unwrap();
        备份.repo
            .commit(Some("HEAD"), &签名, &签名, "remove snapshot", &空树, &[&上一个提交])
            .unwrap();
        fs::remove_file(备份.repo.path().join("refs/heads/main")).unwrap();
        let 快照路径 = 备份.root.join(SNAPSHOT_PATH);
        let 索引路径 = 备份.repo.path().join("index");
        let 快照内容 = fs::read(&快照路径).unwrap();
        let 索引内容 = fs::read(&索引路径).unwrap();

        assert_eq!(备份.recover_snapshot_reference().unwrap(), 快照);
        assert_eq!(备份.history(10).unwrap()[0].id, 快照.to_string());
        assert_eq!(fs::read(快照路径).unwrap(), 快照内容);
        assert_eq!(fs::read(索引路径).unwrap(), 索引内容);
    }

    #[test]
    fn cross_process_reference_update_helper() {
        let Some(path) = std::env::var_os("WOWTYPE_TEST_LOCKED_REPOSITORY") else {
            return;
        };
        let repository = Repository::open(path).unwrap();
        let head = repository.head().unwrap();
        let target = head.name().unwrap();
        let oid = head.target().unwrap();
        assert!(repository.reference(target, oid, true, "concurrent update").is_err());
    }

    #[test]
    fn snapshot_holds_branch_reference_during_publication() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        SNAPSHOT_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "concurrent_open_tests::cross_process_reference_update_helper"])
                    .env("WOWTYPE_TEST_LOCKED_REPOSITORY", path)
                    .status()
                    .unwrap();
                assert!(status.success());
            }));
        });
        let result = backup.snapshot(SyncDocument::empty(), "protected snapshot").unwrap();
        assert_eq!(backup.repo.head().unwrap().target(), Some(result));
    }

    #[test]
    fn failed_publication_holds_branch_reference_during_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        let head = backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        let snapshot_path = path.join(SNAPSHOT_PATH);
        let previous = b"unsaved working snapshot";
        fs::write(&snapshot_path, previous).unwrap();
        ROLLBACK_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "concurrent_open_tests::cross_process_reference_update_helper"])
                    .env("WOWTYPE_TEST_LOCKED_REPOSITORY", path)
                    .status()
                    .unwrap();
                assert!(status.success());
            }));
        });
        assert!(backup.snapshot(SyncDocument::empty(), "failed").is_err());
        assert_eq!(backup.repo.head().unwrap().target(), Some(head));
        assert_eq!(fs::read(snapshot_path).unwrap(), previous);
        let index = backup.repo.index().unwrap();
        let entry = index.get_path(Path::new(SNAPSHOT_PATH), 0).unwrap();
        let tree = backup.repo.find_commit(head).unwrap().tree().unwrap();
        assert_eq!(entry.id, tree.get_path(Path::new(SNAPSHOT_PATH)).unwrap().id());
    }

    #[test]
    fn rollback_lock_contention_preserves_previous_working_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        let previous = b"unsaved working snapshot";
        fs::write(path.join(SNAPSHOT_PATH), previous).unwrap();
        let metadata_dir = backup.repo.path().to_path_buf();
        let before = fs::read_dir(&metadata_dir).unwrap()
            .map(|entry| entry.unwrap().path()).collect::<std::collections::HashSet<_>>();
        let reference_lock = backup.repo.path().join("refs/heads/main.lock");
        let external_lock = reference_lock.clone();
        ROLLBACK_BEFORE_LOCK_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || fs::write(external_lock, "locked").unwrap()));
        });
        let error = backup.snapshot(SyncDocument::empty(), "failed").unwrap_err();
        fs::remove_file(reference_lock).unwrap();
        let preserved = fs::read_dir(&metadata_dir).unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|entry| !before.contains(entry))
            .collect::<Vec<_>>();
        assert_eq!(preserved.len(), 1);
        assert_eq!(fs::read(&preserved[0]).unwrap(), previous);
        assert!(error.to_string().contains(&preserved[0].display().to_string()));
    }

    #[test]
    fn failed_working_file_restore_preserves_backup() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        fs::write(&original, b"previous snapshot").unwrap();
        let backup = SnapshotBackup::capture(dir.path(), &original).unwrap();
        let backup_path = backup.0.as_ref().unwrap().to_path_buf();
        let destination = dir.path().join("directory");
        fs::create_dir(&destination).unwrap();
        let error = backup.restore(&destination).unwrap_err();
        assert_eq!(fs::read(&backup_path).unwrap(), b"previous snapshot");
        assert!(error.to_string().contains(&backup_path.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires two writable filesystems"]
    fn snapshot_backup_restores_across_filesystems() {
        use std::os::unix::fs::MetadataExt;

        let other_root = std::env::var_os("WOWTYPE_TEST_OTHER_FILESYSTEM")
            .expect("WOWTYPE_TEST_OTHER_FILESYSTEM must name another writable filesystem");
        let work = tempfile::tempdir().unwrap();
        let metadata = tempfile::tempdir_in(other_root).unwrap();
        assert_ne!(fs::metadata(work.path()).unwrap().dev(), fs::metadata(metadata.path()).unwrap().dev());
        let path = work.path().join("snapshot");
        fs::write(&path, b"original snapshot").unwrap();
        let failed_backup = SnapshotBackup::capture(metadata.path(), &path).unwrap();
        let failed_backup_path = failed_backup.0.as_ref().unwrap().to_path_buf();
        let invalid_destination = work.path().join("directory");
        fs::create_dir(&invalid_destination).unwrap();
        let error = failed_backup.restore(&invalid_destination).unwrap_err();
        assert_eq!(fs::read(&failed_backup_path).unwrap(), b"original snapshot");
        assert!(error.to_string().contains(&failed_backup_path.display().to_string()));
        let backup = SnapshotBackup::capture(metadata.path(), &path).unwrap();
        fs::write(&path, b"new snapshot").unwrap();
        backup.restore(&path).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"original snapshot");
    }

    #[test]
    fn rollback_retries_temporary_reference_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        let head = backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        let previous = b"unsaved working snapshot";
        fs::write(path.join(SNAPSHOT_PATH), previous).unwrap();
        let reference_lock = backup.repo.path().join("refs/heads/main.lock");
        ROLLBACK_BEFORE_LOCK_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                fs::write(&reference_lock, "locked").unwrap();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    fs::remove_file(reference_lock).unwrap();
                });
            }));
        });
        assert!(backup.snapshot(SyncDocument::empty(), "failed").is_err());
        assert_eq!(fs::read(path.join(SNAPSHOT_PATH)).unwrap(), previous);
        assert_eq!(backup.repo.head().unwrap().target(), Some(head));
        let index = backup.repo.index().unwrap();
        let entry = index.get_path(Path::new(SNAPSHOT_PATH), 0).unwrap();
        let tree = backup.repo.find_commit(head).unwrap().tree().unwrap();
        assert_eq!(entry.id, tree.get_path(Path::new(SNAPSHOT_PATH)).unwrap().id());
    }

    #[test]
    fn restore_rejects_head_changed_after_rollback_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupRepository::open(dir.path().join("repo")).unwrap();
        let (target, before_restore) = backup
            .snapshot_locked(SyncDocument::empty(), "Before restoring backup", None)
            .unwrap();
        let newer = backup.snapshot(SyncDocument::empty(), "Newer snapshot").unwrap();
        assert!(matches!(
            backup.snapshot_locked(
                SyncDocument::empty(),
                "Restore backup",
                Some((&target, Some(before_restore)))
            ),
            Err(SyncError::ConcurrentRestoreChange)
        ));
        assert_eq!(backup.repo.head().unwrap().target(), Some(newer));
    }

    #[test]
    fn cross_process_restore_snapshot_helper() {
        let Some(path) = std::env::var_os("WOWTYPE_TEST_RESTORE_REPOSITORY") else {
            return;
        };
        let backup = BackupRepository::open(path).unwrap();
        let mut document = SyncDocument::empty();
        document.settings.insert("theme".into(), VersionedSetting {
            value: "other process".into(),
            changed_at_ms: 1,
            device_id: "test".into(),
            deleted: false,
        });
        backup.snapshot(document, "Other process snapshot").unwrap();
    }

    #[test]
    fn snapshot_rejects_another_process_update_during_preparation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        let initial = backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        let other_path = path.clone();
        SNAPSHOT_PREPARED_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "concurrent_open_tests::cross_process_restore_snapshot_helper"])
                    .env("WOWTYPE_TEST_RESTORE_REPOSITORY", other_path)
                    .status().unwrap();
                assert!(status.success());
            }));
        });
        assert!(matches!(backup.snapshot(SyncDocument::empty(), "stale"), Err(SyncError::ConcurrentHeadChange)));
        let head = backup.repo.head().unwrap().target().unwrap();
        assert_ne!(head, initial);
        assert_eq!(backup.latest().unwrap().unwrap().settings["theme"].value, "other process");
        let tree = backup.repo.find_commit(head).unwrap().tree().unwrap();
        let blob = tree.get_path(Path::new(SNAPSHOT_PATH)).unwrap().id();
        let mut index = backup.repo.index().unwrap();
        index.read(true).unwrap();
        assert_eq!(index.get_path(Path::new(SNAPSHOT_PATH), 0).unwrap().id, blob);
        assert_eq!(fs::read(path.join(SNAPSHOT_PATH)).unwrap(), backup.repo.find_blob(blob).unwrap().content());
    }

    #[test]
    fn symbolic_head_reflogs_follow_snapshot_and_restore() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupRepository::open(dir.path().join("repo")).unwrap();
        backup.repo.config().unwrap().set_bool("core.logAllRefUpdates", true).unwrap();
        let initial = backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        let next = backup.snapshot(SyncDocument::empty(), "next").unwrap();
        for name in ["HEAD", "refs/heads/main"] {
            let log = backup.repo.reflog(name).unwrap();
            assert!(log.iter().any(|entry| entry.id_old() == initial && entry.id_new() == next), "{name}");
        }
        let restored = backup.restore(&initial.to_string(), SyncDocument::empty()).unwrap();
        let previous = backup.repo.find_commit(restored).unwrap().parent_id(0).unwrap();
        for name in ["HEAD", "refs/heads/main"] {
            let log = backup.repo.reflog(name).unwrap();
            assert!(log.iter().any(|entry| entry.id_old() == next && entry.id_new() == previous), "{name}");
            assert!(log.iter().any(|entry| entry.id_old() == previous && entry.id_new() == restored), "{name}");
        }
    }

    #[test]
    fn synchronization_holds_branch_reference_during_both_checkout_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let backup = BackupRepository::open(&path).unwrap();
        let remote = Repository::init_bare(dir.path().join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup.snapshot(SyncDocument::empty(), "initial").unwrap();
        backup.add_remote("origin", remote.path().to_str().unwrap(), true).unwrap();
        for _ in 0..2 {
            let other_path = path.clone();
            CHECKOUT_TEST_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let status = std::process::Command::new(std::env::current_exe().unwrap())
                        .args(["--exact", "concurrent_open_tests::cross_process_reference_update_helper"])
                        .env("WOWTYPE_TEST_LOCKED_REPOSITORY", other_path)
                        .status().unwrap();
                    assert!(status.success());
                }));
            });
            backup.synchronize("origin", true).unwrap();
            CHECKOUT_TEST_HOOK.with(|hook| assert!(hook.borrow().is_none()));
        }
    }

    #[test]
    fn restore_checkpoint_detects_another_process_snapshot() {
        for during_prepare in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("repo");
            let backup = BackupRepository::open(&path).unwrap();
            let old = backup.snapshot(SyncDocument::empty(), "Old snapshot").unwrap();
            let child_path = path.clone();
            let run_child: Box<dyn FnOnce()> = Box::new(move || {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "concurrent_open_tests::cross_process_restore_snapshot_helper"])
                    .env("WOWTYPE_TEST_RESTORE_REPOSITORY", child_path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            if during_prepare {
                RESTORE_PREPARE_TEST_HOOK.with(|hook| *hook.borrow_mut() = Some(run_child));
            } else {
                RESTORE_TEST_HOOK.with(|hook| *hook.borrow_mut() = Some(run_child));
            }
            assert!(matches!(
                backup.restore(&old.to_string(), SyncDocument::empty()),
                Err(SyncError::ConcurrentRestoreChange)
            ));
            let newer = backup.repo.head().unwrap().target().unwrap();
            let commit = backup.repo.find_commit(newer).unwrap();
            assert_eq!(commit.message(), Some("Other process snapshot"));
            let expected_blob = commit.tree().unwrap().get_path(Path::new(SNAPSHOT_PATH)).unwrap().id();
            let mut index = backup.repo.index().unwrap();
            index.read(true).unwrap();
            assert_eq!(index.get_path(Path::new(SNAPSHOT_PATH), 0).unwrap().id, expected_blob);
            let blob = backup.repo.find_blob(expected_blob).unwrap();
            assert_eq!(fs::read(path.join(SNAPSHOT_PATH)).unwrap(), blob.content());
        }
    }

    #[test]
    fn credentials_in_http_urls_are_not_written_to_git_config() {
        let dir = tempfile::tempdir().unwrap();
        let repo = BackupRepository::open(dir.path().join("repo")).unwrap();
        for url in [
            "https://token@example.com/repo",
            "https://user:secret@example.com/repo",
            "https://tok%65n@example.com/repo",
            "https://example.com/repo?token=secret",
            "https://example.com/repo?%74oken=secret",
            "https://example.com/repo?ACCESS%5FToken=secret",
            "https://example.com/repo?branch=main&pass%77ord=secret",
        ] {
            assert!(matches!(
                repo.add_remote("origin", url, true),
                Err(SyncError::CredentialsInUrl)
            ));
        }
        assert!(repo.repo.find_remote("origin").is_err());
        assert!(repo
            .add_remote("origin", "https://example.com/repo#?token=secret", true)
            .is_err());
        assert!(repo.repo.find_remote("origin").is_err());
        assert!(repo
            .add_remote("origin", "https://example.com/repo?branch=main", true)
            .is_ok());
        assert!(matches!(
            repo.add_remote("origin", "https://example.com/repo?%74oken=secret", true),
            Err(SyncError::CredentialsInUrl)
        ));
        assert_eq!(
            repo.repo.find_remote("origin").unwrap().url(),
            Some("https://example.com/repo?branch=main")
        );
        assert!(repo
            .add_remote("origin", "https://example.com/repo#token=secret", true)
            .is_err());
        assert_eq!(
            repo.repo.find_remote("origin").unwrap().url(),
            Some("https://example.com/repo?branch=main")
        );
        assert!(repo
            .add_remote("origin", "ssh://git@example.com/repo", true)
            .is_ok());
    }

    #[test]
    fn old_remote_fragment_reports_how_to_fix_without_echoing_it() {
        let dir = tempfile::tempdir().unwrap();
        let repo = BackupRepository::open(dir.path().join("repo")).unwrap();
        repo.repo.remote("origin", "https://example.com/repo#secret").unwrap();
        let error = repo.synchronize("origin", true).unwrap_err();
        assert!(matches!(error, SyncError::RemoteUrlFragment));
        let message = error.to_string();
        assert!(message.contains("删除 #"));
        assert!(message.contains("重新保存"));
        assert!(!message.contains("secret"));
        repo.add_remote("origin", "https://example.com/repo", true).unwrap();
        let corrected = repo.repo.find_remote("origin").unwrap();
        assert_eq!(corrected.url(), Some("https://example.com/repo"));
        validate_remote_url(corrected.url().unwrap()).unwrap();
        assert!(matches!(validate_remote_url("https://example.com/repo#"), Err(SyncError::RemoteUrlFragment)));
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn shared_writable_initialization_path_is_rejected() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        let root = parent.join("repo");
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert!(!root.join(".git").exists());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert!(!root.join(".git").exists());
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(BackupRepository::open(&root).is_ok());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn unsupported_publication_is_distinct_from_existing_target() {
        for error in [
            rustix::io::Errno::INVAL,
            rustix::io::Errno::NOTSUP,
            rustix::io::Errno::NOSYS,
        ] {
            let error = publication_error(error);
            assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
            assert!(error.to_string().contains("choose a supported location"));
        }
        assert_eq!(
            publication_error(rustix::io::Errno::EXIST).kind(),
            std::io::ErrorKind::AlreadyExists
        );
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn failed_initialization_cleans_only_its_known_staging_entries() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("stage");
        let source = staged_repository_path(&staging);
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(staging.join(".git").join(INITIALIZATION_MARKER)).unwrap();
        fs::write(source.join("partial"), "temporary").unwrap();
        drop(InitializationCleanup(staging.clone()));
        assert!(!staging.exists());

        fs::create_dir_all(&source).unwrap();
        fs::create_dir(staging.join(".git").join(INITIALIZATION_MARKER)).unwrap();
        fs::write(staging.join("unexpected"), "preserve").unwrap();
        drop(InitializationCleanup(staging.clone()));
        assert_eq!(
            fs::read_to_string(staging.join("unexpected")).unwrap(),
            "preserve"
        );
    }

    #[test]
    fn incomplete_staging_does_not_block_retry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let abandoned = root.join(".wowtype-init-0123456789abcdef");
        fs::create_dir_all(abandoned.join(".git")).unwrap();
        fs::create_dir(abandoned.join(INITIALIZATION_MARKER)).unwrap();
        fs::write(abandoned.join(".git/partial"), "preserve").unwrap();

        let repository = BackupRepository::open(&root).unwrap();
        assert!(Uuid::parse_str(repository.device_id()).is_ok());
        assert_eq!(
            fs::read_to_string(abandoned.join(".git/partial")).unwrap(),
            "preserve"
        );
    }

    #[test]
    fn empty_staging_directory_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let abandoned = root.join(".wowtype-init-0123456789abcdef");
        fs::create_dir_all(&abandoned).unwrap();
        BackupRepository::open(&root).unwrap();
        assert!(abandoned.is_dir());
    }

    #[test]
    fn unrelated_files_are_rejected_without_retry() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("user-data"), "preserve").unwrap();
        assert_eq!(repository_directory_scan(dir.path()).unwrap(), DirectoryScan::Rejected);
        assert!(!repository_directory_available(dir.path()).unwrap());
        assert_eq!(fs::read_to_string(dir.path().join("user-data")).unwrap(), "preserve");
    }

    #[test]
    fn unknown_staging_contents_are_rejected_and_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let unknown = root.join(".wowtype-init-0123456789abcdef");
        fs::create_dir_all(&unknown).unwrap();
        fs::write(unknown.join("data"), "preserve").unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::RepositoryNotDedicated)
        ));
        assert_eq!(
            fs::read_to_string(unknown.join("data")).unwrap(),
            "preserve"
        );
    }

    #[test]
    fn interrupted_libgit2_probes_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let staging = root.join(".wowtype-init-0123456789abcdef");
        fs::create_dir_all(staging.join(INITIALIZATION_MARKER)).unwrap();
        fs::write(staging.join("_git2_0123456789abcdef"), "preserve").unwrap();
        fs::create_dir(staging.join("_git2_0123456789abcdee")).unwrap();
        BackupRepository::open(&root).unwrap();
        assert_eq!(
            fs::read_to_string(staging.join("_git2_0123456789abcdef")).unwrap(),
            "preserve"
        );
        assert!(staging.join("_git2_0123456789abcdee").is_dir());
    }

    #[test]
    fn initialization_waits_for_slow_concurrent_probe() {
        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join(".wowtype-init-0123456789abcdef/_git2_0123456789abcdef");
        fs::create_dir_all(&probe).unwrap();
        let temporary = probe.join("temporary");
        fs::write(&temporary, "probe").unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            fs::remove_file(temporary).unwrap();
        });
        assert!(repository_directory_available(dir.path()).unwrap());
        worker.join().unwrap();
        assert!(probe.is_dir());
    }

    #[test]
    fn nonempty_probe_directory_is_rejected_and_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let probe = root.join(".wowtype-init-0123456789abcdef/_git2_0123456789abcdef");
        fs::create_dir_all(&probe).unwrap();
        fs::write(probe.join("data"), "preserve").unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::RepositoryNotDedicated)
        ));
        assert_eq!(fs::read_to_string(probe.join("data")).unwrap(), "preserve");
    }

    #[cfg(unix)]
    #[test]
    fn staging_symlink_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join(".wowtype-init-0123456789abcdef"))
            .unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::RepositoryNotDedicated)
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn initialization_rejects_group_write_inside_a_private_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let parent = dir.path().join("group-writable");
        let root = parent.join("repo");
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o770)).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert!(!root.join(".git").exists());
        assert_eq!(fs::symlink_metadata(&root).unwrap().permissions().mode() & 0o777, 0o770);
    }

    #[cfg(unix)]
    #[test]
    fn initialization_creates_private_backup_directories() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("backups");
        let root = parent.join("repo");
        BackupRepository::open(&root).unwrap();
        for path in [parent, root] {
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn initialization_does_not_require_writable_parent() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent");
        let root = parent.join("repo");
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let result = BackupRepository::open(&root);
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_ok());
    }

    #[test]
    fn publication_does_not_replace_foreign_git_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let foreign = root.join(".git");
        let staged = dir.path().join("staged");
        fs::create_dir_all(&foreign).unwrap();
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("owned"), "staged").unwrap();

        assert!(publish_repository(&staged, &foreign).is_err());
        assert!(foreign.is_dir());
        assert!(staged.join("owned").is_file());
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::RepositoryNotDedicated)
        ));
    }

    #[test]
    #[ignore = "requires Git CLI; run explicitly in an environment with Git installed"]
    fn retained_initialization_metadata_does_not_hide_user_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let retained = root.join(".wowtype-init-0123456789abcdef");
        let metadata = staged_repository_path(&retained);
        fs::create_dir_all(retained.join(".git").join(INITIALIZATION_MARKER)).unwrap();
        Repository::init_bare(&metadata).unwrap();
        let device_id = BackupRepository::open(&root).unwrap().device_id().to_owned();
        fs::write(retained.join("user-data.txt"), "data").unwrap();
        let ordinary = root.join(".wowtype-init-fedcba9876543210");
        fs::create_dir(&ordinary).unwrap();
        fs::write(ordinary.join("user-data.txt"), "ordinary data").unwrap();
        let info = root.join(".git/info");
        fs::create_dir_all(&info).unwrap();
        let exclude = info.join("exclude");
        let old_rule = format!("/{INITIALIZATION_PREFIX}{}/", "[a-zA-Z0-9]".repeat(16));
        if let Ok(fresh) = fs::read_to_string(&exclude) {
            assert!(!fresh.contains(&old_rule));
        }
        let user_rules = b"# personal rules\r\n/keep-private\n/other-entry";
        let mut previous = format!("{old_rule}\n").into_bytes();
        previous.extend_from_slice(user_rules);
        fs::write(&exclude, &previous).unwrap();
        let legacy_stage = root.join(".wowtype-init-abcdef0123456789");
        fs::create_dir_all(legacy_stage.join(INITIALIZATION_MARKER)).unwrap();
        Repository::init(&legacy_stage).unwrap();
        fs::write(legacy_stage.join("user-data.txt"), "older staging data").unwrap();
        let lock = RepositoryFileLock::acquire(info.join("exclude.lock")).unwrap();
        assert_eq!(BackupRepository::open(&root).unwrap().device_id(), device_id);
        assert_eq!(fs::read(&exclude).unwrap(), previous);
        drop(lock);
        assert_eq!(BackupRepository::open(&root).unwrap().device_id(), device_id);
        assert_eq!(fs::read(&exclude).unwrap(), user_rules);
        let status = std::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
        let repository = Repository::open(&root).unwrap();
        let index = repository.index().unwrap();
        assert_eq!(index.len(), 3);
        for path in [
            ".wowtype-init-0123456789abcdef/user-data.txt",
            ".wowtype-init-fedcba9876543210/user-data.txt",
            ".wowtype-init-abcdef0123456789/user-data.txt",
        ] {
            assert!(index.get_path(Path::new(path), 0).is_some());
        }
        assert!(metadata.join("HEAD").is_file());
        assert!(root.join(".git/wowtype-retained-initialization/.wowtype-init-abcdef0123456789/HEAD").is_file());
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn deferring_legacy_exclude_migration_restores_the_staged_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let legacy_rule = format!("/{INITIALIZATION_PREFIX}{}/\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &legacy_rule).unwrap();
        let staging_name = ".wowtype-init-0123456789abcdef";
        let staging = root.join(staging_name);
        let original = staging.join(".git");
        let retained = repo.repo.path().join("wowtype-retained-initialization").join(staging_name);
        fs::create_dir_all(staging.join(INITIALIZATION_MARKER)).unwrap();
        Repository::init(&staging).unwrap();
        fs::write(staging.join("personal.txt"), "keep me").unwrap();

        let external_edit = format!("{legacy_rule}/keep-personal\n");
        let concurrent_exclude = exclude.clone();
        let edited = external_edit.clone();
        let added = staging.join("added-during-migration.txt");
        let moved = retained.clone();
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                assert!(moved.join("HEAD").is_file());
                fs::write(added, "keep this too").unwrap();
                fs::write(concurrent_exclude, edited).unwrap();
            }));
        });
        BackupRepository::open(&root).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), external_edit);
        assert!(original.join("HEAD").is_file());
        assert!(!retained.exists());
        assert_eq!(fs::read_to_string(staging.join("added-during-migration.txt")).unwrap(), "keep this too");

        BackupRepository::open(&root).unwrap();
        assert_eq!(fs::read_to_string(exclude).unwrap(), "/keep-personal\n");
        assert!(retained.join("HEAD").is_file());
        assert_eq!(fs::read_to_string(staging.join("personal.txt")).unwrap(), "keep me");
    }

    #[cfg(unix)]
    #[test]
    fn deferring_legacy_exclude_migration_never_restores_to_a_replacement_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let legacy_rule = format!("/{INITIALIZATION_PREFIX}{}/\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &legacy_rule).unwrap();

        let name = ".wowtype-init-0123456789abcdef";
        let staged = root.join(name);
        let renamed = root.join("renamed");
        let retained = repo.repo.path().join("wowtype-retained-initialization").join(name);
        fs::create_dir_all(staged.join(INITIALIZATION_MARKER)).unwrap();
        Repository::init(&staged).unwrap();
        fs::write(staged.join("personal.txt"), "keep me").unwrap();

        let original_path = staged.clone();
        let renamed_path = renamed.clone();
        let exclude_path = exclude.clone();
        let revised = format!("{legacy_rule}/new-rule\n");
        let revised_at_hook = revised.clone();
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                fs::rename(&original_path, &renamed_path).unwrap();
                fs::create_dir(&original_path).unwrap();
                fs::write(exclude_path, revised_at_hook).unwrap();
            }));
        });

        let failure = migrate_initialization_exclude(&repo.repo).unwrap_err();
        assert!(failure.to_string().contains("Git metadata parent directory changed"));
        assert_eq!(fs::read_to_string(exclude).unwrap(), revised);
        assert!(!staged.join(".git").exists());
        assert!(retained.join("HEAD").is_file());
        assert_eq!(fs::read_to_string(renamed.join("personal.txt")).unwrap(), "keep me");
    }

    #[cfg(unix)]
    #[test]
    fn legacy_exclude_migration_rolls_back_when_archive_is_moved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let legacy_rule = format!("/{INITIALIZATION_PREFIX}{}/\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &legacy_rule).unwrap();

        let name = ".wowtype-init-0123456789abcdef";
        let stage = root.join(name);
        fs::create_dir_all(stage.join(INITIALIZATION_MARKER)).unwrap();
        Repository::init(&stage).unwrap();
        let archive = repo.repo.path().join(LEGACY_METADATA_ARCHIVE);
        let previous = repo.repo.path().join("moved-archive");
        let previous_at_hook = previous.clone();
        let archive_at_hook = archive.clone();
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                fs::rename(&archive_at_hook, previous_at_hook).unwrap();
                fs::create_dir(&archive_at_hook).unwrap();
            }));
        });

        let failure = migrate_initialization_exclude(&repo.repo).unwrap_err();
        assert!(failure.to_string().contains("Git metadata archive directory changed"));
        assert_eq!(fs::read_to_string(exclude).unwrap(), legacy_rule);
        assert!(stage.join(".git/HEAD").is_file());
        assert!(!previous.join(name).exists());
        assert!(!archive.join(name).exists());
    }

    #[cfg(unix)]
    #[test]
    fn legacy_exclude_migration_preserves_unrecognized_archive_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let legacy_rule = format!("/{INITIALIZATION_PREFIX}{}/\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &legacy_rule).unwrap();
        let name = ".wowtype-init-0123456789abcdef";
        let stage = root.join(name);
        fs::create_dir_all(stage.join(INITIALIZATION_MARKER)).unwrap();
        Repository::init(&stage).unwrap();

        let archived = repo.repo.path().join(LEGACY_METADATA_ARCHIVE).join(name);
        let moved = archived.with_file_name("kept-separately");
        let original_at_hook = archived.clone();
        let moved_at_hook = moved.clone();
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                fs::rename(&original_at_hook, moved_at_hook).unwrap();
                fs::create_dir(&original_at_hook).unwrap();
            }));
        });

        let failure = migrate_initialization_exclude(&repo.repo).unwrap_err();
        assert!(failure.to_string().contains("Git metadata directory changed"));
        assert_eq!(fs::read_to_string(exclude).unwrap(), legacy_rule);
        assert!(!stage.join(".git").exists());
        assert!(moved.join("HEAD").is_file());
        assert!(archived.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn legacy_exclude_migration_uses_bounded_directory_handles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let legacy = format!("/{INITIALIZATION_PREFIX}{}/\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &legacy).unwrap();
        let names = (0..96).map(|n| format!("{INITIALIZATION_PREFIX}{n:016x}")).collect::<Vec<_>>();
        for name in &names {
            let entry = root.join(name);
            fs::create_dir_all(entry.join(INITIALIZATION_MARKER)).unwrap();
            Repository::init(&entry).unwrap();
        }

        let concurrent = exclude.clone();
        let edited = format!("{legacy}/keep\n");
        EXCLUDE_MIGRATION_TEST_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || fs::write(concurrent, edited).unwrap()));
        });
        migrate_initialization_exclude(&repo.repo).unwrap();
        for name in &names {
            assert!(root.join(name).join(".git/HEAD").is_file());
        }
        migrate_initialization_exclude(&repo.repo).unwrap();
        assert_eq!(fs::read_to_string(exclude).unwrap(), "/keep\n");
        let retained = repo.repo.path().join("wowtype-retained-initialization");
        for name in names {
            assert!(retained.join(name).join("HEAD").is_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_only_legacy_exclude_does_not_prevent_reading_backup_history() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let id = repo.snapshot(SyncDocument::empty(), "initial").unwrap();
        let info = repo.repo.path().join("info");
        let exclude = info.join("exclude");
        let original = format!("/{INITIALIZATION_PREFIX}{}/\n/private\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &original).unwrap();
        let permissions = fs::metadata(&info).unwrap().permissions();
        fs::set_permissions(&info, fs::Permissions::from_mode(0o500)).unwrap();
        let cannot_write = matches!(
            RepositoryFileLock::acquire(info.join("probe.lock")),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied
        );
        let result = BackupRepository::open(&root).and_then(|repo| repo.history(1));
        if cannot_write {
            assert_eq!(fs::read_to_string(&exclude).unwrap(), original);
        }
        fs::set_permissions(&info, permissions).unwrap();
        assert_eq!(result.unwrap()[0].id, id.to_string());
        BackupRepository::open(&root).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), "/private\n");
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn legacy_exclude_migration_defers_in_a_shared_backup_directory() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let repo = BackupRepository::open(&root).unwrap();
        let revision = repo.snapshot(SyncDocument::empty(), "initial").unwrap();
        let exclude = repo.repo.path().join("info/exclude");
        let original = format!("/{INITIALIZATION_PREFIX}{}/\n/keep\n", "[a-zA-Z0-9]".repeat(16));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o770)).unwrap();

        fs::write(&exclude, "/keep\n").unwrap();
        migrate_initialization_exclude(&repo.repo).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), "/keep\n");

        fs::write(&exclude, &original).unwrap();
        assert!(matches!(
            migrate_initialization_exclude(&repo.repo),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied
        ));
        let history = BackupRepository::open(&root).unwrap().history(1).unwrap();
        assert_eq!(history[0].id, revision.to_string());
        assert_eq!(fs::read_to_string(&exclude).unwrap(), original);

        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        BackupRepository::open(&root).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), "/keep\n");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_exclude_migration_checks_extended_directory_permissions() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let repo = BackupRepository::open(dir.path().join("repo")).unwrap();
        let info = repo.repo.path().join("info");
        let exclude = info.join("exclude");
        let original = format!("/{INITIALIZATION_PREFIX}{}/\n/keep\n", "[a-zA-Z0-9]".repeat(16));
        fs::write(&exclude, &original).unwrap();
        let chmod = |arguments: &[&str]| {
            assert!(Command::new("/bin/chmod").args(arguments).arg(&info).status().unwrap().success());
        };

        chmod(&["+a", "everyone allow list,search"]);
        let user = Command::new("/usr/bin/id").arg("-un").output().unwrap();
        assert!(user.status.success());
        let user = String::from_utf8(user.stdout).unwrap();
        let own_entry = format!("user:{} allow add_file,delete_child", user.trim());
        chmod(&["+a", &own_entry]);
        if user.trim() != "root" {
            chmod(&["+a", "user:root allow add_file,delete_child"]);
        }
        migrate_initialization_exclude(&repo.repo).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), "/keep\n");

        fs::write(&exclude, &original).unwrap();
        chmod(&["+a", "everyone allow add_file,delete_child"]);
        assert!(matches!(
            migrate_initialization_exclude(&repo.repo),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied
        ));
        assert!(!info.join("exclude.lock").exists());
        assert_eq!(fs::read_to_string(&exclude).unwrap(), original);

        chmod(&["-N"]);
        migrate_initialization_exclude(&repo.repo).unwrap();
        assert_eq!(fs::read_to_string(&exclude).unwrap(), "/keep\n");
    }

    #[test]
    fn concurrent_first_opens_share_one_device_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let path = path.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    BackupRepository::open(path).unwrap().device_id().to_owned()
                })
            })
            .collect();
        let ids: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert!(ids.iter().all(|id| id == &ids[0]));
        assert_eq!(
            fs::read_to_string(path.join(".git/wowtype-device-id")).unwrap(),
            ids[0]
        );
    }

    #[test]
    fn existing_repository_history_can_open_during_an_operation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        let repo = BackupRepository::open(&path).unwrap();
        let snapshot = repo.snapshot(SyncDocument::empty(), "initial").unwrap();
        let operation = repo.operation_lock.lock().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let history = BackupRepository::open(path).and_then(|repo| repo.history(1));
            send.send(history).unwrap();
        });
        let history = receive.recv_timeout(std::time::Duration::from_secs(5));
        drop(operation);
        reader.join().unwrap();
        assert_eq!(history.unwrap().unwrap()[0].id, snapshot.to_string());
    }

    #[test]
    fn empty_device_id_is_rejected_without_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        drop(BackupRepository::open(&root).unwrap());
        let device_file = root.join(".git/wowtype-device-id");
        fs::write(&device_file, " \n").unwrap();
        assert!(matches!(
            BackupRepository::open(&root),
            Err(SyncError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidData
        ));
        assert_eq!(fs::read_to_string(device_file).unwrap(), " \n");
    }

    #[test]
    fn cross_process_open_helper() {
        let Some(path) = std::env::var_os("WOWTYPE_TEST_REPOSITORY") else {
            return;
        };
        let gate = PathBuf::from(std::env::var_os("WOWTYPE_TEST_GATE").unwrap());
        let output = PathBuf::from(std::env::var_os("WOWTYPE_TEST_OUTPUT").unwrap());
        fs::write(output.with_extension("ready"), "ready").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !gate.exists() {
            assert!(std::time::Instant::now() < deadline, "start gate timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let repository = BackupRepository::open(&path).unwrap();
        fs::write(&output, repository.device_id()).unwrap();
    }

    #[test]
    fn concurrent_processes_keep_one_device_id() {
        check_concurrent_processes(false);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Git CLI; run explicitly in an environment with Git installed"]
    fn concurrent_processes_support_git_cli() {
        check_concurrent_processes(true);
    }

    fn check_concurrent_processes(check_git_cli: bool) {
        let dir = tempfile::tempdir().unwrap();
        for existing_without_id in [false, true] {
            let run = dir.path().join(if existing_without_id {
                "existing"
            } else {
                "new"
            });
            fs::create_dir(&run).unwrap();
            let path = run.join("repo");
            if existing_without_id {
                let repository = BackupRepository::open(&path).unwrap();
                drop(repository);
                fs::remove_file(path.join(".git/wowtype-device-id")).unwrap();
            }
            let gate = run.join("start");
            let mut children = Vec::new();
            let mut outputs = Vec::new();
            for index in 0..8 {
                let output = run.join(format!("result-{index}"));
                let child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "concurrent_open_tests::cross_process_open_helper",
                        "--nocapture",
                    ])
                    .env("WOWTYPE_TEST_REPOSITORY", &path)
                    .env("WOWTYPE_TEST_GATE", &gate)
                    .env("WOWTYPE_TEST_OUTPUT", &output)
                    .spawn()
                    .unwrap();
                children.push(child);
                outputs.push(output);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !outputs
                .iter()
                .all(|output| output.with_extension("ready").exists())
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "children did not start"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            fs::write(&gate, "start").unwrap();
            let statuses: Vec<_> = children
                .iter_mut()
                .map(|child| child.wait().unwrap())
                .collect();
            assert!(statuses.iter().all(|status| status.success()));
            #[cfg(windows)]
            if check_git_cli {
                assert!(std::process::Command::new("git")
                    .args(["add", "-A"])
                    .current_dir(&path)
                    .status()
                    .unwrap()
                    .success());
            }
            #[cfg(not(windows))]
            let _ = check_git_cli;
            let stored = fs::read_to_string(path.join(".git/wowtype-device-id")).unwrap();
            assert!(Uuid::parse_str(&stored).is_ok());
            for output in outputs {
                assert_eq!(fs::read_to_string(output).unwrap(), stored);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Mutex as TestMutex;

    #[test]
    fn configured_https_username_does_not_override_ssh_username() {
        assert_eq!(
            authentication_username("ssh://git@example.com/repo", Some("oauth2"), Some("git")),
            Some("git")
        );
        assert_eq!(
            authentication_username("https://example.com/repo", Some("oauth2"), Some("git")),
            Some("oauth2")
        );
    }

    #[derive(Debug, Default)]
    struct MemoryCredentials(TestMutex<BTreeMap<String, String>>);
    impl CredentialProvider for MemoryCredentials {
        fn get(&self, entry: &str) -> Result<String> {
            self.0
                .lock()
                .unwrap()
                .get(entry)
                .cloned()
                .ok_or_else(|| SyncError::CredentialStore("missing".into()))
        }
        fn set(&self, entry: &str, secret: &str) -> Result<()> {
            self.0.lock().unwrap().insert(entry.into(), secret.into());
            Ok(())
        }
        fn delete(&self, entry: &str) -> Result<()> {
            self.0.lock().unwrap().remove(entry);
            Ok(())
        }
    }

    #[derive(Debug)]
    struct FailingDelete;
    impl CredentialProvider for FailingDelete {
        fn get(&self, _: &str) -> Result<String> {
            Err(SyncError::CredentialStore("unavailable".into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<()> {
            Err(SyncError::CredentialStore("unavailable".into()))
        }
    }

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("wowtype-sync-test-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn disabled_sync_rejects_before_remote_lookup_or_credentials() {
        let dir = TestDir::new();
        let credentials = Arc::new(MemoryCredentials::default());
        let backup = BackupRepository::open_with_adapters(
            dir.0.join("repo"),
            credentials.clone(),
            default_git_authenticator(),
        )
        .unwrap();
        assert!(matches!(
            backup.synchronize("missing-remote", false),
            Err(SyncError::NetworkSyncDisabled)
        ));
        assert!(credentials.0.lock().unwrap().is_empty());
    }

    #[test]
    fn failed_credential_deletion_keeps_remote_for_retry() {
        let dir = TestDir::new();
        let backup = BackupRepository::open_with_adapters(
            dir.0.join("repo"),
            Arc::new(FailingDelete),
            default_git_authenticator(),
        )
        .unwrap();
        backup
            .add_remote("origin", "https://example.com/repo", true)
            .unwrap();
        assert!(backup.remove_remote("origin").is_err());
        assert!(backup.repo.find_remote("origin").is_ok());
        assert!(backup.remove_remote("origin").is_err());
    }

    #[test]
    fn credentials_are_bound_to_repository_and_remote_url() {
        let dir = TestDir::new();
        let secrets = Arc::new(MemoryCredentials::default());
        let a = BackupRepository::open_with_adapters(
            dir.0.join("a"),
            secrets.clone(),
            default_git_authenticator(),
        )
        .unwrap();
        let b = BackupRepository::open_with_adapters(
            dir.0.join("b"),
            secrets.clone(),
            default_git_authenticator(),
        )
        .unwrap();
        a.add_remote("origin", "https://example.com/a.git", true)
            .unwrap();
        a.set_remote_username("origin", "oauth2").unwrap();
        assert_eq!(
            a.repo
                .config()
                .unwrap()
                .get_string("remote.origin.wowtypeUsername")
                .unwrap(),
            "oauth2"
        );
        b.add_remote("origin", "https://example.com/a.git", true)
            .unwrap();
        a.save_secret("origin", "secret-a").unwrap();
        let scoped = ScopedCredentials {
            provider: secrets.clone(),
            remote_name: "origin".into(),
            entry: a.credential_entry("origin").unwrap(),
        };
        assert_eq!(scoped.get("origin").unwrap(), "secret-a");
        assert!(scoped.get("other").is_err());
        assert!(secrets.get(&b.credential_entry("origin").unwrap()).is_err());
        a.add_remote("origin", "https://example.com/b.git", true)
            .unwrap();
        assert!(a
            .repo
            .config()
            .unwrap()
            .get_string("remote.origin.wowtypeUsername")
            .is_err());
        assert!(secrets.get(&a.credential_entry("origin").unwrap()).is_err());
        assert!(same_https_target(
            "https://example.com/a.git",
            "https://example.com/a.git"
        ));
        assert!(!same_https_target(
            "https://example.com/a.git",
            "https://evil.example/a.git"
        ));
        assert!(!same_https_target(
            "https://example.com/a.git",
            "https://example.com/b.git"
        ));
        assert!(!same_https_target(
            "https://example.com/a.git",
            "http://example.com/a.git"
        ));
    }

    #[test]
    fn restore_creates_new_revisions_and_word_tombstones() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("repo")).unwrap();
        let mut old = SyncDocument::empty();
        old.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: "old".into(),
                changed_at_ms: 10,
                device_id: "old".into(),
                deleted: false,
            },
        );
        let old_id = backup.snapshot(old, "old").unwrap();
        let mut current = SyncDocument::empty();
        current.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: "new".into(),
                changed_at_ms: 100,
                device_id: "remote".into(),
                deleted: false,
            },
        );
        let word = LocalWord {
            code: "ni".into(),
            word: "你".into(),
            frequency: 1,
        };
        current.settings.insert(
            "added-after-backup".into(),
            VersionedSetting {
                value: true.into(),
                changed_at_ms: 100,
                device_id: "remote".into(),
                deleted: false,
            },
        );
        let current_settings = current.active_settings();
        current = current
            .reconcile_local(current_settings, &[word.clone()], "remote", 100)
            .unwrap();
        backup
            .restore(&old_id.to_string(), current.clone())
            .unwrap();
        let restored = backup.latest().unwrap().unwrap();
        let merged = restored.merge(&current).unwrap();
        assert_eq!(merged.settings["theme"].value, "old");
        assert!(merged.settings["theme"].changed_at_ms > 100);
        assert!(merged.settings["added-after-backup"].deleted);
        assert!(!restored
            .active_settings()
            .contains_key("added-after-backup"));
        assert!(merged.words[&WordRecord::stable_id(&word.code, &word.word)].deleted);
    }

    #[test]
    fn local_revisions_advance_past_imported_records() {
        let mut document = SyncDocument::empty();
        document.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: "old".into(),
                changed_at_ms: 500,
                device_id: "fast-clock".into(),
                deleted: false,
            },
        );
        let word = LocalWord {
            code: "ni".into(),
            word: "你".into(),
            frequency: 1,
        };
        let id = WordRecord::stable_id(&word.code, &word.word);
        document.words.insert(
            id.clone(),
            WordRecord {
                code: word.code.clone(),
                word: word.word.clone(),
                frequency: 1,
                deleted: false,
                changed_at_ms: 800,
                device_id: "fast-clock".into(),
            },
        );
        let next = document
            .reconcile_local(
                BTreeMap::from([("theme".into(), Value::String("new".into()))]),
                &[LocalWord {
                    frequency: 2,
                    ..word
                }],
                "local",
                10,
            )
            .unwrap();
        assert_eq!(next.settings["theme"].changed_at_ms, 501);
        assert_eq!(next.words[&id].changed_at_ms, 801);
    }

    #[test]
    fn legacy_settings_default_to_active() {
        let setting: VersionedSetting =
            serde_json::from_str(r#"{"value":"dark","changed_at_ms":7,"device_id":"old"}"#)
                .unwrap();
        assert!(!setting.deleted);
    }

    #[test]
    fn legacy_snapshot_is_readable_and_next_merge_upgrades_format() {
        let legacy: SyncDocument =
            serde_json::from_str(r#"{"format_version":1,"settings":{},"words":{}}"#).unwrap();
        legacy.validate().unwrap();
        let merged = legacy.merge(&SyncDocument::empty()).unwrap();
        assert_eq!(merged.format_version, FORMAT_VERSION);

        let unsupported = SyncDocument {
            format_version: FORMAT_VERSION + 1,
            ..SyncDocument::empty()
        };
        assert!(matches!(
            unsupported.validate(),
            Err(SyncError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn remote_snapshot_can_initialize_a_local_unborn_branch() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        let document = SyncDocument::empty();
        let bytes = serde_json::to_vec_pretty(&document).unwrap();
        let blob = remote.blob(&bytes).unwrap();
        let mut builder = remote.treebuilder(None).unwrap();
        builder.insert(SNAPSHOT_PATH, blob, 0o100644).unwrap();
        let tree = remote.find_tree(builder.write().unwrap()).unwrap();
        let signature = signature().unwrap();
        let remote_head = remote
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "remote snapshot",
                &tree,
                &[],
            )
            .unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();

        let (target, local_head) = backup.current_head().unwrap();
        assert_eq!(target, "refs/heads/main");
        assert_eq!(local_head, None);
        let synchronized = backup.synchronize("origin", true).unwrap().unwrap();
        assert_eq!(backup.latest().unwrap(), Some(document));
        assert_eq!(
            remote
                .find_branch("main", git2::BranchType::Local)
                .unwrap()
                .get()
                .target(),
            Some(synchronized)
        );
        assert_eq!(
            backup
                .repo
                .find_commit(synchronized)
                .unwrap()
                .parent_id(0)
                .unwrap(),
            remote_head
        );
    }

    #[test]
    fn sync_revisions_reject_values_that_cannot_be_incremented() {
        let mut document = SyncDocument::empty();
        document.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: serde_json::json!("dark"),
                changed_at_ms: u64::MAX,
                device_id: "remote".into(),
                deleted: false,
            },
        );
        assert!(matches!(
            document.validate(),
            Err(SyncError::UnrelatedHistory(_))
        ));
        assert!(matches!(
            SyncDocument::empty().reconcile_local(
                BTreeMap::from([("theme".into(), serde_json::json!("dark"))]),
                &[],
                "local",
                u64::MAX,
            ),
            Err(SyncError::UnrelatedHistory(_))
        ));
    }

    #[test]
    fn synchronized_unchanged_head_does_not_create_another_commit() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup.snapshot(SyncDocument::empty(), "local").unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        let first = backup.synchronize("origin", true).unwrap().unwrap();
        let second = backup.synchronize("origin", true).unwrap().unwrap();
        assert_eq!(first, second);
        assert_eq!(backup.repo.head().unwrap().target(), Some(first));
        assert_eq!(remote.head().unwrap().target(), Some(first));
        assert!(backup
            .repo
            .references_glob("refs/wowtype-sync/push/*")
            .unwrap()
            .next()
            .is_none());
    }

    #[test]
    fn synchronize_repairs_working_snapshot_after_already_synced_head() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup.snapshot(SyncDocument::empty(), "local").unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        backup.synchronize("origin", true).unwrap();
        let expected = fs::read(backup.root.join(SNAPSHOT_PATH)).unwrap();
        fs::write(backup.root.join(SNAPSHOT_PATH), b"stale worktree data").unwrap();
        backup.synchronize("origin", true).unwrap();
        assert_eq!(fs::read(backup.root.join(SNAPSHOT_PATH)).unwrap(), expected);
    }

    #[test]
    fn head_advance_does_not_replace_a_concurrent_local_snapshot() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let original = backup.snapshot(SyncDocument::empty(), "original").unwrap();
        let (target, expected) = backup.current_head().unwrap();
        assert_eq!(expected, Some(original));
        let concurrent = backup
            .snapshot(SyncDocument::empty(), "concurrent local snapshot")
            .unwrap();
        assert!(backup
            .advance_head_if_unchanged(
                &target,
                expected,
                original,
                Some(&mut HeadLock::acquire(&backup.repo).unwrap()),
            )
            .is_err());
        assert_eq!(backup.repo.head().unwrap().target(), Some(concurrent));
    }

    #[test]
    fn head_check_detects_branch_switch_even_when_oid_is_shared() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let oid = backup.snapshot(SyncDocument::empty(), "first").unwrap();
        let (original_target, original_oid) = backup.current_head().unwrap();
        backup
            .repo
            .reference("refs/heads/other", oid, false, "test branch")
            .unwrap();
        backup.repo.set_head("refs/heads/other").unwrap();
        assert_eq!(original_oid, Some(oid));
        assert!(!backup.head_is(&original_target, original_oid).unwrap());
    }

    #[test]
    fn checkout_does_not_write_published_snapshot_after_head_changes() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let mut published_doc = SyncDocument::empty();
        published_doc.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: "light".into(),
                changed_at_ms: 1,
                device_id: "published".into(),
                deleted: false,
            },
        );
        let published = backup
            .snapshot(published_doc, "published snapshot")
            .unwrap();
        let target = backup.current_head().unwrap().0;
        let mut concurrent_doc = SyncDocument::empty();
        concurrent_doc.settings.insert(
            "theme".into(),
            VersionedSetting {
                value: "dark".into(),
                changed_at_ms: 2,
                device_id: "concurrent".into(),
                deleted: false,
            },
        );
        let changed = backup
            .snapshot(concurrent_doc, "concurrent snapshot")
            .unwrap();
        let path = backup.root.join(SNAPSHOT_PATH);
        let concurrent_worktree = fs::read(&path).unwrap();
        let concurrent_index_entry = backup
            .repo
            .index()
            .unwrap()
            .get_path(Path::new(SNAPSHOT_PATH), 0)
            .unwrap()
            .id;

        assert_ne!(published, changed);
        assert!(matches!(
            backup.checkout_snapshot_if_head_unchanged_with_lock(
                &target,
                published,
                HeadLock::acquire,
            ),
            Err(SyncError::LocalRefAdvancedNotCheckedOut)
        ));
        assert_eq!(backup.repo.head().unwrap().target(), Some(changed));
        assert_eq!(fs::read(path).unwrap(), concurrent_worktree);
        assert_eq!(
            backup
                .repo
                .index()
                .unwrap()
                .get_path(Path::new(SNAPSHOT_PATH), 0)
                .unwrap()
                .id,
            concurrent_index_entry
        );
    }

    #[test]
    fn symbolic_head_checkout_keeps_the_published_head_lock() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let published = backup
            .snapshot(SyncDocument::empty(), "published snapshot")
            .unwrap();
        let snapshot_path = backup.root.join(SNAPSHOT_PATH);
        let published_snapshot = fs::read(&snapshot_path).unwrap();
        fs::write(&snapshot_path, b"stale worktree data").unwrap();
        let (target, current) = backup.current_head().unwrap();
        assert_ne!(target, "HEAD");
        assert_eq!(current, Some(published));

        let head_lock = HeadLock::acquire(&backup.repo).unwrap();
        backup
            .checkout_published_snapshot_with_lock(
                &target,
                published,
                Some(head_lock),
                |_| -> Result<HeadLock> { panic!("published HEAD lock must be reused") },
            )
            .unwrap();
        assert_eq!(backup.repo.head().unwrap().target(), Some(published));
        assert_eq!(fs::read(snapshot_path).unwrap(), published_snapshot);
    }

    #[test]
    fn snapshot_and_sync_never_commit_other_staged_files() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();

        fs::write(backup.root.join("private-token.txt"), "must stay local").unwrap();
        let mut index = backup.repo.index().unwrap();
        index.add_path(Path::new("private-token.txt")).unwrap();
        index.write().unwrap();

        let snapshot = backup
            .snapshot(SyncDocument::empty(), "local snapshot")
            .unwrap();
        let snapshot_tree = backup.repo.find_commit(snapshot).unwrap().tree().unwrap();
        assert!(snapshot_tree
            .get_path(Path::new("private-token.txt"))
            .is_err());
        assert!(snapshot_tree.get_path(Path::new(SNAPSHOT_PATH)).is_ok());
        assert!(backup
            .repo
            .index()
            .unwrap()
            .get_path(Path::new("private-token.txt"), 0)
            .is_some());
        let snapshot_index = backup
            .repo
            .index()
            .unwrap()
            .get_path(Path::new(SNAPSHOT_PATH), 0)
            .unwrap();
        assert_eq!(
            snapshot_index.id,
            snapshot_tree
                .get_path(Path::new(SNAPSHOT_PATH))
                .unwrap()
                .id()
        );

        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        let pushed = backup.synchronize("origin", true).unwrap().unwrap();
        let pushed_tree = remote.find_commit(pushed).unwrap().tree().unwrap();
        assert!(pushed_tree
            .get_path(Path::new("private-token.txt"))
            .is_err());
        assert!(pushed_tree.get_path(Path::new(SNAPSHOT_PATH)).is_ok());
    }

    #[test]
    fn failed_index_write_does_not_replace_the_working_snapshot() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let snapshot_path = backup.root.join(SNAPSHOT_PATH);
        let previous = b"previous local snapshot";
        fs::write(&snapshot_path, previous).unwrap();
        fs::write(backup.root.join("user-staged.txt"), "keep staged entry").unwrap();
        let mut index = backup.repo.index().unwrap();
        index.add_path(Path::new("user-staged.txt")).unwrap();
        index.write().unwrap();
        fs::create_dir(backup.repo.path().join("index.lock")).unwrap();

        assert!(backup.snapshot(SyncDocument::empty(), "must fail").is_err());
        assert_eq!(fs::read(snapshot_path).unwrap(), previous);
        assert!(backup
            .repo
            .index()
            .unwrap()
            .get_path(Path::new("user-staged.txt"), 0)
            .is_some());
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_rejects_symlink_without_replacing_it() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let snapshot_path = backup.root.join(SNAPSHOT_PATH);
        let target_path = dir.0.join("outside.json");
        fs::write(&target_path, b"outside data").unwrap();
        symlink(&target_path, &snapshot_path).unwrap();

        assert!(matches!(
            backup.snapshot(SyncDocument::empty(), "must reject symlink"),
            Err(SyncError::SnapshotPathNotRegular)
        ));
        assert!(fs::symlink_metadata(&snapshot_path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&target_path).unwrap(), b"outside data");
    }

    #[test]
    fn snapshot_respects_external_head_lock() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let _external_git_lock = HeadLock::acquire(&backup.repo).unwrap();

        assert!(matches!(
            backup.snapshot(SyncDocument::empty(), "must wait for git"),
            Err(SyncError::ConcurrentHeadChange)
        ));
    }

    #[test]
    fn detached_snapshot_respects_external_head_lock_before_touching_worktree() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let head = backup
            .snapshot(SyncDocument::empty(), "initial snapshot")
            .unwrap();
        backup.repo.set_head_detached(head).unwrap();
        let snapshot_path = backup.root.join(SNAPSHOT_PATH);
        let previous_file = fs::read(&snapshot_path).unwrap();
        let _external_git_lock = HeadLock::acquire(&backup.repo).unwrap();

        assert!(backup
            .snapshot(SyncDocument::empty(), "must wait for git")
            .is_err());
        assert_eq!(backup.repo.head().unwrap().target(), Some(head));
        assert_eq!(fs::read(snapshot_path).unwrap(), previous_file);
    }

    #[test]
    fn snapshot_and_sync_publish_detached_head() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup
            .repo
            .config()
            .unwrap()
            .set_bool("core.logAllRefUpdates", true)
            .unwrap();
        let first = backup
            .snapshot(SyncDocument::empty(), "first snapshot")
            .unwrap();
        backup.repo.set_head_detached(first).unwrap();

        let offline = backup
            .snapshot(SyncDocument::empty(), "offline detached snapshot")
            .unwrap();
        assert!(backup.repo.head_detached().unwrap());
        assert_eq!(backup.repo.head().unwrap().target(), Some(offline));
        assert!(backup
            .repo
            .reflog("HEAD")
            .unwrap()
            .iter()
            .any(|entry| entry.id_new() == offline
                && entry.message().unwrap_or_default() == "Synchronize WowType backup"));

        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        let synchronized = backup.synchronize("origin", true).unwrap().unwrap();
        assert!(backup.repo.head_detached().unwrap());
        assert_eq!(backup.repo.head().unwrap().target(), Some(synchronized));
        assert_eq!(remote.head().unwrap().target(), Some(synchronized));
        assert!(backup
            .repo
            .reflog("HEAD")
            .unwrap()
            .iter()
            .any(|entry| entry.id_new() == synchronized
                && entry.message().unwrap_or_default() == "Synchronize WowType backup"));
    }

    #[test]
    fn fetched_namespace_is_cleaned_when_head_lock_is_busy() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        backup
            .snapshot(SyncDocument::empty(), "initial snapshot")
            .unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        backup.synchronize("origin", true).unwrap();
        let keep_oid = remote.head().unwrap().target().unwrap();
        backup
            .repo
            .reference(
                "refs/remotes/wowtype-sync/keep/main",
                keep_oid,
                true,
                "unrelated fetch namespace",
            )
            .unwrap();
        let _external_git_lock = HeadLock::acquire(&backup.repo).unwrap();

        assert!(matches!(
            backup.synchronize("origin", true),
            Err(SyncError::ConcurrentHeadChange)
        ));
        let remaining = backup
            .repo
            .references_glob("refs/remotes/wowtype-sync/*")
            .unwrap()
            .map(|reference| reference.unwrap().name().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(remaining, ["refs/remotes/wowtype-sync/keep/main"]);
    }

    #[test]
    fn failed_head_update_rolls_back_snapshot_file_and_index_entry() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let snapshot_path = backup.root.join(SNAPSHOT_PATH);
        let previous = b"previous working snapshot";
        fs::write(&snapshot_path, previous).unwrap();
        let reference_lock = backup.repo.path().join("refs/heads/main.lock");
        fs::create_dir_all(reference_lock.parent().unwrap()).unwrap();
        fs::write(&reference_lock, "locked").unwrap();

        assert!(backup
            .snapshot(SyncDocument::empty(), "must roll back")
            .is_err());
        assert!(backup.repo.head().is_err());
        assert_eq!(fs::read(snapshot_path).unwrap(), previous);
        assert!(backup
            .repo
            .index()
            .unwrap()
            .get_path(Path::new(SNAPSHOT_PATH), 0)
            .is_none());
    }

    #[test]
    fn rejected_push_preserves_local_snapshot_and_head() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        let original = SyncDocument::empty();
        let head = backup.snapshot(original.clone(), "local").unwrap();
        let snapshot = fs::read(backup.root.join(SNAPSHOT_PATH)).unwrap();
        let lock = remote.path().join("refs/heads/main.lock");
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(lock, "locked").unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        assert!(backup.synchronize("origin", true).is_err());
        assert_eq!(backup.repo.head().unwrap().target(), Some(head));
        assert_eq!(backup.latest().unwrap(), Some(original));
        assert_eq!(fs::read(backup.root.join(SNAPSHOT_PATH)).unwrap(), snapshot);
        assert!(remote.head().is_err());
        assert!(backup
            .repo
            .references_glob("refs/wowtype-sync/push/*")
            .unwrap()
            .next()
            .is_none());
    }

    #[test]
    fn remote_without_snapshot_does_not_change_local_or_remote_head() {
        let dir = TestDir::new();
        let backup = BackupRepository::open(dir.0.join("local")).unwrap();
        let local_head = backup.snapshot(SyncDocument::empty(), "local").unwrap();
        let remote = Repository::init_bare(dir.0.join("remote.git")).unwrap();
        remote.set_head("refs/heads/main").unwrap();
        let tree_id = remote.treebuilder(None).unwrap().write().unwrap();
        let tree = remote.find_tree(tree_id).unwrap();
        let sig = signature().unwrap();
        let remote_head = remote
            .commit(Some("refs/heads/main"), &sig, &sig, "other", &tree, &[])
            .unwrap();
        backup
            .add_remote("origin", remote.path().to_str().unwrap(), true)
            .unwrap();
        assert!(matches!(
            backup.synchronize("origin", true),
            Err(SyncError::UnrelatedHistory(_))
        ));
        assert_eq!(backup.repo.head().unwrap().target(), Some(local_head));
        assert_eq!(remote.head().unwrap().target(), Some(remote_head));
    }
}
