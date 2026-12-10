//! 存储抽象：同步编排只通过 [`Storage`] 触碰云端。
//!
//! 生产环境用 [`wowtype_sync::webdav::WebDav`]；测试用 [`MemoryStorage`]，
//! 不碰网络，也方便注入 `mv` 不支持、上传失败等情形。

#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::sync::Mutex;

/// 云端的一个资源。字段含义与 [`wowtype_sync::webdav::Entry`] 一致。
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

impl From<wowtype_sync::webdav::Entry> for Entry {
    fn from(entry: wowtype_sync::webdav::Entry) -> Self {
        Self {
            path: entry.path,
            etag: entry.etag,
            modified: entry.modified,
            size: entry.size,
            is_dir: entry.is_dir,
        }
    }
}

/// 同步编排唯一依赖的 I/O 接口。
///
/// 错误统一成可以直接展示给用户的 `String`；调用方不需要认识 WebDAV 的错误类型。
pub trait Storage {
    /// 列出 `dir` 的直接子项（文件加一层子目录）。
    fn list(&self, dir: &str) -> Result<Vec<Entry>, String>;
    /// 读取整个文件；不存在是错误。
    fn get(&self, path: &str) -> Result<Vec<u8>, String>;
    /// ETag 没变时返回 `None`；`etag` 是 `None` 就无条件读取。
    fn get_if_changed(&self, path: &str, etag: Option<&str>) -> Result<Option<Vec<u8>>, String>;
    /// 覆盖写入。
    fn put(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
    /// 只在文件不存在时写入；已存在返回 `false`。
    fn put_new(&self, path: &str, bytes: &[u8]) -> Result<bool, String>;
    /// 建目录；已经存在不算错误。
    fn mkcol(&self, path: &str) -> Result<(), String>;
    /// 删除文件或目录；不存在不算错误。
    fn delete(&self, path: &str) -> Result<(), String>;
    /// 移动；服务器不支持时返回 `false`，调用方可以退化成读 + 写 + 删。
    fn mv(&self, from: &str, to: &str) -> Result<bool, String>;
}

/// 去掉 PROPFIND 结果里代表被请求目录自身的那一项。
///
/// WebDAV 的 Depth 1 响应会包含 collection 本身；trait 约定 `list` 只返回直接子项，
/// 所以这里按规范化后的路径精确比较并过滤。根目录自身没有相对路径，本来就不会出现。
fn drop_self(entries: Vec<Entry>, dir: &str) -> Vec<Entry> {
    let dir = dir.trim_matches('/');
    entries
        .into_iter()
        .filter(|entry| entry.path.trim_matches('/') != dir)
        .collect()
}

impl Storage for wowtype_sync::webdav::WebDav {
    fn list(&self, dir: &str) -> Result<Vec<Entry>, String> {
        // 显式写全路径，避免落到同名固有方法上造成歧义。
        let entries = wowtype_sync::webdav::WebDav::list(self, dir)
            .map(|entries| entries.into_iter().map(Entry::from).collect())
            .map_err(|error| error.to_string())?;
        Ok(drop_self(entries, dir))
    }

    fn get(&self, path: &str) -> Result<Vec<u8>, String> {
        wowtype_sync::webdav::WebDav::get(self, path).map_err(|error| error.to_string())
    }

    fn get_if_changed(&self, path: &str, etag: Option<&str>) -> Result<Option<Vec<u8>>, String> {
        wowtype_sync::webdav::WebDav::get_if_changed(self, path, etag)
            .map_err(|error| error.to_string())
    }

    fn put(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        wowtype_sync::webdav::WebDav::put(self, path, bytes).map_err(|error| error.to_string())
    }

    fn put_new(&self, path: &str, bytes: &[u8]) -> Result<bool, String> {
        wowtype_sync::webdav::WebDav::put_new(self, path, bytes).map_err(|error| error.to_string())
    }

    fn mkcol(&self, path: &str) -> Result<(), String> {
        wowtype_sync::webdav::WebDav::mkcol(self, path).map_err(|error| error.to_string())
    }

    fn delete(&self, path: &str) -> Result<(), String> {
        wowtype_sync::webdav::WebDav::delete(self, path).map_err(|error| error.to_string())
    }

