import AppKit
import SwiftUI

extension Color {
    /// A color that follows the window's light or dark appearance.
    static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return NSColor(hex: isDark ? dark : light)
        })
    }
}

extension NSColor {
    convenience init(hex: UInt32) {
        self.init(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: 1
        )
    }
}

/// The colors and sizes of the design. Surfaces that macOS draws itself (the sidebar, the
/// toolbar, sheets) keep the system's glass; these are for what lies on them.
enum Theme {
    /// The cyan of the Wii's disc slot light: buttons, selection, the games part of the bar.
    static let accent = Color.dynamic(light: 0x0A7EA8, dark: 0x5FD0F5)
    static let accentTint = Color.dynamic(light: 0xDDF2FA, dark: 0x0F3442)
    /// A game of another region, a warning.
    static let attention = Color.dynamic(light: 0x8A5A00, dark: 0xFFC857)
    static let attentionTint = Color.dynamic(light: 0xFFF1CF, dark: 0x33270B)
    /// Homebrew in the storage bar.
    static let homebrew = Color.dynamic(light: 0xC98A00, dark: 0xFFC857)
    /// "In order", "matches your Wii".
    static let positive = Color.dynamic(light: 0x1E7A3E, dark: 0x7DDC9A)
    static let positiveTint = Color.dynamic(light: 0xDDF3E4, dark: 0x14301F)
    static let failure = Color.dynamic(light: 0xA3261C, dark: 0xFFA39A)
    static let failureTint = Color.dynamic(light: 0xFBE3E0, dark: 0x3A1715)

    static let card = Color(nsColor: .controlBackgroundColor)
    static let free = Color(nsColor: .quaternaryLabelColor)
    static let separator = Color(nsColor: .separatorColor)

    static let cardRadius: CGFloat = 12
    static let coverRadius: CGFloat = 8
    static let contentPadding: CGFloat = 24
    /// Wii and GameCube boxes stand 5 wide to 7 high.
    static let coverAspect: CGFloat = 5.0 / 7.0
}
