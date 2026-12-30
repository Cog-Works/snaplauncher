//! Win32 behind safe functions. The only crate with `unsafe`.
#![cfg(windows)]
pub mod apps;
mod backdrop;
pub use backdrop::Pane;
pub mod files;
pub mod gpu;
pub mod host;
pub mod icon;
pub mod input;
pub mod launcher;
pub mod shell;
pub mod system;
pub mod window;