    fn mv(&self, from: &str, to: &str) -> Result<bool, String> {
        wowtype_sync::webdav::WebDav::mv(self, from, to).map_err(|error| error.to_string())
    }
}

/// 去掉路径首尾的 `/`，让 `a/x`、`/a/x`、`a/x/` 指向同一个键。
#[cfg(test)]
fn normalize(path: &str) -> String {
    path.trim_matches('/').to_string()
}

/// ETag 原文。计数器保证每次写入都换一个新值。
#[cfg(test)]
fn etag_string(counter: u64) -> String {
    format!("\"{counter}\"")
}

/// 内存里的假 WebDAV，只用于测试。
///
/// 只保存文件，目录由路径推导：`list("a")` 把 `a/x.wts` 当成文件、把
/// `a/b/y.wts` 里的 `a/b` 当成子目录。空的 `mkcol` 目录不会被列出，但
/// `mkcol` 本身幂等，编排可以照常调用。
#[cfg(test)]
pub struct MemoryStorage {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    etags: Mutex<BTreeMap<String, u64>>,
    /// `false` 时 [`Storage::mv`] 返回 `Ok(false)`，用来测试退化路径。
    pub mv_supported: bool,
    /// `true` 时 [`Storage::put`] 返回错误，用来测试上传失败。
    pub fail_put: bool,
    /// `true` 时 [`Storage::put_new`] 返回错误，模拟不支持条件 PUT 的服务器。
    pub put_new_unsupported: bool,
}

#[cfg(test)]
impl MemoryStorage {
    pub fn new() -> Self {
        Self {
            files: Mutex::new(BTreeMap::new()),
            etags: Mutex::new(BTreeMap::new()),
            mv_supported: true,
            fail_put: false,
            put_new_unsupported: false,
        }
    }

    /// 测试夹具：直接写入内容并分配新 ETag，不受 [`Self::fail_put`] 影响。
    pub fn put_raw(&self, path: &str, bytes: &[u8]) {
        self.write(path, bytes);
    }

    /// 测试夹具：直接读取内容，不存在返回 `None`。
    pub fn get_raw(&self, path: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .expect("MemoryStorage files poisoned")
            .get(&normalize(path))
            .cloned()
    }

    /// 当前 ETag 原文；文件不存在返回 `None`。
    pub fn etag(&self, path: &str) -> Option<String> {
        self.etags
            .lock()
            .expect("MemoryStorage etags poisoned")
            .get(&normalize(path))
            .map(|counter| etag_string(*counter))
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = normalize(path);
        self.files
            .lock()
            .expect("MemoryStorage files poisoned")
            .insert(path.clone(), bytes.to_vec());
        self.bump_etag(&path);
    }

    fn bump_etag(&self, path: &str) {
        let mut etags = self.etags.lock().expect("MemoryStorage etags poisoned");
        let next = etags.values().copied().max().unwrap_or(0) + 1;
        etags.insert(path.to_string(), next);
    }
}

#[cfg(test)]
impl Default for MemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl Storage for MemoryStorage {
    fn list(&self, dir: &str) -> Result<Vec<Entry>, String> {
        let dir = normalize(dir);
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };

        let files = self.files.lock().expect("MemoryStorage files poisoned");
        let etags = self.etags.lock().expect("MemoryStorage etags poisoned");
        let mut entries: BTreeMap<String, Entry> = BTreeMap::new();

        for (path, bytes) in files.iter() {
            let Some(rest) = path.strip_prefix(&prefix) else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            match rest.split_once('/') {
                // 直接子文件。
                None => {
                    entries.insert(
                        path.clone(),
                        Entry {
                            path: path.clone(),
                            etag: etags.get(path).map(|counter| etag_string(*counter)),
                            modified: None,
                            size: Some(bytes.len() as u64),
                            is_dir: false,
                        },
                    );
                }
                // 更深的路径：只在直接子目录这一层出现一次。
                Some((segment, _)) if !segment.is_empty() => {
                    let child = format!("{prefix}{segment}");
                    entries.entry(child.clone()).or_insert(Entry {
                        path: child,
                        etag: None,
                        modified: None,
                        size: None,
                        is_dir: true,
                    });
                }
                Some(_) => {}
            }
        }

        Ok(entries.into_values().collect())
    }

