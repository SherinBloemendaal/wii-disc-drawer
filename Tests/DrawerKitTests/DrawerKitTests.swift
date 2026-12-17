import Foundation
import Synchronization
import Testing
@testable import DrawerKit

/// A folder of its own per test, with its own settings file and cache, removed afterwards.
final class Sandbox: Sendable {
    let root: URL
    let drawer: Drawer

    init() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "drawerkit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        drawer = Drawer(settingsFile: root.appending(path: "config.toml"), cacheDirectory: root.appending(path: "cache"))
    }

    /// An empty drive as a loader expects it.
    func drive() throws -> URL {
        let drive = root.appending(path: "drive")
        try FileManager.default.createDirectory(at: drive.appending(path: "wbfs"), withIntermediateDirectories: true)
        return drive
    }

    deinit {
        try? FileManager.default.removeItem(at: root)
    }
}

@Suite struct BridgeTests {
    @Test func `the core answers with its version`() async throws {
        let version = try await Drawer().version()
        #expect(version.split(separator: ".").count == 3)
    }

    @Test func `an unknown method is an error, not a crash`() async throws {
        let error = await #expect(throws: DrawerError.self) {
            let _: Core.Empty = try await Core.call("no.such.method")
        }
        #expect(error?.kind == .badRequest)
    }

    @Test func `error answers keep the facts of a region mismatch`() throws {
        let text = #"{"error":{"kind":"region_mismatch","message":"m","id":"RMGE01","game_region":"ntsc-u","console_region":"pal"}}"#
        let error = #expect(throws: DrawerError.self) {
            _ = try Core.decode(text, as: Core.Empty.self)
        }
        #expect(error == DrawerError(kind: .regionMismatch, message: "m", gameID: "RMGE01", gameRegion: .ntscU, consoleRegion: .pal))
    }

    @Test func `an error kind the app does not know becomes other`() throws {
        let error = #expect(throws: DrawerError.self) {
            _ = try Core.decode(#"{"error":{"kind":"something_new","message":"m"}}"#, as: Core.Empty.self)
        }
        #expect(error?.kind == .other)
    }
}

@Suite struct SettingsTests {
    @Test func `settings are saved and read back`() async throws {
        let sandbox = try Sandbox()
        let empty = try await sandbox.drawer.loadSettings()
        #expect(empty.console == nil && empty.language == nil)

        try await sandbox.drawer.saveSettings(console: .ntscJ, language: "nl")
        let saved = try await sandbox.drawer.loadSettings()
        #expect(saved.console == .ntscJ)
        #expect(saved.language == "NL")

        try await sandbox.drawer.saveSettings(console: nil, language: nil)
        #expect(try await sandbox.drawer.loadSettings().language == nil)
    }

    @Test func `a language code that is none is refused`() async throws {
        let sandbox = try Sandbox()
        let error = await #expect(throws: DrawerError.self) {
            try await sandbox.drawer.saveSettings(console: .pal, language: "dutch")
        }
        #expect(error?.message.contains("no language code") == true)
    }
}

@Suite struct DriveTests {
    @Test func `an empty drive has no games and reports its space`() async throws {
        let sandbox = try Sandbox()
        let scan = try await sandbox.drawer.scan(drive: try sandbox.drive())
        #expect(scan.games.isEmpty)
        #expect(scan.gamesBytes == 0)
        #expect((scan.freeBytes ?? 0) > 0)
        #expect(!scan.hasGametdb)
    }

    @Test func `a missing drive is not found`() async throws {
        let sandbox = try Sandbox()
        let error = await #expect(throws: DrawerError.self) {
            _ = try await sandbox.drawer.scan(drive: sandbox.root.appending(path: "gone"))
        }
        #expect(error?.kind == .notFound)
    }

    @Test func `a file that is no disc is reported before anything is written`() async throws {
        let sandbox = try Sandbox()
        let drive = try sandbox.drive()
        let file = sandbox.root.appending(path: "notes.iso")
        try Data("not a disc".utf8).write(to: file)

        let check = try await sandbox.drawer.checkAdd(AddOptions(source: file, drive: drive, console: .pal))
        #expect(check.info == nil)
        #expect(check.problem?.kind == .notADisc)
        let contents = try FileManager.default.contentsOfDirectory(atPath: drive.appending(path: "wbfs").path)
        #expect(contents.isEmpty)
    }

    @Test func `the export of an empty drive is a CSV header`() async throws {
        let sandbox = try Sandbox()
        let csv = try await sandbox.drawer.export(drive: try sandbox.drive(), format: .csv)
        #expect(csv.lowercased().contains("id"))
    }

    @Test func `tidying an empty drive plans nothing`() async throws {
        let sandbox = try Sandbox()
        let tidy = try await sandbox.drawer.tidy(drive: try sandbox.drive(), apply: false)
        #expect(tidy.plan.fixes.isEmpty)
        #expect(tidy.results.isEmpty)
    }

    @Test func `a drive without apps has no homebrew`() async throws {
        let sandbox = try Sandbox()
        #expect(try await sandbox.drawer.installedApps(drive: try sandbox.drive()).isEmpty)
    }

    @Test func `cheats read from the drive only are none when it has no file`() async throws {
        let sandbox = try Sandbox()
        let cheats = try await sandbox.drawer.cheats(drive: try sandbox.drive(), id: "RMGE01", localOnly: true)
        #expect(cheats.source == "none")
        #expect(cheats.codes.isEmpty)
        #expect(cheats.txtPath.hasSuffix("txtcodes/RMGE01.txt"))
    }
}

