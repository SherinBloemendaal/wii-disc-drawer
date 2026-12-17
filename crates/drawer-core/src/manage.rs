//! Managing the games on a drive: finding, removing, renaming and tidying them, copying them from
//! another drive or folder, finding duplicates, and GameCube games for Nintendont.
//!
//! Wii games live in `wbfs/Title [ID6]/ID6.wbfs` (see [`crate::drive`]). GameCube games live in
//! `games/Title [ID6]/game.iso`, with the second disc of a two-disc game next to it as
//! `disc2.iso`, as the Nintendont README describes. Nintendont also reads CISO files
//! (`game.ciso`) and extracted discs (a folder with `sys/boot.bin`); both are recognised here.

use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    Error, Progress, Result,
    convert::{self, ConvertOptions, OutputFormat, Staging},
    drive::{self, AddOptions, DriveGame, WORK_DIR},
    image::{self, GameInfo, Platform},
    layout::{folder_title, game_id_from_name, is_valid_game_id, wbfs_part_name, wii_game_dir},
    verify,
};

/// Folder of the Wii games, at the root of the drive.
pub const WII_DIR: &str = "wbfs";
/// Folder of the GameCube games, at the root of the drive, as Nintendont reads it.
pub const GAMECUBE_DIR: &str = "games";

/// Extensions of the images loaders read from a drive.
const DRIVE_EXTS: [&str; 4] = ["wbfs", "iso", "gcm", "ciso"];
/// Extensions of the images that can be copied from a folder.
const SOURCE_EXTS: [&str; 8] = ["wbfs", "iso", "gcm", "ciso", "rvz", "wia", "gcz", "tgc"];
/// How deep [`plan_copy`] looks into a source folder.
const MAX_SOURCE_DEPTH: usize = 3;

/// How a game is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// In a folder of its own, such as `wbfs/Title [ID6]/ID6.wbfs`.
    Folder,
    /// Directly in `wbfs` or `games`, such as `wbfs/ID6.wbfs`.
    Flat,
    /// An extracted GameCube disc: a folder with `sys/boot.bin`.
    Extracted,
}

/// A game image found on a drive or in a folder: one disc, all its parts.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Wii or GameCube: from the disc, or from the folder it is in when the disc cannot be read.
    pub platform: Platform,
    /// How it is stored.
    pub layout: Layout,
    /// Game ID: from the disc, or from the folder or file name when the disc cannot be read.
    pub id: Option<String>,
    /// Title from the disc.
    pub title: Option<String>,
    /// Disc number, starting at 1.
    pub disc_number: u8,
    /// File extension in lower case, or `extracted`.
    pub format: String,
    /// The first file, or the folder of an extracted disc.
    pub path: PathBuf,
    /// The folder of the game, when it has one of its own.
    pub folder: Option<PathBuf>,
    /// Every file of the image, first part first. Empty for an extracted disc.
    pub files: Vec<PathBuf>,
    /// Bytes on disk, all parts together.
    pub size: u64,
    /// What the disc says about itself.
    pub info: Option<GameInfo>,
    /// Why the disc could not be read.
    pub error: Option<String>,
}

impl Entry {
    /// `Title [ID6]`, with question marks for what is not known.
    pub fn label(&self) -> String {
        let title = self.title.as_deref().unwrap_or("?");
        let id = self.id.as_deref().unwrap_or("??????");
        if self.disc_number > 1 {
            format!("{title} [{id}] disc {}", self.disc_number)
        } else {
            format!("{title} [{id}]")
        }
    }
}

/// Every game on a drive: Wii games in `wbfs`, GameCube games in `games`, in any layout and
/// including games in the wrong folder or with names loaders do not expect.
pub fn scan(drive: &Path) -> Result<Vec<Entry>> {
    let mut out = scan_root(&drive.join(WII_DIR), Platform::Wii)?;
    out.extend(scan_root(&drive.join(GAMECUBE_DIR), Platform::GameCube)?);
    sort_entries(&mut out);
    Ok(out)
}

/// The GameCube games in `games`, in the same form as [`drive::list`] gives the Wii games.
pub fn list_gamecube(drive: &Path) -> Result<Vec<DriveGame>> {
    let mut entries = scan_root(&drive.join(GAMECUBE_DIR), Platform::GameCube)?;
    sort_entries(&mut entries);
    Ok(entries
        .into_iter()
        .map(|e| {
            let info = match (e.info, e.error) {
                (Some(info), _) => Ok(info),
                (None, Some(error)) => Err(error),
                (None, None) => Err(format!(
                    "extracted disc of {}, not read",
                    e.title.as_deref().unwrap_or("an unknown game")
                )),
            };
            DriveGame { path: e.path, id: e.id, info }
        })
        .collect())
}

fn scan_root(root: &Path, platform: Platform) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    let Some(items) = visible_entries(root)? else {
        return Ok(out);
    };
    let mut flat = Vec::new();
    for path in items {
        let meta = fs::metadata(&path)?;
        if meta.is_dir() {
            if path.join("sys").join("boot.bin").is_file() {
                out.push(extracted_entry(&path)?);
            } else {
                let inner = visible_entries(&path)?.unwrap_or_default();
                out.extend(images_in(&inner, Some(&path), Layout::Folder, platform, &DRIVE_EXTS)?);
            }
        } else if meta.is_file() {
            flat.push(path);
        }
    }
    out.extend(images_in(&flat, None, Layout::Flat, platform, &DRIVE_EXTS)?);
    Ok(out)
}

/// The entries of a folder that do not start with a dot, sorted. `None` when it does not exist.
fn visible_entries(dir: &Path) -> Result<Option<Vec<PathBuf>>> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for entry in read {
        let entry = entry?;
        if !is_hidden(&entry.file_name()) {
            out.push(entry.path());
        }
    }
    out.sort();
    Ok(Some(out))
}

/// Groups the image files among `paths` with their parts and reads each one.
fn images_in(
    paths: &[PathBuf],
    folder: Option<&Path>,
    layout: Layout,
    platform: Platform,
    exts: &[&str],
) -> Result<Vec<Entry>> {
    let mut consumed = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        if consumed.contains(path) || !path.is_file() || !exts.iter().any(|e| has_ext(path, e)) {
            continue;
        }
        let parts = image::image_files(path);
        consumed.extend(parts.iter().cloned());
        out.push(image_entry(parts, folder, layout, platform)?);
    }
    Ok(out)
}

fn image_entry(
    files: Vec<PathBuf>,
    folder: Option<&Path>,
    layout: Layout,
    platform: Platform,
) -> Result<Entry> {
    let path = files[0].clone();
    let mut size = 0;
    for f in &files {
        size += fs::metadata(f)?.len();
    }
    let format = lower_ext(&path);
    let name_id = id_from_names(folder, &path);
    let entry = match image::inspect(&path) {
        Ok(info) => Entry {
            platform: info.platform,
            layout,
            id: if is_valid_game_id(&info.id) { Some(info.id.clone()) } else { name_id },
            title: Some(info.title.clone()),
            disc_number: info.disc_number,
            format,
            path,
            folder: folder.map(Path::to_path_buf),
            files,
            size,
            info: Some(info),
            error: None,
        },
        Err(e) => {
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase());
            let disc_number = if stem.as_deref() == Some("disc2") { 2 } else { 1 };
            Entry {
                platform,
                layout,
                id: name_id,
                title: None,
                disc_number,
                format,
                path,
                folder: folder.map(Path::to_path_buf),
                files,
                size,
                info: None,
                error: Some(e.to_string()),
            }
        }
    };
    Ok(entry)
}

