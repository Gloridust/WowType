//! 本机同步互斥锁。
//!
//! 用 create-new 锁文件，不引入 flock 或平台依赖：文件内容是 `{token, pid, at_ms}`。
//! 超过 10 分钟没更新的锁视为上一个进程被杀留下的，删掉重试。`Drop` 只在 token
//! 匹配时删除，避免接管过期锁之后又把别人的新锁删掉。

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::datasync::state::{create_private_dir, now_ms};
use wowtype_sync::crypto::{hex_encode, random};

/// 锁超过这么久没更新就当持有进程已经死了。
const STALE: Duration = Duration::from_secs(10 * 60);
const STALE_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Deserialize, Serialize)]
struct LockInfo {
    token: String,
    pid: u32,
    at_ms: u64,
}

/// 持有的锁；`Drop` 时自动释放。
pub struct FileLock {
    path: PathBuf,
    token: String,
}

impl FileLock {
    /// 本次持有的随机 token（写进锁文件，用来确认 `Drop` 删的是自己的锁）。
    pub fn token(&self) -> &str {
        &self.token
    }

    /// 锁文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 把 `at_ms` 刷新成现在。长时间运行的同步要定期调用，否则超过 10 分钟会被当成
    /// 死进程留下的锁接管。锁已经被别人接管（token 不匹配）时返回错误，调用方应中止。
    pub fn refresh(&self) -> Result<(), String> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .map_err(|err| format!("打开锁文件 {}：{err}", self.path.display()))?;
        let mut text = String::new();
        file.read_to_string(&mut text)
            .map_err(|err| format!("读取锁文件 {}：{err}", self.path.display()))?;
        let info: LockInfo = serde_json::from_str(&text)
            .map_err(|err| format!("锁文件 {} 内容坏了：{err}", self.path.display()))?;
        if info.token != self.token {
            return Err(format!("锁已被其他进程接管（{}）", self.path.display()));
        }
        let bytes = serde_json::to_vec(&LockInfo {
            token: self.token.clone(),
            pid: std::process::id(),
            at_ms: now_ms(),
        })
        .map_err(|err| format!("序列化锁：{err}"))?;
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.set_len(0))
            .and_then(|_| file.write_all(&bytes))
            .and_then(|_| file.sync_all())
            .map_err(|err| format!("刷新锁文件 {}：{err}", self.path.display()))?;
        // 写回后再读路径确认期间没被替换（被替换时我们写的是已经 unlink 的旧 inode）。
        if read_token(&self.path).as_deref() != Some(self.token.as_str()) {
            return Err(format!(
                "刷新锁时锁文件已被其他进程替换（{}）",
                self.path.display()
            ));
        }
        Ok(())
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return;
        };
        let Ok(info) = serde_json::from_str::<LockInfo>(&text) else {
            return;
        };
        // 只删自己的锁：等待期间锁可能已经过期被别人接管。
        if info.token == self.token {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 取锁：最多等 `wait`。锁存在且没超过 10 分钟就继续等；过期则删掉重试。
pub fn acquire(path: &Path, wait: Duration) -> Result<FileLock, String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            create_private_dir(dir)?;
        }
    }
    let deadline = Instant::now().checked_add(wait);
    loop {
        match try_acquire(path) {
            Ok(lock) => return Ok(lock),
            Err(TryLock::Busy) => {
                let now = Instant::now();
                let Some(deadline) = deadline else {
                    return Err(busy(path));
                };
                if now >= deadline {
                    return Err(busy(path));
                }
                std::thread::sleep(Duration::from_millis(5).min(deadline - now));
            }
            Err(TryLock::Failed(message)) => return Err(message),
        }
    }
}

fn busy(path: &Path) -> String {
    format!("另一个同步正在进行（锁文件 {}）", path.display())
}

enum TryLock {
    Busy,
    Failed(String),
}

