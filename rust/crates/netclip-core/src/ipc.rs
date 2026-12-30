use serde::{Serialize,Deserialize};
pub const MAX_IPC_BYTES:usize=1024*1024;
pub const PIPE_PREFIX:&str=r"\\.\pipe\netclip-control-";
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="type",content="data",rename_all="snake_case")]
pub enum UiCommand {
    GetStatus, GetConfig, SaveConfig{toml:String,revision:String}, SetPaused{paused:bool}, SetAutostart{enabled:bool},
    DecideTransfer{id:String,allow:bool}, CancelTransfer{id:String}, Shutdown
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct PendingTransfer {pub id:String,pub name:String,pub bytes:u64}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct TransferProgress {pub id:String,pub bytes:u64,pub total:u64}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
pub struct UiStatus {
    pub connected:bool,pub peer:Option<String>,pub paused:bool,pub autostart_enabled:bool,pub elevated:bool,pub pending:Vec<PendingTransfer>,pub progress:Vec<TransferProgress>,
    pub last_error:Option<String>
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(tag="type",content="data",rename_all="snake_case")]
pub enum UiResponse {
    Status(UiStatus), Config{toml:String,revision:String}, Ok,
    Error{code:String,message:String}
}
pub fn revision(text:&str)->String {
    use sha2::{Digest,Sha256};
    crate::protocol::hex(&Sha256::digest(text.as_bytes()))
}


#[cfg(windows)]
pub fn user_sid()->std::io::Result<String> {
    use windows_sys::Win32::{Foundation::{CloseHandle,LocalFree,HANDLE},Security::{GetTokenInformation,TokenUser,TOKEN_USER,Authorization::ConvertSidToStringSidW},System::Threading::{GetCurrentProcess,OpenProcessToken}};
    use std::{ptr,ffi::OsString,os::windows::ffi::OsStringExt};
    unsafe {
        let mut token:HANDLE=ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(),0x0008,&mut token)==0 {return Err(std::io::Error::last_os_error())}
        let mut size=0;GetTokenInformation(token,TokenUser,ptr::null_mut(),0,&mut size);
        let mut buf=vec![0usize;(size as usize+std::mem::size_of::<usize>()-1)/std::mem::size_of::<usize>()];
        let ok=GetTokenInformation(token,TokenUser,buf.as_mut_ptr().cast(),size,&mut size);CloseHandle(token);
        if ok==0 {return Err(std::io::Error::last_os_error())}
        let user=&*(buf.as_ptr() as *const TOKEN_USER);let mut ptr=ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid,&mut ptr)==0 {return Err(std::io::Error::last_os_error())}
        let mut len=0;while *ptr.add(len)!=0 {len+=1;}
        let result=OsString::from_wide(std::slice::from_raw_parts(ptr,len)).to_string_lossy().into_owned();
        LocalFree(ptr.cast());Ok(result)
    }
}
#[cfg(windows)]
pub fn pipe_name()->std::io::Result<String> {Ok(format!("{PIPE_PREFIX}{}",user_sid()?))}
