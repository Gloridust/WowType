//! 同步测试共用的临时夹具（`#[cfg(test)]`）。
//!
//! Task 11/12/13/14 的测试都用它建两个互不相干的「设备」：各自的临时数据目录、
//! 配置目录、`webdav.json` 里保存的状态，以及一把固定的同步密钥。
//! 临时目录在 [`Fixture`] 析构时删掉。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::datasync::dict::SyncOptions;
use crate::datasync::snapshot::{HistoryForgotten, HistoryWord, UserWord};
use crate::datasync::state::{self, Paths, SyncState};
use crate::lexicon;

/// 测试统一使用的「现在」（epoch 毫秒）。
pub const NOW: u64 = 1_700_000_000_000;

/// 测试统一使用的同步密钥。
pub const KEY: [u8; 20] = [0x42; 20];

/// 一台临时设备。
pub struct Fixture {
    pub paths: Paths,
    pub state: SyncState,
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 建一台临时设备。`name` 用来区分并行测试，也决定设备号。
pub fn fixture(name: &str) -> Fixture {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "wowtype-datasync-fixture-{}-{seq}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let data_dir = root.join("data");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();

    let paths = Paths {
        state_file: config_dir.join("webdav.json"),
        data_dir: data_dir.clone(),
        conf_file: config_dir.join("wowtype.conf"),
        config_dir,
    };
    let state = SyncState::fresh(&device_id(name));
    state::save_key(&paths, &KEY).unwrap();
    for name in ["user.tsv", "history.tsv", "custom.tsv"] {
        std::fs::write(data_dir.join(name), b"").unwrap();
    }
    std::fs::write(&paths.conf_file, b"").unwrap();

    Fixture { paths, state, root }
}

/// 强制立刻同步的选项。
pub fn force() -> SyncOptions {
    SyncOptions {
        force: true,
        startup: false,
        periodic: false,
    }
}

/// 十六进制设备号：对名字做 FNV-1a，保证同一测试里两台设备的 id 不同。
fn device_id(name: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// 用户词。
pub fn uw(pinyin: &str, word: &str, freq: f64) -> UserWord {
    UserWord {
        pinyin: pinyin.into(),
        word: word.into(),
        freq,
    }
}

/// 输入习惯里的 `w` 行。
#[allow(dead_code)]
pub fn w(word: &str, count: f64, last_used_ms: u64) -> HistoryWord {
    HistoryWord {
        word: word.into(),
        count,
        last_used_ms,
    }
}

/// 输入习惯里的 `f` 行。
#[allow(dead_code)]
pub fn f(word: &str, at_ms: u64) -> HistoryForgotten {
    HistoryForgotten {
        word: word.into(),
        at_ms,
    }
}

impl Fixture {
    /// 用规范格式重写 `user.tsv`。
    pub fn write_user(&self, words: &[UserWord]) {
        let rows: Vec<(String, String, f64)> = words
            .iter()
            .map(|w| (w.pinyin.clone(), w.word.clone(), w.freq))
            .collect();
        std::fs::write(
            self.paths.data_dir.join("user.tsv"),
            lexicon::user_dict_text(&rows),
        )
        .unwrap();
    }

    /// 读回 `user.tsv` 里的用户词；坏行跳过。
    pub fn read_words(&self) -> Vec<UserWord> {
        crate::datasync::dict::read_local(&self.paths)
            .map(|(words, _, _)| words)
            .unwrap_or_default()
    }
}
