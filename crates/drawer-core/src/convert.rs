//! Converting a disc image to another format, in every direction nod supports.
//!
//! Every conversion first writes to a hidden staging folder next to the destination, checks the
//! result by reading it back, and only then moves it into place. When anything fails or the user
//! stops, the staging folder is removed and the destination is untouched.

use std::{
    cell::Cell,
    ffi::OsStr,
    fmt, fs,
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    process,
};

use nod::{
    common::{Compression, Format},
    read::DiscReader,
    write::{DiscWriter, DiscWriterWeight, FormatOptions, ProcessOptions, ScrubLevel},
};
use serde::Serialize;

use crate::{
    Error, Progress, Result, image,
    layout::{FAT32_PART_SIZE, wbfs_part_path},
    split::SplitWriter,
    verify::{self, Digests, Match},
    wbfs::WbfsFile,
};

/// Formats this tool writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    /// Plain disc image, readable by everything.
    Iso,
    /// What USB loaders read. Leaves out unused blocks.
    Wbfs,
    /// Dolphin's compressed format, smallest and lossless.
    Rvz,
    /// Compressed format of Wiimm's tools, lossless.
    Wia,
    /// Compact ISO, read by some loaders.
    Ciso,
    /// Dolphin's older compressed format.
    Gcz,
}

impl OutputFormat {
    /// Every output format.
    pub const ALL: [OutputFormat; 6] = [
        OutputFormat::Iso,
        OutputFormat::Wbfs,
        OutputFormat::Rvz,
        OutputFormat::Wia,
        OutputFormat::Ciso,
        OutputFormat::Gcz,
    ];

    /// Format from a file extension, ignoring case.
    pub fn from_extension(ext: &OsStr) -> Option<Self> {
        let ext = ext.to_str()?.to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.extension() == ext).or(match ext.as_str() {
            "gcm" => Some(OutputFormat::Iso),
            _ => None,
        })
    }

    /// Format from the extension of a path.
    pub fn from_path(path: &Path) -> Result<Self> {
        path.extension()
            .and_then(Self::from_extension)
            .ok_or_else(|| Error::UnknownFormat(path.to_path_buf()))
    }

    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            OutputFormat::Iso => "iso",
            OutputFormat::Wbfs => "wbfs",
            OutputFormat::Rvz => "rvz",
            OutputFormat::Wia => "wia",
            OutputFormat::Ciso => "ciso",
            OutputFormat::Gcz => "gcz",
        }
    }

    fn nod(self) -> Format {
        match self {
            OutputFormat::Iso => Format::Iso,
            OutputFormat::Wbfs => Format::Wbfs,
            OutputFormat::Rvz => Format::Rvz,
            OutputFormat::Wia => Format::Wia,
            OutputFormat::Ciso => Format::Ciso,
            OutputFormat::Gcz => Format::Gcz,
        }
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.extension().to_ascii_uppercase())
    }
}

/// How to convert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertOptions {
    /// Output format.
    pub format: OutputFormat,
    /// Split WBFS output into parts of this size. Use [`FAT32_PART_SIZE`] for FAT32.
    pub split: Option<u64>,
    /// Leave out the update partition (WBFS and CISO only). Off by default: then the
    /// original disc can be restored bit for bit.
    pub remove_update_partition: bool,
    /// Compression such as `zstd:19`. `None` uses the format's default.
    pub compression: Option<String>,
}

impl ConvertOptions {
    /// Default options for a format: nothing left out, default compression, no splitting.
    pub fn new(format: OutputFormat) -> Self {
        Self { format, split: None, remove_update_partition: false, compression: None }
    }

    /// WBFS for a USB drive: split for FAT32, nothing left out.
    pub fn for_drive() -> Self {
        Self { split: Some(FAT32_PART_SIZE), ..Self::new(OutputFormat::Wbfs) }
    }

