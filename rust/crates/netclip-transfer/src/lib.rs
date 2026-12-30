#![cfg(windows)]
mod clipboard;
mod engine;
mod files;
mod policy;
pub use engine::{Output, Transfer, TransferEvent};
pub use policy::{Category, category};
mod html;
pub use clipboard::probe;
pub use files::cleanup_staging;
mod ole;
