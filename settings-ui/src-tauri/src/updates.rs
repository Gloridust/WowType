use serde::Serialize;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Mutex,
};

static CHECK_IN_PROGRESS: Mutex<()> = Mutex::new(());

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
    #[cfg(not(target_os = "windows"))]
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

fn read_update_info(action: &str) -> Result<String, String> {
    let result = quiet_command(&native_updater()?)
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
        let version = read_update_info("version")?;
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
        let response = read_update_info(if beta { "beta" } else { "stable" })?;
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

#[tauri::command]
pub(crate) fn open_update_installer() -> Result<(), String> {
    wowtype_platform_policy::ensure_network_allowed().map_err(|_| "update-offline")?;
    let updater = native_updater()?;
    #[cfg(target_os = "linux")]
    let mut command = {
        // Older settings executables may lack the policy check on their native update page.
        read_update_info("version")?;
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
