//! Checking disc images: digests of all disc data, the hash tree of every Wii partition,
//! digests stored in the image, Redump, and for WBFS the blocks a USB loader needs.

use std::{
    cell::Cell,
    fmt::Write as _,
    io::{self, BufRead},
    path::Path,
};

use nod::{
    common::{Compression, Format, PartitionKind},
    read::{DiscReader, PartitionOptions},
    write::{DiscWriter, FormatOptions, ProcessOptions, ScrubLevel},
};
use serde::Serialize;

use crate::{
    Error, Progress, Result, image,
    image::GameInfo,
    redump::{RedumpDb, RedumpEntry},
    wbfs::{self, WbfsFile},
};

/// Digests of a full disc, as an ISO would be.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Digests {
    /// CRC32.
    pub crc32: Option<u32>,
    /// MD5, only when asked for (it is slow).
    pub md5: Option<[u8; 16]>,
    /// SHA-1.
    pub sha1: Option<[u8; 20]>,
    /// XXH64.
    pub xxh64: Option<u64>,
}

impl Digests {
    /// Lowercase hex of a digest, or `-` when it is missing.
    pub fn hex(bytes: Option<&[u8]>) -> String {
        match bytes {
            None => "-".to_string(),
            Some(b) => b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
                let _ = write!(s, "{x:02x}");
                s
            }),
        }
    }

    /// SHA-1 as hex.
    pub fn sha1_hex(&self) -> String {
        Self::hex(self.sha1.as_ref().map(|d| &d[..]))
    }

    /// MD5 as hex.
    pub fn md5_hex(&self) -> String {
        Self::hex(self.md5.as_ref().map(|d| &d[..]))
    }

    /// CRC32 as hex.
    pub fn crc32_hex(&self) -> String {
        self.crc32.map_or_else(|| "-".to_string(), |c| format!("{c:08x}"))
    }
}

/// Reads all disc data and returns its digests.
pub fn digests(disc: DiscReader, md5: bool, progress: &mut Progress<'_>) -> Result<Digests> {
    let iso = FormatOptions { format: Format::Iso, compression: Compression::None, block_size: 0 };
    let writer = DiscWriter::new(disc, &iso)?;
    let stopped = Cell::new(false);
    let f = writer
        .process(
            |_, done, total| {
                if progress(done, total) {
                    Ok(())
                } else {
                    stopped.set(true);
                    Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"))
                }
            },
            &ProcessOptions {
                processor_threads: 0,
                digest_crc32: true,
                digest_md5: md5,
                digest_sha1: true,
                digest_xxh64: true,
                scrub: ScrubLevel::None,
            },
        )
        .map_err(|e| if stopped.get() { Error::Cancelled } else { Error::from(e) })?;
    Ok(Digests { crc32: f.crc32, md5: f.md5, sha1: f.sha1, xxh64: f.xxh64 })
}

/// Outcome of checking one partition against its hash tree.
#[derive(Debug, Clone, Serialize)]
pub struct PartitionCheck {
    /// Partition number on the disc.
    pub index: usize,
    /// Data, update, channel or other.
    pub kind: String,
    /// `None` when every sector matched its hashes.
    pub error: Option<String>,
}

/// Reads every Wii partition with hash checking on. A sector whose data does not match the
/// partition's hash tree fails the read. GameCube discs have no hashes and give an empty list.
pub fn check_hash_trees(
    disc: &DiscReader,
    progress: &mut Progress<'_>,
) -> Result<Vec<PartitionCheck>> {
    let total: u64 = disc.partitions().iter().filter(|p| p.has_hashes).map(|p| p.data_size()).sum();
    let mut done = 0u64;
    let mut out = Vec::new();
    for p in disc.partitions().iter().filter(|p| p.has_hashes) {
        let kind = match p.kind {
            PartitionKind::Data => "data".to_string(),
            PartitionKind::Update => "update".to_string(),
            PartitionKind::Channel => "channel".to_string(),
            PartitionKind::Other(n) => format!("other ({n:#x})"),
        };
        let error = match disc.open_partition(p.index, &PartitionOptions { validate_hashes: true })
        {
            Err(e) => Some(e.to_string()),
            Ok(mut reader) => loop {
                match reader.fill_buf() {
                    Ok([]) => break None,
                    Ok(buf) => {
                        let n = buf.len();
                        reader.consume(n);
                        done += n as u64;
                        if !progress(done, total) {
                            return Err(Error::Cancelled);
                        }
                    }
                    Err(e) => break Some(e.to_string()),
                }
            },
        };
        out.push(PartitionCheck { index: p.index, kind, error });
    }
    Ok(out)
}

