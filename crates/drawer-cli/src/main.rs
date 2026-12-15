//! `drawer`: the command line tool of Wii Disc Drawer.

mod config;
mod gametdb;
mod online;
mod partition;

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
    manage::{self, CopyOptions, CopyStatus, Fix, RemoveMode},
    redump::RedumpDb,
    region::{self, Region},
    verify::{self, Digests, Match, VerifyOptions},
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
    /// List the Wii and GameCube games on a USB drive.
    List {
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Print JSON.
        #[arg(long, conflicts_with = "format")]
        json: bool,
        /// Show only discs that are on the drive more than once, in one format or in two.
        #[arg(long, conflicts_with = "format")]
        duplicates: bool,
        /// Output: a table, or a list to share as CSV, HTML or JSON, with ID, title, region,
        /// size, format and path. Redirect it to a file: `> games.html`.
        #[arg(long, value_enum, default_value_t = ListFormat::Text)]
        format: ListFormat,
    },
    /// Add Wii and GameCube games to a USB drive: Wii games as wbfs/Title [ID6]/ID6.wbfs, split
    /// for FAT32, GameCube games as games/Title [ID6]/game.iso for Nintendont.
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
    #[command(about = partition::ABOUT, long_about = partition::LONG_ABOUT)]
    Partition {
        #[command(subcommand)]
        action: partition::Action,
    },
    /// Remove games from a USB drive. They go to the Trash of the drive unless --permanent.
    Remove {
        /// Game ID (RMGP01), title or part of it, or the path of a game file or folder.
        #[arg(required = true)]
        games: Vec<String>,
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Do not ask before removing.
        #[arg(short, long)]
        yes: bool,
        /// Delete for good instead of moving to the Trash.
        #[arg(long)]
        permanent: bool,
    },
    /// Rename a game's folder to Title [ID6], with the disc's own title or the one you give.
    Rename {
        /// Game ID (RMGP01), title or part of it, or the path of a game file or folder.
        game: String,
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Title for the folder. Defaults to the title stored on the disc.
        #[arg(long)]
        title: Option<String>,
    },
    /// Find folder and file names that USB Loader GX, WiiFlow and Nintendont do not expect.
    /// Shows what it would change; --apply changes it.
    Tidy {
        /// Root of the drive, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Make the changes.
        #[arg(long)]
        apply: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Copy games from another drive or folder to a USB drive, skipping games already there.
    Copy {
        /// Drives or folders to copy from.
        #[arg(required = true)]
        sources: Vec<PathBuf>,
        /// Root of the drive to copy to, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// When the drive has a game with another size, compare the disc data (slow).
        #[arg(long)]
        compare_digests: bool,
        /// Show what would be copied, without copying.
        #[arg(long)]
        dry_run: bool,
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
    /// Homebrew apps from the Open Shop Channel: list, search, install, update and remove.
    Homebrew(online::HomebrewArgs),
    /// Send a .dol, .elf or zipped app to the Homebrew Channel over the network.
    Wiiload(online::WiiloadArgs),
    /// Download cheat codes for USB Loader GX into txtcodes/, and write codes/ID6.gct.
    Cheats(online::CheatsArgs),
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
                "{} written, check passed: {}",
                size(report.bytes_written),
                describe_match(&report.matched, &report.written)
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
        Command::List { drive, json, duplicates: true, .. } => list_duplicates(&drive, json),
        Command::List { drive, json, duplicates: false, format } => {
            if format != ListFormat::Text {
                return gametdb::export_list(&drive, format);
            }
            let mut games = drive::list(&drive)?;
            games.extend(manage::list_gamecube(&drive)?);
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
                println!(
                    "No games in {} or {}",
                    drive.join(manage::WII_DIR).display(),
                    drive.join(manage::GAMECUBE_DIR).display()
                );
            }
            for g in &games {
                match &g.info {
                    Ok(i) => {
                        // Nintendont plays GameCube games of every region.
                        let warn = match console {
                            _ if i.platform == Platform::GameCube => "  (GameCube)",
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
        Command::Partition { action } => partition::run(action, stop),
        Command::Remove { games, drive, yes, permanent } => remove(&games, &drive, yes, permanent),
        Command::Rename { game, drive, title } => {
            ensure_dir(&drive)?;
            let Some(fix) = manage::plan_rename(&drive, &game, title.as_deref())? else {
                println!("Already named so, nothing changed.");
                return Ok(ExitCode::SUCCESS);
            };
            print_fix(&fix, &drive);
            let applied = manage::apply(&fix)?;
            print_left_behind(&applied.left_behind);
            println!("Renamed.");
            Ok(ExitCode::SUCCESS)
        }
        Command::Tidy { drive, apply, json } => tidy(&drive, apply, json),
        Command::Copy { sources, drive, compare_digests, dry_run } => copy(
            &sources,
            &drive,
            CopyOptions { compare_digests, match_revision: false },
            dry_run,
            stop,
        ),
        Command::Covers { drive, to, loader, kinds, dry_run } => {
            gametdb::run_covers(CoversArgs { drive, to, loader, kinds, dry_run }, stop)
        }
        Command::Gametdb { action } => gametdb::run_gametdb(action),
        Command::Homebrew(args) => online::homebrew(args),
        Command::Wiiload(args) => online::wiiload(args, stop),
        Command::Cheats(args) => online::cheats(args),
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
    if image::inspect(src)?.platform == Platform::GameCube {
        return add_gamecube_one(src, drive, stop);
    }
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
    if let Match::SameContent { regenerated } = &added.matched {
        println!(
            "  the same game data; {} sector group{} with broken hashes in the source computed again",
            regenerated.len(),
            if regenerated.len() == 1 { "" } else { "s" }
        );
    }
    Ok(())
}

fn add_gamecube_one(src: &Path, drive: &Path, stop: &AtomicBool) -> Result<()> {
    let (info, _) = manage::check_add_gamecube(src, drive)?;
    println!(
        "{} [{}] GameCube, disc {}, {} free on the drive",
        info.title,
        info.id,
        info.disc_number,
        size(drive::free_space(drive)?)
    );
    let bar = bar("Adding and checking");
    let added = manage::add_gamecube(src, drive, &mut progress(&bar, stop))?;
    bar.finish_and_clear();
    println!("  added as {} ({})", added.file.display(), size(added.bytes_written));
    Ok(())
}

fn ensure_dir(drive: &Path) -> Result<()> {
    if !drive.is_dir() {
        bail!("{} is not a folder", drive.display());
    }
    Ok(())
}

/// A path relative to the drive, for shorter output.
fn short<'a>(path: &'a Path, drive: &Path) -> std::path::Display<'a> {
    path.strip_prefix(drive).unwrap_or(path).display()
}

fn list_duplicates(drive: &Path, json: bool) -> Result<ExitCode> {
    ensure_dir(drive)?;
    let dups = manage::duplicates(drive)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&dups)?);
        return Ok(ExitCode::SUCCESS);
    }
    if dups.is_empty() {
        println!("No game is on the drive more than once.");
    }
    for d in &dups {
        let title = d.copies.iter().find_map(|c| c.title.as_deref()).unwrap_or("?");
        let disc =
            if d.disc_number > 1 { format!(" disc {}", d.disc_number) } else { String::new() };
        println!("{} [{}]{disc}: {} copies", title, d.id, d.copies.len());
        for c in &d.copies {
            println!("  {:<9} {:>9}  {}", c.format, size(c.size), short(&c.path, drive));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn remove(games: &[String], drive: &Path, yes: bool, permanent: bool) -> Result<ExitCode> {
    ensure_dir(drive)?;
    let mut chosen: Vec<manage::Entry> = Vec::new();
    for query in games {
        for e in manage::find_games(drive, query)? {
            if !chosen.iter().any(|c| c.path == e.path) {
                chosen.push(e);
            }
        }
    }
    let targets = manage::removal_targets(&chosen)?;
    for e in &chosen {
        println!("{}  {}", e.label(), size(e.size));
    }
    println!("{}:", if permanent { "Deletes for good" } else { "Moves to the Trash" });
    for t in &targets {
        println!("  {}", t.display());
    }
    if !yes && !confirm("Go ahead?")? {
        println!("Nothing removed.");
        return Ok(ExitCode::SUCCESS);
    }
    let mode = if permanent { RemoveMode::Permanent } else { RemoveMode::Trash };
    let removed = manage::remove(&chosen, mode)?;
    for r in &removed {
        match &r.trashed_to {
            Some(to) => println!("moved {} to {}", short(&r.path, drive), to.display()),
            None => println!("deleted {}", short(&r.path, drive)),
        }
    }
    if !permanent {
        println!("The space is free once you empty the Trash.");
    }
    Ok(ExitCode::SUCCESS)
}

/// Asks a yes or no question on the terminal. Refuses when there is no terminal to ask in.
fn confirm(question: &str) -> Result<bool> {
    use std::io::{BufRead, Write};
    // SAFETY: isatty only inspects the file descriptor.
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 0 {
        bail!("no terminal to ask in: pass --yes to go ahead without asking");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn print_fix(fix: &Fix, drive: &Path) {
    let platform = match fix.platform {
        Platform::Wii => "Wii",
        Platform::GameCube => "GameCube",
    };
    println!("{} [{}] ({platform}): {}", fix.title, fix.id, fix.problems.join("; "));
    if let Some(m) = &fix.folder_move {
        println!("  {}/  ->  {}/", short(&m.from, drive), short(&m.to, drive));
    }
    for m in &fix.moves {
        println!("  {}  ->  {}", short(&m.from, drive), short(&m.to, drive));
    }
}

fn print_left_behind(left: &[PathBuf]) {
    for folder in left {
        println!("  kept {}: other files are still in it", folder.display());
    }
}

fn tidy(drive: &Path, apply: bool, json: bool) -> Result<ExitCode> {
    ensure_dir(drive)?;
    let plan = manage::plan_tidy(drive)?;
    if json && !apply {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(ExitCode::SUCCESS);
    }
    for s in &plan.skipped {
        println!("left alone: {}: {}", short(&s.path, drive), s.reason);
    }
    if plan.fixes.is_empty() {
        println!("Every game has the names loaders expect.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut failed = 0;
    for fix in &plan.fixes {
        print_fix(fix, drive);
        if apply {
            match manage::apply(fix) {
                Ok(applied) => print_left_behind(&applied.left_behind),
                Err(e) => {
                    failed += 1;
                    eprintln!("  not changed: {e}");
                }
            }
        }
    }
    if !apply {
        println!("Nothing changed. Run again with --apply to make these changes.");
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&plan)?);
    }
    Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn copy(
    sources: &[PathBuf],
    drive: &Path,
    options: CopyOptions,
    dry_run: bool,
    stop: &AtomicBool,
) -> Result<ExitCode> {
    ensure_dir(drive)?;
    let items = if options.compare_digests {
        let bar = bar("Comparing");
        let items = manage::plan_copy(sources, drive, &options, &mut progress(&bar, stop));
        bar.finish_and_clear();
        items?
    } else {
        manage::plan_copy(sources, drive, &options, &mut |_, _| !stop.load(Ordering::SeqCst))?
    };
    if items.is_empty() {
        println!("No games found to copy.");
    }
    let mut failed = 0;
    for item in &items {
        let label = item.source.label();
        match &item.status {
            CopyStatus::AlreadyThere { existing } => {
                println!("{label}: already on the drive ({})", short(existing, drive));
            }
            CopyStatus::OtherCopyThere { existing, reason } => {
                println!("{label}: skipped, {reason} ({})", short(existing, drive));
            }
            CopyStatus::Skipped { reason } => {
                println!("{}: skipped, {reason}", item.source.path.display());
            }
            CopyStatus::ToCopy if dry_run => {
                println!("{label}: would be copied ({})", size(item.source.size));
            }
            CopyStatus::ToCopy => {
                println!("{label}: copying {}", size(item.source.size));
                let bar = bar("Copying and checking");
                let result = manage::copy_game(&item.source, drive, &mut progress(&bar, stop));
                bar.finish_and_clear();
                match result {
                    Ok(files) => println!("  copied as {}", files[0].display()),
                    Err(e) => {
                        failed += 1;
                        eprintln!("  {e}");
                        if matches!(e, Error::Cancelled) {
                            break;
                        }
                    }
                }
            }
        }
    }
    Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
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

fn describe_match(matched: &Match, written: &Digests) -> String {
    match matched {
        Match::Exact => format!("the same disc bit for bit (SHA-1 {})", written.sha1_hex()),
        Match::SameContent { regenerated } => format!(
            "the same game data; {} sector group{} had broken hashes in the source and \
             {} computed again",
            regenerated.len(),
            if regenerated.len() == 1 { "" } else { "s" },
            if regenerated.len() == 1 { "its hashes were" } else { "their hashes were" },
        ),
        Match::HashTrees => "every partition matches its hash tree".to_string(),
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
