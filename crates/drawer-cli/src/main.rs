//! `drawer`: the command line tool of Wii Disc Drawer.

mod config;
mod gametdb;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use drawer_core::{
    Error,
    convert::{self, ConvertOptions, OutputFormat},
    drive::{self, AddOptions},
    image::{self, GameInfo, Platform},
    layout::FAT32_PART_SIZE,
    redump::RedumpDb,
    region::{self, Region},
    verify::{self, Digests, VerifyOptions},
};
use gametdb::{CoversArgs, GametdbAction, KindArg, ListFormat, LoaderArg};
use indicatif::{ProgressBar, ProgressStyle};

#[derive(Parser)]
#[command(
    name = "drawer",
    version,
    about = "Manage Wii games for USB loaders: convert, check and copy disc images"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what a disc image is: ID, title, region, format and size.
    Info {
        /// Disc images (ISO, WBFS, RVZ, WIA, CISO, GCZ, NFS, TGC).
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Convert a disc image. The output format follows from the extension of OUTPUT.
    Convert {
        /// Image to read.
        input: PathBuf,
        /// File to write: .iso, .wbfs, .rvz, .wia, .ciso or .gcz.
        output: PathBuf,
        /// Split WBFS output into 4 GiB parts (.wbfs, .wbf1, ...) for FAT32.
        #[arg(long)]
        split: bool,
        /// Leave out the update partition (WBFS and CISO only). The result is then no longer
        /// identical to the original disc.
        #[arg(long)]
        remove_update_partition: bool,
        /// Compression for RVZ, WIA and GCZ, such as zstd:19 or lzma:9.
        #[arg(long)]
        compression: Option<String>,
    },
    /// Check a disc image: hash trees, stored digests, Redump, and for WBFS the blocks a loader needs.
    Verify {
        /// Image to check.
        image: PathBuf,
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
    /// List the Wii games on a USB drive.
    List {
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Print JSON.
        #[arg(long, conflicts_with = "format")]
        json: bool,
        /// Output: a table, or a list to share as CSV, HTML or JSON, with ID, title, region,
        /// size, format and path. Redirect it to a file: `> games.html`.
        #[arg(long, value_enum, default_value_t = ListFormat::Text)]
        format: ListFormat,
    },
    /// Add Wii games to a USB drive as wbfs/Title [ID6]/ID6.wbfs, split for FAT32.
    Add {
        /// Images to add.
        #[arg(required = true)]
        images: Vec<PathBuf>,
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Region of your Wii. Defaults to the configured one (see `drawer config`).
        #[arg(long)]
        console: Option<Region>,
        /// Add games from another region too.
        #[arg(long)]
        allow_other_region: bool,
        /// Leave out the update partition.
        #[arg(long)]
        remove_update_partition: bool,
    },
    /// Download covers from GameTDB for the games on a drive, into the folders of your loader.
    /// Covers that are already there are kept.
    Covers {
        /// Root of the drive with the games, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Where the loader keeps its covers, if not on the drive: the root of the SD card that
        /// holds apps/usbloader_gx or wiiflow.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Loader whose folders to fill.
        #[arg(long, value_enum, default_value_t = LoaderArg::UsbloaderGx)]
        loader: LoaderArg,
        /// Kinds of cover; repeat for more. Default: every kind the loader shows.
        #[arg(long = "kind", value_enum)]
        kinds: Vec<KindArg>,
        /// Only show which covers would be fetched.
        #[arg(long)]
        dry_run: bool,
    },
    /// The GameTDB titles database, for full titles in `list` and `info`.
    Gametdb {
        #[command(subcommand)]
        action: GametdbAction,
    },
    /// Show or change settings.
    Config {
        #[command(subcommand)]
        action: Option<ConfigAction>,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Set the region of your Wii: pal, ntsc-u, ntsc-j or korea.
    Console {
        /// The region.
        region: ConsoleArg,
    },
    /// Set the language of titles and covers from GameTDB, such as nl, en, de, fr or ja.
    /// Titles and covers that do not exist in it fall back to English. `none` resets it.
    Language {
        /// The language code.
        code: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ConsoleArg {
    Pal,
    NtscU,
    NtscJ,
    Korea,
    /// Forget the region: no region check.
    None,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    install_stop_handler();
    match run(cli, &STOP) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli, stop: &AtomicBool) -> Result<ExitCode> {
    match cli.command {
        Command::Info { images, json } => info(&images, json),
        Command::Convert { input, output, split, remove_update_partition, compression } => {
            let format = OutputFormat::from_path(&output)?;
            let options = ConvertOptions {
                format,
                split: split.then_some(FAT32_PART_SIZE),
                remove_update_partition,
                compression,
            };
            let game = image::inspect(&input)?;
            println!("{} [{}]: {} to {}", game.title, game.id, game.format, format);
            let bar = bar("Converting and checking");
            let report = convert::convert(&input, &output, &options, &mut progress(&bar, stop))?;
            bar.finish_and_clear();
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
        Command::Verify { image, dats, md5, quick, json } => {
            let mut db = RedumpDb::default();
            for dat in &dats {
                db.load(dat).with_context(|| format!("loading {}", dat.display()))?;
            }
            let bar = bar("Checking");
            let report = verify::verify(
                &image,
                &VerifyOptions { md5, skip_hash_trees: quick },
                (!db.is_empty()).then_some(&db),
                &mut progress(&bar, stop),
            )?;
            bar.finish_and_clear();
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_game(&report.info);
                for p in &report.partitions {
                    match &p.error {
                        None => println!("  partition {} ({}): hashes OK", p.index, p.kind),
                        Some(e) => println!("  partition {} ({}): DAMAGED: {e}", p.index, p.kind),
                    }
                }
                if let Some(missing) = &report.missing_blocks {
                    if missing.is_empty() {
                        println!("  loader check: every block with game data is present");
                    } else {
                        println!(
                            "  loader check: {} blocks with game data are MISSING",
                            missing.len()
                        );
                    }
                }
                println!("  crc32  {}", report.digests.crc32_hex());
                println!("  sha1   {}", report.digests.sha1_hex());
                if md5 {
                    println!("  md5    {}", report.digests.md5_hex());
                }
                match report.matches_stored {
                    Some(true) => println!("  matches the digests stored in the image"),
                    Some(false) => println!("  DIFFERS from the digests stored in the image"),
                    None => {}
                }
                if !dats.is_empty() {
                    match &report.redump {
                        Some(r) => println!("  Redump: {}", r.name),
                        None => println!(
                            "  Redump: not found (a WBFS without the update partition, or a modified disc, never matches)"
                        ),
                    }
                }
                println!("{}", if report.is_ok() { "OK" } else { "PROBLEMS FOUND" });
            }
            Ok(if report.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::List { drive, json, format } => {
            if format != ListFormat::Text {
                return gametdb::export_list(&drive, format);
            }
            let mut games = drive::list(&drive)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&games)?);
                return Ok(ExitCode::SUCCESS);
            }
            let console = config::load()?.console;
            let ids = gametdb::drive_ids(&games);
            let db = gametdb::titles_for(ids.iter().map(String::as_str))?;
            let lang = gametdb::language()?;
            let title_of = |i: &GameInfo| -> String {
                db.as_ref()
                    .and_then(|db| db.get(&i.id))
                    .map_or_else(|| i.title.clone(), |t| t.title(&lang).to_string())
            };
            if db.is_some() {
                // Keep the list sorted by the titles it shows.
                games.sort_by_cached_key(|g| match &g.info {
                    Ok(i) => (0, title_of(i).to_lowercase()),
                    Err(_) => (1, g.path.to_string_lossy().to_lowercase()),
                });
            }
            if games.is_empty() {
                println!("No games in {}", drive.join("wbfs").display());
            }
            for g in &games {
                match &g.info {
                    Ok(i) => {
                        let warn = match console {
                            Some(c) if !region::plays_on(c, i.region) => "  (other region)",
                            _ => "",
                        };
                        let title = title_of(i);
                        println!(
                            "{}  {:<44} {:>7}  {}{warn}",
                            i.id,
                            title,
                            region_label(i.region),
                            size(i.file_size)
                        );
                    }
                    Err(e) => println!(
                        "{}  cannot read {}: {e}",
                        g.id.as_deref().unwrap_or("??????"),
                        g.path.display()
                    ),
                }
            }
            println!("{} free", size(drive::free_space(&drive)?));
            Ok(ExitCode::SUCCESS)
        }
        Command::Add { images, drive, console, allow_other_region, remove_update_partition } => {
            if !drive.is_dir() {
                bail!("{} is not a folder", drive.display());
            }
            let console = console.or(config::load()?.console);
            if console.is_none() {
                eprintln!(
                    "note: no console region set, so games are not checked for region. Set it with `drawer config console pal`."
                );
            }
            let options = AddOptions { console, allow_other_region, remove_update_partition };
            let mut failed = 0;
            for src in &images {
                match add_one(src, &drive, &options, stop) {
                    Ok(()) => {}
                    Err(e) => {
                        failed += 1;
                        eprintln!("{}: {e:#}", src.display());
                        if matches!(e.downcast_ref::<Error>(), Some(Error::Cancelled)) {
                            break;
                        }
                    }
                }
            }
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        Command::Covers { drive, to, loader, kinds, dry_run } => {
            gametdb::run_covers(CoversArgs { drive, to, loader, kinds, dry_run }, stop)
        }
        Command::Gametdb { action } => gametdb::run_gametdb(action),
        Command::Config { action } => {
            let mut cfg = config::load()?;
            if let Some(ConfigAction::Language { code }) = &action {
                cfg.language = config::parse_language(code)?;
                config::save(&cfg)?;
            }
            if let Some(ConfigAction::Console { region }) = action {
                cfg.console = match region {
                    ConsoleArg::Pal => Some(Region::Pal),
                    ConsoleArg::NtscU => Some(Region::NtscU),
                    ConsoleArg::NtscJ => Some(Region::NtscJ),
                    ConsoleArg::Korea => Some(Region::Korea),
                    ConsoleArg::None => None,
                };
                config::save(&cfg)?;
            }
            println!("console region: {}", cfg.console.map_or("not set", Region::label));
            println!("title language: {}", cfg.language.as_deref().unwrap_or("not set (English)"));
            println!("settings file:  {}", config::path()?.display());
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn add_one(src: &Path, drive: &Path, options: &AddOptions, stop: &AtomicBool) -> Result<()> {
    let info = drive::check_add(src, drive, options)?;
    println!(
        "{} [{}] {}, {} free on the drive",
        info.title,
        info.id,
        region_label(info.region),
        size(drive::free_space(drive)?)
    );
    let bar = bar("Adding and checking");
    let added = drive::add(src, drive, options, &mut progress(&bar, stop))?;
    bar.finish_and_clear();
    println!(
        "  added as {} ({}, {} part{})",
        added.files[0].display(),
        size(added.bytes_written),
        added.files.len(),
        if added.files.len() == 1 { "" } else { "s" }
    );
    Ok(())
}

fn info(images: &[PathBuf], json: bool) -> Result<ExitCode> {
    let mut infos = Vec::new();
    for path in images {
        infos.push(image::inspect(path).with_context(|| path.display().to_string())?);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&infos)?);
        return Ok(ExitCode::SUCCESS);
    }
    let console = config::load()?.console;
    let lang = gametdb::language()?;
    let db = gametdb::titles_for(infos.iter().map(|i| i.id.as_str()))?;
    for (path, info) in images.iter().zip(&infos) {
        println!("{}", path.display());
        print_game(info);
        if let Some(t) = db.as_ref().and_then(|db| db.get(&info.id)) {
            gametdb::print_title_info(t, &lang);
        }
        if let Some(c) = console
            && !region::plays_on(c, info.region)
        {
            println!(
                "  warning: a {} game does not start on your {} Wii without a region patch",
                region_label(info.region),
                c
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_game(i: &GameInfo) {
    let platform = match i.platform {
        Platform::Wii => "Wii",
        Platform::GameCube => "GameCube",
    };
    println!("  {} [{}]", i.title, i.id);
    println!(
        "  {platform}, {}, disc {}, revision {}",
        region_label(i.region),
        i.disc_number,
        i.revision
    );
    println!("  {}: {} on disk, {} as ISO", i.format, size(i.file_size), size(i.disc_size));
    println!("  update partition: {}", if i.has_update_partition { "yes" } else { "no" });
    println!("  restores the original disc bit for bit: {}", if i.lossless { "yes" } else { "no" });
}

fn region_label(r: Option<Region>) -> &'static str {
    r.map_or("region free", Region::label)
}

fn checked_sha1(written: &Digests, source: &Digests) -> String {
    if written.sha1.is_some() {
        written.sha1_hex()
    } else {
        format!("source {}, hash trees checked", source.sha1_hex())
    }
}

fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[unit]) }
}

fn bar(message: &'static str) -> ProgressBar {
    let bar = ProgressBar::new(0);
    bar.set_style(
        ProgressStyle::with_template("{msg} [{wide_bar}] {percent}% {bytes_per_sec} {eta}")
            .expect("valid template")
            .progress_chars("=> "),
    );
    bar.set_message(message);
    bar.enable_steady_tick(Duration::from_millis(200));
    bar
}

fn progress<'a>(bar: &'a ProgressBar, stop: &'a AtomicBool) -> impl FnMut(u64, u64) -> bool + 'a {
    move |done, total| {
        if bar.length() != Some(total) {
            bar.set_length(total);
        }
        bar.set_position(done);
        !stop.load(Ordering::SeqCst)
    }
}

/// Set when the user presses Ctrl-C. Running work then stops and removes what it wrote.
static STOP: AtomicBool = AtomicBool::new(false);

/// Installs the Ctrl-C handler. A second Ctrl-C ends the program at once.
fn install_stop_handler() {
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
        // SAFETY: signal() is async-signal-safe; this restores the default for a second Ctrl-C.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
    }
    // SAFETY: the handler only stores to an atomic and calls signal(), both async-signal-safe.
    unsafe { libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t) };
}
