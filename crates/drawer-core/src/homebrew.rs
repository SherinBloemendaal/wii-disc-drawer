//! Homebrew apps on the drive, from the Open Shop Channel.
//!
//! The [Open Shop Channel](https://oscwii.org) publishes its list of Wii homebrew apps through
//! the documented API of its Repository Manager (`/api/v4/contents`). Each app comes as a zip
//! that unpacks at the root of the SD card or USB drive, with the app itself in
//! `apps/<name>/` (`boot.dol` or `boot.elf`, `meta.xml` and `icon.png`), where the Homebrew
//! Channel finds it.
//!
//! An install is checked and all or nothing: the zip must have the size and MD5 the list
//! gives, it is unpacked into a hidden work folder on the drive with every path checked to stay
//! inside it, the boot file must match its own MD5, and only then does it move into place. Files
//! outside `apps/` that already exist on the drive (an app's settings, for example) are left
//! alone.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Cursor, Read},
    path::{Component, Path, PathBuf},
};

use md5::{Digest, Md5};
use quick_xml::{Reader, events::Event};
use serde::{Deserialize, Serialize};

use crate::net::{Http, HttpError};

/// The list of every app in the Open Shop Channel.
pub const OSC_CONTENTS_URL: &str = "https://hbb1.oscwii.org/api/v4/contents";

/// Hidden folder at the root of the drive for work in progress, the same one `drive` uses.
/// Loaders and the Homebrew Channel do not look there.
const WORK_DIR: &str = ".wii-disc-drawer";

/// Largest app list accepted.
const CATALOG_LIMIT: u64 = 64 << 20;
/// Largest zip accepted.
const ARCHIVE_LIMIT: u64 = 1 << 30;
/// Largest total size a zip may unpack to.
const UNPACKED_LIMIT: u64 = 4 << 30;
/// Largest icon or meta.xml accepted when the zip lacks one.
const SIDE_FILE_LIMIT: u64 = 4 << 20;

/// What can go wrong with homebrew.
#[derive(Debug, thiserror::Error)]
pub enum HomebrewError {
    /// A download failed.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The app list could not be read.
    #[error("the Open Shop Channel app list could not be read: {0}")]
    Catalog(String),
    /// No app with that name in the list.
    #[error("the Open Shop Channel has no app named {0}")]
    UnknownApp(String),
    /// The app is already on the drive.
    #[error("{name} is already installed in {path}: use update")]
    AlreadyInstalled {
        /// The app folder.
        name: String,
        /// Where it is.
        path: PathBuf,
    },
    /// The app is not on the drive.
    #[error("{0} is not installed")]
    NotInstalled(String),
    /// The download does not match what the list says.
    #[error("the download of {slug} is damaged: {what}")]
    Damaged {
        /// The app.
        slug: String,
        /// What did not match.
        what: String,
    },
    /// The zip tries something an app has no reason to do.
    #[error("the zip of {slug} is refused: {what}")]
    Unsafe {
        /// The app.
        slug: String,
        /// What it tried.
        what: String,
    },
    /// The zip holds no app the Homebrew Channel can start.
    #[error("the zip of {0} has no apps/<name>/boot.dol or boot.elf")]
    NoApp(String),
    /// A name that cannot be an app folder.
    #[error("{0:?} cannot be the name of an app folder")]
    BadName(String),
}

/// Result with [`HomebrewError`].
pub type Result<T, E = HomebrewError> = std::result::Result<T, E>;

/// An app in the Open Shop Channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// Internal name, also the name of its folder in `apps/`.
    pub slug: String,
    /// Name to show.
    pub name: String,
    /// Main author.
    #[serde(default)]
    pub author: String,
    /// Version, as the app writes it. Not always a number.
    #[serde(default)]
    pub version: String,
    /// Category: demos, emulators, games, media or utilities.
    #[serde(default)]
    pub category: String,
    /// Descriptions.
    #[serde(default)]
    pub description: Description,
    /// The files to download.
    pub assets: Assets,
    /// `dol` or `elf`.
    #[serde(default)]
    pub package_type: String,
    /// Folders the app writes to, such as `/apps/WiiDonut`.
    #[serde(default)]
    pub subdirectories: Vec<String>,
    /// Release date as a UNIX time.
    #[serde(default)]
    pub release_date: Option<i64>,
    /// Size of all its files once unpacked.
    #[serde(default)]
    pub uncompressed_size: Option<u64>,
}

