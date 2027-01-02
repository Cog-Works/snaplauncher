//! Win32 behind safe functions. The only crate with `unsafe`.
#![cfg(windows)]
#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod apps;
mod backdrop;
pub use backdrop::Pane;
pub mod capture;
pub mod crypto;
pub mod files;
mod frost;
pub mod gpu;
pub mod host;
pub mod http;
pub mod icon;
pub mod image;
pub mod input;
pub mod launcher;
pub mod process;
pub mod search_sources;
pub mod shell;
pub mod system;
pub mod window;