/// An extracted GameCube disc. Its ID, title and disc number come from `sys/boot.bin`, which
/// starts with the disc header.
fn extracted_entry(folder: &Path) -> Result<Entry> {
    let mut header = [0u8; 0x60];
    let read =
        File::open(folder.join("sys").join("boot.bin")).and_then(|mut f| f.read_exact(&mut header));
    let name_id = id_from_names(Some(folder), folder);
    let (id, title, disc_number, error) = match read {
        Ok(()) => {
            let id = String::from_utf8_lossy(&header[..6]).into_owned();
            let title_bytes = header[0x20..].split(|b| *b == 0).next().unwrap_or_default();
            let title = String::from_utf8_lossy(title_bytes).trim().to_string();
            let id = if is_valid_game_id(&id) { Some(id) } else { name_id };
            (id, Some(title), header[6].saturating_add(1), None)
        }
        Err(e) => (name_id, None, 1, Some(format!("cannot read sys/boot.bin: {e}"))),
    };
    Ok(Entry {
        platform: Platform::GameCube,
        layout: Layout::Extracted,
        id,
        title,
        disc_number,
        format: "extracted".to_string(),
        path: folder.to_path_buf(),
        folder: Some(folder.to_path_buf()),
        files: Vec::new(),
        size: dir_size(folder)?,
        info: None,
        error,
    })
}

fn dir_size(dir: &Path) -> io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        total += if meta.is_dir() { dir_size(&entry.path())? } else { meta.len() };
    }
    Ok(total)
}

fn id_from_names(folder: Option<&Path>, file: &Path) -> Option<String> {
    let from = |p: &Path| {
        p.file_name().and_then(|n| game_id_from_name(&n.to_string_lossy()).map(str::to_string))
    };
    folder.and_then(from).or_else(|| from(file))
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        let key = |e: &Entry| {
            (
                e.title.is_none(),
                e.title.as_deref().unwrap_or_default().to_lowercase(),
                e.id.clone(),
                e.disc_number,
                e.path.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
}

fn is_hidden(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn lower_ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn root_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Wii => WII_DIR,
        Platform::GameCube => GAMECUBE_DIR,
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Wii => "Wii",
        Platform::GameCube => "GameCube",
    }
}

/// Key that tells games apart: platform and ID.
type GameKey = (bool, String);

fn game_key(e: &Entry) -> Option<GameKey> {
    e.id.clone().map(|id| (e.platform == Platform::Wii, id))
}

// ----------------------------------------------------------------------------------------------
// Finding games

/// Finds the games on a drive that match `query`: a game ID such as `RMGP01`, a title (whole or
/// part, case ignored), or the path of a game file or folder. An ID or title gives every disc
/// and every copy of that game; a path gives only the copies at that path.
pub fn find_games(drive: &Path, query: &str) -> Result<Vec<Entry>> {
    select(scan(drive)?, query)
}

fn select(entries: Vec<Entry>, query: &str) -> Result<Vec<Entry>> {
    let q = query.trim();
    if let Ok(path) = fs::canonicalize(q) {
        let hits: Vec<Entry> = entries.iter().filter(|e| entry_is_at(e, &path)).cloned().collect();
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    let upper = q.to_ascii_uppercase();
    let id = if is_valid_game_id(&upper) && entries.iter().any(|e| e.id.as_deref() == Some(&upper))
    {
        upper
    } else {
        let lower = q.to_lowercase();
        let names = |e: &Entry| -> Vec<String> {
            let mut v: Vec<String> = e.title.iter().map(|t| t.to_lowercase()).collect();
            if let Some(folder) = &e.folder
                && let Some(name) = folder.file_name()
            {
                let name = name.to_string_lossy().to_lowercase();
                let title = name.rsplit_once(" [").map_or(name.as_str(), |(t, _)| t).to_string();
                v.push(title);
            }
            v
        };
        let mut hits: Vec<&Entry> = entries.iter().filter(|e| names(e).contains(&lower)).collect();
        if hits.is_empty() && !lower.is_empty() {
            hits = entries.iter().filter(|e| names(e).iter().any(|n| n.contains(&lower))).collect();
        }
        let mut ids: Vec<String> = hits.iter().filter_map(|e| e.id.clone()).collect();
        ids.sort();
        ids.dedup();
        match ids.len() {
            0 => return Err(Error::NotOnDrive(q.to_string())),
            1 => ids.remove(0),
            _ => {
                let matches = ids
                    .iter()
                    .filter_map(|id| hits.iter().find(|e| e.id.as_ref() == Some(id)))
                    .map(|e| e.label())
                    .collect();
                return Err(Error::Ambiguous { query: q.to_string(), matches });
            }
        }
    };
    Ok(entries.into_iter().filter(|e| e.id.as_deref() == Some(&id)).collect())
}

fn entry_is_at(e: &Entry, path: &Path) -> bool {
    let same = |p: &Path| fs::canonicalize(p).is_ok_and(|c| c == path);
    same(&e.path) || e.files.iter().any(|f| same(f)) || e.folder.as_deref().is_some_and(same)
}

// ----------------------------------------------------------------------------------------------
// Duplicates

/// A disc that is on the drive more than once: twice in the same format, or in two formats.
#[derive(Debug, Clone, Serialize)]
pub struct Duplicate {
    /// Wii or GameCube.
    pub platform: Platform,
    /// Game ID.
    pub id: String,
    /// Disc number, starting at 1.
    pub disc_number: u8,
    /// Every copy.
    pub copies: Vec<Entry>,
}

/// The discs that are on the drive more than once, sorted by game ID.
pub fn duplicates(drive: &Path) -> Result<Vec<Duplicate>> {
    let mut groups: HashMap<(GameKey, u8), Vec<Entry>> = HashMap::new();
    for e in scan(drive)? {
        if let Some(key) = game_key(&e) {
            groups.entry((key, e.disc_number)).or_default().push(e);
        }
    }
    let mut out: Vec<Duplicate> = groups
        .into_iter()
        .filter(|(_, copies)| copies.len() > 1)
        .map(|(((_, id), disc_number), copies)| Duplicate {
            platform: copies[0].platform,
            id,
            disc_number,
            copies,
        })
        .collect();
    out.sort_by(|a, b| (&a.id, a.disc_number).cmp(&(&b.id, b.disc_number)));
    Ok(out)
}

// ----------------------------------------------------------------------------------------------
// Removing

/// How to remove games.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveMode {
    /// Move them to the Trash of the drive, where Finder shows them until the Trash is emptied.
    Trash,
    /// Delete them for good.
    Permanent,
}

/// A file or folder that was removed.
#[derive(Debug, Clone, Serialize)]
pub struct Removed {
    /// Where it was.
    pub path: PathBuf,
    /// Where it is now, when it went to the Trash.
    pub trashed_to: Option<PathBuf>,
}

/// What [`remove`] takes away for these games: the game's folder when it holds nothing else,
/// otherwise only the game's files.
pub fn removal_targets(entries: &[Entry]) -> Result<Vec<PathBuf>> {
    let selected: HashSet<&Path> =
        entries.iter().flat_map(|e| e.files.iter().map(PathBuf::as_path)).collect();
    let mut targets = Vec::new();
    let mut seen_folders = HashSet::new();
    for e in entries {
        match (&e.folder, e.layout) {
            (Some(folder), Layout::Extracted) => targets.push(folder.clone()),
            (Some(folder), _) => {
                if !seen_folders.insert(folder.clone()) {
                    continue;
                }
                let contents = visible_entries(folder)?.unwrap_or_default();
                if contents.iter().all(|p| selected.contains(p.as_path())) {
                    targets.push(folder.clone());
                } else {
                    targets.extend(
                        entries
                            .iter()
                            .filter(|x| x.folder.as_ref() == Some(folder))
                            .flat_map(|x| x.files.iter().cloned()),
                    );
                }
            }
            (None, _) => targets.extend(e.files.iter().cloned()),
        }
    }
    targets.sort();
    targets.dedup();
    Ok(targets)
}

/// Removes games from the drive, as [`removal_targets`] lists. To the Trash, this is all or
/// nothing: when one move fails, what was moved comes back.
pub fn remove(entries: &[Entry], mode: RemoveMode) -> Result<Vec<Removed>> {
    let targets = removal_targets(entries)?;
    match mode {
        RemoveMode::Trash => trash_all(&targets, trash_dir_for),
        RemoveMode::Permanent => {
            let mut out = Vec::new();
            for t in &targets {
                if fs::symlink_metadata(t)?.is_dir() {
                    fs::remove_dir_all(t)?;
                } else {
                    fs::remove_file(t)?;
                }
                out.push(Removed { path: t.clone(), trashed_to: None });
            }
            Ok(out)
        }
    }
}

fn trash_all(
    targets: &[PathBuf],
    trash_dir: impl Fn(&Path) -> io::Result<PathBuf>,
) -> Result<Vec<Removed>> {
    let mut done: Vec<Removed> = Vec::new();
    for t in targets {
        match trash_dir(t).and_then(|dir| move_into_dir(t, &dir)) {
            Ok(to) => done.push(Removed { path: t.clone(), trashed_to: Some(to) }),
            Err(e) => {
                for d in done.iter().rev() {
                    if let Some(to) = &d.trashed_to {
                        let _ = fs::rename(to, &d.path);
                    }
                }
                return Err(e.into());
            }
        }
    }
    Ok(done)
}

/// The Trash folder macOS uses for `path`: `~/.Trash` on the volume of the home folder, and
/// `.Trashes/<uid>` at the root of any other volume, such as a USB drive. Created when missing.
pub fn trash_dir_for(path: &Path) -> io::Result<PathBuf> {
    let dev = fs::symlink_metadata(path)?.dev();
    if let Some(home) = env::var_os("HOME").map(PathBuf::from)
        && fs::metadata(&home).is_ok_and(|m| m.dev() == dev)
    {
        let trash = home.join(".Trash");
        if !trash.is_dir() {
            DirBuilder::new().mode(0o700).create(&trash)?;
        }
        return Ok(trash);
    }
    let trashes = mount_point(path, dev)?.join(".Trashes");
    if !trashes.is_dir() {
        fs::create_dir(&trashes)?;
        // What macOS itself uses: everyone may add, nobody may list.
        let _ = fs::set_permissions(&trashes, fs::Permissions::from_mode(0o1333));
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let trash = trashes.join(uid.to_string());
    if !trash.is_dir() {
        DirBuilder::new().mode(0o700).create(&trash)?;
    }
    Ok(trash)
}

/// The root of the volume that holds `path`: the highest folder above it on the same device.
fn mount_point(path: &Path, dev: u64) -> io::Result<PathBuf> {
    let mut current = fs::canonicalize(path)?;
    while let Some(parent) = current.parent() {
        if fs::metadata(parent)?.dev() != dev {
            break;
        }
        current = parent.to_path_buf();
    }
    Ok(current)
}

/// Moves `path` into `dir`, adding ` 2`, ` 3` and so on to the name when it is taken.
fn move_into_dir(path: &Path, dir: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no name"))?;
    let is_dir = fs::symlink_metadata(path)?.is_dir();
    let dest = free_name(dir, name, is_dir);
    fs::rename(path, &dest)?;
    Ok(dest)
}

fn free_name(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let as_path = Path::new(name);
    let (stem, ext) = match (is_dir, as_path.file_stem(), as_path.extension()) {
        (false, Some(stem), Some(ext)) => (stem.to_os_string(), Some(ext.to_os_string())),
        _ => (name.to_os_string(), None),
    };
    (2u32..)
        .map(|n| {
            let mut candidate = OsString::from(&stem);
            candidate.push(format!(" {n}"));
            if let Some(ext) = &ext {
                candidate.push(".");
                candidate.push(ext);
            }
            dir.join(candidate)
        })
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap_or(first)
}

// ----------------------------------------------------------------------------------------------
// Renaming and tidying

/// One rename.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Move {
    /// Current path.
    pub from: PathBuf,
    /// New path.
    pub to: PathBuf,
}

/// What it takes to put one game in the layout loaders expect.
#[derive(Debug, Clone, Serialize)]
pub struct Fix {
    /// Wii or GameCube.
    pub platform: Platform,
    /// Game ID.
    pub id: String,
    /// Game title.
    pub title: String,
    /// What is wrong now, in words.
    pub problems: Vec<String>,
    /// The game's folder gets a new name or place, before the moves below.
    pub folder_move: Option<Move>,
    /// Files that get a new name or place, after the folder move.
    pub moves: Vec<Move>,
    /// Old folders, removed when nothing is left in them.
    pub cleanup: Vec<PathBuf>,
}

/// Something [`plan_tidy`] leaves alone, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    /// The file or folder.
    pub path: PathBuf,
    /// Why it is left alone.
    pub reason: String,
}

