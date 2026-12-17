//! The methods the app calls, one function each, with their JSON requests and answers.
//!
//! [`call`] takes a method name and a JSON request and returns the JSON answer. Requests are
//! decoded into the `*Request` structs below; answers are the core's own types where those
//! serialize well, and small structs of this module where the app needs a little more.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, UNIX_EPOCH},
};

use drawer_core::{
    Error, Progress,
    cheats::{self, CheatError, Fetched},
    config::{self, Config},
    convert::{self, ConvertOptions, OutputFormat},
    drive::{self, AddOptions, DriveGame},
    export,
    gametdb::{
        self, Database, FALLBACK_LANGUAGE, TitleInfo,
        covers::{self, CoverJob, CoverKind, CoverOutcome, Loader},
    },
    homebrew::{self, Catalog, HomebrewError, Mode},
    image::{self, GameInfo, Platform},
    layout::FAT32_PART_SIZE,
    manage::{self, CopyOptions, CopyStatus, Entry, RemoveMode},
    net::{Client, HttpError},
    region::{self, Region},
    verify::{self, VerifyOptions},
    wiiload::{self, WiiloadError},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// Runs one method. Never panics on bad input: every problem becomes an error answer.
pub fn call(method: &str, request: &str, progress: &mut Progress<'_>) -> String {
    let result = dispatch(method, request, progress);
    let answer = match result {
        Ok(value) => json!({ "ok": value }),
        Err(e) => json!({ "error": e }),
    };
    answer.to_string()
}

/// An error answer for a problem outside any method.
pub fn internal_error(message: &str) -> String {
    json!({ "error": Failure::new("internal", message) }).to_string()
}

/// What went wrong, as the app reads it: a stable `kind` to act on, a `message` to show, and
/// for some kinds the facts the app needs to say it in the user's language.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Failure {
    /// `cancelled`, `region_mismatch`, `already_on_drive`, `exists`, `verify_failed`,
    /// `not_a_disc`, `network`, `io`, `not_found`, `same_drive`, `bad_request`, `internal` or
    /// `other`.
    pub kind: String,
    /// The core's description, in English.
    pub message: String,
    /// Game ID, for `region_mismatch` and `already_on_drive`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Region of the game, for `region_mismatch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_region: Option<Region>,
    /// Region of the console, for `region_mismatch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub console_region: Option<Region>,
    /// The file or folder concerned, for `already_on_drive` and `exists`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

impl Failure {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Failure {
            kind: kind.to_string(),
            message: message.into(),
            id: None,
            game_region: None,
            console_region: None,
            path: None,
        }
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Failure::new("bad_request", message)
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        let message = e.to_string();
        match e {
            Error::Cancelled => Failure::new("cancelled", message),
            Error::RegionMismatch { id, game, console, .. } => Failure {
                id: Some(id),
                game_region: Some(game),
                console_region: Some(console),
                ..Failure::new("region_mismatch", message)
            },
            Error::AlreadyOnDrive { id, path } => Failure {
                id: Some(id),
                path: Some(path),
                ..Failure::new("already_on_drive", message)
            },
            Error::Exists(path) => Failure { path: Some(path), ..Failure::new("exists", message) },
            Error::VerifyFailed(_) => Failure::new("verify_failed", message),
            Error::NotADisc(_) | Error::Open { .. } => Failure::new("not_a_disc", message),
            Error::Network(_) => Failure::new("network", message),
            Error::Io(_) => Failure::new("io", message),
            Error::NotOnDrive(_) => Failure::new("not_found", message),
            Error::SameDrive(path) => {
                Failure { path: Some(path), ..Failure::new("same_drive", message) }
            }
            _ => Failure::new("other", message),
        }
    }
}

impl From<HttpError> for Failure {
    fn from(e: HttpError) -> Self {
        Failure::new("network", e.to_string())
    }
}

impl From<HomebrewError> for Failure {
    fn from(e: HomebrewError) -> Self {
        let kind = match &e {
            HomebrewError::Http(_) => "network",
            HomebrewError::Io(_) => "io",
            HomebrewError::NotInstalled(_) | HomebrewError::UnknownApp(_) => "not_found",
            HomebrewError::AlreadyInstalled { .. } => "exists",
            _ => "other",
        };
        Failure::new(kind, e.to_string())
    }
}

impl From<CheatError> for Failure {
    fn from(e: CheatError) -> Self {
        let kind = match &e {
            CheatError::Http(_) => "network",
            CheatError::Io(_) => "io",
            CheatError::NotOnServer(_) => "not_found",
            CheatError::BadId(_) => "bad_request",
            _ => "other",
        };
        Failure::new(kind, e.to_string())
    }
}

impl From<WiiloadError> for Failure {
    fn from(e: WiiloadError) -> Self {
        let kind = match &e {
            WiiloadError::Cancelled => "cancelled",
            WiiloadError::BadHost(_) | WiiloadError::Connect { .. } => "network",
            WiiloadError::Io(_) => "io",
            _ => "other",
        };
        Failure::new(kind, e.to_string())
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure::new("io", e.to_string())
    }
}

type Answer = Result<Value, Failure>;

fn dispatch(method: &str, request: &str, progress: &mut Progress<'_>) -> Answer {
    match method {
        "version" => Ok(json!({ "version": env!("CARGO_PKG_VERSION") })),
        "settings.load" => settings_load_in(&parse(request)?),
        "settings.save" => settings_save(parse(request)?),
        "drive.scan" => drive_scan(parse(request)?),
        "drive.check_add" => drive_check_add(parse(request)?),
        "drive.add" => drive_add(parse(request)?, progress),
        "drive.remove" => drive_remove(parse(request)?),
        "drive.rename" => drive_rename(parse(request)?),
        "drive.tidy" => drive_tidy(parse(request)?),
        "drive.export" => drive_export(parse(request)?),
        "source.compare" => source_compare(parse(request)?, progress),
        "source.list" => source_list(parse(request)?),
        "image.inspect" => image_inspect(parse(request)?),
        "convert" => convert_image(parse(request)?, progress),
        "verify" => verify_image(parse(request)?, progress),
        "covers.cached" => covers_cached(parse(request)?),
        "covers.to_drive" => covers_to_drive(parse(request)?, progress),
        "gametdb.status" => gametdb_status(&parse(request)?),
        "gametdb.update" => gametdb_update(&parse(request)?),
        "homebrew.installed" => homebrew_installed(parse(request)?),
        "homebrew.catalog" => homebrew_catalog(parse(request)?),
        "homebrew.install" => homebrew_install(parse(request)?),
        "homebrew.remove" => homebrew_remove(parse(request)?),
        "cheats.fetch" => cheats_fetch(parse(request)?),
        "cheats.save" => cheats_save(parse(request)?),
        "wiiload.send" => wiiload_send(parse(request)?, progress),
        _ => Err(Failure::bad_request(format!("unknown method {method}"))),
    }
}

