//! 数据同步用的加密信封：同一把同步密钥派生出的数据密钥加密快照。
//!
//! 明文不直接落盘/上传，先封进这个信封：`WTS2` 魔数、版本、种类、设备号、创建时间，
//! 后面接 XChaCha20-Poly1305 的随机数与密文。头部本身作为 AAD，改一个字节都拆不开。
//! 另外提供 keycheck：只用来判断用户输入的同步密钥对不对，不暴露密钥本身。

use crate::crypto;

/// 快照种类：词典。
pub const KIND_DICT: u8 = 1;
/// 快照种类：配置。
pub const KIND_CONFIG: u8 = 2;
/// 快照种类：主密钥。
pub const KIND_MASTER: u8 = 3;

/// 同步密钥的字节数。
pub const KEY_LEN: usize = 20;

const MAGIC: &[u8; 4] = b"WTS2";
const VERSION: u8 = 1;
const DEVICE_ID_LEN: usize = 8;
/// 头部：魔数 4 + 版本 1 + 种类 1 + 设备号 8 + 创建时间 8。
const HEADER_LEN: usize = 4 + 1 + 1 + DEVICE_ID_LEN + 8;
/// 最短信封：头部 + 随机数 + Poly1305 标签。
const MIN_LEN: usize = HEADER_LEN + crypto::NONCE_LEN + 16;

/// 从 20 字节同步密钥派生 32 字节数据密钥。
pub fn data_key(sync_key: &[u8; KEY_LEN]) -> [u8; crypto::KEY_LEN] {
    crypto::derive(sync_key, b"wowtype-webdav-data-v1")
}

/// 把一段明文封进快照信封。
pub fn seal(
    kind: u8,
    device_id: [u8; DEVICE_ID_LEN],
    created_ms: u64,
    plaintext: &[u8],
    key: &[u8; crypto::KEY_LEN],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + crypto::NONCE_LEN + plaintext.len() + 16);
    out.extend_from_slice(MAGIC);
    out.push(VERSION);
    out.push(kind);
    out.extend_from_slice(&device_id);
    out.extend_from_slice(&created_ms.to_be_bytes());
    // AAD 是整段头部；seal_with 的输出（随机数 + 密文）直接接在后面。
    let sealed = crypto::seal_with(key, &out[..HEADER_LEN], plaintext);
    out.extend_from_slice(&sealed);
    out
}

/// 拆开快照信封。魔数、版本、长度不对，或密文被改过、密钥不对，都返回 `None`。
pub fn open(bytes: &[u8], key: &[u8; crypto::KEY_LEN]) -> Option<Opened> {
    if bytes.len() < MIN_LEN || &bytes[..4] != MAGIC || bytes[4] != VERSION {
        return None;
    }
    let (header, sealed) = bytes.split_at(HEADER_LEN);
    let plaintext = crypto::open_with(key, header, sealed)?;

    let kind = header[5];
    let mut device_id = [0u8; DEVICE_ID_LEN];
    device_id.copy_from_slice(&header[6..6 + DEVICE_ID_LEN]);
    let mut created = [0u8; 8];
    created.copy_from_slice(&header[6 + DEVICE_ID_LEN..HEADER_LEN]);
    Some(Opened {
        kind,
        device_id,
        created_ms: u64::from_be_bytes(created),
        plaintext,
    })
}

/// 拆开的快照。
pub struct Opened {
    pub kind: u8,
    pub device_id: [u8; DEVICE_ID_LEN],
    pub created_ms: u64,
    pub plaintext: Vec<u8>,
}

const KEYCHECK_INFO: &[u8] = b"wowtype-webdav-keycheck-v1";
const KEYCHECK_AAD: &[u8] = b"keycheck";
const KEYCHECK_PLAINTEXT: &[u8] = b"wowtype-webdav-key-v1";

fn keycheck_key(sync_key: &[u8; KEY_LEN]) -> [u8; crypto::KEY_LEN] {
    crypto::derive(sync_key, KEYCHECK_INFO)
}

/// 生成一段可以用 [`check_keycheck`] 校验同步密钥的密文。
pub fn seal_keycheck(sync_key: &[u8; KEY_LEN]) -> Vec<u8> {
    crypto::seal_with(&keycheck_key(sync_key), KEYCHECK_AAD, KEYCHECK_PLAINTEXT)
}

/// 判断这段 keycheck 是不是这把同步密钥生成的。
pub fn check_keycheck(sync_key: &[u8; KEY_LEN], bytes: &[u8]) -> bool {
    crypto::open_with(&keycheck_key(sync_key), KEYCHECK_AAD, bytes)
        .map_or(false, |plaintext| plaintext == KEYCHECK_PLAINTEXT)
}

#[cfg(test)]
mod tests {
    use crate::envelope;

    #[test]
    fn seals_and_opens() {
        let key = envelope::data_key(&[7u8; 20]);
        let sealed = envelope::seal(envelope::KIND_DICT, [1,2,3,4,5,6,7,8], 123, b"hello", &key);
        let opened = envelope::open(&sealed, &key).unwrap();
        assert_eq!(opened.kind, envelope::KIND_DICT);
        assert_eq!(opened.device_id, [1,2,3,4,5,6,7,8]);
        assert_eq!(opened.created_ms, 123);
        assert_eq!(opened.plaintext, b"hello");
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(envelope::open(&bad, &key).is_none());
    }

    #[test]
    fn keycheck() {
        let bytes = envelope::seal_keycheck(&[9u8; 20]);
        assert!(envelope::check_keycheck(&[9u8; 20], &bytes));
        assert!(!envelope::check_keycheck(&[8u8; 20], &bytes));
    }

    #[test]
    fn rejects_foreign_or_damaged_envelopes() {
        let key = envelope::data_key(&[1u8; 20]);
        let sealed = envelope::seal(envelope::KIND_CONFIG, [9u8; 8], 5, b"x", &key);
        // 换把数据密钥拆不开
        assert!(envelope::open(&sealed, &envelope::data_key(&[2u8; 20])).is_none());
        // 改头部（种类、设备号、时间）或魔数/版本都拆不开
        for index in [5, 6, 14, 0, 4] {
            let mut bad = sealed.clone();
            bad[index] ^= 1;
            assert!(envelope::open(&bad, &key).is_none(), "第 {index} 字节改坏还能拆开");
        }
        // 截断、空、多出来的尾巴都不接受
        assert!(envelope::open(&sealed[..sealed.len() - 1], &key).is_none());
        assert!(envelope::open(b"", &key).is_none());
        let mut extra = sealed.clone();
        extra.push(0);
        assert!(envelope::open(&extra, &key).is_none());
    }

    #[test]
    fn kinds_are_distinct() {
        assert_ne!(envelope::KIND_DICT, envelope::KIND_CONFIG);
        assert_ne!(envelope::KIND_CONFIG, envelope::KIND_MASTER);
        assert_ne!(envelope::KIND_DICT, envelope::KIND_MASTER);
    }
}