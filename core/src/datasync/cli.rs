//! `wowtype-sync` 的 WebDAV 数据同步子命令，给三个设置界面调。
//!
//! 和 `wowtype_sync::cli` 一样，一行一条结果：成功 `ok`（或一行状态 JSON），
//! 失败 `error 说明`（退出码 1），参数错误退出码 2。密钥和密码从不通过命令行
//! 参数传递；`webdav-key --show` 是唯一会打印密钥的动作。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use wowtype_sync::crypto::hex_decode;
use wowtype_sync::envelope;
use wowtype_sync::keytext;
use wowtype_sync::webdav::{self, WebDav};

use crate::datasync::compact::{self, Category};
use crate::datasync::config;
use crate::datasync::dict::{self, Summary, SyncOptions};
use crate::datasync::lock;
use crate::datasync::state::{self, Paths, SyncState};
use crate::datasync::storage::Storage;

/// 云端 keycheck 的固定路径。
const META_KEYCHECK: &str = "wowtype-sync/v1/meta/keycheck.wts";
/// `webdav-reset` 只删这个目录下面的东西。
const RESET_ROOT: &str = "wowtype-sync/v1";
/// 307/308 最多跟随几次。
const MAX_REDIRECTS: usize = 5;
/// 最近一次同步结果的摘要文件。
const STATUS_FILE: &str = "webdav-status.json";
/// 单次 WebDAV 请求的总超时。
const STORAGE_TIMEOUT_SECS: u64 = 60;
/// 和词库/配置同步一致的本机锁等待时间。
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// 参数错误（退出码 2）和运行失败（退出码 1）分开。
enum CliError {
    Usage(String),
    Failed(String),
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// 命令行解析结果。各子命令只用自己的字段，公共循环保持和 `wowtype_sync::cli` 一致。
#[derive(Default)]
struct Options {
    state: Option<PathBuf>,
    url: Option<String>,
    user: Option<String>,
    pass_file: Option<PathBuf>,
    insecure: bool,
    /// `webdav-set --auto-sync true|false`：只改开关，不重新测试连接。
    auto_sync: Option<bool>,
    /// `webdav-set --insecure-tls true|false`：只改开关。
    insecure_tls: Option<bool>,
    data_dir: Option<PathBuf>,
    conf: Option<PathBuf>,
    startup: bool,
    periodic: bool,
    force: bool,
    generate: bool,
    import_file: Option<PathBuf>,
    show: bool,
    category: Option<String>,
    yes: bool,
}

impl Options {
    /// 由 `--state` 和（按需的）`--data-dir`、`--conf` 拼出同步路径。
    fn paths(&self, need_data_dir: bool, need_conf: bool) -> Result<Paths, CliError> {
        let state_file = self.state.clone().ok_or_else(|| {
            CliError::Usage("要用 --state 指明同步状态文件（webdav.json）".to_string())
        })?;
        let config_dir = match state_file.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let data_dir = if need_data_dir {
            self.data_dir
                .clone()
                .ok_or_else(|| CliError::Usage("要用 --data-dir 指明数据目录".to_string()))?
        } else {
            config_dir.clone()
        };
        let conf_file = if need_conf {
            self.conf
                .clone()
                .ok_or_else(|| CliError::Usage("要用 --conf 指明配置文件".to_string()))?
        } else {
            config_dir.join("wowtype.conf")
        };
        Ok(Paths {
            state_file,
            data_dir,
            conf_file,
            config_dir,
        })
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = |what: &str| {
            rest.next()
                .cloned()
                .ok_or_else(|| format!("{what} 后面要跟一个值"))
        };
        match arg.as_str() {
            "--state" => options.state = Some(PathBuf::from(value(arg)?)),
            "--url" => options.url = Some(value(arg)?),
            "--user" => options.user = Some(value(arg)?),
            "--pass-file" => options.pass_file = Some(PathBuf::from(value(arg)?)),
            "--insecure" => options.insecure = true,
            "--auto-sync" => options.auto_sync = Some(parse_switch(&value(arg)?)?),
            "--insecure-tls" => options.insecure_tls = Some(parse_switch(&value(arg)?)?),
            "--data-dir" => options.data_dir = Some(PathBuf::from(value(arg)?)),
            "--conf" => options.conf = Some(PathBuf::from(value(arg)?)),
            "--startup" => options.startup = true,
            "--periodic" => options.periodic = true,
            "--force" => options.force = true,
            "--generate" => options.generate = true,
            "--import-file" => options.import_file = Some(PathBuf::from(value(arg)?)),
            "--show" => options.show = true,
            "--category" => options.category = Some(value(arg)?),
            "--yes" => options.yes = true,
            other if other.starts_with("--") => return Err(format!("不认识的参数 {other}")),
            other => return Err(format!("多余的参数 {other}")),
        }
    }
    Ok(options)
}

/// 开关参数的值：`true`/`false`（也接受 on/off、1/0），大小写不敏感。
fn parse_switch(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "1" | "yes" => Ok(true),
        "false" | "off" | "0" | "no" => Ok(false),
        _ => Err(format!("开关的值要写 true 或 false，收到 {value:?}")),
    }
}

fn usage() -> String {
    "用法：wowtype-sync webdav-status|webdav-set|webdav-key|webdav-test|webdav-dict-sync|\
     webdav-config-up|webdav-config-down|webdav-compact|webdav-reset …"
        .to_string()
}

/// 命令行入口。`args` 不含程序名。返回退出码。
pub fn run(args: &[String], out: &mut dyn Write) -> i32 {
    let mut say = |line: String| {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    };
    let Some(command) = args.first().map(String::as_str) else {
        say(usage());
        return 2;
    };
    let options = match parse(&args[1..]) {
        Ok(options) => options,
        Err(error) => {
            say(format!("error {error}"));
            return 2;
        }
    };
    match dispatch(command, &options) {
        Ok(line) => {
            say(line);
            0
        }
        Err(CliError::Usage(error)) => {
            say(format!("error {error}"));
            2
        }
        Err(CliError::Failed(error)) => {
            say(format!("error {error}"));
            1
        }
    }
}

