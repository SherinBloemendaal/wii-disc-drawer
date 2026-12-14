import DrawerKit
import SwiftUI

/// Gives a game another title; its folder and files follow the loader's layout.
struct RenameSheet: View {
    @Environment(\.dismiss) private var dismiss
    let library: DriveLibrary
    let game: LibraryGame
    @State private var title = ""
    @State private var isWorking = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(L("Rename \(game.displayTitle)"))
                .font(.title2.weight(.semibold))
            LabeledContent {
                TextField(L("Title"), text: $title, prompt: Text(game.title ?? game.displayTitle))
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 320)
                    .onSubmit(rename)
            } label: {
                HStack(spacing: 4) {
                    Text(L("Title"))
                    HelpTip(text: L("The folder becomes \"Title [\(game.id6 ?? "ID")]\", the way loaders read it. Leave it empty to use the title on the disc."))
                }
            }
            HStack {
                Spacer()
                Button(L("Cancel"), role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(L("Rename"), action: rename)
                    .keyboardShortcut(.defaultAction)
                    .disabled(isWorking)
            }
        }
        .padding(24)
        .frame(width: 520)
        .onAppear { title = game.displayTitle }
    }

    private func rename() {
        isWorking = true
        Task {
            let name = title.trimmingCharacters(in: .whitespaces)
            if await library.rename(game, to: name.isEmpty ? nil : name) { dismiss() }
            isWorking = false
        }
    }
}

/// Shows what tidying the drive would change, and makes the changes when asked.
struct TidySheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(AppModel.self) private var model
    let library: DriveLibrary
    @State private var result: TidyResult?
    @State private var applied = false
    @State private var isWorking = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 6) {
                Text(L("Tidy Up \(library.drive.name)"))
                    .font(.title2.weight(.semibold))
                HelpTip(text: L("Puts every game in a folder of its own named \"Title [ID]\", the way USB Loader GX and WiiFlow read them. Nothing is deleted; only names and places change."))
            }
            if let result {
                if result.plan.fixes.isEmpty {
                    NoticeBox(style: .positive, systemImage: "checkmark.circle.fill") {
                        Text(applied ? L("Done. Every game is where the loader looks for it.") : L("Everything is in order already."))
                    }
                } else {
                    List {
                        ForEach(Array(result.plan.fixes.enumerated()), id: \.offset) { index, fix in
                            VStack(alignment: .leading, spacing: 3) {
                                HStack {
                                    Text("\(fix.title) [\(fix.id)]").fontWeight(.medium)
                                    Spacer()
                                    if applied {
                                        if let failure = result.results[safe: index] ?? nil {
                                            Label(failure, systemImage: "xmark.circle.fill").foregroundStyle(Theme.failure).lineLimit(1)
                                        } else {
                                            Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.positive)
                                        }
                                    }
                                }
                                ForEach(fix.problems, id: \.self) { problem in
                                    Text(problem).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                    .frame(minHeight: 220)
                }
                if !result.plan.skipped.isEmpty {
                    DisclosureGroup(L("\(Format.number(result.plan.skipped.count)) left alone")) {
                        ForEach(result.plan.skipped, id: \.path) { skipped in
                            Text("\(URL(fileURLWithPath: skipped.path).lastPathComponent): \(skipped.reason)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            } else {
                ProgressView(L("Looking at the drive…"))
                    .frame(maxWidth: .infinity, minHeight: 120)
            }
            HStack {
                Spacer()
                if applied || result?.plan.fixes.isEmpty == true {
                    Button(L("Done")) { dismiss() }
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button(L("Cancel"), role: .cancel) { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    Button(L("Tidy Up")) { apply() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(result == nil || isWorking)
                }
            }
        }
        .padding(24)
        .frame(width: 600)
        .task {
            do {
                result = try await model.drawer.tidy(drive: library.drive.url, apply: false)
            } catch {
                model.show(error, title: L("The drive could not be read"))
                dismiss()
            }
        }
    }

    private func apply() {
        isWorking = true
        Task {
            defer { isWorking = false }
            do {
                result = try await model.drawer.tidy(drive: library.drive.url, apply: true)
                applied = true
                await library.refresh()
            } catch {
                model.show(error, title: L("The drive could not be tidied"))
            }
        }
    }
}

extension Array {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
