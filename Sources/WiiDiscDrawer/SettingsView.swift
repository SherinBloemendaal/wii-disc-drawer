import DrawerKit
import SwiftUI

struct SettingsView: View {
    var body: some View {
        TabView {
            Tab(L("My Wii"), systemImage: "gamecontroller") { WiiSettings() }
            Tab(L("Games"), systemImage: "opticaldisc") { GameSettings() }
            Tab(L("Covers and Titles"), systemImage: "photo.on.rectangle") { CoverSettings() }
        }
        .frame(width: 520)
    }
}

private struct WiiSettings: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var preferences = model.preferences
        Form {
            Picker(selection: Binding(get: { model.console }, set: { region in Task { await model.setConsole(region) } })) {
                Text(L("Not set")).tag(Region?.none)
                ForEach(Region.allCases) { region in
                    Text("\(region.label) (\(Format.regionPlace(region)))").tag(Optional(region))
                }
            } label: {
                HStack(spacing: 4) {
                    Text(L("Region"))
                    HelpTip(text: L("The region of your Wii decides which games start without a patch. The command line tool uses the same setting."))
                }
            }
            Toggle(isOn: $preferences.warnOtherRegion) {
                Text(L("Warn about games of another region"))
                Text(L("Asks before such a game is added to the drive."))
            }
            Picker(selection: $preferences.loader) {
                ForEach(LoaderChoice.allCases) { loader in
                    Text(loader.name).tag(loader)
                }
            } label: {
                HStack(spacing: 4) {
                    Text(L("Loader"))
                    HelpTip(text: L("The app on your Wii that starts the games. Covers go on the drive where this loader looks for them."))
                }
            }
        }
        .formStyle(.grouped)
    }
}

private struct GameSettings: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var preferences = model.preferences
        Form {
            Toggle(isOn: $preferences.removeUpdatePartition) {
                Text(L("Leave out the update partition"))
                Text(L("The default when adding Wii games. Saves space; the Wii cannot get a system update from the copy."))
            }
            LabeledContent(L("Check after writing")) {
                Text(L("Always")).foregroundStyle(.secondary)
            }
            .help(L("Every game is read back after writing and compared with its source. A copy that does not match is not kept."))
        }
        .formStyle(.grouped)
    }
}

private struct CoverSettings: View {
    @Environment(AppModel.self) private var model
    @State private var status: GameTDBStatus?
    @State private var isUpdating = false

    /// GameTDB's languages, by the code it uses.
    private let languages: [(code: String, name: String)] = [
        ("EN", "English"), ("NL", "Nederlands"), ("DE", "Deutsch"), ("FR", "Français"), ("ES", "Español"),
        ("IT", "Italiano"), ("PT", "Português"), ("RU", "Русский"), ("JA", "日本語"), ("KO", "한국어"),
        ("ZHCN", "简体中文"), ("ZHTW", "繁體中文"),
    ]

    var body: some View {
        @Bindable var preferences = model.preferences
        Form {
            Section {
                Toggle(isOn: $preferences.fetchCovers) {
                    Text(L("Download covers from GameTDB"))
                    Text(L("Shows the box of each game in the library."))
                }
                .onChange(of: preferences.fetchCovers) { _, on in if on { model.covers.retryMissing() } }
                Toggle(isOn: $preferences.coversToDrive) {
                    Text(L("Also put covers on the drive"))
                    Text(L("After adding games, for the loader chosen under My Wii."))
                }
                .disabled(model.preferences.loader.coreLoader == nil)
            }
            Section {
                Picker(L("Titles in"), selection: Binding(get: { model.titleLanguage ?? "EN" }, set: { code in Task { await model.setTitleLanguage(code) } })) {
                    ForEach(languages, id: \.code) { language in
                        Text(language.name).tag(language.code)
                    }
                }
                LabeledContent {
                    HStack {
                        if isUpdating { ProgressView().controlSize(.small) }
                        Button(status?.downloadedAt == nil ? L("Download") : L("Update")) { update() }
                            .disabled(isUpdating)
                    }
                } label: {
                    HStack(spacing: 4) {
                        Text(L("GameTDB title list"))
                        HelpTip(text: L("A list of every Wii and GameCube game with its title in many languages, its publisher and its release date. About 2 MB."))
                    }
                    Text(statusText).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .formStyle(.grouped)
        .task { status = try? await model.drawer.gameTDBStatus() }
    }

    private var statusText: String {
        guard let at = status?.downloadedAt else { return L("Not on this Mac yet") }
        let date = Date(timeIntervalSince1970: TimeInterval(at))
        return L("Downloaded \(date.formatted(date: .abbreviated, time: .omitted))")
    }

    private func update() {
        isUpdating = true
        Task {
            defer { isUpdating = false }
            do {
                _ = try await model.drawer.updateGameTDB()
                status = try? await model.drawer.gameTDBStatus()
                // Titles and details come from the list, so read the drives again.
                await model.setTitleLanguage(model.titleLanguage)
            } catch {
                model.show(error, title: L("The title list could not be downloaded"))
            }
        }
    }
}
