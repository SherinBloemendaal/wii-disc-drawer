//! A USB drive with games in a `wbfs` folder, as USB Loader GX, WiiFlow and CFG read it.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::{
    Error, Progress, Result,
    convert::{self, ConvertOptions, OutputFormat, Staging},
    image::{self, GameInfo, Platform},
    layout::{self, game_id_from_name, wii_game_dir},
    region::{self, Region},
    verify::Match,
};

/// Hidden folder at the root of the drive for work in progress. Loaders do not look there.
const WORK_DIR: &str = ".wii-disc-drawer";

/// A game found on the drive.
#[derive(Debug, Clone, Serialize)]
pub struct DriveGame {
    /// The first file of the game (`ID6.wbfs`).
    pub path: PathBuf,
    /// Game ID from the folder or file name.
    pub id: Option<String>,
    /// What the disc says about itself, or why it could not be read.
    pub info: std::result::Result<GameInfo, String>,
}

/// Lists the Wii games in `drive/wbfs`, in both the folder layout (`wbfs/Title [ID6]/ID6.wbfs`)
/// and the older flat layout (`wbfs/ID6.wbfs`). Sorted by title.
pub fn list(drive: &Path) -> Result<Vec<DriveGame>> {
    let wbfs_dir = drive.join("wbfs");
    let mut games = Vec::new();
    let entries = match fs::read_dir(&wbfs_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(games),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if is_hidden(&name) {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            for inner in fs::read_dir(&path)? {
                let inner = inner?;
                if !is_hidden(&inner.file_name()) && has_ext(&inner.path(), "wbfs") {
                    games.push(game_at(inner.path(), &name));
                }
            }
        } else if file_type.is_file() && has_ext(&path, "wbfs") {
            games.push(game_at(path, &name));
        }
    }
    games.sort_by_key(|g| match &g.info {
        Ok(i) => (0, i.title.to_lowercase()),
        Err(_) => (1, g.path.to_string_lossy().to_lowercase()),
    });
    Ok(games)
}

fn game_at(path: PathBuf, outer_name: &OsStr) -> DriveGame {
    let id = game_id_from_name(&outer_name.to_string_lossy())
        .or_else(|| path.file_name().and_then(|n| n.to_str()).and_then(game_id_from_name))
        .map(str::to_string);
    let info = image::inspect(&path).map_err(|e| e.to_string());
    DriveGame { path, id, info }
}

