import AppKit
import Foundation
import Observation

/// A drive (or a folder used as one) the app can manage.
struct Drive: Identifiable, Hashable {
    var url: URL
    var name: String
    /// "FAT32", "exFAT", or the format as macOS names it.
    var format: String?
    /// macOS can eject it: a USB drive or a card.
    var isEjectable: Bool
    /// Picked by the user with "Choose a Folder" rather than found.
    var isChosen: Bool

    var id: URL { url }
}

/// Finds the drives with Wii games: mounted volumes that have the folders a loader uses, or
/// that can be ejected and have a format a loader reads, and the folders the user picked. Follows mounts and unmounts.
@Observable
final class DriveMonitor {
    private(set) var drives: [Drive] = []
    @ObservationIgnored private var observers: [any NSObjectProtocol] = []
    @ObservationIgnored private var chosen: () -> [String]

    init(chosenFolders: @escaping () -> [String]) {
        chosen = chosenFolders
        let center = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.didMountNotification, NSWorkspace.didUnmountNotification, NSWorkspace.didRenameVolumeNotification] {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.refresh() }
            })
        }
        refresh()
    }

    func refresh() {
        let keys: [URLResourceKey] = [
            .volumeNameKey, .volumeLocalizedNameKey, .volumeIsEjectableKey, .volumeIsRemovableKey,
            .volumeIsInternalKey, .volumeLocalizedFormatDescriptionKey, .volumeIsRootFileSystemKey,
        ]
        let volumes = FileManager.default.mountedVolumeURLs(includingResourceValuesForKeys: keys, options: [.skipHiddenVolumes]) ?? []
        var found: [Drive] = volumes.compactMap { url in
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.volumeIsRootFileSystem != true else { return nil }
            let ejectable = values.volumeIsEjectable == true || values.volumeIsRemovable == true || values.volumeIsInternal == false
            let format = values.volumeLocalizedFormatDescription.map(Self.shortFormat)
            // A loader reads FAT32 (and some exFAT or NTFS); an APFS backup disk is no Wii drive.
            let wiiFormat = ["FAT32", "exFAT", "FAT16", "NTFS"].contains(format ?? "")
            guard Self.looksLikeWiiDrive(url) || (ejectable && wiiFormat) else { return nil }
            return Drive(
                url: url,
                name: values.volumeLocalizedName ?? values.volumeName ?? url.lastPathComponent,
                format: format,
                isEjectable: ejectable,
                isChosen: false
            )
        }
        for path in chosen() where !found.contains(where: { $0.url.path == path }) {
            let url = URL(fileURLWithPath: path, isDirectory: true)
            guard (try? url.checkResourceIsReachable()) == true else { continue }
            found.append(Drive(url: url, name: url.lastPathComponent, format: nil, isEjectable: false, isChosen: true))
        }
        found.sort { ($0.isChosen ? 1 : 0, $0.name.localizedLowercase) < ($1.isChosen ? 1 : 0, $1.name.localizedLowercase) }
        if found != drives { drives = found }
    }

    /// A drive with the folders loaders read: `wbfs` (Wii), `games` (GameCube) or `apps`.
    static func looksLikeWiiDrive(_ url: URL) -> Bool {
        ["wbfs", "games", "apps"].contains { name in
            var isFolder: ObjCBool = false
            return FileManager.default.fileExists(atPath: url.appending(path: name).path, isDirectory: &isFolder) && isFolder.boolValue
        }
    }

    /// "MS-DOS (FAT32)" becomes "FAT32".
    static func shortFormat(_ description: String) -> String {
        for name in ["FAT32", "ExFAT", "FAT16", "NTFS", "APFS"] where description.localizedCaseInsensitiveContains(name) {
            return name == "ExFAT" ? "exFAT" : name
        }
        return description
    }
}
