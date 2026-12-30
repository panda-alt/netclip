use netclip_core::{geometry::Rect, input::InputEvent};
use std::{collections::BTreeMap, io};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
pub(crate) const TAG: usize = 0x4e434c50;
fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: TAG,
            },
        },
    }
}
fn key(vk: u16, scan: u16, extended: bool, down: bool) -> INPUT {
    let mut flags = if scan != 0 { KEYEVENTF_SCANCODE } else { 0 };
    if scan != 0 && normalize_extended(scan, extended) {
        flags |= KEYEVENTF_EXTENDEDKEY
    }
    if !down {
        flags |= KEYEVENTF_KEYUP
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: if scan == 0 { vk } else { 0 },
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: TAG,
            },
        },
    }
}
pub fn normalize_extended(scan: u16, extended: bool) -> bool {
    extended
        && (scan == 0
            || matches!(
                scan,
                0x1c | 0x1d
                    | 0x35
                    | 0x37
                    | 0x38
                    | 0x45
                    | 0x47
                    | 0x48
                    | 0x49
                    | 0x4b
                    | 0x4d
                    | 0x4f
                    | 0x50
                    | 0x51
                    | 0x52
                    | 0x53
                    | 0x5b
                    | 0x5c
                    | 0x5d
            ))
}
fn send(item: INPUT) -> io::Result<()> {
    let n = unsafe { SendInput(1, &item, std::mem::size_of::<INPUT>() as i32) };
    if n == 1 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
pub fn cursor_position() -> io::Result<(i32, i32)> {
    let mut p = unsafe { std::mem::zeroed() };
    if unsafe { GetCursorPos(&mut p) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok((p.x, p.y))
    }
}
pub fn virtual_rect() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}
fn axis(v: i32, base: i32, len: i32) -> i32 {
    if len <= 1 {
        0
    } else {
        (((v as f64 - base as f64) * 65535.0 / (len - 1) as f64).round() as i32).clamp(0, 65535)
    }
}
fn button(b: u8, down: bool) -> Option<INPUT> {
    let (d, u, data) = match b {
        0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        3 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 1),
        4 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, 2),
        _ => return None,
    };
    Some(mouse(0, 0, data, if down { d } else { u }))
}
/// Tracks only input successfully injected by this instance.
#[derive(Default)]
pub struct Injector {
    keys: BTreeMap<(u16, u16, bool), ()>,
    buttons: BTreeMap<u8, ()>,
}
impl Injector {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn warp(&mut self, x: i32, y: i32) -> io::Result<()> {
        let r = virtual_rect();
        if !r.valid() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid virtual desktop",
            ));
        }
        send(mouse(
            axis(x, r.x, r.w),
            axis(y, r.y, r.h),
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        ))
    }
    pub fn apply(&mut self, event: &InputEvent) -> io::Result<()> {
        match *event {
            InputEvent::Move { x, y, .. } => self.warp(x, y),
            InputEvent::Key {
                vk,
                scan,
                extended,
                down,
            } => {
                send(key(vk, scan, extended, down))?;
                if down {
                    self.keys.insert((vk, scan, extended), ());
                } else {
                    self.keys.remove(&(vk, scan, extended));
                }
                Ok(())
            }
            InputEvent::Button { button: b, down } => {
                let item = button(b, down).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "unknown mouse button")
                })?;
                send(item)?;
                if down {
                    self.buttons.insert(b, ());
                } else {
                    self.buttons.remove(&b);
                }
                Ok(())
            }
            InputEvent::Wheel { delta, horizontal } => {
                if delta == 0 {
                    Ok(())
                } else {
                    send(mouse(
                        0,
                        0,
                        delta as u32,
                        if horizontal {
                            MOUSEEVENTF_HWHEEL
                        } else {
                            MOUSEEVENTF_WHEEL
                        },
                    ))
                }
            }
        }
    }
    /// Attempts every release even if one fails. Failed releases remain tracked for retry.
    pub fn release_all(&mut self) -> io::Result<()> {
        let mut error = None;
        for (vk, scan, ext) in self.keys.keys().copied().collect::<Vec<_>>() {
            match send(key(vk, scan, ext, false)) {
                Ok(()) => {
                    self.keys.remove(&(vk, scan, ext));
                }
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        for b in self.buttons.keys().copied().collect::<Vec<_>>() {
            match send(button(b, false).unwrap()) {
                Ok(()) => {
                    self.buttons.remove(&b);
                }
                Err(e) => {
                    error.get_or_insert(e);
                }
            }
        }
        error.map_or(Ok(()), Err)
    }
}
impl Drop for Injector {
    fn drop(&mut self) {
        let _ = self.release_all();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extended_is_only_removed() {
        assert!(!normalize_extended(0x36, true));
        assert!(!normalize_extended(0x35, false));
        assert!(normalize_extended(0x35, true));
    }
    #[test]
    fn coordinates() {
        assert_eq!(axis(-1920, -1920, 3840), 0);
        assert_eq!(axis(1919, -1920, 3840), 65535);
        assert_eq!(axis(-3000, -1920, 3840), 0);
    }
}