/// 试一次：create-new 成功就拿到；已存在且过期就删掉重试。
fn try_acquire(path: &Path) -> Result<FileLock, TryLock> {
    let mut stale_retries = 0;
    let mut verify_retries = 0;
    loop {
        match create_lock(path) {
            Ok(lock) => {
                // create-new 和返回之间还有一个极小的窗口可能被接管：读回来确认还是自己的。
                if read_token(path).as_deref() == Some(lock.token.as_str()) {
                    return Ok(lock);
                }
                // token 不匹配时 Drop 不会删别人的锁。
                drop(lock);
                verify_retries += 1;
                if verify_retries >= 3 {
                    return Err(TryLock::Failed(format!(
                        "锁文件 {} 创建后被其他进程替换",
                        path.display()
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                // 判断过期时顺手留下当时的内容；删之前再读一次，内容变了说明别人
                // 已经接管或刷新，绝不能按旧判断删掉新锁。
                let Some(stale) = stale_snapshot(path) else {
                    return Err(TryLock::Busy);
                };
                if stale_retries >= 3 {
                    return Err(TryLock::Failed(format!(
                        "无法接管过期锁文件 {}",
                        path.display()
                    )));
                }
                stale_retries += 1;
                remove_if_unchanged(path, &stale);
            }
            Err(err) => {
                return Err(TryLock::Failed(format!(
                    "创建锁文件 {}：{err}",
                    path.display()
                )));
            }
        }
    }
}

/// 读锁文件的 token；文件不存在或内容坏了返回 `None`。
fn read_token(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<LockInfo>(&text)
        .ok()
        .map(|info| info.token)
}

/// 判断锁是否过期，过期时返回当时文件内容的快照（供删除前重新比对）。
fn stale_snapshot(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let stale = match serde_json::from_slice::<LockInfo>(&bytes) {
        Ok(info) => now_ms().saturating_sub(info.at_ms) > STALE_MS,
        // 刚建好还没写完、或内容坏了：按文件年龄判断，避免永远卡住。
        Err(_) => std::fs::metadata(path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age > STALE),
    };
    stale.then_some(bytes)
}

/// 只有内容还是判断过期时看到的那一份才删；返回是否真的删掉。
fn remove_if_unchanged(path: &Path, stale: &[u8]) -> bool {
    let Ok(current) = std::fs::read(path) else {
        return false;
    };
    if current != stale {
        return false;
    }
    std::fs::remove_file(path).is_ok()
}

fn create_lock(path: &Path) -> std::io::Result<FileLock> {
    let token = hex_encode(&random::<16>());
    let info = LockInfo {
        token: token.clone(),
        pid: std::process::id(),
        at_ms: now_ms(),
    };
    let bytes = serde_json::to_vec(&info)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let mut file = open_new(path)?;
    if let Err(err) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(err);
    }
    Ok(FileLock {
        path: path.to_path_buf(),
        token,
    })
}

#[cfg(unix)]
fn open_new(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_new(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("wowtype-datasync-lock-{}-{n}", std::process::id()));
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

    fn write_lock(path: &Path, token: &str, at_ms: u64) {
        let info = LockInfo {
            token: token.into(),
            pid: 999,
            at_ms,
        };
        std::fs::write(path, serde_json::to_vec(&info).unwrap()).unwrap();
    }

    #[test]
    fn lock_excludes_then_takes_stale() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        assert!(path.exists());
        assert!(acquire(&path, Duration::from_millis(10)).is_err());
        drop(lock);
        assert!(!path.exists(), "释放后锁文件应该删掉");
        assert!(acquire(&path, Duration::ZERO).is_ok());
    }

    #[test]
    fn stale_lock_is_taken_over() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let old = now_ms().saturating_sub(STALE_MS + 1000);
        write_lock(&path, "dead-process", old);
        let lock = acquire(&path, Duration::ZERO).unwrap();
        assert_ne!(lock.token(), "dead-process");
        // 文件已被我们的锁替换。
        let loaded: LockInfo = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(loaded.token, lock.token());
        assert_eq!(loaded.pid, std::process::id());
    }

    #[test]
    fn malformed_old_lock_is_taken_over() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        std::fs::write(&path, "半个 JSON").unwrap();
        // 内容读不懂时按文件年龄判断：改成 11 分钟前。
        let old = std::time::SystemTime::now() - Duration::from_secs(11 * 60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(acquire(&path, Duration::ZERO).is_ok());
    }

    #[test]
    fn refresh_prevents_stale_takeover() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        // 模拟锁已经放了 11 分钟：按旧判断会被当成死进程留下的。
        write_lock(
            &path,
            lock.token(),
            now_ms().saturating_sub(STALE_MS + 1000),
        );
        assert!(stale_snapshot(&path).is_some());
        lock.refresh().unwrap();
        assert!(stale_snapshot(&path).is_none(), "刷新后不该再是过期锁");
        assert!(
            acquire(&path, Duration::ZERO).is_err(),
            "刷新后不能被别的进程接管"
        );
        // 原来的持有者仍然有效，可以继续刷新。
        lock.refresh().unwrap();
    }

    #[test]
    fn refresh_fails_after_takeover() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        write_lock(&path, "someone-else", now_ms());
        assert!(lock.refresh().is_err(), "token 不匹配要报错");
        drop(lock);
        assert_eq!(read_token(&path).as_deref(), Some("someone-else"));
    }

    #[test]
    fn takeover_only_removes_the_lock_it_judged_stale() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let old = now_ms().saturating_sub(STALE_MS + 1000);
        write_lock(&path, "dead-process", old);
        let stale = stale_snapshot(&path).unwrap();
        // 另一个进程抢先接管，内容已经变了：不能按旧判断删。
        write_lock(&path, "winner", now_ms());
        assert!(!remove_if_unchanged(&path, &stale));
        assert_eq!(read_token(&path).as_deref(), Some("winner"));

        // 内容没变时才删。
        write_lock(&path, "dead-again", old);
        let stale = stale_snapshot(&path).unwrap();
        assert!(remove_if_unchanged(&path, &stale));
        assert!(!path.exists());
    }

    #[test]
    fn own_token_is_visible_after_acquire() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        assert_eq!(read_token(&path).as_deref(), Some(lock.token()));
    }

    #[cfg(unix)]
    #[test]
    fn acquire_creates_config_dir_0700() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Temp::new();
        let config = dir.join("config");
        let path = config.join("webdav.lock");
        let _lock = acquire(&path, Duration::ZERO).unwrap();
        let mode = std::fs::metadata(&config).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn drop_only_removes_own_lock() {
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        // 模拟锁被别人接管：token 已经换了。
        write_lock(&path, "someone-else", now_ms());
        drop(lock);
        assert!(path.exists(), "token 不匹配时不能删别人的锁");
    }

    #[cfg(unix)]
    #[test]
    fn lock_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Temp::new();
        let path = dir.join("webdav.lock");
        let lock = acquire(&path, Duration::ZERO).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        drop(lock);
    }
}
