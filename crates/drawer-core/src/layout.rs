//! Where games live on a USB drive, in the layout USB Loader GX, WiiFlow and CFG read.
//!
//! A Wii game goes to `wbfs/Title [ID6]/ID6.wbfs`. On FAT32 a game larger than one part is split
//! into `ID6.wbfs`, `ID6.wbf1`, `ID6.wbf2` and so on.

use std::path::{Path, PathBuf};

/// Largest part USB Loader GX and WiiFlow write and read on FAT32: 4 GiB minus 32 KiB.
pub const FAT32_PART_SIZE: u64 = 4 * 1024 * 1024 * 1024 - 32 * 1024;

/// Longest title kept in a folder name. Loaders find the game by the `[ID6]` part, so the title
/// only has to be readable.
const MAX_TITLE_CHARS: usize = 64;

/// Makes a title safe for a folder name on FAT32, exFAT, NTFS and HFS+.
pub fn folder_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut last_space = true;
    for c in title.chars() {
        let c = match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if c == ' ' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    let mut out: String = out.chars().take(MAX_TITLE_CHARS).collect();
    // FAT and Windows drop trailing dots and spaces, which would make the name differ.
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    out
}

/// Whether a game ID is six printable ASCII letters or digits, as on every retail disc.
pub fn is_valid_game_id(id: &str) -> bool {
    id.len() == 6 && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Folder of a Wii game on a drive: `wbfs/Title [ID6]`.
pub fn wii_game_dir(drive: &Path, title: &str, id: &str) -> PathBuf {
    let title = folder_title(title);
    let name = if title.is_empty() { format!("[{id}]") } else { format!("{title} [{id}]") };
    drive.join("wbfs").join(name)
}

/// File name of part `index` of a split WBFS file: `ID6.wbfs`, then `ID6.wbf1`, `ID6.wbf2`.
pub fn wbfs_part_name(id: &str, index: usize) -> String {
    if index == 0 { format!("{id}.wbfs") } else { format!("{id}.wbf{index}") }
}

/// Path of part `index` next to a first part, whatever its stem is.
pub fn wbfs_part_path(first: &Path, index: usize) -> PathBuf {
    if index == 0 { first.to_path_buf() } else { first.with_extension(format!("wbf{index}")) }
}

/// Pulls the game ID out of a folder or file name such as `Title [RMGP01]` or `RMGP01.wbfs`.
pub fn game_id_from_name(name: &str) -> Option<&str> {
    if let Some(open) = name.rfind('[') {
        let rest = &name[open + 1..];
        if let Some(close) = rest.find(']') {
            let id = &rest[..close];
            if is_valid_game_id(id) {
                return Some(id);
            }
        }
    }
    let stem = name.split('.').next()?;
    let candidate = stem.get(..6)?;
    if is_valid_game_id(candidate) && (stem.len() == 6 || stem.as_bytes()[6] == b'_') {
        return Some(candidate);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_size_is_what_loaders_use() {
        assert_eq!(FAT32_PART_SIZE, 4_294_934_528);
    }

    #[test]
    fn folder_title_strips_forbidden_characters() {
        assert_eq!(folder_title("Super Mario Galaxy"), "Super Mario Galaxy");
        assert_eq!(folder_title("Zelda: Twilight Princess"), "Zelda Twilight Princess");
        assert_eq!(folder_title("What?  Really... "), "What Really");
        assert_eq!(folder_title("a/b\\c*d\"e<f>g|h"), "a b c d e f g h");
        assert_eq!(folder_title("\u{0}\u{7}"), "");
    }

    #[test]
    fn folder_title_is_capped() {
        let long = "x".repeat(200);
        assert_eq!(folder_title(&long).chars().count(), 64);
    }

    #[test]
    fn game_dir_layout() {
        let dir = wii_game_dir(Path::new("/Volumes/WII"), "Super Mario Galaxy", "RMGP01");
        assert_eq!(dir, Path::new("/Volumes/WII/wbfs/Super Mario Galaxy [RMGP01]"));
        let dir = wii_game_dir(Path::new("/Volumes/WII"), "???", "RMGP01");
        assert_eq!(dir, Path::new("/Volumes/WII/wbfs/[RMGP01]"));
    }

    #[test]
    fn part_names() {
        assert_eq!(wbfs_part_name("RMGP01", 0), "RMGP01.wbfs");
        assert_eq!(wbfs_part_name("RMGP01", 1), "RMGP01.wbf1");
        assert_eq!(wbfs_part_path(Path::new("/x/RMGP01.wbfs"), 2), Path::new("/x/RMGP01.wbf2"));
    }

    #[test]
    fn game_ids_from_names() {
        assert_eq!(game_id_from_name("Super Mario Galaxy [RMGP01]"), Some("RMGP01"));
        assert_eq!(game_id_from_name("RMGP01.wbfs"), Some("RMGP01"));
        assert_eq!(game_id_from_name("RMGP01_Super Mario Galaxy"), Some("RMGP01"));
        assert_eq!(game_id_from_name("Super Mario Galaxy"), None);
        assert_eq!(game_id_from_name("[rmgp01]"), None);
    }
}