    pub(crate) fn validate_for_write(&self) -> Result<FormatOptions> {
        if self.split.is_some() && self.format != OutputFormat::Wbfs {
            return Err(Error::SplitUnsupported);
        }
        if self.remove_update_partition
            && !matches!(self.format, OutputFormat::Wbfs | OutputFormat::Ciso)
        {
            return Err(Error::ScrubUnsupported(self.format.to_string()));
        }
        let format = self.format.nod();
        let mut compression = match &self.compression {
            Some(c) => c.parse::<Compression>().map_err(Error::BadCompression)?,
            None => format.default_compression(),
        };
        compression.validate_level()?;
        Ok(FormatOptions { format, compression, block_size: format.default_block_size() })
    }
}

/// What a conversion produced.
#[derive(Debug, Clone, Serialize)]
pub struct ConvertReport {
    /// The files written, first part first.
    pub files: Vec<PathBuf>,
    /// Bytes written, all parts together.
    pub bytes_written: u64,
    /// Digests of the disc data that was read from the source.
    pub source: Digests,
    /// Digests of the disc data read back from the written image.
    pub written: Digests,
    /// How the written image matches the source.
    pub matched: Match,
}

/// Converts `src` to `dest`. The format comes from `options`; `dest` is the path of the first
/// part. Fails without touching anything when `dest` or one of its parts already exists.
pub fn convert(
    src: &Path,
    dest: &Path,
    options: &ConvertOptions,
    progress: &mut Progress<'_>,
) -> Result<ConvertReport> {
    let format_options = options.validate_for_write()?;
    let disc = image::open(src)?;
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = dest.file_name().ok_or_else(|| Error::UnknownFormat(dest.to_path_buf()))?;
    let finals: Vec<PathBuf> =
        (0..max_parts(&disc, options)).map(|i| part_path(dest, options.format, i)).collect();
    if let Some(existing) = finals.iter().find(|p| p.exists()) {
        return Err(Error::Exists(existing.clone()));
    }

    let staging = Staging::new(parent, name)?;
    let staged_first = staging.dir.join(name);
    let w = write_checked(&|| image::open(src), &staged_first, options, &format_options, progress)?;
    let targets: Vec<PathBuf> =
        (0..w.files.len()).map(|i| part_path(dest, options.format, i)).collect();
    let files = move_into_place(&w.files, &targets)?;
    staging.finish()?;
    Ok(ConvertReport {
        files,
        bytes_written: w.bytes_written,
        source: w.source,
        written: w.written,
        matched: w.matched,
    })
}

/// Opens the source disc again, for each time it has to be read.
pub(crate) type OpenSource<'a> = &'a dyn Fn() -> Result<DiscReader>;

/// A staged image that passed [`check_written`].
pub(crate) struct Written {
    pub files: Vec<PathBuf>,
    pub bytes_written: u64,
    pub source: Digests,
    pub written: Digests,
    pub matched: Match,
}

/// Writes the source disc to `first` (and its parts) and checks the result.
pub(crate) fn write_checked(
    open_source: OpenSource<'_>,
    first: &Path,
    options: &ConvertOptions,
    format_options: &FormatOptions,
    progress: &mut Progress<'_>,
) -> Result<Written> {
    let (mut files, mut bytes_written, source) =
        write_disc(open_source()?, first, options, format_options, true, progress)?;
    let (mut written, mut matched) = check_written(open_source, first, options, &source, progress)?;

    // RVZ and WIA store the digests of the data they were given. When the written disc is the
    // same game data but not the same bytes, those digests would never match the image itself,
    // so write it once more without them.
    if matches!(matched, Match::SameContent { .. })
        && matches!(options.format, OutputFormat::Rvz | OutputFormat::Wia)
    {
        for f in &files {
            fs::remove_file(f)?;
        }
        (files, bytes_written, _) =
            write_disc(open_source()?, first, options, format_options, false, progress)?;
        (written, matched) =
            check_written(open_source, first, options, &Digests::default(), progress)?;
    }
    Ok(Written { files, bytes_written, source, written, matched })
}

