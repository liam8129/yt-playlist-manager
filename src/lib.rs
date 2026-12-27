//! Shared core, workflow, CLI, and optional GUI modules for `ypm` and `ypm-gui`.

pub mod cache;
pub mod cli;
pub mod commands;
pub mod config;
pub mod console_cli;
pub mod daemon;
#[cfg(feature = "gui")]
pub mod gui;
pub mod markdown;
pub mod push;
pub mod sync;
pub mod tools;
