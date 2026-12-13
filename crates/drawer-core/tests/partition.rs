//! A WBFS partition in an image file: format, add, read, remove, and repair after tables were
//! damaged on purpose. Everything happens in a temporary folder.

mod common;

use std::{
    fs,
    io::Read,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

use common::{DISC_SIZE, gamecube_disc, keep_going};
use drawer_core::{
    Error,
    convert::{ConvertOptions, OutputFormat},
    device::WriteAccess,
    image,
    partition::{self, AddOptions, Issue, Partition, PartitionError},
    verify::VerifyOptions,
};

const MIB: u64 = 1 << 20;
/// A 64 MiB partition with 512-byte sectors: 2 MiB blocks, 31 usable.
const PART_SIZE: u64 = 64 * MIB;
const SECTOR: u64 = 512;
const DISC_INFO_SIZE: u64 = 9728;
const FREE_TABLE_AT: u64 = 2 * MIB - 512;

/// A test disc with its own ID. With `two_blocks` the second 2 MiB block holds data too.
fn disc(dir: &Path, id: &str, seed: u32, two_blocks: bool) -> PathBuf {
    let mut d = gamecube_disc(seed);
    d[0..6].copy_from_slice(id.as_bytes());
    if two_blocks {
        let mut x = seed | 1;
        for b in &mut d[0x200000..0x210000] {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *b = (x >> 16) as u8;
        }
    }
    let path = dir.join(format!("{id}.iso"));
    fs::write(&path, d).unwrap();
    path
}

fn new_partition(dir: &Path) -> (PathBuf, Partition) {
    let path = dir.join("part.img");
    let p = partition::format(&path, Some(PART_SIZE), SECTOR, &WriteAccess::default()).unwrap();
    (path, p)
}

fn add(p: &mut Partition, iso: &Path) -> partition::PartitionGame {
    p.add_disc(image::open(iso).unwrap(), false, &mut keep_going).unwrap()
}

fn ids(p: &Partition) -> Vec<String> {
    p.games().unwrap().into_iter().map(|g| g.id).collect()
}

fn free_blocks(p: &Partition) -> u32 {
    p.usage().unwrap().free_blocks
}

fn block0(path: &Path) -> Vec<u8> {
    let mut b = vec![0u8; 2 * MIB as usize];
    fs::File::open(path).unwrap().read_exact_at(&mut b, 0).unwrap();
    b
}

fn poke(path: &Path, offset: u64, bytes: &[u8]) {
    fs::OpenOptions::new().write(true).open(path).unwrap().write_all_at(bytes, offset).unwrap();
}

fn slot_info(slot: u64) -> u64 {
    SECTOR + slot * DISC_INFO_SIZE
}

/// Offset in the free table of the byte that holds `block`, and its bit.
fn free_bit(block: u64) -> (u64, u8) {
    let i = block - 1;
    (FREE_TABLE_AT + (i / 32) * 4 + 3 - (i % 32) / 8, 1 << (i % 8))
}

fn set_free_bit(path: &Path, block: u64, free: bool) {
    let (at, mask) = free_bit(block);
    let mut b = [0u8];
    fs::File::open(path).unwrap().read_exact_at(&mut b, at).unwrap();
    b[0] = if free { b[0] | mask } else { b[0] & !mask };
    poke(path, at, &b);
}

#[test]
fn format_add_read_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    assert!(partition::probe(&path).unwrap());
    let usage = p.usage().unwrap();
    assert_eq!((usage.usable_blocks, usage.free_blocks, usage.games), (31, 31, 0));
    assert_eq!(usage.block_size, 2 * MIB);
    assert!(p.check().unwrap().is_ok());

    let a = disc(dir.path(), "GAAP01", 1, false);
    let b = disc(dir.path(), "GBBP01", 2, true);
    let c = disc(dir.path(), "GCCP01", 3, false);
    let ga = add(&mut p, &a);
    assert_eq!((ga.slot, ga.blocks_used), (0, 1));
    let gb = add(&mut p, &b);
    assert_eq!((gb.slot, gb.blocks_used), (1, 2));
    add(&mut p, &c);
    assert_eq!(ids(&p), ["GAAP01", "GBBP01", "GCCP01"]);
    assert_eq!(free_blocks(&p), 31 - 4);
    assert!(p.check().unwrap().is_ok());

    // Opened again from the file, the games read back as the original discs.
    let p2 = Partition::open(&path).unwrap();
    for (id, iso) in [("GAAP01", &a), ("GBBP01", &b), ("GCCP01", &c)] {
        let game = p2.game(id).unwrap();
        let info = p2.game_info(&game).unwrap();
        assert_eq!(info.id, id);
        assert_eq!(info.title, common::TITLE);
        assert_eq!(info.file_size, game.size);
        // Read through nod, the disc is the original one. nod gives a GameCube disc in a WBFS
        // the full size of a GameCube disc, so the rest reads as zeroes.
        let mut reader = p2.open_disc(&game).unwrap();
        let mut back = vec![0u8; DISC_SIZE + MIB as usize];
        reader.read_exact(&mut back).unwrap();
        let original = fs::read(iso).unwrap();
        assert!(back[..DISC_SIZE] == original[..], "{id} differs");
        assert!(back[DISC_SIZE..].iter().all(|&b| b == 0));
    }
    drop(p2);

    // Removing frees its blocks; the next game reuses them.
    let removed = p.remove("GAAP01").unwrap();
    assert_eq!(removed.freed_blocks, 1);
    assert_eq!(ids(&p), ["GBBP01", "GCCP01"]);
    assert_eq!(free_blocks(&p), 31 - 3);
    assert!(p.check().unwrap().is_ok());
    let d = disc(dir.path(), "GDDP01", 4, true);
    let gd = add(&mut p, &d);
    assert_eq!(gd.slot, 0, "the free slot is reused");
    assert!(gd.block_map.contains(&1), "the freed block is reused");
    assert!(p.check().unwrap().is_ok());
    assert!(matches!(p.remove("GAAP01"), Err(Error::Partition(PartitionError::GameNotFound(_)))));
}