fn dispatch(command: &str, options: &Options) -> Result<String, CliError> {
    match command {
        "webdav-status" => run_status(options),
        "webdav-set" => run_set(options),
        "webdav-key" => run_key(options),
        "webdav-test" => run_test(options),
        "webdav-dict-sync" => run_dict_sync(options),
        "webdav-config-up" => run_config_up(options),
        "webdav-config-down" => run_config_down(options),
        "webdav-compact" => run_compact(options),
        "webdav-reset" => run_reset(options),
        other => Err(CliError::Usage(format!("不认识的命令 {other}"))),
    }
}

fn run_status(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(false, false)?;
    let state = state::load(&paths)?;
    let configured = cloud_ready(&paths, &state) && state::load_key(&paths).is_some();
    Ok(json!({
        "version": state.version,
        "url": public_url(&state.url),
        "username": state.username,
        "device_id": state.device_id,
        "device_name": state.device_name,
        "auto_sync": state.auto_sync,
        "period_hours": state.period_hours,
        "last_attempt_ms": state.last_attempt_ms,
        "last_success_ms": state.last_success_ms,
        "next_due_ms": state.next_due_ms,
        "failures": state.failures,
        "insecure_tls": state.insecure_tls,
        "configured": configured,
        "last": load_status(&paths),
    })
    .to_string())
}

/// 状态 JSON 里展示的地址：去掉 userinfo，避免历史状态里的密码被回显。
fn public_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let Some(at) = authority.rfind('@') else {
        return url.to_string();
    };
    format!("{scheme}://{}{}", &authority[at + 1..], &rest[end..])
}

fn run_set(options: &Options) -> Result<String, CliError> {
    // 只改自动同步/自签名开关：设置界面不再直接写 webdav.json，改走这里拿本机锁，
    // 避免和正在跑的同步互相覆盖 custom_baseline/ETag/上次同步时间。
    if options.auto_sync.is_some() || options.insecure_tls.is_some() {
        if options.url.is_some() || options.user.is_some() || options.pass_file.is_some() {
            return Err(CliError::Usage(
                "--auto-sync/--insecure-tls 只改开关，不能和 --url/--user/--pass-file 一起用"
                    .to_string(),
            ));
        }
        return run_set_switches(options);
    }
    // 先校验地址：地址不对时即使还缺别的参数也按运行错误（退出码 1）报。
    let url = options
        .url
        .clone()
        .ok_or_else(|| CliError::Usage("要用 --url 指明 WebDAV 地址".to_string()))?;
    let url = webdav::normalize_base(&url).map_err(|error| CliError::Failed(error.to_string()))?;
    let user = options
        .user
        .clone()
        .ok_or_else(|| CliError::Usage("要用 --user 指明 WebDAV 用户名".to_string()))?;
    let paths = options.paths(false, false)?;
    let pass = match &options.pass_file {
        Some(file) => read_secret_file(file)?,
        None => match state::load_pass(&paths) {
            Some(pass) => pass,
            // 设置界面会走 --pass-file；交互式使用时从标准输入读，绝不放 argv。
            None => read_stdin_pass()?,
        },
    };
    let resolved = test_connection(&url, &user, &pass, options.insecure)?;

    let mut state = state::load(&paths)?;
    state.url = resolved;
    state.username = user;
    state.insecure_tls = options.insecure;
    state::save(&paths, &state)?;
    state::save_pass(&paths, &pass)?;
    Ok("ok".to_string())
}

/// 只改自动同步 / 接受自签名证书两个开关。
///
/// 拿本机锁再读改写：一次同步结束时也会写 `webdav.json`（基线、ETag、下次同步时间），
/// 两边同时写会把对方的更新丢掉。锁拿不到就报「另一个同步正在进行」，让界面提示重试。
fn run_set_switches(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(false, false)?;
    let _lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    let mut state = state::load(&paths)?;
    if let Some(value) = options.auto_sync {
        state.auto_sync = value;
    }
    if let Some(value) = options.insecure_tls {
        state.insecure_tls = value;
    }
    state::save(&paths, &state)?;
    Ok("ok".to_string())
}

fn run_key(options: &Options) -> Result<String, CliError> {
    let actions = usize::from(options.generate)
        + usize::from(options.import_file.is_some())
        + usize::from(options.show);
    if actions == 0 {
        return Err(CliError::Usage(
            "要用 --generate、--import-file 或 --show 指明对密钥做什么".to_string(),
        ));
    }
    if actions > 1 {
        return Err(CliError::Usage(
            "--generate、--import-file、--show 只能选一个".to_string(),
        ));
    }

    if options.generate {
        let paths = options.paths(false, false)?;
        let state = state::load(&paths)?;
        let storage = if cloud_ready(&paths, &state) {
            Some(storage_from(&paths, &state))
        } else {
            None
        };
        match storage {
            Some(Ok(dav)) => generate_key(&paths, Some(&dav as &dyn Storage))?,
            // 云端配置不对时也先把新密钥落到本机，再让用户修正后重试上传。
            Some(Err(error)) => {
                generate_key(&paths, None)?;
                return Err(CliError::Failed(format!(
                    "新密钥已保存到本机，但无法连接云端（{error}），请重试"
                )));
            }
            None => generate_key(&paths, None)?,
        }
        Ok("ok".to_string())
    } else if let Some(file) = &options.import_file {
        let paths = options.paths(false, false)?;
        import_key(&paths, file)?;
        Ok("ok".to_string())
    } else {
        let paths = options.paths(false, false)?;
        let key = state::load_key(&paths)
            .ok_or_else(|| CliError::Failed("还没有同步密钥".to_string()))?;
        Ok(keytext::encode(&key))
    }
}

