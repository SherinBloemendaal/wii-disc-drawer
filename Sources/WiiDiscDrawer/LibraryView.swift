import DrawerKit
import SwiftUI

struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @Bindable var library: DriveLibrary
    @State private var isTargeted = false
    @State private var showsTidy = false
    @State private var trashCandidate: LibraryGame?
    @State private var coverTask: Task<Void, Never>?
    @State private var coverProgress: Double?

    private let columns = [GridItem(.adaptive(minimum: 148, maximum: 190), spacing: 20, alignment: .top)]

    var body: some View {
        NavigationStack {
            content
                .navigationTitle(library.drive.name)
                .navigationSubtitle(subtitle)
                .searchable(text: $library.search, placement: .toolbar, prompt: L("Search games"))
                .toolbar { toolbar }
                .navigationDestination(item: $library.openGame) { id in
                    if let game = library.game(id) {
                        GameDetailView(library: library, game: game)
                    }
                }
        }
        .dropDestination(for: URL.self) { urls, _ in
            model.addGames(urls, to: library.drive)
            return true
        } isTargeted: { isTargeted = $0 }
        .overlay {
            if isTargeted {
                RoundedRectangle(cornerRadius: 14)
                    .strokeBorder(Theme.accent, style: StrokeStyle(lineWidth: 3, dash: [10, 6]))
                    .background(Theme.accentTint.opacity(0.4), in: .rect(cornerRadius: 14))
                    .overlay {
                        Label(L("Drop to add to \(library.drive.name)"), systemImage: "plus.circle.fill")
                            .font(.title3.weight(.semibold))
                            .foregroundStyle(Theme.accent)
                    }
                    .padding(10)
                    .allowsHitTesting(false)
            }
        }
        .sheet(isPresented: $showsTidy) { TidySheet(library: library) }
        .confirmationDialog(
            L("Move \(trashCandidate?.displayTitle ?? "") to the Trash?"),
            isPresented: Binding(get: { trashCandidate != nil }, set: { if !$0 { trashCandidate = nil } }),
            presenting: trashCandidate
        ) { game in
            Button(L("Move to Trash"), role: .destructive) {
                Task { await library.moveToTrash([game]) }
            }
        } message: { _ in
            Text(L("You can put it back from the Trash until you empty it."))
        }
        .task(id: library.drive.url) {
            if library.scan == nil { await library.refresh() }
        }
    }

    private var subtitle: String {
        guard let scan = library.scan else { return "" }
        return scan.games.count == 1 ? L("1 game") : L("\(Format.number(scan.games.count)) games")
    }

    @ViewBuilder private var content: some View {
        if let error = library.loadError, library.scan == nil {
            ContentUnavailableView {
                Label(L("The drive could not be read"), systemImage: "exclamationmark.triangle")
            } description: {
                Text(error.localizedMessage)
            } actions: {
                Button(L("Try again")) { Task { await library.refresh() } }
            }
        } else if library.scan == nil {
            ProgressView(L("Reading the drive…"))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if library.games.isEmpty {
            ContentUnavailableView {
                Label(L("No games yet"), systemImage: "opticaldisc")
            } description: {
                Text(L("Drag Wii or GameCube disc images here. They are checked, converted for your loader and checked again after writing."))
            } actions: {
                Button(L("Add games…")) { model.chooseGames(for: library.drive) }
                    .buttonStyle(.glassProminent)
            }
        } else {
            VStack(spacing: 0) {
                filterBar
                ScrollView {
                    if library.shownGames.isEmpty {
                        ContentUnavailableView.search(text: library.search)
                            .padding(.top, 60)
                    } else {
                        LazyVGrid(columns: columns, spacing: 24) {
                            ForEach(library.shownGames) { game in
                                GameCard(game: game, otherRegion: library.isOtherRegion(game), unreadable: game.error != nil)
                                    .onTapGesture { library.openGame = game.id }
                                    .contextMenu { menu(for: game) }
                            }
                        }
                        .padding(Theme.contentPadding)
                    }
                }
                if let scan = library.scan {
                    StorageBar(scan: scan)
                        .padding(.horizontal, Theme.contentPadding)
                        .padding(.vertical, 12)
                        .background(.bar)
                }
            }
        }
    }

    private var filterBar: some View {
        HStack {
            Picker(L("Show"), selection: $library.filter) {
                Text(L("All \(Format.number(library.count(.all)))")).tag(DriveLibrary.Filter.all)
                Text(L("Wii \(Format.number(library.count(.wii)))")).tag(DriveLibrary.Filter.wii)
                Text(L("GameCube \(Format.number(library.count(.gamecube)))")).tag(DriveLibrary.Filter.gamecube)
                if library.count(.attention) > 0 {
                    Text(L("Needs a look \(Format.number(library.count(.attention)))")).tag(DriveLibrary.Filter.attention)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
            Spacer()
            if let coverProgress {
                ProgressView(value: coverProgress) {
                    Text(L("Putting covers on the drive"))
                }
                .progressViewStyle(.linear)
                .controlSize(.small)
                .frame(width: 200)
                Button(L("Stop"), systemImage: "xmark.circle.fill") { coverTask?.cancel() }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
            }
        }
        .padding(.horizontal, Theme.contentPadding)
        .padding(.top, 12)
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .primaryAction) {
            Button(L("Add games"), systemImage: "plus") { model.chooseGames(for: library.drive) }
                .help(L("Add disc images to this drive"))
        }
        ToolbarItem(placement: .primaryAction) {
            Menu(L("More"), systemImage: "ellipsis.circle") {
                Button(L("Reload"), systemImage: "arrow.clockwise") { Task { await library.refresh() } }
                Button(L("Tidy up…"), systemImage: "wand.and.stars") { showsTidy = true }
                if model.preferences.loader.coreLoader != nil {
                    Button(L("Put covers on drive"), systemImage: "photo.on.rectangle") { putCoversOnDrive() }
                        .disabled(coverTask != nil)
                }
                Button(L("Save list of games…"), systemImage: "square.and.arrow.down") { Task { await library.exportList() } }
                Divider()
                Button(L("Show in Finder"), systemImage: "folder") { library.revealInFinder() }
            }
        }
    }

    @ViewBuilder private func menu(for game: LibraryGame) -> some View {
        Button(L("Open")) { library.openGame = game.id }
        Button(L("Show in Finder")) { library.revealInFinder(game) }
        if game.format != "extracted" {
            Button(L("Convert…")) {
                model.convertSources = [URL(fileURLWithPath: game.path)]
                model.selection = .convert
            }
        }
        Divider()
        Button(L("Move to Trash…"), role: .destructive) { trashCandidate = game }
    }

    private func putCoversOnDrive() {
        guard let loader = model.preferences.loader.coreLoader else { return }
        coverProgress = 0
        coverTask = Task {
            defer {
                coverProgress = nil
                coverTask = nil
            }
            do {
                let result = try await model.drawer.coversToDrive(drive: library.drive.url, loaders: [loader]) { done, total in
                    let fraction = total == 0 ? 1 : Double(done) / Double(total)
                    Task { @MainActor in coverProgress = fraction }
                }
                if !result.failed.isEmpty {
                    model.alert = AlertMessage(title: L("Some covers could not be downloaded"), message: result.failed.prefix(10).joined(separator: "\n"))
                }
            } catch {
                model.show(error, title: L("The covers could not be put on the drive"))
            }
        }
    }
}

/// A game in the grid: cover, title and ID with size.
struct GameCard: View {
    let game: LibraryGame
    let otherRegion: Bool
    let unreadable: Bool
    @State private var isHovered = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            CoverView(id: game.id6, title: game.displayTitle, platform: game.platform)
                .overlay(alignment: .topTrailing) {
                    if unreadable {
                        Chip(text: L("Damaged"), systemImage: "exclamationmark.triangle.fill", style: .failure)
                            .padding(6)
                    } else if otherRegion, let region = game.region {
                        Chip(text: region.label, style: .attention)
                            .padding(6)
                    }
                }
                .shadow(color: .black.opacity(isHovered ? 0.28 : 0.14), radius: isHovered ? 10 : 4, y: isHovered ? 6 : 2)
                .scaleEffect(isHovered ? 1.03 : 1)
            VStack(alignment: .leading, spacing: 2) {
                Text(game.displayTitle)
                    .font(.callout.weight(.medium))
                    .lineLimit(2)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .lineLimit(1)
            }
        }
        .contentShape(.rect)
        .onHover { hovering in
            withAnimation(.spring(duration: 0.3, bounce: 0)) { isHovered = hovering }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }

    private var detail: String {
        var parts = [game.id6 ?? "?"]
        if game.discNumber > 1 { parts.append(L("Disc \(Format.number(game.discNumber))")) }
        parts.append(Format.bytes(game.size))
        return parts.joined(separator: " · ")
    }
}