/// What [`plan_tidy`] found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TidyPlan {
    /// Games to fix.
    pub fixes: Vec<Fix>,
    /// Games left alone.
    pub skipped: Vec<Skipped>,
}

/// Result of [`apply`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct Applied {
    /// Old folders kept because other files are still in them.
    pub left_behind: Vec<PathBuf>,
}

/// Finds games whose folder or file names differ from what USB Loader GX, WiiFlow and
/// Nintendont expect, and plans the renames that fix them. Changes nothing; see [`apply`].
///
/// Expected: Wii games in `wbfs/Title [ID6]/ID6.wbfs` (`.wbf1` and on for parts, `ID6.iso` for
/// an ISO), GameCube games in `games/Title [ID6]/game.iso` and `disc2.iso` (`.ciso` for CISO).
/// A folder whose name already ends in the right ` [ID6]` keeps its title. Games that cannot be
/// read, and second copies of a disc, are left alone.
pub fn plan_tidy(drive: &Path) -> Result<TidyPlan> {
    let entries = scan(drive)?;
    Ok(plan(drive, &entries, None))
}

/// Plans renaming the folder of the game that matches `query` (see [`find_games`]) to
/// `Title [ID6]`, with `title` or else the disc's own title. Fixes file names too. `None` when
/// the game already has that name.
pub fn plan_rename(drive: &Path, query: &str, title: Option<&str>) -> Result<Option<Fix>> {
    let entries = scan(drive)?;
    let chosen = select(entries.clone(), query)?;
    let Some(id) = chosen.iter().find_map(|e| e.id.clone()) else {
        return Err(Error::NotOnDrive(query.to_string()));
    };
    let forced = Forced { id: &id, title };
    let mut result = plan(drive, &entries, Some(&forced));
    if let Some(skipped) = result.skipped.first() {
        return Err(Error::CannotRename { id, reason: skipped.reason.clone() });
    }
    Ok(result.fixes.pop())
}

struct Forced<'a> {
    id: &'a str,
    title: Option<&'a str>,
}

