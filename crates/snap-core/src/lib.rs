//! Platform-independent launcher logic: no Win32, no UI, no threads.
#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod calc;
pub mod calc_history;
pub mod clipboard;
pub mod config;
pub mod currency;
pub mod dates;
pub mod emoji;
pub mod engine;
pub mod frecency;
pub mod fuzzy;
pub mod i18n;
pub mod macros;
pub mod model;
pub mod notes;
pub mod plugin;
pub mod programmer;
pub mod script;
pub mod settings_pages;
pub mod storage;
pub mod timers;
pub mod transforms;
pub mod update;
