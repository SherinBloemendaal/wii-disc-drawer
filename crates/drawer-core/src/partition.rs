//! A WBFS partition: a whole drive or partition formatted as WBFS, the way old USB loaders and
//! Wii Backup Manager store games, many games on one file system of its own.
//!
//! # Layout
//!
//! The partition is split into "hard disk" sectors (512 bytes by default) and blocks (2 MiB or
//! more, chosen so that the block count fits in 16 bits). Block 0 holds the tables:
//!
//! - Sector 0: the magic `WBFS`, the number of sectors (u32, big endian), log2 of the sector
//!   size, log2 of the block size, a version byte, a pad byte, and then the disc table: one byte
//!   per game slot, nonzero when the slot holds a game.
//! - From sector 1: one disc info per slot, each a whole number of sectors: the first 0x100
//!   bytes of the disc, then for every block of a dual-layer disc the partition block that holds
//!   it (u16, big endian), or 0 when the block is not stored.
//! - At the end of block 0: the free block table, a bitmap of big-endian u32 words in which bit
//!   `j` of word `i` is set when block `i * 32 + j + 1` is free.
//!
//! This is the same structure as a single-game `.wbfs` file, which is a partition with one slot
//! in use (see [`crate::wbfs`]).
//!
//! # Crash safety
//!
//! Adding writes the game's blocks into free blocks first and checks them, then its disc info,
//! then the free table, and only then marks the slot in use. Removing clears the slot first and
//! frees the blocks after. A crash at any point leaves at worst blocks that are marked used but
//! belong to no game, which [`Partition::repair`] gives back. A game's blocks are never marked
//! free while a slot points to them.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hasher},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use nod::{
    common::{Compression, Format},
    read::{DiscReader, DiscStream},
    write::{DiscWriter, DiscWriterWeight, FormatOptions, ProcessOptions, ScrubLevel},
};
use serde::Serialize;

use crate::{
    Error, Progress, Result,
    convert::{self, ConvertOptions, ConvertReport, Staging},
    device::{DeviceError, Disk, TargetKind, WriteAccess},
    image::{self, GameInfo, Platform},
    layout,
    redump::RedumpDb,
    region::{self, Region},
    verify::{self, VerifyOptions, VerifyReport},
    wbfs::{self, WbfsFile},
};

/// First four bytes of a WBFS partition.
pub const MAGIC: &[u8; 4] = b"WBFS";
/// Sector sizes a partition can be formatted with, as the common tools offer them.
pub const SECTOR_SIZES: [u64; 4] = [512, 1024, 2048, 4096];
/// Sector size the common tools use when nothing else is chosen.
pub const DEFAULT_SECTOR_SIZE: u64 = 512;

const HEAD_SIZE: usize = 12;
const DISC_HEADER_COPY_SIZE: usize = 0x100;
const WII_SECTOR_SHIFT: u8 = 15;
/// Sectors on a dual-layer Wii disc: the most a disc info covers.
const WII_SECTORS_PER_DISC: u64 = 143_432 * 2;
const VERSION: u8 = 1;
/// Smallest and largest block size the common tools choose: 2 MiB to 64 MiB.
const MIN_BLOCK_SHIFT: u8 = 21;
const MAX_BLOCK_SHIFT: u8 = 26;

/// Why a WBFS partition cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum PartitionError {
    /// The target cannot be opened or written.
    #[error(transparent)]
    Device(#[from] DeviceError),
    /// The target does not start with a WBFS header.
    #[error("{0} holds no WBFS partition")]
    NotWbfs(PathBuf),
    /// A header field is out of range.
    #[error("WBFS partition header is damaged: {0}")]
    BadHeader(String),
    /// The sector size is not one the format allows.
    #[error("sector size {0} is not one of 512, 1024, 2048 or 4096")]
    BadSectorSize(u64),
    /// The target is too small for a partition that holds a game.
    #[error("{0} bytes is too small for a WBFS partition")]
    TooSmall(u64),
    /// The target is too large for this sector size.
    #[error(
        "{0} bytes is too large for a WBFS partition with this sector size: choose a larger one"
    )]
    TooLarge(u64),
    /// No game with this ID is on the partition.
    #[error("{0} is not on the partition")]
    GameNotFound(String),
    /// The game is on the partition already.
    #[error("{id} is already on the partition")]
    AlreadyThere {
        /// Game ID.
        id: String,
    },
    /// Every game slot is in use.
    #[error("the partition holds the most games it can ({0})")]
    NoFreeSlot(usize),
    /// Not enough free blocks for the game. Nothing was changed.
    #[error("not enough free space on the partition, nothing was changed")]
    Full,
    /// The free block table disagrees with the games in a way that could make a write overwrite
    /// a game.
    #[error(
        "the partition has problems that make writing unsafe: run `drawer partition check` first"
    )]
    NeedsRepair,
    /// The partition was opened to read only.
    #[error("the partition was opened to read only")]
    ReadOnly,
    /// An image file to create exists already.
    #[error("{0} already exists")]
    Exists(PathBuf),
    /// Formatting an image file needs a size, and a device has its own.
    #[error("{0}")]
    Size(String),
}

/// Sizes of a WBFS partition, as its header gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Geometry {
    /// log2 of the sector size.
    pub sector_shift: u8,
    /// log2 of the block size.
    pub block_shift: u8,
    /// Number of sectors.
    pub sectors: u32,
}

