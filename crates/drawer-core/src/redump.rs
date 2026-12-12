//! Matching a disc against a Redump DAT file.
//!
//! Redump publishes the digests of verified dumps of retail discs as XML ("Logiqx") DAT files.
//! This tool does not ship them: the user points to a DAT they downloaded.

use std::{collections::HashMap, fs, path::Path};

use quick_xml::{Reader, events::Event};
use serde::Serialize;

use crate::{Error, Result};

/// One disc in a DAT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RedumpEntry {
    /// Name of the dump, such as `Super Mario Galaxy (Europe) (En,Fr,De,Es,It)`.
    pub name: String,
    /// Size of the ISO.
    pub size: u64,
    /// CRC32.
    pub crc32: u32,
    /// SHA-1.
    pub sha1: [u8; 20],
}

/// The discs of one or more DAT files, found by SHA-1.
#[derive(Debug, Default, Clone)]
pub struct RedumpDb {
    by_sha1: HashMap<[u8; 20], RedumpEntry>,
}

impl RedumpDb {
    /// Loads a DAT file and adds its discs.
    pub fn load(&mut self, path: &Path) -> Result<usize> {
        let xml = fs::read_to_string(path)?;
        self.add_xml(&xml).map_err(|e| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {e}", path.display()),
            ))
        })
    }

    /// Adds the discs from DAT XML. Returns how many were added.
    pub fn add_xml(&mut self, xml: &str) -> std::result::Result<usize, String> {
        let mut reader = Reader::from_str(xml);
        let mut game: Option<String> = None;
        let mut added = 0;
        loop {
            match reader.read_event().map_err(|e| e.to_string())? {
                Event::Eof => break,
                Event::Start(e)
                    if e.name().as_ref() == b"game" || e.name().as_ref() == b"machine" =>
                {
                    game = attr(&e, b"name")?;
                }
                Event::End(e)
                    if e.name().as_ref() == b"game" || e.name().as_ref() == b"machine" =>
                {
                    game = None;
                }
                Event::Empty(e) | Event::Start(e) if e.name().as_ref() == b"rom" => {
                    let rom_name = attr(&e, b"name")?.unwrap_or_default();
                    // A disc's ISO is the rom that is no cue, gdi or similar side file.
                    if !rom_name.to_ascii_lowercase().ends_with(".iso") {
                        continue;
                    }
                    let (Some(size), Some(crc), Some(sha1)) =
                        (attr(&e, b"size")?, attr(&e, b"crc")?, attr(&e, b"sha1")?)
                    else {
                        continue;
                    };
                    let (Ok(size), Ok(crc32), Some(sha1)) =
                        (size.parse::<u64>(), u32::from_str_radix(&crc, 16), parse_sha1(&sha1))
                    else {
                        continue;
                    };
                    let name = game
                        .clone()
                        .unwrap_or_else(|| rom_name.trim_end_matches(".iso").to_string());
                    self.by_sha1.insert(sha1, RedumpEntry { name, size, crc32, sha1 });
                    added += 1;
                }
                _ => {}
            }
        }
        Ok(added)
    }

    /// The disc with this SHA-1, if any.
    pub fn find_sha1(&self, sha1: &[u8; 20]) -> Option<&RedumpEntry> {
        self.by_sha1.get(sha1)
    }

    /// Number of discs loaded.
    pub fn len(&self) -> usize {
        self.by_sha1.len()
    }

    /// Whether no discs are loaded.
    pub fn is_empty(&self) -> bool {
        self.by_sha1.is_empty()
    }
}

fn attr(
    e: &quick_xml::events::BytesStart<'_>,
    key: &[u8],
) -> std::result::Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        if a.key.as_ref() == key {
            return Ok(Some(a.unescape_value().map_err(|e| e.to_string())?.into_owned()));
        }
    }
    Ok(None)
}

fn parse_sha1(s: &str) -> Option<[u8; 20]> {
    let s = s.trim();
    if s.len() != 40 {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAT: &str = r#"<?xml version="1.0"?>
<datafile>
  <header><name>Nintendo - Wii - Discs</name></header>
  <game name="Test Game (Europe) (En,Fr)">
    <category>Games</category>
    <rom name="Test Game (Europe) (En,Fr).iso" size="4699979776" crc="1a2b3c4d" md5="00" sha1="00112233445566778899aabbccddeeff00112233"/>
  </game>
  <game name="Broken">
    <rom name="Broken.iso" size="x" crc="zz" sha1="nope"/>
  </game>
  <game name="Side file only">
    <rom name="Side file only.cue" size="1" crc="00000000" sha1="ffffffffffffffffffffffffffffffffffffffff"/>
  </game>
</datafile>"#;

    #[test]
    fn loads_entries_and_skips_bad_ones() {
        let mut db = RedumpDb::default();
        assert_eq!(db.add_xml(DAT).unwrap(), 1);
        let sha1 = parse_sha1("00112233445566778899aabbccddeeff00112233").unwrap();
        let e = db.find_sha1(&sha1).unwrap();
        assert_eq!(e.name, "Test Game (Europe) (En,Fr)");
        assert_eq!(e.size, 4_699_979_776);
        assert_eq!(e.crc32, 0x1a2b3c4d);
        assert!(db.find_sha1(&[0xff; 20]).is_none());
    }

    #[test]
    fn sha1_parsing() {
        assert!(parse_sha1("00").is_none());
        assert!(parse_sha1(&"g".repeat(40)).is_none());
        assert_eq!(parse_sha1(&"ab".repeat(20)), Some([0xab; 20]));
    }
}
