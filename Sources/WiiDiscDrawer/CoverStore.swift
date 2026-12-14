import AppKit
import DrawerKit
import Observation

/// Front covers for the library, by game ID: from the cache on this Mac, downloaded from
/// GameTDB when that is on. One download at a time, in the order the library asks, so the
/// visible games come first and GameTDB is not flooded.
@Observable
final class CoverStore {
    private(set) var images: [String: NSImage] = [:]
    @ObservationIgnored private var asked: Set<String> = []
    @ObservationIgnored private var missing: Set<String> = []
    @ObservationIgnored private var queue: [String] = []
    @ObservationIgnored private var worker: Task<Void, Never>?
    @ObservationIgnored private let drawer: Drawer
    @ObservationIgnored private let download: () -> Bool

    init(drawer: Drawer, download: @escaping () -> Bool) {
        self.drawer = drawer
        self.download = download
    }

    /// Asks for the cover of a game; ``images`` gets it when it is there.
    func request(_ id: String?) {
        guard let id, id.count == 6, !asked.contains(id) else { return }
        asked.insert(id)
        queue.append(id)
        startWorker()
    }

    /// Tries again for the games that had no cover, after downloads were switched on.
    func retryMissing() {
        let again = missing
        missing.removeAll()
        asked.subtract(again)
        again.forEach(request)
    }

    private func startWorker() {
        guard worker == nil else { return }
        worker = Task {
            while !queue.isEmpty {
                let id = queue.removeFirst()
                let url = try? await drawer.cover(id: id, download: download())
                if let url, let image = await Self.load(url) {
                    images[id] = image
                } else {
                    missing.insert(id)
                }
            }
            worker = nil
        }
    }

    @concurrent
    private static func load(_ url: URL) async -> NSImage? {
        NSImage(contentsOf: url)
    }
}
