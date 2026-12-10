//! WebDAV 同步快照：结构定义与编解码。
//!
//! 快照是**完整状态**，不是增量。明文是带 `format`/`version`/`kind` 的 JSON，
//! 先 gzip 压缩，再封进 [`wowtype_sync::envelope`] 的 XChaCha20-Poly1305 信封。
//! 格式细节见 `docs/superpowers/specs/2026-12-09-webdav-data-sync-design.md` §7。

use anyhow::{anyhow, bail, Result};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

use wowtype_sync::envelope;

/// 快照格式标识。
pub const FORMAT: &str = "wowtype-webdav";
/// 当前快照版本。
pub const VERSION: u32 = 1;
/// 解压后允许的最大字节数（32 MiB）。
pub const MAX_DECOMPRESSED: u64 = 32 * 1024 * 1024;
/// 加密信封允许的最大字节数（16 MiB）。
pub const MAX_SEALED: usize = 16 * 1024 * 1024;

/// 快照种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 词典：用户词、输入习惯、自定义词。
    Dict,
    /// 配置：设置项。
    Config,
    /// 主密钥。
    Master,
}

impl Kind {
    /// 对应加密信封里的种类字节（1/2/3）。
    pub fn byte(self) -> u8 {
        match self {
            Kind::Dict => envelope::KIND_DICT,
            Kind::Config => envelope::KIND_CONFIG,
            Kind::Master => envelope::KIND_MASTER,
        }
    }
}

/// 完整状态快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: String,
    pub version: u32,
    pub kind: Kind,
    pub device_id: String,
    pub created_ms: u64,
    #[serde(default)]
    pub user_words: Vec<UserWord>,
    #[serde(default)]
    pub history: HistorySnapshot,
    #[serde(default)]
    pub custom_words: Vec<CustomWord>,
    #[serde(default)]
    pub settings: Vec<SettingEntry>,
}

/// 用户词（`user.tsv`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserWord {
    pub pinyin: String,
    pub word: String,
    pub freq: f64,
}

/// 输入习惯快照（`history.tsv` 的各类条目）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HistorySnapshot {
    #[serde(default)]
    pub words: Vec<HistoryWord>,
    #[serde(default)]
    pub pairs: Vec<HistoryPair>,
    #[serde(default)]
    pub new_words: Vec<HistoryNewWord>,
    #[serde(default)]
    pub forgotten: Vec<HistoryForgotten>,
    #[serde(default)]
    pub english: Vec<HistoryEnglish>,
}

/// 单字/词使用记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryWord {
    pub word: String,
    pub count: f64,
    pub last_used_ms: u64,
}

/// 相邻词对记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryPair {
    pub prev: String,
    pub cur: String,
    pub count: f64,
    pub last_used_ms: u64,
}

/// 新词记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryNewWord {
    pub word: String,
    pub pinyin: String,
    pub at_ms: u64,
}

/// 遗忘记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryForgotten {
    pub word: String,
    pub at_ms: u64,
}

/// 英文学习记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEnglish {
    pub text: String,
    pub count: f64,
    pub last_used_ms: u64,
    pub learned: bool,
}

/// 自定义词（`custom.tsv`），带墓碑字段用于跨设备删除。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomWord {
    pub code: String,
    pub word: String,
    pub freq: Option<f64>,
    pub order: f64,
    pub updated_ms: u64,
    pub deleted_ms: Option<u64>,
    pub device_id: String,
}

/// 配置项。`value = None` 表示恢复默认/删除。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingEntry {
    pub key: String,
    pub value: Option<String>,
    pub updated_ms: u64,
    pub device_id: String,
}

impl Snapshot {
    /// 构造词典快照（配置字段留空）。
    pub fn dict(
        device_id: &str,
        created_ms: u64,
        user_words: Vec<UserWord>,
        history: HistorySnapshot,
        custom_words: Vec<CustomWord>,
    ) -> Snapshot {
        Snapshot {
            format: FORMAT.to_string(),
            version: VERSION,
            kind: Kind::Dict,
            device_id: device_id.to_string(),
            created_ms,
            user_words,
            history,
            custom_words,
            settings: Vec::new(),
        }
    }

