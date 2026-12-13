//! Covers from GameTDB, saved where USB Loader GX and WiiFlow look for them.
//!
//! Covers are fetched from `https://art.gametdb.com/wii/<kind>/<language>/<ID6>.png` and saved
//! as `<ID6>.png`:
//!
//! | Kind      | GameTDB folder              | USB Loader GX                     | WiiFlow             |
//! | --------- | --------------------------- | --------------------------------- | ------------------- |
//! | 2D box    | `cover`                     | `apps/usbloader_gx/images/2D/`    | `wiiflow/covers/`   |
//! | 3D box    | `cover3D`                   | `apps/usbloader_gx/images/`       |                     |
//! | Disc      | `disc`                      | `apps/usbloader_gx/images/disc/`  |                     |
//! | Full      | `coverfullHQ`, `coverfull`  | `apps/usbloader_gx/images/full/`  | `wiiflow/boxcovers/`|
//!
//! These are the folders both loaders use when their settings are left as they are. USB Loader
//! GX keeps them on the device it starts from, so they go to the SD card or the USB drive that
//! holds `apps/usbloader_gx`.

use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::Serialize;

use super::http::{Fetch, RateLimiter};
use crate::{Error, Result, layout::is_valid_game_id};

/// Where GameTDB serves Wii covers.
pub const ART_URL: &str = "https://art.gametdb.com/wii";

/// Largest cover accepted. A high quality full cover is a few MB.
const COVER_LIMIT: u64 = 16 * 1024 * 1024;

/// Kind of cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverKind {
    /// Front of the box, flat.
    Box2d,
    /// The box in 3D.
    Box3d,
    /// The disc label.
    Disc,
    /// Front, spine and back of the box.
    Full,
}

impl CoverKind {
    /// Every kind.
    pub const ALL: [CoverKind; 4] =
        [CoverKind::Box2d, CoverKind::Box3d, CoverKind::Disc, CoverKind::Full];

    /// GameTDB folders for this kind, best first.
    pub fn art_folders(self) -> &'static [&'static str] {
        match self {
            CoverKind::Box2d => &["cover"],
            CoverKind::Box3d => &["cover3D"],
            CoverKind::Disc => &["disc"],
            CoverKind::Full => &["coverfullHQ", "coverfull"],
        }
    }

    /// User-facing name.
    pub fn label(self) -> &'static str {
        match self {
            CoverKind::Box2d => "2D box",
            CoverKind::Box3d => "3D box",
            CoverKind::Disc => "disc",
            CoverKind::Full => "full cover",
        }
    }
}

impl fmt::Display for CoverKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A loader whose cover folders are filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Loader {
    /// USB Loader GX.
    UsbLoaderGx,
    /// WiiFlow and WiiFlow Lite.
    WiiFlow,
}

impl Loader {
    /// Folder for covers of `kind`, relative to the root of the SD card or drive, or `None` when
    /// the loader does not show that kind.
    pub fn folder(self, kind: CoverKind) -> Option<&'static str> {
        match (self, kind) {
            (Loader::UsbLoaderGx, CoverKind::Box3d) => Some("apps/usbloader_gx/images"),
            (Loader::UsbLoaderGx, CoverKind::Box2d) => Some("apps/usbloader_gx/images/2D"),
            (Loader::UsbLoaderGx, CoverKind::Full) => Some("apps/usbloader_gx/images/full"),
            (Loader::UsbLoaderGx, CoverKind::Disc) => Some("apps/usbloader_gx/images/disc"),
            (Loader::WiiFlow, CoverKind::Box2d) => Some("wiiflow/covers"),
            (Loader::WiiFlow, CoverKind::Full) => Some("wiiflow/boxcovers"),
            (Loader::WiiFlow, CoverKind::Box3d | CoverKind::Disc) => None,
        }
    }

    /// User-facing name.
    pub fn label(self) -> &'static str {
        match self {
            Loader::UsbLoaderGx => "USB Loader GX",
            Loader::WiiFlow => "WiiFlow",
        }
    }
}

/// Where a cover of `kind` for game `id` goes for `loader`, under `root`.
pub fn cover_path(root: &Path, loader: Loader, kind: CoverKind, id: &str) -> Option<PathBuf> {
    Some(root.join(loader.folder(kind)?).join(format!("{id}.png")))
}