impl Geometry {
    /// The geometry the common tools choose for a target of `len` bytes: the smallest block
    /// size from 2 MiB up that keeps the block count within 16 bits.
    pub fn for_size(len: u64, sector_size: u64) -> Result<Self, PartitionError> {
        if !SECTOR_SIZES.contains(&sector_size) {
            return Err(PartitionError::BadSectorSize(sector_size));
        }
        let sector_shift = sector_size.trailing_zeros() as u8;
        let sectors =
            u32::try_from(len >> sector_shift).map_err(|_| PartitionError::TooLarge(len))?;
        let wii_sectors = (u64::from(sectors) << sector_shift) >> WII_SECTOR_SHIFT;
        let block_shift = (MIN_BLOCK_SHIFT..=MAX_BLOCK_SHIFT)
            .find(|&s| wii_sectors < (1u64 << 16) << (s - WII_SECTOR_SHIFT))
            .ok_or(PartitionError::TooLarge(len))?;
        let geo = Self { sector_shift, block_shift, sectors };
        // Block 0 holds the tables; a game needs at least one block more.
        if geo.blocks() < 2 || geo.last_allocatable() < 1 {
            return Err(PartitionError::TooSmall(len));
        }
        Ok(geo)
    }

    /// Reads and checks the geometry from the first bytes of a partition.
    fn from_head(head: &[u8], target_len: u64) -> Result<Self, PartitionError> {
        let sectors = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
        let (sector_shift, block_shift) = (head[8], head[9]);
        let bad = |m: String| Err(PartitionError::BadHeader(m));
        if !(9..=12).contains(&sector_shift) {
            return bad(format!("sector size 2^{sector_shift}"));
        }
        if !(WII_SECTOR_SHIFT..=30).contains(&block_shift) || block_shift < sector_shift {
            return bad(format!("block size 2^{block_shift}"));
        }
        let geo = Self { sector_shift, block_shift, sectors };
        if geo.len() > target_len {
            return bad(format!("{} bytes, the target has only {target_len}", geo.len()));
        }
        if geo.blocks() < 2 || geo.blocks() > 1 << 16 {
            return bad(format!("{} blocks", geo.blocks()));
        }
        if geo.max_discs() == 0 {
            return bad("no room for a disc table".to_string());
        }
        Ok(geo)
    }

    /// Sector size in bytes.
    pub fn sector_size(&self) -> u64 {
        1 << self.sector_shift
    }

    /// Block size in bytes.
    pub fn block_size(&self) -> u64 {
        1 << self.block_shift
    }

    /// Size of the partition in bytes.
    pub fn len(&self) -> u64 {
        u64::from(self.sectors) << self.sector_shift
    }

    /// Whether the partition has no bytes.
    pub fn is_empty(&self) -> bool {
        self.sectors == 0
    }

    /// Number of blocks, block 0 with the tables included.
    pub fn blocks(&self) -> u64 {
        self.len() >> self.block_shift
    }

    /// Entries in each disc info's block map: the blocks of a dual-layer disc.
    pub fn blocks_per_disc(&self) -> usize {
        ((WII_SECTORS_PER_DISC << WII_SECTOR_SHIFT) >> self.block_shift) as usize
    }

    fn disc_info_size(&self) -> u64 {
        align_up((DISC_HEADER_COPY_SIZE + self.blocks_per_disc() * 2) as u64, self.sector_size())
    }

    fn disc_info_offset(&self, slot: usize) -> u64 {
        self.sector_size() + slot as u64 * self.disc_info_size()
    }

    /// Bytes of the free block table that hold bits.
    fn free_table_bytes(&self) -> u64 {
        self.blocks() / 8
    }

    /// Where the free block table starts: as many whole sectors before the end of block 0 as it
    /// needs.
    fn free_table_offset(&self) -> u64 {
        self.block_size() - align_up(self.free_table_bytes(), self.sector_size())
    }

    /// Most games the partition holds: as many disc infos as fit between the header sector and
    /// the free block table, and no more than the disc table has bytes.
    pub fn max_discs(&self) -> usize {
        let room = self.free_table_offset().saturating_sub(self.sector_size());
        let by_room = (room / self.disc_info_size()) as usize;
        by_room.min(self.sector_size() as usize - HEAD_SIZE)
    }

    /// Highest block a game can be given: the free block table has a bit for it, in whole
    /// 32-bit words as the common tools read it, and it lies inside the partition.
    pub fn last_allocatable(&self) -> u32 {
        let by_table = self.blocks() / 32 * 32;
        (self.blocks() - 1).min(by_table) as u32
    }
}

fn align_up(v: u64, to: u64) -> u64 {
    v.div_ceil(to) * to
}

/// The free block table, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FreeTable {
    raw: Vec<u8>,
}

impl FreeTable {
    fn position(block: u32) -> Option<(usize, u8)> {
        let i = block.checked_sub(1)? as usize;
        let (word, bit) = (i / 32, i % 32);
        Some((word * 4 + 3 - bit / 8, 1 << (bit % 8)))
    }

    fn is_free(&self, block: u32) -> bool {
        Self::position(block)
            .and_then(|(at, mask)| self.raw.get(at).map(|b| b & mask != 0))
            .unwrap_or(false)
    }

    fn set_free(&mut self, block: u32, free: bool) {
        if let Some((at, mask)) = Self::position(block)
            && let Some(b) = self.raw.get_mut(at)
        {
            if free {
                *b |= mask;
            } else {
                *b &= !mask;
            }
        }
    }

    /// Blocks past the allocatable range that the table marks free.
    fn stray_free(&self, last: u32) -> Vec<u32> {
        let bits = (self.raw.len() * 8) as u32;
        (last + 1..=bits).filter(|&b| self.is_free(b)).collect()
    }
}

/// A game on a WBFS partition.
#[derive(Debug, Clone, Serialize)]
pub struct PartitionGame {
    /// Slot in the disc table.
    pub slot: usize,
    /// Game ID from the disc header copy.
    pub id: String,
    /// Title from the disc header copy.
    pub title: String,
    /// Partition blocks the game uses.
    pub blocks_used: u32,
    /// Space the game takes on the partition.
    pub size: u64,
    /// For each disc block, the partition block that holds it, or 0.
    #[serde(skip)]
    pub block_map: Vec<u16>,
    #[serde(skip)]
    disc_header: Vec<u8>,
}

