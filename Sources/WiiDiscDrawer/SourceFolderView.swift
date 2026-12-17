import DrawerKit
import SwiftUI

/// The source folder held against a drive: what is not on the drive yet, what is, and what is
/// only on the drive.
struct SourceFolderView: View {
    @Environment(AppModel.self) private var model
    @Bindable var source: SourceFolder
    @State private var showsOnDrive = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var drive: Drive? {
        let drives = model.drives.drives
        return drives.first { $0.url == source.chosenDrive }
            ?? drives.first { $0.url == model.lastDriveURL }
            ?? drives.first
    }

    var body: some View {
        NavigationStack {
            content
                .navigationTitle(L("Source folder"))
                .toolbar { toolbar }
        }
        .task(id: TaskKey(folder: source.folder, drive: drive?.url)) {
            // Each time the screen opens, and as soon as a drive is connected or ejected: games may
            // have been added or removed elsewhere.
            refresh()
        }
        .onChange(of: model.addSession == nil) { _, closed in
            // Games were added: what is on the drive changed.
            if closed, let drive, source.folder != nil { source.compare(against: drive) }
        }
    }

    /// Holds the folder against the drive, or lists it on its own while no drive is connected.
    private func refresh() {
        guard source.folder != nil else { return }
        if let drive { source.compare(against: drive) } else { source.list() }
    }

    private struct TaskKey: Hashable {
        var folder: URL?
        var drive: URL?
    }

