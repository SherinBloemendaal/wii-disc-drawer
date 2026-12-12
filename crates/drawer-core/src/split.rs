//! A file writer that spreads its data over several part files.
//!
//! Parts are first written under a temporary name (`.partial` appended). Only [`SplitWriter::commit`]
//! gives them their real names, so an interrupted run never leaves a file a loader would pick up.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::PathBuf,
};

const PARTIAL_SUFFIX: &str = ".partial";

/// Writes a stream of bytes into numbered part files of at most `part_size` bytes.
pub struct SplitWriter {
    part_size: u64,
    part_path: Box<dyn Fn(usize) -> PathBuf + Send>,
    parts: Vec<File>,
    pos: u64,
    len: u64,
    committed: bool,
}

impl SplitWriter {
    /// Creates a writer. `part_path(i)` gives the final path of part `i`.
    ///
    /// Fails when the final path of part 0 already exists, so nothing is overwritten.
    pub fn new(
        part_size: u64,
        part_path: impl Fn(usize) -> PathBuf + Send + 'static,
    ) -> io::Result<Self> {
        assert!(part_size > 0, "part size must be positive");
        let first = part_path(0);
        if first.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", first.display()),
            ));
        }
        Ok(Self {
            part_size,
            part_path: Box::new(part_path),
            parts: Vec::new(),
            pos: 0,
            len: 0,
            committed: false,
        })
    }

    /// A writer that never splits.
    pub fn single(path: PathBuf) -> io::Result<Self> {
        Self::new(u64::MAX, move |i| {
            debug_assert_eq!(i, 0);
            path.clone()
        })
    }

    fn partial_path(&self, index: usize) -> PathBuf {
        let mut p = (self.part_path)(index).into_os_string();
        p.push(PARTIAL_SUFFIX);
        PathBuf::from(p)
    }

    fn part(&mut self, index: usize) -> io::Result<&mut File> {
        while self.parts.len() <= index {
            let final_path = (self.part_path)(self.parts.len());
            if final_path.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", final_path.display()),
                ));
            }
            let path = self.partial_path(self.parts.len());
            let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
            self.parts.push(file);
        }
        Ok(&mut self.parts[index])
    }

    /// Final paths of the parts written so far.
    pub fn part_paths(&self) -> Vec<PathBuf> {
        (0..self.parts.len()).map(|i| (self.part_path)(i)).collect()
    }

    /// Total number of bytes written.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether nothing was written.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Flushes every part to disk and gives the parts their final names.
    pub fn commit(mut self) -> io::Result<Vec<PathBuf>> {
        for part in &mut self.parts {
            part.sync_all()?;
        }
        let mut done = Vec::with_capacity(self.parts.len());
        for i in 0..self.parts.len() {
            let final_path = (self.part_path)(i);
            if final_path.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} already exists", final_path.display()),
                ));
            }
            fs::rename(self.partial_path(i), &final_path)?;
            done.push(final_path);
        }
        self.committed = true;
        Ok(done)
    }
}

impl Write for SplitWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let index = usize::try_from(self.pos / self.part_size)
            .map_err(|_| io::Error::other("part index out of range"))?;
        let offset = self.pos % self.part_size;
        let room = self.part_size - offset;
        let n = buf.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        let file = self.part(index)?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(&buf[..n])?;
        self.pos += n as u64;
        self.len = self.len.max(self.pos);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        for part in &mut self.parts {
            part.flush()?;
        }
        Ok(())
    }
}

impl Seek for SplitWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        let new = new.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek to a negative position")
        })?;
        self.pos = new;
        Ok(new)
    }
}

impl Drop for SplitWriter {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        // Not committed: the run failed or was stopped. Remove what was written.
        let count = self.parts.len();
        self.parts.clear();
        for i in 0..count {
            let _ = fs::remove_file(self.partial_path(i));
        }
    }
}

/// Removes leftover `.partial` files of an interrupted run that was killed before it could clean up.
pub fn remove_partials(part_path: impl Fn(usize) -> PathBuf) -> io::Result<usize> {
    let mut removed = 0;
    for i in 0.. {
        let mut p = part_path(i).into_os_string();
        p.push(PARTIAL_SUFFIX);
        match fs::remove_file(PathBuf::from(p)) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::{io::Read, path::Path};

    use super::*;

    fn writer(dir: &Path, part_size: u64) -> SplitWriter {
        let base = dir.to_path_buf();
        SplitWriter::new(part_size, move |i| base.join(format!("game.part{i}"))).unwrap()
    }

    fn read(path: &Path) -> Vec<u8> {
        let mut v = Vec::new();
        File::open(path).unwrap().read_to_end(&mut v).unwrap();
        v
    }

    #[test]
    fn splits_across_parts_and_commits() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = writer(dir.path(), 4);
        w.write_all(b"0123456789").unwrap();
        assert_eq!(w.len(), 10);
        let paths = w.commit().unwrap();
        assert_eq!(paths.len(), 3);
        assert_eq!(read(&paths[0]), b"0123");
        assert_eq!(read(&paths[1]), b"4567");
        assert_eq!(read(&paths[2]), b"89");
    }

    #[test]
    fn rewinding_rewrites_the_first_part() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = writer(dir.path(), 4);
        w.write_all(b"xxxxyyyy").unwrap();
        w.rewind().unwrap();
        w.write_all(b"AB").unwrap();
        let paths = w.commit().unwrap();
        assert_eq!(read(&paths[0]), b"ABxx");
        assert_eq!(read(&paths[1]), b"yyyy");
    }

    #[test]
    fn dropping_without_commit_removes_everything() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut w = writer(dir.path(), 4);
            w.write_all(b"0123456789").unwrap();
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn refuses_to_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("game.part0"), b"keep").unwrap();
        let base = dir.path().to_path_buf();
        let err = SplitWriter::new(4, move |i| base.join(format!("game.part{i}"))).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(read(&dir.path().join("game.part0")), b"keep");
    }

    #[test]
    fn later_part_that_exists_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("game.part1"), b"keep").unwrap();
        let mut w = writer(dir.path(), 4);
        let err = w.write_all(b"0123456789").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        drop(w);
        assert_eq!(read(&dir.path().join("game.part1")), b"keep");
        assert!(!dir.path().join("game.part0").exists());
    }

    #[test]
    fn exact_multiple_does_not_create_an_empty_part() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = writer(dir.path(), 4);
        w.write_all(b"01234567").unwrap();
        assert_eq!(w.commit().unwrap().len(), 2);
    }
}
