//! Cheat codes for USB loaders.
//!
//! USB Loader GX reads the cheats of a game from `txtcodes/<ID6>.txt` on the device it starts
//! from, lets you pick codes, and writes the picked ones to `codes/<ID6>.gct`, the file its
//! code handler loads. This module downloads the `.txt` files from the codes mirror at
//! `codes.rc24.xyz`, which serves the codes of [GameHacking.org](https://gamehacking.org) in
//! that format, and can write the `.gct` itself from codes you pick.
//!
//! A `.txt` file starts with the game ID and title, then one block per code, separated by an
//! empty line: the name of the code, its lines (`XXXXXXXX YYYYYYYY`), then notes. A code line
//! with letters such as `X` or `Z` in it has a value you must fill in first.
//!
//! A `.gct` is `00D0C0DE 00D0C0DE`, the code lines as big endian words, and `F0000000 00000000`.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Serialize;

use crate::net::{Http, HttpError};

/// Where a game's `.txt` is downloaded from: this followed by the game ID.
pub const CODES_URL: &str = "https://codes.rc24.xyz/txt.php?txt=";

/// The pause between two downloads, to go easy on the mirror.
pub const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// Folder on the drive with the `.txt` files.
pub const TXT_DIR: &str = "txtcodes";
/// Folder on the drive with the `.gct` files.
pub const GCT_DIR: &str = "codes";

const TXT_LIMIT: u64 = 4 << 20;
const GCT_HEADER: [u8; 8] = [0x00, 0xD0, 0xC0, 0xDE, 0x00, 0xD0, 0xC0, 0xDE];
const GCT_FOOTER: [u8; 8] = [0xF0, 0, 0, 0, 0, 0, 0, 0];

/// What can go wrong with cheats.
#[derive(Debug, thiserror::Error)]
pub enum CheatError {
    /// A download failed.
    #[error(transparent)]
    Http(HttpError),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Not a game ID.
    #[error("{0:?} is not a game ID: use the six letters and digits, such as RMCP01")]
    BadId(String),
    /// The mirror has no cheats for the game.
    #[error("there are no cheats for {0} on the server")]
    NotOnServer(String),
    /// The file is no cheat file for the game.
    #[error("the cheat file for {id} is not valid: {what}")]
    Invalid {
        /// Game ID.
        id: String,
        /// What is wrong.
        what: String,
    },
    /// A code number that is not in the file.
    #[error("there is no code {0}")]
    NoSuchCode(usize),
    /// A code with a value to fill in cannot go into a `.gct` as it is.
    #[error(
        "code {number} ({name}) has values to fill in first; edit the .txt or pick other codes"
    )]
    NeedsValues {
        /// Its number, from 1.
        number: usize,
        /// Its name.
        name: String,
    },
    /// No codes were picked.
    #[error("no codes picked")]
    NothingPicked,
}

/// Result with [`CheatError`].
pub type Result<T, E = CheatError> = std::result::Result<T, E>;

/// The codes of one game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheatFile {
    /// Game ID.
    pub id: String,
    /// Game title.
    pub title: String,
    /// The codes, in file order.
    pub codes: Vec<Cheat>,
}

/// One code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cheat {
    /// Its name, often with the author in brackets.
    pub name: String,
    /// Its lines, `XXXXXXXX YYYYYYYY`.
    pub lines: Vec<String>,
    /// Notes below the lines.
    pub notes: Vec<String>,
}

impl Cheat {
    /// Whether a line has a value to fill in.
    pub fn needs_values(&self) -> bool {
        self.lines.iter().any(|l| !l.chars().all(|c| c == ' ' || c.is_ascii_hexdigit()))
    }
}

/// Checks a game ID and returns it in capitals.
pub fn check_id(id: &str) -> Result<String> {
    let id = id.trim();
    if id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(id.to_ascii_uppercase())
    } else {
        Err(CheatError::BadId(id.to_string()))
    }
}

/// Where the `.txt` of a game goes on the drive.
pub fn txt_path(drive: &Path, id: &str) -> PathBuf {
    drive.join(TXT_DIR).join(format!("{id}.txt"))
}

/// Where the `.gct` of a game goes on the drive.
pub fn gct_path(drive: &Path, id: &str) -> PathBuf {
    drive.join(GCT_DIR).join(format!("{id}.gct"))
}

/// Downloads the `.txt` of a game and checks that it is one.
pub fn download(http: &dyn Http, id: &str) -> Result<String> {
    let id = check_id(id)?;
    let body = match http.get(&format!("{CODES_URL}{id}"), TXT_LIMIT) {
        Ok(b) => b,
        Err(HttpError::NotFound(_)) => return Err(CheatError::NotOnServer(id)),
        Err(e) => return Err(CheatError::Http(e)),
    };
    let text = String::from_utf8_lossy(&body).to_string();
    if text.trim().is_empty() {
        return Err(CheatError::NotOnServer(id));
    }
    parse(&text).and_then(|f| {
        if f.id == id {
            Ok(())
        } else {
            Err(CheatError::Invalid { id: id.clone(), what: format!("it is for {}", f.id) })
        }
    })?;
    Ok(text)
}

