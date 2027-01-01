import SwiftUI
import FerrexRemoteCoreFfi

/// Says that the server restarted. What plays goes on with what it has loaded, so nobody has to do
/// anything. Without a word, though, a film that stalls or a party that waits looks like a fault.
@MainActor
@Observable
final class RestartNotice {
    private(set) var words: String?
    /// The server said so itself, and is not back yet.
    private(set) var ongoing = false
    /// The run of the server that answered last, and when.
    @ObservationIgnored private var known: (boot: String, at: ContinuousClock.Instant)?
    @ObservationIgnored private var timer: Task<Void, Never>?

    /// A server is back within a minute or so. After this the page tells by itself that there is no
    /// connection.
    private static let away = Duration.seconds(120)
    private static let back = Duration.seconds(8)
    /// Whoever comes back to the app later did not miss the server.
    private static let news = Duration.seconds(600)

    func begun() {
        ongoing = true
        say("The server is restarting…", for: Self.away)
    }

    /// Every answer names the run of the server, so a film that somebody watches alone hears of a
    /// restart as well. A screen that is in a party hears first what became of that.
    func answered(_ boot: String, together: Bool, at now: ContinuousClock.Instant = .now) {
        let last = known
        known = (boot, now)
        guard let last, last.boot != boot else { return }
        let news = ongoing || last.at.duration(to: now) < Self.news
        ongoing = false
        if !news {
            clear()
        } else if !together {
            say("The server restarted.", for: Self.back)
        }
    }

    func party(_ outcome: PartyRestart, music: Bool) {
        let words = switch (outcome, music) {
        case (.kept, false): "The server restarted. You are still watching together."
        case (.kept, true): "The server restarted. You are still listening together."
        case (.lost, false):
            "The server restarted, and that ended the watch party. This screen goes on by itself."
        case (.lost, true): "The server restarted, and that ended group listening."
        }
        say(words, for: Self.back)
    }

    /// The party no longer waits for the server, and a restart was not the reason.
    func settled() {
        if !ongoing { clear() }
    }

    /// Another server or account has nothing to do with this one.
    func forget() {
        known = nil
        clear()
    }

    private func clear() {
        ongoing = false
        timer?.cancel()
        timer = nil
        words = nil
    }

    private func say(_ text: String, for time: Duration) {
        words = text
        AccessibilityNotification.Announcement(text).post()
        timer?.cancel()
        timer = Task { [weak self] in
            try? await Task.sleep(for: time)
            if !Task.isCancelled { self?.words = nil }
        }
    }
}

extension View {
    /// The notice over this page. A player in front of the page needs one of its own.
    func restartNotice() -> some View { modifier(RestartWords()) }
}

private struct RestartWords: ViewModifier {
    @Environment(WatchParty.self) private var party: WatchParty?

    func body(content: Content) -> some View {
        content.overlay(alignment: .top) {
            if let words = party?.restart.words {
                Text(words)
                    .font(.callout.weight(.medium))
                    .multilineTextAlignment(.center)
                    .padding(12)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .padding(.top, 64)
                    .padding(.horizontal)
                    .allowsHitTesting(false)
                    .accessibilityIdentifier("server-restart")
            }
        }
    }
}
