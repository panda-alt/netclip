use std::{cell::RefCell, io, ptr::null_mut, sync::{Arc, Mutex, mpsc::Sender}};
use windows_sys::Win32::{Foundation::*,System::LibraryLoader::GetModuleHandleW,UI::{WindowsAndMessaging::*,Shell::*}};

#[derive(Clone,Copy)]
pub enum TrayAction {Settings,Toggle,Elevate,Exit}

#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub struct TrayStatus {
    pub paused: bool,
    pub connected: bool,
    pub input_ready: bool,
    pub remote: bool,
    pub receiving: bool,
    pub peer: Option<String>,
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Appearance { Waiting, Connected, Remote, Paused, Mismatch }

impl TrayStatus {
    fn appearance(&self) -> Appearance {
        if self.paused { Appearance::Paused }
        else if !self.connected { Appearance::Waiting }
        else if !self.input_ready { Appearance::Mismatch }
        else if self.remote { Appearance::Remote }
        else { Appearance::Connected }
    }
    fn tooltip(&self) -> String {
        let label = match self.appearance() {
            Appearance::Paused => "已暂停",
            Appearance::Waiting => "等待对端",
            Appearance::Mismatch => "已连接，输入方向不匹配",
            Appearance::Remote => "光标在对端",
            Appearance::Connected if self.receiving => "正在接收对端输入",
            Appearance::Connected => "已连接",
        };
        let peer = if self.connected { self.peer.as_deref().filter(|s| !s.is_empty()) } else { None };
        match peer {
            Some(peer) => format!("netclip：{label}（{peer}）"),
            None => format!("netclip：{label}"),
        }
    }
}

fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn set_tip(dest:&mut [u16], text:&str) {
    dest.fill(0);
    let mut i=0;
    for ch in text.chars() {
        let mut buf=[0;2];
        let units=ch.encode_utf16(&mut buf);
        if i+units.len()>=dest.len() {break}
        dest[i..i+units.len()].copy_from_slice(units);
        i+=units.len();
    }
}

const CALLBACK:u32=WM_APP+1;
const UPDATE:u32=WM_APP+2;
const RETRY:usize=1;

struct OwnedIcon(HICON);
impl OwnedIcon {
    unsafe fn load(bytes:&[u8])->io::Result<Self> {
        let h=unsafe {CreateIconFromResourceEx(bytes.as_ptr(),bytes.len() as u32,1,0x00030000,32,32,0)};
        if h.is_null() {Err(io::Error::last_os_error())} else {Ok(Self(h))}
    }
}
impl Drop for OwnedIcon {fn drop(&mut self){unsafe{DestroyIcon(self.0);}}}
struct Icons {
    waiting:OwnedIcon, connected:OwnedIcon, remote:OwnedIcon, paused:OwnedIcon, mismatch:OwnedIcon,
}
impl Icons {
    unsafe fn load()->io::Result<Self> { unsafe {
        Ok(Self {
            waiting:OwnedIcon::load(include_bytes!("tray_assets/waiting.png"))?,
            connected:OwnedIcon::load(include_bytes!("tray_assets/connected.png"))?,
            remote:OwnedIcon::load(include_bytes!("tray_assets/remote.png"))?,
            paused:OwnedIcon::load(include_bytes!("tray_assets/paused.png"))?,
            mismatch:OwnedIcon::load(include_bytes!("tray_assets/mismatch.png"))?,
        })
    }}
    fn get(&self,a:Appearance)->HICON {match a {
        Appearance::Waiting=>self.waiting.0,Appearance::Connected=>self.connected.0,
        Appearance::Remote=>self.remote.0,Appearance::Paused=>self.paused.0,Appearance::Mismatch=>self.mismatch.0,
    }}
}
struct WindowState {
    actions:Sender<TrayAction>, desired:Arc<Mutex<TrayStatus>>, icons:Icons,
    shown:Option<TrayStatus>, taskbar:u32, added:bool,
}
thread_local! {static STATE:RefCell<Option<WindowState>>=const{RefCell::new(None)};}