/// A GameCube disc in WBFS reads as a full-size GameCube disc (1.4 GB), so this reads a lot in
/// a debug build; it runs on its own.
#[test]
fn verify_and_extract_a_game() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut p) = new_partition(dir.path());
    add(&mut p, &disc(dir.path(), "GAAP01", 1, false));
    let b = disc(dir.path(), "GBBP01", 2, true);
    add(&mut p, &b);
    let p2 = &p;
    let game = p2.game("GBBP01").unwrap();
    let options = VerifyOptions { skip_hash_trees: true, ..VerifyOptions::default() };
    let check = p2.verify_game(&game, &options, None, &mut keep_going).unwrap();
    assert!(check.is_ok(), "{check:?}");
    assert_eq!(check.missing_blocks, Some(vec![]));
    assert_eq!(check.info.id, "GBBP01");

    // Extracting checks what it wrote and never overwrites.
    let game = p2.game("GBBP01").unwrap();
    let out = dir.path().join("GBBP01-out.wbfs");
    let report =
        p2.extract(&game, &out, &ConvertOptions::new(OutputFormat::Wbfs), &mut keep_going).unwrap();
    assert_eq!(report.written.sha1, report.source.sha1);
    assert_eq!(image::inspect(&out).unwrap().id, "GBBP01");
    assert!(matches!(
        p2.extract(&game, &out, &ConvertOptions::new(OutputFormat::Wbfs), &mut keep_going),
        Err(Error::Exists(_))
    ));
}

#[test]
fn larger_sector_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("part4k.img");
    let mut p = partition::format(&path, Some(PART_SIZE), 4096, &WriteAccess::default()).unwrap();
    assert_eq!(p.geometry().sector_size(), 4096);
    let a = disc(dir.path(), "GAAP01", 1, true);
    add(&mut p, &a);
    let p = Partition::open(&path).unwrap();
    assert_eq!(ids(&p), ["GAAP01"]);
    assert!(p.check().unwrap().is_ok());
}

#[test]
fn refuses_what_it_should() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    let a = disc(dir.path(), "GAAP01", 1, false);
    add(&mut p, &a);

    // The same game twice.
    assert!(matches!(
        p.add_disc(image::open(&a).unwrap(), false, &mut keep_going),
        Err(Error::Partition(PartitionError::AlreadyThere { .. }))
    ));
    // GameCube games through the checked path.
    let b = disc(dir.path(), "GBBP01", 2, false);
    assert!(matches!(
        p.add(&b, &AddOptions::default(), &mut keep_going),
        Err(Error::GameCubeNotSupported(_))
    ));
    // Read only.
    let mut ro = Partition::open(&path).unwrap();
    assert!(matches!(
        ro.add_disc(image::open(&b).unwrap(), false, &mut keep_going),
        Err(Error::Partition(PartitionError::ReadOnly))
    ));
    assert!(matches!(ro.remove("GAAP01"), Err(Error::Partition(PartitionError::ReadOnly))));

    // Formatting never overwrites a file, and a new one needs a size.
    let access = WriteAccess::default();
    assert!(matches!(
        partition::format(&path, Some(PART_SIZE), SECTOR, &access),
        Err(Error::Partition(PartitionError::Exists(_)))
    ));
    assert!(matches!(
        partition::format(&dir.path().join("new.img"), None, SECTOR, &access),
        Err(Error::Partition(PartitionError::Size(_)))
    ));
    assert!(matches!(
        partition::format(&dir.path().join("tiny.img"), Some(8 * MIB), SECTOR, &access),
        Err(Error::Partition(PartitionError::TooSmall(_)))
    ));
    assert!(!dir.path().join("tiny.img").exists());

    // Something that is no partition.
    assert!(!partition::probe(&a).unwrap());
    assert!(matches!(Partition::open(&a), Err(Error::Partition(PartitionError::NotWbfs(_)))));
}