impl PartitionGame {
    fn new(slot: usize, disc_header: Vec<u8>, block_map: Vec<u16>, block_size: u64) -> Self {
        let text = |b: &[u8]| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            String::from_utf8_lossy(&b[..end]).trim().to_string()
        };
        let id = text(&disc_header[0..6]);
        let title = text(&disc_header[0x20..0x60]);
        let mut used: Vec<u16> = block_map.iter().copied().filter(|&b| b != 0).collect();
        used.sort_unstable();
        used.dedup();
        let blocks_used = used.len() as u32;
        Self {
            slot,
            id,
            title,
            blocks_used,
            size: u64::from(blocks_used) * block_size,
            block_map,
            disc_header,
        }
    }

    /// Whether the disc header copy is that of a Wii or GameCube disc.
    pub fn has_disc_header(&self) -> bool {
        let word = |at: usize| u32::from_be_bytes(self.disc_header[at..at + 4].try_into().unwrap());
        word(0x18) == 0x5D1C_9EA3 || word(0x1C) == 0xC233_9F3D
    }
}

/// How full a partition is.
#[derive(Debug, Clone, Serialize)]
pub struct Usage {
    /// Sizes from the header.
    pub geometry: Geometry,
    /// Block size in bytes.
    pub block_size: u64,
    /// Blocks games can use.
    pub usable_blocks: u32,
    /// Blocks the free block table marks free.
    pub free_blocks: u32,
    /// Bytes free.
    pub free_bytes: u64,
    /// Games on the partition.
    pub games: usize,
    /// Most games the partition can hold.
    pub max_games: usize,
}

/// An open WBFS partition.
#[derive(Debug)]
pub struct Partition {
    disk: Arc<Disk>,
    geo: Geometry,
    /// Sector 0: header and disc table.
    head: Vec<u8>,
    free: FreeTable,
    writable: bool,
}

/// Whether `path` starts with a WBFS header. Only reads.
pub fn probe(path: &Path) -> Result<bool> {
    let disk = Disk::open_read(path).map_err(PartitionError::from)?;
    if disk.len() < 4 {
        return Ok(false);
    }
    let mut magic = [0u8; 4];
    disk.read_at(&mut magic, 0)?;
    Ok(&magic == MAGIC)
}

impl Partition {
    /// Opens a partition to read.
    pub fn open(path: &Path) -> Result<Self> {
        let disk = Disk::open_read(path).map_err(PartitionError::from)?;
        Self::load(disk, false)
    }

    /// Opens a partition to write, after the checks of [`Disk::open_write`].
    pub fn open_write(path: &Path, access: &WriteAccess) -> Result<Self> {
        let disk = Disk::open_write(path, access).map_err(PartitionError::from)?;
        Self::load(disk, true)
    }

    fn load(disk: Disk, writable: bool) -> Result<Self> {
        if disk.len() < 512 {
            return Err(PartitionError::NotWbfs(disk.path().to_path_buf()).into());
        }
        let mut first = vec![0u8; HEAD_SIZE];
        disk.read_at(&mut first, 0)?;
        if &first[0..4] != MAGIC {
            return Err(PartitionError::NotWbfs(disk.path().to_path_buf()).into());
        }
        let geo = Geometry::from_head(&first, disk.len())?;
        let mut head = vec![0u8; geo.sector_size() as usize];
        disk.read_at(&mut head, 0)?;
        let mut raw = vec![0u8; align_up(geo.free_table_bytes(), geo.sector_size()) as usize];
        disk.read_at(&mut raw, geo.free_table_offset())?;
        Ok(Self { disk: Arc::new(disk), geo, head, free: FreeTable { raw }, writable })
    }

    /// Sizes from the header.
    pub fn geometry(&self) -> Geometry {
        self.geo
    }

    /// The target the partition is on.
    pub fn path(&self) -> &Path {
        self.disk.path()
    }

    /// Image file or device.
    pub fn target_kind(&self) -> TargetKind {
        self.disk.kind()
    }

    fn slot_value(&self, slot: usize) -> u8 {
        self.head[HEAD_SIZE + slot]
    }

