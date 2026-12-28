//! WowType Android JNI 桥接层。
//!
//! 设计原则：
//! - 单个 handle 同时持有 `Engine` 与 `Session`，由 `Mutex<AndroidImeRuntime>` 保护，
//!   避免 Android UI 线程与 `onTrimMemory` 等回调线程并发竞争。
//! - 所有按键、选词、重置、切模式接口统一返回紧凑 JSON (`FrameDto`)，减少 JNI 往返次数。
//! - 所有 `extern "system"` 入口均包裹 `std::panic::catch_unwind`，防止 panic 穿透 JNI 边界。

use wowtype_core::{predict, t9};

use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use jni::objects::{JClass, JShortArray, JString};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use wowtype_voice::asr::AsrChannel;
use wowtype_voice::wtlocal::{self, download as wtlocal_download, WtLocalChannel};
use serde::{Deserialize, Serialize};
use wowtype_core::ffi::{
    wowtype_abi_version, WOWTYPE_MEMORY_PROFILE_IOS_LITE, WOWTYPE_MEMORY_PROFILE_MOBILE_STANDARD,
};
use wowtype_core::lm::{load_lm, BigramLm, LanguageModel};
use wowtype_core::platform::{set_override_dirs, OverrideDirs};
use wowtype_core::session::{Config as SessionConfig, Frame, Key, Mode, Panel, Session};
use wowtype_core::shuangpin::Scheme;
use wowtype_core::{Engine, Lexicon, MemoryLexicon};

/// 移动端单次 Frame 最多序列化的候选数量（供横向滑动栏与展开面板一次渲染）。
const MAX_SERIALIZED_CANDIDATES: usize = 60;

static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

fn set_last_error(msg: impl Into<String>) {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = msg.into();
    }
}

fn get_last_error() -> String {
    LAST_ERROR.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Android 侧初始化参数（通过 JSON 传入 `nativeCreate`）。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidInitConfig {
    pub lexicon_path: String,
    #[serde(default)]
    pub lm_path: Option<String>,
    #[serde(default)]
    pub nnlm_path: Option<String>,
    #[serde(default)]
    pub s2t_path: Option<String>,
    #[serde(default)]
    pub user_dict_path: Option<String>,
    #[serde(default)]
    pub history_path: Option<String>,
    #[serde(default)]
    pub readonly_data_dir: Option<String>,
    #[serde(default)]
    pub writable_user_dir: Option<String>,
    #[serde(default)]
    pub cache_dir: Option<String>,
    /// 0 = Desktop, 1 = MobileStandard, 2 = IosLite
    #[serde(default = "default_memory_profile")]
    pub memory_profile: u32,
    #[serde(default)]
    pub nnlm_cache_cap: u32,
    #[serde(default = "default_page_size")]
    pub page_size: usize,
    #[serde(default)]
    pub shuangpin: bool,
    #[serde(default)]
    pub shuangpin_scheme: Option<String>,
    #[serde(default)]
    pub fuzzy: bool,
    #[serde(default)]
    pub traditional: bool,
    #[serde(default = "default_association")]
    pub association: bool,
}

fn default_memory_profile() -> u32 {
    WOWTYPE_MEMORY_PROFILE_MOBILE_STANDARD
}

fn default_page_size() -> usize {
    9
}

fn default_association() -> bool {
    true
}

/// 传给 Kotlin 层的候选条目。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CandidateDto {
    pub index: usize,
    pub text: String,
    pub comment: String,
    pub emoji: String,
}

/// 传给 Kotlin 层的单帧输入状态。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrameDto {
    pub handled: bool,
    pub commit: Option<String>,
    pub preedit: String,
    pub preedit_cursor: usize,
    pub aux: String,
    /// 0 = Chinese, 1 = English, 2 = Translate
    pub mode: i32,
    pub mode_changed: bool,
    /// 0 = Normal, 1 = Expanded, 2 = Emoji, 3 = Tool, 4 = Association
    pub panel: i32,
    pub cand_start: usize,
    pub cand_count: usize,
    pub total_candidates: usize,
    pub has_prev: bool,
    pub has_next: bool,
    pub learned: bool,
    pub candidates: Vec<CandidateDto>,
}

