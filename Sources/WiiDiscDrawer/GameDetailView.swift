import DrawerKit
import SwiftUI

struct GameDetailView: View {
    enum Tab: String, CaseIterable, Identifiable {
        case details, cheats, files
        var id: String { rawValue }
    }

    @Environment(AppModel.self) private var model
    let library: DriveLibrary
    let game: LibraryGame
    @State private var tab: Tab = .details
    @State private var verifying: Double?
    @State private var verifyTask: Task<Void, Never>?
    @State private var verifyResult: VerifyResult?
    @State private var verifyError: DrawerError?
    @State private var showsRename = false
    @State private var confirmsTrash = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                header
                if library.isOtherRegion(game) { regionWarning }
                if let error = game.error {
                    NoticeBox(style: .failure) {
                        Text(L("The disc could not be read")).fontWeight(.semibold)
                        Text(error).foregroundStyle(.secondary)
                    }
                }
                Picker(L("Show"), selection: $tab) {
                    Text(L("Details")).tag(Tab.details)
                    Text(L("Cheats")).tag(Tab.cheats)
                    Text(L("Files")).tag(Tab.files)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()

                switch tab {
                case .details: details
                case .cheats:
                    if let id = game.id6 {
                        CheatsView(drive: library.drive, gameID: id)
                    }
                case .files: files
                }
            }
            .padding(Theme.contentPadding)
            .frame(maxWidth: 980, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle(game.displayTitle)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button(L("Show in Finder"), systemImage: "folder") { library.revealInFinder(game) }
            }
        }
        .sheet(isPresented: $showsRename) { RenameSheet(library: library, game: game) }
        .confirmationDialog(L("Move \(game.displayTitle) to the Trash?"), isPresented: $confirmsTrash) {
            Button(L("Move to Trash"), role: .destructive) {
                Task { await library.moveToTrash([game]) }
            }
        } message: {
            Text(L("You can put it back from the Trash until you empty it."))
        }
        .onDisappear { verifyTask?.cancel() }
    }

    // MARK: Header

    private var header: some View {
        HStack(alignment: .top, spacing: 24) {
            CoverView(id: game.id6, title: game.displayTitle, platform: game.platform)
                .frame(width: 180)
                .shadow(color: .black.opacity(0.2), radius: 8, y: 4)
            VStack(alignment: .leading, spacing: 12) {
                Text(game.displayTitle)
                    .font(.largeTitle.weight(.semibold))
                    .textSelection(.enabled)
                FlowChips(chips: chips)
                Spacer(minLength: 8)
                actions
            }
        }
    }

    private var chips: [Chip] {
        var chips: [Chip] = []
        if let id = game.id6 { chips.append(Chip(text: id)) }
        if let region = game.region {
            chips.append(Chip(text: region.label, style: library.isOtherRegion(game) ? .attention : .positive))
        }
        chips.append(Chip(text: Format.platform(game.platform)))
        chips.append(Chip(text: Format.imageFormat(game.format)))
        if game.discNumber > 1 { chips.append(Chip(text: L("Disc \(Format.number(game.discNumber))"))) }
        if let verifyResult {
            chips.append(verifyResult.ok
                ? Chip(text: L("In order"), systemImage: "checkmark.seal.fill", style: .positive)
                : Chip(text: L("Damaged"), systemImage: "xmark.seal.fill", style: .failure))
        }
        return chips
    }

    private var actions: some View {
        HStack(spacing: 10) {
            if game.format != "extracted" {
                Button(L("Convert…"), systemImage: "arrow.triangle.2.circlepath") {
                    model.convertSources = [URL(fileURLWithPath: game.path)]
                    model.selection = .convert
                }
                if let verifying {
                    ProgressView(value: verifying)
                        .frame(width: 120)
                    Button(L("Stop")) { verifyTask?.cancel() }
                } else {
                    Button(L("Check again"), systemImage: "checkmark.shield") { verify() }
                        .help(L("Reads the whole game and checks it against the hashes on the disc"))
                }
            }
            Button(L("Rename…"), systemImage: "pencil") { showsRename = true }
                .disabled(game.id6 == nil)
            Button(L("Move to Trash…"), systemImage: "trash", role: .destructive) { confirmsTrash = true }
        }
        .controlSize(.large)
    }

    private var regionWarning: some View {
        let gameRegion = game.region?.label ?? "?"
        let console = model.console?.label ?? "?"
        return NoticeBox {
            Text(L("This game is \(gameRegion) and your Wii is \(console)")).fontWeight(.semibold)
            Text(L("Without a region patch it does not start. Most loaders can force the video mode and the language; the game may start in black and white until the video mode matches your TV."))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    // MARK: Details

    private var details: some View {
        let tdb = game.gametdb
        return VStack(alignment: .leading, spacing: 18) {
            Grid(alignment: .topLeading, horizontalSpacing: 28, verticalSpacing: 18) {
                GridRow {
                    InfoItem(label: L("Publisher"), value: tdb?.publisher ?? L("Unknown"), detail: tdb?.developer.map { L("Made by \($0)") })
                    InfoItem(label: L("Region"), value: regionText, detail: regionDetail.0, detailStyle: regionDetail.1)
                }
                GridRow {
                    InfoItem(label: L("Size on drive"), value: Format.bytes(game.size), detail: partsText)
                    InfoItem(label: L("Released"), value: tdb?.date.map(Format.releaseDate) ?? L("Unknown"), detail: playersText)
                }
                GridRow {
                    InfoItem(label: L("Check"), value: checkText, detail: checkDetail.0, detailStyle: checkDetail.1)
                    InfoItem(label: L("Genre"), value: genres)
                }
            }
            if let verifyError {
                NoticeBox(style: .failure) {
                    Text(L("The check could not finish")).fontWeight(.semibold)
                    Text(verifyError.localizedMessage).foregroundStyle(.secondary)
                }
            }
            if let result = verifyResult, !result.ok {
                NoticeBox(style: .failure) {
                    Text(L("This copy is damaged")).fontWeight(.semibold)
                    ForEach(result.report.partitions.filter { $0.error != nil }, id: \.index) { partition in
                        Text(L("Partition \(Format.number(partition.index)) (\(partition.kind)): \(partition.error ?? "")"))
                            .foregroundStyle(.secondary)
                    }
                    if let missing = result.report.missingBlocks, !missing.isEmpty {
                        Text(L("\(Format.number(missing.count)) blocks with game data are missing.")).foregroundStyle(.secondary)
                    }
                    Text(L("Add the game again from a good source.")).foregroundStyle(.secondary)
                }
            }
            if tdb == nil {
                Text(L("GameTDB has no details for this game, or its list is not on this Mac yet. Download it in Settings."))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(18)
        .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
    }

    private var regionText: String {
        guard let region = game.region else { return L("Region-free") }
        return "\(region.label) (\(Format.regionPlace(region)))"
    }

    private var regionDetail: (String?, Chip.Style) {
        guard game.platform == .wii, let console = model.console else { return (nil, .neutral) }
        return console.plays(game.region) ? (L("Matches your Wii"), .positive) : (L("Another region than your Wii"), .attention)
    }

    private var partsText: String? {
        game.files.count > 1 ? L("In \(Format.number(game.files.count)) parts of up to 4 GB") : nil
    }

    private var playersText: String? {
        guard let players = game.gametdb?.players else { return nil }
        return players == 1 ? L("1 player") : L("Up to \(Format.number(players)) players")
    }

    private var genres: String {
        let list = game.gametdb?.genres ?? []
        return list.isEmpty ? L("Unknown") : list.map(\.localizedCapitalized).joined(separator: ", ")
    }

    private var checkText: String {
        if verifying != nil { return L("Checking…") }
        guard let result = verifyResult else { return L("Not checked since it was opened") }
        return result.ok ? L("In order") : L("Damaged")
    }

    private var checkDetail: (String?, Chip.Style) {
        guard let result = verifyResult else { return (nil, .neutral) }
        if !result.ok { return (L("Hashes do not match"), .attention) }
        let checked = result.report.partitions.map(\.checkedGroups).reduce(0, +)
        return checked > 0 ? (L("Every hash of the game data matches"), .positive) : (L("Read without errors"), .positive)
    }

    private func verify() {
        verifyError = nil
        verifying = 0
        let path = URL(fileURLWithPath: game.path)
        verifyTask = Task {
            defer {
                verifying = nil
                verifyTask = nil
            }
            do {
                verifyResult = try await model.drawer.verify(path) { done, total in
                    let fraction = total == 0 ? 0 : Double(done) / Double(total)
                    Task { @MainActor in if verifying != nil { verifying = fraction } }
                }
            } catch let error as DrawerError where error.kind == .cancelled {
                return
            } catch let error as DrawerError {
                verifyError = error
            } catch {
                verifyError = DrawerError(kind: .other, message: error.localizedDescription)
            }
        }
    }

    // MARK: Files

    private var files: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(game.files.isEmpty ? [game.path] : game.files, id: \.self) { path in
                HStack {
                    Image(systemName: "doc")
                        .foregroundStyle(.secondary)
                    Text(relative(path))
                        .font(.body.monospaced())
                        .textSelection(.enabled)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    if let size = try? URL(fileURLWithPath: path).resourceValues(forKeys: [.fileSizeKey]).fileSize {
                        Text(Format.bytes(UInt64(size)))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                }
                .padding(.vertical, 4)
                Divider()
            }
            Text(L("Layout: \(layoutText)"))
                .font(.callout)
                .foregroundStyle(.secondary)
        }
        .padding(18)
        .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
    }

    private var layoutText: String {
        switch game.layout {
        case .folder: L("a folder of its own, as loaders expect")
        case .flat: L("loose in the games folder")
        case .extracted: L("an extracted disc")
        }
    }

    private func relative(_ path: String) -> String {
        let root = library.drive.url.path
        return path.hasPrefix(root) ? String(path.dropFirst(root.count)).trimmingPrefix("/").description : path
    }
}

/// Chips that wrap onto a new line when they do not fit.
struct FlowChips: View {
    let chips: [Chip]

    var body: some View {
        FlowLayout(spacing: 6) {
            ForEach(Array(chips.enumerated()), id: \.offset) { _, chip in chip }
        }
    }
}

struct FlowLayout: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(width: proposal.width ?? .infinity, subviews: subviews)
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(0, rows.count - 1))
        let width = rows.map(\.width).max() ?? 0
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(width: bounds.width, subviews: subviews) {
            var x = bounds.minX
            for index in row.indices {
                let size = subviews[index].sizeThatFits(.unspecified)
                subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var indices: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func arrange(width: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = [Row()]
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            let extra = rows[rows.count - 1].indices.isEmpty ? size.width : size.width + spacing
            if rows[rows.count - 1].width + extra > width, !rows[rows.count - 1].indices.isEmpty {
                rows.append(Row())
            }
            let gap = rows[rows.count - 1].indices.isEmpty ? 0 : spacing
            rows[rows.count - 1].indices.append(index)
            rows[rows.count - 1].width += size.width + gap
            rows[rows.count - 1].height = max(rows[rows.count - 1].height, size.height)
        }
        return rows
    }
}
