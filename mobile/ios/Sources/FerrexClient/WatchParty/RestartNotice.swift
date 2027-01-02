import SwiftUI
import FerrexRemoteCoreFfi

/// Says what playback waits for while the server is away. Most of the time that is nothing: what
/// plays goes on with what it has loaded, and nobody needs to hear of a restart. But a film that
/// stalls or an episode that does not begin looks like a fault without a word.
@MainActor
@Observable
final class RestartNotice {
    private(set) var words: String?
    /// The server said so itself, and is not back yet.
    private(set) var ongoing = false
    @ObservationIgnored var pace = Pace()
    /// The run of the server that answered last.
    @ObservationIgnored private var known: String?
    /// Playback here has stopped, or cannot begin. A viewer who paused it waits for nothing.
    @ObservationIgnored private var stands = false
    /// It does so for want of an answer from the server.
    @ObservationIgnored private var waits = false
    @ObservationIgnored private var reason: String?
    /// The reason has lasted for a moment.
    @ObservationIgnored private var lasts = false
    @ObservationIgnored private var loss: String?
    @ObservationIgnored private var absence: Task<Void, Never>?
    @ObservationIgnored private var moment: Task<Void, Never>?
    @ObservationIgnored private var news: Task<Void, Never>?

    struct Pace {
        /// Something plays again after a shorter stop than this before anyone wonders.
        var short = Duration.seconds(1)
        /// A server is back within a minute or so. After this the page tells by itself that there
        /// is no connection.
        var away = Duration.seconds(120)
        var loss = Duration.seconds(8)
    }

    func begun() {
        ongoing = true
        absence?.cancel()
        absence = after(pace.away) { $0.welcomed() }
        follow()
    }

    /// Every answer names the run of the server. It still answers for a moment before it goes.
    func answered(_ boot: String) {
        let last = known
        known = boot
        if let last, last != boot { welcomed() }
    }

    func playback(stands: Bool, waits: Bool) {
        guard stands != self.stands || waits != self.waits else { return }
        self.stands = stands
        self.waits = waits
        follow()
    }

    /// A party that goes on needs no word. One that ended does.
    func party(_ outcome: PartyRestart, music: Bool) {
        welcomed()
        guard outcome == .lost else { return }
        loss = music ? "The server restarted, and that ended group listening."
            : "The server restarted, and that ended the watch party. This screen goes on by itself."
        news?.cancel()
        news = after(pace.loss) {
            $0.loss = nil
            $0.show()
        }
        show()
    }

    /// Another server or account has nothing to do with this one.
    func forget() {
        known = nil
        news?.cancel()
        loss = nil
        welcomed()
        show()
    }

    private func welcomed() {
        absence?.cancel()
        ongoing = false
        follow()
    }

    private func follow() {
        let next: String? = if !stands { nil } else if ongoing { "The server is restarting…" }
            else if waits { "Waiting for the server…" } else { nil }
        guard next != reason else { return }
        reason = next
        if next == nil {
            moment?.cancel()
            moment = nil
            lasts = false
        } else if !lasts, moment == nil {
            moment = after(pace.short) {
                $0.lasts = true
                $0.show()
            }
        }
        show()
    }

    private func show() {
        let next = loss ?? (lasts ? reason : nil)
        guard next != words else { return }
        words = next
        if let next { AccessibilityNotification.Announcement(next).post() }
    }

    private func after(_ time: Duration, _ act: @escaping @MainActor (RestartNotice) -> Void) -> Task<Void, Never> {
        Task { @MainActor [weak self] in
            do { try await Task.sleep(for: time) } catch { return }
            if let self, !Task.isCancelled { act(self) }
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