    /// 构造配置快照（词典字段留空）。
    pub fn config(device_id: &str, created_ms: u64, settings: Vec<SettingEntry>) -> Snapshot {
        Snapshot {
            format: FORMAT.to_string(),
            version: VERSION,
            kind: Kind::Config,
            device_id: device_id.to_string(),
            created_ms,
            user_words: Vec::new(),
            history: HistorySnapshot::default(),
            custom_words: Vec::new(),
            settings,
        }
    }

    /// 编码：JSON → gzip → 加密信封。
    pub fn encode(&self, sync_key: &[u8; 20]) -> Result<Vec<u8>> {
        self.encode_with_limits(sync_key, MAX_DECOMPRESSED, MAX_SEALED)
    }

    /// 实际编码流程。上限作为参数传入，测试可以用很小的值验证两处检查。
    fn encode_with_limits(
        &self,
        sync_key: &[u8; 20],
        max_json: u64,
        max_sealed: usize,
    ) -> Result<Vec<u8>> {
        let device_id = hex_device_id(&self.device_id)?;
        let json = serde_json::to_vec(self)?;
        // 与 decode 对称：压缩前就拒绝超过解压上限的明文，避免产出自己解不开的文件。
        if json.len() as u64 > max_json {
            bail!("snapshot is larger than {max_json} bytes before compression");
        }
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&json)?;
        let compressed = encoder.finish()?;
        let sealed = envelope::seal(
            self.kind.byte(),
            device_id,
            self.created_ms,
            &compressed,
            &envelope::data_key(sync_key),
        );
        // 压缩率差的数据可能撑破信封上限，编码时就拒绝。
        if sealed.len() > max_sealed {
            bail!("snapshot is larger than {max_sealed} bytes after encryption");
        }
        Ok(sealed)
    }

    /// 解码：加密信封 → gunzip → 校验 → JSON。
    pub fn decode(bytes: &[u8], sync_key: &[u8; 20]) -> Result<Snapshot> {
        if bytes.len() > MAX_SEALED {
            bail!("snapshot is larger than {MAX_SEALED} bytes");
        }
        let opened = envelope::open(bytes, &envelope::data_key(sync_key))
            .ok_or_else(|| anyhow!("cannot open snapshot: wrong key or damaged data"))?;

        // 多读一个字节，用来判断是否超过解压上限（gzip 炸弹）。
        let mut decoder = GzDecoder::new(opened.plaintext.as_slice()).take(MAX_DECOMPRESSED + 1);
        let mut json = Vec::new();
        decoder.read_to_end(&mut json)?;
        if json.len() as u64 > MAX_DECOMPRESSED {
            bail!("snapshot is larger than {MAX_DECOMPRESSED} bytes after decompression");
        }

        let snapshot: Snapshot = serde_json::from_slice(&json)?;
        if snapshot.format != FORMAT {
            bail!("unknown snapshot format: {}", snapshot.format);
        }
        if snapshot.version != VERSION {
            bail!("unsupported snapshot version: {}", snapshot.version);
        }
        if snapshot.kind.byte() != opened.kind {
            bail!("snapshot kind does not match envelope kind");
        }
        Ok(snapshot)
    }
}

