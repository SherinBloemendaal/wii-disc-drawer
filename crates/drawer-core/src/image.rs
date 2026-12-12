//! Opening a disc image and reading what it is.

use std::{
    fs,
    path::{Path, PathBuf},
};

use nod::{
    common::{Format, PartitionKind},
    read::{DiscOptions, DiscReader, PartitionEncryption},
};
use serde::Serialize;

use crate::{Error, Result, region::Region};

/// Whether a disc is for the Wii or the GameCube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    /// Nintendo Wii.
    Wii,
    /// Nintendo GameCube.
    GameCube,
}

/// What is known about a disc image without reading all of it.
#[derive(Debug, Clone, Serialize)]
pub struct GameInfo {
    /// Six-character game ID, such as `RMGP01`.
    pub id: String,
    /// Title stored in the disc header.
    pub title: String,
    /// Wii or GameCube.
    pub platform: Platform,
    /// Region the game is locked to, or `None` for region-free discs.
    pub region: Option<Region>,
    /// Disc number, starting at 1.
    pub disc_number: u8,
    /// Revision of the disc.
    pub revision: u8,
    /// File format of the image.
    #[serde(serialize_with = "serialize_format")]
    pub format: Format,
    /// Size of the full disc, as an ISO would be.
    pub disc_size: u64,
    /// Size of the image on disk, all parts together.
    pub file_size: u64,
    /// Whether the disc has an update partition.
    pub has_update_partition: bool,
    /// Whether the original disc can be restored bit for bit from this image.
    pub lossless: bool,
}

fn serialize_format<S: serde::Serializer>(
    f: &Format,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(f)
}

/// Options for reading as the disc is stored: encrypted Wii partitions stay encrypted.
pub(crate) fn read_options() -> DiscOptions {
    DiscOptions {
        partition_encryption: PartitionEncryption::Original,
        preloader_threads: preloader_threads(),
    }
}

pub(crate) fn preloader_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get().clamp(1, 4)).unwrap_or(1)
}

/// Opens a disc image of any format nod reads (ISO, WBFS, RVZ, WIA, CISO, GCZ, NFS, TGC).
pub fn open(path: &Path) -> Result<DiscReader> {
    DiscReader::new(path, &read_options()).map_err(|e| Error::open(path, e))
}

/// Reads the facts of a disc image.
pub fn inspect(path: &Path) -> Result<GameInfo> {
    let disc = open(path)?;
    info_of(&disc, path)
}

pub(crate) fn info_of(disc: &DiscReader, path: &Path) -> Result<GameInfo> {
    let header = disc.header();
    let meta = disc.meta();
    let id = header.game_id_str().to_string();
    let platform = if header.is_wii() {
        Platform::Wii
    } else if header.is_gamecube() {
        Platform::GameCube
    } else {
        return Err(Error::NotADisc(path.to_path_buf()));
    };
    let region = match (platform, disc.region()) {
        (Platform::Wii, Some(block)) => Region::from_wii_region_code(u32::from_be_bytes([
            block[0], block[1], block[2], block[3],
        ])),
        _ => Region::from_game_id(&id),
    };
    Ok(GameInfo {
        title: header.game_title_str().trim().to_string(),
        id,
        platform,
        region,
        disc_number: header.disc_num + 1,
        revision: header.disc_version,
        format: meta.format,
        disc_size: disc.disc_size(),
        file_size: image_size(path)?,
        has_update_partition: disc.partitions().iter().any(|p| p.kind == PartitionKind::Update),
        lossless: meta.lossless,
    })
}

/// Size of an image on disk, all parts together.
fn image_size(path: &Path) -> Result<u64> {
    let mut total = 0;
    for part in image_files(path) {
        total += fs::metadata(part)?.len();
    }
    Ok(total)
}

/// The files that make up an image: the path itself and, when the image is split, its other
/// parts. Recognises the same three naming schemes nod reads: `game.iso.1`, `game.part1.iso`
/// and `game.wbf1`.
pub fn image_files(path: &Path) -> Vec<PathBuf> {
    let schemes: [fn(&Path, u32) -> Option<PathBuf>; 3] = [
        |p, i| {
            let mut s = p.as_os_str().to_owned();
            s.push(format!(".{i}"));
            Some(PathBuf::from(s))
        },
        |p, i| {
            let ext = p.extension()?.to_str()?;
            let stem = p.file_stem()?.to_str()?;
            let base = stem
                .rsplit_once(".part")
                .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .map_or(stem, |(base, _)| base);
            Some(p.with_file_name(format!("{base}.part{i}.{ext}")))
        },
        |p, i| {
            let s = p.to_str()?;
            let mut chars = s.chars();
            chars.next_back();
            Some(PathBuf::from(format!("{}{i}", chars.as_str())))
        },
    ];
    let mut files = vec![path.to_path_buf()];
    for scheme in schemes {
        let mut i = 1;
        while let Some(next) = scheme(path, i) {
            if next == path {
                i += 1;
                continue;
            }
            if !next.is_file() {
                break;
            }
            files.push(next);
            i += 1;
        }
        if files.len() > 1 {
            break;
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_parts_of_split_images() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for name in
            ["a.wbfs", "a.wbf1", "a.wbf2", "b.iso", "b.part1.iso", "c.iso", "c.iso.1", "d.rvz"]
        {
            fs::write(d.join(name), b"x").unwrap();
        }
        assert_eq!(image_files(&d.join("a.wbfs")).len(), 3);
        assert_eq!(image_files(&d.join("b.iso")).len(), 2);
        assert_eq!(image_files(&d.join("c.iso")).len(), 2);
        assert_eq!(image_files(&d.join("d.rvz")), vec![d.join("d.rvz")]);
        assert_eq!(image_size(&d.join("a.wbfs")).unwrap(), 3);
    }
}
