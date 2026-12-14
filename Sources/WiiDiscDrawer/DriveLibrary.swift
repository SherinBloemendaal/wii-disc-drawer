import AppKit
import DrawerKit
import Observation

/// The games on one drive, and what the user does with them.
@Observable
final class DriveLibrary {
    enum Filter: String, CaseIterable, Identifiable {
        case all, wii, gamecube, attention
        var id: String { rawValue }
    }

    let drive: Drive
    @ObservationIgnored private unowned let model: AppModel

    private(set) var scan: DriveScan?
    private(set) var isLoading = false
    private(set) var loadError: DrawerError?
    var search = ""
    var filter: Filter = .all
    /// The game whose page is open.
    var openGame: LibraryGame.ID?

    init(drive: Drive, model: AppModel) {
        self.drive = drive
        self.model = model
    }

    var games: [LibraryGame] { scan?.games ?? [] }

    func game(_ id: LibraryGame.ID?) -> LibraryGame? {
        games.first { $0.id == id }
    }

    /// Reads the drive again.
    func refresh() async {
        isLoading = true
        defer { isLoading = false }
        do {
            scan = try await model.drawer.scan(drive: drive.url)
            loadError = nil
            for game in games { model.covers.request(game.id6) }
        } catch let error as DrawerError {
            loadError = error
        } catch {
            loadError = DrawerError(kind: .other, message: error.localizedDescription)
        }
    }

    /// Whether a game needs a look: made for another region, or unreadable.
    func needsAttention(_ game: LibraryGame) -> Bool {
        game.error != nil || isOtherRegion(game)
    }

    func isOtherRegion(_ game: LibraryGame) -> Bool {
        guard game.platform == .wii, let console = model.console else { return false }
        return !console.plays(game.region)
    }

    func count(_ filter: Filter) -> Int {
        games.filter { matches($0, filter) }.count
    }

    /// The games for the current filter and search.
    var shownGames: [LibraryGame] {
        let query = search.trimmingCharacters(in: .whitespaces)
        return games.filter { game in
            guard matches(game, filter) else { return false }
            guard !query.isEmpty else { return true }
            return game.displayTitle.localizedStandardContains(query)
                || (game.id6?.localizedStandardContains(query) ?? false)
                || (game.title?.localizedStandardContains(query) ?? false)
        }
    }

    private func matches(_ game: LibraryGame, _ filter: Filter) -> Bool {
        switch filter {
        case .all: true
        case .wii: game.platform == .wii
        case .gamecube: game.platform == .gamecube
        case .attention: needsAttention(game)
        }
    }

    // MARK: Changes

    /// Moves games to the Trash. They can be put back from there.
    func moveToTrash(_ games: [LibraryGame]) async {
        do {
            _ = try await model.drawer.remove(drive: drive.url, paths: games.map(\.path))
            if let open = openGame, games.contains(where: { $0.id == open }) { openGame = nil }
        } catch {
            model.show(error, title: L("The game could not be moved to the Trash"))
        }
        await refresh()
    }

    /// Renames a game's folder and files; `nil` takes the title from the disc.
    func rename(_ game: LibraryGame, to title: String?) async -> Bool {
        do {
            let result = try await model.drawer.rename(drive: drive.url, path: game.path, title: title)
            await refresh()
            if result.renamed {
                // The path changed; open the game again by its new place.
                openGame = games.first { $0.id6 == game.id6 && $0.discNumber == game.discNumber }?.id
            }
            if !result.leftBehind.isEmpty {
                model.alert = AlertMessage(
                    title: L("Some files stayed where they were"),
                    message: result.leftBehind.joined(separator: "\n")
                )
            }
            return true
        } catch {
            model.show(error, title: L("The game could not be renamed"))
            return false
        }
    }

    func revealInFinder(_ game: LibraryGame? = nil) {
        if let game {
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: game.path)])
        } else {
            NSWorkspace.shared.activateFileViewerSelecting([drive.url])
        }
    }

    /// Saves the list of games as a CSV or HTML file the user picks.
    func exportList() async {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = L("Games on \(drive.name)") + ".html"
        panel.allowedContentTypes = [.html, .commaSeparatedText]
        panel.isExtensionHidden = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let format: Drawer.ExportFormat = url.pathExtension.lowercased() == "csv" ? .csv : .html
        do {
            let text = try await model.drawer.export(drive: drive.url, format: format)
            try text.write(to: url, atomically: true, encoding: .utf8)
        } catch {
            model.show(error, title: L("The list could not be saved"))
        }
    }
}
