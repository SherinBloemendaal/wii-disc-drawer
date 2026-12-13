//! Wiiload: sending an app to the Homebrew Channel over the network.
//!
//! The Homebrew Channel listens on TCP port 4299. The sender writes a 16 byte header, then the
//! file, then the arguments:
//!
//! | Offset | Size | Field                                                              |
//! | ------ | ---- | ------------------------------------------------------------------ |
//! | 0      | 4    | `HAXX`                                                             |
//! | 4      | 1    | Major version, 0                                                   |
//! | 5      | 1    | Minor version, 5                                                   |
//! | 6      | 2    | Length of the arguments, big endian                                |
//! | 8      | 4    | Length of the data that follows, big endian                        |
//! | 12     | 4    | Size once unpacked, big endian; 0 when the data is not compressed   |
//!
//! A DOL or ELF is sent zlib compressed when that makes it smaller. A zip is sent as it is; the
//! Homebrew Channel unpacks it itself. The arguments are the file name and then the arguments
//! for the app, each ended by a NUL byte, with one more NUL at the end.

use std::{
    io::{self, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};

use flate2::{Compression, write::ZlibEncoder};

/// The port the Homebrew Channel listens on.
pub const PORT: u16 = 4299;

const MAGIC: &[u8; 4] = b"HAXX";
const VERSION_MAJOR: u8 = 0;
const VERSION_MINOR: u8 = 5;
/// Longest argument block the Homebrew Channel takes.
const MAX_ARGS_LEN: usize = 1024;
/// The data is sent in pieces of this size, with progress after each.
const CHUNK: usize = 4096;

/// What can go wrong with Wiiload.
#[derive(Debug, thiserror::Error)]
pub enum WiiloadError {
    /// Reading the file or the network failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file is no DOL, ELF or zip.
    #[error("{0} is not a .dol, .elf or .zip file")]
    UnknownKind(PathBuf),
    /// The contents do not match the extension.
    #[error("{path} does not look like a {kind} file")]
    WrongContents {
        /// The file.
        path: PathBuf,
        /// What its extension says.
        kind: Kind,
    },
    /// The file is too large for the protocol.
    #[error("{0} is too large to send")]
    TooLarge(PathBuf),
    /// The arguments are longer than the Homebrew Channel takes.
    #[error("the arguments are {0} bytes; the Homebrew Channel takes at most {MAX_ARGS_LEN}")]
    ArgsTooLong(usize),
    /// The host name could not be resolved.
    #[error("cannot find the Wii at {0}")]
    BadHost(String),
    /// No connection to the Wii.
    #[error(
        "cannot reach the Homebrew Channel at {addr}: {source}. Is the Wii on, in the Homebrew Channel, and on the same network?"
    )]
    Connect {
        /// Where it tried.
        addr: String,
        /// Why it failed.
        source: io::Error,
    },
    /// The user stopped the transfer.
    #[error("stopped")]
    Cancelled,
}

/// Result with [`WiiloadError`].
pub type Result<T, E = WiiloadError> = std::result::Result<T, E>;

/// The kind of file sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A Wii executable.
    Dol,
    /// An ELF executable.
    Elf,
    /// A zipped app, unpacked by the Homebrew Channel.
    Zip,
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Kind::Dol => "DOL",
            Kind::Elf => "ELF",
            Kind::Zip => "zip",
        })
    }
}

impl Kind {
    /// The kind from the file's extension, checked against its first bytes.
    pub fn of(path: &Path, data: &[u8]) -> Result<Self> {
        let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        let kind = match ext.as_deref() {
            Some("dol") => Kind::Dol,
            Some("elf") => Kind::Elf,
            Some("zip") => Kind::Zip,
            _ => return Err(WiiloadError::UnknownKind(path.to_path_buf())),
        };
        let ok = match kind {
            // A DOL starts with a 0x100 byte header of section offsets, addresses and sizes.
            Kind::Dol => data.len() > 0x100,
            Kind::Elf => data.starts_with(b"\x7fELF"),
            Kind::Zip => data.starts_with(b"PK\x03\x04"),
        };
        if ok {
            Ok(kind)
        } else {
            Err(WiiloadError::WrongContents { path: path.to_path_buf(), kind })
        }
    }
}

/// Everything sent for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The 16 byte header.
    pub header: [u8; 16],
    /// The file, compressed or not.
    pub data: Vec<u8>,
    /// The argument block.
    pub args: Vec<u8>,
    /// Size of the file itself.
    pub file_size: u64,
}

