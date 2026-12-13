//! Checking disc images: digests of all disc data, the hash tree of every Wii partition,
//! digests stored in the image, Redump, and for WBFS the blocks a USB loader needs.

use std::{
    cell::Cell,
    collections::BTreeSet,
    fmt::Write as _,
    io::{self, BufRead, Read, Seek, SeekFrom},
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
    /// `None` when every checked sector matched its hashes.
    pub error: Option<String>,
    /// Sector groups (2 MiB of disc) that were checked.
    pub checked_groups: u32,
    /// Sector groups not checked because a WBFS file does not store all of them. A WBFS file
    /// leaves out blocks without game data, so their hashes cannot match; the loader check
    /// makes sure no block with game data is missing.
    pub skipped_groups: u32,
}

/// Reads every Wii partition with hash checking on. A sector whose data does not match the
/// partition's hash tree fails the read. GameCube discs have no hashes and give an empty list.
///
/// With `wbfs`, only the sector groups the WBFS file stores in full are checked.
pub fn check_hash_trees(
    disc: &DiscReader,
    wbfs: Option<&WbfsFile>,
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
        let sectors = p.data_end_sector - p.data_start_sector;
        let groups = sectors.div_ceil(GROUP_SECTORS);
        let stored = |g: u32| {
            let Some(wbfs) = wbfs else { return true };
            let first = u64::from(p.data_start_sector + g * GROUP_SECTORS) * SECTOR_SIZE;
            let end =
                u64::from((p.data_start_sector + (g + 1) * GROUP_SECTORS).min(p.data_end_sector))
                    * SECTOR_SIZE;
            let mut block = first / wbfs.block_size * wbfs.block_size;
            while block < end {
                if !wbfs.is_stored(block) {
                    return false;
                }
                block += wbfs.block_size;
            }
            true
        };
        let mut check = PartitionCheck {
            index: p.index,
            kind,
            error: None,
            checked_groups: 0,
            skipped_groups: 0,
        };
        let mut reader =
            match disc.open_partition(p.index, &PartitionOptions { validate_hashes: true }) {
                Ok(r) => r,
                Err(e) => {
                    check.error = Some(e.to_string());
                    out.push(check);
                    continue;
                }
            };
        'groups: for g in 0..groups {
            let group_start = u64::from(g * GROUP_SECTORS) * SECTOR_DATA_SIZE;
            let group_end =
                (u64::from((g + 1) * GROUP_SECTORS).min(u64::from(sectors))) * SECTOR_DATA_SIZE;
            if !stored(g) {
                check.skipped_groups += 1;
                done += group_end - group_start;
                if !progress(done, total) {
                    return Err(Error::Cancelled);
                }
                continue;
            }
            if let Err(e) = reader.seek(SeekFrom::Start(group_start)) {
                check.error = Some(e.to_string());
                break;
            }
            let mut pos = group_start;
            while pos < group_end {
                match reader.fill_buf() {
                    Ok([]) => break,
                    Ok(buf) => {
                        let n = (buf.len() as u64).min(group_end - pos);
                        reader.consume(n as usize);
                        pos += n;
                        done += n;
                        if !progress(done, total) {
                            return Err(Error::Cancelled);
                        }
                    }
                    Err(e) => {
                        check.error = Some(format!("sector group {g}: {e}"));
                        break 'groups;
                    }
                }
            }
            check.checked_groups += 1;
        }
        out.push(check);
    }
    Ok(out)
}

/// Sectors in one hashed group of a Wii partition: 2 MiB of disc.
const GROUP_SECTORS: u32 = 64;
const SECTOR_SIZE: u64 = 0x8000;
/// Data bytes of one sector, without its hash block.
const SECTOR_DATA_SIZE: u64 = 0x7C00;

/// A hashed group of a Wii partition whose hashes the written image computed again, because the
/// source's own hashes for that group did not match its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct RegeneratedGroup {
    /// Partition number on the disc.
    pub partition: usize,
    /// Group number within the partition.
    pub group: u32,
}

/// How a written image matches its source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Match {
    /// Every byte of the disc is the same.
    Exact,
    /// All game data and everything outside the partitions is the same. Only the hashes of
    /// these groups differ: the source's own hashes for them were already broken, typically
    /// because the tool that made the source left out or blanked unused sectors.
    SameContent {
        /// The groups whose hashes were computed again.
        regenerated: Vec<RegeneratedGroup>,
    },
    /// Not compared byte for byte: the update partition was left out on purpose, and every
    /// remaining partition was checked against its hash tree instead.
    HashTrees,
}