fn plan(drive: &Path, entries: &[Entry], forced: Option<&Forced<'_>>) -> TidyPlan {
    let mut out = TidyPlan::default();

    // Which games have files in each folder; a folder moves as a whole only when it holds one.
    let mut folder_users: HashMap<&Path, HashSet<String>> = HashMap::new();
    for e in entries {
        if let Some(folder) = &e.folder {
            let user = match game_key(e) {
                Some((wii, id)) if e.error.is_none() => format!("{wii}:{id}"),
                _ => format!("?:{}", e.path.display()),
            };
            folder_users.entry(folder).or_default().insert(user);
        }
    }

    let mut order: Vec<GameKey> = Vec::new();
    let mut groups: HashMap<GameKey, Vec<&Entry>> = HashMap::new();
    for e in entries {
        if let Some(f) = forced
            && e.id.as_deref() != Some(f.id)
        {
            continue;
        }
        if let Some(error) = &e.error {
            out.skipped
                .push(Skipped { path: e.path.clone(), reason: format!("cannot read it: {error}") });
            continue;
        }
        let Some(key) = game_key(e) else {
            out.skipped.push(Skipped { path: e.path.clone(), reason: "it has no game ID".into() });
            continue;
        };
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(e);
    }

    let mut used: HashSet<PathBuf> = HashSet::new();
    for key in order {
        let mut group = groups.remove(&key).unwrap_or_default();
        group.sort_by_key(|e| (e.disc_number, e.layout != Layout::Folder, e.path.clone()));
        let mut discs = HashSet::new();
        let mut keep = Vec::new();
        for e in group {
            if discs.insert(e.disc_number) {
                keep.push(e);
            } else {
                out.skipped.push(Skipped {
                    path: e.path.clone(),
                    reason: format!(
                        "another copy of {} is on the drive (see `drawer list --duplicates`)",
                        e.label()
                    ),
                });
            }
        }
        let forced_title = forced.map(|f| f.title);
        match plan_game(drive, &key.1, &keep, forced_title, &folder_users, &mut used) {
            Ok(Some(fix)) => out.fixes.push(fix),
            Ok(None) => {}
            Err(skipped) => out.skipped.push(skipped),
        }
    }
    out
}

