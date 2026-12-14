//! 同步临时工作区与原子安装。
//!
//! 每次同步在 `<data_dir>/sync_tmp/<category>-<pid>-<ms>/` 下工作：
//! `downloads/` 放下载的密文，`merged/` 放合并后的明文，`previous/` 放安装前的旧文件。
//! 合并结果经校验后用 [`crate::fsutil::write_atomic`] 逐个安装，不会留下半截文件。
//! 成功时删掉明文和本次下载的密文，只留 `previous/` 供用户手动回滚；失败时只删
//! `merged/`，保留密文和日志。启动时清理一天前的残留运行目录。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::datasync::state::now_ms;
use crate::fsutil::write_atomic;

/// 运行目录放了这么久还在，就是被杀掉的同步留下的。
const STALE_RUN: Duration = Duration::from_secs(24 * 60 * 60);

/// 一次同步的临时工作区。
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// 在 `data_dir/sync_tmp` 下新建本次运行目录；顺手清理超过一天的旧目录。
    pub fn new(data_dir: &Path, category: &str) -> Result<Self, String> {
        let tmp = data_dir.join("sync_tmp");
        create_private_dir(&tmp)?;
        let name = format!("{category}-{}-{}", std::process::id(), now_ms());
        cleanup(&tmp, &name);
        let root = tmp.join(&name);
        create_private_dir(&root)?;
        for sub in ["downloads", "merged", "previous"] {
            create_private_dir(&root.join(sub))?;
        }
        Ok(Self { root })
    }

    /// 工作区根下的路径。
    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// 下载的密文快照。
    pub fn download(&self, name: &str) -> PathBuf {
        self.root.join("downloads").join(name)
    }

    /// 合并后的明文数据文件。
    pub fn merged(&self, name: &str) -> PathBuf {
        self.root.join("merged").join(name)
    }

    /// 安装前的旧文件副本。
    pub fn previous(&self, name: &str) -> PathBuf {
        self.root.join("previous").join(name)
    }

    /// 收尾：总是删掉明文 `merged/`；成功时再删下载的密文，并清理更早的运行目录。
    pub fn finish(&self, success: bool) {
        let _ = std::fs::remove_dir_all(self.root.join("merged"));
        if success {
            let _ = std::fs::remove_dir_all(self.root.join("downloads"));
            if let Some(tmp) = self.root.parent() {
                remove_other_runs(tmp, &self.root);
            }
        }
    }
}

/// 把 `bytes` 原子安装到 `target`：先备份旧文件到 `previous/<name>`，再整份替换。
///
/// `write_atomic` 失败时 `target` 保持原样（可能已经多了一份 `previous/` 备份）。
pub fn install(
    workspace: &Workspace,
    target: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let previous = workspace.previous(name);
    if target.exists() {
        if let Some(dir) = previous.parent() {
            create_private_dir(dir)?;
        }
        std::fs::copy(target, &previous)
            .map_err(|err| format!("备份 {} 到 {}：{err}", target.display(), previous.display()))?;
    }
    write_atomic(target, bytes).map_err(|err| format!("安装 {}：{err}", target.display()))
}

/// 建目录并确保权限 0700（已经存在的也收紧）。
fn create_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|err| format!("创建 {}：{err}", dir.display()))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("设置 {} 权限：{err}", dir.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir).map_err(|err| format!("创建 {}：{err}", dir.display()))
    }
}

/// 启动清理：删掉 `sync_tmp` 下超过 24 小时、且不是本次运行目录的残留。
fn cleanup(tmp: &Path, own: &str) {
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy() == own {
            continue;
        }
        let path = entry.path();
        if is_old(&path) {
            remove_entry(&path);
        }
    }
}

/// 成功收尾：只留本次运行的 `previous/`，更早的运行目录直接删掉。
fn remove_other_runs(tmp: &Path, own: &Path) {
    let own = own
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == own {
            continue;
        }
        remove_entry(&entry.path());
    }
}

fn is_old(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > STALE_RUN)
}