impl Packet {
    /// Builds what is sent for `file`, named `name`, with `args` for the app.
    pub fn new(file: &[u8], kind: Kind, name: &str, args: &[String]) -> Result<Self> {
        let file_size = file.len() as u64;
        let too_large = || WiiloadError::TooLarge(PathBuf::from(name));
        u32::try_from(file.len()).map_err(|_| too_large())?;

        let mut block = Vec::new();
        for a in std::iter::once(name).chain(args.iter().map(String::as_str)) {
            block.extend_from_slice(a.as_bytes());
            block.push(0);
        }
        block.push(0);
        if block.len() > MAX_ARGS_LEN {
            return Err(WiiloadError::ArgsTooLong(block.len()));
        }

        let compressed = if kind == Kind::Zip {
            None
        } else {
            let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
            z.write_all(file)?;
            Some(z.finish()?).filter(|c| c.len() < file.len())
        };
        let (data, unpacked) = match compressed {
            Some(c) => (c, file.len() as u32),
            None => (file.to_vec(), 0),
        };

        let mut header = [0u8; 16];
        header[0..4].copy_from_slice(MAGIC);
        header[4] = VERSION_MAJOR;
        header[5] = VERSION_MINOR;
        header[6..8].copy_from_slice(&(block.len() as u16).to_be_bytes());
        header[8..12].copy_from_slice(&(data.len() as u32).to_be_bytes());
        header[12..16].copy_from_slice(&unpacked.to_be_bytes());
        Ok(Packet { header, data, args: block, file_size })
    }

    /// Whether the file is sent compressed.
    pub fn compressed(&self) -> bool {
        self.header[12..16] != [0; 4]
    }
}

/// What was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendReport {
    /// Where it went.
    pub addr: SocketAddr,
    /// The kind of file.
    pub kind: Kind,
    /// Size of the file.
    pub file_size: u64,
    /// Bytes sent, header and arguments included.
    pub sent: u64,
    /// Whether it was compressed.
    pub compressed: bool,
}

/// The address of the Homebrew Channel: an IP address or host name, with port 4299 unless
/// `host` names another (`192.168.1.20:4299`, `[fe80::1]:4299`).
pub fn resolve(host: &str) -> Result<Vec<SocketAddr>> {
    let host = host.trim();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, PORT)]);
    }
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    let found: Vec<SocketAddr> =
        if host.contains(':') { host.to_socket_addrs() } else { (host, PORT).to_socket_addrs() }
            .map_err(|_| WiiloadError::BadHost(host.to_string()))?
            .collect();
    if found.is_empty() { Err(WiiloadError::BadHost(host.to_string())) } else { Ok(found) }
}

/// Sends `file` to the Homebrew Channel at `host`, with `args` for the app. `progress` gets the
/// bytes sent and the total; returning `false` stops.
pub fn send(
    host: &str,
    file: &Path,
    args: &[String],
    timeout: Duration,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<SendReport> {
    let data = std::fs::read(file)?;
    let kind = Kind::of(file, &data)?;
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let packet = Packet::new(&data, kind, &name, args)?;

    let addrs = resolve(host)?;
    let mut last = None;
    let mut stream = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(s) => {
                stream = Some((s, *addr));
                break;
            }
            Err(e) => last = Some(e),
        }
    }
    let Some((mut stream, addr)) = stream else {
        return Err(WiiloadError::Connect {
            addr: host.to_string(),
            source: last.unwrap_or_else(|| io::Error::other("no address")),
        });
    };
    stream.set_write_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;

    let total = (packet.header.len() + packet.data.len() + packet.args.len()) as u64;
    let mut sent = 0u64;
    stream.write_all(&packet.header)?;
    sent += packet.header.len() as u64;
    for chunk in packet.data.chunks(CHUNK) {
        if !progress(sent, total) {
            return Err(WiiloadError::Cancelled);
        }
        stream.write_all(chunk)?;
        sent += chunk.len() as u64;
    }
    stream.write_all(&packet.args)?;
    sent += packet.args.len() as u64;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    progress(sent, total);
    Ok(SendReport {
        addr,
        kind,
        file_size: packet.file_size,
        sent,
        compressed: packet.compressed(),
    })
}

#[cfg(test)]
mod tests {
    use std::{io::Read, net::TcpListener, thread};

    use flate2::read::ZlibDecoder;

    use super::*;

