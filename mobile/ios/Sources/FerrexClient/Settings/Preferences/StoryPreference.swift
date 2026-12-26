import Foundation
import Observation
import FerrexFoundation

extension AccountSettingsModel {
    /// The login shown by Account and the verified transport must agree.
    var storyLogin: FeatureSession? {
        guard let identity = session?.state.identity, identity.scope == .full,
              let features = account as? LiveFeatureData else { return nil }
        return try? features.verified(identity)
    }
}

/// Keep this setting on the server. It remains accessible with no playable
/// titles, and an earlier login's confirmation cannot erase another account.
@MainActor
@Observable
final class StoryPreference {
    static let subtitleNote = "Story can use embedded subtitles from scenes you’ve played to show connections on pause and add captions to temporary replays."

    struct Choice: Equatable, Identifiable {
        let id = UUID()
        let enabled: Bool
    }

    enum State: Equatable {
        case hidden, choice(Choice), saving, uncertain
    }

    private let connection: StoryConnection
    private let current: @MainActor () -> Bool
    @ObservationIgnored private var request = UUID()
    private var snapshot = State.hidden

    var state: State { current() ? snapshot : .hidden }

    init?(model: AccountSettingsModel) {
        guard let login = model.storyLogin, login.fullAccess, let features = model.account as? LiveFeatureData,
              let data = try? features.current(login) else { return nil }
        connection = StoryConnection(data: data, session: login)
        let fence = model.accountFence()
        current = { [weak model] in fence() && model?.storyLogin == login }
    }

    func load() async {
        guard current(), snapshot != .saving else { return }
        let id = UUID()
        request = id
        if snapshot != .uncertain { snapshot = .hidden }
        guard let enabled = try? await connection.storyEnabled(), current(), request == id else { return }
        snapshot = .choice(Choice(enabled: enabled))
    }

    func setEnabled(_ enabled: Bool, from choice: Choice) async {
        guard state == .choice(choice), choice.enabled != enabled else { return }
        request = UUID()
        snapshot = .saving
        do {
            try await connection.setEnabled(enabled)
            snapshot = current() ? .choice(Choice(enabled: enabled)) : .hidden
        } catch {
            // Delivery is uncertain. Only a read may re-enable either action.
            snapshot = current() ? .uncertain : .hidden
        }
    }
}