/// Writes a disc to `first` (and its parts), returning the files, the bytes written and the
/// digests of the source data. The files are complete and synced when this returns. Without
/// `digests` no digests are computed, and RVZ and WIA store none.
pub(crate) fn write_disc(
    disc: DiscReader,
    first: &Path,
    options: &ConvertOptions,
    format_options: &FormatOptions,
    digests: bool,
    progress: &mut Progress<'_>,
) -> Result<(Vec<PathBuf>, u64, Digests)> {
    let first_owned = first.to_path_buf();
    let format = options.format;
    let mut out = match options.split {
        Some(size) => SplitWriter::new(size, move |i| part_path(&first_owned, format, i))?,
        None => SplitWriter::single(first_owned)?,
    };

    let writer = DiscWriter::new(disc, format_options)?;
    let threads = match writer.weight() {
        DiscWriterWeight::Light => 0,
        DiscWriterWeight::Medium => cpus() / 2,
        DiscWriterWeight::Heavy => cpus(),
    };
    let stopped = Cell::new(false);
    let finalization = writer
        .process(
            |data, done, total| {
                out.write_all(data.as_ref())?;
                if !progress(done, total) {
                    stopped.set(true);
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
                }
                Ok(())
            },
            &ProcessOptions {
                processor_threads: threads,
                digest_crc32: digests,
                digest_md5: false,
                digest_sha1: digests,
                digest_xxh64: digests,
                scrub: if options.remove_update_partition {
                    ScrubLevel::UpdatePartition
                } else {
                    ScrubLevel::None
                },
            },
        )
        .map_err(|e| if stopped.get() { Error::Cancelled } else { Error::from(e) })?;
    if !finalization.header.is_empty() {
        out.rewind()?;
        out.write_all(finalization.header.as_ref())?;
    }
    out.flush()?;
    let bytes = out.len();
    let source = Digests {
        crc32: finalization.crc32,
        md5: finalization.md5,
        sha1: finalization.sha1,
        xxh64: finalization.xxh64,
    };
    let files = out.commit()?;
    Ok((files, bytes, source))
}

/// Reads a freshly written image back and checks it.
///
/// With nothing left out, the disc data read back must equal the data read from the source. When
/// it does not, [`verify::compare_discs`] decides: the same game data, with only hashes that
/// were already broken in the source computed again, still passes. With the update partition
/// left out the data differs by design, so instead every remaining partition is checked against
/// its own hash tree. A WBFS file is also checked the way a USB loader reads it: every block
/// that holds game data must be stored.
pub(crate) fn check_written(
    open_source: OpenSource<'_>,
    first: &Path,
    options: &ConvertOptions,
    source: &Digests,
    progress: &mut Progress<'_>,
) -> Result<(Digests, Match)> {
    let disc = image::open(first)?;
    if options.format == OutputFormat::Wbfs {
        let missing = verify::loader_check(&disc, first)?;
        if !missing.is_empty() {
            return Err(Error::VerifyFailed(format!(
                "{} blocks with game data are missing from the WBFS file",
                missing.len()
            )));
        }
    }
    if options.remove_update_partition {
        let stored = match options.format {
            OutputFormat::Wbfs => Some(WbfsFile::open(first)?),
            _ => None,
        };
        let problems = verify::check_hash_trees(&disc, stored.as_ref(), progress)?;
        if let Some(p) = problems.into_iter().find_map(|p| p.error) {
            return Err(Error::VerifyFailed(p));
        }
        return Ok((Digests::default(), Match::HashTrees));
    }
    let written = verify::digests(disc, false, progress)?;
    if source.sha1.is_some() && written.sha1 == source.sha1 && written.crc32 == source.crc32 {
        return Ok((written, Match::Exact));
    }
    let regenerated = verify::compare_discs(open_source()?, image::open(first)?, progress)?;
    if regenerated.is_empty() {
        if source.sha1.is_none() {
            return Ok((written, Match::Exact));
        }
        // The bytes are equal, yet the digests differed: the source changed while being read.
        return Err(Error::VerifyFailed(format!(
            "SHA-1 read back is {}, the source gave {}",
            Digests::hex(written.sha1.as_ref().map(|d| &d[..])),
            Digests::hex(source.sha1.as_ref().map(|d| &d[..])),
        )));
    }
    Ok((written, Match::SameContent { regenerated }))
}

