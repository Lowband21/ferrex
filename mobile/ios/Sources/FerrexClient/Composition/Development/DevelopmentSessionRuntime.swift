import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// The development composition's session: an in-memory stand-in for
/// `NativeAuthorityOwner` that walks the same typed states (no server, signed
/// out, ready) so the session screens, the shell binding and sign-out run as
/// they do live. It dials nothing and stores nothing: a relaunch starts at the
/// connection screen again.
///
/// Its recovery actions are hand-built `ConnectionView`s in the shared
/// lifecycle's shape, because the lifecycle handle needs a real server to
/// answer its effects; their copy says they are the development session's.
@MainActor
final class DevelopmentSessionRuntime: SessionRuntime {
    private(set) var state: NativeSessionState = .noServer(.firstRun)
    private(set) var view: ConnectionView? = nil
    var onChange: (@MainActor () -> Void)?
    var onHostRequest: (@MainActor (NativeHostRequest) -> Void)?
    var deviceSignIn: (any SessionDeviceSignIn)? { nil }

    /// The password the development session refuses, to show a refusal.
    static let refusedPassword = "wrong"

    private var server: ServerKey?
    private var account: AccountKey?
    private var epoch: UInt64 = 0
    private let deviceID = UUID(uuidString: "de7e1000-0000-4000-8000-00000000d001")!
    private let deviceSessionID = UUID(uuidString: "de7e1000-0000-4000-8000-00000000d002")!

    func start() {
        publish(state, view: noServerView(.firstRun))
    }

    func stop() {}

    func connect(input: String) async throws {
        publish(.connecting(server: nil), view: nil)
        server = input
        account = nil
        publish(.signedOut(server: input, reason: .noSession), view: signedOutView(input, .noSession))
    }

    func reconnect() async throws {
        guard let server else { throw SessionConnectionProblem.notCurrent }
        if let account {
            publish(.ready(identity(account, server)), view: readyView(account, server))
        } else {
            publish(.signedOut(server: server, reason: .noSession), view: signedOutView(server, .noSession))
        }
    }

    func login(username: String, password: String) async throws {
        guard let server else { throw SessionSignInProblem.notCurrent }
        publish(.authenticating(server: server), view: view)
        guard password != Self.refusedPassword else {
            publish(.signedOut(server: server, reason: .noSession), view: signedOutView(server, .noSession))
            throw SessionSignInProblem.refused(status: 401)
        }
        epoch += 1
        account = username
        publish(.ready(identity(username, server)), view: readyView(username, server))
    }

    func rememberDevice(password: String) async throws {}

    func logout() async throws {
        guard let server else { return }
        account = nil
        // As the owner does, signing out ends the lifecycle: no actions until it starts again.
        publish(.signedOut(server: server, reason: .signedOut), view: nil)
    }

    func perform(_ action: ConnectionActionKind) {
        switch action {
        case .signOut:
            Task { try? await logout() }
        case .changeServer:
            onHostRequest?(.chooseServer(current: server))
        case .resetConnection:
            server = nil
            account = nil
            publish(.noServer(.resetConnection), view: noServerView(.resetConnection))
        case .clearCache:
            if let server { onHostRequest?(.clearCaches(server: server, account: account)) }
        case .retry, .diagnostics, .quit:
            break
        }
    }

    func cancelServerChoice() {}

    func send(_ request: NativeRequest) async throws -> NativeResponse { throw NativeRequestError.notReady }

    func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket { throw NativeRequestError.notReady }

    // MARK: States

    private func publish(_ next: NativeSessionState, view nextView: ConnectionView?) {
        state = next
        view = nextView
        onChange?()
    }

    private func identity(_ account: AccountKey, _ server: ServerKey) -> NativeSessionIdentity {
        NativeSessionIdentity(
            authority: Authority(account: account, server: server, epoch: epoch, corpusRevision: 1),
            access: AccessSnapshot(accountId: account, serverId: DevelopmentLibrary.serverID, policyRevision: 1,
                                   corpusRevision: 1, permittedLibraryIds: DevelopmentLibrary.libraries,
                                   verifiedAt: "2026-01-01T00:00:00Z", expiresAt: "2099-01-01T00:00:00Z"),
            deviceID: deviceID, deviceSessionID: deviceSessionID)
    }

    private func noServerView(_ reason: NoServerReason) -> ConnectionView {
        ConnectionView(state: .noServer(reason: reason),
                       status: StatusText(key: "development.no_server", short: "No server",
                                          detail: "Development composition: connect to \(DevelopmentLibrary.server)."),
                       actions: [], networkActions: false, networkMessage: nil)
    }

    private func signedOutView(_ server: ServerKey, _ reason: SignedOutReason) -> ConnectionView {
        ConnectionView(state: .signedOut(server: server, reason: reason),
                       status: StatusText(key: "development.signed_out", short: "Signed out",
                                          detail: "Development composition: any username signs in."),
                       actions: [action(.changeServer, "Change server", "Choose another server."),
                                 action(.resetConnection, "Reset connection", "Forget this server on this iPhone.")],
                       networkActions: false, networkMessage: nil)
    }

    private func readyView(_ account: AccountKey, _ server: ServerKey) -> ConnectionView {
        let identity = identity(account, server)
        return ConnectionView(state: .ready(authority: identity.authority, access: identity.access),
                              status: StatusText(key: "development.ready", short: "Development",
                                                 detail: "Connected to the development composition's library."),
                              actions: [action(.signOut, "Sign out", "End the development session on this iPhone."),
                                        action(.changeServer, "Change server", "Choose another server."),
                                        action(.resetConnection, "Reset connection", "Forget this server on this iPhone."),
                                        action(.clearCache, "Clear cache", "Remove cached images and media.")],
                              networkActions: true, networkMessage: nil)
    }

    private func action(_ kind: ConnectionActionKind, _ label: String, _ detail: String) -> ConnectionAction {
        ConnectionAction(kind: kind, label: CopyText(key: "development.\(label)", en: label),
                         detail: CopyText(key: "development.\(label).detail", en: detail), availability: .enabled)
    }
}
