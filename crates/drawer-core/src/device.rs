//! A target to read or write raw: a disk image file, or a block or character device such as
//! `/dev/rdisk4`.
//!
//! Writing to a device can destroy everything on it, so every write path goes through
//! [`Disk::open_write`], which refuses a device unless the caller confirms it by its exact name,
//! and always refuses a device that holds a mounted volume, an internal disk and the boot disk.
//! Raw device access on macOS needs root.

use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{FileExt, FileTypeExt},
    path::{Path, PathBuf},
};

/// Why a target cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    /// Opening or reading the target failed.
    #[error("{path}: {source}")]
    Io {
        /// The target.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// The target is neither a regular file nor a device.
    #[error("{0} is not a disk image file or a device")]
    NotATarget(PathBuf),
    /// Writing to a device was asked without confirming its name.
    #[error(
        "{path} is a device: writing to it can erase everything on it. Confirm with --confirm-device {name}"
    )]
    NotConfirmed {
        /// The device.
        path: PathBuf,
        /// The name the caller must pass to confirm.
        name: String,
    },
    /// The confirmation names another device.
    #[error("--confirm-device {given} does not match the device {name}")]
    WrongConfirmation {
        /// The name of the target.
        name: String,
        /// The name that was passed.
        given: String,
    },
    /// A volume on the device is mounted.
    #[error(
        "{name} holds the mounted volume {mount_point}: eject it first (diskutil unmountDisk {name})"
    )]
    Mounted {
        /// The device.
        name: String,
        /// Where the volume is mounted.
        mount_point: String,
    },
    /// The device is the disk the Mac started from.
    #[error("{0} holds the startup disk of this Mac: refused")]
    BootDisk(String),
    /// The device is an internal disk.
    #[error("{0} is an internal disk: only external drives are written to")]
    Internal(String),
    /// What the device is could not be found out, so it is not written to.
    #[error("cannot tell what {name} is, so it is not written to: {reason}")]
    Unknown {
        /// The device.
        name: String,
        /// Why.
        reason: String,
    },
    /// Writing to devices is only supported on macOS.
    #[error("writing to a device is only supported on macOS")]
    Unsupported,
}

/// What kind of target a path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    /// A regular file holding a disk image.
    Image,
    /// A block or character device.
    Device,
}

/// What a write to a target is allowed.
#[derive(Debug, Clone, Default)]
pub struct WriteAccess {
    /// For a device: its exact BSD name, such as `disk4` or `disk4s1`, as the caller typed it to
    /// confirm. Without it a device is refused.
    pub confirm_device: Option<String>,
}

/// An open target, read and written at byte offsets. Reads and writes that do not line up with
/// the device's block size are done through a buffer of whole blocks.
#[derive(Debug)]
pub struct Disk {
    file: File,
    path: PathBuf,
    kind: TargetKind,
    /// Device block size, or 1 for an image file.
    align: u64,
    len: u64,
}

impl Disk {
    /// Opens a target to read.
    pub fn open_read(path: &Path) -> Result<Self, DeviceError> {
        let kind = kind_of(path)?;
        let file = File::open(path).map_err(|e| io_err(path, e))?;
        Self::with_file(file, path, kind)
    }

    /// Opens a target to write, after the safety checks: a device must be confirmed by its exact
    /// name, must not hold a mounted volume, and must not be internal or the boot disk. An image
    /// must already exist as a regular file.
    pub fn open_write(path: &Path, access: &WriteAccess) -> Result<Self, DeviceError> {
        let kind = kind_of(path)?;
        if kind == TargetKind::Device {
            check_device_write(path, access)?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(target_os = "macos")]
        if kind == TargetKind::Device {
            use std::os::unix::fs::OpenOptionsExt;
            // Nobody else may open the device while it is written.
            options.custom_flags(libc::O_EXLOCK | libc::O_NONBLOCK);
        }
        let file = options.open(path).map_err(|e| io_err(path, e))?;
        Self::with_file(file, path, kind)
    }

