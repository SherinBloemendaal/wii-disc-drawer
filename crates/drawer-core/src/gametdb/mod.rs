//! [GameTDB](https://www.gametdb.com): the open database of Wii and GameCube titles and covers
//! that USB loaders use.
//!
//! The titles database (`wiitdb.zip`, one XML file) is downloaded on request and kept in the
//! cache folder. It is read with a streaming XML parser and, when a set of game IDs is given,
//! only those games are kept in memory. Covers are in [`covers`].

pub mod covers;
pub mod http;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Cursor, Read, Seek},
    path::{Path, PathBuf},
    time::SystemTime,
};

use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use serde::Serialize;

use self::http::Fetch;
use crate::{Error, Result};

/// Where the titles database is downloaded from. Without a `LANG` parameter it holds the titles
/// in every language.
pub const DATABASE_URL: &str = "https://www.gametdb.com/wiitdb.zip";

/// Name of the database in the cache folder.
pub const DATABASE_FILE: &str = "wiitdb.zip";

/// Largest database download accepted. The archive is about 10 MB.
const DATABASE_LIMIT: u64 = 128 * 1024 * 1024;

/// Language used when a title has none in the user's language.
pub const FALLBACK_LANGUAGE: &str = "EN";

/// What GameTDB knows about one game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TitleInfo {
    /// Six-character game ID.
    pub id: String,
    /// Name of the entry, such as `Super Mario Galaxy (Europe) (EN,FR,DE,ES,IT)`.
    pub name: String,
    /// Region as GameTDB writes it, such as `PAL` or `NTSC-U`.
    pub region: Option<String>,
    /// Languages of the game, such as `EN`, `FR`.
    pub languages: Vec<String>,
    /// Title per language code (`EN`, `NL`, `JA`, ...).
    pub titles: BTreeMap<String, String>,
    /// Developer.
    pub developer: Option<String>,
    /// Publisher.
    pub publisher: Option<String>,
    /// Release date, as much of `YYYY-MM-DD` as is known.
    pub date: Option<String>,
    /// Genres, such as `action`, `platformer`.
    pub genres: Vec<String>,
    /// Age ratings.
    pub ratings: Vec<Rating>,
    /// Number of players at one console.
    pub players: Option<u32>,
    /// Number of players online, when the game plays online.
    pub online_players: Option<u32>,
    /// Controllers the game uses.
    pub controls: Vec<Control>,
}

/// An age rating, such as PEGI 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rating {
    /// Rating board: `PEGI`, `ESRB`, `CERO`, `GRB`.
    pub board: String,
    /// The rating, such as `3` or `E10+`.
    pub value: String,
}

/// A controller a game uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Control {
    /// Kind, such as `wiimote`, `nunchuk`, `classiccontroller`, `balanceboard`.
    pub kind: String,
    /// Whether the game needs it.
    pub required: bool,
}

impl TitleInfo {
    /// The title in `language`, else in English, else in any language, else the entry name.
    pub fn title(&self, language: &str) -> &str {
        let language = language.to_ascii_uppercase();
        self.titles
            .get(&language)
            .or_else(|| self.titles.get(FALLBACK_LANGUAGE))
            .or_else(|| self.titles.values().next())
            .map_or(self.name.as_str(), String::as_str)
    }
}

/// The titles database, or the part of it that was asked for.
#[derive(Debug, Clone, Default)]
pub struct Database {
    version: Option<String>,
    total: usize,
    games: HashMap<String, TitleInfo>,
}

impl Database {
    /// Reads the database from its XML. With `only`, keeps just the games with those IDs.
    pub fn from_xml<R: BufRead>(xml: R, only: Option<&HashSet<String>>) -> Result<Self> {
        parse(xml, only).map_err(Error::Database)
    }