    // MARK: Toolbar

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            HelpTip(text: L("A folder on your Mac with your own disc images. The app looks three folders deep, reads ISO, WBFS, CISO, RVZ, WIA and GCZ, and holds every game against the drive by its ID, disc number and revision, in any format. Nothing in the folder is changed."), inToolbar: true)
        }
        if source.folder != nil {
            if model.drives.drives.count > 1 {
                ToolbarItem {
                    Picker(L("Compare with"), selection: Binding(get: { drive?.url }, set: { source.chosenDrive = $0 })) {
                        ForEach(model.drives.drives) { drive in
                            Text(drive.name).tag(Optional(drive.url))
                        }
                    }
                    .help(L("The drive the folder is held against"))
                }
            }
            ToolbarItem {
                Button(L("Show in Finder"), systemImage: "folder") {
                    if let folder = source.folder { source.reveal(folder.path) }
                }
                .help(source.folder?.path ?? "")
            }
            ToolbarItem {
                Button(L("Other folder…"), systemImage: "folder.badge.gearshape") { source.choose() }
            }
            ToolbarItem {
                Button(L("Scan again"), systemImage: "arrow.clockwise") {
                    refresh()
                }
                .disabled(source.isScanning)
            }
        }
    }

    // MARK: Content

    @ViewBuilder private var content: some View {
        if source.folder == nil {
            ContentUnavailableView {
                Label(L("Choose the folder with your games"), systemImage: "folder")
            } actions: {
                Button(L("Choose a folder…")) { source.choose() }
                    .buttonStyle(.glassProminent)
            }
        } else if drive == nil {
            folderOnly
        } else if case let .failed(error) = source.phase, source.comparison == nil {
            ContentUnavailableView {
                Label(L("The folder could not be compared"), systemImage: "exclamationmark.triangle")
            } description: {
                Text(error.localizedMessage)
            } actions: {
                Button(L("Try again")) { if let drive { source.compare(against: drive) } }
                Button(L("Other folder…")) { source.choose() }
            }
        } else if source.comparison == nil, source.phase == .stopped {
            ContentUnavailableView {
                Label(L("The scan was stopped"), systemImage: "stop.circle")
            } actions: {
                Button(L("Scan again")) { if let drive { source.compare(against: drive) } }
            }
        } else if source.comparison == nil {
            scanning
                .frame(maxWidth: 520)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 24) {
                        if source.isScanning { scanning }
                        if case let .failed(error) = source.phase {
                            NoticeBox(style: .failure) {
                                Text(L("The folder could not be compared")).fontWeight(.semibold)
                                Text(error.localizedMessage).foregroundStyle(.secondary)
                                Button(L("Try again")) { if let drive { source.compare(against: drive) } }
                            }
                        }
                        filterBar
                        lists
                    }
                    .padding(Theme.contentPadding)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                if !source.missing.isEmpty, let drive { addBar(drive) }
            }
        }
    }

    /// The games in the folder while no drive is connected: nothing to compare yet.
    @ViewBuilder private var folderOnly: some View {
        if case let .failed(error) = source.phase, source.listed == nil {
            ContentUnavailableView {
                Label(L("The folder could not be read"), systemImage: "exclamationmark.triangle")
            } description: {
                Text(error.localizedMessage)
            } actions: {
                Button(L("Try again")) { source.list() }
                Button(L("Other folder…")) { source.choose() }
            }
        } else if let games = source.listed {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if source.isScanning { scanning }
                    NoticeBox(style: .accent, systemImage: "externaldrive.badge.plus") {
                        Text(L("Connect the USB drive or SD card of your Wii to see which games are not on it yet."))
                    }
                    if games.isEmpty {
                        ContentUnavailableView {
                            Label(L("No disc images in this folder"), systemImage: "opticaldisc")
                        } actions: {
                            Button(L("Other folder…")) { source.choose() }
                        }
                    } else {
                        group(L("In the folder"), count: games.count, help: nil) {
                            ForEach(games) { game in
                                row(game, pickable: false) { folderChip(game) }
                            }
                        }
                    }
                }
                .padding(Theme.contentPadding)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        } else if source.phase == .stopped {
            ContentUnavailableView {
                Label(L("The scan was stopped"), systemImage: "stop.circle")
            } actions: {
                Button(L("Scan again")) { source.list() }
            }
        } else {
            scanning
                .frame(maxWidth: 520)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder private func folderChip(_ game: LibraryGame) -> some View {
        if game.error != nil {
            Chip(text: L("Cannot be read"), style: .failure)
        } else if source.isOtherRegion(game), let region = game.region {
            Chip(text: L("\(region.label), other region"), systemImage: "exclamationmark.triangle.fill", style: .attention)
        }
    }

    private var scanning: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(L("Scanning the source folder")).font(.headline)
                Spacer()
                if case let .scanning(done, total) = source.phase, total > 0 {
                    Text(L("\(Format.number(Int(done))) of \(Format.number(Int(total))) games"))
                        .monospacedDigit()
                        .foregroundStyle(.secondary)
                }
                Button(L("Stop")) { source.stop() }
            }
            if case let .scanning(done, total) = source.phase, total > 0 {
                ProgressView(value: Double(done), total: Double(total))
            } else {
                ProgressView().progressViewStyle(.linear)
            }
        }
        .padding(16)
        .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
    }

    private var filterBar: some View {
        Picker(L("Show"), selection: $source.filter) {
            Text(L("All \(Format.number(source.count(.all)))")).tag(SourceFolder.Filter.all)
            Text(L("Not on drive \(Format.number(source.count(.missing)))")).tag(SourceFolder.Filter.missing)
            if source.count(.otherCopy) > 0 {
                Text(L("Other copy \(Format.number(source.count(.otherCopy)))")).tag(SourceFolder.Filter.otherCopy)
            }
            Text(L("Only on drive \(Format.number(source.count(.driveOnly)))")).tag(SourceFolder.Filter.driveOnly)
            Text(L("On drive \(Format.number(source.count(.onDrive)))")).tag(SourceFolder.Filter.onDrive)
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .fixedSize()
    }

    @ViewBuilder private var lists: some View {
        if source.count(.all) == 0 {
            ContentUnavailableView {
                Label(L("No disc images in this folder"), systemImage: "opticaldisc")
            } actions: {
                Button(L("Other folder…")) { source.choose() }
            }
        }
        if source.shows(.missing), !source.missing.isEmpty {
            group(L("Not on the drive"), count: source.missing.count, help: nil) {
                ForEach(source.missing) { item in
                    row(item.game, pickable: true) { missingChip(item) }
                }
            }
        }
        if source.shows(.otherCopy), !source.otherCopies.isEmpty {
            group(L("Another copy on the drive"), count: source.otherCopies.count,
                  help: L("The drive has this game, but another revision of the disc, or a copy that cannot be read. Nothing is overwritten. Open the game on the drive to compare.")) {
                ForEach(source.otherCopies) { item in
                    row(item.game, pickable: false) { Chip(text: L("Other copy"), systemImage: "exclamationmark.triangle.fill", style: .attention) }
                        .help(item.reason ?? "")
                }
            }
        }
        if source.shows(.driveOnly), !source.driveOnly.isEmpty {
            group(L("Only on the drive"), count: source.driveOnly.count,
                  help: L("These games are on the drive but not in the source folder. Handy to see what has no copy on your Mac yet.")) {
                ForEach(source.driveOnly) { game in
                    row(game, pickable: false) { Chip(text: L("Not in the folder"), style: .accent) }
                }
            }
        }
        if source.shows(.onDrive), !source.onDrive.isEmpty {
            if source.filter == .onDrive || showsOnDrive {
                group(L("Already on the drive"), count: source.onDrive.count, help: nil) {
                    ForEach(source.onDrive) { item in
                        row(item.game, pickable: false) { Chip(text: L("On the drive"), systemImage: "checkmark", style: .positive) }
                    }
                }
            } else {
                DisclosureGroup(isExpanded: $showsOnDrive.animation(reduceMotion ? nil : .smooth(duration: 0.2))) {
                    EmptyView()
                } label: {
                    Label(source.onDrive.count == 1 ? L("1 game is already on the drive") : L("\(Format.number(source.onDrive.count)) games are already on the drive"),
                          systemImage: "checkmark.circle.fill")
                        .foregroundStyle(Theme.positive)
                        .font(.headline)
                }
            }
        }
        if source.filter == .all, !source.skipped.isEmpty {
            group(L("Cannot be added"), count: source.skipped.count, help: nil) {
                ForEach(source.skipped) { item in
                    row(item.game, pickable: false) { Chip(text: item.game.error != nil ? L("Cannot be read") : L("Not added from here"), style: .failure) }
                        .help(item.reason ?? "")
                }
            }
        }
    }

    private func group<Rows: View>(_ title: String, count: Int, help: String?, @ViewBuilder rows: () -> Rows) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(title).font(.title3.weight(.semibold))
                Chip(text: Format.number(count))
                if let help { HelpTip(text: help) }
            }
            VStack(spacing: 0) {
                rows()
            }
            .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
            .overlay(RoundedRectangle(cornerRadius: Theme.cardRadius).strokeBorder(Theme.separator.opacity(0.6), lineWidth: 0.5))
        }
    }

    @ViewBuilder private func missingChip(_ item: SourceItem) -> some View {
        if source.isOtherRegion(item.game), let region = item.game.region {
            Chip(text: L("\(region.label), other region"), systemImage: "exclamationmark.triangle.fill", style: .attention)
        } else {
            Chip(text: L("Ready to add"), systemImage: "checkmark", style: .positive)
        }
    }

    private func row<Status: View>(_ game: LibraryGame, pickable: Bool, @ViewBuilder status: () -> Status) -> some View {
        HStack(spacing: 12) {
            if pickable {
                Toggle(L("Add \(game.displayTitle)"), isOn: Binding(
                    get: { source.picked.contains(game.path) },
                    set: { if $0 { source.picked.insert(game.path) } else { source.picked.remove(game.path) } }
                ))
                .toggleStyle(.checkbox)
                .labelsHidden()
            }
            CoverView(id: game.id6, title: game.displayTitle, platform: game.platform)
                .frame(width: 34)
            Text(game.displayTitle)
                .fontWeight(.semibold)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text(game.id6 ?? "")
                .font(.callout.monospaced())
                .foregroundStyle(.secondary)
                .frame(width: 70, alignment: .leading)
            Text(Format.imageFormat(game.format))
                .foregroundStyle(.secondary)
                .frame(width: 56, alignment: .leading)
            Text(Format.bytes(game.size))
                .monospacedDigit()
                .frame(width: 72, alignment: .trailing)
            status()
                .frame(width: 190, alignment: .leading)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .contextMenu {
            Button(L("Show in Finder")) { source.reveal(game.path) }
        }
        .overlay(alignment: .bottom) {
            Rectangle().fill(Theme.separator.opacity(0.5)).frame(height: 0.5).padding(.leading, 14)
        }
    }

    private func addBar(_ drive: Drive) -> some View {
        let count = source.pickedItems.count
        let free = source.comparison?.freeBytes
        return HStack(spacing: 14) {
            VStack(alignment: .leading, spacing: 2) {
                Text(count == 1 ? L("1 game picked, \(Format.bytes(source.pickedBytes))") : L("\(Format.number(count)) games picked, \(Format.bytes(source.pickedBytes))"))
                    .fontWeight(.semibold)
                    .monospacedDigit()
                if let free {
                    Text(L("\(Format.bytes(free)) free on \(drive.name)"))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            Button(L("Pick all ready to add")) { source.pickAllReady() }
                .disabled(source.ready.allSatisfy { source.picked.contains($0.id) })
            Button(L("Add to \(drive.name)"), systemImage: "plus") { source.addPicked(to: drive) }
                .buttonStyle(.glassProminent)
                .disabled(count == 0 || source.isScanning || model.addSession != nil)
        }
        .padding(.horizontal, Theme.contentPadding)
        .padding(.vertical, 12)
        .background(.bar)
    }
}
