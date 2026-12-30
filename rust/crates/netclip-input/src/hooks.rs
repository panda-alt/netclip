use crate::{
    gate::{Action, Gate, Hotkeys},
    inject::TAG,
};
use netclip_core::input::InputEvent;
use std::{
    cell::RefCell,
    io,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookFault {
    QueueFull,
    ReceiverClosed,
    MessageLoop,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HookEvent {
    Input(InputEvent),
    Action(Action),
    SuppressedKey,
}
struct Shared {
    remote: AtomicBool,
    fault: AtomicU8,
    revision: AtomicU64,
}
#[derive(Clone)]
pub struct HookControl(Arc<Shared>);
impl HookControl {
    pub fn set_remote(&self, remote: bool) {
        let remote = remote && self.fault().is_none();
        if self.0.remote.swap(remote, Ordering::AcqRel) != remote {
            self.0.revision.fetch_add(1, Ordering::Release);
        }
    }
    pub fn fault(&self) -> Option<HookFault> {
        match self.0.fault.load(Ordering::Acquire) {
            1 => Some(HookFault::QueueFull),
            2 => Some(HookFault::ReceiverClosed),
            3 => Some(HookFault::MessageLoop),
            _ => None,
        }
    }
}
struct Context {
    tx: SyncSender<HookEvent>,
    shared: Arc<Shared>,
    gate: Gate,
    was_remote: bool,
    debug_keys_left:u32,
    revision: u64,
}
thread_local! {static CTX:RefCell<Option<Context>>=const {RefCell::new(None)};}
fn emit(c: &Context, e: HookEvent) -> bool {
    match c.tx.try_send(e) {
        Ok(()) => true,
        Err(err) => {
            let code = match err {
                TrySendError::Full(_) => 1,
                TrySendError::Disconnected(_) => 2,
            };
            c.shared.fault.store(code, Ordering::Release);
            c.shared.remote.store(false, Ordering::Release);
            unsafe { PostQuitMessage(0) };
            false
        }
    }
}
unsafe extern "system" fn keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let data = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
        if data.flags & LLKHF_INJECTED == 0 && data.dwExtraInfo != TAG {
            let down = match wp as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(down) = down {
                let swallow = CTX.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(c) = borrow.as_mut() else {
                        return false;
                    };
                    let remote = c.shared.remote.load(Ordering::Acquire);
                    let revision = c.shared.revision.load(Ordering::Acquire);
                    if remote != c.was_remote || revision != c.revision {
                        c.gate.reset_forwarded();
                        c.was_remote = remote;
                        c.revision = revision;
                    }
                    let e = InputEvent::Key {
                        vk: data.vkCode as u16,
                        scan: data.scanCode as u16,
                        extended: data.flags & LLKHF_EXTENDED != 0,
                        down,
                    };
                    let d = c.gate.key(e, remote);
                    if down && !d.forward && d.action.is_none() && c.debug_keys_left>0 {
                        c.debug_keys_left-=1;
                        let _=emit(c,HookEvent::SuppressedKey);
                    }
                    for up in d.releases {
                        if !emit(c, HookEvent::Input(up)) {
                            return false;
                        }
                    }
                    if let Some(a) = d.action {
                        if !emit(c, HookEvent::Action(a)) {
                            return false;
                        }
                    }
                    if d.forward && !emit(c, HookEvent::Input(e)) {
                        return false;
                    }
                    d.swallow
                });
                if swallow {
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}
unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let data = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
        if data.flags & LLMHF_INJECTED == 0 && data.dwExtraInfo != TAG {
            let event = match wp as u32 {
                WM_MOUSEMOVE => {
                    let mut p: POINT = unsafe { std::mem::zeroed() };
                    if unsafe { GetCursorPos(&mut p) } == 0 {
                        None
                    } else {
                        Some(InputEvent::Move {
                            x: data.pt.x,
                            y: data.pt.y,
                            dx: data.pt.x.saturating_sub(p.x),
                            dy: data.pt.y.saturating_sub(p.y),
                        })
                    }
                }
                WM_LBUTTONDOWN | WM_LBUTTONUP => Some(InputEvent::Button {
                    button: 0,
                    down: wp as u32 == WM_LBUTTONDOWN,
                }),
                WM_RBUTTONDOWN | WM_RBUTTONUP => Some(InputEvent::Button {
                    button: 1,
                    down: wp as u32 == WM_RBUTTONDOWN,
                }),
                WM_MBUTTONDOWN | WM_MBUTTONUP => Some(InputEvent::Button {
                    button: 2,
                    down: wp as u32 == WM_MBUTTONDOWN,
                }),
                WM_XBUTTONDOWN | WM_XBUTTONUP => {
                    let b = match data.mouseData >> 16 {
                        1 => Some(3),
                        2 => Some(4),
                        _ => None,
                    };
                    b.map(|button| InputEvent::Button {
                        button,
                        down: wp as u32 == WM_XBUTTONDOWN,
                    })
                }
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(InputEvent::Wheel {
                    delta: ((data.mouseData >> 16) as u16 as i16) as i32,
                    horizontal: wp as u32 == WM_MOUSEHWHEEL,
                }),
                _ => None,
            };
            if let Some(e) = event {
                let swallow = CTX.with(|cell| {
                    let borrow = cell.borrow();
                    let Some(c) = borrow.as_ref() else {
                        return false;
                    };
                    let remote = c.shared.remote.load(Ordering::Acquire);
                    emit(c, HookEvent::Input(e)) && remote
                });
                if swallow {
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}
struct Installed(HHOOK, HHOOK);
impl Drop for Installed {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                UnhookWindowsHookEx(self.0);
            }
            if !self.1.is_null() {
                UnhookWindowsHookEx(self.1);
            }
        }
    }
}
pub struct Hooks {
    thread: Option<JoinHandle<()>>,
    id: u32,
    control: HookControl,
}
impl Hooks {
    /// Starts global hooks. The receiver must be drained continuously.
    pub fn start(capacity: usize, hotkeys: Hotkeys) -> io::Result<(Self, Receiver<HookEvent>)> {
        Self::start_with_debug(capacity,hotkeys,0)
    }
    pub fn start_with_debug(capacity:usize,hotkeys:Hotkeys,debug_keys:u32)->io::Result<(Self,Receiver<HookEvent>)> {
        let (tx, rx) = mpsc::sync_channel(capacity.max(64));
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let shared = Arc::new(Shared {
            remote: AtomicBool::new(false),
            fault: AtomicU8::new(0),
            revision: AtomicU64::new(0),
        });
        let state = shared.clone();
        let thread = thread::Builder::new()
            .name("netclip-hooks".into())
            .spawn(move || unsafe {
                let id = GetCurrentThreadId();
                let mut msg: MSG = std::mem::zeroed();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                CTX.with(|c| {
                    *c.borrow_mut() = Some(Context {
                        tx,
                        shared: state.clone(),
                        gate: Gate::new(hotkeys),
                        was_remote: false,
                        debug_keys_left:debug_keys,
                        revision: 0,
                    })
                });
                let module = GetModuleHandleW(null());
                let m = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0);
                let mut hooks = Installed(m, null_mut());
                if m.is_null() {
                    let _ = ready_tx.send(Err(io::Error::last_os_error()));
                    CTX.with(|c| *c.borrow_mut() = None);
                    return;
                }
                hooks.1 = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0);
                if hooks.1.is_null() {
                    let _ = ready_tx.send(Err(io::Error::last_os_error()));
                    CTX.with(|c| *c.borrow_mut() = None);
                    return;
                }
                if ready_tx.send(Ok(id)).is_err() {
                    return;
                }
                loop {
                    let result = GetMessageW(&mut msg, null_mut(), 0, 0);
                    if result <= 0 {
                        if result < 0 {
                            state.fault.store(3, Ordering::Release);
                            state.remote.store(false, Ordering::Release);
                        }
                        break;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                state.remote.store(false, Ordering::Release);
                drop(hooks);
                CTX.with(|c| *c.borrow_mut() = None);
            })?;
        match ready_rx.recv() {
            Ok(Ok(id)) => Ok((
                Self {
                    thread: Some(thread),
                    id,
                    control: HookControl(shared),
                },
                rx,
            )),
            result => {
                let _ = thread.join();
                Err(match result {
                    Ok(Err(e)) => e,
                    _ => io::Error::other("hook thread exited before startup"),
                })
            }
        }
    }
    pub fn control(&self) -> HookControl {
        self.control.clone()
    }
    pub fn stop(&mut self) {
        self.control.set_remote(false);
        if let Some(t) = self.thread.take() {
            unsafe {
                PostThreadMessageW(self.id, WM_QUIT, 0, 0);
            }
            let _ = t.join();
        }
    }
}
impl Drop for Hooks {
    fn drop(&mut self) {
        self.stop()
    }
}
