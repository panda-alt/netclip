#![cfg(windows)]
mod gate;
mod hooks;
mod inject;
pub use gate::{Action, Hotkeys};
pub use hooks::{HookControl, HookEvent, HookFault, Hooks};
pub use inject::{Injector, cursor_position, normalize_extended, virtual_rect};