/// Short and long description of an app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    /// One line.
    #[serde(default)]
    pub short: String,
    /// The full text.
    #[serde(default)]
    pub long: String,
}

/// The downloads of an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assets {
    /// The zip to unpack at the root of the drive.
    pub archive: Asset,
    /// The boot file inside it.
    #[serde(default)]
    pub binary: Option<Asset>,
    /// The icon.
    #[serde(default)]
    pub icon: Option<Asset>,
    /// The meta.xml.
    #[serde(default)]
    pub meta: Option<Asset>,
}

/// One download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    /// Where it is.
    pub url: String,
    /// MD5 of the file, in hex.
    #[serde(default)]
    pub hash: Option<String>,
    /// Size in bytes.
    #[serde(default)]
    pub size: Option<u64>,
}

/// The apps of the Open Shop Channel.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Catalog {
    /// Every app, sorted by name.
    pub apps: Vec<App>,
}

impl Catalog {
    /// Downloads the list.
    pub fn fetch(http: &dyn Http) -> Result<Self> {
        Self::from_json(&http.get(OSC_CONTENTS_URL, CATALOG_LIMIT)?)
    }

    /// Reads the list from the JSON of the API. An entry that cannot be read, or whose name
    /// cannot be a folder, is left out, so one odd app does not hide all the others.
    pub fn from_json(json: &[u8]) -> Result<Self> {
        let values: Vec<serde_json::Value> =
            serde_json::from_slice(json).map_err(|e| HomebrewError::Catalog(e.to_string()))?;
        let mut apps: Vec<App> = values
            .into_iter()
            .filter_map(|v| serde_json::from_value::<App>(v).ok())
            .filter(|a| check_folder_name(&a.slug).is_ok())
            .collect();
        apps.sort_by_key(|a| a.name.to_lowercase());
        Ok(Catalog { apps })
    }

    /// The app with this internal name, ignoring case.
    pub fn find(&self, slug: &str) -> Option<&App> {
        self.apps.iter().find(|a| a.slug.eq_ignore_ascii_case(slug))
    }

    /// Apps whose name, internal name, author, category or short description contain every
    /// word of `query`, ignoring case. An empty query gives every app.
    pub fn search(&self, query: &str) -> Vec<&App> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.apps
            .iter()
            .filter(|a| {
                let text = format!(
                    "{} {} {} {} {}",
                    a.name, a.slug, a.author, a.category, a.description.short
                )
                .to_lowercase();
                words.iter().all(|w| text.contains(w))
            })
            .collect()
    }

    /// The app that an installed folder belongs to: the one with that internal name, or the one
    /// that lists `/apps/<folder>` among its folders.
    pub fn for_folder(&self, folder: &str) -> Option<&App> {
        self.find(folder).or_else(|| {
            let wanted = format!("/apps/{folder}");
            self.apps.iter().find(|a| {
                a.subdirectories
                    .iter()
                    .any(|d| d.trim_end_matches('/').eq_ignore_ascii_case(&wanted))
            })
        })
    }
}

/// An app found in `apps/` on the drive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledApp {
    /// Name of its folder.
    pub folder: String,
    /// The folder.
    pub path: PathBuf,
    /// What its meta.xml says.
    pub meta: Meta,
    /// Name of its boot file, if it has one.
    pub boot: Option<String>,
}

/// The fields of a meta.xml this tool uses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Meta {
    /// Name.
    pub name: Option<String>,
    /// Author (`coder`, or `author` in some files).
    pub coder: Option<String>,
    /// Version.
    pub version: Option<String>,
    /// One line description.
    pub short_description: Option<String>,
}

/// Reads a meta.xml. Fields that are missing, or a file that is no valid XML, give `None`.
pub fn parse_meta(xml: &[u8]) -> Meta {
    let text = String::from_utf8_lossy(xml);
    let mut reader = Reader::from_str(&text);
    let mut meta = Meta::default();
    let mut path: Vec<String> = Vec::new();
    let mut value = String::new();
    // A read error ends the file: what was read so far still counts.
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                path.push(String::from_utf8_lossy(e.name().as_ref()).to_string());
                value.clear();
            }
            Event::Text(t) => value.push_str(&t.xml_content().unwrap_or_default()),
            Event::CData(t) => value.push_str(&String::from_utf8_lossy(&t)),
            Event::GeneralRef(r) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    value.push(c);
                } else {
                    value.push_str(match &*r {
                        b"amp" => "&",
                        b"lt" => "<",
                        b"gt" => ">",
                        b"quot" => "\"",
                        b"apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(_) => {
                // Only direct children of <app> count, so a <name> inside <arguments> does not.
                if path.len() == 2 && path[0] == "app" {
                    let v = value.trim();
                    let slot = match path[1].as_str() {
                        "name" => Some(&mut meta.name),
                        "coder" => Some(&mut meta.coder),
                        "author" if meta.coder.is_none() => Some(&mut meta.coder),
                        "version" => Some(&mut meta.version),
                        "short_description" => Some(&mut meta.short_description),
                        _ => None,
                    };
                    if let Some(slot) = slot
                        && !v.is_empty()
                    {
                        *slot = Some(v.to_string());
                    }
                }
                path.pop();
                value.clear();
            }
            _ => {}
        }
    }
    meta
}