/// Plans one game, all its discs. `forced_title` is `Some` for a rename: `Some(None)` takes the
/// disc's title.
fn plan_game(
    drive: &Path,
    id: &str,
    group: &[&Entry],
    forced_title: Option<Option<&str>>,
    folder_users: &HashMap<&Path, HashSet<String>>,
    used: &mut HashSet<PathBuf>,
) -> std::result::Result<Option<Fix>, Skipped> {
    let first = group[0];
    let skip = |e: &Entry, reason: String| Skipped { path: e.path.clone(), reason };
    let platform = first.platform;
    let disc_title = first.title.clone().unwrap_or_default();
    let root = drive.join(root_name(platform));

    for e in group {
        if platform == Platform::GameCube && e.disc_number > 2 {
            return Err(skip(e, "Nintendont reads disc 1 and disc 2 only".into()));
        }
        if platform == Platform::Wii && e.disc_number > 1 {
            return Err(skip(e, "loaders have no layout for a second Wii disc".into()));
        }
        if e.layout != Layout::Extracted && e.files.len() > 1 && e.format != "wbfs" {
            return Err(skip(e, "loaders read only WBFS files in parts".into()));
        }
        if e.layout == Layout::Extracted && group.len() > 1 {
            return Err(skip(e, "an extracted disc next to other discs of the same game".into()));
        }
    }

    let target_dir = match forced_title {
        Some(title) => game_dir(drive, platform, title.unwrap_or(&disc_title), id),
        None => group
            .iter()
            .filter_map(|e| e.folder.as_ref())
            .find(|f| f.parent() == Some(root.as_path()) && folder_name_ok(f, id))
            .cloned()
            .unwrap_or_else(|| game_dir(drive, platform, &disc_title, id)),
    };
    if used.contains(&target_dir) {
        return Err(skip(first, format!("another game also goes to {}", target_dir.display())));
    }

    // Move a whole folder when it holds only this game, so files such as covers come along.
    let mut source_folders: Vec<&PathBuf> = Vec::new();
    for e in group {
        if let Some(f) = &e.folder
            && !source_folders.contains(&f)
        {
            source_folders.push(f);
        }
    }
    let mut folder_move = None;
    if !source_folders.contains(&&target_dir) {
        let target_free = fs::symlink_metadata(&target_dir).is_err();
        folder_move = source_folders
            .iter()
            .find(|f| {
                folder_users.get(f.as_path()).is_some_and(|u| u.len() == 1)
                    && (target_free || same_file(f, &target_dir))
            })
            .map(|f| Move { from: (*f).clone(), to: target_dir.clone() });
    }
    if let Some(e) = group.iter().find(|e| e.layout == Layout::Extracted)
        && folder_move.is_none()
        && e.folder.as_ref() != Some(&target_dir)
    {
        return Err(skip(e, format!("{} already exists", target_dir.display())));
    }

    let rewrite = |p: &Path| -> PathBuf {
        if let Some(m) = &folder_move
            && let Ok(rest) = p.strip_prefix(&m.from)
        {
            return m.to.join(rest);
        }
        p.to_path_buf()
    };
    let mut moves = Vec::new();
    let mut problems = Vec::new();
    for e in group {
        let entry_root = match e.layout {
            Layout::Flat => e.path.parent(),
            Layout::Folder | Layout::Extracted => e.folder.as_deref().and_then(Path::parent),
        };
        if entry_root != Some(root.as_path()) {
            problems.push(format!(
                "a {} game outside {}/",
                platform_name(platform),
                root_name(platform)
            ));
        }
        if e.layout == Layout::Flat {
            problems.push("not in a folder of its own".to_string());
        }
        for (i, file) in e.files.iter().enumerate() {
            let to = target_dir.join(file_name(platform, id, e, i));
            let from = rewrite(file);
            if from == to {
                continue;
            }
            if fs::symlink_metadata(&to).is_ok() && !same_file(file, &to) || used.contains(&to) {
                return Err(skip(e, format!("{} already exists", to.display())));
            }
            if file.file_name() != to.file_name() {
                problems.push(format!(
                    "{} should be named {}",
                    file.file_name().unwrap_or_default().to_string_lossy(),
                    to.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            moves.push(Move { from, to });
        }
    }
    if let Some(m) = &folder_move
        && m.from.parent() == Some(root.as_path())
    {
        problems.push(format!(
            "folder {} should be named {}",
            m.from.file_name().unwrap_or_default().to_string_lossy(),
            m.to.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    if folder_move.is_none() && moves.is_empty() {
        return Ok(None);
    }
    problems.dedup();

    let cleanup: Vec<PathBuf> = source_folders
        .iter()
        .filter(|f| ***f != target_dir && folder_move.as_ref().is_none_or(|m| m.from != ***f))
        .map(|f| (*f).clone())
        .collect();
    used.insert(target_dir.clone());
    used.extend(moves.iter().map(|m| m.to.clone()));
    Ok(Some(Fix {
        platform,
        id: id.to_string(),
        title: disc_title,
        problems,
        folder_move,
        moves,
        cleanup,
    }))
}

/// Makes the changes of a [`Fix`]. All or nothing: when a rename fails, what was renamed goes
/// back. Old folders that are left empty (or hold only `.DS_Store` and `._` files) are removed.
pub fn apply(fix: &Fix) -> Result<Applied> {
    let mut created: Vec<PathBuf> = Vec::new();
    let mut moved_folder: Option<&Move> = None;
    let mut done: Vec<&Move> = Vec::new();
    let result = (|| -> Result<()> {
        if let Some(m) = &fix.folder_move {
            if let Some(parent) = m.to.parent() {
                create_dirs(parent, &mut created)?;
            }
            if fs::symlink_metadata(&m.to).is_ok() && !same_file(&m.from, &m.to) {
                return Err(Error::Exists(m.to.clone()));
            }
            fs::rename(&m.from, &m.to)?;
            moved_folder = Some(m);
        }
        for m in &fix.moves {
            if let Some(parent) = m.to.parent() {
                create_dirs(parent, &mut created)?;
            }
            if fs::symlink_metadata(&m.to).is_ok() && !same_file(&m.from, &m.to) {
                return Err(Error::Exists(m.to.clone()));
            }
            fs::rename(&m.from, &m.to)?;
            done.push(m);
        }
        Ok(())
    })();
    if let Err(e) = result {
        for m in done.iter().rev() {
            let _ = fs::rename(&m.to, &m.from);
        }
        if let Some(m) = moved_folder {
            let _ = fs::rename(&m.to, &m.from);
        }
        for dir in created.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        return Err(e);
    }
    let mut applied = Applied::default();
    for folder in &fix.cleanup {
        if !remove_if_empty(folder)? {
            applied.left_behind.push(folder.clone());
        }
    }
    Ok(applied)
}

/// Creates `dir` and the folders above it that are missing, and notes each one created.
fn create_dirs(dir: &Path, created: &mut Vec<PathBuf>) -> io::Result<()> {
    let missing: Vec<PathBuf> = dir
        .ancestors()
        .take_while(|a| !a.as_os_str().is_empty() && fs::symlink_metadata(a).is_err())
        .map(Path::to_path_buf)
        .collect();
    fs::create_dir_all(dir)?;
    created.extend(missing.into_iter().rev());
    Ok(())
}

/// Removes a folder that is empty or holds only files macOS leaves behind. `false` when it holds
/// anything else.
fn remove_if_empty(dir: &Path) -> io::Result<bool> {
    let read = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    let mut junk = Vec::new();
    for entry in read {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name == ".DS_Store" || name.starts_with("._")) && entry.file_type()?.is_file() {
            junk.push(entry.path());
        } else {
            return Ok(false);
        }
    }
    for j in junk {
        fs::remove_file(j)?;
    }
    fs::remove_dir(dir)?;
    Ok(true)
}

/// Whether two paths are the same file, as on a volume that ignores case.
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Whether a folder name is `Title [ID6]` (or `[ID6]`) with a title that is safe on every
/// file system.
fn folder_name_ok(folder: &Path, id: &str) -> bool {
    let Some(name) = folder.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    if name == format!("[{id}]") {
        return true;
    }
    name.strip_suffix(&format!(" [{id}]"))
        .is_some_and(|title| !title.is_empty() && folder_title(title) == title)
}

/// Folder of a game: `wbfs/Title [ID6]` or `games/Title [ID6]`.
pub fn game_dir(drive: &Path, platform: Platform, title: &str, id: &str) -> PathBuf {
    match platform {
        Platform::Wii => wii_game_dir(drive, title, id),
        Platform::GameCube => gamecube_game_dir(drive, title, id),
    }
}

/// Folder of a GameCube game on a drive: `games/Title [ID6]`.
pub fn gamecube_game_dir(drive: &Path, title: &str, id: &str) -> PathBuf {
    let title = folder_title(title);
    let name = if title.is_empty() { format!("[{id}]") } else { format!("{title} [{id}]") };
    drive.join(GAMECUBE_DIR).join(name)
}

/// File name of a GameCube disc for Nintendont: `game.iso` for disc 1, `disc2.iso` for disc 2,
/// with `ciso` in place of `iso` for a CISO image.
pub fn gamecube_file_name(disc_number: u8, ciso: bool) -> String {
    let stem = if disc_number == 2 { "disc2" } else { "game" };
    let ext = if ciso { "ciso" } else { "iso" };
    format!("{stem}.{ext}")
}

fn file_name(platform: Platform, id: &str, e: &Entry, index: usize) -> String {
    match platform {
        Platform::Wii if e.format == "wbfs" => wbfs_part_name(id, index),
        Platform::Wii => format!("{id}.{}", e.format),
        Platform::GameCube => gamecube_file_name(e.disc_number, e.format == "ciso"),
    }
}

// ----------------------------------------------------------------------------------------------
// GameCube games

/// Result of adding a GameCube game.
#[derive(Debug, Clone, Serialize)]
pub struct GameCubeAdded {
    /// The game.
    pub info: GameInfo,
    /// The file written: `games/Title [ID6]/game.iso` or `disc2.iso`.
    pub file: PathBuf,
    /// Bytes written.
    pub bytes_written: u64,
}

/// Checks whether a GameCube game can be added, without writing anything. Returns the game and
/// the file it would be written to.
pub fn check_add_gamecube(src: &Path, drive: &Path) -> Result<(GameInfo, PathBuf)> {
    let info = image::inspect(src)?;
    let target = gamecube_target(src, drive, &info, None)?;
    Ok((info, target))
}

/// Where a GameCube disc goes: next to the other disc of the same game when that is on the drive
/// in a folder of its own, otherwise in a new `games/Title [ID6]` folder.
fn gamecube_target(
    src: &Path,
    drive: &Path,
    info: &GameInfo,
    folder_name: Option<&OsStr>,
) -> Result<PathBuf> {
    if info.platform != Platform::GameCube {
        return Err(Error::NotGameCube(format!("{} [{}]", info.title, info.id)));
    }
    if !is_valid_game_id(&info.id) {
        return Err(Error::NotADisc(src.to_path_buf()));
    }
    if !(1..=2).contains(&info.disc_number) {
        return Err(Error::UnsupportedDisc { title: info.title.clone(), disc: info.disc_number });
    }
    let root = drive.join(GAMECUBE_DIR);
    let same_game: Vec<Entry> = scan(drive)?
        .into_iter()
        .filter(|e| e.platform == Platform::GameCube && e.id.as_deref() == Some(&info.id))
        .collect();
    if let Some(e) = same_game.iter().find(|e| e.disc_number == info.disc_number) {
        return Err(Error::AlreadyOnDrive { id: info.id.clone(), path: e.path.clone() });
    }
    let dir = same_game
        .iter()
        .filter(|e| e.layout == Layout::Folder)
        .filter_map(|e| e.folder.clone())
        .find(|f| f.parent() == Some(root.as_path()))
        .unwrap_or_else(|| match folder_name {
            Some(name) => root.join(name),
            None => gamecube_game_dir(drive, &info.title, &info.id),
        });
    Ok(dir.join(gamecube_file_name(info.disc_number, false)))
}

/// Adds a GameCube game to the drive for Nintendont, as a 1:1 ISO in `games/Title [ID6]/game.iso`
/// (`disc2.iso` for the second disc). GameCube images are at most 1.4 GB, so they fit FAT32 in
/// one file. Region is not checked: Nintendont plays games of every region.
///
/// Like [`drive::add`], the game is written to a hidden work folder on the drive and read back
/// first; only a game that passes moves into `games`, and on any failure nothing is left behind.
pub fn add_gamecube(
    src: &Path,
    drive: &Path,
    progress: &mut Progress<'_>,
) -> Result<GameCubeAdded> {
    let info = image::inspect(src)?;
    gamecube_target(src, drive, &info, None)?;

    let options = ConvertOptions::new(OutputFormat::Iso);
    let format_options = options.validate_for_write()?;
    let work = Staging::in_dir(drive.join(WORK_DIR).join(format!(
        "{}-{}-disc{}",
        info.id,
        std::process::id(),
        info.disc_number
    )))?;
    let staged_first = work.dir.join(gamecube_file_name(info.disc_number, false));
    let convert::Written { files: staged, bytes_written, .. } = convert::write_checked(
        &|| image::open(src),
        &staged_first,
        &options,
        &format_options,
        progress,
    )?;

    // Another run may have added the same disc meanwhile.
    let target = gamecube_target(src, drive, &info, None)?;
    let file = place(&staged, std::slice::from_ref(&target))?.remove(0);
    work.finish()?;
    let _ = fs::remove_dir(drive.join(WORK_DIR));
    Ok(GameCubeAdded { info, file, bytes_written })
}

/// Moves staged files into their folder, creating it, all or nothing.
fn place(staged: &[PathBuf], targets: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let Some(dir) = targets.first().and_then(|t| t.parent()) else {
        return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "no target folder")));
    };
    let created = fs::symlink_metadata(dir).is_err();
    fs::create_dir_all(dir)?;
    match convert::move_into_place(staged, targets) {
        Ok(files) => Ok(files),
        Err(e) => {
            if created {
                let _ = fs::remove_dir(dir);
            }
            Err(e)
        }
    }
}

// ----------------------------------------------------------------------------------------------
// Copying

/// How to copy.
#[derive(Debug, Clone, Copy, Default)]
pub struct CopyOptions {
    /// When the destination has the same game with another size, read both and compare their
    /// disc data. Slow, but it tells the same game in another format from a different copy.
    pub compare_digests: bool,
    /// Decide by revision instead of by size: the same game is there when both discs have the
    /// same revision, and another copy when the revisions differ. Quick, and right for a folder
    /// of RVZ files next to a drive of WBFS files; it does not prove the disc data is the same.
    /// Takes the place of [`CopyOptions::compare_digests`].
    pub match_revision: bool,
}

/// What [`plan_copy`] decided for a game.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CopyStatus {
    /// Not on the destination yet: it will be copied.
    ToCopy,
    /// Already on the destination, with the same size or the same disc data.
    AlreadyThere {
        /// The copy on the destination.
        existing: PathBuf,
    },
    /// The destination has this game, but not the same file. Never overwritten.
    OtherCopyThere {
        /// The copy on the destination.
        existing: PathBuf,
        /// How it differs.
        reason: String,
    },
    /// Left out.
    Skipped {
        /// Why.
        reason: String,
    },
}

/// A game found in a source, with what [`plan_copy`] decided for it.
#[derive(Debug, Clone, Serialize)]
pub struct CopyItem {
    /// The game in the source.
    pub source: Entry,
    /// What happens to it.
    pub status: CopyStatus,
}

/// Finds the games in `sources` and decides for each one whether it is copied to the drive
/// `dest`. A source is a drive (it has a `wbfs` or `games` folder) or a folder of images. A game
/// is already there when the destination has the same disc (same ID and disc number) with the
/// same size, or with the same disc data when [`CopyOptions::compare_digests`] is set.
pub fn plan_copy(
    sources: &[PathBuf],
    dest: &Path,
    options: &CopyOptions,
    progress: &mut Progress<'_>,
) -> Result<Vec<CopyItem>> {
    Ok(plan_with_drive(sources, dest, options, false, progress)?.0)
}

/// A source folder held against a drive: what [`plan_copy`] decides for each game in the source,
/// and the games on the drive that are not in the source.
#[derive(Debug, Clone, Serialize)]
pub struct SourceComparison {
    /// Every game in the source, with what [`plan_copy`] decided for it.
    pub items: Vec<CopyItem>,
    /// The games on the drive that no game in the source matches by ID and disc number.
    pub drive_only: Vec<Entry>,
}

/// Holds `sources` against the drive `dest`, in both directions: the games in the sources as
/// [`plan_copy`] plans them, and the games on the drive that are in none of the sources.
/// `progress` counts the games of the sources and stops the comparison when it returns false;
/// with [`CopyOptions::compare_digests`] it also reports the reading of each disc.
pub fn compare_source(
    sources: &[PathBuf],
    dest: &Path,
    options: &CopyOptions,
    progress: &mut Progress<'_>,
) -> Result<SourceComparison> {
    let (items, existing) = plan_with_drive(sources, dest, options, true, progress)?;
    let in_source: HashSet<(GameKey, u8)> = items
        .iter()
        .filter_map(|item| Some((game_key(&item.source)?, item.source.disc_number)))
        .collect();
    let drive_only = existing
        .into_iter()
        .filter(|e| game_key(e).is_some_and(|key| !in_source.contains(&(key, e.disc_number))))
        .collect();
    Ok(SourceComparison { items, drive_only })
}

/// The games in `sources`, read the way [`plan_copy`] and [`compare_source`] read them, without
/// a drive to hold them against: a folder of images up to three folders deep, a single image, or
/// a drive with `wbfs` and `games` folders.
pub fn list_source(sources: &[PathBuf]) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for src in sources {
        out.extend(source_entries(src)?);
    }
    Ok(out)
}

