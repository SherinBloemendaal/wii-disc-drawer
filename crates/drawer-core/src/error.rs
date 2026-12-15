use std::{io, path::PathBuf};

use crate::{partition::PartitionError, region::Region, wbfs::WbfsError};

/// Result with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A disc image could not be opened or read.
    #[error("cannot read {path}: {source}")]
    Open {
        /// The image.
        path: PathBuf,
        /// What nod reported.
        source: nod::Error,
    },
    /// Reading or writing disc data failed.
    #[error(transparent)]
    Nod(#[from] nod::Error),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A WBFS file is damaged.
    #[error(transparent)]
    Wbfs(#[from] WbfsError),
    /// The file is no Wii or GameCube disc.
    #[error("{0} is not a Wii or GameCube disc")]
    NotADisc(PathBuf),
    /// The output file name has no extension this tool writes.
    #[error("cannot tell the output format from {0}: use .iso, .wbfs, .rvz, .wia, .ciso or .gcz")]
    UnknownFormat(PathBuf),
    /// Removing the update partition was asked for a format that cannot do it.
    #[error("{0} output cannot leave out the update partition: use WBFS or CISO")]
    ScrubUnsupported(String),
    /// The compression setting could not be read.
    #[error("compression: {0}")]
    BadCompression(String),
    /// Splitting was asked for a format other than WBFS.
    #[error("only WBFS output can be split into parts")]
    SplitUnsupported,
    /// The output already exists.
    #[error("{0} already exists")]
    Exists(PathBuf),
    /// The game is already on the drive.
    #[error("{id} is already on the drive: {path}")]
    AlreadyOnDrive {
        /// Game ID.
        id: String,
        /// Where it is.
        path: PathBuf,
    },
    /// The game will not start on the console without a region patch.
    #[error(
        "{title} [{id}] is a {game} game and does not start on a {console} Wii without a region patch"
    )]
    RegionMismatch {
        /// Game title.
        title: String,
        /// Game ID.
        id: String,
        /// Region of the game.
        game: Region,
        /// Region of the console.
        console: Region,
    },
    /// Only Wii games go to the drive for now.
    #[error("{0} is a GameCube game: putting GameCube games on the drive is not supported yet")]
    GameCubeNotSupported(String),
    /// The check after writing found a difference. Nothing was kept.
    #[error("the written image did not pass its check, nothing was kept: {0}")]
    VerifyFailed(String),
    /// A WBFS partition cannot be read or written.
    #[error(transparent)]
    Partition(#[from] PartitionError),
    /// No game on the drive matches what was asked for.
    #[error("no game matching \"{0}\" on the drive")]
    NotOnDrive(String),
    /// A title matches more than one game.
    #[error("\"{query}\" matches more than one game: {}", matches.join(", "))]
    Ambiguous {
        /// What was asked for.
        query: String,
        /// The games it matches, as `Title [ID6]`.
        matches: Vec<String>,
    },
    /// A GameCube game was expected.
    #[error("{0} is not a GameCube game")]
    NotGameCube(String),
    /// Nintendont reads disc 1 and disc 2 of a game, nothing else.
    #[error("{title} disc {disc}: Nintendont reads disc 1 and disc 2 only")]
    UnsupportedDisc {
        /// Game title.
        title: String,
        /// Disc number, starting at 1.
        disc: u8,
    },
    /// Copying from a drive to itself, from its game folders, or from a folder that holds it.
    #[error("{0} is the destination, one of its game folders or a folder that holds it")]
    SameDrive(PathBuf),
    /// A game cannot be renamed.
    #[error("cannot rename {id}: {reason}")]
    CannotRename {
        /// Game ID.
        id: String,
        /// Why not.
        reason: String,
    },
    /// A download failed.
    #[error("download failed: {0}")]
    Network(String),
    /// The GameTDB titles database could not be read.
    #[error("GameTDB database: {0}")]
    Database(String),
    /// The settings file could not be read or written, or a setting is not valid.
    #[error("settings: {0}")]
    Config(String),
    /// The user stopped the task. Nothing was kept.
    #[error("stopped, nothing was kept")]
    Cancelled,
}

impl Error {
    pub(crate) fn open(path: &std::path::Path, source: nod::Error) -> Self {
        Error::Open { path: path.to_path_buf(), source }
    }
}

impl From<crate::net::HttpError> for Error {
    fn from(e: crate::net::HttpError) -> Self {
        Error::Network(e.to_string())
    }
}
