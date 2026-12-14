import DrawerKit
import SwiftUI

/// Asks which Wii the user has, the first time the app opens.
struct WelcomeView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var region: Region?
    @State private var loader: LoaderChoice = .usbLoaderGX

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 6) {
                Text(L("Which Wii do you have?"))
                    .font(.largeTitle.weight(.semibold))
                Text(L("Games of another region need a patch to start. With your region the app can warn you before they go on the drive."))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
                ForEach(Region.allCases) { option in
                    Button { region = option } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(option.label).font(.title3.weight(.semibold))
                                .foregroundStyle(region == option ? Theme.accent : .primary)
                            Text(Format.regionPlace(option)).font(.callout).foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(14)
                        .background(region == option ? Theme.accentTint : Theme.card, in: .rect(cornerRadius: 12))
                        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(region == option ? Theme.accent : Theme.separator, lineWidth: region == option ? 2 : 1))
                        .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(region == option ? .isSelected : [])
                }
            }
            Picker(selection: $loader) {
                ForEach(LoaderChoice.allCases) { Text($0.name).tag($0) }
            } label: {
                HStack(spacing: 4) {
                    Text(L("Loader on the Wii"))
                    HelpTip(text: L("The app on your Wii that starts the games. Covers go on the drive where this loader looks for them."))
                }
            }
            .fixedSize()
            HStack {
                Button(L("Set Up Later")) {
                    model.preferences.hasMetUser = true
                    dismiss()
                }
                Spacer()
                Button(L("Continue")) {
                    model.preferences.loader = loader
                    model.preferences.hasMetUser = true
                    Task { await model.setConsole(region) }
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .buttonStyle(.glassProminent)
                .disabled(region == nil)
            }
        }
        .padding(28)
        .frame(width: 560)
        .onAppear { loader = model.preferences.loader }
    }
}
