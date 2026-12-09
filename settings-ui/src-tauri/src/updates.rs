use serde::Serialize;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
};

static CHECK_IN_PROGRESS: Mutex<()> = Mutex::new(());

#[cfg(any(target_os = "linux", test))]
fn linux_update_bridge_entry(script: &str) -> bool {
    script.starts_with("#!")
        && script.lines().any(|line| line == r#"    if sys.argv[1:2] == ["--settings-update-info"]:"#)
}

#[cfg(any(target_os = "linux", test))]
fn linux_update_bridge_marker(marker: &std::path::Path) -> bool {
    use std::io::Read;

    const VERSION: &[u8] = b"wowtype-config:1\n";
    if !marker.symlink_metadata().is_ok_and(|metadata| {
        metadata.is_file() && metadata.len() == VERSION.len() as u64
    }) {
        return false;
    }
    let mut contents = Vec::with_capacity(VERSION.len() + 1);
    std::fs::File::open(marker).is_ok_and(|file| {
        file.take((VERSION.len() + 1) as u64).read_to_end(&mut contents).is_ok()
            && contents == VERSION
    })
}

#[cfg(any(target_os = "linux", test))]
fn linux_update_bridge_at(path: &std::path::Path, nix_store: &std::path::Path) -> bool {
    let Ok(entry) = path.canonicalize() else { return false; };
    // Nix profiles link to the real, packaged launcher under the store.
    if entry.starts_with(nix_store)
        && entry.file_name().is_some_and(|name| name == "wowtype-config")
        && entry.parent().and_then(std::path::Path::file_name).is_some_and(|name| name == "bin")
        && linux_update_bridge_marker(&entry.with_file_name(".wowtype-config-update-bridge"))
    {
        return true;
    }
    std::fs::read_to_string(entry).is_ok_and(|script| linux_update_bridge_entry(&script))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCheck {
    installed: String,
    latest: String,
    prerelease: bool,
    newer: bool,
    can_install: bool,
    notes: String,
}

fn native_updater() -> Result<PathBuf, String> {
    #[cfg(target_os = "linux")]
    let candidates = [
        std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("wowtype-config")),
        Some(PathBuf::from("/usr/bin/wowtype-config")),
        Some(PathBuf::from("/usr/local/bin/wowtype-config")),
        Some(PathBuf::from("/run/current-system/sw/bin/wowtype-config")),
    ];
    #[cfg(target_os = "windows")]
    let candidates = [
        std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name("wowtype-settings.exe")),
        std::env::var_os("ProgramFiles")
            .map(|directory| PathBuf::from(directory).join("WowType/wowtype-settings.exe")),
    ];
    #[cfg(target_os = "macos")]
    let candidates = [
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home).join("Library/Input Methods/WowType.app/Contents/MacOS/WowType")
        }),
        Some(PathBuf::from(
            "/Library/Input Methods/WowType.app/Contents/MacOS/WowType",
        )),
    ];
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let candidates: [Option<PathBuf>; 0] = [];

    #[cfg(target_os = "windows")]
    let supports_update_bridge = |path: &PathBuf| {
        // Older Windows builds ignore the query argument and open their settings window.
        let marker: Vec<_> = "--settings-update-info"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::read(path)
            .is_ok_and(|bytes| bytes.windows(marker.len()).any(|part| part == marker))
    };
    #[cfg(target_os = "linux")]
    let supports_update_bridge = |path: &PathBuf| {
        // An old wowtype-config opens GTK for unknown flags. Check the entry point without running it.
        linux_update_bridge_at(path, std::path::Path::new("/nix/store"))
    };
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let supports_update_bridge = |_: &PathBuf| true;

    candidates
        .into_iter()
        .flatten()
        .find(|path| path.is_file() && supports_update_bridge(path))
        .ok_or_else(|| "updater-unavailable".into())
}

fn quiet_command(path: &std::path::Path) -> Command {
    let mut command = Command::new(path);
    command.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn read_update_info(path: &std::path::Path, action: &str) -> Result<String, String> {
    let result = quiet_command(path)
        .args(["--settings-update-info", action])
        .output()
        .map_err(|_| "updater-unavailable")?;
    if !result.status.success() {
        return Err("update-check-failed".into());
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

#[tauri::command]
pub(crate) async fn installed_version() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let version = read_update_info(&native_updater()?, "version")?;
        let version = version.trim();
        Ok(version.to_owned())
    })
    .await
    .map_err(|_| "updater-unavailable")?
}