    fn get(&self, path: &str) -> Result<Vec<u8>, String> {
        self.get_raw(path)
            .ok_or_else(|| format!("MemoryStorage: 文件不存在：{path}"))
    }

    fn get_if_changed(&self, path: &str, etag: Option<&str>) -> Result<Option<Vec<u8>>, String> {
        let path = normalize(path);
        let files = self.files.lock().expect("MemoryStorage files poisoned");
        let bytes = files
            .get(&path)
            .ok_or_else(|| format!("MemoryStorage: 文件不存在：{path}"))?;
        let current = self
            .etags
            .lock()
            .expect("MemoryStorage etags poisoned")
            .get(&path)
            .map(|counter| etag_string(*counter));

        let unchanged = matches!((etag, current.as_deref()), (Some(old), Some(new)) if old == new);
        if unchanged {
            Ok(None)
        } else {
            Ok(Some(bytes.clone()))
        }
    }

    fn put(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        if self.fail_put {
            return Err("MemoryStorage: 注入的 PUT 失败".into());
        }
        self.write(path, bytes);
        Ok(())
    }

    fn put_new(&self, path: &str, bytes: &[u8]) -> Result<bool, String> {
        if self.put_new_unsupported {
            return Err("MemoryStorage: 注入的条件 PUT 不支持".into());
        }
        let path = normalize(path);
        let mut files = self.files.lock().expect("MemoryStorage files poisoned");
        if files.contains_key(&path) {
            return Ok(false);
        }
        files.insert(path.clone(), bytes.to_vec());
        drop(files);
        self.bump_etag(&path);
        Ok(true)
    }

    fn mkcol(&self, _path: &str) -> Result<(), String> {
        // 目录由文件路径推导；重复建目录和真实 WebDAV 的 405 一样被接受。
        Ok(())
    }

    fn delete(&self, path: &str) -> Result<(), String> {
        let path = normalize(path);
        let prefix = format!("{path}/");
        let mut files = self.files.lock().expect("MemoryStorage files poisoned");
        let mut etags = self.etags.lock().expect("MemoryStorage etags poisoned");

        // 文件本身，或者目录下的所有内容。
        let removed: Vec<String> = files
            .keys()
            .filter(|existing| **existing == path || existing.starts_with(&prefix))
            .cloned()
            .collect();
        for existing in removed {
            files.remove(&existing);
            etags.remove(&existing);
        }
        // 不存在时什么也不做：DELETE 是幂等的。
        Ok(())
    }