    /// Reads the database from the `wiitdb.zip` archive GameTDB publishes.
    pub fn from_zip<R: Read + Seek>(archive: R, only: Option<&HashSet<String>>) -> Result<Self> {
        let mut zip = zip::ZipArchive::new(archive)
            .map_err(|e| Error::Database(format!("not a zip archive: {e}")))?;
        let index = (0..zip.len())
            .find(|&i| {
                zip.name_for_index(i).is_some_and(|n| n.to_ascii_lowercase().ends_with(".xml"))
            })
            .ok_or_else(|| Error::Database("the archive holds no XML file".into()))?;
        let file = zip.by_index(index).map_err(|e| Error::Database(e.to_string()))?;
        Self::from_xml(BufReader::new(file), only)
    }

    /// Opens a downloaded `wiitdb.zip`.
    pub fn open(path: &Path, only: Option<&HashSet<String>>) -> Result<Self> {
        let file = fs::File::open(path)?;
        Self::from_zip(BufReader::new(file), only)
            .map_err(|e| Error::Database(format!("{}: {e}", path.display())))
    }

    /// The game with this ID, if the database has it (and it was asked for).
    pub fn get(&self, id: &str) -> Option<&TitleInfo> {
        self.games.get(id)
    }

    /// Version of the database, a timestamp such as `20261213160921`.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Number of games in the database, kept or not.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Number of games kept.
    pub fn len(&self) -> usize {
        self.games.len()
    }

    /// Whether no games were kept.
    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }
}

/// The element whose text is being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Id,
    Region,
    Languages,
    Title,
    Developer,
    Publisher,
    Genre,
}

