import Foundation

/// An error answer of the core, as it comes over the bridge.
struct Failure: Codable, Sendable, Equatable {
    var kind: String
    var message: String
    var id: String?
    var gameRegion: Region?
    var consoleRegion: Region?
    var path: String?
}

/// What went wrong in the core: a ``Kind`` to act on, the core's own message in English, and
/// for some kinds the facts the app needs to say it in the user's language.
public struct DrawerError: Error, Sendable, Equatable, Decodable {
    public enum Kind: String, Sendable, Decodable {
        /// The task was stopped; whatever it wrote is gone again.
        case cancelled
        /// The game is made for another region than the console.
        case regionMismatch = "region_mismatch"
        /// The game is on the drive already.
        case alreadyOnDrive = "already_on_drive"
        /// The file or folder to write is there already.
        case exists
        /// What was written does not match its source.
        case verifyFailed = "verify_failed"
        /// The file is no disc image the core can read.
        case notADisc = "not_a_disc"
        /// A server could not be reached or gave an error.
        case network
        /// Reading or writing a file failed.
        case io
        /// The game, app or file is not there.
        case notFound = "not_found"
        /// A source folder is the drive itself, one of its game folders, or holds it.
        case sameDrive = "same_drive"
        /// The app asked something the core does not understand. A bug of the app.
        case badRequest = "bad_request"
        /// The core itself failed. A bug.
        case `internal`
        /// Anything else; the message says what.
        case other

        public init(from decoder: any Decoder) throws {
            let raw = try decoder.singleValueContainer().decode(String.self)
            self = Kind(rawValue: raw) ?? .other
        }
    }

    public var kind: Kind
    /// The core's description, in English.
    public var message: String
    /// The game ID, for ``Kind/regionMismatch`` and ``Kind/alreadyOnDrive``.
    public var gameID: String?
    public var gameRegion: Region?
    public var consoleRegion: Region?
    /// The file or folder concerned, for ``Kind/alreadyOnDrive`` and ``Kind/exists``.
    public var path: String?

    public init(
        kind: Kind,
        message: String,
        gameID: String? = nil,
        gameRegion: Region? = nil,
        consoleRegion: Region? = nil,
        path: String? = nil
    ) {
        self.kind = kind
        self.message = message
        self.gameID = gameID
        self.gameRegion = gameRegion
        self.consoleRegion = consoleRegion
        self.path = path
    }

    init(_ failure: Failure) {
        self.init(
            kind: Kind(rawValue: failure.kind) ?? .other,
            message: failure.message,
            gameID: failure.id,
            gameRegion: failure.gameRegion,
            consoleRegion: failure.consoleRegion,
            path: failure.path
        )
    }

    public init(from decoder: any Decoder) throws {
        self.init(try Failure(from: decoder))
    }
}
