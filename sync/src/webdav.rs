//! WebDAV 的 URL 处理与 PROPFIND 响应解析。
//!
//! 云端路径全部是 ASCII：`wowtype-sync/v1/{dict,config}/devices/<16-hex>.wts`、
//! `master.wts`、`backups/<UTC>/`、`lock`。这里只做纯函数：规范化 WebDAV 根地址、
//! 拼接相对路径、解析 PROPFIND 的 multistatus 响应。HTTP 动词由后续任务加。

use std::fmt;

/// PROPFIND 响应里的一个资源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 相对 WebDAV 根地址的路径，没有开头的 `/`。
    pub path: String,
    /// ETag 原文，保留引号和 `W/` 弱校验前缀；服务器没给就是 `None`。
    pub etag: Option<String>,
    /// `getlastmodified` 原文（HTTP 日期）。
    pub modified: Option<String>,
    /// `getcontentlength`；缺失或不是数字就是 `None`。
    pub size: Option<u64>,
    /// 是否 collection（目录）。
    pub is_dir: bool,
}

/// WebDAV 操作的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// URL 不合法：协议不是 http/https、为空、带 `..`、路径不是 ASCII 等。
    Url(String),
    /// HTTP 状态码不是 2xx。
    Http(u16),
    /// 服务器返回的不是 WebDAV 的 multistatus 响应。
    Xml,
    /// 读写配置、临时文件或网络 I/O 出错。
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Url(message) => write!(f, "WebDAV 地址不合法：{message}"),
            Error::Http(code) => write!(f, "WebDAV 服务器返回 HTTP {code}"),
            Error::Xml => write!(f, "WebDAV 返回的不是有效的 PROPFIND 响应"),
            Error::Io(message) => write!(f, "WebDAV 输入输出错误：{message}"),
        }
    }
}

impl std::error::Error for Error {}

/// 规范化 WebDAV 根地址。
///
/// 只接受 `http://` / `https://`；去掉 query 和 fragment；保证以 `/` 结尾。
/// 空地址、没有主机、路径里有 `..`、内嵌空白或控制字符都拒绝。
pub fn normalize_base(url: &str) -> Result<String, Error> {
    let url = url.trim();
    if url.is_empty() {
        return Err(Error::Url("地址为空".into()));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::Url("地址里不能有空白或控制字符".into()));
    }

    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(Error::Url("只支持 http:// 或 https://".into()));
    }

    // query / fragment 不属于根地址。
    let end = url.find(&['?', '#'][..]).unwrap_or(url.len());
    let url = &url[..end];

    let authority_start = url.find("://").map(|pos| pos + 3).unwrap_or(url.len());
    let after_scheme = &url[authority_start..];
    let authority_end = after_scheme.find('/').unwrap_or(after_scheme.len());
    if authority_end == 0 {
        return Err(Error::Url("缺少主机名".into()));
    }

    // 根地址的路径里不允许上跳，避免拼出根目录以外的 URL。
    if url.split('/').any(|segment| segment == "..") {
        return Err(Error::Url("地址里不能有 `..`".into()));
    }

    let mut normalized = url.to_string();
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    Ok(normalized)
}

/// 把相对路径拼到 WebDAV 根地址后面，并做百分号编码。
///
/// `path` 必须是 ASCII 相对路径；绝对路径、`..` 段、非 ASCII 和控制字符都拒绝。
/// 空路径就是根地址本身；空段（连续的 `/`）也拒绝。
pub fn join(base: &str, path: &str) -> Result<String, Error> {
    let mut url = normalize_base(base)?;
    let path = path.trim();
    if path.is_empty() {
        return Ok(url);
    }
    if !path.is_ascii() {
        return Err(Error::Url("路径只能是 ASCII".into()));
    }
    if path.chars().any(|c| c.is_control()) {
        return Err(Error::Url("路径里不能有控制字符".into()));
    }
    if path.starts_with('/') {
        return Err(Error::Url("路径必须是相对的".into()));
    }

    // 允许一个末尾 `/`，但中间的空段（连续的 `//`）不接受。
    let body = path.strip_suffix('/').unwrap_or(path);
    if body.is_empty() {
        return Ok(url);
    }
    for (index, segment) in body.split('/').enumerate() {
        if segment.is_empty() {
            return Err(Error::Url("路径里有空段".into()));
        }
        if segment == ".." {
            return Err(Error::Url("路径里不能有 `..`".into()));
        }
        if index > 0 {
            url.push('/');
        }
        url.push_str(&encode_segment(segment));
    }
    if path.ends_with('/') {
        url.push('/');
    }
    Ok(url)
}