/// URL of a cover on GameTDB.
pub fn cover_url(folder: &str, language: &str, id: &str) -> String {
    format!("{ART_URL}/{folder}/{language}/{id}.png")
}

/// GameTDB language folders to try for a game, best first.
///
/// The fourth character of the ID says which market the disc was made for. A disc for one
/// country gets that country's cover, then the English one. A disc for all of Europe (`P`) gets
/// the user's language first, then English. American discs use `US`, Japanese `JA` and Korean
/// `KO`.
pub fn languages_for(id: &str, preferred: &str) -> Vec<String> {
    let preferred = art_language(preferred);
    let order: Vec<&str> = match id.as_bytes().get(3) {
        Some(b'E' | b'N') => vec!["US", "EN"],
        Some(b'J') => vec!["JA", "EN"],
        Some(b'K' | b'Q' | b'T') => vec!["KO", "EN"],
        Some(b'W') => vec!["ZH", "EN"],
        Some(b'D') => vec!["DE", "EN"],
        Some(b'F') => vec!["FR", "EN"],
        Some(b'S') => vec!["ES", "EN"],
        Some(b'I') => vec!["IT", "EN"],
        Some(b'H') => vec!["NL", "EN"],
        Some(b'R') => vec!["RU", "EN"],
        Some(b'U') => vec!["AU", "EN"],
        Some(b'P' | b'X' | b'Y' | b'Z' | b'L' | b'M' | b'V') => vec![&preferred, "EN"],
        _ => vec![&preferred, "EN", "US", "JA"],
    };
    let mut out: Vec<String> = Vec::with_capacity(order.len());
    for lang in order {
        if !out.iter().any(|l| l == lang) {
            out.push(lang.to_string());
        }
    }
    out
}

/// GameTDB's cover folder for a title language: the Chinese title languages share `ZH`.
fn art_language(language: &str) -> String {
    let language = language.trim().to_ascii_uppercase();
    if language.starts_with("ZH") { "ZH".into() } else { language }
}

/// One cover to fetch: a game, a kind, and every place it is still missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoverJob {
    /// Game ID.
    pub id: String,
    /// Kind of cover.
    pub kind: CoverKind,
    /// Files to write. One download serves every loader that wants this kind.
    pub targets: Vec<PathBuf>,
}

/// What [`plan`] found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CoverPlan {
    /// Covers to fetch.
    pub jobs: Vec<CoverJob>,
    /// Covers that are already there, and stay as they are.
    pub present: usize,
}

/// Works out which covers are missing under `root`, for these games, loaders and kinds. Kinds a
/// loader does not show are left out for that loader. IDs that are no valid game ID are ignored.
pub fn plan(root: &Path, ids: &[String], loaders: &[Loader], kinds: &[CoverKind]) -> CoverPlan {
    let mut plan = CoverPlan::default();
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        if !is_valid_game_id(id) || !seen.insert(id.clone()) {
            continue;
        }
        for &kind in kinds {
            let mut targets = Vec::new();
            for &loader in loaders {
                let Some(path) = cover_path(root, loader, kind, id) else { continue };
                if path.exists() {
                    plan.present += 1;
                } else if !targets.contains(&path) {
                    targets.push(path);
                }
            }
            if !targets.is_empty() {
                plan.jobs.push(CoverJob { id: id.clone(), kind, targets });
            }
        }
    }
    plan
}

/// Result of one [`fetch_cover`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "result")]
pub enum CoverOutcome {
    /// Saved, from this language folder.
    Saved {
        /// Language folder it came from, such as `EN`.
        language: String,
        /// Files written.
        files: Vec<PathBuf>,
    },
    /// GameTDB has no such cover in any of the languages tried.
    NotFound,
}

