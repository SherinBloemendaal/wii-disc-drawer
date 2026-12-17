import AppKit
import DrawerKit
import Observation

/// The folder on the Mac where the user keeps their disc images, held against a drive. While no
/// drive is connected it lists the games in the folder on their own.
@Observable
final class SourceFolder {
    enum Phase: Equatable {
        case idle
        /// `done` of `total` games in the folder are compared; `total` is 0 while the folder is read.
        case scanning(done: UInt64, total: UInt64)
        case loaded
        /// The user stopped the scan before it had a result.
        case stopped
        case failed(DrawerError)
    }

    /// What the list shows.
    enum Filter: String, CaseIterable, Identifiable {
        case all, missing, otherCopy, driveOnly, onDrive
        var id: String { rawValue }
    }

    @ObservationIgnored private unowned let model: AppModel

    private(set) var phase: Phase = .idle
    private(set) var comparison: SourceComparison?
    /// The games in the folder, read while no drive is connected.
    private(set) var listed: [LibraryGame]?
    /// The drive the folder was held against.
    private(set) var comparedDrive: URL?
    /// The drive the user picked to compare with, when there are several.
    var chosenDrive: URL?
    /// The games the user picked to add, by path.
    var picked: Set<String> = []
    var filter: Filter = .all
    @ObservationIgnored private var task: Task<Void, Never>?

    init(model: AppModel) {
        self.model = model
    }

    var folder: URL? {
        model.preferences.sourceFolder.map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    var isScanning: Bool {
        if case .scanning = phase { true } else { false }
    }

    // MARK: Groups

    var missing: [SourceItem] { items(.toCopy) }
    var otherCopies: [SourceItem] { items(.otherCopyThere) }
    var onDrive: [SourceItem] { items(.alreadyThere) }
    var skipped: [SourceItem] { items(.skipped) }
    var driveOnly: [LibraryGame] { comparison?.driveOnly ?? [] }

    private func items(_ status: SourceItem.Status) -> [SourceItem] {
        comparison?.items.filter { $0.status == status } ?? []
    }

    func count(_ filter: Filter) -> Int {
        switch filter {
        case .all: (comparison?.items.count ?? 0) + driveOnly.count
        case .missing: missing.count
        case .otherCopy: otherCopies.count
        case .driveOnly: driveOnly.count
        case .onDrive: onDrive.count
        }
    }

    func shows(_ group: Filter) -> Bool {
        filter == .all || filter == group
    }

    /// A Wii game for another region than the console. Nintendont plays GameCube games of every region.
    func isOtherRegion(_ game: LibraryGame) -> Bool {
        guard game.platform == .wii, let console = model.console else { return false }
        return !console.plays(game.region)
    }

    /// The games not on the drive that can go on as they are: readable and for the user's Wii.
    var ready: [SourceItem] {
        missing.filter { !isOtherRegion($0.game) && $0.game.error == nil }
    }

    var pickedItems: [SourceItem] {
        missing.filter { picked.contains($0.id) }
    }

    var pickedBytes: UInt64 {
        pickedItems.reduce(0) { $0 + $1.game.size }
    }

    // MARK: Actions

    /// Lets the user pick the folder. The screen compares it once it is set.
    func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = L("Use as source folder")
        panel.directoryURL = folder
        // The same folder again: keep the list, or the scan that is making it.
        guard panel.runModal() == .OK, let url = panel.url, url.path != folder?.path else { return }
        task?.cancel()
        model.preferences.sourceFolder = url.path
        comparison = nil
        listed = nil
        picked = []
        phase = .idle
    }

    /// Reads the folder on its own, while no drive is connected. Stops a scan that is running.
    func list() {
        guard let folder else { return }
        task?.cancel()
        phase = .scanning(done: 0, total: 0)
        let drawer = model.drawer
        task = Task {
            do {
                let games = try await drawer.listSource(folder)
                guard !Task.isCancelled else { return }
                listed = games
                phase = .loaded
                for game in games { model.covers.request(game.id6) }
            } catch let error as DrawerError {
                guard !Task.isCancelled else { return }
                phase = error.kind == .cancelled ? (listed == nil ? .stopped : .loaded) : .failed(error)
            } catch {
                guard !Task.isCancelled else { return }
                phase = .failed(DrawerError(kind: .other, message: error.localizedDescription))
            }
        }
    }

    /// Reads the folder and holds it against the drive. Stops a comparison that is running.
    func compare(against drive: Drive) {
        guard let folder else { return }
        task?.cancel()
        // A list made for another drive says nothing about this one.
        if comparedDrive != drive.url {
            comparison = nil
            picked = []
        }
        phase = .scanning(done: 0, total: 0)
        let drawer = model.drawer
        task = Task {
            do {
                let result = try await drawer.compareSource(folder, drive: drive.url) { done, total in
                    Task { @MainActor in
                        if self.isScanning { self.phase = .scanning(done: done, total: total) }
                    }
                }
                guard !Task.isCancelled else { return }
                finish(result, drive: drive.url)
            } catch let error as DrawerError {
                guard !Task.isCancelled else { return }
                phase = error.kind == .cancelled ? (comparison == nil ? .stopped : .loaded) : .failed(error)
            } catch {
                guard !Task.isCancelled else { return }
                phase = .failed(DrawerError(kind: .other, message: error.localizedDescription))
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        phase = comparison == nil && listed == nil ? .stopped : .loaded
    }

    private func finish(_ result: SourceComparison, drive: URL) {
        let isFirst = comparison == nil || comparedDrive != drive
        comparison = result
        comparedDrive = drive
        let missingPaths = Set(missing.map(\.id))
        // Keep what the user picked; the first time, pick every game that is ready.
        picked = isFirst ? Set(ready.map(\.id)) : picked.intersection(missingPaths)
        phase = .loaded
        for item in result.items { model.covers.request(item.game.id6) }
        for game in result.driveOnly { model.covers.request(game.id6) }
    }

    func pickAllReady() {
        picked.formUnion(ready.map(\.id))
    }

    /// Opens the add sheet with the picked games. It checks each one again before writing.
    func addPicked(to drive: Drive) {
        let urls = pickedItems.map { URL(fileURLWithPath: $0.game.path) }
        model.addGames(urls, to: drive)
    }

    func reveal(_ path: String) {
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
    }
}
