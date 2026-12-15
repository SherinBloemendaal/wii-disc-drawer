import AppKit
import DrawerKit
import Observation
import UniformTypeIdentifiers

/// What the sidebar can show.
enum SidebarItem: Hashable {
    case drive(URL)
    case sourceFolder
    case homebrew
    case convert
}

/// A message for the user after something failed.
struct AlertMessage: Identifiable {
    let id = UUID()
    var title: String
    var message: String
}

/// The state of the whole app: drives, settings, what is selected and what is running.
@Observable
final class AppModel {
    let drawer = Drawer()
    let preferences = Preferences()
    @ObservationIgnored private(set) lazy var drives = DriveMonitor { [preferences] in preferences.chosenFolders }
    @ObservationIgnored private(set) lazy var sourceFolder = SourceFolder(model: self)
    @ObservationIgnored private(set) lazy var covers = CoverStore(drawer: drawer) { [preferences] in preferences.fetchCovers }

    var selection: SidebarItem? {
        didSet { if case let .drive(url) = selection { lastDriveURL = url } }
    }
    /// The drive the user looked at last, for screens that are not about one drive.
    private(set) var lastDriveURL: URL?
    /// The console region, from the settings file shared with the command line tool.
    private(set) var console: Region?
    /// The GameTDB title language (upper case), from the same file.
    private(set) var titleLanguage: String?
    var showsWelcome = false
    var alert: AlertMessage?
    /// The games being added, shown as a sheet.
    var addSession: AddSession?
    /// Files the convert screen should start with.
    var convertSources: [URL] = []

    @ObservationIgnored private var libraries: [URL: DriveLibrary] = [:]
    @ObservationIgnored private var started = false

    /// Reads the shared settings and picks the first drive. Runs once.
    func start() async {
        guard !started else { return }
        started = true
        do {
            let settings = try await drawer.loadSettings()
            console = settings.console
            titleLanguage = settings.language
        } catch {
            show(error, title: L("The settings could not be read"))
        }
        if console == nil && !preferences.hasMetUser { showsWelcome = true }
        if selection == nil { selection = drives.drives.first.map { .drive($0.url) } }
    }

    // MARK: Drives

    var selectedDrive: Drive? {
        guard case let .drive(url) = selection else { return nil }
        return drives.drives.first { $0.url == url }
    }

    func library(for drive: Drive) -> DriveLibrary {
        if let library = libraries[drive.url] { return library }
        let library = DriveLibrary(drive: drive, model: self)
        libraries[drive.url] = library
        return library
    }

    /// Lets the user pick a folder to use as a drive.
    func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = L("Use as Drive")
        panel.message = L("Choose the drive or folder with your Wii games.")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        if !drives.drives.contains(where: { $0.url.path == url.path }) {
            preferences.chosenFolders.append(url.path)
            drives.refresh()
        }
        selection = .drive(drives.drives.first { $0.url.path == url.path }?.url ?? url)
    }

    /// Takes a picked folder off the list. Nothing on it is touched.
    func forget(_ drive: Drive) {
        preferences.chosenFolders.removeAll { $0 == drive.url.path }
        drives.refresh()
        if selection == .drive(drive.url) { selection = drives.drives.first.map { .drive($0.url) } }
    }

    func eject(_ drive: Drive) {
        do {
            try NSWorkspace.shared.unmountAndEjectDevice(at: drive.url)
        } catch {
            alert = AlertMessage(title: L("\(drive.name) could not be ejected"), message: error.localizedDescription)
        }
    }

    // MARK: Adding games

    /// Opens the sheet that checks and adds these disc images.
    func addGames(_ urls: [URL], to drive: Drive) {
        let images = urls.filter(\.isFileURL)
        guard !images.isEmpty else { return }
        if let session = addSession, session.drive == drive, !session.isRunning {
            session.append(images)
            return
        }
        guard addSession == nil else { return }
        addSession = AddSession(drive: drive, sources: images, model: self)
    }

    /// Asks for disc images to add to the drive.
    func chooseGames(for drive: Drive) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = true
        panel.prompt = L("Add")
        panel.message = L("Choose Wii or GameCube disc images to add to \(drive.name).")
        guard panel.runModal() == .OK else { return }
        addGames(panel.urls, to: drive)
    }

    // MARK: Settings

    func setConsole(_ region: Region?) async {
        do {
            let saved = try await drawer.saveSettings(console: region, language: titleLanguage)
            console = saved.console
        } catch {
            show(error, title: L("The region could not be saved"))
        }
    }

    func setTitleLanguage(_ code: String?) async {
        do {
            let saved = try await drawer.saveSettings(console: console, language: code)
            titleLanguage = saved.language
            for library in libraries.values { await library.refresh() }
        } catch {
            show(error, title: L("The language could not be saved"))
        }
    }

    // MARK: Errors

    func show(_ error: any Error, title: String) {
        if let error = error as? DrawerError {
            if error.kind == .cancelled { return }
            alert = AlertMessage(title: title, message: error.localizedMessage)
        } else {
            alert = AlertMessage(title: title, message: error.localizedDescription)
        }
    }
}
