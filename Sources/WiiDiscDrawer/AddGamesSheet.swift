import DrawerKit
import SwiftUI

struct AddGamesSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Bindable var session: AddSession
    @State private var isTargeted = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title)
                .font(.title2.weight(.semibold))
                .padding([.horizontal, .top], 24)
                .padding(.bottom, 14)

            List {
                ForEach(session.items) { item in
                    AddItemRow(item: item, session: session)
                }
            }
            .listStyle(.inset)
            .scrollContentBackground(.hidden)
            .frame(minHeight: 220, maxHeight: 420)
            .dropDestination(for: URL.self) { urls, _ in
                guard !session.isRunning, session.phase == .preparing else { return false }
                session.append(urls)
                return true
            } isTargeted: { isTargeted = $0 }
            .overlay {
                if isTargeted {
                    RoundedRectangle(cornerRadius: 10).strokeBorder(Theme.accent, lineWidth: 2).padding(4)
                }
            }

            if session.phase == .preparing {
                options
            }
            footer
        }
        .frame(width: 640)
        .interactiveDismissDisabled(session.isRunning)
    }

    private var title: String {
        switch session.phase {
        case .finished:
            return session.addedCount == 1 ? L("1 game added to \(session.drive.name)") : L("\(Format.number(session.addedCount)) games added to \(session.drive.name)")
        default:
            let count = session.items.count
            return count == 1 ? L("Add 1 game to \(session.drive.name)") : L("Add \(Format.number(count)) games to \(session.drive.name)")
        }
    }

    private var options: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle(isOn: $session.removeUpdatePartition) {
                Text(L("Leave out the update partition"))
                Text(L("Saves up to a few hundred MB per Wii game. The Wii then cannot get a system update from the disc."))
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 14)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            switch session.phase {
            case .preparing:
                if session.isChecking {
                    ProgressView().controlSize(.small)
                    Text(L("Checking…")).foregroundStyle(.secondary)
                } else {
                    Text(spaceText)
                        .foregroundStyle(mayNotFit ? Theme.attention : Color.secondary)
                        .monospacedDigit()
                }
                Spacer()
                Button(L("Cancel"), role: .cancel) { close() }
                    .keyboardShortcut(.cancelAction)
                Button(session.toAdd.count == 1 ? L("Add 1 game") : L("Add \(Format.number(session.toAdd.count)) games")) { session.start() }
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.glassProminent)
                    .disabled(session.toAdd.isEmpty || session.isChecking)
            case .adding, .covers:
                ProgressView().controlSize(.small)
                Text(session.phase == .covers ? L("Putting covers on the drive…") : L("Writing and checking. You can keep using your Mac."))
                    .foregroundStyle(.secondary)
                Spacer()
                Button(L("Stop")) { session.cancel() }
                    .keyboardShortcut(.cancelAction)
            case .finished:
                if session.failedCount > 0 {
                    Label(session.failedCount == 1 ? L("1 game could not be added") : L("\(Format.number(session.failedCount)) games could not be added"), systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(Theme.attention)
                }
                Spacer()
                Button(L("Done")) { close() }
                    .keyboardShortcut(.defaultAction)
                    .buttonStyle(.glassProminent)
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 16)
        .background(.bar)
    }

    /// The sources are bigger than the free space. Not a hard stop: WBFS leaves out a disc's
    /// empty space, so most games take less than their ISO.
    private var mayNotFit: Bool {
        guard let free = session.freeBytes else { return false }
        return session.neededBytes > free
    }

    private var spaceText: String {
        let needed = L("Up to \(Format.bytes(session.neededBytes)) needed")
        guard let free = session.freeBytes else { return needed }
        return "\(needed) · \(L("\(Format.bytes(free)) free"))"
    }

    private func close() {
        model.addSession = nil
        dismiss()
    }
}

private struct AddItemRow: View {
    @Environment(AppModel.self) private var model
    let item: AddItem
    let session: AddSession

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            CoverView(id: item.check?.info?.id, title: item.title, platform: item.check?.info?.platform ?? .wii)
                .frame(width: 44)
            VStack(alignment: .leading, spacing: 5) {
                Text(item.title)
                    .fontWeight(.medium)
                    .lineLimit(1)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .lineLimit(1)
                chips
                state
            }
            Spacer(minLength: 0)
            if session.phase == .preparing {
                Button(L("Remove"), systemImage: "xmark.circle.fill") { session.remove(item) }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 6)
    }

    private var detail: String {
        var parts: [String] = []
        if let id = item.check?.info?.id { parts.append(id) }
        parts.append(Format.imageFormat(item.source.pathExtension))
        if let bytes = item.sourceBytes { parts.append(Format.bytes(bytes)) }
        return parts.joined(separator: " · ")
    }

    @ViewBuilder private var chips: some View {
        if let info = item.check?.info {
            HStack(spacing: 6) {
                if let region = info.region {
                    Chip(text: region.label, style: item.otherRegion ? .attention : .positive)
                }
                Chip(text: Format.platform(info.platform))
                if info.platform == .wii, item.source.pathExtension.lowercased() != "wbfs" {
                    Chip(text: L("Becomes WBFS"))
                }
            }
        }
    }

    @ViewBuilder private var state: some View {
        switch item.state {
        case .checking:
            Text(L("Checking…")).font(.caption).foregroundStyle(.secondary)
        case .ready:
            if item.otherRegion, model.preferences.warnOtherRegion {
                NoticeBox {
                    Text(L("This game is \(item.check?.info?.region?.label ?? "?") and your Wii is \(model.console?.label ?? "?")")).fontWeight(.semibold)
                    Text(L("It only starts with a region patch or a loader that forces the region."))
                        .foregroundStyle(.secondary)
                    Toggle(L("Add anyway"), isOn: Binding(get: { item.addAnyway }, set: { item.addAnyway = $0 }))
                        .disabled(session.phase != .preparing)
                }
            }
        case let .blocked(error):
            Label(error.localizedMessage, systemImage: error.kind == .alreadyOnDrive ? "checkmark.circle" : "xmark.octagon.fill")
                .font(.caption)
                .foregroundStyle(error.kind == .alreadyOnDrive ? Color.secondary : Theme.failure)
        case let .adding(fraction):
            HStack {
                ProgressView(value: fraction)
                Text(Format.percent(fraction)).font(.caption).monospacedDigit().foregroundStyle(.secondary)
            }
        case let .done(result):
            Label(Format.match(result.matched), systemImage: "checkmark.seal.fill")
                .font(.caption)
                .foregroundStyle(Theme.positive)
        case let .failed(error):
            Label(error.localizedMessage, systemImage: "xmark.octagon.fill")
                .font(.caption)
                .foregroundStyle(Theme.failure)
        case .skipped:
            Text(L("Skipped")).font(.caption).foregroundStyle(.secondary)
        }
    }
}