fn parse<T: DeserializeOwned>(request: &str) -> Result<T, Failure> {
    serde_json::from_str(request).map_err(|e| Failure::bad_request(format!("request: {e}")))
}

fn to_value<T: Serialize>(value: T) -> Answer {
    serde_json::to_value(value).map_err(|e| Failure::new("internal", e.to_string()))
}

// ----------------------------------------------------------------------------------------------
// Settings

/// Where the settings and the caches are. Tests point them at a temporary folder.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Places {
    /// The settings file, when not the shared one.
    settings_file: Option<PathBuf>,
    /// The cache folder, when not the shared one.
    cache_dir: Option<PathBuf>,
}

impl Places {
    fn settings_file(&self) -> Result<PathBuf, Failure> {
        match &self.settings_file {
            Some(p) => Ok(p.clone()),
            None => Ok(config::path()?),
        }
    }

    fn load(&self) -> Result<Config, Failure> {
        Ok(config::load_from(&self.settings_file()?)?)
    }

    fn cache_dir(&self) -> Result<PathBuf, Failure> {
        match &self.cache_dir {
            Some(p) => Ok(p.clone()),
            None => {
                gametdb::default_cache_dir().ok_or_else(|| Failure::new("other", "HOME is not set"))
            }
        }
    }

    fn language(&self) -> Result<String, Failure> {
        Ok(self.load()?.language.unwrap_or_else(|| FALLBACK_LANGUAGE.to_string()))
    }

    /// The GameTDB titles of these games, or `None` when the database was never downloaded.
    fn titles<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Option<Database> {
        let only: HashSet<String> = ids.into_iter().map(str::to_string).collect();
        let cache = self.cache_dir().ok()?;
        // A damaged cache must not hide the games: then there are simply no GameTDB titles.
        gametdb::open_cached(&cache, Some(&only)).ok().flatten()
    }
}

#[derive(Debug, Serialize)]
struct SettingsAnswer {
    console: Option<Region>,
    language: Option<String>,
    path: PathBuf,
}

fn settings_load_in(places: &Places) -> Answer {
    let cfg = places.load()?;
    to_value(SettingsAnswer {
        console: cfg.console,
        language: cfg.language,
        path: places.settings_file()?,
    })
}

#[derive(Debug, Deserialize)]
struct SettingsRequest {
    console: Option<Region>,
    language: Option<String>,
    #[serde(flatten)]
    places: Places,
}

fn settings_save(r: SettingsRequest) -> Answer {
    let language = match r.language.as_deref() {
        None => None,
        Some(code) => config::parse_language(code)?,
    };
    let path = r.places.settings_file()?;
    config::save_to(&path, &Config { console: r.console, language })?;
    settings_load_in(&r.places)
}

// ----------------------------------------------------------------------------------------------
// The drive

#[derive(Debug, Deserialize)]
struct DriveRequest {
    drive: PathBuf,
    #[serde(flatten)]
    places: Places,
}

/// A game on the drive, as the library shows it.
#[derive(Debug, Serialize)]
struct LibraryGame {
    #[serde(flatten)]
    entry: Entry,
    /// The title to show: GameTDB's in the user's language when known, else the disc's.
    display_title: String,
    /// What GameTDB knows, when the database is there.
    gametdb: Option<TitleInfo>,
}

#[derive(Debug, Serialize)]
struct ScanAnswer {
    games: Vec<LibraryGame>,
    /// Bytes on the volume.
    total_bytes: Option<u64>,
    /// Bytes free on the volume.
    free_bytes: Option<u64>,
    /// Bytes used by the games.
    games_bytes: u64,
    /// Bytes used by `apps/`.
    homebrew_bytes: u64,
    /// Whether the GameTDB database is downloaded.
    has_gametdb: bool,
}

fn drive_scan(r: DriveRequest) -> Answer {
    require_dir(&r.drive)?;
    let entries = manage::scan(&r.drive)?;
    let games_bytes = entries.iter().map(|e| e.size).sum();
    let games = library_games(entries, &r.places)?;
    let (total_bytes, free_bytes) = volume_space(&r.drive);
    to_value(ScanAnswer {
        games,
        total_bytes,
        free_bytes,
        games_bytes,
        homebrew_bytes: folder_size(&r.drive.join("apps")),
        has_gametdb: r.places.cache_dir().is_ok_and(|c| gametdb::database_path(&c).is_file()),
    })
}

/// The games with the title to show and what GameTDB knows, sorted by that title.
fn library_games(entries: Vec<Entry>, places: &Places) -> Result<Vec<LibraryGame>, Failure> {
    let ids: Vec<&str> = entries.iter().filter_map(|e| e.id.as_deref()).collect();
    let db = places.titles(ids);
    let language = places.language()?;
    let mut games: Vec<LibraryGame> = entries
        .into_iter()
        .map(|entry| {
            let tdb = entry.id.as_deref().and_then(|id| db.as_ref()?.get(id)).cloned();
            let display_title = match &tdb {
                Some(t) => t.title(&language).to_string(),
                None => entry
                    .title
                    .clone()
                    .or_else(|| entry.id.clone())
                    .unwrap_or_else(|| file_name(&entry.path)),
            };
            LibraryGame { entry, display_title, gametdb: tdb }
        })
        .collect();
    games.sort_by_cached_key(|g| (g.display_title.to_lowercase(), g.entry.disc_number));
    Ok(games)
}

// ----------------------------------------------------------------------------------------------
// A source folder

#[derive(Debug, Deserialize)]
struct SourceRequest {
    /// The folder on the Mac with the user's own disc images.
    source: PathBuf,
    drive: PathBuf,
    #[serde(flatten)]
    places: Places,
}

/// A game in the source folder and what adding it to the drive would do.
#[derive(Debug, Serialize)]
struct SourceItem {
    game: LibraryGame,
    /// `to_copy`, `already_there`, `other_copy_there` or `skipped`, with `existing` (the copy
    /// on the drive) or `reason` as the core gives them.
    #[serde(flatten)]
    status: CopyStatus,
}

#[derive(Debug, Serialize)]
struct SourceAnswer {
    items: Vec<SourceItem>,
    /// The games on the drive that are not in the source folder.
    drive_only: Vec<LibraryGame>,
    /// Bytes free on the drive.
    free_bytes: Option<u64>,
}