/// Rust 原生 T9 九宫格多路径解码输出。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct T9DecodeDto {
    pub preedit: String,
    pub best_pinyin: String,
    pub syllables: Vec<String>,
    pub candidates: Vec<CandidateDto>,
}

/// 持有 `Engine` 与 `Session` 的安全运行时封装。
///
/// 不变量：
/// - `engine` 是由 `Box::into_raw` 分配的堆对象，在 `Drop` 前始终有效。
/// - 任何需要 `&mut Engine` 的操作都必须先 `self.session.set_engine(None)` 解除共享借用，
///   修改完毕后再恢复 `self.session.set_engine(Some(...))`，确保严格满足 Rust 别名规则。
pub struct AndroidImeRuntime {
    session: Session<'static>,
    engine: *mut Engine,
    user_dict_path: Option<PathBuf>,
    history_path: Option<PathBuf>,
}

// SAFETY: `Engine` 和 `Session` 均为 `Send`，且运行时外层由 `Mutex` 独占保护。
unsafe impl Send for AndroidImeRuntime {}

impl Drop for AndroidImeRuntime {
    fn drop(&mut self) {
        self.session.set_engine(None);
        if !self.engine.is_null() {
            // SAFETY: `self.engine` 来自 `Box::into_raw`，且仅在 `Drop` 中释放一次。
            unsafe {
                drop(Box::from_raw(self.engine));
            }
            self.engine = std::ptr::null_mut();
        }
    }
}

impl AndroidImeRuntime {
    pub fn new(cfg: &AndroidInitConfig) -> Result<Self> {
        if cfg.lexicon_path.trim().is_empty() {
            anyhow::bail!("lexiconPath is empty");
        }

        let to_path = |opt: &Option<String>| {
            opt.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };

        set_override_dirs(OverrideDirs {
            readonly_data_dir: to_path(&cfg.readonly_data_dir),
            writable_user_dir: to_path(&cfg.writable_user_dir),
            cache_dir: to_path(&cfg.cache_dir),
        });

        let lexicon = MemoryLexicon::from_tsv_path_cached(&cfg.lexicon_path)
            .with_context(|| format!("failed to load lexicon: {}", cfg.lexicon_path))?;
        let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon);

        let lm: Arc<dyn LanguageModel> = match to_path(&cfg.lm_path) {
            Some(path) if path.exists() => load_lm(&path)
                .with_context(|| format!("failed to load lm: {}", path.display()))?,
            _ => Arc::new(BigramLm::default()),
        };

        let mut engine = Engine::new(lexicon, lm);
        engine.prepare_fuzzy();

        // 移动端内存档位治理
        let nnlm_cap = if cfg.nnlm_cache_cap > 0 {
            Some(cfg.nnlm_cache_cap as usize)
        } else {
            match cfg.memory_profile {
                WOWTYPE_MEMORY_PROFILE_MOBILE_STANDARD => Some(1000),
                WOWTYPE_MEMORY_PROFILE_IOS_LITE => Some(256),
                _ => None,
            }
        };
        if let Some(cap) = nnlm_cap {
            engine.set_nnlm_cache_cap(cap);
        }

        if let Some(nnlm_path) = to_path(&cfg.nnlm_path) {
            if nnlm_path.exists() {
                let _ = engine.load_nnlm(&nnlm_path);
            }
        }
        if let Some(s2t_path) = to_path(&cfg.s2t_path) {
            if s2t_path.exists() {
                let _ = engine.load_conversion(&s2t_path);
            }
        }
        let user_dict_path = to_path(&cfg.user_dict_path);
        if let Some(path) = &user_dict_path {
            if path.exists() {
                let _ = engine.load_user_dict(path);
            }
        }
        let history_path = to_path(&cfg.history_path);
        if let Some(path) = &history_path {
            if path.exists() {
                let _ = engine.load_history(path);
            }
        }

