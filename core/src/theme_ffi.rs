//! 候选窗主题策略的 C ABI，供各平台原生界面薄适配层调用。

use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

unsafe fn text<'a>(value: *const c_char) -> &'a str {
    if value.is_null() {
        return "";
    }
    unsafe { CStr::from_ptr(value) }.to_str().unwrap_or("")
}

fn optional_bool(value: c_int) -> Option<bool> {
    match value {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// 解析候选窗主题策略，返回 1 表示深色、0 表示浅色。
/// `application_dark` 和 `system_dark` 使用 -1 表示未知，0 表示浅色，1 表示深色。
///
/// # Safety
/// 每个非空字符串指针都必须指向有效、以 NUL 结尾的 UTF-8 字符串，并在调用期间保持有效。
#[no_mangle]
pub unsafe extern "C" fn wowtype_theme_candidate_dark(
    mode: *const c_char,
    fallback: *const c_char,
    overrides: *const c_char,
    application: *const c_char,
    application_dark: c_int,
    system_dark: c_int,
) -> c_int {
    if crate::theme::candidate_dark(
        unsafe { text(mode) },
        unsafe { text(fallback) },
        unsafe { text(overrides) },
        unsafe { text(application) },
        optional_bool(application_dark),
        optional_bool(system_dark),
    ) {
        1
    } else {
        0
    }
}

/// 告知原生适配层是否需要解析当前输入上下文的应用路径。
///
/// # Safety
/// 每个非空字符串指针都必须指向有效、以 NUL 结尾的 UTF-8 字符串，并在调用期间保持有效。
#[no_mangle]
pub unsafe extern "C" fn wowtype_theme_needs_application_context(
    mode: *const c_char,
    overrides: *const c_char,
) -> c_int {
    if crate::theme::needs_application_context(unsafe { text(mode) }, unsafe { text(overrides) }) {
        1
    } else {
        0
    }
}
