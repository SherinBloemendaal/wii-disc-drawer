import SwiftUI

/// A question mark after a title or a label that holds its explanation, so no line of help
/// text stands under it. Hovering shows the text; a click, Space or Return opens it in a
/// popover, so it works with the keyboard and with VoiceOver too.
///
/// In a toolbar, pass `inToolbar: true`: the toolbar then draws it as a button of its own, as
/// round as the others. The small borderless look of a label would sit in a narrow sliver there.
struct HelpTip: View {
    let text: String
    var inToolbar = false
    @State private var isShown = false

    var body: some View {
        if inToolbar {
            button
        } else {
            button
                .buttonStyle(.borderless)
                .foregroundStyle(.secondary)
        }
    }

    private var button: some View {
        Button(L("Help"), systemImage: "questionmark.circle") { isShown.toggle() }
            .labelStyle(.iconOnly)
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
