import AppKit
import DrawerKit
import SwiftUI

/// One file on the convert list.
@Observable
final class ConvertItem: Identifiable {
    enum State {
        case reading
        case ready(InspectResult)
        case unreadable(DrawerError)
        case converting(Double)
        case done(ConvertResult)
        case failed(DrawerError)
    }

    let id = UUID()
    let source: URL
    var state: State = .reading

    init(source: URL) {
        self.source = source
    }

    var info: InspectResult? {
        if case let .ready(info) = state { return info }
        return inspected
    }

    /// Kept after the state moves on, for the file name and the platform.
    var inspected: InspectResult?
}

struct ConvertView: View {
    @Environment(AppModel.self) private var model
    @AppStorage("convertFolder") private var folderPath = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first?.path ?? NSHomeDirectory()
    @State private var items: [ConvertItem] = []
    @State private var format: Drawer.Format = .wbfs
    @State private var split = true
    @State private var removeUpdatePartition = false
    @State private var work: Task<Void, Never>?
    @State private var isTargeted = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                sources
                target
                destination
                HStack {
                    Spacer()
                    if work != nil {
                        Button(L("Stop")) { work?.cancel() }
                            .controlSize(.large)
                    } else {
                        Button(readyItems.count == 1 ? L("Convert 1 file") : L("Convert \(Format.number(readyItems.count)) files")) { start() }
                            .buttonStyle(.glassProminent)
                            .controlSize(.large)
                            .disabled(readyItems.isEmpty)
                    }
                }
            }
            .padding(Theme.contentPadding)
            .frame(maxWidth: 860, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle(L("Convert"))
        .dropDestination(for: URL.self) { urls, _ in
            add(urls)
            return true
        } isTargeted: { isTargeted = $0 }
        .onAppear {
            if !model.convertSources.isEmpty {
                add(model.convertSources)
                model.convertSources = []
            }
        }
        .onChange(of: model.convertSources) { _, new in
            if !new.isEmpty {
                add(new)
                model.convertSources = []
            }
        }
    }

    // MARK: Sources

    private var sources: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(L("Source")).font(.title3.weight(.semibold))
                Spacer()
                Button(L("Choose files…"), systemImage: "doc.badge.plus") { chooseFiles(at: nil) }
                if !model.drives.drives.isEmpty {
                    Menu(L("From a drive"), systemImage: "externaldrive") {
                        ForEach(model.drives.drives) { drive in
                            Button(drive.name) { chooseFiles(at: drive.url) }
                        }
                    }
                    .fixedSize()
                }
            }
            VStack(spacing: 0) {
                if items.isEmpty {
                    VStack(spacing: 6) {
                        Image(systemName: "opticaldisc").font(.largeTitle).foregroundStyle(.secondary)
                        Text(L("Drop disc images here")).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, minHeight: 120)
                } else {
                    ForEach(items) { item in
                        ConvertRow(item: item, canRemove: work == nil) { items.removeAll { $0.id == item.id } }
                        if item.id != items.last?.id { Divider() }
                    }
                }
            }
            .padding(.horizontal, 14)
            .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
            .overlay(RoundedRectangle(cornerRadius: Theme.cardRadius).strokeBorder(isTargeted ? Theme.accent : .clear, lineWidth: 2))
        }
    }

    // MARK: Target

    private var target: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L("Convert to")).font(.title3.weight(.semibold))
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 180), spacing: 12)], spacing: 12) {
                ForEach(Drawer.Format.allCases) { option in
                    FormatTile(format: option, isSelected: option == format) { format = option }
                }
            }
            VStack(alignment: .leading, spacing: 10) {
                Toggle(isOn: $removeUpdatePartition) {
                    Text(L("Leave out the update partition"))
                    Text(L("Only for WBFS and CISO. Saves space; the Wii cannot update itself from the copy."))
                }
                .disabled(!(format == .wbfs || format == .ciso))
                Toggle(isOn: $split) {
                    Text(L("Split into parts of 4 GB"))
                    Text(L("Needed on a FAT32 drive for games bigger than 4 GB. Only for WBFS."))
                }
                .disabled(format != .wbfs)
            }
            .padding(.top, 6)
        }
    }

    private var destination: some View {
        LabeledContent {
            HStack {
                Text(folderPath.replacingOccurrences(of: NSHomeDirectory(), with: "~"))
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .foregroundStyle(.secondary)
                Button(L("Choose…")) { chooseFolder() }
            }
        } label: {
            Text(L("Save in")).font(.title3.weight(.semibold))
        }
    }

    // MARK: Work

    private var readyItems: [ConvertItem] {
        items.filter { if case .ready = $0.state { true } else { false } }
    }

    private func add(_ urls: [URL]) {
        let known = Set(items.map(\.source))
        for url in urls where !known.contains(url) {
            let item = ConvertItem(source: url)
            items.append(item)
            Task {
                do {
                    let info = try await model.drawer.inspect(url)
                    item.inspected = info
                    item.state = .ready(info)
                    model.covers.request(info.info.id)
                } catch let error as DrawerError {
                    item.state = .unreadable(error)
                } catch {
                    item.state = .unreadable(DrawerError(kind: .other, message: error.localizedDescription))
                }
            }
        }
    }

    private func chooseFiles(at directory: URL?) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = true
        panel.directoryURL = directory.map { url in
            let wbfs = url.appending(path: "wbfs")
            return FileManager.default.fileExists(atPath: wbfs.path) ? wbfs : url
        }
        panel.prompt = L("Add")
        guard panel.runModal() == .OK else { return }
        add(panel.urls)
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = URL(fileURLWithPath: folderPath)
        panel.prompt = L("Choose")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        folderPath = url.path
    }

    private func start() {
        let chosen = readyItems
        let folder = URL(fileURLWithPath: folderPath, isDirectory: true)
        let format = format
        let split = split && format == .wbfs
        let removeUpdate = removeUpdatePartition && (format == .wbfs || format == .ciso)
        work = Task {
            defer { work = nil }
            for item in chosen {
                guard !Task.isCancelled, let info = item.info else { break }
                let output = folder.appending(path: Self.fileName(for: info, format: format))
                item.state = .converting(0)
                do {
                    let result = try await model.drawer.convert(
                        item.source, to: output, format: format, split: split, removeUpdatePartition: removeUpdate
                    ) { done, total in
                        let fraction = total == 0 ? 0 : Double(done) / Double(total)
                        Task { @MainActor in if case .converting = item.state { item.state = .converting(fraction) } }
                    }
                    item.state = .done(result)
                } catch let error as DrawerError where error.kind == .cancelled {
                    item.state = .ready(info)
                } catch let error as DrawerError {
                    item.state = .failed(error)
                } catch {
                    item.state = .failed(DrawerError(kind: .other, message: error.localizedDescription))
                }
            }
        }
    }

    /// "Title [ID].wbfs", with the characters a file name cannot hold taken out.
    static func fileName(for info: InspectResult, format: Drawer.Format) -> String {
        let unsafe = CharacterSet(charactersIn: "/:\\?%*|\"<>")
        let title = info.displayTitle.components(separatedBy: unsafe).joined(separator: " ")
            .trimmingCharacters(in: .whitespaces)
        let disc = info.info.discNumber > 1 ? " (Disc \(info.info.discNumber))" : ""
        return "\(title)\(disc) [\(info.info.id)].\(format.fileExtension)"
    }
}