/// Reads a `.txt` cheat file.
pub fn parse(text: &str) -> Result<CheatFile> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().map(|l| l.trim_end());
    let first = lines.next().unwrap_or_default().trim();
    let id = check_id(first).map_err(|_| CheatError::Invalid {
        id: first.chars().take(6).collect(),
        what: "it does not start with a game ID".into(),
    })?;
    let title = lines.next().unwrap_or_default().trim().to_string();

    let mut codes = Vec::new();
    let mut block: Vec<&str> = Vec::new();
    for line in lines.chain(std::iter::once("")) {
        if !line.trim().is_empty() {
            block.push(line);
            continue;
        }
        if let Some((name, rest)) = block.split_first() {
            // The lines right after the name that look like code lines are the code; the
            // first line that does not starts the notes.
            let n = rest.iter().take_while(|l| code_line(l).is_some()).count();
            if n > 0 {
                codes.push(Cheat {
                    name: name.trim().to_string(),
                    lines: rest[..n].iter().filter_map(|l| code_line(l)).collect(),
                    notes: rest[n..].iter().map(|l| l.trim().to_string()).collect(),
                });
            }
        }
        block.clear();
    }
    Ok(CheatFile { id, title, codes })
}

/// The code part of a line: two groups of eight letters or digits. Anything after them (some
/// files put a short note there) is dropped.
fn code_line(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let (a, b) = (words.next()?, words.next()?);
    let ok = |w: &str| w.len() == 8 && w.bytes().all(|c| c.is_ascii_alphanumeric());
    // A line of two eight letter words is a code only if it has a digit or is all hex, so
    // notes like "Activate whenever" stay notes.
    let codeish = |w: &str| {
        w.bytes().any(|c| c.is_ascii_digit())
            || w.bytes().all(|c| c.is_ascii_hexdigit() || c.is_ascii_uppercase())
    };
    (ok(a) && ok(b) && (codeish(a) || codeish(b)))
        .then(|| format!("{} {}", a.to_ascii_uppercase(), b.to_ascii_uppercase()))
}