fn parse<R: BufRead>(
    xml: R,
    only: Option<&HashSet<String>>,
) -> std::result::Result<Database, String> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut db = Database::default();
    let mut game: Option<TitleInfo> = None;
    let mut locale: Option<String> = None;
    let mut field: Option<Field> = None;
    let mut text = String::new();
    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|e| format!("XML error at byte {}: {e}", reader.error_position()))?;
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                let name = e.name();
                match (name.as_ref(), game.as_mut()) {
                    (b"game", _) => {
                        game = Some(TitleInfo {
                            name: attr(&e, b"name")?.unwrap_or_default(),
                            ..TitleInfo::default()
                        });
                    }
                    (b"locale", Some(_)) => {
                        locale = attr(&e, b"lang")?.map(|l| l.to_ascii_uppercase());
                    }
                    (b"input", Some(g)) => g.players = attr_u32(&e, b"players")?,
                    (b"wi-fi", Some(g)) => {
                        g.online_players = attr_u32(&e, b"players")?.filter(|&n| n > 0);
                    }
                    (tag, Some(g)) => {
                        element_attrs(tag, &e, g)?;
                        field = match tag {
                            b"id" => Some(Field::Id),
                            b"region" => Some(Field::Region),
                            b"languages" => Some(Field::Languages),
                            b"title" if locale.is_some() => Some(Field::Title),
                            b"developer" => Some(Field::Developer),
                            b"publisher" => Some(Field::Publisher),
                            b"genre" => Some(Field::Genre),
                            _ => None,
                        };
                        text.clear();
                    }
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let name = e.name();
                match (name.as_ref(), game.as_mut()) {
                    (b"WiiTDB", _) => db.version = attr(&e, b"version")?,
                    (tag, Some(g)) => element_attrs(tag, &e, g)?,
                    _ => {}
                }
            }
            Event::Text(t) if field.is_some() => {
                text.push_str(&t.decode().map_err(|e| e.to_string())?);
            }
            Event::CData(t) if field.is_some() => {
                text.push_str(&t.decode().map_err(|e| e.to_string())?);
            }
            Event::GeneralRef(r) if field.is_some() => {
                if let Some(c) = r.resolve_char_ref().map_err(|e| e.to_string())? {
                    text.push(c);
                } else {
                    let name = r.decode().map_err(|e| e.to_string())?;
                    text.push_str(match name.as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        other => return Err(format!("unknown entity &{other};")),
                    });
                }
            }
            Event::End(e) => {
                let name = e.name();
                match name.as_ref() {
                    b"game" => {
                        if let Some(g) = game.take()
                            && !g.id.is_empty()
                        {
                            db.total += 1;
                            if only.is_none_or(|ids| ids.contains(&g.id)) {
                                db.games.insert(g.id.clone(), g);
                            }
                        }
                        locale = None;
                    }
                    b"locale" => locale = None,
                    _ => {
                        if let (Some(f), Some(g)) = (field.take(), game.as_mut()) {
                            store(f, text.trim(), locale.as_deref(), g);
                        }
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(db)
}

fn store(field: Field, text: &str, locale: Option<&str>, g: &mut TitleInfo) {
    if text.is_empty() {
        return;
    }
    match field {
        Field::Id => g.id = text.to_string(),
        Field::Region => g.region = Some(text.to_string()),
        Field::Languages => g.languages = comma_list(text),
        Field::Title => {
            if let Some(lang) = locale {
                g.titles.insert(lang.to_string(), text.to_string());
            }
        }
        Field::Developer => g.developer = Some(text.to_string()),
        Field::Publisher => g.publisher = Some(text.to_string()),
        Field::Genre => g.genres = comma_list(text),
    }
}

fn comma_list(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Reads what an element says in its attributes: `<date>`, `<rating>` and `<control>`.
fn element_attrs(
    tag: &[u8],
    e: &BytesStart<'_>,
    g: &mut TitleInfo,
) -> std::result::Result<(), String> {
    match tag {
        b"date" => {
            let parts = [attr(e, b"year")?, attr(e, b"month")?, attr(e, b"day")?];
            let mut date = String::new();
            for (i, part) in parts.iter().enumerate() {
                let Some(n) = part.as_deref().and_then(|p| p.trim().parse::<u32>().ok()) else {
                    break;
                };
                if i == 0 {
                    date = format!("{n:04}");
                } else {
                    date.push_str(&format!("-{n:02}"));
                }
            }
            g.date = (!date.is_empty()).then_some(date);
        }
        b"rating" => {
            if let (Some(board), Some(value)) = (attr(e, b"type")?, attr(e, b"value")?)
                && !board.is_empty()
                && !value.is_empty()
            {
                g.ratings.push(Rating { board, value });
            }
        }
        b"control" => {
            if let Some(kind) = attr(e, b"type")? {
                let required = attr(e, b"required")?.is_some_and(|r| r == "true");
                g.controls.push(Control { kind, required });
            }
        }
        _ => {}
    }
    Ok(())
}

fn attr(e: &BytesStart<'_>, key: &[u8]) -> std::result::Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        if a.key.as_ref() == key {
            return Ok(Some(a.unescape_value().map_err(|e| e.to_string())?.into_owned()));
        }
    }
    Ok(None)
}

fn attr_u32(e: &BytesStart<'_>, key: &[u8]) -> std::result::Result<Option<u32>, String> {
    Ok(attr(e, key)?.and_then(|v| v.trim().parse().ok()))
}

/// The cache folder: `~/Library/Caches/Wii Disc Drawer` on macOS,
/// `$XDG_CACHE_HOME/wii-disc-drawer` (or `~/.cache/wii-disc-drawer`) elsewhere.
pub fn default_cache_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "macos") {
        return Some(home.join("Library/Caches/Wii Disc Drawer"));
    }
    let base =
        std::env::var_os("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), PathBuf::from);
    Some(base.join("wii-disc-drawer"))
}

/// Path of the cached database in `cache_dir`.
pub fn database_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(DATABASE_FILE)
}

/// Opens the cached database, if it was downloaded. With `only`, keeps just those games.
pub fn open_cached(cache_dir: &Path, only: Option<&HashSet<String>>) -> Result<Option<Database>> {
    let path = database_path(cache_dir);
    if !path.is_file() {
        return Ok(None);
    }
    Database::open(&path, only).map(Some)
}

