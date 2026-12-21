//! Optional dynamic `libmpv-2.dll` player backend for instant VLC-speed playback on Windows.
//! Falls back cleanly to WebView2 `<video>` when `libmpv-2.dll` is not present.

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use libloading::{Library, Symbol};

type MpvHandle = *mut c_void;
type FnMpvCreate = unsafe extern "C" fn() -> MpvHandle;
type FnMpvInitialize = unsafe extern "C" fn(ctx: MpvHandle) -> c_int;
type FnMpvSetOptionString =
    unsafe extern "C" fn(ctx: MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnMpvCommand = unsafe extern "C" fn(ctx: MpvHandle, args: *const *const c_char) -> c_int;
type FnMpvSetPropertyString =
    unsafe extern "C" fn(ctx: MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
type FnMpvTerminateDestroy = unsafe extern "C" fn(ctx: MpvHandle);

struct MpvInstance {
    _lib: Library,
    handle: MpvHandle,
    cmd_fn: Symbol<'static, FnMpvCommand>,
    set_prop_fn: Symbol<'static, FnMpvSetPropertyString>,
    destroy_fn: Symbol<'static, FnMpvTerminateDestroy>,
}

unsafe impl Send for MpvInstance {}
unsafe impl Sync for MpvInstance {}

impl Drop for MpvInstance {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy_fn)(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[derive(Clone, Default)]
pub struct MpvController {
    inner: Arc<Mutex<Option<MpvInstance>>>,
}

fn find_libmpv_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join("libmpv-2.dll");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join("libmpv-2.dll");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

impl MpvController {
    pub fn is_available() -> bool {
        find_libmpv_path().is_some()
    }

    pub fn open(&self, url: &str, position_sec: f64) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|_| "mpv lock poisoned".to_string())?;
        if guard.is_none() {
            let dll_path = find_libmpv_path().ok_or_else(|| "libmpv-2.dll not found".to_string())?;
            unsafe {
                let lib = Library::new(dll_path).map_err(|e| format!("Load libmpv failed: {e}"))?;
                let create: Symbol<FnMpvCreate> =
                    lib.get(b"mpv_create").map_err(|e| e.to_string())?;
                let init: Symbol<FnMpvInitialize> =
                    lib.get(b"mpv_initialize").map_err(|e| e.to_string())?;
                let set_opt: Symbol<FnMpvSetOptionString> =
                    lib.get(b"mpv_set_option_string").map_err(|e| e.to_string())?;
                let cmd: Symbol<FnMpvCommand> =
                    lib.get(b"mpv_command").map_err(|e| e.to_string())?;
                let set_prop: Symbol<FnMpvSetPropertyString> =
                    lib.get(b"mpv_set_property_string").map_err(|e| e.to_string())?;
                let destroy: Symbol<FnMpvTerminateDestroy> =
                    lib.get(b"mpv_terminate_destroy").map_err(|e| e.to_string())?;

                let handle = create();
                if handle.is_null() {
                    return Err("mpv_create returned null".to_string());
                }
                let hw_k = CString::new("hwdec").unwrap();
                let hw_v = CString::new("auto-safe").unwrap();
                let osc_k = CString::new("osc").unwrap();
                let osc_v = CString::new("yes").unwrap();
                set_opt(handle, hw_k.as_ptr(), hw_v.as_ptr());
                set_opt(handle, osc_k.as_ptr(), osc_v.as_ptr());
                if init(handle) < 0 {
                    destroy(handle);
                    return Err("mpv_initialize failed".to_string());
                }
                // Extend lifetime to match `_lib` stored inside `MpvInstance` (dropped after symbols).
                let cmd_fn: Symbol<'static, FnMpvCommand> = std::mem::transmute(cmd);
                let set_prop_fn: Symbol<'static, FnMpvSetPropertyString> = std::mem::transmute(set_prop);
                let destroy_fn: Symbol<'static, FnMpvTerminateDestroy> = std::mem::transmute(destroy);
                *guard = Some(MpvInstance {
                    _lib: lib,
                    handle,
                    cmd_fn,
                    set_prop_fn,
                    destroy_fn,
                });
            }
        }
        if let Some(mpv) = guard.as_ref() {
            let c_cmd = CString::new("loadfile").unwrap();
            let c_url = CString::new(url).map_err(|e| e.to_string())?;
            let args = [c_cmd.as_ptr(), c_url.as_ptr(), std::ptr::null()];
            unsafe { (mpv.cmd_fn)(mpv.handle, args.as_ptr()) };
            if position_sec > 0.0 {
                let k = CString::new("time-pos").unwrap();
                let v = CString::new(format!("{position_sec:.2}")).unwrap();
                unsafe { (mpv.set_prop_fn)(mpv.handle, k.as_ptr(), v.as_ptr()) };
            }
        }
        Ok(())
    }

    pub fn control(&self, action: &str, value: f64) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if action == "close" {
            *guard = None;
            return;
        }
        let Some(mpv) = guard.as_ref() else {
            return;
        };
        match action {
            "play" | "pause" => {
                let k = CString::new("pause").unwrap();
                let v = CString::new(if action == "pause" { "yes" } else { "no" }).unwrap();
                unsafe { (mpv.set_prop_fn)(mpv.handle, k.as_ptr(), v.as_ptr()) };
            }
            "seek" => {
                let k = CString::new("time-pos").unwrap();
                let v = CString::new(format!("{value:.2}")).unwrap();
                unsafe { (mpv.set_prop_fn)(mpv.handle, k.as_ptr(), v.as_ptr()) };
            }
            "rate" if value > 0.0 => {
                let k = CString::new("speed").unwrap();
                let v = CString::new(format!("{value:.2}")).unwrap();
                unsafe { (mpv.set_prop_fn)(mpv.handle, k.as_ptr(), v.as_ptr()) };
            }
            "audio_track" => {
                let k = CString::new("aid").unwrap();
                let v = CString::new(format!("{}", (value as i64).max(0) + 1)).unwrap();
                unsafe { (mpv.set_prop_fn)(mpv.handle, k.as_ptr(), v.as_ptr()) };
            }
            _ => {}
        }
    }
}