fn run_test(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(false, false)?;
    let state = state::load(&paths)?;
    let pass = webdav_credentials(&paths, &state)?;
    test_connection(&state.url, &state.username, &pass, state.insecure_tls)?;
    Ok("ok".to_string())
}

fn run_dict_sync(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(true, true)?;
    let mut state = state::load(&paths)?;
    // 启动/定时任务在还没配置 WebDAV 时要安静地空转，不能每 30 分钟报一次错。
    // `--force` 是用户手动点“同步词库”，仍要明确报告缺配置。
    if (options.periodic || options.startup) && !options.force && !cloud_ready(&paths, &state) {
        return Ok("ok".to_string());
    }
    let storage = storage_from(&paths, &state)?;
    let opts = SyncOptions {
        force: options.force,
        startup: options.startup,
        periodic: options.periodic,
    };
    let now = state::now_ms();
    let result = dict::sync(&paths, &mut state, &storage, &opts, now);
    finish(&paths, &state, "dict_sync", result)
}

fn run_config_up(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(false, true)?;
    let mut state = state::load(&paths)?;
    let storage = storage_from(&paths, &state)?;
    let now = state::now_ms();
    let result = config::upload(&paths, &mut state, &storage, now);
    finish(&paths, &state, "config_up", result)
}

fn run_config_down(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(false, true)?;
    let mut state = state::load(&paths)?;
    let storage = storage_from(&paths, &state)?;
    let now = state::now_ms();
    let result = config::download(&paths, &mut state, &storage, options.force, now);
    finish(&paths, &state, "config_down", result)
}

fn run_compact(options: &Options) -> Result<String, CliError> {
    let paths = options.paths(true, true)?;
    let category = match options.category.as_deref() {
        Some("dict") => Category::Dict,
        Some("config") => Category::Config,
        Some("all") => Category::All,
        Some(other) => {
            return Err(CliError::Usage(format!(
                "--category 只能是 dict、config 或 all，不是 {other}"
            )))
        }
        None => {
            return Err(CliError::Usage(
                "要用 --category 指明整理哪类数据".to_string(),
            ))
        }
    };
    let mut state = state::load(&paths)?;
    let storage = storage_from(&paths, &state)?;
    let now = state::now_ms();
    let result = compact::compact(&paths, &mut state, &storage, category, now);
    finish(&paths, &state, "compact", result)
}

fn run_reset(options: &Options) -> Result<String, CliError> {
    if !options.yes {
        return Err(CliError::Usage(
            "删除云端数据很危险，要用 --yes 确认".to_string(),
        ));
    }
    let paths = options.paths(false, false)?;
    let state = state::load(&paths)?;
    let storage = storage_from(&paths, &state)?;
    // 先取本机锁：删除期间不能有同步在跑。
    let _lock = lock::acquire(&paths.lock_file(), LOCK_WAIT)?;
    delete_tree(&storage, RESET_ROOT)?;
    Ok("ok".to_string())
}

/// 把一次同步/上传/下载/整理的结果写进 `webdav-status.json`，然后按结果输出。
fn finish(
    paths: &Paths,
    state: &SyncState,
    action: &str,
    result: Result<Summary, String>,
) -> Result<String, CliError> {
    match result {
        Ok(summary) => {
            // 没到期、什么都没做：不留一条“同步成功”的假摘要。
            if !summary.skipped_due {
                let _ = save_status(paths, action, true, &summary, None, state);
            }
            Ok("ok".to_string())
        }
        Err(error) => {
            let _ = save_status(
                paths,
                action,
                false,
                &Summary::default(),
                Some(&error),
                state,
            );
            Err(CliError::Failed(error))
        }
    }
}

/// `webdav-test`/`webdav-set` 共用：构造客户端、测试连接，并跟随安全的 307/308。
fn test_connection(base: &str, user: &str, pass: &str, insecure: bool) -> Result<String, String> {
    follow_redirects(base, |base| {
        let dav = WebDav::with_options(base, user, pass, insecure, STORAGE_TIMEOUT_SECS)?;
        dav.test()
    })
}

