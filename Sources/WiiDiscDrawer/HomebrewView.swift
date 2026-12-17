import AppKit
import DrawerKit
import SwiftUI

struct HomebrewView: View {
    enum Section: String, CaseIterable, Identifiable {
        case drive, shop, send
        var id: String { rawValue }
    }

    @Environment(AppModel.self) private var model
    @State private var section: Section = .drive
    @State private var driveURL: URL?

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Picker(L("Show"), selection: $section) {
                    Text(L("On the drive")).tag(Section.drive)
                    Text("Open Shop Channel").tag(Section.shop)
                    Text(L("Send to Wii")).tag(Section.send)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                Spacer()
                if section != .send, model.drives.drives.count > 1 {
                    Picker(L("Drive"), selection: $driveURL) {
                        ForEach(model.drives.drives) { drive in
                            Text(drive.name).tag(Optional(drive.url))
                        }
                    }
                    .fixedSize()
                }
            }
            .padding(.horizontal, Theme.contentPadding)
            .padding(.vertical, 12)

            switch section {
            case .drive:
                if let drive { InstalledAppsView(drive: drive).id(drive.url) } else { needsDrive }
            case .shop:
                ShopView(drive: drive)
            case .send:
                SendToWiiView()
            }
        }
        // The section picker stays at the top, also when the part below is an empty state.
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .navigationTitle(L("Homebrew"))
        .onAppear { driveURL = driveURL ?? model.selectedDrive?.url ?? model.drives.drives.first?.url }
    }

    private var drive: Drive? {
        model.drives.drives.first { $0.url == driveURL } ?? model.drives.drives.first
    }

    private var needsDrive: some View {
        ContentUnavailableView(L("No drive connected"), systemImage: "externaldrive", description: Text(L("Plug in the drive or SD card of your Wii to see its apps.")))
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The apps in `apps/` on the drive, with updates from the Open Shop Channel.
private struct InstalledAppsView: View {
    @Environment(AppModel.self) private var model
    let drive: Drive
    @State private var apps: [InstalledApp]?
    @State private var busy: Set<String> = []
    @State private var removing: InstalledApp?

    var body: some View {
        Group {
            if let apps {
                if apps.isEmpty {
                    ContentUnavailableView(L("No apps on \(drive.name)"), systemImage: "shippingbox", description: Text(L("Install apps from the Open Shop Channel.")))
                } else {
                    List(apps) { app in
                        HStack(spacing: 12) {
                            AppIcon(url: URL(fileURLWithPath: app.path).appending(path: "icon.png"))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(app.meta.name ?? app.folder).fontWeight(.medium)
                                Text([app.meta.version, app.meta.coder].compactMap(\.self).joined(separator: " · "))
                                    .font(.caption).foregroundStyle(.secondary)
                                if let short = app.meta.shortDescription {
                                    Text(short).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                }
                            }
                            Spacer()
                            status(app)
                            Button(L("Remove"), systemImage: "trash") { removing = app }
                                .labelStyle(.iconOnly)
                                .buttonStyle(.borderless)
                                .disabled(busy.contains(app.folder))
                        }
                        .padding(.vertical, 4)
                    }
                }
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task {
            // The catalog tells which apps have an update; without internet the list still shows.
            _ = try? await model.drawer.shopCatalog()
            await reload()
        }
        .confirmationDialog(L("Remove \(removing?.meta.name ?? removing?.folder ?? "")?"), isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { app in
            Button(L("Remove"), role: .destructive) { remove(app) }
        } message: { app in
            Text(L("This deletes apps/\(app.folder) from the drive. It does not go to the Trash."))
        }
    }

    @ViewBuilder private func status(_ app: InstalledApp) -> some View {
        if busy.contains(app.folder) {
            ProgressView().controlSize(.small)
        } else if let update = app.update, let slug = app.slug {
            Chip(text: L("Update \(update)"), style: .accent)
            Button(L("Update")) { install(slug: slug, folder: app.folder) }
        } else if app.slug != nil {
            Chip(text: L("Up to date"), style: .positive)
        } else {
            Chip(text: L("Not in the catalog"))
        }
    }

    private func reload() async {
        do {
            apps = try await model.drawer.installedApps(drive: drive.url)
        } catch {
            apps = []
            model.show(error, title: L("The apps could not be read"))
        }
    }

    private func install(slug: String, folder: String) {
        busy.insert(folder)
        Task {
            defer { busy.remove(folder) }
            do {
                _ = try await model.drawer.install(app: slug, drive: drive.url, update: true)
            } catch {
                model.show(error, title: L("The app could not be updated"))
            }
            await reload()
        }
    }

    private func remove(_ app: InstalledApp) {
        busy.insert(app.folder)
        Task {
            defer { busy.remove(app.folder) }
            do {
                try await model.drawer.removeApp(folder: app.folder, drive: drive.url)
            } catch {
                model.show(error, title: L("The app could not be removed"))
            }
            await reload()
        }
    }
}

/// The Open Shop Channel's apps, to install on the drive.
private struct ShopView: View {
    @Environment(AppModel.self) private var model
    let drive: Drive?
    @State private var catalog: [ShopApp]?
    @State private var error: DrawerError?
    @State private var search = ""
    @State private var installed: Set<String> = []
    @State private var busy: Set<String> = []

    var body: some View {
        Group {
            if let catalog {
                List(filtered(catalog)) { app in
                    HStack(spacing: 12) {
                        AppIcon(url: app.assets.icon.flatMap { URL(string: $0.url) })
                        VStack(alignment: .leading, spacing: 2) {
                            Text(app.name).fontWeight(.medium)
                            Text("\(app.version) · \(app.author)").font(.caption).foregroundStyle(.secondary)
                            Text(app.description.short).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                        }
                        Spacer()
                        if busy.contains(app.slug) {
                            ProgressView().controlSize(.small)
                        } else if installed.contains(app.slug) {
                            Chip(text: L("On the drive"), style: .positive)
                        } else {
                            Button(L("Install")) { install(app) }
                                .disabled(drive == nil)
                        }
                    }
                    .padding(.vertical, 4)
                }
                .searchable(text: $search, placement: .toolbar, prompt: L("Search apps"))
            } else if let error {
                ContentUnavailableView {
                    Label(L("The Open Shop Channel could not be reached"), systemImage: "wifi.exclamationmark")
                } description: {
                    Text(error.localizedMessage)
                } actions: {
                    Button(L("Try again")) { Task { await load(refresh: true) } }
                }
            } else {
                ProgressView(L("Getting the catalog…")).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: drive?.url) { await load(refresh: false) }
    }

    private func filtered(_ apps: [ShopApp]) -> [ShopApp] {
        let query = search.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else { return apps }
        return apps.filter { $0.name.localizedStandardContains(query) || $0.description.short.localizedStandardContains(query) }
    }

    private func load(refresh: Bool) async {
        error = nil
        do {
            catalog = try await model.drawer.shopCatalog(refresh: refresh).apps.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
            if let drive {
                let apps = try await model.drawer.installedApps(drive: drive.url)
                installed = Set(apps.compactMap(\.slug))
            }
        } catch let error as DrawerError {
            self.error = error
        } catch {
            self.error = DrawerError(kind: .other, message: error.localizedDescription)
        }
    }

    private func install(_ app: ShopApp) {
        guard let drive else { return }
        busy.insert(app.slug)
        Task {
            defer { busy.remove(app.slug) }
            do {
                _ = try await model.drawer.install(app: app.slug, drive: drive.url, update: false)
                installed.insert(app.slug)
            } catch {
                model.show(error, title: L("\(app.name) could not be installed"))
            }
        }
    }
}

/// Sends a homebrew program to the Homebrew Channel over the network (Wiiload).
private struct SendToWiiView: View {
    @Environment(AppModel.self) private var model
    @State private var file: URL?
    @State private var progress: Double?
    @State private var work: Task<Void, Never>?
    @State private var result: WiiloadResult?
    @State private var error: DrawerError?

    var body: some View {
        @Bindable var preferences = model.preferences
        Form {
            Section {
                LabeledContent {
                    TextField(L("Address of the Wii"), text: $preferences.wiiAddress, prompt: Text("192.168.1.20"))
                        .labelsHidden()
                        .frame(width: 220)
                } label: {
                    HStack(spacing: 4) {
                        Text(L("Address of the Wii"))
                        HelpTip(text: L("Open the Homebrew Channel on the Wii. Its address shows at the bottom right of the screen when the Wii is on the network."))
                    }
                }
                LabeledContent(L("Program")) {
                    HStack {
                        Text(file?.lastPathComponent ?? L("None chosen"))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Button(L("Choose…")) { choose() }
                    }
                }
            }
            Section {
                HStack {
                    if let progress {
                        ProgressView(value: progress)
                        Button(L("Stop")) { work?.cancel() }
                    } else {
                        Spacer()
                        Button(L("Send")) { send() }
                            .buttonStyle(.glassProminent)
                            .disabled(file == nil || model.preferences.wiiAddress.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }
                if let result {
                    Label(L("Sent to \(result.address). The Wii starts it now."), systemImage: "checkmark.circle.fill")
                        .foregroundStyle(Theme.positive)
                }
                if let error {
                    Label(error.localizedMessage, systemImage: "xmark.octagon.fill")
                        .foregroundStyle(Theme.failure)
                }
            }
        }
        .formStyle(.grouped)
        .frame(maxWidth: 640)
        .frame(maxWidth: .infinity)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.allowedContentTypes = [.zip, .data]
        panel.prompt = L("Choose")
        panel.message = L("Choose a .dol, .elf or .zip of a homebrew app.")
        guard panel.runModal() == .OK else { return }
        file = panel.url
    }

    private func send() {
        guard let file else { return }
        let host = model.preferences.wiiAddress.trimmingCharacters(in: .whitespaces)
        result = nil
        error = nil
        progress = 0
        work = Task {
            defer {
                progress = nil
                work = nil
            }
            do {
                result = try await model.drawer.send(file, to: host) { done, total in
                    let fraction = total == 0 ? 0 : Double(done) / Double(total)
                    Task { @MainActor in if progress != nil { progress = fraction } }
                }
            } catch let error as DrawerError where error.kind == .cancelled {
                return
            } catch let error as DrawerError {
                self.error = error
            } catch {
                self.error = DrawerError(kind: .other, message: error.localizedDescription)
            }
        }
    }
}

/// The icon of a homebrew app, from the drive or the shop, or a box while there is none.
private struct AppIcon: View {
    let url: URL?

    var body: some View {
        AsyncImage(url: url) { image in
            image.resizable().aspectRatio(contentMode: .fit)
        } placeholder: {
            Image(systemName: "shippingbox.fill")
                .font(.title2)
                .foregroundStyle(Theme.homebrew)
        }
        .frame(width: 64, height: 24)
        .frame(width: 64, height: 40)
        .background(Color(nsColor: .quaternarySystemFill), in: .rect(cornerRadius: 6))
        .accessibilityHidden(true)
    }
}
