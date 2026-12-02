//! C ABI. Header: `include/josu.h`. All returned strings are UTF-8 JSON and must be
//! released with `josu_string_free`.

use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

use crate::dan::{DanConfig, DanEngine};

pub struct JosuDan(DanEngine);

unsafe fn path_arg(p: *const c_char) -> Option<PathBuf> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok().map(PathBuf::from)
}

fn to_c(s: String) -> *mut c_char {
    CString::new(s)
        .map(CString::into_raw)
        .unwrap_or(ptr::null_mut())
}

/// Start a Python sidecar dan engine. `josu_root` is the josu folder (holds `sidecar/` and `third_party/`).
/// `python` may be NULL to use `python` from PATH. Returns NULL on failure.
#[no_mangle]
pub unsafe extern "C" fn josu_dan_open(
    josu_root: *const c_char,
    python: *const c_char,
) -> *mut JosuDan {
    let Some(root) = path_arg(josu_root) else {
        return ptr::null_mut();
    };
    let mut cfg = DanConfig::from_root(&root);
    if let Some(py) = path_arg(python) {
        cfg.python = py;
    }
    match DanEngine::start(&cfg) {
        Ok(e) => Box::into_raw(Box::new(JosuDan(e))),
        Err(_) => ptr::null_mut(),
    }
}

/// Native Rust engine: no Python, no files needed. Rate 1.0 only. Never NULL.
#[no_mangle]
pub extern "C" fn josu_dan_open_native() -> *mut JosuDan {
    Box::into_raw(Box::new(JosuDan(DanEngine::native())))
}

/// Analyze one .osu file. Returns JSON: {"ok":true,"dan":{...},"raw":{...}} or {"ok":false,"error":"..."}.
#[no_mangle]
pub unsafe extern "C" fn josu_dan_analyze(
    dan: *mut JosuDan,
    osu_path: *const c_char,
    rate: f64,
) -> *mut c_char {
    let (Some(dan), Some(path)) = (dan.as_mut(), path_arg(osu_path)) else {
        return to_c(r#"{"ok":false,"error":"null argument"}"#.into());
    };
    analyze_json(dan.0.analyze(Path::new(&path), rate))
}

/// Like `josu_dan_analyze`, plus Signicial / Shoegazer / LN Course on 4K maps.
#[no_mangle]
pub unsafe extern "C" fn josu_dan_analyze_all(
    dan: *mut JosuDan,
    osu_path: *const c_char,
    rate: f64,
) -> *mut c_char {
    let (Some(dan), Some(path)) = (dan.as_mut(), path_arg(osu_path)) else {
        return to_c(r#"{"ok":false,"error":"null argument"}"#.into());
    };
    analyze_json(dan.0.analyze_all_sets(Path::new(&path), rate))
}

fn analyze_json(r: Result<crate::dan::DanResult, crate::dan::DanError>) -> *mut c_char {
    let out = match r {
        Ok(r) => serde_json::json!({ "ok": true, "dan": &r, "raw": &r.raw }),
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string() }),
    };
    to_c(out.to_string())
}

#[no_mangle]
pub unsafe extern "C" fn josu_dan_close(dan: *mut JosuDan) {
    if !dan.is_null() {
        drop(Box::from_raw(dan));
    }
}

#[no_mangle]
pub unsafe extern "C" fn josu_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}