    fn used_slots(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.geo.max_discs()).filter(|&s| self.slot_value(s) != 0)
    }

    fn read_slot(&self, slot: usize) -> io::Result<PartitionGame> {
        let mut info = vec![0u8; DISC_HEADER_COPY_SIZE + self.geo.blocks_per_disc() * 2];
        self.disk.read_at(&mut info, self.geo.disc_info_offset(slot))?;
        let map = info[DISC_HEADER_COPY_SIZE..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        info.truncate(DISC_HEADER_COPY_SIZE);
        Ok(PartitionGame::new(slot, info, map, self.geo.block_size()))
    }

    /// Every game on the partition, in slot order.
    pub fn games(&self) -> Result<Vec<PartitionGame>> {
        Ok(self.used_slots().map(|s| self.read_slot(s)).collect::<io::Result<_>>()?)
    }

    /// The game with this ID.
    pub fn game(&self, id: &str) -> Result<PartitionGame> {
        self.games()?
            .into_iter()
            .find(|g| g.id == id)
            .ok_or_else(|| PartitionError::GameNotFound(id.to_string()).into())
    }

    /// How full the partition is.
    pub fn usage(&self) -> Result<Usage> {
        let last = self.geo.last_allocatable();
        let free_blocks = (1..=last).filter(|&b| self.free.is_free(b)).count() as u32;
        Ok(Usage {
            geometry: self.geo,
            block_size: self.geo.block_size(),
            usable_blocks: last,
            free_blocks,
            free_bytes: u64::from(free_blocks) * self.geo.block_size(),
            games: self.used_slots().count(),
            max_games: self.geo.max_discs(),
        })
    }

    /// Opens a game as a disc image, read through nod like a single-game `.wbfs` file. Blocks
    /// the partition does not store read as zeroes.
    pub fn open_disc(&self, game: &PartitionGame) -> Result<DiscReader> {
        let stream = GameStream::new(self.disk.clone(), &self.geo, &self.head, game);
        DiscReader::new_stream(Box::new(stream), &image::read_options())
            .map_err(|e| Error::open(self.disk.path(), e))
    }

    /// What the disc of a game says about itself. The file size is the space the game takes on
    /// the partition.
    pub fn game_info(&self, game: &PartitionGame) -> Result<GameInfo> {
        let disc = self.open_disc(game)?;
        let mut info = image::info_of(&disc, self.disk.path())?;
        info.file_size = game.size;
        Ok(info)
    }

    /// Checks a game on the partition: the blocks a loader needs, the hash trees, digests and
    /// Redump, as [`verify::verify`] does for a file.
    pub fn verify_game(
        &self,
        game: &PartitionGame,
        options: &VerifyOptions,
        redump: Option<&RedumpDb>,
        progress: &mut Progress<'_>,
    ) -> Result<VerifyReport> {
        let disc = self.open_disc(game)?;
        let mut info = image::info_of(&disc, self.disk.path())?;
        info.file_size = game.size;
        let stored = self.wbfs_file(&game.block_map);
        let missing_blocks = Some(wbfs::missing_used_blocks(
            &stored,
            &wbfs::required_disc_ranges(disc.partitions()),
        ));
        // Like a .wbfs file, the partition leaves unused blocks out: only hash groups it fully
        // stores can be checked.
        let partitions = if options.skip_hash_trees {
            Vec::new()
        } else {
            verify::check_hash_trees(&disc, Some(&stored), progress)?
        };
        let digests = verify::digests(disc, options.md5, progress)?;
        let redump = match (redump, digests.sha1) {
            (Some(db), Some(sha1)) => db.find_sha1(&sha1).cloned(),
            _ => None,
        };
        Ok(VerifyReport {
            info,
            digests,
            stored: None,
            matches_stored: None,
            redump,
            partitions,
            missing_blocks,
        })
    }

    /// Disc blocks with game data that the block map does not store.
    fn missing_blocks(&self, disc: &DiscReader, block_map: &[u16]) -> Vec<u64> {
        let file = self.wbfs_file(block_map);
        wbfs::missing_used_blocks(&file, &wbfs::required_disc_ranges(disc.partitions()))
    }

    /// The block map of a game on the partition, in the form the WBFS file checks use.
    fn wbfs_file(&self, block_map: &[u16]) -> WbfsFile {
        WbfsFile {
            sector_size: self.geo.sector_size(),
            block_size: self.geo.block_size(),
            num_sectors: u64::from(self.geo.sectors),
            block_map: block_map.to_vec(),
        }
    }

    /// Copies a game off the partition into an image file of any format, checked as
    /// [`convert::convert`] checks its output. Fails without touching anything when `dest` or
    /// one of its parts exists.
    pub fn extract(
        &self,
        game: &PartitionGame,
        dest: &Path,
        options: &ConvertOptions,
        progress: &mut Progress<'_>,
    ) -> Result<ConvertReport> {
        let format_options = options.validate_for_write()?;
        let disc = self.open_disc(game)?;
        let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = dest.file_name().ok_or_else(|| Error::UnknownFormat(dest.to_path_buf()))?;
        let parts = match options.split {
            Some(size) => usize::try_from(disc.disc_size().div_ceil(size)).unwrap_or(1).max(1),
            None => 1,
        };
        let finals: Vec<PathBuf> =
            (0..parts).map(|i| convert::part_path(dest, options.format, i)).collect();
        if let Some(existing) = finals.iter().find(|p| p.exists()) {
            return Err(Error::Exists(existing.clone()));
        }
        let staging = Staging::new(parent, name)?;
        let staged_first = staging.dir.join(name);
        let w = convert::write_checked(
            &|| self.open_disc(game),
            &staged_first,
            options,
            &format_options,
            progress,
        )?;
        let targets: Vec<PathBuf> =
            (0..w.files.len()).map(|i| convert::part_path(dest, options.format, i)).collect();
        let files = convert::move_into_place(&w.files, &targets)?;
        staging.finish()?;
        Ok(ConvertReport {
            files,
            bytes_written: w.bytes_written,
            source: w.source,
            written: w.written,
            matched: w.matched,
        })
    }

    /// Adds a Wii game from an image file, after the same checks as adding to a drive: no
    /// GameCube games, the console's region, and not on the partition yet.
    pub fn add(
        &mut self,
        src: &Path,
        options: &AddOptions,
        progress: &mut Progress<'_>,
    ) -> Result<PartitionGame> {
        let disc = image::open(src)?;
        let info = image::info_of(&disc, src)?;
        check_add(&info, options)?;
        if !layout::is_valid_game_id(&info.id) {
            return Err(Error::NotADisc(src.to_path_buf()));
        }
        self.add_disc(disc, options.remove_update_partition, progress)
    }

    /// Adds a disc of any kind, without the policy checks of [`Partition::add`].
    ///
    /// nod decides which blocks to keep, as it does for a `.wbfs` file. Each block it keeps goes
    /// into a free partition block. When all are written they are read back and compared, the
    /// game is read through nod to check that every block with game data is stored, and only
    /// then the tables are written (see the module documentation for the order).
    pub fn add_disc(
        &mut self,
        disc: DiscReader,
        remove_update_partition: bool,
        progress: &mut Progress<'_>,
    ) -> Result<PartitionGame> {
        if !self.writable {
            return Err(PartitionError::ReadOnly.into());
        }
        let id = disc.header().game_id_str().to_string();
        if self.games()?.iter().any(|g| g.id == id) {
            return Err(PartitionError::AlreadyThere { id }.into());
        }
        if !self.check()?.is_safe_to_write() {
            return Err(PartitionError::NeedsRepair.into());
        }
        let slot = (0..self.geo.max_discs())
            .find(|&s| self.slot_value(s) == 0)
            .ok_or(PartitionError::NoFreeSlot(self.geo.max_discs()))?;

        let bs = self.geo.block_size();
        let last = self.geo.last_allocatable();
        let mut free = self.free.clone();
        let mut next = 1u32;
        // Partition block of each block nod writes, in the order it writes them, with a hash
        // of the data to compare after reading it back.
        let mut written: Vec<(u32, u64)> = Vec::new();
        let mut pending: Vec<u8> = Vec::with_capacity(bs as usize);
        let mut header_seen = false;
        let full = Cell::new(false);
        let stopped = Cell::new(false);
        let disk = self.disk.clone();

        let mut put_block = |data: &[u8], written: &mut Vec<(u32, u64)>| -> io::Result<()> {
            while next <= last && !free.is_free(next) {
                next += 1;
            }
            if next > last {
                full.set(true);
                return Err(io::Error::other("partition full"));
            }
            let block = next;
            free.set_free(block, false);
            disk.write_at(data, u64::from(block) * bs)?;
            written.push((block, hash(data)));
            Ok(())
        };

        let writer = DiscWriter::new(
            disc.clone(),
            &FormatOptions {
                format: Format::Wbfs,
                compression: Compression::None,
                block_size: bs as u32,
            },
        )?;
        let threads = match writer.weight() {
            DiscWriterWeight::Light => 0,
            DiscWriterWeight::Medium => cpus() / 2,
            DiscWriterWeight::Heavy => cpus(),
        };
        let result = writer.process(
            |data, done, total| {
                // The first piece is the header of a single-game file; the partition keeps its
                // own tables instead.
                if !header_seen {
                    header_seen = true;
                    return Ok(());
                }
                pending.extend_from_slice(data.as_ref());
                while pending.len() as u64 >= bs {
                    put_block(&pending[..bs as usize], &mut written)?;
                    pending.drain(..bs as usize);
                }
                if !progress(done, total) {
                    stopped.set(true);
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                }
                Ok(())
            },
            &ProcessOptions {
                processor_threads: threads,
                digest_crc32: false,
                digest_md5: false,
                digest_sha1: false,
                digest_xxh64: false,
                scrub: if remove_update_partition {
                    ScrubLevel::UpdatePartition
                } else {
                    ScrubLevel::None
                },
            },
        );
        let finalization = match result {
            Ok(f) => f,
            Err(_) if stopped.get() => return Err(Error::Cancelled),
            Err(_) if full.get() => return Err(PartitionError::Full.into()),
            Err(e) => return Err(e.into()),
        };
        if !pending.is_empty() {
            pending.resize(bs as usize, 0);
            if let Err(e) = put_block(&pending, &mut written) {
                return Err(if full.get() { PartitionError::Full.into() } else { e.into() });
            }
        }

        // The single-game header nod made: disc header copy and the map of disc blocks to the
        // blocks it wrote, numbered from 1 in the order they came.
        let header = finalization.header.as_ref();
        let map_at = 512 + DISC_HEADER_COPY_SIZE;
        let map_len = self.geo.blocks_per_disc() * 2;
        if header.len() < map_at + map_len {
            return Err(Error::VerifyFailed("nod gave no WBFS header".to_string()));
        }
        let disc_header = header[512..map_at].to_vec();
        let mut block_map = Vec::with_capacity(self.geo.blocks_per_disc());
        for c in header[map_at..map_at + map_len].chunks_exact(2) {
            let file_block = u16::from_be_bytes([c[0], c[1]]) as usize;
            let block = match file_block {
                0 => 0,
                n => match written.get(n - 1) {
                    Some(&(b, _)) => b as u16,
                    None => {
                        return Err(Error::VerifyFailed(format!(
                            "nod's block map names block {n}, it wrote {}",
                            written.len()
                        )));
                    }
                },
            };
            block_map.push(block);
        }

        // Read every written block back.
        self.disk.sync()?;
        let total = written.len() as u64 * bs;
        let mut buf = vec![0u8; bs as usize];
        for (i, &(block, h)) in written.iter().enumerate() {
            self.disk.read_at(&mut buf, u64::from(block) * bs)?;
            if hash(&buf) != h {
                return Err(Error::VerifyFailed(format!("block {block} reads back differently")));
            }
            if !progress((i as u64 + 1) * bs, total) {
                return Err(Error::Cancelled);
            }
        }
        let game = PartitionGame::new(slot, disc_header, block_map, bs);
        let readback = self.open_disc(&game)?;
        let missing = self.missing_blocks(&readback, &game.block_map);
        if !missing.is_empty() {
            return Err(Error::VerifyFailed(format!(
                "{} blocks with game data are not stored",
                missing.len()
            )));
        }

        // Tables last: disc info, free table, then the slot.
        let mut info = game.disc_header.clone();
        for b in &game.block_map {
            info.extend_from_slice(&b.to_be_bytes());
        }
        info.resize(self.geo.disc_info_size() as usize, 0);
        self.disk.write_at(&info, self.geo.disc_info_offset(slot))?;
        self.disk.sync()?;
        let mut new_free = self.free.clone();
        for &(block, _) in &written {
            new_free.set_free(block, false);
        }
        self.write_free(new_free)?;
        let mut head = self.head.clone();
        head[HEAD_SIZE + slot] = 1;
        self.write_head(head)?;
        Ok(game)
    }

    /// Removes a game. The slot is cleared first, then its blocks are freed, except blocks
    /// another game also points to.
    pub fn remove(&mut self, id: &str) -> Result<Removed> {
        if !self.writable {
            return Err(PartitionError::ReadOnly.into());
        }
        let games = self.games()?;
        let game = games
            .iter()
            .find(|g| g.id == id)
            .cloned()
            .ok_or_else(|| PartitionError::GameNotFound(id.to_string()))?;
        let last = self.geo.last_allocatable();
        let others: BTreeSet<u16> = games
            .iter()
            .filter(|g| g.slot != game.slot)
            .flat_map(|g| g.block_map.iter().copied())
            .collect();
        let mut to_free: Vec<u32> = game
            .block_map
            .iter()
            .filter(|&&b| b != 0 && u32::from(b) <= last && !others.contains(&b))
            .map(|&b| u32::from(b))
            .collect();
        to_free.sort_unstable();
        to_free.dedup();

        let mut head = self.head.clone();
        head[HEAD_SIZE + game.slot] = 0;
        self.write_head(head)?;
        let mut free = self.free.clone();
        for &b in &to_free {
            free.set_free(b, true);
        }
        self.write_free(free)?;
        Ok(Removed { freed_blocks: to_free.len() as u32, game })
    }

    fn write_head(&mut self, head: Vec<u8>) -> Result<()> {
        self.disk.write_at(&head, 0)?;
        self.disk.sync()?;
        self.head = head;
        Ok(())
    }

    fn write_free(&mut self, free: FreeTable) -> Result<()> {
        self.disk.write_at(&free.raw, self.geo.free_table_offset())?;
        self.disk.sync()?;
        self.free = free;
        Ok(())
    }

    /// Looks for inconsistencies between the disc table, the games' block maps and the free
    /// block table. Only reads.
    pub fn check(&self) -> Result<CheckReport> {
        let last = self.geo.last_allocatable();
        let blocks = self.geo.blocks();
        let games = self.games()?;
        let mut issues = Vec::new();
        let mut owners: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        let mut ids: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for s in self.used_slots() {
            let v = self.slot_value(s);
            if v != 1 {
                issues.push(Issue::OddSlotValue { slot: s, value: v });
            }
        }
        for g in &games {
            ids.entry(g.id.as_str()).or_default().push(g.slot);
            if !g.has_disc_header() || !layout::is_valid_game_id(&g.id) {
                issues.push(Issue::BrokenDiscHeader { slot: g.slot, id: g.id.clone() });
            }
            let mut seen = BTreeSet::new();
            for &b in g.block_map.iter().filter(|&&b| b != 0) {
                if u64::from(b) >= blocks {
                    issues.push(Issue::BlockOutOfRange {
                        slot: g.slot,
                        id: g.id.clone(),
                        block: u32::from(b),
                    });
                } else if seen.insert(b) {
                    owners.entry(u32::from(b)).or_default().push(g.slot);
                }
            }
        }
        for (id, slots) in ids {
            if slots.len() > 1 {
                issues.push(Issue::DuplicateId { id: id.to_string(), slots });
            }
        }
        for (&block, slots) in &owners {
            if slots.len() > 1 {
                issues.push(Issue::SharedBlock { block, slots: slots.clone() });
            }
            if self.free.is_free(block) {
                issues.push(Issue::FreeButUsed { block, slot: slots[0] });
            }
        }
        for block in 1..=last {
            if !self.free.is_free(block) && !owners.contains_key(&block) {
                issues.push(Issue::UsedButUnowned { block });
            }
        }
        for block in self.free.stray_free(last) {
            issues.push(Issue::FreeOutOfRange { block });
        }
        Ok(CheckReport { games: games.len(), issues })
    }

    /// Rebuilds the free block table from the games' block maps: every block a game points to
    /// is marked used, every other block free, and bits past the end cleared. With `dry_run`
    /// only reports what would change. Other problems, such as two games sharing a block, are
    /// reported but cannot be fixed in the free table.
    pub fn repair(&mut self, dry_run: bool) -> Result<RepairReport> {
        let before = self.check()?;
        let last = self.geo.last_allocatable();
        let blocks = self.geo.blocks();
        let mut owned = BTreeSet::<u16>::new();
        for g in self.games()? {
            owned.extend(g.block_map.iter().filter(|&&b| b != 0 && u64::from(b) < blocks));
        }
        let mut fixed = FreeTable { raw: vec![0u8; self.free.raw.len()] };
        for block in 1..=last {
            fixed.set_free(block, !owned.contains(&(block as u16)));
        }
        let bits = (self.free.raw.len() * 8) as u32;
        let mut marked_used = Vec::new();
        let mut marked_free = Vec::new();
        for block in 1..=bits {
            match (self.free.is_free(block), fixed.is_free(block)) {
                (true, false) => marked_used.push(block),
                (false, true) => marked_free.push(block),
                _ => {}
            }
        }
        let unfixable: Vec<Issue> =
            before.issues.iter().filter(|i| !i.fixed_by_repair()).cloned().collect();
        let changed = !marked_used.is_empty() || !marked_free.is_empty();
        let written = changed && !dry_run;
        if written {
            if !self.writable {
                return Err(PartitionError::ReadOnly.into());
            }
            self.write_free(fixed)?;
        }
        Ok(RepairReport { before, marked_used, marked_free, unfixable, written })
    }
}