/// Lists the apps in `drive/apps`, sorted by folder name. Hidden folders are skipped.
pub fn installed(drive: &Path) -> Result<Vec<InstalledApp>> {
    let apps_dir = drive.join("apps");
    let entries = match fs::read_dir(&apps_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut apps = Vec::new();
    for entry in entries {
        let entry = entry?;
        let folder = entry.file_name().to_string_lossy().to_string();
        if folder.starts_with('.') || !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let meta = match find_file(&path, "meta.xml")? {
            Some(p) => parse_meta(&fs::read(p)?),
            None => Meta::default(),
        };
        let boot = boot_file(&path)?.map(|p| p.file_name().unwrap().to_string_lossy().to_string());
        apps.push(InstalledApp { folder, path, meta, boot });
    }
    apps.sort_by_key(|a| a.folder.to_lowercase());
    Ok(apps)
}

/// The newer version in the list for an installed app: the catalog app when its version
/// differs from the one in the app's meta.xml. An app without a version in its meta.xml, or
/// that is not in the list, gives `None`.
pub fn update_for<'a>(app: &InstalledApp, catalog: &'a Catalog) -> Option<&'a App> {
    let have = app.meta.version.as_deref()?;
    let latest = catalog.for_folder(&app.folder)?;
    (!latest.version.trim().is_empty()
        && normalize_version(have) != normalize_version(&latest.version))
    .then_some(latest)
}

fn normalize_version(v: &str) -> String {
    let v = v.trim().to_lowercase();
    v.strip_prefix('v').map(str::to_string).unwrap_or(v)
}

/// Install a new app, or update one that is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Refuse when the app folder already exists.
    Install,
    /// Replace the app folder.
    Update,
}

/// What an install changed on the drive.
#[derive(Debug, Clone, Default, Serialize)]
pub struct InstallReport {
    /// The app.
    pub slug: String,
    /// Its version.
    pub version: String,
    /// The app folders placed in `apps/`.
    pub app_dirs: Vec<PathBuf>,
    /// Files added outside the app folders.
    pub added: Vec<PathBuf>,
    /// Files outside the app folders that were already there and were left alone.
    pub kept: Vec<PathBuf>,
    /// Size of the zip.
    pub download_bytes: u64,
}

/// Downloads `app`, checks it, and puts it on the drive. Nothing changes on the drive unless
/// every step passed.
pub fn install(http: &dyn Http, drive: &Path, app: &App, mode: Mode) -> Result<InstallReport> {
    check_folder_name(&app.slug)?;
    if !drive.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a folder", drive.display()),
        )
        .into());
    }
    if mode == Mode::Install
        && let Some(path) = find_dir(&drive.join("apps"), &app.slug)?
    {
        return Err(HomebrewError::AlreadyInstalled { name: app.slug.clone(), path });
    }

    let archive = &app.assets.archive;
    let limit = archive.size.unwrap_or(ARCHIVE_LIMIT).min(ARCHIVE_LIMIT);
    let zip = http.get(&archive.url, limit)?;
    check_download(&app.slug, "zip", &zip, archive)?;

    let stage = Stage::new(drive, &format!("homebrew-{}-{}", app.slug, std::process::id()))?;
    let root = stage.path.join("new");
    fs::create_dir(&root)?;
    unpack(&app.slug, &zip, &root)?;

    let app_dirs = app_dirs_in(&root)?;
    if app_dirs.is_empty() {
        return Err(HomebrewError::NoApp(app.slug.clone()));
    }
    let main = app_dirs
        .iter()
        .find(|d| d.eq_ignore_ascii_case(&app.slug))
        .or(if app_dirs.len() == 1 { app_dirs.first() } else { None })
        .cloned();
    if let Some(main) = &main {
        let dir = root.join("apps").join(main);
        if let Some(binary) = &app.assets.binary
            && let Some(boot) = boot_file(&dir)?
        {
            check_download(&app.slug, "boot file", &fs::read(boot)?, binary)?;
        }
        add_side_file(http, &app.slug, &dir, "meta.xml", app.assets.meta.as_ref())?;
        add_side_file(http, &app.slug, &dir, "icon.png", app.assets.icon.as_ref())?;
    }

    let apps_dir = drive.join("apps");
    if mode == Mode::Install {
        for name in &app_dirs {
            if let Some(path) = find_dir(&apps_dir, name)? {
                return Err(HomebrewError::AlreadyInstalled { name: name.clone(), path });
            }
        }
    }

    let mut report = InstallReport {
        slug: app.slug.clone(),
        version: app.version.clone(),
        download_bytes: zip.len() as u64,
        ..Default::default()
    };
    let mut moves = Moves::default();
    match place(&root, drive, &stage.path.join("old"), &app_dirs, &mut moves, &mut report) {
        Ok(()) => Ok(report),
        Err(e) => {
            moves.undo();
            Err(e)
        }
    }
}

