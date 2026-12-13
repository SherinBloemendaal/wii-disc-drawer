//! `drawer partition`: games on a WBFS partition, a whole drive or partition formatted as WBFS.

use std::{
    io,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use drawer_core::{
    Error,
    convert::{ConvertOptions, OutputFormat},
    device::{DeviceError, WriteAccess},
    layout::FAT32_PART_SIZE,
    partition::{
        self, AddOptions, CheckReport, DEFAULT_SECTOR_SIZE, Issue, Partition, PartitionError,
        SECTOR_SIZES,
    },
    redump::RedumpDb,
    region::Region,
    verify::VerifyOptions,
};

use super::{bar, checked_sha1, config, print_game, progress, region_label, size};

pub const ABOUT: &str = "Games on a WBFS partition (a drive formatted as WBFS, as old loaders use)";

pub const LONG_ABOUT: &str = "\
Games on a WBFS partition: a whole drive or partition formatted as WBFS, the way old USB loaders \
and Wii Backup Manager store games.

TARGET is a disk image file or a device such as /dev/rdisk4 (find it with `diskutil list`). \
Reading or writing a device needs root: run drawer with sudo.

Writing to a device (add, remove, format, repair) also needs --confirm-device with its exact \
name, such as disk4, and is refused while a volume on it is mounted, for internal disks and for \
the startup disk. Commands that only read never change anything.";

#[derive(Subcommand)]
pub enum Action {
    /// List the games on the partition, with the free space.
    List {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show what a game on the partition is: ID, title, region and size.
    Info {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Game ID, such as RMGP01.
        id: String,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check a game on the partition: the blocks a loader needs, hash trees, digests and Redump.
    Verify {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Game ID, such as RMGP01.
        id: String,
        /// Redump DAT files to look the disc up in.
        #[arg(long = "dat")]
        dats: Vec<PathBuf>,
        /// Also compute MD5 (slower).
        #[arg(long)]
        md5: bool,
        /// Skip the hash tree check of Wii partitions.
        #[arg(long)]
        quick: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Copy a game off the partition into an image file. The format follows from the extension.
    Extract {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Game ID, such as RMGP01.
        id: String,
        /// File to write: .iso, .wbfs, .rvz, .wia, .ciso or .gcz.
        output: PathBuf,
        /// Split WBFS output into 4 GiB parts (.wbfs, .wbf1, ...) for FAT32.
        #[arg(long)]
        split: bool,
        /// Leave out the update partition (WBFS and CISO only).
        #[arg(long)]
        remove_update_partition: bool,
        /// Compression for RVZ, WIA and GCZ, such as zstd:19 or lzma:9.
        #[arg(long)]
        compression: Option<String>,
    },
    /// Add Wii games to the partition. Each game is read back and checked before it counts.
    Add {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Images to add.
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// Region of your Wii. Defaults to the configured one (see `drawer config`).
        #[arg(long)]
        console: Option<Region>,
        /// Add games from another region too.
        #[arg(long)]
        allow_other_region: bool,
        /// Leave out the update partition.
        #[arg(long)]
        remove_update_partition: bool,
        /// Exact name of the device, such as disk4, to confirm writing to it.
        #[arg(long, value_name = "NAME")]
        confirm_device: Option<String>,
    },
    /// Remove games from the partition.
    Remove {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Game IDs, such as RMGP01.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Exact name of the device, such as disk4, to confirm writing to it.
        #[arg(long, value_name = "NAME")]
        confirm_device: Option<String>,
    },
    /// Create an empty WBFS partition: a new image file of --size, or a whole device. Erases
    /// everything on a device.
    Format {
        /// New image file, or a device such as /dev/rdisk4.
        target: PathBuf,
        /// Size of a new image file, such as 64M, 8G or 1T (powers of 1024).
        #[arg(long, value_parser = parse_size)]
        size: Option<u64>,
        /// Sector size: 512 (the default of the common tools), 1024, 2048 or 4096.
        #[arg(long, default_value_t = DEFAULT_SECTOR_SIZE, value_parser = parse_sector_size)]
        sector_size: u64,
        /// Exact name of the device, such as disk4, to confirm erasing it.
        #[arg(long, value_name = "NAME")]
        confirm_device: Option<String>,
    },
    /// Look for problems in the tables: blocks used by two games, used blocks marked free,
    /// lost blocks and broken disc headers. Only reads.
    Check {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Rebuild the free block table from the games. With --dry-run it only reports.
    Repair {
        /// Image file or device, such as /dev/rdisk4.
        target: PathBuf,
        /// Only report what would change.
        #[arg(long)]
        dry_run: bool,
        /// Exact name of the device, such as disk4, to confirm writing to it.
        #[arg(long, value_name = "NAME")]
        confirm_device: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

impl Action {
    fn target(&self) -> &Path {
        match self {
            Action::List { target, .. }
            | Action::Info { target, .. }
            | Action::Verify { target, .. }
            | Action::Extract { target, .. }
            | Action::Add { target, .. }
            | Action::Remove { target, .. }
            | Action::Format { target, .. }
            | Action::Check { target, .. }
            | Action::Repair { target, .. } => target,
        }
    }
}

pub fn run(action: Action, stop: &AtomicBool) -> Result<ExitCode> {
    let target = action.target().to_path_buf();
    run_action(action, stop).map_err(|e| with_hint(&target, e))
}

fn run_action(action: Action, stop: &AtomicBool) -> Result<ExitCode> {
    match action {
        Action::List { target, json } => {
            let p = Partition::open(&target)?;
            let games = p.games()?;
            let usage = p.usage()?;
            if json {
                let out = serde_json::json!({ "games": games, "usage": usage });
                println!("{}", serde_json::to_string_pretty(&out)?);
                return Ok(ExitCode::SUCCESS);
            }
            if games.is_empty() {
                println!("No games on {}", target.display());
            }
            for g in &games {
                match p.game_info(g) {
                    Ok(i) => println!(
                        "{}  {:<44} {:>7}  {}",
                        g.id,
                        i.title,
                        region_label(i.region),
                        size(g.size)
                    ),
                    Err(e) => println!("{}  cannot read slot {}: {e}", g.id, g.slot),
                }
            }
            println!(
                "{} free of {}, {} of {} game slots used, {} blocks",
                size(usage.free_bytes),
                size(u64::from(usage.usable_blocks) * usage.block_size),
                usage.games,
                usage.max_games,
                size(usage.block_size)
            );
            Ok(ExitCode::SUCCESS)
        }
        Action::Info { target, id, json } => {
            let p = Partition::open(&target)?;
            let game = p.game(&id)?;
            let info = p.game_info(&game)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                println!("{} (slot {})", target.display(), game.slot);
                print_game(&info);
            }
            Ok(ExitCode::SUCCESS)
        }
        Action::Verify { target, id, dats, md5, quick, json } => {
            let mut db = RedumpDb::default();
            for dat in &dats {
                db.load(dat).with_context(|| format!("loading {}", dat.display()))?;
            }
            let p = Partition::open(&target)?;
            let game = p.game(&id)?;
            let b = bar("Checking");
            let report = p.verify_game(
                &game,
                &VerifyOptions { md5, skip_hash_trees: quick },
                (!db.is_empty()).then_some(&db),
                &mut progress(&b, stop),
            )?;
            b.finish_and_clear();
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_game(&report.info);
                for part in &report.partitions {
                    match &part.error {
                        None => println!("  partition {} ({}): hashes OK", part.index, part.kind),
                        Some(e) => {
                            println!("  partition {} ({}): DAMAGED: {e}", part.index, part.kind)
                        }
                    }
                }
                match report.missing_blocks.as_deref() {
                    Some([]) => println!("  loader check: every block with game data is present"),
                    Some(m) => {
                        println!("  loader check: {} blocks with game data are MISSING", m.len())
                    }
                    None => {}
                }
                println!("  crc32  {}", report.digests.crc32_hex());
                println!("  sha1   {}", report.digests.sha1_hex());
                if md5 {
                    println!("  md5    {}", report.digests.md5_hex());
                }
                if !dats.is_empty() {
                    match &report.redump {
                        Some(r) => println!("  Redump: {}", r.name),
                        None => println!(
                            "  Redump: not found (a partition stores no junk data, so a Wii disc rarely matches)"
                        ),
                    }
                }
                println!("{}", if report.is_ok() { "OK" } else { "PROBLEMS FOUND" });
            }
            Ok(if report.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Action::Extract { target, id, output, split, remove_update_partition, compression } => {
            let format = OutputFormat::from_path(&output)?;
            let options = ConvertOptions {
                format,
                split: split.then_some(FAT32_PART_SIZE),
                remove_update_partition,
                compression,
            };
            let p = Partition::open(&target)?;
            let game = p.game(&id)?;
            println!("{} [{}] to {}", game.title, game.id, format);
            let b = bar("Copying and checking");
            let report = p.extract(&game, &output, &options, &mut progress(&b, stop))?;
            b.finish_and_clear();
            for f in &report.files {
                println!("wrote {}", f.display());
            }
            println!(
                "{} written, check passed (SHA-1 {})",
                size(report.bytes_written),
                checked_sha1(&report.written, &report.source)
            );
            Ok(ExitCode::SUCCESS)
        }
        Action::Add {
            target,
            images,
            console,
            allow_other_region,
            remove_update_partition,
            confirm_device,
        } => {
            let console = console.or(config::load()?.console);
            if console.is_none() {
                eprintln!(
                    "note: no console region set, so games are not checked for region. Set it with `drawer config console pal`."
                );
            }
            let options = AddOptions { console, allow_other_region, remove_update_partition };
            let mut p = Partition::open_write(&target, &WriteAccess { confirm_device })?;
            let mut failed = 0;
            for src in &images {
                if let Err(e) = add_one(&mut p, src, &options, stop) {
                    failed += 1;
                    eprintln!("{}: {e:#}", src.display());
                    if matches!(e.downcast_ref::<Error>(), Some(Error::Cancelled)) {
                        break;
                    }
                }
            }
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Action::Remove { target, ids, confirm_device } => {
            let mut p = Partition::open_write(&target, &WriteAccess { confirm_device })?;
            let mut failed = 0;
            for id in &ids {
                match p.remove(id) {
                    Ok(r) => println!(
                        "removed {} [{}], {} freed",
                        r.game.title,
                        r.game.id,
                        size(u64::from(r.freed_blocks) * p.geometry().block_size())
                    ),
                    Err(e) => {
                        failed += 1;
                        eprintln!("{id}: {e}");
                    }
                }
            }
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Action::Format { target, size: new_size, sector_size, confirm_device } => {
            let is_device = matches!(
                drawer_core::device::kind_of(&target),
                Ok(drawer_core::device::TargetKind::Device)
            );
            if is_device && partition::probe(&target).unwrap_or(false) {
                if let Ok(old) = Partition::open(&target) {
                    let n = old.games().map(|g| g.len()).unwrap_or(0);
                    eprintln!("note: {} holds a WBFS partition with {n} games", target.display());
                }
            }
            let p =
                partition::format(&target, new_size, sector_size, &WriteAccess { confirm_device })?;
            let usage = p.usage()?;
            println!(
                "formatted {}: {} free, {} blocks, {}-byte sectors, room for {} games",
                target.display(),
                size(usage.free_bytes),
                size(usage.block_size),
                p.geometry().sector_size(),
                usage.max_games
            );
            Ok(ExitCode::SUCCESS)
        }
        Action::Check { target, json } => {
            let p = Partition::open(&target)?;
            let report = p.check()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_check(&report);
                if report.is_ok() {
                    println!("OK: {} games, no problems", report.games);
                } else if report.issues.iter().any(Issue::fixed_by_repair) {
                    println!(
                        "PROBLEMS FOUND. `drawer partition repair --dry-run` shows what a repair changes."
                    );
                } else {
                    println!("PROBLEMS FOUND");
                }
            }
            Ok(if report.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Action::Repair { target, dry_run, confirm_device, json } => {
            let mut p = if dry_run {
                Partition::open(&target)?
            } else {
                Partition::open_write(&target, &WriteAccess { confirm_device })?
            };
            let report = p.repair(dry_run)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(if report.unfixable.is_empty() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                });
            }
            let verb = if report.written { "" } else { "would be " };
            if report.marked_used.is_empty() && report.marked_free.is_empty() {
                println!("The free block table matches the games: nothing to repair.");
            } else {
                if !report.marked_used.is_empty() {
                    println!(
                        "{} blocks {verb}marked used: {}",
                        report.marked_used.len(),
                        block_list(&report.marked_used)
                    );
                }
                if !report.marked_free.is_empty() {
                    println!(
                        "{} blocks {verb}marked free ({}): {}",
                        report.marked_free.len(),
                        size(report.marked_free.len() as u64 * p.geometry().block_size()),
                        block_list(&report.marked_free)
                    );
                }
                if report.written {
                    println!("The free block table was rebuilt.");
                } else if !dry_run {
                    println!("Nothing was written.");
                }
            }
            if !report.unfixable.is_empty() {
                println!("Not fixed by a repair:");
                for issue in report.unfixable.iter().take(20) {
                    println!("  {issue}");
                }
                if report.unfixable.len() > 20 {
                    println!("  ... and {} more", report.unfixable.len() - 20);
                }
                println!(
                    "Copy off what still reads (`drawer partition extract`), then remove the damaged games."
                );
                return Ok(ExitCode::FAILURE);
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn add_one(p: &mut Partition, src: &Path, options: &AddOptions, stop: &AtomicBool) -> Result<()> {
    let info = drawer_core::image::inspect(src)?;
    partition::check_add(&info, options)?;
    println!(
        "{} [{}] {}, {} free on the partition",
        info.title,
        info.id,
        region_label(info.region),
        size(p.usage()?.free_bytes)
    );
    let b = bar("Adding and checking");
    let game = p.add(src, options, &mut progress(&b, stop))?;
    b.finish_and_clear();
    println!("  added in slot {} ({})", game.slot, size(game.size));
    Ok(())
}

fn print_check(report: &CheckReport) {
    const SHOWN: usize = 10;
    let mut shown_lost = 0;
    let lost = report.issues.iter().filter(|i| matches!(i, Issue::UsedButUnowned { .. })).count();
    for issue in &report.issues {
        if matches!(issue, Issue::UsedButUnowned { .. }) {
            shown_lost += 1;
            if shown_lost > SHOWN {
                continue;
            }
        }
        println!("  {issue}");
    }
    if lost > SHOWN {
        println!("  ... and {} more lost blocks", lost - SHOWN);
    }
}

fn block_list(blocks: &[u32]) -> String {
    let mut s: Vec<String> = blocks.iter().take(10).map(u32::to_string).collect();
    if blocks.len() > 10 {
        s.push("...".to_string());
    }
    s.join(", ")
}

/// Adds what to do when a device cannot be opened: run with sudo, or close what holds it.
fn with_hint(target: &Path, e: anyhow::Error) -> anyhow::Error {
    let io_kind = match e.downcast_ref::<Error>() {
        Some(Error::Partition(PartitionError::Device(DeviceError::Io { source, .. }))) => {
            Some(source.kind())
        }
        _ => None,
    };
    let is_dev = target.starts_with("/dev");
    match io_kind {
        Some(io::ErrorKind::PermissionDenied) if is_dev => e.context(format!(
            "raw access to {} needs root: run the same command with sudo",
            target.display()
        )),
        Some(io::ErrorKind::ResourceBusy | io::ErrorKind::WouldBlock) if is_dev => e.context(
            format!("another program has {} open: close it and try again", target.display()),
        ),
        _ => e,
    }
}

/// A size such as `64M`, `8G`, `1T` or a number of bytes. Units are powers of 1024.
fn parse_size(s: &str) -> Result<u64> {
    let s = s.trim();
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        bail!("{s:?} is not a size such as 64M, 8G or 1T");
    }
    let n: u64 = s[..digits].parse()?;
    let unit = s[digits..].trim().to_ascii_uppercase();
    let shift = match unit.trim_end_matches("IB").trim_end_matches('B') {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ => bail!("unknown unit in {s:?}: use K, M, G or T"),
    };
    n.checked_mul(1 << shift).with_context(|| format!("{s} is too large"))
}

fn parse_sector_size(s: &str) -> Result<u64> {
    let n: u64 = s.parse().with_context(|| format!("{s:?} is not a number"))?;
    if !SECTOR_SIZES.contains(&n) {
        bail!("use 512, 1024, 2048 or 4096");
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("64M").unwrap(), 64 << 20);
        assert_eq!(parse_size("8G").unwrap(), 8 << 30);
        assert_eq!(parse_size("1TiB").unwrap(), 1 << 40);
        assert_eq!(parse_size("2gb").unwrap(), 2 << 30);
        assert_eq!(parse_size("1000").unwrap(), 1000);
        assert!(parse_size("M").is_err());
        assert!(parse_size("5X").is_err());
        assert!(parse_sector_size("4096").is_ok());
        assert!(parse_sector_size("1000").is_err());
    }
}
