import Foundation

/// The core's methods with Swift types. Every method runs on the concurrent pool; the ones that
/// take a ``ProgressHandler`` stop when the calling task is cancelled.
///
/// `settingsFile` and `cacheDirectory` point the core at other places than the shared ones
/// (`~/Library/Application Support/Wii Disc Drawer/config.toml` and
/// `~/Library/Caches/Wii Disc Drawer`); tests use them, the app leaves them `nil`.
public struct Drawer: Sendable {
    public var settingsFile: URL?
    public var cacheDirectory: URL?

    public init(settingsFile: URL? = nil, cacheDirectory: URL? = nil) {
        self.settingsFile = settingsFile
        self.cacheDirectory = cacheDirectory
    }

    /// The version of the core.
    public func version() async throws -> String {
        try await Core.call("version", as: VersionAnswer.self).version
    }

    // MARK: Settings

    public func loadSettings() async throws -> SharedSettings {
        try await Core.call("settings.load", places)
    }

    /// Saves the console region and the GameTDB language (`nil` resets it to English).
    @discardableResult
    public func saveSettings(console: Region?, language: String?) async throws -> SharedSettings {
        struct Request: Encodable, Sendable {
            var console: Region?
            var language: String?
            var settingsFile: String?
            var cacheDir: String?
        }
        return try await Core.call(
            "settings.save",
            Request(console: console, language: language ?? "none", settingsFile: places.settingsFile, cacheDir: places.cacheDir)
        )
    }

    // MARK: Drive

    public func scan(drive: URL) async throws -> DriveScan {
        try await Core.call("drive.scan", DriveRequest(drive: drive.path, places: places))
    }

    /// Checks a disc image before it is added, without writing anything.
    public func checkAdd(_ options: AddOptions) async throws -> AddCheck {
        try await Core.call("drive.check_add", AddRequest(options, places))
    }

    /// Adds a disc image: converts it to the drive's format, writes it in the loader's layout
    /// and checks what was written against the source.
    public func add(_ options: AddOptions, progress: ProgressHandler? = nil) async throws -> AddResult {
        try await Core.call("drive.add", AddRequest(options, places), progress: progress)
    }

    /// Removes games, to the Trash unless `permanent`. `paths` are ``LibraryGame/path``.
    public func remove(drive: URL, paths: [String], permanent: Bool = false) async throws -> [Removed] {
        struct Request: Encodable, Sendable {
            var drive: String
            var paths: [String]
            var permanent: Bool
        }
        return try await Core.call("drive.remove", Request(drive: drive.path, paths: paths, permanent: permanent))
    }

    /// Renames a game's folder and files to the loader's layout, with `title` or the disc's own.
    public func rename(drive: URL, path: String, title: String?) async throws -> RenameResult {
        struct Request: Encodable, Sendable {
            var drive: String
            var path: String
            var title: String?
        }
        return try await Core.call("drive.rename", Request(drive: drive.path, path: path, title: title))
    }

    /// What tidying would change, or with `apply` the changes made.
    public func tidy(drive: URL, apply: Bool) async throws -> TidyResult {
        struct Request: Encodable, Sendable {
            var drive: String
            var apply: Bool
        }
        return try await Core.call("drive.tidy", Request(drive: drive.path, apply: apply))
    }

    public enum ExportFormat: String, Sendable {
        case csv
        case html
    }

    /// The list of games on the drive as CSV or HTML.
    public func export(drive: URL, format: ExportFormat) async throws -> String {
        struct Request: Encodable, Sendable {
            var drive: String
            var format: String
            var settingsFile: String?
            var cacheDir: String?
        }
        let request = Request(drive: drive.path, format: format.rawValue, settingsFile: places.settingsFile, cacheDir: places.cacheDir)
        return try await Core.call("drive.export", request, as: TextAnswer.self).text
    }

    // MARK: Source folder

    /// Holds a folder of disc images on the Mac against a drive: what is not on the drive yet,
    /// what is, and what is only on the drive. A game counts as there when the drive has the
    /// same disc in the same revision, in any format. Progress counts the games in the folder.
    public func compareSource(_ source: URL, drive: URL, progress: ProgressHandler? = nil) async throws -> SourceComparison {
        struct Request: Encodable, Sendable {
            var source: String
            var drive: String
            var settingsFile: String?
            var cacheDir: String?
        }
        let request = Request(source: source.path, drive: drive.path, settingsFile: places.settingsFile, cacheDir: places.cacheDir)
        return try await Core.call("source.compare", request, progress: progress)
    }

