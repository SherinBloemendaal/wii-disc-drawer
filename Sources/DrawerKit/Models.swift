import Foundation

// The answers of the core, as Swift values. Field names follow the core's JSON in camelCase
// (the decoder converts snake_case); fields the app has no use for are left out.

/// The region a console or a game is made for.
public enum Region: String, Codable, Sendable, CaseIterable, Identifiable {
    case pal
    case ntscU = "ntsc-u"
    case ntscJ = "ntsc-j"
    case korea

    public var id: String { rawValue }

    /// The short name, the same in every language: PAL, NTSC-U, NTSC-J, Korea.
    public var label: String {
        switch self {
        case .pal: "PAL"
        case .ntscU: "NTSC-U"
        case .ntscJ: "NTSC-J"
        case .korea: "Korea"
        }
    }

    /// Whether a game of `game` plays on a console of this region without a region patch.
    /// A game without a known region (region-free homebrew) plays everywhere.
    public func plays(_ game: Region?) -> Bool {
        guard let game else { return true }
        return game == self
    }
}

public enum Platform: String, Codable, Sendable {
    case wii
    case gamecube
}

/// What a disc says about itself.
public struct GameInfo: Codable, Sendable, Hashable {
    public var id: String
    public var title: String
    public var platform: Platform
    public var region: Region?
    public var discNumber: Int
    public var revision: Int
}

/// What GameTDB knows about a game.
public struct TitleInfo: Codable, Sendable, Hashable {
    public struct Rating: Codable, Sendable, Hashable {
        public var board: String
        public var value: String
    }

    public struct Control: Codable, Sendable, Hashable {
        public var kind: String
        public var required: Bool
    }

    public var id: String
    public var name: String
    public var region: String?
    public var languages: [String]
    public var developer: String?
    public var publisher: String?
    /// As much of YYYY-MM-DD as is known.
    public var date: String?
    public var genres: [String]
    public var ratings: [Rating]
    public var players: Int?
    public var onlinePlayers: Int?
    public var controls: [Control]
}

/// How a game is stored on the drive.
public enum GameLayout: String, Codable, Sendable {
    /// In a folder of its own: `wbfs/Title [ID]/ID.wbfs`.
    case folder
    /// Loose in `wbfs/` or `games/`.
    case flat
    /// An extracted disc: a folder of files.
    case extracted
}

/// A game on the drive, with its title in the user's language.
public struct LibraryGame: Codable, Sendable, Hashable, Identifiable {
    public var platform: Platform
    public var layout: GameLayout
    public var id6: String?
    public var title: String?
    public var discNumber: Int
    /// File extension in lower case (`wbfs`, `iso`, `ciso`), or `extracted`.
    public var format: String
    /// The first file, or the folder of an extracted disc. Unique on a drive.
    public var path: String
    public var folder: String?
    public var files: [String]
    /// Bytes on the drive, all parts together.
    public var size: UInt64
    public var info: GameInfo?
    /// Why the disc could not be read.
    public var error: String?
    /// GameTDB's title in the user's language, else the disc's title.
    public var displayTitle: String
    public var gametdb: TitleInfo?

    public var id: String { path }

    /// The region of the disc, or as GameTDB and the ID say.
    public var region: Region? { info?.region }

    enum CodingKeys: String, CodingKey {
        case platform, layout, title, discNumber, format, path, folder, files, size, info, error
        case displayTitle, gametdb
        case id6 = "id"
    }
}

/// A drive and what is on it.
public struct DriveScan: Codable, Sendable {
    public var games: [LibraryGame]
    public var totalBytes: UInt64?
    public var freeBytes: UInt64?
    public var gamesBytes: UInt64
    public var homebrewBytes: UInt64
    /// Whether the GameTDB title list is on this Mac.
    public var hasGametdb: Bool
}

/// A game in the source folder, and what adding it to the drive would do.
public struct SourceItem: Decodable, Sendable, Hashable, Identifiable {
    public enum Status: String, Decodable, Sendable, Hashable {
        /// Not on the drive yet.
        case toCopy = "to_copy"
        /// The drive has the same disc in the same revision, in any format.
        case alreadyThere = "already_there"
        /// The drive has this game, but another revision. Never overwritten.
        case otherCopyThere = "other_copy_there"
        /// Cannot be added from here; ``SourceItem/reason`` says why.
        case skipped

        public init(from decoder: any Decoder) throws {
            let raw = try decoder.singleValueContainer().decode(String.self)
            self = Status(rawValue: raw) ?? .skipped
        }
    }

    public var game: LibraryGame
    public var status: Status
    /// The copy on the drive, for ``Status/alreadyThere`` and ``Status/otherCopyThere``.
    public var existing: String?
    /// The core's reason in English, for ``Status/otherCopyThere`` and ``Status/skipped``.
    public var reason: String?

    public var id: String { game.path }
}

/// A source folder held against a drive, both ways.
public struct SourceComparison: Decodable, Sendable {
    /// Every game in the source folder.
    public var items: [SourceItem]
    /// The games on the drive that are not in the source folder.
    public var driveOnly: [LibraryGame]
    /// Bytes free on the drive.
    public var freeBytes: UInt64?
}

/// Whether a disc image can be added to a drive, before anything is written.
public struct AddCheck: Decodable, Sendable {
    public var info: GameInfo?
    public var displayTitle: String?
    /// The game is a Wii game of another region than the console.
    public var otherRegion: Bool
    /// What stops the add; `nil` when it can go ahead.
    public var problem: DrawerError?
}