/// Builds a `.gct` from codes picked by number (from 1).
pub fn gct(file: &CheatFile, picked: &[usize]) -> Result<Vec<u8>> {
    if picked.is_empty() {
        return Err(CheatError::NothingPicked);
    }
    let mut out = GCT_HEADER.to_vec();
    for &number in picked {
        let code = number
            .checked_sub(1)
            .and_then(|i| file.codes.get(i))
            .ok_or(CheatError::NoSuchCode(number))?;
        if code.needs_values() {
            return Err(CheatError::NeedsValues { number, name: code.name.clone() });
        }
        for line in &code.lines {
            for word in line.split(' ') {
                // Checked above: eight hex digits.
                let v = u32::from_str_radix(word, 16)
                    .map_err(|_| CheatError::NeedsValues { number, name: code.name.clone() })?;
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
    out.extend_from_slice(&GCT_FOOTER);
    Ok(out)
}

/// The numbers (from 1) of every code that can go into a `.gct` as it is.
pub fn ready_codes(file: &CheatFile) -> Vec<usize> {
    file.codes.iter().enumerate().filter(|(_, c)| !c.needs_values()).map(|(i, _)| i + 1).collect()
}

/// What [`fetch`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Fetched {
    /// Downloaded and saved.
    Downloaded(PathBuf),
    /// Already on the drive; nothing downloaded.
    AlreadyThere(PathBuf),
}

/// Puts the `.txt` of a game on the drive. A file that is there is kept (it may hold your own
/// edits) unless `refresh` is set.
pub fn fetch(
    http: &dyn Http,
    drive: &Path,
    id: &str,
    refresh: bool,
) -> Result<(Fetched, CheatFile)> {
    let id = check_id(id)?;
    let path = txt_path(drive, &id);
    if !refresh && path.is_file() {
        let file = parse(&String::from_utf8_lossy(&fs::read(&path)?))?;
        return Ok((Fetched::AlreadyThere(path), file));
    }
    let text = download(http, &id)?;
    let file = parse(&text)?;
    write_atomic(&path, text.as_bytes())?;
    Ok((Fetched::Downloaded(path), file))
}

/// Writes the `.gct` of a game to the drive, replacing an older one.
pub fn save_gct(drive: &Path, id: &str, gct: &[u8]) -> Result<PathBuf> {
    let path = gct_path(drive, &check_id(id)?);
    write_atomic(&path, gct)?;
    Ok(path)
}

/// Writes a file through a temporary file next to it, so a loader never reads half a file.
fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("a file in a folder");
    fs::create_dir_all(dir)?;
    let name = path.file_name().expect("a file name").to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        fs::write(&tmp, data)?;
        fs::File::open(&tmp)?.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fake::FakeHttp;

    /// A made-up cheat file in the format of the mirror, with CRLF line ends and a BOM.
    fn sample() -> String {
        [
            "\u{feff}RXXP01",
            "Test Game",
            "",
            "Infinite Lives [Someone]",
            "04123456 00000063",
            "Keeps you at 99 lives.",
            "",
            "Moon Jump [Someone]",
            "28345678 YYYYZZZZ",
            "C2000000 00000001 -the hook",
            "60000000 00000000",
            "E0000000 80008000",
            "Fill in the button.",
            "",
            "Section header without codes",
            "",
            "Activate whenever",
            "Activate whenever you like",
            "",
            "Big Coins [Other]",
            "0410ABCD 3F800000",
            "0410abce 3f800000",
            "",
        ]
        .join("\r\n")
    }

    #[test]
    fn reads_a_cheat_file() {
        let f = parse(&sample()).unwrap();
        assert_eq!(f.id, "RXXP01");
        assert_eq!(f.title, "Test Game");
        let names: Vec<&str> = f.codes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Infinite Lives [Someone]", "Moon Jump [Someone]", "Big Coins [Other]"]);
        assert_eq!(f.codes[0].notes, ["Keeps you at 99 lives."]);
        assert_eq!(f.codes[1].lines[1], "C2000000 00000001");
        assert!(f.codes[1].needs_values());
        assert!(!f.codes[2].needs_values());
        assert_eq!(f.codes[2].lines[1], "0410ABCE 3F800000");
        assert_eq!(ready_codes(&f), [1, 3]);
        assert!(parse("<html>blocked</html>").is_err());
    }

    #[test]
    fn builds_a_gct() {
        let f = parse(&sample()).unwrap();
        let g = gct(&f, &[1, 3]).unwrap();
        let mut want = GCT_HEADER.to_vec();
        for w in [0x04123456u32, 0x63, 0x0410ABCD, 0x3F800000, 0x0410ABCE, 0x3F800000] {
            want.extend_from_slice(&w.to_be_bytes());
        }
        want.extend_from_slice(&GCT_FOOTER);
        assert_eq!(g, want);
        assert!(matches!(gct(&f, &[2]), Err(CheatError::NeedsValues { number: 2, .. })));
        assert!(matches!(gct(&f, &[9]), Err(CheatError::NoSuchCode(9))));
        assert!(matches!(gct(&f, &[0]), Err(CheatError::NoSuchCode(0))));
        assert!(matches!(gct(&f, &[]), Err(CheatError::NothingPicked)));
    }

    #[test]
    fn downloads_into_txtcodes_and_keeps_what_is_there() {
        let d = tempfile::tempdir().unwrap();
        let url = format!("{CODES_URL}RXXP01");
        let http = FakeHttp::default().with(&url, sample());

        let (what, file) = fetch(&http, d.path(), "rxxp01", false).unwrap();
        let path = d.path().join("txtcodes/RXXP01.txt");
        assert_eq!(what, Fetched::Downloaded(path.clone()));
        assert_eq!(file.codes.len(), 3);
        assert_eq!(fs::read_to_string(&path).unwrap(), sample());

        // Your own edits stay unless you ask for a fresh copy.
        fs::write(&path, "RXXP01\r\nTest Game\r\n\r\nMine\r\n04000000 00000001\r\n").unwrap();
        let (what, file) = fetch(&http, d.path(), "RXXP01", false).unwrap();
        assert_eq!(what, Fetched::AlreadyThere(path.clone()));
        assert_eq!(file.codes.len(), 1);
        assert_eq!(http.asked.borrow().len(), 1, "nothing downloaded the second time");

        let (what, _) = fetch(&http, d.path(), "RXXP01", true).unwrap();
        assert_eq!(what, Fetched::Downloaded(path.clone()));
        assert_eq!(fs::read_to_string(&path).unwrap(), sample());

        let g = gct(&file, &[1]).unwrap();
        let gpath = save_gct(d.path(), "RXXP01", &g).unwrap();
        assert_eq!(gpath, d.path().join("codes/RXXP01.gct"));
        assert_eq!(fs::read(gpath).unwrap(), g);
        let leftovers: Vec<_> = fs::read_dir(d.path().join("txtcodes")).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary files are left");
    }

    #[test]
    fn refuses_bad_ids_missing_games_and_wrong_files() {
        let d = tempfile::tempdir().unwrap();
        let http = FakeHttp::default()
            .with(&format!("{CODES_URL}RYYP01"), "RZZP01\r\nOther game\r\n")
            .with(&format!("{CODES_URL}RHHP01"), "<!DOCTYPE html><html></html>")
            .with(&format!("{CODES_URL}REEP01"), "");
        for bad in ["RMCP0", "RMCP011", "../etc", "RM P01"] {
            assert!(
                matches!(fetch(&http, d.path(), bad, false), Err(CheatError::BadId(_))),
                "{bad}"
            );
        }
        assert!(matches!(fetch(&http, d.path(), "RNNP01", false), Err(CheatError::NotOnServer(_))));
        assert!(matches!(fetch(&http, d.path(), "REEP01", false), Err(CheatError::NotOnServer(_))));
        assert!(matches!(fetch(&http, d.path(), "RYYP01", false), Err(CheatError::Invalid { .. })));
        assert!(matches!(fetch(&http, d.path(), "RHHP01", false), Err(CheatError::Invalid { .. })));
        assert!(!d.path().join(TXT_DIR).exists(), "nothing written for a failed download");
    }
}