/// Moves the unpacked app into place, recording every change in `moves` so it can be undone.
fn place(
    root: &Path,
    drive: &Path,
    old: &Path,
    app_dirs: &[String],
    moves: &mut Moves,
    report: &mut InstallReport,
) -> Result<()> {
    let apps_dir = drive.join("apps");
    moves.create_dir(&apps_dir)?;
    fs::create_dir_all(old)?;
    for name in app_dirs {
        if let Some(existing) = find_dir(&apps_dir, name)? {
            let aside = old.join(name);
            moves.rename(&existing, &aside)?;
        }
        let target = apps_dir.join(name);
        moves.rename(&root.join("apps").join(name), &target)?;
        report.app_dirs.push(target);
    }
    // Everything else in the zip: data folders and files at the root of the drive.
    let skip: HashSet<PathBuf> = app_dirs.iter().map(|n| Path::new("apps").join(n)).collect();
    let mut files = Vec::new();
    walk_files(root, Path::new(""), &skip, &mut files)?;
    files.sort();
    for rel in files {
        let target = drive.join(&rel);
        if fs::symlink_metadata(&target).is_ok() {
            report.kept.push(target);
            continue;
        }
        if let Some(parent) = rel.parent() {
            let mut dir = drive.to_path_buf();
            for c in parent.components() {
                dir.push(c);
                moves.create_dir(&dir)?;
            }
        }
        moves.rename(&root.join(&rel), &target)?;
        report.added.push(target);
    }
    Ok(())
}

