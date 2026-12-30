#![cfg_attr(test, allow(dead_code))]
use crate::policy::Blob;
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Globalization::{CP_ACP, MultiByteToWideChar},
    Graphics::Gdi::*,
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Threading::*},
    UI::WindowsAndMessaging::*,
};
const STANDARD: &[(u32, &str)] = &[
    (1, "CF_TEXT"),
    (2, "CF_BITMAP"),
    (3, "CF_METAFILEPICT"),
    (4, "CF_SYLK"),
    (5, "CF_DIF"),
    (6, "CF_TIFF"),
    (7, "CF_OEMTEXT"),
    (8, "CF_DIB"),
    (9, "CF_PALETTE"),
    (10, "CF_PENDATA"),
    (11, "CF_RIFF"),
    (12, "CF_WAVE"),
    (13, "CF_UNICODETEXT"),
    (14, "CF_ENHMETAFILE"),
    (15, "CF_HDROP"),
    (16, "CF_LOCALE"),
    (17, "CF_DIBV5"),
];
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn fmt_name(id: u32) -> Option<String> {
    if let Some((_, s)) = STANDARD.iter().find(|(i, _)| *i == id) {
        return Some((*s).into());
    }
    if id < 0xc000 {
        return None;
    }
    let mut buf = [0u16; 256];
    let n = unsafe { GetClipboardFormatNameW(id, buf.as_mut_ptr(), buf.len() as i32) };
    (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}
fn fmt_id(s: &str) -> u32 {
    if let Some((id, _)) = STANDARD.iter().find(|(_, n)| *n == s) {
        *id
    } else {
        unsafe { RegisterClipboardFormatW(wide(s).as_ptr()) }
    }
}
struct Session;
impl Session {
    fn open(hwnd: HWND) -> io::Result<Self> {
        if unsafe { OpenClipboard(hwnd) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self)
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn owner_is_current() -> bool {
    unsafe {
        let hwnd = GetClipboardOwner();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == GetCurrentProcessId()
    }
}
fn owner_process() -> String {
    unsafe {
        let hwnd = GetClipboardOwner();
        if hwnd.is_null() {
            return String::new();
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        }
    }
}
fn private_marker() -> bool {
    unsafe {
        let excluded = fmt_id("ExcludeClipboardContentFromMonitorProcessing");
        if excluded != 0 && IsClipboardFormatAvailable(excluded) != 0 {
            return true;
        }
        for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
            let id = fmt_id(name);
            if id != 0 && IsClipboardFormatAvailable(id) != 0 {
                let h = GetClipboardData(id);
                if !h.is_null() {
                    if let Some(bytes) = read_global(h, 16) {
                        if bytes.len() >= 4
                            && u32::from_le_bytes(bytes[..4].try_into().unwrap()) == 0
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}
/// Explicit diagnostic. Returns format names and sizes only.
pub fn probe() -> io::Result<Vec<(String, usize)>> {
    let _session = Session::open(null_mut())?;
    if crate::policy::sensitive_process(&owner_process()) || private_marker() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "剪贴板标记为私密",
        ));
    }
    let mut id = 0;
    let mut result = vec![];
    loop {
        id = unsafe { EnumClipboardFormats(id) };
        if id == 0 {
            break;
        }
        if let Some(name) = fmt_name(id) {
            let h = unsafe { GetClipboardData(id) };
            let size = if h.is_null() {
                0
            } else if id == 14 {
                unsafe { GetEnhMetaFileBits(h, 0, null_mut()) as usize }
            } else if matches!(id, 2 | 3 | 9 | 10) {
                0
            } else {
                unsafe { GlobalSize(h) }
            };
            result.push((name, size));
        }
    }
    Ok(result)
}
pub fn capture(
    max: usize,
    allowed: impl Fn(&str, &str) -> bool,
) -> io::Result<(u32, Vec<Blob>, Vec<PathBuf>)> {
    let _session = Session::open(null_mut())?;
    let seq = sequence();
    let process = owner_process();
    if crate::policy::sensitive_process(&process) || private_marker() {
        return Ok((seq, vec![], vec![]));
    }
    let mut id = 0;
    let mut blobs = vec![];
    let mut paths = vec![];
    let mut total = 0usize;
    let mut bitmap = None;
    loop {
        id = unsafe { EnumClipboardFormats(id) };
        if id == 0 {
            break;
        }
        let Some(name) = fmt_name(id) else { continue };
        if id == 15 {
            if !allowed("CF_HDROP", &process) {
                continue;
            }
            let h = unsafe { GetClipboardData(id) };
            if !h.is_null() {
                if let Some(bytes) = unsafe { read_global(h, max) } {
                    paths = parse_hdrop(&bytes).unwrap_or_default();
                }
            }
            continue;
        }
        if id == 2 {
            if allowed("CF_DIB", &process) {
                let h = unsafe { GetClipboardData(id) };
                bitmap = unsafe { bitmap_to_dib(h, max) };
            }
            continue;
        }
        if matches!(id, 9 | 10) || !allowed(&name, &process) {
            continue;
        }
        let h = unsafe { GetClipboardData(id) };
        if h.is_null() {
            continue;
        }
        let data = if id == 3 {
            let Some(v) = (unsafe { metafile_to_bytes(h, max) }) else {
                continue;
            };
            v
        } else if id == 14 {
            let n = unsafe { GetEnhMetaFileBits(h, 0, null_mut()) } as usize;
            if n == 0 || n > max {
                continue;
            }
            let mut v = vec![0; n];
            if unsafe { GetEnhMetaFileBits(h, n as u32, v.as_mut_ptr()) } as usize != n {
                continue;
            }
            v
        } else {
            let Some(v) = (unsafe { read_global(h, max) }) else {
                continue;
            };
            v
        };
        total = total.saturating_add(data.len());
        if total > 512 * 1024 * 1024 {
            break;
        }
        let data = trim_text(&name, data);
        if !data.is_empty() {
            blobs.push(Blob { name, data });
        }
    }
    if !blobs
        .iter()
        .any(|b| matches!(b.name.as_str(), "CF_DIB" | "CF_DIBV5"))
    {
        if let Some(data) = bitmap {
            blobs.push(Blob {
                name: "CF_DIB".into(),
                data,
            });
        }
    }
    Ok((seq, blobs, paths))
}
unsafe fn bitmap_to_dib(h: HANDLE, max: usize) -> Option<Vec<u8>> {
    if h.is_null() {
        return None;
    }
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    if unsafe {
        GetObjectW(
            h,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bm as *mut _ as _,
        )
    } == 0
        || bm.bmWidth <= 0
        || bm.bmHeight <= 0
    {
        return None;
    }
    let size = (bm.bmWidth as usize)
        .checked_mul(bm.bmHeight as usize)?
        .checked_mul(4)?;
    if size.checked_add(40)? > max || size > u32::MAX as usize {
        return None;
    }
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = 40;
    info.bmiHeader.biWidth = bm.bmWidth;
    info.bmiHeader.biHeight = bm.bmHeight;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    info.bmiHeader.biSizeImage = size as u32;
    let dc = unsafe { GetDC(null_mut()) };
    if dc.is_null() {
        return None;
    }
    let mut out = vec![0u8; 40 + size];
    let n = unsafe {
        GetDIBits(
            dc,
            h,
            0,
            bm.bmHeight as u32,
            out[40..].as_mut_ptr() as _,
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    unsafe { ReleaseDC(null_mut(), dc) };
    if n != bm.bmHeight {
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            &info.bmiHeader as *const _ as *const u8,
            out.as_mut_ptr(),
            40,
        )
    };
    Some(out)
}
unsafe fn metafile_to_bytes(h: HANDLE, max: usize) -> Option<Vec<u8>> {
    if unsafe { GlobalSize(h) } < std::mem::size_of::<METAFILEPICT>() {
        return None;
    }
    let p = unsafe { GlobalLock(h) } as *const METAFILEPICT;
    if p.is_null() {
        return None;
    }
    let m = unsafe { *p };
    unsafe { GlobalUnlock(h) };
    let n = unsafe { GetMetaFileBitsEx(m.hMF, 0, null_mut()) } as usize;
    if n == 0 || n.checked_add(12)? > max {
        return None;
    }
    let mut out = Vec::with_capacity(n + 12);
    for v in [m.mm, m.xExt, m.yExt] {
        out.extend_from_slice(&v.to_le_bytes())
    }
    out.resize(12 + n, 0);
    if unsafe { GetMetaFileBitsEx(m.hMF, n as u32, out[12..].as_mut_ptr() as _) } as usize != n {
        return None;
    }
    Some(out)
}
unsafe fn set_metafile(data: &[u8]) -> bool {
    if data.len() <= 12 || data.len() - 12 > u32::MAX as usize {
        return false;
    }
    let vals: Vec<i32> = data[..12]
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let mf = unsafe { SetMetaFileBitsEx((data.len() - 12) as u32, data[12..].as_ptr()) };
    if mf.is_null() {
        return false;
    }
    let h = unsafe { GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of::<METAFILEPICT>()) };
    if h.is_null() {
        unsafe { DeleteMetaFile(mf) };
        return false;
    }
    let p = unsafe { GlobalLock(h) } as *mut METAFILEPICT;
    if p.is_null() {
        unsafe {
            GlobalFree(h);
            DeleteMetaFile(mf)
        };
        return false;
    }
    unsafe {
        p.write(METAFILEPICT {
            mm: vals[0],
            xExt: vals[1],
            yExt: vals[2],
            hMF: mf,
        });
        GlobalUnlock(h);
    }
    if unsafe { SetClipboardData(3, h) }.is_null() {
        unsafe {
            GlobalFree(h);
            DeleteMetaFile(mf)
        };
        false
    } else {
        true
    }
}
unsafe fn read_global(h: HANDLE, max: usize) -> Option<Vec<u8>> {
    let n = unsafe { GlobalSize(h) };
    if n == 0 || n > max {
        return None;
    }
    let p = unsafe { GlobalLock(h) };
    if p.is_null() {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(p as *const u8, n) }.to_vec();
    unsafe { GlobalUnlock(h) };
    Some(v)
}
fn trim_text(name: &str, mut v: Vec<u8>) -> Vec<u8> {
    if name == "CF_UNICODETEXT" {
        if let Some(i) = v.chunks_exact(2).position(|x| x == [0, 0]) {
            v.truncate((i + 1) * 2)
        }
    } else if matches!(
        name,
        "CF_TEXT" | "CF_OEMTEXT" | "HTML Format" | "Rich Text Format"
    ) {
        if let Some(i) = v.iter().position(|x| *x == 0) {
            v.truncate(i + 1)
        }
    }
    v
}
fn parse_hdrop(data: &[u8]) -> Option<Vec<PathBuf>> {
    if data.len() < 20 {
        return None;
    }
    let offset = u32::from_le_bytes(data[0..4].try_into().ok()?) as usize;
    if offset < 20 || offset > data.len() {
        return None;
    }
    if u32::from_le_bytes(data[16..20].try_into().ok()?) == 0 {
        let mut paths = vec![];
        for part in data[offset..].split(|b| *b == 0) {
            if part.is_empty() {
                break;
            }
            let n = unsafe {
                MultiByteToWideChar(
                    CP_ACP,
                    0,
                    part.as_ptr(),
                    part.len().try_into().ok()?,
                    null_mut(),
                    0,
                )
            };
            if n <= 0 {
                return None;
            }
            let mut buf = vec![0u16; n as usize];
            if unsafe {
                MultiByteToWideChar(
                    CP_ACP,
                    0,
                    part.as_ptr(),
                    part.len() as i32,
                    buf.as_mut_ptr(),
                    n,
                )
            } != n
            {
                return None;
            }
            paths.push(PathBuf::from(OsString::from_wide(&buf)));
            if paths.len() > 10000 {
                return None;
            }
        }
        return Some(paths);
    }
    let words: Vec<u16> = data[offset..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let mut out = vec![];
    for part in words.split(|v| *v == 0) {
        if part.is_empty() {
            break;
        }
        out.push(PathBuf::from(OsString::from_wide(part)));
        if out.len() > 10000 {
            return None;
        }
    }
    Some(out)
}
fn hdrop(paths: &[PathBuf]) -> Vec<u8> {
    let mut v = vec![0u8; 20];
    v[0..4].copy_from_slice(&20u32.to_le_bytes());
    v[16..20].copy_from_slice(&1u32.to_le_bytes());
    for p in paths {
        for w in p.as_os_str().encode_wide().chain(Some(0)) {
            v.extend_from_slice(&w.to_le_bytes())
        }
    }
    v.extend_from_slice(&[0, 0]);
    v
}
pub fn write(blobs: &[Blob], paths: &[PathBuf]) -> io::Result<u32> {
    unsafe {
        let class = wide("STATIC");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        let _window = Window(hwnd);
        let session = Session::open(hwnd)?;
        if EmptyClipboard() == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut success = 0;
        for b in blobs {
            let id = fmt_id(&b.name);
            if id == 0 || b.data.is_empty() {
                continue;
            }
            if id == 3 {
                if set_metafile(&b.data) {
                    success += 1
                }
            } else if id == 14 {
                let h = SetEnhMetaFileBits(b.data.len() as u32, b.data.as_ptr());
                if !h.is_null() {
                    if SetClipboardData(id, h).is_null() {
                        DeleteEnhMetaFile(h);
                    } else {
                        success += 1
                    }
                }
            } else if !matches!(id, 2 | 3 | 9 | 10 | 15) && set_global(id, &b.data) {
                success += 1
            }
        }
        if !paths.is_empty() {
            if set_global(15, &hdrop(paths)) {
                success += 1
            }
            let effect = fmt_id("Preferred DropEffect");
            if effect != 0 {
                set_global(effect, &1u32.to_le_bytes());
            }
        }
        drop(session);
        if success == 0 {
            Err(io::Error::other("没有可写入的剪贴板格式"))
        } else {
            Ok(sequence())
        }
    }
}
unsafe fn set_global(id: u32, data: &[u8]) -> bool {
    let h = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
    if h.is_null() {
        return false;
    }
    let p = unsafe { GlobalLock(h) };
    if p.is_null() {
        unsafe { GlobalFree(h) };
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, data.len());
        GlobalUnlock(h);
    }
    if unsafe { SetClipboardData(id, h) }.is_null() {
        unsafe { GlobalFree(h) };
        false
    } else {
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hdrop_roundtrip() {
        let p = vec![PathBuf::from(r"C:\资料\a.txt"), PathBuf::from(r"D:\b.txt")];
        assert_eq!(parse_hdrop(&hdrop(&p)), Some(p));
        assert!(parse_hdrop(&[0; 10]).is_none());
    }
}
