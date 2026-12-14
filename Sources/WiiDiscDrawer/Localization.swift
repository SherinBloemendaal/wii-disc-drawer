import Foundation

/// A string of the app in the user's language. Every text the app shows goes through here:
/// the translations live in the package's resource bundle, not in the main bundle, so the
/// plain SwiftUI lookups (which read the main bundle) would always show English.
///
/// Values put into a text are always strings, formatted before they go in, so every
/// placeholder in the catalog is `%@`.
nonisolated func L(_ key: String.LocalizationValue) -> String {
    String(localized: key, bundle: .module)
}
