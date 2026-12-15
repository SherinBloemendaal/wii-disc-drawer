import DrawerKit
import Foundation
import Observation

/// The loader on the user's Wii. It decides where covers go on the drive.
enum LoaderChoice: String, CaseIterable, Identifiable {
    case usbLoaderGX = "usbloader-gx"
    case wiiflow
    case other

    var id: String { rawValue }

    var name: String {
        switch self {
        case .usbLoaderGX: "USB Loader GX"
        case .wiiflow: "WiiFlow Lite"
        case .other: L("Another loader")
        }
    }

    /// The loader as the core knows it, for covers on the drive.
    var coreLoader: Drawer.Loader? {
        switch self {
        case .usbLoaderGX: .usbLoaderGX
        case .wiiflow: .wiiflow
        case .other: nil
        }
    }
}

/// The app's own settings, kept in UserDefaults. The console region and the title language
/// live in the settings file the command line tool shares; ``AppModel`` keeps those.
@Observable
final class Preferences {
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        defaults.register(defaults: [
            Key.warnOtherRegion: true,
            Key.fetchCovers: true,
            Key.coversToDrive: true,
            Key.removeUpdatePartition: false,
            Key.loader: LoaderChoice.usbLoaderGX.rawValue,
        ])
        loader = LoaderChoice(rawValue: defaults.string(forKey: Key.loader) ?? "") ?? .usbLoaderGX
        warnOtherRegion = defaults.bool(forKey: Key.warnOtherRegion)
        fetchCovers = defaults.bool(forKey: Key.fetchCovers)
        coversToDrive = defaults.bool(forKey: Key.coversToDrive)
        removeUpdatePartition = defaults.bool(forKey: Key.removeUpdatePartition)
        hasMetUser = defaults.bool(forKey: Key.hasMetUser)
        chosenFolders = defaults.stringArray(forKey: Key.chosenFolders) ?? []
        wiiAddress = defaults.string(forKey: Key.wiiAddress) ?? ""
        sourceFolder = defaults.string(forKey: Key.sourceFolder)
    }

    var loader: LoaderChoice { didSet { defaults.set(loader.rawValue, forKey: Key.loader) } }
    /// Ask before adding a game of another region.
    var warnOtherRegion: Bool { didSet { defaults.set(warnOtherRegion, forKey: Key.warnOtherRegion) } }
    /// Download front covers from GameTDB for the library.
    var fetchCovers: Bool { didSet { defaults.set(fetchCovers, forKey: Key.fetchCovers) } }
    /// After adding games, put their covers on the drive for the loader.
    var coversToDrive: Bool { didSet { defaults.set(coversToDrive, forKey: Key.coversToDrive) } }
    /// The default of "Leave out the update partition" when adding games.
    var removeUpdatePartition: Bool { didSet { defaults.set(removeUpdatePartition, forKey: Key.removeUpdatePartition) } }
    /// The welcome sheet was answered or put off.
    var hasMetUser: Bool { didSet { defaults.set(hasMetUser, forKey: Key.hasMetUser) } }
    /// Folders the user picked as a drive (a copy on the Mac, a drive macOS does not see as
    /// removable).
    var chosenFolders: [String] { didSet { defaults.set(chosenFolders, forKey: Key.chosenFolders) } }
    /// The Wii's address on the network, for sending homebrew.
    var wiiAddress: String { didSet { defaults.set(wiiAddress, forKey: Key.wiiAddress) } }

    /// The folder on the Mac with the user's disc images, held against the drive.
    var sourceFolder: String? { didSet { defaults.set(sourceFolder, forKey: Key.sourceFolder) } }

    /// Cheat codes the user switched on, per game ID.
    func pickedCheats(for id: String) -> Set<Int> {
        Set(defaults.array(forKey: Key.cheats + id) as? [Int] ?? [])
    }

    func setPickedCheats(_ picked: Set<Int>, for id: String) {
        defaults.set(picked.sorted(), forKey: Key.cheats + id)
    }

    private enum Key {
        static let loader = "loader"
        static let warnOtherRegion = "warnOtherRegion"
        static let fetchCovers = "fetchCovers"
        static let coversToDrive = "coversToDrive"
        static let removeUpdatePartition = "removeUpdatePartition"
        static let hasMetUser = "hasMetUser"
        static let chosenFolders = "chosenFolders"
        static let wiiAddress = "wiiAddress"
        static let sourceFolder = "sourceFolder"
        static let cheats = "cheats."
    }
}
