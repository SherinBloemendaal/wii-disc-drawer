import DrawerKit
import SwiftUI

/// A small label with a tint: a region, a platform, "In order".
struct Chip: View {
    enum Style { case neutral, accent, positive, attention, failure }

    let text: String
    var systemImage: String?
    var style: Style = .neutral

    var body: some View {
        HStack(spacing: 4) {
            if let systemImage { Image(systemName: systemImage) }
            Text(text)
        }
        .font(.caption.weight(.medium))
        .padding(.horizontal, 7)
        .padding(.vertical, 3)
        .foregroundStyle(foreground)
        .background(background, in: .capsule)
    }

    private var foreground: Color {
        switch style {
        case .neutral: .secondary
        case .accent: Theme.accent
        case .positive: Theme.positive
        case .attention: Theme.attention
        case .failure: Theme.failure
        }
    }

    private var background: Color {
        switch style {
        case .neutral: Color(nsColor: .quaternarySystemFill)
        case .accent: Theme.accentTint
        case .positive: Theme.positiveTint
        case .attention: Theme.attentionTint
        case .failure: Theme.failureTint
        }
    }
}

/// A block that warns or tells something that needs reading, with an icon.
struct NoticeBox<Content: View>: View {
    var style: Chip.Style = .attention
    var systemImage = "exclamationmark.triangle.fill"
    @ViewBuilder var content: Content

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: systemImage)
                .foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 4) { content }
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.callout)
        .padding(12)
        .background(fill, in: .rect(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(tint.opacity(0.35)))
    }

    private var tint: Color {
        switch style {
        case .failure: Theme.failure
        case .positive: Theme.positive
        case .accent, .neutral: Theme.accent
        case .attention: Theme.attention
        }
    }

    private var fill: Color {
        switch style {
        case .failure: Theme.failureTint
        case .positive: Theme.positiveTint
        case .accent, .neutral: Theme.accentTint
        case .attention: Theme.attentionTint
        }
    }
}

/// The front cover of a game, or a drawn box with its title while there is none.
struct CoverView: View {
    @Environment(AppModel.self) private var model
    let id: String?
    let title: String
    var platform: Platform = .wii

    var body: some View {
        ZStack {
            if let id, let image = model.covers.images[id] {
                Image(nsImage: image)
                    .resizable()
                    .interpolation(.high)
                    .aspectRatio(contentMode: .fill)
                    .transition(.opacity)
            } else {
                placeholder
            }
        }
        .aspectRatio(Theme.coverAspect, contentMode: .fit)
        .clipShape(.rect(cornerRadius: Theme.coverRadius))
        .overlay(RoundedRectangle(cornerRadius: Theme.coverRadius).strokeBorder(Theme.separator.opacity(0.6), lineWidth: 0.5))
        .animation(.smooth(duration: 0.25), value: id.flatMap { model.covers.images[$0] } != nil)
        .onAppear { model.covers.request(id) }
        .accessibilityHidden(true)
    }

    private var placeholder: some View {
        let hue = Double(abs(title.hashValue % 360)) / 360
        return ZStack(alignment: .top) {
            LinearGradient(
                colors: [Color(hue: hue, saturation: 0.35, brightness: 0.55), Color(hue: hue, saturation: 0.45, brightness: 0.3)],
                startPoint: .top, endPoint: .bottom
            )
            VStack(spacing: 0) {
                Text(platform == .wii ? "Wii" : "GameCube")
                    .font(.caption2.weight(.bold))
                    .foregroundStyle(.black.opacity(0.7))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 3)
                    .background(.white.opacity(0.85))
                Spacer()
                Text(title)
                    .font(.callout.weight(.semibold))
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.white)
                    .lineLimit(4)
                    .padding(10)
                Spacer()
            }
        }
    }
}

/// How full the drive is: games, homebrew and free space.
struct StorageBar: View {
    let scan: DriveScan

    var body: some View {
        let total = Double(scan.totalBytes ?? 0)
        VStack(alignment: .leading, spacing: 6) {
            GeometryReader { geometry in
                HStack(spacing: 1) {
                    if total > 0 {
                        Theme.accent.frame(width: geometry.size.width * min(1, Double(scan.gamesBytes) / total))
                        Theme.homebrew.frame(width: geometry.size.width * min(1, Double(scan.homebrewBytes) / total))
                    }
                    Theme.free
                }
                .clipShape(.capsule)
            }
            .frame(height: 6)
            HStack(spacing: 14) {
                legend(Theme.accent, L("Games \(Format.bytes(scan.gamesBytes))"))
                if scan.homebrewBytes > 0 { legend(Theme.homebrew, L("Homebrew \(Format.bytes(scan.homebrewBytes))")) }
                Spacer()
                if let free = scan.freeBytes, let all = scan.totalBytes {
                    Text(L("\(Format.bytes(free)) free of \(Format.bytes(all))"))
                        .monospacedDigit()
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }

    private func legend(_ color: Color, _ text: String) -> some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(text).monospacedDigit()
        }
    }
}

/// A key and its value in an info grid.
struct InfoItem: View {
    let label: String
    let value: String
    var detail: String?
    var detailStyle: Chip.Style = .neutral

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .textSelection(.enabled)
            if let detail {
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(detailStyle == .positive ? Theme.positive : detailStyle == .attention ? Theme.attention : .secondary)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