/// 把 `device_id`（16 个十六进制字符）解析成信封里的 8 字节。
fn hex_device_id(device_id: &str) -> Result<[u8; 8]> {
    let bytes = device_id.as_bytes();
    if bytes.len() != 16 {
        bail!("device_id must be 16 hex characters");
    }
    let mut out = [0u8; 8];
    for (i, slot) in out.iter_mut().enumerate() {
        let pair = std::str::from_utf8(&bytes[i * 2..i * 2 + 2])
            .map_err(|_| anyhow!("device_id is not valid hex"))?;
        *slot = u8::from_str_radix(pair, 16).map_err(|_| anyhow!("device_id is not valid hex"))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    fn gzip(data: Vec<u8>) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&data).unwrap();
        enc.finish().unwrap()
    }

    fn uw(pinyin: &str, word: &str, freq: f64) -> UserWord {
        UserWord {
            pinyin: pinyin.into(),
            word: word.into(),
            freq,
        }
    }

    fn seal_json(snap: &Snapshot, envelope_kind: u8, key: &[u8; 20]) -> Vec<u8> {
        let json = serde_json::to_vec(snap).unwrap();
        envelope::seal(
            envelope_kind,
            [1; 8],
            1,
            &gzip(json),
            &envelope::data_key(key),
        )
    }

    #[test]
    fn roundtrip() {
        let snap = Snapshot::dict(
            "0123456789abcdef",
            1,
            vec![UserWord {
                pinyin: "ni hao".into(),
                word: "你好".into(),
                freq: 5000.0,
            }],
            HistorySnapshot::default(),
            vec![],
        );
        let key = [3u8; 20];
        let bytes = snap.encode(&key).unwrap();
        let back = Snapshot::decode(&bytes, &key).unwrap();
        assert_eq!(back, snap);
    }

    #[test]
    fn roundtrip_preserves_every_section() {
        let history = HistorySnapshot {
            words: vec![HistoryWord {
                word: "你好".into(),
                count: 3.0,
                last_used_ms: 1765290000000,
            }],
            pairs: vec![HistoryPair {
                prev: "你好".into(),
                cur: "世界".into(),
                count: 1.0,
                last_used_ms: 1765290000000,
            }],
            new_words: vec![HistoryNewWord {
                word: "霜频阁".into(),
                pinyin: "shuang pin ge".into(),
                at_ms: 1765200000000,
            }],
            forgotten: vec![HistoryForgotten {
                word: "旧词".into(),
                at_ms: 1765280000000,
            }],
            english: vec![HistoryEnglish {
                text: "Verah".into(),
                count: 1.0,
                last_used_ms: 1765290000000,
                learned: false,
            }],
        };
        let custom = vec![CustomWord {
            code: "zi jie tiao dong".into(),
            word: "字节跳动".into(),
            freq: Some(5000000.0),
            order: 1.0,
            updated_ms: 1765290000000,
            deleted_ms: None,
            device_id: "0123456789abcdef".into(),
        }];
        let snap = Snapshot::dict("0123456789abcdef", 1765300000000, vec![], history, custom);
        let key = [7u8; 20];
        let bytes = snap.encode(&key).unwrap();
        assert_eq!(Snapshot::decode(&bytes, &key).unwrap(), snap);
    }

    #[test]
    fn config_roundtrip() {
        let snap = Snapshot::config(
            "0123456789abcdef",
            1,
            vec![SettingEntry {
                key: "PageSize".into(),
                value: Some("9".into()),
                updated_ms: 1765290000000,
                device_id: "0123456789abcdef".into(),
            }],
        );
        let key = [5u8; 20];
        let bytes = snap.encode(&key).unwrap();
        assert_eq!(Snapshot::decode(&bytes, &key).unwrap(), snap);
    }

    #[test]
    fn rejects_bad_version_and_big_gzip() {
        let key = [3u8; 20];
        let mut snap = Snapshot::config("0123456789abcdef", 1, vec![]);
        snap.version = 2;
        let bytes = snap.encode(&key).unwrap();
        assert!(Snapshot::decode(&bytes, &key).is_err());
        // 解压后超过 MAX_DECOMPRESSED 的 gzip：用重复字节构造
        let big = gzip(vec![b'a'; (MAX_DECOMPRESSED + 1) as usize]);
        let sealed = envelope::seal(
            Kind::Dict.byte(),
            [1; 8],
            1,
            &big,
            &envelope::data_key(&key),
        );
        assert!(Snapshot::decode(&sealed, &key).is_err());
    }

    #[test]
    fn rejects_wrong_key() {
        let snap = Snapshot::dict(
            "0123456789abcdef",
            1,
            vec![],
            HistorySnapshot::default(),
            vec![],
        );
        let bytes = snap.encode(&[3u8; 20]).unwrap();
        assert!(Snapshot::decode(&bytes, &[4u8; 20]).is_err());
    }

    #[test]
    fn rejects_kind_mismatch() {
        let snap = Snapshot::config("0123456789abcdef", 1, vec![]);
        let key = [3u8; 20];
        // JSON 里是 config，信封头却写 dict。
        let bytes = seal_json(&snap, envelope::KIND_DICT, &key);
        assert!(Snapshot::decode(&bytes, &key).is_err());
    }

    #[test]
    fn rejects_tampering() {
        let snap = Snapshot::dict(
            "0123456789abcdef",
            1,
            vec![],
            HistorySnapshot::default(),
            vec![],
        );
        let key = [3u8; 20];
        let bytes = snap.encode(&key).unwrap();
        let mut bad = bytes.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(Snapshot::decode(&bad, &key).is_err());
    }

    #[test]
    fn rejects_bad_format_and_unknown_kind() {
        let key = [3u8; 20];
        let mut snap = Snapshot::config("0123456789abcdef", 1, vec![]);
        snap.format = "other".into();
        assert!(Snapshot::decode(&seal_json(&snap, envelope::KIND_CONFIG, &key), &key).is_err());

        // JSON 的 kind 不认识时 serde 直接失败。
        let json = br#"{"format":"wowtype-webdav","version":1,"kind":"bogus","device_id":"0123456789abcdef","created_ms":1,"history":{},"settings":[]}"#;
        let sealed = envelope::seal(
            envelope::KIND_DICT,
            [1; 8],
            1,
            &gzip(json.to_vec()),
            &envelope::data_key(&key),
        );
        assert!(Snapshot::decode(&sealed, &key).is_err());
    }

    #[test]
    fn rejects_oversized_sealed_blob() {
        let key = [3u8; 20];
        // 直接构造超过 MAX_SEALED 的输入，应在解信封之前就拒绝。
        let huge = vec![0u8; MAX_SEALED + 1];
        assert!(Snapshot::decode(&huge, &key).is_err());
    }

    #[test]
    fn encode_enforces_the_same_size_budgets_as_decode() {
        let snap = Snapshot::config("0123456789abcdef", 1, vec![]);
        let key = [3u8; 20];

        // 明文超过解压上限：压缩前就拒绝。
        let err = snap
            .encode_with_limits(&key, 1, MAX_SEALED)
            .unwrap_err()
            .to_string();
        assert!(err.contains("before compression"), "{err}");

        // 信封超过上传上限：加密后拒绝（用小上限，避免构造 16 MiB 数据）。
        let err = snap
            .encode_with_limits(&key, MAX_DECOMPRESSED, 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains("after encryption"), "{err}");

        // 正常上限仍能编解码。
        let bytes = snap
            .encode_with_limits(&key, MAX_DECOMPRESSED, MAX_SEALED)
            .unwrap();
        assert_eq!(Snapshot::decode(&bytes, &key).unwrap(), snap);
    }

    #[test]
    fn rejects_malformed_device_id() {
        let key = [3u8; 20];
        // 长度不对、奇数字符、非十六进制，以及多字节字符跨越字节对边界。
        for device_id in [
            "",
            "0123456789abcde",
            "0123456789abcdef0",
            "zzzzzzzzzzzzzzzz",
            "0123456789abcéx",
        ] {
            let snap = Snapshot::config(device_id, 1, vec![]);
            assert!(
                snap.encode(&key).is_err(),
                "device_id {device_id:?} should be rejected"
            );
        }
    }

    #[test]
    fn kind_json_is_lowercase_and_byte_matches_envelope() {
        assert_eq!(serde_json::to_string(&Kind::Dict).unwrap(), "\"dict\"");
        assert_eq!(serde_json::to_string(&Kind::Config).unwrap(), "\"config\"");
        assert_eq!(serde_json::to_string(&Kind::Master).unwrap(), "\"master\"");
        assert_eq!(Kind::Dict.byte(), envelope::KIND_DICT);
        assert_eq!(Kind::Config.byte(), envelope::KIND_CONFIG);
        assert_eq!(Kind::Master.byte(), envelope::KIND_MASTER);
    }
}
