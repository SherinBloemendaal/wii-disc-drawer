//! A small, made-up GameCube disc for tests. It has a valid header, boot data, an empty main
//! program and one file, which is all nod needs to read, convert and check it.

// Each test file uses a different part of this module.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub const DISC_SIZE: usize = 4 * 1024 * 1024;
pub const GAME_ID: &str = "GDTP01";
pub const TITLE: &str = "Drawer Test Disc";

const DOL_OFFSET: usize = 0x10000;
const FST_OFFSET: usize = 0x11000;
const FILE_OFFSET: usize = 0x20000;
const FILE_SIZE: usize = 0x180000;

fn put_u32(buf: &mut [u8], at: usize, v: u32) {
    buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

/// Bytes of the test disc. `seed` changes the file contents.
pub fn gamecube_disc(seed: u32) -> Vec<u8> {
    let mut d = vec![0u8; DISC_SIZE];
    d[0..6].copy_from_slice(GAME_ID.as_bytes());
    put_u32(&mut d, 0x1C, 0xC233_9F3D);
    d[0x20..0x20 + TITLE.len()].copy_from_slice(TITLE.as_bytes());

    // File system table: a root folder and one file.
    let names = b"data.bin\0";
    let fst_size = 2 * 12 + names.len();
    put_u32(&mut d, 0x420, DOL_OFFSET as u32);
    put_u32(&mut d, 0x424, FST_OFFSET as u32);
    put_u32(&mut d, 0x428, fst_size as u32);
    put_u32(&mut d, 0x42C, fst_size as u32);

    // Apploader header with an empty body.
    d[0x2440..0x2450].copy_from_slice(b"2026/12/12\0\0\0\0\0\0");
    put_u32(&mut d, 0x2450, 0x8120_0000);

    // Root node: folder, holds 2 entries. File node: offset and length.
    put_u32(&mut d, FST_OFFSET, 0x0100_0000);
    put_u32(&mut d, FST_OFFSET + 8, 2);
    put_u32(&mut d, FST_OFFSET + 12, 0);
    put_u32(&mut d, FST_OFFSET + 16, FILE_OFFSET as u32);
    put_u32(&mut d, FST_OFFSET + 20, FILE_SIZE as u32);
    d[FST_OFFSET + 24..FST_OFFSET + 24 + names.len()].copy_from_slice(names);

    // File contents: a simple pseudo-random sequence, so it compresses poorly.
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for b in &mut d[FILE_OFFSET..FILE_OFFSET + FILE_SIZE] {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    d
}

/// Writes the test disc as `name` in `dir`.
pub fn write_disc(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, gamecube_disc(7)).unwrap();
    path
}

/// A progress callback that never stops.
pub fn keep_going(_: u64, _: u64) -> bool {
    true
}