/// A game that was removed.
#[derive(Debug, Clone, Serialize)]
pub struct Removed {
    /// The game.
    pub game: PartitionGame,
    /// Blocks given back.
    pub freed_blocks: u32,
}

/// Something wrong on a partition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Issue {
    /// A disc table entry is nonzero but not 1. It is treated as a game.
    OddSlotValue {
        /// Slot.
        slot: usize,
        /// Value in the disc table.
        value: u8,
    },
    /// A game's disc header copy is not that of a Wii or GameCube disc.
    BrokenDiscHeader {
        /// Slot.
        slot: usize,
        /// What the header gives as ID.
        id: String,
    },
    /// A game's block map points past the end of the partition.
    BlockOutOfRange {
        /// Slot.
        slot: usize,
        /// Game ID.
        id: String,
        /// The block.
        block: u32,
    },
    /// Two games point to the same block. One of them is damaged.
    SharedBlock {
        /// The block.
        block: u32,
        /// The slots that point to it.
        slots: Vec<usize>,
    },
    /// The same game ID is in two slots.
    DuplicateId {
        /// Game ID.
        id: String,
        /// Its slots.
        slots: Vec<usize>,
    },
    /// A block a game uses is marked free: the next write could overwrite the game.
    FreeButUsed {
        /// The block.
        block: u32,
        /// The (first) slot that uses it.
        slot: usize,
    },
    /// A block is marked used but no game uses it: lost space.
    UsedButUnowned {
        /// The block.
        block: u32,
    },
    /// The free block table marks a block free that lies past the usable blocks.
    FreeOutOfRange {
        /// The block.
        block: u32,
    },
}