#[tauri::command]
pub(crate) async fn check_for_update(beta: bool) -> Result<UpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _check = CHECK_IN_PROGRESS
            .try_lock()
            .map_err(|_| "update-in-progress")?;
        wowtype_platform_policy::ensure_network_allowed().map_err(|_| "update-offline")?;
        let response = read_update_info(&native_updater()?, if beta { "beta" } else { "stable" })?;
        let mut fields = response.splitn(6, '\n');
        let installed = fields.next().unwrap_or_default().trim().to_owned();
        let latest = fields
            .next()
            .filter(|field| !field.trim().is_empty())
            .ok_or("update-check-failed")?
            .trim()
            .to_owned();
        let mut flag = || match fields.next().map(str::trim) {
            Some("1") => Ok(true),
            Some("0") => Ok(false),
            _ => Err("update-check-failed"),
        };
        let prerelease = flag()?;
        let newer = flag()?;
        let can_install = flag()?;
        let notes = fields.next().unwrap_or_default().trim().to_owned();
        Ok(UpdateCheck {
            installed,
            latest,
            prerelease,
            newer,
            can_install,
            notes,
        })
    })
    .await
    .map_err(|_| "update-check-failed")?
}

fn open_native_update_installer() -> Result<(), String> {
    wowtype_platform_policy::ensure_network_allowed().map_err(|_| "update-offline")?;
    let updater = native_updater()?;
    #[cfg(target_os = "linux")]
    let mut command = {
        read_update_info(&updater, "version")?;
        let mut command = quiet_command(&updater);
        command.args(["--page", "update"]);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = quiet_command(&updater);
        command.arg("--update");
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let bundle = updater.ancestors().nth(3).ok_or("updater-unavailable")?;
        let mut command = quiet_command(std::path::Path::new("/usr/bin/open"));
        command
            .args(["-n"])
            .arg(bundle)
            .args(["--args", "--settings", "general"]);
        command
    };
    command
        .stdout(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| "updater-unavailable".into())
}

#[tauri::command]
pub(crate) async fn open_update_installer() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(open_native_update_installer)
        .await
        .map_err(|_| "updater-unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_version_query_requires_a_supported_entry_point() {
        let current = include_str!("../../../settings/wowtype-config");
        assert!(linux_update_bridge_entry(current));
        assert!(linux_update_bridge_entry(&current.replacen("/usr/bin/python3", "/nix/store/python/bin/python3", 1)));
        assert!(!linux_update_bridge_entry(
            "#!/usr/bin/python3\n# --settings-update-info is not supported\napp.run()\n"
        ));
        let legacy = current.replace("--settings-update-info", "--not-a-supported-argument");
        assert!(!linux_update_bridge_entry(&legacy));
    }

    #[test]
    fn linux_update_bridge_accepts_the_versioned_nix_wrapper() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let bin = root.join("abc-wowtype").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join("wowtype-config");
        let marker = bin.join(".wowtype-config-update-bridge");
        std::fs::write(&launcher, b"\x7fELF\0").unwrap();
        assert!(!linux_update_bridge_at(&launcher, &root));
        std::fs::write(&marker, "wowtype-config:2\n").unwrap();
        assert!(!linux_update_bridge_at(&launcher, &root));
        std::fs::write(&marker, "wowtype-config:1\nextra data").unwrap();
        assert!(!linux_update_bridge_at(&launcher, &root));
        std::fs::write(&marker, "wowtype-config:1\n").unwrap();
        assert!(linux_update_bridge_at(&launcher, &root));
        assert!(!linux_update_bridge_at(&launcher, &root.join("unrelated")));
        #[cfg(unix)]
        {
            let profile = tempfile::tempdir().unwrap();
            let link = profile.path().join("wowtype-config");
            std::os::unix::fs::symlink(&launcher, &link).unwrap();
            assert!(linux_update_bridge_at(&link, &root));

            let copied_marker = profile.path().join("marker");
            std::fs::rename(&marker, &copied_marker).unwrap();
            std::os::unix::fs::symlink(&copied_marker, &marker).unwrap();
            assert!(!linux_update_bridge_at(&launcher, &root));
        }
    }
}
