import SwiftUI

/// A question mark after a title or a label that holds its explanation, so no line of help
/// text stands under it. Hovering shows the text; a click, Space or Return opens it in a
/// popover, so it works with the keyboard and with VoiceOver too.
struct HelpTip: View {
    let text: String
    @State private var isShown = false

    var body: some View {
        Button(L("Help"), systemImage: "questionmark.circle") { isShown.toggle() }
            .labelStyle(.iconOnly)
            .buttonStyle(.borderless)
            .foregroundStyle(.secondary)
            .help(text)
            .accessibilityLabel(L("Help"))
            .accessibilityHint(text)
            .popover(isPresented: $isShown, arrowEdge: .bottom) {
                Text(text)
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                    .padding(14)
                    .frame(width: 340, alignment: .leading)
            }
    }
}
