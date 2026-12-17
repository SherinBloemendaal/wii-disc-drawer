import DrawerKit
import SwiftUI

/// The cheat codes of a game, to switch on and save for the loader's Ocarina.
struct CheatsView: View {
    @Environment(AppModel.self) private var model
    let drive: Drive
    let gameID: String
    @State private var cheats: Cheats?
    @State private var picked: Set<Int> = []
    @State private var isLoading = false
    @State private var error: DrawerError?
    @State private var savedAt: Date?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let cheats, !cheats.codes.isEmpty {
                header(cheats)
                VStack(spacing: 0) {
                    ForEach(cheats.codes) { code in
                        row(code)
                        if code.id != cheats.codes.last?.id { Divider() }
                    }
                }
                .padding(.horizontal, 14)
                .background(Theme.card, in: .rect(cornerRadius: Theme.cardRadius))
                NoticeBox(style: .accent, systemImage: "info.circle.fill") {
                    Text(L("Saving writes codes/\(gameID).gct to the drive. Then switch on Ocarina (cheats) in your loader's settings for this game."))
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack {
                    Button(L("Save on drive")) { save() }
                        .buttonStyle(.glassProminent)
                        .disabled(picked.isEmpty)
                    Button(L("Download again")) { Task { await load(refresh: true) } }
                    if savedAt != nil {
                        Label(L("Saved"), systemImage: "checkmark.circle.fill")
                            .foregroundStyle(Theme.positive)
                    }
                }
            } else if isLoading {
                ProgressView(L("Getting the cheat codes…"))
                    .frame(maxWidth: .infinity, minHeight: 160)
            } else if let error {
                ContentUnavailableView {
                    Label(error.kind == .notFound ? L("No cheat codes for this game") : L("The cheat codes could not be fetched"), systemImage: "wand.and.rays")
                } description: {
                    Text(error.kind == .notFound ? L("The cheat code database has none for \(gameID).") : error.localizedMessage)
                } actions: {
                    Button(L("Try again")) { Task { await load(refresh: false) } }
                }
            } else {
                ContentUnavailableView {
                    Label(L("No cheat codes yet"), systemImage: "wand.and.rays")
                } description: {
                    Text(L("Download the codes for this game. They are kept on the drive in txtcodes/\(gameID).txt."))
                } actions: {
                    Button(L("Download cheat codes")) { Task { await load(refresh: false) } }
                        .buttonStyle(.glassProminent)
                }
            }
        }
        .task(id: gameID) {
            picked = model.preferences.pickedCheats(for: gameID)
            await loadFromDrive()
        }
    }

    private func header(_ cheats: Cheats) -> some View {
        HStack {
            Text(cheats.codes.count == 1 ? L("1 code") : L("\(Format.number(cheats.codes.count)) codes"))
                .font(.headline)
            if !picked.isEmpty {
                Chip(text: L("\(Format.number(picked.count)) on"), style: .accent)
            }
            Spacer()
            Text(cheats.source == "downloaded" ? L("Just downloaded") : L("From the drive"))
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func row(_ code: Cheats.Code) -> some View {
        Toggle(isOn: binding(for: code)) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(code.name)
                    if code.needsValues {
                        HelpTip(text: L("This code has values to fill in, so it cannot be saved as it is. Edit it in txtcodes/\(gameID).txt with a loader that asks for the values."))
                    }
                }
                Text(code.lines.joined(separator: "\n"))
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                    .lineLimit(3)
                ForEach(code.notes, id: \.self) { note in
                    Text(note).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
        .toggleStyle(.switch)
        .disabled(code.needsValues)
        .padding(.vertical, 10)
    }

    private func binding(for code: Cheats.Code) -> Binding<Bool> {
        Binding {
            picked.contains(code.number)
        } set: { on in
            if on { picked.insert(code.number) } else { picked.remove(code.number) }
            model.preferences.setPickedCheats(picked, for: gameID)
            savedAt = nil
        }
    }

    /// Reads codes that are on the drive already, without going online.
    private func loadFromDrive() async {
        do {
            let found = try await model.drawer.cheats(drive: drive.url, id: gameID, localOnly: true)
            if found.source != "none" { cheats = found }
        } catch {
            self.error = error as? DrawerError
        }
    }

    private func load(refresh: Bool) async {
        isLoading = true
        error = nil
        defer { isLoading = false }
        do {
            cheats = try await model.drawer.cheats(drive: drive.url, id: gameID, refresh: refresh)
            let valid = Set(cheats?.codes.filter { !$0.needsValues }.map(\.number) ?? [])
            picked.formIntersection(valid)
        } catch let error as DrawerError {
            self.error = error
        } catch {
            self.error = DrawerError(kind: .other, message: error.localizedDescription)
        }
    }

    private func save() {
        Task {
            do {
                try await model.drawer.saveCheats(drive: drive.url, id: gameID, picked: picked.sorted())
                savedAt = .now
            } catch {
                model.show(error, title: L("The cheat codes could not be saved"))
            }
        }
    }
}
