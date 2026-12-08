//! Shared platform capability policy used before WowType initializes network
//! clients, listeners, credential access, or network-capable child processes.

use std::fmt;

pub const OFFLINE_MODE_MESSAGE: &str =
    "此操作系统按 WowType 产品策略运行于强制离线模式，联网功能不可用";

/// Whether WowType may use network features on the current host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkPolicy {
    Allowed,
    OfflineRequired,
}

impl NetworkPolicy {
    /// Reads the host's platform identity. Runtime environment variables are
    /// deliberately not consulted, so old settings cannot override policy.
    pub fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self::from_os_release_reader(
                |path| std::fs::read_to_string(path).ok(),
                has_recognized_vendor_marker,
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self::Allowed
        }
    }

    pub const fn allows_network(self) -> bool {
        matches!(self, Self::Allowed)
    }

    pub fn ensure_network(self) -> Result<(), OfflineMode> {
        if self.allows_network() {
            Ok(())
        } else {
            Err(OfflineMode)
        }
    }

    fn from_os_release_contents(
        primary: Option<&str>,
        fallback: Option<&str>,
        recognized_vendor_marker: bool,
    ) -> Self {
        if primary.or(fallback).is_some_and(requires_offline_from_os_release)
            || recognized_vendor_marker
        {
            Self::OfflineRequired
        } else {
            // A missing/unreadable identity file alone does not identify a
            // Chinese distribution; official packages can also build this
            // crate with an explicit trusted target policy in the future.
            Self::Allowed
        }
    }

    fn from_os_release_reader(
        mut read: impl FnMut(&str) -> Option<String>,
        has_marker: impl FnOnce() -> bool,
    ) -> Self {
        let primary = read("/etc/os-release");
        let fallback = if primary.is_none() {
            read("/usr/lib/os-release")
        } else {
            None
        };
        Self::from_os_release_contents(
            primary.as_deref(),
            fallback.as_deref(),
            has_marker(),
        )
    }
}

/// Convenience gate for production call sites.
pub fn ensure_network_allowed() -> Result<(), OfflineMode> {
    NetworkPolicy::current().ensure_network()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OfflineMode;

impl fmt::Display for OfflineMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(OFFLINE_MODE_MESSAGE)
    }
}

impl std::error::Error for OfflineMode {}

/// Uses exact distro IDs; ID_LIKE is intentionally ignored because Ubuntu,
/// Debian, and Fedora derivatives must not be blocked by an ancestor ID.
pub fn requires_offline_from_os_release(contents: &str) -> bool {
    let id = value(contents, "ID")
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        id.as_str(),
        "uos"
            | "uniontech"
            | "uniontechos"
            | "deepin"
            | "kylin"
            | "kylin-desktop"
            | "openkylin"
            | "ubuntukylin"
            | "ubuntu-kylin"
    ) || (id == "ubuntu" && is_ubuntu_kylin(contents))
}

fn is_ubuntu_kylin(contents: &str) -> bool {
    ["NAME", "PRETTY_NAME", "FULL_NAME"]
        .into_iter()
        .filter_map(|key| value(contents, key))
        .map(|name| name.to_ascii_lowercase())
        .any(|name| name == "ubuntu kylin" || name.starts_with("ubuntu kylin "))
}

fn value(contents: &str, wanted: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let (key, raw) = line.split_once('=')?;
        if key != wanted {
            return None;
        }
        Some(unquote(raw.trim()))
    })
}

fn unquote(raw: &str) -> String {
    if raw.len() >= 2 {
        let first = raw.as_bytes()[0];
        let last = raw.as_bytes()[raw.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return raw[1..raw.len() - 1].to_string();
        }
    }
    raw.to_string()
}