/// 307/308 换到新地址重发；301/302（及其他 3xx）要求用户改用最终地址，不悄悄跟随。
fn follow_redirects<F>(base: &str, mut probe: F) -> Result<String, String>
where
    F: FnMut(&str) -> Result<(), webdav::Error>,
{
    let mut current = webdav::normalize_base(base).map_err(|error| error.to_string())?;
    let mut followed = 0usize;
    loop {
        match probe(&current) {
            Ok(()) => return Ok(current),
            Err(webdav::Error::Redirect { code, location }) if code == 307 || code == 308 => {
                if followed >= MAX_REDIRECTS {
                    return Err("重定向次数太多，请直接使用最终地址".to_string());
                }
                followed += 1;
                current = webdav::normalize_base(&location)
                    .map_err(|error| format!("重定向地址 {location} 不对：{error}"))?;
            }
            Err(webdav::Error::Redirect { location, .. }) => {
                return Err(format!("地址重定向到 {location}，请改用这个地址"));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// 只写 keycheck；调用方保证用新密钥（生成新密钥的顺序见设计 §6.1）。
pub(crate) fn rotate_keycheck(storage: &dyn Storage, sync_key: &[u8; 20]) -> Result<(), String> {
    for dir in ["wowtype-sync", "wowtype-sync/v1", "wowtype-sync/v1/meta"] {
        storage.mkcol(dir)?;
    }
    storage.put(META_KEYCHECK, &envelope::seal_keycheck(sync_key))
}

/// 先生成本机新密钥，再（配置了 WebDAV 时）用新密钥覆盖云端 keycheck。
///
/// 上传失败不回滚：本地已经是新密钥，报错让用户重试上传。
fn generate_key(paths: &Paths, storage: Option<&dyn Storage>) -> Result<(), String> {
    let key = keytext::generate();
    state::save_key(paths, &key)?;
    if let Some(storage) = storage {
        if let Err(error) = rotate_keycheck(storage, &key) {
            return Err(format!(
                "新密钥已保存到本机，但云端 keycheck 更新失败，请重试：{error}"
            ));
        }
    }
    Ok(())
}

/// 只写本机 `webdav.key`，绝不碰云端 keycheck（导入的密钥应匹配已有 keycheck）。
fn import_key(paths: &Paths, file: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(file)
        .map_err(|error| format!("读取密钥文件 {}：{error}", file.display()))?;
    let key = keytext::decode(&text)
        .or_else(|| {
            let bytes = hex_decode(text.trim())?;
            <[u8; 20]>::try_from(bytes.as_slice()).ok()
        })
        .ok_or_else(|| "密钥格式不对：应是 Crockford Base32 文本（可带连字符）".to_string())?;
    state::save_key(paths, &key)
}

fn read_secret_file(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读取密码文件 {}：{error}", path.display()))?;
    let pass = text
        .trim_end_matches(|c| c == '\r' || c == '\n')
        .to_string();
    if pass.is_empty() {
        return Err(format!("密码文件 {} 是空的", path.display()));
    }
    Ok(pass)
}

fn read_stdin_pass() -> Result<String, String> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("读取密码：{error}"))?;
    let pass = line
        .trim_end_matches(|c| c == '\r' || c == '\n')
        .to_string();
    if pass.is_empty() {
        return Err("没有密码：请用 --pass-file 从文件读取，或从标准输入输入".to_string());
    }
    Ok(pass)
}

/// WebDAV 地址、用户名、密码都齐了（不看密钥）。
fn cloud_ready(paths: &Paths, state: &SyncState) -> bool {
    !state.url.trim().is_empty() && !state.username.is_empty() && state::load_pass(paths).is_some()
}

fn webdav_credentials(paths: &Paths, state: &SyncState) -> Result<String, String> {
    if state.url.trim().is_empty() {
        return Err("还没有配置 WebDAV 地址".to_string());
    }
    if state.username.is_empty() {
        return Err("还没有配置 WebDAV 用户名".to_string());
    }
    state::load_pass(paths).ok_or_else(|| "还没有保存 WebDAV 密码".to_string())
}

fn storage_from(paths: &Paths, state: &SyncState) -> Result<WebDav, String> {
    let pass = webdav_credentials(paths, state)?;
    WebDav::with_options(
        &state.url,
        &state.username,
        &pass,
        state.insecure_tls,
        STORAGE_TIMEOUT_SECS,
    )
    .map_err(|error| error.to_string())
}

/// 递归删除 `path` 这一棵子树；只用于 `wowtype-sync/v1`。
fn delete_tree(storage: &dyn Storage, path: &str) -> Result<(), String> {
    let prefix = format!("{}/", path.trim_end_matches('/'));
    match storage.list(path) {
        Ok(entries) => {
            for entry in entries {
                // 只删这一棵子树里的东西。服务器可能顺带返回祖先或同级目录，
                // 不检查前缀会删到 `wowtype-sync/v1` 外面（祖先还能递归回 v1）。
                if !entry.path.trim_start_matches('/').starts_with(&prefix) {
                    continue;
                }
                if entry.is_dir {
                    delete_tree(storage, &entry.path)?;
                } else {
                    storage.delete(&entry.path)?;
                }
            }
            storage.delete(path)
        }
        // 列不出来（多半是目录不存在）：交给 DELETE，它把 404 当成功。
        Err(_) => storage.delete(path),
    }
}

/// `webdav-status.json` 的内容：最近一次动作的结果摘要，不含秘密。
#[derive(Debug, Serialize)]
struct LastStatus<'a> {
    action: &'a str,
    ok: bool,
    at_ms: u64,
    last_attempt_ms: u64,
    last_success_ms: u64,
    next_due_ms: u64,
    failures: u32,
    devices: usize,
    user_words: usize,
    history_words: usize,
    custom_words: usize,
    uploaded_bytes: usize,
    warnings: &'a [String],
    error: Option<&'a str>,
}

fn status_path(paths: &Paths) -> PathBuf {
    paths.config_dir.join(STATUS_FILE)
}

fn save_status(
    paths: &Paths,
    action: &str,
    ok: bool,
    summary: &Summary,
    error: Option<&str>,
    state: &SyncState,
) -> Result<(), String> {
    let status = LastStatus {
        action,
        ok,
        at_ms: state::now_ms(),
        last_attempt_ms: state.last_attempt_ms,
        last_success_ms: state.last_success_ms,
        next_due_ms: state.next_due_ms,
        failures: state.failures,
        devices: summary.devices,
        user_words: summary.user_words,
        history_words: summary.history_words,
        custom_words: summary.custom_words,
        uploaded_bytes: summary.uploaded_bytes,
        warnings: &summary.warnings,
        error,
    };
    let mut bytes =
        serde_json::to_vec_pretty(&status).map_err(|error| format!("序列化同步摘要：{error}"))?;
    bytes.push(b'\n');
    write_private(&status_path(paths), &bytes)
}

/// 状态文件读不懂就当没有（设置界面宁可少显示，也不要报错）。
fn load_status(paths: &Paths) -> serde_json::Value {
    std::fs::read_to_string(status_path(paths))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(serde_json::Value::Null)
}

/// 原子写一个 0600 文件（临时文件也用 0600 创建，避免短暂暴露）。
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            state::create_private_dir(dir)?;
        }
    }
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{seq}.status.tmp", std::process::id()));

    let written = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("写入 {}：{error}", tmp.display()));
    }
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("改名为 {}：{error}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// 第一个参数以 `webdav-` 开头时由本模块处理；`core/src/bin/sync.rs` 用。
pub fn is_webdav_command(args: &[String]) -> bool {
    args.first().is_some_and(|arg| arg.starts_with("webdav-"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasync::storage::{Entry, MemoryStorage};
    use crate::datasync::test_support::{KEY, NOW};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU32};
    use std::sync::Arc;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("wowtype-datasync-cli-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl std::ops::Deref for Temp {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    fn test_paths(dir: &Path) -> Paths {
        Paths {
            state_file: dir.join("webdav.json"),
            data_dir: dir.to_path_buf(),
            conf_file: dir.join("wowtype.conf"),
            config_dir: dir.to_path_buf(),
        }
    }

    /// 模拟不守规矩的服务器：列 `wowtype-sync/v1` 时顺带返回祖先和同级目录。
    struct HostileStorage {
        inner: MemoryStorage,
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

    impl Storage for HostileStorage {
        fn list(&self, dir: &str) -> Result<Vec<Entry>, String> {
            let mut entries = self.inner.list(dir)?;
            if dir.trim_matches('/') == RESET_ROOT {
                entries.push(entry("wowtype-sync", true));
                entries.push(entry("wowtype-sync/config", true));
                entries.push(entry("unrelated", true));
            }
            Ok(entries)
        }

        fn get(&self, path: &str) -> Result<Vec<u8>, String> {
            self.inner.get(path)
        }

        fn get_if_changed(
            &self,
            path: &str,
            etag: Option<&str>,
        ) -> Result<Option<Vec<u8>>, String> {
            self.inner.get_if_changed(path, etag)
        }

        fn put(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
            self.inner.put(path, bytes)
        }

        fn put_new(&self, path: &str, bytes: &[u8]) -> Result<bool, String> {
            self.inner.put_new(path, bytes)
        }

        fn mkcol(&self, path: &str) -> Result<(), String> {
            self.inner.mkcol(path)
        }

        fn delete(&self, path: &str) -> Result<(), String> {
            self.inner.delete(path)
        }

        fn mv(&self, from: &str, to: &str) -> Result<bool, String> {
            self.inner.mv(from, to)
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn call(args: &[&str]) -> (i32, String) {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let mut out = Vec::new();
        let code = run(&args, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    /// 任务书里的验收测试。
    #[test]
    fn command_line() {
        let dir = Temp::new();
        let state = dir.join("webdav.json");
        let state = state.to_str().unwrap();
        assert_eq!(call(&[]).0, 2);
        assert_eq!(call(&["webdav-status", "--state", state]).0, 0);
        assert!(call(&["webdav-status", "--state", state])
            .1
            .contains("\"url\""));
        let status = call(&["webdav-status", "--state", state]).1;
        assert!(
            !status.contains("pass") && !status.contains("sync_key"),
            "状态里不能有秘密"
        );
        assert_eq!(
            call(&["webdav-key", "--generate", "--state", state]),
            (0, "ok\n".to_string())
        );
        assert_eq!(call(&["webdav-key", "--show", "--state", state]).0, 0);
        assert_eq!(
            call(&["webdav-set", "--url", "ftp://x", "--state", state]).0,
            1
        );
    }

    /// `webdav-set --auto-sync/--insecure-tls` 只改开关，保留基线/ETag/上次同步时间。
    #[test]
    fn switch_setter_preserves_sync_state() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.auto_sync = true;
        state.insecure_tls = false;
        state.last_success_ms = 123;
        state.etags.insert(
            "wowtype-sync/v1/dict/devices/0123456789abcdef.wts".into(),
            "\"e\"".into(),
        );
        state::save(&paths, &state).unwrap();

        let (code, out) = call(&[
            "webdav-set",
            "--state",
            paths.state_file.to_str().unwrap(),
            "--auto-sync",
            "false",
            "--insecure-tls",
            "true",
        ]);
        assert_eq!((code, out.as_str()), (0, "ok\n"));
        let loaded = state::load(&paths).unwrap();
        assert!(!loaded.auto_sync);
        assert!(loaded.insecure_tls);
        assert_eq!(loaded.last_success_ms, 123);
        assert_eq!(
            loaded.etags["wowtype-sync/v1/dict/devices/0123456789abcdef.wts"],
            "\"e\""
        );
    }

    /// 开关写入必须拿本机锁：另一个同步正在跑时不能直接改 webdav.json。
    #[test]
    fn switch_setter_waits_for_the_local_lock() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        state::save(&paths, &SyncState::fresh("0123456789abcdef")).unwrap();
        let lock = lock::acquire(&paths.lock_file(), Duration::from_millis(50)).unwrap();
        let (code, out) = call(&[
            "webdav-set",
            "--state",
            paths.state_file.to_str().unwrap(),
            "--auto-sync",
            "false",
        ]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("同步"), "{out}");
        assert!(state::load(&paths).unwrap().auto_sync, "拿不到锁时不能写");
        drop(lock);
        let (code, out) = call(&[
            "webdav-set",
            "--state",
            paths.state_file.to_str().unwrap(),
            "--auto-sync",
            "false",
        ]);
        assert_eq!((code, out.as_str()), (0, "ok\n"));
        assert!(!state::load(&paths).unwrap().auto_sync);
    }

    /// 任务书里的 keycheck 测试。
    #[test]
    fn rotate_keycheck() {
        let s = MemoryStorage::new();
        super::rotate_keycheck(&s, &[1u8; 20]).unwrap();
        let bytes = s.get_raw("wowtype-sync/v1/meta/keycheck.wts").unwrap();
        assert!(wowtype_sync::envelope::check_keycheck(&[1u8; 20], &bytes));
        assert!(!wowtype_sync::envelope::check_keycheck(&[2u8; 20], &bytes));
    }

    #[test]
    fn reset_tree_only_removes_v1_files() {
        let storage = MemoryStorage::new();
        storage.put_raw("wowtype-sync/v1/meta/keycheck.wts", b"k");
        storage.put_raw("wowtype-sync/v1/dict/devices/aaaaaaaaaaaaaaaa.wts", b"d");
        storage.put_raw("wowtype-sync/other/keep.txt", b"keep");
        storage.put_raw("unrelated/keep.txt", b"keep");

        delete_tree(&storage, RESET_ROOT).unwrap();

        for path in [
            "wowtype-sync/v1/meta/keycheck.wts",
            "wowtype-sync/v1/dict/devices/aaaaaaaaaaaaaaaa.wts",
        ] {
            assert!(storage.get_raw(path).is_none(), "{path} 应删除");
        }
        assert!(storage.get_raw("wowtype-sync/other/keep.txt").is_some());
        assert!(storage.get_raw("unrelated/keep.txt").is_some());
    }

    #[test]
    fn reset_tree_ignores_ancestors_and_siblings() {
        let storage = HostileStorage {
            inner: MemoryStorage::new(),
        };
        storage
            .inner
            .put_raw("wowtype-sync/v1/meta/keycheck.wts", b"k");
        storage
            .inner
            .put_raw("wowtype-sync/v1/dict/devices/aaaaaaaaaaaaaaaa.wts", b"d");
        storage
            .inner
            .put_raw("wowtype-sync/other/keep.txt", b"keep");
        storage.inner.put_raw("unrelated/keep.txt", b"keep");

        delete_tree(&storage, RESET_ROOT).unwrap();

        assert!(storage
            .inner
            .get_raw("wowtype-sync/v1/meta/keycheck.wts")
            .is_none());
        assert!(storage
            .inner
            .get_raw("wowtype-sync/v1/dict/devices/aaaaaaaaaaaaaaaa.wts")
            .is_none());
        // 服务器误报的祖先/同级目录绝不能碰。
        assert!(storage
            .inner
            .get_raw("wowtype-sync/other/keep.txt")
            .is_some());
        assert!(storage.inner.get_raw("unrelated/keep.txt").is_some());
    }

    #[test]
    fn argument_errors_exit_two() {
        let dir = Temp::new();
        let state = dir.join("webdav.json");
        let state = state.to_str().unwrap();
        let conf = dir.join("wowtype.conf");
        let conf = conf.to_str().unwrap();
        let data = dir.to_str().unwrap();
        assert_eq!(call(&["nonsense"]).0, 2);
        assert_eq!(call(&["webdav-nope", "--state", state]).0, 2);
        assert_eq!(call(&["webdav-status"]).0, 2);
        assert_eq!(call(&["webdav-status", "--state", state, "--wat"]).0, 2);
        assert_eq!(call(&["webdav-set", "--state", state]).0, 2);
        assert_eq!(
            call(&["webdav-set", "--state", state, "--url", "https://x/"]).0,
            2
        );
        assert_eq!(call(&["webdav-key", "--state", state]).0, 2);
        assert_eq!(
            call(&["webdav-key", "--generate", "--show", "--state", state]).0,
            2
        );
        assert_eq!(
            call(&["webdav-dict-sync", "--state", state, "--conf", conf]).0,
            2
        );
        assert_eq!(
            call(&[
                "webdav-compact",
                "--state",
                state,
                "--data-dir",
                data,
                "--conf",
                conf
            ])
            .0,
            2
        );
        assert_eq!(
            call(&[
                "webdav-compact",
                "--state",
                state,
                "--data-dir",
                data,
                "--conf",
                conf,
                "--category",
                "bogus"
            ])
            .0,
            2
        );
        assert_eq!(call(&["webdav-reset", "--state", state]).0, 2);
    }

    #[test]
    fn automatic_dict_sync_idles_when_unconfigured() {
        let dir = Temp::new();
        let state = dir.join("webdav.json");
        let state = state.to_str().unwrap();
        let conf = dir.join("wowtype.conf");
        let conf = conf.to_str().unwrap();
        let data = dir.to_str().unwrap();

        // 定时器/启动任务在还没配置时安静退出，不写错误状态。
        for flag in ["--periodic", "--startup"] {
            assert_eq!(
                call(&[
                    "webdav-dict-sync",
                    "--state",
                    state,
                    "--data-dir",
                    data,
                    "--conf",
                    conf,
                    flag
                ]),
                (0, "ok\n".to_string())
            );
        }
        assert!(!dir.join("webdav-status.json").exists());

        // 手动同步（没有自动标志）仍要明确报告缺配置。
        let (code, out) = call(&[
            "webdav-dict-sync",
            "--state",
            state,
            "--data-dir",
            data,
            "--conf",
            conf,
        ]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("WebDAV"), "{out}");

        // --force 是用户手动动作，不能因为带了 --periodic 就静默。
        assert_eq!(
            call(&[
                "webdav-dict-sync",
                "--state",
                state,
                "--data-dir",
                data,
                "--conf",
                conf,
                "--periodic",
                "--force"
            ])
            .0,
            1
        );
    }

    #[test]
    fn status_json_has_required_fields_and_no_secrets() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = "https://dav.example.com/dav/".into();
        state.username = "me".into();
        state.failures = 2;
        state.last_attempt_ms = NOW;
        state.last_success_ms = NOW - 1;
        state.next_due_ms = NOW + 1;
        state::save(&paths, &state).unwrap();
        state::save_key(&paths, &KEY).unwrap();
        state::save_pass(&paths, &"app-password").unwrap();

        let state_arg = paths.state_file.to_str().unwrap();
        let (code, out) = call(&["webdav-status", "--state", state_arg]);
        assert_eq!(code, 0, "{out}");
        let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(value["url"], "https://dav.example.com/dav/");
        assert_eq!(value["device_id"], "0123456789abcdef");
        assert_eq!(value["auto_sync"], true);
        assert_eq!(value["last_attempt_ms"], NOW);
        assert_eq!(value["last_success_ms"], NOW - 1);
        assert_eq!(value["next_due_ms"], NOW + 1);
        assert_eq!(value["failures"], 2);
        assert_eq!(value["configured"], true);
        assert!(!out.contains("app-password"), "{out}");
        assert!(
            !out.contains(&wowtype_sync::crypto::hex_encode(&KEY)),
            "{out}"
        );
        assert!(!out.contains("sync_key"), "{out}");
        assert!(!out.contains("pass"), "{out}");
    }

    #[test]
    fn userinfo_urls_are_rejected_and_redacted() {
        // 历史/手改的 webdav.json 里可能有 userinfo：状态 JSON 必须去掉。
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = "https://user:secret@dav.example.com/dav/".into();
        state.username = "me".into();
        state::save(&paths, &state).unwrap();
        let (code, out) = call(&[
            "webdav-status",
            "--state",
            paths.state_file.to_str().unwrap(),
        ]);
        assert_eq!(code, 0, "{out}");
        assert!(!out.contains("secret"), "{out}");
        assert!(!out.contains("user:"), "{out}");
        let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(value["url"], "https://dav.example.com/dav/");

        // webdav-set 直接拒绝带 userinfo 的地址，且不测试、不落盘。
        let dir = Temp::new();
        let state = dir.join("webdav.json");
        let pass = dir.join("pass.txt");
        std::fs::write(&pass, "p\n").unwrap();
        let (code, out) = call(&[
            "webdav-set",
            "--state",
            state.to_str().unwrap(),
            "--url",
            "https://user:secret@dav.example.com/dav/",
            "--user",
            "u",
            "--pass-file",
            pass.to_str().unwrap(),
        ]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("用户名") || out.contains("密码"), "{out}");
        assert!(!out.contains("secret"), "{out}");
        assert!(!state.exists(), "被拒绝的地址不能写状态文件");
    }

    #[test]
    fn key_generate_show_and_import() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let state_file = paths.state_file.to_str().unwrap();

        assert_eq!(
            call(&["webdav-key", "--generate", "--state", state_file]),
            (0, "ok\n".to_string())
        );
        let generated = state::load_key(&paths).expect("生成后应写本机密钥");
        #[cfg(unix)]
        assert_eq!(mode(&paths.key_file()), 0o600);

        let (code, shown) = call(&["webdav-key", "--show", "--state", state_file]);
        assert_eq!(code, 0);
        assert_eq!(keytext::decode(shown.trim()), Some(generated));

        // 导入只写本地。
        let imported = [7u8; 20];
        let file = dir.join("imported.key");
        std::fs::write(&file, format!("{}\n", keytext::encode(&imported))).unwrap();
        assert_eq!(
            call(&[
                "webdav-key",
                "--import-file",
                file.to_str().unwrap(),
                "--state",
                state_file
            ]),
            (0, "ok\n".to_string())
        );
        assert_eq!(state::load_key(&paths), Some(imported));
        let (_, shown) = call(&["webdav-key", "--show", "--state", state_file]);
        assert_eq!(keytext::decode(shown.trim()), Some(imported));

        // 导入格式不对：报错且不动已有密钥。
        std::fs::write(&file, "not-a-key").unwrap();
        let (code, out) = call(&[
            "webdav-key",
            "--import-file",
            file.to_str().unwrap(),
            "--state",
            state_file,
        ]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("密钥"), "{out}");
        assert_eq!(state::load_key(&paths), Some(imported));
    }

    #[test]
    fn key_generation_uploads_new_keycheck() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let storage = MemoryStorage::new();
        generate_key(&paths, Some(&storage)).unwrap();
        let key = state::load_key(&paths).unwrap();
        let bytes = storage.get_raw(META_KEYCHECK).expect("应上传新 keycheck");
        assert!(envelope::check_keycheck(&key, &bytes));
    }

    #[test]
    fn key_generation_upload_failure_keeps_local_key() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let old = [1u8; 20];
        state::save_key(&paths, &old).unwrap();
        let mut storage = MemoryStorage::new();
        storage.fail_put = true;

        let error = generate_key(&paths, Some(&storage)).unwrap_err();
        assert!(error.contains("重试"), "{error}");
        let key = state::load_key(&paths).unwrap();
        assert_ne!(key, old, "上传失败也要保留本机新密钥");
    }

    #[test]
    fn key_generation_keeps_local_key_when_webdav_config_is_invalid() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = "https://dav.example.com/".into();
        // 用户名里有冒号：构造 WebDav 会失败，此时新密钥仍要先落到本机。
        state.username = "bad:user".into();
        state::save(&paths, &state).unwrap();
        state::save_pass(&paths, "p").unwrap();

        let (code, out) = call(&[
            "webdav-key",
            "--generate",
            "--state",
            paths.state_file.to_str().unwrap(),
        ]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("重试"), "{out}");
        assert!(state::load_key(&paths).is_some(), "失败也要保留本机新密钥");
    }

    #[test]
    fn redirect_resolution() {
        // 307/308 换地址重发；最多 5 次。
        let mut seen = Vec::new();
        let final_base = follow_redirects("http://a/dav", |base| {
            seen.push(base.to_string());
            match seen.len() {
                1 => Err(webdav::Error::Redirect {
                    code: 307,
                    location: "http://b/dav".into(),
                }),
                2 => Err(webdav::Error::Redirect {
                    code: 308,
                    location: "http://c/final/".into(),
                }),
                _ => Ok(()),
            }
        })
        .unwrap();
        assert_eq!(final_base, "http://c/final/");
        assert_eq!(seen, ["http://a/dav/", "http://b/dav/", "http://c/final/"]);

        // 301/302 不悄悄跟随，要求用户改用最终地址。
        for code in [301u16, 302] {
            let error = follow_redirects("http://a/dav", |_| {
                Err(webdav::Error::Redirect {
                    code,
                    location: "https://dav.example.com/dav/".into(),
                })
            })
            .unwrap_err();
            assert!(
                error.contains("地址重定向到 https://dav.example.com/dav/"),
                "{error}"
            );
            assert!(error.contains("请改用这个地址"), "{error}");
        }

        // 超过 5 次就停。
        let mut probes = 0;
        let error = follow_redirects("http://a/dav", |_| {
            probes += 1;
            Err(webdav::Error::Redirect {
                code: 307,
                location: "http://a/dav/".into(),
            })
        })
        .unwrap_err();
        assert!(error.contains("重定向次数太多"), "{error}");
        assert_eq!(probes, 6, "初始请求 + 最多 5 次跟随");
    }

    #[test]
    fn status_file_is_private_and_status_command_reads_it() {
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = "https://dav.example.com/dav/".into();
        state.last_attempt_ms = NOW;
        state.failures = 1;
        let summary = Summary {
            devices: 2,
            user_words: 3,
            history_words: 4,
            custom_words: 5,
            uploaded_bytes: 6,
            warnings: vec!["注意".into()],
            skipped_due: false,
        };
        save_status(&paths, "dict_sync", true, &summary, None, &state).unwrap();

        let file = dir.join("webdav-status.json");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("sync_key"), "{text}");
        assert!(!text.contains("pass"), "{text}");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["action"], "dict_sync");
        assert_eq!(value["ok"], true);
        assert_eq!(value["last_attempt_ms"], NOW);
        assert_eq!(value["failures"], 1);
        assert_eq!(value["warnings"][0], "注意");
        #[cfg(unix)]
        assert_eq!(mode(&file), 0o600);

        let state_arg = paths.state_file.to_str().unwrap();
        let (code, out) = call(&["webdav-status", "--state", state_arg]);
        assert_eq!(code, 0);
        let value: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(value["last"]["action"], "dict_sync");
        assert_eq!(value["last"]["warnings"][0], "注意");

        // 失败也写摘要，而且不带秘密。
        save_status(
            &paths,
            "config_up",
            false,
            &Summary::default(),
            Some("boom"),
            &state,
        )
        .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("boom"), "{text}");
        assert!(text.contains("\"ok\": false"), "{text}");
    }

    #[test]
    fn routing_predicate() {
        assert!(is_webdav_command(&["webdav-status".into()]));
        assert!(is_webdav_command(&["webdav-anything".into()]));
        assert!(!is_webdav_command(&["status".into()]));
        assert!(!is_webdav_command(&[]));
    }

    // ---- webdav-set / webdav-test 用最小 HTTP 服务器（curl 真实请求） ----

    enum Reply {
        Ok,
        Redirect(u16, String),
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn start(reply: Reply) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            serve_one(&mut stream, &reply);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                stop,
                thread: Some(thread),
            }
        }

        fn url(&self) -> String {
            format!("http://{}", self.addr)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(self.addr);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn serve_one(stream: &mut TcpStream, reply: &Reply) {
        use std::io::{Read, Write};
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 8192];
        let header_end = loop {
            let read = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(read) => read,
            };
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position;
            }
            if buffer.len() > 64 * 1024 {
                return;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let total = header_end + 4 + length;
        while buffer.len() < total {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        }

        let (status, location, body): (u16, Option<&str>, &[u8]) = match reply {
            Reply::Ok => (
                207,
                None,
                br#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"></d:multistatus>"#,
            ),
            Reply::Redirect(code, location) => (*code, Some(location.as_str()), b""),
        };
        let reason = match status {
            207 => "Multi-Status",
            301 => "Moved Permanently",
            302 => "Found",
            307 => "Temporary Redirect",
            308 => "Permanent Redirect",
            _ => "Status",
        };
        let mut response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        if let Some(location) = location {
            response.push_str(&format!("Location: {location}\r\n"));
        }
        response.push_str("\r\n");
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn configured_state(paths: &Paths, url: &str) {
        let mut state = SyncState::fresh("0123456789abcdef");
        state.url = url.to_string();
        state.username = "u".into();
        state::save(paths, &state).unwrap();
        state::save_pass(paths, "p").unwrap();
    }

    #[test]
    fn webdav_test_reports_success_and_301() {
        let ok = TestServer::start(Reply::Ok);
        let dir = Temp::new();
        let paths = test_paths(&dir);
        configured_state(&paths, &ok.url());
        let state = paths.state_file.to_str().unwrap();
        assert_eq!(call(&["webdav-test", "--state", state]), (0, "ok\n".into()));

        let moved = TestServer::start(Reply::Redirect(301, "https://dav.example.com/dav/".into()));
        let dir = Temp::new();
        let paths = test_paths(&dir);
        configured_state(&paths, &moved.url());
        let state = paths.state_file.to_str().unwrap();
        let (code, out) = call(&["webdav-test", "--state", state]);
        assert_eq!(code, 1, "{out}");
        assert!(
            out.contains("地址重定向到 https://dav.example.com/dav/"),
            "{out}"
        );
        assert!(out.contains("请改用这个地址"), "{out}");
    }

    #[test]
    fn webdav_set_saves_resolved_address_and_password() {
        let final_server = TestServer::start(Reply::Ok);
        let redirect = TestServer::start(Reply::Redirect(
            307,
            format!("{}/final", final_server.url()),
        ));
        let dir = Temp::new();
        let paths = test_paths(&dir);
        let pass = dir.join("pass.txt");
        std::fs::write(&pass, "app pass\n").unwrap();

        let (code, out) = call(&[
            "webdav-set",
            "--state",
            paths.state_file.to_str().unwrap(),
            "--url",
            &redirect.url(),
            "--user",
            "u",
            "--pass-file",
            pass.to_str().unwrap(),
            "--insecure",
        ]);
        assert_eq!(code, 0, "{out}");
        assert_eq!(out, "ok\n");

        let state = state::load(&paths).unwrap();
        assert_eq!(state.url, format!("{}/final/", final_server.url()));
        assert_eq!(state.username, "u");
        assert!(state.insecure_tls);
        assert_eq!(state::load_pass(&paths).as_deref(), Some("app pass"));
        #[cfg(unix)]
        {
            assert_eq!(mode(&paths.pass_file()), 0o600);
            assert_eq!(mode(&paths.state_file), 0o600);
        }
    }
}
