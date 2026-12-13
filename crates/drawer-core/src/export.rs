//! A list of the games on a drive, as CSV or an HTML page, to share a collection.

use std::{fmt::Write as _, path::Path};

use serde::Serialize;

use crate::{drive::DriveGame, region::Region};

/// One game in an exported list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportRow {
    /// Six-character game ID.
    pub id: String,
    /// Title: from GameTDB when known, else from the disc.
    pub title: String,
    /// Region, such as `PAL`.
    pub region: String,
    /// Size of the image on the drive, in bytes.
    pub size: u64,
    /// File format, such as `WBFS`.
    pub format: String,
    /// Path of the first file, relative to the root of the drive.
    pub path: String,
    /// Why the game could not be read, if it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Turns the games of [`crate::drive::list`] into rows. `title` gives a better title for a game
/// ID when one is known, such as from GameTDB. Paths are relative to `drive`, so a shared list
/// says nothing about the computer it was made on.
pub fn rows(
    games: &[DriveGame],
    drive: &Path,
    title: impl Fn(&str) -> Option<String>,
) -> Vec<ExportRow> {
    games
        .iter()
        .map(|g| {
            let path = g.path.strip_prefix(drive).unwrap_or(&g.path).to_string_lossy().into_owned();
            match &g.info {
                Ok(i) => ExportRow {
                    id: i.id.clone(),
                    title: title(&i.id).unwrap_or_else(|| i.title.clone()),
                    region: i.region.map_or("region free", Region::label).to_string(),
                    size: i.file_size,
                    format: i.format.to_string(),
                    path,
                    error: None,
                },
                Err(e) => {
                    let id = g.id.clone().unwrap_or_default();
                    ExportRow {
                        title: title(&id).unwrap_or_default(),
                        id,
                        region: String::new(),
                        size: 0,
                        format: String::new(),
                        path,
                        error: Some(e.clone()),
                    }
                }
            }
        })
        .collect()
}

/// The rows as CSV (RFC 4180), with a header line.
pub fn to_csv(rows: &[ExportRow]) -> String {
    let mut out = String::from("id,title,region,size_bytes,format,path\r\n");
    for r in rows {
        let size = r.size.to_string();
        let fields = [&r.id, &r.title, &r.region, &size, &r.format, &r.path];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The rows as a small HTML page that opens in any browser, without outside files.
pub fn to_html(rows: &[ExportRow]) -> String {
    let total: u64 = rows.iter().map(|r| r.size).sum();
    let mut out = String::new();
    out.push_str(concat!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
        "<title>Wii games</title>\n<style>\n",
        "body{font:15px/1.4 -apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;",
        "margin:2rem auto;max-width:60rem;padding:0 1rem;color:#1d1d1f}\n",
        "table{border-collapse:collapse;width:100%}\n",
        "th,td{text-align:left;padding:.4rem .6rem;border-bottom:1px solid #e5e5e5}\n",
        "th{font-weight:600}td.n{text-align:right;white-space:nowrap}\n",
        "code{font:13px ui-monospace,Menlo,monospace}\n",
        "@media (prefers-color-scheme:dark){body{background:#1d1d1f;color:#f5f5f7}",
        "th,td{border-color:#3a3a3c}}\n",
        "</style>\n</head>\n<body>\n<h1>Wii games</h1>\n",
    ));
    let _ = writeln!(
        out,
        "<p>{} game{}, {}</p>",
        rows.len(),
        if rows.len() == 1 { "" } else { "s" },
        human_size(total)
    );
    out.push_str(concat!(
        "<table>\n<thead><tr><th>ID</th><th>Title</th><th>Region</th>",
        "<th class=\"n\">Size</th><th>Format</th><th>Path</th></tr></thead>\n<tbody>\n"
    ));
    for r in rows {
        let _ = writeln!(
            out,
            "<tr><td><code>{}</code></td><td>{}</td><td>{}</td><td class=\"n\">{}</td><td>{}</td><td><code>{}</code></td></tr>",
            html(&r.id),
            html(&r.title),
            html(&r.region),
            if r.error.is_some() { String::new() } else { human_size(r.size) },
            html(&r.format),
            html(&r.path),
        );
    }
    out.push_str("</tbody>\n</table>\n<p><small>Made with Wii Disc Drawer. Titles from GameTDB (gametdb.com).</small></p>\n</body>\n</html>\n");
    out
}

fn html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Size with decimal units, as Finder shows it: `4.7 GB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[unit]) }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn sample() -> Vec<ExportRow> {
        vec![
            ExportRow {
                id: "TSTP01".into(),
                title: "Kart, \"Deluxe\" <&>".into(),
                region: "PAL".into(),
                size: 4_699_979_776,
                format: "WBFS".into(),
                path: "wbfs/Kart [TSTP01]/TSTP01.wbfs".into(),
                error: None,
            },
            ExportRow {
                id: "TSQE01".into(),
                title: String::new(),
                region: String::new(),
                size: 0,
                format: String::new(),
                path: "wbfs/TSQE01.wbfs".into(),
                error: Some("damaged".into()),
            },
        ]
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        let csv = to_csv(&sample());
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines[0], "id,title,region,size_bytes,format,path");
        assert_eq!(
            lines[1],
            "TSTP01,\"Kart, \"\"Deluxe\"\" <&>\",PAL,4699979776,WBFS,wbfs/Kart [TSTP01]/TSTP01.wbfs"
        );
        assert_eq!(lines[2], "TSQE01,,,0,,wbfs/TSQE01.wbfs");
        assert_eq!(lines[3], "");
    }

    #[test]
    fn html_escapes_and_counts() {
        let page = to_html(&sample());
        assert!(page.starts_with("<!DOCTYPE html>"));
        assert!(page.contains("Kart, &quot;Deluxe&quot; &lt;&amp;&gt;"));
        assert!(!page.contains("<&>"));
        assert!(page.contains("<p>2 games, 4.7 GB</p>"));
        assert!(page.contains("GameTDB"));
    }

    #[test]
    fn rows_use_better_titles_and_relative_paths() {
        let drive = Path::new("/Volumes/WII");
        let games = vec![DriveGame {
            path: PathBuf::from("/Volumes/WII/wbfs/X [TSQE01]/TSQE01.wbfs"),
            id: Some("TSQE01".into()),
            info: Err("cannot read".into()),
        }];
        let rows = rows(&games, drive, |id| (id == "TSQE01").then(|| "Test Quest".to_string()));
        assert_eq!(rows[0].path, "wbfs/X [TSQE01]/TSQE01.wbfs");
        assert_eq!(rows[0].title, "Test Quest");
        assert_eq!(rows[0].error.as_deref(), Some("cannot read"));
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(4_699_979_776), "4.7 GB");
    }
}
