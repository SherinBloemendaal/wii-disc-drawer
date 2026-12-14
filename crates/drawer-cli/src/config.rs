//! Settings of the command line tool. They live in drawer-core, so the Mac app reads and writes
//! the same file.

pub use drawer_core::config::{load, parse_language, path, save};
