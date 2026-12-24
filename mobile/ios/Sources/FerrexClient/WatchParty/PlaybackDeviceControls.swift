import SwiftUI
import FerrexDesign

/// Fit the artwork inside its own square. Changes to the text or the tap
/// target must never change the shape or vertical center of a symbol.
struct PlaybackSymbol: View {
    let name: String
    let size: CGFloat

    var body: some View {
        Image(systemName: name)
            .resizable()
            .scaledToFit()
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

/// Ferrex devices and the system AirPlay picker can appear in the same player.
struct PlaybackDevicesButton: View {
    static let symbol = "laptopcomputer.and.iphone"
    let party: WatchParty
    var interacted: (@MainActor () -> Void)?
    @ScaledMetric private var size: CGFloat = 24

    var body: some View {
        Button {
            interacted?()
            party.openDevices()
        } label: {
            PlaybackSymbol(name: party.room == nil ? Self.symbol : "rectangle.on.rectangle",
                           size: min(size, 30))
                .fontWeight(.semibold)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Playback devices")
        .accessibilityValue(party.room.map { "\($0.members.count) in party" } ?? "")
        .accessibilityIdentifier("playback-devices-open")
    }
}

/// Keep the icon and title together even inside a List, where the system
/// label style otherwise reserves a separate column for the icon.
struct PlaybackLabel: View {
    let title: String
    let icon: String
    @ScaledMetric(relativeTo: .callout) private var size: CGFloat = 18
    @Environment(\.controlSize) private var controlSize

    var body: some View {
        let compact = controlSize == .small
        let layout = compact ? AnyLayout(VStackLayout(spacing: 4)) : AnyLayout(HStackLayout(spacing: 8))
        layout {
            PlaybackSymbol(name: icon, size: min(size, 26))
            Text(title)
                .fixedSize(horizontal: compact, vertical: true)
        }
    }
}

/// Keep actions aligned with the device name when space permits. Fit a
/// crowded row by placing the captions below their icons, then stack whole
/// buttons when large type or a narrow sheet needs more room.
struct PlaybackActions<Buttons: View>: View {
    var indent: CGFloat = 0
    @ViewBuilder let buttons: () -> Buttons
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        ViewThatFits(in: .horizontal) {
            if indent > 0 {
                HStack(spacing: 8, content: buttons).padding(.leading, indent)
            }
            HStack(spacing: 8, content: buttons)
            if !typeSize.isAccessibilitySize {
                HStack(spacing: 8, content: buttons).controlSize(.small)
            }
            VStack(spacing: 8, content: buttons)
        }
        .buttonStyle(DeviceActionStyle())
    }
}

private struct DeviceActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @Environment(\.controlSize) private var controlSize

    func makeBody(configuration: Configuration) -> some View {
        let compact = controlSize == .small
        return configuration.label
            .font((compact ? Font.footnote : .callout).weight(.medium))
            .foregroundStyle(ShellPalette.accent)
            .padding(.horizontal, compact ? 5 : 10)
            .padding(.vertical, compact ? 8 : 6)
            .frame(maxWidth: .infinity, minHeight: FerrexMetrics.minimumTouchTarget)
            .background(ShellPalette.accent.opacity(configuration.isPressed ? 0.23 : 0.10),
                        in: RoundedRectangle(cornerRadius: 12))
            .contentShape(Rectangle())
            .opacity(enabled ? 1 : 0.5)
    }
}