/// 删一个路径：目录（含符号链接指向的目录名本身）用 remove_dir_all，别的不跟随链接。
fn remove_entry(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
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
                .join(format!("wowtype-datasync-apply-{}-{n}", std::process::id()));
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

    #[test]
    fn workspace_install_is_atomic_and_cleans() {
        let dir = Temp::new();
        let ws = Workspace::new(&dir, "dict").unwrap();
        let target = dir.join("user.tsv");
        std::fs::write(&target, b"old").unwrap();
        install(&ws, &target, "user.tsv", b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(ws.previous("user.tsv").exists());
        assert_eq!(std::fs::read(ws.previous("user.tsv")).unwrap(), b"old");
        ws.finish(true);
        assert!(!ws.merged("user.tsv").exists());
        assert!(!ws.root.join("merged").exists());
        assert!(!ws.root.join("downloads").exists());
        assert!(ws.root.join("previous").exists(), "成功也保留回滚副本");
    }

    #[test]
    fn install_failure_leaves_target_untouched() {
        let dir = Temp::new();
        let ws = Workspace::new(&dir, "dict").unwrap();
        let target = dir.join("user.tsv");
        std::fs::write(&target, b"old").unwrap();
        // fsutil::write_atomic 先在目标目录建 `.<name>.<pid>.tmp`；把它占成目录，
        // 写入必定失败，而旧 target 不该被动过。
        let tmp = dir.join(format!(".user.tsv.{}.tmp", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        let err = install(&ws, &target, "user.tsv", b"new").unwrap_err();
        assert!(err.contains("user.tsv"), "{err}");
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read(ws.previous("user.tsv")).unwrap(), b"old");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn install_without_existing_target_creates_no_previous() {
        let dir = Temp::new();
        let ws = Workspace::new(&dir, "config").unwrap();
        let target = dir.join("wowtype.conf");
        install(&ws, &target, "wowtype.conf", b"a=1\n").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"a=1\n");
        assert!(!ws.previous("wowtype.conf").exists());
    }

    #[test]
    fn finish_failure_drops_plaintext_but_keeps_ciphertext() {
        let dir = Temp::new();
        let ws = Workspace::new(&dir, "dict").unwrap();
        std::fs::write(ws.download("a.wts"), b"cipher").unwrap();
        std::fs::write(ws.merged("user.tsv"), b"plain").unwrap();
        ws.finish(false);
        assert!(!ws.root.join("merged").exists(), "失败要删明文");
        assert_eq!(std::fs::read(ws.download("a.wts")).unwrap(), b"cipher");
        assert!(ws.root.join("downloads").exists());
    }

    #[test]
    fn successful_finish_keeps_only_the_latest_previous() {
        let dir = Temp::new();
        let old_run = dir.join("sync_tmp").join("dict-1-1");
        std::fs::create_dir_all(old_run.join("previous")).unwrap();
        std::fs::write(old_run.join("previous").join("user.tsv"), b"older").unwrap();

        let ws = Workspace::new(&dir, "dict").unwrap();
        ws.finish(true);
        assert!(!old_run.exists(), "成功后只留最近一次 previous");
        assert!(ws.root.join("previous").exists());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_dirs_are_0700() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Temp::new();
        let ws = Workspace::new(&dir, "dict").unwrap();
        for path in [
            dir.join("sync_tmp"),
            ws.root.clone(),
            ws.root.join("downloads"),
            ws.root.join("merged"),
            ws.root.join("previous"),
        ] {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{} 应该是 0700", path.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn stale_runs_are_cleaned_on_start_but_fresh_ones_are_kept() {
        let dir = Temp::new();
        let tmp = dir.join("sync_tmp");
        let stale = tmp.join("dict-1-1");
        let fresh = tmp.join("dict-2-2");
        std::fs::create_dir_all(stale.join("merged")).unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(stale.join("merged").join("user.tsv"), b"plain").unwrap();
        // 把旧运行目录的修改时间调到两天前。
        let two_days = SystemTime::now() - Duration::from_secs(48 * 60 * 60);
        std::fs::File::open(&stale)
            .unwrap()
            .set_modified(two_days)
            .unwrap();

        let _ws = Workspace::new(&dir, "dict").unwrap();
        assert!(!stale.exists(), "超过一天的残留要清掉");
        assert!(fresh.exists(), "一天的保留");
    }
}