/// Holds the source folder against the drive. A game counts as there when the drive has the
/// same disc in the same revision, in any format: reading every disc to compare would take far
/// too long for a whole folder. Progress counts the games found in the folder.
fn source_compare(r: SourceRequest, progress: &mut Progress<'_>) -> Answer {
    require_dir(&r.source)?;
    require_dir(&r.drive)?;
    let options = CopyOptions { match_revision: true, ..CopyOptions::default() };
    let cmp =
        manage::compare_source(std::slice::from_ref(&r.source), &r.drive, &options, progress)?;
    let (entries, statuses): (Vec<Entry>, Vec<CopyStatus>) =
        cmp.items.into_iter().map(|i| (i.source, i.status)).unzip();
    let mut by_path: std::collections::HashMap<PathBuf, CopyStatus> =
        entries.iter().map(|e| e.path.clone()).zip(statuses).collect();
    let items = library_games(entries, &r.places)?
        .into_iter()
        .filter_map(|game| {
            let status = by_path.remove(&game.entry.path)?;
            Some(SourceItem { game, status })
        })
        .collect();
    to_value(SourceAnswer {
        items,
        drive_only: library_games(cmp.drive_only, &r.places)?,
        free_bytes: volume_space(&r.drive).1,
    })
}

/// A source folder on its own, while no drive is connected.
#[derive(Debug, Deserialize)]
struct SourceListRequest {
    /// The folder on the Mac with the user's own disc images.
    source: PathBuf,
    #[serde(flatten)]
    places: Places,
}

/// The games in the source folder, with their titles, before there is a drive to hold them
/// against.
fn source_list(r: SourceListRequest) -> Answer {
    require_dir(&r.source)?;
    let entries = manage::list_source(std::slice::from_ref(&r.source))?;
    to_value(library_games(entries, &r.places)?)
}

