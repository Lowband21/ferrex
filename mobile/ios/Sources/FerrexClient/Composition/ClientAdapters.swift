import Foundation
import Observation
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi

// How the composition connects the slices to each other. Every adapter goes
// through `SessionModel` (never the owner directly), so the live and
// development compositions differ only in their `SessionRuntime` and in the
// data sources the U4 decision will provide.

/// The Account destination's session: `SessionModel`'s state and the
/// lifecycle's view. Actions go through `SessionModel.perform`, so Sign out
/// removes the content at once and shows sign-in even when the server does
/// not confirm the revocation.
@MainActor
final class SessionAccountSettingsSession: AccountSettingsSession {
    private let session: SessionModel

    init(session: SessionModel) {
        self.session = session
    }

    var state: NativeSessionState { session.state }
    var connection: ConnectionView? { session.view }

    func perform(_ action: ConnectionActionKind) {
        let session = self.session
        Task { await session.perform(action) }
    }
}

/// Launch-gate inputs for detail pages (D8): network actions as the
/// lifecycle allows them, and the playback substrate from the composed
/// player's owner: true only while it can admit playback (native permits
/// bound to the verified grant, and a route). Without a player (the inert
/// and development compositions) there is none, so Rust's own copy says Play
/// is unavailable instead of a button that does nothing. Read in view bodies,
/// so session and owner changes re-project.
@MainActor
final class SessionDetailReadiness: DetailReadinessProviding {
    private let session: SessionModel
    /// The composed player's owner; nil without a player.
    private let playback: (any PlaybackOwnerPort)?

    init(session: SessionModel, playback: (any PlaybackOwnerPort)? = nil) {
        self.session = session
        self.playback = playback
    }

    var readiness: Readiness {
        let ready = session.state.identity != nil
        return Readiness(networkActions: session.view?.networkActions ?? ready,
                         networkMessage: session.view?.networkMessage?.en,
                         substrate: playback?.substrateReady ?? false)
    }
}

/// Detail navigation over the shell: opens, series moves and Back go to
/// `PhoneShellModel` with the caller token the page captured.
@MainActor
final class ShellDetailNavigator: DetailNavigating {
    private let shell: PhoneShellModel

    init(shell: PhoneShellModel) {
        self.shell = shell
    }

    var caller: CallerToken { shell.view.caller }
    var seriesSelection: SeriesSelection? { FerrexPresentationFfi.seriesSelection(frame: shell.view.top) }

    /// The frame below's title, or its destination's name for a root.
    var backTitle: String? {
        guard let below = shell.view.below else { return nil }
        return shell.title(of: below) ?? (below.surface == .root ? below.destination.shellTitle : nil)
    }

    func open(_ surface: Surface, caller: CallerToken) {
        shell.open(surface, caller: caller)
    }

    func open(_ surface: Surface, caller: CallerToken, title: String?) {
        shell.open(surface, caller: caller, title: title)
    }

    func navigateSeries(_ series: ItemKey, selection: SeriesSelection, action: SeriesNavigation, caller: CallerToken) {
        shell.seriesNavigate(series, selection: selection, action: action, caller: caller)
    }

    func back() {
        shell.back(.explicit)
    }
}

/// Recovery a detail page offers beyond Back and Retry: Change server (the
/// session's picker, over the page) and Diagnostics (Account's page).
@MainActor
final class ClientDetailRecovery: DetailRecoveryHandling {
    private let session: SessionModel
    private let openDiagnostics: @MainActor () -> Void

    init(session: SessionModel, openDiagnostics: @escaping @MainActor () -> Void) {
        self.session = session
        self.openDiagnostics = openDiagnostics
    }

    let supported: Set<RecoveryKind> = [.changeServer, .diagnostics]

    func perform(_ kind: RecoveryKind) {
        switch kind {
        case .changeServer: session.changeServer()
        case .diagnostics: openDiagnostics()
        default: break
        }
    }
}

/// Library recovery Browse offers beyond Retry sync: Change server and Diagnostics.
@MainActor
final class ClientBrowseRecovery: BrowseRecoveryActions {
    private let session: SessionModel
    private let openDiagnostics: @MainActor () -> Void

    init(session: SessionModel, openDiagnostics: @escaping @MainActor () -> Void) {
        self.session = session
        self.openDiagnostics = openDiagnostics
    }

    func actions(for library: BrowseLibrary?) -> [LibraryRecoveryAction] { [.changeServer, .diagnostics] }

    func perform(_ action: LibraryRecoveryAction, library: BrowseLibrary?) async {
        switch action {
        case .changeServer: session.changeServer()
        case .diagnostics: openDiagnostics()
        default: break
        }
    }
}

/// The detail page's player seam where no player is composed (the inert and
/// development compositions). Readiness reports no substrate there, so Rust's
/// launch gate keeps every Play disabled and this is never reached.
@MainActor
final class UnavailableDetailPlayer: DetailPlaybackRequesting {
    func play(_ request: DetailPlayRequest) {}
}

/// System Back on the Account root pops its settings page first.
@MainActor
final class AccountRootStack: ShellRootStack {
    private weak var account: AccountSettingsModel?

    init(account: AccountSettingsModel) {
        self.account = account
    }

    func popPage(of destination: NavDestination) -> Bool {
        guard destination == .account, let account, !account.path.isEmpty else { return false }
        account.back()
        return true
    }
}

/// The Home header's connection indicator, from the session's state and the
/// lifecycle's status copy.
@MainActor
@Observable
final class SessionConnectionIndicator: ShellConnectionSource {
    private let session: SessionModel

    init(session: SessionModel) {
        self.session = session
    }

    var indicator: ShellConnectionIndicator? {
        let title = session.view?.status.short
        switch session.state {
        case .ready:
            return ShellConnectionIndicator(health: .online, title: title ?? "Connected")
        case .idle, .connecting, .authenticating:
            return ShellConnectionIndicator(health: .checking, title: title ?? "Reconnecting")
        case .failed:
            return ShellConnectionIndicator(health: .offline, title: title ?? "Offline")
        case .noServer, .signedOut, .expired:
            return nil
        }
    }
}
