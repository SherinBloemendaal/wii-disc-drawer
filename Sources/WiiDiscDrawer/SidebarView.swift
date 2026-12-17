import DrawerKit
import SwiftUI

struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.appearsActive) private var appearsActive
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selection) {
            Section {
                MyWiiCard()
                    .onTapGesture { openSettings() }
                    .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 8, trailing: 0))
                    .selectionDisabled()
            }

            Section(L("Drives")) {
                if model.drives.drives.isEmpty {
                    Text(L("No drive connected"))
                        .foregroundStyle(.secondary)
                        .selectionDisabled()
                }
                ForEach(model.drives.drives) { drive in
                    DriveRow(drive: drive, library: model.library(for: drive))
                        .tag(SidebarItem.drive(drive.url))
                }
            }

            Section(L("On your Mac")) {
                SourceFolderRow()
                    .tag(SidebarItem.sourceFolder)
            }

            Section(L("Manage")) {
                Label(L("Homebrew"), systemImage: "shippingbox")
                    .tag(SidebarItem.homebrew)
                Label(L("Convert"), systemImage: "arrow.triangle.2.circlepath")
                    .tag(SidebarItem.convert)
            }
        }
        .listStyle(.sidebar)
        .safeAreaInset(edge: .bottom) {
            // Looks like the rows above it: primary text and an icon in the sidebar's tint, both
            // dimmed like the rows while the window is in the background.
            Button { model.chooseFolder() } label: {
                Label {
                    Text(L("Choose a folder…"))
                        .foregroundStyle(appearsActive ? .primary : .secondary)
                } icon: {
                    Image(systemName: "folder.badge.plus")
                        .foregroundStyle(appearsActive ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
    }
}

/// The console the games are for, at the top of the sidebar. A click opens the settings.
private struct MyWiiCard: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "gamecontroller.fill")
                .font(.title3)
                .foregroundStyle(Theme.accent)
                .frame(width: 34, height: 34)
                .background(Theme.accentTint, in: .rect(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 1) {
                Text(L("My Wii"))
                    .font(.headline)
                Text(summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: Theme.cardRadius))
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
        .accessibilityHint(L("Opens the settings"))
        .help(L("Change the region and loader in Settings"))
    }

    private var summary: String {
        let region = model.console?.label ?? L("Region not set")
        return "\(region) · \(model.preferences.loader.name)"
    }
}

/// The source folder in the sidebar, with its name and how many games are not on the drive yet.
private struct SourceFolderRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 1) {
                Text(L("Source folder"))
                    .lineLimit(1)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        } icon: {
            Image(systemName: "folder")
        }
        .padding(.vertical, 2)
    }

    private var detail: String {
        let source = model.sourceFolder
        guard let folder = source.folder else { return L("Not chosen yet") }
        guard source.comparison != nil else { return folder.lastPathComponent }
        let missing = source.missing.count
        return missing == 1 ? L("\(folder.lastPathComponent) · 1 not on the drive") : L("\(folder.lastPathComponent) · \(Format.number(missing)) not on the drive")
    }
}

private struct DriveRow: View {
    @Environment(AppModel.self) private var model
    let drive: Drive
    let library: DriveLibrary
    @State private var isTargeted = false

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 1) {
                Text(drive.name)
                    .lineLimit(1)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        } icon: {
            Image(systemName: drive.isChosen ? "folder" : "externaldrive")
        }
        .padding(.vertical, 2)
        .task(id: drive.url) {
            if library.scan == nil { await library.refresh() }
        }
        .dropDestination(for: URL.self) { urls, _ in
            model.addGames(urls, to: drive)
            return true
        } isTargeted: { isTargeted = $0 }
        .listRowBackground(isTargeted ? Theme.accentTint : nil)
        .contextMenu {
            Button(L("Add Games…")) { model.chooseGames(for: drive) }
            Button(L("Show in Finder")) { library.revealInFinder() }
            Divider()
            if drive.isChosen {
                Button(L("Remove from List")) { model.forget(drive) }
            } else if drive.isEjectable {
                Button(L("Eject")) { model.eject(drive) }
            }
        }
    }

    private var detail: String {
        var parts: [String] = []
        if let format = drive.format { parts.append(format) }
        if let scan = library.scan {
            parts.append(scan.games.count == 1 ? L("1 game") : L("\(Format.number(scan.games.count)) games"))
        }
        return parts.isEmpty ? L("Folder") : parts.joined(separator: " · ")
    }
}