/// Fetches one cover, trying the languages of [`languages_for`] and, for full covers, the high
/// quality one first. Every request waits for `limiter`. The cover is saved to each target that
/// is still missing: written next to it under a hidden name and then renamed, so a loader never
/// sees half a file and an existing file is never overwritten.
pub fn fetch_cover(
    job: &CoverJob,
    preferred_language: &str,
    fetch: &mut dyn Fetch,
    limiter: &mut RateLimiter,
) -> Result<CoverOutcome> {
    if !is_valid_game_id(&job.id) {
        return Err(Error::Network(format!("{} is no game ID", job.id)));
    }
    for language in languages_for(&job.id, preferred_language) {
        for folder in job.kind.art_folders() {
            let url = cover_url(folder, &language, &job.id);
            limiter.wait();
            let Some(bytes) = fetch.get(&url, COVER_LIMIT)? else { continue };
            if !bytes.starts_with(PNG_SIGNATURE) {
                return Err(Error::Network(format!("{url}: the answer is no PNG picture")));
            }
            let mut files = Vec::new();
            for target in &job.targets {
                if save_new(target, &bytes)? {
                    files.push(target.clone());
                }
            }
            return Ok(CoverOutcome::Saved { language, files });
        }
    }
    Ok(CoverOutcome::NotFound)
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Writes `bytes` to `path` unless something is there already. Returns whether it wrote.
fn save_new(path: &Path, bytes: &[u8]) -> Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    let dir = path.parent().ok_or_else(|| Error::Exists(path.to_path_buf()))?;
    fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = dir.join(format!(".{name}.part"));
    fs::write(&part, bytes)?;
    // FAT32 has no hard links, so the check and the rename are two steps. Only this tool writes
    // these files, and it writes each one once.
    if path.exists() {
        let _ = fs::remove_file(&part);
        return Ok(false);
    }
    if let Err(e) = fs::rename(&part, path) {
        let _ = fs::remove_file(&part);
        return Err(e.into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, time::Duration};

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake picture";

    /// Serves the URLs it was given and 404 for the rest, and records every request.
    #[derive(Default)]
    struct FakeArt {
        files: HashMap<String, Vec<u8>>,
        asked: Vec<String>,
    }

    impl Fetch for FakeArt {
        fn get(&mut self, url: &str, _limit: u64) -> Result<Option<Vec<u8>>> {
            self.asked.push(url.to_string());
            Ok(self.files.get(url).cloned())
        }
    }

    fn no_wait() -> RateLimiter {
        RateLimiter::new(Duration::ZERO)
    }

    #[test]
    fn folders_follow_the_loaders() {
        let root = Path::new("/sd");
        assert_eq!(
            cover_path(root, Loader::UsbLoaderGx, CoverKind::Box3d, "RMGP01").unwrap(),
            Path::new("/sd/apps/usbloader_gx/images/RMGP01.png")
        );
        assert_eq!(
            cover_path(root, Loader::UsbLoaderGx, CoverKind::Box2d, "RMGP01").unwrap(),
            Path::new("/sd/apps/usbloader_gx/images/2D/RMGP01.png")
        );
        assert_eq!(
            cover_path(root, Loader::UsbLoaderGx, CoverKind::Full, "RMGP01").unwrap(),
            Path::new("/sd/apps/usbloader_gx/images/full/RMGP01.png")
        );
        assert_eq!(
            cover_path(root, Loader::UsbLoaderGx, CoverKind::Disc, "RMGP01").unwrap(),
            Path::new("/sd/apps/usbloader_gx/images/disc/RMGP01.png")
        );
        assert_eq!(
            cover_path(root, Loader::WiiFlow, CoverKind::Box2d, "RMGP01").unwrap(),
            Path::new("/sd/wiiflow/covers/RMGP01.png")
        );
        assert_eq!(
            cover_path(root, Loader::WiiFlow, CoverKind::Full, "RMGP01").unwrap(),
            Path::new("/sd/wiiflow/boxcovers/RMGP01.png")
        );
        assert!(cover_path(root, Loader::WiiFlow, CoverKind::Disc, "RMGP01").is_none());
        assert_eq!(
            cover_url("cover3D", "EN", "RMGP01"),
            "https://art.gametdb.com/wii/cover3D/EN/RMGP01.png"
        );
    }

    #[test]
    fn languages_follow_the_disc_and_the_user() {
        assert_eq!(languages_for("RMGP01", "nl"), ["NL", "EN"]);
        assert_eq!(languages_for("RMGP01", "EN"), ["EN"]);
        assert_eq!(languages_for("RMGE01", "NL"), ["US", "EN"]);
        assert_eq!(languages_for("RMGJ01", "NL"), ["JA", "EN"]);
        assert_eq!(languages_for("RMGK01", "NL"), ["KO", "EN"]);
        assert_eq!(languages_for("RMGD01", "NL"), ["DE", "EN"]);
        assert_eq!(languages_for("RMGH01", "FR"), ["NL", "EN"]);
        assert_eq!(languages_for("RMGP01", "ZHTW"), ["ZH", "EN"]);
        assert_eq!(languages_for("RMG001", "NL"), ["NL", "EN", "US", "JA"]);
    }

    #[test]
    fn plan_skips_present_covers_and_shares_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let present = cover_path(root, Loader::UsbLoaderGx, CoverKind::Box3d, "RMGP01").unwrap();
        fs::create_dir_all(present.parent().unwrap()).unwrap();
        fs::write(&present, PNG).unwrap();

        let ids = vec!["RMGP01".to_string(), "RMGP01".to_string(), "../bad".to_string()];
        let plan = plan(
            root,
            &ids,
            &[Loader::UsbLoaderGx, Loader::WiiFlow],
            &[CoverKind::Box3d, CoverKind::Box2d, CoverKind::Disc],
        );
        assert_eq!(plan.present, 1);
        assert_eq!(plan.jobs.len(), 2);
        let box2d = plan.jobs.iter().find(|j| j.kind == CoverKind::Box2d).unwrap();
        assert_eq!(box2d.targets.len(), 2);
        let disc = plan.jobs.iter().find(|j| j.kind == CoverKind::Disc).unwrap();
        assert_eq!(disc.targets.len(), 1);
    }

    #[test]
    fn falls_back_to_english_and_writes_every_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut art = FakeArt::default();
        art.files.insert(cover_url("cover", "EN", "RMGP01"), PNG.to_vec());
        let job = CoverJob {
            id: "RMGP01".into(),
            kind: CoverKind::Box2d,
            targets: vec![
                cover_path(root, Loader::UsbLoaderGx, CoverKind::Box2d, "RMGP01").unwrap(),
                cover_path(root, Loader::WiiFlow, CoverKind::Box2d, "RMGP01").unwrap(),
            ],
        };
        let outcome = fetch_cover(&job, "NL", &mut art, &mut no_wait()).unwrap();
        assert_eq!(
            art.asked,
            [cover_url("cover", "NL", "RMGP01"), cover_url("cover", "EN", "RMGP01")]
        );
        let CoverOutcome::Saved { language, files } = outcome else { panic!("not saved") };
        assert_eq!(language, "EN");
        assert_eq!(files, job.targets);
        for t in &job.targets {
            assert_eq!(fs::read(t).unwrap(), PNG);
        }
        // No work files are left behind.
        let left: Vec<_> = fs::read_dir(job.targets[0].parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["RMGP01.png"]);
    }

    #[test]
    fn full_cover_prefers_high_quality_then_normal_in_the_same_language() {
        let dir = tempfile::tempdir().unwrap();
        let mut art = FakeArt::default();
        art.files.insert(cover_url("coverfull", "US", "RMGE01"), PNG.to_vec());
        let target = dir.path().join("full/RMGE01.png");
        let job = CoverJob { id: "RMGE01".into(), kind: CoverKind::Full, targets: vec![target] };
        let outcome = fetch_cover(&job, "NL", &mut art, &mut no_wait()).unwrap();
        assert_eq!(
            art.asked,
            [cover_url("coverfullHQ", "US", "RMGE01"), cover_url("coverfull", "US", "RMGE01")]
        );
        assert!(matches!(outcome, CoverOutcome::Saved { ref language, .. } if language == "US"));
    }

    #[test]
    fn missing_cover_and_bad_answers() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x/RMGP01.png");
        let job = CoverJob { id: "RMGP01".into(), kind: CoverKind::Disc, targets: vec![target] };
        let mut art = FakeArt::default();
        assert_eq!(
            fetch_cover(&job, "EN", &mut art, &mut no_wait()).unwrap(),
            CoverOutcome::NotFound
        );
        assert!(!job.targets[0].exists());

        art.files.insert(cover_url("disc", "EN", "RMGP01"), b"<html>".to_vec());
        assert!(fetch_cover(&job, "EN", &mut art, &mut no_wait()).is_err());
        assert!(!job.targets[0].exists());

        let bad = CoverJob { id: "../../x".into(), kind: CoverKind::Disc, targets: vec![] };
        assert!(fetch_cover(&bad, "EN", &mut art, &mut no_wait()).is_err());
    }

    #[test]
    fn never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("RMGP01.png");
        fs::write(&target, b"mine").unwrap();
        assert!(!save_new(&target, PNG).unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"mine");
    }
}