impl Issue {
    /// Whether rebuilding the free block table fixes this.
    pub fn fixed_by_repair(&self) -> bool {
        matches!(
            self,
            Issue::FreeButUsed { .. } | Issue::UsedButUnowned { .. } | Issue::FreeOutOfRange { .. }
        )
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Issue::OddSlotValue { slot, value } => {
                write!(f, "slot {slot} has the unusual value {value} in the disc table")
            }
            Issue::BrokenDiscHeader { slot, id } => {
                write!(f, "slot {slot} ({id:?}) has a broken disc header")
            }
            Issue::BlockOutOfRange { slot, id, block } => {
                write!(f, "{id} (slot {slot}) points to block {block}, past the end")
            }
            Issue::SharedBlock { block, slots } => {
                write!(f, "block {block} is used by the games in slots {slots:?}")
            }
            Issue::DuplicateId { id, slots } => write!(f, "{id} is in slots {slots:?}"),
            Issue::FreeButUsed { block, slot } => {
                write!(f, "block {block} is marked free but used by slot {slot}")
            }
            Issue::UsedButUnowned { block } => {
                write!(f, "block {block} is marked used but no game uses it")
            }
            Issue::FreeOutOfRange { block } => {
                write!(f, "block {block} is past the usable blocks but marked free")
            }
        }
    }
}