    /// Creates a new image file of `len` bytes. The file holds no data yet, so it takes almost
    /// no space until written. Fails when the file exists.
    pub fn create_image(path: &Path, len: u64) -> Result<Self, DeviceError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| io_err(path, e))?;
        file.set_len(len).map_err(|e| io_err(path, e))?;
        Ok(Self { file, path: path.to_path_buf(), kind: TargetKind::Image, align: 1, len })
    }

    fn with_file(file: File, path: &Path, kind: TargetKind) -> Result<Self, DeviceError> {
        let (align, len) = match kind {
            TargetKind::Image => (1, file.metadata().map_err(|e| io_err(path, e))?.len()),
            TargetKind::Device => device_geometry(&file).map_err(|e| io_err(path, e))?,
        };
        Ok(Self { file, path: path.to_path_buf(), kind, align, len })
    }

    /// The path the target was opened at.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Image file or device.
    pub fn kind(&self) -> TargetKind {
        self.kind
    }

    /// Size in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the target has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Fills `buf` from `offset`.
    pub fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let end = offset + buf.len() as u64;
        if end > self.len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("read of {}..{end} past the end at {}", offset, self.len),
            ));
        }
        let (start, span) = self.span(offset, buf.len());
        if start == offset && span == buf.len() {
            return self.file.read_exact_at(buf, offset);
        }
        let mut tmp = vec![0u8; span];
        self.file.read_exact_at(&mut tmp, start)?;
        let at = (offset - start) as usize;
        buf.copy_from_slice(&tmp[at..at + buf.len()]);
        Ok(())
    }

    /// Writes `buf` at `offset`. A write that does not line up with the device's blocks reads the
    /// blocks around it first.
    pub fn write_at(&self, buf: &[u8], offset: u64) -> io::Result<()> {
        let end = offset + buf.len() as u64;
        if end > self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("write of {}..{end} past the end at {}", offset, self.len),
            ));
        }
        let (start, span) = self.span(offset, buf.len());
        if start == offset && span == buf.len() {
            return self.file.write_all_at(buf, offset);
        }
        let mut tmp = vec![0u8; span];
        self.file.read_exact_at(&mut tmp, start)?;
        let at = (offset - start) as usize;
        tmp[at..at + buf.len()].copy_from_slice(buf);
        self.file.write_all_at(&tmp, start)
    }

    /// Makes sure everything written so far is on the disk.
    pub fn sync(&self) -> io::Result<()> {
        match self.kind {
            TargetKind::Image => self.file.sync_all(),
            TargetKind::Device => full_sync(&self.file),
        }
    }

    /// The aligned span that covers `len` bytes at `offset`.
    fn span(&self, offset: u64, len: usize) -> (u64, usize) {
        let start = offset / self.align * self.align;
        let end = (offset + len as u64).div_ceil(self.align) * self.align;
        (start, (end - start) as usize)
    }
}

fn io_err(path: &Path, source: io::Error) -> DeviceError {
    DeviceError::Io { path: path.to_path_buf(), source }
}

/// Whether `path` is an image file or a device.
pub fn kind_of(path: &Path) -> Result<TargetKind, DeviceError> {
    let meta = std::fs::metadata(path).map_err(|e| io_err(path, e))?;
    let ft = meta.file_type();
    if ft.is_file() {
        Ok(TargetKind::Image)
    } else if ft.is_block_device() || ft.is_char_device() {
        Ok(TargetKind::Device)
    } else {
        Err(DeviceError::NotATarget(path.to_path_buf()))
    }
}

/// BSD name of a device path: `/dev/rdisk4s1` and `/dev/disk4s1` both give `disk4s1`.
pub fn bsd_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let name = name.strip_prefix('r').filter(|n| n.starts_with("disk")).unwrap_or(name);
    Some(name.to_string())
}

/// The whole disk a BSD name belongs to: `disk4s1` and `disk4` both give `disk4`.
pub fn whole_disk(name: &str) -> &str {
    let Some(rest) = name.strip_prefix("disk") else { return name };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    &name[..4 + digits]
}

/// Whether writing to `target` touches the volume on `mounted`: the same device, a slice of the
/// target's whole disk while the target is that whole disk, or the whole disk of the target.
pub fn overlaps(target: &str, mounted: &str) -> bool {
    target == mounted
        || (whole_disk(target) == target && whole_disk(mounted) == target)
        || (whole_disk(mounted) == mounted && whole_disk(target) == mounted)
}

