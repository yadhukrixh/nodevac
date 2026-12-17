use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int, c_void};
use std::sync::mpsc::Sender;

#[repr(C)]
struct NhFsEventHandle {
    _private: [u8; 0],
}

type NhFsEventCb = extern "C" fn(path: *const c_char, flags: u32, ctx: *mut c_void);

extern "C" {
    fn nh_fsevents_start(
        paths: *const *const c_char,
        path_count: c_int,
        latency_secs: c_double,
        cb: NhFsEventCb,
        ctx: *mut c_void,
    ) -> *mut NhFsEventHandle;
    fn nh_fsevents_stop(handle: *mut NhFsEventHandle);
}

#[derive(Debug, Clone)]
pub struct FsEvent {
    pub path: String,
    pub flags: u32,
}

pub struct FsEventWatcher {
    handle: *mut NhFsEventHandle,
    ctx_ptr: *mut Sender<FsEvent>,
}

unsafe impl Send for FsEventWatcher {}

extern "C" fn on_fsevent(path: *const c_char, flags: u32, ctx: *mut c_void) {
    if path.is_null() || ctx.is_null() {
        return;
    }
    let path_str = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    if should_ignore_path(&path_str) {
        return;
    }
    let sender = unsafe { &*(ctx as *const Sender<FsEvent>) };
    let _ = sender.send(FsEvent {
        path: path_str.into_owned(),
        flags,
    });
}

fn should_ignore_path(path: &str) -> bool {
    // Ignore deep churn inside node_modules/ or .git/ or build caches,
    // while keeping node_modules top-level creation/removal visible.
    if let Some(idx) = path.find("/node_modules/") {
        let after = &path[idx + "/node_modules/".len()..];
        if !after.is_empty() {
            return true;
        }
    }
    if path.contains("/.git/")
        || path.contains("/.next/")
        || path.contains("/.turbo/")
        || path.contains("/.cache/")
    {
        return true;
    }
    false
}

impl FsEventWatcher {
    pub fn start(paths: &[String], latency_secs: f64, tx: Sender<FsEvent>) -> Option<Self> {
        if paths.is_empty() {
            return None;
        }
        let c_strings: Vec<CString> = paths
            .iter()
            .filter_map(|p| CString::new(p.as_str()).ok())
            .collect();
        if c_strings.is_empty() {
            return None;
        }
        let ptrs: Vec<*const c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        let boxed_tx = Box::new(tx);
        let ctx_ptr = Box::into_raw(boxed_tx);

        let handle = unsafe {
            nh_fsevents_start(
                ptrs.as_ptr(),
                ptrs.len() as c_int,
                latency_secs,
                on_fsevent,
                ctx_ptr as *mut c_void,
            )
        };

        if handle.is_null() {
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            return None;
        }

        Some(Self { handle, ctx_ptr })
    }
}

impl Drop for FsEventWatcher {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                nh_fsevents_stop(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
        if !self.ctx_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctx_ptr));
            }
            self.ctx_ptr = std::ptr::null_mut();
        }
    }
}
