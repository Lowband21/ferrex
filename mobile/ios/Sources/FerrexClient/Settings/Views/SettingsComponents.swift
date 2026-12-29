import SwiftUI
import UIKit
import FerrexDesign

/// Settings colors, by FerrexDesign role (`FerrexColorRole`).
enum SettingsPalette {
    static var canvas: Color { FerrexColorRole.canvas.color }
    static var text: Color { FerrexColorRole.text.color }
    static var muted: Color { FerrexColorRole.muted.color }
    static var line: Color { FerrexColorRole.slateLine.color }
    static var accent: Color { FerrexColorRole.accent.color }
    static var progress: Color { FerrexColorRole.progress.color }
    static var error: Color { FerrexColorRole.error.color }
    static var success: Color { FerrexColorRole.success.color }
}

/// A settings row: an icon, a title and an optional line of detail.
struct SettingsRowLabel: View {
    let title: String
    let detail: String?
    let symbol: String
    let tint: Color
    let titleColor: Color
    @ScaledMetric(relativeTo: .body) private var iconWidth: CGFloat = 26

    init(title: String, detail: String? = nil, symbol: String, tint: Color = SettingsPalette.accent,
         titleColor: Color = SettingsPalette.text) {
        self.title = title
        self.detail = detail
        self.symbol = symbol
        self.tint = tint
        self.titleColor = titleColor
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 14) {
            Image(systemName: symbol)
                .font(.body)
                .foregroundStyle(tint)
                .frame(width: iconWidth)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.body)
                    .foregroundStyle(titleColor)
                if let detail {
                    Text(detail)
                        .font(.footnote)
                        .foregroundStyle(SettingsPalette.muted)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// One choice of several: a checkmark marks the selected one.
struct SettingsChoiceRow: View {
    let title: String
    var symbol: String?
    let selected: Bool
    var enabled = true
    let choose: @MainActor () -> Void

    var body: some View {
        Button { choose() } label: {
            HStack(spacing: 14) {
                if let symbol {
                    Image(systemName: symbol)
                        .foregroundStyle(SettingsPalette.muted)
                        .accessibilityHidden(true)
                }
                Text(title)
                    .font(.body)
                    .foregroundStyle(SettingsPalette.text)
                Spacer(minLength: 8)
                Image(systemName: "checkmark")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(SettingsPalette.accent)
                    .opacity(selected ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.5)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A section header that VoiceOver reads as a heading.
struct SettingsSectionHeader: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(title)
            .font(.footnote.weight(.semibold))
            .foregroundStyle(SettingsPalette.muted)
            .textCase(nil)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Plain explanatory text inside a list.
struct SettingsNote: View {
    let text: String
    var color: Color = SettingsPalette.muted

    init(_ text: String, color: Color = SettingsPalette.muted) {
        self.text = text
        self.color = color
    }

    var body: some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// The explicit state for a page this build does not provide; never
/// presented as a finished screen.
struct SettingsUnavailableView: View {
    let title: String
    let symbol: String
    var detail: String?

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.largeTitle)
                .foregroundStyle(SettingsPalette.muted)
                .accessibilityHidden(true)
            Text(title)
                .font(.headline)
                .foregroundStyle(SettingsPalette.text)
            Text("Not available in this build")
                .font(.subheadline)
                .foregroundStyle(SettingsPalette.muted)
            if let detail {
                Text(detail)
                    .font(.footnote)
                    .foregroundStyle(SettingsPalette.muted)
            }
        }
        .multilineTextAlignment(.center)
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background { FerrexGround() }
        .accessibilityElement(children: .combine)
        .settingsPage(title)
    }
}

/// The system share sheet for a prepared diagnostics bundle.
struct SettingsShareSheet: UIViewControllerRepresentable {
    let url: URL
    let finished: @MainActor @Sendable () -> Void

    func makeUIViewController(context: Context) -> UIActivityViewController {
        let share = UIActivityViewController(activityItems: [url], applicationActivities: nil)
        share.completionWithItemsHandler = { [finished] _, _, _, _ in
            Task { @MainActor in finished() }
        }
        return share
    }

    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}

extension View {
    /// The settings list look: plain rows with hairline separators on the page's ground.
    func settingsList() -> some View {
        listStyle(.plain)
            .scrollContentBackground(.hidden)
            .listBackToTop()
            .background { FerrexGround() }
    }

    /// One settings row's background and separator.
    func settingsRow() -> some View {
        listRowBackground(Color.clear)
            .listRowSeparatorTint(SettingsPalette.line)
    }

    /// A settings page's title and navigation bar.
    func settingsPage(_ title: String) -> some View {
        ferrexPageTitle(title)
            .modifier(SettingsBarGround())
            .toolbarColorScheme(.dark, for: .navigationBar)
    }
}

/// Covers what scrolls under the navigation bar. The picture goes on behind the bar, where
/// the bar's own color would cut it off.
private struct SettingsBarGround: ViewModifier {
    func body(content: Content) -> some View {
        let pictured = FerrexLook.current.picture != nil
        let bar: Visibility = pictured ? .hidden : .automatic
        content
            .overlay(alignment: .top) {
                if pictured { FerrexGround().frame(height: 0) }
            }
            .toolbarBackground(SettingsPalette.canvas, for: .navigationBar)
            .toolbarBackground(bar, for: .navigationBar)
    }
}

extension SettingsRoute {
    var settingsTitle: String {
        switch self {
        case .profile: "Profile"
        case .devices: "Devices"
        case .sessions: "Sessions"
        case .appAndConnection: "App & connection"
        case .diagnostics: "Diagnostics"
        case .about: "About"
        case .notice: "Notice"
        case .server: "Server"
        case .administration(let page): page.settingsTitle
        }
    }

    var settingsSymbol: String {
        switch self {
        case .profile: "person.text.rectangle"
        case .devices: "laptopcomputer.and.iphone"
        case .sessions: "key"
        case .appAndConnection: "gearshape"
        case .diagnostics: "stethoscope"
        case .about: "info.circle"
        case .notice: "doc.text"
        case .server: "server.rack"
        case .administration(let page): page.settingsSymbol
        }
    }

    var settingsDetail: String? {
        switch self {
        case .profile: "Display name and password"
        case .devices: "Manage device access"
        case .sessions: "Review active sign-ins"
        case .appAndConnection: "Display, connection and downloaded library data"
        case .diagnostics: "Connection and playback information"
        case .about: nil
        case .notice: nil
        case .server: "How it is, who is watching and what it does"
        case .administration(let page): page.settingsDetail
        }
    }
}

extension AdministrationPage {
    var settingsTitle: String {
        switch self {
        case .users: "Users"
        case .roles: "Roles & permissions"
        case .security: "Security"
        case .libraries: "Libraries & scans"
        }
    }

    var settingsSymbol: String {
        switch self {
        case .users: "person.2"
        case .roles: "checkmark.shield"
        case .security: "lock.shield"
        case .libraries: "books.vertical"
        }
    }

    var settingsDetail: String {
        switch self {
        case .users: "Accounts, roles and library access"
        case .roles: "Review the permissions in each role"
        case .security: "Passwords, PINs and device trust"
        case .libraries: "Manage folders and scanning"
        }
    }
}
