//! Reads the block map of a single-disc `.wbfs` file, the way a USB loader sees it.
//!
//! A loader reads a block the map does not list as zeroes. That is fine for junk and padding,
//! but a missing block that holds part of a game file breaks the game on the Wii. Tools that
//! decide what to leave out by the contents of a block alone can get this wrong, so
//! [`missing_used_blocks`] checks it against the file system of the disc.

// Lists of byte ranges are the point here; a list with one range is not a mistake.
#![allow(clippy::single_range_in_vec_init)]

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
};

use nod::common::PartitionInfo;

use crate::layout::wbfs_part_path;

/// Size of a Wii disc sector, with its hash area.
pub const WII_SECTOR_SIZE: u64 = 0x8000;
/// Size of the user data in a Wii sector, after the 0x400-byte hash area.
pub const WII_SECTOR_DATA_SIZE: u64 = 0x7C00;
/// Sectors on a dual-layer Wii disc, the most a WBFS block map covers.
const DUAL_LAYER_SECTORS: u64 = 143_432 * 2;
const DISC_HEADER_COPY_SIZE: u64 = 0x100;
const MAGIC: &[u8; 4] = b"WBFS";

/// The header and block map of a `.wbfs` file.
#[derive(Debug, Clone)]
pub struct WbfsFile {
    /// Size of a WBFS "hard disk" sector, usually 512.
    pub sector_size: u64,
    /// Size of a WBFS block, usually 2 MiB.
    pub block_size: u64,
    /// Number of WBFS sectors the header says the file holds.
    pub num_sectors: u64,
    /// For each disc block, the block in the file that holds it, or 0 when it is not stored.
    pub block_map: Vec<u16>,
}

/// Why a file is not a usable single-disc WBFS file.
#[derive(Debug, thiserror::Error)]
pub enum WbfsError {
    /// Reading failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file does not start with `WBFS`.
    #[error("not a WBFS file")]
    NotWbfs,
    /// A header field is out of range.
    #[error("WBFS header is damaged: {0}")]
    BadHeader(String),
    /// The disc table has no disc, or more than one.
    #[error("WBFS file must hold exactly one disc")]
    NotSingleDisc,
    /// The parts together are not as large as the header says.
    #[error("WBFS file is {actual} bytes, the header says {expected}")]
    WrongSize {
        /// Size of all parts together.
        actual: u64,
        /// Size from the header.
        expected: u64,
    },
    /// The block map points past the end of the file.
    #[error("block map points to block {block}, the file has {available}")]
    BlockOutOfRange {
        /// The block the map points to.
        block: u16,
        /// Number of blocks in the file.
        available: u64,
    },
}

impl WbfsFile {
    /// Reads the header and block map of `path` and checks them against the sizes of
    /// the file and its parts (`.wbf1`, `.wbf2`).
    pub fn open(path: &Path) -> Result<Self, WbfsError> {
        let mut file = File::open(path)?;
        let wbfs = Self::read(&mut file)?;
        let actual = total_size(path)?;
        let expected = wbfs.num_sectors * wbfs.sector_size;
        if actual != expected {
            return Err(WbfsError::WrongSize { actual, expected });
        }
        let available = expected / wbfs.block_size;
        if let Some(&block) = wbfs.block_map.iter().find(|&&b| u64::from(b) >= available) {
            return Err(WbfsError::BlockOutOfRange { block, available });
        }
        Ok(wbfs)
    }

    /// Reads the header and block map from the start of a WBFS stream.
    pub fn read<R: Read + Seek>(r: &mut R) -> Result<Self, WbfsError> {
        let mut head = [0u8; 12];
        r.seek(SeekFrom::Start(0))?;
        r.read_exact(&mut head)?;
        if &head[0..4] != MAGIC {
            return Err(WbfsError::NotWbfs);
        }
        let num_sectors = u64::from(u32::from_be_bytes([head[4], head[5], head[6], head[7]]));
        let sector_shift = head[8];
        let block_shift = head[9];
        if !(9..=12).contains(&sector_shift) {
            return Err(WbfsError::BadHeader(format!("sector size 2^{sector_shift}")));
        }
        if !(15..=30).contains(&block_shift) || block_shift < sector_shift {
            return Err(WbfsError::BadHeader(format!("block size 2^{block_shift}")));
        }
        let sector_size = 1u64 << sector_shift;
        let block_size = 1u64 << block_shift;

        let mut table = vec![0u8; (sector_size - 12) as usize];
        r.read_exact(&mut table)?;
        if table[0] != 1 || table[1..].iter().any(|&b| b != 0) {
            return Err(WbfsError::NotSingleDisc);
        }

        let blocks = DUAL_LAYER_SECTORS * WII_SECTOR_SIZE / block_size;
        let mut raw = vec![0u8; blocks as usize * 2];
        r.seek(SeekFrom::Start(sector_size + DISC_HEADER_COPY_SIZE))?;
        r.read_exact(&mut raw)?;
        let block_map = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        Ok(Self { sector_size, block_size, num_sectors, block_map })
    }

    /// Whether the disc block that holds disc offset `offset` is stored in the file.
    pub fn is_stored(&self, offset: u64) -> bool {
        let block = offset / self.block_size;
        self.block_map.get(block as usize).is_some_and(|&b| b != 0)
    }
}