        engine.set_shuangpin(cfg.shuangpin);
        if let Some(name) = cfg.shuangpin_scheme.as_deref() {
            if let Some(scheme) = Scheme::from_name(name) {
                engine.set_shuangpin_scheme(scheme);
            }
        }
        engine.set_fuzzy(cfg.fuzzy);
        engine.set_traditional(cfg.traditional);

        let engine_ptr = Box::into_raw(Box::new(engine));
        // SAFETY: `engine_ptr` 归 `AndroidImeRuntime` 所有，且在 `Drop` 中先解除 session 引用再释放。
        let engine_ref: &'static Engine = unsafe { &*engine_ptr };
        let mut session = Session::with_engine(engine_ref);

        let mut session_cfg = SessionConfig::default();
        if cfg.page_size > 0 {
            session_cfg.page_size = cfg.page_size.clamp(5, 20);
        }
        session_cfg.association = cfg.association;
        session.configure(session_cfg);

        Ok(Self {
            session,
            engine: engine_ptr,
            user_dict_path,
            history_path,
        })
    }

    fn with_engine_mut<R>(&mut self, f: impl FnOnce(&mut Engine) -> R) -> R {
        self.session.set_engine(None);
        // SAFETY: 上一行已解除 `self.session` 对 `Engine` 的所有共享借用。
        let out = f(unsafe { &mut *self.engine });
        // SAFETY: `&mut Engine` 借用已结束，恢复共享借用给 `self.session`。
        self.session.set_engine(Some(unsafe { &*self.engine }));
        out
    }

    pub fn key(
        &mut self,
        keysym: u32,
        modifiers: u32,
        release: bool,
        prev_char: Option<char>,
        hints: u32,
    ) -> FrameDto {
        let key = Key {
            keysym,
            modifiers,
            release,
            prev_char,
            hints,
            ..Key::default()
        };
        let frame = self.session.key(&key);
        self.to_frame_dto(frame)
    }

    pub fn choose(&mut self, index: usize) -> FrameDto {
        let frame = self.session.choose(index);
        self.to_frame_dto(frame)
    }

    pub fn reset(&mut self, commit_pending: bool) -> FrameDto {
        let frame = self.session.reset(commit_pending);
        self.to_frame_dto(frame)
    }

    pub fn set_mode(&mut self, mode_code: i32) -> FrameDto {
        let mode = match mode_code {
            1 => Mode::English,
            2 => Mode::Translate,
            _ => Mode::Chinese,
        };
        let frame = self.session.set_mode(mode);
        self.to_frame_dto(frame)
    }

    pub fn set_context(&mut self, text: &str) {
        self.session.set_context(text);
    }

    pub fn apply_settings(
        &mut self,
        shuangpin: bool,
        shuangpin_scheme: Option<&str>,
        fuzzy: bool,
        traditional: bool,
    ) {
        self.with_engine_mut(|engine| {
            engine.set_shuangpin(shuangpin);
            if let Some(name) = shuangpin_scheme {
                if let Some(scheme) = Scheme::from_name(name) {
                    engine.set_shuangpin_scheme(scheme);
                }
            }
            engine.set_fuzzy(fuzzy);
            engine.set_traditional(traditional);
        });
    }

    pub fn release_memory(&mut self) {
        // SAFETY: `release_memory` 只需要 `&Engine`，且我们持有 `AndroidImeRuntime` 的独占可变引用。
        unsafe {
            (*self.engine).release_memory();
        }
    }

    /// 将自学习用户词库与输入历史同步落盘。返回是否全部成功。
    pub fn save_user_data(&mut self) -> bool {
        let mut ok = true;
        // SAFETY: `save_user_dict` / `save_history` 仅需要 `&Engine`。
        let engine = unsafe { &*self.engine };
        if let Some(path) = &self.user_dict_path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if engine.save_user_dict(path).is_err() {
                ok = false;
            }
        }
        if let Some(path) = &self.history_path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if engine.save_history(path).is_err() {
                ok = false;
            }
        }
        ok
    }

    /// 无拼音上下文联想预测（基于用户个人搭配 + `words.lm` + `nnlm.bin`）。
    pub fn predict(&mut self, prev_text: &str, limit: usize) -> Vec<String> {
        // SAFETY: `predict_next_words` 仅需 `&Engine`。
        let engine = unsafe { &*self.engine };
        predict::predict_next_words(
            engine,
            prev_text,
            predict::PredictOptions {
                limit,
                shown_text: true,
            },
        )
    }

    /// Rust 原生 T9 九宫格多路径解码聚合：返回按词频+LM 重排后的最佳候选与左侧首音节列表。
    pub fn t9_decode(&mut self, locked_prefix: &str, digits: &str, limit: usize) -> T9DecodeDto {
        let syllables = t9::leading_syllables(digits, 8);
        let paths = t9::expand_pinyin_paths(digits, 6);
        if paths.is_empty() && locked_prefix.is_empty() {
            return T9DecodeDto {
                preedit: String::new(),
                best_pinyin: String::new(),
                syllables,
                candidates: Vec::new(),
            };
        }
        let engine = unsafe { &*self.engine };
        let mut merged: Vec<(String, String, f64)> = Vec::new();
        let mut seen = HashSet::new();
        let best_pinyin = if paths.is_empty() {
            locked_prefix.trim_end_matches('\'').to_string()
        } else if locked_prefix.is_empty() {
            paths[0].clone()
        } else {
            format!("{}{}", locked_prefix, paths[0])
        };

        let eval_paths: Vec<String> = if paths.is_empty() {
            vec![locked_prefix.to_string()]
        } else {
            paths
                .iter()
                .map(|p| {
                    if locked_prefix.is_empty() {
                        p.clone()
                    } else {
                        format!("{locked_prefix}{p}")
                    }
                })
                .collect()
        };

        for (path_idx, py) in eval_paths.iter().enumerate() {
            let penalty = (path_idx as f64) * 1.5;
            if let Ok(cands) = engine.try_input(py) {
                for c in cands.into_iter().take(12) {
                    let shown = engine.shown_text(&c.text);
                    if seen.insert(shown.clone()) {
                        merged.push((shown, py.clone(), c.score - penalty));
                    }
                }
            }
        }
        merged.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        let candidates = merged
            .into_iter()
            .take(limit.clamp(1, 40))
            .enumerate()
            .map(|(index, (text, comment, _))| CandidateDto {
                index,
                text,
                comment: if index == 0 { String::new() } else { comment },
                emoji: String::new(),
            })
            .collect();

        T9DecodeDto {
            preedit: best_pinyin.clone(),
            best_pinyin,
            syllables,
            candidates,
        }
    }

    fn to_frame_dto(&mut self, frame: Frame) -> FrameDto {
        let all = self.session.display_candidates();
        let total = all.len();
        let limit = total.min(MAX_SERIALIZED_CANDIDATES);
        let candidates = all
            .iter()
            .take(limit)
            .enumerate()
            .map(|(index, c)| CandidateDto {
                index,
                text: c.text.clone(),
                comment: c.comment.clone(),
                emoji: c.emoji.clone(),
            })
            .collect();

        FrameDto {
            handled: frame.handled,
            commit: frame.commit,
            preedit: frame.preedit,
            preedit_cursor: frame.preedit_cursor,
            aux: frame.aux,
            mode: mode_to_i32(frame.mode),
            mode_changed: frame.mode_changed,
            panel: panel_to_i32(frame.panel),
            cand_start: frame.cand_start,
            cand_count: frame.cand_count,
            total_candidates: total,
            has_prev: frame.has_prev,
            has_next: frame.has_next,
            learned: frame.learned,
            candidates,
        }
    }
}

