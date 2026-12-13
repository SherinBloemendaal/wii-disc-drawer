use std::{io, path::PathBuf};

use crate::{region::Region, wbfs::WbfsError};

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
    /// A download from GameTDB failed.
    #[error("download failed: {0}")]
    Network(String),
    /// The GameTDB titles database could not be read.
    #[error("GameTDB database: {0}")]
    Database(String),
    /// The user stopped the task. Nothing was kept.
    #[error("stopped, nothing was kept")]
    Cancelled,
}

impl Error {
    pub(crate) fn open(path: &std::path::Path, source: nod::Error) -> Self {
        Error::Open { path: path.to_path_buf(), source }
    }
}
