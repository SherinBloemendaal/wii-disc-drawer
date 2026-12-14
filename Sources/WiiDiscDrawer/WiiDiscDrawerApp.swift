import SwiftUI

@main
struct WiiDiscDrawerApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        Window("Wii Disc Drawer", id: "main") {
            ContentView()
                .environment(model)
                .frame(minWidth: 860, minHeight: 560)
                .task { await model.start() }
        }
        .defaultSize(width: 1180, height: 760)
        .commands { DrawerCommands(model: model) }

        Settings {
            SettingsView()
                .environment(model)
        }
    }
}

/// The menu items of the app, next to the ones macOS gives every window.
struct DrawerCommands: Commands {
    let model: AppModel

    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button(L("Add Games…")) {
                if let drive = model.selectedDrive { model.chooseGames(for: drive) }
            }
            .keyboardShortcut("o")
            .disabled(model.selectedDrive == nil)

            Button(L("Choose a Folder as Drive…")) { model.chooseFolder() }
                .keyboardShortcut("o", modifiers: [.command, .shift])
        }
        CommandGroup(after: .toolbar) {
            Button(L("Reload Drive")) {
                if let drive = model.selectedDrive {
                    Task { await model.library(for: drive).refresh() }
                }
            }
            .keyboardShortcut("r")
            .disabled(model.selectedDrive == nil)
        }
    }
}