fn walk_files(
    base: &Path,
    rel: &Path,
    skip: &HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    for entry in fs::read_dir(base.join(rel))? {
        let entry = entry?;
        let rel = rel.join(entry.file_name());
        if skip.contains(&rel) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            walk_files(base, &rel, skip, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// Changes made on the drive during an install, undone in reverse order when a later step fails.
#[derive(Default)]
struct Moves {
    done: Vec<Change>,
}

enum Change {
    Renamed { from: PathBuf, to: PathBuf },
    CreatedDir(PathBuf),
}

impl Moves {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)?;
        self.done.push(Change::Renamed { from: from.to_path_buf(), to: to.to_path_buf() });
        Ok(())
    }

    fn create_dir(&mut self, dir: &Path) -> io::Result<()> {
        match fs::create_dir(dir) {
            Ok(()) => {
                self.done.push(Change::CreatedDir(dir.to_path_buf()));
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn undo(self) {
        for change in self.done.into_iter().rev() {
            match change {
                Change::Renamed { from, to } => {
                    let _ = fs::rename(to, from);
                }
                Change::CreatedDir(dir) => {
                    let _ = fs::remove_dir(dir);
                }
            }
        }
    }
}

/// A work folder on the drive, removed with everything in it when dropped.
struct Stage {
    path: PathBuf,
    work: PathBuf,
}

impl Stage {
    fn new(drive: &Path, name: &str) -> io::Result<Self> {
        let work = drive.join(WORK_DIR);
        let path = work.join(name);
        if path.exists() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir_all(&path)?;
        Ok(Stage { path, work })
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
        // Only removes the work folder when nothing else is in it.
        let _ = fs::remove_dir(&self.work);
    }
}

/// Checks a download against the size and MD5 the list gives.
fn check_download(slug: &str, what: &str, data: &[u8], asset: &Asset) -> Result<()> {
    let damaged = |detail: String| HomebrewError::Damaged {
        slug: slug.to_string(),
        what: format!("{what}: {detail}"),
    };
    if let Some(size) = asset.size
        && data.len() as u64 != size
    {
        return Err(damaged(format!("{} bytes instead of {size}", data.len())));
    }
    if let Some(hash) = asset.hash.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(damaged(format!("the list gives a hash this tool cannot check: {hash}")));
        }
        let got = hex(&Md5::digest(data));
        if !got.eq_ignore_ascii_case(hash) {
            return Err(damaged(format!("MD5 {got} instead of {hash}")));
        }
    }
    Ok(())
}

/// Adds `meta.xml` or `icon.png` to an app folder when the zip did not have it.
fn add_side_file(
    http: &dyn Http,
    slug: &str,
    dir: &Path,
    name: &str,
    asset: Option<&Asset>,
) -> Result<()> {
    let Some(asset) = asset else { return Ok(()) };
    if asset.url.is_empty() || find_file(dir, name)?.is_some() {
        return Ok(());
    }
    let data = http.get(&asset.url, asset.size.unwrap_or(SIDE_FILE_LIMIT).min(SIDE_FILE_LIMIT))?;
    check_download(slug, name, &data, asset)?;
    fs::write(dir.join(name), data)?;
    Ok(())
}

/// Unpacks a zip into `root`. Refuses paths that leave `root`, links, two entries that are the
/// same file on FAT32, and zips that unpack to more than [`UNPACKED_LIMIT`].
fn unpack(slug: &str, zip: &[u8], root: &Path) -> Result<()> {
    let refuse = |what: String| HomebrewError::Unsafe { slug: slug.to_string(), what };
    let mut archive = zip::ZipArchive::new(Cursor::new(zip))
        .map_err(|e| refuse(format!("not a valid zip: {e}")))?;
    let mut total: u64 = 0;
    let mut seen = HashSet::new();
    for i in 0..archive.len() {
        let mut entry =
            archive.by_index(i).map_err(|e| refuse(format!("entry {i} cannot be read: {e}")))?;
        let raw = entry.name().to_string();
        if raw.starts_with("__MACOSX/") || raw.rsplit('/').next() == Some(".DS_Store") {
            continue;
        }
        // The zip crate already refuses `..`; an absolute name or a Windows drive or `\\` path
        // is refused here too, rather than quietly turned into a relative one.
        let plain = !raw.starts_with('/')
            && !raw.contains('\\')
            && !raw.contains(':')
            && raw.split('/').all(|c| c != "..");
        let outside = || refuse(format!("{raw:?} points outside the folder it unpacks to"));
        if !plain {
            return Err(outside());
        }
        let rel = entry
            .enclosed_name()
            .filter(|p| p.components().all(|c| matches!(c, Component::Normal(_))))
            .filter(|p| p.components().next().is_some())
            .ok_or_else(outside)?;
        if entry.is_symlink() {
            return Err(refuse(format!("{raw:?} is a link")));
        }
        // FAT32 does not tell upper and lower case apart.
        if !seen.insert(rel.to_string_lossy().to_lowercase()) {
            return Err(refuse(format!("{raw:?} is in the zip twice")));
        }
        let target = root.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        total = total.saturating_add(entry.size());
        if total > UNPACKED_LIMIT {
            return Err(refuse(format!("it unpacks to more than {UNPACKED_LIMIT} bytes")));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create_new(&target)?;
        let size = entry.size();
        let written = io::copy(&mut (&mut entry).take(size.saturating_add(1)), &mut out)
            .map_err(|e| refuse(format!("{raw:?} cannot be unpacked: {e}")))?;
        if written != size {
            return Err(refuse(format!("{raw:?} holds {written} bytes instead of {size}")));
        }
        out.sync_all()?;
    }
    Ok(())
}

/// Folders in `root/apps` with a boot file.
fn app_dirs_in(root: &Path) -> Result<Vec<String>> {
    let Some(apps) = find_dir(root, "apps")? else {
        return Ok(Vec::new());
    };
    if apps != root.join("apps") {
        // A zip with `Apps/` instead of `apps/`: the drive is FAT32, so the name does not
        // matter there, but the paths below expect `apps`.
        fs::rename(&apps, root.join("apps"))?;
    }
    let mut dirs = Vec::new();
    for entry in fs::read_dir(root.join("apps"))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && boot_file(&entry.path())?.is_some() {
            let name = entry.file_name().to_string_lossy().to_string();
            check_folder_name(&name)?;
            dirs.push(name);
        }
    }
    dirs.sort();
    Ok(dirs)
}

/// The `boot.dol` or `boot.elf` of an app folder, matching the name without case.
fn boot_file(dir: &Path) -> io::Result<Option<PathBuf>> {
    Ok(find_file(dir, "boot.dol")?.or(find_file(dir, "boot.elf")?))
}

/// The file in `dir` named `name`, ignoring case.
fn find_file(dir: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    find_entry(dir, name, false)
}

/// The folder in `dir` named `name`, ignoring case.
fn find_dir(dir: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    find_entry(dir, name, true)
}

fn find_entry(dir: &Path, name: &str, want_dir: bool) -> io::Result<Option<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let t = entry.file_type()?;
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name)
            && (if want_dir { t.is_dir() } else { t.is_file() })
        {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

/// Removes `drive/apps/<folder>`. Only a folder directly in `apps/` can be removed; it is first
/// moved into the work folder, so the Homebrew Channel never sees half an app.
pub fn remove(drive: &Path, folder: &str) -> Result<PathBuf> {
    check_folder_name(folder)?;
    let Some(path) = find_dir(&drive.join("apps"), folder)? else {
        return Err(HomebrewError::NotInstalled(folder.to_string()));
    };
    let stage = Stage::new(drive, &format!("remove-{folder}-{}", std::process::id()))?;
    fs::rename(&path, stage.path.join(folder))?;
    drop(stage);
    Ok(path)
}

/// Refuses names that are not one plain folder name on FAT32.
fn check_folder_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name.len() > 255
        || name.starts_with('.')
        || name.ends_with(' ')
        || name.ends_with('.')
        || name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c));
    if bad { Err(HomebrewError::BadName(name.to_string())) } else { Ok(()) }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::net::fake::FakeHttp;

    const ZIP_URL: &str = "https://osc.test/api/contents/Hello/Hello.zip";
    const ICON_URL: &str = "https://osc.test/api/contents/Hello/icon.png";

    fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            if name.ends_with('/') {
                out.add_directory(*name, SimpleFileOptions::default()).unwrap();
            } else {
                out.start_file(*name, SimpleFileOptions::default()).unwrap();
                out.write_all(data).unwrap();
            }
        }
        out.finish().unwrap().into_inner()
    }

    fn meta_xml(version: &str) -> Vec<u8> {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<app version=\"1\">\n  <name>Hello &amp; Co</name>\n  <coder>Tester</coder>\n  <version>{version}</version>\n  <short_description>Says hello</short_description>\n  <arguments><arg>--name=x</arg></arguments>\n</app>\n"
        )
        .into_bytes()
    }

    const BOOT: &[u8] = b"not really a DOL, but bytes with a known MD5";

    fn hello_zip(version: &str) -> Vec<u8> {
        make_zip(&[
            ("apps/", b""),
            ("apps/Hello/", b""),
            ("apps/Hello/boot.dol", BOOT),
            ("apps/Hello/meta.xml", &meta_xml(version)),
            ("hello/settings.ini", b"volume=5\n"),
        ])
    }

    fn app_for(zip: &[u8], version: &str) -> App {
        App {
            slug: "Hello".into(),
            name: "Hello".into(),
            author: "Tester".into(),
            version: version.into(),
            category: "utilities".into(),
            description: Description { short: "Says hello".into(), long: String::new() },
            assets: Assets {
                archive: Asset {
                    url: ZIP_URL.into(),
                    hash: Some(hex(&Md5::digest(zip))),
                    size: Some(zip.len() as u64),
                },
                binary: Some(Asset {
                    url: "https://osc.test/unzipped/boot.dol".into(),
                    hash: Some(hex(&Md5::digest(BOOT))),
                    size: Some(BOOT.len() as u64),
                }),
                icon: Some(Asset { url: ICON_URL.into(), hash: None, size: Some(4) }),
                meta: None,
            },
            package_type: "dol".into(),
            subdirectories: vec!["/apps/Hello".into()],
            release_date: None,
            uncompressed_size: None,
        }
    }

    fn drive() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn reads_the_app_list_and_skips_odd_entries() {
        let json = br#"[
            {"slug":"WiiDonut","name":"Wii Donut","author":"jornmann","version":"1.0.0",
             "category":"demos","description":{"short":"A spinning donut","long":"..."},
             "assets":{"archive":{"url":"https://x/WiiDonut.zip","hash":"7bb26846bdaf99e4f12e030b82e61938","size":226230},
                       "binary":{"url":"https://x/boot.dol","hash":"d41f21924dd7a7d359721bbc53a782b0","size":430656},
                       "icon":{"url":"https://x/icon.png","size":2404},"meta":{"url":"https://x/meta.xml"}},
             "package_type":"dol","subdirectories":["/apps/WiiDonut"],"release_date":1644364800,
             "uncompressed_size":433665,"downloads":12,"flags":[]},
            {"slug":"../evil","name":"Evil","assets":{"archive":{"url":"https://x/e.zip"}}},
            {"name":"No slug"},
            {"slug":"am2r","name":"AM2R GX","version":"1.3.3","assets":{"archive":{"url":"https://x/a.zip"}},
             "subdirectories":["/am2r-gx-1.3.3","/apps/am2r-gx"]}
        ]"#;
        let catalog = Catalog::from_json(json).unwrap();
        assert_eq!(catalog.apps.len(), 2);
        assert_eq!(catalog.apps[0].slug, "am2r");
        let donut = catalog.find("wiidonut").unwrap();
        assert_eq!(donut.assets.archive.size, Some(226230));
        assert_eq!(catalog.search("donut SPIN").len(), 1);
        assert_eq!(catalog.search("").len(), 2);
        assert!(catalog.search("nothing like this").is_empty());
        assert_eq!(catalog.for_folder("am2r-gx").unwrap().slug, "am2r");
        assert!(Catalog::from_json(b"{\"not\":\"a list\"}").is_err());
    }

    #[test]
    fn reads_meta_xml() {
        let meta = parse_meta(&meta_xml("1.2"));
        assert_eq!(meta.name.as_deref(), Some("Hello & Co"));
        assert_eq!(meta.coder.as_deref(), Some("Tester"));
        assert_eq!(meta.version.as_deref(), Some("1.2"));
        assert_eq!(meta.short_description.as_deref(), Some("Says hello"));
        assert_eq!(parse_meta(b"<<< not xml"), Meta::default());
        let author = parse_meta(b"<app><author>Someone</author></app>");
        assert_eq!(author.coder.as_deref(), Some("Someone"));
    }

    #[test]
    fn installs_lists_updates_and_removes() {
        let d = drive();
        let zip = hello_zip("1.0");
        let app = app_for(&zip, "1.0");
        let http = FakeHttp::default().with(ZIP_URL, zip.clone()).with(ICON_URL, b"\x89PNG");

        let report = install(&http, d.path(), &app, Mode::Install).unwrap();
        assert_eq!(report.app_dirs, vec![d.path().join("apps/Hello")]);
        assert_eq!(report.added, vec![d.path().join("hello/settings.ini")]);
        assert_eq!(fs::read(d.path().join("apps/Hello/boot.dol")).unwrap(), BOOT);
        // The zip had no icon, so it came from the list.
        assert_eq!(fs::read(d.path().join("apps/Hello/icon.png")).unwrap(), b"\x89PNG");
        assert!(!d.path().join(WORK_DIR).exists(), "the work folder is cleaned up");

        let again = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(again, HomebrewError::AlreadyInstalled { .. }), "{again}");

        let list = installed(d.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].boot.as_deref(), Some("boot.dol"));
        assert_eq!(list[0].meta.version.as_deref(), Some("1.0"));

        // A newer version in the list.
        let zip2 = hello_zip("1.1");
        let app2 = app_for(&zip2, "1.1");
        let catalog = Catalog { apps: vec![app2.clone()] };
        assert_eq!(update_for(&list[0], &catalog).map(|a| a.version.as_str()), Some("1.1"));
        let same = Catalog { apps: vec![app_for(&zip, "v1.0")] };
        assert!(update_for(&list[0], &same).is_none());

        // The user changed the settings; the update keeps them.
        fs::write(d.path().join("hello/settings.ini"), b"volume=9\n").unwrap();
        fs::write(d.path().join("apps/Hello/stale.txt"), b"old").unwrap();
        let http2 = FakeHttp::default().with(ZIP_URL, zip2).with(ICON_URL, b"\x89PNG");
        let report = install(&http2, d.path(), &app2, Mode::Update).unwrap();
        assert_eq!(report.kept, vec![d.path().join("hello/settings.ini")]);
        assert_eq!(fs::read(d.path().join("hello/settings.ini")).unwrap(), b"volume=9\n");
        assert!(!d.path().join("apps/Hello/stale.txt").exists(), "the app folder is replaced");
        assert_eq!(installed(d.path()).unwrap()[0].meta.version.as_deref(), Some("1.1"));

        let removed = remove(d.path(), "hello").unwrap();
        assert_eq!(removed, d.path().join("apps/Hello"));
        assert!(installed(d.path()).unwrap().is_empty());
        assert!(!d.path().join(WORK_DIR).exists());
        assert!(matches!(remove(d.path(), "Hello"), Err(HomebrewError::NotInstalled(_))));
        assert!(matches!(remove(d.path(), "../wbfs"), Err(HomebrewError::BadName(_))));
    }

    #[test]
    fn refuses_a_download_with_the_wrong_size_or_hash() {
        let d = drive();
        let zip = hello_zip("1.0");
        let mut app = app_for(&zip, "1.0");
        app.assets.archive.hash = Some("0".repeat(32));
        let http = FakeHttp::default().with(ZIP_URL, zip.clone());
        let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(e, HomebrewError::Damaged { .. }), "{e}");

        let mut app = app_for(&zip, "1.0");
        app.assets.archive.size = Some(zip.len() as u64 + 1);
        let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(e, HomebrewError::Damaged { .. }), "{e}");

        let mut app = app_for(&zip, "1.0");
        app.assets.binary.as_mut().unwrap().hash = Some("f".repeat(32));
        let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(e, HomebrewError::Damaged { .. }), "{e}");

        assert!(!d.path().join("apps").exists(), "nothing reached the drive");
        assert!(!d.path().join(WORK_DIR).exists());
    }

    #[test]
    fn refuses_zips_that_leave_the_folder() {
        for bad in [
            "../escape.txt",
            "apps/../../escape.txt",
            "/etc/escape.txt",
            "..\\escape.txt",
            "C:/escape.txt",
        ] {
            let d = drive();
            let zip = make_zip(&[("apps/Hello/boot.dol", BOOT), (bad, b"x")]);
            let app = app_for(&zip, "1.0");
            let http = FakeHttp::default().with(ZIP_URL, zip);
            let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
            assert!(matches!(e, HomebrewError::Unsafe { .. }), "{bad}: {e}");
            assert!(!d.path().join("apps").exists());
            assert!(!d.path().parent().unwrap().join("escape.txt").exists());
        }
    }

    #[test]
    fn refuses_names_that_clash_on_fat32() {
        let d = drive();
        let zip = make_zip(&[
            ("apps/Hello/boot.dol", BOOT),
            ("apps/Hello/README.txt", b"a"),
            ("apps/Hello/readme.TXT", b"b"),
        ]);
        let app = app_for(&zip, "1.0");
        let http = FakeHttp::default().with(ZIP_URL, zip);
        let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(e, HomebrewError::Unsafe { .. }), "{e}");
    }

    #[test]
    fn refuses_a_zip_without_an_app() {
        let d = drive();
        let zip = make_zip(&[("readme.txt", b"hi")]);
        let app = app_for(&zip, "1.0");
        let http = FakeHttp::default().with(ZIP_URL, zip);
        let e = install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(matches!(e, HomebrewError::NoApp(_)), "{e}");
        assert!(!d.path().join("readme.txt").exists());
    }

    #[test]
    fn a_failed_move_puts_everything_back() {
        let d = drive();
        let zip = make_zip(&[
            ("apps/Hello/boot.dol", BOOT),
            ("aaa/new.txt", b"new"),
            ("zzz/blocked/file.txt", b"x"),
        ]);
        let app = app_for(&zip, "1.0");
        // A file where the zip wants a folder makes the last step fail.
        fs::write(d.path().join("zzz"), b"in the way").unwrap();
        let http = FakeHttp::default().with(ZIP_URL, zip).with(ICON_URL, b"\x89PNG");
        install(&http, d.path(), &app, Mode::Install).unwrap_err();
        assert!(!d.path().join("apps").exists());
        assert!(!d.path().join("aaa").exists());
        assert_eq!(fs::read(d.path().join("zzz")).unwrap(), b"in the way");
        assert!(!d.path().join(WORK_DIR).exists());
    }

    #[test]
    fn folder_names() {
        for good in ["Hello", "wiimc-rewrite", "Some App 2"] {
            assert!(check_folder_name(good).is_ok(), "{good}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", ".hidden", "c:", "x\0"] {
            assert!(check_folder_name(bad).is_err(), "{bad:?}");
        }
    }
}