/// 解析 PROPFIND 的 multistatus 响应。
///
/// 不依赖 XML 库：扫描 `<...>` 标签、按本地名匹配。`href` 可以是绝对 URL、
/// 以 `/` 开头的路径，或已经相对 base 的路径；百分号编码会先按 `/` 分段解码。
/// 不在 base 下的 href（例如服务器顺带返回的上级目录）直接忽略。
pub fn parse_propfind(xml: &str, base: &str) -> Result<Vec<Entry>, Error> {
    let base = normalize_base(base)?;
    let base_path = url_path(&base);
    let base_path = decode_segments(base_path).ok_or(Error::Xml)?;

    let mut entries = Vec::new();
    let mut saw_multistatus = false;
    let mut pending: Option<PendingEntry> = None;
    let mut field: Option<&str> = None;
    let mut text = String::new();
    let mut cursor = 0usize;

    while let Some(offset) = xml[cursor..].find('<') {
        let tag_start = cursor + offset;
        if field.is_some() {
            text.push_str(&xml[cursor..tag_start]);
        }

        // 注释整段跳过，避免里面的 `>` 被当成标签结束。
        if xml[tag_start..].starts_with("<!--") {
            let rest = &xml[tag_start + 4..];
            let close = rest.find("-->").ok_or(Error::Xml)?;
            cursor = tag_start + 4 + close + 3;
            continue;
        }

        let tag_end = find_tag_end(xml, tag_start).ok_or(Error::Xml)?;
        let raw = xml[tag_start + 1..tag_end].trim();
        cursor = tag_end + 1;

        // `<?xml ...?>`、`<!DOCTYPE ...>` 之类不是元素。
        if raw.is_empty() || raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }

        let closing = raw.starts_with('/');
        let self_closing = raw.ends_with('/');
        let name = raw
            .trim_start_matches('/')
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        let local = local_name(name);

        if closing {
            match local {
                "response" => {
                    if let Some(entry) = pending.take() {
                        if let Some(href) = entry.href.as_deref() {
                            // 只收 base 下面的资源；PROPFIND 可能顺带返回上级或别的挂载点。
                            if let Some(path) = relative_path(href, &base_path) {
                                entries.push(entry.into_entry(path));
                            }
                        }
                    }
                    field = None;
                    text.clear();
                }
                "href" | "getetag" | "getlastmodified" | "getcontentlength" => {
                    if let Some(entry) = pending.as_mut() {
                        if field == Some(local) {
                            let value = decode_entities(text.trim());
                            match local {
                                "href" => entry.href = Some(value),
                                // 空值当缺失；后面的 404 propstat 不能覆盖 200 propstat 的值。
                                "getetag" if !value.is_empty() => entry.etag = Some(value),
                                "getlastmodified" if !value.is_empty() => {
                                    entry.modified = Some(value);
                                }
                                "getcontentlength" => entry.size = value.parse().ok(),
                                _ => {}
                            }
                        }
                    }
                    field = None;
                    text.clear();
                }
                _ => {}
            }
        } else {
            match local {
                "multistatus" => saw_multistatus = true,
                "response" => {
                    pending = Some(PendingEntry::default());
                    field = None;
                    text.clear();
                }
                "collection" => {
                    if let Some(entry) = pending.as_mut() {
                        entry.is_dir = true;
                    }
                }
                "href" | "getetag" | "getlastmodified" | "getcontentlength"
                    if pending.is_some() =>
                {
                    field = Some(local);
                    text.clear();
                }
                _ => {}
            }
        }

        // 自闭合的空元素：`<d:collection/>` 已经在上面处理。缺省的属性和空值一样，
        // 不能把前面 200 propstat 里的有效值覆盖掉。
        if !closing && self_closing {
            if local == "response" {
                pending = None;
            }
            if matches!(
                local,
                "href" | "getetag" | "getlastmodified" | "getcontentlength"
            ) {
                field = None;
                text.clear();
            }
        }
    }

    if !saw_multistatus {
        return Err(Error::Xml);
    }
    Ok(entries)
}

#[derive(Default)]
struct PendingEntry {
    href: Option<String>,
    etag: Option<String>,
    modified: Option<String>,
    size: Option<u64>,
    is_dir: bool,
}

impl PendingEntry {
    fn into_entry(self, path: String) -> Entry {
        Entry {
            path,
            // 空字符串不是有效的 ETag / 修改时间，统一归一成缺失。
            etag: self.etag.filter(|value| !value.is_empty()),
            modified: self.modified.filter(|value| !value.is_empty()),
            size: self.size,
            is_dir: self.is_dir,
        }
    }
}