/// How a written image compares to its source.
public struct MatchResult: Codable, Sendable, Hashable {
    /// `exact`: every byte is the same. `same_content`: all game data is the same and only
    /// broken hashes of the source were computed again. `hash_trees`: the update partition was
    /// left out and every other partition was checked against its hash tree.
    public var kind: String
}

public struct AddResult: Decodable, Sendable {
    public var info: GameInfo
    public var files: [String]
    public var bytesWritten: UInt64
    public var matched: MatchResult
}

public struct Removed: Decodable, Sendable {
    public var path: String
    /// Where the Trash put it; `nil` after a permanent delete.
    public var trashedTo: String?
}

public struct RenameResult: Decodable, Sendable {
    /// `false` when the name was right already.
    public var renamed: Bool
    /// Files the core could not move, left where they were.
    public var leftBehind: [String]
}

public struct TidyPlan: Decodable, Sendable {
    public struct Move: Decodable, Sendable, Hashable {
        public var from: String
        public var to: String
    }

    public struct Fix: Decodable, Sendable, Identifiable {
        public var platform: Platform
        public var id: String
        public var title: String
        /// What is wrong, in English.
        public var problems: [String]
        public var folderMove: Move?
        public var moves: [Move]
    }

    public struct Skipped: Decodable, Sendable, Hashable {
        public var path: String
        public var reason: String
    }

    public var fixes: [Fix]
    public var skipped: [Skipped]
}

public struct TidyResult: Decodable, Sendable {
    public var plan: TidyPlan
    /// One per fix when applied: `nil` when it worked, else what went wrong.
    public var results: [String?]
    public var leftBehind: [String]
}

public struct InspectResult: Decodable, Sendable {
    public var info: GameInfo
    public var displayTitle: String
}

public struct ConvertResult: Decodable, Sendable {
    public var files: [String]
    public var bytesWritten: UInt64
    public var matched: MatchResult
}

public struct VerifyResult: Decodable, Sendable {
    public struct Partition: Decodable, Sendable, Hashable {
        public var index: Int
        /// Data, update, channel or other.
        public var kind: String
        public var error: String?
        public var checkedGroups: Int
        public var skippedGroups: Int
    }

    public struct Report: Decodable, Sendable {
        public var info: GameInfo
        public var matchesStored: Bool?
        public var partitions: [Partition]
        public var missingBlocks: [UInt64]?
    }

    public var ok: Bool
    public var report: Report
}

public struct CoversResult: Decodable, Sendable {
    public var saved: Int
    public var notFound: Int
    public var present: Int
    public var failed: [String]
}

public struct GameTDBStatus: Decodable, Sendable {
    /// UNIX time of the download, `nil` when it is not on this Mac.
    public var downloadedAt: Int64?
    public var path: String
}

public struct GameTDBUpdate: Decodable, Sendable {
    public var version: String?
    public var games: Int
    public var bytes: UInt64
}

/// A homebrew app in `apps/` on the drive.
public struct InstalledApp: Decodable, Sendable, Identifiable, Hashable {
    public struct Meta: Decodable, Sendable, Hashable {
        public var name: String?
        public var coder: String?
        public var version: String?
        public var shortDescription: String?
    }

    /// Its folder in `apps/`.
    public var folder: String
    public var path: String
    public var meta: Meta
    public var boot: String?
    /// The version in the Open Shop Channel, when it differs from the one on the drive.
    public var update: String?
    /// The Open Shop Channel's name for it, when it is in the catalog.
    public var slug: String?

    public var id: String { folder }
}

/// An app of the Open Shop Channel.
public struct ShopApp: Decodable, Sendable, Identifiable, Hashable {
    public struct Description: Decodable, Sendable, Hashable {
        public var short: String
        public var long: String
    }

    public struct Asset: Decodable, Sendable, Hashable {
        public var url: String
    }

    public struct Assets: Decodable, Sendable, Hashable {
        public var icon: Asset?
    }

    public var slug: String
    public var name: String
    public var author: String
    public var version: String
    public var category: String
    public var description: Description
    public var assets: Assets
    public var releaseDate: Int64?
    public var uncompressedSize: UInt64?

    public var id: String { slug }
}

public struct ShopCatalog: Decodable, Sendable {
    public var apps: [ShopApp]
}

public struct InstallResult: Decodable, Sendable {
    public var slug: String
    public var version: String
    public var appDirs: [String]
    public var added: [String]
    public var kept: [String]
    public var downloadBytes: UInt64
}

/// The cheat codes of a game.
public struct Cheats: Decodable, Sendable {
    public struct Code: Decodable, Sendable, Identifiable, Hashable {
        /// From 1, the number ``Drawer/saveCheats(drive:id:picked:)`` takes.
        public var number: Int
        public var name: String
        public var lines: [String]
        public var notes: [String]
        /// The code has values to fill in, so it cannot be saved as it is.
        public var needsValues: Bool

        public var id: Int { number }
    }

    /// `downloaded`, `on_drive`, or `none` when only the drive was read and it had no file.
    public var source: String
    public var txtPath: String
    public var gctPath: String
    public var title: String
    public var codes: [Code]
}

public struct WiiloadResult: Decodable, Sendable {
    public var address: String
    public var kind: String
    public var fileSize: UInt64
    public var sent: UInt64
    public var compressed: Bool
}

/// The settings the app shares with the command line tool.
public struct SharedSettings: Decodable, Sendable, Equatable {
    public var console: Region?
    /// GameTDB language code in upper case, such as `NL`.
    public var language: String?
    public var path: String
}

/// A file the core wrote or would write.
struct PathAnswer: Decodable, Sendable {
    var path: String?
}

struct TextAnswer: Decodable, Sendable {
    var text: String
}

struct VersionAnswer: Decodable, Sendable {
    var version: String
}