/// Result of [`Partition::check`].
#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    /// Games on the partition.
    pub games: usize,
    /// What is wrong.
    pub issues: Vec<Issue>,
}

impl CheckReport {
    /// Whether nothing is wrong.
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty()
    }

    /// Whether adding a game cannot overwrite another: no used block is marked free and no
    /// block is shared.
    pub fn is_safe_to_write(&self) -> bool {
        !self.issues.iter().any(|i| {
            matches!(
                i,
                Issue::FreeButUsed { .. }
                    | Issue::SharedBlock { .. }
                    | Issue::FreeOutOfRange { .. }
            )
        })
    }
}

/// Result of [`Partition::repair`].
#[derive(Debug, Clone, Serialize)]
pub struct RepairReport {
    /// The check before the repair.
    pub before: CheckReport,
    /// Blocks that were (or would be) marked used.
    pub marked_used: Vec<u32>,
    /// Blocks that were (or would be) marked free.
    pub marked_free: Vec<u32>,
    /// Problems the repair cannot fix.
    pub unfixable: Vec<Issue>,
    /// Whether the free block table was written.
    pub written: bool,
}

/// How to add a game.
#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    /// Region of the Wii. `None` skips the region check.
    pub console: Option<Region>,
    /// Add the game even when its region differs from the console's.
    pub allow_other_region: bool,
    /// Leave out the update partition. Off by default.
    pub remove_update_partition: bool,
}

/// The checks before adding a game, without writing anything.
pub fn check_add(info: &GameInfo, options: &AddOptions) -> Result<()> {
    if info.platform == Platform::GameCube {
        return Err(Error::GameCubeNotSupported(info.title.clone()));
    }
    if let Some(console) = options.console
        && !options.allow_other_region
        && !region::plays_on(console, info.region)
    {
        return Err(Error::RegionMismatch {
            title: info.title.clone(),
            id: info.id.clone(),
            game: info.region.unwrap_or(console),
            console,
        });
    }
    Ok(())
}

