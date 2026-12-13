//! The commands that go online: homebrew from the Open Shop Channel, Wiiload, and cheats.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::AtomicBool,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use drawer_core::{
    cheats::{self, CheatError, Fetched},
    drive,
    homebrew::{self, Catalog, Mode},
    net::Client,
    wiiload,
};

use crate::{bar, progress, size};

/// Shown under homebrew output, as the Open Shop Channel asks of the programs that use its list.
const OSC_CREDIT: &str = "Apps from the Open Shop Channel (oscwii.org), made by their authors. Wii Disc Drawer is an Open Shop Channel client.";

/// Pause between two requests to the Open Shop Channel.
const OSC_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Args)]
pub struct HomebrewArgs {
    #[command(subcommand)]
    action: HomebrewAction,
}

#[derive(Subcommand)]
enum HomebrewAction {
    /// List the apps in apps/ on the drive, and which have an update.
    List {
        /// Root of the drive or SD card, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
        /// Do not look up updates.
        #[arg(long)]
        offline: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search the Open Shop Channel. Without words, lists every app.
    Search {
        /// Words that must all appear in the name, author, category or description.
        query: Vec<String>,
        /// Only this category: demos, emulators, games, media or utilities.
        #[arg(long)]
        category: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Install apps from the Open Shop Channel into apps/ on the drive.
    Install {
        /// Internal names of the apps, as `search` shows them.
        #[arg(required = true)]
        apps: Vec<String>,
        /// Root of the drive or SD card, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
    },
    /// Update apps on the drive. Without names, updates every app that has an update.
    Update {
        /// Folder names in apps/ or internal names.
        apps: Vec<String>,
        /// Root of the drive or SD card, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
    },
    /// Remove apps from apps/ on the drive.
    Remove {
        /// Folder names in apps/.
        #[arg(required = true)]
        apps: Vec<String>,
        /// Root of the drive or SD card, such as /Volumes/WII.
        #[arg(long)]
        drive: PathBuf,
    },
}

#[derive(Args)]
pub struct WiiloadArgs {
    /// The app: a .dol, .elf or zipped app (.zip).
    file: PathBuf,
    /// IP address or name of the Wii, optionally with a port (default 4299).
    #[arg(long)]
    host: String,
    /// Seconds to wait for the Wii.
    #[arg(long, default_value_t = 10)]
    timeout: u64,
    /// Arguments for the app, after `--`.
    #[arg(last = true)]
    args: Vec<String>,
}

#[derive(Args)]
pub struct CheatsArgs {
    /// Game IDs, such as RMCP01. Without IDs, every game on the drive.
    ids: Vec<String>,
    /// Root of the drive or SD card the loader starts from, such as /Volumes/WII.
    #[arg(long)]
    drive: PathBuf,
    /// Download again, replacing the .txt on the drive (and any edits in it).
    #[arg(long)]
    refresh: bool,
    /// List the codes with their numbers.
    #[arg(long)]
    list: bool,
    /// Write codes/ID6.gct with these codes: numbers from --list, such as 1,4,7, or `all` for
    /// every code that needs no values filled in. One game only.
    #[arg(long, value_name = "NUMBERS")]
    gct: Option<String>,
}

pub fn homebrew(args: HomebrewArgs) -> Result<ExitCode> {
    let http = Client::new(OSC_INTERVAL);
    match args.action {
        HomebrewAction::List { drive, offline, json } => {
            let apps = homebrew::installed(&drive)?;
            let catalog = if offline {
                None
            } else {
                match Catalog::fetch(&http) {
                    Ok(c) => Some(c),
                    Err(e) => {
                        eprintln!("note: cannot look up updates: {e}");
                        None
                    }
                }
            };
            let update = |a: &homebrew::InstalledApp| {
                catalog.as_ref().and_then(|c| homebrew::update_for(a, c)).map(|u| u.version.clone())
            };
            if json {
                let rows: Vec<_> = apps
                    .iter()
                    .map(|a| serde_json::json!({ "app": a, "update": update(a) }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(ExitCode::SUCCESS);
            }
            if apps.is_empty() {
                println!("No apps in {}", drive.join("apps").display());
            }
            for a in &apps {
                let name = a.meta.name.as_deref().unwrap_or(&a.folder);
                let version = a.meta.version.as_deref().unwrap_or("?");
                let note = match (&a.boot, update(a)) {
                    (None, _) => "  (no boot.dol or boot.elf)".to_string(),
                    (_, Some(v)) => format!("  update: {v}"),
                    _ => String::new(),
                };
                println!("{:<24} {:<32} {:<12}{note}", a.folder, name, version);
            }
            if catalog.is_some() {
                println!("{OSC_CREDIT}");
            }
            Ok(ExitCode::SUCCESS)
        }
        HomebrewAction::Search { query, category, json } => {
            let catalog = Catalog::fetch(&http)?;
            let found: Vec<_> = catalog
                .search(&query.join(" "))
                .into_iter()
                .filter(|a| category.as_ref().is_none_or(|c| a.category.eq_ignore_ascii_case(c)))
                .collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&found)?);
                return Ok(ExitCode::SUCCESS);
            }
            for a in &found {
                println!(
                    "{:<24} {:<32} {:<12} {:<10} {}",
                    a.slug, a.name, a.version, a.category, a.description.short
                );
            }
            println!("{} apps. {OSC_CREDIT}", found.len());
            Ok(ExitCode::SUCCESS)
        }
        HomebrewAction::Install { apps, drive } => {
            require_dir(&drive)?;
            let catalog = Catalog::fetch(&http)?;
            let mut failed = 0;
            for slug in &apps {
                let result = catalog
                    .find(slug)
                    .ok_or_else(|| homebrew::HomebrewError::UnknownApp(slug.clone()).into())
                    .and_then(|app| install_one(&http, &drive, app, Mode::Install));
                if let Err(e) = result {
                    failed += 1;
                    eprintln!("{slug}: {e:#}");
                }
            }
            println!("{OSC_CREDIT}");
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        HomebrewAction::Update { apps, drive } => {
            require_dir(&drive)?;
            let catalog = Catalog::fetch(&http)?;
            let installed = homebrew::installed(&drive)?;
            let mut todo = Vec::new();
            if apps.is_empty() {
                for a in &installed {
                    if let Some(app) = homebrew::update_for(a, &catalog) {
                        todo.push(app);
                    }
                }
                if todo.is_empty() {
                    println!("Every app is up to date.");
                }
            } else {
                for name in &apps {
                    let on_drive = installed.iter().find(|a| a.folder.eq_ignore_ascii_case(name));
                    let app = on_drive
                        .and_then(|a| catalog.for_folder(&a.folder))
                        .or_else(|| catalog.find(name));
                    match (on_drive, app) {
                        (Some(_), Some(app)) => todo.push(app),
                        (None, _) => bail!("{name} is not in {}", drive.join("apps").display()),
                        (Some(_), None) => bail!("{name} is not in the Open Shop Channel"),
                    }
                }
            }
            let mut failed = 0;
            for app in todo {
                if let Err(e) = install_one(&http, &drive, app, Mode::Update) {
                    failed += 1;
                    eprintln!("{}: {e:#}", app.slug);
                }
            }
            println!("{OSC_CREDIT}");
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        HomebrewAction::Remove { apps, drive } => {
            let mut failed = 0;
            for name in &apps {
                match homebrew::remove(&drive, name) {
                    Ok(path) => println!("removed {}", path.display()),
                    Err(e) => {
                        failed += 1;
                        eprintln!("{name}: {e}");
                    }
                }
            }
            Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
    }
}

fn install_one(http: &Client, drive: &Path, app: &homebrew::App, mode: Mode) -> Result<()> {
    let verb = if mode == Mode::Install { "installing" } else { "updating" };
    let download = app.assets.archive.size.map(|s| format!(", {}", size(s))).unwrap_or_default();
    println!("{} {} {} by {}{download}", verb, app.name, app.version, app.author);
    let report = homebrew::install(http, drive, app, mode)?;
    for dir in &report.app_dirs {
        println!("  {} (checked)", dir.display());
    }
    if !report.added.is_empty() {
        println!("  {} more files added outside apps/", report.added.len());
    }
    for kept in &report.kept {
        println!("  kept {} as it was", kept.display());
    }
    Ok(())
}

pub fn wiiload(args: WiiloadArgs, stop: &AtomicBool) -> Result<ExitCode> {
    let bar = bar("Sending");
    let report = wiiload::send(
        &args.host,
        &args.file,
        &args.args,
        Duration::from_secs(args.timeout.max(1)),
        &mut progress(&bar, stop),
    )
    .with_context(|| args.file.display().to_string())?;
    bar.finish_and_clear();
    println!(
        "sent {} ({}, {}{}) to the Homebrew Channel at {}",
        args.file.display(),
        report.kind,
        size(report.file_size),
        if report.compressed {
            format!(", {} compressed", size(report.sent))
        } else {
            String::new()
        },
        report.addr
    );
    Ok(ExitCode::SUCCESS)
}

pub fn cheats(args: CheatsArgs) -> Result<ExitCode> {
    require_dir(&args.drive)?;
    let ids: Vec<String> = if args.ids.is_empty() {
        let mut ids: Vec<String> =
            drive::list(&args.drive)?.into_iter().filter_map(|g| g.id).collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            bail!("no games in {}; name the game IDs", args.drive.join("wbfs").display());
        }
        ids
    } else {
        args.ids.iter().map(|i| cheats::check_id(i)).collect::<Result<_, _>>()?
    };
    if args.gct.is_some() && ids.len() != 1 {
        bail!("--gct works on one game at a time");
    }

    let http = Client::new(cheats::MIN_INTERVAL);
    let mut failed = 0;
    for id in &ids {
        let (what, file) = match cheats::fetch(&http, &args.drive, id, args.refresh) {
            Ok(r) => r,
            Err(CheatError::NotOnServer(_)) => {
                println!("{id}  no cheats on the server");
                continue;
            }
            Err(e) => {
                failed += 1;
                eprintln!("{id}: {e}");
                continue;
            }
        };
        let (verb, path) = match &what {
            Fetched::Downloaded(p) => ("saved to", p),
            Fetched::AlreadyThere(p) => ("already in", p),
        };
        println!(
            "{id}  {:<40} {:>4} codes, {verb} {}",
            file.title,
            file.codes.len(),
            path.display()
        );
        if args.list {
            for (i, c) in file.codes.iter().enumerate() {
                let fill = if c.needs_values() { "  (fill in values first)" } else { "" };
                println!("  {:>4}  {}{fill}", i + 1, c.name);
            }
        }
        if let Some(pick) = &args.gct {
            let numbers = if pick.trim().eq_ignore_ascii_case("all") {
                cheats::ready_codes(&file)
            } else {
                pick.split(',')
                    .map(|n| {
                        n.trim()
                            .parse::<usize>()
                            .with_context(|| format!("{n:?} is not a code number"))
                    })
                    .collect::<Result<Vec<_>>>()?
            };
            let gct = cheats::gct(&file, &numbers)?;
            let path = cheats::save_gct(&args.drive, id, &gct)?;
            println!("  {} codes written to {}", numbers.len(), path.display());
        }
    }
    println!("Cheats from GameHacking.org, through the codes.rc24.xyz mirror.");
    Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn require_dir(drive: &Path) -> Result<()> {
    if !drive.is_dir() {
        bail!("{} is not a folder", drive.display());
    }
    Ok(())
}