    /// A fake Homebrew Channel on localhost: takes one connection and returns all it got.
    fn listener() -> (SocketAddr, thread::JoinHandle<Vec<u8>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut all = Vec::new();
            s.read_to_end(&mut all).unwrap();
            all
        });
        (addr, handle)
    }

    struct Received {
        args_len: usize,
        data: Vec<u8>,
        unpacked: u32,
        args: Vec<u8>,
    }

    fn parse(all: &[u8]) -> Received {
        assert_eq!(&all[0..4], b"HAXX");
        assert_eq!((all[4], all[5]), (0, 5));
        let args_len = u16::from_be_bytes([all[6], all[7]]) as usize;
        let len = u32::from_be_bytes(all[8..12].try_into().unwrap()) as usize;
        let unpacked = u32::from_be_bytes(all[12..16].try_into().unwrap());
        assert_eq!(all.len(), 16 + len + args_len, "nothing more and nothing less is sent");
        Received {
            args_len,
            data: all[16..16 + len].to_vec(),
            unpacked,
            args: all[16 + len..].to_vec(),
        }
    }

    fn dol() -> Vec<u8> {
        // Compresses well, like the padding in a real DOL.
        let mut d = vec![0u8; 0x100];
        d.extend((0..20_000u32).map(|i| (i % 7) as u8));
        d
    }

    #[test]
    fn sends_a_compressed_dol_with_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("boot.dol");
        std::fs::write(&file, dol()).unwrap();
        let (addr, got) = listener();

        let mut calls = 0;
        let report = send(
            &addr.to_string(),
            &file,
            &["--verbose".into(), "x=1".into()],
            Duration::from_secs(5),
            &mut |done, total| {
                assert!(done <= total);
                calls += 1;
                true
            },
        )
        .unwrap();
        assert!(calls > 1);
        assert!(report.compressed);
        assert_eq!(report.kind, Kind::Dol);

        let r = parse(&got.join().unwrap());
        assert_eq!(r.unpacked as usize, dol().len());
        let mut unpacked = Vec::new();
        ZlibDecoder::new(&r.data[..]).read_to_end(&mut unpacked).unwrap();
        assert_eq!(unpacked, dol());
        assert_eq!(r.args, b"boot.dol\0--verbose\0x=1\0\0");
        assert_eq!(r.args_len, r.args.len());
        assert_eq!(report.sent as usize, 16 + r.data.len() + r.args.len());
    }

    #[test]
    fn sends_a_zip_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.zip");
        let zip = b"PK\x03\x04 rest of a zip".to_vec();
        std::fs::write(&file, &zip).unwrap();
        let (addr, got) = listener();
        let report =
            send(&addr.to_string(), &file, &[], Duration::from_secs(5), &mut |_, _| true).unwrap();
        assert!(!report.compressed);
        let r = parse(&got.join().unwrap());
        assert_eq!(r.unpacked, 0);
        assert_eq!(r.data, zip);
        assert_eq!(r.args, b"app.zip\0\0");
    }

    #[test]
    fn data_that_does_not_shrink_goes_uncompressed() {
        // Bytes from a simple generator do not compress below their own size.
        let mut x: u32 = 1;
        let mut elf = b"\x7fELF".to_vec();
        elf.extend((0..4096).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let p = Packet::new(&elf, Kind::Elf, "boot.elf", &[]).unwrap();
        assert!(!p.compressed());
        assert_eq!(p.data, elf);
    }

    #[test]
    fn checks_the_file_and_the_arguments() {
        let p = Path::new;
        assert!(matches!(Kind::of(p("a.txt"), b"x"), Err(WiiloadError::UnknownKind(_))));
        assert!(matches!(Kind::of(p("a.elf"), b"MZ.."), Err(WiiloadError::WrongContents { .. })));
        assert!(matches!(Kind::of(p("a.zip"), b"nope"), Err(WiiloadError::WrongContents { .. })));
        assert!(matches!(Kind::of(p("a.dol"), b"short"), Err(WiiloadError::WrongContents { .. })));
        assert_eq!(Kind::of(p("A.DOL"), &dol()).unwrap(), Kind::Dol);
        let long = vec!["a".repeat(1100)];
        assert!(matches!(
            Packet::new(&dol(), Kind::Dol, "boot.dol", &long),
            Err(WiiloadError::ArgsTooLong(_))
        ));
    }

    #[test]
    fn resolves_hosts_with_the_default_port() {
        assert_eq!(resolve("192.168.1.20").unwrap(), vec!["192.168.1.20:4299".parse().unwrap()]);
        assert_eq!(
            resolve("192.168.1.20:5000").unwrap(),
            vec!["192.168.1.20:5000".parse().unwrap()]
        );
        assert_eq!(resolve("::1").unwrap(), vec!["[::1]:4299".parse().unwrap()]);
        assert!(resolve("localhost").unwrap().iter().all(|a| a.port() == PORT));
    }

    #[test]
    fn reports_when_nothing_listens() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("boot.dol");
        std::fs::write(&file, dol()).unwrap();
        // Bind and drop to find a port with nothing on it.
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let e = send(&addr.to_string(), &file, &[], Duration::from_secs(2), &mut |_, _| true)
            .unwrap_err();
        assert!(matches!(e, WiiloadError::Connect { .. }), "{e}");
    }
}