    fn mv(&self, from: &str, to: &str) -> Result<bool, String> {
        if !self.mv_supported {
            return Ok(false);
        }

        let from = normalize(from);
        let to = normalize(to);
        let prefix = format!("{from}/");
        let mut files = self.files.lock().expect("MemoryStorage files poisoned");
        let mut etags = self.etags.lock().expect("MemoryStorage etags poisoned");

        // 收集文件本身（目录则为它下面的全部内容），按路径排序保证结果确定。
        let mut moves: Vec<String> = files
            .keys()
            .filter(|existing| **existing == from || existing.starts_with(&prefix))
            .cloned()
            .collect();
        if moves.is_empty() {
            return Err(format!("MemoryStorage: 文件不存在：{from}"));
        }
        moves.sort();

        for existing in moves {
            let target = format!(
                "{to}{}",
                existing
                    .strip_prefix(&from)
                    .expect("collected paths start with `from`")
            );
            let bytes = files
                .remove(&existing)
                .expect("path was collected from files");
            let counter = etags.remove(&existing);
            files.insert(target.clone(), bytes);
            match counter {
                Some(counter) => {
                    etags.insert(target, counter);
                }
                None => {
                    // 目录项本身没有 ETag，给目标路径分配一个。
                    let next = etags.values().copied().max().unwrap_or(0) + 1;
                    etags.insert(target, next);
                }
            }
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_storage_roundtrip() {
        let s = MemoryStorage::new();
        s.mkcol("a").unwrap();
        s.put("a/x.wts", b"1").unwrap();
        assert_eq!(s.get("a/x.wts").unwrap(), b"1");
        assert_eq!(s.list("a").unwrap().len(), 1);
        assert!(s.put_new("a/x.wts", b"2").unwrap() == false);
        assert!(s.mv("a/x.wts", "a/y.wts").unwrap());
        assert_eq!(s.get("a/y.wts").unwrap(), b"1");
    }

    #[test]
    fn get_if_changed_uses_incrementing_etags() {
        let s = MemoryStorage::new();
        s.put("a/x.wts", b"1").unwrap();
        let etag = s.etag("a/x.wts").unwrap();
        assert_eq!(s.get_if_changed("a/x.wts", Some(&etag)).unwrap(), None);

        s.put("a/x.wts", b"2").unwrap();
        let new_etag = s.etag("a/x.wts").unwrap();
        assert_ne!(etag, new_etag);
        assert_eq!(
            s.get_if_changed("a/x.wts", Some(&etag)).unwrap().unwrap(),
            b"2"
        );
        // 没有 ETag 时无条件返回内容。
        assert_eq!(s.get_if_changed("a/x.wts", None).unwrap().unwrap(), b"2");
    }

    #[test]
    fn mkcol_is_idempotent_and_delete_of_missing_is_ok() {
        let s = MemoryStorage::new();
        s.mkcol("a").unwrap();
        s.mkcol("a").unwrap();
        s.delete("a/missing.wts").unwrap();
        s.delete("a/missing.wts").unwrap();
        assert!(s.get("a/missing.wts").is_err());
    }

    #[test]
    fn list_returns_direct_children_only() {
        let s = MemoryStorage::new();
        s.put("a/x.wts", b"1").unwrap();
        s.put("a/b/y.wts", b"2").unwrap();
        let entries = s.list("a").unwrap();
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["a/b", "a/x.wts"]);
        assert!(entries[0].is_dir);
        assert!(!entries[1].is_dir);
        assert_eq!(entries[1].size, Some(1));
        assert!(entries[1].etag.is_some());

        // 根目录的直接子项里也只有 `a`。
        let root: Vec<String> = s.list("").unwrap().into_iter().map(|e| e.path).collect();
        assert_eq!(root, ["a"]);
    }

    #[test]
    fn mv_can_be_unsupported_and_put_can_fail() {
        let mut s = MemoryStorage::new();
        s.put("a/x.wts", b"1").unwrap();
        s.mv_supported = false;
        assert!(!s.mv("a/x.wts", "a/y.wts").unwrap());
        assert_eq!(s.get("a/x.wts").unwrap(), b"1");

        s.fail_put = true;
        assert!(s.put("a/z.wts", b"3").is_err());
        // `put_raw` 是测试夹具，不受 `fail_put` 影响。
        s.put_raw("a/z.wts", b"3");
        assert_eq!(s.get_raw("a/z.wts").unwrap(), b"3");

        // 条件 PUT 不支持时返回错误，调用方可以退化成 GET + 比较 + PUT。
        s.put_new_unsupported = true;
        assert!(s.put_new("a/new.wts", b"4").is_err());
        assert!(s.get_raw("a/new.wts").is_none());
    }

    #[test]
    fn moving_missing_file_is_an_error() {
        let s = MemoryStorage::new();
        assert!(s.mv("a/nope.wts", "a/y.wts").is_err());
    }

    fn entry(path: &str, is_dir: bool) -> Entry {
        Entry {
            path: path.to_string(),
            etag: None,
            modified: None,
            size: None,
            is_dir,
        }
    }

    #[test]
    fn drop_self_keeps_direct_children_and_removes_the_directory_itself() {
        // PROPFIND Depth 1 会包含被请求目录自身；trait 约定只返回子项。
        let entries = vec![
            entry("dict/devices", true),
            entry("dict/devices/a.wts", false),
            entry("dict/devices/b.wts", false),
            // 名字前缀相同但不是本目录，不能被误删。
            entry("dict/devices2", true),
        ];
        let kept: Vec<String> = drop_self(entries, "dict/devices")
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        assert_eq!(
            kept,
            ["dict/devices/a.wts", "dict/devices/b.wts", "dict/devices2"]
        );

        // 目录路径带首尾 `/` 也能匹配。
        let kept = drop_self(
            vec![
                entry("dict/devices", true),
                entry("dict/devices/a.wts", false),
            ],
            "/dict/devices/",
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "dict/devices/a.wts");

        // 根目录自身（空路径）被丢掉，根下的直接子项保留。
        let kept = drop_self(vec![entry("", true), entry("a", false)], "");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "a");
    }
}
