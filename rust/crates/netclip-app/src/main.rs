#![cfg_attr(windows,windows_subsystem="windows")]
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
fn main() {
    if let Some(code) = startup::helper_entry() { std::process::exit(code); }
    // Keep hook, monitor and SendInput coordinates in the same physical space.
    unsafe {windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
        windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
    );}
    if let Err(e)=app::run(){eprintln!("netclip: {e}");std::process::exit(1)}}
#[cfg(not(windows))]
fn main(){eprintln!("netclip requires Windows");}

