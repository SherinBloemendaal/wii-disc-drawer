import DrawerKit
import Foundation
import Observation

/// One disc image on its way to the drive.
@Observable
final class AddItem: Identifiable {
    enum State {
        case checking
        /// Can be added.
        case ready
        /// Something stops it; it is skipped.
        case blocked(DrawerError)
        case adding(Double)
        case done(AddResult)
        case failed(DrawerError)
        /// Left out: another region the user did not allow, or stopped before its turn.
        case skipped
    }

    let id = UUID()
    let source: URL
    var state: State = .checking
    var check: AddCheck?
    /// The user allowed this game of another region.
    var addAnyway = false
    /// Size of the source on the Mac.
    let sourceBytes: UInt64?

    init(source: URL) {
        self.source = source
        let size = try? source.resourceValues(forKeys: [.fileSizeKey]).fileSize
        sourceBytes = size.map { UInt64($0) }
    }

    var title: String { check?.displayTitle ?? check?.info?.title ?? source.deletingPathExtension().lastPathComponent }
    var otherRegion: Bool { check?.otherRegion ?? false }
}

/// The add sheet: checks every image first, then adds them one by one with the check after
/// writing, and puts covers on the drive at the end.
@Observable
final class AddSession: Identifiable {
    enum Phase {
        case preparing
        case adding
        /// Putting covers on the drive after the games.
        case covers
        case finished
    }

    let id = UUID()
    let drive: Drive
    private(set) var items: [AddItem] = []
    var removeUpdatePartition: Bool
    private(set) var phase: Phase = .preparing
    private(set) var freeBytes: UInt64?
    @ObservationIgnored private unowned let model: AppModel
    @ObservationIgnored private var work: Task<Void, Never>?

    init(drive: Drive, sources: [URL], model: AppModel) {
        self.drive = drive
        self.model = model
        removeUpdatePartition = model.preferences.removeUpdatePartition
        append(sources)
    }

    var isRunning: Bool { phase == .adding || phase == .covers }

    /// Adds more images to the list while nothing is being written.
    func append(_ sources: [URL]) {
        let known = Set(items.map(\.source))
        let new = sources.filter { !known.contains($0) }.map(AddItem.init)
        items.append(contentsOf: new)
        Task { await check(new) }
    }

    func remove(_ item: AddItem) {
        guard !isRunning else { return }
        items.removeAll { $0.id == item.id }
    }

    /// Checks images in turn: what they are, whether they fit and are not there already.
    private func check(_ list: [AddItem]) async {
        freeBytes = try? await model.drawer.scan(drive: drive.url).freeBytes
        for item in list {
            let options = AddOptions(
                source: item.source,
                drive: drive.url,
                console: model.console,
                allowOtherRegion: true,
                removeUpdatePartition: removeUpdatePartition
            )
            do {
                let check = try await model.drawer.checkAdd(options)
                item.check = check
                if let problem = check.problem {
                    item.state = .blocked(problem)
                } else {
                    item.state = .ready
                    if let id = check.info?.id { model.covers.request(id) }
                }
            } catch let error as DrawerError {
                item.state = .blocked(error)
            } catch {
                item.state = .blocked(DrawerError(kind: .other, message: error.localizedDescription))
            }
        }
    }

    var isChecking: Bool { items.contains { if case .checking = $0.state { true } else { false } } }

    /// The items that will be written when the user presses Add.
    var toAdd: [AddItem] {
        items.filter { item in
            guard case .ready = item.state else { return false }
            return !item.otherRegion || item.addAnyway || !model.preferences.warnOtherRegion
        }
    }

    /// Bytes the chosen sources take on the Mac; the copy on the drive is at most this big.
    var neededBytes: UInt64 { toAdd.compactMap(\.sourceBytes).reduce(0, +) }

    func start() {
        guard phase == .preparing, !toAdd.isEmpty else { return }
        let chosen = toAdd
        for item in items where !chosen.contains(where: { $0 === item }) {
            if case .ready = item.state { item.state = .skipped }
        }
        phase = .adding
        work = Task {
            var added: [String] = []
            for item in chosen {
                if Task.isCancelled {
                    item.state = .skipped
                    continue
                }
                item.state = .adding(0)
                let options = AddOptions(
                    source: item.source,
                    drive: drive.url,
                    console: model.console,
                    allowOtherRegion: true,
                    removeUpdatePartition: removeUpdatePartition
                )
                do {
                    let result = try await model.drawer.add(options) { done, total in
                        let fraction = total == 0 ? 0 : Double(done) / Double(total)
                        Task { @MainActor in
                            if case .adding = item.state { item.state = .adding(fraction) }
                        }
                    }
                    item.state = .done(result)
                    added.append(result.info.id)
                } catch let error as DrawerError {
                    item.state = error.kind == .cancelled ? .skipped : .failed(error)
                } catch {
                    item.state = .failed(DrawerError(kind: .other, message: error.localizedDescription))
                }
            }
            if !added.isEmpty, !Task.isCancelled, model.preferences.coversToDrive,
               let loader = model.preferences.loader.coreLoader {
                phase = .covers
                // Covers are a nicety: a failure here does not undo the games.
                _ = try? await model.drawer.coversToDrive(drive: drive.url, ids: added, loaders: [loader])
            }
            phase = .finished
            await model.library(for: drive).refresh()
        }
    }

    /// Stops the game being written (it is removed again) and skips the rest.
    func cancel() {
        work?.cancel()
    }

    var addedCount: Int { items.filter { if case .done = $0.state { true } else { false } }.count }
    var failedCount: Int { items.filter { if case .failed = $0.state { true } else { false } }.count }
}