    /// The games in a source folder, before there is a drive to hold it against.
    public func listSource(_ source: URL) async throws -> [LibraryGame] {
        struct Request: Encodable, Sendable {
            var source: String
            var settingsFile: String?
            var cacheDir: String?
        }
        let request = Request(source: source.path, settingsFile: places.settingsFile, cacheDir: places.cacheDir)
        return try await Core.call("source.list", request)
    }

    // MARK: Images

    public func inspect(_ image: URL) async throws -> InspectResult {
        try await Core.call("image.inspect", PathRequest(path: image.path, places: places))
    }

    public enum Format: String, Sendable, CaseIterable, Identifiable {
        case wbfs
        case iso
        case rvz
        case ciso

        public var id: String { rawValue }
        public var fileExtension: String { rawValue }
    }

    /// Converts a disc image and checks the result against the source.
    public func convert(
        _ source: URL,
        to destination: URL,
        format: Format,
        split: Bool,
        removeUpdatePartition: Bool,
        progress: ProgressHandler? = nil
    ) async throws -> ConvertResult {
        struct Request: Encodable, Sendable {
            var source: String
            var destination: String
            var format: String
            var split: Bool
            var removeUpdatePartition: Bool
        }
        let request = Request(
            source: source.path,
            destination: destination.path,
            format: format.rawValue,
            split: split,
            removeUpdatePartition: removeUpdatePartition
        )
        return try await Core.call("convert", request, progress: progress)
    }

    /// Reads a disc image fully and checks its hashes.
    public func verify(_ image: URL, progress: ProgressHandler? = nil) async throws -> VerifyResult {
        try await Core.call("verify", PathRequest(path: image.path, places: places), progress: progress)
    }

    // MARK: GameTDB

    /// The front cover of a game from the cache, downloaded first when `download` is set.
    /// `nil` when GameTDB has none.
    public func cover(id: String, download: Bool) async throws -> URL? {
        struct Request: Encodable, Sendable {
            var id: String
            var download: Bool
            var settingsFile: String?
            var cacheDir: String?
        }
        let request = Request(id: id, download: download, settingsFile: places.settingsFile, cacheDir: places.cacheDir)
        return try await Core.call("covers.cached", request, as: PathAnswer.self).path.map(URL.init(fileURLWithPath:))
    }

    public enum Loader: String, Sendable, CaseIterable, Identifiable, Codable {
        case usbLoaderGX = "usbloader-gx"
        case wiiflow

        public var id: String { rawValue }
    }

    /// Puts every kind of cover on the drive where the loaders look for them. Progress counts
    /// covers.
    public func coversToDrive(
        drive: URL,
        ids: [String] = [],
        loaders: [Loader],
        progress: ProgressHandler? = nil
    ) async throws -> CoversResult {
        struct Request: Encodable, Sendable {
            var drive: String
            var ids: [String]
            var loaders: [String]
            var settingsFile: String?
            var cacheDir: String?
        }
        let request = Request(
            drive: drive.path,
            ids: ids,
            loaders: loaders.map(\.rawValue),
            settingsFile: places.settingsFile,
            cacheDir: places.cacheDir
        )
        return try await Core.call("covers.to_drive", request, progress: progress)
    }

    public func gameTDBStatus() async throws -> GameTDBStatus {
        try await Core.call("gametdb.status")
    }

    /// Downloads the GameTDB title list again.
    public func updateGameTDB() async throws -> GameTDBUpdate {
        try await Core.call("gametdb.update")
    }

    // MARK: Homebrew

    public func installedApps(drive: URL) async throws -> [InstalledApp] {
        try await Core.call("homebrew.installed", DriveRequest(drive: drive.path, places: places))
    }

    /// The Open Shop Channel's apps; fetched once per run unless `refresh`.
    public func shopCatalog(refresh: Bool = false) async throws -> ShopCatalog {
        struct Request: Encodable, Sendable { var refresh: Bool }
        return try await Core.call("homebrew.catalog", Request(refresh: refresh))
    }