@Suite struct ProgressTests {
    @Test func `the first and the last report always reach the handler`() {
        let heard = Heard()
        let reporter = ProgressReporter { done, total in heard.add(done, total) }
        #expect(reporter.report(0, 100))
        #expect(reporter.report(1, 100))
        #expect(reporter.report(100, 100))
        #expect(heard.values == [0, 100])
    }

    @Test func `a cancelled reporter tells the core to stop`() {
        let reporter = ProgressReporter(handler: nil)
        #expect(reporter.report(1, 10))
        reporter.cancel()
        #expect(!reporter.report(2, 10))
    }
}

/// Collects what a progress handler heard, from any thread.
final class Heard: Sendable {
    private let storage = Mutex<[UInt64]>([])
    var values: [UInt64] { storage.withLock { $0 } }
    func add(_ done: UInt64, _ total: UInt64) { storage.withLock { $0.append(done) } }
}

/// The real Wii image named by DRAWER_TEST_WII_IMAGE, read only. The drive it is checked
/// against is an empty folder: nothing is written.
@Suite(.enabled(if: ProcessInfo.processInfo.environment["DRAWER_TEST_WII_IMAGE"] != nil))
struct RealImageTests {
    var image: URL {
        URL(fileURLWithPath: ProcessInfo.processInfo.environment["DRAWER_TEST_WII_IMAGE"] ?? "")
    }

    @Test func `a real Wii image is read and checked for region`() async throws {
        let sandbox = try Sandbox()
        let inspected = try await sandbox.drawer.inspect(image)
        #expect(inspected.info.platform == .wii)
        let region = try #require(inspected.info.region)

        let other = Region.allCases.first { $0 != region }
        let check = try await sandbox.drawer.checkAdd(AddOptions(source: image, drive: try sandbox.drive(), console: other))
        #expect(check.otherRegion)
        #expect(check.problem?.kind == .regionMismatch)
        #expect(check.problem?.gameRegion == region)

        let allowed = try await sandbox.drawer.checkAdd(
            AddOptions(source: image, drive: try sandbox.drive(), console: other, allowOtherRegion: true)
        )
        #expect(allowed.problem == nil)
    }
}

@Suite struct SourceFolderTests {
    @Test func `an empty source folder has nothing to add and nothing only on the drive`() async throws {
        let sandbox = try Sandbox()
        let drive = try sandbox.drive()
        let folder = sandbox.root.appending(path: "Spellen")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let comparison = try await sandbox.drawer.compareSource(folder, drive: drive)
        #expect(comparison.items.isEmpty)
        #expect(comparison.driveOnly.isEmpty)
        #expect(comparison.freeBytes != nil)
    }

    @Test func `an empty source folder lists no games without a drive`() async throws {
        let sandbox = try Sandbox()
        let folder = sandbox.root.appending(path: "Spellen")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let games = try await sandbox.drawer.listSource(folder)
        #expect(games.isEmpty)
    }

    @Test func `a missing source folder cannot be listed`() async throws {
        let sandbox = try Sandbox()
        let error = await #expect(throws: DrawerError.self) {
            _ = try await sandbox.drawer.listSource(sandbox.root.appending(path: "Weg"))
        }
        #expect(error?.kind == .notFound)
    }

    @Test func `the drive itself is no source folder`() async throws {
        let sandbox = try Sandbox()
        let drive = try sandbox.drive()
        let error = await #expect(throws: DrawerError.self) {
            _ = try await sandbox.drawer.compareSource(drive, drive: drive)
        }
        #expect(error?.kind == .sameDrive)
    }
}