fn plan_with_drive(
    sources: &[PathBuf],
    dest: &Path,
    options: &CopyOptions,
    count_games: bool,
    progress: &mut Progress<'_>,
) -> Result<(Vec<CopyItem>, Vec<Entry>)> {
    let dest_canonical = fs::canonicalize(dest)?;
    let mut found = Vec::new();
    for src in sources {
        // The drive, a folder that holds it, or its game folders would read the drive's own games.
        // Another folder on the drive (loose images in USB/ISO) is a fine source.
        let src_canonical = fs::canonicalize(src)?;
        let in_games =
            ["wbfs", "games"].iter().any(|d| src_canonical.starts_with(dest_canonical.join(d)));
        if dest_canonical.starts_with(&src_canonical) || in_games {
            return Err(Error::SameDrive(src.clone()));
        }
        found.extend(source_entries(src)?);
    }
    let existing = scan(dest)?;
    let mut planned: HashMap<(GameKey, u8), PathBuf> = HashMap::new();
    let mut items = Vec::new();
    let total = found.len() as u64;
    for (done, source) in found.into_iter().enumerate() {
        if count_games && !progress(done as u64, total) {
            return Err(Error::Cancelled);
        }
        let status = copy_status(&source, &existing, &mut planned, options, progress)?;
        items.push(CopyItem { source, status });
    }
    if count_games && !progress(total, total) {
        return Err(Error::Cancelled);
    }
    Ok((items, existing))
}

fn copy_status(
    source: &Entry,
    existing: &[Entry],
    planned: &mut HashMap<(GameKey, u8), PathBuf>,
    options: &CopyOptions,
    progress: &mut Progress<'_>,
) -> Result<CopyStatus> {
    let skipped = |reason: &str| Ok(CopyStatus::Skipped { reason: reason.to_string() });
    if let Some(error) = &source.error {
        return skipped(&format!("cannot read it: {error}"));
    }
    if source.layout == Layout::Extracted {
        return skipped("an extracted disc: convert it to an image first");
    }
    let Some(key) = game_key(source) else {
        return skipped("it has no game ID");
    };
    if source.platform == Platform::GameCube && source.disc_number > 2 {
        return skipped("Nintendont reads disc 1 and disc 2 only");
    }
    let disc_key = (key.clone(), source.disc_number);
    if let Some(other) = planned.get(&disc_key) {
        return skipped(&format!("another copy of this disc is copied from {}", other.display()));
    }
    let same: Vec<&Entry> = existing
        .iter()
        .filter(|e| game_key(e).as_ref() == Some(&key) && e.disc_number == source.disc_number)
        .collect();
    if options.match_revision {
        // The source can be read (an unreadable one is skipped above), so its revision is known.
        let wanted = entry_revision(source);
        if let Some(e) = same.iter().find(|e| wanted.is_some() && entry_revision(e) == wanted) {
            return Ok(CopyStatus::AlreadyThere { existing: e.path.clone() });
        }
        if let Some(first) = same.iter().find(|e| entry_revision(e).is_some()) {
            return Ok(CopyStatus::OtherCopyThere {
                existing: first.path.clone(),
                reason: "another revision of this disc is on the drive".into(),
            });
        }
        if let Some(first) = same.first() {
            return Ok(CopyStatus::OtherCopyThere {
                existing: first.path.clone(),
                reason: "the copy on the drive cannot be read, so its revision is unknown".into(),
            });
        }
    }
    if let Some(e) = same.iter().find(|e| e.size == source.size) {
        return Ok(CopyStatus::AlreadyThere { existing: e.path.clone() });
    }
    if let Some(first) = same.first() {
        if options.compare_digests {
            let wanted = disc_sha1(&source.path, progress)?;
            for e in same.iter().filter(|e| e.info.is_some()) {
                if disc_sha1(&e.path, progress)? == wanted {
                    return Ok(CopyStatus::AlreadyThere { existing: e.path.clone() });
                }
            }
            return Ok(CopyStatus::OtherCopyThere {
                existing: first.path.clone(),
                reason: "a copy with other disc data is on the drive".into(),
            });
        }
        return Ok(CopyStatus::OtherCopyThere {
            existing: first.path.clone(),
            reason: "a copy of another size is on the drive (the same game in another format \
                     is told apart with --compare-digests)"
                .into(),
        });
    }
    planned.insert(disc_key, source.path.clone());
    Ok(CopyStatus::ToCopy)
}