/// Compares the disc data of two images that should hold the same disc.
///
/// Everything outside the hashed Wii partitions must be equal byte for byte. Inside a partition a
/// group of 2 MiB may differ only when its decrypted game data is equal and the source's hashes
/// for that group are broken: then the difference is in hashes the writer had to compute again.
/// Returns those groups; an empty list means the discs are equal byte for byte.
pub fn compare_content(
    source: &Path,
    written: &Path,
    progress: &mut Progress<'_>,
) -> Result<Vec<RegeneratedGroup>> {
    compare_discs(image::open(source)?, image::open(written)?, progress)
}

/// [`compare_content`] for discs that are already open, such as a game on a WBFS partition.
pub fn compare_discs(
    mut a: DiscReader,
    mut b: DiscReader,
    progress: &mut Progress<'_>,
) -> Result<Vec<RegeneratedGroup>> {
    let shape = |d: &DiscReader| {
        d.partitions()
            .iter()
            .map(|p| {
                (p.index, p.start_sector, p.data_start_sector, p.data_end_sector, p.has_hashes)
            })
            .collect::<Vec<_>>()
    };
    if a.disc_size() != b.disc_size() || shape(&a) != shape(&b) {
        return Err(Error::VerifyFailed(
            "the written disc has another size or partition table".into(),
        ));
    }
    let hashed: Vec<(usize, u32, u32)> = a
        .partitions()
        .iter()
        .filter(|p| p.has_hashes)
        .map(|p| (p.index, p.data_start_sector, p.data_end_sector))
        .collect();

    // Byte for byte, sector by sector; note the hashed groups that differ.
    let size = a.disc_size();
    let mut differing = BTreeSet::new();
    let mut buf_a = vec![0u8; SECTOR_SIZE as usize];
    let mut buf_b = vec![0u8; SECTOR_SIZE as usize];
    let mut offset = 0u64;
    while offset < size {
        let n = (size - offset).min(SECTOR_SIZE) as usize;
        a.read_exact(&mut buf_a[..n])?;
        b.read_exact(&mut buf_b[..n])?;
        if buf_a[..n] != buf_b[..n] {
            let sector = (offset / SECTOR_SIZE) as u32;
            let Some(&(partition, start, _)) =
                hashed.iter().find(|&&(_, start, end)| (start..end).contains(&sector))
            else {
                return Err(Error::VerifyFailed(format!(
                    "disc data at offset {offset:#x}, outside the Wii partitions, differs"
                )));
            };
            differing
                .insert(RegeneratedGroup { partition, group: (sector - start) / GROUP_SECTORS });
        }
        offset += n as u64;
        if !progress(offset, size) {
            return Err(Error::Cancelled);
        }
    }

    // Each differing group: the same game data, and hashes that were already broken.
    for &(partition, start, end) in &hashed {
        let groups: Vec<u32> =
            differing.iter().filter(|g| g.partition == partition).map(|g| g.group).collect();
        if groups.is_empty() {
            continue;
        }
        let sectors = end - start;
        let plain = PartitionOptions { validate_hashes: false };
        let mut data_a = a.open_partition(partition, &plain)?;
        let mut data_b = b.open_partition(partition, &plain)?;
        let mut hashed_a =
            a.open_partition(partition, &PartitionOptions { validate_hashes: true })?;
        for group in groups {
            if read_group(&mut data_a, sectors, group)? != read_group(&mut data_b, sectors, group)?
            {
                return Err(Error::VerifyFailed(format!(
                    "game data differs in partition {partition}, sector group {group}"
                )));
            }
            if read_group(&mut hashed_a, sectors, group).is_ok() {
                return Err(Error::VerifyFailed(format!(
                    "the hashes of partition {partition}, sector group {group} are intact in the \
                     source but differ in the written image"
                )));
            }
        }
    }
    Ok(differing.into_iter().collect())
}

/// Reads the data of one hashed group from a partition reader.
fn read_group<R: Read + Seek + ?Sized>(
    reader: &mut R,
    sectors: u32,
    group: u32,
) -> io::Result<Vec<u8>> {
    let start = u64::from(group * GROUP_SECTORS) * SECTOR_DATA_SIZE;
    let end = u64::from(((group + 1) * GROUP_SECTORS).min(sectors)) * SECTOR_DATA_SIZE;
    reader.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; (end - start) as usize];
    reader.read_exact(&mut buf)?;
    Ok(buf)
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
    let wbfs_file = if meta.format == Format::Wbfs { Some(WbfsFile::open(path)?) } else { None };
    let missing_blocks = wbfs_file
        .as_ref()
        .map(|f| wbfs::missing_used_blocks(f, &wbfs::required_disc_ranges(disc.partitions())));
    let partitions = if options.skip_hash_trees {
        Vec::new()
    } else {
        check_hash_trees(&disc, wbfs_file.as_ref(), progress)?
    };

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
