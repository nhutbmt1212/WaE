//! GameBoost core library — system optimization primitives for Windows 11.
//!
//! Modules are added incrementally as tasks land.

pub mod config;
pub mod blacklist;
pub mod process;
pub mod optimizer;
pub mod reg;
pub mod optimizers;
pub mod registry_map;
pub mod session;

pub use process::{exe_basename, exe_path};
