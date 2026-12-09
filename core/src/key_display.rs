//! 用户界面的按键标签，独立于键值和配置序列化。

#[derive(Clone, Copy)]
pub enum KeyLabel {
    Enter,
    Backspace,
    Escape,
    Shift,
    Space,
    Tab,
    Ctrl,
    Delete,
}

impl KeyLabel {
    pub fn label(self) -> &'static str {
        use KeyLabel::*;
        if cfg!(target_os = "macos") {
            match self {
                Enter => "↩",
                Backspace => "⌫",
                Escape => "⎋",
                Shift => "⇧",
                Space => "␣",
                Tab => "⇥",
                Ctrl => "⌃",
                Delete => "⌦",
            }
        } else {
            match self {
                Enter => "Enter",
                Backspace => "Backspace",
                Escape => "Esc",
                Shift => "Shift",
                Space => "Space",
                Tab => "Tab",
                Ctrl => "Ctrl",
                Delete => "Delete",
            }
        }
    }
}

pub fn shortcut(keys: &[KeyLabel]) -> String {
    let separator = if cfg!(target_os = "macos") { "" } else { " + " };
    keys.iter()
        .map(|key| key.label())
        .collect::<Vec<_>>()
        .join(separator)
}