/// The revision of a disc: from its header, or for a GameCube game stored extracted from byte 7
/// of its `sys/boot.bin`. `None` when the disc cannot be read.
fn entry_revision(e: &Entry) -> Option<u8> {
    if let Some(info) = &e.info {
        return Some(info.revision);
    }
    if e.layout != Layout::Extracted || e.error.is_some() {
        return None;
    }
    let mut header = [0u8; 8];
    File::open(e.path.join("sys").join("boot.bin"))
        .and_then(|mut f| f.read_exact(&mut header))
        .ok()?;
    Some(header[7])
}

fn disc_sha1(path: &Path, progress: &mut Progress<'_>) -> Result<Option<[u8; 20]>> {
    Ok(verify::digests(image::open(path)?, false, progress)?.sha1)
}

/// The games in a source: a drive in drive layout, or every image in a folder and the folders in
/// it (three levels deep).
fn source_entries(src: &Path) -> Result<Vec<Entry>> {
    if src.join(WII_DIR).is_dir() || src.join(GAMECUBE_DIR).is_dir() {
        return scan(src);
    }
    if src.is_file() {
        return images_in(&[src.to_path_buf()], None, Layout::Flat, Platform::Wii, &SOURCE_EXTS);
    }
    let mut out = Vec::new();
    collect_images(src, 0, &mut out)?;
    sort_entries(&mut out);
    Ok(out)
}

fn collect_images(dir: &Path, depth: usize, out: &mut Vec<Entry>) -> Result<()> {
    let items = visible_entries(dir)?.unwrap_or_default();
    out.extend(images_in(&items, None, Layout::Flat, Platform::Wii, &SOURCE_EXTS)?);
    if depth < MAX_SOURCE_DEPTH {
        for item in items.iter().filter(|p| p.is_dir()) {
            collect_images(item, depth + 1, out)?;
        }
    }
    Ok(())
}

/// Copies one game to the drive `dest`, in the layout of [`drive::add`] and [`add_gamecube`].
///
/// A Wii WBFS file and a GameCube ISO or CISO are copied as they are, part by part, and compared
/// byte for byte with the source; any other format is converted as [`drive::add`] and
/// [`add_gamecube`] do. Either way the game is written to a hidden work folder on the drive and
/// checked there first, and nothing is left behind on failure. Region is not checked. Returns
/// the files written.
pub fn copy_game(source: &Entry, dest: &Path, progress: &mut Progress<'_>) -> Result<Vec<PathBuf>> {
    let Some(info) = &source.info else {
        return Err(Error::NotADisc(source.path.clone()));
    };
    match (info.platform, source.format.as_str()) {
        (Platform::Wii, "wbfs") => {
            if let Some(existing) = drive::find(dest, &info.id)? {
                return Err(Error::AlreadyOnDrive { id: info.id.clone(), path: existing });
            }
            let dir = match kept_folder_name(source, &info.id) {
                Some(name) => dest.join(WII_DIR).join(name),
                None => wii_game_dir(dest, &info.title, &info.id),
            };
            let targets: Vec<PathBuf> =
                (0..source.files.len()).map(|i| dir.join(wbfs_part_name(&info.id, i))).collect();
            copy_checked(&source.files, &targets, dest, &info.id, progress, |first| {
                let disc = image::open(first)?;
                let missing = verify::loader_check(&disc, first)?;
                if !missing.is_empty() {
                    return Err(Error::VerifyFailed(format!(
                        "{} blocks with game data are missing from the WBFS file",
                        missing.len()
                    )));
                }
                Ok(())
            })
        }
        (Platform::GameCube, "iso" | "gcm" | "ciso") if source.files.len() == 1 => {
            let target =
                gamecube_target(&source.path, dest, info, kept_folder_name(source, &info.id))?;
            let target = target
                .with_file_name(gamecube_file_name(info.disc_number, source.format == "ciso"));
            copy_checked(&source.files, &[target], dest, &info.id, progress, |first| {
                let copied = image::inspect(first)?;
                if copied.id != info.id || copied.disc_number != info.disc_number {
                    return Err(Error::VerifyFailed("the copy reads as another disc".into()));
                }
                Ok(())
            })
        }
        (Platform::Wii, _) => {
            let options = AddOptions {
                console: None,
                allow_other_region: true,
                remove_update_partition: false,
            };
            Ok(drive::add(&source.path, dest, &options, progress)?.files)
        }
        (Platform::GameCube, _) => Ok(vec![add_gamecube(&source.path, dest, progress)?.file]),
    }
}

/// The name of the source's own folder, when it is a `Title [ID6]` name loaders read, so a title
/// chosen by hand comes along.
fn kept_folder_name<'a>(source: &'a Entry, id: &str) -> Option<&'a OsStr> {
    let folder = source.folder.as_deref().filter(|f| folder_name_ok(f, id))?;
    folder.file_name()
}

/// Copies files to a work folder on the drive, compares them with the sources, runs `check` on
/// the first one, and moves them into place.
fn copy_checked(
    sources: &[PathBuf],
    targets: &[PathBuf],
    drive: &Path,
    id: &str,
    progress: &mut Progress<'_>,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    let work =
        Staging::in_dir(drive.join(WORK_DIR).join(format!("{id}-{}-copy", std::process::id())))?;
    let mut staged = Vec::new();
    for t in targets {
        let name = t.file_name().ok_or_else(|| Error::Exists(t.clone()))?;
        staged.push(work.dir.join(name));
    }
    let mut total = 0;
    for s in sources {
        total += fs::metadata(s)?.len();
    }
    let total = total * 2;
    let mut done = 0;
    let mut buf = vec![0u8; 8 * 1024 * 1024];
    for (from, to) in sources.iter().zip(&staged) {
        let mut input = File::open(from)?;
        let mut output = File::create_new(to)?;
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
            done += n as u64;
            if !progress(done, total) {
                return Err(Error::Cancelled);
            }
        }
        output.sync_all()?;
    }
    let mut other = vec![0u8; buf.len()];
    for (from, to) in sources.iter().zip(&staged) {
        let mut a = File::open(from)?;
        let mut b = File::open(to)?;
        loop {
            let n = read_full(&mut a, &mut buf)?;
            let m = read_full(&mut b, &mut other)?;
            if n != m || buf[..n] != other[..m] {
                return Err(Error::VerifyFailed(format!(
                    "the copy of {} differs from the original",
                    from.display()
                )));
            }
            if n == 0 {
                break;
            }
            done += n as u64;
            if !progress(done, total) {
                return Err(Error::Cancelled);
            }
        }
    }
    check(&staged[0])?;
    let files = place(&staged, targets)?;
    work.finish()?;
    let _ = fs::remove_dir(drive.join(WORK_DIR));
    Ok(files)
}