fn mode_to_i32(mode: Mode) -> i32 {
    match mode {
        Mode::Chinese => 0,
        Mode::English => 1,
        Mode::Translate => 2,
    }
}

fn panel_to_i32(panel: Panel) -> i32 {
    match panel {
        Panel::Normal => 0,
        Panel::Expanded => 1,
        Panel::Emoji => 2,
        Panel::Tool => 3,
        Panel::Association => 4,
    }
}

type HandleBox = Mutex<AndroidImeRuntime>;

fn with_handle<R>(handle: jlong, f: impl FnOnce(&mut AndroidImeRuntime) -> R) -> Option<R> {
    if handle == 0 {
        return None;
    }
    // SAFETY: `handle` 由 `nativeCreate` 通过 `Box::into_raw` 创建，在 `nativeDestroy` 之前有效。
    let mutex = unsafe { &*(handle as *const HandleBox) };
    let mut guard = mutex.lock().ok()?;
    Some(f(&mut guard))
}

fn jstring_to_string(env: &mut JNIEnv, value: JString) -> Option<String> {
    if value.is_null() {
        return None;
    }
    env.get_string(&value).ok().map(|s| s.into())
}

fn to_jstring(env: &mut JNIEnv, text: &str) -> jstring {
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn frame_to_jstring(env: &mut JNIEnv, dto: Option<FrameDto>) -> jstring {
    match dto.and_then(|d| serde_json::to_string(&d).ok()) {
        Some(json) => to_jstring(env, &json),
        None => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeAbiVersion(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    catch_unwind(wowtype_abi_version).unwrap_or(-1) as jint
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeLastError(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| to_jstring(&mut env, &get_last_error())))
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeCreate(
    mut env: JNIEnv,
    _class: JClass,
    config_json: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(raw) = jstring_to_string(&mut env, config_json) else {
            set_last_error("config_json is null or invalid UTF-8");
            return 0;
        };
        let cfg = match serde_json::from_str::<AndroidInitConfig>(&raw) {
            Ok(c) => c,
            Err(e) => {
                set_last_error(format!("invalid config json: {e}"));
                return 0;
            }
        };
        match AndroidImeRuntime::new(&cfg) {
            Ok(runtime) => {
                set_last_error("");
                Box::into_raw(Box::new(Mutex::new(runtime))) as jlong
            }
            Err(e) => {
                set_last_error(format!("{e:#}"));
                0
            }
        }
    }))
    .unwrap_or_else(|_| {
        set_last_error("panic inside nativeCreate");
        0
    })
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if handle != 0 {
            // SAFETY: 对应 `nativeCreate` 的 `Box::into_raw`，调用后 Kotlin 侧不得再使用该 handle。
            unsafe {
                drop(Box::from_raw(handle as *mut HandleBox));
            }
        }
    }));
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeKey(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    keysym: jint,
    modifiers: jint,
    release: jboolean,
    prev_char: jint,
    hints: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let prev = if prev_char > 0 {
            char::from_u32(prev_char as u32)
        } else {
            None
        };
        let dto = with_handle(handle, |rt| {
            rt.key(
                keysym as u32,
                modifiers as u32,
                release == JNI_TRUE,
                prev,
                hints as u32,
            )
        });
        frame_to_jstring(&mut env, dto)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeChoose(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    index: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if index < 0 {
            return std::ptr::null_mut();
        }
        let dto = with_handle(handle, |rt| rt.choose(index as usize));
        frame_to_jstring(&mut env, dto)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeReset(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    commit_pending: jboolean,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let dto = with_handle(handle, |rt| rt.reset(commit_pending == JNI_TRUE));
        frame_to_jstring(&mut env, dto)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeSetMode(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    mode: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let dto = with_handle(handle, |rt| rt.set_mode(mode));
        frame_to_jstring(&mut env, dto)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeSetContext(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    context: JString,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let text = jstring_to_string(&mut env, context).unwrap_or_default();
        let _ = with_handle(handle, |rt| rt.set_context(&text));
    }));
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeApplySettings(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    shuangpin: jboolean,
    shuangpin_scheme: JString,
    fuzzy: jboolean,
    traditional: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let scheme = jstring_to_string(&mut env, shuangpin_scheme);
        let _ = with_handle(handle, |rt| {
            rt.apply_settings(
                shuangpin == JNI_TRUE,
                scheme.as_deref(),
                fuzzy == JNI_TRUE,
                traditional == JNI_TRUE,
            );
        });
    }));
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeReleaseMemory(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = with_handle(handle, |rt| rt.release_memory());
    }));
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeSaveUserData(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        match with_handle(handle, |rt| rt.save_user_data()) {
            Some(true) => JNI_TRUE,
            _ => JNI_FALSE,
        }
    }))
    .unwrap_or(JNI_FALSE)
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativePredict(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    prev_text: JString,
    limit: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let prev = jstring_to_string(&mut env, prev_text).unwrap_or_default();
        let lim = limit.max(1) as usize;
        let words = with_handle(handle, |rt| rt.predict(&prev, lim)).unwrap_or_default();
        let json = serde_json::to_string(&words).unwrap_or_else(|_| "[]".to_string());
        to_jstring(&mut env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeT9Decode(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    locked_prefix: JString,
    digits: JString,
    limit: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let locked = jstring_to_string(&mut env, locked_prefix).unwrap_or_default();
        let dig = jstring_to_string(&mut env, digits).unwrap_or_default();
        let lim = limit.max(1) as usize;
        let dto = with_handle(handle, |rt| rt.t9_decode(&locked, &dig, lim));
        match dto.and_then(|d| serde_json::to_string(&d).ok()) {
            Some(json) => to_jstring(&mut env, &json),
            None => std::ptr::null_mut(),
        }
    }))
    .unwrap_or(std::ptr::null_mut())
}