private struct FormatTile: View {
    let format: Drawer.Format
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 4) {
                Text(format.rawValue.uppercased())
                    .font(.headline)
                    .foregroundStyle(isSelected ? Theme.accent : .primary)
                Text(purpose)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, minHeight: 64, alignment: .topLeading)
            .padding(12)
            .background(isSelected ? Theme.accentTint : Theme.card, in: .rect(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(isSelected ? Theme.accent : Theme.separator, lineWidth: isSelected ? 2 : 1))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private var purpose: String {
        switch format {
        case .wbfs: L("For the Wii drive")
        case .iso: L("The full disc, for Dolphin or an archive")
        case .rvz: L("The smallest archive, without loss")
        case .ciso: L("Compact, for older loaders")
        }
    }
}

private struct ConvertRow: View {
    let item: ConvertItem
    let canRemove: Bool
    let remove: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            CoverView(id: item.inspected?.info.id, title: item.inspected?.displayTitle ?? item.source.lastPathComponent, platform: item.inspected?.info.platform ?? .wii)
                .frame(width: 40)
            VStack(alignment: .leading, spacing: 4) {
                Text(item.inspected?.displayTitle ?? item.source.lastPathComponent)
                    .fontWeight(.medium)
                    .lineLimit(1)
                Text(item.source.lastPathComponent)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                status
            }
            Spacer(minLength: 0)
            if canRemove {
                Button(L("Remove"), systemImage: "xmark.circle.fill", action: remove)
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 10)
    }

    @ViewBuilder private var status: some View {
        switch item.state {
        case .reading:
            Text(L("Reading…")).font(.caption).foregroundStyle(.secondary)
        case let .ready(info):
            HStack(spacing: 6) {
                Chip(text: info.info.id)
                if let region = info.info.region { Chip(text: region.label) }
                Chip(text: Format.platform(info.info.platform))
            }
        case let .unreadable(error), let .failed(error):
            Label(error.localizedMessage, systemImage: "xmark.octagon.fill")
                .font(.caption)
                .foregroundStyle(Theme.failure)
        case let .converting(fraction):
            HStack {
                ProgressView(value: fraction)
                Text(Format.percent(fraction)).font(.caption).monospacedDigit().foregroundStyle(.secondary)
            }
        case let .done(result):
            HStack {
                Label(Format.match(result.matched), systemImage: "checkmark.seal.fill")
                    .foregroundStyle(Theme.positive)
                Button(L("Show in Finder")) {
                    NSWorkspace.shared.activateFileViewerSelecting(result.files.map { URL(fileURLWithPath: $0) })
                }
                .buttonStyle(.link)
            }
            .font(.caption)
        }
    }
}