/// What [`update`] did.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateReport {
    /// Where the database was saved.
    pub path: PathBuf,
    /// Version of the new database.
    pub version: Option<String>,
    /// Number of games in it.
    pub games: usize,
    /// Size of the archive.
    pub bytes: u64,
}

/// Downloads the database into `cache_dir`. The download is read in full before it replaces
/// the old copy, so a broken or cut-off download never takes its place.
pub fn update(fetch: &mut dyn Fetch, cache_dir: &Path) -> Result<UpdateReport> {
    let bytes = fetch
        .get(DATABASE_URL, DATABASE_LIMIT)?
        .ok_or_else(|| Error::Network(format!("{DATABASE_URL}: not found")))?;
    let db = Database::from_zip(Cursor::new(&bytes), Some(&HashSet::new()))?;
    if db.total() == 0 {
        return Err(Error::Database("the downloaded database holds no games".into()));
    }
    fs::create_dir_all(cache_dir)?;
    let path = database_path(cache_dir);
    let part = cache_dir.join(format!(".{DATABASE_FILE}.part"));
    fs::write(&part, &bytes)?;
    fs::rename(&part, &path)?;
    Ok(UpdateReport { path, version: db.version, games: db.total, bytes: bytes.len() as u64 })
}

/// When the cached database was downloaded, if it was.
pub fn cached_at(cache_dir: &Path) -> Option<SystemTime> {
    fs::metadata(database_path(cache_dir)).ok()?.modified().ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;

    use super::*;

    /// A tiny database written by hand for the tests, in the shape GameTDB publishes.
    pub(crate) const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<datafile>
	<WiiTDB version="20260101120000" games="3"/>
	<!-- comment -->
	<companies>
		<company code="01" name="Nintendo"/>
	</companies>
	<game name="Test Kart (Europe) (EN,FR,NL)">
		<id>TSTP01</id>
		<type/>
		<region>PAL</region>
		<languages>EN,FR,NL</languages>
		<locale lang="EN">
			<title>Test Kart</title>
			<synopsis>Drive &amp; win.</synopsis>
		</locale>
		<locale lang="NL">
			<title>Test Kart: Racen &amp; Winnen</title>
		</locale>
		<developer>Test Studio</developer>
		<publisher>Test &lt;Pub&gt;</publisher>
		<date year="2008" month="4" day="11"/>
		<genre>racing,party</genre>
		<rating type="PEGI" value="3"/>
		<wi-fi players="12">
			<feature>online</feature>
		</wi-fi>
		<input players="4">
			<control type="wiimote" required="true"/>
			<control type="wheel" required="false"/>
		</input>
		<rom version="0" name="Test Kart.iso" size="4699979776" crc="00000000"/>
	</game>
	<game name="Test Quest (USA)">
		<id>TSQE01</id>
		<region>NTSC-U</region>
		<locale lang="EN"><title>Test Quest</title></locale>
		<date year="2010" month="" day=""/>
		<wi-fi players="0"/>
		<input players="1"><control type="wiimote" required="true"/></input>
	</game>
	<game name="Nameless (Japan)">
		<id>TSNJ01</id>
		<locale lang="JA"><title>テスト</title></locale>
	</game>
</datafile>
"#;

    pub(crate) fn zip_of(xml: &str) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("wiitdb.xml", options).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
        zip.finish().unwrap();
        out.into_inner()
    }

    #[test]
    fn parses_every_field() {
        let db = Database::from_xml(XML.as_bytes(), None).unwrap();
        assert_eq!(db.version(), Some("20260101120000"));
        assert_eq!(db.total(), 3);
        assert_eq!(db.len(), 3);
        let g = db.get("TSTP01").unwrap();
        assert_eq!(g.name, "Test Kart (Europe) (EN,FR,NL)");
        assert_eq!(g.region.as_deref(), Some("PAL"));
        assert_eq!(g.languages, ["EN", "FR", "NL"]);
        assert_eq!(g.titles["EN"], "Test Kart");
        assert_eq!(g.titles["NL"], "Test Kart: Racen & Winnen");
        assert_eq!(g.developer.as_deref(), Some("Test Studio"));
        assert_eq!(g.publisher.as_deref(), Some("Test <Pub>"));
        assert_eq!(g.date.as_deref(), Some("2008-04-11"));
        assert_eq!(g.genres, ["racing", "party"]);
        assert_eq!(g.ratings, [Rating { board: "PEGI".into(), value: "3".into() }]);
        assert_eq!(g.players, Some(4));
        assert_eq!(g.online_players, Some(12));
        assert_eq!(
            g.controls,
            [
                Control { kind: "wiimote".into(), required: true },
                Control { kind: "wheel".into(), required: false }
            ]
        );
        let q = db.get("TSQE01").unwrap();
        assert_eq!(q.date.as_deref(), Some("2010"));
        assert_eq!(q.online_players, None);
        assert_eq!(q.players, Some(1));
    }

    #[test]
    fn title_falls_back_to_english_then_any() {
        let db = Database::from_xml(XML.as_bytes(), None).unwrap();
        let kart = db.get("TSTP01").unwrap();
        assert_eq!(kart.title("nl"), "Test Kart: Racen & Winnen");
        assert_eq!(kart.title("DE"), "Test Kart");
        assert_eq!(db.get("TSNJ01").unwrap().title("NL"), "テスト");
        let bare = TitleInfo { name: "Only a name".into(), ..TitleInfo::default() };
        assert_eq!(bare.title("EN"), "Only a name");
    }

    #[test]
    fn keeps_only_the_games_asked_for() {
        let only: HashSet<String> = ["TSQE01".to_string()].into();
        let db = Database::from_xml(XML.as_bytes(), Some(&only)).unwrap();
        assert_eq!(db.total(), 3);
        assert_eq!(db.len(), 1);
        assert!(db.get("TSTP01").is_none());
        assert!(db.get("TSQE01").is_some());
    }

    #[test]
    fn reads_the_zip_archive() {
        let db = Database::from_zip(Cursor::new(zip_of(XML)), None).unwrap();
        assert_eq!(db.len(), 3);
        assert!(Database::from_zip(Cursor::new(b"not a zip".to_vec()), None).is_err());
    }

    #[test]
    fn broken_xml_is_an_error() {
        let broken = "<datafile><game><id>X</game></datafile>";
        assert!(Database::from_xml(broken.as_bytes(), None).is_err());
    }

    struct Fake(Option<Vec<u8>>, Vec<String>);

    impl Fetch for Fake {
        fn get(&mut self, url: &str, _limit: u64) -> Result<Option<Vec<u8>>> {
            self.1.push(url.to_string());
            Ok(self.0.clone())
        }
    }

    #[test]
    fn update_saves_a_good_download_and_refuses_a_bad_one() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");

        let mut bad = Fake(Some(b"<html>busy</html>".to_vec()), vec![]);
        assert!(update(&mut bad, &cache).is_err());
        assert!(!database_path(&cache).exists());

        let mut good = Fake(Some(zip_of(XML)), vec![]);
        let report = update(&mut good, &cache).unwrap();
        assert_eq!(good.1, [DATABASE_URL]);
        assert_eq!(report.games, 3);
        assert_eq!(report.version.as_deref(), Some("20260101120000"));
        let db = open_cached(&cache, None).unwrap().unwrap();
        assert_eq!(db.len(), 3);
        assert!(cached_at(&cache).is_some());

        // A failed refresh keeps the copy that is there.
        let mut gone = Fake(None, vec![]);
        assert!(update(&mut gone, &cache).is_err());
        assert!(open_cached(&cache, None).unwrap().is_some());
    }

    #[test]
    fn no_cache_means_no_database() {
        let dir = tempfile::tempdir().unwrap();
        assert!(open_cached(dir.path(), None).unwrap().is_none());
    }
}