/// Moves checked files to their final paths. All or nothing: when one move fails, the files
/// already moved go back to the staging folder, so no partial image is left where a loader would
/// find it.
pub(crate) fn move_into_place(staged: &[PathBuf], targets: &[PathBuf]) -> Result<Vec<PathBuf>> {
    debug_assert_eq!(staged.len(), targets.len());
    if let Some(existing) = targets.iter().find(|t| t.exists()) {
        return Err(Error::Exists(existing.clone()));
    }
    for (i, (from, to)) in staged.iter().zip(targets).enumerate() {
        if let Err(e) = fs::rename(from, to) {
            // Put back what was moved; remove it if even that fails.
            for (back_from, back_to) in staged.iter().zip(targets).take(i) {
                if fs::rename(back_to, back_from).is_err() {
                    let _ = fs::remove_file(back_to);
                }
            }
            return Err(e.into());
        }
    }
    Ok(targets.to_vec())
}

/// Path of part `index` of the output.
pub(crate) fn part_path(first: &Path, format: OutputFormat, index: usize) -> PathBuf {
    if format == OutputFormat::Wbfs { wbfs_part_path(first, index) } else { first.to_path_buf() }
}

/// Most parts a conversion can produce, to check that none of them exists yet.
fn max_parts(disc: &DiscReader, options: &ConvertOptions) -> usize {
    match options.split {
        Some(size) => usize::try_from(disc.disc_size().div_ceil(size)).unwrap_or(1).max(1),
        None => 1,
    }
}

fn cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

/// A hidden folder next to the destination, removed again when dropped.
pub(crate) struct Staging {
    pub(crate) dir: PathBuf,
    done: bool,
}

impl Staging {
    pub(crate) fn new(parent: &Path, name: &OsStr) -> io::Result<Self> {
        let mut dir_name = std::ffi::OsString::from(".");
        dir_name.push(name);
        dir_name.push(format!(".drawer-{}", process::id()));
        let dir = parent.join(dir_name);
        fs::create_dir(&dir)?;
        Ok(Self { dir, done: false })
    }

    pub(crate) fn in_dir(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir, done: false })
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        self.done = true;
        fs::remove_dir(&self.dir)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_from_extensions() {
        assert_eq!(OutputFormat::from_path(Path::new("a.WBFS")).unwrap(), OutputFormat::Wbfs);
        assert_eq!(OutputFormat::from_path(Path::new("a.gcm")).unwrap(), OutputFormat::Iso);
        assert_eq!(OutputFormat::from_path(Path::new("a.rvz")).unwrap(), OutputFormat::Rvz);
        assert!(OutputFormat::from_path(Path::new("a.zip")).is_err());
        assert!(OutputFormat::from_path(Path::new("a")).is_err());
    }

    #[test]
    fn rejects_options_that_cannot_work() {
        let mut o = ConvertOptions::new(OutputFormat::Iso);
        o.split = Some(FAT32_PART_SIZE);
        assert!(matches!(o.validate_for_write(), Err(Error::SplitUnsupported)));
        let mut o = ConvertOptions::new(OutputFormat::Rvz);
        o.remove_update_partition = true;
        assert!(matches!(o.validate_for_write(), Err(Error::ScrubUnsupported(_))));
        assert!(ConvertOptions::for_drive().validate_for_write().is_ok());
        let mut o = ConvertOptions::new(OutputFormat::Rvz);
        o.compression = Some("zstd:19".into());
        assert!(o.validate_for_write().is_ok());
    }

    #[test]
    fn moving_into_place_is_all_or_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::write(d.join("a.part"), b"a").unwrap();
        fs::write(d.join("b.part"), b"b").unwrap();
        // The second target's folder does not exist, so its move fails.
        let staged = vec![d.join("a.part"), d.join("b.part")];
        let targets = vec![d.join("a"), d.join("missing").join("b")];
        assert!(move_into_place(&staged, &targets).is_err());
        assert!(!d.join("a").exists(), "first part was left in place");
        assert!(d.join("a.part").exists(), "first part was not put back");

        let targets = vec![d.join("a"), d.join("b")];
        assert_eq!(move_into_place(&staged, &targets).unwrap(), targets);
        assert_eq!(fs::read(d.join("b")).unwrap(), b"b");
    }

    #[test]
    fn staging_is_removed_unless_finished() {
        let dir = tempfile::tempdir().unwrap();
        let s = Staging::new(dir.path(), OsStr::new("game.wbfs")).unwrap();
        fs::write(s.dir.join("x"), b"x").unwrap();
        drop(s);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