#[test]
fn full_partition_and_stopping_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    // 15 games of two blocks fill 30 of the 31 blocks.
    for i in 0..15 {
        let iso = disc(dir.path(), &format!("G{i:02}P01"), i, true);
        add(&mut p, &iso);
    }
    assert_eq!(free_blocks(&p), 1);
    let before = block0(&path);
    let big = disc(dir.path(), "GZZP01", 99, true);
    assert!(matches!(
        p.add_disc(image::open(&big).unwrap(), false, &mut keep_going),
        Err(Error::Partition(PartitionError::Full))
    ));
    assert!(block0(&path) == before, "a failed add changed the tables");
    assert_eq!(ids(&Partition::open(&path).unwrap()).len(), 15);

    // Stopping halfway changes nothing either.
    p.remove("G00P01").unwrap();
    let before = block0(&path);
    let mut stop = |_: u64, _: u64| false;
    assert!(matches!(
        p.add_disc(image::open(&big).unwrap(), false, &mut stop),
        Err(Error::Cancelled)
    ));
    assert!(block0(&path) == before, "a stopped add changed the tables");
    assert!(Partition::open(&path).unwrap().check().unwrap().is_ok());
}

#[test]
fn check_and_repair_the_free_table() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    let a = disc(dir.path(), "GAAP01", 1, true);
    let b = disc(dir.path(), "GBBP01", 2, false);
    let ga = add(&mut p, &a);
    add(&mut p, &b);
    drop(p);
    let used = u64::from(ga.block_map[0]);

    // A used block marked free, a free block marked used, and a stray bit past the end.
    set_free_bit(&path, used, true);
    set_free_bit(&path, 20, false);
    poke(&path, FREE_TABLE_AT + 4, &[0, 0, 0, 1]);
    let mut p = Partition::open(&path).unwrap();
    let report = p.check().unwrap();
    assert!(report.issues.contains(&Issue::FreeButUsed { block: used as u32, slot: 0 }));
    assert!(report.issues.contains(&Issue::UsedButUnowned { block: 20 }));
    assert!(report.issues.contains(&Issue::FreeOutOfRange { block: 33 }));
    assert!(!report.is_safe_to_write());

    // Adding refuses while a game's block is marked free.
    let mut w = Partition::open_write(&path, &WriteAccess::default()).unwrap();
    let c = disc(dir.path(), "GCCP01", 3, false);
    assert!(matches!(
        w.add_disc(image::open(&c).unwrap(), false, &mut keep_going),
        Err(Error::Partition(PartitionError::NeedsRepair))
    ));

    // A dry run reports and writes nothing.
    let before = fs::read(&path).unwrap();
    let dry = p.repair(true).unwrap();
    assert!(!dry.written);
    assert_eq!(dry.marked_used, vec![used as u32, 33]);
    assert_eq!(dry.marked_free, vec![20]);
    assert!(dry.unfixable.is_empty());
    assert!(fs::read(&path).unwrap() == before, "a dry run wrote");
    // A real repair needs a partition opened to write.
    assert!(matches!(p.repair(false), Err(Error::Partition(PartitionError::ReadOnly))));

    let fixed = w.repair(false).unwrap();
    assert!(fixed.written);
    assert!(w.check().unwrap().is_ok(), "{:?}", w.check().unwrap());
    assert!(Partition::open(&path).unwrap().check().unwrap().is_ok());
    add(&mut w, &c);
    assert!(w.check().unwrap().is_ok());
    // Nothing left to do.
    assert!(!w.repair(false).unwrap().written);
}