/// Formats a target as an empty WBFS partition and opens it to write.
///
/// An image file is created with `size` bytes and must not exist. A device keeps its own size
/// (pass no `size`) and goes through the checks of [`Disk::open_write`]. Block 0 is cleared,
/// the free block table written with every block free, and the header written last, so an
/// interrupted format leaves no partition that looks valid.
pub fn format(
    path: &Path,
    size: Option<u64>,
    sector_size: u64,
    access: &WriteAccess,
) -> Result<Partition> {
    if !SECTOR_SIZES.contains(&sector_size) {
        return Err(PartitionError::BadSectorSize(sector_size).into());
    }
    let disk = match (path.exists(), size) {
        (false, Some(len)) => {
            Geometry::for_size(len, sector_size)?;
            Disk::create_image(path, len).map_err(PartitionError::from)?
        }
        (false, None) => {
            return Err(PartitionError::Size(format!(
                "{} does not exist: give a size to create an image file",
                path.display()
            ))
            .into());
        }
        (true, size) => {
            let disk = Disk::open_write(path, access).map_err(PartitionError::from)?;
            match (disk.kind(), size) {
                (TargetKind::Image, _) => return Err(PartitionError::Exists(path.into()).into()),
                (TargetKind::Device, Some(_)) => {
                    return Err(PartitionError::Size(
                        "a device keeps its own size: leave out the size".to_string(),
                    )
                    .into());
                }
                (TargetKind::Device, None) => disk,
            }
        }
    };
    let geo = Geometry::for_size(disk.len(), sector_size)?;
    let bs = geo.block_size() as usize;
    disk.write_at(&vec![0u8; bs], 0)?;
    let mut free =
        FreeTable { raw: vec![0u8; align_up(geo.free_table_bytes(), geo.sector_size()) as usize] };
    for block in 1..=geo.last_allocatable() {
        free.set_free(block, true);
    }
    disk.write_at(&free.raw, geo.free_table_offset())?;
    disk.sync()?;
    let mut head = vec![0u8; geo.sector_size() as usize];
    head[0..4].copy_from_slice(MAGIC);
    head[4..8].copy_from_slice(&geo.sectors.to_be_bytes());
    head[8] = geo.sector_shift;
    head[9] = geo.block_shift;
    head[10] = VERSION;
    disk.write_at(&head, 0)?;
    disk.sync()?;
    Partition::load(disk, true)
}

/// Presents one game of a partition to nod as a single-game `.wbfs` file: block 0 is replaced by
/// a header with only this game in slot 0, every other read goes to the partition. A game never
/// lives in block 0, so the two never meet.
#[derive(Clone)]
struct GameStream {
    disk: Arc<Disk>,
    block0: Arc<[u8]>,
    len: u64,
}

impl GameStream {
    fn new(disk: Arc<Disk>, geo: &Geometry, head: &[u8], game: &PartitionGame) -> Self {
        let mut block0 = vec![0u8; geo.block_size() as usize];
        block0[..HEAD_SIZE].copy_from_slice(&head[..HEAD_SIZE]);
        block0[HEAD_SIZE] = 1;
        let mut at = geo.sector_size() as usize;
        block0[at..at + DISC_HEADER_COPY_SIZE].copy_from_slice(&game.disc_header);
        at += DISC_HEADER_COPY_SIZE;
        for b in &game.block_map {
            block0[at..at + 2].copy_from_slice(&b.to_be_bytes());
            at += 2;
        }
        Self { disk, block0: block0.into(), len: geo.len() }
    }
}

impl DiscStream for GameStream {
    fn read_exact_at(&mut self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let split = self.block0.len() as u64;
        let mut done = 0usize;
        if offset < split {
            let n = ((split - offset) as usize).min(buf.len());
            buf[..n].copy_from_slice(&self.block0[offset as usize..offset as usize + n]);
            done = n;
        }
        if done < buf.len() {
            self.disk.read_at(&mut buf[done..], offset + done as u64)?;
        }
        Ok(())
    }

    fn stream_len(&mut self) -> io::Result<u64> {
        Ok(self.len)
    }
}

fn hash(data: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(data);
    h.finish()
}

fn cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_follows_the_common_tools() {
        let g = Geometry::for_size(64 << 20, 512).unwrap();
        assert_eq!((g.sector_shift, g.block_shift, g.sectors), (9, 21, 131_072));
        assert_eq!(g.blocks(), 32);
        assert_eq!(g.last_allocatable(), 31);
        assert_eq!(g.blocks_per_disc(), 4482);
        assert_eq!(g.disc_info_size(), 9728);
        assert_eq!(g.free_table_offset(), (2 << 20) - 512);
        assert_eq!(g.max_discs(), ((2 << 20) - 1024) / 9728);

        // 128 GiB still has 2 MiB blocks; just above it needs 4 MiB.
        assert_eq!(Geometry::for_size((128 << 30) - 1, 512).unwrap().block_shift, 21);
        assert_eq!(Geometry::for_size(128 << 30, 512).unwrap().block_shift, 22);
        // A 1 TB drive: 16 MiB blocks, 500 slots at most with 512-byte sectors.
        let tb = Geometry::for_size(1_000_000_000_000, 512).unwrap();
        assert_eq!(tb.block_shift, 24);
        assert!(tb.blocks() < 1 << 16);
        assert_eq!(tb.max_discs(), 500);

        assert!(matches!(Geometry::for_size(2 << 20, 512), Err(PartitionError::TooSmall(_))));
        assert!(matches!(
            Geometry::for_size(64 << 20, 1000),
            Err(PartitionError::BadSectorSize(_))
        ));
        // Over 2 TiB of 512-byte sectors no longer fits in 32 bits; 4096 does.
        assert!(matches!(Geometry::for_size(3 << 40, 512), Err(PartitionError::TooLarge(_))));
        assert!(Geometry::for_size(3 << 40, 4096).is_ok());
    }

    #[test]
    fn free_table_bits() {
        let mut t = FreeTable { raw: vec![0u8; 8] };
        t.set_free(1, true);
        assert_eq!(t.raw, [0, 0, 0, 1, 0, 0, 0, 0]);
        t.set_free(9, true);
        assert_eq!(t.raw[2], 1);
        t.set_free(33, true);
        assert_eq!(t.raw[7], 1);
        assert!(t.is_free(33) && t.is_free(9) && !t.is_free(2) && !t.is_free(0));
        assert!(!t.is_free(1000));
        t.set_free(9, false);
        assert!(!t.is_free(9));
        assert_eq!(t.stray_free(32), vec![33]);
    }
}
