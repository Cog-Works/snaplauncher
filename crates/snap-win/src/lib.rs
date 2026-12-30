//! Win32 behind safe functions. The only crate with `unsafe`.
#![cfg(windows)]
pub mod apps;
pub mod files;
pub mod host;
pub mod icon;
pub mod input;
pub mod shell;
pub mod system;
pub mod window;
