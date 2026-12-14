//! 同步密钥的文本形式：Crockford Base32，带一个 mod 37 校验字符。
//!
//! 20 字节的密钥正好是 32 个 5-bit 分组，编码成 32 个数据字符，再跟一个校验字符。
//! 写成 4 个一组、用 `-` 隔开，方便照着念、照着抄。校验用 Crockford 的 mod 37
//! 规则：把 32 个数据字符当成 base-32 的大整数取模。单个字符抄错一定校验不过。

/// 同步密钥的字节数。20 字节 = 160 bit = 32 个 5-bit 分组。
pub const KEY_LEN: usize = 20;

/// Crockford Base32 的字母表：去掉了容易看错的 I、L、O、U。
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const DATA_SYMBOLS: usize = 32;
const TEXT_LEN: usize = 41;

/// 系统的随机数。取不到（极少见）就 panic：没有随机数不能假装有密钥。
pub fn generate() -> [u8; KEY_LEN] {
    crate::crypto::random()
}

/// 把 20 字节密钥编码成 32 个数据字符 + 1 个校验字符，每 4 个一组用 `-` 连起来。
pub fn encode(key: &[u8; KEY_LEN]) -> String {
    let values = unpack(key);
    let check = check_value(&values);

    let mut out = String::with_capacity(TEXT_LEN);
    for (i, &value) in values.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(ALPHABET[value as usize] as char);
    }
    out.push('-');
    out.push(check_char(check));
    out
}

/// 解析文本形式的密钥。忽略 `-` 和空白，大小写不敏感，`I`/`L` 当 `1`、`O` 当 `0`。
/// 长度、字符或校验不对都返回 `None`。
pub fn decode(text: &str) -> Option<[u8; KEY_LEN]> {
    let mut symbols = Vec::with_capacity(DATA_SYMBOLS + 1);
    for c in text.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        let c = c.to_ascii_uppercase();
        // Crockford 的易混字符映射。U 不在字母表里，留给校验字符。
        let c = match c {
            'I' | 'L' => '1',
            'O' => '0',
            _ => c,
        };
        symbols.push(c);
    }
    if symbols.len() != DATA_SYMBOLS + 1 {
        return None;
    }

    let mut values = [0u8; DATA_SYMBOLS];
    for (value, symbol) in values.iter_mut().zip(&symbols[..DATA_SYMBOLS]) {
        *value = data_value(*symbol)?;
    }
    if check_value(&values) != check_char_value(symbols[DATA_SYMBOLS])? {
        return None;
    }
    Some(pack(&values))
}

/// 把 20 字节按高位在前拆成 32 个 5-bit 数值。
fn unpack(key: &[u8; KEY_LEN]) -> [u8; DATA_SYMBOLS] {
    let mut values = [0u8; DATA_SYMBOLS];
    for (i, value) in values.iter_mut().enumerate() {
        let bit = i * 5;
        let mut v = 0u8;
        for b in 0..5 {
            let index = bit + b;
            let set = (key[index / 8] >> (7 - index % 8)) & 1;
            v = (v << 1) | set;
        }
        *value = v;
    }
    values
}

/// 把 32 个 5-bit 数值按高位在前拼回 20 字节。
fn pack(values: &[u8; DATA_SYMBOLS]) -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    for (i, &value) in values.iter().enumerate() {
        let bit = i * 5;
        for b in 0..5 {
            let index = bit + b;
            if (value >> (4 - b)) & 1 != 0 {
                key[index / 8] |= 1 << (7 - index % 8);
            }
        }
    }
    key
}

/// Crockford 的 mod 37 校验：32 个数据字符按 base-32 大整数取模。
fn check_value(values: &[u8; DATA_SYMBOLS]) -> u8 {
    values
        .iter()
        .fold(0u32, |acc, &value| (acc * 32 + value as u32) % 37) as u8
}

fn check_char(value: u8) -> char {
    match value {
        0..=9 => (b'0' + value) as char,
        10..=31 => ALPHABET[value as usize] as char,
        32 => '*',
        33 => '~',
        34 => '$',
        35 => '=',
        36 => 'U',
        _ => unreachable!("mod 37 的值不超过 36"),
    }
}

fn check_char_value(c: char) -> Option<u8> {
    match c {
        '*' => Some(32),
        '~' => Some(33),
        '$' => Some(34),
        '=' => Some(35),
        'U' => Some(36),
        _ => data_value(c),
    }
}

/// Crockford 的数据字符 → 0..=31。
fn data_value(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        'A' => Some(10),
        'B' => Some(11),
        'C' => Some(12),
        'D' => Some(13),
        'E' => Some(14),
        'F' => Some(15),
        'G' => Some(16),
        'H' => Some(17),
        'J' => Some(18),
        'K' => Some(19),
        'M' => Some(20),
        'N' => Some(21),
        'P' => Some(22),
        'Q' => Some(23),
        'R' => Some(24),
        'S' => Some(25),
        'T' => Some(26),
        'V' => Some(27),
        'W' => Some(28),
        'X' => Some(29),
        'Y' => Some(30),
        'Z' => Some(31),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keytext;

    #[test]
    fn roundtrip_and_typos() {
        let key = keytext::generate();
        let text = keytext::encode(&key);
        assert_eq!(text.len(), 41); // 8 组 × 4 + 8 个连字符 + 1 个校验字符
        assert_eq!(keytext::decode(&text), Some(key));
        assert_eq!(keytext::decode(&text.to_lowercase().replace('-', " ")), Some(key));
        let mut chars: Vec<char> = text.chars().collect();
        let at = chars.iter().position(|c| c.is_ascii_alphanumeric()).unwrap();
        chars[at] = if chars[at] == 'A' { 'B' } else { 'A' };
        assert_eq!(keytext::decode(&chars.into_iter().collect::<String>()), None);
    }

    #[test]
    fn all_bytes_round_trip_and_confusables() {
        for byte in 0u8..=255 {
            let key = [byte; KEY_LEN];
            let text = encode(&key);
            assert_eq!(text.len(), TEXT_LEN);
            assert_eq!(decode(&text), Some(key));
        }
        // I/L→1、O→0
        let key = [0u8; KEY_LEN];
        let text = encode(&key).replace('0', "O");
        assert_eq!(decode(&text), Some(key));
        // 构造一个首位数据字符是 '1' 的密钥，验证 I、L 都能读回 1
        let mut one = [0u8; KEY_LEN];
        one[0] = 0x08; // 头 5 bit = 00001
        let encoded = encode(&one);
        assert!(encoded.starts_with('1'));
        assert_eq!(decode(&encoded.replacen('1', "I", 1)), Some(one));
        assert_eq!(decode(&encoded.replacen('1', "L", 1)), Some(one));
        // 长度不对、非法字符都不接受
        assert!(decode("").is_none());
        assert!(decode(&text[..TEXT_LEN - 1]).is_none());
        assert!(decode(&(text.clone() + "0")).is_none());
        assert!(decode("UUUU-UUUU-UUUU-UUUU-UUUU-UUUU-UUUU-UUUU-U").is_none());
    }
}