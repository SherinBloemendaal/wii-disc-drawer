import DrawerKit
import Foundation

enum Format {
    /// "4.38 GB", in the way Finder counts.
    static func bytes(_ count: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: count), countStyle: .file)
    }

    static func number(_ value: Int) -> String {
        value.formatted()
    }

    /// "42 %".
    static func percent(_ fraction: Double) -> String {
        fraction.formatted(.percent.precision(.fractionLength(0)))
    }

    static func platform(_ platform: Platform) -> String {
        switch platform {
        case .wii: "Wii"
        case .gamecube: "GameCube"
        }
    }

    /// The name of a disc image format as people write it.
    static func imageFormat(_ ext: String) -> String {
        switch ext.lowercased() {
        case "extracted": L("Extracted")
        case "ciso": "CISO"
        default: ext.uppercased()
        }
    }

    /// The region with where it is sold: "PAL (Europe and Australia)".
    static func regionPlace(_ region: Region) -> String {
        switch region {
        case .pal: L("Europe and Australia")
        case .ntscU: L("North and South America")
        case .ntscJ: L("Japan")
        case .korea: L("South Korea")
        }
    }

    /// How a written image compares to its source, for the line under "Check".
    static func match(_ match: MatchResult) -> String {
        switch match.kind {
        case "exact": L("Every byte matches the source")
        case "same_content": L("All game data matches the source")
        case "hash_trees": L("Checked against the disc's own hashes")
        default: L("Checked")
        }
    }

    /// A date from GameTDB ("2008", "2008-11", "2008-11-14") as the user writes dates.
    static func releaseDate(_ text: String) -> String {
        let parts = text.split(separator: "-").compactMap { Int($0) }
        var components = DateComponents()
        components.year = parts.first
        components.month = parts.count > 1 ? parts[1] : nil
        components.day = parts.count > 2 ? parts[2] : nil
        guard let date = Calendar(identifier: .gregorian).date(from: components) else { return text }
        switch parts.count {
        case 1: return date.formatted(.dateTime.year())
        case 2: return date.formatted(.dateTime.year().month(.wide))
        default: return date.formatted(date: .long, time: .omitted)
        }
    }
}

extension DrawerError {
    /// What went wrong, in the user's language where the app knows the kind.
    var localizedMessage: String {
        switch kind {
        case .cancelled:
            return L("Stopped. What was written is removed again.")
        case .regionMismatch:
            let game = gameRegion?.label ?? "?"
            let console = consoleRegion?.label ?? "?"
            return L("This game is \(game) and your Wii is \(console).")
        case .alreadyOnDrive:
            return L("This game is on the drive already.")
        case .exists:
            return L("There is already a file with that name.")
        case .verifyFailed:
            return L("The copy does not match the source, so it was not kept. The source may be damaged.")
        case .notADisc:
            return L("This is no Wii or GameCube disc image.")
        case .network:
            return L("The server could not be reached. Check the internet connection.")
        case .notFound:
            return L("It is no longer there.")
        case .sameDrive:
            return L("The source folder is the drive, one of its game folders or a folder that holds the drive. Choose another folder.")
        case .io, .badRequest, .internal, .other:
            return message
        }
    }
}