#[test]
fn interrupted_add_and_remove_leave_only_lost_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    let a = disc(dir.path(), "GAAP01", 1, true);
    let b = disc(dir.path(), "GBBP01", 2, false);
    add(&mut p, &a);
    add(&mut p, &b);
    drop(p);

    // A crash after the free table but before the slot: the slot is still empty.
    poke(&path, 12 + 1, &[0]);
    // A crash during a remove after the slot was cleared: same picture.
    let mut w = Partition::open_write(&path, &WriteAccess::default()).unwrap();
    let report = w.check().unwrap();
    assert!(report.is_safe_to_write());
    assert_eq!(
        report.issues.iter().filter(|i| matches!(i, Issue::UsedButUnowned { .. })).count(),
        1
    );
    let fixed = w.repair(false).unwrap();
    assert_eq!(fixed.marked_free.len(), 1);
    assert!(w.check().unwrap().is_ok());
    assert_eq!(ids(&w), ["GAAP01"]);
}

#[test]
fn damage_the_repair_cannot_fix_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut p) = new_partition(dir.path());
    let a = disc(dir.path(), "GAAP01", 1, true);
    let b = disc(dir.path(), "GBBP01", 2, false);
    let ga = add(&mut p, &a);
    let gb = add(&mut p, &b);
    drop(p);
    let shared = ga.block_map[0];

    // Game B's first block now points into game A.
    let gb_first = gb.block_map.iter().position(|&x| x != 0).unwrap() as u64;
    poke(&path, slot_info(1) + 0x100 + gb_first * 2, &shared.to_be_bytes());
    // An entry past the end, a broken disc header in a third slot, an odd table value.
    poke(&path, slot_info(1) + 0x100 + 100 * 2, &500u16.to_be_bytes());
    poke(&path, 12 + 2, &[3]);
    poke(&path, slot_info(2), b"??????");

    let mut w = Partition::open_write(&path, &WriteAccess::default()).unwrap();
    let report = w.check().unwrap();
    assert!(
        report.issues.contains(&Issue::SharedBlock { block: u32::from(shared), slots: vec![0, 1] })
    );
    assert!(report.issues.contains(&Issue::BlockOutOfRange {
        slot: 1,
        id: "GBBP01".to_string(),
        block: 500
    }));
    assert!(report.issues.contains(&Issue::OddSlotValue { slot: 2, value: 3 }));
    assert!(report.issues.iter().any(|i| matches!(i, Issue::BrokenDiscHeader { slot: 2, .. })));
    assert!(!report.is_safe_to_write());

    let repaired = w.repair(true).unwrap();
    assert!(repaired.unfixable.iter().any(|i| matches!(i, Issue::SharedBlock { .. })));
    assert!(repaired.unfixable.iter().all(|i| !i.fixed_by_repair()));

    // Removing B does not free the block A still uses.
    w.remove("GBBP01").unwrap();
    let report = w.check().unwrap();
    assert!(!report.issues.iter().any(|i| matches!(i, Issue::FreeButUsed { .. })));
    // B's own block is now lost space, which a repair gives back.
    w.repair(false).unwrap();
    let left = w.check().unwrap();
    assert!(left.issues.iter().all(|i| !i.fixed_by_repair()), "{left:?}");
}

/// A real Wii image of your own on a partition in a temporary image file. Only reads the image.
/// Run with:
///
/// ```sh
/// DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-core --test partition -- --ignored
/// ```
#[test]
#[ignore = "needs DRAWER_TEST_WII_IMAGE"]
fn wii_image_on_a_partition() {
    let src = PathBuf::from(std::env::var_os("DRAWER_TEST_WII_IMAGE").expect("set it"));
    let info = image::inspect(&src).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wii.img");
    // Sparse: only the blocks written take space.
    let mut p = partition::format(&path, Some(16 << 30), SECTOR, &WriteAccess::default()).unwrap();
    let options = AddOptions { allow_other_region: true, ..AddOptions::default() };
    let game = p.add(&src, &options, &mut keep_going).unwrap();
    assert_eq!(game.id, info.id);
    assert!(p.check().unwrap().is_ok());

    let report = p.verify_game(&game, &VerifyOptions::default(), None, &mut keep_going).unwrap();
    assert_eq!(report.missing_blocks, Some(vec![]));
    assert!(report.partitions.iter().all(|x| x.error.is_none()), "{:?}", report.partitions);

    let out = dir.path().join("back.wbfs");
    let back = p.extract(&game, &out, &ConvertOptions::new(OutputFormat::Wbfs), &mut keep_going);
    assert_eq!(back.unwrap().files, vec![out]);
    p.remove(&info.id).unwrap();
    assert!(p.check().unwrap().is_ok());
    assert_eq!(p.usage().unwrap().free_blocks, p.usage().unwrap().usable_blocks);
}
