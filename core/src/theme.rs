//! 跨平台候选窗主题策略与应用覆盖解析。

fn trim(value: &str) -> &str {
    value.trim_matches(|ch| ch == ' ' || ch == '\t')
}

fn equal_ascii_case(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

fn light_value(value: &str) -> bool {
    matches!(value, "Light" | "浅色" | "淺色")
}

fn dark_value(value: &str) -> bool {
    matches!(value, "Dark" | "深色")
}

/// 按应用覆盖格式分段。分号可出现在双引号包围的路径中；未闭合引号只使该项无效，
/// 下一个分号仍可恢复后续规则。
fn entries(input: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= input.len() {
            return None;
        }
        let rest = &input[start..];
        let (search, valid) = match rest.trim_start_matches([' ', '\t']).strip_prefix('"') {
            Some(quoted_path) => match quoted_path.split_once('"') {
                Some((_, tail)) if trim(tail).starts_with('=') => (tail, true),
                _ => (rest, false),
            },
            None => (rest, true),
        };
        let end = search
            .find(';')
            .map_or(rest.len(), |offset| rest.len() - search.len() + offset);
        start = (start + end + 1).min(input.len());
        Some((&rest[..end], valid))
    })
}

fn split_rule(item: &str) -> Option<(&str, &str)> {
    let (path, value) = item.rsplit_once('=')?;
    let path = trim(path);
    let path = if path.len() >= 2 && path.starts_with('"') && path.ends_with('"') {
        &path[1..path.len() - 1]
    } else {
        path
    };
    Some((path, trim(value)))
}

pub(crate) fn application_override(overrides: &str, application: &str) -> Option<bool> {
    if application.is_empty() {
        return None;
    }
    for (item, well_formed) in entries(overrides) {
        if !well_formed {
            continue;
        }
        let Some((path, value)) = split_rule(item) else {
            continue;
        };
        if !equal_ascii_case(path, application) {
            continue;
        }
        if light_value(value) {
            return Some(false);
        }
        if dark_value(value) {
            return Some(true);
        }
    }
    None
}

/// Set or clear a rule while preserving other applications and the existing syntax.
/// Bundle identifiers use the same key syntax as executable paths.
pub(crate) fn set_application_override(
    overrides: &str, application: &str, dark: Option<bool>,
) -> Option<String> {
    if application.is_empty() || application.contains(['"', '\r', '\n']) {
        return None;
    }
    let mut rules = entries(overrides)
        .filter_map(|(rule, valid)| {
            let matches = valid && split_rule(rule)
                .is_some_and(|(name, _)| equal_ascii_case(name, application));
            (!matches && !rule.is_empty()).then_some(rule)
        })
        .collect::<Vec<_>>()
        .join(";");
    if let Some(dark) = dark {
        if !rules.is_empty() {
            rules.push(';');
        }
        let value = if dark { "Dark" } else { "Light" };
        rules.push_str(&format!("\"{application}\"={value}"));
    }
    Some(rules)
}

/// 原生层仅在主题模式可能使用应用路径时查询输入上下文。
pub fn needs_application_context(mode: &str, overrides: &str) -> bool {
    mode == "Auto" && !overrides.is_empty()
}

/// 解析候选窗主题。`Auto` 是历史配置值，含义为跟随当前应用；`System` 忽略应用覆盖。
/// 手动应用覆盖优先，其次是可用的应用主题，再回退系统主题，最后使用配置默认值。
pub fn candidate_dark(
    mode: &str,
    fallback: &str,
    overrides: &str,
    application: &str,
    application_dark: Option<bool>,
    system_dark: Option<bool>,
) -> bool {
    match mode {
        "Light" => return false,
        "Dark" => return true,
        "System" => {}
        "Auto" => {
            if let Some(dark) = application_override(overrides, application) {
                return dark;
            }
            if let Some(dark) = application_dark {
                return dark;
            }
        }
        _ => {}
    }
    system_dark.unwrap_or_else(|| dark_value(fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_application_override_preserves_unrelated_rules() {
        let legacy = r#""C:\Program Files\Tool;Test.exe"=Light;com.example.Editor=Dark;COM.EXAMPLE.EDITOR=Light"#;
        let updated = set_application_override(legacy, "com.example.Editor", Some(false)).unwrap();
        assert_eq!(application_override(&updated, "com.example.editor"), Some(false));
        assert_eq!(application_override(&updated, r"C:\Program Files\Tool;Test.exe"), Some(false));
        let cleared = set_application_override(&updated, "com.example.Editor", None).unwrap();
        assert_eq!(application_override(&cleared, "com.example.Editor"), None);
        assert_eq!(cleared, r#""C:\Program Files\Tool;Test.exe"=Light"#);
    }

    #[test]
    fn mode_priority_and_fallbacks() {
        assert!(candidate_dark(
            "Dark",
            "Light",
            "app=Light",
            "app",
            Some(false),
            Some(false)
        ));
        assert!(!candidate_dark("Light", "Dark", "", "", None, None));
        assert!(!candidate_dark(
            "System",
            "Dark",
            "app=Light",
            "app",
            Some(true),
            Some(false)
        ));
        assert!(candidate_dark(
            "Auto",
            "Light",
            "app=Dark",
            "app",
            Some(false),
            Some(false)
        ));
        assert!(!candidate_dark(
            "Auto",
            "Dark",
            "",
            "app",
            Some(false),
            Some(true)
        ));
        assert!(candidate_dark("Auto", "Dark", "", "app", None, None));
    }

    #[test]
    fn parses_legacy_localized_and_quoted_paths() {
        assert!(candidate_dark(
            "Auto",
            "Light",
            r#"C:\Apps\Team=Blue\editor.exe=Dark"#,
            r"C:\Apps\Team=Blue\editor.exe",
            None,
            Some(false)
        ));
        assert!(!candidate_dark(
            "Auto",
            "Dark",
            r#""C:\Apps;Beta\editor.exe"=浅色"#,
            r"C:\Apps;Beta\editor.exe",
            None,
            Some(true)
        ));
        assert!(candidate_dark(
            "Auto",
            "Light",
            r"app=深色",
            "app",
            None,
            None
        ));
        assert!(candidate_dark(
            "Auto",
            "Light",
            r"app=Dark",
            "APP",
            None,
            None
        ));
    }

    #[test]
    fn malformed_quoted_entry_does_not_hide_following_rules() {
        assert!(candidate_dark(
            "Auto",
            "Light",
            r#""C:\Apps\Broken.exe=Light;C:\Apps\Editor.exe=Dark"#,
            r"C:\Apps\Editor.exe",
            None,
            Some(false)
        ));
    }

    #[test]
    fn malformed_rule_preserves_following_quoted_path_with_semicolon() {
        let overrides = r#""C:\Apps\Broken.exe=Light;"C:\Apps;Beta\Editor.exe"=Dark;other=Light"#;
        let editor = r"C:\Apps;Beta\Editor.exe";
        assert_eq!(application_override(overrides, editor), Some(true));
        let updated = set_application_override(overrides, editor, Some(false)).unwrap();
        assert_eq!(application_override(&updated, editor), Some(false));
        assert_eq!(application_override(&updated, "other"), Some(false));
    }

    #[test]
    fn requests_native_application_context_only_for_overrides() {
        assert!(needs_application_context("Auto", "app=Dark"));
        assert!(!needs_application_context("Auto", ""));
        assert!(!needs_application_context("System", "app=Dark"));
        assert!(!needs_application_context("Light", "app=Dark"));
    }
}
