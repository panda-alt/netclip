//! Deliver Windows touchscreen pans as logical pixel offsets.
//! Touches starting in an input remain with the normal input handling path.
use std::cell::RefCell;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::{HiDpi::GetDpiForWindow, Input::Pointer::{GetPointerInfo, POINTER_INFO},
        Shell::{SetWindowSubclass, RemoveWindowSubclass, DefSubclassProc}, WindowsAndMessaging::*},
};

#[derive(Default)]
struct State {
    inputs: Vec<(f32, f32, f32, f32)>,
    pan: Option<Pan>,
    sending_mouse: bool,
    pans: Option<async_channel::Sender<PanDelta>>,
}
#[derive(Clone, Copy)]
pub struct PanDelta { pub x: f32, pub y: f32, pub dy: f32, pub wheel: bool }
struct Pan { id: u32, x: i32, y: i32, last_y: i32, scrolling: bool }
impl Pan {
    fn new(id: u32, x: i32, y: i32) -> Self {
        Self { id, x, y, last_y: y, scrolling: false }
    }
    fn movement(&mut self, y: i32, scale: f32) -> (bool, f32) {
        let began = !self.scrolling && (y - self.y).abs() as f32 >= 8. * scale;
        if began { self.scrolling = true; }
        let mut delta = 0.;
        if self.scrolling {
            delta = (y - self.last_y) as f32 / scale;
            self.last_y = y;
        }
        (began, delta)
    }
}
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }
pub fn clear_inputs() { STATE.with(|s| s.borrow_mut().inputs.clear()); }
pub fn input_bounds(b: gpui::Bounds<gpui::Pixels>) {
    STATE.with(|s| s.borrow_mut().inputs.push((b.left().into(), b.top().into(), b.right().into(), b.bottom().into())));
}
fn inside(x: f32, y: f32, bounds: &[(f32, f32, f32, f32)]) -> bool {
    bounds.iter().any(|&(l,t,r,b)| x >= l && x <= r && y >= t && y <= b)
}
pub fn contains(handle: &gpui::ScrollHandle, x: f32, y: f32) -> bool {
    let b = handle.bounds();
    inside(x, y, &[(b.left().into(), b.top().into(), b.right().into(), b.bottom().into())])
}
pub fn next_offset(offset: f32, max: f32, delta: f32) -> f32 {
    (offset + delta).clamp(-max.max(0.), 0.)
}
pub fn scroll_pixels(handle: &gpui::ScrollHandle, delta: f32) -> bool {
    let old = handle.offset();
    let y = next_offset(old.y.into(), handle.max_offset().y.into(), delta);
    if y == f32::from(old.y) { return false; }
    handle.set_offset(gpui::point(old.x, gpui::px(y)));
    true
}
pub fn install(window: &gpui::Window, pans: async_channel::Sender<PanDelta>) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return false };
    let installed = unsafe { SetWindowSubclass(handle.hwnd.get() as HWND, Some(subclass), 1, 0) != 0 };
    if installed { STATE.with(|s| s.borrow_mut().pans = Some(pans)); }
    installed
}
unsafe fn send_mouse(hwnd: HWND, msg: u32, flags: WPARAM, x: i32, y: i32) {
    // SendMessage is synchronous. A GPUI capture change during this call must
    // not cancel the still-active physical pointer gesture.
    STATE.with(|s| s.borrow_mut().sending_mouse = true);
    let coords = ((x as u16 as u32) | ((y as u16 as u32) << 16)) as LPARAM;
    unsafe { SendMessageW(hwnd, msg, flags, coords); }
    STATE.with(|s| s.borrow_mut().sending_mouse = false);
}
unsafe extern "system" fn subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    if msg == WM_NCDESTROY {
        STATE.with(|s| { let mut s = s.borrow_mut(); s.pan = None; s.pans = None; });
        unsafe { RemoveWindowSubclass(hwnd, Some(subclass), 1); }
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    }
    if msg == WM_MOUSEWHEEL && wp & 0x000c == 0 {
        let units = ((wp >> 16) as u16 as i16) as f32;
        let mut point = windows_sys::Win32::Foundation::POINT {
            x: (lp as u16 as i16) as i32, y: ((lp as usize >> 16) as u16 as i16) as i32,
        };
        unsafe { ScreenToClient(hwnd, &mut point); }
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
        let mut lines: u32 = 3;
        unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&mut lines as *mut u32).cast(), 0); }
        let lines = if lines == u32::MAX { 20 } else { lines };
        let delta = PanDelta { x: point.x as f32 / scale, y: point.y as f32 / scale,
            dy: units / 120. * lines as f32, wheel: true };
        let sent = STATE.with(|s| s.borrow().pans.as_ref().is_some_and(|tx| tx.try_send(delta).is_ok()));
        if sent { return 0; }
    }
    if msg == WM_POINTERCAPTURECHANGED {
        let active = STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.sending_mouse || !s.pan.as_ref().is_some_and(|p| p.id == (wp & 0xffff) as u32) { None }
            else { s.pan.take() }
        });
        if active.is_some_and(|p| !p.scrolling) {
            unsafe { send_mouse(hwnd, WM_LBUTTONUP, 0, -1, -1); }
        }
    }
    if matches!(msg, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP) {
        let id = (wp & 0xffff) as u32;
        let mut info = POINTER_INFO::default();
        if unsafe { GetPointerInfo(id, &mut info) } != 0 && info.pointerType == PT_TOUCH {
            let p = info.ptPixelLocation;
            let mut client = p;
            unsafe { ScreenToClient(hwnd, &mut client); }
            let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
            let mut wheel = None;
            let mut mouse = None;
            let consumed = STATE.with(|s| {
                let mut s = s.borrow_mut();
                if msg == WM_POINTERDOWN {
                    s.pan = if inside(client.x as f32 / scale, client.y as f32 / scale, &s.inputs) { None }
                        else { Some(Pan::new(id, p.x, p.y)) };
                    if s.pan.is_some() {
                        mouse = Some((WM_LBUTTONDOWN, client.x, client.y, 1 as WPARAM));
                        return true;
                    }
                    return false;
                }
                let Some(pan) = s.pan.as_mut().filter(|pan| pan.id == id) else { return false };
                if msg == WM_POINTERUP {
                    if !pan.scrolling { mouse = Some((WM_LBUTTONUP, client.x, client.y, 0)); }
                    s.pan = None; return true;
                }
                let (began, delta) = pan.movement(p.y, scale);
                if began {
                    // Release outside the window before scrolling so a pressed button cannot click.
                    mouse = Some((WM_LBUTTONUP, -1, -1, 0));
                }
                if delta != 0. {
                    let mut start = windows_sys::Win32::Foundation::POINT { x: pan.x, y: pan.y };
                    unsafe { ScreenToClient(hwnd, &mut start); }
                    wheel = Some(PanDelta { x: start.x as f32 / scale, y: start.y as f32 / scale, dy: delta, wheel: false });
                }
                true
            });
            if let Some((message, x, y, flags)) = mouse {
                unsafe { send_mouse(hwnd, message, flags, x, y); }
            }
            if let Some(delta) = wheel {
                STATE.with(|s| { if let Some(tx) = &s.borrow().pans { let _ = tx.try_send(delta); } });
            }
            if consumed { return 0; }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn input_hit_test_excludes_only_input() {
        assert!(inside(15., 20., &[(10., 10., 30., 30.)]));
        assert!(!inside(5., 20., &[(10., 10., 30., 30.)]));
    }
    #[test] fn tap_then_pan_threshold_and_wheel() {
        let mut pan = Pan::new(7, 10, 100);
        assert_eq!(pan.movement(104, 1.), (false, 0.));
        assert_eq!(pan.movement(109, 1.), (true, 9.));
        assert!(pan.scrolling);
        assert_eq!(pan.movement(140, 1.), (false, 31.));
        assert_eq!(pan.movement(100, 1.), (false, -40.));
    }
    #[test] fn small_fractional_moves_remain_continuous() {
        let mut pan = Pan::new(1, 0, 0);
        assert_eq!(pan.movement(12, 1.5), (true, 8.));
        let total: f32 = (13..=42).map(|y| pan.movement(y, 1.5).1).sum();
        assert!((total - 20.).abs() < 0.001);
    }
    #[test] fn offset_accumulates_without_snapping_and_clamps() {
        let mut offset = -10.;
        for _ in 0..20 { offset = next_offset(offset, 100., -0.25); }
        assert_eq!(offset, -15.);
        assert_eq!(next_offset(offset, 100., 0.125), -14.875);
        assert_eq!(next_offset(offset, 100., 1000.), 0.);
        assert_eq!(next_offset(offset, 100., -1000.), -100.);
    }
    #[test] fn capture_change_during_synthetic_release_preserves_pan() {
        let mut state = State { pan: Some(Pan::new(7, 0, 0)), sending_mouse: true, ..Default::default() };
        let cancel = !state.sending_mouse && state.pan.as_ref().is_some_and(|p| p.id == 7);
        assert!(!cancel);
        state.sending_mouse = false;
        let cancel = !state.sending_mouse && state.pan.as_ref().is_some_and(|p| p.id == 7);
        assert!(cancel);
        if cancel { state.pan.take(); }
        assert!(state.pan.is_none());
    }
}