#[cfg(target_os = "linux")]
fn has_recognized_vendor_marker() -> bool {
    let vendor_file = [
        "/etc/deepin-version",
        "/etc/kylin-release",
        "/etc/.kyinfo",
        "/etc/uos-release",
        "/etc/uniontechos-release",
    ]
    .into_iter()
    .any(|path| std::path::Path::new(path).exists());
    vendor_file || std::fs::read_to_string("/etc/lsb-release").is_ok_and(|lsb| {
        let id = value(&lsb, "DISTRIB_ID").unwrap_or_default().to_ascii_lowercase();
        let name = value(&lsb, "DISTRIB_DESCRIPTION").unwrap_or_default().to_ascii_lowercase();
        matches!(id.as_str(), "ubuntukylin" | "ubuntu-kylin")
            || name == "ubuntu kylin"
            || name.starts_with("ubuntu kylin ")
    })
}

#[cfg(not(target_os = "linux"))]
fn has_recognized_vendor_marker() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_exact_chinese_distribution_ids() {
        for id in [
            "uos",
            "uniontechos",
            "deepin",
            "kylin",
            "openkylin",
            "ubuntukylin",
            "ubuntu-kylin",
        ] {
            assert!(
                requires_offline_from_os_release(&format!("ID={id}\n")),
                "{id}"
            );
        }
    }

    #[test]
    fn blocks_ubuntu_kylin_brand_without_blocking_ubuntu() {
        assert!(requires_offline_from_os_release(
            "ID=ubuntu\nNAME=\"Ubuntu Kylin\"\n"
        ));
        assert!(!requires_offline_from_os_release(
            "ID=ubuntu\nNAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n"
        ));
    }

    #[test]
    fn falls_back_to_usr_lib_os_release_when_etc_file_is_missing() {
        assert_eq!(
            NetworkPolicy::from_os_release_contents(None, Some("ID=deepin\n"), false),
            NetworkPolicy::OfflineRequired
        );
        assert_eq!(
            NetworkPolicy::from_os_release_contents(None, Some("ID=ubuntu\n"), true),
            NetworkPolicy::OfflineRequired
        );
        assert_eq!(
            NetworkPolicy::from_os_release_contents(
                Some("ID=ubuntu\n"),
                Some("ID=deepin\n"),
                false
            ),
            NetworkPolicy::Allowed
        );
    }

    #[test]
    fn production_reader_checks_usr_lib_after_missing_etc_release() {
        let mut paths = Vec::new();
        let policy = NetworkPolicy::from_os_release_reader(
            |path| {
                paths.push(path.to_owned());
                (path == "/usr/lib/os-release").then(|| "ID=uos\n".to_owned())
            },
            || false,
        );
        assert_eq!(policy, NetworkPolicy::OfflineRequired);
        assert_eq!(paths, ["/etc/os-release", "/usr/lib/os-release"]);

        let policy = NetworkPolicy::from_os_release_reader(
            |path| (path == "/usr/lib/os-release").then(|| "ID=ubuntu\n".to_owned()),
            || true,
        );
        assert_eq!(
            policy,
            NetworkPolicy::OfflineRequired,
            "recognized vendor markers still apply when the readable fallback ID is unknown"
        );
    }

    #[test]
    fn recognized_vendor_marker_overrides_a_generic_primary_release_id() {
        assert_eq!(
            NetworkPolicy::from_os_release_reader(
                |path| (path == "/etc/os-release").then(|| "ID=ubuntu\n".to_owned()),
                || true,
            ),
            NetworkPolicy::OfflineRequired,
        );
    }

    #[test]
    fn does_not_infer_from_id_like_or_architecture() {
        for contents in [
            "ID=ubuntu\nID_LIKE=deepin\n",
            "ID=debian\nID_LIKE=uos\n",
            "ID=fedora\nID_LIKE=kylin\n",
            "ID=ubuntu\nARCH=loongarch64\n",
        ] {
            assert!(!requires_offline_from_os_release(contents), "{contents}");
        }
    }

    #[test]
    fn quoted_values_and_comments_are_parsed_without_shell_evaluation() {
        assert!(requires_offline_from_os_release(
            "# ID=ubuntu\nID=\"UOS\"\nPRETTY_NAME=\"$HOME\"\n"
        ));
        assert!(!requires_offline_from_os_release(
            "# ID=uos\nID=ubuntu # ordinary Linux\n"
        ));
    }
}
