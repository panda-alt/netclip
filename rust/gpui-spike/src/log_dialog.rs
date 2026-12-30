use std::{ffi::OsString, os::windows::ffi::{OsStrExt, OsStringExt}, path::Path};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, CommDlgExtendedError, OPENFILENAMEW, OFN_EXPLORER, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OFN_DONTADDTORECENT, OFN_NOTESTFILECREATE,
};

/// Select a log path without creating or opening the selected file.
pub fn choose(owner: usize, initial: &Path) -> Result<Option<String>, String> {
    let initial: Vec<u16> = initial.as_os_str().encode_wide().collect();
    let mut file = vec![0u16; 32768];
    if initial.len() >= file.len() { return Err("日志路径过长。".into()); }
    file[..initial.len()].copy_from_slice(&initial);
    let filter: Vec<u16> = "日志文件 (*.log)\0*.log\0所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();
    let title: Vec<u16> = "选择日志文件路径\0".encode_utf16().collect();
    let extension: Vec<u16> = "log\0".encode_utf16().collect();
    let mut options = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner as _,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_DONTADDTORECENT | OFN_NOTESTFILECREATE,
        ..Default::default()
    };
    unsafe {
        if GetSaveFileNameW(&mut options) != 0 {
            let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
            Ok(Some(OsString::from_wide(&file[..end]).to_string_lossy().into_owned()))
        } else {
            let error = CommDlgExtendedError();
            if error == 0 { Ok(None) } else { Err(format!("选择日志路径失败（{error:#x}）。")) }
        }
    }
}