fn check_device_write(path: &Path, access: &WriteAccess) -> Result<(), DeviceError> {
    let name = bsd_name(path).ok_or_else(|| DeviceError::NotATarget(path.to_path_buf()))?;
    match access.confirm_device.as_deref() {
        None => return Err(DeviceError::NotConfirmed { path: path.to_path_buf(), name }),
        Some(given) if given != name => {
            return Err(DeviceError::WrongConfirmation { name, given: given.to_string() });
        }
        Some(_) => {}
    }
    platform::check_device(&name)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::process::Command;

    use super::{DeviceError, overlaps, whole_disk};

    pub(super) fn check_device(name: &str) -> Result<(), DeviceError> {
        for (from, on) in mounted_devices().map_err(|e| unknown(name, e.to_string()))? {
            if let Some(dev) = from.strip_prefix("/dev/")
                && overlaps(name, dev)
            {
                return Err(DeviceError::Mounted { name: name.to_string(), mount_point: on });
            }
        }
        let boot = diskutil_info("/").map_err(|e| unknown(name, e))?;
        let mut protected: Vec<String> = Vec::new();
        protected.extend(super::plist_values(&boot, "DeviceIdentifier"));
        protected.extend(super::plist_values(&boot, "ParentWholeDisk"));
        protected.extend(super::plist_values(&boot, "APFSPhysicalStore"));
        if protected.is_empty() {
            return Err(unknown(name, "the startup disk was not found".to_string()));
        }
        if protected.iter().any(|p| whole_disk(p) == whole_disk(name)) {
            return Err(DeviceError::BootDisk(name.to_string()));
        }
        let info = diskutil_info(name).map_err(|e| unknown(name, e))?;
        match super::plist_values(&info, "Internal").first().map(String::as_str) {
            Some("false") => Ok(()),
            Some("true") => Err(DeviceError::Internal(name.to_string())),
            _ => Err(unknown(name, "diskutil does not say whether it is internal".to_string())),
        }
    }

    fn unknown(name: &str, reason: String) -> DeviceError {
        DeviceError::Unknown { name: name.to_string(), reason }
    }

    /// `diskutil info -plist` of a device or mount point. Only reads.
    fn diskutil_info(what: &str) -> Result<String, String> {
        let out = Command::new("/usr/sbin/diskutil")
            .args(["info", "-plist", what])
            .output()
            .map_err(|e| format!("diskutil: {e}"))?;
        if !out.status.success() {
            return Err(format!("diskutil info {what} failed"));
        }
        String::from_utf8(out.stdout).map_err(|_| "diskutil gave no text".to_string())
    }

    /// Every mounted file system: the device it comes from and where it is mounted.
    fn mounted_devices() -> std::io::Result<Vec<(String, String)>> {
        // SAFETY: a null buffer asks only for the number of mounted file systems.
        let n = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // Room for a few more, in case something is mounted meanwhile.
        let cap = n as usize + 8;
        let mut buf: Vec<libc::statfs> = Vec::with_capacity(cap);
        let bytes = (cap * std::mem::size_of::<libc::statfs>()) as libc::c_int;
        // SAFETY: the buffer has room for `cap` entries and `bytes` says so.
        let got = unsafe { libc::getfsstat(buf.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
        if got < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: getfsstat filled the first `got` entries.
        unsafe { buf.set_len(got as usize) };
        Ok(buf.iter().map(|s| (c_text(&s.f_mntfromname), c_text(&s.f_mntonname))).collect())
    }

    fn c_text(raw: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = raw.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::DeviceError;

    pub(super) fn check_device(_name: &str) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
}

/// Block size and size in bytes of a device.
#[cfg(target_os = "macos")]
fn device_geometry(file: &File) -> io::Result<(u64, u64)> {
    use std::os::fd::AsRawFd;
    // _IOR('d', 24, uint32_t) and _IOR('d', 25, uint64_t) from <sys/disk.h>.
    const DKIOCGETBLOCKSIZE: libc::c_ulong = 0x4004_6418;
    const DKIOCGETBLOCKCOUNT: libc::c_ulong = 0x4008_6419;
    let mut block_size: u32 = 0;
    let mut block_count: u64 = 0;
    // SAFETY: both ioctls write one integer of the given type to the pointer.
    unsafe {
        if libc::ioctl(file.as_raw_fd(), DKIOCGETBLOCKSIZE, &mut block_size) != 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::ioctl(file.as_raw_fd(), DKIOCGETBLOCKCOUNT, &mut block_count) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    if block_size == 0 {
        return Err(io::Error::other("device reports a block size of 0"));
    }
    Ok((u64::from(block_size), u64::from(block_size) * block_count))
}

#[cfg(not(target_os = "macos"))]
fn device_geometry(file: &File) -> io::Result<(u64, u64)> {
    use std::io::{Seek, SeekFrom};
    let len = (&*file).seek(SeekFrom::End(0))?;
    Ok((512, len))
}

#[cfg(target_os = "macos")]
fn full_sync(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: F_FULLFSYNC takes no argument besides the open descriptor.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } == 0 {
        Ok(())
    } else {
        // Not every device driver supports a full sync; fall back to a plain one.
        file.sync_all()
    }
}

#[cfg(not(target_os = "macos"))]
fn full_sync(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Values of `key` in plist XML as `diskutil -plist` prints it: the text of the element after
/// each `<key>key</key>` when it is a plain value, or `true` and `false` for booleans.
pub(crate) fn plist_values(xml: &str, key: &str) -> Vec<String> {
    let needle = format!("<key>{key}</key>");
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find(&needle) {
        rest = rest[at + needle.len()..].trim_start();
        if rest.starts_with("<true/>") {
            out.push("true".to_string());
        } else if rest.starts_with("<false/>") {
            out.push("false".to_string());
        } else {
            for tag in ["string", "integer", "real", "date", "data"] {
                let open = format!("<{tag}>");
                let close = format!("</{tag}>");
                if let Some(body) = rest.strip_prefix(open.as_str())
                    && let Some(end) = body.find(close.as_str())
                {
                    out.push(body[..end].trim().to_string());
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names() {
        assert_eq!(bsd_name(Path::new("/dev/rdisk4s1")).as_deref(), Some("disk4s1"));
        assert_eq!(bsd_name(Path::new("/dev/disk4")).as_deref(), Some("disk4"));
        assert_eq!(whole_disk("disk4s1"), "disk4");
        assert_eq!(whole_disk("disk12"), "disk12");
        assert_eq!(whole_disk("disk3s1s1"), "disk3");
    }

    #[test]
    fn mounted_volumes_block_their_disk() {
        // Whole disk while one of its slices is mounted.
        assert!(overlaps("disk4", "disk4s1"));
        // The slice itself.
        assert!(overlaps("disk4s1", "disk4s1"));
        // A slice while the whole disk is mounted.
        assert!(overlaps("disk4s2", "disk4"));
        // Another slice, or another disk.
        assert!(!overlaps("disk4s2", "disk4s1"));
        assert!(!overlaps("disk4", "disk41s1"));
        assert!(!overlaps("disk5", "disk4"));
    }

    #[test]
    fn reads_diskutil_plists() {
        let xml = "<dict>\n\t<key>APFSPhysicalStores</key>\n\t<array><dict>\
            <key>APFSPhysicalStore</key><string>disk0s2</string></dict></array>\n\
            <key>DeviceIdentifier</key>\n\t<string>disk3s1s1</string>\n\
            <key>Internal</key>\n\t<true/>\n<key>Removable</key><false/>\
            <key>Size</key><integer>494384795648</integer></dict>";
        assert_eq!(plist_values(xml, "APFSPhysicalStore"), vec!["disk0s2"]);
        assert_eq!(plist_values(xml, "DeviceIdentifier"), vec!["disk3s1s1"]);
        assert_eq!(plist_values(xml, "Internal"), vec!["true"]);
        assert_eq!(plist_values(xml, "Removable"), vec!["false"]);
        assert_eq!(plist_values(xml, "Size"), vec!["494384795648"]);
        assert!(plist_values(xml, "APFSPhysicalStores").is_empty());
        assert!(plist_values(xml, "Missing").is_empty());
    }

    #[test]
    fn devices_need_confirmation_before_anything_else() {
        // /dev/null is a character device. The write is refused before it is opened.
        let null = Path::new("/dev/null");
        assert_eq!(kind_of(null).unwrap(), TargetKind::Device);
        assert!(matches!(
            Disk::open_write(null, &WriteAccess::default()),
            Err(DeviceError::NotConfirmed { .. })
        ));
        let wrong = WriteAccess { confirm_device: Some("disk9".to_string()) };
        assert!(matches!(
            Disk::open_write(null, &wrong),
            Err(DeviceError::WrongConfirmation { .. })
        ));
    }

    #[test]
    fn unaligned_access_on_images() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("img");
        let disk = Disk::create_image(&path, 4096).unwrap();
        disk.write_at(b"hello", 510).unwrap();
        let mut buf = [0u8; 7];
        disk.read_at(&mut buf, 509).unwrap();
        assert_eq!(&buf, b"\0hello\0");
        assert!(disk.read_at(&mut buf, 4090).is_err());
        assert!(disk.write_at(b"xx", 4095).is_err());
        assert!(matches!(Disk::create_image(&path, 1), Err(DeviceError::Io { .. })));
        assert!(matches!(kind_of(dir.path()), Err(DeviceError::NotATarget(_))));
    }
}
