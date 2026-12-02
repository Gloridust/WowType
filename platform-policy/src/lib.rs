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
            match std::fs::read_to_string("/etc/os-release") {
                Ok(contents) => policy_from_os_release(&contents, has_recognized_vendor_marker()),
                Err(_) if has_recognized_vendor_marker() => Self::OfflineRequired,
                // A missing/unreadable identity file alone does not identify a
                // Chinese distribution; official packages can also build this
                // crate with an explicit trusted target policy in the future.
                Err(_) => Self::Allowed,
            }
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
}

fn policy_from_os_release(contents: &str, has_vendor_marker: bool) -> NetworkPolicy {
    if requires_offline_from_os_release(contents) || has_vendor_marker {
        NetworkPolicy::OfflineRequired
    } else {
        NetworkPolicy::Allowed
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
    [
        "/etc/deepin-version",
        "/etc/kylin-release",
        "/etc/.kyinfo",
        "/etc/uos-release",
        "/etc/uniontechos-release",
    ]
    .into_iter()
    .any(|path| std::path::Path::new(path).exists())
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
    fn recognized_vendor_marker_blocks_unknown_readable_distribution() {
        assert_eq!(
            policy_from_os_release("ID=unknown-linux\n", true),
            NetworkPolicy::OfflineRequired
        );
        assert_eq!(
            policy_from_os_release("ID=ubuntu\n", false),
            NetworkPolicy::Allowed
        );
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
