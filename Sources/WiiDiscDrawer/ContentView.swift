import DrawerKit
import SwiftUI

struct ContentView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 220, ideal: 240, max: 320)
        } detail: {
            detail
        }
        .sheet(isPresented: $model.showsWelcome) {
            WelcomeView()
        }
        .sheet(item: $model.addSession) { session in
            AddGamesSheet(session: session)
        }
        .alert(item: $model.alert) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
        .onChange(of: model.drives.drives) { _, drives in
            // A drive that went away takes its selection with it.
            if case let .drive(url) = model.selection, !drives.contains(where: { $0.url == url }) {
                model.selection = drives.first.map { .drive($0.url) }
            } else if model.selection == nil, let first = drives.first {
                model.selection = .drive(first.url)
            }
        }
    }

    @ViewBuilder private var detail: some View {
        switch model.selection {
        case let .drive(url):
            if let drive = model.drives.drives.first(where: { $0.url == url }) {
                LibraryView(library: model.library(for: drive))
                    .id(drive.url)
            } else {
                NoDriveView()
            }
        case .sourceFolder:
            SourceFolderView(source: model.sourceFolder)
        case .homebrew:
            HomebrewView()
        case .convert:
            ConvertView()
        case nil:
            NoDriveView()
        }
    }
}

/// Shown when no drive is plugged in.
struct NoDriveView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        ContentUnavailableView {
            Label(L("Plug in your Wii drive"), systemImage: "externaldrive.badge.plus")
        } description: {
            Text(L("Your games show up here as soon as the USB drive or SD card of your Wii is connected."))
        } actions: {
            Button(L("Choose a folder…")) { model.chooseFolder() }
                .buttonStyle(.glassProminent)
            Button(L("Convert without a drive")) { model.selection = .convert }
        }
    }
}