// ==================== 离线本地语音识别（wtlocal 纯 Rust INT8 流式引擎） ====================

type VoiceHandleBox = Mutex<WtLocalChannel>;

fn with_voice_handle<R>(handle: jlong, f: impl FnOnce(&mut WtLocalChannel) -> R) -> Option<R> {
    if handle == 0 {
        return None;
    }
    // SAFETY: `handle` 由 `nativeVoiceCreate` 通过 `Box::into_raw` 创建，在 `nativeVoiceDestroy` 之前有效。
    let mutex = unsafe { &*(handle as *const VoiceHandleBox) };
    let mut guard = mutex.lock().ok()?;
    Some(f(&mut guard))
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceModelReady(
    mut env: JNIEnv,
    _class: JClass,
    model_dir: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(dir) = jstring_to_string(&mut env, model_dir) else {
            return JNI_FALSE;
        };
        if wtlocal_download::is_ready(std::path::Path::new(&dir)) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }))
    .unwrap_or(JNI_FALSE)
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceWarmup(
    mut env: JNIEnv,
    _class: JClass,
    model_dir: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(dir) = jstring_to_string(&mut env, model_dir) else {
            set_last_error("voice model_dir is null");
            return JNI_FALSE;
        };
        match wtlocal::load(std::path::Path::new(&dir)) {
            Ok(_) => {
                set_last_error("");
                JNI_TRUE
            }
            Err(e) => {
                set_last_error(format!("wtlocal load failed: {e:#}"));
                JNI_FALSE
            }
        }
    }))
    .unwrap_or(JNI_FALSE)
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceCreate(
    mut env: JNIEnv,
    _class: JClass,
    model_dir: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(dir) = jstring_to_string(&mut env, model_dir) else {
            set_last_error("voice model_dir is null");
            return 0;
        };
        match WtLocalChannel::new(PathBuf::from(dir)) {
            Ok(ch) => {
                set_last_error("");
                Box::into_raw(Box::new(Mutex::new(ch))) as jlong
            }
            Err(e) => {
                set_last_error(format!("wtlocal create failed: {e:#}"));
                0
            }
        }
    }))
    .unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceFeedPcm(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    pcm_array: JShortArray,
    len: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 || len <= 0 {
            return to_jstring(&mut env, "");
        }
        let n = len as usize;
        let mut buf = vec![0i16; n];
        if env.get_short_array_region(&pcm_array, 0, &mut buf).is_err() {
            return to_jstring(&mut env, "");
        }
        let partial = with_voice_handle(handle, |ch| {
            ch.feed(&buf);
            ch.partial().unwrap_or("").to_string()
        })
        .unwrap_or_default();
        to_jstring(&mut env, &partial)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoicePushPcm(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    pcm_array: JShortArray,
    len: jint,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if handle == 0 || len <= 0 {
            return;
        }
        let n = len as usize;
        let mut buf = vec![0i16; n];
        if env.get_short_array_region(&pcm_array, 0, &mut buf).is_err() {
            return;
        }
        let _ = with_voice_handle(handle, |ch| ch.push(&buf));
    }));
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceRefreshPartial(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let text = with_voice_handle(handle, |ch| {
            ch.refresh();
            ch.partial().unwrap_or("").to_string()
        })
        .unwrap_or_default();
        to_jstring(&mut env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceFinish(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let text = with_voice_handle(handle, |ch| ch.finish().unwrap_or_default())
            .unwrap_or_default();
        to_jstring(&mut env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_wowtype_ime_core_WowtypeBridge_nativeVoiceDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if handle != 0 {
            // SAFETY: 配对 `nativeVoiceCreate` 的 `Box::into_raw`。
            unsafe {
                drop(Box::from_raw(handle as *mut VoiceHandleBox));
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wowtype_core::session::keysym;

    fn demo_lexicon_path() -> String {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        manifest_dir
            .join("../../core/data/demo_lexicon.tsv")
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn runtime_pinyin_input_choose_and_reset() {
        let tmp_dir = std::env::temp_dir().join(format!("wowtype_android_jni_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let user_dict = tmp_dir.join("user_dict.tsv");
        let history = tmp_dir.join("history.tsv");
        let cfg = AndroidInitConfig {
            lexicon_path: demo_lexicon_path(),
            user_dict_path: Some(user_dict.to_string_lossy().into_owned()),
            history_path: Some(history.to_string_lossy().into_owned()),
            memory_profile: WOWTYPE_MEMORY_PROFILE_MOBILE_STANDARD,
            page_size: 9,
            ..AndroidInitConfig::default()
        };
        let mut rt = AndroidImeRuntime::new(&cfg).expect("runtime should initialize");

        let mut last = FrameDto {
            handled: false,
            commit: None,
            preedit: String::new(),
            preedit_cursor: 0,
            aux: String::new(),
            mode: 0,
            mode_changed: false,
            panel: 0,
            cand_start: 0,
            cand_count: 0,
            total_candidates: 0,
            has_prev: false,
            has_next: false,
            learned: false,
            candidates: Vec::new(),
        };
        for ch in "nihao".chars() {
            last = rt.key(ch as u32, 0, false, None, 0);
            assert!(last.handled);
        }
        assert!(!last.preedit.is_empty());
        assert!(
            last.candidates.iter().any(|c| c.text == "你好"),
            "expected 你好 in candidates: {:?}",
            last.candidates
        );

        let idx = last
            .candidates
            .iter()
            .position(|c| c.text == "你好")
            .unwrap();
        let chosen = rt.choose(idx);
        assert!(chosen.handled);
        assert_eq!(chosen.commit.as_deref(), Some("你好"));
        assert!(chosen.preedit.is_empty());

        // 退格在空编辑区应不消费
        let bs = rt.key(keysym::BACKSPACE, 0, false, None, 0);
        assert!(!bs.handled);

        // 切到英文模式后字母不拦截
        let en = rt.set_mode(1);
        assert_eq!(en.mode, 1);
        let a_en = rt.key('a' as u32, 0, false, None, 0);
        assert!(!a_en.handled);

        // 切回中文、切换设置、保存用户学习数据、释放内存缓存不崩溃
        let zh = rt.set_mode(0);
        assert_eq!(zh.mode, 0);
        rt.apply_settings(true, Some("xiaohe"), true, false);
        assert!(rt.save_user_data());
        assert!(history.exists(), "history.tsv should be persisted");
        rt.release_memory();
        let reset = rt.reset(false);
        assert!(reset.preedit.is_empty());
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
