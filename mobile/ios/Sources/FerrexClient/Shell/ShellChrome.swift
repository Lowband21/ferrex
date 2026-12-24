import SwiftUI
import FerrexDesign
import FerrexPresentationCore

/// The header over the frame on top (SHELL-06): Back for a frame above its root
/// (the explicit Back), the frame's title, the Home connection indicator and the
/// More actions other slices offer. Icons only; each one is labelled for VoiceOver.
///
/// A detail page has no shell header when its slice draws one: as on Android
/// (`PhoneDetailScreen`), it is full-bleed and draws its own Back, which sends
/// `back(.explicit)`. Without detail services the page is the unavailable
/// state, which draws nothing, so the header and its Back stay. The Account
/// root runs its own navigation stack with its own title, so it has none either.
struct ShellHeader: View {
    let model: PhoneShellModel
    @Environment(WatchParty.self) private var party: WatchParty?
    @Environment(\.ferrexDetail) private var detail

    var body: some View {
        if Self.isDrawn(over: model.view, detailDrawsChrome: detail != nil) {
            header
        }
    }

    static func isDrawn(over view: NavView, detailDrawsChrome: Bool = true) -> Bool {
        if view.playback != nil { return true }
        switch view.top.surface {
        case .detail: return !detailDrawsChrome
        case .root: return view.destination != .account
        case .collectionMembers, .search, .settings, .editor: return true
        }
    }

    private var header: some View {
        let view = model.view
        let back = model.backAction(.explicit)
        let actions = model.menu?.menuActions(for: view) ?? []
        return HStack(spacing: 0) {
            if ShellBackAffordance.showsBackButton(back) {
                ShellIconButton(symbol: "chevron.backward", label: backLabel(back, view: view)) {
                    model.back(.explicit)
                }
            }
            if let title = heading(for: view) {
                Text(title)
                    .font(.headline)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.leading, ShellBackAffordance.showsBackButton(back) ? 4 : 16)
            }
            Spacer(minLength: 8)
            if view.top.surface == .root, view.playback == nil, let party {
                ShellIconButton(symbol: party.room == nil ? "airplayvideo" : "rectangle.on.rectangle",
                                label: "Playback devices", action: party.openDevices)
                    .accessibilityValue(party.room.map { "\($0.members.count) in party" } ?? "")
                    .accessibilityIdentifier("playback-devices-open")
            }
            if view.destination == .home, view.top.surface == .root, view.playback == nil,
               let indicator = model.connection?.indicator {
                ShellConnectionButton(indicator: indicator) { model.select(.account) }
            }
            if !actions.isEmpty {
                ShellMenuButton(actions: actions)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 44)
        .background { ShellPalette.canvas.ignoresSafeArea(edges: .top) }
        .overlay(alignment: .bottom) {
            Rectangle().fill(ShellPalette.line).frame(height: 1)
        }
    }

    /// A root shows its destination; a frame above it shows the title it was
    /// opened with, or its kind.
    private func heading(for view: NavView) -> String? {
        if view.playback != nil { return "Now Playing" }
        switch view.top.surface {
        case .root: return view.destination.shellTitle
        case .detail: return nil
        case .collectionMembers: return model.title(of: view.top) ?? "Collection"
        case .search: return "Search"
        case .settings: return model.title(of: view.top) ?? "Settings"
        case .editor: return model.title(of: view.top) ?? "Editor"
        }
    }

    private func backLabel(_ action: BackAction, view: NavView) -> String {
        switch action {
        case .closePlayback: return "Stop playback"
        case .closeDiagnostics: return "Close diagnostics"
        case .returnHome: return "Back to Home"
        case .popFrame, .stayOnSurface, .exitApp:
            guard let below = view.below else { return "Back" }
            let label = model.title(of: below) ?? (below.surface == .root ? below.destination.shellTitle : nil)
            return label.map { "Back to \($0)" } ?? "Back"
        }
    }
}

/// A full-cell icon control with no box: 44 points square at least, growing with
/// Dynamic Type.
struct ShellIconButton: View {
    let symbol: String
    let label: String
    let action: @MainActor () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.body.weight(.semibold))
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// The More menu: each slice's actions for the frame on top.
struct ShellMenuButton: View {
    let actions: [ShellMenuAction]

    var body: some View {
        Menu {
            ForEach(actions) { action in
                Button(role: action.isDestructive ? .destructive : nil) {
                    action.perform()
                } label: {
                    Label(action.title, systemImage: action.symbol)
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.body.weight(.semibold))
                .foregroundStyle(ShellPalette.text)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel("More actions")
    }
}

/// The Home connection indicator: Account's icon with a health dot; it opens Account.
struct ShellConnectionButton: View {
    let indicator: ShellConnectionIndicator
    let action: @MainActor () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "person.crop.circle")
                .font(.body)
                .frame(minWidth: 44, minHeight: 44)
                .overlay(alignment: .topTrailing) {
                    Circle().fill(color).frame(width: 6, height: 6).padding(10)
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Connection status, open Account")
        .accessibilityValue(indicator.title)
    }

    private var color: Color {
        switch indicator.health {
        case .online: ShellPalette.accent
        case .checking: ShellPalette.muted
        case .offline: FerrexColorRole.error.color
        }
    }
}

/// Shown while a stored stack's reads have failed: Home stays usable, and Retry
/// reads again (`PhoneShellModel.retryRestore()`).
struct ShellRestoreNotice: View {
    let model: PhoneShellModel

    var body: some View {
        if model.view.restore == .failed {
            HStack(spacing: 12) {
                Image(systemName: "exclamationmark.arrow.triangle.2.circlepath")
                    .foregroundStyle(ShellPalette.muted)
                    .accessibilityHidden(true)
                Text("Could not return to where you were")
                    .font(.subheadline)
                    .foregroundStyle(ShellPalette.muted)
                Spacer(minLength: 8)
                ShellIconButton(symbol: "arrow.clockwise", label: "Retry returning to where you were") {
                    model.retryRestore()
                }
            }
            .padding(.leading, 16)
            .overlay(alignment: .bottom) {
                Rectangle().fill(ShellPalette.line).frame(height: 1)
            }
        }
    }
}

/// The player slot's compact Now Playing bar above the destinations (PLAY-24);
/// absent while the slot is unset or nothing plays.
struct ShellNowPlayingBar: View {
    let model: PhoneShellModel

    var body: some View {
        if let slot = model.playback, let playing = slot.nowPlaying {
            Button {
                slot.presentPlayer()
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: playing.isPlaying ? "waveform" : "pause.fill")
                        .font(.body)
                        .foregroundStyle(ShellPalette.accent)
                        .frame(minWidth: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(playing.title)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                        if let subtitle = playing.subtitle {
                            Text(subtitle)
                                .font(.caption)
                                .foregroundStyle(ShellPalette.muted)
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.up")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(ShellPalette.muted)
                }
                .padding(.horizontal, 16)
                .frame(maxWidth: .infinity, minHeight: 52)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .background(ShellPalette.bar)
            .overlay(alignment: .top) {
                if let progress = playing.progress {
                    GeometryReader { geometry in
                        Rectangle()
                            .fill(ShellPalette.accent)
                            .frame(width: geometry.size.width * CGFloat(progress), height: 2)
                    }
                    .frame(height: 2)
                    .accessibilityHidden(true)
                }
            }
            .accessibilityLabel("Now Playing, \(playing.title)")
            .accessibilityValue(playing.isPlaying ? "Playing" : "Paused")
            .accessibilityHint("Opens the player")
        }
    }
}