fn require_dir(path: &Path) -> Result<(), Failure> {
    if path.is_dir() {
        Ok(())
    } else {
        Err(Failure {
            path: Some(path.to_path_buf()),
            ..Failure::new("not_found", format!("{} is not a folder", path.display()))
        })
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Size and free space of the volume that holds `path`.
fn volume_space(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return (None, None) };
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c` is a valid NUL-terminated path and `stat` points to writable memory of the
    // right size; statvfs fills it completely when it returns 0.
    if unsafe { libc::statvfs(c.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return (None, None);
    }
    // SAFETY: statvfs returned 0, so `stat` is initialised.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    let block = stat.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    (Some(stat.f_blocks as u64 * block), Some(stat.f_bavail as u64 * block))
}

/// Bytes of every file under `dir`, without following links. A missing folder is 0.
fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

#[derive(Debug, Deserialize)]
struct AddRequest {
    source: PathBuf,
    drive: PathBuf,
    /// Region of the user's Wii; `None` skips the region check.
    console: Option<Region>,
    #[serde(default)]
    allow_other_region: bool,
    #[serde(default)]
    remove_update_partition: bool,
    #[serde(flatten)]
    places: Places,
}

/// What adding a file would do, before anything is written.
#[derive(Debug, Serialize)]
struct CheckAnswer {
    /// The game, when the file is a disc.
    info: Option<GameInfo>,
    display_title: Option<String>,
    /// Whether the game's region differs from the console's (never for GameCube).
    other_region: bool,
    /// What stops the game from being added, if anything.
    problem: Option<Failure>,
}

fn drive_check_add(r: AddRequest) -> Answer {
    require_dir(&r.drive)?;
    let info = match image::inspect(&r.source) {
        Ok(info) => info,
        Err(e) => {
            return to_value(CheckAnswer {
                info: None,
                display_title: None,
                other_region: false,
                problem: Some(e.into()),
            });
        }
    };
    let other_region = info.platform == Platform::Wii
        && r.console.is_some_and(|c| !region::plays_on(c, info.region));
    // The region is reported apart from the other problems, so the app can warn and still add.
    let options = AddOptions {
        console: r.console,
        allow_other_region: true,
        remove_update_partition: r.remove_update_partition,
    };
    let problem = match info.platform {
        Platform::GameCube => manage::check_add_gamecube(&r.source, &r.drive).err(),
        Platform::Wii => drive::check_add(&r.source, &r.drive, &options).err(),
    }
    .map(Failure::from);
    let problem = problem.or_else(|| {
        (other_region && !r.allow_other_region).then(|| {
            Failure::from(Error::RegionMismatch {
                title: info.title.clone(),
                id: info.id.clone(),
                game: info.region.or(r.console).unwrap_or(Region::Pal),
                console: r.console.unwrap_or(Region::Pal),
            })
        })
    });
    let display_title = Some(title_for(&r.places, &info));
    to_value(CheckAnswer { info: Some(info), display_title, other_region, problem })
}

fn title_for(places: &Places, info: &GameInfo) -> String {
    let language = places.language().unwrap_or_else(|_| FALLBACK_LANGUAGE.to_string());
    places
        .titles([info.id.as_str()])
        .and_then(|db| db.get(&info.id).map(|t| t.title(&language).to_string()))
        .unwrap_or_else(|| info.title.clone())
}

#[derive(Debug, Serialize)]
struct AddAnswer {
    info: GameInfo,
    files: Vec<PathBuf>,
    bytes_written: u64,
    /// How the written game matches the source: `exact`, `same_content`, `hash_trees`, or
    /// `copy` for a GameCube game, which is compared byte for byte.
    matched: Value,
}

fn drive_add(r: AddRequest, progress: &mut Progress<'_>) -> Answer {
    require_dir(&r.drive)?;
    if image::inspect(&r.source)?.platform == Platform::GameCube {
        let added = manage::add_gamecube(&r.source, &r.drive, progress)?;
        return to_value(AddAnswer {
            info: added.info,
            files: vec![added.file],
            bytes_written: added.bytes_written,
            matched: json!({ "kind": "exact" }),
        });
    }
    let options = AddOptions {
        console: r.console,
        allow_other_region: r.allow_other_region,
        remove_update_partition: r.remove_update_partition,
    };
    let added = drive::add(&r.source, &r.drive, &options, progress)?;
    to_value(AddAnswer {
        info: added.info,
        files: added.files,
        bytes_written: added.bytes_written,
        matched: to_value(added.matched)?,
    })
}

#[derive(Debug, Deserialize)]
struct RemoveRequest {
    drive: PathBuf,
    /// The `path` of each game, as `drive.scan` gives it.
    paths: Vec<PathBuf>,
    #[serde(default)]
    permanent: bool,
}

fn drive_remove(r: RemoveRequest) -> Answer {
    require_dir(&r.drive)?;
    let chosen = entries_at(&r.drive, &r.paths)?;
    let mode = if r.permanent { RemoveMode::Permanent } else { RemoveMode::Trash };
    to_value(manage::remove(&chosen, mode)?)
}

/// The games on the drive at these paths. Every path must be a game.
fn entries_at(drive: &Path, paths: &[PathBuf]) -> Result<Vec<Entry>, Failure> {
    if paths.is_empty() {
        return Err(Failure::bad_request("no games given"));
    }
    let entries = manage::scan(drive)?;
    paths
        .iter()
        .map(|p| {
            entries
                .iter()
                .find(|e| &e.path == p)
                .cloned()
                .ok_or_else(|| Failure::from(Error::NotOnDrive(p.display().to_string())))
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct RenameRequest {
    drive: PathBuf,
    /// The `path` of the game, as `drive.scan` gives it.
    path: PathBuf,
    /// The new title; `None` uses the disc's own title.
    title: Option<String>,
}

#[derive(Debug, Serialize)]
struct RenameAnswer {
    /// Whether anything changed; `false` when the game already had that name.
    renamed: bool,
    left_behind: Vec<PathBuf>,
}

fn drive_rename(r: RenameRequest) -> Answer {
    require_dir(&r.drive)?;
    let title = r.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let query = r.path.to_string_lossy();
    let Some(fix) = manage::plan_rename(&r.drive, &query, title)? else {
        return to_value(RenameAnswer { renamed: false, left_behind: Vec::new() });
    };
    let applied = manage::apply(&fix)?;
    to_value(RenameAnswer { renamed: true, left_behind: applied.left_behind })
}

#[derive(Debug, Deserialize)]
struct TidyRequest {
    drive: PathBuf,
    /// Carry the plan out; otherwise only show it.
    #[serde(default)]
    apply: bool,
}

#[derive(Debug, Serialize)]
struct TidyAnswer {
    plan: manage::TidyPlan,
    /// When applied: per fix, in plan order, `null` when it worked or why it did not.
    results: Vec<Option<String>>,
    left_behind: Vec<PathBuf>,
}

fn drive_tidy(r: TidyRequest) -> Answer {
    require_dir(&r.drive)?;
    let plan = manage::plan_tidy(&r.drive)?;
    let mut results = Vec::new();
    let mut left_behind = Vec::new();
    if r.apply {
        for fix in &plan.fixes {
            match manage::apply(fix) {
                Ok(applied) => {
                    left_behind.extend(applied.left_behind);
                    results.push(None);
                }
                Err(e) => results.push(Some(e.to_string())),
            }
        }
    }
    to_value(TidyAnswer { plan, results, left_behind })
}

#[derive(Debug, Deserialize)]
struct ExportRequest {
    drive: PathBuf,
    /// `csv` or `html`.
    format: String,
    #[serde(flatten)]
    places: Places,
}

fn drive_export(r: ExportRequest) -> Answer {
    require_dir(&r.drive)?;
    let mut games: Vec<DriveGame> = drive::list(&r.drive)?;
    games.extend(manage::list_gamecube(&r.drive)?);
    let ids: Vec<&str> = games
        .iter()
        .filter_map(|g| g.info.as_ref().ok().map(|i| i.id.as_str()).or(g.id.as_deref()))
        .collect();
    let db = r.places.titles(ids);
    let language = r.places.language()?;
    let rows = export::rows(&games, &r.drive, |id| {
        db.as_ref().and_then(|db| db.get(id)).map(|t| t.title(&language).to_string())
    });
    let text = match r.format.as_str() {
        "csv" => export::to_csv(&rows),
        "html" => export::to_html(&rows),
        other => return Err(Failure::bad_request(format!("unknown export format {other}"))),
    };
    to_value(json!({ "text": text }))
}

// ----------------------------------------------------------------------------------------------
// Images

#[derive(Debug, Deserialize)]
struct PathRequest {
    path: PathBuf,
    #[serde(flatten)]
    places: Places,
}

fn image_inspect(r: PathRequest) -> Answer {
    let info = image::inspect(&r.path)?;
    let display_title = title_for(&r.places, &info);
    to_value(json!({ "info": info, "display_title": display_title }))
}

#[derive(Debug, Deserialize)]
struct ConvertRequest {
    source: PathBuf,
    destination: PathBuf,
    /// `iso`, `wbfs`, `rvz`, `wia`, `ciso` or `gcz`.
    format: String,
    #[serde(default)]
    split: bool,
    #[serde(default)]
    remove_update_partition: bool,
}

fn output_format(name: &str) -> Result<OutputFormat, Failure> {
    OutputFormat::ALL
        .into_iter()
        .find(|f| f.extension().eq_ignore_ascii_case(name))
        .ok_or_else(|| Failure::bad_request(format!("unknown format {name}")))
}

fn convert_image(r: ConvertRequest, progress: &mut Progress<'_>) -> Answer {
    let options = ConvertOptions {
        format: output_format(&r.format)?,
        split: r.split.then_some(FAT32_PART_SIZE),
        remove_update_partition: r.remove_update_partition,
        compression: None,
    };
    to_value(convert::convert(&r.source, &r.destination, &options, progress)?)
}

#[derive(Debug, Serialize)]
struct VerifyAnswer {
    ok: bool,
    report: verify::VerifyReport,
}

fn verify_image(r: PathRequest, progress: &mut Progress<'_>) -> Answer {
    let report = verify::verify(&r.path, &VerifyOptions::default(), None, progress)?;
    to_value(VerifyAnswer { ok: report.is_ok(), report })
}

// ----------------------------------------------------------------------------------------------
// GameTDB: titles and covers

fn client(slot: &'static OnceLock<Client>, interval: Duration) -> &'static Client {
    slot.get_or_init(|| Client::new(interval))
}

static COVER_CLIENT: OnceLock<Client> = OnceLock::new();
static CHEAT_CLIENT: OnceLock<Client> = OnceLock::new();
static SHOP_CLIENT: OnceLock<Client> = OnceLock::new();

/// Pause between two requests to the Open Shop Channel, as the command uses.
const SHOP_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Deserialize)]
struct CoverRequest {
    id: String,
    /// Fetch from GameTDB when the cover is not cached yet.
    #[serde(default)]
    download: bool,
    #[serde(flatten)]
    places: Places,
}

/// The cover the app shows for a game, cached in `<cache>/covers/2d/ID6.png`. Not found on
/// GameTDB gives `path: null`; the app then draws its own placeholder.
fn covers_cached(r: CoverRequest) -> Answer {
    if !drawer_core::layout::is_valid_game_id(&r.id) {
        return Err(Failure::bad_request(format!("{} is no game ID", r.id)));
    }
    let target = r.places.cache_dir()?.join("covers/2d").join(format!("{}.png", r.id));
    if target.is_file() {
        return to_value(json!({ "path": target }));
    }
    if !r.download {
        return to_value(json!({ "path": null }));
    }
    let job = CoverJob { id: r.id.clone(), kind: CoverKind::Box2d, targets: vec![target.clone()] };
    match covers::fetch_cover(&job, &r.places.language()?, client(&COVER_CLIENT, covers::INTERVAL))?
    {
        CoverOutcome::Saved { .. } => to_value(json!({ "path": target })),
        CoverOutcome::NotFound => to_value(json!({ "path": null })),
    }
}

#[derive(Debug, Deserialize)]
struct CoversToDriveRequest {
    drive: PathBuf,
    /// Game IDs; every game on the drive when empty.
    #[serde(default)]
    ids: Vec<String>,
    /// `usbloader-gx`, `wiiflow` or both.
    loaders: Vec<String>,
    #[serde(flatten)]
    places: Places,
}

#[derive(Debug, Default, Serialize)]
struct CoversAnswer {
    saved: usize,
    not_found: usize,
    present: usize,
    failed: Vec<String>,
}

fn loader(name: &str) -> Result<Loader, Failure> {
    match name {
        "usbloader-gx" => Ok(Loader::UsbLoaderGx),
        "wiiflow" => Ok(Loader::WiiFlow),
        other => Err(Failure::bad_request(format!("unknown loader {other}"))),
    }
}

/// Puts the covers the loaders show on the drive, as `drawer covers` does: the 2D, 3D, disc and
/// full covers USB Loader GX shows, and the 2D and full covers of WiiFlow. Progress counts covers.
fn covers_to_drive(r: CoversToDriveRequest, progress: &mut Progress<'_>) -> Answer {
    require_dir(&r.drive)?;
    let loaders = r.loaders.iter().map(|l| loader(l)).collect::<Result<Vec<_>, _>>()?;
    let ids = if r.ids.is_empty() {
        manage::scan(&r.drive)?.into_iter().filter_map(|e| e.id).collect()
    } else {
        r.ids.clone()
    };
    let plan = covers::plan(&r.drive, &ids, &loaders, &CoverKind::ALL);
    let language = r.places.language()?;
    let http = client(&COVER_CLIENT, covers::INTERVAL);
    let total = plan.jobs.len() as u64;
    let mut answer = CoversAnswer { present: plan.present, ..CoversAnswer::default() };
    for (done, job) in plan.jobs.iter().enumerate() {
        if !progress(done as u64, total) {
            return Err(Error::Cancelled.into());
        }
        match covers::fetch_cover(job, &language, http) {
            Ok(CoverOutcome::Saved { .. }) => answer.saved += 1,
            Ok(CoverOutcome::NotFound) => answer.not_found += 1,
            Err(e) => answer.failed.push(format!("{} ({}): {e}", job.id, job.kind)),
        }
    }
    progress(total, total);
    to_value(answer)
}

fn gametdb_status(places: &Places) -> Answer {
    let cache = places.cache_dir()?;
    let at = gametdb::cached_at(&cache)
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    to_value(json!({ "downloaded_at": at, "path": gametdb::database_path(&cache) }))
}

fn gametdb_update(places: &Places) -> Answer {
    let cache = places.cache_dir()?;
    to_value(gametdb::update(client(&COVER_CLIENT, covers::INTERVAL), &cache)?)
}

// ----------------------------------------------------------------------------------------------
// Homebrew

/// The catalog of this run, so switching tabs does not download it again.
static CATALOG: Mutex<Option<Catalog>> = Mutex::new(None);

fn catalog(refresh: bool) -> Result<Catalog, Failure> {
    let mut cached = CATALOG.lock().unwrap_or_else(|e| e.into_inner());
    if refresh || cached.is_none() {
        *cached = Some(Catalog::fetch(client(&SHOP_CLIENT, SHOP_INTERVAL))?);
    }
    Ok(cached.clone().unwrap_or_default())
}

fn cached_catalog() -> Option<Catalog> {
    CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[derive(Debug, Serialize)]
struct InstalledAnswer {
    #[serde(flatten)]
    app: homebrew::InstalledApp,
    /// The version in the catalog, when it differs from the one on the drive.
    update: Option<String>,
    /// The catalog's name for the app, when it is in the catalog.
    slug: Option<String>,
}

fn homebrew_installed(r: DriveRequest) -> Answer {
    require_dir(&r.drive)?;
    let apps = homebrew::installed(&r.drive)?;
    let catalog = cached_catalog();
    let out: Vec<InstalledAnswer> = apps
        .into_iter()
        .map(|app| {
            let update = catalog
                .as_ref()
                .and_then(|c| homebrew::update_for(&app, c))
                .map(|u| u.version.clone());
            let slug =
                catalog.as_ref().and_then(|c| c.for_folder(&app.folder)).map(|a| a.slug.clone());
            InstalledAnswer { app, update, slug }
        })
        .collect();
    to_value(out)
}

#[derive(Debug, Deserialize)]
struct CatalogRequest {
    #[serde(default)]
    refresh: bool,
}

fn homebrew_catalog(r: CatalogRequest) -> Answer {
    to_value(catalog(r.refresh)?)
}

#[derive(Debug, Deserialize)]
struct InstallRequest {
    drive: PathBuf,
    slug: String,
    /// Replace the app folder that is there.
    #[serde(default)]
    update: bool,
}

fn homebrew_install(r: InstallRequest) -> Answer {
    require_dir(&r.drive)?;
    let catalog = catalog(false)?;
    let app = catalog.find(&r.slug).ok_or_else(|| HomebrewError::UnknownApp(r.slug.clone()))?;
    let mode = if r.update { Mode::Update } else { Mode::Install };
    to_value(homebrew::install(client(&SHOP_CLIENT, SHOP_INTERVAL), &r.drive, app, mode)?)
}

#[derive(Debug, Deserialize)]
struct HomebrewRemoveRequest {
    drive: PathBuf,
    folder: String,
}

fn homebrew_remove(r: HomebrewRemoveRequest) -> Answer {
    require_dir(&r.drive)?;
    to_value(json!({ "path": homebrew::remove(&r.drive, &r.folder)? }))
}

// ----------------------------------------------------------------------------------------------
// Cheats

#[derive(Debug, Deserialize)]
struct CheatsRequest {
    drive: PathBuf,
    id: String,
    /// Download again, replacing the `.txt` on the drive.
    #[serde(default)]
    refresh: bool,
    /// Only read what is on the drive; never download.
    #[serde(default)]
    local_only: bool,
}

#[derive(Debug, Serialize)]
struct CheatCode {
    number: usize,
    name: String,
    lines: Vec<String>,
    notes: Vec<String>,
    /// The code has values to fill in, so it cannot go into a `.gct` as it is.
    needs_values: bool,
}

#[derive(Debug, Serialize)]
struct CheatsAnswer {
    /// `downloaded`, `on_drive`, or `none` when `local_only` found no file.
    source: &'static str,
    txt_path: PathBuf,
    gct_path: PathBuf,
    title: String,
    codes: Vec<CheatCode>,
}

fn cheats_fetch(r: CheatsRequest) -> Answer {
    require_dir(&r.drive)?;
    let id = cheats::check_id(&r.id)?;
    let txt_path = cheats::txt_path(&r.drive, &id);
    let gct_path = cheats::gct_path(&r.drive, &id);
    if r.local_only && !txt_path.is_file() {
        return to_value(CheatsAnswer {
            source: "none",
            txt_path,
            gct_path,
            title: String::new(),
            codes: Vec::new(),
        });
    }
    let (source, file) = if r.local_only {
        ("on_drive", cheats::parse(&String::from_utf8_lossy(&fs::read(&txt_path)?))?)
    } else {
        let (fetched, file) =
            cheats::fetch(client(&CHEAT_CLIENT, cheats::MIN_INTERVAL), &r.drive, &id, r.refresh)?;
        let source = match fetched {
            Fetched::Downloaded(_) => "downloaded",
            Fetched::AlreadyThere(_) => "on_drive",
        };
        (source, file)
    };
    let codes = file
        .codes
        .iter()
        .enumerate()
        .map(|(i, c)| CheatCode {
            number: i + 1,
            name: c.name.clone(),
            lines: c.lines.clone(),
            notes: c.notes.clone(),
            needs_values: c.needs_values(),
        })
        .collect();
    to_value(CheatsAnswer { source, txt_path, gct_path, title: file.title, codes })
}

#[derive(Debug, Deserialize)]
struct CheatsSaveRequest {
    drive: PathBuf,
    id: String,
    /// Code numbers, from 1, as `cheats.fetch` gives them.
    picked: Vec<usize>,
}

fn cheats_save(r: CheatsSaveRequest) -> Answer {
    require_dir(&r.drive)?;
    let id = cheats::check_id(&r.id)?;
    let text = fs::read(cheats::txt_path(&r.drive, &id))?;
    let file = cheats::parse(&String::from_utf8_lossy(&text))?;
    let gct = cheats::gct(&file, &r.picked)?;
    to_value(json!({ "path": cheats::save_gct(&r.drive, &id, &gct)? }))
}

// ----------------------------------------------------------------------------------------------
// Wiiload

#[derive(Debug, Deserialize)]
struct WiiloadRequest {
    host: String,
    file: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    /// Seconds to wait for the connection; 10 when not given.
    timeout: Option<u64>,
}

fn wiiload_send(r: WiiloadRequest, progress: &mut Progress<'_>) -> Answer {
    let timeout = Duration::from_secs(r.timeout.unwrap_or(10).max(1));
    let report = wiiload::send(&r.host, &r.file, &r.args, timeout, progress)?;
    to_value(json!({
        "address": report.addr.to_string(),
        "kind": report.kind.to_string(),
        "file_size": report.file_size,
        "sent": report.sent,
        "compressed": report.compressed,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const DISC_SIZE: usize = 4 * 1024 * 1024;
    const GAME_ID: &str = "GDTP01";
    const TITLE: &str = "Drawer Test Disc";

    fn put_u32(buf: &mut [u8], at: usize, v: u32) {
        buf[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }

    /// A small made-up GameCube disc: a valid header, boot data, an empty main program and one
    /// file of pseudo-random bytes. The same disc the core's tests use.
    pub(crate) fn gamecube_disc() -> Vec<u8> {
        const DOL_OFFSET: usize = 0x10000;
        const FST_OFFSET: usize = 0x11000;
        const FILE_OFFSET: usize = 0x20000;
        const FILE_SIZE: usize = 0x180000;
        let mut d = vec![0u8; DISC_SIZE];
        d[0..6].copy_from_slice(GAME_ID.as_bytes());
        put_u32(&mut d, 0x1C, 0xC233_9F3D);
        d[0x20..0x20 + TITLE.len()].copy_from_slice(TITLE.as_bytes());
        let names = b"data.bin\0";
        let fst_size = 2 * 12 + names.len();
        put_u32(&mut d, 0x420, DOL_OFFSET as u32);
        put_u32(&mut d, 0x424, FST_OFFSET as u32);
        put_u32(&mut d, 0x428, fst_size as u32);
        put_u32(&mut d, 0x42C, fst_size as u32);
        d[0x2440..0x2450].copy_from_slice(b"2026/12/12\0\0\0\0\0\0");
        put_u32(&mut d, 0x2450, 0x8120_0000);
        put_u32(&mut d, FST_OFFSET, 0x0100_0000);
        put_u32(&mut d, FST_OFFSET + 8, 2);
        put_u32(&mut d, FST_OFFSET + 12, 0);
        put_u32(&mut d, FST_OFFSET + 16, FILE_OFFSET as u32);
        put_u32(&mut d, FST_OFFSET + 20, FILE_SIZE as u32);
        d[FST_OFFSET + 24..FST_OFFSET + 24 + names.len()].copy_from_slice(names);
        let mut x: u32 = 7u32.wrapping_mul(2_654_435_761).wrapping_add(1);
        for b in &mut d[FILE_OFFSET..FILE_OFFSET + FILE_SIZE] {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        d
    }

    struct Sandbox {
        dir: tempfile::TempDir,
    }

    impl Sandbox {
        fn new() -> Self {
            Sandbox { dir: tempfile::tempdir().unwrap() }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn drive(&self) -> PathBuf {
            let d = self.path("usb");
            fs::create_dir_all(&d).unwrap();
            d
        }

        /// Settings and caches in the sandbox, never the user's own.
        fn places(&self) -> Value {
            json!({
                "settings_file": self.path("settings/config.toml"),
                "cache_dir": self.path("cache"),
            })
        }

        fn request(&self, fields: Value) -> String {
            let mut v = self.places();
            for (k, val) in fields.as_object().unwrap() {
                v[k] = val.clone();
            }
            v.to_string()
        }

        fn call(&self, method: &str, fields: Value) -> Value {
            let answer = call(method, &self.request(fields), &mut |_, _| true);
            serde_json::from_str(&answer).unwrap()
        }
    }

    fn ok(v: &Value) -> &Value {
        assert!(v.get("error").is_none(), "unexpected error: {v}");
        &v["ok"]
    }

    #[test]
    fn bad_json_is_a_bad_request() {
        let v: Value =
            serde_json::from_str(&call("drive.scan", "{not json", &mut |_, _| true)).unwrap();
        assert_eq!(v["error"]["kind"], "bad_request");
    }

    #[test]
    fn settings_round_trip() {
        let s = Sandbox::new();
        let empty = s.call("settings.save", json!({ "console": null, "language": null }));
        assert_eq!(ok(&empty)["console"], Value::Null);
        let saved = s.call("settings.save", json!({ "console": "ntsc-u", "language": "nl" }));
        assert_eq!(ok(&saved)["console"], "ntsc-u");
        assert_eq!(ok(&saved)["language"], "NL");
        let text = fs::read_to_string(s.path("settings/config.toml")).unwrap();
        assert!(text.contains("ntsc-u"), "{text}");
        let loaded = s.call("settings.load", json!({}));
        assert_eq!(ok(&loaded)["console"], "ntsc-u", "settings.load reads the sandbox file");
        let bad = s.call("settings.save", json!({ "console": "pal", "language": "../x" }));
        assert_eq!(bad["error"]["kind"], "other");
    }

    #[test]
    fn scan_of_a_missing_folder_is_not_found() {
        let s = Sandbox::new();
        let v = s.call("drive.scan", json!({ "drive": s.path("nope") }));
        assert_eq!(v["error"]["kind"], "not_found");
    }

    #[test]
    fn empty_drive_has_no_games_and_reports_space() {
        let s = Sandbox::new();
        let v = s.call("drive.scan", json!({ "drive": s.drive() }));
        let answer = ok(&v);
        assert_eq!(answer["games"].as_array().unwrap().len(), 0);
        assert!(answer["total_bytes"].as_u64().unwrap() > 0);
        assert_eq!(answer["has_gametdb"], false);
    }

    #[test]
    fn gamecube_game_is_checked_added_listed_renamed_and_removed() {
        let s = Sandbox::new();
        let drive = s.drive();
        let src = s.path("game.iso");
        fs::write(&src, gamecube_disc()).unwrap();

        let check = s
            .call("drive.check_add", json!({ "source": src, "drive": drive, "console": "ntsc-u" }));
        let check = ok(&check);
        assert_eq!(check["info"]["id"], GAME_ID);
        assert_eq!(check["info"]["platform"], "gamecube");
        assert_eq!(check["other_region"], false, "Nintendont plays every region");
        assert_eq!(check["problem"], Value::Null);

        let added = s.call("drive.add", json!({ "source": src, "drive": drive }));
        let added = ok(&added);
        assert_eq!(added["matched"]["kind"], "exact");
        let file = PathBuf::from(added["files"][0].as_str().unwrap());
        assert!(file.ends_with(format!("games/{TITLE} [{GAME_ID}]/game.iso")), "{file:?}");

        let again = s.call("drive.check_add", json!({ "source": src, "drive": drive }));
        assert_eq!(ok(&again)["problem"]["kind"], "already_on_drive", "{again}");

        let scan = s.call("drive.scan", json!({ "drive": drive }));
        let games = ok(&scan)["games"].as_array().unwrap().clone();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0]["display_title"], TITLE);
        assert_eq!(games[0]["platform"], "gamecube");
        let path = games[0]["path"].clone();

        let renamed =
            s.call("drive.rename", json!({ "drive": drive, "path": path, "title": "Mine" }));
        assert_eq!(ok(&renamed)["renamed"], true);
        let scan = s.call("drive.scan", json!({ "drive": drive }));
        let path = ok(&scan)["games"][0]["path"].clone();
        assert!(path.as_str().unwrap().contains(&format!("Mine [{GAME_ID}]")), "{path}");

        let removed =
            s.call("drive.remove", json!({ "drive": drive, "paths": [path], "permanent": true }));
        assert_eq!(ok(&removed).as_array().unwrap().len(), 1);
        let scan = s.call("drive.scan", json!({ "drive": drive }));
        assert_eq!(ok(&scan)["games"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn a_source_folder_is_compared_with_the_drive() {
        let s = Sandbox::new();
        let drive = s.drive();
        let folder = s.path("Spellen");
        fs::create_dir_all(folder.join("Platform")).unwrap();
        fs::write(folder.join("Platform/game.iso"), gamecube_disc()).unwrap();
        let mut other = gamecube_disc();
        other[0..6].copy_from_slice(b"GDXP01");
        fs::write(s.path("other.iso"), other).unwrap();
        let added = s.call("drive.add", json!({ "source": s.path("other.iso"), "drive": drive }));
        ok(&added);

        let v = s.call("source.compare", json!({ "source": folder, "drive": drive }));
        let answer = ok(&v);
        let items = answer["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["status"], "to_copy");
        assert_eq!(items[0]["game"]["id"], GAME_ID);
        assert_eq!(items[0]["game"]["display_title"], TITLE);
        assert_eq!(answer["drive_only"][0]["id"], "GDXP01");
        assert!(answer["free_bytes"].as_u64().unwrap() > 0);

        let added = s.call(
            "drive.add",
            json!({ "source": folder.join("Platform/game.iso"), "drive": drive }),
        );
        ok(&added);
        let v = s.call("source.compare", json!({ "source": folder, "drive": drive }));
        let answer = ok(&v);
        assert_eq!(answer["items"][0]["status"], "already_there");
        assert!(answer["items"][0]["existing"].as_str().unwrap().contains(GAME_ID));

        let listed = s.call("source.list", json!({ "source": folder }));
        let games = ok(&listed).as_array().unwrap().clone();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0]["id"], GAME_ID);
        assert_eq!(games[0]["display_title"], TITLE);

        let same = s.call("source.compare", json!({ "source": drive, "drive": drive }));
        assert_eq!(same["error"]["kind"], "same_drive");
        let missing = s.call("source.compare", json!({ "source": s.path("nope"), "drive": drive }));
        assert_eq!(missing["error"]["kind"], "not_found");
    }

    #[test]
    fn removing_a_game_that_is_not_there_is_not_found() {
        let s = Sandbox::new();
        let drive = s.drive();
        let v =
            s.call("drive.remove", json!({ "drive": drive, "paths": [drive.join("wbfs/x.wbfs")] }));
        assert_eq!(v["error"]["kind"], "not_found");
    }

    #[test]
    fn unreadable_file_is_a_problem_not_an_error() {
        let s = Sandbox::new();
        let src = s.path("notes.iso");
        fs::write(&src, b"not a disc").unwrap();
        let v = s.call("drive.check_add", json!({ "source": src, "drive": s.drive() }));
        let answer = ok(&v);
        assert_eq!(answer["info"], Value::Null);
        assert_eq!(answer["problem"]["kind"], "not_a_disc");
    }

    #[test]
    fn convert_writes_and_checks() {
        let s = Sandbox::new();
        let src = s.path("game.iso");
        fs::write(&src, gamecube_disc()).unwrap();
        let dest = s.path("game.ciso");
        let v = s.call("convert", json!({ "source": src, "destination": dest, "format": "ciso" }));
        assert_eq!(ok(&v)["matched"]["kind"], "exact");
        assert!(dest.is_file());
        let again =
            s.call("convert", json!({ "source": src, "destination": dest, "format": "ciso" }));
        assert_eq!(again["error"]["kind"], "exists");
        let bad = s.call("convert", json!({ "source": src, "destination": dest, "format": "zip" }));
        assert_eq!(bad["error"]["kind"], "bad_request");
    }

    #[test]
    fn verify_a_gamecube_disc() {
        let s = Sandbox::new();
        let src = s.path("game.iso");
        fs::write(&src, gamecube_disc()).unwrap();
        let v = s.call("verify", json!({ "path": src }));
        assert_eq!(ok(&v)["ok"], true);
        assert_eq!(ok(&v)["report"]["info"]["id"], GAME_ID);
    }

    #[test]
    fn inspect_gives_the_display_title() {
        let s = Sandbox::new();
        let src = s.path("game.iso");
        fs::write(&src, gamecube_disc()).unwrap();
        let v = s.call("image.inspect", json!({ "path": src }));
        assert_eq!(ok(&v)["display_title"], TITLE);
        assert_eq!(ok(&v)["info"]["disc_size"], DISC_SIZE as u64);
    }

    #[test]
    fn tidy_plans_without_changing_anything() {
        let s = Sandbox::new();
        let drive = s.drive();
        fs::create_dir_all(drive.join("games")).unwrap();
        fs::write(drive.join("games/whatever.iso"), gamecube_disc()).unwrap();
        let v = s.call("drive.tidy", json!({ "drive": drive }));
        let answer = ok(&v);
        assert_eq!(answer["plan"]["fixes"].as_array().unwrap().len(), 1);
        assert!(answer["results"].as_array().unwrap().is_empty());
        assert!(drive.join("games/whatever.iso").is_file());
        let v = s.call("drive.tidy", json!({ "drive": drive, "apply": true }));
        assert_eq!(ok(&v)["results"][0], Value::Null);
        assert!(!drive.join("games/whatever.iso").exists());
    }

    #[test]
    fn export_as_csv() {
        let s = Sandbox::new();
        let drive = s.drive();
        let v = s.call("drive.export", json!({ "drive": drive, "format": "csv" }));
        assert!(ok(&v)["text"].as_str().unwrap().starts_with("id,title"));
        let v = s.call("drive.export", json!({ "drive": drive, "format": "pdf" }));
        assert_eq!(v["error"]["kind"], "bad_request");
    }

    #[test]
    fn cached_cover_without_download_is_null() {
        let s = Sandbox::new();
        let v = s.call("covers.cached", json!({ "id": GAME_ID }));
        assert_eq!(ok(&v)["path"], Value::Null);
        let png = s.path("cache/covers/2d").join(format!("{GAME_ID}.png"));
        fs::create_dir_all(png.parent().unwrap()).unwrap();
        fs::write(&png, b"\x89PNG\r\n\x1a\n").unwrap();
        let v = s.call("covers.cached", json!({ "id": GAME_ID }));
        assert_eq!(ok(&v)["path"], json!(png));
        let v = s.call("covers.cached", json!({ "id": "../../x" }));
        assert_eq!(v["error"]["kind"], "bad_request");
    }

    #[test]
    fn cheats_on_the_drive_are_read_and_saved() {
        let s = Sandbox::new();
        let drive = s.drive();
        let none =
            s.call("cheats.fetch", json!({ "drive": drive, "id": "RXXP01", "local_only": true }));
        assert_eq!(ok(&none)["source"], "none");
        fs::create_dir_all(drive.join("txtcodes")).unwrap();
        let txt = "RXXP01\nTest Game\n\nInfinite Lives\n04123456 00000063\n\nPick a level\n04123456 000000XX\n";
        fs::write(drive.join("txtcodes/RXXP01.txt"), txt).unwrap();
        let v =
            s.call("cheats.fetch", json!({ "drive": drive, "id": "rxxp01", "local_only": true }));
        let answer = ok(&v);
        assert_eq!(answer["source"], "on_drive");
        assert_eq!(answer["codes"][0]["needs_values"], false);
        assert_eq!(answer["codes"][1]["needs_values"], true);
        let saved = s.call("cheats.save", json!({ "drive": drive, "id": "RXXP01", "picked": [1] }));
        assert!(PathBuf::from(ok(&saved)["path"].as_str().unwrap()).is_file());
        let refused =
            s.call("cheats.save", json!({ "drive": drive, "id": "RXXP01", "picked": [2] }));
        assert_eq!(refused["error"]["kind"], "other");
    }

    #[test]
    fn homebrew_on_an_empty_drive() {
        let s = Sandbox::new();
        let v = s.call("homebrew.installed", json!({ "drive": s.drive() }));
        assert!(ok(&v).as_array().unwrap().is_empty());
        let v = s.call("homebrew.remove", json!({ "drive": s.drive(), "folder": "wiimc" }));
        assert_eq!(v["error"]["kind"], "not_found");
    }

    #[test]
    fn wiiload_refuses_a_file_that_is_no_app() {
        let s = Sandbox::new();
        let file = s.path("notes.txt");
        fs::write(&file, b"hello").unwrap();
        let v = s.call("wiiload.send", json!({ "host": "127.0.0.1", "file": file }));
        assert_eq!(v["error"]["kind"], "other");
    }

    /// The real Wii disc of the user, read only: checks that the app sees what the command sees.
    /// Run with DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-ffi -- --ignored
    #[test]
    #[ignore = "needs DRAWER_TEST_WII_IMAGE"]
    fn real_wii_image_is_inspected_and_checked_for_region() {
        let Some(image) = std::env::var_os("DRAWER_TEST_WII_IMAGE").map(PathBuf::from) else {
            panic!("set DRAWER_TEST_WII_IMAGE to a Wii image");
        };
        let s = Sandbox::new();
        let v = s.call("image.inspect", json!({ "path": image }));
        let info = &ok(&v)["info"];
        assert_eq!(info["platform"], "wii");
        let region: Region = serde_json::from_value(info["region"].clone()).unwrap();
        let other = Region::ALL.into_iter().find(|r| *r != region).unwrap();
        let v = s.call(
            "drive.check_add",
            json!({ "source": image, "drive": s.drive(), "console": other }),
        );
        let answer = ok(&v);
        assert_eq!(answer["other_region"], true);
        assert_eq!(answer["problem"]["kind"], "region_mismatch");
        let v = s.call(
            "drive.check_add",
            json!({ "source": image, "drive": s.drive(), "console": other, "allow_other_region": true }),
        );
        assert_eq!(ok(&v)["problem"], Value::Null);
    }
}