/// For a WBFS file: the disc blocks a USB loader needs that the file does not store.
/// An empty list means every block with game data is there.
pub fn loader_check(disc: &DiscReader, path: &Path) -> Result<Vec<u64>> {
    let file = WbfsFile::open(path)?;
    let required = wbfs::required_disc_ranges(disc.partitions());
    Ok(wbfs::missing_used_blocks(&file, &required))
}

/// What to check.
#[derive(Debug, Clone, Default)]
pub struct VerifyOptions {
    /// Also compute MD5 (slower).
    pub md5: bool,
    /// Skip the hash tree check of Wii partitions.
    pub skip_hash_trees: bool,
}

/// Result of [`verify`].
#[derive(Debug, Clone, Serialize)]
pub struct VerifyReport {
    /// The game.
    pub info: GameInfo,
    /// Digests of the disc data as read.
    pub digests: Digests,
    /// Digests the image stores of the original disc (RVZ, WIA, NKit), if any.
    pub stored: Option<Digests>,
    /// Whether the read data matches the stored digests. `None` when nothing is stored.
    pub matches_stored: Option<bool>,
    /// Matching Redump entry, when a DAT was given and the SHA-1 is in it.
    pub redump: Option<RedumpEntry>,
    /// Hash tree check per Wii partition.
    pub partitions: Vec<PartitionCheck>,
    /// For WBFS: blocks with game data that are missing.
    pub missing_blocks: Option<Vec<u64>>,
}

impl VerifyReport {
    /// Whether nothing is wrong: hash trees intact, stored digests match, no missing blocks.
    pub fn is_ok(&self) -> bool {
        self.partitions.iter().all(|p| p.error.is_none())
            && self.matches_stored != Some(false)
            && self.missing_blocks.as_ref().is_none_or(Vec::is_empty)
    }
}

/// Checks a disc image fully.
pub fn verify(
    path: &Path,
    options: &VerifyOptions,
    redump: Option<&RedumpDb>,
    progress: &mut Progress<'_>,
) -> Result<VerifyReport> {
    let disc = image::open(path)?;
    let info = image::info_of(&disc, path)?;
    let meta = disc.meta();
    let missing_blocks =
        if meta.format == Format::Wbfs { Some(loader_check(&disc, path)?) } else { None };
    let partitions =
        if options.skip_hash_trees { Vec::new() } else { check_hash_trees(&disc, progress)? };

    let stored = Digests { crc32: meta.crc32, md5: meta.md5, sha1: meta.sha1, xxh64: meta.xxh64 };
    let stored = (stored != Digests::default()).then_some(stored);
    let digests = digests(disc, options.md5, progress)?;
    let matches_stored = stored.as_ref().map(|s| {
        fn same<T: PartialEq>(a: Option<T>, b: Option<T>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
        }
        same(s.crc32, digests.crc32)
            && same(s.md5, digests.md5)
            && same(s.sha1, digests.sha1)
            && same(s.xxh64, digests.xxh64)
    });
    let redump = match (redump, digests.sha1) {
        (Some(db), Some(sha1)) => db.find_sha1(&sha1).cloned(),
        _ => None,
    };
    Ok(VerifyReport { info, digests, stored, matches_stored, redump, partitions, missing_blocks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_output() {
        assert_eq!(Digests::hex(None), "-");
        assert_eq!(Digests::hex(Some(&[0x00, 0xab, 0x10])), "00ab10");
        let d = Digests { crc32: Some(0xdead), ..Default::default() };
        assert_eq!(d.crc32_hex(), "0000dead");
        assert_eq!(d.sha1_hex(), "-");
    }
}