unsafe fn refresh(hwnd:HWND,force:bool) { unsafe {
    STATE.with(|slot| {
        let mut slot=slot.borrow_mut();
        let Some(s)=slot.as_mut() else {return};
        let desired=s.desired.lock().unwrap_or_else(|e|e.into_inner()).clone();
        if s.added && !force && s.shown.as_ref()==Some(&desired) {return}
        let mut data:NOTIFYICONDATAW=std::mem::zeroed();
        data.cbSize=std::mem::size_of_val(&data) as u32;
        data.hWnd=hwnd;data.uID=1;data.uCallbackMessage=CALLBACK;
        data.uFlags=if s.added {NIF_TIP} else {NIF_MESSAGE|NIF_ICON|NIF_TIP};
        if s.shown.as_ref().is_none_or(|old|old.appearance()!=desired.appearance()) {
            data.uFlags|=NIF_ICON;
        }
        data.hIcon=s.icons.get(desired.appearance());
        set_tip(&mut data.szTip,&desired.tooltip());
        let operation=if s.added {NIM_MODIFY} else {NIM_ADD};
        if Shell_NotifyIconW(operation,&data)!=0 {
            s.added=true;s.shown=Some(desired);KillTimer(hwnd,RETRY);
        } else {
            s.added=false;
            SetTimer(hwnd,RETRY,2000,None);
        }
    });
}}
unsafe extern "system" fn proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT { unsafe {
    if msg==UPDATE {refresh(hwnd,false);return 0}
    if msg==WM_TIMER && w==RETRY {refresh(hwnd,true);return 0}
    let taskbar=STATE.with(|s|s.borrow().as_ref().map(|s|s.taskbar).unwrap_or(0));
    if taskbar!=0 && msg==taskbar {
        STATE.with(|s|{if let Some(s)=s.borrow_mut().as_mut(){s.added=false;}});
        refresh(hwnd,true);return 0
    }
    if msg==CALLBACK {
        match l as u32 {
            NIN_BALLOONUSERCLICK | WM_LBUTTONDBLCLK=>STATE.with(|s|{if let Some(s)=s.borrow().as_ref(){let _=s.actions.send(TrayAction::Settings);}}),
            WM_RBUTTONUP=>{
                let menu=CreatePopupMenu();
                if !menu.is_null() {
                    let status=STATE.with(|s|s.borrow().as_ref().map(|s|s.desired.lock().unwrap_or_else(|e|e.into_inner()).clone()).unwrap_or_default());
                    AppendMenuW(menu,MF_STRING,1,wide("设置").as_ptr());
                    AppendMenuW(menu,MF_STRING,2,wide(if status.paused {"恢复共享"} else {"暂停共享"}).as_ptr());
                    AppendMenuW(menu,MF_STRING,3,wide("以管理员身份重启").as_ptr());
                    AppendMenuW(menu,MF_STRING,4,wide("退出").as_ptr());
                    let mut p=std::mem::zeroed();GetCursorPos(&mut p);SetForegroundWindow(hwnd);
                    let id=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY,p.x,p.y,0,hwnd,null_mut());
                    DestroyMenu(menu);
                    let action=match id {1=>Some(TrayAction::Settings),2=>Some(TrayAction::Toggle),3=>Some(TrayAction::Elevate),4=>Some(TrayAction::Exit),_=>None};
                    if let Some(a)=action {STATE.with(|s|{if let Some(s)=s.borrow().as_ref(){let _=s.actions.send(a);}})}
                }
            },
            _=>()
        }
        return 0
    }
    if msg==WM_CLOSE {DestroyWindow(hwnd);return 0}
    if msg==WM_DESTROY {
        KillTimer(hwnd,RETRY);
        let mut data:NOTIFYICONDATAW=std::mem::zeroed();
        data.cbSize=std::mem::size_of_val(&data) as u32;data.hWnd=hwnd;data.uID=1;
        Shell_NotifyIconW(NIM_DELETE,&data);
        PostQuitMessage(0);return 0
    }
    DefWindowProcW(hwnd,msg,w,l)
}}
pub struct Tray {thread:Option<std::thread::JoinHandle<()>>,hwnd:usize,desired:Arc<Mutex<TrayStatus>>}
impl Tray {
 pub fn start(tx:Sender<TrayAction>)->io::Result<Self> {
    let (ready,rx)=std::sync::mpsc::sync_channel(1);
    let desired=Arc::new(Mutex::new(TrayStatus::default()));
    let shared=desired.clone();
    let thread=std::thread::spawn(move||unsafe{
        let icons=match Icons::load() {Ok(icons)=>icons,Err(e)=>{let _=ready.send(Err(e));return}};
        let module=GetModuleHandleW(std::ptr::null());let class=wide("NetclipTrayWindow");
        let wc=WNDCLASSW{lpfnWndProc:Some(proc),hInstance:module,lpszClassName:class.as_ptr(),..std::mem::zeroed()};
        RegisterClassW(&wc);
        let hwnd=CreateWindowExW(0,class.as_ptr(),class.as_ptr(),0,0,0,0,0,null_mut(),null_mut(),module,null_mut());
        if hwnd.is_null(){let _=ready.send(Err(io::Error::last_os_error()));return}
        let taskbar=RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        STATE.with(|s|*s.borrow_mut()=Some(WindowState{actions:tx,desired:shared,icons,shown:None,taskbar,added:false}));
        refresh(hwnd,true);
        // Explorer may still be starting. The retry timer re-adds the icon.
        let _=ready.send(Ok(hwnd as usize));
        let mut msg=std::mem::zeroed();while GetMessageW(&mut msg,null_mut(),0,0)>0 {TranslateMessage(&msg);DispatchMessageW(&msg);}
        STATE.with(|s|s.borrow_mut().take());
    });
    let hwnd=rx.recv().map_err(io::Error::other)??;Ok(Self{thread:Some(thread),hwnd,desired})
 }
 pub fn update(&self,status:TrayStatus) {
    let mut desired=self.desired.lock().unwrap_or_else(|e|e.into_inner());
    if *desired==status {return}
    *desired=status;
    unsafe {PostMessageW(self.hwnd as HWND,UPDATE,0,0);}
 }
 pub fn notify(&self,title:&str,message:&str) {
    unsafe {
      let mut icon:NOTIFYICONDATAW=std::mem::zeroed();icon.cbSize=std::mem::size_of_val(&icon) as u32;
      icon.hWnd=self.hwnd as HWND;icon.uID=1;icon.uFlags=NIF_INFO;icon.dwInfoFlags=NIIF_INFO;
      set_tip(&mut icon.szInfoTitle,title);
      set_tip(&mut icon.szInfo,message);
      Shell_NotifyIconW(NIM_MODIFY,&icon);
    }
 }
}
impl Drop for Tray {fn drop(&mut self){unsafe{PostMessageW(self.hwnd as HWND,WM_CLOSE,0,0);}if let Some(t)=self.thread.take(){let _=t.join();}}}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_priority_and_text() {
        let mut s=TrayStatus::default();
        assert_eq!(s.appearance(),Appearance::Waiting);
        assert!(s.tooltip().contains("等待"));
        s.connected=true;
        assert_eq!(s.appearance(),Appearance::Mismatch);
        s.input_ready=true;s.peer=Some("测试".into());
        assert_eq!(s.appearance(),Appearance::Connected);
        s.receiving=true;
        assert!(s.tooltip().contains("接收"));
        s.remote=true;
        assert_eq!(s.appearance(),Appearance::Remote);
        assert!(s.tooltip().contains("测试"));
        s.paused=true;
        assert_eq!(s.appearance(),Appearance::Paused);
        s.paused=false;s.connected=false;
        assert_eq!(s.appearance(),Appearance::Waiting);
    }
    #[test]
    fn utf16_tip_is_terminated_without_split_surrogates() {
        let mut buf=[9;4];
        set_tip(&mut buf,"ab😀");
        assert_eq!(buf,[97,98,0,0]);
        set_tip(&mut buf,"😀");
        assert_eq!(String::from_utf16(&buf[..2]).unwrap(),"😀");
        assert_eq!(buf[2],0);
    }
}