/// Reads until `buf` is full or the file ends.
fn read_full(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        platform: Platform,
        layout: Layout,
        files: Vec<PathBuf>,
        folder: Option<PathBuf>,
    ) -> Entry {
        let format = lower_ext(&files[0]);
        Entry {
            platform,
            layout,
            id: Some("RMGP01".into()),
            title: Some("Super Mario Galaxy".into()),
            disc_number: 1,
            format,
            path: files[0].clone(),
            folder,
            files,
            size: 1,
            info: None,
            error: None,
        }
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn folder_names_loaders_expect() {
        assert!(folder_name_ok(Path::new("wbfs/Super Mario Galaxy [RMGP01]"), "RMGP01"));
        assert!(folder_name_ok(Path::new("wbfs/My own name [RMGP01]"), "RMGP01"));
        assert!(folder_name_ok(Path::new("wbfs/[RMGP01]"), "RMGP01"));
        assert!(!folder_name_ok(Path::new("wbfs/Super Mario Galaxy [RMGE01]"), "RMGP01"));
        assert!(!folder_name_ok(Path::new("wbfs/Super Mario Galaxy"), "RMGP01"));
        assert!(!folder_name_ok(Path::new("wbfs/Zelda: TP [RMGP01]"), "RMGP01"));
        assert!(!folder_name_ok(Path::new("wbfs/Super Mario Galaxy[RMGP01]"), "RMGP01"));
    }

    #[test]
    fn gamecube_names_follow_nintendont() {
        assert_eq!(gamecube_file_name(1, false), "game.iso");
        assert_eq!(gamecube_file_name(2, false), "disc2.iso");
        assert_eq!(gamecube_file_name(1, true), "game.ciso");
        assert_eq!(
            gamecube_game_dir(Path::new("/V"), "Tales: Symphonia", "GQSPAF"),
            Path::new("/V/games/Tales Symphonia [GQSPAF]")
        );
    }

    #[test]
    fn a_flat_split_wii_game_moves_into_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path();
        let first = drive.join("wbfs/RMGP01.wbfs");
        let second = drive.join("wbfs/RMGP01.wbf1");
        touch(&first);
        touch(&second);
        let e = entry(Platform::Wii, Layout::Flat, vec![first.clone(), second.clone()], None);
        let plan = plan(drive, &[e], None);
        assert!(plan.skipped.is_empty(), "{:?}", plan.skipped);
        let fix = &plan.fixes[0];
        let target = drive.join("wbfs/Super Mario Galaxy [RMGP01]");
        assert!(fix.folder_move.is_none());
        assert_eq!(fix.moves[0], Move { from: first.clone(), to: target.join("RMGP01.wbfs") });
        assert_eq!(fix.moves[1], Move { from: second, to: target.join("RMGP01.wbf1") });
        assert!(fix.problems.iter().any(|p| p.contains("folder of its own")));
        assert!(first.exists(), "planning changed something");

        apply(fix).unwrap();
        assert!(target.join("RMGP01.wbfs").is_file());
        assert!(target.join("RMGP01.wbf1").is_file());
        assert!(!first.exists());
    }

    #[test]
    fn a_wii_file_with_another_name_is_renamed_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path();
        let folder = drive.join("wbfs/Mario [RMGP01]");
        let file = folder.join("game.wbfs");
        touch(&file);
        let e = entry(Platform::Wii, Layout::Folder, vec![file.clone()], Some(folder.clone()));
        let plan = plan(drive, std::slice::from_ref(&e), None);
        let fix = &plan.fixes[0];
        assert!(fix.folder_move.is_none(), "a folder with the right ID keeps its title");
        assert_eq!(fix.moves, vec![Move { from: file, to: folder.join("RMGP01.wbfs") }]);

        // A rename takes the disc's title, and moves the folder as a whole.
        touch(&folder.join("cover.png"));
        let forced = Forced { id: "RMGP01", title: None };
        let plan = super::plan(drive, &[e], Some(&forced));
        let fix = &plan.fixes[0];
        let target = drive.join("wbfs/Super Mario Galaxy [RMGP01]");
        assert_eq!(fix.folder_move, Some(Move { from: folder.clone(), to: target.clone() }));
        assert_eq!(fix.moves[0].from, target.join("game.wbfs"));
        apply(fix).unwrap();
        assert!(target.join("RMGP01.wbfs").is_file());
        assert!(target.join("cover.png").is_file(), "the cover did not come along");
        assert!(!folder.exists());
    }

    #[test]
    fn a_failed_apply_puts_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path();
        let a = drive.join("wbfs/RMGP01.wbfs");
        let b = drive.join("wbfs/RMGP01.wbf1");
        touch(&a);
        touch(&b);
        let target = drive.join("wbfs/Super Mario Galaxy [RMGP01]");
        let fix = Fix {
            platform: Platform::Wii,
            id: "RMGP01".into(),
            title: "Super Mario Galaxy".into(),
            problems: vec![],
            folder_move: None,
            moves: vec![
                Move { from: a.clone(), to: target.join("RMGP01.wbfs") },
                Move { from: drive.join("wbfs/missing.wbf1"), to: target.join("RMGP01.wbf1") },
            ],
            cleanup: vec![],
        };
        assert!(apply(&fix).is_err());
        assert!(a.is_file(), "the first file was not put back");
        assert!(!target.exists(), "the new folder was left behind");
    }

    #[test]
    fn games_go_to_the_trash_and_come_back_when_one_fails() {
        let dir = tempfile::tempdir().unwrap();
        let trash = dir.path().join("trash");
        fs::create_dir(&trash).unwrap();
        let game = dir.path().join("wbfs/Super Mario Galaxy [RMGP01]");
        touch(&game.join("RMGP01.wbfs"));
        // A game of the same name is already in the Trash.
        fs::create_dir(trash.join("Super Mario Galaxy [RMGP01]")).unwrap();
        let removed = trash_all(std::slice::from_ref(&game), |_| Ok(trash.clone())).unwrap();
        assert_eq!(removed[0].trashed_to, Some(trash.join("Super Mario Galaxy [RMGP01] 2")));
        assert!(!game.exists());

        let flat = dir.path().join("wbfs/SB4P01.wbfs");
        touch(&flat);
        let missing = dir.path().join("wbfs/missing.wbfs");
        assert!(trash_all(&[flat.clone(), missing], |_| Ok(trash.clone())).is_err());
        assert!(flat.is_file(), "the first file was not put back");
    }

    #[test]
    fn free_names_keep_the_extension_of_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("RMGP01.wbfs"), b"").unwrap();
        assert_eq!(
            free_name(dir.path(), OsStr::new("RMGP01.wbfs"), false),
            dir.path().join("RMGP01 2.wbfs")
        );
        fs::create_dir(dir.path().join("Dr. Mario [X]")).unwrap();
        assert_eq!(
            free_name(dir.path(), OsStr::new("Dr. Mario [X]"), true),
            dir.path().join("Dr. Mario [X] 2")
        );
    }

    #[test]
    fn the_mount_point_is_above_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let dev = fs::metadata(dir.path()).unwrap().dev();
        let mount = mount_point(dir.path(), dev).unwrap();
        assert!(fs::canonicalize(dir.path()).unwrap().starts_with(&mount));
    }
}
