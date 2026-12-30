//! Platform-independent launcher logic: no Win32, no UI, no threads.
#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod calc;
pub mod clipboard;
pub mod config;
pub mod engine;
pub mod frecency;
pub mod fuzzy;
pub mod model;
pub mod script;
pub mod storage;
