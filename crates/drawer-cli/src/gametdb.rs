//! The GameTDB commands: the titles database, covers, and exported lists.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use drawer_core::{
    drive::{self, DriveGame},
    export,
    gametdb::{
        self, Database, FALLBACK_LANGUAGE, TitleInfo,
        covers::{self, CoverKind, CoverOutcome, Loader},
        http::{HttpFetcher, RateLimiter},
    },
    manage,
};

use crate::config;

#[derive(Subcommand)]
pub enum GametdbAction {
    /// Download the titles database from GameTDB (about 10 MB), or refresh it.
    Update,
    /// Show whether the database is downloaded, and how old it is.
    Status,
    /// Show what GameTDB knows about a game.
    Show {
        /// Game ID, such as RMGP01.
        id: String,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Output of `drawer list`.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ListFormat {
    /// A table for the terminal.
    Text,
    /// Comma-separated values, for a spreadsheet.
    Csv,
    /// A web page to share.
    Html,
    /// JSON with one object per game.
    Json,
}

/// Which loader's cover folders to fill.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LoaderArg {
    /// apps/usbloader_gx/images/
    UsbloaderGx,
    /// wiiflow/covers/ and wiiflow/boxcovers/
    Wiiflow,
    /// Both.
    Both,
}

impl LoaderArg {
    fn loaders(self) -> Vec<Loader> {
        match self {
            LoaderArg::UsbloaderGx => vec![Loader::UsbLoaderGx],
            LoaderArg::Wiiflow => vec![Loader::WiiFlow],
            LoaderArg::Both => vec![Loader::UsbLoaderGx, Loader::WiiFlow],
        }
    }
}

/// A kind of cover.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    /// Front of the box.
    #[value(name = "2d")]
    Box2d,
    /// The box in 3D.
    #[value(name = "3d")]
    Box3d,
    /// The disc label.
    Disc,
    /// Front, spine and back.
    Full,
}

impl From<KindArg> for CoverKind {
    fn from(k: KindArg) -> Self {
        match k {
            KindArg::Box2d => CoverKind::Box2d,
            KindArg::Box3d => CoverKind::Box3d,
            KindArg::Disc => CoverKind::Disc,
            KindArg::Full => CoverKind::Full,
        }
    }
}

fn cache_dir() -> Result<PathBuf> {
    gametdb::default_cache_dir().context("HOME is not set")
}

/// The user's title language, from the settings, or English.
pub fn language() -> Result<String> {
    Ok(config::load()?.language.unwrap_or_else(|| FALLBACK_LANGUAGE.to_string()))
}

/// The cached database with just these games, or `None` when it was never downloaded.
pub fn titles_for<'a>(ids: impl IntoIterator<Item = &'a str>) -> Result<Option<Database>> {
    let only: HashSet<String> = ids.into_iter().map(str::to_string).collect();
    Ok(gametdb::open_cached(&cache_dir()?, Some(&only))?)
}

/// The IDs of the games on a drive.
pub fn drive_ids(games: &[DriveGame]) -> Vec<String> {
    games
        .iter()
        .filter_map(|g| g.info.as_ref().ok().map(|i| i.id.clone()).or_else(|| g.id.clone()))
        .collect()
}