/// Total size of a `.wbfs` file and the `.wbf1`, `.wbf2` parts next to it.
pub fn total_size(first: &Path) -> io::Result<u64> {
    let mut total = std::fs::metadata(first)?.len();
    for i in 1.. {
        match std::fs::metadata(wbfs_part_path(first, i)) {
            Ok(m) => total += m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// Disc byte ranges a game cannot run without: everything in front of the partitions, each
/// partition's header, ticket and hash table, and in the data area the boot files, the file
/// system table and every file.
pub fn required_disc_ranges(partitions: &[PartitionInfo]) -> Vec<Range<u64>> {
    let mut ranges = Vec::new();
    // Disc header, partition table and region block.
    ranges.push(0..0x50000);
    for p in partitions {
        let part_start = u64::from(p.start_sector) * WII_SECTOR_SIZE;
        let data_start = u64::from(p.data_start_sector) * WII_SECTOR_SIZE;
        ranges.push(part_start..data_start);
        let Some(fst) = p.fst() else {
            // Without a file system table nothing tells which data is used: keep it all.
            ranges.push(data_start..u64::from(p.data_end_sector) * WII_SECTOR_SIZE);
            continue;
        };
        let is_wii = p.disc_header().is_wii();
        let boot = p.boot_header();
        let mut used = vec![0..boot.fst_offset(is_wii) + boot.fst_size(is_wii)];
        for node in fst.nodes.iter().filter(|n| n.is_file() && n.length() > 0) {
            let start = node.offset(is_wii);
            used.push(start..start + u64::from(node.length()));
        }
        for r in used {
            ranges.push(data_to_disc(data_start, &r));
        }
    }
    merge(ranges)
}

/// Maps a range in a partition's decrypted data to the encrypted sectors that hold it.
fn data_to_disc(data_start: u64, r: &Range<u64>) -> Range<u64> {
    let first = r.start / WII_SECTOR_DATA_SIZE;
    let last = (r.end.max(r.start + 1) - 1) / WII_SECTOR_DATA_SIZE;
    data_start + first * WII_SECTOR_SIZE..data_start + (last + 1) * WII_SECTOR_SIZE
}

fn merge(mut ranges: Vec<Range<u64>>) -> Vec<Range<u64>> {
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<Range<u64>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// Disc blocks that hold required data but are not stored in the WBFS file.
pub fn missing_used_blocks(wbfs: &WbfsFile, required: &[Range<u64>]) -> Vec<u64> {
    let mut missing = Vec::new();
    for r in required {
        let first = r.start / wbfs.block_size;
        let last = (r.end - 1) / wbfs.block_size;
        for block in first..=last {
            if !wbfs.is_stored(block * wbfs.block_size) && missing.last() != Some(&block) {
                missing.push(block);
            }
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn image(block_shift: u8, map: &[(usize, u16)], discs: &[u8]) -> Vec<u8> {
        let sector = 512usize;
        let block = 1usize << block_shift;
        let blocks = (DUAL_LAYER_SECTORS * WII_SECTOR_SIZE) as usize / block;
        let mut v = vec![0u8; sector + DISC_HEADER_COPY_SIZE as usize + blocks * 2];
        v[0..4].copy_from_slice(MAGIC);
        let num_sectors = (v.len() / sector + 1) as u32;
        v[4..8].copy_from_slice(&num_sectors.to_be_bytes());
        v[8] = 9;
        v[9] = block_shift;
        v[12..12 + discs.len()].copy_from_slice(discs);
        for &(i, b) in map {
            let at = sector + DISC_HEADER_COPY_SIZE as usize + i * 2;
            v[at..at + 2].copy_from_slice(&b.to_be_bytes());
        }
        v
    }

    #[test]
    fn reads_header_and_map() {
        let data = image(21, &[(0, 1), (3, 2)], &[1]);
        let w = WbfsFile::read(&mut Cursor::new(data)).unwrap();
        assert_eq!(w.sector_size, 512);
        assert_eq!(w.block_size, 2 * 1024 * 1024);
        assert_eq!(w.block_map.len(), 4482);
        assert!(w.is_stored(0));
        assert!(!w.is_stored(w.block_size));
        assert!(w.is_stored(3 * w.block_size + 5));
    }

    #[test]
    fn rejects_other_files() {
        let mut data = image(21, &[], &[1]);
        data[0] = b'X';
        assert!(matches!(WbfsFile::read(&mut Cursor::new(data)), Err(WbfsError::NotWbfs)));
        let data = image(21, &[], &[1, 1]);
        assert!(matches!(WbfsFile::read(&mut Cursor::new(data)), Err(WbfsError::NotSingleDisc)));
        let data = image(21, &[], &[0]);
        assert!(matches!(WbfsFile::read(&mut Cursor::new(data)), Err(WbfsError::NotSingleDisc)));
    }

    #[test]
    fn data_offsets_map_to_whole_sectors() {
        let r = data_to_disc(0x50000, &(0..1));
        assert_eq!(r, 0x50000..0x58000);
        let r = data_to_disc(0x50000, &(0x7C00..0x7C01));
        assert_eq!(r, 0x58000..0x60000);
        let r = data_to_disc(0x50000, &(0x7BFF..0x7C01));
        assert_eq!(r, 0x50000..0x60000);
    }

    #[test]
    fn finds_missing_blocks() {
        let data = image(21, &[(0, 1), (2, 2)], &[1]);
        let w = WbfsFile::read(&mut Cursor::new(data)).unwrap();
        let b = w.block_size;
        assert!(missing_used_blocks(&w, &[0..b]).is_empty());
        assert_eq!(missing_used_blocks(&w, &[0..3 * b]), vec![1]);
        assert_eq!(missing_used_blocks(&w, &[b - 1..b + 1, 3 * b..3 * b + 1]), vec![1, 3]);
    }

    #[test]
    fn merges_ranges() {
        assert_eq!(merge(vec![5..9, 0..3, 2..4, 9..10, 7..7]), vec![0..4, 5..10]);
    }
}