/// 找到 `<` 对应的 `>`，跳过属性值引号里的 `>`。
fn find_tag_end(xml: &str, start: usize) -> Option<usize> {
    let bytes = xml.as_bytes();
    let mut quote = 0u8;
    let mut index = start + 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = byte;
        } else if byte == b'>' {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// 去掉 `d:`、`D:` 之类命名空间前缀，只留本地名。
fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// 从绝对 URL 里取路径部分；没有路径就是 `/`。
fn url_path(url: &str) -> &str {
    if let Some(scheme) = url.find("://") {
        let after_scheme = &url[scheme + 3..];
        match after_scheme.find('/') {
            Some(index) => &after_scheme[index..],
            None => "/",
        }
    } else {
        "/"
    }
}

/// 把 href 转成相对 base 的路径。绝对 URL、路径绝对地址、base-relative 都接受。
fn relative_path(href: &str, decoded_base: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() {
        return None;
    }

    // query / fragment 不属于资源路径。
    let end = href.find(&['?', '#'][..]).unwrap_or(href.len());
    let href = &href[..end];

    let lower = href.to_ascii_lowercase();
    let path = if lower.starts_with("http://") || lower.starts_with("https://") {
        url_path(href)
    } else {
        href
    };
    let decoded = decode_segments(path)?;

    let relative = if let Some(rest) = decoded.strip_prefix(decoded_base) {
        rest
    } else if !decoded.starts_with('/') {
        decoded.as_str()
    } else {
        return None;
    };

    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        return None;
    }
    if !relative.is_ascii() {
        return None;
    }
    if relative.split('/').any(|segment| segment == "..") {
        return None;
    }
    Some(relative.to_string())
}

