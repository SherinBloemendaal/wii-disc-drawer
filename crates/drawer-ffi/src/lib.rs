//! C interface of Wii Disc Drawer, for the Mac app.
//!
//! The whole interface is two functions (see `include/drawer.h`):
//!
//! - [`drawer_call`] runs one method of the core. The method is a name such as `drive.scan`, the
//!   request and the answer are JSON. The answer is `{"ok": ...}` or
//!   `{"error": {"kind": ..., "message": ...}}`. Long tasks report progress through a callback,
//!   which can also stop them.
//! - [`drawer_free`] frees an answer.
//!
//! JSON keeps the boundary small: the core's types already serialize with serde, and the app
//! decodes them with `Codable`. Every method is in [`api`], where it is plain Rust and tested
//! without going through C.

#![warn(missing_docs)]

pub mod api;

use std::{
    ffi::{CStr, CString, c_char, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Progress callback: gets `context`, the work done and the total. Returning `false` stops the
/// task; it then removes what it wrote and answers with the error kind `cancelled`.
pub type ProgressCallback = extern "C" fn(context: *mut c_void, done: u64, total: u64) -> bool;

/// Runs `method` with the JSON `request` and returns the JSON answer, which the caller frees with
/// [`drawer_free`]. Blocks until the method is done: call it off the main thread.
///
/// # Safety
///
/// `method` and `request` must be valid NUL-terminated UTF-8 strings, or null. `context` is
/// passed to `progress` as it is and must stay valid until this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drawer_call(
    method: *const c_char,
    request: *const c_char,
    progress: Option<ProgressCallback>,
    context: *mut c_void,
) -> *mut c_char {
    // SAFETY: the caller promises valid NUL-terminated strings or null.
    let method = unsafe { read_str(method) };
    // SAFETY: as above.
    let request = unsafe { read_str(request) };
    let answer = match (method, request) {
        (Some(method), Some(request)) => {
            let mut report = |done: u64, total: u64| match progress {
                Some(callback) => callback(context, done, total),
                None => true,
            };
            catch_unwind(AssertUnwindSafe(|| api::call(&method, &request, &mut report)))
                .unwrap_or_else(|_| api::internal_error("the core stopped unexpectedly"))
        }
        _ => api::internal_error("the method and the request must be UTF-8 strings"),
    };
    into_c_string(answer)
}

/// Frees an answer of [`drawer_call`]. Null is ignored.
///
/// # Safety
///
/// `answer` must come from [`drawer_call`] and must not be used or freed again afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn drawer_free(answer: *mut c_char) {
    if !answer.is_null() {
        // SAFETY: the pointer came from CString::into_raw in drawer_call and is freed once.
        drop(unsafe { CString::from_raw(answer) });
    }
}

/// Reads a C string, or `None` for null or invalid UTF-8.
///
/// # Safety
///
/// `s` must be null or a valid NUL-terminated string.
unsafe fn read_str(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    // SAFETY: checked for null; the caller promises a NUL-terminated string.
    unsafe { CStr::from_ptr(s) }.to_str().ok().map(str::to_string)
}

fn into_c_string(text: String) -> *mut c_char {
    // JSON escapes NUL as \u0000, so there is none in the text; replace any to be safe.
    let text = if text.contains('\0') { text.replace('\0', "\\u0000") } else { text };
    CString::new(text).expect("no NUL left").into_raw()
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn count_and_stop(context: *mut c_void, _done: u64, _total: u64) -> bool {
        // SAFETY: the test passes a pointer to a u32 that outlives the call.
        let calls = unsafe { &mut *context.cast::<u32>() };
        *calls += 1;
        false
    }

    fn call(method: &str, request: &str) -> serde_json::Value {
        let m = CString::new(method).unwrap();
        let r = CString::new(request).unwrap();
        // SAFETY: valid strings; no callback.
        let answer = unsafe { drawer_call(m.as_ptr(), r.as_ptr(), None, std::ptr::null_mut()) };
        // SAFETY: the answer of drawer_call is a valid C string.
        let text = unsafe { CStr::from_ptr(answer) }.to_str().unwrap().to_string();
        // SAFETY: freed once.
        unsafe { drawer_free(answer) };
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn version_through_c() {
        let v = call("version", "{}");
        assert_eq!(v["ok"]["version"], env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn null_arguments_are_an_error_not_a_crash() {
        // SAFETY: null is allowed.
        let answer =
            unsafe { drawer_call(std::ptr::null(), std::ptr::null(), None, std::ptr::null_mut()) };
        // SAFETY: a valid C string.
        let text = unsafe { CStr::from_ptr(answer) }.to_str().unwrap().to_string();
        // SAFETY: freed once.
        unsafe { drawer_free(answer) };
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["error"]["kind"], "internal");
        // SAFETY: null is ignored.
        unsafe { drawer_free(std::ptr::null_mut()) };
    }

    #[test]
    fn unknown_method_is_a_bad_request() {
        let v = call("no.such.method", "{}");
        assert_eq!(v["error"]["kind"], "bad_request");
    }

    #[test]
    fn progress_callback_stops_a_conversion() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("game.iso");
        std::fs::write(&src, api::tests::gamecube_disc()).unwrap();
        let dest = dir.path().join("game.rvz");
        let request = serde_json::json!({
            "source": src, "destination": dest, "format": "rvz",
            "split": false, "remove_update_partition": false,
        })
        .to_string();
        let m = CString::new("convert").unwrap();
        let r = CString::new(request).unwrap();
        let mut calls: u32 = 0;
        // SAFETY: valid strings; `calls` outlives the call.
        let answer = unsafe {
            drawer_call(
                m.as_ptr(),
                r.as_ptr(),
                Some(count_and_stop),
                (&raw mut calls).cast::<c_void>(),
            )
        };
        // SAFETY: a valid C string, freed once.
        let text = unsafe { CStr::from_ptr(answer) }.to_str().unwrap().to_string();
        // SAFETY: freed once.
        unsafe { drawer_free(answer) };
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["error"]["kind"], "cancelled", "{v}");
        assert!(calls >= 1);
        assert!(!dest.exists());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "only the source is left");
    }
}