    /// Installs an app from the Open Shop Channel, or replaces the one there with `update`.
    public func install(app slug: String, drive: URL, update: Bool) async throws -> InstallResult {
        struct Request: Encodable, Sendable {
            var drive: String
            var slug: String
            var update: Bool
        }
        return try await Core.call("homebrew.install", Request(drive: drive.path, slug: slug, update: update))
    }

    /// Removes an app's folder from `apps/`.
    public func removeApp(folder: String, drive: URL) async throws {
        struct Request: Encodable, Sendable {
            var drive: String
            var folder: String
        }
        _ = try await Core.call("homebrew.remove", Request(drive: drive.path, folder: folder), as: PathAnswer.self)
    }

    /// Sends a homebrew program (a .dol, .elf or zip) to the Homebrew Channel over the network.
    public func send(_ file: URL, to host: String, progress: ProgressHandler? = nil) async throws -> WiiloadResult {
        struct Request: Encodable, Sendable {
            var host: String
            var file: String
            var args: [String]
        }
        return try await Core.call("wiiload.send", Request(host: host, file: file.path, args: []), progress: progress)
    }

    // MARK: Cheats

    /// The cheat codes of a game: from the drive when it has them, else downloaded onto it.
    public func cheats(drive: URL, id: String, refresh: Bool = false, localOnly: Bool = false) async throws -> Cheats {
        struct Request: Encodable, Sendable {
            var drive: String
            var id: String
            var refresh: Bool
            var localOnly: Bool
        }
        return try await Core.call("cheats.fetch", Request(drive: drive.path, id: id, refresh: refresh, localOnly: localOnly))
    }

    /// Writes the picked codes (``Cheats/Code/number``) as `codes/ID.gct` for the loader.
    @discardableResult
    public func saveCheats(drive: URL, id: String, picked: [Int]) async throws -> URL {
        struct Request: Encodable, Sendable {
            var drive: String
            var id: String
            var picked: [Int]
        }
        let answer = try await Core.call("cheats.save", Request(drive: drive.path, id: id, picked: picked), as: PathAnswer.self)
        return URL(fileURLWithPath: answer.path ?? "")
    }

    // MARK: Requests

    private var places: Places {
        Places(settingsFile: settingsFile?.path, cacheDir: cacheDirectory?.path)
    }
}

/// How to add a game to a drive.
public struct AddOptions: Sendable, Hashable {
    public var source: URL
    public var drive: URL
    /// The console's region; `nil` skips the region check.
    public var console: Region?
    /// Add a game of another region anyway.
    public var allowOtherRegion: Bool
    /// Leave out the update partition (Wii games only).
    public var removeUpdatePartition: Bool

    public init(source: URL, drive: URL, console: Region?, allowOtherRegion: Bool = false, removeUpdatePartition: Bool = false) {
        self.source = source
        self.drive = drive
        self.console = console
        self.allowOtherRegion = allowOtherRegion
        self.removeUpdatePartition = removeUpdatePartition
    }
}

struct Places: Encodable, Sendable {
    var settingsFile: String?
    var cacheDir: String?
}

struct DriveRequest: Encodable, Sendable {
    var drive: String
    var places: Places

    func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: Key.self)
        try container.encode(drive, forKey: .drive)
        try container.encodeIfPresent(places.settingsFile, forKey: .settingsFile)
        try container.encodeIfPresent(places.cacheDir, forKey: .cacheDir)
    }

    enum Key: String, CodingKey { case drive, settingsFile, cacheDir }
}

struct PathRequest: Encodable, Sendable {
    var path: String
    var places: Places

    func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: Key.self)
        try container.encode(path, forKey: .path)
        try container.encodeIfPresent(places.settingsFile, forKey: .settingsFile)
        try container.encodeIfPresent(places.cacheDir, forKey: .cacheDir)
    }

    enum Key: String, CodingKey { case path, settingsFile, cacheDir }
}

struct AddRequest: Encodable, Sendable {
    var source: String
    var drive: String
    var console: Region?
    var allowOtherRegion: Bool
    var removeUpdatePartition: Bool
    var settingsFile: String?
    var cacheDir: String?

    init(_ options: AddOptions, _ places: Places) {
        source = options.source.path
        drive = options.drive.path
        console = options.console
        allowOtherRegion = options.allowOtherRegion
        removeUpdatePartition = options.removeUpdatePartition
        settingsFile = places.settingsFile
        cacheDir = places.cacheDir
    }
}