/// 按 `/` 分段做百分号解码，避免 `%2F` 改变路径层级。
fn decode_segments(path: &str) -> Option<String> {
    let mut out = String::with_capacity(path.len());
    for (index, segment) in path.split('/').enumerate() {
        if index > 0 {
            out.push('/');
        }
        out.push_str(&percent_decode(segment)?);
    }
    Some(out)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 只保留 URL 路径段里安全的字符，其余按 UTF-8 字节百分号编码。
fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for &byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// 解码 XML 实体：五个预定义实体和数字实体；认不出的 `&` 原样保留。
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let tail = &rest[position..];
        let semicolon = match tail.find(';') {
            Some(position) => position,
            None => {
                out.push('&');
                rest = &tail[1..];
                continue;
            }
        };
        let entity = &tail[1..semicolon];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity.strip_prefix('#').and_then(|number| {
                let code = if let Some(hex) = number
                    .strip_prefix('x')
                    .or_else(|| number.strip_prefix('X'))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    number.parse::<u32>().ok()
                };
                code.and_then(char::from_u32)
            }),
        };
        match decoded {
            Some(character) => {
                out.push(character);
                rest = &tail[semicolon + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            normalize_base("https://dav.example.com/").unwrap(),
            "https://dav.example.com/"
        );
        assert_eq!(
            normalize_base("http://nas:5005/dav").unwrap(),
            "http://nas:5005/dav/"
        );
        assert!(normalize_base("ftp://x").is_err());
        assert!(join("https://x/dav/", "dict/devices/a.wts")
            .unwrap()
            .ends_with("/dav/dict/devices/a.wts"));
        assert!(join("https://x/dav/", "../etc").is_err());
    }

    #[test]
    fn propfind_namespaces() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/dav/wowtype-sync/v1/dict/devices/abc.wts</d:href>
    <d:propstat><d:prop><d:getetag>"5f2c"</d:getetag>
      <d:getlastmodified>Mon, 08 Dec 2026 10:00:00 GMT</d:getlastmodified>
      <d:getcontentlength>123</d:getcontentlength></d:prop></d:propstat>
  </d:response>
</d:multistatus>"#;
        let entries = parse_propfind(xml, "https://x/dav/").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "wowtype-sync/v1/dict/devices/abc.wts");
        assert_eq!(entries[0].etag.as_deref(), Some("\"5f2c\""));
        assert_eq!(entries[0].size, Some(123));
    }

    #[test]
    fn weak_etag_and_html() {
        let xml = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/a.wts</d:href>
      <d:propstat><d:prop><d:getetag>W/"5f2c"</d:getetag></d:prop></d:propstat></d:response></d:multistatus>"#;
        assert_eq!(
            parse_propfind(xml, "https://x/dav/").unwrap()[0]
                .etag
                .as_deref(),
            Some("W/\"5f2c\"")
        );
        assert!(parse_propfind("<html>not dav</html>", "https://x/dav/").is_err());
    }

    #[test]
    fn base_and_join_rules() {
        // query / fragment 去掉，补末尾 /
        assert_eq!(
            normalize_base("https://dav.example.com/a?x=1#frag").unwrap(),
            "https://dav.example.com/a/"
        );
        assert_eq!(
            normalize_base("https://dav.example.com").unwrap(),
            "https://dav.example.com/"
        );
        assert!(normalize_base("").is_err());
        assert!(normalize_base("   ").is_err());
        assert!(normalize_base("https://").is_err());
        assert!(normalize_base("https://x/a/../b").is_err());

        // 空格等百分号编码；绝对路径、非 ASCII、控制字符拒绝
        assert_eq!(
            join("https://x/dav/", "a b.wts").unwrap(),
            "https://x/dav/a%20b.wts"
        );
        assert_eq!(join("https://x/dav/", "").unwrap(), "https://x/dav/");
        assert!(join("https://x/dav/", "/abs").is_err());
        assert!(join("https://x/dav/", "词.wts").is_err());
        assert!(join("https://x/dav/", "a\nb").is_err());
    }

    #[test]
    fn propfind_entities_absolute_and_relative_hrefs() {
        let xml = r#"<D:multistatus xmlns:D="DAV:">
          <D:response><D:href>https://x/dav/wowtype-sync/v1/dict/a&amp;b.wts</D:href>
            <D:propstat><D:prop><D:getetag>&quot;e1&quot;</D:getetag>
              <D:getlastmodified>Mon, 08 Dec 2026 10:00:00 GMT</D:getlastmodified>
            </D:prop></D:propstat></D:response>
          <D:response><D:href>/dav/wowtype-sync/v1/dict/</D:href>
            <D:propstat><D:prop><D:collection/></D:prop></D:propstat></D:response>
          <D:response><D:href>/elsewhere/other/file.wts</D:href>
            <D:propstat><D:prop><D:getetag>"x"</D:getetag></D:prop></D:propstat></D:response>
          <D:response><D:href>wowtype-sync/v1/config/a.wts</D:href>
            <D:propstat><D:prop></D:prop></D:propstat></D:response>
        </D:multistatus>"#;
        let entries = parse_propfind(xml, "https://x/dav/").unwrap();
        assert_eq!(entries.len(), 3);

        // 绝对 URL、XML 实体、缺失 size
        assert_eq!(entries[0].path, "wowtype-sync/v1/dict/a&b.wts");
        assert_eq!(entries[0].etag.as_deref(), Some("\"e1\""));
        assert_eq!(
            entries[0].modified.as_deref(),
            Some("Mon, 08 Dec 2026 10:00:00 GMT")
        );
        assert_eq!(entries[0].size, None);
        assert!(!entries[0].is_dir);

        // collection 是目录；末尾 / 去掉
        assert_eq!(entries[1].path, "wowtype-sync/v1/dict");
        assert!(entries[1].is_dir);

        // base-relative href；无 ETag
        assert_eq!(entries[2].path, "wowtype-sync/v1/config/a.wts");
        assert_eq!(entries[2].etag, None);
        assert!(!entries[2].is_dir);
    }

    #[test]
    fn propfind_percent_encoded_href_and_bad_size() {
        let xml = r#"<d:multistatus xmlns:d="DAV:"><d:response>
          <d:href>/dav/wowtype-sync/v1/dict/a%20b.wts</d:href>
          <d:propstat><d:prop><d:getcontentlength>nope</d:getcontentlength></d:prop></d:propstat>
        </d:response></d:multistatus>"#;
        let entries = parse_propfind(xml, "https://x/dav/").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "wowtype-sync/v1/dict/a b.wts");
        assert_eq!(entries[0].size, None);
    }

    #[test]
    fn empty_etag_and_modified_are_none_and_do_not_overwrite() {
        let xml = r#"<d:multistatus xmlns:d="DAV:">
          <d:response><d:href>/dav/a.wts</d:href>
            <d:propstat><d:prop><d:getetag/><d:getlastmodified></d:getlastmodified></d:prop>
              <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
          </d:response>
          <d:response><d:href>/dav/b.wts</d:href>
            <d:propstat><d:prop><d:getetag>"real"</d:getetag>
              <d:getlastmodified>Mon, 08 Dec 2026 10:00:00 GMT</d:getlastmodified></d:prop>
              <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
            <d:propstat><d:prop><d:getetag/><d:getlastmodified/></d:prop>
              <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
          </d:response>
        </d:multistatus>"#;
        let entries = parse_propfind(xml, "https://x/dav/").unwrap();
        assert_eq!(entries.len(), 2);

        // 单独的空元素就是缺失，不能变成 Some("")。
        assert_eq!(entries[0].etag, None);
        assert_eq!(entries[0].modified, None);

        // 200 propstat 的有效值不能被后面的 404 propstat 空元素覆盖。
        assert_eq!(entries[1].etag.as_deref(), Some("\"real\""));
        assert_eq!(
            entries[1].modified.as_deref(),
            Some("Mon, 08 Dec 2026 10:00:00 GMT")
        );
    }
}