fn is_hidden(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// How to add a game.
#[derive(Debug, Clone)]
pub struct AddOptions {
    /// Region of the Wii the drive is for. `None` skips the region check.
    pub console: Option<Region>,
    /// Add the game even when its region differs from the console's.
    pub allow_other_region: bool,
    /// Leave out the update partition. Off by default.
    pub remove_update_partition: bool,
}

/// Result of adding a game.
#[derive(Debug, Clone, Serialize)]
pub struct Added {
    /// The game.
    pub info: GameInfo,
    /// Files written, first part first.
    pub files: Vec<PathBuf>,
    /// Bytes written.
    pub bytes_written: u64,
    /// How the written game matches the source.
    pub matched: Match,
}

/// Checks whether a game can be added, without writing anything.
pub fn check_add(src: &Path, drive: &Path, options: &AddOptions) -> Result<GameInfo> {
    let info = image::inspect(src)?;
    precheck(&info, drive, options)?;
    Ok(info)
}

fn precheck(info: &GameInfo, drive: &Path, options: &AddOptions) -> Result<()> {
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
    if let Some(existing) = find(drive, &info.id)? {
        return Err(Error::AlreadyOnDrive { id: info.id.clone(), path: existing });
    }
    Ok(())
}

/// Finds a game on the drive by ID, by folder or file name.
pub fn find(drive: &Path, id: &str) -> Result<Option<PathBuf>> {
    let wbfs_dir = drive.join("wbfs");
    let entries = match fs::read_dir(&wbfs_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if is_hidden(&name) {
            continue;
        }
        if game_id_from_name(&name.to_string_lossy()) == Some(id) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

/// Adds a Wii game to the drive as `wbfs/Title [ID6]/ID6.wbfs`, split for FAT32.
///
/// The game is written to a hidden work folder on the drive first and checked there. Only a
/// game that passes the check is moved into `wbfs`. On any failure, or when stopped, nothing is
/// left behind.
pub fn add(
    src: &Path,
    drive: &Path,
    options: &AddOptions,
    progress: &mut Progress<'_>,
) -> Result<Added> {
    let info = image::inspect(src)?;
    precheck(&info, drive, options)?;
    if !layout::is_valid_game_id(&info.id) {
        return Err(Error::NotADisc(src.to_path_buf()));
    }

    let convert_options = ConvertOptions {
        remove_update_partition: options.remove_update_partition,
        ..ConvertOptions::for_drive()
    };
    let target_dir = wii_game_dir(drive, &info.title, &info.id);
    let first_name = layout::wbfs_part_name(&info.id, 0);

    let work =
        Staging::in_dir(drive.join(WORK_DIR).join(format!("{}-{}", info.id, std::process::id())))?;
    let staged_first = work.dir.join(&first_name);
    let disc = image::open(src)?;
    let format_options = convert_options_nod(&convert_options)?;
    let (staged, bytes_written, source) = convert::write_disc(
        disc,
        &staged_first,
        &convert_options,
        &format_options,
        true,
        progress,
    )?;
    let (_, matched) =
        convert::check_written(src, &staged_first, &convert_options, &source, progress)?;

    // Another run may have added the same game meanwhile.
    if let Some(existing) = find(drive, &info.id)? {
        return Err(Error::AlreadyOnDrive { id: info.id.clone(), path: existing });
    }
    let created_dir = !target_dir.exists();
    fs::create_dir_all(&target_dir)?;
    let targets: Vec<PathBuf> = (0..staged.len())
        .map(|i| convert::part_path(&target_dir.join(&first_name), OutputFormat::Wbfs, i))
        .collect();
    let files = match convert::move_into_place(&staged, &targets) {
        Ok(files) => files,
        Err(e) => {
            if created_dir {
                let _ = fs::remove_dir(&target_dir);
            }
            return Err(e);
        }
    };
    work.finish()?;
    // Leave the work folder only when it is empty; other runs may still use it.
    let _ = fs::remove_dir(drive.join(WORK_DIR));
    Ok(Added { info, files, bytes_written, matched })
}

fn convert_options_nod(options: &ConvertOptions) -> Result<nod::write::FormatOptions> {
    options.validate_for_write()
}

/// Free space on the volume that holds `path`, in bytes.
pub fn free_space(path: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c` is a valid NUL-terminated path and `stat` points to writable memory of the
    // right size; statvfs fills it completely when it returns 0.
    let rc = unsafe { libc::statvfs(c.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs returned 0, so the struct is initialised.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion)]
    Ok(u64::from(stat.f_bavail) * u64::from(stat.f_frsize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_nothing_without_a_wbfs_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
        assert!(find(dir.path(), "RMGP01").unwrap().is_none());
    }

    #[test]
    fn finds_games_by_folder_or_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let wbfs = dir.path().join("wbfs");
        fs::create_dir_all(wbfs.join("Super Mario Galaxy [RMGP01]")).unwrap();
        fs::write(wbfs.join("SB4P01.wbfs"), b"").unwrap();
        fs::create_dir_all(wbfs.join(".hidden [RZDP01]")).unwrap();
        assert!(find(dir.path(), "RMGP01").unwrap().is_some());
        assert!(find(dir.path(), "SB4P01").unwrap().is_some());
        assert!(find(dir.path(), "RZDP01").unwrap().is_none());
    }

    #[test]
    fn unreadable_games_are_listed_with_their_error() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("wbfs").join("Broken [RMGP01]");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("RMGP01.wbfs"), b"not a disc").unwrap();
        let games = list(dir.path()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].id.as_deref(), Some("RMGP01"));
        assert!(games[0].info.is_err());
    }

    #[test]
    fn free_space_of_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_space(dir.path()).unwrap() > 0);
    }
}
