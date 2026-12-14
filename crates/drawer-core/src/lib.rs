//! Core of Wii Disc Drawer: read, convert and check Wii and GameCube disc images, and put Wii
//! games on a USB drive in the layout USB Loader GX, WiiFlow and CFG read.
//!
//! Disc formats are handled by [nod](https://github.com/encounter/nod). This crate adds the drive
//! layout, splitting for FAT32, checks after every write, and the region check.

#![warn(missing_docs)]

pub mod cheats;
pub mod config;
pub mod convert;
pub mod device;
pub mod drive;
mod error;
pub mod export;
pub mod gametdb;
pub mod homebrew;
pub mod image;
pub mod layout;
pub mod manage;
pub mod net;
pub mod partition;
pub mod redump;
pub mod region;
pub mod split;
pub mod verify;
pub mod wbfs;
pub mod wiiload;

pub use error::{Error, Result};

/// Progress of a long task: called with the bytes done and the total. Return `false` to stop;
/// the task then removes what it wrote and returns [`Error::Cancelled`].
pub type Progress<'a> = dyn FnMut(u64, u64) -> bool + 'a;
