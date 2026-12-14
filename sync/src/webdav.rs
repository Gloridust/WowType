//! WebDAV 客户端：URL 处理、PROPFIND 解析，以及基于系统 `curl` 的 HTTP 动词。
//!
//! 云端路径全部是 ASCII：`wowtype-sync/v1/{dict,config}/devices/<16-hex>.wts`、
//! `master.wts`、`backups/<UTC>/`、`lock`。
//!
//! 和 [`crate::relay`] 一样走系统的 `curl`（`curl -K -`，配置从标准输入给，密码不出现在
//! 命令行里）：不用把 TLS 库编进输入法，代理、证书也都跟着系统走。请求正文（可能含二进制）
//! 写进临时文件，不塞进 curl 配置字符串。

use std::fmt;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
    /// 用户名、密码不对，或者没有权限。
    Unauthorized,
    /// 地址不对，或者文件不存在。
    NotFound,
    /// 服务器不支持这个操作。
    Unsupported,
    /// 条件请求不满足（例如 `If-None-Match`）。
    Precondition,
    /// 服务器要求重定向。这里不自动跟随：`307`/`308` 可以由上层换到 `location`
    /// 重发同一个请求，`301`/`302` 必须要求用户改用最终地址（不能悄悄改方法）。
    Redirect { code: u16, location: String },
    /// 服务器返回的不是 WebDAV 的 multistatus 响应。
    Xml,
    /// 读写配置、临时文件或网络 I/O 出错。
    Io(String),
    /// 客户端设置不合法（用户名里有冒号、凭据里有控制字符等）。
    Config(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Url(message) => write!(f, "WebDAV 地址不合法：{message}"),
            Error::Http(code) => write!(f, "WebDAV 服务器返回 HTTP {code}"),
            Error::Unauthorized => write!(f, "WebDAV 用户名、密码或应用密码不对，或者没有权限"),
            Error::NotFound => write!(f, "WebDAV 地址不对，或者文件不存在"),
            Error::Unsupported => write!(f, "WebDAV 服务器不支持这个操作"),
            Error::Precondition => write!(f, "WebDAV 条件请求不满足"),
            Error::Redirect { code, location } => {
                write!(f, "WebDAV 服务器要求重定向 HTTP {code}，新地址：{location}")
            }
            Error::Xml => write!(f, "WebDAV 返回的不是有效的 PROPFIND 响应"),
            Error::Io(message) => write!(f, "WebDAV 输入输出错误：{message}"),
            Error::Config(message) => write!(f, "WebDAV 设置错误：{message}"),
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
    // 用户名/密码要放在 `webdav.pass`/设置里，不能内嵌在地址里：否则会被
    // `webdav-status` 之类回显给设置界面或日志。
    if after_scheme[..authority_end].contains('@') {
        return Err(Error::Url(
            "地址里不能带用户名或密码（用户名在设置里单独填）".into(),
        ));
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

// ---------------------------------------------------------------------------
// HTTP 动词
// ---------------------------------------------------------------------------

/// 连接超时。总超时由 [`WebDav::timeout`] 决定。
const CONNECT_TIMEOUT_SECS: u64 = 10;
/// 网络错误和 5xx 最多重试几次（总共最多 3 次尝试）。
const MAX_RETRIES: u32 = 2;

/// 一个 WebDAV 客户端。密码只在给 curl 的配置（标准输入）里出现。
pub struct WebDav {
    base: String,
    user: String,
    pass: String,
    insecure: bool,
    timeout: Duration,
}

impl WebDav {
    /// 默认 60 秒总超时、校验 TLS。
    pub fn new(base: &str, user: &str, pass: &str) -> Result<Self, Error> {
        Self::with_options(base, user, pass, false, 60)
    }

    /// `timeout_secs` 是单次请求的总超时；连接超时固定 10 秒。
    pub fn with_options(
        base: &str,
        user: &str,
        pass: &str,
        insecure: bool,
        timeout_secs: u64,
    ) -> Result<Self, Error> {
        let base = normalize_base(base)?;
        if user.contains(':') {
            return Err(Error::Config("用户名里不能包含冒号".into()));
        }
        check_no_control(user, "用户名")?;
        check_no_control(pass, "密码")?;
        Ok(Self {
            base,
            user: user.to_string(),
            pass: pass.to_string(),
            insecure,
            timeout: Duration::from_secs(timeout_secs.max(1)),
        })
    }

    /// 「测试连接」：`PROPFIND` 根地址，状态码 2xx 且响应是有效的 multistatus 才算成功。
    pub fn test(&self) -> Result<(), Error> {
        let url = join(&self.base, "")?;
        let response = self.propfind(&url, "0")?;
        response.expect_success()?;
        let xml = std::str::from_utf8(&response.body).map_err(|_| Error::Xml)?;
        parse_propfind(xml, &self.base).map(|_| ())
    }

    /// 列出目录的直接子项（`PROPFIND` Depth: 1）。
    pub fn list(&self, path: &str) -> Result<Vec<Entry>, Error> {
        let url = join(&self.base, path)?;
        let response = self.propfind(&url, "1")?;
        response.expect_success()?;
        let xml = std::str::from_utf8(&response.body).map_err(|_| Error::Xml)?;
        parse_propfind(xml, &self.base)
    }

    pub fn get(&self, path: &str) -> Result<Vec<u8>, Error> {
        let url = join(&self.base, path)?;
        let response = self.request("GET", &url, None, &[], None)?;
        response.expect_success()?;
        Ok(response.body)
    }

    /// `etag` 没变时返回 `None`（304）。`etag` 是 `None` 就无条件 GET。
    pub fn get_if_changed(&self, path: &str, etag: Option<&str>) -> Result<Option<Vec<u8>>, Error> {
        let url = join(&self.base, path)?;
        let mut headers = Vec::new();
        if let Some(etag) = etag {
            check_no_control(etag, "ETag")?;
            headers.push(("If-None-Match", etag));
        }
        let response = self.request("GET", &url, None, &headers, None)?;
        match response.code {
            304 => Ok(None),
            200..=299 => Ok(Some(response.body)),
            _ => Err(response.error()),
        }
    }

    pub fn put(&self, path: &str, bytes: &[u8]) -> Result<(), Error> {
        let url = join(&self.base, path)?;
        let headers = [("Content-Type", "application/octet-stream")];
        let response = self.request("PUT", &url, None, &headers, Some(bytes))?;
        response.expect_success()
    }

    /// 只在文件不存在时创建。服务器返回 412 时返回 `false`。
    pub fn put_new(&self, path: &str, bytes: &[u8]) -> Result<bool, Error> {
        let url = join(&self.base, path)?;
        let headers = [
            ("If-None-Match", "*"),
            ("Content-Type", "application/octet-stream"),
        ];
        let response = self.request("PUT", &url, None, &headers, Some(bytes))?;
        match response.code {
            412 => Ok(false),
            200..=299 => Ok(true),
            _ => Err(response.error()),
        }
    }

    /// 建目录；405/409 当作已经存在。
    pub fn mkcol(&self, path: &str) -> Result<(), Error> {
        let url = join(&self.base, path)?;
        let response = self.request("MKCOL", &url, None, &[], None)?;
        match response.code {
            405 | 409 | 200..=299 => Ok(()),
            _ => Err(response.error()),
        }
    }

    /// 删除文件或目录；404 当作成功（幂等）。
    pub fn delete(&self, path: &str) -> Result<(), Error> {
        let url = join(&self.base, path)?;
        let response = self.request("DELETE", &url, None, &[], None)?;
        match response.code {
            404 | 200..=299 => Ok(()),
            _ => Err(response.error()),
        }
    }

    /// `MOVE`；`Destination` 用绝对 URL。服务器不支持（405/501）时返回 `false`，
    /// 调用方可以退化成 GET + PUT + DELETE。
    pub fn mv(&self, from: &str, to: &str) -> Result<bool, Error> {
        let from_url = join(&self.base, from)?;
        let to_url = join(&self.base, to)?;
        let headers = [("Destination", to_url.as_str())];
        let response = self.request("MOVE", &from_url, None, &headers, None)?;
        match response.code {
            405 | 501 => Ok(false),
            200..=299 => Ok(true),
            _ => Err(response.error()),
        }
    }

    fn propfind(&self, url: &str, depth: &str) -> Result<Response, Error> {
        const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop><d:resourcetype/><d:getetag/><d:getlastmodified/><d:getcontentlength/></d:prop>
</d:propfind>"#;
        let headers = [("Content-Type", "application/xml; charset=utf-8")];
        self.request(
            "PROPFIND",
            url,
            Some(depth),
            &headers,
            Some(BODY.as_bytes()),
        )
    }

    /// 发一个请求，返回状态码、正文和重定向目标。网络错误和 5xx 最多重试两次。
    fn request(
        &self,
        method: &str,
        url: &str,
        depth: Option<&str>,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<Response, Error> {
        // 正文写临时文件：curl 的配置已经占了标准输入，配置字符串里也不放二进制。
        let body_file = match body {
            Some(bytes) => Some(TempFile::write(bytes)?),
            None => None,
        };
        let mut last_error = Error::Io("WebDAV 请求失败".into());
        for attempt in 0..=MAX_RETRIES {
            match self.curl_once(method, url, depth, headers, body_file.as_ref()) {
                Ok(response) if response.code >= 500 && attempt < MAX_RETRIES => {
                    last_error = status_error(response.code);
                    sleep_before_retry(attempt);
                }
                Ok(response) => return Ok(response),
                Err(error) if matches!(error, Error::Io(_)) && attempt < MAX_RETRIES => {
                    last_error = error;
                    sleep_before_retry(attempt);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error)
    }

    fn curl_once(
        &self,
        method: &str,
        url: &str,
        depth: Option<&str>,
        headers: &[(&str, &str)],
        body: Option<&TempFile>,
    ) -> Result<Response, Error> {
        let config = self.config(method, url, depth, headers, body);
        let mut command = Command::new("curl");
        #[cfg(windows)]
        {
            // 调用方是窗口程序（设置窗口、后台同步进程）：不加这个会闪一个黑框
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
            .args(["-sS", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| Error::Io(format!("起不来 curl（{e}）")))?;
        let mut stdin = child.stdin.take().expect("stdin 是管道");
        let mut stdout = child.stdout.take().expect("stdout 是管道");
        let mut stderr = child.stderr.take().expect("stderr 是管道");
        let written = stdin.write_all(config.as_bytes());
        drop(stdin);
        let mut output = Vec::new();
        let read = stdout.read_to_end(&mut output);
        let mut errors = String::new();
        let _ = stderr.read_to_string(&mut errors);
        let status = child.wait();
        if written.is_err() || read.is_err() {
            return Err(Error::Io("和 curl 说不上话".into()));
        }
        if !status.map(|s| s.success()).unwrap_or(false) {
            return Err(Error::Io(curl_reason(&errors)));
        }
        // write-out 在正文后面追加了 "\n%{http_code}\n%{redirect_url}"。
        // 从末尾倒着切：最后一行是重定向目标，倒数第二行是状态码，前面都是正文。
        let mut tail = output.rsplitn(3, |byte| *byte == b'\n');
        let redirect = tail
            .next()
            .ok_or_else(|| Error::Io("curl 没有返回重定向目标".into()))?;
        let redirect = String::from_utf8_lossy(redirect).into_owned();
        let code = tail
            .next()
            .and_then(|line| std::str::from_utf8(line).ok())
            .map(str::trim)
            .and_then(|text| text.parse::<u16>().ok())
            .ok_or_else(|| Error::Io("curl 返回的状态码读不懂".into()))?;
        let body = tail.next().unwrap_or(&[]).to_vec();
        Ok(Response {
            code,
            body,
            redirect,
        })
    }

    fn config(
        &self,
        method: &str,
        url: &str,
        depth: Option<&str>,
        headers: &[(&str, &str)],
        body: Option<&TempFile>,
    ) -> String {
        let mut config = String::new();
        push_option(&mut config, "url", url);
        push_option(&mut config, "request", method);
        push_option(&mut config, "user", &format!("{}:{}", self.user, self.pass));
        config.push_str(&format!("connect-timeout = {CONNECT_TIMEOUT_SECS}\n"));
        config.push_str(&format!("max-time = {}\n", self.timeout.as_secs().max(1)));
        config.push_str("write-out = \"\\n%{http_code}\\n%{redirect_url}\"\n");
        // 大正文时别让 curl 停下来等 100-continue。
        config.push_str("header = \"Expect:\"\n");
        if let Some(depth) = depth {
            push_option(&mut config, "header", &format!("Depth: {depth}"));
        }
        for (name, value) in headers {
            push_option(&mut config, "header", &format!("{name}: {value}"));
        }
        if let Some(file) = body {
            push_option(
                &mut config,
                "data-binary",
                &format!("@{}", file.path.display()),
            );
        }
        if self.insecure {
            config.push_str("insecure\n");
        }
        if is_loopback(&self.base) {
            // 本机测试别被系统代理接管。
            config.push_str("noproxy = \"*\"\n");
        }
        config
    }
}

fn sleep_before_retry(attempt: u32) {
    std::thread::sleep(Duration::from_millis(100 * u64::from(attempt + 1)));
}

/// 一次 curl 请求的结果。
struct Response {
    code: u16,
    body: Vec<u8>,
    /// `%{redirect_url}`：服务器给了 3xx 时，Location 指向的绝对地址；否则为空。
    redirect: String,
}

impl Response {
    fn expect_success(&self) -> Result<(), Error> {
        if (200..=299).contains(&self.code) {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn error(&self) -> Error {
        if (300..=399).contains(&self.code) {
            // 不自动跟随：上层用 location 决定是重发（307/308）还是要求用户改地址。
            Error::Redirect {
                code: self.code,
                location: self.redirect.clone(),
            }
        } else {
            status_error(self.code)
        }
    }
}

fn status_error(code: u16) -> Error {
    match code {
        401 | 403 => Error::Unauthorized,
        404 => Error::NotFound,
        405 | 501 => Error::Unsupported,
        412 => Error::Precondition,
        _ => Error::Http(code),
    }
}

fn check_no_control(value: &str, what: &str) -> Result<(), Error> {
    if value.chars().any(char::is_control) {
        Err(Error::Config(format!("{what}里不能有控制字符")))
    } else {
        Ok(())
    }
}

/// 写进 curl 配置字符串：引号括起来，转义 `\` 和 `"`。
fn push_option(config: &mut String, name: &str, value: &str) {
    config.push_str(name);
    config.push_str(" = \"");
    for character in value.chars() {
        match character {
            '\\' => config.push_str("\\\\"),
            '"' => config.push_str("\\\""),
            _ => config.push(character),
        }
    }
    config.push_str("\"\n");
}

fn is_loopback(url: &str) -> bool {
    let Some(after_scheme) = url.split("://").nth(1) else {
        return false;
    };
    let authority = after_scheme.split('/').next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => host,
            _ => authority,
        }
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// curl 的报错里挑一句给人看的。
fn curl_reason(stderr: &str) -> String {
    let line = stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    let line = line.strip_prefix("curl: ").unwrap_or(line);
    if line.is_empty() {
        "网络不通".to_string()
    } else {
        line.chars().take(120).collect()
    }
}

/// 请求正文用的临时文件，离开作用域就删掉。权限尽量收紧。
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn write(bytes: &[u8]) -> Result<Self, Error> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let mut last_error = None;
        for _ in 0..16 {
            let name = format!(
                "wowtype-sync-{}-{}-{nanos}.tmp",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    file.write_all(bytes)
                        .map_err(|e| Error::Io(format!("写临时文件失败：{e}")))?;
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_error = Some(error);
                }
                Err(error) => return Err(Error::Io(format!("建临时文件失败：{error}"))),
            }
        }
        Err(Error::Io(format!(
            "建临时文件失败：{}",
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "文件名冲突".to_string())
        )))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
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
        // 用户名/密码不能内嵌（会被状态 JSON/日志回显）。
        assert!(normalize_base("https://user:pass@x/dav").is_err());
        assert!(normalize_base("https://user@x/dav").is_err());
        // 邮箱样子的主机名不是 userinfo 之外的歧义写法，同样拒绝。
        assert!(normalize_base("https://a@b@x/dav").is_err());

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

    // ---- Task 3：HTTP 动词。用 127.0.0.1 上的最小 HTTP/1.1 服务器。 ----

    use std::collections::{HashMap, HashSet};
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TestMode {
        /// 强 ETag、需要 Basic 认证。
        BasicAuth,
        StrongEtag,
        WeakEtag,
        NoEtag,
        /// 返回一个 200 的 HTML 页面，不是 WebDAV。
        Html,
        /// 每个请求都用 301 指到别处。
        Redirect,
        /// 每个请求都用 307 指到 `/final/`。
        Redirect307,
        /// 第一个请求回 500，之后正常（强 ETag）。
        RetryOnce,
    }

    struct TestHttp {
        addr: SocketAddr,
        url: String,
        stop: Arc<AtomicBool>,
        state: Arc<Mutex<ServerState>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestHttp {
        fn start(mode: TestMode) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = Arc::clone(&stop);
            let state = Arc::new(Mutex::new(ServerState::new()));
            let state_thread = Arc::clone(&state);
            let thread = std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop_thread.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    handle(&mut stream, mode, &state_thread);
                }
            });
            Self {
                addr,
                url: format!("http://{addr}"),
                stop,
                state,
                thread: Some(thread),
            }
        }

        fn url(&self) -> String {
            self.url.clone()
        }

        /// 收到过多少个请求（含第一个 500）。用来确认重试次数。
        fn requests(&self) -> usize {
            self.state.lock().unwrap().requests
        }
    }

    impl Drop for TestHttp {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            // 叫醒卡在 accept 上的线程。
            let _ = TcpStream::connect(self.addr);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct ServerState {
        files: HashMap<String, Vec<u8>>,
        dirs: HashSet<String>,
        /// 收到的请求总数。
        requests: usize,
    }

    impl ServerState {
        fn new() -> Self {
            let files = HashMap::from([
                ("a.wts".to_string(), b"hello".to_vec()),
                ("b.wts".to_string(), b"world".to_vec()),
            ]);
            Self {
                files,
                dirs: HashSet::new(),
                requests: 0,
            }
        }
    }

    struct Request {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn read_request(stream: &mut TcpStream) -> Option<Request> {
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..read]);
            let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
                if buffer.len() > 128 * 1024 {
                    return None;
                }
                continue;
            };

            let head = std::str::from_utf8(&buffer[..end]).ok()?;
            let mut lines = head.split("\r\n");
            let mut first = lines.next()?.split_whitespace();
            let method = first.next()?.to_string();
            let path = first.next()?.split('?').next().unwrap_or("").to_string();
            let mut headers = Vec::new();
            for line in lines {
                if let Some((name, value)) = line.split_once(':') {
                    headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
                }
            }
            let length = headers
                .iter()
                .find(|(key, _)| key == "content-length")
                .and_then(|(_, value)| value.parse::<usize>().ok())
                .unwrap_or(0);
            let body_start = end + 4;
            while buffer.len() < body_start + length {
                let read = stream.read(&mut chunk).ok()?;
                if read == 0 {
                    return None;
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            return Some(Request {
                method,
                path,
                headers,
                body: buffer[body_start..body_start + length].to_vec(),
            });
        }
    }

    fn respond(stream: &mut TcpStream, status: u16, headers: &[(&str, String)], body: &[u8]) {
        let reason = match status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            207 => "Multi-Status",
            301 => "Moved Permanently",
            307 => "Temporary Redirect",
            304 => "Not Modified",
            400 => "Bad Request",
            401 => "Unauthorized",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            412 => "Precondition Failed",
            500 => "Internal Server Error",
            501 => "Not Implemented",
            507 => "Insufficient Storage",
            _ => "Status",
        };
        let mut head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn etag(mode: TestMode) -> Option<&'static str> {
        match mode {
            TestMode::BasicAuth | TestMode::StrongEtag | TestMode::RetryOnce => Some("\"v1\""),
            TestMode::WeakEtag => Some("W/\"v1\""),
            TestMode::NoEtag | TestMode::Html | TestMode::Redirect | TestMode::Redirect307 => None,
        }
    }

    fn multistatus(mode: TestMode) -> String {
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\">",
        );
        for name in ["a.wts", "b.wts"] {
            xml.push_str(&format!(
                "<d:response><d:href>/{name}</d:href><d:propstat><d:prop><d:resourcetype/>"
            ));
            if let Some(tag) = etag(mode) {
                xml.push_str(&format!("<d:getetag>{tag}</d:getetag>"));
            }
            xml.push_str(
                "<d:getlastmodified>Mon, 08 Dec 2026 10:00:00 GMT</d:getlastmodified>\
                 <d:getcontentlength>5</d:getcontentlength></d:prop>\
                 <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
            );
        }
        xml.push_str("</d:multistatus>");
        xml
    }

    fn same_etag(left: &str, right: &str) -> bool {
        // If-None-Match 用弱比较：忽略 W/ 前缀。
        left.trim().trim_start_matches("W/") == right.trim().trim_start_matches("W/")
    }

    /// 从绝对 URL（或路径）里取路径部分，再去掉开头的 `/`。
    fn destination_path(value: &str) -> Option<String> {
        if !(value.starts_with("http://") || value.starts_with("https://")) {
            return None;
        }
        let after_scheme = &value[value.find("://")? + 3..];
        match after_scheme.find('/') {
            Some(index) => Some(after_scheme[index..].trim_start_matches('/').to_string()),
            None => None,
        }
    }

    fn handle(stream: &mut TcpStream, mode: TestMode, state: &Mutex<ServerState>) {
        let Some(request) = read_request(stream) else {
            return;
        };
        let request_number = {
            let mut state = state.lock().unwrap();
            state.requests += 1;
            state.requests
        };
        if header(&request, "authorization") != Some("Basic dTpw") {
            respond(
                stream,
                401,
                &[(
                    "WWW-Authenticate",
                    "Basic realm=\"wowtype-test\"".to_string(),
                )],
                b"",
            );
            return;
        }
        // 5xx 重试：第一次失败，第二次走正常路径。
        if mode == TestMode::RetryOnce && request_number == 1 {
            respond(stream, 500, &[], b"");
            return;
        }
        if mode == TestMode::Html {
            respond(
                stream,
                200,
                &[("Content-Type", "text/html".to_string())],
                b"<html><body>not a WebDAV server</body></html>",
            );
            return;
        }
        if mode == TestMode::Redirect {
            respond(stream, 301, &[("Location", "/moved/".to_string())], b"");
            return;
        }
        if mode == TestMode::Redirect307 {
            respond(stream, 307, &[("Location", "/final/".to_string())], b"");
            return;
        }

        let path = request.path.trim_start_matches('/').to_string();
        match request.method.as_str() {
            "PROPFIND" => {
                let xml = multistatus(mode);
                respond(
                    stream,
                    207,
                    &[("Content-Type", "application/xml; charset=utf-8".to_string())],
                    xml.as_bytes(),
                );
            }
            "GET" => {
                if let (Some(tag), Some(condition)) =
                    (etag(mode), header(&request, "if-none-match"))
                {
                    if same_etag(tag, condition) {
                        respond(stream, 304, &[], b"");
                        return;
                    }
                }
                let state = state.lock().unwrap();
                match state.files.get(&path).cloned() {
                    Some(body) => {
                        let mut headers =
                            vec![("Content-Type", "application/octet-stream".to_string())];
                        if let Some(tag) = etag(mode) {
                            headers.push(("ETag", tag.to_string()));
                        }
                        respond(stream, 200, &headers, &body);
                    }
                    None => respond(stream, 404, &[], b""),
                }
            }
            "PUT" => {
                let mut state = state.lock().unwrap();
                if header(&request, "if-none-match") == Some("*") && state.files.contains_key(&path)
                {
                    respond(stream, 412, &[], b"");
                } else {
                    state.files.insert(path, request.body);
                    respond(stream, 201, &[], b"");
                }
            }
            "MKCOL" => {
                let mut state = state.lock().unwrap();
                if state.dirs.contains(&path) || state.files.contains_key(&path) {
                    respond(stream, 405, &[], b"");
                } else {
                    state.dirs.insert(path);
                    respond(stream, 201, &[], b"");
                }
            }
            "DELETE" => {
                let mut state = state.lock().unwrap();
                let removed = state.files.remove(&path).is_some() | state.dirs.remove(&path);
                if removed {
                    respond(stream, 204, &[], b"");
                } else {
                    respond(stream, 404, &[], b"");
                }
            }
            "MOVE" => {
                let destination = header(&request, "destination").and_then(destination_path);
                let mut state = state.lock().unwrap();
                match destination {
                    Some(destination) if state.files.contains_key(&path) => {
                        let body = state.files.remove(&path).unwrap();
                        state.files.insert(destination, body);
                        respond(stream, 201, &[], b"");
                    }
                    _ => respond(stream, 404, &[], b""),
                }
            }
            _ => respond(stream, 405, &[], b""),
        }
    }

    #[test]
    fn auth_list_get_put() {
        let server = TestHttp::start(TestMode::BasicAuth);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        dav.test().unwrap();
        let entries = dav.list("").unwrap();
        assert_eq!(entries.len(), 2);
        dav.put("a.wts", b"hello").unwrap();
        assert_eq!(dav.get("a.wts").unwrap(), b"hello");
        assert_eq!(dav.put_new("a.wts", b"x").unwrap(), false); // 412
    }

    #[test]
    fn conditional_and_errors() {
        let server = TestHttp::start(TestMode::NoEtag);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        assert!(dav.get_if_changed("a.wts", None).unwrap().is_some());
        let weak = TestHttp::start(TestMode::WeakEtag);
        let dav = WebDav::new(&weak.url(), "u", "p").unwrap();
        assert_eq!(dav.list("").unwrap()[0].etag.as_deref(), Some("W/\"v1\""));
        let bad = TestHttp::start(TestMode::Html);
        assert!(WebDav::new(&bad.url(), "u", "p").unwrap().test().is_err());
    }

    #[test]
    fn verbs_and_status_mapping() {
        let server = TestHttp::start(TestMode::StrongEtag);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();

        assert_eq!(dav.get("missing.wts").err(), Some(Error::NotFound));
        // DELETE 把 404 当成功；不存在的文件删两次都不报错。
        dav.delete("missing.wts").unwrap();

        // MKCOL 幂等：第二次的 405 视为已存在。
        dav.mkcol("dir").unwrap();
        dav.mkcol("dir").unwrap();

        dav.put("gone.wts", b"x").unwrap();
        dav.delete("gone.wts").unwrap();
        dav.delete("gone.wts").unwrap();
        assert_eq!(dav.get("gone.wts").err(), Some(Error::NotFound));

        dav.put("old.wts", b"z").unwrap();
        assert!(dav.mv("old.wts", "new.wts").unwrap());
        assert_eq!(dav.get("new.wts").unwrap(), b"z");
        assert_eq!(dav.mv("missing.wts", "x.wts").err(), Some(Error::NotFound));

        assert!(dav.put_new("fresh.wts", b"1").unwrap());
        assert!(!dav.put_new("fresh.wts", b"2").unwrap());

        // 条件 GET：拿 list 里的强 ETag 再请求，304 -> None。
        let tag = dav.list("").unwrap()[0].etag.clone().unwrap();
        assert_eq!(dav.get_if_changed("a.wts", Some(&tag)).unwrap(), None);

        // 认证错映射成 Unauthorized。
        let wrong = WebDav::new(&server.url(), "u", "bad").unwrap();
        assert_eq!(wrong.test().err(), Some(Error::Unauthorized));
    }

    #[test]
    fn redirects_carry_the_target() {
        // 301/302：只报错，绝不悄悄改方法。
        let server = TestHttp::start(TestMode::Redirect);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        match dav.put("a.wts", b"x") {
            Err(Error::Redirect { code, location }) => {
                assert_eq!(code, 301);
                assert!(location.ends_with("/moved/"), "{location}");
            }
            other => panic!("expected Redirect, got {other:?}"),
        }

        // 307/308：带上 Location，上层可以重发同一个请求。
        let server = TestHttp::start(TestMode::Redirect307);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        match dav.put("a.wts", b"x") {
            Err(Error::Redirect { code, location }) => {
                assert_eq!(code, 307);
                assert!(location.ends_with("/final/"), "{location}");
            }
            other => panic!("expected Redirect, got {other:?}"),
        }
    }

    #[test]
    fn binary_body_and_config_safety() {
        let server = TestHttp::start(TestMode::StrongEtag);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        let payload = b"\x00\xff\n\"\\payload";
        dav.put("bin.wts", payload).unwrap();
        assert_eq!(dav.get("bin.wts").unwrap(), payload);

        // 正文只以临时文件名进配置；配置里不能出现正文内容。
        let file = TempFile::write(payload).unwrap();
        let config = dav.config("PUT", "http://example.invalid/x", None, &[], Some(&file));
        assert!(config.contains("data-binary = \"@"), "{config}");
        assert!(!config.contains("payload"), "{config}");
        assert!(!config.contains('\u{0}'));
    }

    #[test]
    fn retries_5xx_but_not_4xx() {
        let server = TestHttp::start(TestMode::RetryOnce);
        let dav = WebDav::new(&server.url(), "u", "p").unwrap();
        dav.put("retry.wts", b"ok").unwrap(); // 第一次 500，第二次成功
        assert_eq!(server.requests(), 2, "5xx 应该重试一次");
        assert_eq!(dav.get("retry.wts").unwrap(), b"ok");
        assert_eq!(server.requests(), 3);

        // 4xx 只尝试一次。
        let server = TestHttp::start(TestMode::BasicAuth);
        let dav = WebDav::new(&server.url(), "u", "bad").unwrap();
        assert_eq!(dav.test().err(), Some(Error::Unauthorized));
        assert_eq!(server.requests(), 1, "4xx 不该重试");
    }

    #[test]
    fn insecure_option_is_forwarded() {
        let config = |dav: &WebDav| dav.config("GET", "https://example.invalid/", None, &[], None);
        let strict = WebDav::with_options("https://example.invalid", "u", "p", false, 30).unwrap();
        assert!(!config(&strict)
            .lines()
            .any(|line| line.trim() == "insecure"));
        let lax = WebDav::with_options("https://example.invalid", "u", "p", true, 30).unwrap();
        assert!(config(&lax).lines().any(|line| line.trim() == "insecure"));
    }

    #[test]
    fn credentials_are_validated() {
        let server = TestHttp::start(TestMode::BasicAuth);
        assert!(WebDav::new(&server.url(), "u\n", "p").is_err());
        assert!(WebDav::new(&server.url(), "u", "p\n").is_err());
        assert!(WebDav::new("ftp://x", "u", "p").is_err());
        let dav = WebDav::with_options(&server.url(), "u", "p", false, 30).unwrap();
        dav.test().unwrap();
    }
}