pub fn run_gametdb(action: GametdbAction) -> Result<ExitCode> {
    let cache = cache_dir()?;
    match action {
        GametdbAction::Update => {
            println!("Downloading {}", gametdb::DATABASE_URL);
            let report = gametdb::update(&mut HttpFetcher::new(), &cache)?;
            println!(
                "{} games, version {}, saved to {} ({})",
                report.games,
                report.version.as_deref().unwrap_or("unknown"),
                report.path.display(),
                export::human_size(report.bytes)
            );
        }
        GametdbAction::Status => match gametdb::open_cached(&cache, Some(&HashSet::new()))? {
            None => {
                println!("not downloaded yet: run `drawer gametdb update`");
                println!("cache folder: {}", cache.display());
            }
            Some(db) => {
                println!("{} games, version {}", db.total(), db.version().unwrap_or("unknown"));
                if let Some(age) = gametdb::cached_at(&cache)
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                {
                    println!("downloaded {} days ago", age.as_secs() / 86_400);
                }
                println!("file: {}", gametdb::database_path(&cache).display());
                println!("title language: {}", language()?);
            }
        },
        GametdbAction::Show { id, json } => {
            let id = id.to_ascii_uppercase();
            let Some(db) = titles_for([id.as_str()])? else {
                bail!("the GameTDB database is not downloaded: run `drawer gametdb update`");
            };
            let Some(game) = db.get(&id) else {
                bail!("{id} is not in the GameTDB database");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(game)?);
            } else {
                print_title_info(game, &language()?);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Prints what GameTDB knows about a game, indented for `info`.
pub fn print_title_info(g: &TitleInfo, language: &str) {
    println!("  {} [{}] (GameTDB)", g.title(language), g.id);
    let mut by = Vec::new();
    if let Some(d) = &g.developer {
        by.push(format!("developer {d}"));
    }
    if let Some(p) = &g.publisher {
        by.push(format!("publisher {p}"));
    }
    if let Some(d) = &g.date {
        by.push(format!("released {d}"));
    }
    if !by.is_empty() {
        println!("  {}", by.join(", "));
    }
    if !g.genres.is_empty() {
        println!("  genre: {}", g.genres.join(", "));
    }
    let mut play = Vec::new();
    if let Some(n) = g.players {
        play.push(format!("{n} player{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(n) = g.online_players {
        play.push(format!("{n} online"));
    }
    if !play.is_empty() {
        println!("  players: {}", play.join(", "));
    }
    if !g.controls.is_empty() {
        let controls: Vec<String> = g
            .controls
            .iter()
            .map(|c| if c.required { c.kind.clone() } else { format!("{} (optional)", c.kind) })
            .collect();
        println!("  controllers: {}", controls.join(", "));
    }
    if !g.ratings.is_empty() {
        let ratings: Vec<String> =
            g.ratings.iter().map(|r| format!("{} {}", r.board, r.value)).collect();
        println!("  rating: {}", ratings.join(", "));
    }
    if !g.languages.is_empty() {
        println!("  languages: {}", g.languages.join(", "));
    }
}

/// `drawer list --format csv|html|json`.
pub fn export_list(drive: &Path, format: ListFormat) -> Result<ExitCode> {
    let mut games = drive::list(drive)?;
    games.extend(manage::list_gamecube(drive)?);
    let ids = drive_ids(&games);
    let db = titles_for(ids.iter().map(String::as_str))?;
    let lang = language()?;
    let mut rows =
        export::rows(&games, drive, |id| db.as_ref()?.get(id).map(|t| t.title(&lang).to_string()));
    rows.sort_by_key(|r| (r.error.is_some(), r.title.to_lowercase()));
    match format {
        ListFormat::Csv => print!("{}", export::to_csv(&rows)),
        ListFormat::Html => print!("{}", export::to_html(&rows)),
        ListFormat::Json => println!("{}", serde_json::to_string_pretty(&rows)?),
        ListFormat::Text => unreachable!("the text list is printed by main"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Options of `drawer covers`.
pub struct CoversArgs {
    pub drive: PathBuf,
    pub to: Option<PathBuf>,
    pub loader: LoaderArg,
    pub kinds: Vec<KindArg>,
    pub dry_run: bool,
}

pub fn run_covers(args: CoversArgs, stop: &AtomicBool) -> Result<ExitCode> {
    if !args.drive.is_dir() {
        bail!("{} is not a folder", args.drive.display());
    }
    let root = args.to.clone().unwrap_or_else(|| args.drive.clone());
    if !root.is_dir() {
        bail!("{} is not a folder", root.display());
    }
    let games = drive::list(&args.drive)?;
    let ids = drive_ids(&games);
    if ids.is_empty() {
        println!("No games in {}", args.drive.join("wbfs").display());
        return Ok(ExitCode::SUCCESS);
    }
    let loaders = args.loader.loaders();
    let kinds: Vec<CoverKind> = if args.kinds.is_empty() {
        CoverKind::ALL.to_vec()
    } else {
        args.kinds.iter().map(|&k| k.into()).collect()
    };
    let plan = covers::plan(&root, &ids, &loaders, &kinds);
    let names: Vec<&str> = loaders.iter().map(|l| l.label()).collect();
    println!(
        "{} game{}, covers for {} in {}: {} to fetch, {} already there",
        ids.len(),
        if ids.len() == 1 { "" } else { "s" },
        names.join(" and "),
        root.display(),
        plan.jobs.len(),
        plan.present
    );
    if args.dry_run {
        for job in &plan.jobs {
            for t in &job.targets {
                println!("  {} {}: {}", job.id, job.kind, t.display());
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let lang = language()?;
    let mut fetch = HttpFetcher::new();
    let mut limiter = RateLimiter::new(RateLimiter::DEFAULT_INTERVAL);
    let (mut saved, mut missing, mut failed) = (0, 0, 0);
    for job in &plan.jobs {
        if stop.load(Ordering::SeqCst) {
            println!("stopped");
            break;
        }
        match covers::fetch_cover(job, &lang, &mut fetch, &mut limiter) {
            Ok(CoverOutcome::Saved { language, files }) => {
                saved += 1;
                println!("  {} {}: saved ({language}), {} file(s)", job.id, job.kind, files.len());
            }
            Ok(CoverOutcome::NotFound) => {
                missing += 1;
                println!("  {} {}: GameTDB has none", job.id, job.kind);
            }
            Err(e) => {
                failed += 1;
                eprintln!("  {} {}: {e}", job.id, job.kind);
            }
        }
    }
    println!("{saved} saved, {missing} not on GameTDB, {failed} failed");
    Ok(if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}
