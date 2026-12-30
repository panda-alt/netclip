#![cfg_attr(test, allow(dead_code))]
use std::{ffi::c_void, io, ptr::null_mut};
use windows_sys::Win32::System::Ole::{
    OleFlushClipboard, OleGetClipboard, OleInitialize, OleSetClipboard, OleUninitialize,
};
#[repr(C)]
struct Unknown {
    vtable: *const Vtable,
}
#[repr(C)]
struct Vtable {
    query: unsafe extern "system" fn(*mut Unknown, *const c_void, *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut Unknown) -> u32,
    release: unsafe extern "system" fn(*mut Unknown) -> u32,
}
/// Experimental OLE ownership conversion. The caller retains the original payload for recovery.
pub fn finish() -> io::Result<()> {
    unsafe {
        let hr = OleInitialize(std::ptr::null());
        if hr < 0 {
            return Err(io::Error::other(format!("OleInitialize: {hr:#x}")));
        }
        struct Com;
        impl Drop for Com {
            fn drop(&mut self) {
                unsafe { OleUninitialize() }
            }
        }
        let _com = Com;
        let mut p: *mut c_void = null_mut();
        let hr = OleGetClipboard(&mut p);
        if hr < 0 || p.is_null() {
            return Err(io::Error::other(format!("OleGetClipboard: {hr:#x}")));
        }
        let u = p as *mut Unknown;
        let set = OleSetClipboard(p);
        let flush = if set >= 0 { OleFlushClipboard() } else { set };
        ((*(*u).vtable).release)(u);
        if flush < 0 {
            Err(io::Error::other(format!("OLE clipboard: {flush:#x}")))
        } else {
            Ok(())
        }
    }
}
